//! Native notices are local effects, not a second dialog/history consumer.
//! TDLib decides eligibility, scope, grouping, and when to retract a notice.
//! Correlate with a genuinely new incoming message so restored/re-added groups
//! (including after a device-local opt-in) cannot display an old alert.
use serde_json::Value;
use std::{
    collections::VecDeque,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const RECENT: usize = 256;
const SHOWN: usize = 32;
const MAX_WAIT: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NativeNotice {
    pub id: u32,
    pub silent: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NoticeAction {
    Publish(NativeNotice),
    Remove(u32),
    Clear,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Key(i64, i64); // TDLib worker only: chat, message.
#[derive(Clone, Copy)]
struct Offer {
    notification_id: i32,
    settings_chat: i64,
    silent: bool,
}
struct Awaiting {
    key: Key,
    arrived: Instant,
    incoming: bool,
    offer: Option<Offer>,
}
struct Shown {
    key: Key,
    offer: Offer,
    native: u32,
}
#[derive(Clone, Copy)]
struct Mute {
    scoped: bool,
    until: Option<Instant>,
}
impl Mute {
    fn read(value: &Value, now: Instant) -> Option<Self> {
        let mute = value["mute_for"].as_u64()?;
        Some(Self {
            scoped: value["use_default_mute_for"] == true,
            until: now.checked_add(Duration::from_secs(mute.min(i32::MAX as u64))),
        })
    }
    fn muted(self, now: Instant) -> bool {
        self.until.is_some_and(|until| now < until)
    }
}
#[derive(Clone, Copy)]
struct Chat {
    id: i64,
    scope: Option<usize>,
    mute: Mute,
}

#[derive(Default)]
pub(crate) struct Policy {
    // A worker is bound to a single account. Any change closes the previous
    // eligibility window, even if a stale queued notification arrives later.
    account: Option<i64>,
    newer_than: i64,
    #[cfg(not(target_os = "android"))]
    serial: u32,
    awaiting: VecDeque<Awaiting>,
    notified: VecDeque<i32>,
    messages: VecDeque<Key>,
    shown: VecDeque<Shown>,
    chats: VecDeque<Chat>,
    scopes: [Option<Mute>; 3],
}

fn id(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}
fn fresh_key(msg: &Value, newer_than: i64) -> Option<Key> {
    let chat = id(&msg["chat_id"])?;
    let message = id(&msg["id"])?;
    (chat != 0
        && message > 0
        && msg["is_outgoing"] == false
        && id(&msg["date"]).is_some_and(|date| date > newer_than))
    .then_some(Key(chat, message))
}
fn remember<T: Eq>(recent: &mut VecDeque<T>, value: T) -> bool {
    if recent.contains(&value) {
        return false;
    }
    if recent.len() == RECENT {
        recent.pop_front();
    }
    recent.push_back(value);
    true
}
impl Policy {
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn android_target(&self,native:u32) -> Option<(i64,i64,i64)> {
        self.shown.iter().find(|row| row.native==native)
            .map(|row|(row.key.0,row.key.1,row.offer.settings_chat))
    }

    #[cfg(any(target_os = "android", test))]
    pub(crate) fn forget_android(&mut self,native:u32) {
        self.shown.retain(|row| row.native!=native);
    }

    pub(crate) fn activate(&mut self, account: Option<i64>, emit: impl FnMut(NoticeAction)) {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_secs()).ok())
            .unwrap_or(i64::MAX);
        self.activate_at(account, seconds, emit);
    }
    fn activate_at(&mut self, account: Option<i64>, now: i64, mut emit: impl FnMut(NoticeAction)) {
        if self.account == account {
            return;
        }
        self.account = account;
        self.newer_than = now;
        self.awaiting.clear();
        self.notified.clear();
        self.messages.clear();
        self.shown.clear();
        self.chats.clear();
        self.scopes = [None; 3];
        emit(NoticeAction::Clear);
    }

    pub(crate) fn clear_chat(&mut self, chat: i64, mut emit: impl FnMut(NoticeAction)) {
        self.awaiting.retain(|entry| entry.key.0 != chat);
        self.shown.retain(|entry| {
            let remove = entry.key.0 == chat;
            if remove {
                emit(NoticeAction::Remove(entry.native));
            }
            !remove
        });
    }
    fn muted(&self, chat: i64, now: Instant) -> bool {
        self.chats.iter().find(|c| c.id == chat).is_some_and(|c| {
            if c.mute.scoped {
                c.scope
                    .and_then(|scope| self.scopes[scope])
                    .is_some_and(|scope| scope.muted(now))
            } else {
                c.mute.muted(now)
            }
        })
    }
    fn chat_settings(&mut self, id: i64, scope: Option<usize>, value: &Value, now: Instant) {
        if let Some(mute) = Mute::read(value, now) {
            let old = self
                .chats
                .iter()
                .position(|c| c.id == id)
                .and_then(|i| self.chats.remove(i));
            if self.chats.len() == RECENT {
                self.chats.pop_front();
            }
            self.chats.push_back(Chat {
                id,
                scope: scope.or(old.and_then(|c| c.scope)),
                mute,
            });
        }
    }
    fn remove_match(
        &mut self,
        matches: impl Fn(&Shown) -> bool,
        mut emit: impl FnMut(NoticeAction),
    ) {
        self.shown.retain(|entry| {
            let remove = matches(entry);
            if remove {
                emit(NoticeAction::Remove(entry.native));
            }
            !remove
        });
    }
    fn remove_td(&mut self, td: i32, emit: impl FnMut(NoticeAction)) {
        remember(&mut self.notified, td);
        self.awaiting
            .retain(|entry| !entry.offer.is_some_and(|offer| offer.notification_id == td));
        self.remove_match(|entry| entry.offer.notification_id == td, emit);
    }
    fn join(
        &mut self,
        key: Key,
        incoming: bool,
        offer: Option<Offer>,
        visible: Option<i64>,
        now: Instant,
        mut emit: impl FnMut(NoticeAction),
    ) {
        self.awaiting
            .retain(|row| now.duration_since(row.arrived) < MAX_WAIT);
        if visible == Some(key.0) {
            self.awaiting.retain(|row| row.key != key);
            return;
        }
        let row = self
            .awaiting
            .iter()
            .position(|r| r.key == key)
            .and_then(|i| self.awaiting.remove(i));
        let incoming = incoming || row.as_ref().is_some_and(|r| r.incoming);
        let offer = offer.or(row.as_ref().and_then(|r| r.offer));
        if let (true, Some(offer)) = (incoming, offer) {
            if self.muted(offer.settings_chat, now)
                || self.shown.iter().any(|entry| entry.key == key)
            {
                return;
            }
            if self.shown.len() == SHOWN {
                if let Some(old) = self.shown.pop_front() {
                    emit(NoticeAction::Remove(old.native));
                }
            }
            // Opaque process-local positive Android-safe IDs, not user/chat/TDLib IDs.
            #[cfg(not(target_os = "android"))]
            let native = {
                self.serial = self.serial % (i32::MAX as u32) + 1;
                self.serial
            };
            #[cfg(target_os = "android")]
            let native = {
                // Activity/process can outlive a logout and a new worker.
                // Never reuse an ID to let a stale callback target another user.
                use std::sync::atomic::{AtomicU32,Ordering};
                static NEXT:AtomicU32=AtomicU32::new(1);
                let mut id=NEXT.load(Ordering::Relaxed);
                loop {
                    if id>i32::MAX as u32 {return;}
                    match NEXT.compare_exchange_weak(id,id+1,Ordering::Relaxed,Ordering::Relaxed) {
                        Ok(_) => break id,
                        Err(current) => id=current,
                    }
                }
            };
            self.shown.push_back(Shown { key, offer, native });
            emit(NoticeAction::Publish(NativeNotice {
                id: native,
                silent: offer.silent,
            }));
        } else {
            if self.awaiting.len() == RECENT {
                self.awaiting.pop_front();
            }
            self.awaiting.push_back(Awaiting {
                key,
                incoming,
                offer,
                arrived: now,
            });
        }
    }

    pub(crate) fn event(
        &mut self,
        v: &Value,
        visible: Option<i64>,
        now: Instant,
        mut emit: impl FnMut(NoticeAction),
    ) {
        if self.account.is_none() {
            return;
        }
        match v["@type"].as_str() {
            Some("updateNewMessage") => {
                if let Some(key) = fresh_key(&v["message"], self.newer_than) {
                    if remember(&mut self.messages, key) {
                        self.join(key, true, None, visible, now, emit);
                    }
                }
            }
            Some("updateActiveNotifications") => {
                for group in v["groups"].as_array().into_iter().flatten() {
                    for n in group["notifications"].as_array().into_iter().flatten() {
                        if let Some(td) = id(&n["id"]).and_then(|id| i32::try_from(id).ok()) {
                            self.remove_td(td, &mut emit);
                        }
                    }
                }
            }
            Some("updateNotificationGroup") => {
                for td in v["removed_notification_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    if let Some(td) = id(td).and_then(|id| i32::try_from(id).ok()) {
                        self.remove_td(td, &mut emit);
                    }
                }
                let Some(chat) = id(&v["chat_id"]) else {
                    return;
                };
                let settings_chat = id(&v["notification_settings_chat_id"])
                    .filter(|id| *id != 0)
                    .unwrap_or(chat);
                let is_message = matches!(
                    v["type"]["@type"].as_str(),
                    Some("notificationGroupTypeMessages" | "notificationGroupTypeMentions")
                );
                for n in v["added_notifications"].as_array().into_iter().flatten() {
                    let Some(td) = id(&n["id"])
                        .and_then(|id| i32::try_from(id).ok())
                        .filter(|id| *id > 0)
                    else {
                        continue;
                    };
                    if !remember(&mut self.notified, td)
                        || !is_message
                        || n["type"]["@type"] != "notificationTypeNewMessage"
                    {
                        continue;
                    }
                    if let Some(key) = fresh_key(&n["type"]["message"], self.newer_than)
                        .filter(|key| key.0 == chat)
                    {
                        self.join(
                            key,
                            false,
                            Some(Offer {
                                notification_id: td,
                                settings_chat,
                                silent: n["is_silent"] == true
                                    || id(&v["notification_sound_id"]).unwrap_or(0) == 0,
                            }),
                            visible,
                            now,
                            &mut emit,
                        );
                    }
                }
            }
            Some("updateNotification") => {
                // Editing a message or replacing a push preview must not publish/replay.
                let n = &v["notification"];
                if n["type"]["@type"] != "notificationTypeNewMessage" {
                    if let Some(td) = id(&n["id"]).and_then(|id| i32::try_from(id).ok()) {
                        self.remove_td(td, emit);
                    }
                }
            }
            Some("updateChatReadInbox") if v["unread_count"] == 0 => {
                if let Some(chat) = id(&v["chat_id"]) {
                    self.clear_chat(chat, emit);
                }
            }
            Some("chat" | "updateNewChat" | "updateChatNotificationSettings") => {
                let c = if v["@type"] == "updateNewChat" {
                    &v["chat"]
                } else {
                    v
                };
                if let Some(chat) = id(&c["id"]).or_else(|| id(&c["chat_id"])) {
                    let scope = match c["type"]["@type"].as_str() {
                        Some("chatTypePrivate" | "chatTypeSecret") => Some(0),
                        Some("chatTypeSupergroup") if c["type"]["is_channel"] == true => Some(2),
                        Some("chatTypeBasicGroup" | "chatTypeSupergroup") => Some(1),
                        _ => None,
                    };
                    self.chat_settings(chat, scope, &c["notification_settings"], now);
                    if self.muted(chat, now) {
                        self.remove_match(|entry| entry.offer.settings_chat == chat, emit);
                    }
                }
            }
            Some("updateScopeNotificationSettings" | "scopeNotificationSettings") => {
                let scope = match v["scope"]["@type"].as_str() {
                    Some("notificationSettingsScopePrivateChats") => Some(0),
                    Some("notificationSettingsScopeGroupChats") => Some(1),
                    Some("notificationSettingsScopeChannelChats") => Some(2),
                    _ => v["@extra"]["alerts"]
                        .as_u64()
                        .and_then(|i| usize::try_from(i).ok())
                        .filter(|i| *i < 3),
                };
                if let Some(i) = scope {
                    let prefs = if v["@type"] == "updateScopeNotificationSettings" {
                        &v["notification_settings"]
                    } else {
                        v
                    };
                    self.scopes[i] = Mute::read(prefs, now);
                    if self.scopes[i].is_some_and(|m| m.muted(now)) {
                        let chats = &self.chats;
                        self.shown.retain(|entry| {
                            let remove = chats.iter().any(|chat| {
                                chat.id == entry.offer.settings_chat
                                    && chat.mute.scoped
                                    && chat.scope == Some(i)
                            });
                            if remove {
                                emit(NoticeAction::Remove(entry.native));
                            }
                            !remove
                        });
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(chat: i64, message: i64, date: i32, outgoing: bool) -> Value {
        json!({"chat_id":chat,"id":message,"date":date,"is_outgoing":outgoing,
               "content":{"text":{"text":"must never leave TDLib worker"}}})
    }
    fn incoming(m: &Value) -> Value {
        json!({"@type":"updateNewMessage","message":m})
    }
    fn added(m: &Value, id: i32) -> Value {
        json!({"@type":"updateNotificationGroup","chat_id":m["chat_id"],"notification_sound_id":"0",
               "notification_settings_chat_id":m["chat_id"],"type":{"@type":"notificationGroupTypeMessages"},
               "added_notifications":[{"id":id,"type":{"@type":"notificationTypeNewMessage","message":m}}]})
    }
    fn run(p: &mut Policy, v: Value, active: Option<i64>) -> Vec<NoticeAction> {
        let mut out = Vec::new();
        p.event(&v, active, Instant::now(), |a| out.push(a));
        out
    }
    #[test]
    fn only_a_fresh_incoming_message_matched_to_a_tdlib_offer() {
        let mut p = Policy::default();
        p.activate_at(Some(1), 100, |_| {});
        let live = msg(51, 41, 101, false);
        assert!(run(&mut p, incoming(&live), None).is_empty());
        assert_eq!(
            run(&mut p, added(&live, 10), None),
            [NoticeAction::Publish(NativeNotice {
                id: 1,
                silent: true
            })]
        );
        assert!(run(&mut p, incoming(&live), None).is_empty());
        assert!(run(&mut p, added(&live, 10), None).is_empty());
        assert_eq!(
            run(
                &mut p,
                json!({"@type":"updateNotificationGroup","removed_notification_ids":[10]}),
                None
            ),
            [NoticeAction::Remove(1)]
        );
        let second = msg(52, 42, 102, false);
        let mut offer = added(&second, 11);
        offer["notification_sound_id"] = json!("-1");
        assert!(run(&mut p, offer, None).is_empty());
        assert_eq!(
            run(&mut p, incoming(&second), None),
            [NoticeAction::Publish(NativeNotice {
                id: 2,
                silent: false
            })]
        );
    }
    #[test]
    fn restores_own_and_visible_messages_do_not_leak() {
        let mut p = Policy::default();
        p.activate_at(Some(1), 100, |_| {});
        let old = msg(90, 1, 100, false);
        let own = msg(90, 2, 102, true);
        let foreground = msg(90, 3, 104, false);
        for (i, m, active) in [(1, &old, None), (2, &own, None), (3, &foreground, Some(90))] {
            assert!(run(&mut p, incoming(m), active).is_empty());
            assert!(run(&mut p, added(m, i), active).is_empty());
        }
        let restored = msg(91, 4, 105, false);
        assert!(run(
            &mut p,
            json!({"@type":"updateActiveNotifications","groups":[{"notifications":[{"id":4}]}]}),
            None
        )
        .is_empty());
        assert!(run(&mut p, incoming(&restored), None).is_empty());
        assert!(run(&mut p, added(&restored, 4), None).is_empty());
        assert!(p.shown.is_empty());
    }
    #[test]
    fn applies_effective_mute_and_invalidate_previous_account() {
        let mut p = Policy::default();
        p.activate_at(Some(1), 100, |_| {});
        let live = msg(7, 42, 101, false);
        let mut out = Vec::new();
        assert!(run(
            &mut p,
            json!({"@type":"updateNewChat","chat":{"id":7,"type":{"@type":"chatTypePrivate"},
            "notification_settings":{"use_default_mute_for":true,"mute_for":0}}}),
            None
        )
        .is_empty());
        assert!(run(&mut p, json!({"@type":"updateScopeNotificationSettings",
            "scope":{"@type":"notificationSettingsScopePrivateChats"},"notification_settings":{"mute_for":30}}), None).is_empty());
        assert!(run(&mut p, incoming(&live), None).is_empty());
        assert!(run(&mut p, added(&live, 2), None).is_empty());
        let next = msg(7, 44, 102, false);
        assert!(run(&mut p, added(&next, 3), None).is_empty());
        p.activate_at(Some(2), 200, |a| out.push(a));
        assert_eq!(out, [NoticeAction::Clear]);
        assert!(run(&mut p, incoming(&next), None).is_empty());
        assert!(p.shown.is_empty());
    }

    #[test]
    fn chat_overrides_apply_at_delivery_not_arrival_and_silent_is_per_notice() {
        let mut p = Policy::default();
        p.activate_at(Some(1), 100, |_| {});
        let live = msg(7, 42, 101, false);
        assert!(run(&mut p, incoming(&live), None).is_empty());
        let update = |secs| {
            json!({"@type":"updateChatNotificationSettings","chat_id":7,
            "notification_settings":{"use_default_mute_for":false,"mute_for":secs}})
        };
        assert!(run(&mut p, update(60), None).is_empty());
        assert!(run(&mut p, added(&live, 2), None).is_empty());
        assert!(run(&mut p, update(0), None).is_empty());
        let next = msg(7, 43, 102, false);
        assert!(run(&mut p, incoming(&next), None).is_empty());
        let mut offer = added(&next, 3);
        offer["notification_sound_id"] = json!("-1");
        offer["added_notifications"][0]["is_silent"] = json!(true);
        assert_eq!(
            run(&mut p, offer, None),
            [NoticeAction::Publish(NativeNotice {
                id: 1,
                silent: true
            })]
        );
        assert_eq!(run(&mut p, update(60), None), [NoticeAction::Remove(1)]);
    }
    #[test]
    fn pending_and_published_are_bounded_and_cancelled_without_polling() {
        let mut p = Policy::default();
        p.activate_at(Some(1), 100, |_| {});
        let m = msg(9, 15, 101, false);
        run(&mut p, added(&m, 15), None);
        run(
            &mut p,
            json!({"@type":"updateNotificationGroup","removed_notification_ids":[15]}),
            None,
        );
        assert!(run(&mut p, incoming(&m), None).is_empty());
        for i in 100..500 {
            let m = msg(1, i, 101, false);
            run(&mut p, incoming(&m), None);
            run(&mut p, added(&m, i as i32), None);
        }
        assert_eq!(p.shown.len(), SHOWN);
        assert_eq!(p.notified.len(), RECENT);
        assert_eq!(p.messages.len(), RECENT);
        let actions = run(
            &mut p,
            json!({"@type":"updateChatReadInbox","chat_id":1,"unread_count":0}),
            None,
        );
        assert_eq!(actions.len(), SHOWN);
        assert!(actions.iter().all(|a| matches!(a, NoticeAction::Remove(_))));
    }
}
