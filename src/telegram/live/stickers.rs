//! Chat- and request-scoped sticker catalogue; no account file IDs go to Slint.
use super::*;
use std::collections::HashSet;
use std::ops::Range;
#[path = "sticker_entries.rs"]
mod media;
use media::{Entry, Thumb};
const PREMIUM: usize = 0;
const FAV: usize = 1;
const RECENT: usize = 2;
const RESULTS: usize = 3;
const SAVED: usize = 4;
const FIRST_SET: usize = 5;
// Limits are defensive; ordinary sets are far smaller. Keep just a few opened sets, not the account.
const MAX_SETS: usize = 2048;
const PER_SET: usize = 512;
const LIMIT: usize = 96;
const MAX_BAND: usize = 192;
const CACHED_SETS: usize = 6;
const MAX_FEATURED: usize = 16;
const SET_FLIGHT: usize = 2;
pub(super) const RAIL_TAG: usize = usize::MAX / 2;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Loading,
    Searching,
    SearchFailed,
    SearchEmpty,
    SavedGifsFailed,
    SavedGifsEmpty,
    Partial,
    StickersEmpty,
    PackFailed,
    TelegramTimeout,
}
pub(super) struct UnavailableSection {
    pub key: String,
}
pub(super) struct Layout {
    pub spans: Vec<(String, String, usize, usize, bool)>,
    pub packs: Vec<(String, String, String)>,
    pub chips: Vec<(String, String, String)>,
    pub total: usize,
    pub status: Status,
}
struct Node {
    key: String,
    title: String,
    mark: String,
    cover: Thumb,
    id: i64,
    size: usize,
    data: Option<Vec<Entry>>,
    asked: bool,
    failed: bool,
    seen: u64,
}
impl Node {
    fn new(key: &str, title: &str, mark: &str) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            mark: mark.into(),
            cover: Thumb::default(),
            id: 0,
            size: 0,
            data: None,
            asked: false,
            failed: false,
            seen: 0,
        }
    }
    fn fill(&mut self, data: Vec<Entry>) {
        self.size = data.len();
        self.data = Some(data);
    }
}
struct Featured {
    id: i64,
    cover: Thumb,
    started: bool,
    done: bool,
    node: Option<Node>,
}
fn sticker_cover(sticker: &Value) -> Thumb {
    let thumbnail = Thumb::from(&sticker["thumbnail"]["file"]);
    if thumbnail.id > 0 {
        thumbnail
    } else if sticker["format"]["@type"] == "stickerFormatWebp" {
        Thumb::from(&sticker["sticker"])
    } else {
        Thumb::default()
    }
}
#[derive(Default, PartialEq)]
enum View {
    #[default]
    Home,
    One(usize),
    Search,
}
fn bounded(start: i32, end: i32, cap: usize) -> Range<usize> {
    let a = (start.max(0) as usize).min(cap);
    a..(end.max(0) as usize).clamp(a, cap.min(a.saturating_add(MAX_BAND)))
}
fn short(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
fn signed(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.parse().ok())
}
fn stock_chips() -> Vec<(String, String, String)> {
    [
        ("❤️", "Любовь"),
        ("👍", "Нравится"),
        ("👎", "Не нравится"),
        ("🎉", "Праздник"),
        ("👋", "Приветствие"),
        ("😂", "Смех"),
        ("😢", "Грусть"),
    ]
    .into_iter()
    .map(|(s, l)| (s.into(), l.into(), s.into()))
    .collect()
}
fn chips(v: &Value) -> Vec<(String, String, String)> {
    let mut keys = HashSet::new();
    let mut out: Vec<_> = v["categories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            if c["source"]["@type"] != "emojiCategorySourceSearch" {
                return None;
            }
            let tokens: Vec<_> = c["source"]["emojis"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| !s.is_empty() && s.len() <= 64)
                .take(16)
                .collect();
            let symbol = c["icon"]["emoji"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| tokens.first().copied())?;
            let key = tokens.join(" ");
            if key.is_empty() || !keys.insert(key.clone()) {
                return None;
            }
            Some((
                key,
                short(c["name"].as_str().unwrap_or(symbol), 64),
                short(symbol, 16),
            ))
        })
        .take(24)
        .collect();
    if out.is_empty() {
        out = stock_chips();
    }
    out
}
#[derive(Default)]
pub(super) struct Picker {
    request: i32,
    base: i32,
    chat: Option<ChatId>,
    open: u64,
    tab: i32,
    nodes: Vec<Node>,
    spans: Vec<(usize, Range<usize>)>,
    rail: Vec<usize>,
    featured_nodes: Vec<usize>,
    featured: Vec<Featured>,
    featured_started: Option<Instant>,
    cats: Vec<(String, String, String)>,
    active: Range<usize>,
    rail_band: Range<usize>,
    animated: Option<usize>,
    motion_sent: bool,
    view: View,
    query: String,
    chip: String,
    pending_search: Option<i32>,
    search_needed: bool,
    waiting: u8,
    partial: bool,
    frozen: bool,
    started: Option<Instant>,
    stamp: u64,
    dirty_layout: bool,
    dirty_cells: bool,
    dirty_chips: bool,
    issues: Vec<usize>,
    timeout: Option<Instant>,
}
impl Picker {
    fn tag(&self, mut q: Value, kind: &str, n: usize) -> Value {
        q["@extra"] =
            json!({"picker":self.base,"open":self.open,"kind":kind,"r":self.request,"n":n});
        q
    }
    pub fn load(
        &mut self,
        req: i32,
        tab: i32,
        chat: Option<ChatId>,
        open: u64,
        mut send: impl FnMut(Value),
    ) {
        *self = Self {
            request: req,
            base: req,
            chat,
            open,
            tab,
            active: 0..24,
            rail_band: 0..12,
            ..Default::default()
        };
        if chat.is_none() || !(0..=2).contains(&tab) {
            return;
        }
        self.nodes = vec![
            Node::new("", "", ""), // reserved response slot; no flat Premium grid
            // The UI maps these internal keys to typed, localized headings.
            Node::new("favorites", "", "☆"),
            Node::new("recent", "", ""),
            Node::new("results", "", ""),
            Node::new("saved", "", ""),
        ];
        if tab == 2 {
            self.waiting = 1;
            self.timeout = Some(Instant::now());
            send(self.tag(json!({"@type":"getSavedAnimations"}), "saved", SAVED));
        }
        if tab != 0 {
            return;
        }
        self.waiting = 15;
        self.started = Some(Instant::now());
        self.cats = stock_chips();
        for (n, q) in [
            (
                PREMIUM,
                json!({"@type":"getPremiumStickers","limit":MAX_FEATURED}),
            ),
            (FAV, json!({"@type":"getFavoriteStickers"})),
            (
                RECENT,
                json!({"@type":"getRecentStickers","is_attached":false}),
            ),
        ] {
            send(self.tag(q, "special", n));
        }
        send(self.tag(json!({"@type":"getInstalledStickerSets","sticker_type":{"@type":"stickerTypeRegular"}}),"sets",0));
        send(self.tag(json!({"@type":"getEmojiCategories","type":{"@type":"emojiCategoryTypeRegularStickers"}}),"categories",0));
    }
    pub fn browse(&mut self, req: i32, tab: i32, pack: &str, query: &str, chip: &str) {
        if self.tab != tab || self.nodes.is_empty() {
            return;
        }
        self.request = req;
        self.query = short(query.trim(), 128);
        self.chip = self
            .cats
            .iter()
            .find(|c| c.0 == chip)
            .map(|c| c.0.clone())
            .unwrap_or_default();
        self.active = 0..24;
        self.rail_band = 0..12;
        self.animated = None;
        self.motion_sent = false;
        for n in &mut self.nodes {
            n.cover.leave();
            for e in n.data.iter_mut().flatten() {
                e.thumb.leave();
            }
        }
        self.nodes[RESULTS].fill(Vec::new());
        self.nodes[RESULTS].failed = false;
        self.view = if !self.query.is_empty() || !self.chip.is_empty() {
            View::Search
        } else if let Some(i) = self
            .nodes
            .iter()
            .position(|n| !pack.is_empty() && n.key == pack)
        {
            View::One(i)
        } else {
            View::Home
        };
        self.search_needed = self.view == View::Search && tab != 2;
        self.timeout = (self.search_needed || (tab == 2 && self.waiting != 0)).then(Instant::now);
        if tab == 2 && self.view == View::Search {
            self.filter_saved();
        }
        self.spans.clear();
        self.dirty_layout = true;
        self.dirty_cells = true;
    }
    fn filter_saved(&mut self) {
        let q = self.query.to_lowercase();
        let matches = self.nodes[SAVED]
            .data
            .iter()
            .flatten()
            .filter(|e| e.label.to_lowercase().contains(&q))
            .cloned()
            .collect();
        self.nodes[RESULTS].fill(matches);
    }
    fn make_catalog(&mut self, v: &Value) {
        let mut ids = HashSet::new();
        for pack in v["sets"].as_array().into_iter().flatten().take(MAX_SETS) {
            let Some(id) = signed(&pack["id"]).filter(|id| *id != 0 && ids.insert(*id)) else {
                continue;
            };
            let Some(name) = pack["title"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let count = pack["size"].as_u64().unwrap_or(0).min(PER_SET as u64) as usize;
            if count == 0 {
                continue;
            }
            let front = &pack["covers"][0];
            let fallback = name.chars().next().unwrap_or('•').to_string();
            let mark = front["emoji"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(&fallback);
            let mut n = Node::new(
                &format!("set:{}", self.nodes.len() - FIRST_SET),
                &short(name, 96),
                &short(mark, 16),
            );
            let f = if front["thumbnail"]["file"]["id"].as_i64().unwrap_or(0) > 0 {
                &front["thumbnail"]["file"]
            } else if pack["thumbnail"]["format"]["@type"] == "thumbnailFormatWebp" {
                &pack["thumbnail"]["file"]
            } else if front["format"]["@type"] == "stickerFormatWebp" {
                &front["sticker"]
            } else {
                &Value::Null
            };
            n.id = id;
            n.size = count;
            n.cover = Thumb::from(f);
            self.nodes.push(n);
        }
    }
    fn seed_featured(&mut self, v: &Value) {
        for sticker in v["stickers"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MAX_FEATURED)
        {
            let Some(id) = signed(&sticker["set_id"]).filter(|id| *id != 0) else {
                continue;
            };
            let cover = sticker_cover(sticker);
            if let Some(pack) = self.featured.iter_mut().find(|pack| pack.id == id) {
                if pack.cover.id == 0 {
                    pack.cover = cover;
                }
            } else {
                self.featured.push(Featured {
                    id,
                    cover,
                    started: false,
                    done: false,
                    node: None,
                });
            }
        }
        if !self.featured.is_empty() {
            self.featured_started = Some(Instant::now());
        }
    }
    fn receive_featured(&mut self, n: usize, v: &Value, error: bool) {
        let Some(pack) = self.featured.get_mut(n).filter(|p| p.started && !p.done) else {
            return;
        };
        pack.done = true;
        if error || signed(&v["id"]) != Some(pack.id) {
            return;
        }
        let Some(title) = v["title"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        let Some(stickers) = v["stickers"].as_array().filter(|s| !s.is_empty()) else {
            return;
        };
        let mut node = Node::new(&format!("premium:{}", pack.id), &short(title, 96), "");
        node.id = pack.id;
        node.size = stickers.len().min(PER_SET);
        node.cover = if matches!(
            v["thumbnail"]["format"]["@type"].as_str(),
            Some("thumbnailFormatWebp" | "thumbnailFormatPng" | "thumbnailFormatJpeg")
        ) {
            Thumb::from(&v["thumbnail"]["file"])
        } else {
            Thumb::default()
        };
        if node.cover.id == 0 {
            node.cover = pack.cover.clone();
        }
        if node.cover.id == 0 {
            node.cover = stickers
                .iter()
                .take(6)
                .map(sticker_cover)
                .find(|c| c.id != 0)
                .unwrap_or_default();
        }
        // Do not show a fabricated card when metadata has no usable preview.
        if node.cover.id != 0 {
            pack.node = Some(node);
        }
    }
    fn pump_featured(&mut self, send: &mut impl FnMut(Value)) {
        let Some(started) = self.featured_started else {
            return;
        };
        if started.elapsed() >= Duration::from_secs(8) || self.featured.iter().all(|p| p.done) {
            // Publish once, in first appearance order, never in the response order.
            for pack in self.featured.drain(..) {
                if let Some(node) = pack.node {
                    self.featured_nodes.push(self.nodes.len());
                    self.nodes.push(node);
                }
            }
            self.featured_started = None;
            self.dirty_layout = true;
            return;
        }
        let mut flight = self.nodes.iter().filter(|n| n.asked).count()
            + self
                .featured
                .iter()
                .filter(|p| p.started && !p.done)
                .count();
        for n in 0..self.featured.len() {
            if flight >= SET_FLIGHT {
                break;
            }
            if self.featured[n].started {
                continue;
            }
            let id = self.featured[n].id;
            self.featured[n].started = true;
            flight += 1;
            send(self.tag(
                json!({"@type":"getStickerSet","set_id":id.to_string()}),
                "featured",
                n,
            ));
        }
    }
    fn receive(&mut self, v: &Value, open: u64, mut send: impl FnMut(Value)) -> bool {
        let x = &v["@extra"];
        let Some(base) = x["picker"].as_i64() else {
            return false;
        };
        if base != i64::from(self.base)
            || x["open"].as_u64() != Some(open)
            || self.open != open
            || self.nodes.is_empty()
        {
            return true;
        }
        let n = x["n"].as_u64().unwrap_or(u64::MAX) as usize;
        let r = x["r"].as_i64().unwrap_or(-1) as i32;
        let error = v["@type"] == "error";
        match x["kind"].as_str().unwrap_or("") {
            "special" if n <= RECENT && self.waiting & (1 << n) != 0 && !self.frozen => {
                self.waiting &= !(1 << n);
                self.partial |= error;
                self.nodes[n].failed = error;
                if n == PREMIUM {
                    if !error {
                        self.seed_featured(v);
                    }
                } else {
                    self.nodes[n].fill(media::entries(&v["stickers"], false, PER_SET));
                }
            }
            "featured" => self.receive_featured(n, v, error),
            "sets" if self.waiting & 8 != 0 && !self.frozen => {
                self.waiting &= !8;
                self.partial |= error;
                self.make_catalog(v);
            }
            "categories" => {
                self.cats = chips(v);
                self.dirty_chips = true;
            }
            "saved" => {
                self.waiting = 0;
                self.nodes[SAVED].failed = error;
                self.nodes[SAVED].fill(media::entries(&v["animations"], true, 512));
                if self.view == View::Search {
                    self.filter_saved();
                }
                self.dirty_layout = true;
            }
            "set" if n >= FIRST_SET && n < self.nodes.len() && self.nodes[n].asked => {
                let pack = &mut self.nodes[n];
                pack.asked = false;
                pack.failed = error || signed(&v["id"]) != Some(pack.id);
                if !pack.failed {
                    pack.data = Some(media::entries(&v["stickers"], false, pack.size));
                } else {
                    self.issues.push(n);
                }
                self.dirty_cells = true;
            }
            "local" | "public" | "emoji" if self.pending_search == Some(r) => {
                self.pending_search = None;
                if self.request != r || self.view != View::Search {
                    return true;
                }
                let kind = x["kind"].as_str().unwrap_or("");
                let data = if kind == "emoji" {
                    emoji_rows(v)
                } else {
                    media::entries(&v["stickers"], false, LIMIT)
                };
                if kind == "local"
                    && data.is_empty()
                    && (!error || v["code"] == 400 || v["code"] == 404)
                {
                    self.pending_search = Some(r);
                    send(self.public_search());
                    return true;
                }
                self.nodes[RESULTS].failed = error;
                self.nodes[RESULTS].fill(data);
                self.dirty_layout = true;
            }
            _ => {}
        }
        true
    }
    pub fn accept(&mut self, v: &Value, open: u64, client: &Client) -> bool {
        self.receive(v, open, |q| client.send(q))
    }
    fn public_search(&self) -> Value {
        self.tag(json!({"@type":"searchStickers","sticker_type":{"@type":"stickerTypeRegular"},
        "emojis":self.chip,"query":self.query,"input_language_codes":["ru","en"],"offset":0,"limit":LIMIT}),"public",0)
    }
    fn publish(&mut self, emit: &impl Fn(Update)) {
        let chosen: Vec<usize> = match self.view {
            View::Home if self.tab == 0 && self.frozen => (0..self.nodes.len())
                .filter(|i| {
                    matches!(*i, FAV | RECENT)
                        || (*i >= FIRST_SET && !self.featured_nodes.contains(i))
                })
                .collect(),
            View::Home if self.tab == 2 => vec![SAVED],
            View::One(i) => vec![i],
            View::Search => vec![RESULTS],
            _ => vec![],
        };
        let mut total = 0usize;
        self.spans = chosen
            .into_iter()
            .filter_map(|i| {
                let len = self.nodes[i].size;
                let start = total;
                total += len;
                (len > 0).then_some((i, start..total))
            })
            .collect();
        self.rail = if self.tab == 0 && self.frozen {
            (0..self.nodes.len())
                .filter(|&i| {
                    (matches!(i, FAV | RECENT)
                        && !self.nodes[i].failed
                        && self.nodes[i].data.is_some())
                        || (i >= FIRST_SET && !self.featured_nodes.contains(&i))
                })
                .collect()
        } else {
            vec![]
        };
        let status = match self.view {
            View::Search if self.search_needed || self.pending_search == Some(self.request) => {
                Status::Searching
            }
            View::Search if self.nodes[RESULTS].failed => Status::SearchFailed,
            View::Search => Status::SearchEmpty,
            View::Home if self.tab == 2 && self.nodes[SAVED].failed => Status::SavedGifsFailed,
            View::Home if self.tab == 2 => Status::SavedGifsEmpty,
            View::Home if self.partial => Status::Partial,
            View::Home if self.tab == 0 && !self.frozen => Status::Loading,
            _ => Status::StickersEmpty,
        };
        emit(Update::StickerCatalog(
            self.request,
            Layout {
                total,
                status,
                packs: self
                    .rail
                    .iter()
                    .chain(&self.featured_nodes)
                    .map(|&i| {
                        let n = &self.nodes[i];
                        (n.key.clone(), n.title.clone(), n.mark.clone())
                    })
                    .collect(),
                chips: self.cats.clone(),
                spans: self
                    .spans
                    .iter()
                    .map(|(i, r)| {
                        let n = &self.nodes[*i];
                        (
                            n.key.clone(),
                            n.title.clone(),
                            r.start,
                            r.len(),
                            n.failed,
                        )
                    })
                    .collect(),
            },
        ));
        if self.tab == 1 && self.view == View::Search {
            emit(Update::StickerRows(
                self.request,
                self.nodes[RESULTS]
                    .data
                    .iter()
                    .flatten()
                    .map(|e| (e.label.clone(), false))
                    .collect(),
                status,
            ));
        }
        self.dirty_layout = false;
        self.dirty_cells = true;
    }
    pub fn pump(&mut self, mut send: impl FnMut(Value), emit: &impl Fn(Update)) {
        if self.nodes.is_empty() {
            return;
        }
        if self.tab == 0
            && !self.frozen
            && (self.waiting == 0
                || self
                    .started
                    .is_some_and(|t| t.elapsed() >= Duration::from_secs(8)))
        {
            self.partial |= self.waiting != 0;
            self.frozen = true;
            self.dirty_layout = true;
        }
        if self.tab == 0 && self.frozen {
            self.pump_featured(&mut send);
        }
        if self.search_needed && self.pending_search.is_none() {
            self.search_needed = false;
            self.pending_search = Some(self.request);
            let q = if self.tab == 1 {
                self.tag(json!({"@type":"searchEmojis","text":self.query,"input_language_codes":["ru","en"]}),"emoji",0)
            } else if !self.query.is_empty() && !self.chip.is_empty() {
                self.public_search()
            } else {
                self.tag(json!({"@type":"getStickers","sticker_type":{"@type":"stickerTypeRegular"},
                    "query":if self.chip.is_empty(){&self.query}else{&self.chip},"limit":LIMIT,"chat_id":self.chat}),"local",0)
            };
            send(q);
        }
        if self.dirty_layout {
            self.publish(emit);
        }
        if self.dirty_chips {
            self.dirty_chips = false;
            emit(Update::StickerCategories(self.request, self.cats.clone()));
        }
        for i in self.issues.drain(..) {
            let n = &self.nodes[i];
            emit(Update::StickerIssue(
                self.request,
                Some(UnavailableSection { key: n.key.clone() }),
                Status::PackFailed,
            ));
        }
        if self
            .timeout
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(8))
        {
            self.timeout = None;
            if self.pending_search.is_some()
                || self.search_needed
                || (self.tab == 2 && self.waiting != 0)
            {
                emit(Update::StickerIssue(
                    self.request,
                    None,
                    Status::TelegramTimeout,
                ));
            }
        }
        if !self.dirty_cells {
            return;
        }
        self.dirty_cells = false;
        self.stamp = self.stamp.wrapping_add(1);
        let mut flight = self
            .nodes
            .iter()
            .skip(FIRST_SET)
            .filter(|n| n.asked)
            .count()
            + self
                .featured
                .iter()
                .filter(|p| p.started && !p.done)
                .count();
        let mut active_sets = Vec::new();
        for (i, r) in &self.spans {
            if self.active.start >= r.end || self.active.end <= r.start {
                continue;
            }
            self.nodes[*i].seen = self.stamp;
            if *i >= FIRST_SET {
                active_sets.push(*i);
            }
            let n = &self.nodes[*i];
            if *i >= FIRST_SET && n.data.is_none() && !n.failed && !n.asked && flight < SET_FLIGHT {
                send(self.tag(
                    json!({"@type":"getStickerSet","set_id":n.id.to_string()}),
                    "set",
                    *i,
                ));
                self.nodes[*i].asked = true;
                flight += 1;
            }
        }
        let mut cold: Vec<_> = self
            .nodes
            .iter()
            .enumerate()
            .skip(FIRST_SET)
            .filter(|(i, n)| n.data.is_some() && !active_sets.contains(i))
            .map(|(i, n)| (n.seen, i))
            .collect();
        cold.sort_unstable();
        for (_, i) in cold.iter().take(
            cold.len()
                .saturating_sub(CACHED_SETS.saturating_sub(active_sets.len())),
        ) {
            self.nodes[*i].data = None;
        }
        let cells = self
            .active
            .clone()
            .filter_map(|i| self.entry(i).map(|e| (i, e.label.clone(), e.original > 0)))
            .collect();
        emit(Update::StickerCells(self.request, cells));
    }
    fn slot(&self, index: usize) -> Option<(usize, usize)> {
        let i = self.spans.partition_point(|(_, r)| r.end <= index);
        let (n, r) = self.spans.get(i)?;
        r.contains(&index).then(|| (*n, index - r.start))
    }
    fn entry(&self, index: usize) -> Option<&Entry> {
        let (n, j) = self.slot(index)?;
        self.nodes.get(n)?.data.as_ref()?.get(j)
    }
    fn entry_mut(&mut self, index: usize) -> Option<&mut Entry> {
        let (n, j) = self.slot(index)?;
        self.nodes.get_mut(n)?.data.as_mut()?.get_mut(j)
    }
    pub fn send_request(
        &self,
        req: i32,
        index: i32,
        chat: Option<ChatId>,
        open: u64,
        reply: Option<i64>,
    ) -> Option<Value> {
        let id = chat?;
        if req != self.request
            || self.chat != chat
            || open != self.open
            || !matches!(self.tab, 0 | 2)
        {
            return None;
        }
        let e = self.entry(index.try_into().ok()?)?;
        if e.content.is_null() {
            return None;
        }
        let mut q = json!({"@type":"sendMessage","chat_id":id,"input_message_content":e.content,"@extra":"composer-media"});
        if let Some(r) = reply.filter(|r| *r > 0) {
            q["reply_to"] = json!({"@type":"inputMessageReplyToMessage","message_id":r});
        }
        Some(q)
    }
    pub fn window(&mut self, req: i32, first: i32, end: i32) {
        if req != self.request {
            return;
        }
        let range = bounded(first, end, usize::MAX);
        if range == self.active {
            return;
        }
        for i in self.active.clone().filter(|i| !range.contains(i)) {
            if let Some(e) = self.entry_mut(i) {
                e.thumb.leave();
            }
        }
        self.active = range;
        self.dirty_cells = true;
        if self.animated.is_some_and(|i| !self.active.contains(&i)) {
            self.motion(req, None);
        }
    }
    pub fn rail_window(&mut self, req: i32, first: i32, end: i32) {
        if req != self.request {
            return;
        }
        let range = bounded(first, end, MAX_SETS + 2);
        for i in self.rail_band.clone().filter(|i| !range.contains(i)) {
            if let Some(&n) = self.rail.get(i) {
                self.nodes[n].cover.leave();
            }
        }
        self.rail_band = range;
    }
    pub fn motion(&mut self, req: i32, index: Option<usize>) {
        if req != self.request {
            return;
        }
        let next = index
            .filter(|&i| self.active.contains(&i) && self.entry(i).is_some_and(|e| e.original > 0));
        if next != self.animated {
            self.animated = next;
            self.motion_sent = false;
        }
    }
    pub fn motion_ready(&mut self) -> Option<(i32, usize, playback::MediaFile)> {
        if self.motion_sent {
            return None;
        }
        let i = self.animated?;
        let e = self.entry(i)?;
        let file = media::local_motion(e.motion.as_ref()?, e.motion_limit);
        self.motion_sent = true;
        Some((self.request, i, file))
    }
    pub fn offer(&self, pool: &mut downloads::Pool) {
        for e in self.active.clone().filter_map(|i| self.entry(i)) {
            e.thumb.offer(pool);
        }
        for n in self.rail_band.clone().filter_map(|i| self.rail.get(i)) {
            self.nodes[*n].cover.offer(pool);
        }
        if self.view == View::Home {
            for n in &self.featured_nodes {
                self.nodes[*n].cover.offer(pool);
            }
        }
        if let Some(e) = self
            .animated
            .and_then(|i| self.entry(i))
            .filter(|e| e.motion.is_none())
        {
            pool.offer(e.original, 3, e.motion_limit);
        }
    }
    pub fn completed(&mut self, id: i64, file: Option<&Value>) {
        for n in &mut self.nodes {
            n.cover.complete(id, file);
            for e in n.data.iter_mut().flatten() {
                e.thumb.complete(id, file);
                if e.original == id && e.motion.is_none() {
                    e.motion = Some(
                        file.and_then(|f| f["local"]["path"].as_str())
                            .unwrap_or_default()
                            .to_owned(),
                    );
                }
            }
        }
    }
    pub fn next(&mut self) -> Option<decoders::Job> {
        for i in self.active.clone() {
            if let Some(p) = self.entry_mut(i).and_then(|e| e.thumb.next()) {
                return Some(decoders::Job::Sticker(self.request, i, p));
            }
        }
        for i in self.rail_band.clone() {
            if let Some(p) = self.rail.get(i).and_then(|&n| self.nodes[n].cover.next()) {
                return Some(decoders::Job::Sticker(self.request, RAIL_TAG + i, p));
            }
        }
        if self.view == View::Home {
            for (i, &n) in self.featured_nodes.iter().enumerate() {
                if let Some(p) = self.nodes[n].cover.next() {
                    return Some(decoders::Job::Sticker(
                        self.request,
                        RAIL_TAG + self.rail.len() + i,
                        p,
                    ));
                }
            }
        }
        None
    }
}
fn emoji_rows(v: &Value) -> Vec<Entry> {
    let mut seen = HashSet::new();
    v["emoji_keywords"]
        .as_array()
        .or_else(|| v["emojis"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|item| item["emoji"].as_str().or_else(|| item.as_str()))
        .filter(|s| !s.is_empty() && s.len() <= 96 && seen.insert(*s))
        .take(LIMIT)
        .map(|s| Entry {
            label: s.into(),
            ..Default::default()
        })
        .collect()
}
/// Slint reports UTF-8 byte offsets, including for reversed selections.
pub(super) fn insert(text: &str, symbol: &str, anchor: i32, cursor: i32) -> (String, i32) {
    let edge = |n: i32| {
        let mut i = usize::try_from(n).unwrap_or(text.len()).min(text.len());
        while !text.is_char_boundary(i) {
            i -= 1
        }
        i
    };
    let (a, b) = (edge(anchor), edge(cursor));
    let (a, b) = (a.min(b), a.max(b));
    let mut result = String::with_capacity(text.len() - (b - a) + symbol.len());
    result.push_str(&text[..a]);
    result.push_str(symbol);
    result.push_str(&text[b..]);
    (result, (a + symbol.len()) as i32)
}
#[cfg(test)]
#[path = "sticker_catalog_tests.rs"]
mod tests;
