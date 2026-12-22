use super::*;
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Meta {
    pub peer: i64,
    pub online: bool,
    pub typing: String,
    pub latest: String,
    pub(super) dialog_media_preview: Option<DialogMediaPreview>,
    pub outgoing: bool,
    pub photo: i64,
    pub author_id: i64,
    pub author: String,
    pub tile: i64,
    pub kind: i32,
    pub pinned: bool,
    pub date: i64,
    pub outbox: i64,
    pub last_out: i64,
    pub last: i64,
    pub last_sent: Option<i64>,
    pub subtitle: String,
}
#[derive(Default)]
pub(super) struct Media {
    files: HashMap<i64, String>,
    requested: HashSet<i64>,
    network: VecDeque<i64>,
    dialog_only: HashSet<i64>,
    failed: HashMap<i64, (u8, Instant)>,
    recent: VecDeque<i64>,
    queue: VecDeque<i64>,
    decoded: HashSet<i64>,
    tiles: HashMap<i64, i32>,
}
impl Media {
    fn tile(&mut self, c: &Value) -> (i32, i64) {
        if c["is_secret"] == true || c["has_spoiler"] == true {
            return (0, 0);
        }
        let (kind, file) = match c["@type"].as_str() {
            Some("messagePhoto") => (
                1,
                c["photo"]["sizes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|s| s["width"].as_i64().is_some_and(|w| (1..=800).contains(&w)))
                    .min_by_key(|s| (s["width"].as_i64().unwrap_or_default() - 96).abs())
                    .map(|s| &s["photo"])
                    .unwrap_or(&Value::Null),
            ),
            Some("messageVideo") => (2, &c["video"]["thumbnail"]["file"]),
            Some("messageVideoNote") => (3, &c["video_note"]["thumbnail"]["file"]),
            _ => return (0, 0),
        };
        if file["size"]
            .as_u64()
            .unwrap_or(0)
            .max(file["expected_size"].as_u64().unwrap_or(0))
            > 524288
        {
            return (kind, 0);
        }
        let id = self.file(file);
        if id > 0 {
            self.tiles.insert(id, kind);
        }
        (kind, id)
    }
    pub fn status_file(&mut self,file:&Value)->i64 {
        let id=self.file(file);
        if id>0 {self.tiles.insert(id,3);}
        id
    }
    pub fn file(&mut self, file: &Value) -> i64 {
        let Some(id) = file["id"].as_i64().filter(|n| *n > 0) else {
            return 0;
        };
        if file["size"]
            .as_u64()
            .unwrap_or(0)
            .max(file["expected_size"].as_u64().unwrap_or(0))
            > downloads::SMALL
        {
            return 0;
        }
        if self.decoded.contains(&id) {
            return id;
        }
        let local = &file["local"];
        if let Some(path) = local["path"]
            .as_str()
            .filter(|p| !p.is_empty() && local["is_downloading_completed"] == true)
        {
            // Do not retain local paths of unrelated updateFile events.
            if self.requested.contains(&id) || self.files.len() < 512 {
                if self.files.insert(id, path.into()).is_none() && self.requested.contains(&id) {
                    self.queue.push_back(id);
                }
            }
            self.network.retain(|n| *n != id);
        }
        id
    }
    pub fn request(&mut self, _client: &Client, id: i64) {
        self.dialog_only.remove(&id);
        self.enqueue(id);
    }
    fn enqueue(&mut self, id: i64) -> bool {
        if id <= 0 || self.requested.len() >= 512 || self.requested.contains(&id) {
            return false;
        }
        if self.decoded.contains(&id) {
            if let Some(i) = self.recent.iter().position(|v| *v == id) {
                self.recent.remove(i);
                self.recent.push_back(id);
            }
            return false;
        }
        if self
            .failed
            .get(&id)
            .is_some_and(|(n, t)| *n >= 3 && t.elapsed() < Duration::from_secs(60))
        {
            return false;
        }
        self.requested.insert(id);
        if self.files.contains_key(&id) {
            self.queue.push_back(id)
        } else {
            self.network.push_back(id)
        }
        true
    }
    // Only the dialog subscription is released. The shared download pool
    // also sees chat, contact and gallery demand before it cancels anything.
    pub fn dialog_band(&mut self, files: Vec<i64>) {
        let keep = files.iter().copied().collect::<HashSet<_>>();
        let mut obsolete = HashSet::new();
        for queue in [&mut self.network, &mut self.queue] {
            queue.retain(|id| {
                if !self.dialog_only.contains(id) || keep.contains(id) {
                    return true;
                }
                obsolete.insert(*id);
                false
            });
        }
        for id in obsolete {
            self.dialog_only.remove(&id);
            self.requested.remove(&id);
        }
        for id in files {
            if self.enqueue(id) {
                self.dialog_only.insert(id);
            }
        }
    }
    fn retry(&mut self, id: i64) {
        self.files.remove(&id);
        if self.failed.len() >= 512 && !self.failed.contains_key(&id) {
            self.failed
                .retain(|_, (_, t)| t.elapsed() < Duration::from_secs(60));
            if let Some(old) = self
                .failed
                .iter()
                .min_by_key(|(_, (_, t))| *t)
                .map(|(k, _)| *k)
            {
                self.failed.remove(&old);
            }
        }
        let now = Instant::now();
        let state = self.failed.entry(id).or_insert((0, now));
        *state = (state.0.saturating_add(1), now);
        if state.0 < 3 {
            self.network.push_back(id)
        } else {
            self.requested.remove(&id);
            self.dialog_only.remove(&id);
        }
    }
    pub(super) fn completed(&mut self, id: i64, file: Option<&Value>) {
        if !self.requested.contains(&id) || !self.network.contains(&id) {
            return;
        }
        if file.is_some_and(|f| self.file(f) == id) {
            return;
        }
        self.network.retain(|n| *n != id);
        self.retry(id);
    }
    /// Files waiting for the network, including a timed retry after a failure.
    pub(super) fn busy(&self) -> bool {
        !self.network.is_empty()
    }
    pub(super) fn offer(&self, pool: &mut downloads::Pool) {
        for &id in self
            .network
            .iter()
            .filter(|id| {
                self.failed.get(id).is_none_or(|(n, t)| {
                    t.elapsed() >= Duration::from_millis(if *n < 3 { 1500 } else { 60000 })
                })
            })
            .take(3)
        {
            pool.offer(
                id,
                if self.dialog_only.contains(&id) { 4 } else { 5 },
                downloads::SMALL,
            );
        }
    }
    pub(super) fn next(&mut self) -> Option<decoders::Job> {
        while let Some(id) = self.queue.pop_front() {
            if let Some(path) = self
                .files
                .remove(&id)
                .filter(|_| !self.decoded.contains(&id))
            {
                return Some(decoders::Job::Avatar(
                    id,
                    self.tiles.get(&id).copied().unwrap_or_default(),
                    path,
                ));
            }
        }
        None
    }
    pub(super) fn finish(
        &mut self,
        id: i64,
        pixels: Option<Vec<u8>>,
        permit: decoders::Permit,
        emit: &impl Fn(Update),
    ) {
        self.files.remove(&id);
        let Some(pixels) = pixels else {
            self.retry(id);
            return;
        };
        self.requested.remove(&id);
        self.dialog_only.remove(&id);
        self.failed.remove(&id);
        self.decoded.insert(id);
        self.recent.push_back(id);
        // 128 x 128 RGBA per avatar, 8 MiB on phones before GPU upload.
        let capacity = if cfg!(target_os = "android") { 128 } else { 256 };
        let old = if self.recent.len() > capacity {
            self.recent.pop_front()
        } else {
            None
        };
        if let Some(n) = old {
            self.decoded.remove(&n);
        }
        emit(Update::Photo(id, pixels, old, permit));
    }
}
pub(super) fn avatar(path: &str, kind: i32) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > downloads::SMALL {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::BufReader::new(file))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(24 * 1024 * 1024);
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    reader.limits(limits);
    let mut img = reader
        .decode()
        .ok()?
        .resize_to_fill(128, 128, image::imageops::FilterType::Triangle)
        .into_rgba8();
    if kind==3 { return Some(img.into_raw()); } // preserve transparent emoji edges
    for (x, y, p) in img.enumerate_pixels_mut() {
        let radius = if matches!(kind, 1 | 2) { 20.0 } else { 64.0 };
        let edge = |v: u32| ((v as f32 - 63.5).abs() - (64.0 - radius)).max(0.0);
        let r = edge(x).hypot(edge(y));
        p[3] = (255. * (radius - r).clamp(0., 1.)) as u8;
    }
    Some(img.into_raw())
}
impl Inbox {
    pub(super) fn is_pinned(&self, chat: i64) -> bool {
        self.pinned_in.get(&chat).is_some_and(|lists| lists.contains(&self.list_id))
    }

    fn update_pin(&mut self, chat: i64, pos: &Value) {
        let list = &pos["list"];
        let key = match list["@type"].as_str() {
            Some("chatListMain") => 0,
            Some("chatListArchive") => -1,
            Some("chatListFolder") => {
                let Some(id) = list["chat_folder_id"].as_i64().filter(|n| *n > 0) else { return };
                id
            }
            _ => return,
        };
        // TDLib serializes int64 order as a string. Zero removes the position.
        if pos["is_pinned"] == true && pos["order"] != "0" && pos["order"] != 0 {
            let lists = self.pinned_in.entry(chat).or_default();
            if !lists.contains(&key) { lists.push(key); }
        } else if let Some(lists) = self.pinned_in.get_mut(&chat) {
            lists.retain(|&id| id != key);
            if lists.is_empty() { self.pinned_in.remove(&chat); }
        }
    }

    pub fn metadata(&mut self, v: &Value) {
        let t = v["@type"].as_str().unwrap_or("");
        let c = if t == "updateNewChat" { &v["chat"] } else { v };
        let full = matches!(t, "updateNewChat" | "chat");
        let Some(id) = (if full { &c["id"] } else { &c["chat_id"] }).as_i64() else {
            return;
        };
        let m = self.meta.entry(id).or_default();
        if full || t == "updateChatPhoto" {
            m.photo = self.media.file(&c["photo"]["small"]);
        }
        if full {
            m.peer = if c["type"]["@type"] == "chatTypePrivate" {
                c["type"]["user_id"].as_i64().unwrap_or(id)
            } else {
                0
            };
            m.subtitle = match c["type"]["@type"].as_str() {
                Some("chatTypePrivate") => "личный чат",
                Some("chatTypeSupergroup") if c["type"]["is_channel"] == true => "канал",
                Some("chatTypeBasicGroup" | "chatTypeSupergroup") => "группа",
                _ => "Telegram",
            }
            .into();
        }
        if let Some(n) = c["last_read_outbox_message_id"].as_i64() {
            m.outbox = n;
            if self.selected == Some(id) {
                self.history_dirty = true
            }
        }
        if let Some(last) = c.get("last_message") {
            m.dialog_media_preview = dialog_media_preview(last);
            m.latest = if !playback::allowed(last) {
                String::new()
            } else {
                last["content"]["text"]["text"]
                    .as_str()
                    .filter(|s| s.len() <= 8192)
                    .unwrap_or_default()
                    .into()
            };
            m.outgoing = last["is_outgoing"] == true;
            (m.kind, m.tile) = if playback::allowed(last) {
                self.media.tile(&last["content"])
            } else {
                (0, 0)
            };
            m.author_id = if m.subtitle == "группа" && last["is_outgoing"] != true {
                last["sender_id"]["user_id"]
                    .as_i64()
                    .or_else(|| last["sender_id"]["chat_id"].as_i64())
                    .unwrap_or(0)
            } else {
                0
            };
            m.last = last["id"].as_i64().unwrap_or(0);
            m.last_sent = (last["sending_state"].is_null() && m.last > 0).then_some(m.last);
            m.date = last["date"].as_i64().unwrap_or(0);
            m.last_out = if last["is_outgoing"] == true && last["sending_state"].is_null() {
                last["id"].as_i64().unwrap_or(0)
            } else {
                0
            };
        } else if full {
            // A full chat snapshot without a last message replaces the old preview.
            m.dialog_media_preview = None;
        }
        // A positions vector is a complete snapshot. A single position
        // changes only that list, even when it isn't currently visible.
        if let Some(positions) = c["positions"].as_array() {
            self.pinned_in.remove(&id);
            for pos in positions {
                self.update_pin(id, pos);
            }
        }
        if t == "updateChatPosition" {
            self.update_pin(id, &c["position"]);
        }
        if matches!(
            t,
            "updateChatReadOutbox" | "updateChatPhoto" | "updateChatPosition" | "updateChatDraftMessage"
        ) {
            self.dirty |= self.order.contains(&id);
        }
    }
    pub fn manage_request(
        &self,
        h: i32,
        mut ids: Vec<i64>,
        destination: Option<i32>,
    ) -> Option<Value> {
        let chat = self.handles.resolve(h)?;
        if self.selected != Some(chat)
            || ids.is_empty()
            || ids.len() > 100
            || ids
                .iter()
                .any(|id| *id <= 0 || !self.messages.iter().any(|m| m.id == *id))
        {
            return None;
        }
        ids.sort_unstable();
        ids.dedup();
        Some(if let Some(dest) = destination {
            let to = self.handles.resolve(dest)?;
            json!({"@type":"forwardMessages","chat_id":to,"from_chat_id":chat,"message_ids":ids,"@extra":"manage"})
        } else {
            json!({"@type":"deleteMessages","chat_id":chat,"message_ids":ids,"revoke":false,"@extra":"manage"})
        })
    }
    /// Pin, edit or react to one loaded message of the open chat.
    pub(super) fn message_request(&self, h: i32, id: i64, op: &super::MessageOp) -> Option<Value> {
        let chat = self.handles.resolve(h)?;
        if self.selected != Some(chat) || id <= 0 {
            return None;
        }
        let message = self.messages.iter().find(|m| m.id == id)?;
        Some(match op {
            super::MessageOp::Pin => json!({"@type":"pinChatMessage","chat_id":chat,"message_id":id,
                "disable_notification":false,"only_for_self":false,"@extra":"manage"}),
            super::MessageOp::Edit(text) => {
                if !message.outgoing || text.trim().is_empty() || text.chars().count() > 4096 {
                    return None;
                }
                if !message.caption.is_empty() {
                    return Some(json!({"@type":"editMessageCaption","chat_id":chat,"message_id":id,"@extra":"manage",
                        "caption":{"@type":"formattedText","text":text,"entities":[]}}));
                }
                json!({"@type":"editMessageText","chat_id":chat,"message_id":id,"@extra":"manage",
                    "input_message_content":{"@type":"inputMessageText","text":{"@type":"formattedText","text":text,"entities":[]}}})
            }
            super::MessageOp::React(emoji, remove, token) => {
                if emoji.is_empty() || emoji.chars().count() > 16 {
                    return None;
                }
                let mut q = json!({"@type": if *remove {"removeMessageReaction"} else {"addMessageReaction"},
                    "chat_id":chat,"message_id":id,"@extra":{"reaction":id,"open":self.generation,"tap":token},
                    "reaction_type":{"@type":"reactionTypeEmoji","emoji":emoji}});
                if !remove {
                    q["is_big"] = json!(false);
                    q["update_recent_reactions"] = json!(true);
                }
                q
            }
        })
    }
    pub fn send_request(&self, h: i32, text: &str) -> Option<Value> {
        let id = self.handles.resolve(h)?;
        if Some(id) != self.selected || text.trim().is_empty() || text.chars().count() > 4096 {
            return None;
        }
        Some(
            json!({"@type":"sendMessage","chat_id":id,"@extra":{"send":h},
            "input_message_content":{"@type":"inputMessageText","text":{"@type":"formattedText","text":text,"entities":[]},"clear_draft":!self.protected_drafts.contains(&id)}}),
        )
    }
    pub fn seen_request(&mut self, h: i32, revision: u32, visible: &[i64]) -> Option<Value> {
        let id = self.handles.resolve(h)?;
        if Some(id) != self.selected
            || revision != self.revision
            || !self.history.at_tail()
            || self.history_dirty
        {
            return None;
        }
        let ids = self
            .messages
            .iter()
            .rev()
            .filter(|m| {
                !m.outgoing
                    && m.delivery == Delivery::Sent
                    && m.id > self.seen
                    && visible.contains(&m.id)
            })
            .map(|m| m.id)
            .collect::<Vec<_>>();
        self.seen = *ids.first()?;
        Some(
            json!({"@type":"viewMessages","chat_id":id,"message_ids":ids,"source":{"@type":"messageSourceChatHistory"},"force_read":true}),
        )
    }
    pub fn upsert(&mut self, v: &Value) {
        let Some(m) = self.selected.and_then(|id| message(v, id, &self.names)) else {
            return;
        };
        if self.retired.contains(&m.id) {
            return;
        }
        self.originals.remember_message(v);
        match self.messages.binary_search_by_key(&m.id, |e| e.id) {
            Ok(index) => self.messages[index] = m,
            Err(index) if !self.history.planner.at_end() && index == self.messages.len() => {
                if self
                    .history
                    .latest
                    .as_ref()
                    .is_none_or(|old| m.id >= old.id)
                {
                    self.history.latest = Some(m);
                }
            }
            Err(index) => self.messages.insert(index, m),
        }
        self.history_dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fast_dialog_scroll_keeps_shared_and_active_files() {
        let mut media = Media::default();
        for start in 1..=600 {
            media.dialog_band((start..start + 20).collect());
            assert_eq!(media.network.len(), 20);
        }
        media.dialog_only.remove(&601); // contact subscribed too
        let mut pool = downloads::Pool::default();
        media.offer(&mut pool);
        pool.submit(None, |_| {});
        media.dialog_band(vec![901, 902, 901]);
        assert_eq!(media.network, VecDeque::from([601, 901, 902]));
        let mut sent = vec![];
        media.offer(&mut pool);
        pool.submit(None, |r| sent.push(r));
        assert!(sent
            .iter()
            .any(|r| r["file_id"] == 600 && r["only_if_pending"] == true));
        assert!(!sent.iter().any(|r| r["file_id"] == 601));
        assert_eq!(media.requested.len(), 3);
    }
    fn opened() -> Inbox {
        let mut i = Inbox::default();
        i.handles.insert(-1001234567890);
        i.select(Some(-1001234567890));
        i
    }
    fn msg(id: i64) -> Value {
        json!({"chat_id":-1001234567890i64,"id":id,"content":{"@type":"messageText","text":{"text":"Привет"}}})
    }
    #[test]
    fn reactions_flow_from_history_to_interaction_patches_and_retry() {
        let mut i = opened();
        let mut m = msg(9);
        let info = |total, chosen| json!({"reactions":{"reactions":[{
            "type":{"@type":"reactionTypeEmoji","emoji":"👍"},
            "total_count":total,"is_chosen":chosen
        }]}});
        m["interaction_info"] = info(4, false);
        i.upsert(&m);
        let initial = i.patch(1);
        assert_eq!(initial.changes[0].reactions, vec![("👍".into(), 4, false)]);
        let add = i.message_request(1, 9, &MessageOp::React("👍".into(), false, 1)).unwrap();
        assert_eq!(add["@type"], "addMessageReaction");
        assert_eq!(add["@extra"]["tap"], 1);
        i.receive(&json!({
            "@type":"updateMessageInteractionInfo", "chat_id":m["chat_id"],
            "message_id":9, "interaction_info": info(5, true)
        }));
        assert_eq!(i.patch(1).changes[0].reactions, vec![("👍".into(), 5, true)]);
        let remove = i.message_request(1, 9, &MessageOp::React("👍".into(), true, 2)).unwrap();
        assert_eq!(remove["@type"], "removeMessageReaction");
        assert_eq!(remove["@extra"]["tap"], 2);
        assert!(i.patch(1).changes.is_empty());
        i.history.retry_row(9);
        assert_eq!(i.patch(1).changes[0].reactions, vec![("👍".into(), 5, true)]);
        i.receive(&json!({
            "@type":"updateMessageInteractionInfo", "chat_id":m["chat_id"],
            "message_id":9, "interaction_info":null
        }));
        assert!(i.patch(1).changes[0].reactions.is_empty());
    }

    #[test]
    fn selection_is_scoped_and_sorted() {
        let mut i = opened();
        i.upsert(&msg(9));
        i.upsert(&msg(3));
        let target = i.handles.insert(27);
        let q = i.manage_request(1, vec![9, 3], Some(target)).unwrap();
        assert_eq!(q["message_ids"], json!([3, 9]));
        assert_eq!(q["chat_id"], 27);
        assert_eq!(i.manage_request(1, vec![3], None).unwrap()["revoke"], false);
        assert!(i.manage_request(1, vec![4], None).is_none());
        i.select(None);
        assert!(i.manage_request(1, vec![9], None).is_none());
    }
    #[test]
    fn editing_preserves_the_full_multiline_message_and_server_result() {
        let mut inbox=opened();
        let mut original=msg(19);
        let mut text="🙂".repeat(3000);
        text.push_str("\nтекст после переноса\n");
        original["content"]["text"]["text"]=json!(text);
        original["is_outgoing"]=json!(true);
        inbox.upsert(&original);
        assert_eq!(inbox.patch(1).changes[0].text,text);
        let edited=format!("{text}ещё одна строка");
        let q=inbox.message_request(1,19,&MessageOp::Edit(edited.clone())).unwrap();
        assert_eq!(q["@type"],"editMessageText");
        assert_eq!(q["input_message_content"]["text"]["text"],edited);
        inbox.receive(&json!({"@type":"updateMessageContent","chat_id":original["chat_id"],
            "message_id":19,"new_content":{"@type":"messageText","text":{"text":edited}}}));
        assert_eq!(inbox.patch(1).changes[0].text,edited);
    }

    #[test]
    fn send_is_bound_to_active_chat() {
        let mut i = opened();
        assert!(i.send_request(2, "hello").is_none());
        assert!(i.send_request(1, "  ").is_none());
        assert!(i.send_request(1, &"a".repeat(4097)).is_none());
        let q = i.send_request(1, "Привет\n🦀").unwrap();
        assert_eq!(q["chat_id"], -1001234567890i64);
        assert_eq!(q["input_message_content"]["text"]["text"], "Привет\n🦀");
        i.select(None);
        assert!(i.send_request(1, "hello").is_none());
    }
    #[test]
    fn live_arrival_while_loading() {
        let mut i = opened();
        let request = i.fetch().unwrap();
        i.receive(&json!({"@type":"updateNewMessage","message":msg(11)}));
        assert!(i.seen_request(1, 0, &[9, 10, 11]).is_none());
        i.receive(
            &json!({"@type":"messages","@extra":request["@extra"],"messages":[msg(10),msg(9)]}),
        );
        assert_eq!(
            i.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
            [9, 10, 11]
        );
        i.flush(&|_| {});
        assert!(i.seen_request(1, 0, &[9, 10, 11]).is_none());
        assert!(i.seen_request(2, 1, &[9, 10, 11]).is_none());
        let q = i.seen_request(1, 1, &[9, 10, 11]).unwrap();
        assert_eq!(q["message_ids"], json!([11, 10, 9]));
        assert!(i.seen_request(1, 1, &[9, 10, 11]).is_none());
    }
    #[test]
    fn replace_pending_and_apply_receipt() {
        let mut i = opened();
        let mut p = msg(77);
        p["is_outgoing"] = json!(true);
        p["sending_state"] = json!({"@type":"messageSendingStatePending"});
        i.receive(&json!({"@type":"updateNewMessage","message":p}));
        assert_eq!(i.messages[0].delivery, Delivery::Pending);
        let mut m = msg(99);
        m["is_outgoing"] = json!(true);
        i.receive(&json!({"@type":"updateMessageSendSucceeded","message":m,"old_message_id":77}));
        i.receive(&json!({"@type":"updateNewMessage","message":p}));
        assert_eq!(i.messages.len(), 1);
        assert_eq!(i.messages[0].id, 99);
        i.flush(&|_| {});
        assert!(!i.messages[0].read);
        i.receive(&json!({"@type":"updateChatReadOutbox","chat_id":-1001234567890i64,"last_read_outbox_message_id":99}));
        i.flush(&|_| {});
        assert!(i.messages[0].read);
        assert!(i.seen_request(1, i.revision, &[9, 10, 11]).is_none());
    }
    #[test]
    fn failed_message_is_not_a_read_receipt() {
        let mut i = opened();
        let mut m = msg(8);
        m["sending_state"] = json!({"@type":"messageSendingStateFailed"});
        m["is_outgoing"] = json!(true);
        i.receive(&json!({"@type":"updateMessageSendFailed","message":m,"old_message_id":8}));
        assert_eq!(i.messages[0].delivery, Delivery::Failed);
    }
    #[test]
    fn deleted_while_fetching_is_not_resurrected() {
        let mut i = opened();
        let req = i.fetch().unwrap();
        i.receive(
            &json!({"@type":"updateDeleteMessages","chat_id":-1001234567890i64,"message_ids":[9]}),
        );
        i.receive(&json!({"@type":"messages","@extra":req["@extra"],"messages":[msg(9)]}));
        assert!(i.messages.is_empty());
    }
    #[test]
    fn avatar_mask() {
        let file =
            std::env::temp_dir().join(format!("skitgram-avatar-test-{}.jpg", std::process::id()));
        image::RgbImage::from_pixel(100, 150, image::Rgb([20u8, 120, 255]))
            .save(&file)
            .unwrap();
        let pixels = avatar(file.to_str().unwrap(), 0).unwrap();
        std::fs::remove_file(file).unwrap();
        assert_eq!(pixels.len(), 128 * 128 * 4);
        assert_eq!(pixels[3], 0);
        assert_eq!(pixels[(64 * 128 + 64) * 4 + 3], 255);
    }
}
