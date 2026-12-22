//! Single-account client. Only the worker sees TDLib JSON or real IDs.
#[cfg(feature = "animated-tgs")]
#[path = "live/builtin_emoji.rs"]
mod builtin_emoji;
#[cfg(all(target_os = "android", feature = "animated-tgs"))]
#[path = "live/builtin_emoji_seam.rs"]
mod builtin_emoji_seam;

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
mod storage;
mod devices;
mod privacy;
mod attachments;
mod decoders;
mod stickers;
mod dialogs;
mod dock;
mod downloads;
mod gallery;
mod heights;
mod history;
pub(crate) mod native_notifications;
#[cfg(target_os = "android")]
mod android_notice_model;
#[cfg(target_os = "android")]
pub(crate) mod notifications_android;
#[cfg(windows)]
pub(crate) mod notifications_windows;
#[cfg(windows)]
#[doc(hidden)]
pub use notifications_windows::handle_cli as windows_notification_cli;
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
#[cfg(windows)]
pub(crate) use bridge::desktop_account_dir;
#[cfg(all(target_os = "android", feature = "animated-tgs"))]
pub(crate) use bridge::emoji_lifecycle;
#[cfg(feature = "history-lab")]
pub use bridge::lab;
use sync::{Media, Meta};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GallerySearchTicket {
    epoch: i32,
    serial: i32,
}

#[derive(Debug, PartialEq, Eq)]
enum GallerySearchOutcome {
    Results(String),
    Failed,
}

enum Command {
    Queue(i32, i64, i32),
    QueuePlay(i32, i64, i32),
    SaveDraft(i32, u64, String),
    Pins(i32,String,String),
    Unlock(String),
    Submit(State, String),
    Refresh,
    History(i32, u64, Option<i64>),
    Gallery(i32, i32, String, String),
    GallerySearch(GallerySearchTicket, String),
    StickerLoad(i32, i32, i32, u64), // request, tab, chat handle, generation
    StickerBrowse(i32,i32,i32,u64,String,String,String),
    StickerSend(i32, i32, i32, u64, Option<i64>),
    Edit(i32, i64, u64, u64, String),
    Fetch(playback::Ticket),
    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    FetchBuiltinTgs(playback::Ticket,i64,bool),
    Listened(playback::Ticket),
    Recorded(i32, PathBuf, bool, i32, bool, Option<i64>),
    Peer(i32),
    Photos(i32, u64, Vec<PathBuf>, Option<i64>),
    Send(i32, String, Option<i64>),
    Manage(i32, Vec<i64>, Option<i32>),
    Message(i32, i64, MessageOp),
    ReactionMenu(i32, u64, i64, i32),
    Seen(i32, u64, u32, Vec<i64>),
    Retry(u64),
    Jump(i32, u64, u64, i64),
    Reset(u64),
    Settings,
    RefreshStorage,
    RefreshDevices,
    RefreshPrivacy,
    SystemNotifications(bool),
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
    React(String, bool, u64),
}
enum Update {
    Queue(i32, Vec<music::Track>),
    QueueFile(i32, Option<(music::Track,String)>),
    Draft(i32, String),
    DraftResult(i32, u64, bool),
    Status(i32, presence::Subtitle, bool),
    Thumb(u64, attachments::Key, image::RgbaImage, decoders::Permit),
    Evict(u64, Vec<attachments::Key>),
    Connection(ConnectionPhase),
    Stage(State),
    Legacy(bool),
    Profile(Profile),
    Save(bool, &'static str),
    Alert(i32, bool),
    Folders(Vec<String>,Vec<i64>),
    FolderCount(i64,i32),
    Pinned(i32,String,bool,i32,bool,Vec<dock::Pin>),
    PinFailure(i32),
    Statuses(Vec<(i32,i64)>),
    Calls(Vec<(i32, String, String, i64, i64, i64, bool, bool)>),
    Contacts(Vec<(i32, String, Option<presence::PrivatePresence>, i64)>),
    CallLink(String),
    RemovedCalls(i32, Vec<i64>),
    Open(i32, String),
    ShelfJump(i32, i32, i32, i64, bool),
    Archive(i32, String),
    ArchiveCount(i32, i32),
    Notice(&'static str),
    AuthNotice(AuthErrorKind, State),
    Rows(i32, u64, dialogs::Patch),
    Invalidate(i32),
    StickerRows(i32, Vec<(String, bool)>, stickers::Status),
    StickerCatalog(i32,stickers::Layout),
    StickerIssue(i32,Option<stickers::UnavailableSection>,stickers::Status),
    StickerCells(i32,Vec<(usize,String,bool)>),
    StickerCategories(i32,Vec<(String,String,String)>),
    StickerMotion(i32, usize, playback::MediaFile),
    StickerImage(i32, usize, image::RgbaImage, decoders::Permit),
    Edited(u64, i64, u64, bool),
    ReactionMenu(u64, i64, i32, Vec<String>),
    Reaction(u64, u64, bool), // chat generation, tap token, TDLib result
    Photo(i64, Vec<u8>, Option<i64>, decoders::Permit),
    Privacy(privacy::Snapshot),
    Storage(storage::Snapshot),
    Devices(devices::Snapshot),
    Rejected(i32, String),
    Me(String, String, i64, i32),
    Gallery(i32, String, Value),
    GalleryUser(i32, Value, Option<presence::PrivatePresence>),
    GallerySearch(GallerySearchTicket, GallerySearchOutcome),
    GalleryImage(i32, i64, image::RgbaImage, decoders::Permit),
    GalleryShelfImage(i32, u64, i64, image::RgbaImage, decoders::Permit),
    #[cfg(target_os = "android")]
    GalleryShelfPending(gallery::ShelfPending),
    Player(
        playback::Ticket,
        playback::MediaFile,
        Option<(image::RgbaImage, decoders::Permit)>,
    ),
    Peer(i32, String),
    History(history::Patch),
    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    StandaloneEmojiSent(u64, i32, i64, String),
    End(&'static str),
}

const EMBEDDED_APP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/app.bin"));
fn app_namespace() -> i32 {
    i32::from_le_bytes(EMBEDDED_APP[..4].try_into().unwrap())
}
fn app_credentials() -> (i32, &'static str) {
    (app_namespace(), std::str::from_utf8(&EMBEDDED_APP[4..]).unwrap())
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AuthErrorKind {
    RateLimited,
    InvalidPhone,
    InvalidConfirmationCode,
    ExpiredCode,
    InvalidPassword,
    AppCredentials,
    LocalDatabase,
    RequestFailed,
}

fn classify_error(v: &Value) -> AuthErrorKind {
    if v["code"] == 429 {
        return AuthErrorKind::RateLimited;
    }
    match v["message"].as_str().unwrap_or("") {
        "PHONE_NUMBER_INVALID" => AuthErrorKind::InvalidPhone,
        "PHONE_CODE_INVALID" | "EMAIL_CODE_INVALID" => AuthErrorKind::InvalidConfirmationCode,
        "PHONE_CODE_EXPIRED" => AuthErrorKind::ExpiredCode,
        "PASSWORD_HASH_INVALID" => AuthErrorKind::InvalidPassword,
        "API_ID_INVALID" => AuthErrorKind::AppCredentials,
        _ if v["@extra"] == "parameters" => AuthErrorKind::LocalDatabase,
        _ => AuthErrorKind::RequestFailed,
    }
}

// Existing non-auth callers still receive exactly the old copy.
fn legacy_error_text(kind: AuthErrorKind) -> &'static str {
    match kind {
        AuthErrorKind::RateLimited => "Слишком много попыток. Попробуйте позже.",
        AuthErrorKind::InvalidPhone => "Проверьте номер и код страны.",
        AuthErrorKind::InvalidConfirmationCode => "Проверьте код подтверждения.",
        AuthErrorKind::ExpiredCode => "Код истёк. Начните вход заново.",
        AuthErrorKind::InvalidPassword => "Неверный пароль Telegram.",
        AuthErrorKind::AppCredentials => "Telegram отклонил реквизиты приложения.",
        AuthErrorKind::LocalDatabase => "База не открылась. Проверьте фразу и доступ к папке.",
        AuthErrorKind::RequestFailed => "Запрос не выполнен. Проверьте соединение и повторите.",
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
mod service;
mod drafts;
mod music;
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
    if let Some(action) = service::action(m) { return action; }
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DialogMediaPreview {
    VoiceNote(u64),
    VideoNote,
}

fn preview_payload(c: &Value) -> Option<&str> {
    [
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
}

// Only captions generated by the dialog renderer; real preview payload stays opaque.
fn dialog_media_preview(m: &Value) -> Option<DialogMediaPreview> {
    let c = m.get("content")?;
    if preview_payload(c).is_some() {
        return None;
    }
    match c["@type"].as_str()? {
        "messageVoiceNote" => Some(DialogMediaPreview::VoiceNote(
            c["voice_note"]["duration"].as_u64().unwrap_or(0),
        )),
        "messageVideoNote" => Some(DialogMediaPreview::VideoNote),
        _ => None,
    }
}

fn preview(m: &Value) -> String {
    let c = &m["content"];
    let mut text = preview_payload(c)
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
fn reaction_counts(info: &Value) -> Vec<(String, i32, bool)> {
    info["reactions"]["reactions"].as_array().into_iter().flatten().filter_map(|r| {
        let kind = &r["type"];
        let label = match kind["@type"].as_str()? {
            "reactionTypeEmoji" => kind["emoji"].as_str()?,
            "reactionTypePaid" => "⭐",
            "reactionTypeCustomEmoji" => "✨",
            _ => return None,
        };
        let count = r["total_count"].as_i64()?.clamp(0, i32::MAX as i64) as i32;
        (count > 0 && !label.is_empty()).then(|| (label.to_owned(), count, r["is_chosen"] == true))
    }).collect()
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
        service: service::action(v).is_some(),
        pin_target: (v["content"]["@type"] == "messagePinMessage")
            .then(|| v["content"]["message_id"].as_i64()).flatten(),
        pin_label: service::label(&v["content"]),
        media_album_id: if matches!(v["content"]["@type"].as_str(),Some("messagePhoto" | "messageVideo")) {
            v["media_album_id"].as_i64().or_else(|| v["media_album_id"].as_str()?.parse().ok()).unwrap_or_default()
        } else { 0 },
        #[cfg(feature = "animated-tgs")]
        builtin_emoji: builtin_emoji::candidate(v),
        #[cfg(all(target_os = "android", feature = "animated-tgs"))]
        regular_tgs: builtin_emoji::native_tgs(v),
        reactions: reaction_counts(&v["interaction_info"]),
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
        sticker: matches!(v["content"]["@type"].as_str(), Some("messageSticker" | "messageAnimatedEmoji")),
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

fn player_file(t: playback::Ticket, inbox: &Inbox, gallery: &gallery::Gallery) -> Option<i64> {
    if t.shelf.is_some() { gallery.playback_file(t) } else { t.file(inbox) }
}

#[derive(Default)]
struct Inbox {
    protected_drafts: std::collections::HashSet<i64>,
    bots: std::collections::HashSet<i64>,
    statuses: HashMap<i64, Value>,
    online_until: HashMap<i64, i64>,
    composing: HashMap<i64, std::collections::BTreeMap<i64, Instant>>,
    list_index: i32,
    // UI indices can move. Pins are keyed by TDLib's stable list ID.
    list_id: i64,
    pinned_in: HashMap<i64, Vec<i64>>,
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
            "updateMessageInteractionInfo"
                if self.selected.is_some() && v["chat_id"].as_i64() == self.selected =>
            {
                if let Some(m) = self.messages.iter_mut().find(|m| v["message_id"] == m.id) {
                    let counts = reaction_counts(&v["interaction_info"]);
                    if counts != m.reactions {
                        m.reactions = counts;
                        self.history_dirty = true;
                    }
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
                    m.sticker = matches!(content["@type"].as_str(), Some("messageSticker" | "messageAnimatedEmoji"));
                    #[cfg(feature = "animated-tgs")]
                    { m.builtin_emoji = allowed.then(|| builtin_emoji::candidate(&edited)).flatten(); }
                    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
                    { m.regular_tgs = allowed && builtin_emoji::native_tgs(&edited); }
                    m.pin_label = service::label(&v["new_content"]);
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
                service::resolve_pins(&mut self.messages);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConnectionPhase {
    Quiet,
    WaitingForNetwork,
    ConnectingToProxy,
    Connecting,
    Updating,
    Unknown,
}

/// Telegram applied the text of the edit in flight. Its own answer to the
/// request normally confirms first; this covers an answer that never comes.
fn edit_confirmed(pending: &Option<(i64, i64, u64, u64, String)>, v: &Value) -> Option<Update> {
    let (chat, id, open, token, text) = pending.as_ref()?;
    if v["@type"] != "updateMessageContent" || v["chat_id"] != *chat || v["message_id"] != *id {
        return None;
    }
    let c = &v["new_content"];
    let now = c["text"]["text"].as_str().or_else(|| c["caption"]["text"].as_str())?;
    (now.trim() == text.trim()).then(|| Update::Edited(*open, *id, *token, true))
}

fn connection_phase(kind: &str) -> ConnectionPhase {
    match kind {
        "connectionStateWaitingForNetwork" => ConnectionPhase::WaitingForNetwork,
        "connectionStateConnectingToProxy" => ConnectionPhase::ConnectingToProxy,
        "connectionStateConnecting" => ConnectionPhase::Connecting,
        "connectionStateUpdating" => ConnectionPhase::Updating,
        "connectionStateReady" => ConnectionPhase::Quiet,
        _ => ConnectionPhase::Unknown,
    }
}

#[cfg(target_os = "android")]
fn android_notice_effects(
    client: &Client,
    policy: &mut native_notifications::Policy,
    cards: &mut android_notice_model::ConversationCards,
    actions: &notifications_android::ActionSession,
    effects: Vec<android_notice_model::Effect>,
) {
    use android_notice_model::Effect;
    let mut removed = Vec::new();
    for effect in effects {
        match effect {
            Effect::Send(request) => actions.send_if_current(|| client.send(request)),
            Effect::Remove(id) => {
                policy.forget_android(id);
                cards.remove(id);
                removed.push(id);
            }
            Effect::Error { id, uncertain } => {
                // Keep inert presentation identity until the TD leaf retracts;
                // the v3 action model has already invalidated its route.
                actions.failed(id, uncertain);
            }
        }
    }
    actions.remove(&removed, false);
}

fn run(
    dir: PathBuf,
    rx: Receiver<Command>,
    emit: impl Fn(Update),
    offline: bool,
    mut want_notices: bool,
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
    let mut connection = ConnectionPhase::Quiet;
    let mut automatic = true;
    let mut gallery = gallery::Gallery::default();
    #[cfg(target_os = "android")]
    let mut shelf_pending = None;
    let mut picker = stickers::Picker::default();
    // The edit in flight: (chat, message, open, attempt, text). Telegram's own
    // content update also confirms it, in case the request's answer is lost.
    let mut pending_edit: Option<(i64, i64, u64, u64, String)> = None;
    #[cfg(feature = "animated-tgs")]
    let mut emoji = builtin_emoji::Resolver::default();
    let mut account = AccountState::default();
    let mut storage = storage::Requests::default();
    let mut devices = devices::Requests::default();
    let mut privacy = privacy::Requests::default();
    let mut notices = native_notifications::Policy::default();
    #[cfg(target_os = "android")]
    let mut android_notices = android_notice_model::Model::default();
    #[cfg(target_os = "android")]
    let mut android_cards = android_notice_model::ConversationCards::default();
    #[cfg(target_os = "android")]
    let android_actions=(!offline).then(||notifications_android::attach_actions(reports.clone()));
    let mut notice_account = None;
    let mut configured_notices = None;
    let mut first_connection_ready = false;
    let mut pins=dock::Pins::default();
    let mut statuses=dock::Statuses::default();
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
    let mut logout_pending = false;
    let mut lists = ListRequests::default();
    let mut pages = 0;
    let mut sequence = 0u64;
    let mut submissions = HashMap::<u64, (i32, String)>::new();
    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    let mut emoji_deliveries = builtin_emoji_seam::Deliveries::default();
    let mut limit = 100;
    let mut reorder: Option<Instant> = None;
    // Everything received so far has reached the UI.
    let mut settled = true;
    #[cfg(target_os = "android")]
    let mut foreground = None;
    #[cfg(target_os = "android")]
    let mut network = None;
    loop {
        reports.waker().disarm();
        #[cfg(target_os = "android")]
        if !offline && stage == State::Ready {
            let active = notifications_android::app_in_foreground();
            let kind = notifications_android::network();
            if network != Some(kind) || (active && foreground == Some(false)) {
                let name = match kind {
                    0 => "networkTypeNone",
                    1 => "networkTypeWiFi",
                    2 => "networkTypeMobile",
                    _ => "networkTypeOther",
                };
                client.send(json!({"@type":"setNetworkType","type":{"@type":name}}));
                network=Some(kind);
            }
            if foreground != Some(active) {
                client.send(json!({"@type":"setOption","name":"online","value":{"@type":"optionValueBoolean","value":active}}));
                foreground = Some(active);
            }
        }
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
            Ok(Command::StickerLoad(req,tab,h,open)) => {
                if stage==State::Ready && open==inbox.generation && inbox.selected==inbox.handles.resolve(h) {
                    picker.load(req,tab,inbox.selected,open,|q|client.send(q));
                }
            }
            Ok(Command::StickerBrowse(req,tab,h,open,pack,query,chip)) => {
                if stage==State::Ready && open==inbox.generation && inbox.selected==inbox.handles.resolve(h) {
                    picker.browse(req,tab,&pack,&query,&chip);
                }
            }
            Ok(Command::StickerSend(req,index,h,open,reply)) => {
                let sent=stage==State::Ready && open==inbox.generation && inbox.selected==inbox.handles.resolve(h)
                    && picker.send_request(req,index,inbox.selected,open,reply).map(|q|client.send(q)).is_some();
                if !sent { emit(Update::Notice("Не отправлено: панель больше не относится к этому чату.")); }
            }
            Ok(Command::Edit(h,id,open,token,text)) => {
                let result = if stage==State::Ready && open==inbox.generation {
                    inbox.message_request(h,id,&MessageOp::Edit(text.clone()))
                } else {None};
                if let Some(mut q)=result {
                    pending_edit=q["chat_id"].as_i64().map(|chat|(chat,id,open,token,text));
                    q["@extra"]=json!({"edited":id,"open":open,"attempt":token}); client.send(q);
                } else {emit(Update::Edited(open,id,token,false))}
            }
            Ok(Command::PostPhoto(path)) if stage==State::Ready && account.id>0=>{
                if !lane.story(account.id,path){emit(Update::Notice("Фото уже обрабатывается."))}
            }
            Ok(Command::GallerySearch(ticket, query)) if stage == State::Ready => {
                gallery.search(&client, ticket, &query);
            }
            Ok(Command::Gallery(e,h,k,arg)) if stage==State::Ready=>{
                let id=if h==0{account.id}else{inbox.handles.resolve(h).unwrap_or_default()};
                if k == "source" {
                    if let Some((chat, message, own)) = gallery.source_chat(e, &arg) {
                        if let Some(generation) = arg.split_once(':').and_then(|(g, _)| g.parse::<i32>().ok()) {
                            emit(Update::ShelfJump(e, generation, inbox.handles.insert(chat), message, own));
                        }
                    }
                } else {
                    gallery.command(&client,e,id,h==0,&k,&arg,&emit);
                }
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
                inbox.list_id=folder;
                inbox.list_index=i; inbox.list_open=open; inbox.awaiting_list=true;
                reorder=None;
                inbox.order.clear();inbox.dirty=true;pages=0;limit=100;
                client.send(lists.request(limit,folder));
            }
            Ok(Command::Batch(kind,handles,delta)) if stage==State::Ready=>{
                let ids=handles.into_iter().filter_map(|h|inbox.handles.resolve(h)).collect::<Vec<_>>();
                match kind{
                    crate::ChatAction::Reorder if !ids.is_empty() && !inbox.awaiting_list=>{
                        let mut pinned=inbox.order.iter().copied().filter(|id|inbox.is_pinned(*id)).collect::<Vec<_>>();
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
            Ok(Command::SystemNotifications(on)) => want_notices = on,
            Ok(Command::Settings) if stage == State::Ready => {
                account.read_alerts(&client);
            }
            Ok(Command::RefreshStorage) if stage == State::Ready && !logged_out && !logout_pending => {
                if let Some(request) = storage.begin(Instant::now()) {
                    emit(Update::Storage(storage::Snapshot::Loading));
                    client.send(request);
                }
            }
            Ok(Command::RefreshDevices) if stage == State::Ready && !logged_out && !logout_pending => {
                if let Some(request) = devices.begin(Instant::now()) {
                    emit(Update::Devices(devices::Snapshot::Loading));
                    client.send(request);
                }
            }
            Ok(Command::RefreshPrivacy) if stage == State::Ready && !logged_out && !logout_pending => {
                if let Some((snapshot, reads)) = privacy.begin(Instant::now()) {
                    emit(Update::Privacy(snapshot));
                    for request in reads {
                        client.send(request);
                    }
                }
            }
            Ok(Command::Logout) if stage == State::Ready => {
                storage.invalidate();
                devices.invalidate();
                privacy.invalidate();
                emit(Update::Storage(storage::Snapshot::Idle));
                emit(Update::Devices(devices::Snapshot::Idle));
                emit(Update::Privacy(privacy::Snapshot::default()));
                // Invalidate queued notices before requesting the account change.
                #[cfg(not(target_os = "android"))]
                notices.activate(None, native_notifications::deliver);
                #[cfg(target_os = "android")]
                {
                    notices.activate(None, |_| {});
                    android_notices.logout();
                    android_cards.clear();
                    if let Some(actions) = &android_actions { actions.clear(); }
                }
                notice_account = None;
                logout_pending = true;
                client.send(json!({"@type":"logOut","@extra":"logout"}));
            }
            Ok(Command::Refresh) if stage == State::Ready => {
                pages = 0;
                client.send(lists.request(limit,folder))
            }
            Ok(Command::Listened(ticket)) if stage==State::Ready=>{
                if let Some((chat, id)) = gallery.mark_listened(ticket) {
                    client.send(json!({"@type":"openMessageContent","chat_id":chat,"message_id":id}));
                } else if let Some(m)=ticket.item(&inbox).filter(|m|matches!(m.asset.0,3|5)&&!m.outgoing&&!m.listened){
                    client.send(json!({"@type":"openMessageContent","chat_id":m.chat_id,"message_id":m.id}));
                }
            }
            #[cfg(all(target_os = "android", feature = "animated-tgs"))]
            Ok(Command::FetchBuiltinTgs(ticket,asset,refresh))=>{
                // Speculative typed replay must not displace a positive
                // foreground owner even if the UI changed across this queue.
                let allowed = stage==State::Ready
                    && player.is_none_or(|t|t.preview())
                    && ticket.preview()
                    && ticket.item(&inbox).is_some_and(|m|m.regular_tgs && m.asset.1==asset);
                if !allowed {
                    emit(Update::Player(ticket,Default::default(),None));
                }else if let Some(path)=(!refresh).then(||inbox.originals.path(asset)).flatten() {
                    player=None;
                    emit(Update::Player(ticket,playback::MediaFile::local(4,path),None));
                }else if let Some(mut q)=ticket.download(asset){
                    q["limit"]=json!(64*1024);
                    player=Some(ticket);
                    client.send(q);
                }
            }
            Ok(Command::Fetch(ticket)) if stage==State::Ready=>{
                player=None;
                lane.cancel_original();
                let file = player_file(ticket, &inbox, &gallery);
                if let Some(path)=file.and_then(|id|inbox.originals.path(id)){
                    if ticket.kind==1{player=Some(ticket);lane.request_original(ticket,path)}
                    else{emit(Update::Player(ticket,playback::MediaFile::local(ticket.kind,path),None))}
                }else if let Some(q)=file.and_then(|id| ticket.download(id)){player=Some(ticket);client.send(q)}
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
            Ok(Command::ReactionMenu(h, open, id, serial)) if stage == State::Ready => {
                if let Some(chat) = inbox.selected.filter(|chat| {
                    inbox.generation == open && inbox.handles.resolve(h) == Some(*chat) && id > 0
                    && inbox.messages.binary_search_by_key(&id, |m| m.id).is_ok()
                }) {
                    client.send(json!({"@type":"getMessageAvailableReactions","chat_id":chat,
                        "message_id":id,"row_size":7,"@extra":{"reaction_menu":serial,"row":id,"open":open}}));
                }
            }
            Ok(Command::Message(h, id, op @ MessageOp::React(_, _, token))) => {
                if let Some(q) = inbox.message_request(h, id, &op).filter(|_| stage == State::Ready) {
                    client.send(q)
                } else {
                    emit(Update::Reaction(inbox.generation, token, false));
                    inbox.history.retry_row(id);
                    inbox.history_dirty = true;
                }
            }
            Ok(Command::Message(h,id,op)) if stage==State::Ready => {
                if let Some(q)=inbox.message_request(h,id,&op) {client.send(q)}
                else {emit(Update::Notice("Сообщение недоступно. Откройте чат заново."))}
            }
            Ok(Command::Photos(h,open,files,reply)) => {
                if let Some(chat) = inbox.selected.filter(|chat| stage == State::Ready
                    && open == inbox.generation && Some(*chat) == inbox.handles.resolve(h)
                    && (1..=10).contains(&files.len()) && files.iter().all(|p|p.is_file())) {
                    let mut contents = files.iter().map(|p|json!({
                        "@type":"inputMessagePhoto","photo":{"@type":"inputFileLocal","path":p}
                    })).collect::<Vec<_>>();
                    let mut q = if contents.len() == 1 {
                        json!({"@type":"sendMessage","input_message_content":contents.remove(0)})
                    } else {
                        json!({"@type":"sendMessageAlbum","input_message_contents":contents})
                    };
                    q["chat_id"]=json!(chat);
                    q["@extra"]=json!("composer-media");
                    if let Some(id)=reply {
                        q["reply_to"]=json!({"@type":"inputMessageReplyToMessage","message_id":id});
                    }
                    client.send(q);
                } else {
                    emit(Update::Notice("Не удалось отправить фотографии. Проверьте выбранный чат и файлы."));
                }
            }
            Ok(Command::Queue(h, id, seq)) if stage==State::Ready => {
                if let Some(chat)=inbox.handles.resolve(h) {
                    client.send(music::search(chat,id,seq));
                }
            }
            Ok(Command::QueuePlay(h,id,seq)) if stage==State::Ready => {
                if let Some(chat)=inbox.handles.resolve(h) {
                    client.send(json!({"@type":"getMessage","chat_id":chat,"message_id":id,
                        "@extra":{"music_play":seq,"chat":chat,"id":id}}));
                } else {emit(Update::QueueFile(seq,None));}
            }
            Ok(Command::SaveDraft(h, seq, text)) if stage == State::Ready => {
                if let Some(id) = inbox.handles.resolve(h)
                    .filter(|id| !inbox.protected_drafts.contains(id) && text.chars().count()<=4096)
                {
                    client.send(drafts::request(id, h, seq, &text));
                } else {
                    emit(Update::DraftResult(h, seq, false));
                }
            }
            Ok(Command::Send(h, text, reply)) if stage == State::Ready => {
                if let Some(mut q) = inbox.send_request(h, &text) {
                    if let Some(id)=reply {
                        q["reply_to"]=json!({"@type":"inputMessageReplyToMessage","message_id":id});
                    }
                    sequence += 1;
                    q["@extra"]["request"] = json!(sequence);
                    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
                    if account.id>0 {
                        if let (Some(chat),Some(symbol))=(inbox.selected,builtin_emoji::local_text(&text)) {
                            let s=builtin_emoji_seam::Scope {account:account.id,chat,open:inbox.generation};
                            emoji_deliveries.submit(s,sequence,symbol,Instant::now());
                        }
                    }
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
            Ok(Command::Pins(h,what,value)) if stage==State::Ready=>pins.command(&client,h,&what,value),
            Ok(Command::History(h,open,around)) if stage == State::Ready => {
                if let Some(id) = inbox.handles.resolve(h) {
                    if let Some(old) = inbox.selected {
                        client.send(json!({"@type":"closeChat","chat_id":old}));
                    }
                    picker=Default::default();
                    inbox.select(Some(id));
                    if notice_account.is_some() && native_notifications::active_chat(Some(id)).is_some() {
                        #[cfg(not(target_os = "android"))]
                        notices.clear_chat(id, native_notifications::deliver);
                        #[cfg(target_os = "android")]
                        if let Some(actions) = &android_actions {
                            let mut removed = Vec::new();
                            notices.clear_chat(id, |effect| {
                                if let native_notifications::NoticeAction::Remove(n) = effect {
                                    android_notices.remove(n);
                                    android_cards.remove(n);
                                    removed.push(n);
                                }
                            });
                            actions.remove(&removed, false);
                        }
                    }
                    inbox.generation=open;
                    player=None;
                    lane.cancel_original();
                    presence.open(&client,id,h);
                    pins.open(&client,id,h,String::new());
                    statuses.refresh(&client,&mut inbox,&emit);
                    thumbs=Default::default();
                    client.send(json!({"@type":"openChat","chat_id":id}));
                    if let Some(q) = if let Some(id) = around { inbox.jump(id) } else { inbox.fetch() } {
                        client.send(q)
                    }
                }
            }
            Ok(Command::Retry(open)) if open==inbox.generation=>{
                if let Some(q)=inbox.schedule(Instant::now(),true){client.send(q)}
            }
            Ok(Command::Jump(h,old,open,id)) if old==inbox.generation && inbox.selected==inbox.handles.resolve(h)=>{
                picker=Default::default();player=None;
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
                pins.open(&client,0,0,String::new());
                if let Some(old) = inbox.selected {
                    client.send(json!({"@type":"closeChat","chat_id":old}));
                }
                presence=Default::default();thumbs=Default::default();player=None;lane.cancel_original();
                picker=Default::default();
                inbox.select(None)
            }
            _ => {}
        }
        let configure = stage == State::Ready && !offline && !logout_pending && want_notices && native_notifications::SUPPORTED;
        if stage == State::Ready && !offline && native_notifications::SUPPORTED && Some(configure) != configured_notices {
            configured_notices = Some(configure);
            if configure {
                client.send(json!({"@type":"setOption","name":"notification_group_size_max",
                    "value":{"@type":"optionValueInteger","value":"3"},"@extra":"native-notification-config"}));
            }
            client.send(json!({"@type":"setOption","name":"notification_group_count_max",
                "value":{"@type":"optionValueInteger","value":if configure {"8"} else {"0"}},
                "@extra":"native-notification-config"}));
        }
        let owner = (configure && first_connection_ready && !logged_out && account.id > 0).then_some(account.id);
        if owner != notice_account {
            notice_account = owner;
            #[cfg(not(target_os = "android"))]
            notices.activate(owner, native_notifications::deliver);
            #[cfg(target_os = "android")]
            {
                notices.activate(owner, |_| {});
                android_cards.clear();
                if let Some(actions) = &android_actions { actions.clear(); }
            }
            if owner.is_some() {
                account.read_alerts(&client);
            }
        }
        #[cfg(target_os = "android")]
        if let Some(actions)=&android_actions {
            android_notices.account(owner);
            let queued=actions.take();
            let permitted=owner.is_some() && (queued.is_empty() || notifications_android::permission_status()==1);
            let now=Instant::now();
            let expired=android_notices.expire(now);
            android_notice_effects(&client, &mut notices, &mut android_cards, actions, expired);
            for (id,event) in queued {
                let request=if permitted && notices.android_target(id).is_some() {
                    android_notices.begin(id,event,now)
                } else {None};
                if let Some(q)=request {
                    actions.send_if_current(|| client.send(q));
                } else {
                    actions.failed(id, false);
                }
            }
        }
        if reorder.is_some_and(|t| t.elapsed() >= Duration::from_millis(450)) {
            client.send(lists.request(limit, folder));
            reorder = None;
        }
        let mail = reports.take();
        if let Some((req, first, end)) = mail.picker_window { picker.window(req, first, end); }
        if let Some((req, first, end)) = mail.picker_rail {picker.rail_window(req,first,end);}
        picker.pump(|q|client.send(q),&emit);
        if let Some((req, index)) = mail.picker_motion { picker.motion(req, index); }
        if player.is_some()
            && (mail.cancel == player || player.is_some_and(|t| player_file(t, &inbox, &gallery).is_none()))
        {
            player = None;
            lane.cancel_original();
        }
        #[cfg(feature = "animated-tgs")]
        emoji.account(if stage == State::Ready && !offline && !logged_out { account.id } else { 0 });
        #[cfg(feature = "animated-tgs")]
        let new_emoji_report = mail.view.is_some();
        if let Some(view) = mail.view {
            #[cfg(feature = "animated-tgs")]
            emoji.report(&view, Instant::now());
            inbox.report(view);
        }
        #[cfg(feature = "animated-tgs")]
        if let Some(request) = emoji.poll(&mut inbox, Instant::now(), new_emoji_report) {
            client.send(request);
        }
        if stage == State::Ready {
            for file in mail.portraits {
                inbox.media.request(&client, file)
            }
        }
        if let Some(band) = mail.chats.filter(|b| {
            b.list == inbox.list_index && b.open == inbox.list_open && stage == State::Ready
        }) {
            let peers=band.peers.iter().filter_map(|&h|inbox.handles.resolve(h)).collect();
            statuses.band(&client,peers,&mut inbox,&emit);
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
                    if player_file(t, &inbox, &gallery).is_some() {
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
                decoders::Output::Sticker(req,index,img) => {
                    if let Some(img)=img { emit(Update::StickerImage(req,index,img,permit)); }
                }
                decoders::Output::Profile(e, id, img) => gallery.finish(e, id, img, permit, &emit),
                decoders::Output::ShelfThumbnail(e,generation,id,img) => gallery.finish_shelf(e,generation,id,img,permit,&emit),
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
        let playing = player.and_then(|t| player_file(t, &inbox, &gallery));
        downloads.expire(Instant::now(), |id| {
            thumbs.completed(id, None);
            inbox.media.completed(id, None);
            gallery.completed(id, None);
            picker.completed(id, None);
        });
        thumbs.offer(&mut downloads);
        inbox.media.offer(&mut downloads);
        gallery.offer(&mut downloads);
        picker.offer(&mut downloads);
        if let Some((req, index, file)) = picker.motion_ready() { emit(Update::StickerMotion(req, index, file)); }
        downloads.submit(playing, |q| client.send(q));
        lane.start(|| {
            thumbs
                .visible()
                .or_else(|| picker.next())
                .or_else(|| gallery.next())
                .or_else(|| inbox.media.next())
                .or_else(|| thumbs.near())
        });
        #[cfg(target_os = "android")]
        {
            let current = if stage == State::Ready && !logged_out && !logout_pending {
                gallery.shelf_pending(&downloads, lane.shelf_flight())
            } else {
                None
            };
            if let Some(changed) = gallery::ShelfPending::edge(&mut shelf_pending, current) {
                emit(Update::GalleryShelfPending(changed));
            }
        }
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
        let settings_now = Instant::now();
        if storage.expire(settings_now) {
            emit(Update::Storage(storage::Snapshot::Failed));
        }
        if devices.expire(settings_now) {
            emit(Update::Devices(devices::Snapshot::Failed));
        }
        if let Some(snapshot) = privacy.expire(settings_now) {
            emit(Update::Privacy(snapshot));
        }
        let Some(v) = v else { continue };
        if super::native::is_wake(&v) {
            continue;
        }
        settled = false;
        if let Some(done)=edit_confirmed(&pending_edit,&v) {
            pending_edit=None;
            emit(done);
        }
        if music::handle(&v,&client,&emit) {continue;}
        if storage::owns(&v) {
            if let Some(snapshot) = storage.reply(&v, Instant::now()) {
                emit(Update::Storage(snapshot));
            }
            continue;
        }
        if devices::owns(&v) {
            if let Some(snapshot) = devices.reply(&v, settings_now) {
                emit(Update::Devices(snapshot));
            }
            continue;
        }
        if privacy::owns(&v) {
            if let Some(snapshot) = privacy.reply(&v, settings_now) {
                emit(Update::Privacy(snapshot));
            }
            continue;
        }
        if v["@extra"] == "native-notification-config" { continue; }
        if v["@extra"] == "logout" && v["@type"] == "error" { logout_pending = false; }
        #[cfg(target_os = "android")]
        if let Some(actions) = &android_actions {
            // Chat rules can arrive before notification activation. They
            // belong to this worker only; pending tokens do not cross accounts.
            let revoked=android_notices.observe(&v,notifications_android::previews());
            let (purged, mut revoked_members) = android_cards.purge(&revoked);
            revoked_members.extend(revoked);
            revoked_members.sort_unstable();
            revoked_members.dedup();
            for id in revoked_members {
                android_notices.remove(id);
                notices.forget_android(id);
            }
            actions.remove(&purged, true);
            if notice_account.is_some() {
                let effects=android_notices.result(&v);
                // Recheck the device permission before a delayed getMessage
                // response triggers the actual send/mark operation.
                if effects.iter().any(|e|matches!(e,android_notice_model::Effect::Send(_)))
                    && notifications_android::permission_status()!=1
                {
                    if let Some(id)=v["@extra"]["notice_action"].as_u64().and_then(|i|u32::try_from(i).ok()) {
                        android_notices.remove(id);
                        actions.failed(id, false);
                    }
                } else {
                    android_notice_effects(&client, &mut notices, &mut android_cards, actions, effects);
                }
            }
            // Never route our synthetic notification query results into chat
            // history, or display a raw TDLib error or pending reply.
            if v["@extra"]["notice_action"].is_number() {continue;}
        }
        if notice_account.is_some() {
            let kind = v["@type"].as_str().unwrap_or_default();
            if matches!(kind, "updateNewMessage" | "updateNotificationGroup" | "updateNotification"
                | "updateActiveNotifications" | "updateChatReadInbox" | "chat" | "updateNewChat"
                | "updateChatNotificationSettings" | "updateScopeNotificationSettings" | "scopeNotificationSettings") {
                let visible = if matches!(kind, "updateNewMessage" | "updateNotificationGroup") {
                    native_notifications::active_chat(inbox.selected)
                } else { None };
                #[cfg(not(target_os = "android"))]
                notices.event(&v, visible, Instant::now(), native_notifications::deliver);
                #[cfg(target_os = "android")]
                if let Some(actions) = &android_actions {
                    use native_notifications::NoticeAction;
                    let now=Instant::now();
                    let mut effects=Vec::new();
                    notices.event(&v,visible,now,|effect|effects.push(effect));
                    let mut removed = Vec::new();
                    let mut published = Vec::new();
                    let mut clear = false;
                    for effect in effects {
                        match effect {
                            NoticeAction::Publish(notice) => {
                                if let Some(target)=notices.android_target(notice.id) {
                                    let Some(card) = android_cards.publish(notice.id, target.0) else {
                                        clear = true;
                                        break;
                                    };
                                    let title=inbox.chats.get(&target.0).map(|c|c.title.as_str()).unwrap_or("");
                                    let preview = notifications_android::preview_state();
                                    let badge=android_notices.publish(notice.id,target,preview & 1 != 0,
                                        now,title,|sender|inbox.names.get(&sender).map(String::as_str)
                                            .or_else(||inbox.chats.get(&sender).map(|c|c.title.as_str())));
                                    published.push((notice, card, preview, badge));
                                }
                            }
                            NoticeAction::Remove(n) => {
                                android_notices.remove(n);
                                android_cards.remove(n);
                                removed.push(n);
                            }
                            NoticeAction::Clear => {
                                clear = true;
                                break;
                            }
                        }
                    }
                    if clear {
                        android_notices.clear();
                        android_cards.clear();
                        actions.clear();
                    } else {
                        // Retractions from this TDLib event reach MAIN atomically.
                        removed.sort_unstable();
                        removed.dedup();
                        actions.remove(&removed, false);
                        for (notice, card, preview, badge) in published {
                            if !removed.contains(&notice.id) {
                                actions.publish(notice, card, preview, badge);
                            }
                        }
                    }
                }
            }
        }
        #[cfg(feature = "animated-tgs")]
        if v["@extra"]["builtin_emoji"].is_number() {
            emoji.complete(&mut inbox, &v, Instant::now());
            continue;
        }
        if let (Some(serial), Some(id), Some(open)) = (v["@extra"]["reaction_menu"].as_i64(),
                v["@extra"]["row"].as_i64(), v["@extra"]["open"].as_u64()) {
            if open == inbox.generation {
                emit(Update::ReactionMenu(open, id, serial as i32, bridge::available_reactions(&v)));
            }
            continue;
        }
        // Acknowledge before republishing the row. The interaction update
        // may have arrived first, or a rejection may leave the data unchanged.
        if let (Some(id), Some(token)) = (
            v["@extra"]["reaction"].as_i64(),
            v["@extra"]["tap"].as_u64(),
        ) {
            if v["@extra"]["open"].as_u64() == Some(inbox.generation) {
                emit(Update::Reaction(inbox.generation, token, v["@type"] == "ok"));
                inbox.history.retry_row(id);
                inbox.history_dirty = true;
            }
            continue;
        }
        if pins.event(&client,&v,&inbox,&emit) || statuses.event(&client,&v,&mut inbox,&emit) {continue;}
        if v["@type"]=="updateUnreadChatCount" {
            if let Some(id)=v["chat_list"]["chat_folder_id"].as_i64() {
                emit(Update::FolderCount(id,v["unread_count"].as_i64().unwrap_or_default() as i32));
            }
        }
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
            first_connection_ready |= v["state"]["@type"] == "connectionStateReady";
            let next = connection_phase(v["state"]["@type"].as_str().unwrap_or(""));
            if next != connection {
                connection = next;
                if stage == State::Ready {
                    emit(Update::Connection(connection))
                }
            }
            continue;
        }
        if picker.accept(&v,inbox.generation,&client) {continue;}
        if let (Some(id),Some(open),Some(token))=(v["@extra"]["edited"].as_i64(),v["@extra"]["open"].as_u64(),v["@extra"]["attempt"].as_u64()) {
            if pending_edit.as_ref().is_some_and(|p|p.1==id && p.3==token) { pending_edit=None; }
            let ok=v["@type"]=="message" || v["@type"]=="ok" ||
                (v["@type"]=="error" && v["message"]=="MESSAGE_NOT_MODIFIED");
            if open==inbox.generation && v["@type"]=="message" && v["id"]==id {
                inbox.receive(&json!({"@type":"updateMessageContent","chat_id":v["chat_id"],"message_id":id,"new_content":v["content"]}));
            }
            emit(Update::Edited(open,id,token,ok)); continue;
        }
        presence.event(&client, &v);
        if v["@extra"]["background"].is_number() {
            if let Some((id, ok)) = downloads.complete(&v) {
                let file = ok.then_some(&v);
                thumbs.completed(id, file);
                inbox.media.completed(id, file);
                gallery.completed(id, file);
                picker.completed(id, file);
            }
            continue;
        }
        if v["@extra"]["unwatch"] == true {
            continue;
        }
        if v["@extra"]["status"].is_number() {
            continue;
        }
        if let Some(seq) = v["@extra"]["draft_seq"].as_u64() {
            if let Some(h) = v["@extra"]["handle"].as_i64() {
                emit(Update::DraftResult(h as i32, seq, v["@type"] == "ok"));
            }
            continue;
        }
        if let Some((id, draft)) = drafts::incoming(&v) {
            if let Some(text) = draft {
                inbox.protected_drafts.remove(&id);
                emit(Update::Draft(inbox.handles.insert(id), text.into()));
            } else {
                inbox.protected_drafts.insert(id);
            }
        }
        if let Some(seq) = v["@extra"]["request"].as_u64() {
            if let Some((h, s)) = submissions.remove(&seq) {
                if v["@type"] == "error" {
                    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
                    emoji_deliveries.forget(seq);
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
                        && player_file(t, &inbox, &gallery).is_some_and(|id| v["id"] == id)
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
            let was_ready = stage == State::Ready;
            stage = state(v["authorization_state"]["@type"].as_str().unwrap_or(""));
            if was_ready && stage != State::Ready {
                storage.invalidate();
                devices.invalidate();
                privacy.invalidate();
                emit(Update::Storage(storage::Snapshot::Idle));
                emit(Update::Devices(devices::Snapshot::Idle));
                emit(Update::Privacy(privacy::Snapshot::default()));
            }
            if stage!=State::Ready {picker=Default::default();}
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
                busy = false;
                emit(Update::AuthNotice(classify_error(&v), stage.clone()));
            } else if !v["@extra"].is_null() {
                emit(Update::Notice(legacy_error_text(classify_error(&v))));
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
                        let status = presence::local_user_presence(
                            inbox.statuses.get(&id).unwrap_or(&Value::Null),
                            chrono::Utc::now().timestamp(),
                        );
                        Some((
                            users.insert(id),
                            inbox.names.get(&id)?.clone(),
                            Some(status),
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
                        let mut label = String::new();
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
                Some("updateChatPosition" | "updateChatLastMessage" | "updateChatDraftMessage")
            ) {
                reorder.get_or_insert_with(Instant::now);
            }
            if v["@type"] == "updateFile" {
                // Completion for each background transfer is routed once by
                // its serial above. Do not retain arbitrary TDLib file paths.
                continue;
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
                        | "updateMessageInteractionInfo"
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
            #[cfg(all(target_os = "android", feature = "animated-tgs"))]
            if matches!(v["@type"].as_str(),Some("message"|"updateMessageSendSucceeded"|"updateMessageSendFailed")) {
                let s=inbox.selected.filter(|_|account.id>0 && !logged_out && !logout_pending)
                    .map(|chat|builtin_emoji_seam::Scope{account:account.id,chat,open:inbox.generation});
                if let Some((scope,(id,symbol)))=s.zip(emoji_deliveries.observed(s,&v,Instant::now(),builtin_emoji::local_result)){
                    emit(Update::StandaloneEmojiSent(scope.open,inbox.handles.insert(scope.chat),id,symbol));
                }
            }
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
    #[cfg(not(target_os = "android"))]
    notices.activate(None, native_notifications::deliver);
    #[cfg(target_os = "android")]
    if let Some(actions) = &android_actions { actions.clear(); }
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
                    false,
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
        for (kind, expected) in [
            ("connectionStateWaitingForNetwork", ConnectionPhase::WaitingForNetwork),
            ("connectionStateConnectingToProxy", ConnectionPhase::ConnectingToProxy),
            ("connectionStateConnecting", ConnectionPhase::Connecting),
            ("connectionStateUpdating", ConnectionPhase::Updating),
            ("connectionStateReady", ConnectionPhase::Quiet),
            ("connectionStateUnrecognized", ConnectionPhase::Unknown),
            ("", ConnectionPhase::Unknown),
        ] {
            assert_eq!(connection_phase(kind), expected);
        }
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
        let kind = classify_error(&json!({"message":"sensitive"}));
        assert_eq!(kind, AuthErrorKind::RequestFailed);
        assert!(!legacy_error_text(kind).contains("sensitive"));
    }
    #[test]
    fn chat_pins_follow_the_list_id_not_the_folder_slot() {
        let mut i = Inbox::default();
        i.receive(&json!({"@type":"updateNewChat","chat":{"id":17,"title":"Test","positions":[
            {"list":scope(0),"order":"35","is_pinned":true},
            {"list":scope(47),"order":"36","is_pinned":false},
            {"list":scope(12),"order":"37","is_pinned":true}
        ]}}));
        i.receive(&json!({"@type":"chats","chat_ids":[17]}));
        fn check(i: &mut Inbox, slot: i32, id: i64, pinned: bool) {
            i.list_index = slot;
            i.list_id = id;
            i.list_open += 1;
            assert_eq!(i.dialog_patch().unwrap().changes[0].2.pinned, pinned);
        }
        check(&mut i, 0, 0, true);
        check(&mut i, 1, 47, false);
        check(&mut i, 2, 12, true);
        check(&mut i, 1, 12, true);
        i.receive(&json!({"@type":"updateChatPosition","chat_id":17,
            "position":{"list":scope(12),"order":"0","is_pinned":true}}));
        assert!(!i.dialog_patch().unwrap().changes[0].2.pinned);
        check(&mut i, 0, 0, true);
        i.receive(&json!({"@type":"updateChatDraftMessage","chat_id":17,
            "positions":[{"list":scope(-1),"order":"15","is_pinned":true}]}));
        check(&mut i, 0, 0, false);
        check(&mut i, -1, -1, true);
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
    fn media_album_identity_is_exact_and_only_for_visual_media() {
        let names=HashMap::new();
        let mut v=json!({"id":11,"chat_id":4,"media_album_id":"9007199254740993",
            "content":{"@type":"messagePhoto"}});
        assert_eq!(message(&v,4,&names).unwrap().media_album_id,9007199254740993);
        v["content"]["@type"]=json!("messageVideo");
        v["media_album_id"]=json!(123);
        assert_eq!(message(&v,4,&names).unwrap().media_album_id,123);
        v["content"]["@type"]=json!("messageText");
        assert_eq!(message(&v,4,&names).unwrap().media_album_id,0);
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
    fn dialog_note_fallback_uses_typed_payload_precedence() {
        let voice = |duration| json!({"content":{"@type":"messageVoiceNote","voice_note":{"duration":duration}}});
        for (sec, label) in [(0u64, "🎙 Голосовое 0:00"), (112, "🎙 Голосовое 1:52"), (u64::MAX, "🎙 Голосовое 307445734561825860:15")] {
            assert_eq!(dialog_media_preview(&voice(sec)), Some(DialogMediaPreview::VoiceNote(sec)));
            assert_eq!(preview(&voice(sec)), label);
        }
        let missing = json!({"content":{"@type":"messageVoiceNote"}});
        assert_eq!(dialog_media_preview(&missing), Some(DialogMediaPreview::VoiceNote(0)));
        assert_eq!(preview(&missing), "🎙 Голосовое 0:00");
        let blank = json!({"content":{"@type":"messageVideoNote","caption":{"text":"  \t\n"}}});
        assert_eq!(dialog_media_preview(&blank), Some(DialogMediaPreview::VideoNote));
        assert_eq!(preview(&blank), "Видеосообщение");
        let ordinary = json!({"content":{"@type":"messageVideo"}});
        assert_eq!(dialog_media_preview(&ordinary), None);
        assert_eq!(preview(&ordinary), "Видео");
        let caption = json!({"content":{"@type":"messageVoiceNote","voice_note":{"duration":112},"caption":{"text":"🎙 Голосовое 1:52"}}});
        assert_eq!(dialog_media_preview(&caption), None);
        assert_eq!(preview(&caption), "🎙 Голосовое 1:52");
        let all = json!({"content":{"@type":"messageVideoNote","text":{"text":" raw\n\"{}\" "},"caption":{"text":"caption"},"document":{"file_name":"name"},"audio":{"title":"artist supplied"},"sticker":{"emoji":"🫢"}}});
        assert_eq!(dialog_media_preview(&all), None);
        assert_eq!(preview(&all), "raw \"{}\"");
        let file = json!({"content":{"@type":"messageVideoNote","document":{"file_name":"user file"},"audio":{"title":"artist supplied"}}});
        assert_eq!(dialog_media_preview(&file), None);
        assert_eq!(preview(&file), "user file");
        let malformed = json!({"content":{"@type":42}});
        assert_eq!(dialog_media_preview(&malformed), None);
        assert_eq!(preview(&malformed), "Сообщение");
        assert_eq!(dialog_media_preview(&Value::Null), None);
        let once = json!({"self_destruct_type":{"@type":"messageSelfDestructTypeImmediately"},"content":{"@type":"messageVoiceNote","voice_note":{"duration":112}}});
        assert!(!playback::allowed(&once));
        assert_eq!(dialog_media_preview(&once), Some(DialogMediaPreview::VoiceNote(112)));
        assert_eq!(preview(&once), "🎙 Голосовое 1:52");
    }

    #[test]
    fn dialog_note_fallback_survives_incremental_updates_and_clears_on_replacement() {
        let mut i = Inbox::default();
        let data = json!({"@type":"updateNewChat","chat":{"id":17,"title":"Test","last_message":{"id":128,"content":{"@type":"messageVoiceNote","voice_note":{"duration":112}}}}});
        i.receive(&data);
        i.receive(&json!({"@type":"chats","chat_ids":[17]}));
        let patch = i.dialog_patch().unwrap();
        assert_eq!(patch.order.as_deref(), Some(&[1][..]));
        assert_eq!(patch.changes[0].2.dialog_media_preview, Some(DialogMediaPreview::VoiceNote(112)));
        assert_eq!(patch.changes[0].1.last_message.as_deref(), Some("🎙 Голосовое 1:52"));
        assert_eq!(patch.changes[0].2.latest, "");

        i.receive(&json!({"@type":"updateChatReadInbox","chat_id":17,"unread_count":7}));
        let patch = i.dialog_patch().unwrap();
        assert!(patch.order.is_none());
        assert_eq!(patch.changes[0].2.dialog_media_preview, Some(DialogMediaPreview::VoiceNote(112)));
        assert_eq!(patch.changes[0].1.unread_count, 7);

        i.receive(&json!({"@type":"updateChatLastMessage","chat_id":17,"last_message":{"id":129,"content":{"@type":"messageVideoNote","caption":{"text":"Видеосообщение"}}}}));
        let patch = i.dialog_patch().unwrap();
        assert!(patch.order.is_none());
        assert_eq!(patch.changes[0].2.dialog_media_preview, None);
        assert_eq!(patch.changes[0].1.last_message.as_deref(), Some("Видеосообщение"));

        i.receive(&json!({"@type":"updateChatLastMessage","chat_id":17,"last_message":{"id":130,"content":{"@type":"messageVideoNote"}}}));
        let patch = i.dialog_patch().unwrap();
        assert_eq!(patch.changes[0].2.dialog_media_preview, Some(DialogMediaPreview::VideoNote));

        i.receive(&json!({"@type":"updateChatLastMessage","chat_id":17,"last_message":null}));
        let patch = i.dialog_patch().unwrap();
        assert!(patch.order.is_none());
        assert_eq!(patch.changes[0].2.dialog_media_preview, None);
        assert_eq!(patch.changes[0].1.last_message, None);

        i.receive(&data);
        assert_eq!(i.dialog_patch().unwrap().changes[0].2.dialog_media_preview, Some(DialogMediaPreview::VoiceNote(112)));
        i.receive(&json!({"@type":"chat","id":17,"title":"Test"}));
        let patch = i.dialog_patch().unwrap();
        assert!(patch.order.is_none());
        assert_eq!(patch.changes[0].2.dialog_media_preview, None);
        assert_eq!(patch.changes[0].1.last_message, None);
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
