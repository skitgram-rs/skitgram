//! Adapter for rust-glass shapes and materials. Upstream modules are kept
//! together so the Slint renderer needs neither a second GPU nor a wgpu surface.
#![allow(dead_code)]
mod color;
mod geometry;
pub(super) mod contour;
pub(super) mod material;

use material::Material;

pub(super) fn surface(curve: contour::Curve, scale: f32, preset: u8) -> Material {
    // Limit the bevel by the shorter curve axis, preserving a flat centre.
    let base = match preset {
        2 => Material::LENS,
        3 => Material::THICK,
        _ => Material::REGULAR,
    };
    let k = (curve.rx.min(curve.ry) * 0.46 / base.depth).min(scale).max(0.01);
    let mut m = base.scaled(k);
    // One backdrop sample per pixel, without the WGSL supersampling pass.
    // Limit the bend to avoid aliasing on narrow text and small circles.
    m.refraction *= 0.68;
    m.outer_refraction *= 0.68;
    m
}
