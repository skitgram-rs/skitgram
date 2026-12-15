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
            if matches!(
                k,
                "gifts" | "stories" | "archive" | "created" | "muted" | "results"
            ) {
                post("error", json!(k))
            }
            return true;
        }
        match k {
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
