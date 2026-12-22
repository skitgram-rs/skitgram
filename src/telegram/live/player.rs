use super::*;
use crate::{Pick, Recorder};
#[cfg(all(target_os = "android", feature = "animated-tgs"))]
#[path = "emoji_player.rs"]
mod emoji_once;
#[cfg(all(target_os = "android", feature = "animated-tgs"))]
pub(crate) use emoji_once::lifecycle as emoji_lifecycle;
#[cfg(all(target_os = "android", feature = "animated-tgs"))]
pub(super) fn observe_emoji(ui:&MainWindow,view:&planner::Viewport,on:bool){
    emoji_once::observe(ui,view,on);
}
#[cfg(all(target_os = "android", feature = "animated-tgs"))]
pub(super) fn emoji_rows_updated(ui:&MainWindow) {
    emoji_once::rows_updated(ui);
}
#[cfg(all(target_os = "android", feature = "animated-tgs"))]
pub(super) fn held_emoji(ui:&MainWindow,m:&crate::domain::MessageView)->Option<ModelRc<Image>> {
    emoji_once::held(ui,m)
}
#[path = "inline.rs"]
mod inline;
#[path="queue.rs"]
pub(super) mod queue;
#[path = "picker_motion.rs"]
pub(super) mod picker_motion;
#[path = "viewer.rs"]
mod viewer;
#[cfg(windows)]
#[path = "capture_win.rs"]
mod win;

// The user player and speculative downloads share one TDLib transfer.
// Only the foreground player owns Recorder and the read/listened callbacks.
const MAX_VISIBLE: usize = 3;
const TGS_TURN: Duration = Duration::from_millis(2200);
struct Clip {
    ticket: playback::Ticket,
    visible: bool,
    frames: ModelRc<Image>,
    file: Option<playback::MediaFile>,
    stream: Option<inline::Preview>,
    sticker: bool,
    first_frame: Option<Instant>,
}
impl Clip {
    fn tgs_eligible(&self) -> bool {
        self.visible
            && self
                .file
                .as_ref()
                .is_some_and(|f| f.bounded_sticker && f.is_tgs())
    }
    fn stop(&mut self) {
        self.first_frame = None;
        if self.stream.take().is_some() && self.frames.row_count() > 0 {
            self.frames.set_row_data(0, Image::default());
        }
    }
}
impl Drop for Clip {
    fn drop(&mut self) {
        self.stop();
    }
}
#[derive(Default)]
struct Autoplay {
    clips: Vec<Clip>,
    waiting: Option<(playback::Ticket, Instant)>,
    serial: i32,
    last_tgs: Option<playback::Ticket>,
    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    once_waiting: Option<playback::Ticket>,
}
thread_local! {
    static AUTO: RefCell<Autoplay> = RefCell::new(Autoplay::default());
    static PREVIEW_CLOCK: slint::Timer = slint::Timer::default();
}
fn cancel_preview(wait: Option<(playback::Ticket, Instant)>) {
    if let Some((ticket, _)) = wait {
        PIPE.with_borrow(|p| {
            if let Some(ch) = p.as_ref().and_then(std::rc::Weak::upgrade) {
                ch.borrow().reports.post(|mail| mail.cancel = Some(ticket));
            }
        });
    }
}
fn stop_previews() {
    PREVIEW_CLOCK.with(|c| c.stop());
    let wait = AUTO.with_borrow_mut(|a| {
        a.clips.clear();
        a.last_tgs = None;
        a.waiting.take()
    });
    cancel_preview(wait);
}

fn preview_surface(ui: &MainWindow) -> bool {
    let g = ui.global::<Telegram>();
    let r = ui.global::<Recorder>();
    g.get_ready()
        && g.get_selected() > 0
        && g.get_tab() == 0
        && !g.get_peer_open()
        && ui.global::<crate::StickerPanel>().get_tab() < 0
        && !r.get_showing()
        && !r.get_busy()
        && r.get_loading().is_empty()
}
fn can_preview(ui: &MainWindow) -> bool {
    preview_surface(ui) && ui.global::<Recorder>().get_playing().is_empty()
}
pub(super) fn allow_builtin_emoji(ui: &MainWindow) -> bool {
    let r = ui.global::<Recorder>();
    preview_surface(ui)
        && !r.get_queue_open()
        && (r.get_playing().is_empty() || (cfg!(target_os = "android") && matches!(r.get_audio_kind(), 5 | 6)))
        && ui.window().is_visible()
        && !ui.window().is_minimized()
        && i_slint_core::window::WindowInner::from_pub(ui.window()).active()
        && !ui.global::<crate::Preferences>().get_reduce_navigation()
}

fn animated_emoji(row: &MessageItem) -> bool {
    row.sticker && row.emoji > 0 && row.kind == 4
}

#[derive(Clone, Copy)]
struct PreviewPolicy {
    gifs: bool,
    circles: bool,
    prefetch: bool,
    animated_emoji: bool,
    stickers: bool,
}
impl Default for PreviewPolicy {
    fn default() -> Self {
        Self {
            gifs: true,
            circles: true,
            prefetch: true,
            animated_emoji: true,
            stickers: true,
        }
    }
}
impl PreviewPolicy {
    fn allows(self, kind: i32, visible: bool) -> bool {
        match kind {
            3 => self.circles && (visible || self.prefetch),
            4 => self.gifs && visible,
            _ => false,
        }
    }
}
fn preview_plan(
    model: &ModelRc<MessageItem>,
    view: &planner::Viewport,
    policy: PreviewPolicy,
) -> Vec<(playback::Ticket, bool, ModelRc<Image>, bool)> {
    let mut emoji_slot_used = false;
    let mut candidate = |i, visible: bool| {
        let row = model.row_data(i)?;
        let message = row.key.parse::<i64>().ok().filter(|n| *n > 0)?;
        #[cfg(all(target_os = "android", feature = "animated-tgs"))]
        if row.regular_tgs && row.reply_name.is_empty() {return None;}
        if animated_emoji(&row) {
            if !visible || !policy.animated_emoji || emoji_slot_used {
                return None;
            }
            emoji_slot_used = true;
        } else if row.sticker {
            if !policy.stickers || !visible || row.kind != 4 {
                return None;
            }
        } else if !policy.allows(row.kind, visible) {
            return None;
        }
        let ticket = playback::Ticket {
            shelf: None,
            chat: view.handle,
            generation: view.open,
            message,
            seq: 0,
            kind: row.kind,
            version: row.media_version,
        };
        Some((ticket, visible, row.frames, row.sticker))
    };
    // Preload only the closest round note on each side. Decoding starts
    // when the measured row actually enters the unobstructed viewport.
    let mut next = view
        .visible
        .clone()
        .filter_map(|i| candidate(i, true))
        .take(MAX_VISIBLE)
        .collect::<Vec<_>>();
    next.extend(
        (view.near.start..view.visible.start)
            .rev()
            .find_map(|i| candidate(i, false)),
    );
    next.extend((view.visible.end..view.near.end).find_map(|i| candidate(i, false)));
    next
}
pub(super) fn watch(ui: &MainWindow, view: &planner::Viewport, enabled: bool) {
    if !enabled || !can_preview(ui) {
        stop_previews();
        return;
    }
    let model = ui.global::<Telegram>().get_messages();
    let p = ui.global::<crate::Preferences>();
    let policy = PreviewPolicy {
        gifs: p.get_gifs(),
        circles: p.get_circles(),
        prefetch: p.get_prefetch(),
        animated_emoji: allow_builtin_emoji(ui),
        stickers: !p.get_reduce_navigation(),
    };
    let next = preview_plan(&model, view, policy);
    if next.is_empty() {
        stop_previews();
        return;
    }
    AUTO.with_borrow_mut(|a| {
        let mut old = std::mem::take(&mut a.clips);
        for (ticket, visible, frames, sticker) in next {
            let mut c = if let Some(i) = old.iter().position(|c| c.ticket == ticket) {
                old.swap_remove(i)
            } else {
                Clip {
                    ticket,
                    visible,
                    frames: Default::default(),
                    file: None,
                    stream: None,
                    sticker,
                    first_frame: None,
                }
            };
            if !visible {
                c.stop();
            }
            c.frames = frames;
            c.visible = visible;
            a.clips.push(c);
        }
        // Keep a valid in-flight prefetch serialised during scrolling. A
        // deleted or edited asset can no longer yield a valid TDLib reply.
        if a.waiting.is_some_and(|(mut t, _)| {
            t.seq = 0;
            !a.clips.iter().any(|c| c.ticket == t)
        }) {
            cancel_preview(a.waiting.take());
        }
    });
    PREVIEW_CLOCK.with(|clock| {
        if !clock.running() {
            let weak = ui.as_weak();
            clock.start(
                slint::TimerMode::Repeated,
                Duration::from_millis(67),
                move || {
                    if let Some(ui) = weak.upgrade().filter(can_preview) {
                        preview_tick(&ui);
                    } else {
                        stop_previews();
                    }
                },
            );
        }
    });
}

fn next_tgs(clips: &[Clip], last: Option<playback::Ticket>) -> Option<usize> {
    let split = last
        .and_then(|t| clips.iter().position(|c| c.ticket == t))
        .map_or(0, |i| i + 1);
    (split..clips.len())
        .chain(0..split)
        .find(|&i| clips[i].tgs_eligible())
}
fn preview_tick(ui: &MainWindow) {
    let busy = AUTO.with_borrow_mut(|a| {
        if ui.window().is_minimized() || !ui.window().is_visible() {
            for c in &mut a.clips {
                c.stop();
            }
            cancel_preview(a.waiting.take());
            return true;
        }
        let reduce = ui.global::<crate::Preferences>().get_reduce_navigation();
        if reduce || !allow_builtin_emoji(ui) {
            let g = ui.global::<Telegram>();
            let blocked = |t: playback::Ticket| {
                indexed(&g, t.message)
                    .is_some_and(|(_, row)| animated_emoji(&row) || (reduce && row.sticker))
            };
            if a.waiting.is_some_and(|(t, _)| blocked(t)) {
                cancel_preview(a.waiting.take());
            }
            a.clips.retain(|c| !blocked(c.ticket));
        }
        if a.waiting
            .is_some_and(|(_, since)| since.elapsed() >= Duration::from_secs(20))
        {
            a.complete(Default::default());
        }
        #[cfg(all(target_os = "android", feature = "animated-tgs"))]
        let transfer_available = a.once_waiting.is_none();
        #[cfg(not(all(target_os = "android", feature = "animated-tgs")))]
        let transfer_available = true;
        if transfer_available && a.waiting.is_none() {
            if let Some(c) = a.clips.iter().find(|c| c.file.is_none()) {
                a.serial = a.serial.wrapping_sub(1).min(-1);
                let ticket = playback::Ticket {
                    seq: a.serial,
                    ..c.ticket
                };
                if PIPE.with_borrow(|p| {
                    p.as_ref()
                        .and_then(std::rc::Weak::upgrade)
                        .is_some_and(|ch| ch.borrow().send(Command::Fetch(ticket)))
                }) {
                    a.waiting = Some((ticket, Instant::now()));
                } else {
                    return false;
                }
            }
        }
        // One vector lane even with several visible stickers. A later
        // visible sticker gets a turn instead of waiting until you scroll.
        let now = Instant::now();
        let mut chosen = a
            .clips
            .iter()
            .position(|c| c.tgs_eligible() && c.stream.is_some());
        if let Some(i) = chosen {
            if a.clips[i]
                .first_frame
                .is_some_and(|t| now.saturating_duration_since(t) >= TGS_TURN)
            {
                if let Some(j) = next_tgs(&a.clips, Some(a.clips[i].ticket)).filter(|&j| j != i) {
                    a.clips[i].stop();
                    chosen = Some(j);
                }
            }
        } else {
            chosen = next_tgs(&a.clips, a.last_tgs);
        }
        if let Some(i) = chosen {
            a.last_tgs = Some(a.clips[i].ticket);
        }
        let mut occupied = [false; MAX_VISIBLE];
        for stream in a.clips.iter().filter_map(|c| c.stream.as_ref()) {
            occupied[stream.slot as usize] = true;
        }
        let mut busy = a.waiting.is_some();
        let mut repaint = false;
        for (i, c) in a.clips.iter_mut().enumerate().filter(|(_, c)| c.visible) {
            let Some(file) = c.file.as_ref().filter(|f| !f.path.is_empty()) else {
                continue;
            };
            if c.sticker && !file.bounded_sticker {
                c.stop();
                c.file = Some(Default::default());
                continue;
            }
            if file.is_tgs() && chosen != Some(i) {
                continue;
            }
            if c.stream.is_none() {
                let Some(slot) = occupied.iter().position(|used| !used) else {
                    continue;
                };
                occupied[slot] = true;
                c.stream = Some(inline::Preview::new(
                    slot as i32,
                    c.ticket.kind,
                    file.clone(),
                ));
            }
            let Some(stream) = &c.stream else { continue };
            if let Some(frame) = stream.frame(c.ticket.kind == 3) {
                c.first_frame.get_or_insert(now);
                if c.frames.row_count() > 0 {
                    c.frames.set_row_data(0, frame);
                    repaint = true;
                }
            }
            if stream.finished() {
                c.stop();
                c.file = Some(Default::default());
                repaint = true;
            } else {
                busy = true;
            }
        }
        if repaint {
            ui.window().request_redraw();
        }
        busy || a
            .clips
            .iter()
            .any(|c| c.tgs_eligible() && c.stream.is_none())
    });
    if !busy {
        PREVIEW_CLOCK.with(|c| c.stop());
    }
}
impl Autoplay {
    fn received(&mut self, ticket: playback::Ticket, file: playback::MediaFile) {
        if self.waiting.is_some_and(|(current, _)| current == ticket) {
            self.complete(file);
        }
    }
    fn complete(&mut self, file: playback::MediaFile) {
        let Some((mut t, _)) = self.waiting.take() else {
            return;
        };
        t.seq = 0;
        if let Some(c) = self.clips.iter_mut().find(|c| c.ticket == t) {
            c.file = Some(file);
        }
    }
}

pub(super) fn shutdown() {
    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    emoji_once::reset();
    picker_motion::shutdown();
    stop_previews();
    WAITING.set(None);
    SHELF_ROW.set(None);
    WAVES.with_borrow_mut(|waves| waves.clear());
    viewer::shutdown();
    inline::shutdown();
}
thread_local! {static WAITING:RefCell<Option<playback::Ticket>>=const{RefCell::new(None)};}
fn cancel_waiting() {
    if let Some(t) = WAITING.take() {
        PIPE.with_borrow(|p| {
            if let Some(ch) = p.as_ref().and_then(std::rc::Weak::upgrade) {
                ch.borrow().reports.post(|mail| mail.cancel = Some(t));
            }
        });
    }
}
pub(super) fn leave_chat(ui:&MainWindow) {
    if !inline::portable() {reset(ui);return;}
    #[cfg(all(target_os="android", feature="animated-tgs"))]
    emoji_once::reset();
    picker_motion::reset(ui,-1);
    stop_previews();
    WAVES.with_borrow_mut(|waves|waves.clear());
    SHELF_ROW.set(None);
}
pub(super) fn reset(ui: &MainWindow) {
    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    emoji_once::reset();
    picker_motion::reset(ui, -1);
    SHELF_ROW.set(None);
    stop_previews();
    WAVES.with_borrow_mut(|waves| waves.clear());
    viewer::close(&ui.global::<Recorder>());
}
fn indexed(g: &Telegram, id: i64) -> Option<(usize, MessageItem)> {
    let i = CACHE.with_borrow(|c| c.message_rows.get(&id).copied())?;
    let item = g.get_messages().row_data(i)?;
    (item.key.parse() == Ok(id)).then_some((i, item))
}
thread_local! { static SHELF_ROW: RefCell<Option<(playback::Ticket, MessageItem)>> = const { RefCell::new(None) }; }

pub(super) fn profile_visible(ui: &MainWindow) -> bool {
    let g = ui.global::<Telegram>();
    g.get_ready()
        && !g.get_editing()
        && ((g.get_tab() == 0 && g.get_peer_open())
            || matches!(g.get_tab(), 2 | 3) && g.get_section() < 0)
}
fn valid_scope(ui: &MainWindow, t: playback::Ticket) -> bool {
    let g = ui.global::<Telegram>();
    let r = ui.global::<Recorder>();
    if t.seq != r.get_serial() || !g.get_ready() {
        return false;
    }
    if let Some(shelf) = t.shelf {
        let v = ui.global::<crate::Vault>();
        profile_visible(ui)
            && shelf.epoch == v.get_epoch()
            && shelf.generation == v.get_shelf_generation()
            && shelf.kind == v.get_shelf()
    } else {
        g.get_selected() == t.chat && open_id() == t.generation && g.get_tab() == 0
    }
}
fn valid(ui: &MainWindow, t: playback::Ticket) -> Option<MessageItem> {
    if !valid_scope(ui, t) {
        return None;
    }
    if t.shelf.is_some() {
        return SHELF_ROW.with_borrow(|slot| {
            slot.as_ref()
                .and_then(|(ticket, row)| (*ticket == t).then(|| row.clone()))
        });
    }
    let g = ui.global::<Telegram>();
    let (_, m) = indexed(&g, t.message)?;
    (m.media_version == t.version && m.kind == t.kind).then_some(m)
}
fn open_shelf(ui: &MainWindow, raw: SharedString) {
    let v = ui.global::<crate::Vault>();
    let r = ui.global::<Recorder>();
    let Ok(message) = raw.parse::<i64>() else {
        return;
    };
    if message <= 0 || !profile_visible(ui) || r.get_busy() {
        return;
    }
    let shelf = v.get_shelf();
    let (chat, mut row) = if matches!(shelf, 0 | 5) {
        let Some(tile) = v
            .get_media()
            .iter()
            .find(|tile| tile.message == raw && matches!(tile.kind, 1 | 2 | 4))
        else {
            return;
        };
        (
            tile.chat,
            MessageItem {
                kind: tile.kind,
                media_ratio: tile.ratio,
                thumb: tile.pic,
                caption: tile.title,
                sent: time_label(tile.date as i64, false).into(),
                exportable: tile.exportable,
                outgoing: tile.outgoing,
                ..Default::default()
            },
        )
    } else {
        let Some(entry) = v
            .get_entries()
            .iter()
            .find(|entry| entry.message == raw && matches!(entry.kind, 3 | 5 | 6))
        else {
            return;
        };
        (
            entry.chat,
            MessageItem {
                kind: entry.kind,
                text: entry.title.clone(),
                sender: if entry.kind == 6 {
                    entry.detail.rsplit_once(" · ").map(|(artist, _)| artist).unwrap_or_default().into()
                } else {
                    entry.title.clone()
                },
                caption: entry.title,
                ..Default::default()
            },
        )
    };
    let Ok(chat) = chat.parse::<i64>() else {
        return;
    };
    if chat == 0 {
        return;
    }
    if v.get_owner() == 0 && row.sender.is_empty() && row.kind != 6 {
        row.sender = "Избранное".into();
    }
    let t = playback::Ticket {
        shelf: Some(playback::ShelfOrigin {
            chat,
            epoch: v.get_epoch(),
            generation: v.get_shelf_generation(),
            kind: shelf,
        }),
        chat: 0,
        generation: open_id(),
        message,
        seq: r.get_serial().wrapping_add(1).max(1),
        version: 0,
        kind: row.kind,
    };
    let key = t.key();
    if inline::tap(&r, &key) {
        return;
    }
    v.set_notice(crate::GalleryNoticeKind::None);
    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    emoji_once::pause();
    stop_previews();
    cancel_waiting();
    r.set_serial(t.seq);
    if r.get_loading() == key {
        r.set_loading(Default::default());
        if r.get_showing() {
            r.set_load_failed(true);
        }
        return;
    }
    row.key = key.into();
    r.set_loading(row.key.clone());
    SHELF_ROW.set(Some((t, row.clone())));
    if matches!(row.kind, 1 | 2 | 4) {
        viewer::preview(ui, t, row);
    }
    WAITING.set(Some(t));
    if !PIPE.with_borrow(|p| {
        p.as_ref()
            .and_then(std::rc::Weak::upgrade)
            .is_some_and(|p| p.borrow().send(Command::Fetch(t)))
    }) {
        open(ui, t, Default::default(), None);
    }
}
pub(super) fn reconcile(ui: &MainWindow) {
    let r = ui.global::<Recorder>();
    if WAITING.with_borrow(|w| w.is_some_and(|t| valid(ui, t).is_none())) {
        cancel_waiting();
        r.set_loading(Default::default());
    }
    inline::reconcile(ui);
    viewer::reconcile(ui);
}
// message_body formats audio as "performer — title". The music shelf
// already has separate fields and the song title itself may include a dash.
fn track_labels<'a>(text: &'a str, shelf_artist: Option<&'a str>) -> (&'a str, &'a str) {
    let line = text.lines().next().unwrap_or_default().trim();
    if let Some(artist) = shelf_artist {
        return (line, artist);
    }
    line.split_once(" — ").map_or((line, ""), |(artist, song)| (song, artist))
}

#[test]
fn player_labels_preserve_title_and_artist() {
    assert_eq!(track_labels("Band — A — B", None), ("A — B", "Band"));
    assert_eq!(track_labels("A — B", Some("Singer")), ("A — B", "Singer"));
    assert_eq!(track_labels("Track.mp3", None), ("Track.mp3", ""));
}

pub(super) fn upgrade(ui: &MainWindow, row: &MessageItem) {
    viewer::upgrade(ui, row)
}
pub(super) fn open(
    ui: &MainWindow,
    t: playback::Ticket,
    file: playback::MediaFile,
    image: Option<(image::RgbaImage, decoders::Permit)>,
) {
    if t.preview() {
        #[cfg(all(target_os = "android", feature = "animated-tgs"))]
        if emoji_once::received(ui,t,file.clone()) {return;}
        AUTO.with_borrow_mut(|a| a.received(t, file));
        return;
    }
    let g = ui.global::<Telegram>();
    let r = ui.global::<Recorder>();
    if valid(ui, t).is_none() || r.get_loading() != t.key() || r.get_busy() {
        if WAITING.with_borrow(|w| *w == Some(t)) {
            WAITING.set(None);
            r.set_loading(Default::default());
        }
        return;
    }
    WAITING.set(None);
    let kind = t.kind;
    if matches!(kind, 1 | 2 | 4) {
        viewer::ready(ui, t, file, image);
        return;
    }
    if matches!(kind, 3 | 5 | 6) && !file.path.is_empty() {
        let row=valid(ui,t).unwrap_or_default();
        inline::play(&r, t, file);
        let source=if t.shelf.is_some() {ui.global::<crate::Vault>().get_owner()} else {t.chat};
        r.set_source_chat(if source==0 {g.get_saved_id()}else{source});
        r.set_source_name(if source==0 {"Избранное".into()}else if source==g.get_selected(){g.get_title()}else{row.sender.clone()});
        r.set_audio_kind(kind);
        let name=if row.sender.is_empty(){r.get_source_name()}else{row.sender.clone()};
        let mut title=name;
        let mut subtitle=SharedString::default();
        if kind==6 {
            let (song, artist) = track_labels(&row.text, t.shelf.map(|_| row.sender.as_str()));
            title = song.into();
            subtitle = if artist.is_empty() { r.get_source_name() } else { artist.into() };
        }
        r.set_track(title);
        r.set_artist(subtitle);
        r.set_source_key(t.message.to_string().into());
        r.set_track_seconds(row.duration);
        if kind==6 { queue::start(&r,t.message); }
        inline::start_clock(ui);
        return;
    }
    r.set_loading(Default::default());
    let path = file.path;
    if path.is_empty() || kind != 7 {
        if t.shelf.is_some() {
            ui.global::<crate::Vault>()
                .set_notice(crate::GalleryNoticeKind::PlaybackFailed);
        }
        g.invoke_show_media_notice(crate::MediaNoticeKind::FileLoadFailed);
        return;
    }
    #[cfg(target_os = "android")]
    if android(kind, &path) < 0 {
        g.invoke_show_media_notice(crate::MediaNoticeKind::OpenFailed);
    }
    #[cfg(windows)]
    win::save(ui, path);
}
#[cfg(target_os = "android")]
fn android(code: i32, path: &str) -> i32 {
    android_call("media", code, path)
}
#[cfg(target_os = "android")]
fn android_preview(slot: i32, path: &str) -> i32 {
    android_call("previewMedia", slot, path)
}
#[cfg(target_os = "android")]
fn android_call(method: &str, code: i32, path: &str) -> i32 {
    fn call(method: &str, code: i32, path: &str) -> jni::errors::Result<i32> {
        let ctx = ndk_context::android_context();
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast())? };
        let mut env = vm.attach_current_thread()?;
        let activity = unsafe { jni::objects::JObject::from_raw(crate::ACTIVITY.get().cast()) };
        let text = env.auto_local(env.new_string(path)?);
        let result = env.call_method(
            &activity,
            method,
            "(ILjava/lang/String;)I",
            &[
                jni::objects::JValue::Int(code),
                jni::objects::JValue::Object(&text),
            ],
        );
        if result.is_err() {
            let _ = env.exception_clear();
        }
        result?.i()
    }
    call(method, code, path).unwrap_or(-1)
}

struct Session {
    h: i32,
    video: bool,
    path: PathBuf,
    reply: Option<i64>,
    once: bool,
    cancelled: bool,
    #[cfg(windows)]
    frames: Receiver<Vec<u8>>,
    #[cfg(windows)]
    tx: mpsc::Sender<i32>,
    #[cfg(windows)]
    rx: Receiver<i32>,
}
impl Session {
    fn signal(&self, code: i32) {
        #[cfg(windows)]
        {
            let _ = self.tx.send(code);
        }
        #[cfg(target_os = "android")]
        android(code, "");
    }
    fn poll(&self) -> i32 {
        #[cfg(windows)]
        {
            let mut last = 0;
            loop {
                match self.rx.try_recv() {
                    Ok(v) => {
                        last = v;
                        if v < 0 {
                            return v;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => return last,
                    Err(_) => return -1,
                }
            }
        }
        #[cfg(target_os = "android")]
        {
            return android(20, "");
        }
        #[allow(unreachable_code)]
        -1
    }
}
fn share(photo: Image) -> Option<()> {
    use image::ImageEncoder;
    let pixels = photo.to_rgba8()?;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            pixels.as_bytes(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    #[cfg(target_os = "android")]
    {
        let ctx = ndk_context::android_context();
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()).ok()? };
        let mut env = vm.attach_current_thread().ok()?;
        let a = unsafe { jni::objects::JObject::from_raw(crate::ACTIVITY.get().cast()) };
        let bytes = env.auto_local(env.byte_array_from_slice(&png).ok()?);
        if env
            .call_method(
                &a,
                "sharePhoto",
                "([B)V",
                &[jni::objects::JValue::Object(&bytes)],
            )
            .is_err()
        {
            let _ = env.exception_clear();
            return None;
        }
    }
    #[cfg(windows)]
    {
        use std::{
            io::Write,
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };
        let mut child=Command::new("powershell.exe").creation_flags(0x08000000).stdin(Stdio::piped())
            .args(["-NoProfile","-STA","-Command",r#"$ErrorActionPreference='Stop';Add-Type -AssemblyName System.Windows.Forms;$s=New-Object IO.MemoryStream;[Console]::OpenStandardInput().CopyTo($s);$s.Position=0;[Windows.Forms.Clipboard]::SetImage([Drawing.Image]::FromStream($s))"#]).spawn().ok()?;
        std::thread::spawn(move || {
            if let Some(mut input) = child.stdin.take() {
                let _ = input.write_all(&png);
            }
            let _ = child.wait();
        });
    }
    Some(())
}
pub(super) fn bind(ui: &MainWindow, channel: Rc<RefCell<Channel>>, base: Option<PathBuf>) {
    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    emoji_once::bind(ui);
    let r = ui.global::<Recorder>();
    let weak = ui.as_weak();
    viewer::bind(ui);
    queue::bind(ui);
    r.on_seek(inline::seek);
    let scrub_ui = ui.as_weak();
    r.on_scrub_pause(move || {
        if let Some(ui) = scrub_ui.upgrade() {
            let r = ui.global::<Recorder>();
            let key = r.get_playing();
            if !key.is_empty() { inline::tap(&r, &key); }
        }
    });
    let audio_weak=ui.as_weak();
    let audio_pipe=channel.clone();
    r.on_transport(move |action|{
        let Some(ui)=audio_weak.upgrade() else{return};
        let r=ui.global::<Recorder>();
        let g=ui.global::<Telegram>();
        if r.get_audio_kind()==0 {return;}
        match action {
            0=>{inline::tap(&r,"");}
            1=>{if !r.get_scrubbing() && !r.get_queue_pending(){inline::tap(&r,&r.get_playing());}}
            4 | 5=>{queue::advance(&r,action==4,false);}
            2=>inline::speed(&r),
            3=>{
                let chat=r.get_source_chat();
                let key=r.get_source_key();
                if chat<=0 || g.get_saving() || !ui.global::<Pick>().get_edit_key().is_empty(){return;}
                g.invoke_navigate(0);
                if g.get_selected()==chat {
                    ui.global::<crate::Timeline>().invoke_jump(key);
                }else{select_chat(&ui,&audio_pipe,chat,r.get_source_name(),key.parse().ok());}
            }
            _=>{}
        }
    });
    r.on_waveform(cached_wave);
    let pipe = channel.clone();
    let weak_share = ui.as_weak();
    ui.global::<crate::Vault>().on_share(move |photo| {
        if share(photo).is_none() {
            if let Some(ui) = weak_share.upgrade() {
                ui.global::<Telegram>().invoke_show_media_notice(crate::MediaNoticeKind::PhotoUnavailable);
            }
        }
    });

    r.on_open(move |key| {
        let Some(ui) = weak.upgrade() else { return };
        let r = ui.global::<Recorder>();
        let g = ui.global::<Telegram>();
        if r.get_busy() || g.get_selected() == 0 {
            return;
        }
        if r.get_source_chat()!=0 && r.get_source_chat()!=g.get_selected(){inline::tap(&r,"");}
        if inline::tap(&r, &key) {
            return;
        }
        let Ok(message) = key.parse::<i64>() else {
            return;
        };
        let Some((_, row)) = indexed(&g, message).filter(|(_, m)| m.kind > 0) else {
            return;
        };
        // A tap takes priority and always starts a fresh decoder at zero.
        #[cfg(all(target_os = "android", feature = "animated-tgs"))]
        emoji_once::pause();
        stop_previews();
        let previous = r.get_serial();
        let seq = previous.wrapping_add(1).max(1);
        r.set_serial(seq);
        cancel_waiting();
        if r.get_loading() == key {
            r.set_loading(Default::default());
            if r.get_showing() {
                r.set_load_failed(true)
            }
            return;
        }
        let ticket = playback::Ticket {
            shelf: None,
            chat: g.get_selected(),
            generation: open_id(),
            message,
            seq,
            kind: row.kind,
            version: row.media_version,
        };
        r.set_loading(key);
        if matches!(row.kind, 1 | 2 | 4) {
            viewer::preview(&ui, ticket, row);
        }
        WAITING.set(Some(ticket));
        if !pipe.borrow().send(Command::Fetch(ticket)) {
            open(&ui, ticket, Default::default(), None);
        }
    });
    let weak = ui.as_weak();
    ui.global::<crate::Vault>().on_playback(move |key| {
        if let Some(ui) = weak.upgrade() {
            open_shelf(&ui, key);
        }
    });
    let active = Rc::new(RefCell::new(None::<Session>));
    let current = active.clone();
    let weak = ui.as_weak();
    r.on_stop(move |keep| {
        // The composer calls stop(false) whenever its page becomes hidden.
        // That is a microphone cancellation, not a player transport command.
        if current.borrow().is_none() {
            return;
        }
        let Some(ui) = weak.upgrade() else { return };
        let r = ui.global::<Recorder>();
        cancel_waiting();
        inline::tap(&r, "");
        r.set_serial(r.get_serial().wrapping_add(1));
        r.set_loading(Default::default());
        if let Some(session) = current.borrow_mut().as_mut() {
            if !r.get_finishing() || !keep {
                session.cancelled |= !keep;
                session.once = r.get_once();
                r.set_finishing(true);
                session.signal(if keep && r.get_elapsed() >= 400 {
                    21
                } else {
                    22
                });
            }
        }
    });
    let current = active.clone();
    let weak = ui.as_weak();
    r.on_pause(move || {
        if let (Some(s), Some(ui)) = (current.borrow().as_ref(), weak.upgrade()) {
            let r = ui.global::<Recorder>();
            if !r.get_finishing() {
                s.signal(if r.get_paused() { 24 } else { 23 });
                r.set_paused(!r.get_paused());
            }
        }
    });
    let weak = ui.as_weak();
    let timer = Rc::new(slint::Timer::default());
    r.on_start(move |video| {
        let (Some(ui), Some(dir)) = (weak.upgrade(), base.as_ref()) else {
            return;
        };
        let r = ui.global::<Recorder>();
        let g = ui.global::<Telegram>();
        let h = g.get_selected();
        if active.borrow().is_some() || !g.get_ready() || h == 0 || g.get_tab() != 0 {
            return;
        }
        let dir = dir.join("SkitGram").join("recordings");
        if std::fs::create_dir_all(&dir).is_err() {
            g.invoke_show_media_notice(crate::MediaNoticeKind::RecordingStorageUnavailable);
            return;
        }
        let ext = if video { "mp4" } else { "m4a" };
        let path = dir.join(format!(
            "note-{}.{}",
            chrono::Utc::now().timestamp_micros(),
            ext
        ));
        #[cfg(target_os = "android")]
        match android(if video { 11 } else { 10 }, &path.to_string_lossy()) {
            -3 => return,
            n if n < 0 => {
                g.invoke_show_media_notice(crate::MediaNoticeKind::RecordingAndroidServiceUnavailable);
                return;
            }
            _ => {}
        }
        cancel_waiting();
        stop_previews();
        inline::tap(&r, "");
        r.set_loading(Default::default());
        #[cfg(windows)]
        let (tx, rx, frames) = win::start(video, path.clone());
        *active.borrow_mut() = Some(Session {
            h,
            video,
            path,
            reply: ui.global::<Pick>().get_reply().parse().ok(),
            once: false,
            cancelled: false,
            #[cfg(windows)]
            frames,
            #[cfg(windows)]
            tx,
            #[cfg(windows)]
            rx,
        });
        g.invoke_dismiss();
        r.set_elapsed(0);
        r.set_busy(true);
        r.set_once(false);
        r.set_paused(false);
        r.set_locked(false);
        r.set_finishing(false);
        let weak = weak.clone();
        let clock = Rc::downgrade(&timer);
        let current = active.clone();
        let pipe = channel.clone();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(55),
            move || {
                let Some(ui) = weak.upgrade() else { return };
                let r = ui.global::<Recorder>();
                let g = ui.global::<Telegram>();
                let mut guard = current.borrow_mut();
                let Some(s) = guard.as_ref() else { return };
                let valid = g.get_tab() == 0 && g.get_ready() && g.get_selected() == s.h;
                if !valid && !r.get_finishing() {
                    s.signal(22);
                    r.set_finishing(true);
                }
                #[cfg(windows)]
                if let Ok(bytes) = s.frames.try_recv() {
                    r.set_preview(slint::Image::from_rgba8(slint::SharedPixelBuffer::<
                        slint::Rgba8Pixel,
                    >::clone_from_slice(
                        &bytes, 280, 280
                    )));
                }
                let ms = s.poll();
                if ms >= 0 {
                    if ms > 0 {
                        r.set_elapsed(ms);
                    }
                    return;
                }
                let s = guard.take().unwrap();
                drop(guard);
                if let Some(clock) = clock.upgrade() {
                    clock.stop()
                }
                r.set_busy(false);
                r.set_locked(false);
                r.set_paused(false);
                r.set_finishing(false);
                r.set_preview(Default::default());
                if ms <= -400 && !s.cancelled && valid && s.path.is_file() {
                    if pipe.borrow().send(Command::Recorded(
                        s.h,
                        s.path.clone(),
                        s.video,
                        ((-ms + 500) / 1000).max(1),
                        s.once,
                        s.reply,
                    )) {
                        if s.reply.is_some() {
                            ui.global::<Pick>().set_reply(Default::default());
                        }
                    } else {
                        let _ = std::fs::remove_file(s.path);
                        g.invoke_show_media_notice(crate::MediaNoticeKind::RecordingNotSent);
                    }
                } else {
                    let _ = std::fs::remove_file(s.path);
                    if ms == -1 {
                        g.invoke_show_media_notice(crate::MediaNoticeKind::RecordingCaptureFailed);
                    }
                }
            },
        );
    });
}

type Wave = (slint::SharedString, usize, ModelRc<f32>);
thread_local! {static WAVES:RefCell<std::collections::VecDeque<Wave>>=RefCell::new(Default::default());}
fn cached_wave(data: slint::SharedString, width: i32) -> ModelRc<f32> {
    let n = width.clamp(1, 90) as usize;
    if data.len() > 4096 {
        return ModelRc::new(VecModel::from(vec![0.; n]));
    }
    WAVES.with_borrow_mut(|cache| {
        let entry = cache
            .iter()
            .position(|(key, w, _)| *w == n && key == &data)
            .and_then(|i| cache.remove(i))
            .unwrap_or_else(|| {
                let values = ModelRc::new(VecModel::from(peaks(&data, n)));
                (data, n, values)
            });
        let result = entry.2.clone();
        cache.push_front(entry);
        cache.truncate(128);
        result
    })
}
fn peaks(data: &str, n: usize) -> Vec<f32> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .unwrap_or_default();
    let count = bytes.len() * 8 / 5;
    (0..n)
        .map(|i| {
            if count == 0 {
                return 0.;
            }
            let start = i * count / n;
            (start..((i + 1) * count / n).max(start + 1))
                .map(|k| {
                    let bit = k * 5;
                    let pair = u16::from_le_bytes([
                        bytes[bit / 8],
                        bytes.get(bit / 8 + 1).copied().unwrap_or(0),
                    ]);
                    (pair >> (bit % 8)) & 31
                })
                .max()
                .unwrap_or(0) as f32
                / 31.
        })
        .collect()
}
#[test]
fn preview_selection_is_bounded_and_only_visible_rows_are_decoded() {
    let rows = [3, 3, 4, 1, 4, 3, 4, 3, 4, 3, 3]
        .into_iter()
        .enumerate()
        .map(|(i, kind)| MessageItem {
            key: (i + 1).to_string().into(),
            kind,
            ..Default::default()
        })
        .collect::<Vec<_>>();
    let model = ModelRc::new(VecModel::from(rows));
    let mut view = planner::Viewport {
        handle: 5,
        open: 8,
        visible: 3..8,
        near: 0..11,
        ..Default::default()
    };
    let plan = preview_plan(&model, &view, PreviewPolicy::default());
    let list = plan
        .iter()
        .map(|(t, visible, _, _)| (t.message, *visible))
        .collect::<Vec<_>>();
    assert_eq!(
        list,
        [(5, true), (6, true), (7, true), (2, false), (10, false)]
    );
    view.visible = 2..3;
    view.near = 2..5;
    let plan = preview_plan(&model, &view, PreviewPolicy::default());
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].0.message, 3);
}
#[test]
fn preferences_gate_only_automatic_media() {
    let policy = PreviewPolicy {
        gifs: false,
        circles: true,
        prefetch: false,
        ..Default::default()
    };
    assert!(!policy.allows(4, true));
    assert!(policy.allows(3, true));
    assert!(!policy.allows(3, false));
    let gif = PreviewPolicy {
        gifs: true,
        circles: false,
        prefetch: true,
        ..Default::default()
    };
    assert!(gif.allows(4, true));
    assert!(!gif.allows(4, false));
    assert!(!gif.allows(3, true));
    assert!(!gif.allows(3, false));
}

#[test]
fn animated_emoji_uses_only_one_visible_slot_and_respects_reduced_motion() {
    let model = ModelRc::new(VecModel::from(vec![
        MessageItem {
            key: "1".into(),
            kind: 4,
            sticker: true,
            emoji: 3,
            ..Default::default()
        },
        MessageItem {
            key: "2".into(),
            kind: 4,
            sticker: true,
            emoji: 2,
            ..Default::default()
        },
        MessageItem {
            key: "3".into(),
            kind: 4,
            ..Default::default()
        },
    ]));
    let view = planner::Viewport {
        visible: 0..3,
        near: 0..3,
        ..Default::default()
    };
    let ids = |policy| {
        preview_plan(&model, &view, policy)
            .into_iter()
            .map(|(t, _, _, _)| t.message)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(PreviewPolicy::default()), vec![1, 3]);
    assert_eq!(
        ids(PreviewPolicy {
            animated_emoji: false,
            ..Default::default()
        }),
        vec![3]
    );
}

#[test]
fn late_preview_cannot_replace_a_new_request_or_an_edited_file() {
    let current = playback::Ticket {
        shelf: None,
        chat: 1,
        generation: 9,
        message: 11,
        seq: -7,
        version: 5,
        kind: 3,
    };
    let mut a = Autoplay {
        waiting: Some((current, Instant::now())),
        ..Default::default()
    };
    a.clips.push(Clip {
        ticket: playback::Ticket { seq: 0, ..current },
        sticker: false,
        first_frame: None,
        visible: true,
        frames: Default::default(),
        file: None,
        stream: None,
    });
    for stale in [
        playback::Ticket {
            generation: 8,
            ..current
        },
        playback::Ticket {
            version: 4,
            ..current
        },
        playback::Ticket { seq: -6, ..current },
        playback::Ticket { seq: 1, ..current },
    ] {
        a.received(stale, Default::default());
        assert!(a.waiting.is_some() && a.clips[0].file.is_none());
    }
    a.received(current, Default::default());
    assert!(a.waiting.is_none() && a.clips[0].file.is_some());
}

#[test]
fn packed_peaks() {
    assert_eq!(peaks("4AM=", 3), [0., 1., 0.]);
    assert_eq!(peaks("4AM=", 1), [1.]);
    assert_eq!(peaks("", 2), [0., 0.]);
}
