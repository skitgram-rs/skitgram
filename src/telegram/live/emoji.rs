use super::*;
use crate::TitlePart;
use unicode_segmentation::UnicodeSegmentation;

// Google Noto Emoji 15.1, from emoji-datasource-google 15.1.2.
const DATA: &[u8] = include_bytes!("../../../ui/emoji/images.bin");
static INDEX: &[(&str, usize, usize)] = include!(concat!(env!("OUT_DIR"), "/emoji-index.rs"));
fn lookup(key: &str) -> Option<Image> {
    let id = INDEX.binary_search_by(|row| row.0.cmp(key)).ok()?;
    let (_, start, len) = INDEX[id];
    let pixels = image::load_from_memory(DATA.get(start..start + len)?)
        .ok()?
        .into_rgba8();
    Some(to_image(&pixels))
}

const BUDGET: usize = 5 * 1024 * 1024;
#[derive(Default)]
struct Icons {
    entries: HashMap<String, (Option<Image>, usize, u64)>,
    bytes: usize,
    clock: u64,
}
impl Icons {
    fn fetch(&mut self, key: &str) -> Option<Image> {
        self.clock = self.clock.wrapping_add(1);
        if let Some((img, _, updated)) = self.entries.get_mut(key) {
            *updated = self.clock;
            return img.clone();
        }
        let img = lookup(key);
        let cost = img.as_ref().map_or(0, |i| {
            i.size().width as usize * i.size().height as usize * 4
        }) + key.len()
            + 96;
        if cost > BUDGET {
            return img;
        }
        while self.bytes + cost > BUDGET || self.entries.len() >= 1024 {
            let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.2)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            let (_, size, _) = self.entries.remove(&victim).unwrap();
            self.bytes -= size;
        }
        self.bytes += cost;
        self.entries
            .insert(key.to_owned(), (img.clone(), cost, self.clock));
        img
    }
}
thread_local! {static ICONS:RefCell<Icons>=RefCell::new(Icons::default());}
pub(super) fn parts(text: slint::SharedString) -> ModelRc<TitlePart> {
    let mut parts = vec![];
    let mut start = 0;
    for (i, s) in text.grapheme_indices(true) {
        if s.is_ascii()
            || s.len() > 96
            || s.contains('\u{fe0e}')
            || crate::presentation::emoji_size(s) == 0
        {
            continue;
        }
        let icon = ICONS.with_borrow_mut(|icons| {
            if s.contains('\u{fe0f}') {
                icons.fetch(&s.replace('\u{fe0f}', ""))
            } else {
                icons.fetch(s)
            }
        });
        let Some(icon) = icon else { continue };
        if i > start {
            parts.push(TitlePart {
                label: text[start..i].into(),
                ..Default::default()
            })
        }
        parts.push(TitlePart {
            icon,
            ..Default::default()
        });
        start = i + s.len();
    }
    if start == 0 {
        return ModelRc::default();
    }
    if start < text.len() {
        parts.push(TitlePart {
            label: text[start..].into(),
            ..Default::default()
        })
    }
    ModelRc::new(VecModel::from(parts))
}
#[test]
fn colored_title() {
    let rows = parts("Sample🤫🤫".into());
    assert_eq!(rows.row_count(), 3);
    let buf = rows.row_data(1).unwrap().icon.to_rgba8().unwrap();
    assert!(
        buf.as_bytes()
            .chunks_exact(4)
            .filter(|p| p[0] > 190 && p[1] > 130 && p[3] > 200)
            .count()
            > 700
    );
    assert_eq!(parts("👋🏽👨‍👩‍👧‍👦🇷🇺".into()).row_count(), 3);
    assert_eq!(parts("123".into()).row_count(), 0);
}

#[test]
fn long_text_and_incremental_eviction() {
    let text = format!("{}👨‍👩‍👧‍👦👍🏽🇷🇺1️⃣❤️ Б", "Б".repeat(215));
    let runs = parts(text.into());
    assert_eq!(runs.row_count(), 7);
    assert_eq!(runs.row_data(0).unwrap().label.chars().count(), 215);
    assert!(runs.row_data(1).unwrap().icon.size().width > 0);
    assert_eq!(parts("❤\u{fe0e}".into()).row_count(), 0);
    let mut icons = Icons::default();
    for (key, _, _) in INDEX.iter().take(490) {
        assert!(icons.fetch(key).is_some());
        assert!(icons.fetch("🤫").is_some());
        assert!(icons.bytes <= BUDGET);
    }
    assert!(icons.entries.contains_key("🤫"));
    assert!(icons.entries.len() > 64);
    assert!(icons.fetch("unsupported").is_none());
    assert!(icons.entries.get("unsupported").unwrap().0.is_none());
}
