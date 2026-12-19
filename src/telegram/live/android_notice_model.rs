//! Android-only notification presentation, one-shot routing and TDLib results.
//! Never send locally supplied chat IDs, message IDs, or topics from Android.
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

const KEEP_SEEDS: usize = 256;
const KEEP_CHATS: usize = 512;
const KEEP_NOTICES: usize = 32;
const MAX_NOTICE_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const ACTION_WAIT: Duration = Duration::from_secs(45);
const EARLY_SEND_TTL: Duration = Duration::from_secs(5);
const MAX_REPLY_UTF16: usize = 4096;

fn id(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.parse().ok())
}
fn positive(v: &Value) -> Option<i64> {
    id(v).filter(|n| *n > 0)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Topic {
    Plain,
    Forum(i32),
    Thread(i64),
    Direct(i64),
    Unknown,
}
impl Topic {
    fn from_message(m: &Value) -> Self {
        let v = &m["topic_id"];
        match v["@type"].as_str() {
            Some("messageTopicForum") => positive(&v["forum_topic_id"])
                .and_then(|n| i32::try_from(n).ok())
                .map_or(Self::Unknown, Self::Forum),
            Some("messageTopicThread") => {
                positive(&v["message_thread_id"]).map_or(Self::Unknown, Self::Thread)
            }
            Some("messageTopicDirectMessages") => {
                positive(&v["direct_messages_chat_topic_id"]).map_or(Self::Unknown, Self::Direct)
            }
            // Do not guess general chat for an unsupported or malformed topic.
            None if v.is_null()
                && m["is_topic_message"] != true
                && positive(&m["message_thread_id"]).is_none() =>
            {
                Self::Plain
            }
            _ => Self::Unknown,
        }
    }

    fn send(self) -> Value {
        match self {
            Self::Plain | Self::Unknown => Value::Null,
            Self::Forum(i) => json!({"@type":"messageTopicForum","forum_topic_id":i}),
            Self::Thread(i) => json!({"@type":"messageTopicThread","message_thread_id":i}),
            Self::Direct(i) => {
                json!({"@type":"messageTopicDirectMessages","direct_messages_chat_topic_id":i})
            }
        }
    }

    fn read_source(self) -> Option<&'static str> {
        // TDLib 1.8.61 chooses the read cursor (whole chat vs topic) by this
        // source. messageSourceNotification would use the whole-chat cursor.
        Some(match self {
            Self::Plain => "messageSourceNotification",
            Self::Forum(_) => "messageSourceForumTopicHistory",
            Self::Thread(_) => "messageSourceMessageThreadHistory",
            Self::Direct(_) => "messageSourceDirectMessagesChatTopicHistory",
            Self::Unknown => return None,
        })
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct Key(i64, i64);
impl Key {
    fn incoming(m: &Value) -> Option<Self> {
        let chat = id(&m["chat_id"]).filter(|n| *n != 0)?;
        let msg = positive(&m["id"])?;
        (m["is_outgoing"] == false).then_some(Self(chat, msg))
    }
}
#[derive(Clone, Copy, Default, PartialEq)]
enum PreviewRule {
    #[default]
    Unknown,
    Inherit,
    Show,
    Hide,
}
impl PreviewRule {
    fn from_settings(v: &Value) -> Self {
        match (
            v["use_default_show_preview"].as_bool(),
            v["show_preview"].as_bool(),
        ) {
            (Some(true), _) => Self::Inherit,
            (Some(false), Some(true)) => Self::Show,
            (Some(false), Some(false)) => Self::Hide,
            _ => Self::Unknown,
        }
    }
    fn enabled(self, inherited: bool) -> bool {
        self == Self::Show || (self == Self::Inherit && inherited)
    }
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum ChatKind {
    Private,
    Group,
    Broadcast,
    Secret,
}
impl ChatKind {
    fn from_chat(v: &Value) -> Option<Self> {
        Some(match v["@type"].as_str()? {
            "chatTypePrivate" => Self::Private,
            "chatTypeSecret" => Self::Secret,
            "chatTypeBasicGroup" => Self::Group,
            "chatTypeSupergroup" if v["is_channel"] == true => Self::Broadcast,
            "chatTypeSupergroup" => Self::Group,
            _ => return None,
        })
    }
    fn scope(self) -> usize {
        match self {
            Self::Private | Self::Secret => 0,
            Self::Group => 1,
            Self::Broadcast => 2,
        }
    }
}
#[derive(Clone, Copy, Default)]
struct Chat {
    kind: Option<ChatKind>,
    rule: PreviewRule,
    can_reply: bool,
}
#[derive(Clone, Copy)]
struct Forum {
    key: (i64, i32),
    preview: PreviewRule,
    closed: bool,
}
fn safe_preview_char(c: char) -> bool {
    !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}
fn heading(s: &str) -> String {
    s.trim()
        .chars()
        .filter(|c| safe_preview_char(*c))
        .take(80)
        .collect()
}
fn snippet(s: &str) -> String {
    // Limit both content bytes and rows before JNI. Android may show fewer
    // rows in the collapsed/compact shade.
    let mut rows = Vec::new();
    let mut line = String::new();
    let mut width = 0;
    for c in s.chars().take(225) {
        if c == '\n' || width == 72 {
            if !line.trim().is_empty() {
                rows.push(line.trim().to_owned());
                if rows.len() == 3 {
                    return rows.join("\n");
                }
            }
            line.clear();
            width = 0;
        }
        if safe_preview_char(c) {
            line.push(c);
            width += 1;
        }
    }
    if !line.trim().is_empty() {
        rows.push(line.trim().to_owned());
    }
    rows.join("\n")
}

const TEXT: i32 = 0;
const GENERIC_ATTACHMENT: i32 = 1;
fn attachment_kind(v: &Value) -> i32 {
    match v["@type"].as_str() {
        Some("messageText") => TEXT,
        Some("messagePhoto") => 2,
        Some("messageVideo") => 3,
        Some("messageVoiceNote") => 4,
        Some("messageVideoNote") => 5,
        Some("messageSticker") => 6,
        Some("messageAnimation") => 7,
        Some("messageDocument") => 8,
        Some("messageAudio") => 9,
        Some("messagePoll") => 10,
        Some("messageLocation" | "messageVenue") => 11,
        Some("messageContact") => 12,
        _ => GENERIC_ATTACHMENT,
    }
}
struct Seed {
    key: Key,
    sender: i64,
    topic: Topic,
    content: String,
    attachment: i32,
    private: bool,
    channel_post: bool,
}
impl Seed {
    fn from_message(m: &Value, want_preview: bool) -> Option<Self> {
        let key = Key::incoming(m)?;
        let sender = id(&m["sender_id"]["user_id"])
            .or_else(|| id(&m["sender_id"]["chat_id"]))
            .unwrap_or(0);
        // Keep login/service codes, self-destructing and restricted material
        // generic even if the device's ordinary previews are turned on.
        let private = sender == 777000
            || m["can_be_saved"] == false
            || !m["self_destruct_type"].is_null()
            || !m["restriction_info"].is_null();
        let topic = Topic::from_message(m);
        let c = &m["content"];
        let attachment = attachment_kind(c);
        let text = if attachment == TEXT {
            &c["text"]["text"]
        } else {
            &c["caption"]["text"]
        };
        let content =
            if want_preview && !private && c["has_spoiler"] != true && c["is_secret"] != true {
                snippet(text.as_str().unwrap_or(""))
            } else {
                String::new()
            };
        Some(Self {
            key,
            sender,
            topic,
            content,
            attachment,
            private,
            channel_post: m["is_channel_post"] == true,
        })
    }
}

#[derive(Default)]
pub(super) struct Badge {
    pub title: String,
    pub author: String,
    pub body: String,
    pub attachment: i32,
    pub can_reply: bool,
    pub can_read: bool,
    pub show_preview: bool,
}
pub(super) enum UserAction {
    Reply(String),
    Read,
}
struct Notice {
    account: i64,
    key: Key,
    settings_chat: i64,
    topic: Topic,
    expires: Instant,
    previewed: bool,
    reply: bool,
    read: bool,
    claimed: bool,
}
enum Phase {
    Resolve(UserAction),
    Read,
    Reply { temp: Option<i64> },
}
struct Flight {
    key: Key,
    topic: Topic,
    deadline: Instant,
    phase: Phase,
}
struct EarlySend {
    account: i64,
    key: Key, // Chat plus TDLib's temporary outgoing message ID.
    candidates: Vec<u32>, // Only reply flights already waiting when the update arrived.
    outcome: Option<bool>, // None = consumed, or contradictory (do not guess).
    expires: Instant,
}
// Presentation only. Action routing and the v3 flight model stay keyed by
// the original one-shot native leaf, never by a displayed conversation ID.
#[derive(Default)]
pub(super) struct ConversationCards {
    leaves: HashMap<u32, (i64, u32)>,
}
impl ConversationCards {
    pub fn publish(&mut self, leaf: u32, chat: i64) -> Option<u32> {
        if leaf == 0 || chat == 0 {
            return None;
        }
        if let Some(&(existing, card)) = self.leaves.get(&leaf) {
            return (existing == chat).then_some(card);
        }
        if self.leaves.len() >= KEEP_NOTICES {
            return None;
        }
        let card = self.leaves.values().find(|row| row.0 == chat)
            .map_or(leaf, |row| row.1);
        self.leaves.insert(leaf, (chat, card));
        Some(card)
    }

    pub fn remove(&mut self, leaf: u32) {
        self.leaves.remove(&leaf);
    }

    pub fn purge(&mut self, revoked: &[u32]) -> (Vec<u32>, Vec<u32>) {
        let mut cards: Vec<_> = revoked.iter().filter_map(|leaf| self.leaves.get(leaf).map(|p| p.1)).collect();
        cards.sort_unstable();
        cards.dedup();
        let mut gone = Vec::new();
        self.leaves.retain(|leaf, (_, card)| {
            if cards.binary_search(card).is_ok() {
                gone.push(*leaf);
                false
            } else {
                true
            }
        });
        (cards, gone)
    }

    pub fn clear(&mut self) {
        self.leaves.clear();
    }
}

pub(super) enum Effect {
    Send(Value),
    Remove(u32),
    Error { id: u32, uncertain: bool },
}

#[derive(Default)]
pub(super) struct Model {
    account: Option<i64>,
    last_account: Option<i64>,
    seeds: VecDeque<Seed>,
    chats: HashMap<i64, Chat>,
    order: VecDeque<i64>,
    forums: VecDeque<Forum>,
    scopes: [Option<bool>; 3],
    shown: HashMap<u32, Notice>,
    flights: HashMap<u32, Flight>,
    early_sends: VecDeque<EarlySend>,
}
impl Model {
    pub fn account(&mut self, current: Option<i64>) {
        if self.account == current {
            return;
        }
        if let Some(new) = current {
            if self.last_account.is_some_and(|old| old != new) {
                self.chats.clear();
                self.order.clear();
                self.forums.clear();
                self.scopes = [None; 3];
            }
            self.last_account = Some(new);
        }
        self.account = current;
        self.clear();
    }
    pub fn logout(&mut self) {
        *self = Self::default();
    }
    pub fn clear(&mut self) {
        self.seeds.clear();
        self.shown.clear();
        self.flights.clear();
        self.early_sends.clear();
    }
    pub fn remove(&mut self, n: u32) {
        self.shown.remove(&n);
        self.flights.remove(&n);
        for early in &mut self.early_sends {
            early.candidates.retain(|candidate| *candidate != n);
        }
        self.early_sends
            .retain(|early| early.outcome.is_none() || !early.candidates.is_empty());
    }
    fn chat_mut(&mut self, id: i64) -> &mut Chat {
        if !self.chats.contains_key(&id) {
            if self.order.len() == KEEP_CHATS {
                if let Some(old) = self.order.pop_front() {
                    self.chats.remove(&old);
                }
            }
            self.order.push_back(id);
        }
        self.chats.entry(id).or_default()
    }
    fn put_forum(&mut self, v: &Value) {
        let info = &v["info"];
        let (Some(chat), Some(forum)) = (
            id(&info["chat_id"]),
            positive(&info["forum_topic_id"]).and_then(|i| i32::try_from(i).ok()),
        ) else {
            return;
        };
        let key = (chat, forum);
        self.forums.retain(|f| f.key != key);
        if self.forums.len() == KEEP_CHATS {
            self.forums.pop_front();
        }
        self.forums.push_back(Forum {
            key,
            preview: PreviewRule::from_settings(&v["notification_settings"]),
            closed: info["is_closed"] == true,
        });
    }
    /// Read the existing TDLib stream only, including chat info received
    /// before the notification owner becomes active. No metadata fetch here.
    pub fn observe(&mut self, v: &Value, request_preview: bool) -> Vec<u32> {
        match v["@type"].as_str() {
            Some("chat" | "updateNewChat") => {
                let c = if v["@type"] == "updateNewChat" {
                    &v["chat"]
                } else {
                    v
                };
                if let Some(chat) = id(&c["id"]) {
                    let info = self.chat_mut(chat);
                    info.kind = ChatKind::from_chat(&c["type"]);
                    info.rule = PreviewRule::from_settings(&c["notification_settings"]);
                    info.can_reply = c["permissions"]["can_send_basic_messages"] == true
                        && positive(&c["paid_message_star_count"]).is_none();
                }
            }
            Some("updateChatNotificationSettings") => {
                if let Some(chat) = id(&v["chat_id"]) {
                    self.chat_mut(chat).rule =
                        PreviewRule::from_settings(&v["notification_settings"]);
                }
            }
            Some("scopeNotificationSettings" | "updateScopeNotificationSettings") => {
                let scope = match v["scope"]["@type"].as_str() {
                    Some("notificationSettingsScopePrivateChats") => Some(0),
                    Some("notificationSettingsScopeGroupChats") => Some(1),
                    Some("notificationSettingsScopeChannelChats") => Some(2),
                    _ => v["@extra"]["alerts"]
                        .as_u64()
                        .and_then(|i| usize::try_from(i).ok())
                        .filter(|i| *i < 3),
                };
                if let Some(scope) = scope {
                    let s = if v["@type"] == "updateScopeNotificationSettings" {
                        &v["notification_settings"]
                    } else {
                        v
                    };
                    self.scopes[scope] = s["show_preview"].as_bool();
                }
            }
            Some("forumTopic") => self.put_forum(v),
            Some("forumTopics") => {
                for f in v["topics"].as_array().into_iter().flatten() {
                    self.put_forum(f);
                }
            }
            Some("updateNewMessage") if self.account.is_some() => {
                if let Some(seed) = Seed::from_message(&v["message"], request_preview) {
                    if self.seeds.len() == KEEP_SEEDS {
                        self.seeds.pop_front();
                    }
                    self.seeds.push_back(seed);
                }
                return Vec::new();
            }
            _ => return Vec::new(),
        }
        self.shown
            .iter()
            .filter(|(_, row)| {
                row.previewed && !self.allowed_preview(row.key.0, row.settings_chat, row.topic)
            })
            .map(|(n, _)| *n)
            .collect()
    }
    fn allowed_chat_preview(&self, id: i64) -> bool {
        self.chats
            .get(&id)
            .and_then(|c| c.kind.map(|kind| (kind, c.rule)))
            .is_some_and(|(kind, rule)| {
                kind != ChatKind::Secret && rule.enabled(self.scopes[kind.scope()] == Some(true))
            })
    }
    fn allowed_preview(&self, chat: i64, settings_chat: i64, topic: Topic) -> bool {
        let base = self.allowed_chat_preview(chat)
            && (settings_chat == chat || self.allowed_chat_preview(settings_chat));
        if !base {
            return false;
        }
        match topic {
            Topic::Unknown => false,
            Topic::Forum(id) => self
                .forums
                .iter()
                .find(|f| f.key == (chat, id))
                .is_some_and(|f| f.preview.enabled(base)),
            _ => true,
        }
    }
    fn allowed_reply(&self, chat: i64, topic: Topic) -> bool {
        self.chats.get(&chat).is_some_and(|c| {
            c.can_reply && matches!(c.kind,Some(ChatKind::Private | ChatKind::Group | ChatKind::Broadcast)) &&
                (!matches!(c.kind,Some(ChatKind::Broadcast)) || matches!(topic,Topic::Direct(_))) &&
                !matches!(topic,Topic::Unknown) &&
                !matches!(topic,Topic::Forum(id) if self.forums.iter().any(|f| f.key==(chat,id) && f.closed))
        })
    }
    pub fn publish<'n>(
        &mut self,
        native: u32,
        route: (i64, i64, i64),
        request_preview: bool,
        now: Instant,
        title: &str,
        name: impl FnOnce(i64) -> Option<&'n str>,
    ) -> Badge {
        let mut badge = Badge::default();
        let Some(account) = self.account else {
            return badge;
        };
        let (chat, msg, settings_chat) = route;
        let key = Key(chat, msg);
        let Some(seed) = self
            .seeds
            .iter()
            .rposition(|s| s.key == key)
            .and_then(|i| self.seeds.remove(i))
        else {
            // An unrecognized/stale target gets neither private text nor actions.
            return badge;
        };
        if self.shown.len() >= KEEP_NOTICES {
            // The common policy retracts its oldest first. Fail closed if its
            // capacity and ours ever disagree rather than retaining extra actions.
            return badge;
        }
        let topic = seed.topic;
        badge.can_read = topic.read_source().is_some()
            && self
                .chats
                .get(&chat)
                .and_then(|c| c.kind)
                .is_some_and(|k| k != ChatKind::Secret);
        badge.can_reply = !seed.private && !seed.channel_post && self.allowed_reply(chat, topic);
        if request_preview && !seed.private && self.allowed_preview(chat, settings_chat, topic) {
            let from = name(seed.sender).map(heading).unwrap_or_default();
            if self
                .chats
                .get(&chat)
                .is_some_and(|m| m.kind == Some(ChatKind::Private))
            {
                badge.title = if from.is_empty() {
                    heading(title)
                } else {
                    from
                };
            } else {
                badge.title = heading(title);
                if from != badge.title {
                    badge.author = from;
                }
            }
            badge.show_preview = true;
            badge.body = seed.content;
            badge.attachment = seed.attachment;
        }
        self.shown.insert(
            native,
            Notice {
                account,
                key,
                settings_chat,
                topic,
                expires: now + MAX_NOTICE_AGE,
                previewed: badge.show_preview,
                reply: badge.can_reply,
                read: badge.can_read,
                claimed: false,
            },
        );
        badge
    }

    /// The external input contains only the opaque notice ID and submitted text.
    /// Preflight the exact original again: the message may have been deleted or
    /// moved to a forum topic since the system presented the notification.
    pub fn begin(&mut self, n: u32, action: UserAction, now: Instant) -> Option<Value> {
        let notice = self.shown.get_mut(&n)?;
        if Some(notice.account) != self.account || now >= notice.expires || notice.claimed {
            return None;
        }
        match &action {
            UserAction::Read if !notice.read => return None,
            UserAction::Reply(text)
                if !notice.reply
                    || text.trim().is_empty()
                    || text.encode_utf16().count() > MAX_REPLY_UTF16 =>
            {
                return None
            }
            _ => {}
        }
        notice.claimed = true;
        let key = notice.key;
        let topic = notice.topic;
        self.flights.insert(
            n,
            Flight {
                key,
                topic,
                deadline: now + ACTION_WAIT,
                phase: Phase::Resolve(action),
            },
        );
        Some(
            json!({"@type":"getMessage","chat_id":key.0,"message_id":key.1,
            "@extra":{"notice_action":n,"step":"resolve"}}),
        )
    }
    fn error(&mut self, n: u32, uncertain: bool) -> Vec<Effect> {
        self.remove(n);
        vec![Effect::Error { id: n, uncertain }]
    }
    fn resolved(&mut self, n: u32, v: &Value) -> Vec<Effect> {
        let Some(f) = self.flights.remove(&n) else {
            return vec![];
        };
        let Phase::Resolve(action) = f.phase else {
            self.flights.insert(n, f);
            return vec![];
        };
        let key = f.key;
        let topic = f.topic;
        if v["@type"] != "message"
            || Key::incoming(v) != Some(key)
            || Topic::from_message(v) != topic
        {
            return self.error(n, false);
        }
        let extra = json!({"notice_action":n,"step":"apply"});
        let (phase, q) = match action {
            UserAction::Read => {
                let Some(source) = topic.read_source() else {
                    return self.error(n, false);
                };
                (
                    Phase::Read,
                    json!({"@type":"viewMessages","chat_id":key.0,"message_ids":[key.1],
                    "source":{"@type":source},"force_read":true,"@extra":extra}),
                )
            }
            UserAction::Reply(text) => {
                if !self.allowed_reply(key.0, topic) || v["is_channel_post"] == true {
                    return self.error(n, false);
                }
                (
                    Phase::Reply { temp: None },
                    json!({"@type":"sendMessage","chat_id":key.0,"topic_id":topic.send(),
                    "reply_to":{"@type":"inputMessageReplyToMessage","message_id":key.1},
                    "options":{"@type":"messageSendOptions","from_background":true,"sending_id":n},
                    "input_message_content":{"@type":"inputMessageText","text":{"@type":"formattedText","text":text,"entities":[]},"clear_draft":false},
                    "@extra":extra}),
                )
            }
        };
        self.flights.insert(n, Flight { phase, ..f });
        vec![Effect::Send(q)]
    }
    fn success(&mut self, n: u32) -> Vec<Effect> {
        let Some(f) = self.flights.remove(&n) else {
            return vec![];
        };
        let include_earlier = matches!(f.phase, Phase::Read);
        let mut done = vec![n];
        if include_earlier {
            done.extend(
                self.shown
                    .iter()
                    .filter(|(id, row)| {
                        **id != n
                            && row.key.0 == f.key.0
                            && row.topic == f.topic
                            && row.key.1 <= f.key.1
                    })
                    .map(|(id, _)| *id),
            );
        }
        done.into_iter()
            .map(|id| {
                self.remove(id);
                Effect::Remove(id)
            })
            .collect()
    }
    fn prune_early_sends(&mut self, now: Instant) {
        self.early_sends
            .retain(|early| Some(early.account) == self.account && now < early.expires);
    }

    fn keep_early_send(
        &mut self,
        account: i64,
        key: Key,
        candidates: Vec<u32>,
        outcome: Option<bool>,
        now: Instant,
    ) {
        if self.early_sends.len() == KEEP_NOTICES {
            self.early_sends.pop_front();
        }
        self.early_sends.push_back(EarlySend {
            account,
            key,
            candidates,
            outcome,
            expires: now + EARLY_SEND_TTL,
        });
    }

    fn active_reply(&self, n: u32, flight: &Flight, account: i64, now: Instant) -> bool {
        now < flight.deadline
            && matches!(flight.phase, Phase::Reply { .. })
            && self.shown.get(&n).is_some_and(|notice| {
                notice.account == account && notice.key == flight.key && notice.claimed
            })
    }

    fn finish_reply(&mut self, n: u32, succeeded: bool) -> Vec<Effect> {
        if succeeded {
            self.success(n)
        } else {
            self.error(n, false)
        }
    }

    fn bind_reply_temp(&mut self, n: u32, outgoing: i64, now: Instant) -> Vec<Effect> {
        let Some(account) = self.account else { return vec![] };
        let Some(flight) = self.flights.get(&n) else { return vec![] };
        if !self.active_reply(n, flight, account, now) {
            return vec![];
        }
        let chat = flight.key.0;
        let Some(f) = self.flights.get_mut(&n) else { return vec![] };
        let Phase::Reply { temp } = &mut f.phase else { return vec![] };
        if temp.is_some_and(|known| known != outgoing) {
            // Conflicting identification must not retarget a claimed reply.
            return vec![];
        }
        *temp = Some(outgoing);
        let outcome = self.early_sends.iter_mut()
            .find(|early| early.account == account && early.key == Key(chat, outgoing)
                && early.candidates.contains(&n))
            .and_then(|early| early.outcome.take());
        outcome.map_or_else(Vec::new, |succeeded| self.finish_reply(n, succeeded))
    }

    fn terminal_reply(&mut self, key: Key, succeeded: bool, now: Instant) -> Vec<Effect> {
        let Some(account) = self.account else { return vec![] };
        if let Some(early) = self.early_sends.iter_mut()
            .find(|early| early.account == account && early.key == key)
        {
            // An identical duplicate changes neither candidates nor lifetime.
            // Contradictory early outcomes have no safe interpretation.
            if early.outcome != Some(succeeded) {
                early.outcome = None;
            }
            return vec![];
        }
        let mut candidates = Vec::new();
        let mut bound = None;
        for (&n, flight) in &self.flights {
            if flight.key.0 != key.0 || !self.active_reply(n, flight, account, now) {
                continue;
            }
            match flight.phase {
                Phase::Reply { temp: Some(i) } if i == key.1 => {
                    if bound.replace(n).is_some() {
                        return vec![];
                    }
                }
                Phase::Reply { temp: None } => candidates.push(n),
                _ => {}
            }
        }
        if let Some(n) = bound {
            // Short-lived tombstone so a duplicate cannot join another flight.
            self.keep_early_send(account, key, Vec::new(), None, now);
            return self.finish_reply(n, succeeded);
        }
        if !candidates.is_empty() {
            self.keep_early_send(account, key, candidates, Some(succeeded), now);
        }
        vec![]
    }

    pub fn result(&mut self, v: &Value) -> Vec<Effect> {
        self.result_at(v, Instant::now())
    }

    fn result_at(&mut self, v: &Value, now: Instant) -> Vec<Effect> {
        self.prune_early_sends(now);
        if let Some(n) = v["@extra"]["notice_action"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
        {
            if v["@extra"]["step"] == "resolve" {
                return self.resolved(n, v);
            }
            let Some(f) = self.flights.get_mut(&n) else {
                return vec![];
            };
            if v["@extra"]["step"] != "apply" || matches!(f.phase, Phase::Resolve(_)) {
                return vec![];
            }
            if v["@type"] == "error" {
                return self.error(n, false);
            }
            match &mut f.phase {
                Phase::Read if v["@type"] == "ok" => return self.success(n),
                Phase::Reply { .. }
                    if v["@type"] == "message" && v["is_outgoing"] == true
                        && id(&v["chat_id"]) == Some(f.key.0) =>
                {
                    if v["sending_state"].is_null() {
                        return self.success(n);
                    }
                    if v["sending_state"]["@type"] == "messageSendingStateFailed" {
                        return self.error(n, false);
                    }
                    if v["sending_state"]["@type"] == "messageSendingStatePending" {
                        if let Some(outgoing) = id(&v["id"]).filter(|id| *id != 0) {
                            return self.bind_reply_temp(n, outgoing, now);
                        }
                    }
                }
                _ => {}
            }
        } else if v["@type"] == "updateNewMessage" {
            let m = &v["message"];
            if m["sending_state"]["@type"] != "messageSendingStatePending" {
                return vec![];
            }
            let route = m["sending_state"]["sending_id"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok());
            if let (Some(n), Some(outgoing)) = (route, id(&m["id"]).filter(|id| *id != 0)) {
                if m["is_outgoing"] == true
                    && self.flights.get(&n).is_some_and(|f| id(&m["chat_id"]) == Some(f.key.0))
                {
                    return self.bind_reply_temp(n, outgoing, now);
                }
            }
        } else if v["@type"] == "updateMessageSendSucceeded"
            || v["@type"] == "updateMessageSendFailed"
        {
            let m = &v["message"];
            if let (Some(old), Some(chat)) = (
                id(&v["old_message_id"]).filter(|id| *id != 0),
                id(&m["chat_id"]),
            ) {
                if m["is_outgoing"] == true {
                    return self.terminal_reply(Key(chat, old), v["@type"] == "updateMessageSendSucceeded", now);
                }
            }
        }
        vec![]
    }
    pub fn expire(&mut self, now: Instant) -> Vec<Effect> {
        self.prune_early_sends(now);
        let ids = self
            .flights
            .iter()
            .filter(|(_, p)| now >= p.deadline)
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        let mut effects = Vec::new();
        for n in ids {
            let uncertain = self
                .flights
                .get(&n)
                .is_some_and(|f| !matches!(f.phase, Phase::Resolve(_)));
            effects.extend(self.error(n, uncertain));
        }
        effects
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn chat(id: i64, kind: &str, preview: Value) -> Value {
        json!({"@type":"updateNewChat","chat":{"id":id,
            "type":{"@type":kind,"is_channel":false},
            "permissions":{"can_send_basic_messages":true},"notification_settings":preview}})
    }
    fn rules(on: bool) -> Value {
        json!({"use_default_show_preview":false,"show_preview":on})
    }
    fn message(chat: i64, msg: i64, sender: i64, topic: Value, content: Value) -> Value {
        json!({"@type":"message","id":msg,"chat_id":chat,"sender_id":{"user_id":sender},
            "date":1001,"is_outgoing":false,"can_be_saved":true,"topic_id":topic,"content":content})
    }
    fn text(s: &str) -> Value {
        json!({"@type":"messageText","text":{"text":s}})
    }
    fn route(forum: i64) -> Value {
        json!({"@type":"messageTopicForum","forum_topic_id":forum})
    }
    fn scoped_topic(m: &mut Model, chat: i64, n: i32, on: bool) {
        m.observe(&json!({"@type":"forumTopic","info":{"chat_id":chat,"forum_topic_id":n,"is_closed":false},"notification_settings":rules(on)}),true);
    }
    fn put(
        m: &mut Model,
        n: u32,
        msg: &Value,
        now: Instant,
        device: bool,
        settings_chat: i64,
        title: &str,
    ) -> Badge {
        m.observe(&json!({"@type":"updateNewMessage","message":msg}), device);
        m.publish(
            n,
            (
                id(&msg["chat_id"]).unwrap(),
                id(&msg["id"]).unwrap(),
                settings_chat,
            ),
            device,
            now,
            title,
            |i| {
                if i == 777000 {
                    Some("Telegram")
                } else {
                    Some("Alice")
                }
            },
        )
    }
    fn one_send(mut effects: Vec<Effect>) -> Value {
        assert_eq!(effects.len(), 1);
        match effects.remove(0) {
            Effect::Send(q) => q,
            _ => panic!("expected one TDLib query"),
        }
    }
    fn respond(m: &mut Model, q: &Value, mut v: Value) -> Vec<Effect> {
        v["@extra"] = q["@extra"].clone();
        m.result(&v)
    }
    #[test]
    fn conversation_cards_stable_when_first_leaf_drops_and_privacy_purges_only_that_chat() {
        let mut cards = ConversationCards::default();
        assert_eq!(cards.publish(1, 7), Some(1));
        assert_eq!(cards.publish(2, 8), Some(2));
        assert_eq!(cards.publish(3, 7), Some(1));
        assert_eq!(cards.publish(4, 7), Some(1));
        assert!(cards.publish(4, 8).is_none());
        cards.remove(1);
        assert_eq!(cards.publish(5, 7), Some(1));
        let (groups, mut leaves) = cards.purge(&[4, 3, 4]);
        leaves.sort_unstable();
        assert_eq!(groups, vec![1]);
        assert_eq!(leaves, vec![3,4,5]);
        assert_eq!(cards.publish(6, 8), Some(2));
        assert_eq!(cards.publish(7, 7), Some(7));
        cards.clear();
        assert_eq!(cards.publish(8, 8), Some(8));
    }

    #[test]
    fn conversation_display_only_leaf_cannot_submit_and_projection_is_bounded() {
        let mut cards = ConversationCards::default();
        let mut model = Model::default();
        model.account(Some(9));
        let now = Instant::now();
        for n in 1..=KEEP_NOTICES as u32 {
            assert_eq!(cards.publish(n, -7), Some(1));
        }
        assert!(cards.publish(KEEP_NOTICES as u32+1, 8).is_none());
        assert!(model.begin(1, UserAction::Read, now).is_none());
        cards.remove(1);
        assert!(cards.publish(KEEP_NOTICES as u32+1, 8).is_some());
        assert!(cards.publish(0, 7).is_none());
    }

    #[test]
    fn previews_require_both_permissions_are_bounded_and_fail_closed() {
        let now = Instant::now();
        let mut m = Model::default();
        m.account(Some(9));
        let p = message(7, 11, 101, Value::Null, text(&("hello ".repeat(120))));
        m.observe(
            &chat(
                7,
                "chatTypePrivate",
                json!({"use_default_show_preview":true}),
            ),
            true,
        );
        let b = put(&mut m, 1, &p, now, true, 7, "Alice");
        assert!(!b.show_preview && b.body.is_empty());
        m.observe(
            &json!({"@type":"scopeNotificationSettings","@extra":{"alerts":0},"show_preview":true}),
            true,
        );
        let b = put(&mut m, 2, &p, now, false, 7, "Alice");
        assert!(!b.show_preview && b.title.is_empty() && b.can_read && b.can_reply);
        let b = put(&mut m, 3, &p, now, true, 7, "Alice");
        assert!(b.show_preview && b.title == "Alice" && b.author.is_empty());
        assert_eq!(b.body.lines().count(), 3);
        assert!(b.body.lines().all(|l| l.chars().count() <= 72));
        let revoke=m.observe(&json!({"@type":"updateChatNotificationSettings","chat_id":7,"notification_settings":rules(false)}),true);
        assert!(revoke.contains(&3));
        assert!(!revoke.contains(&2));
        let b = put(&mut m, 4, &p, now, true, 7, "Alice");
        assert!(!b.show_preview && b.author.is_empty() && b.body.is_empty());
        let c = message(7, 12, 777000, Value::Null, text("your security code"));
        m.observe(&chat(7, "chatTypePrivate", rules(true)), true);
        let b = put(&mut m, 5, &c, now, true, 7, "Telegram");
        assert!(!b.show_preview && b.body.is_empty() && !b.can_reply);
    }
    #[test]
    fn group_has_real_author_and_attachment_and_topic_requires_verified_preview() {
        let now = Instant::now();
        let mut m = Model::default();
        m.account(Some(9));
        m.observe(&chat(-2, "chatTypeBasicGroup", rules(true)), true);
        let p = message(
            -2,
            11,
            101,
            Value::Null,
            json!({"@type":"messagePhoto","caption":{"text":""}}),
        );
        let b = put(&mut m, 1, &p, now, true, -2, "Design");
        assert!(
            b.show_preview
                && b.title == "Design"
                && b.author == "Alice"
                && b.body.is_empty()
                && b.attachment == 2
        );
        let p = message(-2, 12, 101, route(9), text("a forum message"));
        assert!(!put(&mut m, 2, &p, now, true, -2, "Design").show_preview);
        scoped_topic(&mut m, -2, 9, true);
        assert!(put(&mut m, 3, &p, now, true, -2, "Design").show_preview);
        scoped_topic(&mut m, -2, 9, false);
        assert!(!put(&mut m, 4, &p, now, true, -2, "Design").show_preview);
    }
    #[test]
    fn reply_routes_after_preflight_acks_once_and_never_switches_target_or_topic() {
        let now = Instant::now();
        let mut m = Model::default();
        m.account(Some(3));
        m.observe(&chat(-2, "chatTypeSupergroup", rules(true)), true);
        let p = message(-2, 21, 109, route(9), text("old note"));
        assert!(put(&mut m, 1, &p, now, true, -2, "Design").can_reply);
        assert!(m.begin(1, UserAction::Reply("  ".into()), now).is_none());
        assert!(m
            .begin(1, UserAction::Reply("😀".repeat(2200)), now)
            .is_none());
        let probe = m
            .begin(1, UserAction::Reply("test response".into()), now)
            .unwrap();
        assert_eq!(probe["@type"], "getMessage");
        assert_eq!(probe["chat_id"], -2);
        assert_eq!(probe["message_id"], 21);
        assert!(m.begin(1, UserAction::Read, now).is_none());
        let sent = one_send(respond(&mut m, &probe, p.clone()));
        assert_eq!(sent["@type"], "sendMessage");
        assert_eq!(sent["chat_id"], -2);
        assert_eq!(sent["topic_id"], route(9));
        assert_eq!(sent["reply_to"]["message_id"], 21);
        assert_eq!(sent["options"]["paid_message_star_count"], Value::Null);
        assert_eq!(
            sent["input_message_content"]["text"]["text"],
            "test response"
        );
        assert!(respond(&mut m,&sent,json!({"@type":"message","chat_id":-2,"id":80,"is_outgoing":true,"sending_state":{"@type":"messageSendingStatePending","sending_id":1}})).is_empty());
        assert!(m.result(&json!({"@type":"updateMessageSendSucceeded","old_message_id":80,"message":{"chat_id":7,"is_outgoing":true}})).is_empty());
        assert!(matches!(m.result(&json!({"@type":"updateMessageSendSucceeded","old_message_id":80,"message":{"chat_id":-2,"is_outgoing":true}})).as_slice(),[Effect::Remove(1)]));
        assert!(m.begin(1, UserAction::Read, now).is_none());
        put(&mut m, 2, &p, now, true, -2, "Design");
        let probe = m.begin(2, UserAction::Reply("ok".into()), now).unwrap();
        let mut changed = p.clone();
        changed["topic_id"] = route(10);
        assert!(matches!(
            respond(&mut m, &probe, changed).as_slice(),
            [Effect::Error {
                id: 2,
                uncertain: false
            }]
        ));
    }
    fn start_reply(m: &mut Model, n: u32, chat: i64, target: i64, now: Instant) -> Value {
        let incoming = message(chat, target, 101, Value::Null, text("incoming"));
        assert!(put(m, n, &incoming, now, true, chat, "Test").can_reply);
        let q = m.begin(n, UserAction::Reply("fixture reply".into()), now).unwrap();
        assert_eq!(q["@type"], "getMessage");
        let mut reply = incoming;
        reply["@extra"] = q["@extra"].clone();
        let send = one_send(m.result_at(&reply, now));
        assert_eq!(send["@type"], "sendMessage");
        assert_eq!(send["chat_id"], chat);
        assert_eq!(send["reply_to"]["message_id"], target);
        assert!(m.begin(n, UserAction::Reply("duplicate".into()), now).is_none());
        send
    }
    fn pending(q: &Value, temp: i64, tagged: bool) -> Value {
        let m = json!({"@type":"message","chat_id":q["chat_id"],"id":temp,"is_outgoing":true,
            "sending_state":{"@type":"messageSendingStatePending","sending_id":q["options"]["sending_id"]}});
        if tagged {
            let mut m = m;
            m["@extra"] = q["@extra"].clone();
            m
        } else {
            json!({"@type":"updateNewMessage","message":m})
        }
    }
    fn terminal(chat: i64, temp: i64, succeeded: bool) -> Value {
        json!({"@type":if succeeded {"updateMessageSendSucceeded"}else{"updateMessageSendFailed"},
            "old_message_id":temp,"message":{"@type":"message","chat_id":chat,"is_outgoing":true}})
    }
    fn assert_reply_outcome(e: Vec<Effect>, notice: u32, succeeded: bool) {
        if succeeded {
            assert!(matches!(e.as_slice(), [Effect::Remove(id)] if *id == notice));
        } else {
            assert!(matches!(e.as_slice(), [Effect::Error { id, uncertain: false }] if *id == notice));
        }
    }
    fn private_model(now_account: i64) -> Model {
        let mut m = Model::default();
        m.account(Some(now_account));
        m.observe(&chat(7, "chatTypePrivate", rules(true)), true);
        m.observe(&chat(8, "chatTypePrivate", rules(true)), true);
        m
    }
    #[test]
    fn reply_terminal_both_orders_and_attested_bind_sources_finish_once() {
        let now = Instant::now();
        for succeeded in [true, false] {
            for terminal_first in [true, false] {
                for tagged in [true, false] {
                    let mut m = private_model(3);
                    let q = start_reply(&mut m, 1, 7, 11, now);
                    let later = message(7, 12, 101, Value::Null, text("newer incoming"));
                    put(&mut m, 2, &later, now, true, 7, "Test");
                    let other = message(8, 11, 104, Value::Null, text("different chat"));
                    put(&mut m, 3, &other, now, true, 8, "Test");
                    let bind = pending(&q, -80, tagged);
                    let end = terminal(7, -80, succeeded);
                    let (first, second) = if terminal_first { (&end, &bind) } else { (&bind, &end) };
                    assert!(m.result_at(first, now).is_empty());
                    assert!(m.result_at(first, now).is_empty());
                    assert_reply_outcome(m.result_at(second, now), 1, succeeded);
                    assert!(m.result_at(first, now).is_empty());
                    assert!(m.result_at(second, now).is_empty());
                    assert!(m.shown.contains_key(&2) && m.shown.contains_key(&3));
                }
            }
        }
    }
    #[test]
    fn reply_early_terminal_never_selects_another_flight_or_chat() {
        let now = Instant::now();
        let mut m = private_model(3);
        // No reply is waiting: this event can never settle a later action.
        assert!(m.result_at(&terminal(7, -99, true), now).is_empty());
        let a = start_reply(&mut m, 1, 7, 11, now);
        let b = start_reply(&mut m, 2, 7, 12, now);
        let c = start_reply(&mut m, 3, 8, 11, now);
        let mut incoming = terminal(8, -99, true);
        incoming["message"]["is_outgoing"] = json!(false);
        assert!(m.result_at(&incoming, now).is_empty());
        assert!(m.result_at(&terminal(7, -80, true), now).is_empty());
        assert!(m.result_at(&terminal(7, -81, false), now).is_empty());
        assert!(m.result_at(&pending(&c, -99, true), now).is_empty());
        assert!(m.result_at(&pending(&a, -99, false), now).is_empty());
        // A conflicting pending ID never retargets a previously identified reply.
        assert!(m.result_at(&pending(&a, -80, true), now).is_empty());
        assert_reply_outcome(m.result_at(&pending(&b, -81, false), now), 2, false);
        assert!(m.flights.contains_key(&1) && m.flights.contains_key(&3));
        assert_reply_outcome(m.result_at(&terminal(8, -99, false), now), 3, false);
        assert!(m.flights.contains_key(&1));
    }
    #[test]
    fn reply_early_terminal_expiration_and_revocation_fail_closed() {
        let now = Instant::now();
        let mut m = private_model(3);
        let q = start_reply(&mut m, 1, 7, 11, now);
        assert!(m.result_at(&terminal(7, -80, true), now).is_empty());
        let at_expiry = now + EARLY_SEND_TTL;
        assert!(m.expire(at_expiry).is_empty());
        assert!(m.result_at(&pending(&q, -80, true), at_expiry).is_empty());
        assert!(m.flights.contains_key(&1));
        assert_reply_outcome(m.result_at(&terminal(7, -80, true), at_expiry), 1, true);
        let q = start_reply(&mut m, 2, 7, 12, at_expiry);
        assert!(m.result_at(&terminal(7, -81, true), at_expiry).is_empty());
        m.remove(2);
        let next = start_reply(&mut m, 3, 7, 13, at_expiry);
        assert!(m.result_at(&pending(&q, -81, true), at_expiry).is_empty());
        assert!(m.result_at(&pending(&next, -81, true), at_expiry).is_empty());
        assert!(m.flights.contains_key(&3));
        let next = start_reply(&mut m, 4, 8, 14, at_expiry);
        assert!(m.result_at(&terminal(8, -82, true), at_expiry).is_empty());
        m.account(Some(4));
        m.observe(&chat(8, "chatTypePrivate", rules(true)), true);
        let current = start_reply(&mut m, 5, 8, 15, at_expiry);
        assert!(m.result_at(&pending(&next, -82, true), at_expiry).is_empty());
        assert!(m.result_at(&pending(&current, -82, true), at_expiry).is_empty());
        assert!(m.flights.contains_key(&5));
    }
    #[test]
    fn reply_early_terminal_conflict_and_capacity_do_not_guess() {
        let now = Instant::now();
        let mut m = private_model(3);
        let q = start_reply(&mut m, 1, 7, 11, now);
        assert!(m.result_at(&terminal(7, -1, true), now).is_empty());
        assert!(m.result_at(&terminal(7, -1, false), now).is_empty());
        assert!(m.result_at(&pending(&q, -1, true), now).is_empty());
        assert!(m.result_at(&terminal(7, -1, true), now).is_empty());
        let q = start_reply(&mut m, 2, 8, 12, now);
        for id in 10..50 {
            assert!(m.result_at(&terminal(8, -id, true), now).is_empty());
        }
        assert_eq!(m.early_sends.len(), KEEP_NOTICES);
        assert!(m.result_at(&pending(&q, -10, true), now).is_empty());
        assert!(m.flights.contains_key(&1) && m.flights.contains_key(&2));
    }

    #[test]
    fn read_targets_only_the_exact_message_and_correct_pinned_tdlib_source() {
        let now = Instant::now();
        let mut m = Model::default();
        m.account(Some(3));
        m.observe(&chat(-2, "chatTypeSupergroup", rules(true)), true);
        m.observe(&chat(7, "chatTypePrivate", rules(true)), true);
        let targets = [
            (1, -2, 11, route(8)),
            (2, -2, 21, route(8)),
            (3, -2, 30, route(8)),
            (4, -2, 18, route(9)),
            (5, 7, 10, Value::Null),
        ];
        for (n, c, i, t) in &targets {
            put(
                &mut m,
                *n,
                &message(*c, *i, 101, t.clone(), text("Hi")),
                now,
                true,
                *c,
                "Test",
            );
        }
        let p = message(-2, 21, 101, route(8), text("Hi"));
        let probe = m.begin(2, UserAction::Read, now).unwrap();
        let q = one_send(respond(&mut m, &probe, p));
        assert_eq!(q["source"]["@type"], "messageSourceForumTopicHistory");
        assert_eq!(q["chat_id"], -2);
        assert_eq!(q["message_ids"], json!([21]));
        assert_eq!(q["force_read"], true);
        let mut removed = respond(&mut m, &q, json!({"@type":"ok"}))
            .into_iter()
            .map(|e| {
                if let Effect::Remove(n) = e {
                    n
                } else {
                    panic!("unexpected")
                }
            })
            .collect::<Vec<_>>();
        removed.sort();
        assert_eq!(removed, vec![1, 2]);
        assert!(m.shown.contains_key(&3) && m.shown.contains_key(&4) && m.shown.contains_key(&5));
        for (i, t, s) in [
            (9, Value::Null, "messageSourceNotification"),
            (
                10,
                json!({"@type":"messageTopicThread","message_thread_id":40}),
                "messageSourceMessageThreadHistory",
            ),
            (
                11,
                json!({"@type":"messageTopicDirectMessages","direct_messages_chat_topic_id":"47"}),
                "messageSourceDirectMessagesChatTopicHistory",
            ),
        ] {
            let p = message(-2, i as i64 + 50, 101, t.clone(), text("Hi"));
            put(&mut m, i, &p, now, true, -2, "Test");
            let probe = m.begin(i, UserAction::Read, now).unwrap();
            let q = one_send(respond(&mut m, &probe, p));
            assert_eq!(q["source"]["@type"], s);
            assert_eq!(q["message_ids"], json!([i as i64 + 50]));
        }
        let p = message(
            -2,
            91,
            101,
            json!({"@type":"newUnrecognizedTopic","x":7}),
            text("Hi"),
        );
        let b = put(&mut m, 15, &p, now, true, -2, "Test");
        assert!(!b.can_read && !b.can_reply && m.begin(15, UserAction::Read, now).is_none());
    }
    #[test]
    fn account_change_clear_and_expiry_revoke_and_late_results_do_not_send() {
        let now = Instant::now();
        let mut m = Model::default();
        m.account(Some(3));
        m.observe(&chat(7, "chatTypePrivate", rules(true)), true);
        let p = message(7, 11, 101, Value::Null, text("Hi"));
        put(&mut m, 1, &p, now, true, 7, "Tests");
        let q = m.begin(1, UserAction::Read, now).unwrap();
        m.account(None);
        m.account(Some(4));
        assert!(respond(&mut m, &q, p.clone()).is_empty());
        assert!(m.begin(1, UserAction::Read, now).is_none());
        m.observe(&chat(7, "chatTypePrivate", rules(true)), true);
        put(&mut m, 2, &p, now, true, 7, "Tests");
        assert!(m.begin(2, UserAction::Read, now + MAX_NOTICE_AGE).is_none());
        let q = m.begin(2, UserAction::Read, now).unwrap();
        assert!(matches!(
            m.expire(now + ACTION_WAIT).as_slice(),
            [Effect::Error {
                id: 2,
                uncertain: false
            }]
        ));
        assert!(respond(&mut m, &q, p).is_empty());
    }
}
