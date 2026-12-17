use super::*;
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Gallery {
    epoch: i32,
    uid: i64,
    own: bool,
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
}

// Requests for A can still be in flight after switching A → B → A.
// Only retain identifiers for the currently displayed shelf.
#[derive(Default)]
struct ShelfSession {
    generation: u64,
    messages: std::collections::HashSet<i64>,
}

impl ShelfSession {
    fn restart(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.messages.clear();
    }

    fn accepts(&self, extra: &Value) -> bool {
        extra["shelf"].as_u64() == Some(self.generation)
    }
}
/// Profile shelves in tab order: Медиа, Файлы, Музыка, Голосовые, Ссылки,
/// GIF. Index 6 is the groups in common, which has no message filter.
const SHELVES: [&str; 6] = [
    "searchMessagesFilterPhotoAndVideo",
    "searchMessagesFilterDocument",
    "searchMessagesFilterAudio",
    "searchMessagesFilterVoiceNote",
    "searchMessagesFilterUrl",
    "searchMessagesFilterAnimation",
];
const GROUPS: usize = 6;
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
            join(clock(num(&c["voice_note"]["duration"])), date),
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
impl Gallery {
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
            *self = Self {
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
            self.send(c, "chat", json!({"@type":"getChat","chat_id":id}));
            self.send(
                c,
                "albums",
                json!({"@type":"getChatStoryAlbums","chat_id":id}),
            );
            for kind in ["photos", "stories", "gifts"] {
                self.page(c, kind, "");
            }
            // Counts decide which shelves show; an empty shelf gets no tab.
            if !own {
                for (i, filter) in SHELVES.iter().enumerate() {
                    self.send(c,&format!("count:{i}"),json!({"@type":"getChatMessageCount","chat_id":id,"filter":{"@type":filter},"return_local":false}));
                }
                self.send(c,&format!("count:{GROUPS}"),json!({"@type":"getGroupsInCommon","user_id":id,"offset_chat_id":0,"limit":1}));
            }
            return;
        }
        if self.epoch != e || self.uid <= 0 {
            return;
        }
        match k {
            "more" => {
                if let Some(cursor) = self.next.remove(arg) {
                    self.page(c, arg, &cursor)
                }
            }
            "archive" if self.own => self.page(c, k, ""),
            "media" if !self.own => {
                if let Some(i) = arg.parse::<usize>().ok().filter(|i| *i <= GROUPS) {
                    let key = format!("m:{i}");
                    self.shelf.restart();
                    self.groups.clear();
                    self.next.retain(|name, _| shelf_of(name).is_none());
                    self.page(c, &key, "");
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
            "search" if !arg.trim().is_empty() => self.send(
                c,
                "results",
                json!({"@type":"searchChatMessages","chat_id":self.uid,"query":arg,"limit":30}),
            ),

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
                json!({"@type":"searchChatMessages","chat_id":self.uid,"query":"","from_message_id":n,"offset":0,"limit":40,"filter":{"@type":SHELVES[i]}})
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
    pub fn busy(&self) -> bool {
        !self.network.is_empty()
    }
    pub fn offer(&self, pool: &mut downloads::Pool) {
        for &id in self.network.iter().take(3) {
            pool.offer(id, 6, downloads::PROFILE);
        }
    }
    pub fn completed(&mut self, id: i64, file: Option<&Value>) {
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
        if (k == "group" || shelf_of(k).is_some()) && !self.shelf.accepts(&v["@extra"]) {
            return true;
        }
        let post = |name: &str, data: Value| emit(Update::Gallery(e as i32, name.into(), data));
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
                post("shelf", json!({"kind":i,"items":[],"more":false}));
                return true;
            }
            if matches!(
                k,
                "gifts" | "stories" | "archive" | "created" | "muted" | "results"
            ) {
                post("error", json!(k))
            }
            return true;
        }
        if let Some(i) = k.strip_prefix("count:").and_then(|i| i.parse::<usize>().ok()) {
            let n = if i == GROUPS { num(&v["total_count"]) } else { num(&v["count"]) };
            post("count", json!([i, n]));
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
                    if id == 0 || !self.shelf.messages.insert(id) {
                        continue;
                    }
                    if grid_shelf(i) {
                        let f = match s(&ct["@type"]) {
                            "messagePhoto" => size(&ct["photo"]),
                            "messageVideo" => &ct["video"]["thumbnail"]["file"],
                            "messageAnimation" => &ct["animation"]["thumbnail"]["file"],
                            _ => continue,
                        };
                        let file = self.file(c, f);
                        items.push(json!({"key":file.to_string(),"id":id,"video":ct["@type"]=="messageVideo","date":m["date"]}));
                    } else if let Some((title, detail)) = row(i, m) {
                        items.push(json!({"key":id.to_string(),"title":title,"detail":detail}));
                    }
                }
                let from = num(&v["next_from_message_id"]);
                if from != 0 && list(&v["messages"]).next().is_some() {
                    cursor = from.to_string();
                }
            }
            let more = !cursor.is_empty();
            if more {
                self.next.insert(k.into(), cursor);
            }
            post("shelf", json!({"kind":i,"items":items,"more":more}));
            return true;
        }
        match k {
            "group" => {
                let id = num(&v["id"]);
                let channel = v["type"]["is_channel"] == true;
                let photo = self.file(c, &v["photo"]["small"]);
                post("shelf", json!({"kind":GROUPS,"items":[{"key":id.to_string(),"title":v["title"],"detail":if channel {"Канал"} else {"Группа"},"pic":photo.to_string(),"chat":id.to_string()}]}));
            }
            "user" => {
                let status = presence::user_label(&v["status"], chrono::Utc::now().timestamp());
                let status_type = &v["emoji_status"]["type"];
                let style = if status_type["@type"] == "emojiStatusTypeUpgradedGift" {
                    status_type
                } else {
                    &v["upgraded_gift_colors"]
                };
                let gift = s(&style["gift_name"]);
                for (key, field) in [
                    ("model", "model_custom_emoji_id"),
                    ("symbol", "symbol_custom_emoji_id"),
                ] {
                    if !style[field].is_null() {
                        self.send(c,key,json!({"@type":"getCustomEmojiStickers","custom_emoji_ids":[style[field]]}));
                    }
                }
                if !gift.is_empty() {
                    self.send(c, "badge", json!({"@type":"getUpgradedGift","name":gift}));
                }
                post(
                    k,
                    json!({"phone":v["phone_number"],"username":v["usernames"]["active_usernames"][0],"premium":v["is_premium"],"status":status,"colors":self.colors.get(&num(&v["profile_accent_color_id"])),"backdrop":style["backdrop_colors"],"palette":v["upgraded_gift_colors"]["dark_theme_colors"]}),
                );
            }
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
            "results" => post(
                k,
                json!(list(&v["messages"])
                    .map(body)
                    .collect::<Vec<_>>()
                    .join("\n\n")),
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
                    items.push(json!({"file":file,"sender":sender,"date":x["date"],"id":x["id"],"label":label,"albums":x["album_ids"],"video":x["content"]["video"].is_object(),"hidden":gifts&&x["is_saved"]!=true}));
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
                let more = !cursor.is_empty();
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
pub(super) fn decode(path: &str) -> Option<image::RgbaImage> {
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
    if img.width() <= 480 && img.height() <= 640 {
        return Some(img.into_rgba8());
    }
    Some(img.thumbnail(480, 640).into_rgba8())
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
fn shelf_reopen_discards_old_responses_and_cursors_do_not_share_ids() {
    let mut shelf = ShelfSession::default();
    shelf.restart();
    let first = json!({"shelf":shelf.generation});
    assert!(shelf.accepts(&first));
    assert!(shelf.messages.insert(17));
    assert!(!shelf.messages.insert(17));
    shelf.restart();
    shelf.restart();
    assert!(!shelf.accepts(&first));
    assert!(shelf.messages.insert(17));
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
