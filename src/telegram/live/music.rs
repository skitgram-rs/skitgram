use super::*;

#[derive(Clone, Debug)]
pub(super) struct Track {
    pub id: i64,
    pub song: String,
    pub artist: String,
    pub duration: i32,
}

fn track(m: &Value, chat: i64) -> Option<Track> {
    if m["chat_id"] != chat || m["content"]["@type"] != "messageAudio" || !playback::allowed(m) {
        return None;
    }
    let audio = &m["content"]["audio"];
    let song = audio["title"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| audio["file_name"].as_str())
        .unwrap_or("Аудио");
    Some(Track {
        id: m["id"].as_i64()?,
        song: song.into(),
        artist: audio["performer"].as_str().unwrap_or_default().into(),
        duration: audio["duration"]
            .as_i64()
            .unwrap_or_default()
            .clamp(0, i32::MAX as i64) as i32,
    })
}

pub(super) fn search(chat: i64, id: i64, seq: i32) -> Value {
    json!({"@type":"searchChatMessages","chat_id":chat,"query":"","from_message_id":id,
        "offset":-30,"limit":80,"filter":{"@type":"searchMessagesFilterAudio"},
        "@extra":{"music_list":seq,"chat":chat}})
}

pub(super) fn handle(v: &Value, c: &Client, emit: &impl Fn(Update)) -> bool {
    let e = &v["@extra"];
    let chat = e["chat"].as_i64().unwrap_or_default();
    if let Some(seq) = e["music_list"].as_i64() {
        let mut rows: Vec<_> = v["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| track(m, chat))
            .collect();
        rows.sort_by_key(|t| t.id);
        rows.dedup_by_key(|t| t.id);
        emit(Update::Queue(seq as i32, rows));
        return true;
    }
    // Revalidate the source at playback time even after leaving the dialog.
    if let Some(seq) = e["music_play"].as_i64() {
        if let Some(t) = track(v, chat).filter(|t| e["id"] == t.id) {
            let file = playback::source(v).1;
            if file > 0 {
                c.send(json!({"@type":"downloadFile","file_id":file,"priority":32,"synchronous":true,
                    "@extra":{"music_file":seq,"file":file,"id":t.id,"song":t.song,"artist":t.artist,"duration":t.duration}}));
                return true;
            }
        }
        emit(Update::QueueFile(seq as i32, None));
        return true;
    }
    if let Some(seq) = e["music_file"].as_i64() {
        let path = v["local"]["path"].as_str().filter(|p| {
            !p.is_empty()
                && v["@type"] == "file"
                && v["id"] == e["file"]
                && v["local"]["is_downloading_completed"] == true
        });
        emit(Update::QueueFile(
            seq as i32,
            path.map(|p| {
                (
                    Track {
                        id: e["id"].as_i64().unwrap_or_default(),
                        song: e["song"].as_str().unwrap_or_default().into(),
                        artist: e["artist"].as_str().unwrap_or_default().into(),
                        duration: e["duration"].as_i64().unwrap_or_default() as i32,
                    },
                    p.to_owned(),
                )
            }),
        ));
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playlist_filters_wrong_chat_and_expiring_files() {
        let mut m = json!({"id":7,"chat_id":9,"content":{"@type":"messageAudio","audio":{"file_name":"song.mp3"}}});
        assert_eq!(track(&m, 9).unwrap().song, "song.mp3");
        assert!(track(&m, 8).is_none());
        m["self_destruct_type"] = json!({});
        assert!(track(&m, 9).is_none());
    }
}
