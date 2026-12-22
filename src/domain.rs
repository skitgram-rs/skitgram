//! App-owned data types. These intentionally do not expose TDLib-generated types.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Pending,
    Failed,
    Sent,
}

pub type ChatId = i64;
pub type UserId = i64;
pub type MessageId = i64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatSummary {
    pub id: ChatId,
    pub title: String,
    pub last_message: Option<String>,
    pub unread_count: u32,
    pub is_muted: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreviewSource {
    pub id: i64,
    pub side: u32,
    pub local: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub variants: Vec<PreviewSource>,
    pub embedded: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageView {
    pub service: bool,
    pub pin_target: Option<MessageId>,
    pub pin_label: &'static str,
    pub media_album_id: i64,
    // Emoji, total count and whether this account reacted.
    pub reactions: Vec<(String, i32, bool)>,
    // Shared within the worker. Never copied into Slint or the recent cache.
    pub preview: Option<std::sync::Arc<Preview>>,
    pub ephemeral: bool,
    pub media_version: i32,
    pub wave: String,
    pub bytes: u64,
    pub listened: bool,
    pub exportable: bool,
    pub id: MessageId,
    pub chat_id: ChatId,
    pub sender_id: UserId,
    pub sender_name: String,
    pub reply_id: Option<i64>,
    pub reply_chat: i64,
    pub reply_name: String,
    pub reply_text: String,
    pub reply_requested: bool,
    pub asset: (i32, i64, i32),
    pub thumbnail: i64,
    pub media_ratio: i32,
    pub caption: String,
    pub sticker: bool,
    #[cfg(feature = "animated-tgs")]
    pub builtin_emoji: Option<String>,
    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    pub regular_tgs: bool,
    pub sender_photo: i64,
    pub text: String,
    /// Unix time in seconds; UI formatting and locale belong to the presentation layer.
    pub sent_at_unix: i64,
    pub outgoing: bool,
    pub read: bool,
    pub delivery: Delivery,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactSummary {
    pub user_id: UserId,
    pub display_name: String,
    pub username: Option<String>,
    pub phone_number: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileSummary {
    pub user_id: UserId,
    pub display_name: String,
    pub username: Option<String>,
    pub bio: Option<String>,
    pub is_online: bool,
}
