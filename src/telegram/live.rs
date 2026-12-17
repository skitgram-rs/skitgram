//! Single-account client. Only the worker sees TDLib JSON or real IDs.
use super::{native::Client, AuthorizationState as State};
use crate::domain::{ChatId, ChatSummary, MessageView};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender},
    time::{Duration, Instant},
};

mod account;
mod attachments;
mod decoders;
mod dialogs;
mod downloads;
mod gallery;
mod heights;
mod history;
mod planner;
mod playback;
#[doc(hidden)]
pub use attachments::{circle_mask, round_preview};
mod bridge;
mod photo;
mod presence;
use account::{AccountState, Profile};
mod sync;
use crate::domain::Delivery;
pub use bridge::bind;
#[cfg(feature = "history-lab")]
pub use bridge::lab;
use sync::{Media, Meta};

enum Command {
    Unlock(String),
    Submit(State, String),
    Refresh,
    History(i32, u64),
    Gallery(i32, i32, String, String),
    Fetch(playback::Ticket),
    Listened(playback::Ticket),
    Recorded(i32, PathBuf, bool, i32, bool, Option<i64>),
    Peer(i32),
    Send(i32, String, Option<i64>),
    Manage(i32, Vec<i64>, Option<i32>),
    Message(i32, i64, MessageOp),
    Seen(i32, u64, u32, Vec<i64>),
    Retry(u64),
    Jump(i32, u64, u64, i64),
    Reset(u64),
    Settings,
    Save(Profile),
    Toggle(i32),
    RemoveKey,
    Saved,
    Calls,
    RemoveCalls(Vec<(i32, i64)>),
    CallLink,
    AddByName(String),
    Invite(Vec<i32>, String),
    Contacts,
    Contact(i32),
    List(i32, u64),
    Batch(crate::ChatAction, Vec<i32>, i32),
    PostPhoto(PathBuf),
    Avatar(PathBuf),
    Back,
    Logout,
    Stop,
}
/// One action on a single message from the message menu.
#[derive(Debug, Clone, PartialEq)]
enum MessageOp {
    Pin,
    Edit(String),
    React(String),
}
enum Update {
    Status(i32, String, bool),
    Thumb(u64, attachments::Key, image::RgbaImage, decoders::Permit),
    Evict(u64, Vec<attachments::Key>),
    Connection(&'static str),
    Stage(State),
    Legacy(bool),
    Profile(Profile),
    Save(bool, &'static str),
    Alert(i32, bool),
    Folders(Vec<String>),
    Calls(Vec<(i32, String, String, i64, i64, i64, bool, bool)>),
    Contacts(Vec<(i32, String, String, i64)>),
    CallLink(String),
    RemovedCalls(i32, Vec<i64>),
    Open(i32, String),
    Archive(i32, String),
    ArchiveCount(i32, i32),
    Notice(&'static str),
    Rows(i32, u64, dialogs::Patch),
    Invalidate(i32),
    Photo(i64, Vec<u8>, Option<i64>, decoders::Permit),
    Settings(&'static str, String),
    Rejected(i32, String),
    Me(String, String, i64, i32),
    Gallery(i32, String, Value),
    GalleryImage(i32, i64, image::RgbaImage, decoders::Permit),
    Player(
        playback::Ticket,
        playback::MediaFile,
        Option<(image::RgbaImage, decoders::Permit)>,
    ),
    Peer(i32, String),
    History(history::Patch),
    End(&'static str),
}

fn app_credentials() -> (i32, &'static str) {
    let app = include_bytes!(concat!(env!("OUT_DIR"), "/app.bin"));
    (
        i32::from_le_bytes(app[..4].try_into().unwrap()),
        std::str::from_utf8(&app[4..]).unwrap(),
    )
}
fn parameters(dir: &Path, phrase: &str) -> Value {
    let (id, hash) = app_credentials();
    json!({"@type":"setTdlibParameters","@extra":"parameters",
        "database_directory":dir,"files_directory":dir.join("files"),
        "database_encryption_key":STANDARD.encode(phrase.as_bytes()),
        "use_file_database":true,"use_chat_info_database":true,
        "use_message_database":true,"use_secret_chats":false,"use_test_dc":false,
        "api_id":id,"api_hash":hash,"system_language_code":"ru",
        "device_model":if cfg!(target_os="android"){"Android"}else{"PC"},
        "system_version":std::env::consts::OS,"application_version":env!("CARGO_PKG_VERSION")})
}

fn state(name: &str) -> State {
    match name {
        "authorizationStateWaitTdlibParameters" => State::WaitingForParameters,
        "authorizationStateWaitPhoneNumber" => State::WaitingForPhone,
        "authorizationStateWaitEmailAddress" => State::WaitingForEmail,
        "authorizationStateWaitEmailCode" => State::WaitingForEmailCode,
        "authorizationStateWaitCode" => State::WaitingForCode,
        "authorizationStateWaitPassword" => State::WaitingForPassword,
        "authorizationStateWaitRegistration" => State::WaitingForRegistration,
        "authorizationStateWaitOtherDeviceConfirmation" => State::WaitingForOtherDeviceConfirmation,
        "authorizationStateReady" => State::Ready,
        "authorizationStateLoggingOut" | "authorizationStateClosing" => State::LoggingOut,
        "authorizationStateClosed" => State::Closed,
        _ => State::Other(String::new()),
    }
}
fn auth(stage: &State, input: &str) -> Option<Value> {
    let s = input.trim();
    if input.is_empty() {
        return None;
    }
    let mut v = match stage {
        State::WaitingForPhone => {
            let phone: String = s
                .chars()
                .filter(|c| !matches!(c, ' ' | '-' | '(' | ')'))
                .collect();
            let digits = phone.strip_prefix('+')?;
            if !(6..=15).contains(&digits.len()) || !digits.bytes().all(|n| n.is_ascii_digit()) {
                return None;
            }
            json!({"@type":"setAuthenticationPhoneNumber","phone_number":phone})
        }
        State::WaitingForEmail if s.contains('@') => {
            json!({"@type":"setAuthenticationEmailAddress","email_address":s})
        }
        State::WaitingForEmailCode if !s.is_empty() => {
            json!({"@type":"checkAuthenticationEmailCode","code":{"@type":"emailAddressAuthenticationCode","code":s}})
        }
        State::WaitingForCode if !s.is_empty() => {
            json!({"@type":"checkAuthenticationCode","code":s})
        }
        State::WaitingForPassword => {
            json!({"@type":"checkAuthenticationPassword","password":input})
        }
        _ => return None,
    };
    v["@extra"] = json!("auth");
    Some(v)
}
fn error(v: &Value) -> &'static str {
    if v["code"] == 429 {
        return "Слишком много попыток. Попробуйте позже.";
    }
    match v["message"].as_str().unwrap_or("") {
        "PHONE_NUMBER_INVALID" => "Проверьте номер и код страны.",
        "PHONE_CODE_INVALID" | "EMAIL_CODE_INVALID" => "Проверьте код подтверждения.",
        "PHONE_CODE_EXPIRED" => "Код истёк. Начните вход заново.",
        "PASSWORD_HASH_INVALID" => "Неверный пароль Telegram.",
        "API_ID_INVALID" => "Telegram отклонил реквизиты приложения.",
        _ if v["@extra"] == "parameters" => "База не открылась. Проверьте фразу и доступ к папке.",
        _ => "Запрос не выполнен. Проверьте соединение и повторите.",
    }
}

#[derive(Default)]
struct Handles {
    ids: Vec<ChatId>,
    index: HashMap<ChatId, i32>,
}
impl Handles {
    fn insert(&mut self, id: ChatId) -> i32 {
        if let Some(h) = self.index.get(&id) {
            return *h;
        }
        self.ids.push(id);
        let h = i32::try_from(self.ids.len()).expect("Too many chats");
        self.index.insert(id, h);
        h
    }
    fn resolve(&self, h: i32) -> Option<ChatId> {
        self.ids
            .get(usize::try_from(h).ok()?.checked_sub(1)?)
            .copied()
    }
}
fn message_body(m: &Value) -> String {
    let c = &m["content"];
    let name = |v: &Value| v.as_str().unwrap_or("").trim().to_owned();
    if c["@type"] == "messageDocument" && m["can_be_saved"] != false {
        let file = name(&c["document"]["file_name"]);
        if !file.is_empty() {
            return file;
        }
    }
    if c["@type"] == "messageAudio" {
        let a = &c["audio"];
        let title = name(&a["title"]);
        let artist = name(&a["performer"]);
        let file = name(&a["file_name"]);
        if !title.is_empty() {
            return if artist.is_empty() {
                title
            } else {
                format!("{artist} — {title}")
            };
        }
        if !file.is_empty() {
            return file;
        }
    }
    body(m)
}
fn body(m: &Value) -> String {
    if m["content"]["@type"] == "messageAnimatedEmoji" {
        return m["content"]["emoji"].as_str().unwrap_or("❤️").into();
    }
    let c = &m["content"];
    if let Some(label) = attachments::label(c) {
        return match c["caption"]["text"].as_str().filter(|s| !s.is_empty()) {
            Some(caption) => format!("{label}\n{caption}"),
            None => label,
        };
    }
    for field in [&c["text"]["text"], &c["caption"]["text"]] {
        if let Some(s) = field.as_str().filter(|s| !s.is_empty()) {
            return s.into();
        }
    }
    match c["@type"].as_str().unwrap_or("") {
        "messagePhoto" => "Фото",
        "messageVideo" => "Видео",
        "messageSticker" => "Стикер",
        "messageVoiceNote" => "Голосовое сообщение",
        "messageVideoNote" => "Видеосообщение",
        "messageDocument" => "Документ",
        "messageAudio" => "Аудио",
        "messageAnimation" => "GIF",
        "messagePoll" => "Опрос",
        "messageCall" => "Звонок",
        "messageLocation" => "Геопозиция",
        _ => "Сообщение",
    }
    .into()
}
fn preview(m: &Value) -> String {
    let c = &m["content"];
    let mut text = [
        &c["text"]["text"],
        &c["caption"]["text"],
        &c["document"]["file_name"],
        &c["audio"]["title"],
        &c["audio"]["file_name"],
        &c["sticker"]["emoji"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .find(|s| !s.trim().is_empty())
    .unwrap_or("")
    .split_whitespace()
    .collect::<Vec<_>>()
    .join(" ");
    if text.is_empty() {
        text = match c["@type"].as_str().unwrap_or("") {
            "messagePhoto" => "Изображение".into(),
            "messageVoiceNote" => {
                let t = c["voice_note"]["duration"].as_u64().unwrap_or(0);
                format!("🎙 Голосовое {}:{:02}", t / 60, t % 60)
            }
            "messageVideo" => "Видео".into(),
            "messageVideoNote" => "Видеосообщение".into(),
            "messageAnimation" => "▶".into(),
            _ if attachments::label(c).is_some() => "📎".into(),
            _ => body(m),
        };
    }
    if let Some((end, _)) = text.char_indices().nth(240) {
        text.truncate(end);
        text.push('…');
    }
    text
}

/// A chat that keeps the scope default is shown as not muted.
fn muted(n: &Value) -> bool {
    n["use_default_mute_for"] != true && n["mute_for"].as_i64().unwrap_or(0) > 0
}

fn summary(c: &Value) -> Option<ChatSummary> {
    Some(ChatSummary {
        id: c["id"].as_i64()?,
        title: c["title"].as_str()?.into(),
        last_message: c["last_message"]
            .as_object()
            .map(|_| preview(&c["last_message"])),
        unread_count: c["unread_count"].as_u64().unwrap_or(0) as u32,
        is_muted: muted(&c["notification_settings"]),
    })
}
fn message(v: &Value, chat_id: i64, names: &HashMap<i64, String>) -> Option<MessageView> {
    if v["chat_id"] != chat_id {
        return None;
    }
    let sender = &v["sender_id"];
    let uid = sender["user_id"]
        .as_i64()
        .or_else(|| sender["chat_id"].as_i64())
        .unwrap_or(0);
    let voice = &v["content"]["voice_note"];
    let allowed = playback::allowed(v);
    let asset = playback::source(v);
    let preview = allowed
        .then(|| attachments::describe(&v["content"]))
        .flatten();
    Some(MessageView {
        thumbnail: attachments::preview_id(&preview),
        preview,
        ephemeral: v["self_destruct_type"].is_object(),
        media_version: asset.1 as i32,
        wave: voice["waveform"].as_str().unwrap_or_default().into(),
        bytes: voice["voice"]["size"]
            .as_u64()
            .unwrap_or(0)
            .max(voice["voice"]["expected_size"].as_u64().unwrap_or(0)),
        listened: v["content"]["is_listened"] == true || v["content"]["is_viewed"] == true,
        exportable: v["can_be_saved"] == true,
        id: v["id"].as_i64()?,
        chat_id,
        sender_id: uid,
        reply_id: (v["reply_to"]["@type"] == "messageReplyToMessage")
            .then(|| v["reply_to"]["message_id"].as_i64().unwrap_or(0)),
        reply_chat: v["reply_to"]["chat_id"]
            .as_i64()
            .filter(|id| *id != 0)
            .unwrap_or(chat_id),
        reply_name: String::new(),
        reply_text: v["reply_to"]["quote"]["text"]["text"]
            .as_str()
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        reply_requested: false,
        sender_name: names.get(&uid).cloned().unwrap_or_default(),
        asset,
        media_ratio: if allowed {
            attachments::ratio(&v["content"])
        } else {
            0
        },
        caption: v["content"]["caption"]["text"]
            .as_str()
            .unwrap_or("")
            .into(),
        sticker: v["content"]["@type"] == "messageSticker",
        sender_photo: 0,
        text: message_body(v),
        sent_at_unix: v["date"].as_i64().unwrap_or(0),
        outgoing: v["is_outgoing"].as_bool().unwrap_or(false),
        read: false,
        delivery: match v["sending_state"]["@type"].as_str() {
            Some("messageSendingStatePending") => Delivery::Pending,
            Some("messageSendingStateFailed") => Delivery::Failed,
            _ => Delivery::Sent,
        },
    })
}

#[derive(Default)]
struct Inbox {
    bots: std::collections::HashSet<i64>,
    statuses: HashMap<i64, Value>,
    online_until: HashMap<i64, i64>,
    composing: HashMap<i64, std::collections::BTreeMap<i64, Instant>>,
    list_index: i32,
    list_open: u64,
    dialogs: dialogs::Sent,
    own_user: i64,
    awaiting_list: bool,
    meta: HashMap<i64, Meta>,
    media: Media,
    originals: playback::Originals,
    revision: u32,
    seen: i64,
    retired: std::collections::HashSet<i64>,
    prepend: bool,
    handles: Handles,
    order: Vec<i64>,
    chats: HashMap<i64, ChatSummary>,
    portraits: HashMap<i64, i64>,
    names: HashMap<i64, String>,
    selected: Option<i64>,
    messages: Vec<MessageView>,
    history: history::History,
    generation: u64,
    dirty: bool,
    history_dirty: bool,
    pending: bool,
    more: bool,
}
impl Inbox {
    fn select(&mut self, id: Option<i64>) {
        self.selected = id;
        self.originals = Default::default();
        self.history = Default::default();
        self.history.planner.reset(true);
        self.retired.clear();
        self.seen = 0;
        self.prepend = false;
        self.generation += 1;
        self.messages.clear();
        self.pending = false;
        self.more = true;
        self.history_dirty = false;
    }
    fn receive(&mut self, v: &Value) {
        self.metadata(v);
        let kind = v["@type"].as_str().unwrap_or_default();
        if matches!(kind, "updateUserStatus" | "updateUser") {
            let (uid, status) = if kind == "updateUser" {
                (&v["user"]["id"], &v["user"]["status"])
            } else {
                (&v["user_id"], &v["status"])
            };
            if let Some(uid) = uid.as_i64() {
                if kind == "updateUser" && v["user"]["type"]["@type"] == "userTypeBot" {
                    self.dirty |= self.bots.insert(uid) && self.order.contains(&uid);
                }
                self.statuses.insert(uid, status.clone());
                let old = self.online_until.remove(&uid);
                if status["@type"] == "userStatusOnline" {
                    self.online_until
                        .insert(uid, status["expires"].as_i64().unwrap_or_default());
                }
                self.dirty |=
                    old != self.online_until.get(&uid).copied() && self.order.contains(&uid);
            }
        }
        let event = if kind == "updateNewMessage" {
            &v["message"]
        } else {
            v
        };
        if matches!(kind, "updateChatAction" | "updateNewMessage") {
            if let (Some(chat), Some(uid)) = (
                event["chat_id"].as_i64(),
                event["sender_id"]["user_id"].as_i64(),
            ) {
                if uid != self.own_user {
                    if v["action"]["@type"] == "chatActionTyping" {
                        self.dirty |= self
                            .composing
                            .entry(chat)
                            .or_default()
                            .insert(uid, Instant::now())
                            .is_none();
                    } else if let Some(users) = self.composing.get_mut(&chat) {
                        self.dirty |= users.remove(&uid).is_some();
                    }
                }
            }
        }
        match v["@type"].as_str().unwrap_or("") {
            "updateUser" => {
                let u = &v["user"];
                if let Some(id) = u["id"].as_i64() {
                    let file = self.media.file(&u["profile_photo"]["small"]);
                    self.portraits.insert(id, file);
                    self.history_dirty |= self.messages.iter().any(|m| m.sender_id == id);
                    self.dirty |= self
                        .order
                        .iter()
                        .any(|key| self.meta.get(key).is_some_and(|m| m.author_id == id));
                    self.names.insert(
                        id,
                        format!(
                            "{} {}",
                            u["first_name"].as_str().unwrap_or(""),
                            u["last_name"].as_str().unwrap_or("")
                        )
                        .trim()
                        .into(),
                    );
                }
            }
            "updateNewChat" | "chat" => {
                if let Some(c) = summary(if v["@type"] == "chat" { v } else { &v["chat"] }) {
                    self.dirty |= self.order.contains(&c.id);
                    self.chats.insert(c.id, c);
                }
            }
            "chats" => {
                self.awaiting_list = false;
                self.order = v["chat_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_i64)
                    .take(500)
                    .collect();
                self.dirty = true;
            }
            "updateChatLastMessage" | "updateChatReadInbox" | "updateChatTitle" => {
                if let Some(c) = v["chat_id"].as_i64().and_then(|id| self.chats.get_mut(&id)) {
                    if let Some(title) = v["title"].as_str() {
                        c.title = title.into()
                    }
                    if let Some(n) = v["unread_count"].as_u64() {
                        c.unread_count = n as u32
                    }
                    if let Some(m) = v.get("last_message") {
                        c.last_message = (!m.is_null()).then(|| preview(m))
                    }
                    self.dirty |= self.order.contains(&c.id);
                }
            }
            "updateChatNotificationSettings" => {
                if let Some(c) = v["chat_id"].as_i64().and_then(|id| self.chats.get_mut(&id)) {
                    let quiet = muted(&v["notification_settings"]);
                    if c.is_muted != quiet {
                        c.is_muted = quiet;
                        self.dirty |= self.order.contains(&c.id);
                    }
                }
            }
            "messages" => self.page(v),
            "updateNewMessage" => self.upsert(&v["message"]),
            "message" if v["@extra"]["send"].is_number() => self.upsert(v),
            "updateMessageSendSucceeded" | "updateMessageSendFailed"
                if self.selected.is_some() && self.selected == v["message"]["chat_id"].as_i64() =>
            {
                if let Some(old) = v["old_message_id"].as_i64() {
                    if v["message"]["id"] != old {
                        self.retired.insert(old);
                        if let Some(new) = v["message"]["id"].as_i64() {
                            self.history.replacements.push((old, new));
                        }
                    }
                    self.messages.retain(|m| m.id != old);
                }
                self.upsert(&v["message"]);
            }
            "updateDeleteMessages"
                if v["from_cache"] != true
                    && self.selected.is_some()
                    && v["chat_id"].as_i64() == self.selected =>
            {
                if let Some(ids) = v["message_ids"].as_array() {
                    for m in &mut self.messages {
                        if m.reply_chat == m.chat_id
                            && m.reply_id.is_some_and(|id| ids.iter().any(|n| *n == id))
                        {
                            m.reply_name.clear();
                            m.reply_text = "Сообщение удалено".into();
                            m.reply_requested = true;
                        }
                    }
                    if self
                        .history
                        .latest
                        .as_ref()
                        .is_some_and(|m| ids.iter().any(|id| *id == m.id))
                    {
                        self.history.latest = None;
                    }
                    self.retired.extend(ids.iter().filter_map(Value::as_i64));
                    self.messages.retain(|m| !ids.iter().any(|id| *id == m.id));
                    self.history_dirty = true;
                }
            }
            "updateMessageContentOpened"
                if self.selected.is_some() && v["chat_id"].as_i64() == self.selected =>
            {
                if let Some(m) = self
                    .messages
                    .iter_mut()
                    .find(|m| v["message_id"] == m.id && matches!(m.asset.0, 3 | 5))
                {
                    m.listened = true;
                    self.history_dirty = true;
                }
            }
            "updateMessageContent"
                if self.selected.is_some() && v["chat_id"].as_i64() == self.selected =>
            {
                if let Some(m) = self.messages.iter_mut().find(|m| v["message_id"] == m.id) {
                    let content = &v["new_content"];
                    let edited = json!({"content":content,"can_be_saved":m.exportable});
                    let allowed = !m.ephemeral && playback::allowed(&edited);
                    m.media_version = m.media_version.min(0).wrapping_sub(1);
                    if allowed {
                        self.originals.remember_message(&edited);
                    }
                    m.asset = if allowed {
                        playback::source(&edited)
                    } else {
                        (0, 0, 0)
                    };
                    m.preview = allowed.then(|| attachments::describe(content)).flatten();
                    m.thumbnail = attachments::preview_id(&m.preview);
                    m.media_ratio = if allowed {
                        attachments::ratio(content)
                    } else {
                        0
                    };
                    m.caption = v["new_content"]["caption"]["text"]
                        .as_str()
                        .unwrap_or("")
                        .into();
                    m.sticker = v["new_content"]["@type"] == "messageSticker";
                    m.text = message_body(&json!({"content":v["new_content"]}));
                    self.history_dirty = true;
                }
            }
            _ => {}
        }
    }
    fn hydrate(&mut self, client: &Client) {
        // Resolve replies within the current page locally before asking TDLib.
        let (loaded_range, visible, _) = self.media_window();
        for i in visible
            .clone()
            .chain(loaded_range.clone().filter(|i| !visible.contains(i)))
        {
            let m = &self.messages[i];
            let Some(reply) = m.reply_id else { continue };
            if m.reply_requested {
                continue;
            }
            if let Some(j) = self
                .messages
                .binary_search_by_key(&reply, |m| m.id)
                .ok()
                .filter(|_| m.chat_id == m.reply_chat)
            {
                let original = &self.messages[j];
                let name = if original.outgoing {
                    "Вы".into()
                } else {
                    self.names
                        .get(&original.sender_id)
                        .cloned()
                        .unwrap_or_else(|| original.sender_name.clone())
                };
                let snippet = if original.caption.is_empty() {
                    &original.text
                } else {
                    &original.caption
                };
                let snippet = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
                let m = &mut self.messages[i];
                self.history_dirty = true;
                m.reply_name = name;
                if m.reply_text.is_empty() {
                    m.reply_text = snippet.chars().take(240).collect();
                }
                m.reply_requested = true;
            } else {
                let m = &mut self.messages[i];
                m.reply_requested = true;
                client.send(json!({"@type":"getRepliedMessage","chat_id":m.chat_id,
                            "message_id":m.id,"@extra":{"reply":m.id,"chat":m.chat_id,"open":self.generation}}));
            }
        }
        for m in &self.messages[loaded_range] {
            if !m.outgoing {
                if let Some(file) = self
                    .portraits
                    .get(&m.sender_id)
                    .copied()
                    .or_else(|| self.meta.get(&m.sender_id).map(|p| p.photo))
                {
                    self.media.request(client, file)
                }
            }
        }
    }
    fn flush(&mut self, emit: &impl Fn(Update)) {
        let now = chrono::Utc::now().timestamp();
        let before = self.online_until.len();
        self.online_until.retain(|_, until| *until > now);
        self.dirty |= before != self.online_until.len();
        self.composing.retain(|_, users| {
            let n = users.len();
            users.retain(|_, at| at.elapsed() < Duration::from_secs(6));
            self.dirty |= n != users.len();
            !users.is_empty()
        });
        if self.dirty && !self.awaiting_list {
            if let Some(rows) = self.dialog_patch() {
                emit(Update::Rows(self.list_index, self.list_open, rows));
            }
            self.dirty = false;
        }
        if self.history_dirty {
            if let Some(id) = self.selected {
                self.revision = self.revision.wrapping_add(1);
                let outbox = self.meta.get(&id).map_or(0, |m| m.outbox);
                for m in &mut self.messages {
                    m.sender_photo = self
                        .portraits
                        .get(&m.sender_id)
                        .copied()
                        .or_else(|| self.meta.get(&m.sender_id).map(|p| p.photo))
                        .unwrap_or(0);
                    if let Some(name) = self
                        .names
                        .get(&m.sender_id)
                        .or_else(|| self.chats.get(&m.sender_id).map(|c| &c.title))
                    {
                        m.sender_name.clone_from(name);
                    }
                    m.read = m.outgoing && m.id <= outbox && m.delivery == Delivery::Sent;
                }
                let handle = self.handles.insert(id);
                emit(Update::History(self.patch(handle)));
            }
            self.prepend = false;
            self.history_dirty = false;
        }
    }
}

fn scope(id: i64) -> Value {
    match id {
        -1 => json!({"@type":"chatListArchive"}),
        0 => json!({"@type":"chatListMain"}),
        _ => json!({"@type":"chatListFolder","chat_folder_id":id}),
    }
}
#[derive(Default)]
struct ListRequests {
    serial: u64,
}
impl ListRequests {
    fn request(&mut self, limit: i32, folder: i64) -> Value {
        self.serial = self.serial.wrapping_add(1);
        json!({"@type":"getChats","chat_list":scope(folder),"limit":limit,
            "@extra":{"list":folder,"serial":self.serial}})
    }
    fn current(&self, extra: &Value, folder: i64) -> bool {
        extra["list"] == folder && extra["serial"] == self.serial
    }
}
#[test]
fn list_rejects_late_pages_and_reopened_folder() {
    let mut list = ListRequests::default();
    let main = list.request(100, 0);
    let archived = list.request(100, -1);
    let reopened = list.request(100, 0);
    let expanded = list.request(200, 0);
    for old in [main, archived, reopened] {
        assert!(!list.current(&old["@extra"], 0));
    }
    assert!(list.current(&expanded["@extra"], 0));
    assert!(!list.current(&expanded["@extra"], -1));
}

fn connection_label(kind: &str) -> &'static str {
    match kind {
        "connectionStateWaitingForNetwork" => "Поиск сети…",
        "connectionStateConnectingToProxy" => "Прокси…",
        "connectionStateConnecting" => "Подключение…",
        "connectionStateUpdating" => "Обновление…",
        "connectionStateReady" => "",
        _ => "Соединение…",
    }
}

fn run(
    dir: PathBuf,
    rx: Receiver<Command>,
    emit: impl Fn(Update),
    offline: bool,
    reports: history::Reports,
) -> &'static str {
    if std::fs::create_dir_all(&dir).is_err() {
        return "Не удалось создать папку базы.";
    }
    let Ok(mut client) = Client::open() else {
        return "Не удалось запустить TDLib.";
    };
    // Declared after the client, so it detaches before the client closes.
    let _attached = client.attach(reports.waker());
    if offline {
        client.send(json!({"@type":"setNetworkType","type":{"@type":"networkTypeNone"}}));
    }
    let mut presence = presence::Presence::default();
    let mut thumbs = attachments::Thumbs::default();
    let mut downloads = downloads::Pool::default();
    let mut lane = decoders::Lane::new();
    let mut player: Option<playback::Ticket> = None;
    let mut connection = "";
    let mut automatic = true;
    let mut gallery = gallery::Gallery::default();
    let mut account = AccountState::default();
    let mut folder = 0i64;
    let mut users = Handles::default();
    let mut call_keys = std::collections::HashSet::new();
    let mut stage = State::Starting;
    let mut inbox = Inbox::default();
    let mut recording_id = 0u64;
    let mut story_serial = 0u64;
    let mut stories = HashMap::<u64, gallery::Prepared>::new();
    let mut posting = HashMap::<i64, gallery::Prepared>::new();
    let mut preparing = std::collections::HashMap::<u64, PathBuf>::new();
    let mut uploading = std::collections::HashMap::<(i64, i64), PathBuf>::new();
    let mut last_flush = Instant::now();
    let mut busy = false;
    let mut logged_out = false;
    let mut lists = ListRequests::default();
    let mut pages = 0;
    let mut sequence = 0u64;
    let mut submissions = HashMap::<u64, (i32, String)>::new();
    let mut limit = 100;
    let mut reorder: Option<Instant> = None;
    // Everything received so far has reached the UI.
    let mut settled = true;
    loop {
        reports.waker().disarm();
        let command = rx.try_recv();
        let drained = command.is_ok();
        match command {
            Err(mpsc::TryRecvError::Disconnected) | Ok(Command::Stop) => break,
            Ok(Command::Unlock(key)) if stage == State::WaitingForParameters && !busy => {
                if key.is_empty(){emit(Update::Notice("Введите фразу базы.")); continue}
                busy = true;
                client.send(parameters(&dir, &key));
            }
            Ok(Command::Submit(expected, s)) if !busy && expected == stage => {
                if let Some(request) = auth(&stage, &s) {
                    busy = true;
                    client.send(request)
                } else {
                    emit(Update::Notice("Проверьте формат введённых данных."))
                }
            }
            Ok(Command::PostPhoto(path)) if stage==State::Ready && account.id>0=>{
                if !lane.story(account.id,path){emit(Update::Notice("Фото уже обрабатывается."))}
            }
            Ok(Command::Gallery(e,h,k,arg)) if stage==State::Ready=>{
                let id=if h==0{account.id}else{inbox.handles.resolve(h).unwrap_or_default()};
                gallery.command(&client,e,id,h==0,&k,&arg,&emit);
            }
            Ok(Command::Peer(h)) if stage==State::Ready=>{
                if let Some(id)=inbox.handles.resolve(h){
                    client.send(json!({"@type":"getChat","chat_id":id,"@extra":{"peer":h}}))
                }
            }
            Ok(Command::Save(profile)) if stage==State::Ready=>account.save(&client,profile,&emit),
            Ok(Command::Toggle(i)) if stage==State::Ready=>account.toggle(&client,i),
            Ok(Command::Avatar(path)) if stage==State::Ready=>{
                if path.is_file(){client.send(json!({"@type":"setProfilePhoto","photo":{"@type":"inputChatPhotoStatic","photo":{"@type":"inputFileLocal","path":path}},"is_public":false,"@extra":"profile-photo"}))}
            }
            Ok(Command::RemoveKey) if stage==State::Ready=>client.send(json!({"@type":"setDatabaseEncryptionKey","new_encryption_key":"","@extra":"remove-key"})),
            Ok(Command::Contacts) if stage==State::Ready=>client.send(json!({"@type":"getContacts","@extra":"contacts"})),
            Ok(Command::Calls) if stage==State::Ready=>client.send(json!({"@type":"searchCallMessages","offset":"","limit":100,"only_missed":false,"@extra":"calls"})),
            Ok(Command::RemoveCalls(keys)) if stage==State::Ready=>{
                let mut groups=HashMap::<i32,Vec<i64>>::new();
                for (h,id) in keys {
                    if call_keys.contains(&(h,id)) { groups.entry(h).or_default().push(id); }
                }
                for (h,ids) in groups {
                    if let Some(chat)=inbox.handles.resolve(h) {
                        client.send(json!({"@type":"deleteMessages","chat_id":chat,"message_ids":ids,"revoke":false,"@extra":{"removed_calls":ids,"handle":h}}));
                    }
                }
            }
            Ok(Command::AddByName(username)) if stage==State::Ready=>{
                client.send(json!({"@type":"searchPublicChat","username":username,"@extra":"add-by-name"}));
            }
            Ok(Command::CallLink) if stage==State::Ready=>client.send(json!({"@type":"createGroupCall","join_parameters":null,"@extra":"call-link"})),
            Ok(Command::Invite(handles,link)) if stage==State::Ready && link.starts_with("https://t.me/")=>{
                for h in handles {
                    if let Some(uid)=users.resolve(h) {
                        client.send(json!({"@type":"createPrivateChat","user_id":uid,"force":false,"@extra":{"invite":link}}));
                    }
                }
            }
            Ok(Command::Contact(i)) if stage==State::Ready=>if let Some(uid)=users.resolve(i){client.send(json!({"@type":"createPrivateChat","user_id":uid,"force":false,"@extra":"open-chat"}))},
            Ok(Command::Saved) if stage==State::Ready && account.id!=0=>client.send(json!({"@type":"createPrivateChat","user_id":account.id,"force":false,"@extra":"open-chat"})),
            Ok(Command::List(i,open)) if stage==State::Ready=>{
                folder=if i<=0{i as i64}else{account.folders.get((i-1) as usize).copied().unwrap_or(0)};
                inbox.list_index=i; inbox.list_open=open; inbox.awaiting_list=true;
                reorder=None;
                inbox.order.clear();inbox.dirty=true;pages=0;limit=100;
                client.send(lists.request(limit,folder));
            }
            Ok(Command::Batch(kind,handles,delta)) if stage==State::Ready=>{
                let ids=handles.into_iter().filter_map(|h|inbox.handles.resolve(h)).collect::<Vec<_>>();
                match kind{
                    crate::ChatAction::Reorder if !ids.is_empty() && folder==0=>{
                        let mut pinned=inbox.order.iter().copied().filter(|id|inbox.meta.get(id).is_some_and(|m|m.pinned)).collect::<Vec<_>>();
                        if let Some(pos)=pinned.iter().position(|id|*id==ids[0]){
                            pinned.remove(pos);pinned.insert((pos as i32+delta).clamp(0,pinned.len() as i32) as usize,ids[0]);
                            client.send(json!({"@type":"setPinnedChats","chat_list":scope(folder),"chat_ids":pinned,"@extra":"batch"}))
                        }
                    }
                    crate::ChatAction::Read if ids.is_empty()=>client.send(json!({"@type":"readChatList","chat_list":scope(folder),"@extra":"batch"})),
                    _=>for id in ids{
                        let q=match kind{
                            crate::ChatAction::Read=>{let Some(last)=inbox.meta.get(&id).map(|m|m.last).filter(|n|*n>0)else{continue};json!({"@type":"viewMessages","chat_id":id,"message_ids":[last],"source":{"@type":"messageSourceChatHistory"},"force_read":true,"@extra":"batch"})},
                            crate::ChatAction::Archive=>json!({"@type":"addChatToList","chat_id":id,"chat_list":scope(if folder==-1{0}else{-1}),"@extra":"batch"}),
                            crate::ChatAction::Delete=>json!({"@type":"deleteChatHistory","chat_id":id,"remove_from_chat_list":true,"revoke":false,"@extra":"batch"}),
                            _=>continue
                        };client.send(q)
                    }
                }
            }
            Ok(Command::Settings) if stage == State::Ready => {
                account.settings(&client);
                client.send(json!({"@type":"getActiveSessions","@extra":"devices"}));
                client.send(json!({"@type":"getAccountTtl","@extra":"ttl"}));
                client.send(json!({"@type":"getUserPrivacySettingRules","setting":{"@type":"userPrivacySettingShowPhoneNumber"},"@extra":"privacy"}));
            }
            Ok(Command::Logout) if stage == State::Ready => {
                client.send(json!({"@type":"logOut","@extra":"logout"}));
            }
            Ok(Command::Refresh) if stage == State::Ready => {
                pages = 0;
                client.send(lists.request(limit,folder))
            }
            Ok(Command::Listened(ticket)) if stage==State::Ready=>{
                if let Some(m)=ticket.item(&inbox).filter(|m|matches!(m.asset.0,3|5)&&!m.outgoing&&!m.listened){
                    client.send(json!({"@type":"openMessageContent","chat_id":m.chat_id,"message_id":m.id}));
                }
            }
            Ok(Command::Fetch(ticket)) if stage==State::Ready=>{
                player=None;
                lane.cancel_original();
                if let Some(path)=ticket.file(&inbox).and_then(|id|inbox.originals.path(id)){
                    if ticket.kind==1{player=Some(ticket);lane.request_original(ticket,path)}
                    else{emit(Update::Player(ticket,playback::MediaFile::local(ticket.kind,path),None))}
                }else if let Some(q)=ticket.fetch(&inbox){player=Some(ticket);client.send(q)}
                else{emit(Update::Player(ticket,Default::default(),None));}
            }
            Ok(Command::Recorded(h,path,video,duration,once,reply)) if stage==State::Ready=>{
                if let Some(chat)=inbox.selected.filter(|id|Some(*id)==inbox.handles.resolve(h) && path.is_file()){
                    let mut request=playback::capture(chat,&path,video,duration,once,reply);
                    recording_id+=1;
                    request["@extra"]["recording"]=json!(recording_id);
                    preparing.insert(recording_id,path);
                    client.send(request);
                }else{let _=std::fs::remove_file(path);emit(Update::Notice("Запись не отправлена. Чат изменился."));}
            }
            Ok(Command::Manage(h,ids,destination)) if stage==State::Ready => {
                if let Some(q)=inbox.manage_request(h,ids,destination) {client.send(q)}
                else {emit(Update::Notice("Выбор устарел. Выберите сообщения заново."))}
            }
            Ok(Command::Message(h,id,op)) if stage==State::Ready => {
                if let Some(q)=inbox.message_request(h,id,&op) {client.send(q)}
                else {emit(Update::Notice("Сообщение недоступно. Откройте чат заново."))}
            }
            Ok(Command::Send(h, text, reply)) if stage == State::Ready => {
                if let Some(mut q) = inbox.send_request(h, &text) {
                    if let Some(id)=reply {
                        q["reply_to"]=json!({"@type":"inputMessageReplyToMessage","message_id":id});
                    }
                    sequence += 1;
                    q["@extra"]["request"] = json!(sequence);
                    submissions.insert(sequence, (h, text));
                    client.send(q)
                } else {
                    emit(Update::Notice(
                        "Не отправлено. Проверьте текст и выбранный чат.",
                    ))
                }
            }
            Ok(Command::Seen(h, open, revision, ids)) if stage == State::Ready && open==inbox.generation => {
                if let Some(q) = inbox.seen_request(h, revision,&ids) {
                    client.send(q)
                }
            }
            Ok(Command::History(h,open)) if stage == State::Ready => {
                if let Some(id) = inbox.handles.resolve(h) {
                    if let Some(old) = inbox.selected {
                        client.send(json!({"@type":"closeChat","chat_id":old}));
                    }
                    inbox.select(Some(id));
                    inbox.generation=open;
                    player=None;
                    lane.cancel_original();
                    presence.open(&client,id,h);
                    thumbs=Default::default();
                    client.send(json!({"@type":"openChat","chat_id":id}));
                    if let Some(q) = inbox.fetch() {
                        client.send(q)
                    }
                }
            }
            Ok(Command::Retry(open)) if open==inbox.generation=>{
                if let Some(q)=inbox.schedule(Instant::now(),true){client.send(q)}
            }
            Ok(Command::Jump(h,old,open,id)) if old==inbox.generation && inbox.selected==inbox.handles.resolve(h)=>{
                player=None;
                lane.cancel_original();
                thumbs=Default::default();
                inbox.generation=open;
                if let Some(q)=inbox.jump(id){client.send(q)}
            }
            Ok(Command::Reset(open)) if open==inbox.generation=>{
                inbox.history.invalidate();
                inbox.history_dirty=true;
            }
            Ok(Command::Back) => {
                if let Some(old) = inbox.selected {
                    client.send(json!({"@type":"closeChat","chat_id":old}));
                }
                presence=Default::default();thumbs=Default::default();player=None;lane.cancel_original();
                inbox.select(None)
            }
            _ => {}
        }
        if reorder.is_some_and(|t| t.elapsed() >= Duration::from_millis(450)) {
            client.send(lists.request(limit, folder));
            reorder = None;
        }
        let mail = reports.take();
        if player.is_some()
            && (mail.cancel == player || player.is_some_and(|t| t.file(&inbox).is_none()))
        {
            player = None;
            lane.cancel_original();
        }
        if let Some(view) = mail.view {
            inbox.report(view);
        }
        if stage == State::Ready {
            for file in mail.portraits {
                inbox.media.request(&client, file)
            }
        }
        if let Some(band) = mail.chats.filter(|b| {
            b.list == inbox.list_index && b.open == inbox.list_open && stage == State::Ready
        }) {
            let files = band
                .peers
                .into_iter()
                .filter_map(|h| inbox.handles.resolve(h))
                .filter_map(|id| inbox.meta.get(&id))
                .flat_map(|m| [m.photo, m.tile])
                .collect();
            inbox.media.dialog_band(files);
            if band.target > limit as usize
                && inbox.order.len() >= limit as usize
                && limit < 500
                && !inbox.awaiting_list
            {
                limit = (limit + 100).min(500);
                pages = 0;
                client.send(lists.request(limit, folder))
            }
        }
        if let Some(q) = inbox.schedule(Instant::now(), false) {
            client.send(q)
        }
        if inbox.history.dirty_view && !inbox.history_dirty {
            thumbs.update(&inbox);
            inbox.history.dirty_view = false;
            inbox.hydrate(&client);
            let keys = thumbs.evicted();
            if !keys.is_empty() {
                emit(Update::Evict(inbox.generation, keys));
            }
        }
        if let Some((result, permit)) = lane.poll() {
            match result {
                decoders::Output::Original(t, path, pixels) if player == Some(t) => {
                    player = None;
                    if t.file(&inbox).is_some() {
                        emit(Update::Player(
                            t,
                            playback::MediaFile::local(t.kind, path),
                            pixels.map(|img| (img, permit)),
                        ))
                    }
                }
                decoders::Output::Original(..) => {}
                decoders::Output::Preview(task, img) => {
                    if let Some((key, pixels)) = thumbs.apply(task, img) {
                        emit(Update::Thumb(inbox.generation, key, pixels, permit))
                    }
                }
                decoders::Output::Profile(e, id, img) => gallery.finish(e, id, img, permit, &emit),
                decoders::Output::Story(owner, Some(photo))
                    if stage == State::Ready && owner == account.id && !logged_out =>
                {
                    story_serial = story_serial.wrapping_add(1);
                    client.send(json!({"@type":"postStory","chat_id":owner,"content":{"@type":"inputStoryContentPhoto","photo":{"@type":"inputFileLocal","path":photo.0}},"privacy_settings":{"@type":"storyPrivacySettingsContacts","except_user_ids":[]},"active_period":86400,"is_posted_to_chat_page":true,"@extra":{"story_job":story_serial}}));
                    stories.insert(story_serial, photo);
                }
                decoders::Output::Story(..) => emit(Update::Notice("Не удалось подготовить фото")),
                decoders::Output::Avatar(id, img) => inbox.media.finish(id, img, permit, &emit),
            }
        }
        let playing = player.and_then(|t| t.file(&inbox));
        downloads.expire(Instant::now(), |id| {
            thumbs.completed(id, None);
            inbox.media.completed(id, None);
            gallery.completed(id, None);
        });
        thumbs.offer(&mut downloads);
        inbox.media.offer(&mut downloads);
        gallery.offer(&mut downloads);
        downloads.submit(playing, |q| client.send(q));
        lane.start(|| {
            thumbs
                .visible()
                .or_else(|| gallery.next())
                .or_else(|| inbox.media.next())
                .or_else(|| thumbs.near())
        });
        // Nothing is due by time: commands and UI reports wake the reader,
        // network events return at once. Any timer keeps the old polling.
        let quiet = settled
            && reorder.is_none()
            && !inbox.dirty
            && !inbox.pending
            && inbox.composing.is_empty()
            && !inbox.history.planner.timed()
            && !presence.typing()
            && !downloads.busy()
            && !inbox.media.busy()
            && !gallery.busy()
            && !thumbs.backoff()
            && !lane.saturated();
        let v = client.next(if drained || inbox.history_dirty {
            0.0
        } else if lane.pending() {
            0.006
        } else if quiet {
            1.0
        } else {
            0.032
        });
        if inbox.history_dirty || last_flush.elapsed() >= Duration::from_millis(100) || v.is_none()
        {
            presence.tick(&mut inbox, &emit);
            if inbox.history_dirty {
                // After a structural change indices refer to the prior order.
                // Wait for the new visible range instead of fetching the tail.
                if inbox.history.viewport.is_none() && inbox.history.confirmed {
                    inbox.hydrate(&client);
                }
            }
            inbox.flush(&emit);
            last_flush = Instant::now();
            settled = true;
        }
        let Some(v) = v else { continue };
        if super::native::is_wake(&v) {
            continue;
        }
        settled = false;
        if v["@type"] == "updateUnreadChatCount" && v["chat_list"]["@type"] == "chatListArchive" {
            emit(Update::ArchiveCount(
                v["total_count"].as_i64().unwrap_or(0) as i32,
                v["unread_count"].as_i64().unwrap_or(0) as i32,
            ));
            continue;
        }
        if let Some(id) = v["@extra"]["reply"].as_i64() {
            if v["@extra"]["open"] != inbox.generation {
                continue;
            }
            if let Some(m) = inbox
                .messages
                .iter_mut()
                .find(|m| m.id == id && v["@extra"]["chat"] == m.chat_id)
            {
                if m.reply_chat == m.chat_id
                    && m.reply_id.is_some_and(|n| inbox.retired.contains(&n))
                {
                    continue;
                }
                if v["@type"] == "message" {
                    let sender = &v["sender_id"];
                    let uid = sender["user_id"]
                        .as_i64()
                        .or_else(|| sender["chat_id"].as_i64())
                        .unwrap_or(0);
                    m.reply_name = if v["is_outgoing"] == true {
                        "Вы".into()
                    } else {
                        inbox
                            .names
                            .get(&uid)
                            .or_else(|| inbox.chats.get(&uid).map(|c| &c.title))
                            .cloned()
                            .unwrap_or_default()
                    };
                    if m.reply_text.is_empty() {
                        m.reply_text = preview(&v);
                    }
                } else if m.reply_text.is_empty() {
                    m.reply_text = "Сообщение недоступно".into();
                }
                inbox.history_dirty = true;
            }
            continue;
        }
        if v["@type"] == "updateConnectionState" {
            let next = connection_label(v["state"]["@type"].as_str().unwrap_or(""));
            if next != connection {
                connection = next;
                if stage == State::Ready {
                    emit(Update::Connection(connection))
                }
            }
            continue;
        }
        presence.event(&client, &v);
        if v["@extra"]["background"].is_number() {
            if let Some((id, ok)) = downloads.complete(&v) {
                let file = ok.then_some(&v);
                thumbs.completed(id, file);
                inbox.media.completed(id, file);
                gallery.completed(id, file);
            }
            continue;
        }
        if v["@extra"]["unwatch"] == true {
            continue;
        }
        if v["@extra"]["status"].is_number() {
            continue;
        }
        if let Some(seq) = v["@extra"]["request"].as_u64() {
            if let Some((h, s)) = submissions.remove(&seq) {
                if v["@type"] == "error" {
                    emit(Update::Rejected(h, s));
                    continue;
                }
            }
        }
        if stage != State::Ready
            && matches!(v["@type"].as_str(), Some("updateUser" | "updateNewChat"))
        {
            inbox.receive(&v);
        }
        if let Some(job) = v["@extra"]["story_job"].as_u64() {
            if let Some(photo) = stories.remove(&job) {
                if let Some(id) = v["id"].as_i64().filter(|_| v["is_being_posted"] == true) {
                    posting.insert(id, photo);
                }
            }
            emit(Update::Notice(if v["@type"] == "error" {
                "Не удалось отправить историю"
            } else {
                "История отправлена на публикацию"
            }));
            continue;
        }
        if v["story"]["poster_chat_id"] == account.id {
            if v["@type"] == "updateStoryPostSucceeded" {
                if let Some(id) = v["old_story_id"].as_i64() {
                    posting.remove(&id);
                }
            }
            if v["@type"] == "updateStoryPostFailed" {
                if let Some(id) = v["story"]["id"].as_i64() {
                    posting.remove(&id);
                }
            }
        }
        if let Some(seq) = v["@extra"]["player"].as_i64() {
            let Some(t) =
                player.filter(|t| t.seq as i64 == seq && v["@extra"]["open"] == t.generation)
            else {
                continue;
            };
            let path = v["local"]["path"]
                .as_str()
                .filter(|_| {
                    v["local"]["is_downloading_completed"] == true
                        && t.file(&inbox).is_some_and(|id| v["id"] == id)
                })
                .unwrap_or_default();
            if !path.is_empty() {
                inbox.originals.remember(&v)
            }
            if t.kind == 1 && !path.is_empty() {
                lane.request_original(t, path.into());
            } else {
                player = None;
                emit(Update::Player(
                    t,
                    playback::MediaFile::local(t.kind, path.into()),
                    None,
                ));
            }
            continue;
        }
        // Only remove originals created in this process, after TDLib finishes uploading.
        if let Some(path) = v["@extra"]["recording"]
            .as_u64()
            .and_then(|id| preparing.remove(&id))
        {
            if let (Some(chat), Some(mid)) = (v["chat_id"].as_i64(), v["id"].as_i64()) {
                if v["sending_state"].is_object() {
                    uploading.insert((chat, mid), path);
                } else {
                    let _ = std::fs::remove_file(path);
                }
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
        if v["@type"] == "updateMessageSendFailed" {
            if let (Some(chat), Some(mid), Some(retry)) = (
                v["message"]["chat_id"].as_i64(),
                v["old_message_id"].as_i64(),
                v["message"]["id"].as_i64(),
            ) {
                if let Some(path) = uploading.remove(&(chat, mid)) {
                    uploading.insert((chat, retry), path);
                }
            }
        }
        if v["@type"] == "updateMessageSendSucceeded" {
            if let (Some(chat), Some(mid)) = (
                v["message"]["chat_id"].as_i64(),
                v["old_message_id"].as_i64(),
            ) {
                if let Some(path) = uploading.remove(&(chat, mid)) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        if v["@extra"]["capture"] == true && v["@type"] == "error" {
            emit(Update::Notice("Telegram отклонил запись"));
            continue;
        }
        if gallery.event(&client, &v, &mut inbox, &emit) {
            continue;
        }
        if let Some(handle) = v["@extra"]["peer"].as_i64() {
            let h = handle as i32;
            if inbox.selected != inbox.handles.resolve(h) {
                continue;
            }
            if v["@type"] == "chat" {
                let t = &v["type"];
                let mut request = match t["@type"].as_str() {
                    Some("chatTypePrivate") => {
                        json!({"@type":"getUserFullInfo","user_id":t["user_id"]})
                    }
                    Some("chatTypeSupergroup") => {
                        json!({"@type":"getSupergroupFullInfo","supergroup_id":t["supergroup_id"]})
                    }
                    Some("chatTypeBasicGroup") => {
                        json!({"@type":"getBasicGroupFullInfo","basic_group_id":t["basic_group_id"]})
                    }
                    _ => {
                        emit(Update::Peer(h, "Нет сведений".into()));
                        continue;
                    }
                };
                request["@extra"] = json!({"peer":h});
                client.send(request);
            } else {
                let mut lines = Vec::new();
                if let Some(text) = v["bio"]["text"]
                    .as_str()
                    .or_else(|| v["description"].as_str())
                    .filter(|s| !s.is_empty())
                {
                    lines.push(text.to_string())
                }
                if let Some(n) = v["member_count"]
                    .as_i64()
                    .or_else(|| v["members"].as_array().map(|m| m.len() as i64))
                    .filter(|n| *n > 0)
                {
                    lines.push(format!("Участников: {n}"))
                }
                if let Some(n) = v["group_in_common_count"].as_i64().filter(|n| *n > 0) {
                    lines.push(format!("Общих групп: {n}"))
                }
                if lines.is_empty() {
                    lines.push(
                        if v["@type"] == "error" {
                            "Не удалось загрузить информацию"
                        } else {
                            "Нет описания"
                        }
                        .into(),
                    )
                }
                emit(Update::Peer(h, lines.join("\n\n")));
            }
            continue;
        }
        if account.event(&client, &v, &emit) {
            continue;
        }
        if v["@type"] == "updateAuthorizationState" {
            stage = state(v["authorization_state"]["@type"].as_str().unwrap_or(""));
            busy = false;
            if stage == State::Closed {
                break;
            }
            if v["authorization_state"]["@type"] == "authorizationStateLoggingOut" {
                logged_out = true
            }
            if stage == State::WaitingForParameters && automatic {
                busy = true;
                client.send(parameters(&dir, ""));
            } else {
                emit(Update::Stage(stage.clone()));
            }
            if stage == State::Ready {
                emit(Update::Connection(connection));
                if !automatic {
                    client.send(json!({"@type":"setDatabaseEncryptionKey","new_encryption_key":"","@extra":"remove-key"}));
                    automatic = true;
                }
                client.send(json!({"@type":"loadChats","chat_list":scope(-1),"limit":50,"@extra":"load-archive"}));
                client.send(
                    json!({"@type":"getChats","chat_list":scope(-1),"limit":50,"@extra":"peek"}),
                );
                client.send(json!({"@type":"getMe","@extra":"me"}));
                client.send(lists.request(limit, folder))
            }
        } else if v["@type"] == "error" {
            if v["@extra"] == "call-link" {
                emit(Update::CallLink(String::new()));
                continue;
            }
            if matches!(v["@extra"].as_str(), Some("privacy" | "ttl" | "devices")) {
                continue;
            }
            if v["@extra"] == "avatar" {
                continue;
            }
            if v["@extra"]["send"].is_number() {
                emit(Update::Notice(
                    "Не отправлено. Проверьте права на отправку.",
                ));
                continue;
            }
            if v["@extra"]["generation"].is_number() {
                inbox.history_error(&v);
                continue;
            }
            if v["@extra"] == "load-archive"
                || (v["@extra"]["load"].is_number() && v["code"] == 404)
            {
                continue;
            }
            if v["@extra"] == "load" && v["code"] == 404 {
                continue;
            }
            if v["@extra"] == "parameters" && automatic {
                automatic = false;
                busy = false;
                emit(Update::Legacy(true));
                emit(Update::Stage(State::WaitingForParameters));
                continue;
            }
            if v["@extra"] == "parameters" || v["@extra"] == "auth" {
                busy = false
            }
            if !v["@extra"].is_null() {
                emit(Update::Notice(error(&v)))
            }
        } else if stage == State::Ready {
            if v["@extra"] == "manage" {
                if v["@type"] == "messages"
                    && v["messages"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(Value::is_null))
                {
                    emit(Update::Notice("Часть сообщений нельзя переслать"));
                }
                continue;
            }
            if v["@extra"] == "profile-photo" {
                client.send(json!({"@type":"getMe","@extra":"me"}));
                emit(Update::Notice("Фотография изменена"));
                continue;
            }
            if v["@extra"] == "load-archive" || v["@extra"] == "batch" {
                client.send(
                    json!({"@type":"getChats","chat_list":scope(-1),"limit":50,"@extra":"peek"}),
                );
                reorder.get_or_insert_with(Instant::now);
                continue;
            }
            if v["@extra"] == "peek" {
                let ids = v["chat_ids"].as_array().cloned().unwrap_or_default();
                let title = ids
                    .iter()
                    .filter_map(|i| inbox.chats.get(&i.as_i64()?))
                    .take(3)
                    .map(|c| c.title.clone())
                    .collect::<Vec<_>>()
                    .join(", ");
                emit(Update::Archive(ids.len() as i32, title));
                continue;
            }
            if v["@extra"] == "add-by-name" {
                if let Some(uid) = v["type"]["user_id"]
                    .as_i64()
                    .filter(|uid| !inbox.bots.contains(uid))
                {
                    client.send(json!({"@type":"addContact","user_id":uid,"contact":{"@type":"importedContact","first_name":v["title"],"last_name":"","phone_number":""},"share_phone_number":false,"@extra":"added-person"}));
                } else {
                    emit(Update::Notice(
                        "Укажите имя пользователя, а не группы или бота",
                    ));
                }
                continue;
            }
            if v["@extra"] == "added-person" {
                client.send(json!({"@type":"getContacts","@extra":"contacts"}));
                emit(Update::Notice("Контакт добавлен"));
                continue;
            }
            if v["@extra"] == "call-link" {
                if v["@type"] == "groupCallInfo" {
                    client.send(json!({"@type":"getGroupCall","group_call_id":v["group_call_id"],"@extra":"call-link"}));
                } else {
                    emit(Update::CallLink(
                        v["invite_link"].as_str().unwrap_or_default().into(),
                    ));
                }
                continue;
            }
            if let Some(link) = v["@extra"]["invite"].as_str() {
                if v["@type"] == "chat" {
                    client.send(json!({"@type":"sendMessage","chat_id":v["id"],"input_message_content":{"@type":"inputMessageText","text":{"@type":"formattedText","text":link}},"@extra":"call-invite"}));
                }
                continue;
            }
            if let Some(ids) = v["@extra"]["removed_calls"].as_array() {
                if v["@type"] == "ok" {
                    emit(Update::RemovedCalls(
                        v["@extra"]["handle"].as_i64().unwrap_or_default() as i32,
                        ids.iter().filter_map(Value::as_i64).collect(),
                    ));
                }
                continue;
            }
            if v["@extra"] == "contacts" {
                let mut items = v["user_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_i64)
                    .filter_map(|id| {
                        if inbox.bots.contains(&id) {
                            return None;
                        }
                        let photo = inbox.portraits.get(&id).copied().unwrap_or_default();
                        let status = presence::user_label(
                            inbox.statuses.get(&id).unwrap_or(&Value::Null),
                            chrono::Utc::now().timestamp(),
                        );
                        Some((
                            users.insert(id),
                            inbox.names.get(&id)?.clone(),
                            status,
                            photo,
                        ))
                    })
                    .collect::<Vec<_>>();
                items.sort_by_cached_key(|(_, name, _, _)| name.to_lowercase());
                emit(Update::Contacts(items));
                continue;
            }
            if v["@extra"] == "calls" {
                let items = v["messages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| {
                        let id = m["chat_id"].as_i64()?;
                        let who = inbox
                            .chats
                            .get(&id)
                            .map(|c| c.title.clone())
                            .or_else(|| inbox.names.get(&id).cloned())
                            .unwrap_or("Контакт".into());
                        if m["content"]["@type"] != "messageCall" {
                            return None;
                        }
                        let outgoing = m["is_outgoing"] == true;
                        let duration = m["content"]["duration"].as_i64().unwrap_or_default();
                        let reason = m["content"]["discard_reason"]["@type"].as_str();
                        let missed = !outgoing
                            && (reason == Some("callDiscardReasonMissed")
                                || (duration == 0 && reason.is_none()));
                        let mut label = if outgoing {
                            "Исходящий"
                        } else if missed {
                            "Пропущенный"
                        } else {
                            "Входящий"
                        }
                        .to_owned();
                        if duration > 0 {
                            label.push_str(&format!(" ({}:{:02})", duration / 60, duration % 60));
                        }
                        let photo = inbox.portraits.get(&id).copied().unwrap_or_default();
                        Some((
                            inbox.handles.insert(id),
                            who,
                            label,
                            m["date"].as_i64()?,
                            m["id"].as_i64()?,
                            photo,
                            missed,
                            outgoing,
                        ))
                    })
                    .collect::<Vec<_>>();
                call_keys = items.iter().map(|r| (r.0, r.4)).collect();
                emit(Update::Calls(items));
                continue;
            }
            if v["@extra"] == "open-chat" {
                if let Some(id) = v["id"].as_i64() {
                    emit(Update::Open(
                        inbox.handles.insert(id),
                        if id == account.id {
                            "Избранное".into()
                        } else {
                            v["title"].as_str().unwrap_or("Чат").into()
                        },
                    ))
                }
            }
            if v["@type"] == "error" && lists.current(&v["@extra"], folder) {
                inbox.awaiting_list = false;
                inbox.dirty = true;
            }
            if v["@type"] == "chats" && !lists.current(&v["@extra"], folder) {
                continue;
            }
            if v["@extra"]["load"] == folder
                && v["@extra"]["list_open"] == inbox.list_open
                && v["@type"] == "ok"
            {
                client.send(lists.request(limit, folder))
            }
            if matches!(
                v["@type"].as_str(),
                Some("updateChatPosition" | "updateChatLastMessage")
            ) {
                reorder.get_or_insert_with(Instant::now);
            }
            if v["@type"] == "updateFile" {
                // Completion for each background transfer is routed once by
                // its serial above. Do not retain arbitrary TDLib file paths.
                continue;
            }
            match v["@extra"].as_str() {
                Some("devices") => {
                    if let Some(sessions) = v["sessions"].as_array() {
                        emit(Update::Settings("devices", sessions.len().to_string()));
                    }
                }
                Some("ttl") => {
                    if let Some(days) = v["days"].as_i64() {
                        emit(Update::Settings("ttl", format!("{days} дн.")));
                    }
                }
                Some("privacy") => {
                    emit(Update::Settings("privacy", sync::privacy_label(&v).into()))
                }
                _ => {}
            }
            if v["@type"] == "user" && v["@extra"] == "me" {
                let name = format!(
                    "{} {}",
                    v["first_name"].as_str().unwrap_or(""),
                    v["last_name"].as_str().unwrap_or("")
                );
                let username = v["usernames"]["active_usernames"][0]
                    .as_str()
                    .map(|s| format!("@{s}"))
                    .unwrap_or_default();
                let file = inbox.media.file(&v["profile_photo"]["small"]);
                inbox.own_user = account.id;
                emit(Update::Me(
                    name.trim().into(),
                    username,
                    file,
                    inbox.handles.insert(account.id),
                ));
                inbox.dirty = true;
                inbox.media.request(&client, file);
            }
            if matches!(
                v["@type"].as_str(),
                Some(
                    "updateDeleteMessages"
                        | "updateMessageContent"
                        | "updateChatLastMessage"
                        | "updateNewMessage"
                )
            ) {
                if let Some(id) = v["chat_id"]
                    .as_i64()
                    .or_else(|| v["message"]["chat_id"].as_i64())
                {
                    emit(Update::Invalidate(inbox.handles.insert(id)));
                }
            }
            inbox.receive(&v);
            if v["@type"] == "chats" {
                for id in &inbox.order {
                    if !inbox.chats.contains_key(id) {
                        client.send(json!({"@type":"getChat","chat_id":id}))
                    }
                }
                if inbox.order.len() < limit as usize && pages < 4 {
                    pages += 1;
                    client.send(json!({"@type":"loadChats","chat_list":scope(folder),"limit":100,"@extra":{"load":folder,"list_open":inbox.list_open}}))
                }
            }
        }
    }
    if !client.close() {
        "Закрытие TDLib не подтверждено."
    } else if logged_out {
        "Вы вышли из аккаунта."
    } else {
        "База закрыта."
    }
}

/// Exercise the actual database and wait for the phone prompt with networking disabled.
pub fn smoke() -> Result<(), &'static str> {
    let dir = std::env::temp_dir().join(format!(
        "skitgram-check-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).map_err(|_| "temp dir")?;
    let result = (|| {
        for expected in [false, false, true] {
            // Key changes require an authorized account. Seed an independent
            // encrypted database at creation time, as in 0.4.
            let dir = dir.join(if expected { "legacy" } else { "standard" });
            std::fs::create_dir_all(&dir).map_err(|_| "test directory")?;
            if expected {
                let mut client = Client::open()?;
                client.send(json!({"@type":"setNetworkType","type":{"@type":"networkTypeNone"}}));
                let deadline = Instant::now() + Duration::from_secs(12);
                loop {
                    if Instant::now() > deadline {
                        return Err("key test timeout");
                    }
                    let Some(v) = client.next(0.1) else { continue };
                    match v["authorization_state"]["@type"].as_str() {
                        Some("authorizationStateWaitTdlibParameters") => {
                            client.send(parameters(&dir, "smoke test phrase"))
                        }
                        Some("authorizationStateWaitPhoneNumber") => break,
                        _ => {}
                    }
                }
                if !client.close() {
                    return Err("close timeout");
                }
            }
            let (tx, rx) = mpsc::channel();
            let (out, updates) = mpsc::channel();
            let db = dir.clone();
            let worker = std::thread::spawn(move || {
                run(
                    db,
                    rx,
                    |u| {
                        let _ = out.send(u);
                    },
                    true,
                    Default::default(),
                )
            });
            let next = || {
                updates
                    .recv_timeout(Duration::from_secs(12))
                    .map_err(|_| "timeout")
            };
            if expected {
                if !matches!(next()?, Update::Legacy(true))
                    || !matches!(next()?, Update::Stage(State::WaitingForParameters))
                {
                    return Err("missing legacy prompt");
                }
                tx.send(Command::Unlock("wrong test phrase".into()))
                    .map_err(|_| "worker stopped")?;
                if !matches!(next()?, Update::Notice(_)) {
                    return Err("wrong phrase accepted");
                }
                tx.send(Command::Unlock("smoke test phrase".into()))
                    .map_err(|_| "worker stopped")?;
            }
            if !matches!(next()?, Update::Stage(State::WaitingForPhone)) {
                return Err("no phone prompt");
            }
            tx.send(Command::Submit(State::WaitingForPhone, "invalid".into()))
                .map_err(|_| "worker stopped")?;
            if !matches!(next()?, Update::Notice(_)) {
                return Err("phone validation");
            }
            drop(tx);
            if worker.join().map_err(|_| "worker panic")? != "База закрыта." {
                return Err("close failed");
            }
        }
        Ok(())
    })();
    std::fs::remove_dir_all(&dir).map_err(|_| "test database cleanup failed")?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn connection_states() {
        for kind in [
            "WaitingForNetwork",
            "ConnectingToProxy",
            "Connecting",
            "Updating",
        ] {
            assert!(!connection_label(&format!("connectionState{kind}")).is_empty());
        }
        assert_eq!(connection_label("connectionStateReady"), "");
    }
    #[test]
    fn stable_handles() {
        let mut h = Handles::default();
        for id in [42, 42 + (1i64 << 32), -1001234567890] {
            let k = h.insert(id);
            assert_eq!(k, h.insert(id));
            assert_eq!(h.resolve(k), Some(id));
        }
        assert_eq!(h.resolve(-1), None);
        assert_eq!(h.resolve(0), None);
    }
    #[test]
    fn auth_validation() {
        assert_eq!(
            auth(&State::WaitingForPhone, "+1 (202) 555-0101").unwrap()["phone_number"],
            "+12025550101"
        );
        assert!(auth(&State::WaitingForPhone, "123").is_none());
        assert!(auth(&State::Ready, "123").is_none());
        assert_eq!(
            auth(&State::WaitingForPassword, " secret ").unwrap()["password"],
            " secret "
        );
        assert_eq!(
            auth(&State::WaitingForEmailCode, "0123").unwrap()["code"]["code"],
            "0123"
        );
        assert_eq!(
            auth(&State::WaitingForCode, "0123").unwrap()["code"],
            "0123"
        );
    }
    #[test]
    fn history_race_and_pagination() {
        let mut i = Inbox::default();
        i.select(Some(1));
        let first = i.fetch().unwrap();
        i.select(Some(2));
        let second = i.fetch().unwrap();
        assert!(i.fetch().is_none());
        let mut page = json!({"@type":"messages","@extra":first["@extra"],"messages":[{"chat_id":2,"id":6},{"chat_id":2,"id":5},{"chat_id":1,"id":7}]});
        i.receive(&page);
        assert!(i.messages.is_empty());
        assert!(i.pending);
        page["@extra"] = second["@extra"].clone();
        i.receive(&page);
        assert_eq!(i.messages.len(), 2);
        assert_eq!(i.fetch().unwrap()["from_message_id"], 5);
        i.receive(&page);
        assert_eq!(i.messages.len(), 2);
        // Old duplicate response must leave the new request in flight.
        assert!(i.pending && i.more);
        i.receive(&json!({"@type":"updateDeleteMessages","chat_id":2,"message_ids":[5]}));
        assert_eq!(i.messages.len(), 1);
    }
    #[test]
    fn unknown_state_and_errors_hide_input() {
        assert!(matches!(state("unknown"), State::Other(_)));
        assert!(!error(&json!({"message":"sensitive"})).contains("sensitive"));
    }
    #[test]
    fn switching_list_waits_for_matching_rows() {
        let mut inbox = Inbox::default();
        inbox.list_index = -1;
        inbox.awaiting_list = true;
        inbox.dirty = true;
        inbox.flush(&|_| panic!("premature list"));
        inbox.receive(&json!({"@type":"chats","chat_ids":[]}));
        let sent = std::cell::Cell::new(false);
        inbox.flush(&|event| {
            assert!(matches!(event, Update::Rows(-1, _, rows) if rows.changes.is_empty() && rows.order==Some(vec![])));
            sent.set(true);
        });
        assert!(sent.get());
    }
    #[test]
    fn preview_without_mime_and_reply_quote() {
        let doc = json!({"content":{"@type":"messageDocument","document":{"file_name":"file.apk","mime_type":"application/zip"}}});
        assert_eq!(preview(&doc), "file.apk");
        assert_eq!(
            preview(&json!({"content":{"@type":"messageVoiceNote","voice_note":{"duration":112}}})),
            "🎙 Голосовое 1:52"
        );
        assert_eq!(
            preview(&json!({"content":{"@type":"messageVideo","caption":{"text":"a\nb"}}})),
            "a b"
        );
        let v = json!({"chat_id":1,"id":2,"reply_to":{"@type":"messageReplyToMessage",
            "message_id":1,"quote":{"text":{"text":"a\nb"}}},"content":{"@type":"messageText","text":{"text":"ok"}}});
        let m = message(&v, 1, &HashMap::new()).unwrap();
        assert_eq!(m.reply_id, Some(1));
        assert_eq!(m.reply_text, "a b");
    }
    #[test]
    fn bot_never_gets_online_dot() {
        let mut i = Inbox::default();
        i.receive(&json!({"@type":"updateNewChat","chat":{"id":17,"title":"Bot","type":{"@type":"chatTypePrivate","user_id":17}}}));
        i.receive(&json!({"@type":"chats","chat_ids":[17]}));
        i.receive(&json!({"@type":"updateUser","user":{"id":17,"type":{"@type":"userTypeBot"}}}));
        i.receive(&json!({"@type":"updateUserStatus","user_id":17,"status":{"@type":"userStatusOnline","expires":chrono::Utc::now().timestamp()+120}}));
        i.flush(&|u| {
            let Update::Rows(_, _, r) = u else { panic!() };
            assert!(!r.changes[0].2.online);
        });
    }
    #[test]
    fn row_presence_expires() {
        let mut i = Inbox::default();
        i.receive(&json!({"@type":"updateNewChat","chat":{"id":17,"title":"Test","type":{"@type":"chatTypePrivate","user_id":17}}}));
        i.receive(&json!({"@type":"chats","chat_ids":[17]}));
        i.receive(&json!({"@type":"updateUserStatus","user_id":17,"status":{"@type":"userStatusOnline","expires":chrono::Utc::now().timestamp()+120}}));
        i.receive(&json!({"@type":"updateChatAction","chat_id":17,"sender_id":{"user_id":17},"action":{"@type":"chatActionTyping"}}));
        i.flush(&|u| {
            let Update::Rows(_, _, r) = u else { panic!() };
            assert!(r.changes[0].2.online);
            assert_eq!(r.changes[0].2.typing, "печатает…");
        });
        i.online_until.insert(17, 1);
        i.composing
            .get_mut(&17)
            .unwrap()
            .insert(17, Instant::now() - Duration::from_secs(7));
        i.flush(&|u| {
            let Update::Rows(_, _, r) = u else { panic!() };
            assert!(!r.changes[0].2.online);
            assert!(r.changes[0].2.typing.is_empty());
        });
    }
    #[test]
    fn chat_preview_and_order() {
        let mut i = Inbox::default();
        i.receive(&json!({"@type":"updateNewChat","chat":{"id":-1001112223334i64,"title":"Test","last_message":{"content":{"@type":"messagePhoto","caption":{"text":"photo"}}}}}));
        i.receive(&json!({"@type":"chats","chat_ids":[-1001112223334i64]}));
        i.flush(&|u| {
            let Update::Rows(0, _, rows) = u else {
                panic!()
            };
            assert_eq!(rows.changes[0].1.last_message.as_deref(), Some("photo"));
        });
        assert_eq!(i.handles.resolve(1), Some(-1001112223334));
    }
}
