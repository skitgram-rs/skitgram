//! Deterministic offscreen Slint benchmark, without account, files, network or TDLib.
use skitgram_core::{
    telegram::live::{
        bind,
        lab::{self, Feed},
    },
    HistoryProbe, MainWindow, Telegram,
};
use slint::{
    platform::{
        self,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        Platform, WindowAdapter,
    },
    ComponentHandle, Rgb8Pixel, SharedPixelBuffer,
};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};
struct Backend {
    ms: Rc<Cell<u64>>,
    window: Rc<MinimalSoftwareWindow>,
}
impl Platform for Backend {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }
    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(self.ms.get())
    }
}
#[cfg(windows)]
fn memory() -> (usize, usize) {
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        size: u32,
        faults: u32,
        peak: usize,
        current: usize,
        rest: [usize; 6],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, size: u32) -> i32;
    }
    let mut c = Counters::default();
    let size = std::mem::size_of::<Counters>() as u32;
    assert_ne!(unsafe { K32GetProcessMemoryInfo(-1, &mut c, size) }, 0);
    (c.current / 1024, c.peak / 1024)
}
#[cfg(any(target_os = "android", target_os = "linux"))]
fn memory() -> (usize, usize) {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = |key: &str| {
        s.lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
            .unwrap_or_default()
    };
    (kb("VmRSS:"), kb("VmHWM:"))
}
#[cfg(not(any(windows, target_os = "android", target_os = "linux")))]
fn memory() -> (usize, usize) {
    (0, 0)
}
fn micros(t: Instant) -> u64 {
    t.elapsed().as_micros() as u64
}
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let n: usize = args[0].parse().unwrap();
    let kind = &args[1];
    let steps = args
        .get(2)
        .map(|s| s.parse::<usize>().unwrap())
        .unwrap_or(80);
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let ms = Rc::new(Cell::new(10));
    platform::set_platform(Box::new(Backend {
        window: window.clone(),
        ms: ms.clone(),
    }))
    .unwrap();
    let ui = MainWindow::new().unwrap();
    let _session = bind(&ui, None);
    ui.show().unwrap();
    // Keep the original Android baseline comparable. Opt in separately to
    // mobile widget metrics when exercising a compact layout on the desktop.
    let mobile = std::env::var_os("SKITGRAM_COMPACT").is_some();
    ui.global::<skitgram_core::Metrics>().set_mobile(mobile);
    let compact = mobile || cfg!(target_os = "android");
    let (width, height) = if compact { (1080, 2372) } else { (1080, 800) };
    if compact {
        ui.window()
            .dispatch_event(platform::WindowEvent::ScaleFactorChanged { scale_factor: 3. });
    }
    ui.window()
        .set_size(slint::PhysicalSize::new(width, height));
    let g = ui.global::<Telegram>();
    g.set_opened(true);
    g.set_ready(true);
    g.set_tab(0);
    g.set_read_enabled(false);
    let probe = ui.global::<HistoryProbe>();
    probe.set_active(true);
    let made = Rc::new(Cell::new(0));
    let counter = made.clone();
    probe.on_created(move || counter.set(counter.get() + 1));
    let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(width, height);
    let marked = Cell::new(-1_f32);
    let mut frame = |delta: f32| {
        let start = Instant::now();
        probe.set_delta(delta);
        probe.set_pulse(probe.get_pulse() + 1);
        ms.set(ms.get() + 16);
        platform::update_timers_and_animations();
        window.request_redraw();
        assert!(window.draw_if_needed(|r| {
            let _ = r.render(pixels.make_mut_slice(), width as usize);
        }));
        if kind == "drag" || kind == "ime" {
            let y = pixels
                .as_slice()
                .chunks_exact(width as usize)
                .position(|line| {
                    let p = line[4];
                    (7..=13).contains(&p.r) && (28..=39).contains(&p.g) && (47..=60).contains(&p.b)
                });
            marked.set(y.map_or(-1., |y| y as f32 / ui.window().scale_factor()));
        }
        micros(start)
    };
    for _ in 0..28 {
        frame(0.);
    }
    if kind == "ime" {
        use slint::{LogicalPosition, LogicalSize, Model};
        assert!(
            compact && n > 0,
            "use SKITGRAM_COMPACT=1 and at least one message"
        );
        // A gesture inset is already reserved while the IME is down. On
        // Android the IME overlaps this inset instead of stacking above it.
        let bottom_inset = 16.;
        i_slint_core::window::WindowInner::from_pub(ui.window()).set_window_item_safe_area(
            i_slint_core::lengths::LogicalEdges::new(40., bottom_inset, 0., 0.),
        );
        let mut feed = Feed::new(n, "short");
        feed.open(&ui, false);
        feed.publish(&ui);
        let model = g.get_messages();
        let last = model.row_count() - 1;
        let mut row = model.row_data(last).unwrap();
        row.picked = true;
        model.set_row_data(last, row);
        for _ in 0..28 {
            frame(0.);
        }
        let base = marked.get();
        let size = ui.window().size().to_logical(ui.window().scale_factor());
        let mut worst = 0_f32;
        // Opening, resizing for an emoji panel, returning to keys and closing.
        for bottom in (1..=16).chain((0..16).rev()) {
            let h = bottom as f32 * 25.;
            ui.window().set_virtual_keyboard(
                LogicalPosition::new(0., size.height - h),
                LogicalSize::new(size.width, h),
                i_slint_core::InternalToken,
            );
            frame(0.);
            if bottom == 16 {
                assert!(ui.global::<skitgram_core::Metrics>().get_keyboard_moving());
            }
            let expected = base - (h - bottom_inset).max(0.);
            let drift = (marked.get() - expected).abs();
            worst = worst.max(drift);
            assert!(
                marked.get() > 0. && drift <= 1.,
                "IME height {h}, drift {drift}"
            );
            if bottom == 16 || bottom == 0 {
                // Both the open and closed keyboard must hand off to the
                // live layout at the very same position, without a late jump.
                for _ in 0..8 {
                    frame(0.);
                    let handoff = (marked.get() - expected).abs();
                    worst = worst.max(handoff);
                    assert!(handoff <= 1., "IME height {h}, handoff drift {handoff}");
                }
                assert!(!ui.global::<skitgram_core::Metrics>().get_keyboard_moving());
            }
        }
        println!("32 IME frames and return to live history, max drift {worst}px");
        ui.hide().unwrap();
        return;
    }
    if kind == "chat-scroll" {
        use skitgram_core::{ListItem, PreviewLayout, PreviewLines};
        use slint::platform::WindowEvent;
        assert!(steps > 0, "chat-scroll needs at least one frame");
        // Count preview rebindings independently of GPU and font performance.
        let splits = Rc::new(Cell::new(0usize));
        let counter = splits.clone();
        ui.global::<PreviewLayout>().on_split(move |text, _, _| {
            counter.set(counter.get() + 1);
            PreviewLines {
                first: text,
                second: Default::default(),
            }
        });
        let rows: Vec<_> = (1..=n)
            .map(|i| ListItem {
                id: i as i32,
                title: format!("Chat {i}").into(),
                preview: format!("Message {i}").into(),
                ..Default::default()
            })
            .collect();
        g.set_rows(slint::ModelRc::new(slint::VecModel::from(rows)));
        g.set_selected(0);
        for _ in 0..28 {
            frame(0.);
        }
        let initial = splits.replace(0);
        let mut times = Vec::new();
        for i in 0..steps {
            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(145., 290.),
                delta_x: 0.,
                delta_y: if i < steps / 2 { -58. } else { 58. },
            });
            times.push(frame(0.));
        }
        times.sort_unstable();
        println!(
            "rows={n} frames={steps} initial={initial} splits={} p50_us={} p95_us={} rss_kib={}",
            splits.get(),
            times[steps / 2],
            times[steps * 95 / 100],
            memory().0
        );
        ui.hide().unwrap();
        return;
    }
    if kind == "anchor" {
        lab::anchor_regression(&ui, |dy| {
            frame(dy);
        });
        ui.hide().unwrap();
        return;
    }
    if kind == "drag" {
        lab::continuous_drag(
            &ui,
            |dy| {
                frame(dy);
            },
            || marked.get(),
        );
        ui.hide().unwrap();
        return;
    }
    if kind == "updates" {
        println!("{}", lab::dialog_updates(&ui, n, steps));
        ui.hide().unwrap();
        return;
    }
    if kind == "lists" {
        lab::lists_regression(&ui, || {
            frame(0.);
        });
        println!("lists ok");
        ui.hide().unwrap();
        return;
    }
    if kind == "viewer" {
        let report = lab::viewer_regression(&ui, |dt| {
            ms.set(ms.get() + dt.saturating_sub(16));
            frame(0.)
        });
        println!("{}", report);
        ui.hide().unwrap();
        return;
    }
    let mut feed = Feed::new(n, kind);
    let mut result = vec![];
    for warm in [false, true] {
        lab::take_projected();
        made.set(0);
        let t = Instant::now();
        feed.open(&ui, warm);
        if warm {
            frame(0.);
        }
        let cache = if warm { micros(t) } else { 0 };
        let model = Instant::now();
        feed.publish(&ui);
        let apply = micros(model);
        frame(0.);
        let first = micros(t);
        let built = lab::take_projected();
        let widgets = made.replace(0);
        for _ in 0..3 {
            frame(0.);
        }
        let h = probe.get_usable();
        let extent = probe.get_extent();
        let mounted = probe.get_mounted();
        assert!(
            h > 0. && extent > h && mounted > 0,
            "invalid viewport {h} {extent} {mounted}"
        );
        let t = Instant::now();
        feed.edit(&ui);
        frame(0.);
        let patch = micros(t);
        let edited = lab::take_projected();
        let mut samples = vec![];
        let mut peak_mounted = mounted;
        let mut moved = 0;
        for (scenario, step) in [("slow", 5.), ("fling", h * 0.52), ("reverse", -h * 0.37)] {
            let mut delta = step;
            if scenario == "reverse" && probe.get_offset() < h * 0.1 {
                delta = -delta;
            }
            for _ in 0..steps {
                let before = probe.get_offset();
                let elapsed = frame(delta);
                peak_mounted = peak_mounted.max(probe.get_mounted());
                samples.push((scenario, elapsed));
                let after = probe.get_offset();
                if (before - after).abs() > 0.05 {
                    moved += 1;
                }
                if after <= 0.1 || after >= probe.get_extent() - probe.get_usable() - 0.1 {
                    delta = -delta;
                }
            }
        }
        assert!(moved > steps * 2, "no scrolling: {moved}");
        assert_eq!(edited, 1, "an edit reprojected unrelated rows");
        if !cfg!(feature = "classic-history") {
            assert!(peak_mounted < 110, "unbounded bubble count {peak_mounted}");
        }
        let (rss, peak) = memory();
        result.push(serde_json::json!({"rows":n,"kind":kind,"warm":warm,"cache_us":cache,"first_us":first,
            "model_us":apply,"projected":built,"created":widgets,"mounted":mounted,"max_mounted":peak_mounted,"edit_us":patch,
            "edit_projected":edited,"usable":h,"extent":extent,"moved":moved,"rss_kib":rss,"peak_kib":peak,"frames":samples}));
        feed.close(&ui);
        frame(0.);
    }
    println!("{}", serde_json::to_string(&result).unwrap());
    ui.hide().unwrap();
}
