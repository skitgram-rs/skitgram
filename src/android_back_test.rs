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
    down();
    up();
    assert_eq!(telegram.get_selected(), 0, "a fresh Back after closing layers may navigate");
}
