use super::{json, Value};

// The bundled TDLib 1.8.61 uses input_message_text. Do not overwrite
// voice, reply, scheduled suggestion or other drafts we cannot round-trip.
pub(super) fn incoming(v: &Value) -> Option<(i64, Option<&str>)> {
    let (id, d) = match v["@type"].as_str()? {
        "updateNewChat" => (v["chat"]["id"].as_i64()?, v["chat"].get("draft_message")?),
        "chat" => (v["id"].as_i64()?, v.get("draft_message")?),
        "updateChatDraftMessage" => (v["chat_id"].as_i64()?, &v["draft_message"]),
        _ => return None,
    };
    if d.is_null() {
        return Some((id, Some("")));
    }
    let input = &d["input_message_text"];
    if !d["reply_to"].is_null()
        || !d["suggested_post_info"].is_null()
        || d["effect_id"].as_str().is_some_and(|id| id != "0")
        || input["@type"] != "inputMessageText"
    {
        return Some((id, None));
    }
    Some((id, input["text"]["text"].as_str()))
}

pub(super) fn request(id: i64, handle: i32, seq: u64, text: &str) -> Value {
    let draft = if text.is_empty() {
        Value::Null
    } else {
        json!({"@type":"draftMessage","input_message_text":{
            "@type":"inputMessageText","text":{"@type":"formattedText","text":text,"entities":[]}
        }})
    };
    json!({"@type":"setChatDraftMessage","chat_id":id,"draft_message":draft,
           "@extra":{"handle":handle,"draft_seq":seq}})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_roundtrip_and_clear() {
        for s in ["Привет\n🦀 ", ""] {
            let req = request(-123, 7, 9, s);
            let update = json!({"@type":"updateChatDraftMessage","chat_id":-123,
                "draft_message":req["draft_message"]});
            assert_eq!(incoming(&update), Some((-123, Some(s))));
            assert_eq!(req["draft_message"].is_null(), s.is_empty());
        }
    }
    #[test]
    fn unrelated_updates_and_nontext_drafts_do_not_clear_text() {
        assert_eq!(incoming(&json!({"@type":"chat","id":9})), None);
        assert_eq!(
            incoming(&json!({"@type":"updateChatDraftMessage","chat_id":9,
            "draft_message":{"voice_note":{"duration":2}}})),
            Some((9, None))
        );
    }
}
