use super::*;

pub(super) fn apply(g: &Telegram, index: i32, open: u64, patch: dialogs::Patch) {
    if CACHE.with_borrow(|c| c.list_index != index || c.list_open != open) {
        return;
    }
    if g.get_list_loading() {
        g.set_list_loading(false)
    }
    if g.get_selected() == 0
        && g.get_tab() == 0
        && g.get_chat_load_notice() == crate::ChatLoadNoticeKind::InboxLoading
    {
        g.invoke_show_chat_load_notice(if patch.order.as_ref().is_some_and(|ids| ids.is_empty()) {
            crate::ChatLoadNoticeKind::InboxEmpty
        } else {
            crate::ChatLoadNoticeKind::None
        });
    }
    CACHE.with_borrow_mut(|c| c.unread_total = patch.unread);
    CACHE.with_borrow_mut(|c| {
        for (id, _, m) in &patch.changes {
            if m.latest.is_empty() {
                c.latest.remove(id);
            } else {
                c.latest.insert(
                    *id,
                    MessageItem {
                        outgoing: m.outgoing,
                        text: m.latest.clone().into(),
                        emoji: crate::presentation::emoji_size(&m.latest),
                        time: time_label(m.date, true).into(),
                        sender: m.author.clone().into(),
                        show_sender: !m.author.is_empty(),
                        ..Default::default()
                    },
                );
            }
        }
    });
    let items = patch
        .changes
        .into_iter()
        .map(|(id, row, m)| ListItem {
            photo: CACHE.with_borrow(|c| c.photos.get(&m.photo).cloned().unwrap_or_default()),
            online: m.online,
            typing: m.typing.into(),
            tile_id: m.tile as i32,
            tile: CACHE.with_borrow(|c| c.photos.get(&m.tile).cloned().unwrap_or_default()),
            media_kind: m.kind,
            author: m.author.into(),
            peer_badge: m.photo.to_string().into(),
            marked: CACHE.with_borrow(|c| c.marked.contains(&id)),
            pinned: m.pinned,
            time: time_label(m.date, false).into(),
            read_status: if m.last_out == 0 || m.subtitle == "группа" {
                ""
            } else if m.last_out <= m.outbox {
                "✓✓"
            } else {
                "✓"
            }
            .into(),
            category: match m.subtitle.as_str() {
                "канал" => 2,
                "группа" => 1,
                _ => 0,
            },
            id,
            initials: row.title.chars().take(1).collect::<String>().into(),
            saved: id == g.get_saved_id(),
            title: if id == g.get_saved_id() {
                "Избранное".into()
            } else {
                row.title.into()
            },
            muted: row.is_muted,
            draft: CACHE.with_borrow(|c| draft_ui::preview(c.drafts.get(&id))),
            preview: row.last_message.unwrap_or_default().into(),
            preview_kind: match m.dialog_media_preview {
                Some(DialogMediaPreview::VoiceNote(_)) => crate::DialogMediaPreviewKind::VoiceNote,
                Some(DialogMediaPreview::VideoNote) => crate::DialogMediaPreviewKind::VideoNote,
                None => crate::DialogMediaPreviewKind::Raw,
            },
            preview_duration: match m.dialog_media_preview {
                Some(DialogMediaPreview::VoiceNote(t)) => format!("{}:{:02}", t / 60, t % 60).into(),
                _ => Default::default(),
            },
            unread_count: if row.unread_count > 0 {
                row.unread_count.to_string()
            } else {
                String::new()
            }
            .into(),
            ..Default::default()
        })
        .collect::<Vec<_>>();

    if let Some(row) = items.iter().find(|r| r.id == g.get_selected()) {
        if row.title != g.get_title() {
            g.set_title(row.title.clone())
        }
        if row.photo != g.get_photo() {
            g.set_photo(row.photo.clone())
        }
    }
    if let Some(order) = patch.order {
        CACHE.with_borrow_mut(|c| {
            let mut rows = std::mem::take(&mut c.rows)
                .into_iter()
                .map(|r| (r.id, r))
                .collect::<HashMap<_, _>>();
            rows.extend(items.into_iter().map(|r| (r.id, r)));
            c.rows = order.iter().filter_map(|id| rows.remove(id)).collect();
            let keep = order.into_iter().collect::<std::collections::HashSet<_>>();
            c.latest.retain(|id, _| keep.contains(id));
        });
        filter(g);
        update_badge(g);
        return;
    }

    // Only refilter if a changed title/category enters or leaves the current
    // filter. Preserve model identity, scroll position, selection and pictures.
    let query = g.get_query().to_lowercase();
    let category = g.get_filter_id();
    let model = g.get_rows();
    let recent = g.get_recent();
    let mut refilter = false;
    let mut photos_changed = false;
    for item in items {
        let visible = CACHE.with_borrow_mut(|c| {
            let &i = c.dialog_positions.get(&item.id)?;
            let previous = c.rows.get_mut(i).filter(|r| r.id == item.id)?;
            if *previous == item {
                return None;
            }
            let visible = c.filtered_positions.get(&item.id).copied();
            let matches = (category == 0 || item.category + 1 == category)
                && (query.is_empty() || item.title.to_lowercase().contains(&query));
            refilter |= visible.is_some() != matches;
            photos_changed |= pictures::replace(&mut c.pictures, i, visible, previous, &item);
            *previous = item.clone();
            visible
        });
        if let Some(i) = visible.filter(|_| !refilter) {
            model.set_row_data(i, item.clone());
            if i < recent.row_count() {
                recent.set_row_data(i, item)
            }
        }
    }
    if refilter {
        filter(g)
    } else if photos_changed {
        publish_band(g)
    }
    update_badge(g);
}

pub(super) fn unread(row: &ListItem) -> u64 {
    row.unread_count.parse().unwrap_or_default()
}

fn label(count: u64) -> String {
    match count {
        0 => String::new(),
        1..=99 => count.to_string(),
        _ => "99+".into(),
    }
}

fn badge_labels(c: &Cache, selected: i32) -> (String, String) {
    let active = c.dialog_positions.get(&selected)
        .and_then(|i| c.rows.get(*i))
        .filter(|r| r.id == selected)
        .map_or(0, unread);
    // Subtract before capping at 99+. The tab still represents the full list.
    (label(c.unread_total), label(c.unread_total.saturating_sub(active)))
}

pub(super) fn update_badge(g: &Telegram) {
    let (all, back) = CACHE.with_borrow(|c| badge_labels(c, g.get_selected()));
    if g.get_unread() != all.as_str() {
        g.set_unread(all.into());
    }
    if g.get_back_unread() != back.as_str() {
        g.set_back_unread(back.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_badge_excludes_the_open_chat_even_before_read_receipts() {
        let mut c = Cache::default();
        c.rows.push(ListItem { id: 8, unread_count: "117".into(), ..Default::default() });
        c.dialog_positions.insert(8, 0);
        c.unread_total = 120;
        assert_eq!(badge_labels(&c, 8), ("99+".into(), "3".into()));
        assert_eq!(badge_labels(&c, 0).1, "99+");
        c.unread_total = 117;
        assert_eq!(badge_labels(&c, 8).1, "");
        c.rows[0].unread_count = "".into();
        c.unread_total = 3;
        assert_eq!(badge_labels(&c, 8), ("3".into(), "3".into()));
    }
}
