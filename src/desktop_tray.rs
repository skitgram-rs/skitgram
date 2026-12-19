//! Windows notification-area lifecycle. No dependency on TDLib or on toast registration.
use crate::{
    i18n::{windows_shell_labels, WindowsShellLabels},
    preferences::windows_shell_copy_from_ui,
    MainWindow,
};
use slint::{CloseRequestResponse, ComponentHandle};
use std::{
    cell::{Cell, RefCell},
    mem::size_of,
    rc::Rc,
    sync::Arc,
};
use windows::{
    core::{w, BOOL, PCWSTR},
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        UI::{
            Shell::{
                DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, Shell_NotifyIconW,
                NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
                NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, CreateWindowExW, DestroyMenu, DestroyWindow,
                EnumThreadWindows, FlashWindowEx, GetClassNameW, GetCursorPos, GetWindow,
                IsIconic, IsWindowVisible, LoadIconW, PostMessageW, RegisterWindowMessageW,
                SetForegroundWindow, SetMenuDefaultItem, TrackPopupMenu, FLASHWINFO, FLASHW_TRAY,
                GW_OWNER,
                IDI_APPLICATION, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP,
                WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_NCDESTROY, WM_NULL, WS_EX_TOOLWINDOW,
                WS_POPUP,
            },
        },
    },
};

const TRAY_EVENT: u32 = WM_APP + 0x171;
const ICON_ID: u32 = 1;
const SUBCLASS: usize = 0x534b4954;
const OPEN: u32 = 1;
const QUIT: u32 = 2;
const KEY_SELECT: u32 = NIN_SELECT + 1; // NIN_KEYSELECT (NINF_KEY)

thread_local! {
    static RECEIVER: RefCell<Option<Rc<Host>>> = const { RefCell::new(None) };
}

#[derive(Default)]
struct Restoration {
    shown: bool, // Slint accepted the show; preserve legacy tray icon lifecycle
    confirmed: bool, // unique own native window is visible and not iconic
}

struct Host {
    window: HWND,
    menu_seed: Arc<WindowsShellLabels>,
    taskbar_created: u32,
    hidden: Cell<bool>,
    quit: Cell<bool>,
    leaving: Cell<bool>,
    put_icon: Box<dyn Fn() -> bool>,
    take_icon: Box<dyn Fn()>,
    show: Box<dyn Fn() -> Restoration>,
    stop: Box<dyn Fn()>,
}
impl Host {
    fn close(&self) {
        if self.quit.get() || self.hidden.get() {
            return;
        }
        // Never hide a window unless Explorer has acknowledged its restore path.
        if (self.put_icon)() {
            self.hidden.set(true);
        } else {
            self.quit();
        }
    }

    fn open(&self) -> bool {
        if self.quit.get() || !self.hidden.replace(false) {
            return false;
        }
        let state = (self.show)();
        if state.shown {
            (self.take_icon)();
        } else {
            self.hidden.set(true);
        }
        state.confirmed
    }

    #[cfg(feature = "private-client")]
    fn activate(&self) -> bool {
        if self.quit.get() { return false; }
        if self.hidden.get() { self.open() } else { (self.show)().confirmed }
    }

    fn taskbar_created(&self) {
        if self.quit.get() || !self.hidden.get() || (self.put_icon)() {
            return;
        }
        // Explorer lost our icon. If it cannot be re-added, bring the window
        // back instead of leaving a process with no way to close or restore it.
        self.open();
        if self.hidden.get() {
            self.quit();
        }
    }

    fn quit(&self) {
        if self.quit.replace(true) {
            return;
        }
        if self.hidden.replace(false) {
            (self.take_icon)();
        }
        (self.stop)();
    }

    fn destroy(&self) {
        if !self.leaving.replace(true) && self.hidden.replace(false) {
            (self.take_icon)();
        }
    }
}

fn host(window: HWND) -> Option<Rc<Host>> {
    RECEIVER.with_borrow(|slot| slot.as_ref().filter(|h| h.window == window).cloned())
}

fn data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        ..Default::default()
    }
}
fn take_icon(window: HWND) {
    // SAFETY: packet identifies only this UI thread's own notification icon.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data(window));
    }
}
fn put_icon(window: HWND) -> bool {
    // SAFETY: the standard shared icon needs no DestroyIcon. Explorer reads
    // this initialized packet synchronously and we keep the receiver alive.
    unsafe {
        let Ok(icon) = LoadIconW(None, IDI_APPLICATION) else {
            return false;
        };
        let mut d = data(window);
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        d.hIcon = icon;
        d.uCallbackMessage = TRAY_EVENT;
        for (out, c) in d.szTip.iter_mut().zip("SkitGram".encode_utf16()) {
            *out = c;
        }
        // TaskbarCreated can be repeated; use the same (HWND, ID) every time.
        if !Shell_NotifyIconW(NIM_ADD, &d).as_bool() && !Shell_NotifyIconW(NIM_MODIFY, &d).as_bool()
        {
            return false;
        }
        d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        if !Shell_NotifyIconW(NIM_SETVERSION, &d).as_bool() {
            take_icon(window);
            return false;
        }
        true
    }
}

fn tray_menu_entries(labels: &WindowsShellLabels) -> [(u32, Vec<u16>); 2] {
    fn menu_text(label: &str) -> Vec<u16> {
        label
            .replace('&', "&&")
            .replace('\0', "\u{fffd}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    }
    [
        (OPEN, menu_text(&labels.open_app)),
        (QUIT, menu_text(&labels.quit_app)),
    ]
}

unsafe fn menu(window: HWND, coords: WPARAM, labels: &WindowsShellLabels) -> u32 {
    let Ok(menu) = CreatePopupMenu() else {
        return 0;
    };
    let entries = tray_menu_entries(labels);
    let choice = if entries.iter().all(|(id, name)| {
        AppendMenuW(menu, MF_STRING, *id as usize, PCWSTR(name.as_ptr())).is_ok()
    }) {
        let _ = SetMenuDefaultItem(menu, OPEN, 0);
        let mut at = POINT {
            x: coords.0 as i16 as i32,
            y: (coords.0 >> 16) as i16 as i32,
        };
        if at.x == -1 && at.y == -1 {
            let _ = GetCursorPos(&mut at);
        }
        // Shell tray menus need a foreground owner and an inert message
        // afterward so dismissing by a click outside works reliably.
        let _ = SetForegroundWindow(window);
        let selected = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            at.x,
            at.y,
            None,
            window,
            None,
        );
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        selected.0 as u32
    } else {
        0
    };
    let _ = DestroyMenu(menu);
    choice
}

unsafe extern "system" fn receiver(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if let Some(h) = host(window) {
        if message == h.taskbar_created {
            h.taskbar_created();
            return LRESULT(0);
        }
        if message == TRAY_EVENT && (lparam.0 as usize >> 16) & 0xffff == ICON_ID as usize {
            match lparam.0 as u32 & 0xffff {
                NIN_SELECT | KEY_SELECT | WM_LBUTTONDBLCLK => { h.open(); },
                WM_CONTEXTMENU if h.hidden.get() => {
                    let labels = windows_shell_labels();
                    match menu(window, wparam, labels.as_deref().unwrap_or(h.menu_seed.as_ref())) {
                        OPEN => { h.open(); },
                        QUIT => h.quit(),
                        _ => {}
                    }
                }
                _ => {}
            }
            return LRESULT(0);
        }
        if message == WM_NCDESTROY {
            h.destroy();
        }
    }
    if message == WM_NCDESTROY {
        let _ = RemoveWindowSubclass(window, Some(receiver), id);
    }
    DefSubclassProc(window, message, wparam, lparam)
}

fn activate_main_window() -> bool {
    // Slint's winit 0.30.13 default native class. Only our own GUI thread is
    // searched, only visible unowned winit windows qualify, and ambiguity
    // intentionally means no native focus. The exact Slint component was shown first.
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    #[derive(Default)]
    struct Pick { handle: HWND, ambiguous: bool }
    unsafe extern "system" fn visible_winit(window: HWND, data: LPARAM) -> BOOL {
        if !IsWindowVisible(window).as_bool() || GetWindow(window, GW_OWNER).is_ok() {
            return BOOL(1);
        }
        let mut class = [0; 32];
        let len = GetClassNameW(window, &mut class).max(0) as usize;
        if !class[..len].iter().copied().eq("Window Class".encode_utf16()) {
            return BOOL(1);
        }
        // EnumThreadWindows is synchronous; its caller holds this stack slot.
        let pick = &mut *(data.0 as *mut Pick);
        if pick.handle != HWND::default() {
            pick.ambiguous = true;
            return BOOL(0);
        }
        pick.handle = window;
        BOOL(1)
    }
    unsafe {
        let mut pick = Pick::default();
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(visible_winit),
                                  LPARAM((&mut pick as *mut Pick) as isize));
        if pick.ambiguous || pick.handle == HWND::default() || IsIconic(pick.handle).as_bool() {
            return false;
        }
        if !SetForegroundWindow(pick.handle).as_bool() {
            // Windows can deny foreground transfer. Do not steal it or retry.
            let _ = FlashWindowEx(&FLASHWINFO {
                cbSize: size_of::<FLASHWINFO>() as u32, hwnd: pick.handle,
                dwFlags: FLASHW_TRAY, uCount: 2, dwTimeout: 0,
            });
        }
        IsWindowVisible(pick.handle).as_bool() && !IsIconic(pick.handle).as_bool()
    }
}

fn restore_main(ui: &MainWindow) -> Restoration {
    if ui.show().is_err() { return Restoration::default(); }
    ui.window().set_minimized(false);
    Restoration { shown: true, confirmed: activate_main_window() }
}

#[cfg(feature = "private-client")]
pub(crate) fn restore_running(ui: &MainWindow) -> bool {
    let receiver = RECEIVER.with_borrow(|slot| slot.clone());
    if let Some(host) = receiver { host.activate() } else { restore_main(ui).confirmed }
}

/// Only the normal interactive startup path calls this. The portable child
/// has no console; use its own warning, never an existing instance's window.
#[cfg(feature = "private-client")]
pub(crate) fn interactive_problem(text: &'static str) -> slint::PlatformError {
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK};
    let text_w: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe { let _ = MessageBoxW(None, PCWSTR(text_w.as_ptr()), w!("SkitGram"), MB_OK | MB_ICONWARNING); }
    slint::PlatformError::Other(text.into())
}

/// Lives for the normal Slint event loop, not for the lifetime of a visible window.
pub(crate) struct Tray(HWND);
impl Tray {
    pub(crate) fn install(ui: &MainWindow) -> Option<Self> {
        // A message-only HWND does not get the TaskbarCreated broadcast; use
        // a real hidden top-level tool window, without creating a Winit window.
        // SAFETY: created/subclassed on the Slint GUI thread and destroyed there.
        unsafe {
            if RECEIVER.with_borrow(|slot| slot.is_some()) {
                return None;
            }
            let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
            if taskbar_created == 0 {
                return None;
            }
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
            .ok()?;
            if !SetWindowSubclass(window, Some(receiver), SUBCLASS, 0).as_bool() {
                let _ = DestroyWindow(window);
                return None;
            }
            let weak = ui.as_weak();
            // The GUI-owned seed keeps both actions reachable even if the
            // shared caption snapshot has not been published.
            let menu_seed = windows_shell_labels()
                .unwrap_or_else(|| Arc::new(windows_shell_copy_from_ui(ui)));
            RECEIVER.with_borrow_mut(|slot| {
                *slot = Some(Rc::new(Host {
                    window,
                    menu_seed,
                    taskbar_created,
                    hidden: Cell::new(false),
                    quit: Cell::new(false),
                    leaving: Cell::new(false),
                    put_icon: Box::new(move || put_icon(window)),
                    take_icon: Box::new(move || take_icon(window)),
                    show: Box::new(move || {
                        let Some(ui) = weak.upgrade() else {
                            return Restoration::default();
                        };
                        restore_main(&ui)
                    }),
                    stop: Box::new(|| {
                        let _ = slint::quit_event_loop();
                    }),
                }));
            });
            ui.window().on_close_requested(move || {
                if let Some(h) = host(window) {
                    h.close();
                } else {
                    let _ = slint::quit_event_loop();
                }
                CloseRequestResponse::HideWindow
            });
            Some(Self(window))
        }
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(h) = host(self.0) {
            h.destroy();
            // SAFETY: this is our own receiver on the thread that owns it.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
            RECEIVER.with_borrow_mut(|slot| *slot = None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Observed {
        put: Cell<u32>,
        take: Cell<u32>,
        open: Cell<u32>,
        quit: Cell<u32>,
        shell: Cell<bool>,
        can_show: Cell<bool>,
        confirmed: Cell<bool>,
    }
    fn fixture() -> (Rc<Observed>, Host) {
        let o = Rc::new(Observed::default());
        o.shell.set(true);
        o.can_show.set(true);
        o.confirmed.set(true);
        let put = o.clone();
        let take = o.clone();
        let show = o.clone();
        let stop = o.clone();
        let host = Host {
            window: HWND::default(),
            menu_seed: Arc::new(WindowsShellLabels {
                new_message: String::new(),
                open_app: "Ouvrir & reprendre".into(),
                quit_app: "Quitter".into(),
            }),
            taskbar_created: 0,
            hidden: Cell::new(false),
            quit: Cell::new(false),
            leaving: Cell::new(false),
            put_icon: Box::new(move || {
                put.put.set(put.put.get() + 1);
                put.shell.get()
            }),
            take_icon: Box::new(move || take.take.set(take.take.get() + 1)),
            show: Box::new(move || {
                show.open.set(show.open.get() + 1);
                Restoration { shown: show.can_show.get(), confirmed: show.can_show.get() && show.confirmed.get() }
            }),
            stop: Box::new(move || stop.quit.set(stop.quit.get() + 1)),
        };
        (o, host)
    }
    #[test]
    fn localized_tray_labels_keep_action_ids_and_encode_literal_ampersand() {
        let (_, holder) = fixture();
        let [(open, open_caption), (quit, quit_caption)] = tray_menu_entries(&holder.menu_seed);
        assert_eq!((open, quit), (1, 2));
        for (caption, expected) in [(open_caption, "Ouvrir && reprendre"), (quit_caption, "Quitter")] {
            assert_eq!(caption.last(), Some(&0));
            assert_eq!(String::from_utf16(&caption[..caption.len() - 1]).unwrap(), expected);
        }
    }

    #[test]
    fn one_icon_per_hide_same_host_restores_without_quit_and_quit_runs_once() {
        let (o, h) = fixture();
        for n in 1..=4 {
            h.close();
            h.close();
            assert!(h.hidden.get());
            assert_eq!(o.put.get(), n);
            h.open();
            h.open();
            assert!(!h.hidden.get());
            assert_eq!(o.open.get(), n);
            assert_eq!(o.take.get(), n);
            assert_eq!(o.quit.get(), 0);
        }
        h.close();
        h.quit();
        h.quit();
        h.destroy();
        assert_eq!((o.put.get(), o.take.get(), o.quit.get()), (5, 5, 1));
    }
    #[cfg(feature = "private-client")]
    #[test]
    fn activation_restores_hidden_or_visible_receiver_without_reopening_session() {
        let (o, h) = fixture();
        h.close();
        assert!(h.activate());
        assert_eq!((o.put.get(), o.take.get(), o.open.get(), o.quit.get()), (1, 1, 1, 0));
        assert!(h.activate());
        assert_eq!((o.take.get(), o.open.get()), (1, 2));
        o.confirmed.set(false);
        assert!(!h.activate(), "a show request alone is not native restoration");
        h.close();
        o.can_show.set(false);
        assert!(!h.activate(), "failure to show is never acknowledged");
        assert!(h.hidden.get());
        h.quit();
        assert!(!h.activate());
        assert_eq!((o.open.get(), o.quit.get()), (4, 1));
    }

    #[test]
    fn native_hidden_receiver_routes_only_our_icon_and_shell_broadcast() {
        use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
        let (o, h) = fixture();
        // Exercise the real Win32 subclass on an invisible HWND. Inject shell
        // calls so no test icon appears, no window activates, and no UI runs.
        unsafe {
            let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
            assert_ne!(taskbar_created, 0);
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            assert!(SetWindowSubclass(window, Some(receiver), SUBCLASS, 0).as_bool());
            let h = Rc::new(Host {
                window,
                taskbar_created,
                ..h
            });
            RECEIVER.with_borrow_mut(|slot| *slot = Some(h.clone()));
            let _guard = Tray(window);
            h.close();
            SendMessageW(
                window,
                TRAY_EVENT,
                Some(WPARAM(0)),
                Some(LPARAM((((ICON_ID + 1) << 16) | KEY_SELECT) as isize)),
            );
            assert_eq!(o.open.get(), 0, "another icon id must not restore us");
            SendMessageW(window, taskbar_created, None, None);
            assert_eq!(o.put.get(), 2);
            SendMessageW(
                window,
                TRAY_EVENT,
                Some(WPARAM(0)),
                Some(LPARAM(((ICON_ID << 16) | KEY_SELECT) as isize)),
            );
            assert_eq!((o.open.get(), o.take.get(), o.quit.get()), (1, 1, 0));
            assert!(!h.hidden.get());
        }
    }

    #[test]
    fn shell_restarts_then_failure_restores_instead_of_stranding() {
        let (o, h) = fixture();
        h.close();
        h.taskbar_created();
        assert!(h.hidden.get());
        assert_eq!(o.put.get(), 2);
        o.shell.set(false);
        h.taskbar_created();
        assert!(!h.hidden.get());
        assert_eq!((o.open.get(), o.quit.get()), (1, 0));
    }
    #[test]
    fn first_shell_failure_closes_normally_and_double_failure_exits_once() {
        let (o, h) = fixture();
        o.shell.set(false);
        h.close();
        h.taskbar_created();
        h.destroy();
        assert_eq!(
            (o.put.get(), o.take.get(), o.open.get(), o.quit.get()),
            (1, 0, 0, 1)
        );
        let (o, h) = fixture();
        h.close();
        o.shell.set(false);
        o.can_show.set(false);
        h.taskbar_created();
        assert!(!h.hidden.get());
        assert_eq!((o.open.get(), o.quit.get()), (1, 1));
    }
}
