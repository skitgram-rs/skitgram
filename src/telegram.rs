//! Domain vocabulary for the demo and the optional TDLib worker.
//!
//! The read-only worker in `live` has a narrower command set, with no send or
//! destructive chat actions. It maps JSON responses to domain models before
//! crossing the UI boundary. TelegramCommand describes the planned full client.

#[cfg(feature = "private-client")]
pub mod live;
#[cfg(feature = "tdlib")]
pub mod native;

use crate::domain::{ChatId, ChatSummary, MessageView};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthorizationState {
    Starting,
    WaitingForParameters,
    WaitingForPhone,
    WaitingForEmail,
    WaitingForEmailCode,
    WaitingForCode,
    WaitingForPassword,
    WaitingForRegistration,
    WaitingForOtherDeviceConfirmation,
    Ready,
    LoggingOut,
    Closed,
    Other(String),
}

#[derive(Clone, PartialEq, Eq)]
pub enum AuthorizationInput {
    PhoneNumber(String),
    EmailAddress(String),
    Code(String),
    Password(String),
    Registration {
        first_name: String,
        last_name: String,
    },
}

#[derive(Clone, PartialEq, Eq)]
pub enum TelegramCommand {
    SubmitAuthorizationInput(AuthorizationInput),
    LoadChats {
        limit: u32,
    },
    LoadHistory {
        chat_id: ChatId,
        from_message_id: i64,
        limit: u32,
    },
    SendText {
        chat_id: ChatId,
        text: String,
    },
    LogOut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TelegramUpdate {
    AuthorizationChanged(AuthorizationState),
    ChatsReplaced(Vec<ChatSummary>),
    ChatChanged(ChatSummary),
    NewMessage(MessageView),
    MessageSendFailed { chat_id: ChatId, message: String },
    NonFatalError(String),
}
