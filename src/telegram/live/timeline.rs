//! UI-thread geometry, row subscriptions and anchor restoration.
use super::*;
use crate::{ReadArea, Recorder, Timeline};
use planner::{Coverage, Viewport};
use std::ops::Range;

#[derive(Default)]
struct State {
    index: heights::Heights,
    pending: HashMap<i64, (usize, f32)>,
    rect: ReadArea,
    mounted: Range<usize>,
    view: Option<Viewport>,
    published: Option<Viewport>,
    since: Option<Instant>,
    target: Option<i64>,
    init: bool,
    open: u64,
}
thread_local! {static STATE:RefCell<State>=RefCell::new(State::default());}
struct Render {
    range: Range<usize>,
    above: f32,
    below: f32,
    aim: Option<f32>,
    report: Viewport,
    publish: bool,
    autoplay: Option<bool>,
}
fn estimate(m: &MessageItem, a: &ReadArea) -> f32 {
    let base = if a.compact { 48. } else { 44. };
    let width = a.w.max(120.);
    let reply = if m.reply_name.is_empty() { 0. } else { 49. };
    let name = if a.group && !m.outgoing && m.show_sender {
        19.
    } else {
        0.
    };
    let glyph = m.sticker && m.emoji > 0 && m.reply_name.is_empty();
    let content = if m.kind >= 5 {
        76.
    } else if !glyph && (m.media_ratio > 0 || m.kind > 0 || m.sticker) {
        let aspect = if m.kind == 3 || m.media_ratio <= 0 {
            1.
        } else {
            m.media_ratio as f32 / 10000.
        };
        let limit: f32 = if m.kind == 3 {
            244.
        } else if m.sticker && m.emoji > 0 {
            96.
        } else if m.sticker {
            if a.compact {
                192.
            } else {
                220.
            }
        } else if cfg!(target_os = "android") {
            390.
        } else {
            690.
        };
        let w = (width * 0.88)
            .min(width - if a.compact { 24. } else { 70. })
            .min(limit);
        (w / aspect.max(0.01)).clamp(32., limit) + 8. + if m.caption.is_empty() { 0. } else { 36. }
    } else if m.emoji > 0 {
        if m.emoji == 3 || glyph {
            (width * 0.83 - 6.).clamp(24.,a.emoji_side.max(76.)) + 22.
        } else {
            55.
        }
    } else if m.text.len() < 34 {
        base
    } else {
        let col = ((width * 0.83).min(540.) - 38.) / (9. + a.font as f32 * 0.45).max(5.);
        let count = m
            .text
            .lines()
            .map(|line| (line.chars().count() as f32 / col.max(3.)).ceil().max(1.))
            .sum::<f32>();
        base + (count - 1.).max(0.) * (21. + a.font as f32)
    };
    // Match Bubble's in-card reaction footer so unmounted rows do not jump.
    let reactions = if m.reactions.row_count() > 0 { 36. } else { 0. };
    (content + reply + name + reactions).max(18.)
}
impl State {
    fn layout(&mut self, mut a: ReadArea, mut top: f32, adjust: bool) -> Render {
        let h = a.h.max(1.);
        let extent = self.index.extent();
        let lower = extent - h;
        let old = self.rect.top;
        let mut aim = adjust;
        if let Some(key) = self.target {
            if let Some(i) = CACHE.with_borrow(|c| c.message_rows.get(&key).copied()) {
                top = (self.index.offset(i) + self.index.offset(i + 1) - h) * 0.5;
                a.tail = false;
                aim = true;
                if self
                    .index
                    .matches(i, key, self.index.offset(i + 1) - self.index.offset(i))
                {
                    self.target = None;
                }
            } else {
                self.target = None;
            }
        }
        let pinned = a.tail;
        top = if pinned {
            lower
        } else {
            top.clamp(0., lower.max(0.))
        };
        let movement = if aim {
            0
        } else if top < old - 0.1 {
            -1
        } else if top > old + 0.1 {
            1
        } else {
            0
        };
        let visible = self.index.range(top, top + h);
        let near = self.index.range(top - h, top + 2. * h);
        let cover = Coverage {
            top,
            bottom: top + h,
            extent,
            mean: self.index.mean(near.clone()),
            movement,
        };
        let cut = cover.cut();
        let keep = self.index.range(cut.start, cut.end);
        let slots = if cfg!(feature = "classic-history") {
            0..self.index.len()
        } else {
            near.clone()
        };
        let px = (a.w * 0.88 * a.scale).min(690. * a.scale);
        let side = if px <= 320. {
            320
        } else if px <= 520. {
            520
        } else if px <= 640. {
            640
        } else {
            720
        };
        let report = Viewport {
            open: self.open,
            handle: a.chat,
            revision: a.revision as u32,
            cover,
            visible,
            near,
            keep,
            side,
            pinned,
            locked: a.locked,
            #[cfg(feature = "animated-tgs")]
            emoji_scope: if cfg!(target_os = "android") { a.emoji_ready } else { a.autoplay },
        };
        if !a.shown
            || !pinned
            || self.view.as_ref().is_none_or(|v| {
                v.visible != report.visible
                    || v.revision != report.revision
                    || v.open != report.open
            })
        {
            self.since = None;
        }
        if a.shown && pinned {
            self.since.get_or_insert_with(Instant::now);
        }
        // The visible set changes much less often than the scroll offset.
        let changed = self.rect.autoplay != a.autoplay
            || self.rect.emoji_ready != a.emoji_ready
            || self.view.as_ref().is_none_or(|v| {
                v.visible != report.visible
                    || v.near != report.near
                    || v.revision != report.revision
                    || v.open != report.open
            });
        let autoplay = changed.then_some(a.autoplay);
        let publish = self
            .published
            .as_ref()
            .is_none_or(|old| report.needs_worker_after(old));
        if publish {
            self.published = Some(report.clone());
        }
        self.view = Some(report.clone());
        self.mounted = slots.clone();
        a.top = top;
        self.rect = a;
        self.init = true;
        let aim = (aim && !pinned).then_some(top);
        Render {
            above: self.index.offset(slots.start),
            below: (extent - self.index.offset(slots.end)).max(0.),
            range: slots,
            report,
            publish,
            autoplay,
            aim,
        }
    }
}
fn render(ui: &MainWindow, r: Render, origin: f32) {
    let t = ui.global::<Timeline>();
    t.set_above(r.above);
    t.set_below(r.below);
    let indices = t.get_indices();
    let a = r.range.start as i32;
    let b = r.range.end as i32;
    if let Some(model) = indices.as_any().downcast_ref::<VecModel<i32>>() {
        let mut first = model.row_data(0).unwrap_or(a);
        let mut end = first + model.row_count() as i32;
        if first >= b || end <= a {
            if first != a || end != b {
                model.set_vec((a..b).collect::<Vec<_>>())
            }
        } else {
            while first < a {
                model.remove(0);
                first += 1;
            }
            while end > b {
                model.remove(model.row_count() - 1);
                end -= 1;
            }
            while first > a {
                first -= 1;
                model.insert(0, first);
            }
            if end < b {
                model.extend(end..b);
            }
        }
    } else {
        t.set_indices(ModelRc::new(VecModel::from((a..b).collect::<Vec<_>>())));
    }
    t.set_active(true);
    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    player::observe_emoji(ui,&r.report,r.report.emoji_scope);
    if let Some(enabled) = r.autoplay {
        player::watch(ui, &r.report, enabled);
    }
    if let Some(top) = r.aim {
        t.set_origin(origin);
        t.set_aim(top);
        t.set_adjustment(t.get_adjustment().wrapping_add(1));
    }
    if r.publish || (cfg!(feature = "animated-tgs") && r.autoplay.is_some()) {
        PIPE.with_borrow(|p| {
            if let Some(ch) = p.as_ref().and_then(std::rc::Weak::upgrade) {
                #[cfg(feature = "animated-tgs")]
                let report = {
                    let mut report = r.report;
                    report.emoji_scope &= player::allow_builtin_emoji(ui);
                    report
                };
                #[cfg(not(feature = "animated-tgs"))]
                let report = r.report;
                ch.borrow().reports.post(|mail| mail.view = Some(report))
            }
        });
    }
}
pub(super) fn reset(ui: &MainWindow) {
    STATE.set(State::default());
    let t = ui.global::<Timeline>();
    t.set_active(false);
    t.set_indices(Default::default());
    t.set_above(0.);
    t.set_below(0.);
    t.set_tail(true);
    t.set_blocked(false);
    t.set_aim(-1.);
}
pub(super) fn apply(
    ui: &MainWindow,
    order: Option<Vec<i64>>,
    changed: Vec<i64>,
    replaced: Vec<(i64, i64)>,
    anchor: Option<i64>,
    tail: bool,
    blocked: bool,
) {
    let g = ui.global::<Telegram>();
    let model = g.get_messages();
    let t = ui.global::<Timeline>();
    t.set_tail(tail);
    t.set_blocked(blocked);
    let (out, origin) = STATE.with_borrow_mut(|s| {
        let mut a = s.rect.clone();
        if !s.init {
            let size = ui.window().size().to_logical(ui.window().scale_factor());
            a.w = size.width;
            a.h = (size.height - 140.).max(300.);
            a.compact = a.w < 760.;
            a.group = g.get_group_chat();
            a.font = g.get_text_offset();
            a.scale = ui.window().scale_factor();
            a.tail = true;
        }
        a.chat = g.get_selected();
        a.revision = g.get_revision();
        s.open = open_id();
        let old = a.top;
        let mut top = old;
        if let Some(ids) = order {
            top = s.index.reindex(
                &ids,
                &replaced,
                |i| model.row_data(i).map_or(48., |m| estimate(&m, &a)),
                top,
            );
        }
        // Edits outside the mounted region cannot produce a Slint measurement.
        // Leave the currently measured region stable until its next actual layout.
        let mut offscreen = Vec::new();
        if !changed.is_empty() && changed.len() < s.index.len() {
            CACHE.with_borrow(|c| {
                for id in changed {
                    if let Some(&i) = c.message_rows.get(&id).filter(|i| !s.mounted.contains(i)) {
                        if let Some(m) = model.row_data(i) {
                            offscreen.push((i, id, estimate(&m, &a)))
                        }
                    }
                }
            });
        }
        if !offscreen.is_empty() {
            top = s.index.measure(offscreen, top)
        }
        if anchor.is_some() {
            s.target = anchor;
        }
        // Preserve the original coordinate system until Slint consumes the
        // correction, even when two patches arrive before the next frame.
        let origin = if t.get_aim() >= 0. {
            t.get_origin()
        } else {
            old
        };
        (s.layout(a, top, (old - top).abs() > 0.05), origin)
    });
    render(ui, out, origin);
    if let Some(id) = anchor {
        if CACHE.with_borrow(|c| c.message_rows.contains_key(&id)) {
            locate(ui, id.to_string().into());
        } else {
            g.invoke_show_notice("Сообщение недоступно".into())
        }
    }
}
fn viewport(ui: &MainWindow, mut a: ReadArea) {
    let t = ui.global::<Timeline>();
    if !t.get_active() || a.h <= 0. || a.w <= 0. || a.chat <= 0 || a.revision <= 0 {
        return;
    }
    let g = ui.global::<Telegram>();
    if a.chat != g.get_selected() || a.revision != g.get_revision() {
        return;
    }
    let origin = a.top;
    let out = STATE.with_borrow_mut(|s| {
        let mut top = origin;
        if t.get_aim() >= 0. {
            top += t.get_aim() - t.get_origin();
        }
        let prev = &s.rect;
        if (prev.w - a.w).abs() > 0.5
            || prev.font != a.font || prev.emoji_side != a.emoji_side || prev.album_grid != a.album_grid
            || prev.scale != a.scale
            || prev.group != a.group
            || prev.compact != a.compact
            || prev.selecting != a.selecting
        {
            let model = g.get_messages();
            top = s.index.resize(
                |i| model.row_data(i).map_or(48., |m| estimate(&m, &a)),
                top,
                s.mounted.clone(),
            );
        }
        if !s.pending.is_empty() {
            // Keep the growing circle centred in place. Its animated layout
            // pushes neighbouring rows both ways instead of covering them.
            let r = ui.global::<Recorder>();
            let key = if r.get_playing().is_empty() {
                r.get_loading()
            } else {
                r.get_playing()
            };
            let focus = key.parse::<i64>().ok().and_then(|id| {
                let &(i, height) = s.pending.get(&id)?;
                let start = s.index.offset(i);
                let end = s.index.offset(i + 1);
                (s.index.id(i) == Some(id)
                    && start < top + a.h
                    && end > top
                    && height > end - start
                    && g.get_messages().row_data(i)?.kind == 3)
                    .then_some((i, (start + end) / 2. - top))
            });
            top = s
                .index
                .measure(s.pending.drain().map(|(key, (i, h))| (i, key, h)), top);
            if let Some((i, centre)) = focus {
                let start = s.index.offset(i);
                let end = s.index.offset(i + 1);
                let wanted = (start + end) / 2. - centre;
                top = if end - start <= a.h {
                    wanted.clamp((end - a.h).min(start), start)
                } else {
                    (start + end - a.h) / 2.
                };
                if top < s.index.extent() - a.h - 0.1 {
                    a.tail = false;
                }
            }
        }
        if !a.locate.is_empty() && a.locate != prev.locate {
            s.target = a.locate.parse().ok();
        }
        let adjust = !a.tail && (top - a.top).abs() > 0.05;
        s.layout(a, top, adjust)
    });
    render(ui, out, origin);
}
pub(super) fn seen(ui: &MainWindow) -> Option<Vec<i64>> {
    let t = ui.global::<Timeline>();
    let g = ui.global::<Telegram>();
    if !t.get_active()
        || !t.get_tail()
        || ui.global::<Recorder>().get_showing()
        || g.get_peer_open()
        || ui.global::<Pick>().get_count() != 0
    {
        return None;
    }
    STATE.with_borrow(|s| {
        let v = s.view.as_ref()?;
        if !s.rect.shown
            || !v.pinned
            || v.open != open_id()
            || v.handle != g.get_selected()
            || v.revision != g.get_revision() as u32
            || s.since?.elapsed() < Duration::from_millis(545)
        {
            return None;
        }
        let model = g.get_messages();
        let mut ids = Vec::new();
        for i in v.visible.clone() {
            if !s.mounted.contains(&i) {
                return None;
            }
            let row = model.row_data(i)?;
            let id = row.key.parse().ok()?;
            if s.index.id(i) != Some(id) {
                return None;
            }
            if !row.outgoing {
                ids.push(id);
            }
        }
        Some(ids)
    })
}
pub(super) fn locate(ui: &MainWindow, key: slint::SharedString) {
    let r = ui.global::<Recorder>();
    r.set_locate(key.clone());
    let weak = ui.as_weak();
    let open = open_id();
    slint::Timer::single_shot(Duration::from_millis(850), move || {
        if let Some(ui) = weak.upgrade().filter(|_| open_id() == open) {
            let r = ui.global::<Recorder>();
            if r.get_locate() == key {
                r.set_locate(Default::default())
            }
        }
    });
}
pub(super) fn bind(ui: &MainWindow, channel: Rc<RefCell<Channel>>) {
    let t = ui.global::<Timeline>();
    let weak = ui.as_weak();
    t.on_viewport(move |area| {
        if let Some(ui) = weak.upgrade() {
            viewport(&ui, area)
        }
    });
    let weak = ui.as_weak();
    t.on_measure(move |index, key, h, w| {
        let Some(ui) = weak.upgrade() else { return };
        let Ok(id) = key.parse::<i64>() else { return };
        if index < 0 || h <= 0. || w <= 0. {
            return;
        }
        let changed = STATE.with_borrow_mut(|s| {
            let i = index as usize;
            if s.index.id(i) != Some(id) || s.index.matches(i, id, h) {
                return false;
            }
            let first = s.pending.is_empty();
            s.pending.insert(id, (i, h));
            first
        });
        if changed {
            let t = ui.global::<Timeline>();
            t.set_measurements(t.get_measurements().wrapping_add(1));
        }
    });
    let weak = ui.as_weak();
    t.on_jump(move |key| {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<Telegram>();
        let h = g.get_selected();
        let id = if key.is_empty() {
            0
        } else if let Ok(id) = key.parse::<i64>() {
            id
        } else {
            return;
        };
        if h <= 0 || id < 0 {
            return;
        }
        if id != 0 && CACHE.with_borrow(|c| c.message_rows.contains_key(&id)) {
            locate(&ui, key);
            return;
        }
        let open = open_id().wrapping_add(1);
        if !channel.borrow().send(Command::Jump(h, open_id(), open, id)) {
            g.invoke_show_notice("Клиент занят. Повторите попытку.".into());
            return;
        }
        player::leave_chat(&ui);
        reset(&ui);
        CACHE.with_borrow_mut(|c| {
            c.open = open;
            c.thumbs.clear();
        });
        g.set_revision(0);
        g.set_messages(Default::default());
        g.invoke_show_chat_load_notice(crate::ChatLoadNoticeKind::TimelineLoading);
    });
}

#[cfg(feature = "history-lab")]
pub(super) fn lab_anchor() -> i64 {
    STATE.with_borrow(|s| {
        let v = s.view.as_ref().unwrap();
        s.index.id(v.visible.start + 1).unwrap()
    })
}

#[cfg(feature = "history-lab")]
pub(super) fn lab_y(id: i64) -> f32 {
    STATE.with_borrow(|s| {
        let i = s
            .mounted
            .clone()
            .find(|&i| s.index.id(i) == Some(id))
            .expect("lost anchor");
        s.index.offset(i) - s.rect.top
    })
}
