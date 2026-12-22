use super::*;
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Gallery {
    epoch: i32,
    uid: i64,
    own: bool,
    media_chat: i64,
    channel: i64,
    settings: Value,
    colors: HashMap<i64, Vec<u32>>,
    queue: VecDeque<(i64, String)>,
    network: VecDeque<i64>,
    requested: std::collections::HashSet<i64>,
    next: HashMap<String, String>,
    archive: Vec<i64>,
    photo_offset: usize,
    groups: std::collections::HashSet<i64>,
    shelf: ShelfSession,
    active_shelf: Option<usize>,
    saved_limit: usize,
    saved_wanted: bool,
    saved_page_error: bool,
    saved_groups: SavedGroups,
    gift_offsets: std::collections::HashSet<String>,
    gift_ids: std::collections::HashSet<String>,
    story_ids: std::collections::HashSet<(bool, i64)>,
    archive_started: bool,
}

// Saved Messages topics arrive as account-level updates, not as the return value
// of loadSavedMessagesTopics. Private chats and channels do not count as groups.
#[derive(Default)]
struct SavedGroups {
    sources: std::collections::BTreeMap<i64, i64>,
    kinds: HashMap<i64, bool>,
    cards: HashMap<i64, (String, Value)>,
    pending: std::collections::HashSet<i64>,
    failed: std::collections::HashSet<i64>,
    loading: bool,
    exhausted: bool,
}
impl SavedGroups {
    fn observe(&mut self, topic: &Value) {
        let id = num(&topic["id"]);
        let order = topic["order"].as_str().and_then(|v| v.parse::<i64>().ok())
            .or_else(|| topic["order"].as_i64()).unwrap_or_default();
        let source = num(&topic["type"]["chat_id"]);
        if order != 0 && topic["type"]["@type"] == "savedMessagesTopicTypeSavedFromChat" && source < 0 {
            self.sources.insert(id, source);
        } else {
            self.sources.remove(&id);
        }
    }
    fn count(&self) -> Option<usize> {
        let mut count = 0;
        let mut unknown = false;
        for id in self.sources.values() {
            match self.kinds.get(id) {
                Some(true) => count += 1,
                Some(false) => {},
                None => unknown = true,
            }
        }
        (count > 0 || (self.exhausted && !unknown)).then_some(count)
    }
}

// Requests for A can still be in flight after switching A → B → A.
// Only retain identifiers for the currently displayed shelf.
#[derive(Default)]
struct ShelfSession {
    generation: u64,
    messages: std::collections::HashSet<i64>,
    assets: HashMap<i64, ShelfAsset>,
    cursors: std::collections::HashSet<i64>,
    thumbnails: ShelfThumbs,
}

const SHELF_THUMB_EDGE: u32 = 192;
// Bound the detached-to-UI RGBA payload, not the compressed TDLib file size.
pub(super) const SHELF_THUMB_BUDGET: usize = 10 << 20;
pub(super) const SHELF_THUMB_LIMIT: usize =
    SHELF_THUMB_BUDGET / (SHELF_THUMB_EDGE as usize * SHELF_THUMB_EDGE as usize * 4);

#[derive(Default)]
struct ShelfThumbs {
    files: HashMap<i64, String>,
    wanted: Vec<i64>,
    issued: std::collections::HashSet<i64>,
    blocked: std::collections::HashSet<i64>,
}
impl ShelfThumbs {
    fn insert(&mut self, f: &Value) -> i64 {
        let id = num(&f["id"]);
        if id <= 0 || num(&f["size"]).max(num(&f["expected_size"])) > downloads::PROFILE as i64 {
            return 0;
        }
        let path = self.files.entry(id).or_default();
        if path.is_empty() && f["local"]["is_downloading_completed"] == true {
            *path = s(&f["local"]["path"]).into();
        }
        id
    }

    fn demand(&mut self, raw: &str) {
        let mut ids = std::collections::HashSet::new();
        self.wanted = raw.split(',').filter_map(|s| s.parse().ok())
            .filter(|id| self.files.contains_key(id) && ids.insert(*id))
            .take(SHELF_THUMB_LIMIT).collect();
        self.issued.retain(|id| self.wanted.contains(id));
    }

    fn missing(&self) -> impl Iterator<Item = i64> + '_ {
        self.wanted.iter().copied().filter(|id| !self.blocked.contains(id)
            && self.files.get(id).is_some_and(String::is_empty))
    }

    fn complete(&mut self, id: i64, file: Option<&Value>) {
        let Some(path) = self.files.get_mut(&id) else { return };
        if let Some(file)=file.filter(|f| num(&f["size"]).max(num(&f["expected_size"])) <= downloads::PROFILE as i64) {
            let local = s(&file["local"]["path"]);
            if !local.is_empty() {
                *path=local.into();
                self.blocked.remove(&id);
                return;
            }
        }
        if path.is_empty() { self.blocked.insert(id); }
    }

    fn next(&mut self) -> Option<(i64, String)> {
        self.wanted.iter().copied().find_map(|id| {
            let path = self.files.get(&id)?;
            if path.is_empty() || self.blocked.contains(&id) || !self.issued.insert(id) {
                None
            } else {
                Some((id,path.clone()))
            }
        })
    }
}

// Display-only sample from the real transfer pool and accepted decoder flight.
// Fixed size: six shared transfers plus at most one accepted shelf decode.
#[cfg(target_os = "android")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ShelfPending {
    pub epoch: i32,
    pub generation: u64,
    pub kind: i32,
    pub keys: [i64; downloads::CAPACITY + 1],
}
#[cfg(target_os = "android")]
impl ShelfPending {
    pub fn edge(previous: &mut Option<Self>, current: Option<Self>) -> Option<Self> {
        let current = current.filter(|value| value.keys[0] > 0);
        let before = std::mem::replace(previous, current);
        if before == current { return None; }
        current.or_else(|| before.map(|old| Self { keys: [0; downloads::CAPACITY + 1], ..old }))
    }

    pub fn matches(self, epoch: i32, generation: i32, kind: i32) -> bool {
        matches!(kind, 0 | 5) && self.epoch == epoch
            && u64::try_from(generation).ok() == Some(self.generation) && self.kind == kind
    }
}

impl ShelfSession {
    fn restart(&mut self, generation: u64) {
        self.generation = generation;
        self.messages.clear();
        self.assets.clear();
        self.cursors.clear();
        self.thumbnails=ShelfThumbs::default();
    }

    /// The server may return an empty intermediate page or an overlapping
    /// last record. Continue for a fresh cursor, but never repeatedly issue
    /// the same getGroupsInCommon/searchChatMessages for this shelf.
    fn advance(&mut self, cursor: i64) -> bool {
        cursor != 0 && self.cursors.insert(cursor)
    }

    fn accepts(&self, extra: &Value) -> bool {
        extra["shelf"].as_u64() == Some(self.generation)
    }
}
#[derive(Clone, Copy)]
struct ShelfAsset {
    kind: i32,
    file: i64,
    listened: bool,
}

/// Profile shelves in tab order: Медиа, Файлы, Музыка, Голосовые, Ссылки,
/// GIF. Index 6 is the groups in common, which has no message filter.
const SHELVES: [&str; 6] = [
    "searchMessagesFilterPhotoAndVideo",
    "searchMessagesFilterDocument",
    "searchMessagesFilterAudio",
    "searchMessagesFilterVoiceAndVideoNote",
    "searchMessagesFilterUrl",
    "searchMessagesFilterAnimation",
];
const GROUPS: usize = SHELVES.len();
fn shelf_request(arg: &str) -> Option<(usize, u64)> {
    let (kind, generation) = arg.split_once(':')?;
    let kind = kind.parse::<usize>().ok()?;
    let generation = generation.parse::<u64>().ok()?;
    (kind <= GROUPS).then_some((kind, generation))
}

fn probed_count(response: &Value) -> Option<i64> {
    let rows = response["messages"].as_array()?;
    let count = num(&response["total_count"]).max(rows.len() as i64);
    (count > 0 || response["next_from_message_id"].as_i64() == Some(0)).then_some(count)
}

fn media_search(chat_id: i64, filter: &str, cursor: i64, limit: i32) -> Value {
    json!({
        "@type":"searchChatMessages", "chat_id":chat_id, "query":"",
        "from_message_id":cursor, "offset":0, "limit":limit, "filter":{"@type":filter}
    })
}
fn grid_shelf(i: usize) -> bool {
    i == 0 || i == 5
}
fn shelf_of(k: &str) -> Option<usize> {
    k.strip_prefix("m:")?.parse().ok().filter(|i| *i <= GROUPS)
}
fn day(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%d.%m.%Y").to_string())
        .unwrap_or_default()
}
fn clock(seconds: i64) -> String {
    let s = seconds.max(0);
    format!("{}:{:02}", s / 60, s % 60)
}
fn bytes(n: i64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} ГБ", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} МБ", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{} КБ", n >> 10),
        n => format!("{n} Б"),
    }
}
/// The first link of a message: its preview, else a URL entity of the text
/// or caption. Entity offsets count UTF-16 units.
fn first_link(c: &Value) -> Option<(String, String)> {
    let p = &c["link_preview"];
    if !s(&p["url"]).is_empty() {
        let title = [s(&p["title"]), s(&p["site_name"]), s(&p["display_url"])]
            .into_iter()
            .find(|t| !t.is_empty())
            .unwrap_or_default();
        return Some((title.into(), s(&p["url"]).into()));
    }
    let t = if c["text"].is_object() { &c["text"] } else { &c["caption"] };
    let units = s(&t["text"]).encode_utf16().collect::<Vec<_>>();
    for e in list(&t["entities"]) {
        let url = match s(&e["type"]["@type"]) {
            "textEntityTypeTextUrl" => s(&e["type"]["url"]).to_owned(),
            "textEntityTypeUrl" => {
                let from = (num(&e["offset"]).max(0) as usize).min(units.len());
                let to = (from + num(&e["length"]).max(0) as usize).min(units.len());
                String::from_utf16_lossy(&units[from..to])
            }
            _ => continue,
        };
        if !url.is_empty() {
            let title = url
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .split('/')
                .next()
                .unwrap_or_default()
                .to_owned();
            return Some((title, url));
        }
    }
    None
}
/// Title and detail line of one row in the files, music, voice or links shelf.
fn row(i: usize, m: &Value) -> Option<(String, String)> {
    let c = &m["content"];
    let date = day(num(&m["date"]));
    let join = |a: String, b: String| {
        [a, b].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")
    };
    Some(match i {
        1 => {
            let d = &c["document"];
            (
                s(&d["file_name"]).into(),
                join(bytes(num(&d["document"]["size"])), date),
            )
        }
        2 => {
            let a = &c["audio"];
            let title = [s(&a["title"]), s(&a["file_name"])]
                .into_iter()
                .find(|t| !t.is_empty())
                .unwrap_or("Аудио");
            (
                title.into(),
                join(s(&a["performer"]).into(), clock(num(&a["duration"]))),
            )
        }
        3 => (
            if m["is_outgoing"] == true { "Вы" } else { "Голосовое сообщение" }.into(),
            join(clock(num(if c["@type"] == "messageVideoNote" { &c["video_note"]["duration"] } else { &c["voice_note"]["duration"] })), date),
        ),
        4 => {
            let (title, url) = first_link(c)?;
            (if title.is_empty() { url.clone() } else { title }, url)
        }
        _ => return None,
    })
}
fn num(v: &Value) -> i64 {
    v.as_i64().unwrap_or_default()
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn size(v: &Value) -> &Value {
    list(&v["sizes"])
        .min_by_key(|x| (num(&x["width"]) - 540).abs())
        .map(|x| &x["photo"])
        .unwrap_or(&Value::Null)
}
fn visible(x: &Value, own: bool, gift: bool) -> bool {
    if gift {
        x["was_refunded"] != true && (own || x["is_saved"] == true)
    } else {
        own || (x["is_visible_only_for_self"] != true && x["is_posted_to_chat_page"] == true)
    }
}
fn gallery_user_presence(status: &Value, now: i64) -> Option<presence::PrivatePresence> {
    match status["@type"].as_str() {
        Some("userStatusOnline" | "userStatusOffline" | "userStatusRecently" | "userStatusLastWeek" | "userStatusLastMonth") => {
            Some(presence::local_user_presence(status, now))
        }
        // Missing, empty or unknown status does not establish that the user is offline.
        _ => None,
    }
}

fn gallery_search_request(epoch: i32, uid: i64, ticket: GallerySearchTicket, query: &str) -> Option<Value> {
    if ticket.epoch != epoch || uid <= 0 || query.trim().is_empty() {
        return None;
    }
    Some(json!({
        "@type": "searchChatMessages", "chat_id": uid, "query": query, "limit": 30,
        "@extra": {"gallery": epoch, "kind": "results", "search": ticket.serial},
    }))
}

fn gallery_search_reply(epoch: i32, v: &Value) -> Option<(GallerySearchTicket, GallerySearchOutcome)> {
    let serial = i32::try_from(v["@extra"]["search"].as_i64()?).ok()?;
    let outcome = if v["@type"] == "error" {
        GallerySearchOutcome::Failed
    } else {
        GallerySearchOutcome::Results(list(&v["messages"])
            .map(body)
            .collect::<Vec<_>>()
            .join("\n\n"))
    };
    Some((GallerySearchTicket { epoch, serial }, outcome))
}

impl Gallery {
    pub(super) fn search(&self, c: &Client, ticket: GallerySearchTicket, query: &str) {
        if let Some(request) = gallery_search_request(self.epoch, self.uid, ticket, query) {
            c.send(request);
        }
    }

    fn saved_groups(&mut self, c: &Client, emit: &impl Fn(Update)) {
        if !self.own || self.media_chat == 0 { return; }
        let sources = self.saved_groups.sources.values().copied().collect::<Vec<_>>();
        let mut items = Vec::new();
        for id in sources {
            if self.saved_groups.pending.len() < 4 && !self.saved_groups.kinds.contains_key(&id)
                && !self.saved_groups.failed.contains(&id) && self.saved_groups.pending.insert(id) {
                self.send(c, &format!("saved-kind:{id}"), json!({"@type":"getChat","chat_id":id}));
            }
            if self.active_shelf == Some(GROUPS) && self.groups.len()<self.saved_limit {
                if let Some((title, photo)) = self.saved_groups.cards.get(&id).cloned() {
                    if self.groups.insert(id) {
                        let file=self.shelf.thumbnails.insert(&photo);
                        items.push(json!({"key":id.to_string(),"title":title,"detail":"Группа",
                            "pic":file.to_string(),"chat":id.to_string()}));
                    }
                }
            }
        }
        let count = self.saved_groups.count();
        if let Some(n) = count {
            emit(Update::Gallery(self.epoch, "count".into(), json!([GROUPS,n])));
        }
        let has_items = !items.is_empty();
        let mut page=json!({"kind":GROUPS,"generation":self.shelf.generation,"items":items});
        let settled = self.saved_wanted && !self.saved_groups.loading && self.saved_groups.pending.is_empty();
        if settled {
            self.saved_wanted=false;
            page["more"]=json!(!self.saved_page_error &&
                (!self.saved_groups.exhausted || count.unwrap_or(0)>self.groups.len()));
            page["failed"]=json!(self.saved_page_error ||
                (count.is_none() && self.saved_groups.exhausted && !self.saved_groups.failed.is_empty()));
        }
        if self.active_shelf==Some(GROUPS) && (settled || has_items) {
            emit(Update::Gallery(self.epoch,"shelf".into(),page));
        }
    }
    fn saved_group_page(&mut self,c:&Client,emit:&impl Fn(Update)) {
        if self.saved_wanted { return; }
        self.saved_limit=self.saved_limit.saturating_add(24);
        self.saved_wanted=true;
        self.saved_page_error=false;
        if self.saved_groups.count().unwrap_or(0) < self.saved_limit { self.load_saved_groups(c); }
        self.saved_groups(c,emit);
    }
    fn load_saved_groups(&mut self, c: &Client) {
        if !self.saved_groups.exhausted && !self.saved_groups.loading {
            self.saved_groups.loading = true;
            self.send(c,"saved-topics",json!({"@type":"loadSavedMessagesTopics","limit":24}));
        }
    }
    fn load_shelves(&mut self, c: &Client, chat_id: i64) {
        self.media_chat = chat_id;
        for (i, filter) in SHELVES.iter().enumerate() {
            self.send(c, &format!("count:{i}"), json!({
                "@type":"getChatMessageCount", "chat_id":chat_id,
                "filter":{"@type":filter}, "return_local":true
            }));
        }
    }

    fn send(&self, c: &Client, k: &str, mut q: Value) {
        q["@extra"] = json!({"gallery":self.epoch,"kind":k});
        if k == "group" || shelf_of(k).is_some() {
            q["@extra"]["shelf"] = json!(self.shelf.generation);
        }
        c.send(q)
    }
    pub fn command(
        &mut self,
        c: &Client,
        e: i32,
        id: i64,
        own: bool,
        k: &str,
        arg: &str,
        emit: &impl Fn(Update),
    ) {
        if k == "open" {
            let mut saved_groups = std::mem::take(&mut self.saved_groups);
            saved_groups.loading = false;
            saved_groups.failed.clear();
            saved_groups.pending.clear(); // replies from the previous epoch will be ignored
            *self = Self {
                saved_groups,
                epoch: e,
                uid: id,
                own,
                colors: std::mem::take(&mut self.colors),
                ..Default::default()
            };
            if id <= 0 {
                return;
            }
            for (name, t) in [("user", "getUser"), ("full", "getUserFullInfo")] {
                self.send(c, name, json!({"@type":t,"user_id":id}));
            }
            if own {
                // Saved Messages may not be in the local chat list yet. Resolve
                // it just as the Saved shortcut does, without navigating to it.
                self.send(c, "saved", json!({"@type":"createPrivateChat","user_id":id,"force":false}));
            } else {
                self.send(c, "chat", json!({"@type":"getChat","chat_id":id}));
                emit(Update::Gallery(e,"shelves-ready".into(), Value::Null));
                self.load_shelves(c, id);
                self.send(c,&format!("count:{GROUPS}"),json!({"@type":"getGroupsInCommon","user_id":id,"offset_chat_id":0,"limit":1}));
            }
            self.send(
                c,
                "albums",
                json!({"@type":"getChatStoryAlbums","chat_id":id}),
            );
            for kind in ["photos", "stories", "gifts"] {
                self.page(c, kind, "");
            }
            return;
        }
        if self.epoch != e || self.uid <= 0 {
            return;
        }
        match k {
            "leave-media" => {
                self.active_shelf=None;
                self.saved_wanted=false;
                self.shelf.thumbnails.demand("");
            }
            "thumbs" if self.active_shelf.is_some() => {
                if let Some((generation, ids)) = arg.split_once(':') {
                    if generation.parse::<u64>() == Ok(self.shelf.generation) {
                        self.shelf.thumbnails.demand(ids);
                    }
                }
            }
            "more" if self.own && arg=="m:6" && self.active_shelf == Some(GROUPS) => {
                self.saved_group_page(c, emit);
            }
            "more" => {
                if let Some(cursor) = self.next.remove(arg) {
                    self.page(c, arg, &cursor)
                }
            }
            "archive" if self.own && !self.archive_started => {
                self.archive_started = true;
                self.page(c, k, "");
            }
            "media" if self.media_chat != 0 => {
                if let Some((i, generation)) = shelf_request(arg) {
                    let key = format!("m:{i}");
                    self.shelf.restart(generation);
                    self.groups.clear();
                    self.next.retain(|name, _| shelf_of(name).is_none());
                    self.active_shelf = Some(i);
                    self.saved_limit = 0;
                    self.saved_wanted = false;
                    if self.own && i == GROUPS {
                        self.saved_group_page(c,emit);
                    } else {
                        self.page(c, &key, "");
                    }
                }
            }
            "chat" => {
                if let Some(id) = arg.parse::<i64>().ok().filter(|id| self.groups.contains(id)) {
                    c.send(json!({"@type":"getChat","chat_id":id,"@extra":"open-chat"}))
                }
            }
            "album" if self.own => {
                let ids = arg
                    .split(',')
                    .filter_map(|a| a.parse::<i64>().ok())
                    .filter(|id| self.archive.contains(id))
                    .collect::<Vec<_>>();
                let name = self.next.remove("name").unwrap_or_default();
                if !ids.is_empty() && !name.is_empty() {
                    self.send(c,"created",json!({"@type":"createStoryAlbum","story_poster_chat_id":self.uid,"name":name,"story_ids":ids}));
                }
            }
            "name" => {
                self.next.insert(k.into(), arg.trim().into());
            }
            "ttl" if !self.own => if let Ok(seconds)=arg.parse::<i32>() {
                self.send(c,"changed",json!({"@type":"setChatMessageAutoDeleteTime","chat_id":self.uid,"message_auto_delete_time":seconds}));
            },
            "extra" if !self.own => match arg {
                "1"=>c.send(json!({"@type":"createNewSecretChat","user_id":self.uid,"@extra":"open-chat"})),
                "5"=>self.send(c,"changed",json!({"@type":"toggleChatHasProtectedContent","chat_id":self.uid,"has_protected_content":true})),
                "7"=>self.send(c,"changed",json!({"@type":"deleteChatHistory","chat_id":self.uid,"remove_from_chat_list":false,"revoke":false})),
                "8"=>self.send(c,"changed",json!({"@type":"setMessageSenderBlockList","sender_id":{"@type":"messageSenderUser","user_id":self.uid},"block_list":{"@type":"blockListMain"}})),
                _=>{}
            },
            "channel" if self.channel != 0 => {
                c.send(json!({"@type":"getChat","chat_id":self.channel,"@extra":"open-chat"}))
            }
            "mute" | "sound" | "preview" if self.settings.is_object() => {
                let mut n = self.settings.clone();
                match k {
                    "sound" => {
                        n["use_default_sound"] = json!(arg == "on");
                        n["sound_id"] = json!("0");
                    }
                    "preview" => {
                        n["use_default_show_preview"] = json!(false);
                        n["show_preview"] = json!(arg == "on");
                    }
                    _ => {
                        n["use_default_mute_for"] = json!(false);
                        n["mute_for"] = json!(arg.parse::<i32>().unwrap_or_default());
                    }
                }
                self.send(c,"muted",json!({"@type":"setChatNotificationSettings","chat_id":self.uid,"notification_settings":n}));
            }

            _ => {
                let _ = emit;
            }
        }
    }
    fn page(&self, c: &Client, k: &str, cursor: &str) {
        let n = cursor.parse::<i64>().unwrap_or_default();
        if let Some(i) = shelf_of(k) {
            let q = if i == GROUPS {
                json!({"@type":"getGroupsInCommon","user_id":self.uid,"offset_chat_id":n,"limit":30})
            } else {
                media_search(self.media_chat, SHELVES[i], n, 40)
            };
            return self.send(c, k, q);
        }
        let q = match k {
            "gifts" => {
                json!({"@type":"getReceivedGifts","owner_id":{"@type":"messageSenderUser","user_id":self.uid},"exclude_unsaved":!self.own,"offset":cursor,"limit":30})
            }
            "photos" => {
                json!({"@type":"getUserProfilePhotos","user_id":self.uid,"offset":n,"limit":12})
            }
            "stories" | "archive" if k == "stories" || self.own => {
                json!({"@type":if k=="stories"{"getChatPostedToChatPageStories"}else{"getChatArchivedStories"},"chat_id":self.uid,"from_story_id":n,"limit":30})
            }
            _ => return,
        };
        self.send(c, k, q)
    }
    fn file(&mut self, _c: &Client, f: &Value) -> i64 {
        let id = num(&f["id"]);
        if id <= 0 || num(&f["size"]).max(num(&f["expected_size"])) > 4000000 {
            return 0;
        }
        if self.requested.insert(id) {
            if f["local"]["is_downloading_completed"] == true {
                self.queue.push_back((id, s(&f["local"]["path"]).into()));
            } else {
                self.network.push_back(id);
            }
        }
        id
    }
    fn accepts_media(&self, shelf: playback::ShelfOrigin) -> bool {
        shelf.epoch == self.epoch
            && Some(shelf.kind as usize) == self.active_shelf
            && shelf.generation as u64 == self.shelf.generation
            && shelf.chat != 0 && shelf.chat == self.media_chat
    }
    pub fn playback_file(&self, t: playback::Ticket) -> Option<i64> {
        self.accepts_media(t.shelf?).then_some(())?;
        let asset = self.shelf.assets.get(&t.message)?;
        (asset.kind == t.kind).then_some(asset.file)
    }
    pub fn mark_listened(&mut self, t: playback::Ticket) -> Option<(i64, i64)> {
        self.playback_file(t)?;
        let entry = self.shelf.assets.get_mut(&t.message)?;
        if entry.listened || !matches!(entry.kind, 3 | 5) { return None; }
        entry.listened = true;
        Some((t.shelf?.chat, t.message))
    }
    pub fn source_chat(&self, epoch: i32, arg: &str) -> Option<(i64, i64, bool)> {
        let (generation, raw) = arg.split_once(':')?;
        let id = raw.parse::<i64>().ok().filter(|id| *id > 0)?;
        (epoch == self.epoch && self.media_chat != 0 && self.active_shelf.is_some_and(|kind| kind != GROUPS)
            && generation.parse::<u64>() == Ok(self.shelf.generation) && self.shelf.messages.contains(&id))
            .then_some((self.media_chat, id, self.own))
    }
    pub fn busy(&self) -> bool {
        !self.network.is_empty() || self.shelf.thumbnails.missing().next().is_some()
    }
    pub fn offer(&self, pool: &mut downloads::Pool) {
        for &id in self.network.iter().take(3) {
            pool.offer(id, 6, downloads::PROFILE);
        }
        for id in self.shelf.thumbnails.missing().take(3) {
            pool.offer(id, 7, downloads::PROFILE);
        }
    }
    #[cfg(target_os = "android")]
    pub fn shelf_pending(&self, pool: &downloads::Pool, decoder: Option<decoders::ShelfFlight>) -> Option<ShelfPending> {
        let kind = self.active_shelf.filter(|&kind| grid_shelf(kind))?;
        let thumbs = &self.shelf.thumbnails;
        let wanted = |id: i64| id > 0 && thumbs.wanted.contains(&id) && !thumbs.blocked.contains(&id);
        let mut keys = [0; downloads::CAPACITY + 1];
        let network = pool.active_ids().filter(|&id| {
            wanted(id) && thumbs.files.get(&id).is_some_and(String::is_empty)
        });
        let decode = decoder.filter(|flight| {
            flight.epoch == self.epoch && flight.generation == self.shelf.generation
                && wanted(flight.id) && thumbs.files.get(&flight.id).is_some_and(|p| !p.is_empty())
        }).map(|flight| flight.id);
        let mut n = 0;
        for id in network.chain(decode) {
            if n == keys.len() || keys[..n].contains(&id) { continue; }
            keys[n] = id;
            n += 1;
        }
        // Equivalent pool orders are the same edge, and zero pads the tail.
        keys[..n].sort_unstable();
        Some(ShelfPending { epoch: self.epoch, generation: self.shelf.generation, kind: kind as i32, keys })
    }

    pub fn completed(&mut self, id: i64, file: Option<&Value>) {
        self.shelf.thumbnails.complete(id, file);
        if !self.network.contains(&id) {
            return;
        }
        self.network.retain(|n| *n != id);
        if let Some(v) = file
            .filter(|f| num(&f["size"]).max(num(&f["expected_size"])) <= downloads::PROFILE as i64)
        {
            self.queue.push_back((id, s(&v["local"]["path"]).into()));
        } else {
            self.requested.remove(&id);
        }
    }
    pub fn next(&mut self) -> Option<decoders::Job> {
        self.queue
            .pop_front()
            .map(|(id, path)| decoders::Job::Profile(self.epoch, id, path))
            .or_else(|| {
                self.shelf.thumbnails.next().map(|(id,path)|
                    decoders::Job::ShelfThumbnail(self.epoch,self.shelf.generation,id,path))
            })
    }
    pub fn finish_shelf(
        &mut self,
        epoch: i32,
        generation: u64,
        id: i64,
        pixels: Option<image::RgbaImage>,
        permit: decoders::Permit,
        emit: &impl Fn(Update),
    ) {
        if epoch != self.epoch || generation != self.shelf.generation
            || !self.shelf.thumbnails.wanted.contains(&id) { return; }
        if let Some(img) = pixels {
            emit(Update::GalleryShelfImage(epoch,generation,id,img,permit));
        } else {
            self.shelf.thumbnails.blocked.insert(id);
        }
    }
    pub fn finish(
        &mut self,
        epoch: i32,
        id: i64,
        pixels: Option<image::RgbaImage>,
        permit: decoders::Permit,
        emit: &impl Fn(Update),
    ) {
        if epoch == self.epoch {
            if let Some(img) = pixels {
                emit(Update::GalleryImage(epoch, id, img, permit))
            } else {
                self.requested.remove(&id);
            }
        }
    }
    pub fn event(
        &mut self,
        c: &Client,
        v: &Value,
        inbox: &mut Inbox,
        emit: &impl Fn(Update),
    ) -> bool {
        if v["@type"] == "updateAuthorizationState" &&
            matches!(s(&v["authorization_state"]["@type"]), "authorizationStateLoggingOut" |
                "authorizationStateWaitPhoneNumber" | "authorizationStateClosed") {
            self.saved_groups = Default::default();
        }
        if v["chat_id"] == self.media_chat {
            match s(&v["@type"]) {
                "updateDeleteMessages" if v["from_cache"] != true => {
                    for n in list(&v["message_ids"]) {
                        self.shelf.assets.remove(&num(n));
                        self.shelf.messages.remove(&num(n));
                    }
                }
                "updateMessageContent" => { self.shelf.assets.remove(&num(&v["message_id"])); }
                _ => {}
            }
        }
        if v["@type"] == "updateSavedMessagesTopic" {
            self.saved_groups.observe(&v["topic"]);
            if !self.saved_groups.loading { self.saved_groups(c, emit); }
            return true;
        }
        if v["@type"] == "updateProfileAccentColors" {
            for color in list(&v["colors"]) {
                self.colors.insert(
                    num(&color["id"]),
                    list(&color["dark_theme_colors"]["background_colors"])
                        .map(|x| num(x) as u32)
                        .collect(),
                );
            }
        }
        let Some(e) = v["@extra"]["gallery"].as_i64() else {
            return false;
        };
        if e != self.epoch as i64 {
            return true;
        }
        let k = s(&v["@extra"]["kind"]);
        if k == "results" {
            if let Some((ticket, outcome)) = gallery_search_reply(self.epoch, v) {
                emit(Update::GallerySearch(ticket, outcome));
            }
            return true;
        }
        if (k == "group" || shelf_of(k).is_some()) && !self.shelf.accepts(&v["@extra"]) {
            return true;
        }
        let post = |name: &str, mut data: Value| {
            if name == "shelf" {
                // A second switch can happen while the UI event is queued.
                data["generation"] = v["@extra"]["shelf"].clone();
            }
            emit(Update::Gallery(e as i32, name.into(), data))
        };
        if k == "saved" && self.own {
            let chat_id = num(&v["id"]);
            if chat_id != 0 && num(&v["type"]["user_id"]) == self.uid {
                post("shelves-ready", Value::Null);
                self.load_shelves(c, chat_id);
                self.saved_groups(c, emit);
                self.load_saved_groups(c);
            } else {
                post("error", json!("saved"));
            }
            return true;
        }
        if k == "saved-topics" && self.own {
            self.saved_groups.loading = false;
            if v["@type"] == "error" && v["code"] == 404 {
                self.saved_groups.exhausted = true;
            }
            self.saved_page_error=v["@type"]=="error" && v["code"]!=404;
            self.saved_groups(c,emit);
            return true;
        }
        if let Some(id) = k.strip_prefix("saved-kind:").and_then(|s| s.parse::<i64>().ok()) {
            self.saved_groups.pending.remove(&id);
            if v["@type"] == "chat" {
                let t = &v["type"];
                let group = t["@type"]=="chatTypeBasicGroup" || (t["@type"]=="chatTypeSupergroup" && t["is_channel"]!=true);
                self.saved_groups.kinds.insert(id,group);
                if group {
                    self.saved_groups.cards.insert(id,(s(&v["title"]).into(),v["photo"]["small"].clone()));
                }
            } else {
                // Inaccessible/offline is not proof of an empty shelf.
                self.saved_groups.failed.insert(id);
            }
            self.saved_groups(c, emit);
            return true;
        }
        if let Some(i) = k.strip_prefix("count:").and_then(|i| i.parse::<usize>().ok()) {
            if i == GROUPS {
                if let Some(ids)=v["chat_ids"].as_array() {
                    post("count", json!([i, num(&v["total_count"]).max(ids.len() as i64)]));
                }
            } else if let Some(filter) = SHELVES.get(i) {
                if let Some(n) = v["count"].as_i64().filter(|n| *n > 0) {
                    post("count", json!([i, n]));
                } else {
                    // Cached positive counts are enough for presence. A local
                    // zero or an unknown count needs one real message probe.
                    self.send(c, &format!("probe:{i}"), media_search(self.media_chat, filter, 0, 1));
                }
            }
            return true;
        }
        if k == "changed" {
            emit(Update::Notice(if v["@type"] == "error" {
                "Telegram отклонил действие"
            } else {
                "Готово"
            }));
            return true;
        }
        if v["@type"] == "error" {
            if let Some(i) = shelf_of(k) {
                post("shelf", json!({"kind":i,"items":[],"more":false,"failed":true}));
                return true;
            }
            if matches!(
                k,
                "gifts" | "stories" | "archive" | "created" | "muted"
            ) {
                post("error", json!(k))
            }
            return true;
        }
        if let Some(i) = k.strip_prefix("probe:").and_then(|i| i.parse::<usize>().ok()) {
            if let Some(n) = probed_count(v) { post("count", json!([i, n])); }
            return true;
        }
        if let Some(i) = shelf_of(k) {
            let mut items = vec![];
            let mut cursor = String::new();
            if i == GROUPS {
                let ids = list(&v["chat_ids"]).map(num).collect::<Vec<_>>();
                for &id in &ids {
                    if self.groups.insert(id) {
                        self.send(c, "group", json!({"@type":"getChat","chat_id":id}));
                    }
                }
                if ids.len() >= 30 {
                    cursor = ids.last().unwrap().to_string();
                }
            } else {
                for m in list(&v["messages"]) {
                    let ct = &m["content"];
                    let id = num(&m["id"]);
                    // Paginated results can overlap. A thumbnail file id,
                    // unlike a message id, can be shared by multiple posts.
                    if id <= 0 || m["chat_id"] != self.media_chat || !self.shelf.messages.insert(id) {
                        continue;
                    }
                    let (kind, file, _) = playback::source(m);
                    if matches!(kind, 1..=6) && file > 0 {
                        inbox.originals.remember_message(m);
                        self.shelf.assets.insert(id, ShelfAsset { kind, file,
                            listened: m["is_outgoing"] == true || ct["is_listened"] == true || ct["is_viewed"] == true });
                    }
                    if grid_shelf(i) {
                        let f = match s(&ct["@type"]) {
                            "messagePhoto" => size(&ct["photo"]),
                            "messageVideo" => &ct["video"]["thumbnail"]["file"],
                            "messageAnimation" => &ct["animation"]["thumbnail"]["file"],
                            _ => continue,
                        };
                        let thumb = if playback::allowed(m) { self.shelf.thumbnails.insert(f) } else { 0 };
                        let ratio = if kind > 0 { attachments::ratio(ct) } else { 0 };
                        items.push(json!({"key":thumb.to_string(),"msg":id.to_string(),"chat":self.media_chat.to_string(),
                            "kind":kind,"ratio":ratio,"title":s(&ct["caption"]["text"]),
                            "save":m["can_be_saved"]==true,"outgoing":m["is_outgoing"]==true,
                            "video":matches!(kind, 2 | 4),"date":m["date"]}));
                    } else if let Some((title, detail)) = row(i, m) {
                        items.push(json!({"key":id.to_string(),"title":title,"detail":detail,"message":id.to_string(),
                            "chat":self.media_chat.to_string(),"kind":kind}));
                    }
                }
                let from = num(&v["next_from_message_id"]);
                if from != 0 {
                    cursor = from.to_string();
                }
            }
            let more = self.shelf.advance(cursor.parse().unwrap_or_default());
            if more {
                self.next.insert(k.into(), cursor);
            } else if i!=GROUPS && self.shelf.messages.is_empty() && probed_count(v)==Some(0) {
                post("count",json!([i,0]));
            }
            post("shelf", json!({"kind":i,"items":items,"more":more}));
            return true;
        }
        match k {
            "group" => {
                let id = num(&v["id"]);
                let channel = v["type"]["is_channel"] == true;
                let photo = self.shelf.thumbnails.insert(&v["photo"]["small"]);
                post("shelf", json!({"kind":GROUPS,"items":[{"key":id.to_string(),"title":v["title"],"detail":if channel {"Канал"} else {"Группа"},"pic":photo.to_string(),"chat":id.to_string()}]}));
            }
            "user" => {
                let status = gallery_user_presence(&v["status"], chrono::Utc::now().timestamp());
                let status_type = &v["emoji_status"]["type"];
                let style = if status_type["@type"] == "emojiStatusTypeUpgradedGift" {
                    status_type
                } else {
                    &v["upgraded_gift_colors"]
                };
                let custom=super::dock::emoji_id(v);
                if custom!=0 && status_type["@type"]!="emojiStatusTypeUpgradedGift" {
                    self.send(c,"custom-status",json!({"@type":"getCustomEmojiStickers","custom_emoji_ids":[custom]}));
                }
                let gift = s(&style["gift_name"]);
                for (key, field) in [
                    ("model", "model_custom_emoji_id"),
                    ("symbol", "symbol_custom_emoji_id"),
                ] {
                    if !style[field].is_null() && (key!="model" || custom==0 || status_type["@type"]=="emojiStatusTypeUpgradedGift") {
                        self.send(c,key,json!({"@type":"getCustomEmojiStickers","custom_emoji_ids":[style[field]]}));
                    }
                }
                if !gift.is_empty() {
                    self.send(c, "badge", json!({"@type":"getUpgradedGift","name":gift}));
                }
                emit(Update::GalleryUser(
                    e as i32,
                    json!({"phone":v["phone_number"],"username":v["usernames"]["active_usernames"][0],"premium":v["is_premium"],"colors":self.colors.get(&num(&v["profile_accent_color_id"])),"backdrop":style["backdrop_colors"],"palette":v["upgraded_gift_colors"]["dark_theme_colors"]}),
                    status,
                ));
            }
            "custom-status" => post("model", json!(self.file(c,&v["stickers"][0]["thumbnail"]["file"]))),
            "model" | "symbol" => post(
                k,
                json!(self.file(c, &v["stickers"][0]["thumbnail"]["file"])),
            ),
            kind if kind.starts_with("gift:") => {
                let file = self.file(c, &v["model"]["sticker"]["thumbnail"]["file"]);
                if file > 0 {
                    post("gift-art", json!([kind, file]));
                }
            }
            "badge" => {
                post("backdrop", v["backdrop"]["colors"].clone());
                for (key, field) in [("model", "model"), ("symbol", "symbol")] {
                    post(
                        key,
                        json!(self.file(c, &v[field]["sticker"]["thumbnail"]["file"])),
                    );
                }
            }
            "full" => {
                self.channel = num(&v["personal_chat_id"]);
                if self.channel != 0 {
                    self.send(
                        c,
                        "personal",
                        json!({"@type":"getChat","chat_id":self.channel}),
                    );
                }
                let a = &v["first_profile_audio"];
                let d = &v["birthdate"];
                let date = if d.is_object() {
                    format!(
                        "{:02}.{:02}{}",
                        num(&d["day"]),
                        num(&d["month"]),
                        if num(&d["year"]) > 0 {
                            format!(".{}", d["year"])
                        } else {
                            String::new()
                        }
                    )
                } else {
                    String::new()
                };
                post(
                    k,
                    json!({"has_channel":self.channel!=0,"bio":v["bio"]["text"],"birthday":date,"song":([s(&a["title"]),s(&a["performer"])].into_iter().filter(|x|!x.is_empty()).collect::<Vec<_>>().join(" — "))}),
                );
            }
            "personal" => {
                let group = num(&v["type"]["supergroup_id"]);
                if group > 0 {
                    self.send(
                        c,
                        "members",
                        json!({"@type":"getSupergroupFullInfo","supergroup_id":group}),
                    );
                }
                let photo = self.file(c, &v["photo"]["small"]);
                post(
                    k,
                    json!([
                        v["title"],
                        preview(&v["last_message"]),
                        v["last_message"]["date"],
                        photo
                    ]),
                );
            }
            "members" => post(k, v["member_count"].clone()),
            "muted" => self.send(c, "chat", json!({"@type":"getChat","chat_id":self.uid})),
            "chat" => {
                self.settings = v["notification_settings"].clone();
                post(
                    k,
                    json!([
                        num(&self.settings["mute_for"]) > 0,
                        self.settings["use_default_sound"] == false
                            && (self.settings["sound_id"] == "0" || self.settings["sound_id"] == 0),
                        self.settings["show_preview"]
                    ]),
                );
            }
            "created" => {
                post("done", json!(true));
                self.send(
                    c,
                    "albums",
                    json!({"@type":"getChatStoryAlbums","chat_id":self.uid}),
                );
            }
            "albums" => post(
                k,
                json!(list(&v["albums"])
                    .map(|a| json!([a["id"], a["name"]]))
                    .collect::<Vec<_>>()),
            ),
            "photos" | "stories" | "archive" | "gifts" => {
                let gifts = matches!(k, "gifts");
                let field = if gifts {
                    "gifts"
                } else if k == "photos" {
                    "photos"
                } else {
                    "stories"
                };
                let mut items = vec![];
                for x in list(&v[field]) {
                    if field != "photos" && !visible(x, self.own, gifts) {
                        continue;
                    }
                    if gifts {
                        if let Some(id) = x["received_gift_id"].as_str().filter(|s| !s.is_empty()) {
                            if !self.gift_ids.insert(id.to_owned()) { continue; }
                        }
                    } else if field == "stories" && !self.story_ids.insert((k=="archive",num(&x["id"]))) {
                        continue;
                    }
                    let label: String;
                    let f = if gifts {
                        let g = &x["gift"]["gift"];
                        let st = if g["model"].is_object() {
                            &g["model"]["sticker"]
                        } else {
                            &g["sticker"]
                        };
                        label = if g["title"].is_string() {
                            format!("{} #{}", s(&g["title"]), g["number"])
                        } else {
                            s(&st["emoji"]).into()
                        };
                        &st["thumbnail"]["file"]
                    } else if field == "photos" {
                        label = x["added_date"]
                            .as_i64()
                            .filter(|d| *d > 0)
                            .and_then(|d| chrono::DateTime::from_timestamp(d, 0))
                            .map(|d| {
                                d.with_timezone(&chrono::Local)
                                    .format("%d.%m.%Y")
                                    .to_string()
                            })
                            .unwrap_or_default();
                        size(x)
                    } else {
                        if k == "archive" && x["can_be_added_to_album"] != false {
                            self.archive.push(num(&x["id"]));
                        }
                        label = s(&x["caption"]["text"]).into();
                        let content = &x["content"];
                        if content["photo"].is_object() {
                            size(&content["photo"])
                        } else {
                            &content["video"]["thumbnail"]["file"]
                        }
                    };
                    let id = self.file(c, f);
                    let name = s(&x["gift"]["gift"]["name"]);
                    let file = if gifts && id == 0 && !name.is_empty() {
                        let key = format!("gift:{name}");
                        self.send(c, &key, json!({"@type":"getUpgradedGift","name":name}));
                        json!(key)
                    } else {
                        json!(id)
                    };
                    let sender = if gifts && x["is_private"] == false {
                        let id = num(&x["sender_id"]["user_id"]);
                        let portrait = inbox.portraits.get(&id).copied().unwrap_or_default();
                        inbox.media.request(c, portrait);
                        portrait
                    } else {
                        0
                    };
                    items.push(json!({"collectible":gifts && x["gift"]["gift"]["model"].is_object() && x["is_saved"]==true,"featured":x["is_pinned"]==true,"file":file,"sender":sender,"date":x["date"],"id":x["id"],"label":label,"albums":x["album_ids"],"video":x["content"]["video"].is_object(),"hidden":gifts&&x["is_saved"]!=true}));
                }
                let cursor = if k == "photos" {
                    self.photo_offset += items.len();
                    if !items.is_empty() && self.photo_offset < num(&v["total_count"]) as usize {
                        self.photo_offset.to_string()
                    } else {
                        String::new()
                    }
                } else if gifts {
                    s(&v["next_offset"]).to_owned()
                } else if field == "stories" && list(&v[field]).count() >= 30 {
                    num(&list(&v[field]).last().unwrap()["id"]).to_string()
                } else {
                    String::new()
                };
                let more = !cursor.is_empty() && (!gifts || self.gift_offsets.insert(cursor.clone()));
                if more {
                    self.next.insert(k.into(), cursor);
                }
                post(
                    k,
                    json!({"items":items,"more":more,"total":v["total_count"]}),
                );
            }
            _ => {}
        }
        true
    }
}
pub(super) fn decode_shelf(path: &str) -> Option<image::RgbaImage> {
    decode_bounded(path, SHELF_THUMB_EDGE, SHELF_THUMB_EDGE)
}

pub(super) fn decode(path: &str) -> Option<image::RgbaImage> {
    decode_bounded(path, 480, 640)
}

fn decode_bounded(path: &str, width: u32, height: u32) -> Option<image::RgbaImage> {
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > 4_000_000 {
        return None;
    }
    let mut r = image::ImageReader::new(std::io::BufReader::new(file))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(3000);
    limits.max_image_height = Some(3000);
    limits.max_alloc = Some(48 << 20);
    r.limits(limits);
    let img = r.decode().ok()?;
    if img.width() <= width && img.height() <= height {
        return Some(img.into_rgba8());
    }
    Some(img.thumbnail(width, height).into_rgba8())
}
pub(super) struct Prepared(pub(super) PathBuf);
impl Drop for Prepared {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
pub(super) fn prepare(path: &Path) -> Option<Prepared> {
    let mut r = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 << 20);
    r.limits(limits);
    let square = r.decode().ok()?.thumbnail(720, 720).to_rgb8();
    let mut canvas = image::RgbImage::new(720, 1280);
    image::imageops::overlay(
        &mut canvas,
        &square,
        (720 - square.width() as i64) / 2,
        (1280 - square.height() as i64) / 2,
    );
    let out = path.with_file_name(format!(
        "story-{}.jpg",
        chrono::Utc::now().timestamp_micros()
    ));
    // Only own a path after an exclusive create. Never overwrite the source.
    let mut file = std::fs::File::create_new(&out).ok()?;
    let photo = Prepared(out);
    let written = image::codecs::jpeg::JpegEncoder::new(&mut file).encode_image(&canvas);
    drop(file);
    written.ok()?;
    Some(photo)
}
#[test]
fn visibility() {
    assert!(!visible(&json!({"is_saved":false}), false, true));
    assert!(!visible(
        &json!({"is_posted_to_chat_page":true,"is_visible_only_for_self":true}),
        false,
        false
    ));
    assert!(visible(
        &json!({"is_saved":true,"is_private":true}),
        false,
        true
    ));
    assert!(visible(
        &json!({"is_visible_only_for_self":true}),
        true,
        false
    ));
}
#[test]
fn shelf_thumbnails_only_load_current_band() {
    let mut thumbs=ShelfThumbs::default();
    for id in 1..=100 {
        let file=json!({"id":id,"size":128,"local":{"is_downloading_completed":id==2,"path":"local.thumb"}});
        assert_eq!(thumbs.insert(&file),id);
    }
    assert!(thumbs.next().is_none() && thumbs.missing().next().is_none());
    let keys=(1..=100).map(|id|id.to_string()).collect::<Vec<_>>().join(",");
    thumbs.demand(&format!("2,2,1000,{keys}"));
    assert_eq!(thumbs.wanted.len(),SHELF_THUMB_LIMIT);
    assert!(thumbs.wanted.len()*SHELF_THUMB_EDGE as usize*SHELF_THUMB_EDGE as usize*4<=SHELF_THUMB_BUDGET);
    assert_eq!(thumbs.next(),Some((2,"local.thumb".into())));
    assert!(thumbs.next().is_none());
    assert!(!thumbs.missing().any(|id|id==2));
    thumbs.demand("100");
    assert_eq!(thumbs.missing().collect::<Vec<_>>(),[100]);
    thumbs.demand("2");
    assert_eq!(thumbs.next(),Some((2,"local.thumb".into())));
    thumbs.demand("");
    assert!(thumbs.missing().next().is_none() && thumbs.next().is_none());
}

#[test]
fn shelf_reopen_discards_old_responses_and_cursors_do_not_share_ids() {
    let mut shelf = ShelfSession::default();
    shelf.restart(1);
    let first = json!({"shelf":shelf.generation});
    assert!(shelf.accepts(&first));
    assert!(shelf.messages.insert(17));
    assert!(!shelf.messages.insert(17));
    assert!(shelf.advance(101));
    assert!(!shelf.advance(101));
    assert!(!shelf.advance(0));
    shelf.restart(2);
    assert!(shelf.advance(101));
    shelf.restart(3);
    assert!(!shelf.accepts(&first));
    assert!(shelf.messages.insert(17));
}

#[test]
fn empty_partial_shelf_page_is_not_evidence_for_hiding_the_tab() {
    assert_eq!(probed_count(&json!({"messages":[],"total_count":0,"next_from_message_id":77})), None);
    assert_eq!(probed_count(&json!({"messages":[],"total_count":0,"next_from_message_id":0})), Some(0));
    assert_eq!(probed_count(&json!({"messages":[{"id":12}],"total_count":0})), Some(1));
    assert_eq!(probed_count(&json!({"@type":"error","code":400})), None);
}

#[test]
fn profile_media_uses_resolved_chat_and_valid_shelves() {
    for (i, filter) in SHELVES.iter().enumerate() {
        let request = format!("{i}:12");
        assert_eq!(shelf_request(&request), Some((i, 12)));
        let query = media_search(42, filter, 513, 40);
        assert_eq!(query["chat_id"], 42);
        assert_eq!(query["filter"]["@type"], *filter);
        assert_eq!(query["from_message_id"], 513);
    }
    assert_eq!(shelf_request("6:13"), Some((GROUPS, 13)));
    assert_eq!(shelf_request("7:14"), None);
    assert_eq!(shelf_request("2"), None);
}

#[test]
fn shelf_playback_and_source_keep_scope_and_full_telegram_ids() {
    let chat = -100_212_345_678_i64;
    let message = 7_000_123_456_i64;
    let mut gallery = Gallery { epoch: 5, media_chat: chat, own: true, active_shelf: Some(3), ..Default::default() };
    gallery.shelf.restart(8);
    assert!(gallery.shelf.messages.insert(message));
    gallery.shelf.assets.insert(message, ShelfAsset { kind: 3, file: 37, listened: false });
    let t = playback::Ticket {
        shelf: Some(playback::ShelfOrigin { epoch: 5, generation: 8, kind: 3, chat }),
        chat: 0, generation: 12, message, seq: 2, version: 0, kind: 3,
    };
    assert_eq!(t.key(), "shelf:5:8:7000123456");
    assert_eq!(gallery.playback_file(t), Some(37));
    assert!(t.item(&Inbox::default()).is_none());
    assert_eq!(gallery.mark_listened(t), Some((chat, message)));
    assert_eq!(gallery.mark_listened(t), None);
    assert_eq!(gallery.source_chat(5, "8:7000123456"), Some((chat, message, true)));
    assert_eq!(gallery.source_chat(4, "8:7000123456"), None);
    assert_eq!(gallery.source_chat(5, "8:7000123457"), None);
    gallery.shelf.restart(9);
    assert_eq!(gallery.playback_file(t), None);
    assert_eq!(gallery.source_chat(5, "8:7000123456"), None);
    assert!(row(3, &json!({"content":{"@type":"messageVideoNote","video_note":{"duration":67}}})).unwrap().1.starts_with("1:07"));
}

#[test]
fn shelf_rows() {
    // UTF-16 offsets: the emoji before the link takes two units.
    let link = json!({"content":{"@type":"messageText","text":{"text":"😀 see example.org/a now",
        "entities":[{"offset":7,"length":13,"type":{"@type":"textEntityTypeUrl"}}]}}});
    assert_eq!(
        row(4, &link),
        Some(("example.org".into(), "example.org/a".into()))
    );
    let file = json!({"date":0,"content":{"@type":"messageDocument","document":{"file_name":"a.pdf","document":{"size":1536}}}});
    assert_eq!(row(1, &file).unwrap().0, "a.pdf");
    assert!(row(1, &file).unwrap().1.starts_with("1 КБ"));
    let song = json!({"content":{"@type":"messageAudio","audio":{"title":"","file_name":"t.mp3","performer":"P","duration":75}}});
    assert_eq!(row(2, &song), Some(("t.mp3".into(), "P · 1:15".into())));
    assert_eq!(row(4, &json!({"content":{"text":{"text":"no links"}}})), None);
    assert_eq!(shelf_of("m:6"), Some(6));
    assert_eq!(shelf_of("m:7"), None);
}

#[test]
fn saved_groups_distinguish_unknown_empty_and_known_sources() {
    let mut groups=SavedGroups::default();
    let topic=|id:i64, source:i64, order:&str| json!({"id":id,"order":order,
        "type":{"@type":"savedMessagesTopicTypeSavedFromChat","chat_id":source}});
    groups.observe(&topic(1,42,"12")); // DM is not a group.
    groups.observe(&topic(2,-100,"9"));
    assert_eq!(groups.count(),None);
    groups.exhausted=true;
    assert_eq!(groups.count(),None); // Await getChat; a channel also has a negative ID.
    groups.kinds.insert(-100,false);
    assert_eq!(groups.count(),Some(0));
    groups.observe(&topic(3,-101,"8")); groups.kinds.insert(-101,true);
    assert_eq!(groups.count(),Some(1));
    groups.observe(&topic(3,-101,"0"));
    assert_eq!(groups.count(),Some(0));
}
