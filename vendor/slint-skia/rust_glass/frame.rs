//! A rolling, frame-local strip for adjacent controls over a scrolling list.
//! All images are GPU images. Nothing here survives presenting the frame.
use skia_safe::{
    AlphaType, BlendMode, Canvas, ColorType, Data, FilterMode, IRect, Image, ImageInfo, Matrix,
    MipmapMode, Paint, RuntimeEffect, SamplingOptions, Shader, Surface, TileMode,
};

thread_local! {
    static REDUCE: Option<RuntimeEffect> = compile(include_str!("reduce.sksl"));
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
        let info = ImageInfo::new(
            ((bounds.width() + 3) / 4, (bounds.height() + 3) / 4),
            ColorType::RGBA8888,
            AlphaType::Premul,
            None,
        );
        let mut small = canvas.new_surface(&info, None)?;
        let shader = REDUCE.with(|effect| {
            effect
                .as_ref()?
                .make_shader(Data::new_empty(), &[linear(&image)?.into()], None)
        })?;
        let mut paint = Paint::default();
        paint.set_blend_mode(BlendMode::Src).set_shader(shader);
        small.canvas().draw_paint(&paint);
        // The same Gaussian at 1/16 the area, including settled frames.
        let mut blurred = canvas.new_surface(&info, None)?;
        let mut paint = Paint::default();
        let small_sigma = (sigma * 0.25).max(0.5);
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
    ) -> Option<()> {
        let matrix = canvas.local_to_device_as_3x3();
        if !matrix.is_translate() {
            return None;
        }
        let size = canvas.base_layer_size();
        let b = shape.bounds();
        let tx = matrix.translate_x();
        let ty = matrix.translate_y();
        let halo = (material.map_or(0., |m| m.refraction) + 2. * sigma).ceil() as i32;
        let area = IRect::new(
            (tx + b.left).floor() as i32 - halo,
            (ty + b.top).floor() as i32 - halo,
            (tx + b.right).ceil() as i32 + halo,
            (ty + b.bottom).ceil() as i32 + halo,
        );
        let screen = IRect::from_size(size);
        let needed = IRect::intersect(&area, &screen)?;
        if self
            .strip
            .as_ref()
            .is_none_or(|s| s.sigma != sigma || !s.bounds.contains_no_empty_check(&needed))
        {
            // The search field sits just below the first row. Keep the
            // sampling grid fixed to screen pixels as a button moves.
            let extra = if needed.top < size.height / 2 {
                (62. * scale) as i32
            } else {
                0
            };
            let bounds = IRect::new(
                0,
                needed.top & !3,
                size.width,
                ((needed.bottom + extra + 3) & !3).min(size.height),
            );
            if i64::from(bounds.width()) * i64::from(bounds.height()) > 1_200_000 {
                return None;
            }
            self.strip = Some(Strip::capture(canvas, &mut self.source, bounds, sigma)?);
        }
        let strip = self.strip.as_ref()?;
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
                0.25,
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
            // Skia inverts this local matrix to sample (p + offset) / 4.
            let mut local = Matrix::translate((-offset.0, -offset.1));
            local.pre_scale((4., 4.), None);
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
