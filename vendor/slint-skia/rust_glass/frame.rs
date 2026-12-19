//! A rolling, frame-local strip for adjacent controls over a scrolling list.
//! All images are GPU images. Nothing here survives presenting the frame.
use skia_safe::{
    AlphaType, BlendMode, Canvas, ColorType, Data, FilterMode, IRect, ISize, Image, ImageInfo, Matrix,
    MipmapMode, Paint, RuntimeEffect, SamplingOptions, Shader, Surface, TileMode,
};

thread_local! {
    static REDUCE: Option<RuntimeEffect> = compile(include_str!("reduce.sksl"));
    static WIDE: Option<RuntimeEffect> = compile(include_str!("reduce_wide.sksl"));
    static GLASS: Option<RuntimeEffect> = compile(concat!(
        include_str!("bevel.sksl"), include_str!("sample.sksl")
    ));
}

fn compile(src: &str) -> Option<RuntimeEffect> {
    RuntimeEffect::make_for_shader(src, None)
        .map_err(|e| eprintln!("Glass pass unavailable: {e}"))
        .ok()
}

fn linear(image: &Image) -> Option<Shader> {
    image.to_shader(
        (TileMode::Clamp, TileMode::Clamp),
        SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
        None,
    )
}

// Sigma is in physical pixels. Frost that hides text can use an 8x8
// footprint from a minimum of three reduced pixels per sigma. This cuts the
// number of pixels entering the mobile Gaussian to a quarter of the 4x4
// grid; it keeps the on-screen radius and never changes during a gesture.
fn sample_step(sigma: f32) -> i32 {
    if sigma >= 24. {
        8
    } else {
        4
    }
}

// Reduce only the Android Gaussian, not the sampling-grid budget, shape
// geometry or refracting rim. Desktop and unblurred matte are unchanged.
pub(super) fn screen_sigma(profile_sigma: f32, android: bool) -> f32 {
    if android { profile_sigma * 0.5 } else { profile_sigma }
}

// Shared app bars capture a stable width for neighbours; standalone panels
// only copy pixels participating in the current material, including its halo.
fn capture_bounds(needed: IRect, size: ISize, step: i32, extra_below: i32, share: bool) -> Option<IRect> {
    let aligned_up = |v| (v + step - 1) & -step;
    let (left, right) = if share {
        (0, size.width)
    } else {
        (needed.left & -step, aligned_up(needed.right).min(size.width))
    };
    let top = needed.top & -step;
    let limit = top + (1_200_000 / (right - left) / step) * step;
    if needed.bottom > limit {
        return None;
    }
    let bottom = aligned_up(needed.bottom + extra_below).min(limit).min(size.height);
    Some(IRect::new(left, top, right, bottom))
}

struct Strip {
    bounds: IRect,
    sigma: f32,
    background: Shader,
}

impl Strip {
    fn capture(canvas: &Canvas, source: &mut Surface, bounds: IRect, sigma: f32) -> Option<Self> {
        // Snapshot only the affected rows, including a halo for the lens.
        // On GL this is a framebuffer copy, never readPixels.
        let image = source.image_snapshot_with_bounds(bounds)?;
        if !image.is_texture_backed() {
            return None;
        }
        let step = sample_step(sigma);
        let info = ImageInfo::new(
            (
                (bounds.width() + step - 1) / step,
                (bounds.height() + step - 1) / step,
            ),
            ColorType::RGBA8888,
            AlphaType::Premul,
            None,
        );
        let mut small = canvas.new_surface(&info, None)?;
        let reduce = if step == 8 { &WIDE } else { &REDUCE };
        let shader = reduce.with(|effect| {
            effect
                .as_ref()?
                .make_shader(Data::new_empty(), &[linear(&image)?.into()], None)
        })?;
        let mut paint = Paint::default();
        paint.set_blend_mode(BlendMode::Src).set_shader(shader);
        small.canvas().draw_paint(&paint);
        // Keep the Gaussian radius fixed in display pixels on either grid.
        let mut blurred = canvas.new_surface(&info, None)?;
        let mut paint = Paint::default();
        let small_sigma = (screen_sigma(sigma, cfg!(target_os = "android")) / step as f32).max(0.5);
        let filter = skia_safe::image_filters::blur(
            (small_sigma, small_sigma),
            TileMode::Clamp,
            None,
            None,
        )?;
        paint
            .set_blend_mode(BlendMode::Src)
            .set_image_filter(filter);
        blurred
            .canvas()
            .draw_image(&small.image_snapshot(), (0., 0.), Some(&paint));
        let background = linear(&blurred.image_snapshot())?;
        #[cfg(feature = "glass-lab")]
        crate::glass_lab::capture();
        Some(Self {
            bounds,
            sigma,
            background,
        })
    }
}

/// One per root render, never shared with opacity layers or cached subtrees.
pub(crate) struct Frame {
    source: Surface,
    strip: Option<Strip>,
}

impl Frame {
    pub fn new(source: Surface) -> Self {
        Self {
            source,
            strip: None,
        }
    }

    pub fn draw(
        &mut self,
        canvas: &Canvas,
        shape: &super::rust_glass::contour::Outline,
        scale: f32,
        sigma: f32,
        material: Option<&super::rust_glass::material::Material>,
        alpha: f32,
        share: bool,
    ) -> Option<()> {
        let matrix = canvas.local_to_device_as_3x3();
        if !matrix.is_translate() {
            return None;
        }
        let size = canvas.base_layer_size();
        let b = shape.bounds();
        let tx = matrix.translate_x();
        let ty = matrix.translate_y();
        let radius = screen_sigma(sigma, cfg!(target_os = "android"));
        let halo = (material.map_or(0., |m| m.refraction) + 2. * radius).ceil() as i32;
        let area = IRect::new(
            (tx + b.left).floor() as i32 - halo,
            (ty + b.top).floor() as i32 - halo,
            (tx + b.right).ceil() as i32 + halo,
            (ty + b.bottom).ceil() as i32 + halo,
        );
        let screen = IRect::from_size(size);
        let needed = IRect::intersect(&area, &screen)?;
        let local;
        let strip = if share {
            if self.strip.as_ref().is_none_or(|s| s.sigma != sigma || !s.bounds.contains_no_empty_check(&needed)) {
                let extra = if needed.top < size.height / 2 { (62. * scale) as i32 } else { 0 };
                let bounds = capture_bounds(needed, size, sample_step(sigma), extra, true)?;
                self.strip = Some(Strip::capture(canvas, &mut self.source, bounds, sigma)?);
            }
            self.strip.as_ref()?
        } else {
            // Sheets can overlap controls and must take a fresh snapshot of
            // their own region, never the older strip for a toolbar. Once
            // this layer is drawn, the old bar sampling may be stale too.
            self.strip = None;
            let bounds = capture_bounds(needed, size, sample_step(sigma), 0, false)?;
            local = Strip::capture(canvas, &mut self.source, bounds, sigma)?;
            &local
        };
        let step = sample_step(strip.sigma) as f32;
        let offset = (tx - strip.bounds.left as f32, ty - strip.bounds.top as f32);
        let shader = if let Some(material) = material {
            let [rx, ry, power] = shape.curve.uniforms(1.);
            // Four float4 uniforms, in the order declared in sample.sksl.
            let bytes = [
                b.left,
                b.top,
                b.right,
                b.bottom,
                material.depth.max(0.5),
                material.outer_depth.max(0.5),
                material.outer_refraction / material.refraction,
                0.,
                offset.0,
                offset.1,
                material.refraction,
                1. / step,
                rx,
                ry,
                power,
                0.,
            ]
            .map(f32::to_ne_bytes);
            GLASS.with(|effect| {
                let effect = effect.as_ref()?;
                if effect.uniform_size() != bytes.as_flattened().len() {
                    return None;
                }
                effect.make_shader(
                    Data::new_copy(bytes.as_flattened()),
                    &[strip.background.clone().into()],
                    None::<&Matrix>,
                )
            })?
        } else {
            // Plain frost samples the same grid without a displacement shader.
            // Skia inverts this local matrix to sample (p + offset) / step.
            let mut local = Matrix::translate((-offset.0, -offset.1));
            local.pre_scale((step, step), None);
            strip.background.with_local_matrix(&local)
        };
        let mut paint = Paint::default();
        paint
            .set_anti_alias(true)
            .set_alpha_f(alpha)
            .set_shader(shader);
        shape.draw(canvas, &paint);
        #[cfg(feature = "glass-lab")]
        crate::glass_lab::draw();
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_halves_the_gaussian_without_growing_its_sampling_buffers() {
        for (profile, step) in [(12., 4), (14., 4), (36., 8), (42., 8)] {
            assert_eq!(screen_sigma(profile, false), profile);
            assert_eq!(screen_sigma(profile, true), profile / 2.);
            assert_eq!(sample_step(profile), step);
        }
    }

    #[test]
    fn standalone_bounds_snap_only_the_needed_region() {
        let size = ISize::new(1080, 2372);
        let needed = IRect::new(245, 843, 820, 1195);
        let local = capture_bounds(needed, size, 8, 0, false).unwrap();
        assert_eq!(local, IRect::new(240, 840, 824, 1200));
        let shared = capture_bounds(needed, size, 8, 180, true).unwrap();
        assert_eq!(shared.left, 0);
        assert_eq!(shared.right, size.width);
        assert!(shared.contains_no_empty_check(&local));
        assert!(capture_bounds(IRect::from_size(size), size, 8, 0, false).is_none());
    }

    #[test]
    fn moving_highlights_keep_their_energy_on_both_grids() {
        use skia_safe::{surfaces, Color, Rect};
        GLASS.with(|shader| assert!(shader.is_some()));
        for (sigma, step, effect) in [(22., 4, &REDUCE), (36., 8, &WIDE)] {
            assert_eq!(sample_step(sigma), step);
            let mut input = surfaces::raster_n32_premul((step, step)).unwrap();
            let mut output = surfaces::raster_n32_premul((1, 1)).unwrap();
            let mut white = Paint::default();
            white.set_color(Color::WHITE);
            // Move one bright pixel across every possible offset. A sparse
            // sampler would drop some positions and exaggerate others.
            for y in 0..step {
                for x in 0..step {
                    input
                        .canvas()
                        .clear(Color::BLACK)
                        .draw_rect(Rect::from_xywh(x as f32, y as f32, 1., 1.), &white);
                    let source = linear(&input.image_snapshot()).unwrap();
                    let shader = effect.with(|e| {
                        e.as_ref()
                            .unwrap()
                            .make_shader(Data::new_empty(), &[source.into()], None)
                            .unwrap()
                    });
                    output
                        .canvas()
                        .draw_paint(Paint::default().set_shader(shader));
                    let color = output.peek_pixels().unwrap().get_color((0, 0));
                    assert_eq!(color.r() as i32, 256 / (step * step), "at {x},{y}");
                }
            }
        }
    }
}
