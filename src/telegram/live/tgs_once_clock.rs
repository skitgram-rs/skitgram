//! Host-independent, bounded, elapsed-time clock for ONE genuine built-in TGS play.
//! The existing looping Preview clock is deliberately not changed by this candidate.
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FramePlan {
    Draw { index: u16, final_frame: bool },
    WaitUntil(Duration),
    WaitForPresentation,
    Complete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    NeedZero,
    WaitZero,
    Running(Duration),
    WaitLast,
    Finished,
}

pub(crate) struct OnceClock {
    count: u16,
    fps: f64,
    phase: Phase,
    offered: Option<u16>,
}

impl OnceClock {
    /// Retains the production TGS limits. Source FPS is never changed to display Hz.
    pub(crate) fn new(count: u16, fps: f64) -> Option<Self> {
        Self::new_native(count,count,fps)
    }

    /// TGS uses an exclusive out point. Some rlottie versions also expose
    /// that boundary, where the main layers may already be hidden.
    pub(crate) fn new_native(declared: u16, count: u16, fps: f64) -> Option<Self> {
        ((1..=360).contains(&declared) && (1..=360).contains(&count)
            && declared.abs_diff(count) <= 1 && (1.0..=60.0).contains(&fps)
            && f64::from(declared) / fps <= 6.0)
            .then_some(Self { count: count.min(declared), fps, phase: Phase::NeedZero, offered: None })
    }

    pub(super) fn last(&self) -> u16 { self.count - 1 }

    fn boundary(&self, index: u16) -> Duration {
        // Round toward the future, so a scheduled wake at this boundary can
        // never wake too early because one second cannot represent 60 periods.
        Duration::from_nanos((f64::from(index) * 1_000_000_000.0 / self.fps).ceil() as u64)
    }

    fn draw(&self, index: u16) -> FramePlan {
        FramePlan::Draw { index, final_frame: index == self.count - 1 }
    }

    pub(crate) fn plan(&self, now: Duration) -> FramePlan {
        match self.phase {
            Phase::NeedZero => self.draw(0),
            Phase::WaitZero | Phase::WaitLast => FramePlan::WaitForPresentation,
            Phase::Finished => FramePlan::Complete,
            Phase::Running(epoch) => {
                let elapsed = now.saturating_sub(epoch);
                let mut index = (elapsed.as_secs_f64() * self.fps).floor()
                    .clamp(0.0, f64::from(self.count - 1)) as u16;
                // Use the same nanosecond boundary for deciding and scheduling.
                if index + 1 < self.count && elapsed >= self.boundary(index + 1) { index += 1; }
                if index > 0 && elapsed < self.boundary(index) { index -= 1; }
                if self.offered.is_none_or(|old| index > old) {
                    self.draw(index)
                } else {
                    let next = self.offered.unwrap_or(index).max(index) + 1;
                    FramePlan::WaitUntil(epoch.saturating_add(self.boundary(next)))
                }
            }
        }
    }

    /// Call only after placing the result in the current run's one-slot mailbox.
    /// No state is advanced on a rejected or superseded offer.
    pub(crate) fn offered(&mut self, index: u16) -> bool {
        if index >= self.count { return false; }
        match self.phase {
            Phase::NeedZero if index == 0 => self.phase = Phase::WaitZero,
            Phase::Running(_) if self.offered.is_some_and(|last| index > last) => {
                if index + 1 == self.count { self.phase = Phase::WaitLast; }
            }
            _ => return false,
        }
        self.offered = Some(index);
        true
    }

    /// The caller validates message/version/run before publishing to Slint.
    /// Ack means accepted by the UI model, not confirmed GPU presentation.
    pub(crate) fn displayed(&mut self, index: u16, now: Duration) -> bool {
        match self.phase {
            Phase::WaitZero if index == 0 => {
                self.phase = if self.count == 1 { Phase::Finished } else { Phase::Running(now) };
                true
            }
            Phase::WaitLast if index == self.count - 1 => {
                self.phase = Phase::Finished;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(n: u64) -> Duration { Duration::from_millis(n) }
    fn still(n: u16, end: bool) -> FramePlan { FramePlan::Draw { index:n, final_frame:end } }

    #[test]
    fn first_frame_is_protected_until_ui_ack_even_after_asset_or_ui_delay() {
        let mut c = OnceClock::new(120,60.0).unwrap();
        assert_eq!(c.plan(ms(15_000)),still(0,false));
        assert!(!c.offered(1)); assert!(c.offered(0)); assert!(!c.offered(0));
        assert_eq!(c.plan(ms(16_000)),FramePlan::WaitForPresentation);
        assert!(c.displayed(0,ms(16_000)));
        assert_eq!(c.plan(ms(16_016)),FramePlan::WaitUntil(ms(16_000)+Duration::from_nanos(16_666_667)));
        assert_eq!(c.plan(ms(16_017)),still(1,false));
    }

    #[test]
    fn absolute_elapsed_index_drops_stale_mid_frames_and_finishes_on_real_last() {
        let mut c = OnceClock::new(120,60.0).unwrap();
        assert!(c.offered(0) && c.displayed(0,ms(200)));
        assert_eq!(c.plan(ms(200)+Duration::from_nanos(16_666_667)),still(1,false));
        assert!(c.offered(1));
        assert_eq!(c.plan(ms(290)),still(5,false));
        assert!(c.offered(5)); assert!(!c.offered(4));
        assert_eq!(c.plan(ms(2150)),still(117,false));
        assert!(c.offered(117));
        assert_eq!(c.plan(ms(5_000)),still(119,true));
        assert!(c.offered(119));
        assert_eq!(c.plan(ms(10_000)),FramePlan::WaitForPresentation);
        assert!(!c.displayed(118,ms(10_000)) && c.displayed(119,ms(10_000)));
        assert_eq!(c.plan(ms(40_000)),FramePlan::Complete);
        assert!(!c.offered(0));
    }

    #[test]
    fn panel_120hz_does_not_create_twice_the_asset_frames_or_repeated_uploads() {
        for (fps, count) in [(12.0,24), (30.0,60), (60.0,120), (29.97,60)] {
            let mut c = OnceClock::new(count,fps).unwrap();
            let origin = ms(7_000);
            assert!(c.offered(0) && c.displayed(0,origin));
            let mut indices = vec![0];
            for vblank in 1..=400u64 {
                let now = origin + Duration::from_nanos((vblank * 1_000_000_000)/120);
                if let FramePlan::Draw { index,final_frame } = c.plan(now) {
                    assert!(indices.last().is_some_and(|last| *last < index));
                    assert!(c.offered(index));
                    indices.push(index);
                    if final_frame { assert!(c.displayed(index,now)); }
                }
            }
            assert_eq!(indices,(0..count).collect::<Vec<_>>(),"{fps}");
            assert_eq!(c.plan(origin+ms(7000)),FramePlan::Complete);
        }
    }

    #[test]
    fn terminal_sample_stays_inside_both_timelines() {
        for (native, last) in [(179,178), (180,179), (181,179)] {
            let mut clock = OnceClock::new_native(180, native, 60.).unwrap();
            assert_eq!(clock.last(), last);
            assert!(clock.offered(0) && clock.displayed(0, ms(100)));
            assert_eq!(clock.plan(ms(3200)), still(last, true));
            assert!(clock.offered(last) && clock.displayed(last, ms(3200)));
            assert_eq!(clock.plan(ms(4000)), FramePlan::Complete);
        }
    }

    #[test]
    fn one_frame_and_bad_metadata_are_bounded() {
        assert!(OnceClock::new(0,60.0).is_none());
        assert!(OnceClock::new(361,60.0).is_none());
        assert!(OnceClock::new(3,f64::NAN).is_none());
        assert!(OnceClock::new(120,120.0).is_none());
        assert!(OnceClock::new(61,10.0).is_none());
        assert!(OnceClock::new_native(60,61,10.0).is_some());
        assert!(OnceClock::new_native(60,62,10.0).is_none());
        let mut c = OnceClock::new(1,1.0).unwrap();
        assert_eq!(c.plan(ms(50)),still(0,true));
        assert!(c.offered(0) && c.displayed(0,ms(99)));
        assert_eq!(c.plan(ms(5000)),FramePlan::Complete);
    }
}
