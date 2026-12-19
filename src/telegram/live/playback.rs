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
        // WebM uses the muted native decoder; feature-gated TGS uses rlottie.
        // Unsupported or oversized originals stay on the static thumbnail.
        "messageSticker" | "messageAnimatedEmoji" => {
            let item = if c["@type"] == "messageSticker" {
                &c["sticker"]
            } else {
                &c["animated_emoji"]["sticker"]
            };
            sticker_download_limit(item, &item["sticker"])?;
            (4, item, "sticker")
        }
        "messageVoiceNote" => (5, &c["voice_note"], "voice"),
        "messageAudio" => (6, &c["audio"], "audio"),
        "messageDocument" if m["can_be_saved"] != false => (7, &c["document"], "document"),
        _ => return None,
    })
}

const TGS_MAX_BYTES: u64 = 64 * 1024;
const WEBM_STICKER_MAX_BYTES: u64 = 256 * 1024;

// TDLib can report 0 for an unknown size. Such an original is eligible,
// but the sticker picker's own transfer and the decoder retain hard limits.
pub(super) fn sticker_download_limit(item: &Value, original: &Value) -> Option<u64> {
    let limit = match item["format"]["@type"].as_str()? {
        "stickerFormatWebm" => WEBM_STICKER_MAX_BYTES,
        "stickerFormatTgs" if cfg!(feature = "animated-tgs") => TGS_MAX_BYTES,
        _ => return None,
    };
    let size = original["size"]
        .as_u64()
        .unwrap_or(0)
        .max(original["expected_size"].as_u64().unwrap_or(0));
    (size <= limit).then_some(limit)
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
    pub bounded_sticker: bool,
    #[cfg(feature = "animated-tgs")]
    pub tgs: bool,
}
impl MediaFile {
    pub fn is_tgs(&self) -> bool {
        #[cfg(feature = "animated-tgs")]
        {
            self.tgs
        }
        #[cfg(not(feature = "animated-tgs"))]
        {
            false
        }
    }
    pub fn local(kind: i32, path: String) -> Self {
        use std::io::Read;
        let mut h = [0; 6];
        let bytes = (kind == 4)
            .then(|| {
                let mut f = std::fs::File::open(&path).ok()?;
                let metadata = f.metadata().ok()?;
                if !metadata.is_file() {
                    return None;
                }
                f.read_exact(&mut h).ok()?;
                Some(metadata.len())
            })
            .flatten();
        let gif = bytes.is_some() && matches!(&h, b"GIF87a" | b"GIF89a");
        let tgs = cfg!(feature = "animated-tgs")
            && bytes.is_some_and(|len| len <= TGS_MAX_BYTES)
            && h.starts_with(&[0x1f, 0x8b]);
        let webm = bytes.is_some_and(|len| len <= WEBM_STICKER_MAX_BYTES)
            && h.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]);
        Self {
            path,
            gif,
            bounded_sticker: tgs || webm,
            #[cfg(feature = "animated-tgs")]
            tgs,
        }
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
pub(super) struct ShelfOrigin {
    pub epoch: i32,
    pub generation: i32,
    pub kind: i32,
    pub chat: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ticket {
    pub shelf: Option<ShelfOrigin>,
    pub chat: i32,
    pub generation: u64,
    pub message: i64,
    pub seq: i32,
    pub version: i32,
    pub kind: i32,
}
impl Ticket {
    pub fn key(self) -> String {
        if let Some(shelf) = self.shelf {
            format!(
                "shelf:{}:{}:{}",
                shelf.epoch, shelf.generation, self.message
            )
        } else {
            self.message.to_string()
        }
    }
    pub fn item(self, inbox: &Inbox) -> Option<&MessageView> {
        if self.shelf.is_some() {
            return None;
        }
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
    // The normal player owns positive serials. Negative serials identify
    // interruptible, silent previews on the same single-flight TDLib path.
    pub fn preview(self) -> bool {
        self.seq < 0 && matches!(self.kind, 3 | 4)
    }
    #[cfg(test)]
    pub fn fetch(self, inbox: &Inbox) -> Option<Value> {
        self.download(self.file(inbox)?)
    }
    pub fn download(self, file_id: i64) -> Option<Value> {
        if self.preview() {
            return Some(json!({"@type":"downloadFile","file_id":file_id,
                "priority":4,"limit":(16 << 20),"synchronous":true,
                "@extra":{"player":self.seq,"open":self.generation}}));
        }
        Some(
            json!({"@type":"downloadFile","file_id":file_id,"priority":32,"synchronous":true,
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
    fn webm_stickers_and_emoji_use_original_without_opening_secret_media() {
        let asset = json!({"format":{"@type":"stickerFormatWebm"},"sticker":{"id":73},"thumbnail":{"file":{"id":2}}});
        for content in [
            json!({"@type":"messageSticker","sticker":asset}),
            json!({"@type":"messageAnimatedEmoji","animated_emoji":{"sticker":asset}}),
        ] {
            let mut message = json!({"content":content});
            assert_eq!(source(&message), (4, 73, 0));
            message["content"]["has_spoiler"] = json!(true);
            assert_eq!(source(&message), (0, 0, 0));
        }
        let tgs = json!({"content":{"@type":"messageSticker","sticker":{"format":{"@type":"stickerFormatTgs"},"sticker":{"id":74}}}});
        assert_eq!(
            source(&tgs),
            if cfg!(feature = "animated-tgs") {
                (4, 74, 0)
            } else {
                (0, 0, 0)
            }
        );
        let mut too_big = tgs;
        too_big["content"]["sticker"]["sticker"]["expected_size"] = json!(64 * 1024 + 1);
        assert_eq!(source(&too_big), (0, 0, 0));
    }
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
    fn speculative_files_stay_bounded_and_do_not_change_user_opens() {
        let mut inbox = Inbox::default();
        let chat = inbox.handles.insert(7);
        inbox.select(Some(7));
        let v = json!({"chat_id":7,"id":2,"content":{
            "@type":"messageVideoNote","video_note":{"video":{"id":74}}}});
        inbox.messages.push(message(&v, 7, &inbox.names).unwrap());
        let background = Ticket {
            shelf: None,
            chat,
            generation: inbox.generation,
            message: 2,
            version: 74,
            kind: 3,
            seq: -1,
        };
        let tapped = Ticket {
            seq: 5,
            ..background
        };
        let q = background.fetch(&inbox).unwrap();
        assert_eq!(q["file_id"], 74);
        assert_eq!(q["limit"], 16 << 20);
        assert_eq!(q["priority"], 4);
        assert!(!tapped.preview());
        let q = tapped.fetch(&inbox).unwrap();
        assert!(q["limit"].is_null());
        assert_eq!(q["priority"], 32);
        inbox.select(None);
        assert!(background.fetch(&inbox).is_none());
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
