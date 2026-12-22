use super::*;

pub(super) fn saved(h: i32) -> SharedString {
    CACHE.with_borrow(|c| c.drafts.get(&h).cloned().unwrap_or_default())
}

pub(super) fn preview(text: Option<&SharedString>) -> SharedString {
    let Some(text) = text else {
        return Default::default();
    };
    let mut chars = text
        .split_whitespace()
        .flat_map(|w| w.chars().chain(std::iter::once(' ')));
    let line = chars.by_ref().take(180).collect::<String>();
    if chars.next().is_some() {
        format!("{}…", line.trim_end()).into()
    } else {
        line.trim_end().into()
    }
}

// Update just the affected row, including cached folder snapshots. No new
// list model and no refiltering while the user is composing a message.
fn publish(g: &Telegram, h: i32) {
    let (pos, value) = CACHE.with_borrow_mut(|c| {
        let value = preview(c.drafts.get(&h));
        if let Some(i) = c.dialog_positions.get(&h) {
            if let Some(row) = c.rows.get_mut(*i).filter(|r| r.id == h) {
                row.draft = value.clone();
            }
        }
        for rows in c.saved_lists.values_mut() {
            if let Some(row) = rows.iter_mut().find(|r| r.id == h) {
                row.draft = value.clone();
            }
        }
        (c.filtered_positions.get(&h).copied(), value)
    });
    let Some(i) = pos else { return };
    for rows in [g.get_rows(), g.get_recent()] {
        if i >= rows.row_count() {
            continue;
        }
        if let Some(mut row) = rows.row_data(i).filter(|r| r.id == h && r.draft != value) {
            row.draft = value.clone();
            rows.set_row_data(i, row);
        }
    }
}

pub(super) fn incoming(ui: &MainWindow, h: i32, text: String) {
    let changed = CACHE.with_borrow_mut(|c| {
        if c.draft_waiting.contains_key(&h) || c.draft_dirty == Some(h) {
            return false;
        }
        if text.is_empty() {
            return c.drafts.remove(&h).is_some();
        }
        if c.drafts.get(&h).is_some_and(|s| s.as_str() == text) {
            return false;
        }
        c.drafts.insert(h, text.into());
        true
    });
    if !changed {
        return;
    }
    let g = ui.global::<Telegram>();
    publish(&g, h);
    if g.get_selected() == h && ui.global::<Pick>().get_edit_key().is_empty() {
        g.set_draft(saved(h));
    }
}

pub(super) fn flush() {
    let pending = CACHE.with_borrow_mut(|c| {
        let h = c.draft_dirty.take()?;
        c.draft_timer.stop();
        let seq = c.draft_serial;
        c.draft_waiting.insert(h, seq);
        Some((
            h,
            seq,
            c.drafts
                .get(&h)
                .map(ToString::to_string)
                .unwrap_or_default(),
        ))
    });
    if let Some((h, seq, text)) = pending {
        let sent = PIPE.with_borrow(|p| {
            p.as_ref()
                .and_then(std::rc::Weak::upgrade)
                .is_some_and(|pipe| pipe.borrow().send(Command::SaveDraft(h, seq, text)))
        });
        if !sent {
            CACHE.with_borrow_mut(|c| c.draft_dirty = Some(h));
        }
    }
}

pub(super) fn result(g: &Telegram, h: i32, seq: u64, ok: bool) {
    let latest = CACHE.with_borrow_mut(|c| {
        if c.draft_waiting.get(&h) != Some(&seq) {
            return false;
        }
        if ok {
            c.draft_waiting.remove(&h);
        }
        true
    });
    if latest && !ok {
        g.invoke_show_notice("Черновик сохранён только в этом клиенте".into());
    }
}

pub(super) fn local(g: &Telegram, h: i32, text: SharedString) {
    if h <= 0 || text == saved(h) {
        return;
    }
    if CACHE.with_borrow(|c| c.draft_dirty.is_some_and(|id| id != h)) {
        flush();
    }
    CACHE.with_borrow_mut(|c| {
        c.draft_serial = c.draft_serial.wrapping_add(1);
        c.draft_dirty = Some(h);
        if text.is_empty() {
            c.drafts.remove(&h);
        } else {
            c.drafts.insert(h, text);
        }
        c.draft_timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(650),
            flush,
        );
    });
    publish(g, h);
}

pub(super) fn sent(g: &Telegram, h: i32) {
    CACHE.with_borrow_mut(|c| {
        if c.draft_dirty == Some(h) {
            c.draft_timer.stop();
            c.draft_dirty = None;
        }
        c.draft_waiting.remove(&h);
        c.drafts.remove(&h);
    });
    publish(g, h);
}

pub(super) fn bind(ui: &MainWindow) {
    let d = ui.global::<crate::Dock>();
    let weak = ui.as_weak();
    d.on_draft_edited(move |text| {
        if let Some(ui) = weak.upgrade() {
            let g = ui.global::<Telegram>();
            if g.get_ready() && ui.global::<Pick>().get_edit_key().is_empty() {
                local(&g, g.get_selected(), text);
            }
        }
    });
    let weak = ui.as_weak();
    d.on_saved_draft(move || {
        weak.upgrade()
            .map(|ui| saved(ui.global::<Telegram>().get_selected()))
            .unwrap_or_default()
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn list_preview_keeps_the_multiline_original() {
        let draft = SharedString::from("  🦀\n  текст   ");
        assert_eq!(preview(Some(&draft)).as_str(), "🦀 текст");
        assert_eq!(draft.as_str(), "  🦀\n  текст   ");
        assert!(preview(Some(&SharedString::from("🦀".repeat(200)))).ends_with('…'));
    }
}
