//! Thread-aware adapters for the platform-neutral notification policy.
#[path = "native_notification_policy.rs"]
mod policy;
pub(super) use policy::Policy;
pub(crate) use policy::{NativeNotice, NoticeAction};
pub(crate) const SUPPORTED: bool = cfg!(any(target_os = "android", windows));

// Platform callbacks reach only the UI event loop. There is no timer or poll.
thread_local! {
    static WINDOW: std::cell::RefCell<Option<slint::Weak<crate::MainWindow>>> = const { std::cell::RefCell::new(None) };
}
pub(super) fn bind(ui: &crate::MainWindow) {
    use slint::ComponentHandle;
    WINDOW.with_borrow_mut(|w| *w = Some(ui.as_weak()));
}
#[cfg(any(target_os = "android", windows))]
pub(crate) fn permission_changed(status: i32) {
    let _ = slint::invoke_from_event_loop(move || {
        WINDOW.with_borrow(|w| {
            if let Some(ui) = w.as_ref().and_then(slint::Weak::upgrade) {
                use slint::ComponentHandle;
                ui.global::<crate::Preferences>()
                    .set_notification_permission(status);
            }
        });
    });
}

pub(super) fn active_chat(selected: Option<i64>) -> Option<i64> {
    selected.filter(|_| {
        #[cfg(target_os = "android")]
        return super::notifications_android::app_in_foreground();
        #[cfg(windows)]
        return super::notifications_windows::app_in_foreground();
        #[cfg(not(any(target_os = "android", windows)))]
        false
    })
}
#[cfg(not(target_os = "android"))]
pub(super) fn deliver(action: NoticeAction) {
    #[cfg(windows)]
    super::notifications_windows::deliver(action);
    #[cfg(not(any(target_os = "android", windows)))]
    let _ = action;
}
pub(crate) fn permission_status() -> i32 {
    #[cfg(target_os = "android")]
    return super::notifications_android::permission_status();
    #[cfg(windows)]
    return super::notifications_windows::permission_status();
    #[cfg(not(any(target_os = "android", windows)))]
    0
}
pub(crate) fn request_permission() {
    #[cfg(target_os = "android")]
    super::notifications_android::request_permission();
    #[cfg(windows)]
    super::notifications_windows::request_permission();
}
pub(crate) fn open_system_settings() {
    #[cfg(target_os = "android")]
    super::notifications_android::open_notification_settings();
}
