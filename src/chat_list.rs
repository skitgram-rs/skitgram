//! Session-only chat list. Selection and order use IDs, never filtered row positions.
use crate::demo_data::{filter_items, DemoListItem};
use std::collections::HashSet;

#[derive(Default)]
pub struct ChatList {
    pub rows: Vec<DemoListItem>,
    pub selected: HashSet<i32>,
    pins: Vec<i32>,
}

impl ChatList {
    pub fn new(rows: Vec<DemoListItem>) -> Self {
        Self {
            rows,
            pins: vec![1, -1, 3],
            ..Default::default()
        }
    }

    pub fn pinned(&self, id: i32) -> bool {
        self.pins.contains(&id)
    }

    pub fn visible(&self, archive: bool, query: &str, category: i32) -> Vec<DemoListItem> {
        let mut rows = filter_items(
            &self.rows,
            query,
            (category != 0).then_some(category),
            Some(archive),
        );
        rows.sort_by_key(|row| {
            self.pins
                .iter()
                .position(|&id| id == row.id)
                .unwrap_or(usize::MAX)
        });
        rows
    }

    pub fn toggle(&mut self, id: i32, archive: bool) {
        if self
            .rows
            .iter()
            .any(|r| r.id == id && r.archived == archive)
            && !self.selected.remove(&id)
        {
            self.selected.insert(id);
        }
    }

    pub fn reorder(&mut self, id: i32, delta: i32) {
        if let Some(from) = self.pins.iter().position(|&pin| pin == id) {
            let to = (from as i32 + delta).clamp(0, self.pins.len() as i32 - 1);
            self.pins.remove(from);
            self.pins.insert(to as usize, id);
        }
    }

    pub fn mark_read(&mut self, archive: bool) {
        for row in &mut self.rows {
            if row.archived == archive
                && (self.selected.is_empty() || self.selected.contains(&row.id))
            {
                row.unread_count.clear();
            }
        }
        self.selected.clear();
    }

    pub fn move_selected(&mut self, archive: bool) {
        for row in &mut self.rows {
            if self.selected.contains(&row.id) {
                row.archived = archive;
            }
        }
        self.pins.retain(|id| !self.selected.contains(id));
        self.selected.clear();
    }

    pub fn delete_selected(&mut self) -> HashSet<i32> {
        let ids = std::mem::take(&mut self.selected);
        self.rows.retain(|r| !ids.contains(&r.id));
        self.pins.retain(|id| !ids.contains(id));
        ids
    }

    pub fn unread(&self) -> u32 {
        self.rows
            .iter()
            .filter(|r| !r.archived)
            .map(|r| r.unread_count.parse::<u32>().unwrap_or_default())
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn list() -> ChatList {
        ChatList::new(crate::demo_data::chats())
    }

    #[test]
    fn reorder_clamps_to_pins_and_preserves_selection() {
        let mut c = list();
        c.toggle(3, false);
        c.reorder(3, -20);
        assert_eq!(c.visible(false, "", 0)[0].id, 3);
        assert!(c.selected.contains(&3));
        c.reorder(2, -2);
        assert!(!c.pinned(2));
    }

    #[test]
    fn archive_restore_and_read_are_scoped() {
        let mut c = list();
        c.toggle(1, false);
        c.move_selected(true);
        assert!(!c.pinned(1));
        assert_eq!(c.visible(true, "Rustaceans", 0).len(), 1);
        c.mark_read(false);
        assert_eq!(c.unread(), 0);
        c.toggle(1, true);
        c.move_selected(false);
        assert_eq!(c.unread(), 3);
    }

    #[test]
    fn read_selected_leaves_others_unread() {
        let mut c = list();
        let before = c.unread();
        c.toggle(1, false);
        c.mark_read(false);
        assert_eq!(c.unread(), before - 3);
        assert!(c.selected.is_empty());
    }

    #[test]
    fn deletion_respects_deselection_and_archive_boundary() {
        let mut c = list();
        for id in [1, 1, 3, 5, 2] {
            c.toggle(id, false);
        }
        assert_eq!(c.delete_selected(), HashSet::from([2, 3]));
        assert!(c.pinned(1) && !c.pinned(3));
        assert_eq!(c.visible(true, "", 0).len(), 1);
    }
}
