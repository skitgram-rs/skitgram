use super::{MessageView, Value};

fn ru() -> bool {
    crate::i18n::effective_language() == crate::i18n::Language::Russian
}

// Keep the target type even when there is no downloadable attachment.
pub(super) fn label(c: &Value) -> &'static str {
    let (r, e) = match c["@type"].as_str().unwrap_or("") {
        "messageSticker" => ("стикер", "a sticker"),
        "messageAudio" => ("аудиофайл", "an audio file"),
        "messageDocument" => ("файл", "a file"),
        "messagePhoto" => ("фотографию", "a photo"),
        "messageVideo" => ("видео", "a video"),
        "messageVideoNote" => ("видеосообщение", "a video message"),
        "messageVoiceNote" => ("голосовое сообщение", "a voice message"),
        "messageAnimation" => ("GIF", "a GIF"),
        "messagePoll" => ("опрос", "a poll"),
        "messageLocation" => ("геопозицию", "a location"),
        _ => ("сообщение", "a message"),
    };
    if ru() {
        r
    } else {
        e
    }
}

fn pinned(what: &str) -> String {
    if ru() {
        format!("закрепил(а) {what}")
    } else {
        format!("pinned {what}")
    }
}

pub(super) fn action(m: &Value) -> Option<String> {
    let c = &m["content"];
    let sender = m["sender_id"]["user_id"].as_i64();
    let joined = c["member_user_ids"]
        .as_array()
        .is_some_and(|ids| ids.len() == 1 && sender.is_some() && ids[0].as_i64() == sender);
    let (r, e) = match c["@type"].as_str()? {
        "messagePinMessage" => return Some(pinned(label(&Value::Null))),
        "messageChatAddMembers" if joined => ("вошёл(а) в группу", "joined the group"),
        "messageChatAddMembers" => ("добавил(а) участников", "added members"),
        "messageChatJoinByLink" => ("вошёл(а) по ссылке", "joined via invite link"),
        "messageChatJoinByRequest" => ("вступил(а) по заявке", "joined by request"),
        "messageChatDeleteMember" if sender.is_some() && c["user_id"].as_i64() == sender => {
            ("покинул(а) группу", "left the group")
        }
        "messageChatDeleteMember" => ("удалил(а) участника", "removed a member"),
        "messageBasicGroupChatCreate" | "messageSupergroupChatCreate" => {
            ("создал(а) чат", "created the chat")
        }
        "messageChatChangeTitle" => ("изменил(а) название чата", "changed the chat title"),
        "messageChatChangePhoto" => ("обновил(а) фотографию чата", "changed the chat photo"),
        "messageChatDeletePhoto" => ("удалил(а) фотографию чата", "removed the chat photo"),
        "messageChatSetTheme" => ("изменил(а) тему чата", "changed the chat theme"),
        "messageChatSetBackground" => ("изменил(а) обои чата", "changed the wallpaper"),
        "messageChatSetMessageAutoDeleteTime" => ("изменил(а) автоудаление", "changed auto-delete"),
        "messageScreenshotTaken" => ("сделал(а) снимок экрана", "took a screenshot"),
        "messageVideoChatStarted" => ("начал(а) видеочат", "started a video chat"),
        "messageVideoChatEnded" => ("завершил(а) видеочат", "ended the video chat"),
        "messageForumTopicCreated" => ("создал(а) тему", "created a topic"),
        _ => return None,
    };
    let mut text = if ru() { r } else { e }.to_owned();
    if let Some(title) = c["title"].as_str().filter(|s| !s.is_empty()) {
        text.push_str(&format!(" «{title}»"));
    }
    Some(text)
}

// A subsequent page may contain the missing target. Never fetch protected
// media or duplicate its caption just to render a pin event.
pub(super) fn resolve_pins(messages: &mut [MessageView]) {
    for i in 0..messages.len() {
        let Some(id) = messages[i].pin_target else {
            continue;
        };
        if let Ok(index) = messages.binary_search_by_key(&id, |m| m.id) {
            messages[i].text = pinned(messages[index].pin_label);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn pin_resolves_when_older_target_arrives() {
        let make = |id: i64, c: Value| {
            super::super::message(
                &json!({
                    "chat_id":77,"id":id,"content":c
                }),
                77,
                &Default::default(),
            )
            .unwrap()
        };
        let mut rows = vec![make(9, json!({"@type":"messagePinMessage","message_id":2}))];
        resolve_pins(&mut rows);
        assert!(rows[0].service);
        assert_eq!(rows[0].text, pinned(label(&Value::Null)));
        let audio = json!({"@type":"messageAudio"});
        rows.insert(0, make(2, audio.clone()));
        resolve_pins(&mut rows);
        assert_eq!(rows[1].text, pinned(label(&audio)));
        assert_ne!(rows[0].pin_label, label(&Value::Null));
        assert!(!rows[0].service);
    }
    #[test]
    fn self_join_is_distinct_from_invitation() {
        let join = |id: i64| {
            action(&json!({"sender_id":{"user_id":42},
            "content":{"@type":"messageChatAddMembers","member_user_ids":[id]}}))
            .unwrap()
        };
        assert_ne!(join(42), join(63));
    }
}
