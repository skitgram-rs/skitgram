use super::*;

// File identifiers stay with the worker. The UI requests a message in the current chat.
fn attachment(m: &Value) -> Option<(i32, &Value, &'static str)> {
    let c = &m["content"];
    if !allowed(m) {
        return None;
    }
    Some(match c["@type"].as_str().unwrap_or_default() {
        "messagePhoto" => (
            1,
            c["photo"]["sizes"]
                .as_array()
                .into_iter()
                .flatten()
                .max_by_key(|s| s["width"].as_i64())
                .unwrap_or(&Value::Null),
            "photo",
        ),
        "messageVideo" => (2, &c["video"], "video"),
        "messageVideoNote" => (3, &c["video_note"], "video"),
        "messageAnimation" => (4, &c["animation"], "animation"),
        "messageVoiceNote" => (5, &c["voice_note"], "voice"),
        "messageAudio" => (6, &c["audio"], "audio"),
        "messageDocument" if m["can_be_saved"] != false => (7, &c["document"], "document"),
        _ => return None,
    })
}

pub fn source(m: &Value) -> (i32, i64, i32) {
    let Some((kind, part, key)) = attachment(m) else {
        return (0, 0, 0);
    };
    let id = part[key]["id"].as_i64().unwrap_or_default();
    if id <= 0 {
        return (0, 0, 0);
    }
    (
        kind,
        id,
        part["duration"].as_i64().unwrap_or_default() as i32,
    )
}

/// A Telegram animation may be either a muted MP4 or a real GIF.
/// Sniff the downloaded file on the worker, never on a UI callback.
#[derive(Clone, Default)]
pub(super) struct MediaFile {
    pub path: String,
    pub gif: bool,
}
impl MediaFile {
    pub fn local(kind: i32, path: String) -> Self {
        use std::io::Read;
        let gif = kind == 4
            && std::fs::File::open(&path).is_ok_and(|mut f| {
                let mut h = [0; 6];
                f.read_exact(&mut h).is_ok() && matches!(&h, b"GIF87a" | b"GIF89a")
            });
        Self { path, gif }
    }
}

// Only hints from TDLib, never stored in public UI models or diagnostics.
// A valid ticket is still required. Eviction or deletion falls through to TDLib.
#[derive(Default)]
pub(super) struct Originals(std::collections::VecDeque<(i64, String)>);
impl Originals {
    pub fn remember_message(&mut self, v: &Value) {
        if let Some((_, part, k)) = attachment(v) {
            self.remember(&part[k]);
        }
    }
    pub fn remember(&mut self, file: &Value) {
        let Some(id) = file["id"].as_i64().filter(|n| *n > 0) else {
            return;
        };
        if file["local"]["is_downloading_completed"] != true {
            return;
        }
        let Some(path) = file["local"]["path"].as_str().filter(|s| !s.is_empty()) else {
            return;
        };
        self.0.retain(|(n, _)| *n != id);
        self.0.push_front((id, path.into()));
        self.0.truncate(96);
    }
    pub fn path(&mut self, id: i64) -> Option<String> {
        let at = self.0.iter().position(|(n, _)| *n == id)?;
        let item = self.0.remove(at)?;
        if !std::fs::metadata(&item.1).is_ok_and(|m| m.is_file() && m.len() > 0) {
            return None;
        }
        let path = item.1.clone();
        self.0.push_front(item);
        Some(path)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ticket {
    pub chat: i32,
    pub generation: u64,
    pub message: i64,
    pub seq: i32,
    pub version: i32,
    pub kind: i32,
}
impl Ticket {
    pub fn item(self, inbox: &Inbox) -> Option<&MessageView> {
        let chat = inbox.handles.resolve(self.chat)?;
        if inbox.selected != Some(chat) || self.generation != inbox.generation {
            return None;
        }
        let i = inbox
            .messages
            .binary_search_by_key(&self.message, |m| m.id)
            .ok()?;
        let m = &inbox.messages[i];
        (m.chat_id == chat
            && m.asset.1 > 0
            && self.kind == m.asset.0
            && self.version == m.media_version)
            .then_some(m)
    }
    pub fn file(self, inbox: &Inbox) -> Option<i64> {
        self.item(inbox).map(|m| m.asset.1)
    }
    pub fn fetch(self, inbox: &Inbox) -> Option<Value> {
        Some(
            json!({"@type":"downloadFile","file_id":self.file(inbox)?,"priority":32,"synchronous":true,
            "@extra":{"player":self.seq,"open":self.generation}}),
        )
    }
}

pub fn allowed(m: &Value) -> bool {
    !m["self_destruct_type"].is_object()
        && m["content"]["is_secret"] != true
        && m["content"]["has_spoiler"] != true
}

pub fn capture(
    chat: i64,
    path: &Path,
    video: bool,
    duration: i32,
    once: bool,
    reply: Option<i64>,
) -> Value {
    let file = json!({"@type":"inputFileLocal","path":path});
    let mut content = if video {
        json!({"@type":"inputMessageVideoNote","video_note":file,"duration":duration.max(1),"length":480})
    } else {
        json!({"@type":"inputMessageVoiceNote","voice_note":file,"duration":duration.max(1),"waveform":""})
    };
    if once {
        content["self_destruct_type"] = json!({"@type":"messageSelfDestructTypeImmediately"});
    }
    let mut request = json!({"@type":"sendMessage","chat_id":chat,"input_message_content":content,"@extra":{"send":chat,"capture":true}});
    if let Some(id) = reply {
        request["reply_to"] = json!({"@type":"inputMessageReplyToMessage","message_id":id});
    }
    request
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_not_thumbnail() {
        let mut v = json!({"content":{"@type":"messageVideoNote","video_note":{"duration":8,"video":{"id":74},"thumbnail":{"file":{"id":31}}}}});
        assert_eq!(source(&v), (3, 74, 8));
        v["self_destruct_type"] = json!({"@type":"messageSelfDestructTypeImmediately"});
        assert_eq!(source(&v), (0, 0, 0));
        let p = json!({"content":{"@type":"messagePhoto","photo":{"sizes":[{"width":1200,"photo":{"id":8}},{"width":64,"photo":{"id":9}}]}}});
        assert_eq!(source(&p), (1, 8, 0));
    }
    #[test]
    fn once_stays_once() {
        let q = capture(42, Path::new("local.ogg"), false, 5, true, Some(3));
        assert_eq!(
            q["input_message_content"]["self_destruct_type"]["@type"],
            "messageSelfDestructTypeImmediately"
        );
        assert_eq!(q["reply_to"]["message_id"], 3);
        assert_eq!(
            q["input_message_content"]["voice_note"]["@type"],
            "inputFileLocal"
        );
        assert_eq!(
            capture(42, Path::new("x.mp4"), true, 1, true, None)["input_message_content"]
                ["video_note"]["@type"],
            "inputFileLocal"
        );
        assert!(
            capture(42, Path::new("local.mp4"), true, 9, false, None)["input_message_content"]
                ["self_destruct_type"]
                .is_null()
        );
    }
}

#[cfg(test)]
#[test]
fn original_hints_require_complete_allowed_and_existing_files() {
    let mut hints = Originals::default();
    let mut item = json!({"content":{"@type":"messageVoiceNote","voice_note":{"voice":{
        "id":4,"local":{"is_downloading_completed":true,"path":file!()}
    }}}});
    item["content"]["has_spoiler"] = json!(true);
    hints.remember_message(&item);
    assert!(hints.path(4).is_none());
    item["content"]["has_spoiler"] = json!(false);
    hints.remember_message(&item);
    assert!(hints.path(4).is_some());
    let mut file = item["content"]["voice_note"]["voice"].clone();
    file["local"]["path"] = json!("missing-path-for-test.skit");
    hints.remember(&file);
    assert!(hints.path(4).is_none());
    for id in 1..=140 {
        file["id"] = json!(id);
        hints.remember(&file);
    }
    assert_eq!(hints.0.len(), 96);
}
