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

    fn path(self, rect: Rect, top_only: bool) -> Path {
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
        for (i, (c, u, v)) in [
            (vec2(r, t), vec2(0., -ry), vec2(rx, 0.)),
            (vec2(r, d), vec2(rx, 0.), vec2(0., ry)),
            (vec2(l, d), vec2(0., ry), vec2(-rx, 0.)),
            (vec2(l, t), vec2(-rx, 0.), vec2(0., -ry)),
        ].into_iter().enumerate() {
            if top_only && (i == 1 || i == 2) {
                path.line_to((if i == 1 { rect.right } else { rect.left }, rect.bottom));
                continue;
            }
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
    static PATHS: RefCell<VecDeque<(Rect, Curve, bool, Path)>> = const { RefCell::new(VecDeque::new()) };
}

pub(crate) struct Outline {
    pub(crate) curve: Curve,
    rect: RRect,
    path: Option<Path>,
}

impl Outline {
    /// Ordinary near-square controls, unlike tagged glass, keep all intentional
    /// circles, pills, asymmetric corners and bars on Skia's native path.
    /// Two fade zones prevent a shape jump at a resize/animation boundary.
    pub(crate) fn control_strength(rect: &RRect) -> f32 {
        if !rect.is_simple() { return 0.; }
        let r = rect.radii(skia_safe::rrect::Corner::UpperLeft);
        let short = rect.width().min(rect.height());
        if short <= 0. || r.x <= 0. || r.x != r.y { return 0.; }
        let ratio = rect.width().max(rect.height()) / short;
        ((2. - ratio) * 4.).clamp(0., 1.)
            * ((0.5 - r.x / short) * 8.).clamp(0., 1.)
    }

    /// Matching, nonzero top radii with both bottom corners explicitly square
    /// opt in to a sheet outline. All other asymmetric controls stay native.
    pub(crate) fn top_sheet(rect: &RRect) -> bool {
        use skia_safe::rrect::Corner::*;
        let top = rect.radii(UpperLeft);
        let bl = rect.radii(LowerLeft);
        let br = rect.radii(LowerRight);
        top.x > 0. && top.x == top.y && top == rect.radii(UpperRight)
            && bl.x == 0. && bl.y == 0. && br.x == 0. && br.y == 0.
    }

    pub(crate) fn new(rect: RRect, continuous: bool, inset: f32) -> Self {
        Self::with_strength(rect, if continuous { 1. } else { 0. }, inset)
    }

    pub(crate) fn with_strength(rect: RRect, strength: f32, inset: f32) -> Self {
        let bounds = *rect.rect();
        let radius = rect.radii(skia_safe::rrect::Corner::UpperLeft).x;
        let top_only = Self::top_sheet(&rect);
        let mut curve = Curve {
            rx: radius,
            ry: radius,
            power: 2.,
        };
        let mut path = None;
        if strength > 0. && radius > inset {
            let mut c = Curve::resolve(vec2(bounds.width(), bounds.height()), radius);
            if strength < 1. {
                c.rx = radius + (c.rx - radius) * strength;
                c.ry = radius + (c.ry - radius) * strength;
                c.power = 2. + (c.power - 2.) * strength;
            }
            if c.power > 2.0001 {
                c.rx -= inset;
                c.ry -= inset;
                curve = c;
                let b = bounds.with_inset((inset, inset));
                path = Some(PATHS.with(|paths| {
                    let mut paths = paths.borrow_mut();
                    if let Some((_, _, _, path)) =
                        paths.iter().find(|(r, key, top, _)| *r == b && *key == c && *top == top_only)
                    {
                        return path.clone();
                    }
                    let path = c.path(b, top_only);
                    if paths.len() == 48 {
                        paths.pop_back();
                    }
                    paths.push_front((b, c, top_only, path.clone()));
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
    fn control_fill_and_clip_share_continuous_corners_but_not_for_circles_or_pills() {
        let r = |w, h, radius| RRect::new_rect_xy(Rect::from_wh(w, h), radius, radius);
        for shape in [r(44.,44.,22.), r(80.,40.,20.), r(60.,44.,22.), r(32.,32.,0.), r(160.,40.,8.)] {
            assert_eq!(Outline::control_strength(&shape), 0.);
        }
        let corners = [(4.,4.).into(), (1.,1.).into(), (4.,4.).into(), (4.,4.).into()];
        let asymmetric = RRect::new_rect_radii(Rect::from_wh(42.,42.), &corners);
        assert_eq!(Outline::control_strength(&asymmetric), 0.);
        let square = r(48.,48.,10.);
        let strength = Outline::control_strength(&square);
        assert_eq!(strength, 1.);
        let fill = Outline::with_strength(square, strength, 0.);
        let clip = Outline::with_strength(square, strength, 0.);
        assert!(fill.path.is_some());
        assert_eq!(fill.path, clip.path);
        let rim = Outline::with_strength(square, strength, 1.);
        assert_eq!(rim.curve.power, clip.curve.power);
        assert_eq!(rim.curve.rx + 1., fill.curve.rx);
        let at_edge = Outline::control_strength(&r(79.9,40.,9.));
        assert!(at_edge > 0. && at_edge < 0.02);
    }

    #[test]
    fn sheet_fill_and_clip_round_only_the_top() {
        let corners = [(24.,24.).into(), (24.,24.).into(), (0.,0.).into(), (0.,0.).into()];
        let rect = RRect::new_rect_radii(Rect::from_wh(360.,280.), &corners);
        assert!(Outline::top_sheet(&rect));
        let fill = Outline::new(rect, true, 0.);
        let clip = Outline::with_strength(rect, 1., 0.);
        assert_eq!(fill.path, clip.path);
        let path = clip.path.unwrap();
        assert!(!path.contains((1.,1.)) && !path.contains((359.,1.)));
        assert!(path.contains((1.,279.)) && path.contains((359.,279.)));
        let ordinary = RRect::new_rect_xy(Rect::from_wh(360.,280.), 24., 24.);
        let rounded = Outline::new(ordinary, true, 0.).path.unwrap();
        assert!(!rounded.contains((1.,279.)) && !rounded.contains((359.,279.)));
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
