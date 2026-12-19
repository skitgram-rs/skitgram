// Android may dispatch several samples in one render tick. Use event time.
#[derive(Default)]
pub struct Speed {
    x: f32,
    y: f32,
    time: i64,
    velocity: f32,
    origin_x: f32,
    origin_y: f32,
    axis: u8,
}

impl Speed {
    pub fn down(&mut self, time: i64, x: f32, y: f32) {
        *self = Self {
            x,
            y,
            time,
            velocity: 0.,
            origin_x: x,
            origin_y: y,
            axis: 0,
        };
    }

    // Decide from the whole gesture, not a single jittery frame. Only an
    // initially vertical gesture may accelerate a vertical viewport.
    fn classify(&mut self, x: f32, y: f32) {
        if self.axis != 0 {
            return;
        }
        let dx = (x - self.origin_x).abs();
        let dy = (y - self.origin_y).abs();
        if dy >= 8. && dy >= 1.15 * dx {
            self.axis = 1;
        } else if dx >= 8. && dx >= 1.15 * dy || dx >= 18. && dy < 1.15 * dx {
            self.axis = 2;
        }
    }

    /// 0: awaiting intent, 1: vertical, 2: horizontal.
    pub fn axis(&self) -> i32 {
        i32::from(self.axis)
    }

    pub fn moved(&mut self, time: i64, x: f32, y: f32) {
        self.classify(x, y);
        // Coalesced positions can share a millisecond. Use the accumulated
        // motion on the next sample instead of dividing by a tiny interval.
        if time - self.time >= 3 {
            self.update(time, x, y);
        }
    }

    fn update(&mut self, time: i64, x: f32, y: f32) {
        let dt = time - self.time;
        let dy = y - self.y;
        let dx = x - self.x;
        let previous = self.velocity;
        (self.time, self.x, self.y, self.velocity) = (time, x, y, 0.);
        if self.axis != 1 || dt > 90 || dx.abs() > dy.abs() * 1.4 {
            return;
        }
        // Short, fast flicks may exceed 2.6 logical px/ms. Bound outliers,
        // but do not flatten most of a deliberate fast swipe to one speed.
        let v = (dy / dt as f32).clamp(-4.2, 4.2);
        // Never carry momentum from the opposite direction into a reversal.
        let keep = if previous * v < 0. {
            0.
        } else {
            // Event-time filter: 4/8/16 ms batches agree at equal time.
            (-((dt as f32) / 18.)).exp()
        };
        self.velocity = previous * keep + v * (1. - keep);
    }

    /// Android can deliver the final real motion in ACTION_UP, not ACTION_MOVE.
    /// Include that segment, even when it falls in the final 1–2 ms bucket.
    /// Ignore tiny jitter and isolated points after a hold instead of inventing a fling.
    pub fn finish(&mut self, time: i64, x: f32, y: f32) -> f32 {
        self.classify(x, y);
        if (1..=42).contains(&(time - self.time))
            && (y - self.y).abs().max((x - self.x).abs()) >= 1.5
        {
            self.update(time, x, y);
        }
        self.release(time)
    }

    fn release(&self, time: i64) -> f32 {
        if self.axis != 1 {
            return 0.;
        }
        let weight = ((85 - (time - self.time)) as f32 / 60.).clamp(0., 1.);
        self.velocity * weight
    }
}

/// Duration of the mobile ease-out in ms. With travel = v*T/3 and
/// p(t) = 1 - (1-t/T)^3, the first velocity is exactly the release
/// velocity and the last is zero. Fast flicks dissipate over more distance
/// without amplifying the live drag or starting another animation clock.
pub fn coast_ms(speed: f32) -> i32 {
    let v = speed.abs().min(4.2);
    if v <= 0.05 {
        return 0;
    }
    (3. * (245. + 315. * v / (0.9 + v))).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reversal_and_hold() {
        let mut s = Speed::default();
        s.down(100, 0., 0.);
        s.moved(116, 0., 40.);
        s.moved(132, 0., 80.);
        assert!(s.release(135) > 1.);
        s.moved(148, 0., 70.);
        assert!(s.release(150) < 0.);
        assert_eq!(s.release(240), 0.);
    }
    #[test]
    fn horizontal_and_new_touch() {
        let mut s = Speed::default();
        s.down(0, 0., 0.);
        s.moved(10, 0., 40.);
        s.moved(20, 50., 42.);
        assert_eq!(s.release(21), 0.);
        s.moved(30, 50., 70.);
        s.down(33, 40., 50.);
        assert_eq!(s.release(34), 0.);
    }
    #[test]
    fn horizontal_origin_cannot_turn_into_a_vertical_fling() {
        let mut s = Speed::default();
        s.down(100, 0., 0.);
        s.moved(108, 24., 3.);
        s.moved(116, 35., 7.);
        s.moved(124, 35., 27.);
        assert_eq!(s.axis(), 2);
        assert_eq!(s.finish(128, 35., 43.), 0.);
        s.down(140, 80., 110.);
        assert_eq!(s.axis(), 0);
        s.moved(148, 80., 97.);
        s.moved(156, 80., 80.);
        assert_eq!(s.axis(), 1);
        assert!(s.finish(160, 80., 74.) < -1.);
    }

    #[test]
    fn fast_native_samples_track_a_reversal() {
        let mut s = Speed::default();
        s.down(100, 0., 0.);
        for t in (104..=140).step_by(4) {
            s.moved(t, 0., (t - 100) as f32 * 2.);
        }
        assert!(s.release(141) > 1.4);
        s.moved(144, 0., 68.);
        assert!(s.release(145) < 0.);
        assert_eq!(s.release(230), 0.);
    }
    #[test]
    fn same_finger_motion_agrees_across_sample_rates() {
        for step in [4, 8, 16] {
            let mut s = Speed::default();
            s.down(0, 0., 0.);
            for t in (step..=96).step_by(step as usize) {
                s.moved(t, 0., t as f32 * 3.2);
            }
            assert!((s.release(97) - 3.2 * (1. - (-96.0_f32 / 18.).exp())).abs() < 0.002);
        }
    }

    #[test]
    fn fast_flicks_coast_farther_without_velocity_boost_or_an_idle_tail() {
        assert_eq!(coast_ms(0.05), 0);
        let mut previous_time = 0;
        for v in [0.1_f32, 0.5, 1., 2., 4.2] {
            let duration = coast_ms(v) as f32;
            assert_eq!(coast_ms(v), coast_ms(-v));
            assert!(coast_ms(v) > previous_time && duration <= 1600.);
            let distance = v * duration / 3.;
            let position = |ms: f32| distance * (1. - (1. - ms / duration).powi(3));
            assert!((position(1.) - v).abs() < 0.01);
            assert!(position(duration) - position(duration - 1.) < 0.01);
            previous_time = coast_ms(v);
        }
        assert_eq!(coast_ms(100.), coast_ms(4.2));
    }

    #[test]
    fn action_up_keeps_a_fast_final_segment() {
        let mut s = Speed::default();
        s.down(100, 0., 0.);
        s.moved(116, 0., -9.);
        s.moved(133, 0., -9.);
        s.moved(150, 0., -10.);
        let before = s.release(152);
        let after = s.finish(152, 0., -24.);
        assert!(after < before - 0.4);
        assert!(coast_ms(after) > coast_ms(before));

        // A genuine pause followed by touch-up jitter is not a swipe.
        assert_eq!(s.finish(243, 0., -25.), 0.);
    }

    #[test]
    fn action_up_respects_axis_and_stationary_release() {
        let mut vertical = Speed::default();
        vertical.down(0, 0., 0.);
        vertical.moved(16, 0., 25.);
        assert_eq!(vertical.finish(18, 0., 25.75), vertical.release(18));
        assert_eq!(vertical.finish(20, 12., 27.), 0.);
    }

    #[test]
    fn coalesced_samples() {
        let mut s = Speed::default();
        s.down(0, 0., 0.);
        s.moved(2, 0., 10.);
        s.moved(12, 0., 12.);
        assert!((s.release(13) - (1. - (-12.0_f32 / 18.).exp())).abs() < 0.001);
    }
}
