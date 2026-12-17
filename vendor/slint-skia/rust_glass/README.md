# rust-glass for SkitGram

Upstream [MasterKPG/rust-glass](https://github.com/MasterKPG/rust-glass/tree/92ca11a5902f4804cac4dda4d287b0f44c18914d/crates/rust-glass/src), copyright 2026 Mohammad Amara. Distributed under the included MIT license.

- `color.rs`, `geometry.rs` and `material.rs` come from that revision. Only the two imports in material.rs are relative to this module.
- `lens.sksl` ports the two bevels from gpu/glass.wgsl to an RG displacement field. The shared and per-control shaders use the same superellipse normal and bevel. Slint still handles widget layout, input, animation, tint and rim light.
- `mod.rs` maps Slint surface tags to REGULAR (1), LENS (2) and THICK (3). Zero keeps the existing blur-only path. The smaller of the shape radius and screen scale limits the bevel. Selection lenses use a minimum blur sigma of one logical pixel.
- The adapter does not start a wgpu renderer or implement the upstream dispersion, supersampling, adaptive frame budget or scene compositor.

## Continuous glass

Bit 4 of the green marker channel opts a backdrop into continuous corners. A transparent border (0, 0, 167, 0) tags a matching fill. The same tag as a background marks a rim. A transparent border with blue 168 positions the radial highlight with normalized red and green coordinates. Non-Skia backends retain ordinary rounded controls.

The contour uses the radius and capsule parameters from rust-glass. It extends the shoulder on elongated controls and blends to the panel shape when a field grows vertically. The two cubic segments per quadrant approximate the shader's superellipse. Bit 3 selects a reduced backdrop on mobile. It stays set across scrolling, keyboard animation, page transitions and idle frames. Plain frost and regular liquid glass reuse a screen-aligned strip per frame when possible. The sampling grid is fixed and only the backdrop is downsampled. The renderer keeps up to 48 local paths per render thread, independent of screen position and message contents.

A shared strip uses a 4×4 box filter, or an 8×8 box filter for a blur sigma of at least 48 physical pixels. Each pass covers every source pixel. Both the Gaussian and the sampling coordinates use the same divisor, preserving the requested blur in screen space. The bevel and the foreground still use physical coordinates. Matte panels skip these passes entirely.

## Interaction ports

The shared GlassSpring and GlassThumb in ui/theme.slint adapt the underdamped branch of animation.rs, rubber band and press geometry from widgets/press.rs, and thumb tracking from widgets/thumb.rs, tab_bar.rs and segmented.rs at the same revision. Only the main tab bar uses the draggable thumb. Call and profile segments commit on a tap. The Slint animation clock supplies elapsed time. The thumb uses speed to stretch, and releases select by pointer location. The hit area and text layout stay fixed when the glass moves. No extra input layer is installed.

## Visual regression check

From the repository root in PowerShell, with the public demo prerequisites in place, run

```powershell
$env:SLINT_BACKEND = 'winit-skia'
$env:SHOT_LIST = '1'
cargo run --locked --example ui_shot_gl --features public-client,history-lab -- glass-list.png narrow 2
Remove-Item Env:SHOT_LIST
cargo run --locked --example ui_shot_gl --features public-client,history-lab -- glass-chat.png narrow 2
```

Compare with level 1 using the same DPI. Check that the middle stays undistorted, the rim bends the underlying rows, and the foreground title remains sharp. Check the console for shader errors. Repeat on an Android device before evaluating mobile frame time.
