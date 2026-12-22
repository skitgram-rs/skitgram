use crate::{MainWindow, Metrics, Preferences, StickerPanel, Telegram};
use i_slint_core::{
    accessibility::AccessibleStringProperty::Label, input::MouseEvent, item_tree::ItemRc,
    lengths::logical_point_from_api, window::WindowInner, InternalToken,
};
use slint::{
    platform::{
        self, software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        Key, Platform, PointerEventButton, WindowAdapter, WindowEvent,
    },
    ComponentHandle, LogicalPosition, LogicalSize, PhysicalSize, Rgb8Pixel, SharedPixelBuffer,
};
use std::{cell::{Cell, RefCell}, rc::Rc, time::Duration};

struct Offscreen(Rc<MinimalSoftwareWindow>, Rc<Cell<u64>>);
impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(self.1.get())
    }
}

fn find(node: ItemRc, label: &str) -> Option<ItemRc> {
    if node.accessible_string_property(Label).is_some_and(|s| s.as_str() == label) {
        return Some(node);
    }
    let mut child = node.first_child();
    while let Some(item) = child {
        child = item.next_sibling();
        if let Some(found) = find(item, label) {
            return Some(found);
        }
    }
    None
}

#[test]
fn android_touch_picker_and_back_choose_one_layer_per_press() {
    // Match actual Android TouchArea dispatch (not desktop mouse or invoke_show).
    // No TDLib worker, sign-in, device access, or network.
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let ms = Rc::new(Cell::new(1));
    platform::set_platform(Box::new(Offscreen(window.clone(), ms.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
    let _local_session = crate::telegram::live::bind(&ui, None);
    let metrics = ui.global::<Metrics>();
    metrics.set_mobile(true);
    ui.set_pane_breakpoint(760.);
    ui.global::<Preferences>().set_reduce_navigation(true);
    let hides = Rc::new(Cell::new(0));
    let observed = hides.clone();
    metrics.on_hide_ime(move || observed.set(observed.get() + 1));
    let telegram = ui.global::<Telegram>();
    telegram.set_opened(true);
    telegram.set_ready(true);
    telegram.set_tab(0);
    telegram.set_selected(17);
    telegram.set_title("Fixture".into());
    let panel = ui.global::<StickerPanel>();
    ui.show().unwrap();
    ui.window().set_size(PhysicalSize::new(360, 790));
    ui.invoke_dismiss_input();
    let draw = |delay| {
        let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(360, 790);
        ms.set(ms.get() + delay);
        platform::update_timers_and_animations();
        window.request_redraw();
        assert!(window.draw_if_needed(|r| { r.render(pixels.make_mut_slice(), 360); }));
        pixels
    };
    let item = |label| {
        find(ItemRc::new(WindowInner::from_pub(ui.window()).component(), 0), label)
            .unwrap_or_else(|| panic!("missing visible control: {label}"))
    };
    let center = |label| {
        let node = item(label);
        let rect = node.geometry();
        let origin = node.map_to_window(rect.origin);
        assert!(rect.size.width > 0. && rect.size.height > 0., "non-empty hitbox for {label}");
        LogicalPosition::new(origin.x + rect.size.width / 2., origin.y + rect.size.height / 2.)
    };
    let touch = |pos| {
        let point = logical_point_from_api(pos);
        let inner = WindowInner::from_pub(ui.window());
        inner.process_mouse_input(MouseEvent::Pressed {
            position: point, button: PointerEventButton::Left, click_count: 0, is_touch: true,
        });
        inner.process_mouse_input(MouseEvent::Released {
            position: point, button: PointerEventButton::Left, click_count: 0, is_touch: true,
        });
        ui.window().dispatch_event(WindowEvent::PointerExited);
    };
    let set_ime = |height| {
        ui.window().set_virtual_keyboard(
            LogicalPosition::new(0., 790. - height),
            LogicalSize::new(360., height),
            InternalToken,
        );
        draw(16);
    };
    let down = || ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Back.into() });
    let up = || ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Back.into() });
    const STICKERS: &str = "Стикеры, эмодзи и GIF";
    const KEYBOARD: &str = "Клавиатура";

    draw(300);
    assert!(ui.get_compact());
    up(); // IME consumed down and the window received a stray release.
    assert_eq!(telegram.get_selected(), 17, "unpaired Back must not leave the chat");

    touch(center(STICKERS));
    assert_eq!(panel.get_tab(), 0, "one tap opens the picker with IME closed");
    draw(16);
    center(KEYBOARD);
    let gif = center("GIF");
    let search = center("Поиск стикеров");
    assert!(gif.y > search.y && gif.y < 790., "mobile selector floats below search");

    down();
    up();
    assert_eq!(panel.get_tab(), -1, "Back closes the picker, not the chat");
    assert_eq!(telegram.get_selected(), 17);
    assert_eq!(hides.get(), 0, "picker Back has no IME to dismiss");

    draw(16);
    let sticker = center(STICKERS);
    touch(LogicalPosition::new(sticker.x - 100., sticker.y));
    set_ime(330.);
    down();
    set_ime(0.); // A frame with zero insets arrives between down and up.
    up();
    assert_eq!(telegram.get_selected(), 17, "IME Back remains an IME dismissal after inset changes");
    assert_eq!(hides.get(), 1);
    draw(160);
    up(); // Or Android sends only an up after consuming the IME's down.
    assert_eq!(telegram.get_selected(), 17);

    let sticker = center(STICKERS);
    touch(LogicalPosition::new(sticker.x - 100., sticker.y));
    set_ime(330.);
    touch(center(STICKERS));
    assert_eq!(panel.get_tab(), 0);
    assert_eq!(hides.get(), 2, "opening the picker dismisses the platform IME");
    set_ime(0.);
    draw(160);
    assert_eq!(panel.get_tab(), 0, "delayed IME cleanup must not close the picker");
    center("GIF");

    // Search is a different editor from the composer. Its keyboard should
    // leave the results area within the window and consume one Back first.
    let browsed = Rc::new(RefCell::new(Vec::new()));
    let out = browsed.clone();
    panel.on_browse(move |tab, req, pack, query, chip| {
        out.borrow_mut().push((tab, req, pack, query, chip));
    });
    touch(center("Поиск стикеров"));
    draw(16);
    assert!(panel.get_search_focused());
    assert_eq!(ui.get_app_back_layer(), 1);
    set_ime(330.);
    assert_eq!(panel.get_tab(), 0, "picker Search survives opening the keyboard");
    assert!(center("Поиск стикеров").y < 460., "search stays above the keyboard");
    for letter in ["к", "о", "т"] {
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: letter.into() });
    }
    draw(200);
    assert!(browsed.borrow().is_empty(), "typing is debounced");
    draw(100);
    assert_eq!(browsed.borrow().len(), 1, "one request for the final query");
    assert_eq!(browsed.borrow()[0].3.as_str(), "кот");
    down();
    set_ime(0.); // A frame can remove the native keyboard before key-up.
    up();
    draw(16);
    assert_eq!(telegram.get_selected(), 17, "search Back must not navigate");
    assert_eq!(panel.get_tab(), 0, "search Back must not dismiss the picker");
    assert!(!panel.get_search_focused());
    assert_eq!(ui.get_app_back_layer(), 2);

    // App callback is the same endpoint used by predictive/native Back.
    assert!(ui.invoke_commit_back(2));
    assert_eq!(panel.get_tab(), -1);
    assert_eq!(telegram.get_selected(), 17);
    assert!(ui.invoke_commit_back(2), "a stale picker gesture does not become chat Back");
    assert_eq!(telegram.get_selected(), 17);
    let pick = ui.global::<crate::Pick>();
    pick.set_reply("test".into());
    let reply_layer = ui.get_app_back_layer();
    assert!(ui.invoke_commit_back(reply_layer));
    assert!(pick.get_reply().is_empty());
    assert!(ui.invoke_commit_back(reply_layer));
    assert_eq!(telegram.get_selected(), 17, "stale Back cannot pop the next layer");
    down();
    up();
    assert_eq!(telegram.get_selected(), 0, "a fresh Back after closing layers may navigate");

    // A predictive start may prepare layers but a cancelled swipe must
    // leave the live route untouched. Only a fresh commit pops this chat.
    ui.global::<Preferences>().set_reduce_navigation(false);
    telegram.set_selected(17);
    draw(360);
    draw(360);
    assert_eq!(ui.get_app_back_layer(), 3);
    telegram.set_back_preparing(true);
    draw(120);
    telegram.set_back_preparing(false);
    draw(300);
    assert_eq!(telegram.get_selected(), 17);
    telegram.set_back_preparing(true);
    draw(90);
    telegram.set_back_preparing(false);
    assert!(ui.invoke_commit_back(3));
    assert_eq!(telegram.get_selected(), 0);
    draw(360);
    ui.global::<Preferences>().set_reduce_navigation(true);
    // Drag through a long edit while the keyboard occupies the lower screen.
    telegram.set_selected(17);
    let long = (0..18)
        .map(|i| format!("Строка {i} с длинным текстом и переносом 🙂"))
        .collect::<Vec<_>>()
        .join("\n");
    pick.set_edit_text(long.as_str().into());
    pick.set_edit_key("13".into());
    draw(80);
    set_ime(300.);
    draw(300);
    let editor = item("Сообщение...");
    let top = || editor.map_to_window(editor.geometry().origin).y;
    let start = top();
    let height = editor.geometry().size.height;
    assert!(height > 280., "measured {height}");
    let inner = WindowInner::from_pub(ui.window());
    let drag = |slow: bool, reverse: bool| {
        let y = start + if reverse { 18. } else { 75. };
        let direction = if reverse { -1. } else { 1. };
        let point = |d| logical_point_from_api(LogicalPosition::new(115., y - direction * d));
        metrics.set_touch_start_x(115.);
        metrics.set_touch_start_y(y);
        metrics.set_touch_y(y);
        metrics.set_touch_axis(0);
        metrics.set_gesture(metrics.get_gesture() + 1);
        metrics.set_touching(true);
        inner.process_mouse_input(MouseEvent::Pressed {
            position: point(0.), button: PointerEventButton::Left, click_count: 0, is_touch: true,
        });
        draw(if slow { 125 } else { 12 });
        for d in [3., 12., 24., 40., 55., 70.] {
            if d > 8. { metrics.set_touch_axis(1); }
            metrics.set_touch_y(y - direction * d);
            inner.process_mouse_input(MouseEvent::Moved { position: point(d), is_touch: true });
            draw(if slow { 42 } else { 12 });
        }
        metrics.set_touching(false);
        metrics.set_release_gesture(metrics.get_gesture());
        inner.process_mouse_input(MouseEvent::Released {
            position: point(70.), button: PointerEventButton::Left, click_count: 0, is_touch: true,
        });
        inner.process_mouse_input(MouseEvent::Exit);
        draw(300);
    };
    for n in 0..30 {
        let before = top();
        drag(n % 2 == 0, false);
        if top() + height <= 490. { break; }
        assert!(top() < before - 20., "drag {n}: editor stayed at {} from {before}", top());
    }
    assert!(top() + height <= 490., "last line still below keyboard: {} + {height}", top());
    // Settle at the physical end even if the previous drag left the last
    // baseline visible with several pixels of travel remaining.
    drag(false, false);
    let last = top();
    drag(true, true);
    assert!(top() > last + 20., "cannot scroll back from last line");
    for _ in 0..4 { drag(false, true); }
    // A tap on the lower track must seek, never activate the adjacent picker.
    let at = editor.map_to_window(editor.geometry().origin);
    let at = logical_point_from_api(LogicalPosition::new(
        at.x + editor.geometry().size.width + 2., last + height - 2.,
    ));
    inner.process_mouse_input(MouseEvent::Pressed {
        position: at, button: PointerEventButton::Left, click_count: 0, is_touch: true,
    });
    draw(30);
    inner.process_mouse_input(MouseEvent::Released {
        position: at, button: PointerEventButton::Left, click_count: 0, is_touch: true,
    });
    draw(50);
    assert_eq!(panel.get_tab(), -1);
    assert!((top() - last).abs() < 1., "track and swipes disagree: {} vs {last}", top());
    assert_eq!(telegram.get_draft().as_str(), long);
    assert_eq!(pick.get_edit_key().as_str(), "13");
    set_ime(0.);
    pick.invoke_reset();
    telegram.set_draft("".into());
    ui.invoke_dismiss_input();
    draw(300);
    // Render the actual Slint mosaic, including the zero-content message
    // anchors. Five solid colours let us detect overlap or a stray row.
    telegram.set_selected(17);
    ui.global::<Preferences>().set_album_grid(true);
    let timeline = ui.global::<crate::Timeline>();
    timeline.set_active(false);
    timeline.on_all(|n| slint::ModelRc::new(slint::VecModel::from((0..n).collect::<Vec<_>>())));
    let colors = [[248, 8, 8], [8, 248, 8], [8, 8, 248], [248, 248, 8], [248, 8, 248]];
    let messages = colors.iter().enumerate().map(|(i, color)| {
        let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(16, 16);
        pixels.make_mut_slice().fill(Rgb8Pixel::new(color[0], color[1], color[2]));
        crate::MessageItem {
            kind: 1, album: "428".into(), key: (i+1).to_string().into(),
            thumb: slint::Image::from_rgb8(pixels), outgoing: true, ..Default::default()
        }
    }).collect::<Vec<_>>();
    telegram.set_messages(slint::ModelRc::new(slint::VecModel::from(messages)));
    draw(350);
    let image = draw(100);
    let positions = colors.map(|color| {
        let (mut x, mut y, mut n) = (0usize, 0usize, 0usize);
        for (i,p) in image.as_slice().iter().enumerate() {
            if [p.r,p.g,p.b] == color {
                x += i % 360;
                y += i / 360;
                n += 1;
            }
        }
        assert!(n > 1500, "missing tile {color:?} (area {n})");
        (x / n, y / n)
    });
    let [a,b,c,d,e] = positions;
    assert!(a.0 < b.0 && c.0 < d.0 && d.0 < e.0, "{positions:?}");
    assert!(a.1.abs_diff(b.1) < 8 && c.1.abs_diff(e.1) < 8 && c.1.abs_diff(d.1) < 8, "{positions:?}");
    assert!((70..160).contains(&c.1.saturating_sub(a.1)), "{positions:?}");

    // Materialize the floating strips, both at startup and after replacing
    // the folder model. Measuring a folder via its own viewport recursed.
    let dock = ui.global::<crate::Dock>();
    let audio = ui.global::<crate::Recorder>();
    audio.set_audio_kind(6);
    audio.set_track("Track".into());
    audio.set_artist("Artist".into());
    audio.set_playing("62".into());
    audio.invoke_stop(false);
    assert_eq!(audio.get_audio_kind(), 6, "composer dismissal must not stop music");
    telegram.set_selected(0);
    for n in [2, 8, 2] {
        let names = (1..=n).map(|i| if i == 1 { "A".into() } else { format!("Long folder {i}").into() })
            .collect::<Vec<slint::SharedString>>();
        dock.set_names(slint::ModelRc::new(slint::VecModel::from(names)));
        dock.set_counts(slint::ModelRc::new(slint::VecModel::from(vec![2, 99])));
        dock.set_folder(n);
        draw(350);
        draw(32);
        let short = item("A").geometry().size.width;
        let long = item("Long folder 2").geometry().size.width;
        assert!(long > short + 20., "folder sizes {short} / {long}");
    }
    telegram.set_selected(17);
    let pins = (1..=2).map(|i| crate::PinnedRow {
        key: i.to_string().into(), body: format!("Pin {i}").into(), ..Default::default()
    }).collect::<Vec<_>>();
    dock.set_total(2);
    dock.set_head(pins[0].clone());
    dock.set_rows(slint::ModelRc::new(slint::VecModel::from(pins)));
    draw(350);
    let requests = Rc::new(Cell::new(0));
    let calls = requests.clone();
    dock.on_pins(move |action,_| {
        if action == "more" { calls.set(calls.get() + 1); }
    });
    dock.set_more(true);
    draw(50);
    assert_eq!(requests.get(), 0, "hidden list must not request old messages");
    dock.set_panel(true);
    draw(350);
    draw(60);
    draw(60);
    assert_eq!(requests.get(), 1, "prefetch once while waiting for the result");
    dock.set_more(false);
    dock.set_busy(false);
    dock.set_searching(true);
    draw(50);
    telegram.invoke_back();
    assert!(dock.get_panel() && !dock.get_searching());
    telegram.invoke_back();
    assert!(!dock.get_panel());
    assert_eq!(telegram.get_selected(),17);
    audio.invoke_transport(0);
    assert_eq!(audio.get_audio_kind(),0);

    // Reordering Settings must not start a screen transition. Sample the
    // display position during the animation, not just at its endpoints.
    telegram.set_selected(0);
    let prefs = ui.global::<Preferences>();
    prefs.set_reduce_navigation(false);
    telegram.invoke_navigate(2);
    draw(16);
    draw(400);
    telegram.invoke_settings_page(8, "Tabs".into());
    draw(16);
    draw(400);
    let button = if find(ItemRc::new(WindowInner::from_pub(ui.window()).component(), 0),
        "Move up · Settings").is_some() { "Move up · Settings" } else { "Выше · Настройки" };
    let before = center(button);
    prefs.set_tab_routes(slint::ModelRc::new(slint::VecModel::from(vec![4,1,2,0])));
    for delay in [1, 16, 48, 96, 120] {
        draw(delay);
        let after = center(button);
        assert!(after.y < before.y && (before.x-after.x).abs() < 1., "unstable editor {before:?} -> {after:?}");
    }
}
