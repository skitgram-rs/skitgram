//! Offscreen PNG of the synthetic lab scene, without account, network or TDLib.
//! Usage: ui_shot <out.png> [compact|wide] [graphics level 0..2]
use skitgram_core::{
    telegram::live::{bind, lab},
    MainWindow, Telegram,
};
use slint::{
    platform::{
        self,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        Platform, WindowAdapter,
    },
    ComponentHandle, Rgb8Pixel, SharedPixelBuffer,
};
use std::{cell::Cell, rc::Rc, time::Duration};
struct Backend {
    ms: Rc<Cell<u64>>,
    window: Rc<MinimalSoftwareWindow>,
}
impl Platform for Backend {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }
    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(self.ms.get())
    }
}
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let out = &args[0];
    let compact = args.get(1).map_or(true, |s| s == "compact");
    let level: i32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(-1);
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let ms = Rc::new(Cell::new(10));
    platform::set_platform(Box::new(Backend { window: window.clone(), ms: ms.clone() })).unwrap();
    let ui = MainWindow::new().unwrap();
    let _session = bind(&ui, None);
    ui.show().unwrap();
    ui.global::<skitgram_core::Metrics>().set_mobile(compact);
    let (width, height, scale) = if compact { (1179, 2556, 3.) } else { (1600, 1000, 1.25) };
    ui.window()
        .dispatch_event(platform::WindowEvent::ScaleFactorChanged { scale_factor: scale });
    ui.window().set_size(slint::PhysicalSize::new(width, height));
    if level >= 0 {
        lab::set_graphics(&ui, level);
    }
    let g = ui.global::<Telegram>();
    g.set_opened(true);
    g.set_ready(true);
    g.set_tab(0);
    g.set_read_enabled(false);
    let _feed = lab::showcase(&ui);
    if std::env::var_os("SHOT_LIST").is_some() {
        g.set_selected(0);
    }
    if std::env::var_os("SHOT_SETTINGS").is_some() {
        g.set_selected(0);
        g.set_tab(2);
        g.set_section(0);
        g.set_section_name("Оформление".into());
    }
    let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(width, height);
    // SHOT_DRAG="x0,y,x1": press at (x0,y) in logical px, drag to x1, keep holding.
    let drag: Option<Vec<f32>> = std::env::var("SHOT_DRAG")
        .ok()
        .map(|s| s.split(',').map(|v| v.parse().unwrap()).collect());
    let tick = |n: usize| {
        for _ in 0..n {
            ms.set(ms.get() + 16);
            platform::update_timers_and_animations();
        }
    };
    if let Some(d) = &drag {
        use platform::{PointerEventButton, WindowEvent};
        tick(60);
        let at = |x: f32| slint::LogicalPosition::new(x, d[1]);
        ui.window().dispatch_event(WindowEvent::PointerPressed { position: at(d[0]), button: PointerEventButton::Left });
        for i in 1..=12 {
            ui.window().dispatch_event(WindowEvent::PointerMoved { position: at(d[0] + (d[2] - d[0]) * i as f32 / 12.) });
            tick(2);
        }
        if std::env::var_os("SHOT_RELEASE").is_some() {
            ui.window().dispatch_event(WindowEvent::PointerReleased { position: at(d[2]), button: PointerEventButton::Left });
            let wait: usize = std::env::var("SHOT_RELEASE").unwrap().parse().unwrap_or(4);
            tick(wait);
        }
        window.request_redraw();
        window.draw_if_needed(|r| {
            let _ = r.render(pixels.make_mut_slice(), width as usize);
        });
    }
    for _ in 0..if drag.is_some() { 0 } else { 90 } {
        ms.set(ms.get() + 16);
        platform::update_timers_and_animations();
        window.request_redraw();
        window.draw_if_needed(|r| {
            let _ = r.render(pixels.make_mut_slice(), width as usize);
        });
    }
    let file = std::fs::File::create(out).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(pixels.as_bytes()).unwrap();
    ui.hide().unwrap();
}
