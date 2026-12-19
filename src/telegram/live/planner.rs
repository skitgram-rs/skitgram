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
    #[cfg(feature = "animated-tgs")]
    pub emoji_scope: bool,
}
impl Viewport {
    /// UI layout still tracks every pixel. The worker needs exact row/media
    /// windows and planner thresholds, not a td_send wake for every frame.
    /// Always compare to the last *published* sample so slow drags accumulate.
    pub fn needs_worker_after(&self, last: &Self) -> bool {
        if self.open != last.open
            || self.handle != last.handle
            || self.revision != last.revision
            || self.visible != last.visible
            || self.near != last.near
            || self.keep != last.keep
            || self.side != last.side
            || self.pinned != last.pinned
            || self.locked != last.locked
        {
            return true;
        }
        let (now, old) = (self.cover, last.cover);
        if now.valid() != old.valid() {
            return true;
        }
        if !now.valid() {
            return false;
        }
        let (h, old_h) = (now.height(), old.height());
        if (h - old_h).abs() > 0.5
            || (now.movement != 0 && now.movement != old.movement)
            || (now.top < 0.) != (old.top < 0.)
            || (now.bottom > now.extent) != (old.bottom > old.extent)
        {
            return true;
        }
        // Tall individual messages may cover many screens without a single
        // row boundary crossing. Preserve exact refill, target and trim edges
        // and bound the age of geometry used for retry/batch decisions.
        let band = |r: f32, h: f32| {
            if r <= 2. * h {
                0
            } else if r < 4. * h {
                1
            } else if r <= 6. * h {
                2
            } else {
                3
            }
        };
        now.reserves()
            .into_iter()
            .zip(old.reserves())
            .any(|(a, b)| band(a, h) != band(b, old_h) || (a - b).abs() >= (h * 0.25).max(1.))
    }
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
}
impl Planner {
    pub fn reset(&mut self, tail: bool) {
        self.window = self.window.wrapping_add(1);
        self.edge = Default::default();
        self.last_height = 0.;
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
        // A reversal can prioritize an already depleted edge, but must not
        // re-arm the network for a one-pixel wobble between two and four screens.
        let refresh = (self.last_height - h).abs() > 1.;
        self.last_height = h;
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
    fn small_reversals_do_not_reload_healthy_history() {
        let mut p = Planner::default();
        p.reset(false);
        assert!(p.choose(cover(3200., 3200.)).is_none());
        for (x, movement) in [(3198., -1), (3199., 1), (3198., -1)] {
            assert!(p
                .choose(Coverage {
                    movement,
                    ..cover(x, 6400. - x)
                })
                .is_none());
        }
        assert_eq!(p.choose(cover(1600., 4800.)), Some((Older, 21)));
    }
    #[test]
    fn worker_samples_skip_pixel_motion_but_preserve_decision_edges() {
        let sample = |top: f32, movement: i8| Viewport {
            open: 7,
            revision: 3,
            visible: 2..3,
            near: 2..3,
            keep: 0..5,
            cover: Coverage {
                movement,
                ..cover(top, 12000. - top)
            },
            ..Default::default()
        };
        // One very tall row: stable visible indices alone cannot drive prefetch.
        let mut last = sample(2200., -1);
        let mut reports = 0;
        for top in (1600..2200).rev() {
            let v = sample(top as f32, -1);
            if v.needs_worker_after(&last) {
                last = v;
                reports += 1;
            }
        }
        assert_eq!(reports, 3);
        assert_eq!(last.cover.top, 1600.);
        for (a, b) in [(1601., 1600.), (3199., 3200.), (4800., 4801.)] {
            assert!(sample(b, -1).needs_worker_after(&sample(a, -1)));
        }
        let v = sample(2400., -1);
        assert!(sample(2401., 1).needs_worker_after(&v));
        assert!(!sample(2400., 0).needs_worker_after(&v));
        assert!(Viewport {
            locked: true,
            ..v.clone()
        }
        .needs_worker_after(&v));
        assert!(Viewport {
            pinned: true,
            ..v.clone()
        }
        .needs_worker_after(&v));
        assert!(Viewport {
            open: 8,
            ..v.clone()
        }
        .needs_worker_after(&v));
        assert!(Viewport {
            revision: 4,
            ..v.clone()
        }
        .needs_worker_after(&v));
        assert!(Viewport {
            near: 1..4,
            ..v.clone()
        }
        .needs_worker_after(&v));
        let resized = Viewport {
            cover: Coverage {
                bottom: v.cover.bottom + 5.,
                ..v.cover
            },
            ..v.clone()
        };
        assert!(resized.needs_worker_after(&v));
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
