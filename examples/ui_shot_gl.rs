//! Same scene as ui_shot, drawn by the real desktop renderer (winit + Skia,
//! OpenGL) so gradients, rounded clips, paths and frosted glass look as on a
//! GPU. SLINT_BACKEND=winit-femtovg draws the old renderer without frost.
//! Run under a display, e.g. `xvfb-run -s "-screen 0 1700x2700x24"`.
//! Usage: ui_shot_gl <out.png> [compact|narrow|wide] [graphics level 0..2]
//! Env as in ui_shot: SHOT_LIST, SHOT_SETTINGS, SHOT_DRAG="x0,y,x1", SHOT_RELEASE.
use skitgram_core::{
    telegram::live::{bind, lab},
    MainWindow, Telegram,
};
use slint::{
    platform::{PointerEventButton, WindowEvent},
    ComponentHandle, Timer, TimerMode,
};
use std::{cell::Cell, rc::Rc, time::Duration};

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let out = args[0].clone();
    let mode = args.get(1).map_or("compact", |s| s.as_str());
    // Exercise the mobile glass path in a phone-sized desktop window.
    let moving = std::env::var_os("SHOT_MOTION").is_some();
    let compact = mode == "compact" || moving;
    let level: i32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(-1);
    let ui = MainWindow::new().unwrap();
    let _session = bind(&ui, None);
    ui.global::<skitgram_core::Metrics>().set_mobile(compact);
    // narrow: a phone-sized desktop window (no touch), as on Windows.
    let (width, height) = match mode { "compact" => (1179, 2556), "narrow" => (500, 1060), _ => (1600, 1000) };
    ui.window().set_size(slint::PhysicalSize::new(width, height));
    if level >= 0 {
        lab::set_graphics(&ui, level);
    }
    let frost = std::env::var("SLINT_BACKEND").map_or(true, |b| b.contains("skia"))
        && std::env::var("SHOT_FROST").map_or(true, |v| v != "0");
    ui.global::<skitgram_core::Graphics>().set_frost(frost);
    let g = ui.global::<Telegram>();
    g.set_opened(true);
    g.set_ready(true);
    g.set_tab(0);
    g.set_read_enabled(false);
    let _feed = lab::showcase(&ui);
    if std::env::var_os("SHOT_LIST").is_some() {
        g.set_selected(0);
    }
    if let Some(tab) = std::env::var("SHOT_TAB").ok().and_then(|s| s.parse().ok()) {
        g.set_selected(0);
        if tab == 1 || tab == 4 {
            use slint::Model;
            let data = (0..40).map(|i| g.get_rows().row_data(i % 12).unwrap()).collect::<Vec<_>>();
            let entries = slint::ModelRc::new(slint::VecModel::from(data));
            if tab == 1 { g.set_calls(entries); } else { g.set_contacts(entries); }
        }
        g.set_tab(tab);
    }
    if std::env::var_os("SHOT_SETTINGS").is_some() {
        g.set_selected(0);
        g.set_tab(2);
        g.set_section(0);
        g.set_section_name("Оформление".into());
    }
    let drag: Option<Vec<f32>> = std::env::var("SHOT_DRAG")
        .ok()
        .map(|s| s.split(',').map(|v| v.parse().unwrap()).collect());
    let release: Option<u64> = std::env::var("SHOT_RELEASE").ok().map(|s| s.parse().unwrap_or(4));
    // Steps of 16 ms: settle 60 frames, then 12 drag moves 2 frames apart,
    // then the optional release wait, then one snapshot.
    let step = Rc::new(Cell::new(0u64));
    let timer = Timer::default();
    let weak = ui.as_weak();
    timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
        let Some(ui) = weak.upgrade() else { return };
        let n = step.get();
        step.set(n + 1);
        let w = ui.window();
        if n < 5 {
            w.set_size(slint::PhysicalSize::new(width, height));
        }
        if n == 5 {
            ui.global::<Telegram>().set_notice(Default::default());
        }
        if moving && n >= 30 {
            ui.global::<skitgram_core::Graphics>().set_page_moving(true);
            if n == 30 {
                w.dispatch_event(WindowEvent::PointerScrolled {
                    position: slint::LogicalPosition::new(145., 290.),
                    delta_x: 0.,
                    delta_y: -245.,
                });
            }
        }
        let settle = 60;
        // SHOT_AT=<steps> holds the window longer, e.g. to watch idle frames
        // with SLINT_DEBUG_PERFORMANCE=refresh_lazy,console.
        let hold: Option<u64> = std::env::var("SHOT_AT").ok().and_then(|s| s.parse().ok());
        let shot_at = if let Some(at) = hold { at } else { match (&drag, release) {
            (None, _) => 90,
            (Some(_), None) => settle + 24 + 2,
            (Some(_), Some(r)) => settle + 24 + 1 + r,
        } };
        if let Some(d) = &drag {
            let at = |x: f32| slint::LogicalPosition::new(x, d[1]);
            if n == settle {
                w.dispatch_event(WindowEvent::PointerPressed { position: at(d[0]), button: PointerEventButton::Left });
            } else if n > settle && n <= settle + 24 && (n - settle) % 2 == 0 {
                let i = (n - settle) / 2;
                w.dispatch_event(WindowEvent::PointerMoved { position: at(d[0] + (d[2] - d[0]) * i as f32 / 12.) });
            } else if release.is_some() && n == settle + 25 {
                w.dispatch_event(WindowEvent::PointerReleased { position: at(d[2]), button: PointerEventButton::Left });
            }
        }
        if hold.is_none() || n < 5 {
            w.request_redraw();
        }
        if n == shot_at {
            let img = w.take_snapshot().expect("snapshot");
            let file = std::fs::File::create(&out).unwrap();
            let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.width(), img.height());
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(img.as_bytes()).unwrap();
            let _ = slint::quit_event_loop();
        }
    });
    ui.run().unwrap();
}
