use super::*;
use crate::domain::{Preview, PreviewSource};
use std::sync::Arc;
const MAX_FILE: u64 = downloads::SMALL;
const MAX_EMBEDDED: usize = 32 * 1024;
const MAX_SIDE: u32 = 720;
const MAX_PENDING: usize = 4;
const BUDGET: usize = if cfg!(target_os = "android") { 16 << 20 } else { 24 << 20 };

fn media(c: &Value) -> &Value {
    match c["@type"].as_str().unwrap_or("") {
        "messagePhoto" => &c["photo"],
        "messageVideo" => &c["video"],
        "messageAnimation" => &c["animation"],
        "messageVideoNote" => &c["video_note"],
        "messageDocument" => &c["document"],
        "messageAudio" => &c["audio"],
        "messageSticker" => &c["sticker"],
        "messageAnimatedEmoji" => &c["animated_emoji"]["sticker"],
        _ => &Value::Null,
    }
}
fn shape<'a>(c: &'a Value, a: &'a Value) -> &'a Value {
    match c["@type"].as_str().unwrap_or("") {
        "messagePhoto" => a["sizes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| side(s) > 0)
            .max_by_key(|s| side(s))
            .unwrap_or(&Value::Null),
        "messageSticker" | "messageAnimatedEmoji" => a,
        "messageAudio" => &a["album_cover_thumbnail"],
        _ if side(&a["thumbnail"]) > 0 => &a["thumbnail"],
        _ => a,
    }
}
fn side(s: &Value) -> u32 {
    let w = s["width"].as_u64().unwrap_or_default();
    let h = s["height"].as_u64().unwrap_or_default();
    if w == 0 || h == 0 {
        0
    } else {
        w.max(h).min(u32::MAX as u64) as u32
    }
}
fn source(f: &Value, pixels: u32) -> Option<PreviewSource> {
    let id = f["id"].as_i64()?;
    if id <= 0
        || pixels > 1024
        || f["size"]
            .as_u64()
            .unwrap_or(0)
            .max(f["expected_size"].as_u64().unwrap_or(0))
            > MAX_FILE
    {
        return None;
    }
    let path = f["local"]["path"]
        .as_str()
        .filter(|s| !s.is_empty() && f["local"]["is_downloading_completed"] == true);
    Some(PreviewSource {
        id,
        side: pixels.max(1),
        local: path.map(String::from),
    })
}
fn sources(c: &Value) -> Vec<PreviewSource> {
    let a = media(c);
    if a.is_null() || c["has_spoiler"] == true || c["is_secret"] == true {
        return vec![];
    }
    let mut list = Vec::new();
    if c["@type"] == "messagePhoto" {
        for s in a["sizes"].as_array().into_iter().flatten().take(32) {
            if side(s) > 0 && side(s) <= 800 {
                list.extend(source(&s["photo"], side(s)))
            }
        }
    } else {
        let small = if c["@type"] == "messageAudio" {
            &a["album_cover_thumbnail"]
        } else {
            &a["thumbnail"]
        };
        list.extend(source(&small["file"], side(small)));
        if a["format"]["@type"] == "stickerFormatWebp" {
            list.extend(source(&a["sticker"], side(a).max(512)));
        }
    }
    list.sort_unstable_by_key(|s| s.side);
    list.dedup_by_key(|s| s.id);
    list
}
pub(super) fn describe(c: &Value) -> Option<Arc<Preview>> {
    if c["has_spoiler"] == true || c["is_secret"] == true {
        return None;
    }
    let a = media(c);
    if a.is_null() {
        return None;
    }
    let embedded = a["minithumbnail"]["data"]
        .as_str()
        .or_else(|| a["album_cover_minithumbnail"]["data"].as_str())
        .filter(|s| !s.is_empty() && s.len() <= MAX_EMBEDDED)
        .map(str::to_owned);
    let variants = sources(c);
    (!variants.is_empty() || embedded.is_some()).then(|| Arc::new(Preview { variants, embedded }))
}
// Use the original dimensions even when only an embedded JPEG is available.
pub fn ratio(c: &Value) -> i32 {
    if c["has_spoiler"] == true || c["is_secret"] == true {
        return 0;
    }
    let a = media(c);
    let mut s = shape(c, a);
    if side(s) == 0 {
        s = &a["minithumbnail"];
    }
    if c["@type"] == "messageVideoNote" {
        return 10000;
    }
    match (s["width"].as_u64(), s["height"].as_u64()) {
        (Some(w), Some(h)) if w > 0 && h > 0 => {
            (w as f64 * 10000. / h as f64).round().clamp(1., 1_000_000.) as i32
        }
        _ => 0,
    }
}
pub fn preview_id(p: &Option<Arc<Preview>>) -> i64 {
    p.as_ref()
        .and_then(|v| v.variants.last())
        .map_or(0, |s| s.id)
}
#[cfg(test)]
fn id(c: &Value) -> i64 {
    preview_id(&describe(c))
}
pub fn label(c: &Value) -> Option<String> {
    let (kind, key) = match c["@type"].as_str()? {
        "messageSticker" => ("Стикер", "sticker"),
        "messagePhoto" => return Some("Фото".into()),
        "messageAudio" => ("Аудио", "audio"),
        "messageVideo" => ("Видео", "video"),
        "messageAnimation" => ("GIF", "animation"),
        "messageVoiceNote" => ("Голосовое сообщение", "voice_note"),
        "messageVideoNote" => ("Видеосообщение", "video_note"),
        "messageDocument" => ("Документ", "document"),
        _ => return None,
    };
    let a = &c[key];
    let mut parts = vec![kind.to_string()];
    for field in ["emoji", "performer", "title", "file_name", "mime_type"] {
        if field == "file_name" && a["title"].as_str().is_some_and(|s| !s.is_empty()) {
            continue;
        }
        if let Some(s) = a[field].as_str().filter(|s| !s.is_empty()) {
            parts.push(s.chars().take(80).collect())
        }
    }
    if let Some(d) = a["duration"].as_i64().filter(|d| *d > 0) {
        parts.push(format!("{}:{:02}", d / 60, d % 60))
    }
    if let Some(n) = a[key]["size"].as_u64().filter(|n| *n > 0) {
        parts.push(if n >= 1048576 {
            format!("{:.1} МБ", n as f64 / 1048576.)
        } else {
            format!("{} КБ", n.div_ceil(1024))
        })
    }
    Some(parts.join(" · "))
}
// Scheduling and decode are separate to keep TDLib's event loop responsive.
#[path = "previews.rs"]
mod previews;
pub(super) use previews::{Key, Task, Thumbs};
// Calculate only the clipped pixels once for video notes. Slint's software
// renderer clips images to a rectangle. Keep interior alpha intact.
fn circle_edges(side: u32) -> impl Iterator<Item = (usize, u8)> {
    let r = side as f32 / 2.;
    (0..side as usize * side as usize).filter_map(move |i| {
        let x = (i % side as usize) as f32 + 0.5 - r;
        let y = (i / side as usize) as f32 + 0.5 - r;
        let coverage = (r + 0.5 - (x * x + y * y).sqrt()).clamp(0., 1.);
        (coverage < 1.).then_some((4 * i + 3, (coverage * 255.).round() as u8))
    })
}
pub fn circle_mask(data: &mut [u8], side: u32) {
    if side == 0 || (side as usize).checked_mul(side as usize) != Some(data.len() / 4) {
        return;
    }
    let mut mask =
        |(i, alpha): (usize, u8)| data[i] = ((data[i] as u16 * alpha as u16 + 127) / 255) as u8;
    if side == 256 {
        static EDGES: std::sync::OnceLock<Vec<(usize, u8)>> = std::sync::OnceLock::new();
        EDGES
            .get_or_init(|| circle_edges(256).collect())
            .iter()
            .copied()
            .for_each(mask);
    } else {
        circle_edges(side).for_each(&mut mask);
    }
}
#[test]
fn note_mask_preserves_center_alpha() {
    for side in [64u32, 256] {
        let mut img = vec![173; (side * side * 4) as usize];
        circle_mask(&mut img, side);
        assert_eq!(&img[..4], &[173, 173, 173, 0]);
        assert_eq!(img[((side * side / 2 + side / 2) * 4 + 3) as usize], 173);
        assert!(img.chunks_exact(4).any(|p| p[3] > 0 && p[3] < 173));
    }
}
pub fn round_preview(img: &mut image::RgbaImage) {
    let (w, h) = img.dimensions();
    let radius = (w.max(h) as f32
        * if cfg!(target_os = "android") {
            0.042
        } else {
            0.026
        })
    .min(w.min(h) as f32 / 2.);
    for y in 0..radius.ceil() as u32 {
        for x in 0..radius.ceil() as u32 {
            let d = (radius - x as f32 - 0.5).hypot(radius - y as f32 - 0.5);
            let coverage = (radius + 0.5 - d).clamp(0., 1.);
            for (i, j) in [
                (x, y),
                (w - 1 - x, y),
                (x, h - 1 - y),
                (w - 1 - x, h - 1 - y),
            ] {
                let p = img.get_pixel_mut(i, j);
                p[3] = (p[3] as f32 * coverage).round() as u8;
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn circular_video() {
        let mut pixels = [255; 8 * 8 * 4];
        circle_mask(&mut pixels, 8);
        assert_eq!(pixels[3], 0);
        assert_eq!(pixels[(4 * 8 + 4) * 4 + 3], 255);
    }
    #[test]
    fn preview_mask() {
        let mut img = image::RgbaImage::from_pixel(640, 320, image::Rgba([1, 2, 3, 200]));
        round_preview(&mut img);
        for (x, y) in [(0, 0), (639, 0), (0, 319), (639, 319)] {
            assert_eq!(img[(x, y)][3], 0)
        }
        assert_eq!(img[(320, 0)][3], 200);
    }
    #[test]
    fn reserve_photo_geometry() {
        let mut c = json!({"@type":"messagePhoto","photo":{"sizes":[{"width":120,"height":120,"photo":{"id":4}},{"width":640,"height":320,"photo":{"id":6}}]}});
        assert_eq!(ratio(&c), 20000);
        c["has_spoiler"] = json!(true);
        assert_eq!(ratio(&c), 0);
    }
    #[test]
    fn sticker_and_spoiler() {
        let mut c = json!({"@type":"messageSticker","sticker":{"emoji":"✨","format":{"@type":"stickerFormatWebp"},"sticker":{"id":17}}});
        assert_eq!(id(&c), 17);
        assert!(label(&c).unwrap().contains("✨"));
        c["has_spoiler"] = json!(true);
        assert_eq!(id(&c), 0);
    }
    #[test]
    fn audio() {
        let c = json!({"@type":"messageAudio","audio":{"duration":122,"mime_type":"audio/mpeg","title":"Test"}});
        assert_eq!(label(&c).unwrap(), "Аудио · Test · audio/mpeg · 2:02");
    }
}
