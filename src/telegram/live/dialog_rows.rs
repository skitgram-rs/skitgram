use super::*;

pub(super) fn apply(g: &Telegram, index: i32, open: u64, patch: dialogs::Patch) {
    if CACHE.with_borrow(|c| c.list_index != index || c.list_open != open) {
        return;
    }
    if g.get_list_loading() {
        g.set_list_loading(false)
    }
    if g.get_selected() == 0 && g.get_tab() == 0 && g.get_notice() == "Загружаем чаты…"
    {
        g.set_notice(
            if patch.order.as_ref().is_some_and(|ids| ids.is_empty()) {
                "В основном списке пока нет чатов"
            } else {
                ""
            }
            .into(),
        )
    }
    let count = match patch.unread {
        0 => String::new(),
        1..=99 => patch.unread.to_string(),
        _ => "99+".into(),
    };
    if g.get_unread() != count.as_str() {
        g.set_unread(count.into())
    }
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
            preview: row.last_message.unwrap_or_default().into(),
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
}
