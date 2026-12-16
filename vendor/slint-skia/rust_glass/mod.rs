//! Adapter for rust-glass shapes and materials. Upstream modules are kept
//! together so the Slint renderer needs neither a second GPU nor a wgpu surface.
#![allow(dead_code)]
mod color;
mod geometry;
pub(super) mod material;

use geometry::{vec2, Rect};
use material::{Corner, GlassShape, Material};

pub(super) fn surface(bounds: &skia_safe::Rect, radius: f32, scale: f32, preset: u8) -> Material {
    let shape = GlassShape::new(
        Rect::from_min_size(
            vec2(bounds.left, bounds.top),
            vec2(bounds.width(), bounds.height()),
        ),
        Corner::Circular(radius),
    );
    let (radii, _) = shape.corner.resolve(shape.rect.size());
    // Keep Skia's exact circular clip. Scale the bevel down for small
    // controls and leave an undistorted centre for the icon or title.
    let base = match preset {
        2 => Material::LENS,
        3 => Material::THICK,
        _ => Material::REGULAR,
    };
    let k = (radii.x * 0.46 / base.depth).min(scale).max(0.01);
    let mut m = base.scaled(k);
    // One backdrop sample per pixel, without the WGSL supersampling pass.
    // Limit the bend to avoid aliasing on narrow text and small circles.
    m.refraction *= 0.68;
    m.outer_refraction *= 0.68;
    m
}
