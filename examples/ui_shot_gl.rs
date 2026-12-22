//! Same scene as ui_shot, drawn by the real desktop renderer (winit + Skia,
//! OpenGL) so gradients, rounded clips, paths and frosted glass look as on a
//! GPU. SLINT_BACKEND=winit-femtovg draws the old renderer without frost.
//! Run under a display, e.g. `xvfb-run -s "-screen 0 1700x2700x24"`.
//! Usage: ui_shot_gl <out.png> [compact|narrow|wide] [graphics level 0..2]
//! Env as in ui_shot: SHOT_LIST, SHOT_SETTINGS, SHOT_DRAG="x0,y0,x1[,y1]", SHOT_RELEASE.
//! SHOT_PEER shows a scrollable profile. SHOT_SWITCH=<tab> navigates at step 60.
//! Use SHOT_MOTION=1 to enable phone gestures even in a narrow desktop window.
//! SHOT_IME=1 simulates Android's keyboard opening (steps 60..75), staying
//! open, then closing (90..105). SHOT_AT chooses the frame for the snapshot.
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
    let keyboard = std::env::var_os("SHOT_IME").is_some();
    // SHOT_MOBILE: phone behaviour (taps, menus) in the narrow window.
    let compact = mode == "compact" || moving || keyboard || std::env::var_os("SHOT_MOBILE").is_some();
    let level: i32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(-1);
    skitgram_core::configure_text_fallbacks();
    let ui = MainWindow::new().unwrap();
    let _session = bind(&ui, None);
    ui.global::<skitgram_core::Metrics>().set_mobile(compact);
    // narrow: a phone-sized desktop window (no touch), as on Windows.
    let (width, height) = match mode {
        "compact" => (1179, 2556),
        "narrow" => (500, 1060),
        _ => (1600, 1000),
    };
    ui.window()
        .set_size(slint::PhysicalSize::new(width, height));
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
    let feed = Rc::new(std::cell::RefCell::new(lab::showcase(&ui)));
    if std::env::var_os("SHOT_LIST").is_some() {
        g.set_selected(0);
    }
    let tab = std::env::var("SHOT_TAB").ok().and_then(|s| s.parse().ok());
    let switch = std::env::var("SHOT_SWITCH")
        .ok()
        .and_then(|s| s.parse().ok());
    if tab.is_some() || switch.is_some() {
        g.set_selected(0);
        use slint::Model;
        let rows = g.get_rows();
        for index in [tab, switch].into_iter().flatten() {
            if index == 1 || index == 4 {
                let data = (0..60)
                    .map(|i| rows.row_data(i % rows.row_count()).unwrap())
                    .collect::<Vec<_>>();
                let entries = slint::ModelRc::new(slint::VecModel::from(data));
                if index == 1 {
                    g.set_calls(entries);
                } else {
                    g.set_contacts(entries);
                }
            }
        }
        if let Some(index) = tab {
            g.set_tab(index);
        }
    }
    if std::env::var_os("SHOT_SETTINGS").is_some() {
        g.set_selected(0);
        g.set_tab(2);
        // SHOT_SECTION=<n> opens another settings section.
        let section: i32 = std::env::var("SHOT_SECTION").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        g.set_section(section);
        g.set_section_name("Оформление".into());
    }
    let peer = std::env::var_os("SHOT_PEER").is_some();
    if peer {
        g.set_selected(11);
        g.set_title("Тестовый контакт".into());
        g.set_initials("Т".into());
        g.set_peer_open(true);
    }
    let drag: Option<Vec<f32>> = std::env::var("SHOT_DRAG")
        .ok()
        .map(|s| s.split(',').map(|v| v.parse().unwrap()).collect());
    // SHOT_TAP="x,y": a short tap (press, release 4 frames later), e.g. to open the message menu.
    let tap: Option<Vec<f32>> = std::env::var("SHOT_TAP")
        .ok()
        .map(|s| s.split(',').map(|v| v.parse().unwrap()).collect());
    let release: Option<u64> = std::env::var("SHOT_RELEASE")
        .ok()
        .map(|s| s.parse().unwrap_or(4));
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
            ui.global::<Telegram>().invoke_show_notice(Default::default());
        }
        // A desktop show/resize resets the safe area. Supply Android insets
        // after that initial layout, as the real window adapter would.
        if n == 9 && keyboard {
            i_slint_core::window::WindowInner::from_pub(w).set_window_item_safe_area(
                i_slint_core::lengths::LogicalEdges::new(40., 16., 0., 0.),
            );
        }
        if n == 9 && peer {
            use skitgram_core::{Tile, Vault};
            let v = ui.global::<Vault>();
            v.set_themed(true);
            v.set_premium(true);
            v.set_top(slint::Color::from_rgb_u8(135, 148, 158));
            v.set_bottom(slint::Color::from_rgb_u8(97, 112, 123));
            v.set_handle("@example".into());
            v.set_birthday("22 мая".into());
            v.set_bio("Пример описания с переносом строки в профиле.".into());
            v.set_channel("Канал".into());
            v.set_last_post("Новая публикация для проверки переноса строки".into());
            v.set_post_time("вт".into());
            v.set_song("Summer — Example".into());
            let heart =
                slint::Image::load_from_path(std::path::Path::new("ui/icons/heart.svg")).unwrap();
            let tile = Tile {
                pic: heart,
                ..Default::default()
            };
            v.set_gifts(slint::ModelRc::new(slint::VecModel::from(vec![
                tile.clone();
                16
            ])));
            v.set_stories(slint::ModelRc::new(slint::VecModel::from(vec![tile; 18])));
            v.set_loaded_stories(true);
            v.set_loaded_gifts(true);
            v.set_loaded_archive(true);
            use skitgram_core::Shelf;
            let shelf = |kind: i32, label: &str, count: i32| Shelf {
                kind,
                label: label.into(),
                count,
            };
            v.set_shelves(slint::ModelRc::new(slint::VecModel::from(vec![
                shelf(0, "Медиа", 128),
                shelf(1, "Файлы", 7),
                shelf(2, "Музыка", 3),
                shelf(3, "Голосовые", 24),
                shelf(4, "Ссылки", 15),
                shelf(6, "Группы", 2),
            ])));
        }
        // SHOT_SHELF=1: fill the open shelf at step 90, after a SHOT_TAP on its chip.
        if n == 90 && std::env::var_os("SHOT_SHELF").is_some() {
            use skitgram_core::{Entry, Tile, Vault};
            let v = ui.global::<Vault>();
            let heart =
                slint::Image::load_from_path(std::path::Path::new("ui/icons/heart.svg")).unwrap();
            v.set_media(slint::ModelRc::new(slint::VecModel::from(vec![
                Tile {
                    pic: heart,
                    ..Default::default()
                };
                9
            ])));
            let row = |t: &str, d: &str| Entry {
                key: t.into(),
                title: t.into(),
                detail: d.into(),
                ..Default::default()
            };
            v.set_entries(slint::ModelRc::new(slint::VecModel::from(vec![
                row("report-2026.pdf", "1.4 МБ · 12.12.2026"),
                row("Схема проекта.png", "820 КБ · 03.12.2026"),
                row("notes.txt", "4 КБ · 28.11.2026"),
            ])));
            v.set_loaded_media(true);
        }
        // SHOT_ARRIVE=1: an own message arrives at step 60, as after Send.
        if n == 60 && std::env::var_os("SHOT_ARRIVE").is_some() {
            feed.borrow_mut().arrive(&ui, "Новое сообщение после отправки");
        }
        // SHOT_BACK=gesture|button at step 60: Android Back (the gesture's
        // commit path) or the on-screen Back button's callback.
        if n == 60 {
            match std::env::var("SHOT_BACK").as_deref() {
                Ok("gesture") => { ui.invoke_commit_back(ui.get_app_back_layer()); }
                Ok("button") => ui.global::<Telegram>().invoke_back(),
                _ => {}
            }
        }
        if n == 60 {
            if let Some(tab) = switch {
                ui.global::<Telegram>().invoke_navigate(tab);
            }
        }
        if keyboard && ((60..=75).contains(&n) || (90..=105).contains(&n)) {
            let frame = if n < 90 { n - 59 } else { 105 - n };
            let size = w.size().to_logical(w.scale_factor());
            let h = size.height * 0.42 * frame as f32 / 16.;
            w.set_virtual_keyboard(
                slint::LogicalPosition::new(0., size.height - h),
                slint::LogicalSize::new(size.width, h),
                i_slint_core::InternalToken,
            );
        }
        if moving && n == 30 && !peer && switch.is_none() && !keyboard {
            w.dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(145., 290.),
                delta_x: 0.,
                delta_y: -245.,
            });
        }
        let settle = 60;
        // SHOT_AT=<steps> holds the window longer, e.g. to watch idle frames
        // with SLINT_DEBUG_PERFORMANCE=refresh_lazy,console.
        let hold: Option<u64> = std::env::var("SHOT_AT").ok().and_then(|s| s.parse().ok());
        let shot_at = if let Some(at) = hold {
            at
        } else {
            match (&drag, release) {
                _ if tap.is_some() => settle + 40,
                (None, _) if keyboard => 82,
                (None, _) => 90,
                (Some(_), None) => settle + 24 + 2,
                (Some(_), Some(r)) => settle + 24 + 1 + r,
            }
        };
        if let Some(t) = &tap {
            let at = slint::LogicalPosition::new(t[0], t[1]);
            if n == settle {
                w.dispatch_event(WindowEvent::PointerPressed { position: at, button: PointerEventButton::Left });
            } else if n == settle + 4 {
                w.dispatch_event(WindowEvent::PointerReleased { position: at, button: PointerEventButton::Left });
            }
        }
        if let Some(d) = &drag {
            let at = |t: f32| {
                slint::LogicalPosition::new(
                    d[0] + (d[2] - d[0]) * t,
                    d[1] + (d.get(3).copied().unwrap_or(d[1]) - d[1]) * t,
                )
            };
            if n == settle {
                w.dispatch_event(WindowEvent::PointerPressed {
                    position: at(0.),
                    button: PointerEventButton::Left,
                });
            } else if n > settle && n <= settle + 24 && (n - settle) % 2 == 0 {
                let i = (n - settle) / 2;
                w.dispatch_event(WindowEvent::PointerMoved {
                    position: at(i as f32 / 12.),
                });
            } else if release.is_some() && n == settle + 25 {
                w.dispatch_event(WindowEvent::PointerReleased {
                    position: at(1.),
                    button: PointerEventButton::Left,
                });
            }
        }
        if hold.is_none() || n < 5 {
            w.request_redraw();
        }
        if n == shot_at {
            let img = w.take_snapshot().expect("snapshot");
            let file = std::fs::File::create(&out).unwrap();
            let mut enc =
                png::Encoder::new(std::io::BufWriter::new(file), img.width(), img.height());
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()
                .unwrap()
                .write_image_data(img.as_bytes())
                .unwrap();
            let _ = slint::quit_event_loop();
        }
    });
    ui.run().unwrap();
}
