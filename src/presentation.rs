use slint::ComponentHandle;
use unicode_properties::UnicodeEmoji;
use unicode_segmentation::UnicodeSegmentation;

pub fn emoji_size(s: &str) -> i32 {
    let mut count = 0;
    for cluster in s.trim().graphemes(true) {
        if cluster.trim().is_empty() {
            continue;
        }
        let first = cluster.chars().next().unwrap();
        if !first.is_emoji_char() || (first.is_ascii() && !cluster.ends_with('\u{20e3}')) {
            return 0;
        }
        count += 1;
    }
    match count {
        0 => 0,
        1 if matches!(
            s.trim(),
            "❤️" | "❤" | "🔥" | "🎉" | "👍" | "👏" | "💯" | "😍" | "😂"
        ) =>
        {
            3
        }
        1..=3 => 2,
        _ => 1,
    }
}

// Split at grapheme boundaries using the bundled font. Each line is then
// rendered by Slint as a single line, with native elision on the last one.
fn lines(s: &str, width: f32, size: f32) -> crate::PreviewLines {
    static FONT: std::sync::OnceLock<ttf_parser::Face<'static>> = std::sync::OnceLock::new();
    let font = FONT.get_or_init(|| {
        ttf_parser::Face::parse(include_bytes!("../ui/fonts/InterRegular.ttf"), 0).unwrap()
    });
    let mut used = 0.;
    let mut space = 0;
    let mut cut = s.len();
    for (i, g) in s.grapheme_indices(true) {
        if g.trim().is_empty() {
            space = i;
        }
        let ch = g.chars().next().unwrap();
        used += font
            .glyph_index(ch)
            .and_then(|id| font.glyph_hor_advance(id))
            .map_or(size, |w| w as f32 * size / font.units_per_em() as f32);
        if used > width - 3. && i > 0 {
            cut = if space > 0 { space } else { i };
            break;
        }
    }
    crate::PreviewLines {
        first: s[..cut].trim_end().into(),
        second: s[cut..].trim_start().into(),
    }
}

pub fn bind(ui: &crate::MainWindow) {
    ui.global::<crate::Timeline>()
        .on_all(|n| slint::ModelRc::new(slint::VecModel::from((0..n).collect::<Vec<i32>>())));
    ui.global::<crate::PreviewLayout>()
        .on_split(|text, w, size| lines(text.as_str(), w, size));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn emoji_clusters() {
        for s in ["1", "123", "test ❤️", "👋🏽 text", "", "#"] {
            assert_eq!(emoji_size(s), 0)
        }
        for s in ["👋🏽", "👨‍👩‍👧‍👦", "🇷🇺", "1️⃣", "😀 😀"] {
            assert_eq!(emoji_size(s), 2)
        }
        assert_eq!(emoji_size("❤️"), 3);
    }
    #[test]
    fn split_words() {
        let v = lines("две строки текста", 90., 15.);
        assert!(!v.second.is_empty());
        assert_eq!(format!("{} {}", v.first, v.second), "две строки текста");
    }
}
