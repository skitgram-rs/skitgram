//! One composer decoder, borrowed from the chat when the panel is open.
//! Rotate within the visible rows; never mount or decode the hidden catalogue.
use super::*;
use std::collections::HashSet;
use std::ops::Range;

const ACTIVE_INTERVAL: Duration = Duration::from_millis(67);
const COVERED_INTERVAL: Duration = Duration::from_millis(250);
const SCROLL_SETTLE: Duration = Duration::from_millis(220);
const PLAY_TIME: Duration = Duration::from_millis(2100);
const NO_FRAME: Duration = Duration::from_secs(8);
const LOAD_TIME: Duration = Duration::from_secs(22);

struct Active {
    index: usize,
    since: Instant,
    first_frame: Option<Instant>,
    stream: Option<inline::Preview>,
}
#[derive(Default)]
struct Tray {
    request: i32,
    visible: Range<usize>,
    last: Option<usize>,
    // A reply carries only the picker request ID and tile, not a playback ID.
    // Once disabled, do not reopen this generation to old, same-tile replies.
    previews_parked: bool,
    failed: HashSet<usize>,
    next_at: Option<Instant>,
    active: Option<Active>,
}
thread_local! {
    static TRAY: RefCell<Tray> = RefCell::new(Tray::default());
    static CLOCK: slint::Timer = slint::Timer::default();
}

fn want(req: i32, idx: Option<usize>) {
    if req < 0 {
        return;
    }
    PIPE.with_borrow(|p| {
        if let Some(ch) = p.as_ref().and_then(std::rc::Weak::upgrade) {
            ch.borrow()
                .reports
                .post(|m| m.picker_motion = Some((req, idx)));
        }
    });
}
fn clear(panel: &crate::StickerPanel) {
    panel.set_active_tile(-1);
    panel.set_active_frame(Default::default());
}
pub(in super::super) fn shutdown() {
    CLOCK.with(|c| c.stop());
    TRAY.with_borrow_mut(|s| {
        *s = Tray {
            request: -1,
            ..Tray::default()
        };
    });
}
pub(in super::super) fn reset(ui: &MainWindow, req: i32) {
    let (old, parked) = TRAY.with_borrow(|s| (s.request, s.previews_parked));
    shutdown();
    if !parked {
        want(old, None);
    }
    TRAY.with_borrow_mut(|s| s.request = req);
    clear(&ui.global::<crate::StickerPanel>());
    if ui.global::<crate::StickerPanel>().get_tab() >= 0 {
        stop_previews();
    }
}
pub(in super::super) fn disable(ui: &MainWindow) {
    let panel = ui.global::<crate::StickerPanel>();
    let req = panel.get_request_id();
    if TRAY.with_borrow_mut(|s| {
        if s.request != req || s.previews_parked {
            return false;
        }
        s.previews_parked = true;
        s.next_at = None;
        if s.active.take().is_some() {
            want(req, None);
            clear(&panel);
        }
        true
    }) {
        CLOCK.with(|c| c.stop());
    }
}

fn enabled(ui: &MainWindow, panel: &crate::StickerPanel) -> bool {
    let (g, r, p) = (
        ui.global::<Telegram>(),
        ui.global::<Recorder>(),
        ui.global::<Pick>(),
    );
    let prefs = ui.global::<crate::Preferences>();
    prefs.get_animate_picker_previews()
        && g.get_ready()
        && g.get_tab() == 0
        && g.get_selected() > 0
        && !g.get_peer_open()
        && !r.get_showing()
        && !r.get_busy()
        && r.get_playing().is_empty()
        && r.get_loading().is_empty()
        && p.get_count() == 0
        && p.get_menu() < 0
        && p.get_edit_key().is_empty()
        && match panel.get_tab() {
            0 => !prefs.get_reduce_navigation(),
            2 => prefs.get_gifs(),
            _ => false,
        }
}
pub(in super::super) fn visible(ui: &MainWindow, req: i32, lo: i32, hi: i32) {
    let panel = ui.global::<crate::StickerPanel>();
    if panel.get_request_id() != req || !matches!(panel.get_tab(), 0 | 2) {
        return;
    }
    let count = panel.get_items().row_count();
    let lo = (lo.max(0) as usize).min(count);
    let hi = (hi.max(0) as usize).clamp(lo, count);
    let known = TRAY.with_borrow_mut(|s| {
        if s.request != req {
            return false;
        }
        let changed = s.visible != (lo..hi);
        s.visible = lo..hi;
        if changed {
            s.failed.retain(|i| s.visible.contains(i));
        }
        if s.active
            .as_ref()
            .is_some_and(|a| !s.visible.contains(&a.index))
        {
            s.active = None;
            want(req, None);
            clear(&panel);
        }
        if changed && s.active.is_none() {
            s.next_at = Some(Instant::now() + SCROLL_SETTLE);
        }
        true
    });
    if known && hi > lo {
        start_clock(ui);
    }
}
/// The viewport usually gets reported before TDLib fills the sparse model.
/// Its geometry need not change when an animated row arrives.
pub(in super::super) fn rows_changed(ui: &MainWindow, req: i32, min: usize, max: usize) {
    let wake =
        TRAY.with_borrow(|s| s.request == req && s.visible.start < max && s.visible.end > min);
    if wake {
        start_clock(ui);
    }
}
fn start_clock(ui: &MainWindow) {
    if !ui.global::<crate::Preferences>().get_animate_picker_previews() {
        disable(ui);
        return;
    }
    if TRAY.with_borrow(|s| s.previews_parked) {
        return;
    }
    stop_previews();
    CLOCK.with(|c| {
        if !c.running() {
            let weak = ui.as_weak();
            c.start(
                slint::TimerMode::Repeated,
                ACTIVE_INTERVAL,
                move || {
                    if let Some(ui) = weak.upgrade() {
                        tick(&ui);
                    } else {
                        shutdown();
                    }
                },
            );
        }
    });
}
fn next_index(
    span: Range<usize>,
    last: Option<usize>,
    mut supported: impl FnMut(usize) -> bool,
) -> Option<usize> {
    let split = last.map_or(span.start, |i| {
        i.saturating_add(1).clamp(span.start, span.end)
    });
    (split..span.end)
        .chain(span.start..split)
        .find(|&idx| supported(idx))
}
fn tick(ui: &MainWindow) {
    if !ui.global::<crate::Preferences>().get_animate_picker_previews() {
        disable(ui);
        return;
    }
    let panel = ui.global::<crate::StickerPanel>();
    let req = panel.get_request_id();
    let covered = !enabled(ui, &panel) || ui.window().is_minimized() || !ui.window().is_visible();
    let now = Instant::now();
    let busy = TRAY.with_borrow_mut(|s| {
        if s.request != req {
            return false;
        }
        if covered {
            if s.active.take().is_some() {
                want(req, None);
                clear(&panel);
            }
            return !s.visible.is_empty();
        }
        let model = panel.get_items();
        let another = next_index(s.visible.clone(), s.last, |idx| {
            !s.failed.contains(&idx) && model.row_data(idx).is_some_and(|r| r.animated)
        });
        if let Some(active) = &mut s.active {
            if let Some(frame) = active
                .stream
                .as_ref()
                .and_then(|stream| stream.frame(false))
            {
                active.first_frame.get_or_insert(now);
                panel.set_active_frame(frame);
                ui.window().request_redraw();
            }
            let timeout = if active.stream.is_some() {
                NO_FRAME
            } else {
                LOAD_TIME
            };
            let failed = active.stream.as_ref().is_some_and(|p| p.finished())
                || (active.first_frame.is_none() && now.duration_since(active.since) >= timeout);
            let switch = another != Some(active.index)
                && active
                    .first_frame
                    .is_some_and(|start| now.duration_since(start) >= PLAY_TIME);
            if failed || switch {
                if failed {
                    s.failed.insert(active.index);
                }
                s.active = None;
                s.next_at = Some(now + SCROLL_SETTLE);
                want(req, None);
                clear(&panel);
            }
            return true;
        }
        let Some(index) = another else {
            return false;
        };
        if s.next_at.is_some_and(|t| t > now) {
            return true;
        }
        want(req, Some(index));
        s.last = Some(index);
        s.active = Some(Active {
            index,
            since: now,
            first_frame: None,
            stream: None,
        });
        true
    });
    CLOCK.with(|c| {
        if !busy {
            c.stop();
        } else {
            // Keep a slow resume check when no visibility callback re-reports
            // the unchanged picker band. Reset the deadline only on transitions.
            let interval = if covered { COVERED_INTERVAL } else { ACTIVE_INTERVAL };
            if c.interval() != interval {
                c.set_interval(interval);
            }
        }
    });
}
pub(in super::super) fn receive(
    ui: &MainWindow,
    req: i32,
    index: usize,
    file: playback::MediaFile,
) {
    let panel = ui.global::<crate::StickerPanel>();
    if req != panel.get_request_id()
        || !enabled(ui, &panel)
        || ui.window().is_minimized()
        || !ui.window().is_visible()
    {
        return;
    }
    TRAY.with_borrow_mut(|s| {
        if s.request != req || s.previews_parked || !s.visible.contains(&index) {
            return;
        }
        let Some(a) = s
            .active
            .as_mut()
            .filter(|a| a.index == index && a.stream.is_none())
        else {
            return;
        };
        if file.path.is_empty() || (panel.get_tab() == 0 && !file.bounded_sticker) {
            s.failed.insert(index);
            s.active = None;
            want(req, None);
        } else {
            // Chat autoplay is stopped while the tray is open. Slot zero is
            // reused instead of allocating a fourth native player.
            a.stream = Some(inline::Preview::new(0, 4, file));
            a.since = Instant::now();
            panel.set_active_tile(index as i32);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_visible_supported_tiles_rotate() {
        let supported = |i| [1, 4, 6, 8, 21].contains(&i);
        assert_eq!(next_index(3..8, None, supported), Some(4));
        assert_eq!(next_index(3..8, Some(4), supported), Some(6));
        assert_eq!(next_index(3..8, Some(6), supported), Some(4));
        assert_eq!(next_index(8..9, Some(6), supported), Some(8));
        assert_eq!(next_index(9..12, None, supported), None);
    }
}
