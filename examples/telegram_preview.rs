//! Windows rendering smoke test. Uses only synthetic account data.
use skitgram_core::{
    ConnectionCaptionKind, ListItem, MainWindow, MessageItem, PresenceSubtitleKind,
    PresenceSubtitleView, PrivatePresenceKind, Telegram,
};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::time::Duration;

fn snapshot(ui: &MainWindow, name: &str) {
    let pixels = ui.window().take_snapshot().unwrap();
    let dir =
        std::env::var_os("SKITGRAM_PREVIEW").expect("Set SKITGRAM_PREVIEW to output directory");
    let file =
        std::fs::File::create(std::path::PathBuf::from(dir).join(format!("{name}.png"))).unwrap();
    let mut enc = png::Encoder::new(file, pixels.width(), pixels.height());
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .unwrap()
        .write_image_data(pixels.as_bytes())
        .unwrap();
}
fn synthetic_online_presence() -> PresenceSubtitleView {
    PresenceSubtitleView {
        kind: PresenceSubtitleKind::PrivateUser,
        private_kind: PrivatePresenceKind::Online,
        ..Default::default()
    }
}
fn motion(ui: &MainWindow) {
    for ms in [
        10, 85, 410, 485, 830, 910, 1240, 1310, 1395, 1690, 2100, 2255, 2540, 2710,
    ] {
        let w = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(ms), move || {
            let ui = w.unwrap();
            let g = ui.global::<Telegram>();
            match ms {
                10 | 410 => {
                    use slint::platform::{PointerEventButton, WindowEvent};
                    let size = ui.window().size().to_logical(ui.window().scale_factor());
                    let x = if ms == 10 { 0.875 } else { 0.625 };
                    let position =
                        slint::LogicalPosition::new(x * size.width.min(360.), size.height - 42.);
                    let button = PointerEventButton::Left;
                    ui.window()
                        .dispatch_event(WindowEvent::PointerPressed { position, button });
                    ui.window()
                        .dispatch_event(WindowEvent::PointerReleased { position, button });
                    assert_eq!(g.get_tab(), if ms == 10 { 2 } else { 0 });
                }
                85 => snapshot(&ui, "tab-mid"),
                485 => snapshot(&ui, "tab-return"),
                830 => {
                    g.set_selected(1);
                    g.set_title("Диалог".into());
                    g.set_messages(ModelRc::new(VecModel::from(vec![MessageItem {
                        text: "Проверка движения страницы".into(),
                        ..Default::default()
                    }])));
                }
                910 => snapshot(&ui, "push-mid"),
                1240 => {
                    snapshot(&ui, "push-end");
                    g.invoke_back();
                }
                1310 => snapshot(&ui, "pop-mid"),
                1395 => snapshot(&ui, "pop-half"),
                1690 => {
                    snapshot(&ui, "pop-end");
                    g.invoke_navigate(3);
                }
                2100 => {
                    let v = ui.global::<skitgram_core::Vault>();
                    v.set_profile_presence(synthetic_online_presence());
                    v.set_song("Летний день — Пример".into());
                    let gift = skitgram_core::Tile {
                        title: "Подарок".into(),
                        ..Default::default()
                    };
                    v.set_gifts(ModelRc::new(VecModel::from(vec![gift; 11])));
                    v.set_gift_count(11);
                    snapshot(&ui, "profile-hidden");
                    g.invoke_back();
                }
                2255 => snapshot(&ui, "profile-return"),
                2540 => {
                    use slint::platform::{PointerEventButton, WindowEvent};
                    snapshot(&ui, "profile-done");
                    let size = ui.window().size().to_logical(ui.window().scale_factor());
                    let position = slint::LogicalPosition::new(146., size.height - 42.);
                    ui.window().dispatch_event(WindowEvent::PointerPressed {
                        position,
                        button: PointerEventButton::Left,
                    });
                    ui.window().dispatch_event(WindowEvent::PointerMoved {
                        position: slint::LogicalPosition::new(185., size.height - 42.),
                    });
                }
                _ => {
                    snapshot(&ui, "lens");
                    use slint::platform::{PointerEventButton, WindowEvent};
                    let size = ui.window().size().to_logical(ui.window().scale_factor());
                    let position = slint::LogicalPosition::new(
                        size.width.min(360.) * 0.875,
                        size.height - 42.,
                    );
                    ui.window()
                        .dispatch_event(WindowEvent::PointerMoved { position });
                    ui.window().dispatch_event(WindowEvent::PointerReleased {
                        position,
                        button: PointerEventButton::Left,
                    });
                    assert_eq!(g.get_tab(), 2, "release after a fast drag");
                    g.invoke_navigate(4);
                    let weak = ui.as_weak();
                    slint::Timer::single_shot(Duration::from_millis(390), move || {
                        let ui = weak.unwrap();
                        let g = ui.global::<Telegram>();
                        snapshot(&ui, "contacts-ready");
                        g.invoke_navigate(1);
                        let weak = ui.as_weak();
                        slint::Timer::single_shot(Duration::from_millis(390), move || {
                            let ui = weak.unwrap();
                            let g = ui.global::<Telegram>();
                            snapshot(&ui, "calls-ready");
                            let size = ui.window().size().to_logical(ui.window().scale_factor());
                            let position = slint::LogicalPosition::new(size.width / 2. - 6., 30.);
                            let button = PointerEventButton::Left;
                            // A vertical drag that ends inside the same label and
                            // a slide across labels must both leave "All" selected.
                            for start in [
                                slint::LogicalPosition::new(position.x, position.y - 14.),
                                slint::LogicalPosition::new(position.x - 42., position.y),
                            ] {
                                ui.window().dispatch_event(WindowEvent::PointerPressed {
                                    position: start,
                                    button,
                                });
                                ui.window()
                                    .dispatch_event(WindowEvent::PointerMoved { position });
                                ui.window().dispatch_event(WindowEvent::PointerReleased {
                                    position,
                                    button,
                                });
                                assert!(!g.get_missed_only(), "segment changed during drag");
                            }
                            ui.window()
                                .dispatch_event(WindowEvent::PointerPressed { position, button });
                            ui.window()
                                .dispatch_event(WindowEvent::PointerReleased { position, button });
                            assert!(g.get_missed_only(), "right segment begins before center");
                            g.invoke_directory_action("new".into(), 0);
                            g.invoke_directory_action("select".into(), 0);
                            let weak = ui.as_weak();
                            slint::Timer::single_shot(Duration::from_millis(390), move || {
                                let ui = weak.unwrap();
                                snapshot(&ui, "new-call");
                                ui.hide().unwrap();
                            });
                        });
                    });
                }
            }
        });
    }
}
fn pull_cycle(ui: &MainWindow) {
    use slint::platform::{PointerEventButton, WindowEvent};
    ui.window().dispatch_event(WindowEvent::PointerScrolled {
        position: slint::LogicalPosition::new(175., 320.),
        delta_x: 0.,
        delta_y: 2000.,
    });
    for (i, dy) in [110., -90., -90., 45., 110.].into_iter().enumerate() {
        for (phase, delay) in [0, 25, 55, 80, 330].into_iter().enumerate() {
            let weak = ui.as_weak();
            slint::Timer::single_shot(
                Duration::from_millis(650 + i as u64 * 430 + delay),
                move || {
                    let ui = weak.unwrap();
                    let g = ui.global::<Telegram>();
                    let button = PointerEventButton::Left;
                    let position =
                        slint::LogicalPosition::new(175., 320. + dy * [0., 0.6, 1., 1., 1.][phase]);
                    if i == 0 && phase == 0 {
                        g.set_expanded(false);
                        g.set_peek(false);
                    }
                    ui.window().dispatch_event(match phase {
                        0 => WindowEvent::PointerPressed { position, button },
                        1 | 2 => WindowEvent::PointerMoved { position },
                        3 => WindowEvent::PointerReleased { position, button },
                        _ => {
                            assert_eq!(
                                (g.get_expanded(), g.get_peek()),
                                (matches!(i, 0 | 4), matches!(i, 1 | 3)),
                                "pull step {i}"
                            );
                            if i == 4 {
                                g.set_expanded(false);
                                g.set_peek(false);
                                motion(&ui);
                            }
                            return;
                        }
                    });
                },
            );
        }
    }
}

fn gallery_test(ui: &MainWindow) {
    use skitgram_core::{Tile, Vault};
    use slint::platform::{PointerEventButton, WindowEvent};
    for phase in 0..14 {
        let w = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(300 + phase * 440), move || {
            let ui = w.unwrap();
            let g = ui.global::<Telegram>();
            let v = ui.global::<Vault>();
            let click = |x, y| {
                let position = slint::LogicalPosition::new(x, y);
                let button = PointerEventButton::Left;
                ui.window()
                    .dispatch_event(WindowEvent::PointerPressed { position, button });
                ui.window()
                    .dispatch_event(WindowEvent::PointerReleased { position, button });
            };
            match phase {
                0 => {
                    let desktop = std::env::var_os("SKITGRAM_DESKTOP_GALLERY").is_some();
                    ui.global::<skitgram_core::Metrics>().set_mobile(!desktop);
                    if desktop {
                        ui.set_caption_inset(24.);
                    }
                    g.set_opened(true);
                    g.set_ready(true);
                    g.set_profile_ready(true);
                    g.set_account(skitgram_core::Account {
                        first: "Мой профиль".into(),
                        handle: "@test".into(),
                        ..Default::default()
                    });
                    g.set_letter("М".into());
                    g.set_phone("+7 000 000 00 00".into());
                    g.invoke_navigate(3);
                }
                1 | 6 => {
                    let img =
                        slint::Image::load_from_path(std::path::Path::new("ui/icons/heart.svg"))
                            .unwrap();
                    v.set_gifts(ModelRc::new(VecModel::from(vec![
                        Tile {
                            title: "Сердце".into(),
                            pic: img.clone(),
                            ..Default::default()
                        };
                        21
                    ])));
                    v.set_gift_count(21);
                    v.set_profile_presence(synthetic_online_presence());
                    v.set_song("Summer — Example".into());
                    if std::env::var_os("SKITGRAM_DESKTOP_GALLERY").is_some() {
                        v.set_themed(true);
                        v.set_top(slint::Color::from_rgb_u8(135, 148, 158));
                        v.set_bottom(slint::Color::from_rgb_u8(97, 112, 123));
                        v.set_badge(img.clone());
                        v.set_symbol(img.clone());
                        v.set_ink(slint::Color::from_rgb_u8(50, 60, 70));
                    }
                    v.set_photos(ModelRc::new(VecModel::from(vec![
                        Tile {
                            title: "01.01.2025".into(),
                            pic: img.clone(),
                            ..Default::default()
                        };
                        15
                    ])));
                    if phase == 6 {
                        v.set_premium(true);
                        v.set_badge(img);
                        v.set_handle("@example".into());
                        v.set_channel("Канал".into());
                        v.set_last_post("Новая публикация для проверки переноса строки".into());
                        v.set_channel_presence(PresenceSubtitleView {
                            kind: PresenceSubtitleKind::Channel,
                            has_members: true,
                            members: 200,
                            ..Default::default()
                        });
                        v.set_post_time("12.12".into());
                        v.set_themed(true);
                        v.set_symbol(v.get_badge());
                        v.set_ink(slint::Color::from_rgb_u8(0, 0, 0));
                        v.set_bio(
                            "Привет! Здесь описание в две строки для проверки переноса.".into(),
                        );
                    }
                }
                2 => {
                    snapshot(&ui, "mine");
                    click(200., 463.);
                }
                3 => {
                    snapshot(&ui, "my-gifts");
                    ui.window().dispatch_event(WindowEvent::PointerScrolled {
                        position: slint::LogicalPosition::new(200., 580.),
                        delta_x: 0.,
                        delta_y: -560.,
                    });
                }
                4 => snapshot(&ui, "my-scroll"),
                5 => {
                    g.invoke_navigate(0);
                    g.set_selected(11);
                    g.set_title("Тестовый контакт".into());
                    g.set_initials("Т".into());
                    g.set_peer_open(true);
                }
                7 => {
                    snapshot(&ui, "peer");
                    v.set_panel(3);
                }
                8 => {
                    snapshot(&ui, "more-menu");
                    v.set_panel(7);
                }
                9 => {
                    snapshot(&ui, "sound-menu");
                    v.set_panel(0);
                    if std::env::var_os("SKITGRAM_DRAG").is_some() {
                        let button = PointerEventButton::Left;
                        let x = if std::env::var_os("SKITGRAM_WIDE").is_some() {
                            540.
                        } else {
                            200.
                        };
                        let pos = |y| slint::LogicalPosition::new(x, y);
                        if !ui.global::<skitgram_core::Metrics>().get_mobile() {
                            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                                position: pos(144.),
                                delta_x: 0.,
                                delta_y: 80.,
                            });
                            println!("Wheel expanded {}", v.get_large());
                        }
                        ui.window().dispatch_event(WindowEvent::PointerPressed {
                            position: pos(122.),
                            button,
                        });
                        for y in [135., 160., 190., 231.] {
                            ui.window()
                                .dispatch_event(WindowEvent::PointerMoved { position: pos(y) });
                        }
                        ui.window().dispatch_event(WindowEvent::PointerReleased {
                            position: pos(231.),
                            button,
                        });
                    } else if ui.global::<skitgram_core::Metrics>().get_mobile() {
                        v.set_large(true);
                    }
                }
                10 => {
                    println!("Expanded {}", v.get_large());
                    snapshot(&ui, "expanded");
                    click(
                        if std::env::var_os("SKITGRAM_WIDE").is_some() {
                            540.
                        } else {
                            200.
                        },
                        144.,
                    );
                }
                11 => {
                    println!("Viewer {}", v.get_panel());
                    snapshot(&ui, "album");
                    v.set_panel(0);
                    v.set_large(false);
                }
                12 => snapshot(&ui, "closed"),
                _ => {
                    ui.hide().unwrap();
                }
            }
        });
    }
}
fn main() {
    let ui = MainWindow::new().unwrap();
    let dir = std::env::temp_dir().join(format!("skitgram-preview-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let session = skitgram_core::telegram::live::bind(&ui, Some(dir.clone()));
    if std::env::var_os("SKITGRAM_WIDE").is_some() {
        ui.set_compact(false);
        ui.window().set_size(slint::LogicalSize::new(1080., 710.));
    }
    ui.set_active_tab(2);
    let dir_for_preview = dir.clone();
    ui.show().unwrap();
    #[cfg(windows)]
    if std::env::var_os("SKITGRAM_FRAME_TEST").is_some() {
        skitgram_core::desktop_frame::schedule(&ui);
    }

    if std::env::var_os("SKITGRAM_MEDIA_TEST").is_some() {
        for phase in 0..10 {
            let w = ui.as_weak();
            slint::Timer::single_shot(Duration::from_millis(300 + phase * 550), move || {
                let ui = w.unwrap();
                let g = ui.global::<Telegram>();
                let r = ui.global::<skitgram_core::Recorder>();
                let img = slint::Image::load_from_path(std::path::Path::new("ui/icons/heart.svg"))
                    .unwrap();
                let mut pixels = img.to_rgba8().unwrap();
                let side = pixels.width();
                skitgram_core::telegram::live::circle_mask(pixels.make_mut_bytes(), side);
                let img = slint::Image::from_rgba8(pixels);
                match phase {
                    0 => {
                        g.set_opened(true);
                        g.set_ready(true);
                        g.set_tab(0);
                        g.set_selected(11);
                        g.set_title("Медиа".into());
                        g.set_messages(ModelRc::new(VecModel::from(
                            [3, 5, 7]
                                .into_iter()
                                .map(|kind| MessageItem {
                                    key: format!("{kind}").into(),
                                    kind,
                                    duration: 17,
                                    thumb: img.clone(),
                                    wave:
                                        "BSRDYoGgv979HDtaeZi31vUUM1JxkK/O7QwrSmmIp8blBCNCYYCfvg=="
                                            .into(),
                                    file_size: "155,2 КБ".into(),
                                    text: if kind == 7 { "notes.pdf" } else { "" }.into(),
                                    time: "17:10".into(),
                                    ..Default::default()
                                })
                                .collect::<Vec<_>>(),
                        )));
                        g.set_revision(1);
                    }
                    1 => {
                        snapshot(&ui, "media");
                        r.set_video(false);
                        r.set_busy(true);
                        r.set_elapsed(3200);
                        r.set_locked(true);
                    }
                    2 => {
                        snapshot(&ui, "recording");
                        r.set_video(true);
                        r.set_preview(img);
                    }
                    3 => {
                        snapshot(&ui, "video-recording");
                        r.set_busy(false);
                        r.set_playing("5".into());
                        r.set_fraction(0.25);
                    }
                    4 => {
                        snapshot(&ui, "voice-first");
                        r.set_fraction(0.8);
                    }
                    5 => {
                        snapshot(&ui, "voice-later");
                        r.set_playing("".into());
                        let m = VecModel::from(vec![
                            MessageItem {
                                key: "11".into(),
                                text: "Начало".into(),
                                time: "20:12".into(),
                                ..Default::default()
                            },
                            MessageItem {
                                key: "12".into(),
                                text: "Проверка".into(),
                                outgoing: true,
                                read_status: "✓✓".into(),
                                time: "20:13".into(),
                                arriving: true,
                                ..Default::default()
                            },
                        ]);
                        g.set_messages(ModelRc::new(m));
                        g.set_revision(2);
                    }
                    6 => {
                        snapshot(&ui, "arrival");
                        g.set_selected(0);
                        g.set_rows(ModelRc::new(VecModel::from(
                            [
                                "Sample🤫🤫",
                                "Очень длинное название группы с продолжением",
                                "контакт",
                                "Sample🤫🤫 очень длинное имя сообщества",
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, name)| ListItem {
                                id: i as i32 + 1,
                                category: [2, 1, 0, 2][i],
                                title: name.into(),
                                preview: "Привет 🤫🤫".into(),
                                ..Default::default()
                            })
                            .collect::<Vec<_>>(),
                        )));
                    }
                    7 => {
                        snapshot(&ui, "emoji-rows");
                        r.set_current(MessageItem {
                            kind: 1,
                            caption: "Подпись".into(),
                            exportable: true,
                            ..Default::default()
                        });
                        r.set_full(img);
                        r.set_credit_data(skitgram_core::ViewerCreditData { author_kind: skitgram_core::ViewerCreditAuthorKind::Raw, author: "Контакт".into(), sent: "01.01.2025".into() });
                        r.invoke_use_plain_choices(ModelRc::new(VecModel::from(vec!["1".into(), "2".into()])));
                        r.set_showing(true);
                    }
                    8 => {
                        snapshot(&ui, "overlay");
                        r.set_menu(true);
                    }
                    _ => {
                        snapshot(&ui, "overlay-menu");
                        slint::quit_event_loop().unwrap();
                    }
                }
            });
        }
        slint::run_event_loop().unwrap();
        drop(session);
        std::fs::remove_dir_all(dir).unwrap();
        return;
    }
    if std::env::var_os("SKITGRAM_GALLERY_TEST").is_some() {
        gallery_test(&ui);
        slint::run_event_loop().unwrap();
        drop(session);
        std::fs::remove_dir_all(dir).unwrap();
        return;
    }
    let w = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(400), move || {
        let ui = w.unwrap();
        let g = ui.global::<Telegram>();
        #[cfg(windows)]
        if std::env::var_os("SKITGRAM_FRAME_TEST").is_some() {
            println!("DWM caption inset: {}", ui.get_caption_inset());
            if std::env::var_os("SKITGRAM_PREVIEW").is_some() {
                snapshot(&ui, "frame");
            }
            ui.window().set_maximized(true);
            let weak = ui.as_weak();
            slint::Timer::single_shot(Duration::from_millis(450), move || {
                let ui = weak.unwrap();
                #[link(name = "user32")]
                extern "system" {
                    fn GetActiveWindow() -> isize;
                    fn GetClientRect(w: isize, r: *mut [i32; 4]) -> i32;
                    fn ClientToScreen(w: isize, p: *mut [i32; 2]) -> i32;
                    fn SendMessageW(w: isize, m: u32, a: usize, b: isize) -> isize;
                    fn IsZoomed(w: isize) -> i32;
                }
                unsafe {
                    let w = GetActiveWindow();
                    let mut r = [0; 4];
                    GetClientRect(w, &mut r);
                    let scale = ui.window().scale_factor();
                    for (x, expected) in [(23, 20), (69, 9), (115, 8)] {
                        let mut pt = [r[2] - (x as f32 * scale) as i32, (15. * scale) as i32];
                        ClientToScreen(w, &mut pt);
                        let hit = SendMessageW(
                            w,
                            0x84,
                            0,
                            ((pt[1] as u16 as isize) << 16) | pt[0] as u16 as isize,
                        );
                        println!("maximized {} button {} hit {}", IsZoomed(w), expected, hit);
                    }
                }
                ui.hide().unwrap();
            });
            return;
        }
        let account_root = if cfg!(feature = "public-client") {
            dir_for_preview.join("SkitGramPublic")
        } else {
            dir_for_preview.clone()
        };
        std::fs::create_dir_all(account_root.join("SkitGram")).unwrap();
        g.set_opened(true);
        g.set_ready(false);
        g.set_busy(false);
        g.set_secret(false);
        g.set_phase("phone".into());
        g.set_auth_copy_stage(skitgram_core::AuthCopyStage::Phone);
        snapshot(&ui, "login");
        g.set_ready(true);
        g.invoke_show_notice("".into());
        g.set_rows(ModelRc::new(VecModel::from(
            (1..12)
                .map(|id| ListItem {
                    id,
                    pinned: id < 4,
                    online: id==3,
                    typing: if id==4 {"Анна печатает…".into()}else{"".into()},
                    author: if id==2 {"Мария".into()}else{"".into()},
                    media_kind: match id {2=>3,3=>1,_=>0},
                    tile: if id==2 || id==3 {slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&[21u8,120,165,255],1,1))}else{Default::default()},
                    title: format!("Тестовый чат {id}").into(),
                    initials: "Т".into(),
                    preview: if id == 1 { "Очень длинная строка для проверки переноса и обрезки превью после двух строк текста с многоточием".into() } else { "Тестовое сообщение".into() },
                    unread_count: "3".into(),
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        )));
        g.set_unread("33".into());
        g.set_my_name("Тестовый профиль".into());
        g.set_username("@example".into());
        g.set_devices(skitgram_core::DevicesView {
            status: skitgram_core::DevicesStatus::Ready,
            rows: ModelRc::new(VecModel::from(vec![
                skitgram_core::DeviceRow {
                    device: "Тестовый ПК".into(),
                    client: "SkitGram".into(),
                    current: true,
                    ..Default::default()
                },
                skitgram_core::DeviceRow {
                    device: "Тестовый телефон".into(),
                    system: "Android".into(),
                    ..Default::default()
                },
            ])),
        });
        g.set_privacy_snapshot(skitgram_core::PrivacyView {
            phone_status: skitgram_core::PrivacyStatus::Ready,
            phone: skitgram_core::PhoneVisibility::Contacts,
            inactivity_status: skitgram_core::PrivacyStatus::Ready,
            inactivity_days: 365,
        });
        g.set_account(skitgram_core::Account {
            first: "Тест".into(),
            last: "Профиль".into(),
            handle: "@example".into(),
            ..Default::default()
        });
        g.set_profile_ready(true);
        g.set_letter("Т".into());
        g.set_tab(2);
        snapshot(&ui, "account");
        g.invoke_settings_page(3, "Конфиденциальность".into());
        snapshot(&ui, "privacy");
        for (i, title) in [
            "Оформление",
            "Папки с чатами",
            "Уведомления и звуки",
            "Конфиденциальность",
            "Данные и память",
            "Устройства",
            "Язык",
            "Premium и подарки",
        ]
        .iter()
        .enumerate()
        {
            g.invoke_settings_page(i as i32, (*title).into());
            let _ = ui.window().take_snapshot().unwrap();
            use slint::platform::{Key, PointerEventButton, WindowEvent};
            if i % 2 == 0 && ui.get_compact() {
                let position = slint::LogicalPosition::new(33., 32.);
                let button = PointerEventButton::Left;
                ui.window()
                    .dispatch_event(WindowEvent::PointerPressed { position, button });
                ui.window()
                    .dispatch_event(WindowEvent::PointerReleased { position, button });
            } else {
                ui.window().dispatch_event(WindowEvent::KeyPressed {
                    text: Key::Back.into(),
                });
                ui.window().dispatch_event(WindowEvent::KeyReleased {
                    text: Key::Back.into(),
                });
            }
            assert_eq!((g.get_tab(), g.get_section()), (2, -1));
        }
        g.invoke_settings_page(0, "Оформление".into());
        g.invoke_resize_text(2);
        assert_eq!(g.get_text_offset(), 2);
        g.invoke_back();
        assert_eq!(g.get_section(), -1);
        g.invoke_navigate(3);
        g.set_editing(true);
        snapshot(&ui, "edit");
        g.invoke_back();
        assert!(!g.get_editing());
        g.invoke_back();
        assert_eq!(g.get_tab(), 2);
        g.invoke_toggle_read();
        assert!(!g.get_read_enabled());
        g.invoke_toggle_read();
        assert!(g.get_read_enabled());
        g.set_tab(0);
        snapshot(&ui, "chats");
        g.set_connection_kind(ConnectionCaptionKind::Connecting);
        snapshot(&ui, "network");
        g.set_connection_kind(ConnectionCaptionKind::Quiet);
        g.set_expanded(true);
        g.set_archived(3);
        g.set_archive_badge(2);
        g.set_archived_title("Архив".into());
        g.set_recent(g.get_rows());
        let _ = ui.window().take_snapshot().unwrap();
    });
    let w = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(1700), move || {
        let ui = w.unwrap();
        let g = ui.global::<Telegram>();
        snapshot(&ui, "expanded");
        g.set_archive_badge(0);
        snapshot(&ui, "read-archive");
        g.invoke_back();
        assert!(!g.get_expanded());
        g.invoke_navigate(4);
        g.set_contacts(ModelRc::new(VecModel::from(vec![
            ListItem {
                id: 1,
                title: "Алексей".into(),
                initials: "А".into(),
                online: true,
                preview: "в сети".into(),
                ..Default::default()
            },
            ListItem {
                id: 2,
                title: "Мария".into(),
                initials: "М".into(),
                preview: "был(а) недавно".into(),
                ..Default::default()
            },
        ])));
        g.set_contact_letters(ModelRc::new(VecModel::from(vec!["А".into(), "М".into()])));
        snapshot(&ui, "contacts");
        g.invoke_navigate(1);
        assert!(!g.get_missed_only());
        g.set_calls(ModelRc::new(VecModel::from(vec![
            ListItem {
                id: 1,
                title: "Тест".into(),
                outgoing_call: true,
                preview: "Исходящий".into(),
                initials: "Т".into(),
                time: "15:48".into(),
                ..Default::default()
            },
            ListItem {
                id: 2,
                title: "Анна".into(),
                initials: "А".into(),
                time: "12.12".into(),
                preview: "Пропущенный".into(),
                missed: true,
                ..Default::default()
            },
        ])));
        snapshot(&ui, "calls");
        g.set_missed_only(true);
        g.set_call_edit(true);
        g.invoke_directory_action("all".into(), 0);
        assert_eq!(g.get_log_count(), 1);
        snapshot(&ui, "missed-edit");
        g.invoke_back();
        assert_eq!(g.get_log_count(), 0);
        assert_eq!(g.get_tab(), 1);
        g.invoke_directory_action("new".into(), 0);
        g.invoke_directory_action("select".into(), 0);
        g.invoke_directory_action("select".into(), 1);
        assert_eq!(g.get_chosen(), 2);
        g.invoke_back();
        assert!(!g.get_call_sheet());
        g.invoke_back();
        assert_eq!(g.get_tab(), 0);
        g.invoke_find_contacts();
        assert!(g.get_picker());
        g.invoke_back();
        assert!(!g.get_picker());
        g.set_selected(1);
        g.set_initials("Т".into());
        g.set_letter("Я".into());
        g.set_subtitle("в сети".into());
        g.set_title("Тестовый чат 1".into());
        g.set_more(true);
        g.set_messages(ModelRc::new(VecModel::from(
            (1..23)
                .map(|n| MessageItem {
                    key: n.to_string().into(),
                    reply_name: if n == 21 || n == 22 { "Алексей".into() } else { "".into() },
                    reply_text: "Проверка длинной строки ответа, которая должна обрезаться по ширине сообщения".into(),
                    text: format!("Сообщение {n}. Проверка переноса строк на узком экране.").into(),
                    time: "14:31".into(),
                    read_status: match n {
                        22 => "…",
                        20 => "!",
                        18 => "✓",
                        _ => "✓✓",
                    }
                    .into(),
                    outgoing: n % 2 == 0 || n == 21,
                    author: "1".into(),
                    letter: "А".into(),
                    sticker: n == 20,
                    media_ratio: match n {
                        20 => 10000,
                        21 => 20000,
                        _ => 0,
                    },
                    caption: if n == 21 {
                        "Подпись к фото"
                    } else {
                        ""
                    }
                    .into(),
                    sender: "Тестовый автор".into(),
                    show_sender: true,
                    thumb: if n == 20 {
                        let pixels = (0..128 * 128)
                            .flat_map(|i: i32| {
                                let x = i % 128 - 64;
                                let y = i / 128 - 64;
                                if x.abs() + y.abs() < 62 {
                                    [88u8, 210, 177, 255]
                                } else {
                                    [0u8; 4]
                                }
                            })
                            .collect::<Vec<_>>();
                        slint::Image::from_rgba8(
                            slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                                &pixels, 128, 128,
                            ),
                        )
                    } else if n == 21 {
                        let mut pixels = image::RgbaImage::from_pixel(
                            640,
                            320,
                            image::Rgba([80, 120, 190, 255]),
                        );
                        skitgram_core::telegram::live::round_preview(&mut pixels);
                        slint::Image::from_rgba8(
                            slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                                pixels.as_raw(),
                                640,
                                320,
                            ),
                        )
                    } else {
                        Default::default()
                    },
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        )));
        g.set_revision(1);
    });
    for ms in [
        1400, 1500, 1650, 1800, 1960, 2100, 2200, 2400, 2650, 3100, 3400,
    ] {
        let w = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(ms + 1000), move || {
            let ui = w.unwrap();
            if !ui.get_compact() {
                return;
            }
            use slint::platform::{PointerEventButton, WindowEvent};
            let button = PointerEventButton::Left;
            let pos = slint::LogicalPosition::new;
            let dispatch = |e| ui.window().dispatch_event(e);
            let p = ui.global::<skitgram_core::Pick>();
            match ms {
                1400 => dispatch(WindowEvent::PointerPressed {
                    position: pos(72., 744.),
                    button,
                }),
                1500 => dispatch(WindowEvent::PointerMoved {
                    position: pos(213., 744.),
                }),
                1650 => {
                    snapshot(&ui, "fragment");
                    dispatch(WindowEvent::PointerMoved {
                        position: pos(180., 610.),
                    });
                }
                1800 => {
                    dispatch(WindowEvent::PointerReleased {
                        position: pos(180., 610.),
                        button,
                    });
                    snapshot(&ui, "cross");
                    assert_eq!(p.get_count(), 2, "cross");
                    p.invoke_act("cancel".into());
                }
                1960 => {
                    dispatch(WindowEvent::PointerPressed {
                        position: pos(9., 747.),
                        button,
                    });
                    dispatch(WindowEvent::PointerMoved {
                        position: pos(9., 624.),
                    });
                }
                2100 => {
                    dispatch(WindowEvent::PointerReleased {
                        position: pos(9., 624.),
                        button,
                    });
                    assert_eq!(p.get_count(), 2, "margin");
                    p.invoke_act("cancel".into());
                }
                2200 => ui.global::<skitgram_core::Metrics>().set_mobile(true),
                2650 => dispatch(WindowEvent::PointerMoved {
                    position: pos(117., 753.),
                }),
                3100 => assert_eq!(p.get_count(), 1, "before"),
                2400 => {
                    dispatch(WindowEvent::PointerPressed {
                        position: pos(117., 752.),
                        button,
                    });
                }
                _ => {
                    dispatch(WindowEvent::PointerReleased {
                        position: pos(117., 752.),
                        button,
                    });
                    assert_eq!(p.get_count(), 1, "hold");
                    snapshot(&ui, "held");
                    let original = ui.window().size();
                    p.set_count(100);
                    ui.window().set_size(slint::LogicalSize::new(320., 760.));
                    snapshot(&ui, "narrow");
                    ui.window().set_size(original);
                    p.set_count(1);
                    p.invoke_act("cancel".into());
                    ui.global::<skitgram_core::Metrics>().set_mobile(false);
                }
            }
        });
    }
    let w = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(4800), move || {
        let ui = w.unwrap();
        snapshot(&ui, "messages");
        let p = ui.global::<skitgram_core::Pick>();
        p.invoke_range(19, 21);
        snapshot(&ui, "selection");
        assert!(p.invoke_act("copy".into()).contains("Сообщение 22"));
        p.set_panel(2);
        snapshot(&ui, "delete-confirm");
        assert_eq!(p.get_count(), 3);
        p.set_panel(1);
        snapshot(&ui, "forward");
        p.invoke_act("cancel".into());
        p.invoke_range(21, 21);
        snapshot(&ui, "single");
        p.invoke_act("reply".into());
        assert_eq!(p.get_reply(), "22");
        let reply_author = p.get_reply_author();
        assert_eq!(reply_author.kind, skitgram_core::ReplyAuthorKind::Own);
        assert!(reply_author.name.is_empty());
        let g = ui.global::<Telegram>();
        snapshot(&ui, "empty-reply");
        g.set_draft("Привет!".into());
        snapshot(&ui, "answer");
        let g = ui.global::<Telegram>();
        g.set_connection_kind(ConnectionCaptionKind::WaitingForNetwork);
        if ui.get_compact() {
            ui.window().set_size(slint::LogicalSize::new(400., 530.));
        }
    });
    let w = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(5400), move || {
        let ui = w.unwrap();
        snapshot(&ui, "answer-joined");
        ui.global::<Telegram>().set_draft("".into());
        ui.global::<skitgram_core::Pick>().invoke_reset();
        snapshot(&ui, "keyboard");
        if ui.get_compact() {
            use slint::platform::WindowEvent;
            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(220., 240.),
                delta_x: 0.,
                delta_y: 280.,
            });
        }
    });
    let w = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(5750), move || {
        let ui = w.unwrap();
        if ui.get_compact() {
            snapshot(&ui, "scrolled");
            use slint::platform::{PointerEventButton, WindowEvent};
            let button = PointerEventButton::Left;
            let position = slint::LogicalPosition::new(366., 428.);
            ui.window()
                .dispatch_event(WindowEvent::PointerPressed { position, button });
            ui.window()
                .dispatch_event(WindowEvent::PointerReleased { position, button });
            snapshot(&ui, "down");
        }
        let g = ui.global::<Telegram>();
        g.set_draft("Один\nДва\nТри".into());
        g.set_connection_kind(ConnectionCaptionKind::Updating);
    });
    let w = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(6000), move || {
        let ui = w.unwrap();
        snapshot(&ui, "multiline");
        let g = ui.global::<Telegram>();
        g.set_connection_kind(ConnectionCaptionKind::Quiet);
        g.set_draft("".into());
        if ui.get_compact() {
            ui.window().set_size(slint::LogicalSize::new(400., 900.));
        }
    });
    let w = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(6600), move || {
        let ui = w.unwrap();
        snapshot(&ui, "restored");
        {
            use slint::platform::{PointerEventButton, WindowEvent};
            let g = ui.global::<Telegram>();
            let mobile = ui.get_compact();
            ui.global::<skitgram_core::Metrics>().set_mobile(mobile);
            g.set_draft("alpha beta".into());
            snapshot(&ui, "word");
            let button = PointerEventButton::Left;
            let position = if mobile {
                slint::LogicalPosition::new(97., 869.)
            } else {
                slint::LogicalPosition::new(464., 665.)
            };
            let click = || {
                ui.window()
                    .dispatch_event(WindowEvent::PointerPressed { position, button });
                ui.window()
                    .dispatch_event(WindowEvent::PointerReleased { position, button });
            };
            click();
            click();
            snapshot(&ui, "double");
            click();
            snapshot(&ui, "triple");
            let key = |s: &str| {
                ui.window()
                    .dispatch_event(WindowEvent::KeyPressed { text: s.into() });
                ui.window()
                    .dispatch_event(WindowEvent::KeyReleased { text: s.into() });
            };
            key("x");
            assert_eq!(g.get_draft(), "x");
            #[cfg(windows)]
            if !mobile {
                use slint::platform::Key;
                let ctrl = |s: &str| {
                    ui.window().dispatch_event(WindowEvent::KeyPressed {
                        text: Key::Control.into(),
                    });
                    key(s);
                    ui.window().dispatch_event(WindowEvent::KeyReleased {
                        text: Key::Control.into(),
                    });
                };
                for (a, z, y) in [("a", "z", "y"), ("ф", "я", "н")] {
                    ctrl(a);
                    key("draft");
                    assert_eq!(g.get_draft(), "draft");
                    ctrl(z);
                    assert_ne!(g.get_draft(), "draft");
                    ctrl(y);
                    assert_eq!(g.get_draft(), "draft");
                    ctrl(a);
                    key("x");
                }
            }
            key(&(1..=20)
                .map(|i| format!("line {i}"))
                .collect::<Vec<_>>()
                .join("\n"));
            snapshot(&ui, "overflow");
            if !mobile {
                let position = slint::LogicalPosition::new(445., 370.);
                ui.window()
                    .dispatch_event(WindowEvent::PointerPressed { position, button });
                let position = slint::LogicalPosition::new(506., 550.);
                ui.window()
                    .dispatch_event(WindowEvent::PointerMoved { position });
                ui.window()
                    .dispatch_event(WindowEvent::PointerReleased { position, button });
                snapshot(&ui, "drag");
                key("z");
                assert!(g.get_draft().contains("line 20"));
                assert!(!g.get_draft().contains("line 12"));
            }
            g.set_draft("".into());
            ui.global::<skitgram_core::Metrics>().set_mobile(false);
            ui.invoke_dismiss_input();
        }
        ui.global::<Telegram>().set_group_chat(true);
        ui.global::<Telegram>()
            .set_subtitle("14 участников, 3 в сети".into());
        snapshot(&ui, "group");
        ui.global::<Telegram>()
            .set_messages(ModelRc::new(VecModel::from(vec![
                MessageItem {
                    text: "❤️".into(),
                    emoji: 3,
                    outgoing: true,
                    ..Default::default()
                },
                MessageItem {
                    text: "😀".into(),
                    emoji: 2,
                    outgoing: true,
                    ..Default::default()
                },
            ])));
        snapshot(&ui, "emoji");
        let g = ui.global::<Telegram>();
        g.set_peer_open(true);
        g.set_peer_info("Тестовое описание".into());
        snapshot(&ui, "peer");
        g.invoke_back();
        assert_eq!(g.get_selected(), 1);
        assert!(!g.get_peer_open());
        g.invoke_back();
        assert_eq!(g.get_selected(), 0);
        g.set_confirm_logout(true);
        snapshot(&ui, "logout");
        g.invoke_back();
        assert!(g.get_opened() && !g.get_confirm_logout());
        for index in 1..=15 {
            g.set_selected(index);
            g.set_title("Очень длинное название группы для проверки узких экранов".into());
            g.set_messages(ModelRc::new(VecModel::from(vec![MessageItem {
                text: "Короткий ответ".into(),
                ..Default::default()
            }])));
            let _ = ui.window().take_snapshot().unwrap();
            g.invoke_back();
            assert_eq!(g.get_selected(), 0);
        }
        g.invoke_back();
        assert!(g.get_opened());
        ui.global::<skitgram_core::Metrics>().set_mobile(true);
        g.set_tab(0);
        g.set_selected(0);
        snapshot(&ui, "list-top");
        ui.window()
            .dispatch_event(slint::platform::WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(175., 320.),
                delta_x: 0.,
                delta_y: -180.,
            });
        let weak = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(380), move || {
            let ui = weak.unwrap();
            snapshot(&ui, "list-scroll");
            use slint::platform::{PointerEventButton, WindowEvent};
            let button = PointerEventButton::Left;
            ui.window().dispatch_event(WindowEvent::PointerPressed {
                position: slint::LogicalPosition::new(175., 320.),
                button,
            });
            let weak = ui.as_weak();
            slint::Timer::single_shot(Duration::from_millis(45), move || {
                let ui = weak.unwrap();
                let position = slint::LogicalPosition::new(175., 357.);
                ui.window()
                    .dispatch_event(WindowEvent::PointerMoved { position });
                let weak = ui.as_weak();
                slint::Timer::single_shot(Duration::from_millis(20), move || {
                    let ui = weak.unwrap();
                    let position = slint::LogicalPosition::new(175., 390.);
                    ui.window()
                        .dispatch_event(WindowEvent::PointerMoved { position });
                    let weak = ui.as_weak();
                    // Exercise a quick lift and a deliberate pause against the same mobile viewport.
                    let pause = if std::env::var_os("SKITGRAM_WIDE").is_some() {
                        12
                    } else {
                        160
                    };
                    slint::Timer::single_shot(Duration::from_millis(pause), move || {
                        let ui = weak.unwrap();
                        ui.window()
                            .dispatch_event(WindowEvent::PointerReleased { position, button });
                        snapshot(&ui, "release");
                        let weak = ui.as_weak();
                        slint::Timer::single_shot(Duration::from_millis(350), move || {
                            let ui = weak.unwrap();
                            assert!(!ui.global::<Telegram>().get_expanded());
                            assert!(!ui.global::<Telegram>().get_peek());
                            snapshot(&ui, "settled");
                            pull_cycle(&ui);
                        });
                    });
                });
            });
        });
    });
    slint::run_event_loop().unwrap();
    drop(session);
    std::fs::remove_dir_all(dir).unwrap();
}
