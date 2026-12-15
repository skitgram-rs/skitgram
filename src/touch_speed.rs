// Android may dispatch several samples in one render tick. Use event time.
#[derive(Default)]
pub struct Speed {
    x: f32,
    y: f32,
    time: i64,
    velocity: f32,
}

impl Speed {
    pub fn down(&mut self, time: i64, x: f32, y: f32) {
        *self = Self {
            x,
            y,
            time,
            velocity: 0.,
        };
    }

    pub fn moved(&mut self, time: i64, x: f32, y: f32) {
        let dt = time - self.time;
        if dt < 5 {
            return;
        }
        let dy = y - self.y;
        let dx = x - self.x;
        let previous = self.velocity;
        self.down(time, x, y);
        if dt > 90 || dx.abs() > dy.abs() * 1.4 {
            return;
        }
        let v = (dy / dt as f32).clamp(-2.6, 2.6);
        // Never carry momentum from the opposite direction into a reversal.
        let keep = if previous * v < 0. {
            0.
        } else {
            22. / (22. + dt as f32)
        };
        self.velocity = previous * keep + v * (1. - keep);
    }

    pub fn release(&self, time: i64) -> f32 {
        let weight = ((85 - (time - self.time)) as f32 / 60.).clamp(0., 1.);
        self.velocity * weight
    }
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
    fn coalesced_samples() {
        let mut s = Speed::default();
        s.down(0, 0., 0.);
        s.moved(2, 0., 10.);
        s.moved(12, 0., 12.);
        assert!((s.release(13) - 12. / 34.).abs() < 0.001);
    }
}
