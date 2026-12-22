use super::*;
use crate::PlaybackTrack;

fn send(command: Command) -> bool {
    PIPE.with_borrow(|p| {
        p.as_ref()
            .and_then(std::rc::Weak::upgrade)
            .is_some_and(|ch| ch.borrow().send(command))
    })
}
fn current(r: &Recorder) -> PlaybackTrack {
    PlaybackTrack {
        key: r.get_source_key(),
        title: r.get_track(),
        artist: r.get_artist(),
        seconds: r.get_track_seconds(),
    }
}
pub(super) fn start(r: &Recorder, id: i64) {
    r.set_queue(ModelRc::new(VecModel::from(vec![current(r)])));
    send(Command::Queue(r.get_source_chat(), id, r.get_serial()));
}
pub(in super::super) fn loaded(ui: &MainWindow, seq: i32, tracks: Vec<music::Track>) {
    let r = ui.global::<Recorder>();
    if r.get_serial() != seq || r.get_audio_kind() != 6 {
        return;
    }
    let mut rows: Vec<_> = tracks
        .into_iter()
        .map(|t| PlaybackTrack {
            key: t.id.to_string().into(),
            title: t.song.into(),
            artist: t.artist.into(),
            seconds: t.duration,
        })
        .collect();
    if let Some(t) = rows.iter().find(|t| t.key == r.get_source_key()) {
        r.set_track_seconds(t.seconds);
    } else {
        rows.push(current(&r));
        rows.sort_by_key(|t| t.key.parse::<i64>().unwrap_or_default());
    }
    r.set_queue(ModelRc::new(VecModel::from(rows)));
}
fn request(r: &Recorder, key: &str) -> bool {
    if r.get_scrubbing() || r.get_audio_kind() != 6 {
        return false;
    }
    let Ok(id) = key.parse::<i64>() else {
        return false;
    };
    let seq = r.get_queue_request().wrapping_add(1);
    if !send(Command::QueuePlay(r.get_source_chat(), id, seq)) {
        return false;
    }
    r.set_queue_request(seq);
    r.set_queue_pending(true);
    if !r.get_note_paused() {
        inline::tap(r, &r.get_playing());
    }
    true
}

fn next(order: &[usize], index: usize, back: bool, repeat: i32, auto: bool) -> Option<usize> {
    let pos = order.iter().position(|&i| i == index)?;
    if auto && repeat == 2 {
        return Some(index);
    }
    if back {
        if pos == 0 && repeat != 1 {
            return None;
        }
        Some(order[(pos + order.len() - 1) % order.len()])
    } else {
        if pos + 1 == order.len() && repeat != 1 {
            return None;
        }
        Some(order[(pos + 1) % order.len()])
    }
}
pub(super) fn advance(r: &Recorder, back: bool, auto: bool) -> bool {
    if r.get_queue_pending() {
        return true;
    }
    let rows = r.get_queue();
    let Some(i) = rows.iter().position(|t| t.key == r.get_source_key()) else {
        return false;
    };
    let mut order: Vec<_> = (0..rows.row_count()).collect();
    match r.get_play_order() {
        1 => order.reverse(),
        2 => {
            // A stable permutation keeps Previous and Next inverse operations.
            use std::hash::{Hash, Hasher};
            order.sort_by_cached_key(|&i| {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                rows.row_data(i).map(|t| t.key.to_string()).hash(&mut h);
                h.finish()
            });
        }
        _ => {}
    }
    next(&order, i, back, r.get_repeat_mode(), auto)
        .and_then(|i| rows.row_data(i))
        .is_some_and(|t| request(r, &t.key))
}
pub(in super::super) fn ready(ui: &MainWindow, seq: i32, file: Option<(music::Track, String)>) {
    let r = ui.global::<Recorder>();
    if !r.get_queue_pending() || r.get_queue_request() != seq || r.get_audio_kind() != 6 {
        return;
    }
    r.set_queue_pending(false);
    let g = ui.global::<Telegram>();
    let Some((track, path)) = file.filter(|_| g.get_ready() && !r.get_busy()) else {
        inline::tap(&r, "");
        g.invoke_show_media_notice(crate::MediaNoticeKind::FileLoadFailed);
        return;
    };
    let (rows, open, chat, name) = (
        r.get_queue(),
        r.get_queue_open(),
        r.get_source_chat(),
        r.get_source_name(),
    );
    let t = playback::Ticket {
        shelf: None,
        chat,
        generation: 0,
        message: track.id,
        seq: r.get_serial().wrapping_add(1).max(1),
        kind: 6,
        version: 0,
    };
    r.set_serial(t.seq);
    r.set_loading(t.key().into());
    inline::play(&r, t, playback::MediaFile::local(6, path));
    r.set_source_chat(chat);
    r.set_source_name(name);
    r.set_source_key(t.key().into());
    r.set_track(track.song.into());
    r.set_artist(track.artist.into());
    r.set_track_seconds(track.duration);
    r.set_audio_kind(6);
    r.set_queue(rows);
    r.set_queue_open(open);
    inline::start_clock(ui);
}
pub(super) fn bind(ui: &MainWindow) {
    let r = ui.global::<Recorder>();
    r.on_set_gain(inline::gain);
    let weak = ui.as_weak();
    r.on_queue_select(move |key| {
        let Some(ui) = weak.upgrade() else { return };
        let r = ui.global::<Recorder>();
        if key == r.get_source_key() {
            r.invoke_transport(1);
        } else if r.get_queue().iter().any(|t| t.key == key) {
            request(&r, &key);
        }
    });
}
#[test]
fn traversal_stops_wraps_or_repeats() {
    assert_eq!(next(&[1, 2, 0], 0, false, 0, true), None);
    assert_eq!(next(&[1, 2, 0], 0, false, 1, true), Some(1));
    assert_eq!(next(&[1, 2, 0], 2, false, 2, true), Some(2));
    assert_eq!(next(&[1, 2, 0], 2, true, 2, false), Some(1));
    assert_eq!(next(&[], 0, true, 1, false), None);
}
