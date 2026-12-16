//! Graphics quality profile, modelled on Telegram Android's device classes
//! (SharedConfig.measureDevicePerformanceClass and LiteMode). The class gives
//! the starting level; the user can override it in Appearance settings.
//! Levels: 0 flat translucent, 1 lit glass, 2 liquid glass with metaballs.
use slint::ComponentHandle;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Low,
    Average,
    High,
}

/// What we can learn about the device without a GPU query or user data.
#[derive(Clone, Copy, Debug, Default)]
pub struct Specs {
    pub cores: u32,
    /// Fastest core, MHz. Unknown on Windows.
    pub max_mhz: Option<u32>,
    pub ram_mb: Option<u64>,
    pub android_sdk: Option<u32>,
    /// False when the window is drawn by the CPU renderer.
    pub gpu: bool,
}

pub fn classify(s: &Specs) -> Class {
    let sdk = s.android_sdk.unwrap_or(u32::MAX);
    let freq = s.max_mhz;
    let below = |limit: u32| freq.is_some_and(|f| f <= limit);
    if !s.gpu
        || sdk < 21
        || s.cores <= 2
        || (s.cores <= 4 && below(1250))
        || (s.cores <= 4 && below(1600) && sdk <= 21)
        || (s.cores <= 4 && below(1300) && sdk <= 24)
        || s.ram_mb.is_some_and(|r| r < 2048)
    {
        Class::Low
    } else if s.cores < 8
        || below(2055)
        || (freq.is_none() && s.cores == 8 && sdk <= 23)
        || s.ram_mb.is_some_and(|r| r < 4096)
    {
        Class::Average
    } else {
        Class::High
    }
}

pub fn level(c: Class) -> i32 {
    match c {
        Class::Low => 0,
        Class::Average => 1,
        Class::High => 2,
    }
}

pub fn detect() -> Specs {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
    let software = std::env::var("SLINT_BACKEND").is_ok_and(|b| b.contains("software"));
    Specs {
        cores,
        max_mhz: max_mhz(cores),
        ram_mb: ram_mb(),
        android_sdk: android_sdk(),
        gpu: !software,
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn max_mhz(cores: u32) -> Option<u32> {
    (0..cores)
        .filter_map(|i| {
            let p = format!("/sys/devices/system/cpu/cpu{i}/cpufreq/cpuinfo_max_freq");
            std::fs::read_to_string(p).ok()?.trim().parse::<u32>().ok()
        })
        .max()
        .map(|khz| khz / 1000)
}
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn max_mhz(_: u32) -> Option<u32> {
    None
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn ram_mb() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb = s.lines().find(|l| l.starts_with("MemTotal:"))?;
    Some(kb.split_whitespace().nth(1)?.parse::<u64>().ok()? / 1024)
}
#[cfg(windows)]
fn ram_mb() -> Option<u64> {
    #[repr(C)]
    struct Status {
        length: u32,
        load: u32,
        total: u64,
        rest: [u64; 6],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(status: *mut Status) -> i32;
    }
    let mut s = Status { length: std::mem::size_of::<Status>() as u32, load: 0, total: 0, rest: [0; 6] };
    (unsafe { GlobalMemoryStatusEx(&mut s) } != 0).then_some(s.total / (1024 * 1024))
}
#[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
fn ram_mb() -> Option<u64> {
    None
}

#[cfg(target_os = "android")]
fn android_sdk() -> Option<u32> {
    extern "C" {
        fn __system_property_get(name: *const u8, value: *mut u8) -> i32;
    }
    let mut buf = [0u8; 92];
    let n = unsafe { __system_property_get(c"ro.build.version.sdk".as_ptr().cast(), buf.as_mut_ptr()) };
    std::str::from_utf8(&buf[..n.max(0) as usize]).ok()?.parse().ok()
}
#[cfg(not(target_os = "android"))]
fn android_sdk() -> Option<u32> {
    None
}

/// Saved choice: -1 automatic, otherwise a fixed level.
fn parse(saved: Option<&str>) -> i32 {
    saved
        .and_then(|s| s.trim().parse::<i32>().ok())
        .filter(|v| (-1..=2).contains(v))
        .unwrap_or(-1)
}

/// Automatic level, highest allowed level and the saved choice.
fn profile(dir: Option<&Path>) -> (i32, i32, i32) {
    let specs = detect();
    // The software renderer draws gradients without rounded corners, so lit
    // and liquid glass would show square boxes: keep it on the flat level.
    let cap = if specs.gpu { 2 } else { 0 };
    let saved = dir.and_then(|d| std::fs::read_to_string(d.join("graphics")).ok());
    (level(classify(&specs)), cap, parse(saved.as_deref()))
}

fn effective(auto: i32, cap: i32, choice: i32) -> i32 {
    if choice < 0 {
        auto.min(cap)
    } else {
        choice.min(cap)
    }
}

/// Desktop, before the first window: lit and liquid glass draw a frosted
/// backdrop, which only the Skia renderer can do. The flat level keeps the
/// lighter FemtoVG renderer. A renderer named in SLINT_BACKEND wins. Returns
/// whether the frosted backdrop is available.
#[cfg(not(target_os = "android"))]
pub fn select_renderer(dir: Option<&Path>) -> bool {
    if let Ok(backend) = std::env::var("SLINT_BACKEND") {
        return backend.contains("skia");
    }
    let (auto, cap, choice) = profile(dir);
    let skia = effective(auto, cap, choice) >= 1;
    let name = if skia { "skia" } else { "femtovg" };
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name(name.into())
        .select()
        .is_ok()
        && skia
}

/// Desktop: Skia may still end up drawing on the CPU (no usable GPU). The
/// blur is then far too slow for every frame, so frost is switched off after
/// the first frame shows which surface was made.
#[cfg(not(target_os = "android"))]
pub fn watch_fallback(ui: &crate::MainWindow) {
    if !ui.global::<crate::Graphics>().get_frost() {
        return;
    }
    let weak = ui.as_weak();
    let checked = std::cell::Cell::new(false);
    let _ = ui.window().set_rendering_notifier(move |state, _| {
        if checked.get() || !matches!(state, slint::RenderingState::AfterRendering) {
            return;
        }
        checked.set(true);
        if i_slint_renderer_skia::software_fallback() {
            if let Some(ui) = weak.upgrade() {
                ui.global::<crate::Graphics>().set_frost(false);
            }
        }
    });
}

/// `frost`: the window renderer draws the frosted backdrop (Skia). The
/// renderer is fixed for the process, so a change to or from the flat level
/// takes effect on the next start there.
pub fn bind(ui: &crate::MainWindow, dir: Option<PathBuf>, frost: bool) {
    let (auto, cap, choice) = profile(dir.as_deref());
    let path = dir.map(|d| d.join("graphics"));
    let g = ui.global::<crate::Graphics>();
    g.set_frost(frost);
    g.set_auto_level(auto);
    g.set_choice(choice);
    g.set_level(effective(auto, cap, choice));
    let weak = ui.as_weak();
    g.on_choose(move |choice| {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<crate::Graphics>();
        if let Some(p) = &path {
            let _ = p.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(p, choice.to_string());
        }
        g.set_choice(choice);
        g.set_level(effective(g.get_auto_level(), cap, choice));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(cores: u32, mhz: Option<u32>, ram: Option<u64>, sdk: Option<u32>) -> Specs {
        Specs { cores, max_mhz: mhz, ram_mb: ram, android_sdk: sdk, gpu: true }
    }
    #[test]
    fn classes() {
        assert_eq!(classify(&s(8, Some(2850), Some(8192), Some(34))), Class::High);
        assert_eq!(classify(&s(8, Some(2000), Some(6144), Some(33))), Class::Average);
        assert_eq!(classify(&s(4, Some(1200), Some(3072), Some(29))), Class::Low);
        assert_eq!(classify(&s(8, Some(2400), Some(1536), Some(30))), Class::Low);
        assert_eq!(classify(&s(6, None, Some(16384), None)), Class::Average);
        assert_eq!(classify(&s(16, None, Some(32768), None)), Class::High);
        assert_eq!(classify(&Specs { gpu: false, ..s(16, None, Some(32768), None) }), Class::Low);
    }
    #[test]
    fn saved_choice() {
        assert_eq!(parse(None), -1);
        assert_eq!(parse(Some("2\n")), 2);
        assert_eq!(parse(Some("7")), -1);
        assert_eq!(parse(Some("x")), -1);
    }
}
