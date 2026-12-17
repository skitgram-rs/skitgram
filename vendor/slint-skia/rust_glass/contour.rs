//! A glass control has one outline in local physical pixels. Reuse it for
//! backdrop clipping, the tint, the rim and the moving backdrop shader.
use std::cell::RefCell;
use std::collections::VecDeque;

use super::geometry::{Vec2, vec2};
use super::material::Corner;
use skia_safe::{Canvas, Paint, Path, PathBuilder, RRect, Rect};

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Curve {
    pub(crate) rx: f32,
    pub(crate) ry: f32,
    pub(crate) power: f32,
}

impl Curve {
    fn resolve(size: Vec2, radius: f32) -> Self {
        let half = size.x.min(size.y) * 0.5;
        let (extent, n) = Corner::Radius(radius).resolve(size);
        let (cap, cap_n) = Corner::Capsule.resolve(size);
        // Keep the longer shoulder of a capsule when there is too little
        // height for a full continuous corner, e.g. a one-line composer.
        // Fade it out as the field grows. Double the upstream departure
        // from a circle for a more visible transition on small controls.
        let shoulder = 2. * (1. - (n - 2.) / 0.83).clamp(0., 1.);
        let reach = (extent + (cap - Vec2::splat(half)) * shoulder).min(size * 0.5);
        Self {
            rx: reach.x,
            ry: reach.y,
            power: n + (cap_n - 2.) * shoulder,
        }
    }

    pub(crate) fn uniforms(&self, divisor: f32) -> [f32; 3] {
        [self.rx / divisor, self.ry / divisor, self.power]
    }

    // One eighth of the unit superellipse, from the top to the diagonal.
    // The first three points are collinear (zero curvature at the join).
    // The last control is fixed by the diagonal tangent. The linear fit
    // of the remaining control is for the range 2..=2.83 only.
    fn controls(self) -> [f32; 3] {
        let k = 0.5_f32.powf(1. / self.power);
        [0.063 + 0.214 * (self.power - 2.), 2. * k - 1., k]
    }

    fn path(self, rect: Rect) -> Path {
        let [a, b, k] = self.controls();
        let mut path = PathBuilder::new();
        let Self { rx, ry, .. } = self;
        // Walk clockwise. Each corner has two perpendicular basis vectors
        // from its centre to the initial and final points on the contour.
        let l = rect.left + rx;
        let r = rect.right - rx;
        let t = rect.top + ry;
        let d = rect.bottom - ry;
        path.move_to((l, rect.top));
        for (c, u, v) in [
            (vec2(r, t), vec2(0., -ry), vec2(rx, 0.)),
            (vec2(r, d), vec2(rx, 0.), vec2(0., ry)),
            (vec2(l, d), vec2(0., ry), vec2(-rx, 0.)),
            (vec2(l, t), vec2(-rx, 0.), vec2(0., -ry)),
        ] {
            let at = |s, t| {
                let p = c + u * s + v * t;
                (p.x, p.y)
            };
            path.line_to(at(1., 0.))
                .cubic_to(at(1., a), at(1., b), at(k, k))
                .cubic_to(at(b, 1.), at(a, 1.), at(0., 1.));
        }
        path.close().detach(None)
    }
}

// Bounded, per render thread. A control can move every frame but the path
// is local to the item. Sharing the same SkPath also preserves Skia's cache.
thread_local! {
    static PATHS: RefCell<VecDeque<(Rect, Curve, Path)>> = const { RefCell::new(VecDeque::new()) };
}

pub(crate) struct Outline {
    pub(crate) curve: Curve,
    rect: RRect,
    path: Option<Path>,
}

impl Outline {
    pub(crate) fn new(rect: RRect, continuous: bool, inset: f32) -> Self {
        let bounds = *rect.rect();
        let radius = rect.radii(skia_safe::rrect::Corner::UpperLeft).x;
        let mut curve = Curve {
            rx: radius,
            ry: radius,
            power: 2.,
        };
        let mut path = None;
        if continuous && radius > inset {
            let mut c = Curve::resolve(vec2(bounds.width(), bounds.height()), radius);
            if c.power > 2.0001 {
                c.rx -= inset;
                c.ry -= inset;
                curve = c;
                let b = bounds.with_inset((inset, inset));
                path = Some(PATHS.with(|paths| {
                    let mut paths = paths.borrow_mut();
                    if let Some((_, _, path)) =
                        paths.iter().find(|(r, key, _)| *r == b && *key == c)
                    {
                        return path.clone();
                    }
                    let path = c.path(b);
                    if paths.len() == 48 {
                        paths.pop_back();
                    }
                    paths.push_front((b, c, path.clone()));
                    path
                }));
            }
        }
        let rect = if inset > 0. {
            rect.with_inset((inset, inset))
        } else {
            rect
        };
        Self { curve, rect, path }
    }

    pub(crate) fn bounds(&self) -> &Rect {
        self.rect.rect()
    }

    pub(crate) fn draw(&self, canvas: &Canvas, paint: &Paint) {
        if let Some(path) = &self.path {
            canvas.draw_path(path, paint);
        } else {
            canvas.draw_rrect(self.rect, paint);
        }
    }

    pub(crate) fn clip(&self, canvas: &Canvas) {
        if let Some(path) = &self.path {
            canvas.clip_path(path, None, true);
        } else {
            canvas.clip_rrect(self.rect, None, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_preserves_circles_and_extends_long_shoulders() {
        let circle = RRect::new_rect_xy(Rect::from_wh(44., 44.), 22., 22.);
        assert!(Outline::new(circle, true, 0.).path.is_none());
        let pill = RRect::new_rect_xy(Rect::from_wh(248., 40.), 20., 20.);
        let outer = Outline::new(pill, true, 0.);
        let rim = Outline::new(pill, true, 0.5);
        assert!(outer.path.is_some() && rim.path.is_some());
        assert!(Outline::new(pill, false, 0.).path.is_none());
        assert!(outer.curve.rx > outer.curve.ry);
        assert_eq!(outer.curve.ry, 20.);
        assert_eq!(rim.curve.rx + 0.5, outer.curve.rx);
        assert_eq!(rim.curve.ry + 0.5, outer.curve.ry);
        assert_eq!(rim.curve.power, outer.curve.power);
        let [x, y, n] = outer.curve.uniforms(4.);
        assert_eq!([4. * x, 4. * y, n], outer.curve.uniforms(1.));
    }

    #[test]
    fn composer_grows_without_a_shape_jump() {
        let mut last = Curve::resolve(vec2(250., 40.), 20.);
        for step in 1..900 {
            let h = 40. + 0.1 * step as f32;
            let c = Curve::resolve(vec2(250., h), 25_f32.min(h / 2.));
            assert!(c.rx <= 125. && c.ry <= h * 0.5 + 0.0001);
            assert!((c.rx - last.rx).abs() < 0.1 && (c.ry - last.ry).abs() < 0.1);
            assert!((c.power - last.power).abs() < 0.005);
            last = c;
        }
    }

    #[test]
    fn bezier_mask_tracks_the_superellipse_used_by_the_shader() {
        for step in 0..=100 {
            let power = 2. + step as f32 * 0.0083;
            let [a, b, k] = Curve {
                rx: 1.,
                ry: 1.,
                power,
            }
            .controls();
            for i in 0..=100 {
                let t = i as f32 * 0.01;
                let u = 1. - t;
                let x = 3. * u * u * t * a + 3. * u * t * t * b + t * t * t * k;
                let y = 1. + t * t * t * (k - 1.);
                let distance = (x.powf(power) + y.powf(power)).powf(1. / power);
                assert!((distance - 1.).abs() < 0.0003);
            }
        }
    }
}
