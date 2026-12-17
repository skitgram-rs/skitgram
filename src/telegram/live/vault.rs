use super::*;
use crate::{Album, Entry, Shelf, Tile, Vault};
pub(super) fn reset(v: &Vault) {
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
    v.set_members(Default::default());
    v.set_badge(Default::default());
    v.set_badge_key(Default::default());
    v.set_top(slint::Color::from_rgb_u8(62, 125, 155));
    v.set_bottom(slint::Color::from_rgb_u8(46, 79, 126));
    v.set_phone(Default::default());
    v.set_handle(Default::default());
    v.set_bio(Default::default());
    v.set_birthday(Default::default());
    v.set_status(Default::default());
    v.set_song(Default::default());
    v.set_channel(Default::default());
    v.set_results(Default::default());
    v.set_photos(Default::default());
    v.set_stories(Default::default());
    v.set_gifts(Default::default());
    v.set_archive(Default::default());
    v.set_albums(Default::default());
    v.set_gift_count(0);
    v.set_more_photos(false);
    v.set_more_gifts(false);
    v.set_more_stories(false);
    v.set_more_archive(false);
    v.set_loaded_stories(false);
    v.set_loaded_archive(false);
    v.set_loaded_gifts(false);
    v.set_shelves(Default::default());
    v.set_media(Default::default());
    v.set_entries(Default::default());
    v.set_shelf(-1);
    v.set_loaded_media(false);
    v.set_more_media(false);
    v.set_error(Default::default());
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
    for m in [
        v.get_photos(),
        v.get_gifts(),
        v.get_archive(),
        v.get_stories(),
        v.get_media(),
    ] {
        apply_image(&m, &key, &pic);
    }
    let entries = v.get_entries();
    for (i, mut r) in entries.iter().enumerate() {
        if r.pic_key == key {
            r.pic = pic.clone();
            entries.set_row_data(i, r);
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
fn apply_image(m: &ModelRc<Tile>, key: &str, image: &Image) {
    for (i, mut r) in m.iter().enumerate() {
        if r.key == key {
            r.pic = image.clone();
            m.set_row_data(i, r);
        }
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
    apply_image(&list, "42", &img);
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

pub(super) fn receive(ui: &MainWindow, e: i32, k: &str, data: Value) {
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
            v.set_status(text(&data["status"]));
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
            if let Some(n) = data.as_i64() {
                let word = match (n % 100, n % 10) {
                    (11..=14, _) => "подписчиков",
                    (_, 1) => "подписчик",
                    (_, 2..=4) => "подписчика",
                    _ => "подписчиков",
                };
                v.set_members(format!("{n} {word}").into());
            }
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
            for (i, mut tile) in gifts.iter().enumerate() {
                if tile.key == data[0].as_str().unwrap_or_default() {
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
            v.set_error("Альбом создан".into());
        }
        "results" => v.set_results(if data == "" {
            "Ничего не найдено".into()
        } else {
            text(&data)
        }),
        "error" => v.set_error({
            // A failed first page is still an answer: stop the placeholders.
            if let Some(k @ ("archive" | "stories" | "gifts")) = data.as_str() {
                mark_loaded(&v, k);
            }
            match data.as_str() {
                Some("created") => "Не удалось создать альбом",
                Some("muted") => "Не удалось изменить уведомления",
                Some("results") => "Ошибка поиска",
                Some("archive") => "Архив недоступен",
                Some("stories") => "Публикации недоступны",
                _ => "Подарки недоступны",
            }
            .into()
        }),
        "count" => {
            let (kind, n) = (data[0].as_i64().unwrap_or(-1) as i32, data[1].as_i64().unwrap_or_default());
            if !(0..=6).contains(&kind) {
                return;
            }
            let mut shelves = v
                .get_shelves()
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
            if data["kind"].as_i64() != Some(v.get_shelf() as i64) {
                return;
            }
            let items = data["items"].as_array().map(Vec::as_slice).unwrap_or_default();
            if matches!(v.get_shelf(), 0 | 5) {
                let mut rows = Vec::with_capacity(items.len());
                for item in items {
                    let key = item["key"].as_str().unwrap_or_default();
                    rows.push(Tile {
                        key: key.into(),
                        pic: pic(key),
                        date: item["date"].as_i64().unwrap_or_default() as i32,
                        video: item["video"] == true,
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
                        pic: if pic_key.is_empty() { Default::default() } else { pic(pic_key) },
                        pic_key: pic_key.into(),
                        chat: text(&item["chat"]),
                    });
                }
                append_page(v.get_entries(), rows, |model| v.set_entries(model));
            }
            if let Some(more) = data["more"].as_bool() {
                v.set_more_media(more);
                v.set_loaded_media(true);
            }
        }
        "stories" | "archive" | "photos" | "gifts" => {
            let mut rows = match k {
                "stories" => v.get_stories(),
                "archive" => v.get_archive(),
                "photos" => v.get_photos(),
                _ => v.get_gifts(),
            }
            .iter()
            .collect::<Vec<_>>();
            for item in data["items"].as_array().into_iter().flatten() {
                let key = item["file"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| item["file"].to_string());
                let id = item["id"].as_i64().unwrap_or_default() as i32;
                if matches!(k, "stories" | "archive") && rows.iter().any(|r| r.sid == id) {
                    continue;
                }
                let sender = item["sender"].as_i64().unwrap_or_default();
                rows.push(Tile {
                    sender: sender.to_string().into(),
                    date: item["date"].as_i64().unwrap_or_default() as i32,
                    portrait: CACHE
                        .with_borrow(|c| c.photos.get(&sender).cloned().unwrap_or_default()),
                    pic: pic(&key),
                    key: key.into(),
                    title: text(&item["label"]),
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
                });
            }
            let more = data["more"] == true;
            mark_loaded(&v, k);
            let n = rows.len() as i32;
            let model = ModelRc::new(VecModel::from(rows));
            match k {
                "stories" => {
                    v.set_stories(model);
                    v.set_more_stories(more)
                }
                "archive" => {
                    v.set_archive(model);
                    v.set_more_archive(more)
                }
                "photos" => {
                    v.set_photos(model);
                    v.set_more_photos(more)
                }
                _ => {
                    v.set_gifts(model);
                    pictures::gifts(&v);
                    v.set_more_gifts(more);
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

pub(super) fn fade(img: Image, wide: bool, progress: f32) -> Image {
    let Some(mut buf) = img.to_rgba8() else {
        return img;
    };
    let (w, h) = (buf.width() as usize, buf.height() as usize);
    let ease = |v: f32| {
        let t = v.clamp(0., 1.);
        t * t * (3. - 2. * t)
    };
    let t = progress.clamp(0., 1.);
    let r = w.min(h) as f32 * 0.5 * (1. - t);
    let alpha = buf.make_mut_bytes();
    for y in 0..h {
        let dy = (r - y.min(h - 1 - y) as f32 - 0.5).max(0.);
        let bottom = 1. - t * (1. - ease((h - 1 - y) as f32 / (h as f32 * 0.23)));
        for x in 0..w {
            let edge = x.min(w - 1 - x) as f32;
            let dx = (r - edge - 0.5).max(0.);
            let corner = if dx > 0. && dy > 0. {
                (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0., 1.)
            } else {
                1.
            };
            let side = if wide {
                1. - t * (1. - ease(edge / (w as f32 * 0.16)))
            } else {
                1.
            };
            let i = (y * w + x) * 4 + 3;
            alpha[i] = (alpha[i] as f32 * corner * side * bottom).round() as u8;
        }
    }
    Image::from_rgba8(buf)
}
