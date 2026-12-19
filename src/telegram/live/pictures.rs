//! Reverse subscriptions to avatar and dialog-list tile images. A model can
//! change while a file is being decoded, so validate the key again at delivery.
use super::*;
type Index = HashMap<i64, Vec<usize>>;
#[derive(Default)]
pub(super) struct Subscriptions {
    source: Index,
    visible: Index,
    contacts: Index,
    calls: Index,
    gifts: Index,
    gift_tiles: HashMap<String, Vec<usize>>,
    gift_dates: std::collections::BTreeSet<(i32, i32)>,
}
fn index(rows: impl Iterator<Item = ListItem>) -> Index {
    let mut index = Index::new();
    for (i, row) in rows.enumerate() {
        let photo = row.peer_badge.parse::<i64>().unwrap_or_default();
        let tile = i64::from(row.tile_id);
        if photo > 0 {
            index.entry(photo).or_default().push(i)
        }
        if tile > 0 && tile != photo {
            index.entry(tile).or_default().push(i)
        }
    }
    index
}
pub(super) fn replace(
    p: &mut Subscriptions,
    at: usize,
    visible: Option<usize>,
    old: &ListItem,
    new: &ListItem,
) -> bool {
    if old.peer_badge == new.peer_badge && old.tile_id == new.tile_id {
        return false;
    }
    fn update(index: &mut Index, i: usize, old: &ListItem, new: &ListItem) {
        let keys = |r: &ListItem| {
            [
                r.peer_badge.parse::<i64>().unwrap_or_default(),
                i64::from(r.tile_id),
            ]
        };
        for id in keys(old) {
            if let Some(slots) = index.get_mut(&id) {
                slots.retain(|n| *n != i);
                if slots.is_empty() {
                    index.remove(&id);
                }
            }
        }
        let [a, b] = keys(new);
        if a > 0 {
            index.entry(a).or_default().push(i)
        }
        if b > 0 && a != b {
            index.entry(b).or_default().push(i)
        }
    }
    update(&mut p.source, at, old, new);
    if let Some(i) = visible {
        update(&mut p.visible, i, old, new)
    }
    true
}
pub(super) fn dialogs(g: &Telegram) {
    let current = index(g.get_rows().iter());
    CACHE.with_borrow_mut(|c| {
        c.pictures.visible = current;
        c.pictures.source = index(c.rows.iter().cloned());
    })
}
pub(super) fn contacts(g: &Telegram) {
    g.set_directory_revision(g.get_directory_revision().wrapping_add(1));
    let current = index(g.get_contacts().iter());
    CACHE.with_borrow_mut(|c| c.pictures.contacts = current)
}
pub(super) fn calls(g: &Telegram) {
    g.set_directory_revision(g.get_directory_revision().wrapping_add(1));
    let current = index(g.get_calls().iter());
    CACHE.with_borrow_mut(|c| c.pictures.calls = current)
}
pub(super) fn reset_gifts() {
    CACHE.with_borrow_mut(|c| {
        c.pictures.gifts.clear();
        c.pictures.gift_tiles.clear();
        c.pictures.gift_dates.clear();
    });
}
pub(super) fn append_gifts(start: usize, page: &[crate::Tile]) {
    CACHE.with_borrow_mut(|c| {
        for (i, entry) in page.iter().enumerate() {
            if let Ok(index) = i32::try_from(start + i) {
                c.pictures.gift_dates.insert((entry.date, index));
            }
            if !entry.key.is_empty() && entry.key != "0" {
                c.pictures.gift_tiles.entry(entry.key.to_string()).or_default().push(start+i);
            }
            if let Ok(key) = entry.sender.parse::<i64>() {
                if key > 0 { c.pictures.gifts.entry(key).or_default().push(start+i); }
            }
        }
    });
}
/// A lightweight, stable order of row indices rather than cloned pictures.
pub(super) fn gift_order() -> Vec<i32> {
    CACHE.with_borrow(|c| c.pictures.gift_dates.iter().map(|&(_, i)| i).collect())
}
pub(super) fn gift_tiles(key: &str) -> Vec<usize> {
    CACHE.with_borrow(|c| c.pictures.gift_tiles.get(key).cloned().unwrap_or_default())
}
pub(super) fn retarget_gift_art(old: &str, new: &str) -> Vec<usize> {
    CACHE.with_borrow_mut(|c| {
        let slots = c.pictures.gift_tiles.remove(old).unwrap_or_default();
        if !slots.is_empty() && new != "0" {
            c.pictures.gift_tiles.entry(new.to_owned()).or_default().extend(&slots);
        }
        slots
    })
}
pub(super) fn switch(c: &mut Cache, list: i32) {
    if matches!(c.list_index, 0 | -1) {
        // A saved list owns metadata only, never a second image cache.
        for r in &mut c.rows {
            r.photo = Default::default();
            r.tile = Default::default();
        }
        c.saved_lists
            .insert(c.list_index, std::mem::take(&mut c.rows));
    }
    c.rows = c.saved_lists.remove(&list).unwrap_or_default();
    for r in &mut c.rows {
        r.photo = r
            .peer_badge
            .parse()
            .ok()
            .and_then(|id: i64| c.photos.get(&id).cloned())
            .unwrap_or_default();
        r.tile = c
            .photos
            .get(&i64::from(r.tile_id))
            .cloned()
            .unwrap_or_default();
    }
    c.list_index = list;
}
pub(super) fn publish(ui: &MainWindow, id: i64, pixels: Option<Image>) {
    let g = ui.global::<Telegram>();
    let key = id.to_string();
    let loaded = pixels.is_some();
    let image = pixels.unwrap_or_default();
    let apply = |r: &mut ListItem| {
        let tile = i64::from(r.tile_id) == id;
        let photo = r.peer_badge == key.as_str();
        if tile {
            r.tile = image.clone();
        }
        if photo {
            r.photo = image.clone();
        }
        photo || tile
    };
    let (me, rows, contacts, calls, gifts, messages) = CACHE.with_borrow_mut(|c| {
        if loaded {
            c.photos.insert(id, image.clone());
        } else {
            c.photos.remove(&id);
        }
        let indices = |map: &Index| map.get(&id).cloned().unwrap_or_default();
        let p = &c.pictures;
        for i in p.source.get(&id).into_iter().flatten() {
            if let Some(row) = c.rows.get_mut(*i) {
                apply(row);
            }
        }
        (
            c.me == id,
            indices(&p.visible),
            indices(&p.contacts),
            indices(&p.calls),
            indices(&p.gifts),
            c.portrait_rows
                .get(&(id as i32))
                .cloned()
                .unwrap_or_default(),
        )
    });
    // The current account and current conversation each keep a single portrait.
    if loaded && me {
        g.set_my_photo(image.clone())
    }
    let recent = g.get_recent();
    for (model, slots, dialog) in [
        (g.get_rows(), rows, true),
        (recent.clone(), (0..recent.row_count()).collect(), false),
        (g.get_contacts(), contacts, false),
        (g.get_calls(), calls, false),
    ] {
        for i in slots {
            let Some(mut row) = model.row_data(i) else {
                continue;
            };
            if !apply(&mut row) {
                continue;
            }
            if loaded && dialog && row.id == g.get_selected() && row.peer_badge == key.as_str() {
                g.set_photo(image.clone())
            }
            model.set_row_data(i, row);
        }
    }
    let entries = ui.global::<crate::Vault>().get_gifts();
    for i in gifts {
        if let Some(mut row) = entries.row_data(i).filter(|r| r.sender == key.as_str()) {
            row.portrait = image.clone();
            entries.set_row_data(i, row);
        }
    }
    let model = g.get_messages();
    for i in messages {
        if let Some(mut row) = model.row_data(i).filter(|m| i64::from(m.portrait_id) == id) {
            row.portrait = image.clone();
            model.set_row_data(i, row);
        }
    }
}
