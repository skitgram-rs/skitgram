//! Offline regression: production StickerTray, virtual packs/tiles, real Slint hit-testing.
//! Run: cargo test --features private-client --test picker_tray -- --test-threads=1
#![cfg(all(feature = "private-client", not(target_os = "android")))]
slint::slint! {
 import { Metrics, Preferences, Motion } from "../ui/theme.slint";
 import { StickerPanel, StickerTray, StickerPack, StickerItem, EmojiChoice, StickerSection, StickerChip } from "../ui/sticker-panel.slint";
 import { Conversation } from "../ui/conversation.slint";
 export {Metrics, Preferences, StickerPanel, StickerPack, StickerItem, EmojiChoice, StickerSection, StickerChip}
 export component Fixture inherits Window {
    in property<length> test-width:360px;
    in property<length> test-height:424px;
    in property<length> test-sidebar;
    width:root.test-width; height:root.test-height;
    in-out property<length> safe:24px;
    in-out property<int> chosen:-1;
    in-out property<string> inserted;
    in-out property<bool> conversation;
    in-out property<length> ime-size;
    // Android-like host resize for the premium regression only. Fixed height
    // remains the default for all other fixture scenarios.
    in-out property<bool> premium-probe;
    in-out property<bool> premium-expanded;
    private property<float> premium-progress:root.premium-expanded ? 1 : 0;
    animate premium-progress {duration:root.premium-expanded ? 210ms : 190ms; easing:Motion.glide;}
    if root.conversation: Conversation {
        x:parent.width<760px ? 0px : root.test-sidebar;
        width:parent.width - self.x; height:parent.height - root.ime-size; shown:true; live:true;
        compact:parent.width<760px; resting-height:parent.height - root.safe; sidebar:self.x;
        navigation-inset:Metrics.mobile ? root.safe : 0px; keyboard-visible:root.ime-size>0px;
    }
    if !root.conversation: StickerTray {
        width:parent.width;
        height:root.premium-probe && Metrics.mobile ? 210px + 60px*root.premium-progress : parent.height;
        y:parent.height - self.height;
        live:true;
        bottom-sheet:!root.premium-probe || Metrics.mobile;
        wide-desktop:root.premium-probe && !Metrics.mobile && parent.width>=760px;
        bottom-fill:!root.premium-probe || Metrics.mobile ? root.safe : 0px;choose(i)=>{root.chosen=i;}
        insert(symbol)=>{root.inserted=symbol;}
    }
 }
}
use i_slint_core::{
    accessibility::AccessibleStringProperty::Label, input::MouseEvent, item_tree::ItemRc,
    items::AccessibleRole, lengths::logical_point_from_api, window::WindowInner,
};
use slint::platform::{
    self,
    software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    Platform, PointerEventButton, WindowAdapter, WindowEvent,
};
use slint::{ComponentHandle, LogicalPosition, Model, ModelRc, PhysicalSize, Rgb8Pixel, VecModel};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};
struct Off(Rc<MinimalSoftwareWindow>, Rc<Cell<u64>>);
impl Platform for Off {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(self.1.get())
    }
}
fn node(n: ItemRc, label: &str, button: bool) -> Option<ItemRc> {
    if (!button || n.accessible_role() == AccessibleRole::Button)
        && n.accessible_string_property(Label)
            .is_some_and(|s| s.as_str() == label)
    {
        return Some(n);
    }
    let mut c = n.first_child();
    while let Some(v) = c {
        c = v.next_sibling();
        if let Some(found) = node(v, label, button) {
            return Some(found);
        }
    }
    None
}
struct App {
    ui: Fixture,
    w: Rc<MinimalSoftwareWindow>,
    ms: Rc<Cell<u64>>,
}
impl App {
    fn new() -> Self {
        Self::new_fixture(false, true, 360, 424)
    }
    fn new_fixture(conv: bool, mobile: bool, width: u32, height: u32) -> Self {
        let w = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let ms = Rc::new(Cell::new(1));
        platform::set_platform(Box::new(Off(w.clone(), ms.clone()))).unwrap();
        let ui = Fixture::new().unwrap();
        ui.set_test_width(width as f32);
        ui.set_test_height(height as f32);
        let m = ui.global::<Metrics>();
        m.set_mobile(mobile);
        ui.set_conversation(conv);
        let sp = ui.global::<StickerPanel>();
        sp.set_tab(0);
        sp.on_catalog_position(|_, _, _, _, _| -1.);
        let packs = (0..35)
            .map(|i| StickerPack {
                key: if i == 0 {
                    "recent".into()
                } else {
                    format!("pack:{i}").into()
                },
                label: format!("P{i}").into(),
                mark: if i == 0 { "◷".into() } else { "*".into() },
                ..Default::default()
            })
            .collect::<Vec<_>>();
        sp.set_packs(ModelRc::new(VecModel::from(packs)));
        sp.set_items(ModelRc::new(VecModel::from(
            (0..if conv { 140 } else { 32 })
                .map(|i| StickerItem {
                    label: format!("T{i}").into(),
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        )));
        ui.show().unwrap();
        ui.window().set_size(PhysicalSize::new(width, height));
        let a = Self { w, ms, ui };
        a.frame(16);
        a
    }
    fn frame(&self, dt: u64) -> Vec<Rgb8Pixel> {
        self.ms.set(self.ms.get() + dt);
        platform::update_timers_and_animations();
        let size = self.ui.window().size();
        let stride = size.width as usize;
        let mut buf = vec![Rgb8Pixel::default(); stride * size.height as usize];
        self.w.request_redraw();
        assert!(self.w.draw_if_needed(|r| {
            r.render(&mut buf, stride);
        }));
        buf
    }
    fn rect(&self, label: &str) -> Option<(f32, f32, f32, f32)> {
        self.rect_role(label, false)
    }
    fn rect_role(&self, label: &str, button: bool) -> Option<(f32, f32, f32, f32)> {
        let n = node(
            ItemRc::new(WindowInner::from_pub(self.ui.window()).component(), 0),
            label,
            button,
        )?;
        let g = n.geometry();
        let pt = n.map_to_window(g.origin);
        Some((pt.x, pt.y, g.size.width, g.size.height))
    }
    fn offset(&self) -> f32 {
        for i in 0..35 {
            if let Some((x, _, _, _)) = self.rect(&format!("P{i}")) {
                return x - 8. - 42. * i as f32;
            }
        }
        panic!("empty rail")
    }
    fn ev(&self, kind: u8, x: f32, y: f32) {
        let p = logical_point_from_api(LogicalPosition::new(x, y));
        let m = self.ui.global::<Metrics>();
        m.set_touch_y(y);
        let runtime = WindowInner::from_pub(self.ui.window());
        match kind {
            0 => {
                m.set_gesture(m.get_gesture() + 1);
                m.set_touching(true);
                runtime.process_mouse_input(MouseEvent::Pressed {
                    position: p,
                    button: PointerEventButton::Left,
                    click_count: 0,
                    is_touch: true,
                });
            }
            1 => {
                runtime.process_mouse_input(MouseEvent::Moved {
                    position: p,
                    is_touch: true,
                });
            }
            _ => {
                m.set_touching(false);
                runtime.process_mouse_input(MouseEvent::Released {
                    position: p,
                    button: PointerEventButton::Left,
                    click_count: 0,
                    is_touch: true,
                });
            }
        }
    }
    fn swipe(&self, y: f32, dx: f32, dy: f32) {
        self.ev(0, 200., y);
        for s in 1..=4 {
            self.frame(12);
            self.ev(1, 200. + dx * s as f32 / 4., y + dy * s as f32 / 4.)
        }
        self.frame(4);
        self.ev(2, 200. + dx, y + dy);
    }
}
#[test]
fn actual_pack_swipe_follows_and_coasts_without_tapping_or_scrolling_parent() {
    let a = App::new();
    let (_, top, _, h) = a.rect("P0").unwrap();
    let y = top + h / 2.;
    let initial = a.offset();
    let tile_y = a.rect("T0").unwrap().1;
    a.swipe(y, -132., -72.);
    let end = a.offset();
    assert!(
        ((end - initial) + 132.).abs() < 3.,
        "direct follow: before {initial} after {end}"
    );
    assert!(
        (a.rect("T0").unwrap().1 - tile_y).abs() < 1.,
        "vertical drift"
    );
    assert_eq!(a.ui.global::<StickerPanel>().get_pack().as_str(), "");
    a.frame(75);
    let later = a.offset();
    assert!(later < end - 30., "coast distance: {end} -> {later}");
    a.ev(0, 150., y);
    let stop = a.offset();
    a.frame(70);
    a.ev(2, 150., y);
    a.frame(75);
    assert!((a.offset() - stop).abs() < 1., "second touch stops");
    assert_eq!(a.ui.global::<StickerPanel>().get_pack().as_str(), "");
    a.swipe(y, 1600., -50.);
    a.frame(60);
    assert!((a.offset() - initial).abs() < 1., "edge clamp");
    assert_eq!(a.ui.global::<StickerPanel>().get_pack().as_str(), "");
    a.ev(0, 26., y);
    a.frame(10);
    a.ev(2, 26., y);
    a.frame(16);
    assert_eq!(a.ui.global::<StickerPanel>().get_pack().as_str(), "recent");
}
#[test]
fn floating_controls_leave_grid_visible_and_last_row_clickable() {
    let a = App::new();
    let safe_top = 400.;
    let gif = a.rect("GIF").unwrap();
    assert!(gif.1 + gif.3 < safe_top + 1.);
    // With the selector visible, the left cell beside it should be tappable at y=380;
    // an opaque full-width dock intercepts that tap in the old layout.
    a.ev(0, 37., 380.);
    a.frame(15);
    a.ev(2, 37., 380.);
    a.frame(16);
    assert!(
        a.ui.get_chosen() >= 0,
        "bottom strip beside visible pill must belong to grid"
    );
    // Reach end, wait until momentum settles, and verify last tile can be tapped.
    for _ in 0..5 {
        a.swipe(320., 0., -180.);
        a.frame(300);
    }
    let (mx, my, mw, mh) = a.rect("T29").expect("center sticker of last row");
    assert!(
        my + mh <= safe_top - 34.,
        "central stickers can be brought above visible selector"
    );
    a.ev(0, mx + mw / 2., my + mh / 2.);
    a.frame(14);
    a.ev(2, mx + mw / 2., my + mh / 2.);
    a.frame(16);
    assert_eq!(a.ui.get_chosen(), 29);
    let (x, y, w, h) = a.rect("T31").expect("last fixture sticker present");
    assert!(
        y >= 0. && y + h <= safe_top + 0.1,
        "tile not fully visible: y={y} h={h}"
    );
    a.ev(0, x + w / 2., y + h / 2.);
    a.frame(14);
    a.ev(2, x + w / 2., y + h / 2.);
    a.frame(16);
    assert_eq!(a.ui.get_chosen(), 31);
    a.ui.set_chosen(-1);
    a.ev(0, 37., 412.);
    a.frame(14);
    a.ev(2, 37., 412.);
    a.frame(16);
    assert_eq!(
        a.ui.get_chosen(),
        -1,
        "system navigation inset cannot send a sticker"
    );
}
#[test]
fn recent_uses_drawn_clock_not_font() {
    let a = App::new();
    let (x, y, w, h) = a.rect("P0").unwrap();
    let buf = a.frame(20);
    let cx = (x + w / 2.).round() as i32;
    let cy = (y + h / 2.).round() as i32;
    let bright = |x: i32, y: i32| {
        let v = buf[(y * 360 + x) as usize];
        v.r > 90 && v.g > 90 && v.b > 90
    };
    let region = |rx: i32, ry: i32, rad: i32| {
        (-rad..=rad).any(|dx| (-rad..=rad).any(|dy| bright(cx + rx + dx, cy + ry + dy)))
    };
    assert!(
        region(0, -8, 2) && region(-8, 0, 2) && region(8, 0, 2) && region(0, 8, 2),
        "clock outline missing on cardinal points"
    );
    assert!(region(0, -3, 1) && region(2, 1, 1), "clock hands missing");
    assert!(
        !region(-10, -10, 0) && !region(10, 10, 0),
        "not a square tofu"
    );
}

#[test]
fn full_rail_bounds_and_held_release() {
    let a = App::new();
    let (_, top, _, h) = a.rect("P0").unwrap();
    let y = top + h / 2.;
    a.ev(0, 200., y);
    a.frame(20);
    a.ev(1, 182., y);
    a.frame(24);
    a.ev(1, 162., y);
    let at = a.offset();
    assert!((at + 38.).abs() < 1., "slow drag follows finger, was {at}");
    a.frame(180);
    a.ev(2, 162., y);
    a.frame(100);
    assert!(
        (at - a.offset()).abs() < 1.,
        "held release should not fling"
    );
    for _ in 0..5 {
        a.swipe(y, -165., 0.);
        a.frame(210);
    }
    let (x, _, w, _) = a.rect("P34").expect("last pack appears");
    assert!(
        (x + w - 352.).abs() < 1.,
        "index 34 fully visible at end: x={x}, w={w}"
    );
    a.ev(0, x + w / 2., y);
    a.frame(14);
    a.ev(2, x + w / 2., y);
    a.frame(16);
    assert_eq!(a.ui.global::<StickerPanel>().get_pack().as_str(), "pack:34");
}
#[test]
fn desktop_mouse_drag_does_not_pan_or_pick() {
    let a = App::new();
    a.ui.global::<Metrics>().set_mobile(false);
    a.frame(16);
    let (_, top, _, h) = a.rect("P0").unwrap();
    let y = top + h / 2.;
    let pt = |x| logical_point_from_api(LogicalPosition::new(x, y));
    let inner = WindowInner::from_pub(a.ui.window());
    let left = a.offset();
    inner.process_mouse_input(MouseEvent::Pressed {
        position: pt(198.),
        button: PointerEventButton::Left,
        click_count: 0,
        is_touch: false,
    });
    a.frame(12);
    inner.process_mouse_input(MouseEvent::Moved {
        position: pt(92.),
        is_touch: false,
    });
    a.frame(12);
    inner.process_mouse_input(MouseEvent::Released {
        position: pt(92.),
        button: PointerEventButton::Left,
        click_count: 0,
        is_touch: false,
    });
    a.frame(16);
    assert!((a.offset() - left).abs() < 0.1);
    assert_eq!(a.ui.global::<StickerPanel>().get_pack().as_str(), "");
    // A plain click still opens the pack.
    inner.process_mouse_input(MouseEvent::Pressed {
        position: pt(25.),
        button: PointerEventButton::Left,
        click_count: 0,
        is_touch: false,
    });
    inner.process_mouse_input(MouseEvent::Released {
        position: pt(25.),
        button: PointerEventButton::Left,
        click_count: 0,
        is_touch: false,
    });
    assert_eq!(a.ui.global::<StickerPanel>().get_pack().as_str(), "recent");
}

#[test]
fn desktop_uses_grid_row_geometry_and_clamps_to_room_at_high_dpi() {
    let a = App::new_fixture(true, false, 1400, 1050);
    let pane = |i| a.rect_role(&format!("T{i}"), true);
    let (x, y, w, _) = pane(0).expect("first sticker button");
    let (_, composer, _, _) = a.rect_role("Клавиатура", true).expect("composer");
    assert!(a.ui.window().size().width >= 1300, "harness did not resize");
    let mut full_rows = Vec::new();
    for i in 0..50 {
        if let Some((tx, ty, tw, th)) = pane(i) {
            if (tx - x).abs() < 0.5 && ty + th < composer - 6. {
                full_rows.push((i, tx + tw / 2., ty + th / 2.));
            }
        }
    }
    assert_eq!(
        full_rows.len(),
        5,
        "full button rows within picker: {full_rows:?}"
    );
    assert!(x >= 0.0 && w > 70.0 && y > 25.0);
    let last = *full_rows.last().unwrap();
    let sent = Rc::new(Cell::new(-1));
    let output = sent.clone();
    a.ui.global::<StickerPanel>().on_send(move |_, i| {
        output.set(i);
        false
    });
    let pos = logical_point_from_api(LogicalPosition::new(last.1, last.2));
    let runtime = WindowInner::from_pub(a.ui.window());
    runtime.process_mouse_input(MouseEvent::Pressed {
        position: pos,
        button: PointerEventButton::Left,
        click_count: 0,
        is_touch: false,
    });
    runtime.process_mouse_input(MouseEvent::Released {
        position: pos,
        button: PointerEventButton::Left,
        click_count: 0,
        is_touch: false,
    });
    assert_eq!(sent.get(), last.0, "fifth row must actually be clickable");

    let (_, search, _, sh) = a
        .rect("Поиск стикеров")
        .expect("search in regular Windows picker");
    assert!(search + sh <= y);
    a.ui.window()
        .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.5 });
    a.ui.set_test_width(800.);
    a.ui.set_test_height(460.);
    a.ui.window().set_size(PhysicalSize::new(1200, 690));
    a.frame(32);
    let (_, top, _, h) = a
        .rect("Поиск стикеров")
        .expect("search stays accessible at 150% DPI");
    assert!(
        top > 40.0 && top + h < 420.0,
        "short picker left window: {top} {h}"
    );
    let (_, yt, _, ht) = a.rect_role("Стикеры", true).expect("desktop tab button");
    assert!(
        yt >= 0.0 && ht >= 30.0 && yt + ht < top && top + h < 460.,
        "tab y={yt} h={ht}; search y={top} h={h}"
    );
}
#[test]
fn desktop_dual_picker_latches_density_only_on_real_open() {
    let a = App::new_fixture(true, false, 900, 900);
    a.ui.set_test_sidebar(360.0);
    let picker = a.ui.global::<StickerPanel>();
    let pref = a.ui.global::<Preferences>();
    pref.set_windows(true);
    a.frame(32);
    let weak = a.ui.as_weak();
    let rows = picker.get_items();
    let packs = picker.get_packs();
    let old_rows = rows.clone();
    let old_packs = packs.clone();
    picker.on_load(move |_, _| {
        let ui = weak.upgrade().unwrap();
        let p = ui.global::<StickerPanel>();
        p.set_items(old_rows.clone());
        p.set_packs(old_packs.clone());
    });
    let requests = Rc::new(Cell::new(0));
    let out = requests.clone();
    let weak = a.ui.as_weak();
    picker.on_browse(move |_, _, _, _, _| {
        out.set(out.get() + 1);
        let ui = weak.upgrade().unwrap();
        let p = ui.global::<StickerPanel>();
        p.set_items(rows.clone());
        p.set_packs(packs.clone());
    });
    let click_without_frame = |(x, y, w, h): (f32, f32, f32, f32)| {
        let at = logical_point_from_api(LogicalPosition::new(x + w / 2., y + h / 2.));
        let inner = WindowInner::from_pub(a.ui.window());
        inner.process_mouse_input(MouseEvent::Pressed { position: at, button: PointerEventButton::Left, click_count: 0, is_touch: false });
        inner.process_mouse_input(MouseEvent::Released { position: at, button: PointerEventButton::Left, click_count: 0, is_touch: false });
    };
    let click = |rect| {
        click_without_frame(rect);
        a.frame(24);
    };
    let toggle_rect = |open: bool| {
        let names = if open { ["Stickers, emoji, and GIFs", "Стикеры, эмодзи и GIF"] } else { ["Keyboard", "Клавиатура"] };
        a.rect_role(names[0], true).or_else(|| a.rect_role(names[1], true)).expect("composer picker button")
    };
    let toggle = |open: bool| {
        click(toggle_rect(open));
        assert_eq!(picker.get_tab() >= 0, open);
    };
    let resize = |width: u32, height: u32| {
        a.ui.set_test_width(width as f32);
        a.ui.set_test_height(height as f32);
        a.ui.window().set_size(PhysicalSize::new(width, height));
        a.frame(16);
    };
    let search = || {
        a.rect("Search stickers").or_else(|| a.rect("Поиск стикеров")).expect("search in open sticker tab")
    };
    let panel_width = |window_width: f32, inset: f32| window_width - inset - (search().0 - 46.);
    let grid_top = || {
        let (_, sy, _, sh) = search();
        sy + sh + 4.
    };

    toggle(false); // replace the harness's synthetic initial tab with a real open
    toggle(true);
    assert!((panel_width(900., 16.) - 270.).abs() < 1.);
    let pitch = a.rect_role("T3", true).unwrap().1 - a.rect_role("T0", true).unwrap().1;
    assert!((pitch - 254. / 3.).abs() < 1.0);
    click(search());
    a.ui.window().dispatch_event(WindowEvent::KeyPressed { text: "q".into() });
    a.ui.window().dispatch_event(WindowEvent::KeyReleased { text: "q".into() });
    a.frame(300);
    assert!(picker.get_search_focused() && picker.get_query().as_str() == "q");
    assert_eq!(requests.get(), 1, "typed search ran through the fake provider once");
    let req = picker.get_request_id();
    let search_input = || {
        let root = ItemRc::new(WindowInner::from_pub(a.ui.window()).component(), 0);
        node(root.clone(), "Search stickers", false)
            .or_else(|| node(root, "Поиск стикеров", false)).expect("search TextInput")
    };
    let original_input = search_input();
    let panel_bounds = |window_width: f32, inset: f32| {
        // Read actual parent geometry. On desktop bottom-fill is zero, so
        // the content rectangle and the painted panel have the same edges.
        use i_slint_core::item_tree::ParentItemTraversalMode::FindAllParents;
        let x = search().0 - 46.;
        let w = panel_width(window_width, inset);
        let mut parent = search_input().parent_item(FindAllParents);
        loop {
            let item = parent.expect("mounted desktop panel around actual search");
            let g = item.geometry();
            let at = item.map_to_window(g.origin);
            if (at.x - x).abs() < 1.1 && (g.size.width - w).abs() < 1.1 && g.size.height > 100. {
                break (at.y, g.size.height);
            }
            parent = item.parent_item(FindAllParents);
        }
    };
    let opening = panel_bounds(900., 16.);
    let scroll = logical_point_from_api(LogicalPosition::new(835., grid_top() + 40.));
    for _ in 0..26 {
        WindowInner::from_pub(a.ui.window()).process_mouse_input(MouseEvent::Wheel {
            position: scroll, delta_x: 0., delta_y: -17.,
        });
        a.frame(8);
    }
    let y0 = grid_top();
    let (key, initial) = (0..140)
        .filter_map(|id| a.rect_role(&format!("T{id}"), true).map(|(_, y, _, h)| (id, y, h)))
        .find(|&(_, y, h)| y <= y0 + 2. && y + h > y0)
        .map(|(id, y, _)| (id, y - y0)).expect("real nonzero anchor in scrolled body");
    assert!(key >= 12 && initial < -3.);
    for width in [890,880,870,860,850,840,830,820,830,840,850,860,870,880,890,900] {
        resize(width, 900);
        let cap = ((width - 360) as f32 / 2.).min(270.);
        assert!((panel_width(width as f32, 16.) - cap).abs() < 1.1);
        let (_, y, _, h) = a.rect_role(&format!("T{key}"), true).expect("same scrolled tile remains mounted");
        let offset = y - grid_top();
        eprintln!("open resize width={width}, picker={cap} anchor={key} offset={offset:.2}");
        assert!((offset - initial).abs() < 1.1 && offset + h > 0.);
        assert!(picker.get_search_focused() && picker.get_query().as_str() == "q");
        assert_eq!(picker.get_request_id(), req);
        assert!(["GIFs", "GIF"].iter().any(|label| a.rect_role(label, true).is_some()));
    }
    assert_eq!(requests.get(), 1, "resizing did not start a search");
    // Cross 82% in 2px steps in both directions. Below this point a grid
    // reflow is allowed; the outer edge, input identity, and request are not reset.
    let mut previous = panel_width(900., 16.);
    for width in (770..900).step_by(2).rev().chain((772..=900).step_by(2)) {
        resize(width, 900);
        let width_px = width as f32;
        let outer = panel_width(width_px, 16.);
        let cap = ((width_px - 360.) / 2.).min(270.);
        let stock = ((width_px - 360.) / 3.).round();
        assert!((outer - previous).abs() <= 4.5,
            "outer edge jumps at {width}: {previous:.2} -> {outer:.2}");
        assert!(outer >= stock - 1. && outer <= cap + 1.);
        let bounds = panel_bounds(width_px, 16.);
        assert!((bounds.0 - opening.0).abs() < 1.1 && (bounds.1 - opening.1).abs() < 1.1,
            "panel top/height jump at {width}: {opening:?} -> {bounds:?}");
        if width == 804 || width == 802 || width == 770 {
            eprintln!("fit crossing {width}: outer={outer:.2}, stock={stock}, cap={cap}, panel={bounds:?}");
        }
        assert_eq!(search_input(), original_input, "search remounted at {width}");
        assert!(picker.get_search_focused() && picker.get_query().as_str() == "q");
        assert_eq!(picker.get_request_id(), req);
        assert_eq!(requests.get(), 1);
        previous = outer;
    }
    assert!((previous - 270.).abs() < 1.);
    resize(770, 900);
    let search_rect = search();
    let clear = a.rect_role("Clear search", true)
        .or_else(|| a.rect_role("Очистить поиск", true)).expect("clear at released density");
    assert!(search_rect.2 > 70. && search_rect.0 + search_rect.2 <= clear.0 + 1.);
    assert!(clear.2 >= 30. && clear.0 + clear.2 < 770. - 16.);
    click(clear);
    assert!(picker.get_query().is_empty());
    assert_eq!(requests.get(), 2);
    assert_eq!(picker.get_request_id(), req + 1);
    assert_eq!(search_input(), original_input);
    let t0 = a.rect_role("T0", true).expect("top result after actual clear");
    let t2 = a.rect_role("T2", true).expect("second row at released density");
    assert!((t2.1 - t0.1 - (panel_width(770., 16.) - 16.) / 2.).abs() < 1.1,
        "grid did not release its frozen 3-column density");
    click(search());
    a.ui.window().dispatch_event(WindowEvent::KeyPressed { text: "m".into() });
    a.ui.window().dispatch_event(WindowEvent::KeyReleased { text: "m".into() });
    a.frame(300);
    assert!(picker.get_search_focused() && picker.get_query().as_str() == "m");
    assert_eq!(requests.get(), 3);
    assert_eq!(picker.get_request_id(), req + 2);

    // Real available height still wins over the preferred opening height.
    // The resized panel remains just above the same composer anchor.
    resize(900, 620);
    let short = panel_bounds(900., 16.);
    // No status inset in this host. The production 8px header gap less the
    // 6px composer offset leaves the constrained panel two px below action-top.
    let constrained_top = a.ui.global::<Metrics>().get_action_top() + 2.;
    assert!((constrained_top - 18.).abs() < 0.1, "desktop metric precondition");
    assert!((short.0 - constrained_top).abs() < 1.1 && short.1 < opening.1 - 20.);
    assert!(picker.get_search_focused() && picker.get_query().as_str() == "m");
    assert_eq!(picker.get_request_id(), req + 2);
    resize(900, 900);
    let restored = panel_bounds(900., 16.);
    assert!((restored.0 - opening.0).abs() < 1.1 && (restored.1 - opening.1).abs() < 1.1);

    // Reopen before dispatching a frame, after the old session already
    // released its density. The actual composer must select a new epoch.
    click_without_frame(toggle_rect(false));
    assert_eq!(picker.get_tab(), -1);
    click_without_frame(toggle_rect(true));
    assert_eq!(picker.get_tab(), 0);
    a.frame(32);
    resize(820, 900);
    let rapid_pitch = a.rect_role("T3", true).unwrap().1 - a.rect_role("T0", true).unwrap().1;
    assert!((rapid_pitch - 254. / 3.).abs() < 1.1);

    // Keep the shipped compact geometry at its existing breakpoint; once
    // dual-pane was exited, returning to it uses stock until a genuine reopen.
    resize(740, 900);
    assert!((panel_width(740., 10.) - 408.).abs() < 1.);
    resize(900, 900);
    assert!((panel_width(900., 16.) - 180.).abs() < 1.);

    toggle(false);
    resize(1500, 800);
    toggle(true);
    assert!((panel_width(1500., 16.) - 380.).abs() < 1.);
    let (wide_top, wide_h) = panel_bounds(1500., 16.);
    let wide_pitch = (380. - 16.) / 4.;
    assert!((wide_h - (191. + 5. * wide_pitch)).abs() < 1.1, "stock 5-row preferred height");
    let start_y = a.rect_role("T0", true).unwrap().1;
    for row in 0..5 {
        let (_, y, _, h) = a.rect_role(&format!("T{}", row * 4), true).expect("five rendered wide rows");
        assert!((y - start_y - row as f32 * wide_pitch).abs() < 1.1 && y + h <= wide_top + wide_h + 1.);
    }
    if let Some((_, y, _, h)) = a.rect_role("T20", true) {
        assert!(y + h > wide_top + wide_h - 1., "only five full wide rows");
    }
    toggle(false);
    resize(900, 900);
    toggle(true);
    assert!((panel_width(900., 16.) - 270.).abs() < 1.);
    a.ui.window().dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.5 });
    a.ui.window().set_size(PhysicalSize::new(1350,1350));
    a.frame(32);
    assert!((panel_width(900., 16.) - 270.).abs() < 1.1);
    a.ui.window().dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.0 });
    resize(900, 900);
    toggle(false);

    pref.set_windows(false);
    toggle(true);
    assert!((panel_width(900., 16.) - 180.).abs() < 1., "non-Windows dual keeps exact third");
    toggle(false);
    pref.set_windows(true);
    resize(640, 900);
    toggle(true);
    assert!((panel_width(640., 10.) - 408.).abs() < 1., "narrow Windows unchanged");
    toggle(false);
    a.ui.global::<Metrics>().set_mobile(true);
    toggle(true);
    assert!((search().0 - 46.).abs() < 1.1, "Android remains full-width");
}

#[test]
fn actual_mobile_sheet_animates_both_ways_keeps_offset_and_resets_on_close() {
    let a = App::new_fixture(true, true, 360, 850);
    let tray_top = || a.rect("P0").unwrap().1;
    let offset = || a.rect("T8").unwrap().1 - tray_top();
    let compact = tray_top();
    assert!(
        compact > 440. && compact < 570.,
        "fixture not at compact geometry: {compact}"
    );
    let initial = offset();
    a.swipe(compact + 165., 0., -72.);
    let during1 = tray_top();
    a.frame(40);
    let during2 = tray_top();
    a.frame(250);
    let expanded = tray_top();
    assert!(
        compact > during1 && during1 > during2 && during2 > expanded,
        "distinct frames {compact} {during1} {during2} {expanded}"
    );
    assert!(
        (850.0 - expanded - 425.).abs() < 8.,
        "half-height ends at {expanded}"
    );
    assert!(
        initial - offset() > 50. && initial - offset() < 95.,
        "row anchor changed by {}",
        initial - offset()
    );
    a.swipe(expanded + 101., 0., 92.);
    let retreat = tray_top();
    a.frame(52);
    let later = tray_top();
    a.frame(250);
    assert!(
        retreat > expanded
            && later > retreat
            && compact > later
            && (tray_top() - compact).abs() < 1.0,
        "animated shrink: {expanded} {retreat} {later} {} ({compact})",
        tray_top()
    );
    assert!(
        (offset() - initial).abs() < 1.,
        "returns to first row only after actual reverse"
    );

    // Reverse the gesture while the sheet is still animating upward.
    a.swipe(compact + 155., 0., -66.);
    let growing = tray_top();
    assert!(growing < compact && growing > expanded);
    a.swipe(growing + 102., 0., 95.);
    a.frame(230);
    assert!(
        (tray_top() - compact).abs() < 1.,
        "quick reversal settles at compact"
    );
    // A horizontal swipe in the sibling rail cannot drive sheet height.
    let ay = tray_top();
    let before_strip = a.rect("Поиск стикеров").unwrap().1;
    a.swipe(ay + 12., -100., -40.);
    a.frame(240);
    let (_, sy, _, _) = a.rect("Поиск стикеров").unwrap();
    assert!(
        (sy - before_strip).abs() < 0.5,
        "pack drag altered sheet height: {sy}"
    );

    // Reopen by the same state transition MainWindow uses on Back.
    let p = a.ui.global::<StickerPanel>();
    p.set_tab(-1);
    a.frame(35);
    assert!(a.rect("Поиск стикеров").is_none());
    p.set_tab(0);
    a.frame(250);
    assert!(
        (tray_top() - compact).abs() < 1.,
        "reopen should not retain expanded state"
    );
}
#[test]
fn mobile_search_keeps_focus_without_opening_sheet_or_hiding_navigation_area() {
    let a = App::new_fixture(true, true, 360, 850);
    let (x, y, w, h) = a.rect("Поиск стикеров").unwrap();
    a.ev(0, x + w / 2., y + h / 2.);
    a.frame(16);
    a.ev(2, x + w / 2., y + h / 2.);
    a.frame(16);
    assert!(a.ui.global::<StickerPanel>().get_search_focused());
    a.ui.set_ime_size(320.);
    a.frame(250);
    let (_, y, _, h) = a.rect("Поиск стикеров").unwrap();
    assert!(
        y > 10. && y + h < 530. - 24.,
        "search above keyboard: {y} {h}"
    );
    a.swipe(y + h + 56., 0., -58.);
    a.frame(190);
    assert!(a.ui.global::<StickerPanel>().get_search_focused());
    let after = a.rect("Поиск стикеров").unwrap().1;
    assert!(
        (after - y).abs() < 0.5,
        "typing geometry must not auto-expand"
    );
}

#[test]
fn short_catalog_does_not_expand_and_reduced_motion_respects_both_snap_points() {
    let a = App::new_fixture(true, true, 360, 850);
    let p = a.ui.global::<StickerPanel>();
    let tiles = |n: i32| {
        ModelRc::new(VecModel::from(
            (0..n)
                .map(|i| StickerItem {
                    label: format!("T{i}").into(),
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        ))
    };
    let top = || a.rect("Поиск стикеров").unwrap().1;
    p.set_items(tiles(8));
    a.frame(30);
    let compact = top();
    a.swipe(compact + 130., 0., -80.);
    a.frame(300);
    assert!(
        (top() - compact).abs() < 0.5,
        "short list must remain compact"
    );
    p.set_items(tiles(140));
    a.ui.global::<Preferences>().set_reduce_navigation(true);
    a.frame(30);
    a.swipe(compact + 120., 0., -78.);
    let expanded = top();
    assert!(
        compact - expanded > 75.,
        "reduced motion goes directly to expanded: {compact} {expanded}"
    );
    a.frame(75);
    assert!(
        (top() - expanded).abs() < 0.5,
        "no delayed animation with reduced motion"
    );
    a.swipe(expanded + 105., 0., 95.);
    a.frame(1);
    assert!(
        (top() - compact).abs() < 0.5,
        "reduced motion goes directly back to compact"
    );
}

#[test]
fn premium_is_one_horizontal_row_with_a_non_sending_exact_pack_tap() {
    let a = App::new();
    let panel = a.ui.global::<StickerPanel>();
    let original_catalog = panel.get_items();
    assert_eq!(original_catalog.row_count(), 32);
    for id in 0..32 {
        assert_eq!(original_catalog.row_data(id).unwrap().label.as_str(), format!("T{id}"));
    }
    let reqs = Rc::new(RefCell::new(Vec::new()));
    let out = reqs.clone();
    panel.on_browse(move |_, _, pack, _, _| out.borrow_mut().push(pack.to_string()));
    let sent = Rc::new(Cell::new(false));
    let out = sent.clone();
    panel.on_send(move |_, _| {
        out.set(true);
        false
    });
    let packs = |rename_premium: bool| {
        let mut rows = vec![
            StickerPack {
                key: "recent".into(),
                label: "P0".into(),
                ..Default::default()
            },
            StickerPack {
                key: "set:42".into(),
                label: "P1".into(),
                ..Default::default()
            },
        ];
        // Twelve 42px cells don't fit in the 344px mobile viewport.
        rows.extend((0..12).map(|i| StickerPack {
            key: format!("premium:{}", 9007199254740993_u64 + i).into(),
            label: if rename_premium {
                format!("A different long screen-reader name for premium pack {i}").into()
            } else if i < 2 {
                "Same title".into()
            } else {
                format!("Actual pack {i}").into()
            },
            ..Default::default()
        }));
        ModelRc::new(VecModel::from(rows))
    };
    panel.set_packs(packs(false));
    panel.set_premium_count(12);
    let initial = a.frame(260);
    let (own_x, own_y, own_w, own_h) = a.rect_role("P0", true).unwrap();
    let own_next_x = a.rect_role("P1", true).unwrap().0;
    let (x, y, w, h) = a
        .rect_role("Same title", true)
        .expect("first featured icon retains its accessible name");
    let (tx, ty, _, _) = a.rect_role("Actual pack 2", true).unwrap();
    assert!(
        (ty - y).abs() < 0.5 && (tx - x - 2. * (own_next_x - own_x)).abs() < 0.5
            && (w - own_w).abs() < 0.5 && (h - own_h).abs() < 0.5
            && (own_w - 42.).abs() < 0.5 && own_y < y,
        "popular sets use the same compact row geometries as own packs"
    );
    let grid_y = a.rect("T0").unwrap().1;
    assert!(grid_y > y + h, "regular stickers follow the premium row");

    // Change the ARIA names only: the names must still be readable by the item
    // tree, but changing them must leave every rendered pixel unchanged.
    panel.set_packs(packs(true));
    let renamed = a.frame(260);
    assert!(a
        .rect_role("A different long screen-reader name for premium pack 0", true)
        .is_some());
    assert!(initial.len() == renamed.len()
        && initial.iter().zip(&renamed).all(|(l, r)| l.r == r.r && l.g == r.g && l.b == r.b));
    panel.set_packs(packs(false));
    a.frame(260);

    a.swipe(y + h / 2., -130., -50.);
    a.frame(530);
    assert!(a.rect_role("Actual pack 2", true).unwrap().0 < tx - 90.);
    assert!((a.rect("T0").unwrap().1 - grid_y).abs() < 0.5);
    assert!(reqs.borrow().is_empty(), "horizontal motion must not open a pack");

    // Return the rail to its start without generating an open gesture.
    a.ev(0, 200., y + h / 2.);
    a.frame(18);
    a.ev(1, 1400., y + h / 2.);
    a.frame(120);
    a.ev(2, 1400., y + h / 2.);
    a.frame(530);
    let hit = a.rect_role("Same title", true).unwrap();
    assert!((hit.0 - x).abs() < 0.5, "row returned to first icon");

    let sx = x + w + w / 2.;
    let sy = y + h / 2.;
    a.ev(0, sx, sy);
    a.frame(16);
    a.ev(2, sx, sy);
    a.frame(16);
    assert_eq!(&*reqs.borrow(), &["premium:9007199254740994"]);
    assert!(!sent.get() && a.ui.get_chosen() == -1, "icon tap never sends a sticker");
    assert!(a.rect_role("Same title", true).is_none());
    let (bx, by, bw, bh) = a
        .rect_role("All Stickers", true)
        .or_else(|| a.rect_role("Все стикеры", true))
        .expect("back to catalogue");
    a.ev(0, bx + bw / 2., by + bh / 2.);
    a.frame(16);
    a.ev(2, bx + bw / 2., by + bh / 2.);
    a.frame(16);
    assert_eq!(&*reqs.borrow(), &["premium:9007199254740994", ""]);

    // Exercise narrow and wide Windows semantics with real StickerTray renders.
    // These are the production width/mobile branch inputs, not a Windows APK run.
    a.ui.set_premium_probe(true);
    a.ui.global::<Metrics>().set_mobile(false);
    for width in [360_u32, 900] {
        a.ui.set_test_width(width as f32);
        a.ui.window().set_size(PhysicalSize::new(width, 424));
        panel.set_packs(packs(false));
        let labeled = a.frame(260);
        let (dx, dy, dw, dh) = a.rect_role("Same title", true).unwrap();
        let (nx, ny, _, _) = a.rect_role("Actual pack 2", true).unwrap();
        assert!(
            (dw - 112.).abs() < 0.5 && (dh - 85.).abs() < 0.5
                && (nx - dx - 224.).abs() < 0.5 && (ny - dy).abs() < 0.5,
            "unchanged Windows cards at width {width}"
        );
        panel.set_packs(packs(true));
        let relabeled = a.frame(260);
        assert!(labeled.iter().zip(&relabeled).any(|(l, r)| l.r != r.r || l.g != r.g || l.b != r.b));
    }

    a.ui.global::<Metrics>().set_mobile(true);
    a.ui.set_test_width(360.);
    a.ui.window().set_size(PhysicalSize::new(360, 424));
    panel.set_packs(packs(false));
    a.frame(300);
    // Opening the exact set and returning invoke refresh(), which empties
    // the model; the fake provider has recorded Back but hasn't replied.
    // Deliver the exact original model as that catalog's fake response.
    assert_eq!(panel.get_request_id() > 0, true);
    assert_eq!(panel.get_items().row_count(), 0, "Back should still clear pending results");
    panel.set_request_id(panel.get_request_id() + 1);
    panel.set_items(original_catalog);
    assert_eq!(panel.get_items().row_count(), 32);
    assert_eq!(panel.get_pack().as_str(), "");
    assert_eq!(&*reqs.borrow(), &["premium:9007199254740994", ""]);
    assert!(!sent.get() && a.ui.get_chosen() == -1);
    // No requests, rewinds, or programmatic moves during either resize.
    a.frame(32);
    let anchor = |phase: &str, sample: usize, tracked: Option<usize>| {
        let (_, py, _, ph) = a.rect_role("P0", true).expect("own rail hit observes host height");
        // P0 starts 2px into the tray. Pack hit height + 4px gives its bar;
        // the search row expands independently at the 205px threshold.
        assert!((ph - 30.).abs() < 0.5 || (ph - 40.).abs() < 0.5, "unexpected mobile pack-fit: {ph}");
        let query = if ph < 35. { 36. } else { 40. };
        let grid_y = py - 2. + ph + 4. + query;
        let floor = 424. - a.ui.get_safe();
        let stride = (360. - 16.) / 4.;
        let mounted = (0..32)
            .filter_map(|id| a.rect_role(&format!("T{id}"), true).map(|(_x, y, _w, h)| (id, y, h)))
            .collect::<Vec<_>>();
        let is_visible = |y: f32, h: f32| y + h > grid_y + 0.25 && y < floor - 0.25;
        let observed = mounted.iter().copied().find(|&(_, y, h)| is_visible(y, h));
        let tracked_rect = tracked.and_then(|id| {
            mounted.iter().copied().find(|&(key, _, _)| key == id)
        });
        eprintln!(
            "{phase} frame={sample:02} rail_y={py:.2} rail_h={ph:.2} grid_y={grid_y:.2} floor={floor:.2} mounted={} visible={observed:?} tracked={tracked_rect:?}",
            mounted.len()
        );
        let (top_id, top_y, _) = observed.expect("need an actual mounted row intersecting the usable viewport in every sample");
        let normalize = |id: usize, y: f32| y - grid_y - 2. - (id / 4) as f32 * stride;
        let world_origin = normalize(top_id, top_y);
        if tracked.is_some() {
            let (id, y, h) = tracked_rect.expect("the anchored stable sticker must stay mounted throughout resize");
            assert!(is_visible(y, h), "anchored item T{id} left visible viewport in {phase}/{sample}");
            assert!(
                (normalize(id, y) - world_origin).abs() < 0.5,
                "top row and stable tracked item disagree on catalog anchor in {phase}/{sample}"
            );
        }
        eprintln!("{phase} frame={sample:02} top=T{top_id} normalized={world_origin:.2}");
        (world_origin, py, ph, top_id)
    };
    let (at_top, short_y, short_h, _) = anchor("short", 0, None);
    assert!((short_h - 30.).abs() < 0.5 && (at_top - 76.).abs() < 0.5, "compact catalog must start below the exact 76px Premium reserve");

    // Controlled vertical drag below the horizontal rail; hold before release
    // so the test observes a stationary nonzero offset, not a flinging target.
    let drag_x = 36.; // outside the central selector's input surface
    let drag_y = short_y + 169.;
    a.ev(0, drag_x, drag_y);
    a.frame(24);
    a.ev(1, drag_x, drag_y - 12.);
    a.frame(24);
    a.ev(1, drag_x, drag_y - 28.);
    a.frame(150);
    a.ev(2, drag_x, drag_y - 28.);
    a.frame(540);
    let (held, _, _, anchor_id) = anchor("settled-drag", 0, None);
    assert!((5.0..60.0).contains(&(at_top - held)), "fixture needs a real nonzero exposed-row offset, {at_top} -> {held}");

    for (expanded, phase) in [(true, "grow"), (false, "shrink")] {
        let (_, start_y, start_h, _) = anchor(phase, 0, Some(anchor_id));
        a.ui.set_premium_expanded(expanded);
        let mut previous_y = start_y;
        let mut distinct_mid = 0;
        let mut crossed = false;
        for sample in 1..=15 {
            a.frame(16);
            let (normalized, y, h, _) = anchor(phase, sample, Some(anchor_id));
            let dy = y - previous_y;
            assert!(if expanded { dy <= 0.75 } else { dy >= -0.75 }, "{phase} frame {sample} moved against target");
            if (y - start_y).abs() > 0.5 && (y - start_y).abs() < 59.5 && dy.abs() > 0.25 {
                distinct_mid += 1;
            }
            previous_y = y;
            crossed |= (h - start_h).abs() > 5.;
            assert!((normalized - held).abs() < 1., "Premium reservation must not shift offset while content crosses 205px: {phase}/{sample}, {held} -> {normalized}");
        }
        let (_, end_y, end_h, _) = anchor(phase, 16, Some(anchor_id));
        let expected_h = if expanded { 40. } else { 30. };
        assert!(distinct_mid >= 2 && crossed && (end_h - expected_h).abs() < 0.5, "{phase}: endpoint, threshold crossing, and intermediate steps required");
        let travel = if expanded { start_y - end_y } else { end_y - start_y };
        assert!((travel - 60.).abs() < 0.5, "{phase}: must reach correct endpoint, {travel}");
    }
    assert_eq!(&*reqs.borrow(), &["premium:9007199254740994", ""]);
    assert!(!sent.get() && a.ui.get_chosen() == -1, "resize and drag are not new picker actions");
}

#[path = "../src/telegram/live/emoji_catalog.rs"]
mod ordinary_emoji;
#[test]
fn ordinary_emoji_makes_exact_catalogue_values_selectable_without_tdlib() {
    let a = App::new();
    let panel = a.ui.global::<StickerPanel>();
    let catalogue = Rc::new(RefCell::new(ordinary_emoji::Catalog::new(None)));
    let weak = a.ui.as_weak();
    let source = catalogue.clone();
    panel.set_local_catalog(true);
    panel.on_emoji_filter(move |query, group| {
        let v = source.borrow().view(query.as_str(), group.as_str());
        let Some(ui) = weak.upgrade() else { return };
        let p = ui.global::<StickerPanel>();
        let rows = (0..v.rows.len())
            .filter_map(|i| v.rows.get(i))
            .map(|(value, name)| EmojiChoice {
                value: value.into(),
                name: name.into(),
            })
            .collect::<Vec<_>>();
        p.set_emoji_items(ModelRc::new(VecModel::from(rows)));
        p.set_emoji_sections(ModelRc::new(VecModel::from(
            v.sections
                .into_iter()
                .map(|s| StickerSection {
                    key: s.key.into(),
                    label: s.label.into(),
                    title_kind: p.invoke_emoji_category_kind(s.key.into()),
                    first: s.first as i32,
                    count: s.count as i32,
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        )));
    });
    let updated = catalogue.clone();
    panel.on_emoji_remember(move |value| {
        updated.borrow_mut().remember(value.as_str());
    });
    panel.on_browse(|_, _, _, _, _| panic!("normal emoji search must not ask Telegram"));
    panel.set_emoji_categories(ModelRc::new(VecModel::from(
        ordinary_emoji::groups()
            .map(|(key, label, symbol)| StickerChip {
                key: key.into(),
                label: label.into(),
                symbol: symbol.into(),
            })
            .collect::<Vec<_>>(),
    )));
    panel.invoke_show(1, false);
    a.frame(32);
    assert_eq!(panel.get_emoji_items().row_count(), 3972);
    let tail = panel.get_emoji_items().row_data(3971).unwrap();
    assert!(
        a.rect_role(&format!("{} · {}", tail.value, tail.name), true)
            .is_none(),
        "catalogue tail is not mounted at top"
    );
    let (x, y, w, h) = a.rect("Поиск эмодзи").unwrap();
    a.ev(0, x + w / 2., y + h / 2.);
    a.frame(16);
    a.ev(2, x + w / 2., y + h / 2.);
    a.frame(16);
    assert!(panel.get_search_focused());
    for c in ["м", "а", "я", "к"] {
        a.ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: c.into() });
    }
    a.frame(310);
    let lighthouse = panel
        .get_emoji_items()
        .row_data(0)
        .expect("local CLDR search matches");
    assert_eq!(lighthouse.value.as_str(), "\u{1f6d9}");
    let accessible = format!("{} · {}", lighthouse.value, lighthouse.name);
    let (x, y, w, h) = a
        .rect_role(&accessible, true)
        .expect("glyph remains selectable even if fallback font lacks it");
    a.ev(0, x + w / 2., y + h / 2.);
    a.frame(16);
    a.ev(2, x + w / 2., y + h / 2.);
    a.frame(16);
    assert_eq!(a.ui.get_inserted().as_str(), "\u{1f6d9}");
    panel.invoke_emoji_filter("".into(), "recent".into());
    assert_eq!(
        panel.get_emoji_items().row_data(0).unwrap().value.as_str(),
        "\u{1f6d9}"
    );
    for exact in ["❤️", "1️⃣", "👨‍👩‍👧‍👦", "👍🏽", tail.value.as_str()]
    {
        panel.invoke_emoji_filter(exact.into(), "".into());
        a.frame(16);
        let row = panel.get_emoji_items().row_data(0).unwrap();
        assert_eq!(row.value.as_str(), exact);
        let (x, y, w, h) = a
            .rect_role(&format!("{} · {}", row.value, row.name), true)
            .expect("complete sequence button");
        a.ev(0, x + w / 2., y + h / 2.);
        a.frame(12);
        a.ev(2, x + w / 2., y + h / 2.);
        a.frame(12);
        assert_eq!(a.ui.get_inserted().as_str(), exact);
    }
    panel.invoke_show(0, false);
    a.frame(20);
    panel.invoke_show(1, false);
    panel.set_chip("flags".into());
    panel.invoke_emoji_filter("".into(), "flags".into());
    a.frame(25);
    let far = format!("{} · {}", tail.value, tail.name);
    let mut visible = None;
    for _ in 0..21 {
        if let Some((x, y, w, h)) = a
            .rect_role(&far, true)
            .filter(|(_, y, _, h)| *y > 50. && *y + *h < 349.)
        {
            visible = Some((x, y, w, h));
            break;
        }
        a.swipe(320., 0., -155.);
        a.frame(48);
    }
    let (x, y, w, h) = visible.expect("very last flags row reached by swiping the short viewport");
    a.ev(0, x + w / 2., y + h / 2.);
    a.frame(12);
    a.ev(2, x + w / 2., y + h / 2.);
    a.frame(12);
    assert_eq!(a.ui.get_inserted(), tail.value);
}
