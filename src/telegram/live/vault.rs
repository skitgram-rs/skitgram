use super::*;
use crate::{Album, Entry, GalleryNoticeKind, PresenceSubtitleKind, PresenceSubtitleView, Shelf, Tile, Vault, VaultSearchState};
#[derive(Clone, Debug)]
struct ShelfWindow {
    epoch: i32,
    generation: i32,
    kind: i32,
    rows: std::ops::Range<usize>,
    by_file: std::collections::HashMap<i64, Vec<usize>>,
}
impl ShelfWindow {
    fn current(&self, v: &Vault) -> bool {
        self.epoch == v.get_epoch() && self.generation == v.get_shelf_generation() && self.kind == v.get_shelf()
    }
}
thread_local! {
    static SHELF_WINDOW: std::cell::RefCell<Option<ShelfWindow>> = const { std::cell::RefCell::new(None) };
}

fn band(first: usize, screen: usize, total: usize) -> std::ops::Range<usize> {
    let first=first.min(total);
    let screen=screen.max(1);
    let before=screen.min(gallery::SHELF_THUMB_LIMIT/4);
    let lo=first.saturating_sub(before);
    let hi=first.saturating_add(screen.saturating_mul(3))
        .min(lo.saturating_add(gallery::SHELF_THUMB_LIMIT)).min(total);
    lo..hi
}

fn detach(v: &Vault, old: &ShelfWindow, keep: std::ops::Range<usize>) {
    if !old.current(v) { return; }
    for i in old.rows.clone().filter(|i| !keep.contains(i)) {
        if old.kind == 6 {
            let model=v.get_entries();
            if let Some(mut row)=model.row_data(i).filter(|r| r.pic.size().width!=0) {
                row.pic=Image::default();
                model.set_row_data(i,row);
            }
        } else {
            let model=v.get_media();
            if let Some(mut row)=model.row_data(i).filter(|r| r.pic.size().width!=0) {
                row.pic=Image::default();
                model.set_row_data(i,row);
            }
        }
    }
}

#[test]
fn shelf_window_refills_in_screens_within_budget() {
    assert_eq!(band(0,12,100),0..36);
    assert_eq!(band(12,12,100),0..48);
    assert_eq!(band(56,12,62),44..62);
    let extreme=band(650,300,1000);
    assert!(extreme.contains(&650));
    assert_eq!(extreme.len(),gallery::SHELF_THUMB_LIMIT);
}

pub(super) fn clear_band(v: &Vault) {
    #[cfg(target_os = "android")]
    v.set_media_pending_keys(Default::default());
    if let Some(old)=SHELF_WINDOW.with_borrow_mut(Option::take) {
        detach(v,&old,0..0);
    }
}

// Quantized viewport reports list row indices, not every pointer coordinate.
// Keep one screen behind and up to three ahead; updates only touch the old
// and new band. Page append retains both existing rows and their anchor.
pub(super) fn request_band(v: &Vault, arg: &str) -> Option<String> {
    let mut parts=arg.split(':');
    let generation=parts.next()?.parse::<i32>().ok()?;
    let first=parts.next()?.parse::<usize>().ok()?;
    let screen=parts.next()?.parse::<usize>().ok()?;
    let kind=v.get_shelf();
    if generation!=v.get_shelf_generation() || !matches!(kind,0|5|6) { return None; }
    let entries=v.get_entries();
    let media=v.get_media();
    let count=if kind==6 {entries.row_count()} else {media.row_count()};
    let rows=band(first,screen,count);
    let mut by_file = std::collections::HashMap::<i64, Vec<usize>>::new();
    let mut ids = Vec::new();
    let mid = first.clamp(rows.start, rows.end);
    for i in (mid..rows.end).chain(rows.start..mid) {
        let id = if kind == 6 {
            entries.row_data(i).and_then(|r| r.pic_key.parse::<i64>().ok())
        } else {
            media.row_data(i).and_then(|r| r.key.parse::<i64>().ok())
        };
        if let Some(id) = id.filter(|id| *id > 0) {
            let slots = by_file.entry(id).or_default();
            if slots.is_empty() { ids.push(id.to_string()); }
            slots.push(i);
        }
    }
    let next = ShelfWindow { epoch: v.get_epoch(), generation, kind, rows: rows.clone(), by_file };
    let old = SHELF_WINDOW.with_borrow_mut(|current| current.replace(next));
    if let Some(old) = old { detach(v, &old, rows); }
    Some(format!("{generation}:{}",ids.join(",")))
}

// Gate against the live profile/query before converting an opaque ID into a
// display key. This projection never mutates attachment models or pixels.
#[cfg(target_os = "android")]
pub(super) fn shelf_pending(ui: &MainWindow, pending: gallery::ShelfPending) {
    let v = ui.global::<Vault>();
    let current = SHELF_WINDOW.with_borrow(|band| band.as_ref().is_some_and(|w| {
        w.current(&v) && pending.matches(w.epoch, w.generation, w.kind)
    }));
    if !current { return; }
    if pending.keys[0] <= 0 {
        v.set_media_pending_keys(Default::default());
    } else {
        let keys = pending.keys.into_iter().take_while(|id| *id > 0)
            .map(|id| SharedString::from(id.to_string())).collect::<Vec<_>>();
        v.set_media_pending_keys(ModelRc::new(VecModel::from(keys)));
    }
}

pub(super) fn shelf_image(ui: &MainWindow, epoch:i32, generation:u64, id:i64, img:image::RgbaImage) {
    let v=ui.global::<Vault>();
    // Release the borrow before notifying the Slint model. Clone only the
    // handful of indices for this file, never the whole thumbnail window.
    let hit = SHELF_WINDOW.with_borrow(|band| {
        let w = band.as_ref().filter(|w| w.current(&v) && w.epoch == epoch
            && w.generation as u64 == generation)?;
        Some((w.kind, w.by_file.get(&id)?.clone()))
    });
    let Some((kind, slots)) = hit else { return };
    if img.as_raw().len()>gallery::SHELF_THUMB_BUDGET/gallery::SHELF_THUMB_LIMIT {return;}
    let key=id.to_string();
    let pic=|| Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(img.as_raw(),img.width(),img.height()));
    if kind==6 {
        let model=v.get_entries();
        let mut shared=None;
        for i in slots {
            if let Some(mut row)=model.row_data(i).filter(|r|r.pic_key.as_str()==key.as_str()) {
                row.pic=shared.get_or_insert_with(&pic).clone();
                model.set_row_data(i,row);
            }
        }
    } else {
        let model=v.get_media();
        let mut shared=None;
        for i in slots {
            if let Some(mut row)=model.row_data(i).filter(|r|r.key.as_str()==key.as_str()) {
                row.pic=shared.get_or_insert_with(&pic).clone();
                model.set_row_data(i,row);
            }
        }
    }
}

// These three models only append within a profile epoch. Files can occur
// on multiple pages and in several grids. Keep row indices, never images.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Grid { Photos, Stories, Archive }

#[derive(Default)]
struct TileLocations(std::collections::HashMap<i64, Vec<(Grid, usize)>>);
impl TileLocations {
    fn append(&mut self, grid: Grid, start: usize, rows: &[Tile]) {
        for (i, tile) in rows.iter().enumerate() {
            if let Some(id) = tile.key.parse::<i64>().ok().filter(|id| *id > 0) {
                self.0.entry(id).or_default().push((grid, start + i));
            }
        }
    }
}
thread_local! {
    static TILE_LOCATIONS: std::cell::RefCell<TileLocations> = Default::default();
}

pub(super) fn reset(v: &Vault) {
    TILE_LOCATIONS.with_borrow_mut(|locations| locations.0.clear());
    #[cfg(target_os = "android")]
    v.set_media_pending_keys(Default::default());
    SHELF_WINDOW.with_borrow_mut(|window| *window=None);
    CACHE.with_borrow_mut(|c| c.gallery_images.clear());
    v.set_epoch(v.get_epoch().wrapping_add(1));
    v.set_panel(0);
    v.set_has_user(false);
    v.set_has_full(false);
    v.set_waiting_channel(false);
    v.set_large(false);
    v.set_premium(false);
    v.set_muted(false);
    v.set_silent(false);
    v.set_previews(true);
    v.set_themed(false);
    v.set_symbol(Default::default());
    v.set_symbol_key(Default::default());
    v.set_logo(Default::default());
    v.set_logo_key(Default::default());
    v.set_last_post(Default::default());
    v.set_post_time(Default::default());
    v.set_channel_presence(Default::default());
    v.set_badge(Default::default());
    v.set_badge_key(Default::default());
    v.set_top(slint::Color::from_rgb_u8(62, 125, 155));
    v.set_bottom(slint::Color::from_rgb_u8(46, 79, 126));
    v.set_phone(Default::default());
    v.set_handle(Default::default());
    v.set_bio(Default::default());
    v.set_birthday(Default::default());
    v.set_profile_presence(Default::default());
    v.set_song(Default::default());
    v.set_channel(Default::default());
    v.set_results(Default::default());
    v.set_search_serial(0);
    v.set_search_state(VaultSearchState::Idle);
    v.set_photos(Default::default());
    v.set_stories(Default::default());
    v.set_gifts(Default::default());
    v.set_archive(Default::default());
    v.set_albums(Default::default());
    v.set_gift_count(0);
    v.set_more_photos(false);
    v.set_more_gifts(false);
    v.set_gift_page(0);
    v.set_media_page(0);
    pictures::reset_gifts();
    v.set_more_stories(false);
    v.set_more_archive(false);
    v.set_loaded_stories(false);
    v.set_loaded_archive(false);
    v.set_loaded_gifts(false);
    v.set_shelves(Default::default());
    v.set_media(Default::default());
    v.set_entries(Default::default());
    v.set_shelf(-1);
    v.set_shelf_generation(0);
    v.set_loaded_media(false);
    v.set_more_media(false);
    v.set_notice(GalleryNoticeKind::None);
}
pub(super) fn image(ui: &MainWindow, e: i32, id: i64, img: image::RgbaImage) {
    let v = ui.global::<Vault>();
    if v.get_epoch() != e {
        return;
    }
    let pic = Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        img.as_raw(),
        img.width(),
        img.height(),
    ));
    let key = id.to_string();
    // The status badge can finish before getReceivedGifts supplies the grid.
    remember(&key, &pic);
    if v.get_symbol_key() == key.as_str() {
        v.set_symbol(pic.clone());
    }
    if v.get_logo_key() == key.as_str() {
        v.set_logo(pic.clone());
    }
    if v.get_badge_key() == key.as_str() {
        v.set_badge(pic.clone())
    }
    let slots = TILE_LOCATIONS.with_borrow(|locations| locations.0.get(&id).cloned());
    for (grid, i) in slots.into_iter().flatten() {
        let model = match grid {
            Grid::Photos => v.get_photos(),
            Grid::Stories => v.get_stories(),
            Grid::Archive => v.get_archive(),
        };
        apply_image(&model, i, &key, &pic);
    }
    let gifts = v.get_gifts();
    for i in pictures::gift_tiles(&key) {
        if let Some(mut tile) = gifts.row_data(i).filter(|r| r.key == key.as_str()) {
            tile.pic = pic.clone();
            gifts.set_row_data(i, tile);
        }
    }

}
fn remember(key: &str, image: &Image) {
    CACHE.with_borrow_mut(|c| {
        c.gallery_images.insert(key.to_owned(), image.clone());
    });
}
fn pic(key: &str) -> Image {
    CACHE.with_borrow(|c| c.gallery_images.get(key).cloned().unwrap_or_default())
}
fn apply_image(m: &ModelRc<Tile>, i: usize, key: &str, image: &Image) {
    if let Some(mut row) = m.row_data(i).filter(|r| r.key == key) {
        row.pic = image.clone();
        m.set_row_data(i, row);
    }
}
#[test]
fn shared_gift_thumbnail_in_either_order() {
    let img = Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::new(3, 3));
    let row = |key: &str| Tile {
        key: key.into(),
        pic: pic(key),
        ..Default::default()
    };
    remember("41", &img);
    assert_eq!(row("41").pic.size().width, 3);
    let list = ModelRc::new(VecModel::from(vec![row("42"), row("43"), row("42")]));
    let mut index = TileLocations::default();
    index.append(Grid::Stories, 0, &[row("42"), row("43")]);
    index.append(Grid::Stories, 2, &[row("42")]);
    index.append(Grid::Archive, 3, &[row("42"), row("0")]);
    assert_eq!(index.0.len(), 2);
    assert_eq!(index.0[&42], [(Grid::Stories, 0), (Grid::Stories, 2), (Grid::Archive, 3)]);
    for &(grid, i) in &index.0[&42] {
        if grid == Grid::Stories { apply_image(&list, i, "42", &img); }
    }
    apply_image(&list, 1, "42", &img); // stale slot must be ignored
    assert_eq!(
        list.iter().map(|t| t.pic.size().width).collect::<Vec<_>>(),
        [3, 0, 3]
    );
}
// Keep the Slint model (and its existing delegates) alive between pages.
// The initial empty array comes from Slint and need not be a VecModel.
fn append_page<T: Clone + 'static>(
    current: ModelRc<T>,
    page: Vec<T>,
    replace: impl FnOnce(ModelRc<T>),
) {
    if page.is_empty() {
        return;
    }
    if let Some(model) = current.as_any().downcast_ref::<VecModel<T>>() {
        model.extend(page);
    } else {
        replace(ModelRc::new(VecModel::from(
            current.iter().chain(page).collect::<Vec<_>>(),
        )));
    }
}

#[test]
fn shelf_updates_keep_previous_rows_and_model() {
    let mut list = ModelRc::<i32>::default();
    append_page(list.clone(), vec![1, 2], |m| list = m);
    let original = list.clone();
    for page in [vec![], vec![3], vec![4, 5]] {
        append_page(list.clone(), page, |_| panic!("rebuilt shelf"));
    }
    assert_eq!(original.iter().collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
}

pub(super) fn begin_search(
    v: &Vault,
    query: &str,
    dispatch: impl FnOnce(GallerySearchTicket, String) -> bool,
) {
    if v.get_panel() != 2 || query.trim().is_empty() {
        return;
    }
    let ticket = GallerySearchTicket {
        epoch: v.get_epoch(),
        serial: v.get_search_serial().wrapping_add(1),
    };
    if !dispatch(ticket, query.to_owned()) {
        return;
    }
    v.set_search_serial(ticket.serial);
    v.set_results(Default::default());
    if v.get_notice() == GalleryNoticeKind::SearchFailed {
        v.set_notice(GalleryNoticeKind::None);
    }
    v.set_search_state(VaultSearchState::Pending);
}

pub(super) fn finish_search(v: &Vault, ticket: GallerySearchTicket, outcome: GallerySearchOutcome) {
    // An older request can complete after a retry, close, or account switch.
    if v.get_epoch() != ticket.epoch || v.get_search_serial() != ticket.serial
        || v.get_panel() != 2 || v.get_search_state() != VaultSearchState::Pending
    {
        return;
    }
    match outcome {
        GallerySearchOutcome::Results(result) => {
            // Nonempty content remains opaque even if it looks like a status label.
            let phase = if result.is_empty() { VaultSearchState::Empty } else { VaultSearchState::Results };
            v.set_results(result.into());
            v.set_search_state(phase);
        }
        GallerySearchOutcome::Failed => {
            v.set_search_state(VaultSearchState::Failed);
            v.set_notice(GalleryNoticeKind::SearchFailed);
        }
    }
}

fn set_gallery_failure(v: &Vault, operation: Option<&str>) {
    // A failed first page is still an answer: stop the placeholders.
    if let Some(k @ ("archive" | "stories" | "gifts")) = operation {
        mark_loaded(v, k);
    }
    v.set_notice(match operation {
        Some("created") => GalleryNoticeKind::AlbumCreateFailed,
        Some("muted") => GalleryNoticeKind::NotificationUpdateFailed,
        Some("archive") => GalleryNoticeKind::ArchiveUnavailable,
        Some("saved") => GalleryNoticeKind::SavedShelvesUnavailable,
        Some("stories") => GalleryNoticeKind::PostsUnavailable,
        _ => GalleryNoticeKind::GiftsUnavailable,
    });
}

pub(super) fn receive(
    ui: &MainWindow,
    e: i32,
    k: &str,
    data: Value,
    profile_presence: Option<PresenceSubtitleView>,
) {
    let v = ui.global::<Vault>();
    if v.get_epoch() != e {
        return;
    }
    let text = |x: &Value| slint::SharedString::from(x.as_str().unwrap_or_default());

    let backdrop = |b: &Value| {
        if b["center_color"].is_number() && b["edge_color"].is_number() {
            let color = |k: &str| {
                slint::Color::from_argb_encoded(
                    0xff000000 | b[k].as_u64().unwrap_or_default() as u32,
                )
            };
            v.set_top(color("center_color"));
            v.set_bottom(color("edge_color"));
            v.set_ink(color("symbol_color"));
            v.set_themed(true);
        }
    };
    match k {
        "backdrop" => backdrop(&data),
        "user" => {
            v.set_has_user(true);
            v.set_premium(data["premium"] == true);
            v.set_profile_presence(profile_presence.unwrap_or_default());
            if let Some(h) = data["username"].as_str() {
                v.set_handle(format!("@{h}").into())
            }
            if let Some(p) = data["phone"].as_str().filter(|s| !s.is_empty()) {
                v.set_phone(format!("+{p}").into())
            }
            if let Some(colors) = data["palette"]
                .as_array()
                .filter(|a| !a.is_empty())
                .or_else(|| data["colors"].as_array().filter(|a| !a.is_empty()))
            {
                let color = |x: &Value| {
                    slint::Color::from_argb_encoded(
                        0xff000000 | x.as_u64().unwrap_or_default() as u32,
                    )
                };
                v.set_top(color(&colors[0]));
                v.set_bottom(color(colors.last().unwrap()));
                if data["palette"].is_array() {
                    v.set_themed(true);
                    v.set_ink(slint::Color::from_rgb_u8(0, 0, 0));
                }
            }
            backdrop(&data["backdrop"]);
        }
        "full" => {
            v.set_waiting_channel(data["has_channel"] == true && v.get_channel().is_empty());
            v.set_has_full(true);
            v.set_bio(text(&data["bio"]));
            v.set_birthday(text(&data["birthday"]));
            v.set_song(text(&data["song"]));
        }
        "chat" => {
            v.set_muted(data[0] == true);
            v.set_silent(data[1] == true);
            v.set_previews(data[2] != false);
        }
        "personal" => {
            v.set_waiting_channel(false);
            v.set_channel(text(&data[0]));
            v.set_last_post(text(&data[1]));
            v.set_post_time(time_label(data[2].as_i64().unwrap_or_default(), false).into());
            v.set_logo_key(data[3].to_string().into());
            v.set_logo(pic(&data[3].to_string()));
        }
        "members" => {
            // supergroupFullInfo reserves zero for an unknown count (unlike basicGroup).
            let members = presence::known_count(&data, false);
            v.set_channel_presence(PresenceSubtitleView {
                kind: PresenceSubtitleKind::Channel,
                has_members: members.is_some(),
                members: members.unwrap_or_default(),
                ..Default::default()
            });
        }
        "model" | "symbol" if data != 0 => {
            let key = data.to_string();
            if k == "model" && v.get_badge_key() != key.as_str() {
                v.set_badge_key(key.clone().into());
                v.set_badge(pic(&key));
            }
            if k == "symbol" && v.get_symbol_key() != key.as_str() {
                v.set_symbol_key(key.clone().into());
                v.set_symbol(pic(&key));
            }
        }
        "gift-art" => {
            let key = data[1].to_string();
            let gifts = v.get_gifts();
            let old = data[0].as_str().unwrap_or_default();
            for i in pictures::retarget_gift_art(old, &key) {
                if let Some(mut tile) = gifts.row_data(i).filter(|r| r.key == old) {
                    tile.key = key.clone().into();
                    tile.pic = pic(&key);
                    gifts.set_row_data(i, tile);
                }
            }
        }
        "albums" => v.set_albums(ModelRc::new(VecModel::from(
            data.as_array()
                .into_iter()
                .flatten()
                .map(|a| Album {
                    title: text(&a[1]),
                    key: format!(",{},", a[0]).into(),
                })
                .collect::<Vec<_>>(),
        ))),
        "done" => {
            v.set_panel(0);
            v.set_notice(GalleryNoticeKind::AlbumCreated);
        }
        "error" => set_gallery_failure(&v, data.as_str()),
        "shelves-ready" => v.set_shelves(ModelRc::new(VecModel::from(pending_shelves()))),
        "count" => {
            let (kind, n) = (data[0].as_i64().unwrap_or(-1) as i32, data[1].as_i64().unwrap_or_default());
            if !(0..=6).contains(&kind) {
                return;
            }
            let current = v.get_shelves();
            if let Some(old) = current.iter().find(|s| s.kind == kind) {
                if n>0 && old.count == n.min(i32::MAX as i64) as i32 { return; }
            } else if n == 0 { return; }
            if n==0 && v.get_shelf()==kind {
                v.set_shelf(-1);
            }
            let mut shelves = current
                .iter()
                .filter(|s| s.kind != kind)
                .collect::<Vec<_>>();
            if n > 0 {
                shelves.push(Shelf {
                    kind,
                    label: SHELF_NAMES[kind as usize].into(),
                    count: n.min(i32::MAX as i64) as i32,
                });
            }
            shelves.sort_by_key(|s| s.kind);
            v.set_shelves(ModelRc::new(VecModel::from(shelves)));
        }
        "shelf" => {
            // A late page of a shelf the user has already left is dropped.
            if data["kind"].as_i64() != Some(v.get_shelf() as i64)
                || data["generation"].as_i64() != Some(v.get_shelf_generation() as i64)
            {
                return;
            }
            if data["failed"] == true {
                v.set_notice(GalleryNoticeKind::ShelfLoadFailed);
            }
            let items = data["items"].as_array().map(Vec::as_slice).unwrap_or_default();
            if matches!(v.get_shelf(), 0 | 5) {
                let mut rows = Vec::with_capacity(items.len());
                for item in items {
                    let key = item["key"].as_str().unwrap_or_default();
                    rows.push(Tile {
                        key: key.into(),
                        pic: Image::default(),
                        date: item["date"].as_i64().unwrap_or_default() as i32,
                        video: item["video"] == true,
                        message: text(&item["msg"]),
                        chat: text(&item["chat"]),
                        kind: item["kind"].as_i64().unwrap_or_default() as i32,
                        ratio: item["ratio"].as_i64().unwrap_or_default() as i32,
                        title: text(&item["title"]),
                        exportable: item["save"] == true,
                        outgoing: item["outgoing"] == true,
                        ..Default::default()
                    });
                }
                append_page(v.get_media(), rows, |model| v.set_media(model));
            } else {
                let mut rows = Vec::with_capacity(items.len());
                for item in items {
                    let key = item["key"].as_str().unwrap_or_default();
                    let pic_key = item["pic"].as_str().unwrap_or_default();
                    rows.push(Entry {
                        key: key.into(),
                        title: text(&item["title"]),
                        detail: text(&item["detail"]),
                        pic: Image::default(),
                        pic_key: pic_key.into(),
                        chat: text(&item["chat"]),
                        message: text(&item["message"]),
                        kind: item["kind"].as_i64().unwrap_or_default() as i32,
                    });
                }
                append_page(v.get_entries(), rows, |model| v.set_entries(model));
            }
            if let Some(more) = data["more"].as_bool() {
                v.set_more_media(more);
                v.set_loaded_media(true);
                v.set_media_page(v.get_media_page().wrapping_add(1));
            }
        }
        "stories" | "archive" | "photos" | "gifts" => {
            let current = match k {
                "stories" => v.get_stories(),
                "archive" => v.get_archive(),
                "photos" => v.get_photos(),
                _ => v.get_gifts(),
            };
            let mut rows = Vec::new();
            for item in data["items"].as_array().into_iter().flatten() {
                let key = item["file"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| item["file"].to_string());
                let id = item["id"].as_i64().unwrap_or_default() as i32;
                let sender = item["sender"].as_i64().unwrap_or_default();
                rows.push(Tile {
                    sender: sender.to_string().into(),
                    date: item["date"].as_i64().unwrap_or_default() as i32,
                    portrait: CACHE
                        .with_borrow(|c| c.photos.get(&sender).cloned().unwrap_or_default()),
                    pic: pic(&key),
                    key: key.into(),
                    title: text(&item["label"]),
                    collectible: item["collectible"]==true,
                    featured: item["featured"]==true,
                    sid: id,
                    hidden: item["hidden"] == true,
                    video: item["video"] == true,
                    albums: format!(
                        ",{},",
                        item["albums"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(Value::to_string)
                            .collect::<Vec<_>>()
                            .join(",")
                    )
                    .into(),
                    ..Default::default()
                });
            }
            let more = data["more"] == true;
            mark_loaded(&v, k);
            let n = current.row_count().saturating_add(rows.len()).min(i32::MAX as usize) as i32;
            match k {
                "stories" => {
                    TILE_LOCATIONS.with_borrow_mut(|index| index.append(Grid::Stories, current.row_count(), &rows));
                    append_page(current, rows, |m| v.set_stories(m));
                    v.set_more_stories(more)
                }
                "archive" => {
                    TILE_LOCATIONS.with_borrow_mut(|index| index.append(Grid::Archive, current.row_count(), &rows));
                    append_page(current, rows, |m| v.set_archive(m));
                    v.set_more_archive(more)
                }
                "photos" => {
                    TILE_LOCATIONS.with_borrow_mut(|index| index.append(Grid::Photos, current.row_count(), &rows));
                    append_page(current, rows, |m| v.set_photos(m));
                    v.set_more_photos(more)
                }
                _ => {
                    pictures::append_gifts(current.row_count(), &rows);
                    append_page(current, rows, |m| v.set_gifts(m));
                    v.set_more_gifts(more);
                    v.set_gift_page(v.get_gift_page().wrapping_add(1));
                    v.set_gift_count(if more {
                        data["total"].as_i64().unwrap_or_default() as i32
                    } else {
                        n
                    });
                }
            }
        }
        _ => {}
    }
}

const SHELF_NAMES: [&str; 7] = [
    "Медиа",
    "Файлы",
    "Музыка",
    "Голосовые",
    "Ссылки",
    "GIF",
    "Группы",
];

// Unknown is not empty. Publish the initial stable order, then remove only
// shelves confirmed empty by a successful filtered request.
fn pending_shelves() -> Vec<Shelf> {
    SHELF_NAMES
        .iter()
        .enumerate()
        .map(|(i, label)| Shelf { kind: i as i32, label: (*label).into(), count: -1 })
        .collect()
}

#[test]
fn loading_categories_remain_visible_until_confirmed_empty() {
    let shelves = pending_shelves();
    assert_eq!(shelves.iter().map(|s| s.kind).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 6]);
    assert!(shelves.iter().all(|s| s.count == -1 && !s.label.is_empty()));
}

/// Lists that have had their first answer. Until then the profile grid
/// shows placeholder tiles instead of "Нет подарков".
fn mark_loaded(v: &Vault, k: &str) {
    match k {
        "stories" => v.set_loaded_stories(true),
        "archive" => v.set_loaded_archive(true),
        "gifts" => v.set_loaded_gifts(true),
        _ => {}
    }
}

#[test]
fn gift_sort_is_stable_across_pages_and_thumbnail_changes() {
    pictures::reset_gifts();
    let row = |date| Tile { key: "gift:k".into(), date, ..Default::default() };
    pictures::append_gifts(0, &[row(30), row(10)]);
    pictures::append_gifts(2, &[row(20), row(10)]);
    assert_eq!(pictures::gift_order(), [1, 3, 2, 0]);
    pictures::retarget_gift_art("gift:k", "51");
    assert_eq!(pictures::gift_order(), [1, 3, 2, 0]);
    pictures::reset_gifts();
    assert!(pictures::gift_order().is_empty());
}

#[test]
fn gift_thumbnail_index_appends_retargets_and_resets() {
    pictures::reset_gifts();
    let row = |s: &str| Tile { key: s.into(), ..Default::default() };
    pictures::append_gifts(0, &[row("gift:cat"),row("43")]);
    pictures::append_gifts(2, &[row("gift:cat")]);
    assert_eq!(pictures::retarget_gift_art("gift:cat","43"), [0,2]);
    assert!(pictures::gift_tiles("gift:cat").is_empty());
    assert_eq!(pictures::gift_tiles("43"), [1,0,2]);
    pictures::reset_gifts();
    assert!(pictures::gift_tiles("43").is_empty());
}
