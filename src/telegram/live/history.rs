//! Only the TDLib thread owns requests and contiguous message ranges. Scroll
//! notifications are lossy by design, user commands stay in their own channel.
use super::*;
use planner::{Direction, Direction::*, Planner, Request, Viewport};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// Lossy UI -> worker mailbox. Every post wakes the TDLib reader, so the
/// worker can sleep while nothing happens instead of polling.
#[derive(Clone, Default)]
pub(super) struct Reports(Arc<Shared>);
#[derive(Default)]
struct Shared {
    mail: Mutex<Mailbox>,
    waker: crate::telegram::native::Waker,
}
impl Reports {
    pub fn post(&self, write: impl FnOnce(&mut Mailbox)) {
        if let Ok(mut mail) = self.0.mail.lock() {
            write(&mut mail)
        }
        self.0.waker.wake();
    }
    pub fn take(&self) -> Mailbox {
        self.0
            .mail
            .lock()
            .map(|mut mail| std::mem::take(&mut *mail))
            .unwrap_or_default()
    }
    pub fn waker(&self) -> &crate::telegram::native::Waker {
        &self.0.waker
    }
    #[cfg(feature = "history-lab")]
    pub fn lock(&self) -> std::sync::LockResult<std::sync::MutexGuard<'_, Mailbox>> {
        self.0.mail.lock()
    }
}
#[derive(Default)]
pub(super) struct Mailbox {
    pub view: Option<Viewport>,
    pub chats: Option<ChatWindow>,
    pub portraits: HashSet<i64>,
    pub cancel: Option<playback::Ticket>,
    pub picker_window: Option<(i32, i32, i32)>,
    pub picker_rail: Option<(i32,i32,i32)>,
    pub picker_motion: Option<(i32, Option<usize>)>,
}
pub(super) struct ChatWindow {
    pub list: i32,
    pub open: u64,
    pub peers: Vec<i32>,
    pub target: usize,
}

#[derive(Default)]
pub(super) struct History {
    pub planner: Planner,
    pub viewport: Option<Viewport>,
    pub confirmed: bool,
    pub dirty_view: bool,
    pub latest: Option<MessageView>,
    // Last confirmed tail retained across eviction. Pending IDs are not cursors.
    known_tail: Option<i64>,
    pub anchor: Option<i64>,
    pub replacements: Vec<(i64, i64)>,
    sent: HashMap<i64, MessageView>,
    order: Vec<i64>,
    base: Option<u32>,
    paused: bool,
    response: Option<Request>,
}
impl History {
    pub(super) fn retry_row(&mut self, id: i64) {
        self.sent.remove(&id);
    }
}
pub(super) struct Patch {
    pub handle: i32,
    pub open: u64,
    pub base: Option<u32>,
    pub revision: u32,
    pub changes: Vec<MessageView>,
    pub order: Option<Vec<i64>>,
    pub replacements: Vec<(i64, i64)>,
    pub tail: bool,
    pub more: bool,
    pub prepend: bool,
    pub blocked: bool,
    pub anchor: Option<i64>,
    pub response: Option<Request>,
}
impl History {
    pub fn invalidate(&mut self) {
        self.base = None;
        self.sent.clear();
        self.order.clear();
    }
    pub fn at_tail(&self) -> bool {
        self.confirmed && self.planner.at_end() && self.latest.is_none()
    }
}
impl Inbox {
    pub(super) fn media_window(&self) -> (std::ops::Range<usize>, std::ops::Range<usize>, u32) {
        if let Some(view) = &self.history.viewport {
            if view.revision == self.revision && !self.history_dirty {
                return (view.near.clone(), view.visible.clone(), view.side);
            }
        }
        let end = self.messages.len();
        (
            end.saturating_sub(22)..end,
            end.saturating_sub(10)..end,
            if cfg!(target_os = "android") {
                720
            } else {
                640
            },
        )
    }
    fn boundary(&self, d: Direction) -> Option<i64> {
        let mut sent = self
            .messages
            .iter()
            .filter(|m| m.delivery == Delivery::Sent && m.id > 0);
        (if d == Older {
            sent.next()
        } else {
            sent.next_back()
        })
        .map(|m| m.id)
    }
    fn request(&mut self, d: Direction, limit: i32) -> Option<Value> {
        let chat = self.selected?;
        let cursor = match d {
            Tail => 0,
            Around => self.history.anchor?,
            _ => self.boundary(d)?,
        };
        let r = self
            .history
            .planner
            .start(self.generation, chat, d, cursor, limit)?;
        self.pending = true;
        Some(r.query())
    }
    pub(super) fn fetch(&mut self) -> Option<Value> {
        if self.pending || !self.more {
            return None;
        }
        self.request(if !self.history.confirmed { Tail } else { Older }, 30)
    }
    pub(super) fn jump(&mut self, id: i64) -> Option<Value> {
        if self.selected.is_none() || id < 0 {
            return None;
        }
        self.history = History::default();
        self.history.planner.reset(id == 0);
        self.history.anchor = (id != 0).then_some(id);
        self.messages.clear();
        self.pending = false;
        self.history_dirty = false;
        self.prepend = false;
        self.more = true;
        self.request(if id == 0 { Tail } else { Around }, 30)
    }
    pub(super) fn report(&mut self, view: Viewport) {
        if self.handles.resolve(view.handle) != self.selected
            || view.open != self.generation
            || view.revision != self.revision
            || view.revision == 0
            || self.history_dirty
        {
            return;
        }
        let n = self.messages.len();
        if view.near.end > n || view.visible.end > n || view.keep.end > n {
            return;
        }
        self.history.dirty_view |= self.history.viewport.as_ref().is_none_or(|old| {
            old.revision != view.revision
                || old.side != view.side
                || old.visible != view.visible
                || old.near != view.near
        });
        self.history.viewport = Some(view);
    }
    pub(super) fn schedule(&mut self, now: Instant, manual: bool) -> Option<Value> {
        if let Some(req) = self.history.planner.expired(now) {
            self.failed(req, now);
        }
        if self.history_dirty || self.pending {
            return None;
        }
        if let Some(r) = self.history.planner.retry(now, manual) {
            if self.generation == r.generation {
                if let Some(q) = self.request(r.direction, r.limit) {
                    return Some(q);
                }
            }
        }
        if !self.history.confirmed || self.messages.is_empty() {
            return None;
        }
        let v = self.history.viewport.as_ref()?;
        if self.revision != v.revision || !v.cover.valid() {
            return None;
        }
        if !v.locked && !v.keep.is_empty() && !cfg!(feature = "classic-history") {
            let n = self.messages.len();
            let start = v.keep.start;
            let end = v.keep.end;
            let can_drop =
                |items: &[MessageView]| items.iter().all(|m| m.delivery == Delivery::Sent);
            let trim_old = start > 0 && can_drop(&self.messages[..start]);
            let trim_new = end < n && !v.pinned && can_drop(&self.messages[end..]);
            if trim_new {
                if self.history.at_tail() {
                    self.history.known_tail = self.boundary(Newer);
                }
                self.messages.truncate(end);
                self.history.planner.reopen(Newer);
            }
            if trim_old {
                self.messages.drain(..start);
                self.history.planner.reopen(Older);
            }
            if trim_old || trim_new {
                self.history_dirty = true;
                self.more = self.history.planner.available();
                return None;
            }
        }
        let (direction, limit) = self.history.planner.choose(v.cover)?;
        self.request(direction, limit)
    }
    fn status(&mut self) {
        self.pending = self.history.planner.loading();
        self.more = self.history.planner.available();
        if self.history.paused != self.history.planner.blocked() {
            self.history.paused = self.history.planner.blocked();
            self.history_dirty = true;
        }
    }
    fn failed(&mut self, req: Request, now: Instant) {
        self.history.planner.complete(req, false, false, now);
        self.status();
    }
    pub(super) fn history_error(&mut self, v: &Value) {
        if let Some(req) = self.history.planner.matching(&v["@extra"]) {
            self.failed(req, Instant::now())
        }
    }
    pub(super) fn page(&mut self, v: &Value) {
        let Some(req) = self.history.planner.matching(&v["@extra"]) else {
            return;
        };
        if Some(req.chat) != self.selected || self.generation != req.generation {
            return;
        }
        let Some(items) = v["messages"].as_array() else {
            self.failed(req, Instant::now());
            return;
        };
        let edge = req.direction;
        let mut ids = self.messages.iter().map(|m| m.id).collect::<HashSet<_>>();
        let mut progressed = false;
        for data in items {
            let Some(id) = data["id"].as_i64() else {
                continue;
            };
            if data["chat_id"] != req.chat || self.retired.contains(&id) || !ids.insert(id) {
                continue;
            }
            if (edge == Older && id >= req.cursor) || (edge == Newer && id <= req.cursor) {
                continue;
            }
            let Some(m) = message(data, req.chat, &self.names) else {
                continue;
            };
            self.originals.remember_message(data);
            progressed |= m.delivery == Delivery::Sent;
            self.messages.push(m);
        }
        self.messages.sort_by_key(|m| m.id);
        let empty = items.is_empty();
        let initial = matches!(edge, Tail | Around);
        // Ignore the unrelated response length, and reject a malformed/wrong-chat page.
        let valid_initial = initial && (empty || items.iter().any(|m| m["chat_id"] == req.chat));
        if valid_initial {
            self.history.confirmed = true;
        }
        if edge == Newer {
            if let Some(latest) = &self.history.latest {
                if self.messages.last().is_some_and(|m| m.id >= latest.id) {
                    self.history.latest = None;
                }
            }
        }
        self.history
            .planner
            .complete(req, progressed || valid_initial, empty, Instant::now());
        // A negative offset may yield only the cursor at the live end. Do not
        // retry that boundary forever if we can identify the last sent message.
        // Conversely a live notification alone cannot fill a gap in history.
        let was_tail = self.history.planner.at_end();
        if matches!(edge, Newer | Around) && self.history.latest.is_none() {
            let from_chat = self.meta.get(&req.chat).and_then(|m| m.last_sent);
            let latest = from_chat
                .into_iter()
                .chain(self.history.known_tail)
                .filter(|id| !self.retired.contains(id))
                .max();
            if latest.is_some() && self.boundary(Newer) == latest {
                self.history.planner.confirm_tail();
            }
        }
        self.status();
        if progressed || empty || valid_initial || was_tail != self.history.planner.at_end() {
            self.history.response = Some(req);
            self.prepend = edge == Older;
            self.history_dirty = true;
        }
    }
    pub(super) fn patch(&mut self, handle: i32) -> Patch {
        let h = &mut self.history;
        let reset = h.base.is_none();
        let structural = reset
            || self.messages.len() != h.order.len()
            || self
                .messages
                .iter()
                .zip(&h.order)
                .any(|(m, id)| m.id != *id);
        let order = structural.then(|| {
            h.order = self.messages.iter().map(|m| m.id).collect();
            let keys = h.order.iter().copied().collect::<HashSet<_>>();
            h.sent.retain(|id, _| keys.contains(id));
            h.order.clone()
        });
        let mut changes = Vec::new();
        for m in &self.messages {
            if h.sent.get(&m.id) == Some(m) {
                continue;
            }
            h.sent.insert(m.id, m.clone());
            let mut item = m.clone();
            item.preview = None;
            changes.push(item)
        }
        let tail = h.at_tail();
        let anchor = if h.confirmed { h.anchor.take() } else { None };
        Patch {
            handle,
            open: self.generation,
            base: h.base.replace(self.revision),
            revision: self.revision,
            order,
            changes,
            replacements: std::mem::take(&mut h.replacements),
            tail,
            more: self.more,
            prepend: self.prepend,
            blocked: h.paused,
            anchor,
            response: h.response.take(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_are_taken_once() {
        let reports = Reports::default();
        let shared = reports.clone();
        // No reader attached yet: the wake stays armed and sends nothing.
        shared.post(|mail| {
            mail.portraits.insert(5);
        });
        shared.post(|mail| {
            mail.portraits.insert(6);
        });
        reports.waker().disarm();
        let mail = reports.take();
        assert_eq!(mail.portraits.len(), 2);
        assert!(reports.take().portraits.is_empty());
    }
    fn opened() -> Inbox {
        let mut i = Inbox::default();
        i.handles.insert(7);
        i.select(Some(7));
        i
    }
    fn msg(id: i64) -> Value {
        json!({"id":id,"chat_id":7,"content":{"@type":"messageText","text":{"text":format!("row {id}")}}})
    }
    fn result(q: &Value, rows: impl IntoIterator<Item = i64>) -> Value {
        json!({"@type":"messages","@extra":q["@extra"],"messages":rows.into_iter().map(msg).collect::<Vec<_>>()})
    }
    fn report(i: &mut Inbox, visible: std::ops::Range<usize>, keep: std::ops::Range<usize>) {
        let n = i.messages.len();
        i.report(Viewport {
            revision: i.revision,
            handle: 1,
            open: i.generation,
            near: visible.clone(),
            keep,
            cover: planner::Coverage {
                top: visible.start as f32 * 80.,
                bottom: visible.end as f32 * 80.,
                extent: n as f32 * 80.,
                mean: 80.,
                movement: 0,
            },
            visible,
            ..Default::default()
        });
    }
    #[test]
    fn three_rows_visible_before_followup_and_one_change() {
        let mut i = opened();
        let q = i.fetch().unwrap();
        assert_eq!(
            (q["limit"].as_i64(), q["offset"].as_i64()),
            (Some(30), Some(0))
        );
        i.receive(&result(&q, [9, 8, 7]));
        i.flush(&|u| {
            if let Update::History(p) = u {
                assert!(p.base.is_none() && p.tail);
                assert_eq!(p.changes.len(), 3);
            } else {
                panic!()
            }
        });
        report(&mut i, 0..3, 0..3);
        let older = i.schedule(Instant::now(), false).unwrap();
        assert_eq!(older["from_message_id"], 7);
        i.receive(&result(&older, [7, 6, 5]));
        i.flush(&|u| {
            if let Update::History(p) = u {
                assert_eq!(p.base, Some(1));
                assert_eq!(p.changes.len(), 2);
                assert!(p.prepend);
            } else {
                panic!()
            }
        });
        i.receive(&json!({"@type":"updateMessageContent","chat_id":7,"message_id":7,"new_content":{"@type":"messageText","text":{"text":"Edit"}}}));
        i.flush(&|u| {
            if let Update::History(p) = u {
                assert_eq!(p.base, Some(2));
                assert_eq!(p.changes.len(), 1);
                assert!(p.order.is_none());
            } else {
                panic!()
            }
        });
        assert_eq!(
            i.seen_request(1, i.revision, &[6, 8]).unwrap()["message_ids"],
            json!([8, 6])
        );
    }
    #[test]
    fn new_then_older_trimming_and_reversal() {
        let mut i = opened();
        let q = i.fetch().unwrap();
        i.receive(&result(&q, (1..=90).rev()));
        i.flush(&|_| {});
        report(&mut i, 5..15, 0..55);
        assert!(i.schedule(Instant::now(), false).is_none());
        assert_eq!(i.messages.last().unwrap().id, 55);
        i.flush(&|_| {});
        i.receive(&json!({"@type":"updateNewMessage","message":msg(96)}));
        assert_eq!(i.messages.last().unwrap().id, 55);
        assert_eq!(i.history.latest.as_ref().unwrap().id, 96);
        assert!(!i.history.at_tail());
        i.flush(&|_| {});
        assert!(i.seen_request(1, i.revision, &[53, 54, 55]).is_none());
        report(&mut i, 45..55, 0..55);
        let newer = i.schedule(Instant::now(), false).unwrap();
        assert_eq!(newer["from_message_id"], 55);
        assert!(newer["offset"].as_i64().unwrap() < 0);
        i.receive(&result(&newer, [57, 56, 55, 54]));
        assert_eq!(i.messages.len(), 57);
        assert!(!i.history.at_tail());
    }
    #[test]
    fn retained_tail_is_a_safe_newer_boundary() {
        let mut i = opened();
        let q = i.fetch().unwrap();
        i.receive(&result(&q, 1..=90));
        i.flush(&|_| {});
        report(&mut i, 5..15, 0..55);
        i.schedule(Instant::now(), false);
        i.flush(&|_| {});
        report(&mut i, 45..55, 0..55);
        let q = i.schedule(Instant::now(), false).unwrap();
        i.receive(&result(&q, 55..=90));
        i.flush(&|_| {});
        assert!(i.history.at_tail());
        assert!(!i.pending && !i.history.planner.blocked());
        report(&mut i, 80..90, 0..90);
        i.history.dirty_view = false;
        report(&mut i, 80..90, 0..90);
        assert!(!i.history.dirty_view);
    }
    #[test]
    fn later_open_and_temp_id_are_isolated() {
        let mut i = opened();
        let a = i.fetch().unwrap();
        i.select(None);
        i.select(Some(7));
        let b = i.fetch().unwrap();
        i.receive(&result(&a, [33]));
        assert!(i.pending && i.messages.is_empty());
        i.receive(&result(&b, [12, 11, 10]));
        let mut pending = msg(1);
        pending["sending_state"] = json!({"@type":"messageSendingStatePending"});
        i.upsert(&pending);
        let older = i.fetch().unwrap();
        assert_eq!(older["from_message_id"], 10);
        i.receive(&result(&older, []));
        assert!(!i.more && !i.pending);
        i.generation += 1;
        let around = i.jump(4).unwrap();
        assert_eq!(around["from_message_id"], 4);
        i.receive(&result(&older, [9]));
        assert!(i.pending && i.messages.is_empty());
        i.receive(&result(&around, [6, 5, 4, 3]));
        assert_eq!(i.messages.len(), 4);
        assert!(!i.history.at_tail());
    }
}
