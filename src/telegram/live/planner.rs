//! Rolling history policy. Distances are in logical pixels relative to the
//! loaded interval, never message ID arithmetic or an assumed row count.
use serde_json::{json, Value};
use std::{
    ops::Range,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    Tail,
    Older,
    Newer,
    Around,
}
use Direction::*;
impl Direction {
    fn side(self) -> usize {
        usize::from(self == Newer)
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Coverage {
    pub top: f32,
    pub bottom: f32,
    pub extent: f32,
    pub mean: f32,
    pub movement: i8,
}
impl Coverage {
    pub fn height(self) -> f32 {
        self.bottom - self.top
    }
    pub fn valid(self) -> bool {
        self.height() > 0.
            && self.height().is_finite()
            && self.extent.is_finite()
            && self.extent >= 0.
    }
    fn reserves(self) -> [f32; 2] {
        [self.top.max(0.), (self.extent - self.bottom).max(0.)]
    }
    pub fn cut(self) -> Range<f32> {
        let h = self.height();
        let [before, after] = self.reserves();
        if !self.valid() {
            return 0.0..self.extent;
        }
        let a = if before > 6. * h {
            self.top - 4. * h
        } else {
            0.
        };
        let b = if after > 6. * h {
            self.bottom + 4. * h
        } else {
            self.extent
        };
        a.max(0.)..b.min(self.extent)
    }
    fn batch(self, d: Direction) -> i32 {
        let gap = 4. * self.height() - self.reserves()[d.side()];
        let needed = gap
            + if d == Older {
                (-self.top).max(0.)
            } else {
                (self.bottom - self.extent).max(0.)
            };
        // Include the cursor, which can occur again in a TDLib result.
        (needed / self.mean.max(16.)).ceil().clamp(1., 99.) as i32 + 1
    }
}
#[derive(Clone, Default, Debug)]
pub(super) struct Viewport {
    pub open: u64,
    pub handle: i32,
    pub revision: u32,
    pub cover: Coverage,
    pub visible: Range<usize>,
    pub near: Range<usize>,
    pub keep: Range<usize>,
    pub side: u32,
    pub pinned: bool,
    pub locked: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Request {
    pub direction: Direction,
    pub cursor: i64,
    pub generation: u64,
    pub window: u64,
    pub chat: i64,
    pub id: u64,
    pub limit: i32,
}
impl Request {
    fn extra(self) -> Value {
        json!({"generation":self.generation,"chat":self.chat,"way":self.direction as u8,
        "rid":self.id,"window":self.window,"cursor":self.cursor})
    }
    pub fn query(self) -> Value {
        let offset = match self.direction {
            Around => -15,
            Newer => 1 - self.limit,
            _ => 0,
        };
        json!({"@type":"getChatHistory","chat_id":self.chat,"limit":self.limit,"offset":offset,
            "from_message_id":self.cursor,"only_local":false,"@extra":self.extra()})
    }
}
#[derive(Default, Debug)]
enum Phase {
    #[default]
    Idle,
    Loading(Request, Instant),
    Paused(Request, Option<Instant>),
    Exhausted,
}
#[derive(Debug)]
struct Edge {
    phase: Phase,
    refill: bool,
    attempts: u8,
}
impl Default for Edge {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            refill: true,
            attempts: 0,
        }
    }
}
#[derive(Default, Debug)]
pub(super) struct Planner {
    edge: [Edge; 2],
    serial: u64,
    window: u64,
    last_height: f32,
    last_movement: i8,
}
impl Planner {
    pub fn reset(&mut self, tail: bool) {
        self.window = self.window.wrapping_add(1);
        self.edge = Default::default();
        self.last_height = 0.;
        self.last_movement = 0;
        if tail {
            self.edge[1].phase = Phase::Exhausted
        }
    }
    pub fn reopen(&mut self, d: Direction) {
        self.edge[d.side()] = Edge {
            refill: false,
            ..Default::default()
        };
    }
    pub fn confirm_tail(&mut self) {
        self.edge[1].phase = Phase::Exhausted;
    }
    pub fn at_end(&self) -> bool {
        matches!(self.edge[1].phase, Phase::Exhausted)
    }
    pub fn loading(&self) -> bool {
        self.edge
            .iter()
            .any(|e| matches!(e.phase, Phase::Loading(..)))
    }
    pub fn available(&self) -> bool {
        !matches!(self.edge[0].phase, Phase::Exhausted)
    }
    pub fn blocked(&self) -> bool {
        self.edge
            .iter()
            .any(|e| matches!(e.phase, Phase::Paused(_, None)))
    }
    pub fn choose(&mut self, c: Coverage) -> Option<(Direction, i32)> {
        if !c.valid() {
            return None;
        }
        let h = c.height();
        let refresh = (self.last_height - h).abs() > 1. || c.movement * self.last_movement < 0;
        self.last_height = h;
        if c.movement != 0 {
            self.last_movement = c.movement
        }
        let reserves = c.reserves();
        let mut candidate = None;
        for d in [Older, Newer] {
            let i = d.side();
            let e = &mut self.edge[i];
            if reserves[i] >= 4. * h {
                e.refill = false;
            } else if refresh || reserves[i] <= 2. * h {
                e.refill = true;
            }
            if !e.refill || !matches!(e.phase, Phase::Idle) {
                continue;
            }
            let urgent = if i == 0 {
                c.top < 0.
            } else {
                c.bottom > c.extent
            };
            let toward = if i == 0 {
                c.movement < 0
            } else {
                c.movement > 0
            };
            let score = (urgent, toward, -reserves[i]);
            if candidate.is_none_or(|(best, _)| score > best) {
                candidate = Some((score, d))
            }
        }
        candidate.map(|(_, d)| (d, c.batch(d)))
    }
    pub fn start(
        &mut self,
        open: u64,
        chat: i64,
        d: Direction,
        cursor: i64,
        limit: i32,
    ) -> Option<Request> {
        let edge = &mut self.edge[d.side()];
        if !matches!(edge.phase, Phase::Idle) {
            return None;
        }
        if d != Tail && cursor == 0 {
            return None;
        }
        self.serial = self.serial.wrapping_add(1);
        let limit = match d {
            Tail => 30,
            Around => 31,
            _ => limit.clamp(2, 100),
        };
        let r = Request {
            generation: open,
            window: self.window,
            chat,
            direction: d,
            cursor,
            id: self.serial,
            limit,
        };
        edge.phase = Phase::Loading(r, Instant::now());
        Some(r)
    }
    pub fn matching(&self, extra: &Value) -> Option<Request> {
        self.edge.iter().find_map(|e| match e.phase {
            Phase::Loading(r, _) if r.extra() == *extra => Some(r),
            _ => None,
        })
    }
    pub fn complete(&mut self, r: Request, advance: bool, empty: bool, now: Instant) {
        let e = &mut self.edge[r.direction.side()];
        if !matches!(e.phase,Phase::Loading(x,_) if x==r) {
            return;
        }
        if advance || empty {
            e.phase = if empty { Phase::Exhausted } else { Phase::Idle };
            e.attempts = 0;
        } else {
            // A duplicate boundary or transient failure is not proof of exhaustion.
            e.attempts = e.attempts.saturating_add(1);
            let retry = match e.attempts {
                1 => Some(now + Duration::from_millis(450)),
                2 => Some(now + Duration::from_millis(1800)),
                _ => None,
            };
            e.phase = Phase::Paused(r, retry)
        }
    }
    pub fn retry(&mut self, now: Instant, manual: bool) -> Option<Request> {
        for e in &mut self.edge {
            if let Phase::Paused(r, time) = e.phase {
                if manual || time.is_some_and(|t| t <= now) {
                    e.phase = Phase::Idle;
                    if manual {
                        e.attempts = 0
                    }
                    return Some(r);
                }
            }
        }
        None
    }
    /// A paused edge waits for a timed retry, which nothing else announces.
    pub fn timed(&self) -> bool {
        self.edge
            .iter()
            .any(|e| matches!(e.phase, Phase::Paused(_, Some(_))))
    }
    pub fn expired(&self, now: Instant) -> Option<Request> {
        self.edge.iter().find_map(|e| match e.phase {
            Phase::Loading(r, started)
                if now.saturating_duration_since(started) >= Duration::from_secs(30) =>
            {
                Some(r)
            }
            _ => None,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn cover(top: f32, tail: f32) -> Coverage {
        Coverage {
            top,
            bottom: top + 800.,
            extent: top + 800. + tail,
            mean: 80.,
            movement: 0,
        }
    }
    #[test]
    fn hysteresis_and_resize() {
        let mut p = Planner::default();
        p.reset(true);
        assert!(p.choose(Coverage::default()).is_none());
        assert_eq!(p.choose(cover(1600., 0.)), Some((Older, 21)));
        assert_eq!(p.choose(cover(2240., 0.)), Some((Older, 13)));
        assert!(p.choose(cover(3200., 0.)).is_none());
        assert!(p.choose(cover(2600., 0.)).is_none());
        assert!(p
            .choose(Coverage {
                bottom: 3900.,
                extent: 3900.,
                ..cover(2600., 0.)
            })
            .is_some());
        assert_eq!(cover(4801., 0.).cut().start, 1601.);
        assert_eq!(cover(4800., 0.).cut().start, 0.);
    }
    #[test]
    fn independent_and_identity() {
        let mut p = Planner::default();
        let now = Instant::now();
        let c = Coverage {
            movement: 1,
            ..cover(100., 150.)
        };
        assert_eq!(p.choose(c).unwrap().0, Newer);
        assert_eq!(p.choose(Coverage { top: -1., ..c }).unwrap().0, Older);
        let a = p.start(4, -9, Older, 17, 1000).unwrap();
        assert_eq!(a.query()["limit"], 100);
        assert!(p.start(4, -9, Older, 17, 20).is_none());
        let b = p.start(4, -9, Newer, 57, 21).unwrap();
        assert_eq!(b.query()["offset"], -20);
        p.complete(b, false, true, now);
        assert!(p.at_end() && p.loading());
        p.reset(false);
        let x = p.start(6, -9, Around, 22, 10).unwrap();
        assert_eq!(x.query()["limit"], 31);
        assert_eq!(x.query()["offset"], -15);
        assert!(p.matching(&a.extra()).is_none());
        p.complete(a, true, false, now);
        assert!(p.loading());
    }
    #[test]
    fn no_spin_on_repeated_boundaries() {
        let mut p = Planner::default();
        let t = Instant::now();
        for n in 1..=3 {
            let r = p.start(1, 2, Older, 12, 30).unwrap();
            p.complete(r, false, false, t);
            assert!(p.retry(t, false).is_none());
            assert_eq!(p.retry(t + Duration::from_secs(3), false).is_some(), n < 3);
        }
        assert!(p.blocked());
        assert!(p.retry(t, true).is_some());
    }
}
