use super::*;
use std::collections::{HashSet, VecDeque};

// A virtualized row may mount more than once. Only a genuinely new arrival
// can move the tail; scrolling a recently arrived row back into view must not
// replay the composer flight or restart the whole history-settle animation.
#[derive(Default)]
struct Arrivals(VecDeque<(u64, i64, Instant)>);
impl Arrivals {
    fn arm(&mut self, open: u64, id: i64, now: Instant) {
        self.0.push_back((open, id, now));
        while self.0.len() > 24 { self.0.pop_front(); }
    }
    fn take(&mut self, open: u64, id: i64, now: Instant) -> bool {
        self.0.retain(|(o, _, born)| *o == open && now.saturating_duration_since(*born) < Duration::from_millis(450));
        self.0.iter().position(|(_, key, _)| *key == id).and_then(|i| self.0.remove(i)).is_some()
    }
}
thread_local! { static ARRIVALS: RefCell<Arrivals> = RefCell::new(Arrivals::default()); }
pub(super) fn take_arrival(key: slint::SharedString) -> bool {
    key.parse::<i64>().ok().is_some_and(|id| ARRIVALS.with_borrow_mut(|a| a.take(open_id(), id, Instant::now())))
}

#[test]
fn arriving_rows_only_fly_once_before_expiry_in_the_original_chat() {
    let now = Instant::now();
    let mut a = Arrivals::default();
    a.arm(5, 15, now); a.arm(5, 16, now);
    assert!(a.take(5, 15, now));
    assert!(!a.take(5, 15, now));
    assert!(!a.take(5, 16, now + Duration::from_secs(2)));
    a.arm(5, 15, now);
    assert!(!a.take(6, 15, now));
}
fn project(_ui: &MainWindow, m: MessageView, picked: bool) -> MessageItem {
    #[cfg(feature = "history-lab")]
    lab::projected();
    let media_key = attachments::Key::message(&m);
    let time = time_label(m.sent_at_unix, true);
    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    let held = player::held_emoji(_ui,&m);
    #[cfg(not(all(target_os = "android", feature = "animated-tgs")))]
    let held: Option<ModelRc<Image>> = None;
    MessageItem {
        album: if m.media_album_id == 0 { Default::default() } else { m.media_album_id.to_string().into() },
        key: m.id.to_string().into(),
        picked,
        reactions: {
            let mut counts = m.reactions.into_iter().map(|(emoji, total, chosen)| {
                crate::ReactionCount { emoji: emoji.into(), total, chosen }
            }).collect::<Vec<_>>();
            CACHE.with_borrow_mut(|c| {
                selection::overlay(&mut c.reactions, c.open, m.id, &mut counts);
            });
            if counts.is_empty() {
                ModelRc::default()
            } else {
                ModelRc::new(VecModel::from(counts))
            }
        },
        read_status: if !m.outgoing {
            ""
        } else {
            match m.delivery {
                Delivery::Pending => "…",
                Delivery::Failed => "!",
                Delivery::Sent if m.read => "✓✓",
                Delivery::Sent => "✓",
            }
        }
        .into(),
        service: m.service,
        author: if m.service { format!("event-{}",m.id) } else {m.sender_id.to_string()}.into(),
        letter: m.sender_name.chars().take(1).collect::<String>().into(),
        portrait_id: m.sender_photo as i32,
        portrait: CACHE.with_borrow(|c| c.photos.get(&m.sender_photo).cloned().unwrap_or_default()),
        reply_name: if m.reply_id.is_some() && m.reply_name.is_empty() {
            "Ответ".into()
        } else {
            m.reply_name.into()
        },
        reply_key: m
            .reply_id
            .filter(|n| *n > 0 && m.reply_chat == m.chat_id)
            .map(|id| id.to_string().into())
            .unwrap_or_default(),
        reply_text: m.reply_text.into(),
        caption: m.caption.into(),
        sticker: m.sticker,
        #[cfg(all(target_os = "android", feature = "animated-tgs"))]
        regular_tgs: m.regular_tgs,
        #[cfg(all(target_os = "android", feature = "animated-tgs"))]
        regular_asset: if m.regular_tgs {m.asset.1.to_string().into()} else {Default::default()},
        media_version: m.media_version,
        // A separate model invalidates just this image on a decoder tick.
        frames: if matches!(m.asset.0, 3 | 4) {
            held.unwrap_or_else(||ModelRc::new(VecModel::from(vec![Image::default()])))
        } else {
            ModelRc::default()
        },
        kind: m.asset.0,
        duration: m.asset.2,
        wave: m.wave.into(),
        listened: m.listened,
        exportable: m.exportable,
        sent: chrono::DateTime::from_timestamp(m.sent_at_unix, 0)
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%d.%m.%Y %H:%M")
                    .to_string()
            })
            .unwrap_or_default()
            .into(),
        file_size: if m.bytes > 0 {
            format!("{:.1} КБ", m.bytes as f64 / 1024.).into()
        } else {
            Default::default()
        },
        media_ratio: m.media_ratio,
        thumb_id: m.thumbnail as i32,
        thumb: CACHE.with_borrow(|c| c.thumbs.get(&media_key).cloned().unwrap_or_default()),
        show_sender: !m.sender_name.is_empty(),
        sender: m.sender_name.into(),
        emoji: crate::presentation::emoji_size(&m.text),
        text: m.text.into(),
        time: time.into(),
        outgoing: m.outgoing,
        ..Default::default()
    }
}

fn tail_cache(g: &Telegram, handle: i32) {
    let model = g.get_messages();
    let tail = (model.row_count().saturating_sub(12)..model.row_count())
        .filter_map(|i| model.row_data(i))
        .map(|mut item| {
            item.picked = false;
            item.arriving = false;
            item.thumb = Default::default();
            item.frames = Default::default();
            item.portrait = Default::default();
            item
        })
        .collect::<Vec<_>>();
    CACHE.with_borrow_mut(|c| {
        c.recent
            .retain(|(id, t, _)| *id != handle && t.elapsed() < Duration::from_secs(120));
        c.recent.push_front((handle, Instant::now(), tail));
        c.recent.truncate(8);
    });
}
fn recover(ui: &MainWindow, open: u64) {
    if open_id() != open {
        return;
    }
    let Some(tx) = PIPE.with_borrow(|p| p.as_ref().and_then(std::rc::Weak::upgrade)) else {
        return;
    };
    if !tx.borrow().send(Command::Reset(open)) && tx.borrow().sender.is_some() {
        let weak = ui.as_weak();
        slint::Timer::single_shot(Duration::from_millis(80), move || {
            if let Some(ui) = weak.upgrade() {
                recover(&ui, open)
            }
        });
    }
}
fn check_order(order: &[i64], changes: &[MessageView], ids: &HashMap<i64, usize>) -> bool {
    if !order.windows(2).all(|p| p[0] < p[1]) {
        return false;
    }
    // An initial projection used to do a linear search for each new id.
    let added = changes.iter().map(|m| m.id).collect::<HashSet<_>>();
    order
        .iter()
        .all(|id| ids.contains_key(id) || added.contains(id))
}
pub(super) fn apply(ui: &MainWindow, p: history::Patch) {
    let g = ui.global::<Telegram>();
    if p.open != open_id() || p.handle != g.get_selected() {
        return;
    }
    if p.response.is_some_and(|r| r.generation != p.open) {
        return;
    }
    let old_rev = g.get_revision() as u32;
    if p.base.is_some_and(|base| base != old_rev) {
        recover(ui, p.open);
        return;
    }
    let reset = p.base.is_none();
    let pick = ui.global::<Pick>();
    let model = g.get_messages();
    let structural = p.order.is_some();
    let key = |i: i32| {
        model
            .row_data(i as usize)
            .and_then(|m| m.key.parse::<i64>().ok())
    };
    let anchor = key(pick.get_anchor());
    let endpoint = key(pick.get_endpoint());
    let remap = |id: i64| {
        p.replacements
            .iter()
            .find(|(old, _)| *old == id)
            .map_or(id, |pair| pair.1)
    };
    let mut picked = HashSet::new();
    if pick.get_count() > 0 {
        for row in model.iter().filter(|r| r.picked) {
            if let Ok(id) = row.key.parse() {
                picked.insert(remap(id));
            }
        }
    }
    let previous_last = model.row_count().checked_sub(1).and_then(|i| key(i as i32));
    let changed_ids = p.changes.iter().map(|m| m.id).collect::<Vec<_>>();
    if !reset
        && p.order.as_ref().is_some_and(|order| {
            !CACHE.with_borrow(|c| check_order(order, &p.changes, &c.message_rows))
        })
    {
        recover(ui, p.open);
        return;
    }
    let changes = p.changes.into_iter().map(|m| {
        let id = m.id;
        let mut row = project(ui, m, picked.contains(&id));
        row.arriving = !reset
            && p.tail
            && !p.prepend
            && previous_last.is_some_and(|last| last < id)
            && p.replacements.iter().all(|(_, new)| *new != id);
        if row.arriving { ARRIVALS.with_borrow_mut(|a| a.arm(p.open, id, Instant::now())); }
        (id, row)
    });
    if reset {
        let items = changes.map(|(_, row)| row).collect::<Vec<_>>();
        g.set_messages(ModelRc::new(VecModel::from(items)));
    } else {
        let Some(old) = model.as_any().downcast_ref::<VecModel<MessageItem>>() else {
            recover(ui, p.open);
            return;
        };
        // A page of older messages used to shift every MessageItem and
        // notify Slint once per insert. Publish one ordered snapshot instead.
        // Keep small edits and temporary ID replacements incremental.
        let batch = p.prepend && changed_ids.len() >= 8 && p.replacements.is_empty();
        if let Some(order) = p.order.as_ref().filter(|_| batch) {
            let mut rows: HashMap<_, _> = changes.collect();
            let page = CACHE.with_borrow(|c| {
                order
                    .iter()
                    .map(|id| {
                        rows.remove(id)
                            .or_else(|| old.row_data(*c.message_rows.get(id)?))
                    })
                    .collect::<Option<Vec<_>>>()
            });
            let Some(page) = page else {
                recover(ui, p.open);
                return;
            };
            old.set_vec(page);
        } else if let Some(order) = &p.order {
            let mut rows: HashMap<_, _> = changes.collect();
            let transferred = p
                .replacements
                .iter()
                .filter_map(|(before, after)| {
                    let i = CACHE.with_borrow(|c| c.message_rows.get(before).copied())?;
                    let row = old.row_data(i)?;
                    let dest = rows.get(after)?;
                    (row.thumb.size().width > 0
                        && row.kind == dest.kind
                        && dest.thumb.size().width == 0
                        && dest.thumb_id != 0)
                        .then_some((*before, row.thumb))
                })
                .collect::<HashMap<_, _>>();
            let next = order.iter().copied().collect::<HashSet<_>>();
            for i in (0..old.row_count()).rev() {
                if key(i as i32).is_none_or(|id| !next.contains(&id)) {
                    old.remove(i);
                }
            }
            for (i, &id) in order.iter().enumerate() {
                if let Some(mut item) = rows.remove(&id) {
                    if key(i as i32) == Some(id) {
                        old.set_row_data(i, item)
                    } else {
                        if let Some((before, _)) =
                            p.replacements.iter().find(|(_, after)| *after == id)
                        {
                            if let Some(photo) = transferred.get(before).cloned() {
                                item.thumb = photo
                            }
                        }
                        old.insert(i, item);
                    }
                }
            }
        } else {
            for (id, m) in changes {
                let Some(i) = CACHE
                    .with_borrow(|c| c.message_rows.get(&id).copied())
                    .filter(|i| key(*i as i32) == Some(id))
                else {
                    recover(ui, p.open);
                    return;
                };
                let old_row = old.row_data(i).unwrap();
                CACHE.with_borrow_mut(|c| {
                    if old_row.portrait_id != m.portrait_id {
                        if let Some(v) = c.portrait_rows.get_mut(&old_row.portrait_id) {
                            v.retain(|x| *x != i)
                        }
                        if m.portrait_id != 0 {
                            c.portrait_rows.entry(m.portrait_id).or_default().push(i)
                        }
                    }
                    let prior = attachments::Key::row(&old_row);
                    let next = attachments::Key::row(&m);
                    if prior != next {
                        if let Some(v) = c.thumb_rows.get_mut(&prior) {
                            v.retain(|x| *x != i);
                            if v.is_empty() {
                                c.thumbs.remove(&prior);
                            }
                        }
                        if m.thumb_id > 0 || m.media_ratio > 0 {
                            c.thumb_rows.entry(next).or_default().push(i)
                        }
                    }
                });
                old.set_row_data(i, m);
            }
        }
    }
    if structural {
        index_messages(&g);
        let pos = |id: Option<i64>| {
            id.and_then(|id| CACHE.with_borrow(|c| c.message_rows.get(&remap(id)).copied()))
                .map_or(-1, |i| i as i32)
        };
        pick.set_anchor(pos(anchor));
        pick.set_endpoint(pos(endpoint));
        if let Ok(id) = pick.get_reply().parse::<i64>() {
            if remap(id) != id {
                pick.set_reply(remap(id).to_string().into())
            }
        }
        let count = picked.iter().filter(|id| pos(Some(**id)) >= 0).count() as i32;
        if count != pick.get_count() {
            pick.set_count(count);
            pick.set_panel(0)
        }
    }
    if matches!(
        g.get_chat_load_notice(),
        crate::ChatLoadNoticeKind::TimelineLoading | crate::ChatLoadNoticeKind::TimelineEmpty
    ) {
        g.invoke_show_chat_load_notice(if g.get_messages().row_count() == 0 && !p.blocked {
            crate::ChatLoadNoticeKind::TimelineEmpty
        } else {
            crate::ChatLoadNoticeKind::None
        });
    }
    g.set_prepend(p.prepend);
    g.set_more(p.more);
    g.set_revision(p.revision as i32);
    timeline::apply(
        ui,
        p.order,
        changed_ids,
        p.replacements,
        p.anchor,
        p.tail,
        p.blocked,
    );
    player::reconcile(ui);
    if p.tail && (!p.prepend || reset) {
        tail_cache(&g, p.handle)
    }
}
