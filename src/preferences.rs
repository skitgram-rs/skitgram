//! App-local appearance and preview preferences. No account data is stored here.
#[path = "tab_order.rs"]
mod tabs;
use crate::i18n::{self, LanguagePreference, RELEASE_LANGUAGES};
use crate::{LanguageOption, MainWindow, Preferences, PreferencesFeedback};
use slint::{Color, ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Capture owned strings on the GUI thread; WinRT never accesses the Slint global.
#[cfg(windows)]
pub(crate) fn windows_shell_copy_from_ui(ui: &MainWindow) -> i18n::WindowsShellLabels {
    let copy = ui.global::<crate::WindowsShellCopy>();
    i18n::WindowsShellLabels {
        new_message: copy.get_new_message().to_string(),
        open_app: copy.get_open_app().to_string(),
        quit_app: copy.get_quit_app().to_string(),
    }
}

fn preferred_host_languages() -> impl IntoIterator<Item = String> {
    #[cfg(all(target_os = "android", feature = "private-client", not(feature = "history-lab")))]
    {
        crate::telegram::live::notifications_android::android_system_language_tags()
            .unwrap_or_else(|| sys_locale::get_locales().collect::<Vec<_>>())
    }
    #[cfg(not(all(target_os = "android", feature = "private-client", not(feature = "history-lab"))))]
    {
        sys_locale::get_locales()
    }
}

#[cfg(all(target_os = "android", feature = "private-client", not(feature = "history-lab")))]
struct AndroidLanguageBinding {
    ui: slint::Weak<MainWindow>,
    state: std::rc::Weak<RefCell<Settings>>,
}

#[cfg(all(target_os = "android", feature = "private-client", not(feature = "history-lab")))]
thread_local! {
    static ANDROID_LANGUAGE_BINDING: RefCell<Option<Rc<AndroidLanguageBinding>>> =
        const { RefCell::new(None) };
}

#[cfg(all(target_os = "android", feature = "private-client", not(feature = "history-lab")))]
fn android_language_binding() -> Option<Rc<AndroidLanguageBinding>> {
    ANDROID_LANGUAGE_BINDING
        .try_with(|binding| binding.try_borrow().ok()?.as_ref().cloned())
        .ok()
        .flatten()
}

#[cfg(all(target_os = "android", feature = "private-client", not(feature = "history-lab")))]
pub(crate) fn refresh_android_system_language() {
    use crate::telegram::live::notifications_android::app_in_foreground;
    let Some(binding) = android_language_binding() else {
        return;
    };
    let (Some(ui), Some(state)) = (binding.ui.upgrade(), binding.state.upgrade()) else {
        return;
    };
    let Some(settings) = state.try_borrow().ok().map(|value| (*value).clone()) else {
        return;
    };
    if settings.language != LanguagePreference::System || !app_in_foreground() {
        return;
    }
    // Never hold a GUI state's RefCell borrow while calling JNI or Slint.
    let language = settings.language.resolve_with(preferred_host_languages, RELEASE_LANGUAGES);
    let still_system = state.try_borrow().ok().is_some_and(|current| {
        current.language == LanguagePreference::System
    });
    if language != i18n::effective_language()
        && still_system
        && app_in_foreground()
        && android_language_binding().is_some_and(|current| Rc::ptr_eq(&current, &binding))
    {
        settings.apply_resolved_language(&ui, language);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Settings {
    tabs: Vec<i32>,
    preset: usize,
    language: LanguagePreference,
    accent: u32,
    canvas: u32,
    gifs: bool,
    animate_picker_previews: bool,
    album_grid: bool,
    emoji_scale: i32,
    compact_controls: bool,
    emoji_autoplay: bool,
    circles: bool,
    prefetch: bool,
    tap_media_edges: bool,
    reduce_navigation: bool,
    save_to_downloads: bool,
    tab_unread_badge: bool,
    system_notifications: bool,
    #[cfg(target_os = "android")]
    android_notice_previews: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            preset: 0,
            language: LanguagePreference::default(),
            accent: 0x409cff,
            canvas: 0x101822,
            gifs: true,
            animate_picker_previews: true,
            album_grid: true,
            emoji_scale: 2,
            tabs: tabs::DEFAULT.to_vec(),
            compact_controls: true,
            emoji_autoplay: true,
            circles: true,
            prefetch: true,
            tap_media_edges: false,
            reduce_navigation: false,
            save_to_downloads: false,
            tab_unread_badge: true,
            system_notifications: false,
            #[cfg(target_os = "android")]
            android_notice_previews: false,
        }
    }
}

fn hex(s: &str) -> Option<u32> {
    let s = s.trim();
    let s = s.strip_prefix('#').unwrap_or(s);
    (s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(s, 16).ok())
        .flatten()
}
fn rgb(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}
fn luminance(c: u32) -> f64 {
    let [r, g, b] = rgb(c).map(|x| {
        let v = f64::from(x) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    r * 0.2126 + g * 0.7152 + b * 0.0722
}
fn valid_accent(c: u32) -> bool {
    luminance(c) >= 0.23
}
fn valid_canvas(c: u32) -> bool {
    luminance(c) <= 0.045 && rgb(c).into_iter().max().unwrap_or(0) <= 0x68
}
fn contrast_ok(accent: u32, canvas: u32) -> bool {
    // Surface behind labels is the raised canvas, not the wallpaper itself.
    let [r, g, b] = rgb(canvas).map(|x| u32::from(x.saturating_add(20)));
    (luminance(accent) + 0.05) / (luminance((r << 16) | (g << 8) | b) + 0.05) >= 4.5
}
fn paint(c: u32) -> Color {
    let [r, g, b] = rgb(c);
    Color::from_rgb_u8(r, g, b)
}
fn raised(c: u32, amount: u8, alpha: u8) -> Color {
    let [r, g, b] = rgb(c).map(|x| x.saturating_add(amount));
    Color::from_argb_u8(alpha, r, g, b)
}

impl Settings {
    fn read(value: &str) -> Self {
        let mut p = Self::default();
        for (k, v) in value.lines().filter_map(|s| s.split_once('=')) {
            match k {
                "language" => {
                    p.language = LanguagePreference::parse(v, RELEASE_LANGUAGES).unwrap_or_default();
                }
                "preset" => {
                    if let Some(n) = v.parse::<usize>().ok().filter(|n| *n <= 3) {
                        p.preset = n
                    }
                }
                "accent" => {
                    if let Some(c) = hex(v).filter(|c| valid_accent(*c)) {
                        p.accent = c
                    }
                }
                "canvas" => {
                    if let Some(c) = hex(v).filter(|c| valid_canvas(*c)) {
                        p.canvas = c
                    }
                }
                "gifs" => {
                    if let Ok(b) = v.parse() {
                        p.gifs = b
                    }
                }
                "animate_picker_previews" => {
                    if let Ok(b) = v.parse() {
                        p.animate_picker_previews = b
                    }
                }
                "album_grid" => if let Ok(b) = v.parse() { p.album_grid = b },
                "emoji_scale" => if let Ok(b @ 0..=2) = v.parse::<i32>() { p.emoji_scale = b },
                "tabs" => if let Some(order) = tabs::decode(v) { p.tabs = order },
                "compact_controls" => if let Ok(b) = v.parse() { p.compact_controls = b },
                "emoji_autoplay" => if let Ok(b) = v.parse() { p.emoji_autoplay = b },
                "circles" => {
                    if let Ok(b) = v.parse() {
                        p.circles = b
                    }
                }
                "prefetch" => {
                    if let Ok(b) = v.parse() {
                        p.prefetch = b
                    }
                }
                "tap_media_edges" => {
                    if let Ok(b) = v.parse() {
                        p.tap_media_edges = b
                    }
                }
                "system_notifications" => {
                    if let Ok(b) = v.parse() {
                        p.system_notifications = b
                    }
                }
                #[cfg(target_os = "android")]
                "android_notice_previews" => {
                    if let Ok(b)=v.parse() {p.android_notice_previews=b;}
                }
                "tab_unread_badge" => {
                    if let Ok(b) = v.parse() {
                        p.tab_unread_badge = b
                    }
                }
                "save_to_downloads" => {
                    if let Ok(b) = v.parse() {
                        p.save_to_downloads = b
                    }
                }
                "reduce_navigation" => {
                    if let Ok(b) = v.parse() {
                        p.reduce_navigation = b
                    }
                }
                _ => {}
            }
        }
        if !contrast_ok(p.accent, p.canvas) {
            let default = Self::default();
            p.accent = default.accent;
            p.canvas = default.canvas;
        }
        p
    }
    fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension(format!("{}.new", std::process::id()));
        let body = format!(
            "preset={}\naccent={:06X}\ncanvas={:06X}\ngifs={}\ntabs={}\nalbum_grid={}\nemoji_scale={}\ncompact_controls={}\nemoji_autoplay={}\ncircles={}\nprefetch={}\nreduce_navigation={}\nsave_to_downloads={}\ntab_unread_badge={}\nsystem_notifications={}\n",
            self.preset, self.accent, self.canvas, self.gifs, tabs::encode(&self.tabs), self.album_grid, self.emoji_scale, self.compact_controls, self.emoji_autoplay, self.circles, self.prefetch, self.reduce_navigation, self.save_to_downloads, self.tab_unread_badge, self.system_notifications
        );
        #[cfg(target_os = "android")]
        let body=format!("{body}android_notice_previews={}\n",self.android_notice_previews);
        let body = format!("{body}language={}\ntap_media_edges={}\nanimate_picker_previews={}\n", self.language.stored(), self.tap_media_edges, self.animate_picker_previews);
        std::fs::write(&tmp, body)?;
        std::fs::rename(tmp, path)
    }
    fn apply_language(&self, ui: &MainWindow) {
        let language = self.language.resolve_with(preferred_host_languages, RELEASE_LANGUAGES);
        self.apply_resolved_language(ui, language);
    }

    fn apply_resolved_language(&self, ui: &MainWindow, language: i18n::Language) {
        // The bundle is registered by MainWindow::new.
        debug_assert!(RELEASE_LANGUAGES.contains(&language));
        let applied = slint::select_bundled_translation(language.tag()).is_ok();
        if applied {
            i18n::publish_effective_language(language);
            #[cfg(all(target_os = "android", feature = "private-client", not(feature = "history-lab")))]
            crate::telegram::live::notifications_android::set_app_locale(language);
        }
        #[cfg(windows)]
        if applied || i18n::windows_shell_labels().is_none() {
            // Bind normally seeds this before the worker or tray starts. If
            // selection failed at startup, use the same Slint source copy.
            i18n::publish_windows_shell_labels(windows_shell_copy_from_ui(ui));
        }
        let ui = ui.global::<Preferences>();
        ui.set_language_tag(self.language.stored().into());
        ui.set_language_active_name(i18n::effective_language().endonym().into());
    }

    fn apply(&self, ui: &MainWindow) {
        let g = ui.global::<Preferences>();
        let (accent, canvas, outgoing) = match self.preset {
            1 => (0xc3a3ff, 0x171323, 0x584476),
            2 => (0x6ddbc2, 0x0b201f, 0x225d56),
            3 => {
                let [r, g, b] = rgb(self.accent);
                (
                    self.accent,
                    self.canvas,
                    ((u32::from(r) * 2 / 5) << 16)
                        | ((u32::from(g) * 2 / 5) << 8)
                        | (u32::from(b) * 2 / 5),
                )
            }
            _ => (0x409cff, 0x000000, 0x285f90),
        };
        g.set_preset(self.preset as i32);
        g.set_accent(paint(accent));
        g.set_canvas(paint(canvas));
        g.set_surface(if self.preset == 0 {
            paint(0x1c1c1e)
        } else {
            raised(canvas, 20, 255)
        });
        g.set_divider(if self.preset == 0 {
            paint(0x38383a)
        } else {
            raised(canvas, 43, 255)
        });
        g.set_glass(if self.preset == 0 {
            Color::from_argb_u8(226, 50, 50, 55)
        } else {
            raised(canvas, 44, 226)
        });
        g.set_outgoing(paint(outgoing));
        g.set_custom_accent(format!("#{:06X}", self.accent).into());
        g.set_custom_canvas(format!("#{:06X}", self.canvas).into());
        g.set_gifs(self.gifs);
        let stop_picker_previews = g.get_animate_picker_previews() && !self.animate_picker_previews;
        g.set_animate_picker_previews(self.animate_picker_previews);
        if stop_picker_previews {
            g.invoke_stop_picker_previews();
        }
        g.set_tab_routes(ModelRc::new(VecModel::from(self.tabs.clone())));
        g.set_album_grid(self.album_grid);
        g.set_emoji_scale(self.emoji_scale);
        g.set_compact_controls(self.compact_controls);
        g.set_emoji_autoplay(self.emoji_autoplay);
        g.set_circles(self.circles);
        g.set_prefetch(self.prefetch);
        g.set_tap_media_edges(self.tap_media_edges);
        g.set_reduce_navigation(self.reduce_navigation);
        g.set_windows(cfg!(windows));
        g.set_save_to_downloads(self.save_to_downloads);
        g.set_tab_unread_badge(self.tab_unread_badge);
        g.set_system_notifications(self.system_notifications);
        #[cfg(target_os = "android")]
        {
            g.set_android_notice_previews(self.android_notice_previews);
            #[cfg(all(feature = "private-client", not(feature = "history-lab")))]
            crate::telegram::live::notifications_android::set_previews(self.android_notice_previews);
        }
    }
}
pub fn bind(ui: &MainWindow, dir: Option<PathBuf>) {
    let path = dir.map(|d| d.join("ui-preferences"));
    let initial = path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map_or_else(Settings::default, |s| Settings::read(&s));
    initial.apply_language(ui);
    initial.apply(ui);
    let languages = RELEASE_LANGUAGES.iter().map(|locale| LanguageOption {
        tag: locale.tag().into(),
        label: locale.endonym().into(),
    }).collect::<Vec<_>>();
    ui.global::<Preferences>().set_language_options(ModelRc::new(VecModel::from(languages)));
    #[cfg(all(feature = "private-client", not(feature = "history-lab")))]
    {
        use crate::telegram::live::native_notifications as system;
        let g = ui.global::<Preferences>();
        g.set_system_notifications_supported(system::SUPPORTED);
        if initial.system_notifications && system::SUPPORTED {
            g.set_notification_permission(system::permission_status());
        }
    }
    let state = Rc::new(RefCell::new(initial));
    #[cfg(all(target_os = "android", feature = "private-client", not(feature = "history-lab")))]
    let _ = ANDROID_LANGUAGE_BINDING.try_with(|binding| {
        if let Ok(mut bound) = binding.try_borrow_mut() {
            *bound = Some(Rc::new(AndroidLanguageBinding {
                ui: ui.as_weak(),
                state: Rc::downgrade(&state),
            }));
        }
    });
    let weak = ui.as_weak();
    ui.global::<Preferences>().on_dismiss_input(move || {
        if let Some(ui) = weak.upgrade() {
            ui.invoke_dismiss_input();
        }
    });
    let weak = ui.as_weak();
    ui.global::<Preferences>()
        .on_change(move |key, arg, value| {
            let Some(ui) = weak.upgrade() else { return };
            let g = ui.global::<Preferences>();
            let mut next = state.borrow().clone();
            match key.as_str() {
                "language" => {
                    let Some(language) = LanguagePreference::parse(value.as_str(), RELEASE_LANGUAGES) else {
                        return;
                    };
                    if language == next.language { return; }
                    next.language = language;
                }
                "preset" if (0..=3).contains(&arg) => next.preset = arg as usize,
                "custom" => {
                    let Some((accent, canvas)) = value.split_once('/') else {
                        return;
                    };
                    let (Some(a), Some(c)) = (
                        hex(accent).filter(|c| valid_accent(*c)),
                        hex(canvas).filter(|c| valid_canvas(*c)),
                    ) else {
                        g.set_feedback(PreferencesFeedback::InvalidColors);
                        return;
                    };
                    if !contrast_ok(a, c) {
                        g.set_feedback(PreferencesFeedback::LowContrast);
                        return;
                    }
                    next.accent = a;
                    next.canvas = c;
                    next.preset = 3;
                }
                "reset-theme" => {
                    let default = Settings::default();
                    next.preset = default.preset;
                    next.accent = default.accent;
                    next.canvas = default.canvas;
                }
                "gifs" => next.gifs = arg != 0,
                "animate-picker-previews" if (0..=1).contains(&arg) => next.animate_picker_previews = arg != 0,
                "album-grid" => next.album_grid = arg != 0,
                "emoji-scale" if (0..=2).contains(&arg) => next.emoji_scale = arg,
                "toolbar" => if !tabs::apply(&mut next.tabs,arg,value.as_str()) {return;},
                "compact-controls" => next.compact_controls = arg != 0,
                "emoji-autoplay" => next.emoji_autoplay = arg != 0,
                "circles" => next.circles = arg != 0,
                "prefetch" => next.prefetch = arg != 0,
                "tap-media-edges" if (0..=1).contains(&arg) => next.tap_media_edges = arg != 0,
                "reduce-navigation" => next.reduce_navigation = arg != 0,
                "save-to-downloads" if cfg!(windows) => next.save_to_downloads = arg != 0,
                "tab-unread-badge" => next.tab_unread_badge = arg != 0,
                #[cfg(all(target_os = "android", feature = "private-client", not(feature = "history-lab")))]
                "android-notice-previews" if g.get_system_notifications_supported() => next.android_notice_previews=arg!=0,
                #[cfg(all(feature = "private-client", not(feature = "history-lab")))]
                "system-notifications" if g.get_system_notifications_supported() => next.system_notifications = arg != 0,
                #[cfg(all(feature = "private-client", not(feature = "history-lab")))]
                "notification-permission" if g.get_system_notifications() && g.get_system_notifications_supported() => {
                    use crate::telegram::live::native_notifications as system;
                    system::request_permission();
                    g.set_notification_permission(system::permission_status());
                    return;
                }
                #[cfg(all(feature = "private-client", not(feature = "history-lab")))]
                "notification-os-settings" if g.get_system_notifications() && g.get_system_notifications_supported() => {
                    crate::telegram::live::native_notifications::open_system_settings();
                    return;
                }
                _ => return,
            };
            if let Some(path) = path.as_ref() {
                if next.save(path).is_err() {
                    g.set_feedback(PreferencesFeedback::SaveFailed);
                    return;
                }
            }
            let notifications_changed = next.system_notifications != state.borrow().system_notifications;
            if next.language != state.borrow().language { next.apply_language(&ui); }
            next.apply(&ui);
            *state.borrow_mut() = next;
            if notifications_changed {
                let enabled = g.get_system_notifications();
                g.invoke_system_notifications_changed(enabled);
                #[cfg(all(feature = "private-client", not(feature = "history-lab")))]
                if enabled {
                    use crate::telegram::live::native_notifications as system;
                    #[cfg(target_os = "android")]
                    if system::permission_status() == 0 { system::request_permission(); }
                    g.set_notification_permission(system::permission_status());
                }
            }
            g.set_feedback(if path.is_some() {
                PreferencesFeedback::None
            } else {
                PreferencesFeedback::Temporary
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn locale_mode_preserves_legacy_profiles_and_fails_closed() {
        for input in ["preset=0\n", "language=broken\n", "language=xx\n"] {
            assert_eq!(Settings::read(input).language.stored(), "ru");
        }
        assert_eq!(Settings::read("language=system\n").language.stored(), "system");
    }
    #[test]
    fn picker_preview_setting_preserves_legacy_and_invalid_defaults() {
        for contents in ["", "gifs=false\n", "animate_picker_previews=no\n"] {
            assert!(Settings::read(contents).animate_picker_previews);
        }
        let p = Settings::read("animate_picker_previews=false\ngifs=true\nreduce_navigation=false\n");
        assert!(!p.animate_picker_previews && p.gifs && !p.reduce_navigation);
    }

    #[test]
    fn settings_ignore_corrupt_and_unreadable_values() {
        assert!(!contrast_ok(0x409cff, 0x3e3e3e));
        let p = Settings::read("preset=9\naccent=000000\ncanvas=FFFFFF\ngifs=false\ncircles=typo\nprefetch=false\nreduce_navigation=true\nfuture_setting=x");
        assert_eq!((p.preset, p.accent, p.canvas), (0, 0x409cff, 0x101822));
        assert_eq!(
            (p.gifs, p.circles, p.prefetch, p.reduce_navigation),
            (false, true, false, true)
        );
    }
    #[test]
    fn valid_custom_colors_roundtrip_and_overwrite() {
        let path = std::env::temp_dir().join(format!(
            "skit-settings-{}-{:?}-test",
            std::process::id(),
            std::thread::current().id()
        ));
        let mut p = Settings {
            preset: 3,
            accent: hex(" #82FFBE ").unwrap(),
            canvas: hex("#162532").unwrap(),
            ..Settings::default()
        };
        p.save(&path).unwrap();
        p.tabs = vec![2,6,5,0,3];
        p.album_grid = false;
        p.emoji_scale = 1;
        p.compact_controls = false;
        p.emoji_autoplay = false;
        p.prefetch = false;
        p.animate_picker_previews = false;
        p.tab_unread_badge = false;
        p.language = LanguagePreference::System;
        p.save(&path).unwrap();
        let recovered = Settings::read(&std::fs::read_to_string(&path).unwrap());
        std::fs::remove_file(path).unwrap();
        assert_eq!(p, recovered);
    }
}
