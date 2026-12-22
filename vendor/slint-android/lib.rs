// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

#![doc = include_str!("README.md")]
#![doc(html_logo_url = "https://slint.dev/logo/slint-logo-square-light.svg")]
#![cfg_attr(not(target_os = "android"), allow(rustdoc::broken_intra_doc_links))]
#![cfg(target_os = "android")]
#![cfg_attr(slint_nightly_test, feature(non_exhaustive_omitted_patterns_lint))]
#![cfg_attr(slint_nightly_test, warn(non_exhaustive_omitted_patterns))]

mod androidwindowadapter;

// Observe native timestamps before Slint dispatch, including batched moves.
pub enum TouchSample { Down, History, Move, Up, Cancel }
type TouchObserver = Box<dyn FnMut(TouchSample, i64, f32, f32)>;
thread_local! {
    static TOUCH_OBSERVER: RefCell<Option<TouchObserver>> = RefCell::new(None);
}
pub fn observe_touch(observer: impl FnMut(TouchSample, i64, f32, f32) + 'static) {
    TOUCH_OBSERVER.with(|slot| slot.replace(Some(Box::new(observer))));
}
fn sample_touch(phase: TouchSample, nanos: i64, x: f32, y: f32) {
    TOUCH_OBSERVER.with(|slot| {
        if let Some(cb) = slot.borrow_mut().as_mut() {
            cb(phase, nanos / 1_000_000, x, y);
        }
    });
}
mod javahelper;

#[cfg(all(not(feature = "aa-06"), feature = "aa-05"))]
pub use android_activity_05 as android_activity;
#[cfg(feature = "aa-06")]
pub use android_activity_06 as android_activity;

pub use android_activity::AndroidApp;
use android_activity::PollEvent;
use androidwindowadapter::AndroidWindowAdapter;
use core::ops::ControlFlow;
use core::time::Duration;
use i_slint_core::api::{EventLoopError, PlatformError};
use i_slint_core::platform::{Clipboard, WindowAdapter};
use i_slint_renderer_skia::SkiaRendererExt;
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};

thread_local! {
    static CURRENT_WINDOW: RefCell<Weak<AndroidWindowAdapter>> = RefCell::new(Default::default());
    static FRAME_READY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BACK_OBSERVER: RefCell<Option<Box<dyn Fn(i32)>>> = RefCell::new(None);
    static GESTURE_BOTTOM: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static GESTURE_BOTTOM_OBSERVER: RefCell<Option<Box<dyn Fn(bool)>>> = RefCell::new(None);
}

/// Receive the layer captured by Android's committed Back gesture.
#[doc(hidden)]
pub fn observe_back(observer: impl Fn(i32) + 'static) {
    BACK_OBSERVER.with(|slot| slot.replace(Some(Box::new(observer))));
}

/// Receive changes in whether the existing bottom inset is a gesture overlay.
#[doc(hidden)]
pub fn observe_gesture_bottom(observer: impl Fn(bool) + 'static) {
    GESTURE_BOTTOM_OBSERVER.with(|slot| slot.replace(Some(Box::new(observer))));
    GESTURE_BOTTOM.with(|last| last.set(None));
}

fn update_gesture_bottom(overlay: bool) {
    if GESTURE_BOTTOM.with(|last| last.replace(Some(overlay))) != Some(overlay) {
        GESTURE_BOTTOM_OBSERVER.with(|slot| {
            if let Some(observer) = slot.borrow().as_ref() {
                observer(overlay);
            }
        });
    }
}

#[doc(hidden)]
pub fn set_app_back_layer(layer: i32) {
    if let Some(window) = CURRENT_WINDOW.with_borrow(|slot| slot.upgrade()) {
        window.java_helper.set_app_back_layer(layer)
            .unwrap_or_else(|e| javahelper::print_jni_error(&window.app, e));
    }
}

#[doc(hidden)]
pub fn dismiss_soft_keyboard() {
    if let Some(window) = CURRENT_WINDOW.with_borrow(|slot| slot.upgrade()) {
        window.java_helper.show_or_hide_soft_input(false)
            .unwrap_or_else(|e| javahelper::print_jni_error(&window.app, e));
    }
}

pub struct AndroidPlatform {
    app: AndroidApp,
    window: Rc<AndroidWindowAdapter>,
    event_listener: Option<Box<dyn Fn(&PollEvent<'_>)>>,
}

impl AndroidPlatform {
    /// Instantiate a new Android backend given the [`android_activity::AndroidApp`]
    ///
    /// Pass the returned value to [`slint::platform::set_platform()`](`i_slint_core::platform::set_platform()`)
    ///
    /// # Example
    /// ```
    /// #[cfg(target_os = "android")]
    /// #[unsafe(no_mangle)]
    /// fn android_main(app: i_slint_backend_android_activity::AndroidApp) {
    ///     slint::platform::set_platform(Box::new(
    ///         i_slint_backend_android_activity::AndroidPlatform::new(app),
    ///     ))
    ///     .unwrap();
    ///     // ... your slint application ...
    /// }
    /// ```
    pub fn new(app: AndroidApp) -> Self {
        let window = AndroidWindowAdapter::new(app.clone());
        CURRENT_WINDOW.set(Rc::downgrade(&window));
        Self { app, window, event_listener: None }
    }

    /// Instantiate a new Android backend given the [`android_activity::AndroidApp`]
    /// and a function to process the events.
    ///
    /// This is the same as [`AndroidPlatform::new()`], but it allow you to get notified
    /// of events.
    ///
    /// Pass the returned value to [`slint::platform::set_platform()`](`i_slint_core::platform::set_platform()`)
    ///
    /// # Example
    /// ```
    /// #[cfg(target_os = "android")]
    /// #[unsafe(no_mangle)]
    /// fn android_main(app: i_slint_backend_android_activity::AndroidApp) {
    ///     slint::platform::set_platform(Box::new(
    ///         i_slint_backend_android_activity::AndroidPlatform::new_with_event_listener(
    ///             app,
    ///             |event| { eprintln!("got event {event:?}") }
    ///         ),
    ///     ))
    ///     .unwrap();
    ///     // ... your slint application ...
    /// }
    /// ```
    pub fn new_with_event_listener(
        app: AndroidApp,
        listener: impl Fn(&PollEvent<'_>) + 'static,
    ) -> Self {
        let mut this = Self::new(app);
        this.event_listener = Some(Box::new(listener));
        this
    }
}

impl i_slint_core::platform::Platform for AndroidPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }
    fn run_event_loop(&self) -> Result<(), PlatformError> {
        use android_activity::MainEvent;
        use std::time::Instant;

        // Only continuous animations need a frame clock. A first press or
        // standalone update can still be presented without waiting for VSYNC.
        let mut playing = false;
        let mut visible = false;
        let mut resumed = true;
        let mut sample = None::<Instant>;
        let mut rate_check = None::<Instant>;
        let mut keep_vote_until = None::<Instant>;
        let mut motion_rate = 0.;
        let mut watchdog = Duration::from_millis(32);
        let mut last_tick = Instant::now();
        let result = (|| -> Result<(), PlatformError> {
            loop {
                let mut timeout = i_slint_core::platform::duration_until_next_timer_update();
                if let Some(deadline) = keep_vote_until {
                    let wait = deadline.saturating_duration_since(Instant::now());
                    timeout = Some(timeout.map_or(wait, |t| t.min(wait)));
                }
                if playing {
                    // Android may suspend callbacks while changing surfaces.
                    // The timer is a fallback, not the normal animation clock.
                    let wait = watchdog.saturating_sub(last_tick.elapsed());
                    timeout = Some(timeout.map_or(wait, |t| t.min(wait)));
                }
                let mut r = Ok(ControlFlow::Continue(()));
                self.app.poll_events(timeout, |e| {
                    match &e {
                        PollEvent::Main(MainEvent::InitWindow { .. }) => {
                            visible = true;
                            motion_rate = 0.;
                            rate_check = None;
                        }
                        PollEvent::Main(MainEvent::TerminateWindow { .. }) => {
                            visible = false;
                            self.window.last_drag.set(None);
                            self.window.back_started.set(None);
                        }
                        PollEvent::Main(MainEvent::Resume { .. }) => resumed = true,
                        PollEvent::Main(MainEvent::Pause) => {
                            resumed = false;
                            self.window.back_started.set(None);
                        }
                        _ => (),
                    }
                    i_slint_core::platform::update_timers_and_animations();
                    r = self.window.process_event(&e);
                    if let Some(event_listener) = &self.event_listener {
                        event_listener(&e)
                    }
                });
                if r?.is_break() {
                    break;
                }
                let tick = FRAME_READY.take();
                // Wait only on the next paint. Input, timers and TDLib events
                // are processed immediately even between two display ticks.
                if playing && visible && resumed && !tick && last_tick.elapsed() < watchdog {
                    continue;
                }
                last_tick = Instant::now();
                if self.window.pending_redraw.take() {
                    self.window.do_render()?;
                }
                let now = Instant::now();
                let dragging = self.window.last_drag.get()
                    .is_some_and(|last| now.duration_since(last) < Duration::from_millis(70));
                // System gestures have no MOVE samples. Keep vsync primed
                // until commit/cancel without redrawing an unchanged surface.
                // Bound the vote if an OEM drops the terminal callback.
                let preparing = self.window.back_started.get()
                    .is_some_and(|start| now.duration_since(start) < Duration::from_secs(2));
                let active = visible && resumed && (dragging || preparing || self.window.window.has_active_animations()
                    || self.window.fixture_motion.get());
                if active != playing {
                    self.window.java_helper.set_animating(active)
                        .unwrap_or_else(|e| javahelper::print_jni_error(&self.app, e));
                    playing = active;
                }
                // Keep the vote across short gaps without keeping the high
                // mode indefinitely in a static or background window.
                if active {
                    keep_vote_until = Some(now + Duration::from_millis(500));
                    if rate_check.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                        let requested = self.window.java_helper.motion_rate().unwrap_or(0.);
                        if requested != motion_rate {
                            self.window.set_motion_rate(requested);
                            motion_rate = requested;
                        }
                        rate_check = Some(now);
                    }
                } else if !visible || !resumed || keep_vote_until.is_some_and(|t| now >= t) {
                    if motion_rate != 0. {
                        self.window.set_motion_rate(0.);
                        motion_rate = 0.;
                    }
                    keep_vote_until = None;
                    rate_check = None;
                }
                if playing && sample.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                    let hz = self.window.java_helper.display_rate().unwrap_or(60.);
                    if (24.0..=360.0).contains(&hz) {
                        watchdog = Duration::from_secs_f64(2. / hz as f64);
                    }
                    sample = Some(Instant::now());
                }
            }
            Ok(())
        })();
        if playing {
            let _ = self.window.java_helper.set_animating(false);
        }
        if motion_rate != 0. {
            self.window.set_motion_rate(0.);
        }
        result
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn i_slint_core::platform::EventLoopProxy>> {
        Some(Box::new(AndroidEventLoopProxy {
            event_queue: self.window.event_queue.clone(),
            waker: self.app.create_waker(),
        }))
    }

    fn set_clipboard_text(&self, text: &str, clipboard: Clipboard) {
        if clipboard == Clipboard::DefaultClipboard {
            self.window
                .java_helper
                .set_clipboard(text)
                .unwrap_or_else(|e| javahelper::print_jni_error(&self.app, e));
        }
    }

    fn clipboard_text(&self, clipboard: Clipboard) -> Option<String> {
        if clipboard == Clipboard::DefaultClipboard {
            Some(
                self.window
                    .java_helper
                    .get_clipboard()
                    .unwrap_or_else(|e| javahelper::print_jni_error(&self.app, e)),
            )
        } else {
            None
        }
    }

    fn long_press_interval(&self, _: i_slint_core::InternalToken) -> Duration {
        self.window.java_helper.long_press_timeout().unwrap_or(Duration::from_millis(500))
    }
}

enum Event {
    Quit,
    Other(Box<dyn FnOnce() + Send + 'static>),
}

type EventQueue = Arc<Mutex<Vec<Event>>>;

struct AndroidEventLoopProxy {
    event_queue: EventQueue,
    waker: android_activity::AndroidAppWaker,
}

impl i_slint_core::platform::EventLoopProxy for AndroidEventLoopProxy {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        self.event_queue.lock().unwrap().push(Event::Quit);
        self.waker.wake();
        Ok(())
    }

    fn invoke_from_event_loop(
        &self,
        event: Box<dyn FnOnce() + Send>,
    ) -> Result<(), EventLoopError> {
        self.event_queue.lock().unwrap().push(Event::Other(event));
        self.waker.wake();
        Ok(())
    }
}

/// Run the same VSYNC path for the isolated, synthetic glass benchmark.
#[doc(hidden)]
pub fn set_fixture_motion(active: bool) {
    if let Some(window) = CURRENT_WINDOW.with_borrow(|slot| slot.upgrade()) {
        window.fixture_motion.set(active);
        if active {
            window.pending_redraw.set(true);
        }
    }
}

pub fn set_requested_graphics_api(
    requested_graphics_api: Option<i_slint_core::graphics::RequestedGraphicsAPI>,
) -> Result<(), PlatformError> {
    let Some(adapter) = CURRENT_WINDOW.with_borrow(|x| x.upgrade()) else {
        return Err(format!("On Android a graphics API for Slint can only be requested after calling slint::android::init()").into());
    };
    adapter.set_requested_graphics_api(requested_graphics_api);
    Ok(())
}
