//! Extend the client surface while retaining WS_CAPTION, resize borders and DWM controls.
use crate::MainWindow;
thread_local! {
    static WINDOW: std::cell::RefCell<Option<slint::Weak<MainWindow>>> = const { std::cell::RefCell::new(None) };
}
type Hwnd = isize;
type Proc = unsafe extern "system" fn(Hwnd, u32, usize, isize, usize, usize) -> isize;
#[repr(C)]
#[derive(Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
#[link(name = "comctl32")]
extern "system" {
    fn SetWindowSubclass(w: Hwnd, proc: Proc, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(w: Hwnd, proc: Proc, id: usize) -> i32;
    fn DefSubclassProc(w: Hwnd, m: u32, a: usize, b: isize) -> isize;
}
#[link(name = "user32")]
extern "system" {
    fn GetActiveWindow() -> Hwnd;
    fn GetWindowTextW(w: Hwnd, text: *mut u16, len: i32) -> i32;
    fn GetClientRect(w: Hwnd, rect: *mut Rect) -> i32;
    fn ScreenToClient(w: Hwnd, point: *mut [i32; 2]) -> i32;
    fn GetWindowRect(w: Hwnd, rect: *mut Rect) -> i32;
    fn GetDpiForWindow(w: Hwnd) -> u32;
    fn IsZoomed(w: Hwnd) -> i32;
    fn SetWindowPos(w: Hwnd, after: Hwnd, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn SendMessageW(w: Hwnd, m: u32, a: usize, b: isize) -> isize;
}
#[link(name = "dwmapi")]
extern "system" {
    fn DwmExtendFrameIntoClientArea(w: Hwnd, margins: *const [i32; 4]) -> i32;
    fn DwmDefWindowProc(w: Hwnd, m: u32, a: usize, b: isize, result: *mut isize) -> i32;
    fn DwmSetWindowAttribute(w: Hwnd, attr: u32, value: *const i32, size: u32) -> i32;
}
unsafe fn px(w: Hwnd, n: i32) -> i32 {
    (GetDpiForWindow(w) as i32 * n + 48) / 96
}
unsafe fn extend(w: Hwnd) -> bool {
    DwmExtendFrameIntoClientArea(w, &[0, 0, px(w, 32), 0]) >= 0
}
unsafe extern "system" fn frame(w: Hwnd, m: u32, a: usize, b: isize, id: usize, _: usize) -> isize {
    match m {
        0x83 if a != 0 && b != 0 => {
            // WM_NCCALCSIZE, first member is the proposed window rect
            let rect = b as *mut Rect;
            let top = (*rect).top;
            DefSubclassProc(w, m, a, b);
            (*rect).top = top + if IsZoomed(w) != 0 { px(w, 8) } else { 0 };
            return 0;
        }
        0x84 => {
            // WM_NCHITTEST
            // DWM may classify the whole maximized strip as HTCAPTION.
            // Match the three painted 46-dip slots in client coordinates.
            if IsZoomed(w) != 0 {
                let mut point = [b as i16 as i32, (b >> 16) as i16 as i32];
                let mut client = Rect::default();
                if ScreenToClient(w, &mut point) != 0
                    && GetClientRect(w, &mut client) != 0
                    && (0..px(w, 30)).contains(&point[1])
                {
                    let right = client.right - point[0];
                    if right > 0 && right <= px(w, 138) {
                        return if right <= px(w, 46) {
                            20
                        } else if right <= px(w, 92) {
                            9
                        } else {
                            8
                        };
                    }
                }
            }
            let mut result = 0;
            if DwmDefWindowProc(w, m, a, b, &mut result) != 0 {
                return result;
            }
            let edge = DefSubclassProc(w, m, a, b);
            if edge != 1 {
                return edge;
            }
            let mut bounds = Rect::default();
            if GetWindowRect(w, &mut bounds) != 0 {
                let y = (b >> 16) as i16 as i32 - bounds.top;
                let zoom = IsZoomed(w) != 0;
                if !zoom && y < px(w, 6) {
                    return 12;
                }
                if y < px(w, if zoom { 32 } else { 24 }) {
                    return 2;
                }
            }
            return edge;
        }
        0x2e0 | 0x31e => {
            let r = DefSubclassProc(w, m, a, b);
            extend(w);
            return r;
        }
        0xa0 | 0x2a2 | 0x200 | 0x05 => {
            // Non-client pointer moves, leave, client moves and window resizing.
            WINDOW.with_borrow(|slot| {
                if let Some(ui) = slot.as_ref().and_then(|weak| weak.upgrade()) {
                    ui.set_caption_hover(if m == 0xa0 { a as i32 } else { 0 });
                    if m == 5 {
                        ui.set_caption_zoom(IsZoomed(w) != 0);
                    }
                }
            });
        }
        0x82 => {
            RemoveWindowSubclass(w, frame, id);
        }
        _ => {}
    }
    DefSubclassProc(w, m, a, b)
}
pub fn install(ui: &MainWindow) -> bool {
    // Limit installation to this thread's newly shown SkitGram window.
    unsafe {
        let w = GetActiveWindow();
        let mut title = [0u16; 32];
        let len = GetWindowTextW(w, title.as_mut_ptr(), 32);
        if w == 0
            || !title[..len as usize]
                .iter()
                .copied()
                .eq("SkitGram".encode_utf16())
        {
            return false;
        }
        DwmSetWindowAttribute(w, 20, &1, 4);
        if SetWindowSubclass(w, frame, 1, 0) == 0 {
            return false;
        }
        let refresh = || SetWindowPos(w, 0, 0, 0, 0, 0, 0x37) != 0;
        let mut r = Rect::default();
        let ok = extend(w) && refresh() && GetWindowRect(w, &mut r) != 0 && {
            let hit = |x: i32| {
                SendMessageW(
                    w,
                    0x84,
                    0,
                    (((r.top + px(w, 16)) as u16 as usize) << 16 | x as u16 as usize) as isize,
                )
            };
            hit(r.left + px(w, 80)) == 2
                && hit(r.right - px(w, 24)) == 20
                && hit(r.right - px(w, 70)) == 9
                && hit(r.right - px(w, 116)) == 8
        };
        if !ok {
            RemoveWindowSubclass(w, frame, 1);
            DwmExtendFrameIntoClientArea(w, &[0; 4]);
            refresh();
            return false;
        }
        use slint::ComponentHandle;
        WINDOW.with_borrow_mut(|slot| *slot = Some(ui.as_weak()));
        ui.set_caption_zoom(IsZoomed(w) != 0);
        ui.set_caption_inset(24.);
        true
    }
}

// Winit only activates its HWND after the event loop starts.
pub fn schedule(ui: &MainWindow) {
    use slint::ComponentHandle;
    for ms in [16, 95, 320] {
        let weak = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(ms), move || {
            if let Some(window) = weak.upgrade() {
                if window.get_caption_inset() == 0. {
                    install(&window);
                }
            }
        });
    }
}
