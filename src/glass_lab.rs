//! Offline Android comparison of the same scenes using both backdrop paths.
//! The bench APK has a separate package, no network permission and no TDLib.
use crate::{telegram::live::lab, Graphics, HistoryProbe, MainWindow, Telegram};
use i_slint_renderer_skia::glass_lab as gpu;
use slint::{ComponentHandle, Model, ModelRc, Timer, VecModel};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

const WARM: usize = 60;
const SAMPLES: usize = 120;

pub fn run(ui: &MainWindow, dir: PathBuf) {
    let g = ui.global::<Telegram>();
    g.set_opened(true);
    g.set_ready(true);
    g.set_tab(0);
    g.set_read_enabled(false);
    lab::showcase(ui);
    g.set_selected(0);
    let source = g.get_rows();
    let data = (0..120)
        .map(|i| {
            let mut row = source.row_data(i % source.row_count()).unwrap();
            row.id = i as i32 + 1;
            row.missed = i % 3 == 2;
            row.outgoing_call = i % 3 == 1;
            row
        })
        .collect::<Vec<_>>();
    let model = ModelRc::new(VecModel::from(data));
    g.set_rows(model.clone());
    g.set_contacts(model.clone());
    g.set_calls(model);
    let offset = Rc::new(Cell::new(0));
    let pos = offset.clone();
    g.on_chat_window(move |first, _, _, _| pos.set(first));
    let pos = offset.clone();
    g.on_directory_band(move |_, _, _, _, first, _| pos.set(first));
    let mut feed = lab::Feed::new(160, "short");
    let weak = ui.as_weak();
    let mut last = Instant::now();
    let mut frames = gpu::frames();
    let mut gaps = Vec::with_capacity(SAMPLES);
    let mut results = Vec::new();
    let mut step = 0;
    let mut pass = 0;
    let mut min_y = i32::MAX;
    let mut max_y = i32::MIN;
    let advance = Rc::new(RefCell::new(move || {
        let Some(ui) = weak.upgrade() else { return false };
        let Some(&scene) = ["chats", "contacts", "calls", "dialog"].get(pass / 5) else {
            return false;
        };
        // Advance only after a real swap. SurfaceFlinger is still the source
        // of truth for presentation time; this fixture reports swap spacing.
        if frames == gpu::frames() {
            eprintln!("Glass fixture requires the OpenGL swap counter; no sample was recorded");
            return false;
        }
        frames = gpu::frames();
        let now = Instant::now();
        let mode = ["legacy", "shared", "shared", "legacy", "flat"][pass % 5];
        let probe = ui.global::<HistoryProbe>();
        if step == 0 {
            gpu::set_legacy(mode == "legacy");
            lab::set_graphics(&ui, if mode == "flat" { 0 } else { 2 });
            ui.global::<Graphics>().set_frost(true);
            if pass % 5 == 0 {
                let g = ui.global::<Telegram>();
                g.set_tab([0, 4, 1, 0][pass / 5]);
                g.invoke_show_notice(Default::default());
                if scene == "dialog" {
                    feed.open(&ui, false);
                    feed.publish(&ui);
                    probe.set_active(true);
                }
            }
        }
        if step == WARM {
            gpu::take();
            gaps.clear();
            min_y = i32::MAX;
            max_y = i32::MIN;
        }
        if step > WARM {
            gaps.push(now.duration_since(last).as_micros() as u64);
            let y = if scene == "dialog" {
                probe.get_offset() as i32
            } else {
                offset.get()
            };
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        last = now;
        if step == WARM + SAMPLES {
            gaps.sort_unstable();
            let elapsed = gaps.iter().sum::<u64>();
            let (strips, draws) = gpu::take();
            results.push(serde_json::json!({
                "scene":scene, "mode":mode, "frames":SAMPLES, "us":elapsed,
                "fps":(1e8 * SAMPLES as f64 / elapsed as f64).round()/100.,
                "median_us":gaps[SAMPLES/2],
                "p95_us":gaps[(SAMPLES * 95).div_ceil(100) - 1],
                "over_9_2ms":gaps.iter().filter(|&&t| t>9200).count(),
                "over_25ms":gaps.iter().filter(|&&t| t>25000).count(),
                "strips":strips,"draws":draws, "range":[min_y,max_y]
            }));
            let _ = std::fs::write(
                dir.join("result.json"),
                serde_json::to_vec(&results).unwrap(),
            );
            pass += 1;
            step = 0;
            if pass >= 20 {
                return false;
            }
            ui.window().request_redraw();
            return true;
        }
        let dy = if step % 60 < 30 { 18. } else { -18. };
        if scene == "dialog" {
            probe.set_delta(dy);
            probe.set_pulse(probe.get_pulse() + 1);
        } else {
            ui.window()
                .dispatch_event(slint::platform::WindowEvent::PointerScrolled {
                    position: slint::LogicalPosition::new(145., 290.),
                    delta_x: 0.,
                    delta_y: -dy,
                });
        }
        step += 1;
        ui.window().request_redraw();
        true
    }));
    let finished = Rc::new(Cell::new(false));
    ui.window().set_rendering_notifier(move |state, _| {
        if finished.get() || !matches!(state, slint::RenderingState::AfterRendering) {
            return;
        }
        let advance = advance.clone();
        let finished = finished.clone();
        // AfterRendering fires just before swap: defer the next synthetic
        // input to the event loop, not an always-awake 1 ms polling timer.
        Timer::single_shot(Duration::ZERO, move || {
            if !advance.borrow_mut()() {
                finished.set(true);
                i_slint_backend_android_activity::set_fixture_motion(false);
            }
        });
    }).expect("glass fixture requires a Skia rendering notifier");
    i_slint_backend_android_activity::set_fixture_motion(true);
    ui.window().request_redraw();
}
