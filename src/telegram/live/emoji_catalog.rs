//! Static Unicode repertoire and local search. No graphics, network or TDLib here.
use std::collections::HashSet;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};

#[path = "../../../ui/emoji/catalog-data.rs"]
mod data;

type Id = u16;
const MAX_RECENT: usize = 32;
const MAX_RECENT_BYTES: u64 = 8192;
const RECENT: &str = "recent";

#[derive(Clone, Debug)]
pub(super) struct Section {
    pub key: &'static str,
    pub label: &'static str,
    pub first: usize,
    pub count: usize,
}
pub(super) enum Rows {
    Home(Vec<Id>),
    Slice(Range<usize>),
    Selected(Vec<Id>),
}
impl Rows {
    pub fn len(&self) -> usize {
        match self {
            Self::Home(recent) => recent.len() + data::ROWS.len(),
            Self::Slice(range) => range.len(),
            Self::Selected(ids) => ids.len(),
        }
    }
    pub fn get(&self, n: usize) -> Option<(&'static str, &'static str)> {
        let i = match self {
            Self::Home(recent) => {
                if n < recent.len() {
                    *recent.get(n)? as usize
                } else {
                    n - recent.len()
                }
            }
            Self::Slice(range) => {
                if n >= range.len() {
                    return None;
                }
                range.start + n
            }
            Self::Selected(ids) => *ids.get(n)? as usize,
        };
        data::ROWS.get(i).map(|row| (row.0, row.1))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EmptyStatus { None, Search, Recent }
pub(super) struct View {
    pub rows: Rows,
    pub sections: Vec<Section>,
    pub status: EmptyStatus,
}
pub(super) struct Catalog {
    path: Option<PathBuf>,
    recent: Vec<Id>,
}
pub(super) fn groups() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    std::iter::once((RECENT, "Недавние", "")).chain(
        data::GROUPS
            .iter()
            .map(|(key, label, mark, _, _)| (*key, *label, *mark)),
    )
}
fn normal(c: char) -> bool {
    c != '\u{fe0f}'
}
fn id(exact: &str) -> Option<Id> {
    if exact.is_empty() || exact.len() > 96 || exact.contains('\u{fe0e}') {
        return None;
    }
    data::ROWS
        .iter()
        .position(|(seq, _, _)| {
            seq.chars()
                .filter(|&c| normal(c))
                .eq(exact.chars().filter(|&c| normal(c)))
        })
        .map(|i| i as Id)
}
fn query_words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(12)
        .map(str::to_owned)
        .collect()
}
fn search(query: &str, range: Range<usize>) -> Vec<Id> {
    if let Some(exact) = id(query.trim()) {
        return range
            .contains(&(exact as usize))
            .then_some(exact)
            .into_iter()
            .collect();
    }
    let tokens = query_words(query);
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut ranked = Vec::new();
    for i in range {
        let (seq, title, words) = data::ROWS[i];
        if tokens
            .iter()
            .all(|q| words.split_ascii_whitespace().any(|w| w.starts_with(q)))
        {
            let best = query_words(title);
            let better = tokens.iter().all(|q| best.iter().any(|w| w == q));
            let modifier = seq
                .chars()
                .any(|c| ('\u{1f3fb}'..='\u{1f3ff}').contains(&c));
            ranked.push((!better, modifier, i as Id));
        }
    }
    ranked.sort_unstable();
    ranked.into_iter().map(|(_, _, i)| i).collect()
}
impl Catalog {
    pub fn new(base: Option<&Path>) -> Self {
        let path = base.map(|p| p.join("emoji-recents"));
        let mut recent = Vec::new();
        if let Some(file) = path.as_ref().and_then(|p| std::fs::File::open(p).ok()) {
            let mut input = String::new();
            if file
                .take(MAX_RECENT_BYTES)
                .read_to_string(&mut input)
                .is_ok()
            {
                let mut seen = HashSet::new();
                recent = input
                    .lines()
                    .take(128)
                    .filter_map(id)
                    .filter(|i| seen.insert(*i))
                    .take(MAX_RECENT)
                    .collect();
            }
        }
        Self { path, recent }
    }
    // Returns true only for a valid new first entry. The UI can keep its
    // current scroll anchor and refresh Recents on the next explicit browse.
    pub fn remember(&mut self, exact: &str) -> bool {
        let Some(i) = id(exact) else {
            return false;
        };
        if self.recent.first() == Some(&i) {
            return false;
        }
        self.recent.retain(|v| *v != i);
        self.recent.insert(0, i);
        self.recent.truncate(MAX_RECENT);
        if let Some(p) = &self.path {
            let txt = self
                .recent
                .iter()
                .map(|&i| data::ROWS[i as usize].0)
                .collect::<Vec<_>>()
                .join("\n");
            let tmp = p.with_extension("new");
            if std::fs::write(&tmp, txt).is_ok() {
                let _ = std::fs::rename(tmp, p);
            }
        }
        true
    }
    pub fn view(&self, query: &str, group: &str) -> View {
        let subset = data::GROUPS.iter().find(|g| g.0 == group);
        let full = 0..data::ROWS.len();
        let range = subset.map_or(full, |g| g.3..g.3 + g.4);
        let query = query.trim();
        if !query.is_empty() {
            let mut ids = search(query, range);
            if group == RECENT {
                ids.retain(|i| self.recent.contains(i));
            }
            return View {
                rows: Rows::Selected(ids),
                sections: Vec::new(),
                status: EmptyStatus::Search,
            };
        }
        if group == RECENT {
            return View {
                rows: Rows::Selected(self.recent.clone()),
                sections: Vec::new(),
                status: EmptyStatus::Recent,
            };
        }
        if let Some(g) = subset {
            return View {
                rows: Rows::Slice(range),
                sections: vec![Section {
                    key: g.0,
                    label: g.1,
                    first: 0,
                    count: g.4,
                }],
                status: EmptyStatus::None,
            };
        }
        let offset = self.recent.len();
        let sections = (offset > 0)
            .then_some(Section {
                key: RECENT,
                label: "Недавние",
                first: 0,
                count: offset,
            })
            .into_iter()
            .chain(data::GROUPS.iter().map(|g| Section {
                key: g.0,
                label: g.1,
                first: g.3 + offset,
                count: g.4,
            }))
            .collect();
        View {
            rows: Rows::Home(self.recent.clone()),
            sections,
            status: EmptyStatus::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_standard_forms_and_full_catalogue_without_assets() {
        let c = Catalog::new(None);
        let full = c.view("", "");
        assert_eq!(full.rows.len(), 3972);
        assert_eq!(full.sections.len(), 10);
        assert!(full
            .sections
            .last()
            .is_some_and(|s| s.key == "flags" && s.first + s.count == 3972));
        let tail = full.rows.get(3971).unwrap().0;
        for exact in ["❤️", "👍🏽", "1️⃣", "👨‍👩‍👧‍👦", "🇺🇦", "\u{1f6d9}", tail]
        {
            let matches = c.view(exact, "");
            assert_eq!(matches.rows.len(), 1, "{exact}");
            assert_eq!(matches.rows.get(0).unwrap().0, exact);
        }
        assert_eq!(
            c.view("❤", "").rows.get(0).unwrap().0,
            "❤️",
            "text alias selects the full safe form"
        );
        assert_eq!(
            c.view("❤\u{fe0e}", "").rows.len(),
            0,
            "explicit text presentation is not an alias"
        );
        assert!(full.rows.get(3972).is_none());
    }
    #[test]
    fn local_search_has_real_keywords_and_scopes() {
        let c = Catalog::new(None);
        for (q, target) in [
            ("маяк", "\u{1f6d9}"),
            ("lighthouse", "\u{1f6d9}"),
            ("black cat", "🐈‍⬛"),
            ("украина", "🇺🇦"),
        ] {
            let v = c.view(q, "");
            assert!(
                (0..v.rows.len())
                    .filter_map(|i| v.rows.get(i))
                    .any(|r| r.0 == target),
                "{q} lacks {target}"
            );
        }
        let plain = c.view("black cat", "");
        let punct = c.view("  BLACK, Cat!  ", "");
        assert_eq!(plain.rows.len(), punct.rows.len());
        assert_eq!(plain.rows.get(0), punct.rows.get(0));
        assert_eq!(c.view(" [МаяК!] ", "").rows.get(0).unwrap().0, "\u{1f6d9}");
        assert_eq!(c.view("👩🏿‍🚀", "").rows.get(0).unwrap().0, "👩🏿‍🚀");
        assert_eq!(c.view("🇺🇦", "nature").rows.len(), 0);
        let flags = c.view("", "flags");
        assert!(flags.rows.len() > 250 && flags.rows.get(flags.rows.len() - 1).is_some());
        assert_eq!(c.view("", "components").rows.len(), 9);
    }
    #[test]
    fn recent_roundtrip_preserves_exact_sequences_without_new_graphics() {
        let dir = std::env::temp_dir().join(format!("skit-emoji-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Catalog::new(Some(&dir));
        assert!(c.remember("👨‍👩‍👧‍👦"));
        assert!(c.remember("👍🏽"));
        assert!(c.remember("❤"));
        assert!(!c.remember("❤️"));
        assert!(!c.remember("a normal message"));
        let next = Catalog::new(Some(&dir));
        assert_eq!(next.recent.len(), 3);
        assert_eq!(next.view("", RECENT).rows.get(0).unwrap().0, "❤️");
        assert_eq!(next.view("👍🏽", RECENT).rows.get(0).unwrap().0, "👍🏽");
        assert_eq!(next.view("🇺🇦", RECENT).rows.len(), 0);
        assert_eq!(next.view("", "").rows.len(), 3975);
        std::fs::remove_file(dir.join("emoji-recents")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
