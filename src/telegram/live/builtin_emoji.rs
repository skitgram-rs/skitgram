//! An opt-in single-grapheme fallback for Telegram's built-in emoji set.
//!
//! The worker asks TDLib, never maps arbitrary Unicode to an animation. It
//! only considers the recent unobstructed viewport supplied by the UI.
use super::{planner::Viewport, playback, Inbox};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    ops::Range,
    time::{Duration, Instant},
};
use unicode_segmentation::UnicodeSegmentation;

const MAX_SCOPE_AGE: Duration = Duration::from_secs(2);
const TRANSIENT_BACKOFF: Duration = Duration::from_secs(8);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_VISIBLE: usize = 24;
const MAX_RESOLVED: usize = 48;

pub(super) fn candidate(m: &Value) -> Option<String> {
    let c = &m["content"];
    if c["@type"] != "messageText" || !playback::allowed(m) {
        return None;
    }
    let formatted = &c["text"];
    if !formatted["entities"].is_null()
        && !formatted["entities"].as_array().is_some_and(Vec::is_empty)
    {
        return None; // Never replace a custom emoji or rewrite formatted text.
    }
    singleton(formatted["text"].as_str()?).map(str::to_owned)
}

fn singleton(text: &str) -> Option<&str> {
    let text = text.trim();
    if text.is_empty()
        || text.len() > 96
        || text.graphemes(true).count() != 1
        || text.contains('\u{fe0e}')
        || text
            .chars()
            .any(|ch| ('\u{1f3fb}'..='\u{1f3ff}').contains(&ch))
        || crate::presentation::emoji_size(text) == 0
    {
        // Skin tones require color replacement in the animation. Retain the
        // exact static sequence rather than showing a differently toned clip.
        return None;
    }
    Some(text)
}

#[cfg(target_os = "android")]
fn native_symbol(m: &Value) -> Option<&str> {
    let c = &m["content"];
    if c["@type"] != "messageAnimatedEmoji" || !playback::allowed(m) {
        return None;
    }
    let animated = &c["animated_emoji"];
    let sticker = &animated["sticker"];
    if animated["fitzpatrick_type"].as_u64().unwrap_or(0) != 0
        || sticker["@type"] != "sticker"
        || sticker["format"]["@type"] != "stickerFormatTgs"
        || sticker["full_type"]["@type"] != "stickerFullTypeRegular"
        || playback::sticker_download_limit(sticker, &sticker["sticker"]).is_none()
        || !sticker["sticker"]["id"].as_i64().is_some_and(|id| id > 0) {
        return None;
    }
    let text=singleton(c["emoji"].as_str()?)?;
    if sticker["emoji"].as_str().filter(|alt|!alt.is_empty()).is_some_and(|alt|key(alt)!=key(text)){
        return None;
    }
    Some(text)
}

#[cfg(target_os = "android")]
pub(super) fn native_tgs(m: &Value) -> bool {native_symbol(m).is_some()}
#[cfg(target_os = "android")]
pub(super) fn local_text(text:&str)->Option<String>{singleton(text).map(key)}
#[cfg(target_os = "android")]
pub(super) fn local_result(m:&Value)->Option<String>{
    native_symbol(m).map(key).or_else(||candidate(m).as_deref().map(key))
}

fn key(text: &str) -> String {
    // Emoji presentation selectors are aliases for deduplication, not a
    // reason to ignore joiners, keycaps, regional indicators or modifiers.
    text.replace('\u{fe0f}', "")
}

#[derive(Clone, Debug)]
struct Scope {
    open: u64,
    handle: i32,
    revision: u32,
    visible: Range<usize>,
    at: Instant,
}
impl Scope {
    fn valid(&self, inbox: &Inbox) -> bool {
        !inbox.history_dirty
            && inbox.history.confirmed
            && inbox.selected.is_some()
            && inbox.handles.resolve(self.handle) == inbox.selected
            && self.open == inbox.generation
            && self.revision == inbox.revision
            && self.visible.start < self.visible.end
            && self.visible.end <= inbox.messages.len()
    }
    fn same_chat(&self, that: &Self) -> bool {
        self.open == that.open && self.handle == that.handle
    }
    fn indices(&self) -> impl Iterator<Item = usize> {
        self.visible.clone().rev().take(MAX_VISIBLE)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Asset {
    id: i64,
    ratio: i32,
    #[cfg(target_os = "android")]
    regular_tgs: bool,
}

fn animation(response: &Value, requested: &str) -> Option<Asset> {
    if response["@type"] != "animatedEmoji"
        || response["fitzpatrick_type"].as_u64().unwrap_or(0) != 0
    {
        return None;
    }
    let sticker = &response["sticker"];
    if sticker["@type"] != "sticker"
        || sticker["full_type"]["@type"] == "stickerFullTypeCustomEmoji"
    {
        return None;
    }
    if let Some(alt) = sticker["emoji"].as_str().filter(|alt| !alt.is_empty()) {
        if key(alt) != key(requested) {
            return None;
        }
    }
    let original = &sticker["sticker"];
    playback::sticker_download_limit(sticker, original)?;
    let id = original["id"].as_i64().filter(|&id| id > 0)?;
    let w = sticker["width"]
        .as_u64()
        .filter(|&n| (1..=512).contains(&n))?;
    let h = sticker["height"]
        .as_u64()
        .filter(|&n| (1..=512).contains(&n))?;
    Some(Asset {
        id,
        ratio: ((w * 10000) / h).clamp(1, 1_000_000) as i32,
        #[cfg(target_os = "android")]
        regular_tgs: sticker["format"]["@type"] == "stickerFormatTgs"
            && sticker["full_type"]["@type"] == "stickerFullTypeRegular",
    })
}

struct Pending {
    serial: u64,
    account: i64,
    scope: Scope,
    exact: String,
    key: String,
    issued: Instant,
}

#[derive(Default)]
pub(super) struct Resolver {
    account: i64,
    serial: u64,
    scope: Option<Scope>,
    pending: Option<Pending>,
    // IDs and dimensions only; no pixels or animations survive in this cache.
    recent: VecDeque<(String, Option<Asset>)>,
    retry_at: Option<Instant>,
    issued_on: Option<(u64, u32, Instant)>,
}

impl Resolver {
    pub fn account(&mut self, account: i64) {
        if account != self.account {
            self.account = account;
            self.pending = None;
            self.scope = None;
            self.recent.clear();
            self.retry_at = None;
            self.issued_on = None;
            // Keep the serial monotonic so a reply from an old session cannot
            // match the next request, even if the account/chat handles repeat.
        }
    }

    pub fn report(&mut self, view: &Viewport, now: Instant) {
        self.scope = (self.account > 0 && view.emoji_scope && view.cover.valid()).then(|| Scope {
            open: view.open,
            handle: view.handle,
            revision: view.revision,
            visible: view.visible.clone(),
            at: now,
        });
    }

    fn cached(&mut self, k: &str) -> Option<Option<Asset>> {
        let i = self.recent.iter().position(|(key, _)| key == k)?;
        let item = self.recent.remove(i)?;
        let answer = item.1;
        self.recent.push_front(item);
        Some(answer)
    }

    pub fn poll(&mut self, inbox: &mut Inbox, now: Instant, fresh_report: bool) -> Option<Value> {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| now.saturating_duration_since(p.issued) >= REQUEST_TIMEOUT)
        {
            self.pending = None;
        }
        let scope = self.scope.as_ref()?.clone();
        if self.account <= 0 || !scope.valid(inbox) {
            return None;
        }
        let mut next = None;
        for i in scope.indices() {
            let m = &mut inbox.messages[i];
            if m.asset.0 != 0 || m.ephemeral || m.id <= 0 || Some(m.chat_id) != inbox.selected {
                continue;
            }
            let Some(exact) = &m.builtin_emoji else {
                continue;
            };
            let k = key(exact);
            match self.cached(&k) {
                Some(Some(asset)) => {
                    m.asset = (4, asset.id, 0);
                    m.media_ratio = asset.ratio;
                    m.sticker = true;
                    #[cfg(target_os = "android")]
                    { m.regular_tgs=asset.regular_tgs; }
                    // Invalidate only this media ticket. Never reserve a slot
                    // or turn the text into media before TDLib confirms it.
                    m.media_version = m.media_version.min(0).wrapping_sub(1);
                    inbox.history_dirty = true;
                }
                Some(None) => (),
                None if next.is_none() => next = Some((exact.clone(), k)),
                None => (),
            }
        }
        if !fresh_report
            || now.saturating_duration_since(scope.at) > MAX_SCOPE_AGE
            || inbox.history_dirty
            || self.pending.is_some()
            || self.issued_on == Some((scope.open, scope.revision, scope.at))
            || self.retry_at.is_some_and(|t| now < t)
        {
            return None;
        }
        let (exact, key) = next?;
        // Never start additional lookups on a stale foreground hint after
        // this viewport's response. A fresh UI report authorizes another.
        self.issued_on = Some((scope.open, scope.revision, scope.at));
        self.serial = self.serial.wrapping_add(1);
        let request = json!({"@type":"getAnimatedEmoji","emoji":exact,
            "@extra":{"builtin_emoji":self.serial,"open":scope.open,"revision":scope.revision}});
        self.pending = Some(Pending {
            serial: self.serial,
            account: self.account,
            scope,
            exact,
            key,
            issued: now,
        });
        Some(request)
    }

    pub fn complete(&mut self, inbox: &mut Inbox, v: &Value, now: Instant) {
        let serial = v["@extra"]["builtin_emoji"].as_u64();
        if !self
            .pending
            .as_ref()
            .is_some_and(|p| Some(p.serial) == serial)
        {
            return;
        }
        let pending = self.pending.take().unwrap();
        let Some(scope) = &self.scope else { return };
        if pending.account != self.account
            || !scope.valid(inbox)
            || now.saturating_duration_since(pending.issued) >= REQUEST_TIMEOUT
            || !scope.same_chat(&pending.scope)
            || v["@extra"]["open"].as_u64() != Some(pending.scope.open)
            || v["@extra"]["revision"].as_u64() != Some(u64::from(pending.scope.revision))
            || !scope.indices().any(|i| {
                let row = &inbox.messages[i];
                row.asset.0 == 0
                    && !row.ephemeral
                    && row.id > 0
                    && Some(row.chat_id) == inbox.selected
                    && row
                        .builtin_emoji
                        .as_deref()
                        .is_some_and(|value| key(value) == pending.key)
            })
        {
            return;
        }
        if v["@type"] != "animatedEmoji" && !(v["@type"] == "error" && v["code"] == 404) {
            // A transient disconnect must not turn a supported emoji into a
            // negative cache entry, or cause a busy loop.
            self.retry_at = Some(now + TRANSIENT_BACKOFF);
            return;
        }
        let result = animation(v, &pending.exact);
        if result.is_some() {
            inbox.originals.remember(&v["sticker"]["sticker"]);
        }
        self.recent.retain(|(key, _)| key != &pending.key);
        self.recent.push_front((pending.key, result));
        self.recent.truncate(MAX_RESOLVED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telegram::live::{message, planner::Coverage};
    use std::collections::HashMap;

    fn raw(text: &str, entities: Value) -> Value {
        json!({"chat_id":7,"id":2,"content":{
            "@type":"messageText","text":{"text":text,"entities":entities}}})
    }

    fn setup() -> (Inbox, Viewport, Resolver) {
        let mut inbox = Inbox::default();
        let handle = inbox.handles.insert(7);
        inbox.select(Some(7));
        inbox
            .messages
            .push(message(&raw("❤️", json!([])), 7, &HashMap::new()).unwrap());
        inbox.history.confirmed = true;
        inbox.history_dirty = false;
        inbox.revision = 3;
        let view = Viewport {
            handle,
            open: inbox.generation,
            revision: 3,
            visible: 0..1,
            emoji_scope: true,
            cover: Coverage {
                bottom: 80.,
                extent: 80.,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut resolver = Resolver::default();
        resolver.account(12);
        (inbox, view, resolver)
    }

    fn supported(request: &Value) -> Value {
        json!({"@type":"animatedEmoji","fitzpatrick_type":0,"@extra":request["@extra"],
            "sticker":{"@type":"sticker","emoji":"❤","width":512,"height":512,
                       "format":{"@type":"stickerFormatTgs"},"sticker":{"id":55,"expected_size":4096}}})
    }

    #[test]
    fn exact_single_grapheme_and_static_exceptions() {
        assert_eq!(candidate(&raw(" ❤️ ", json!([]))).as_deref(), Some("❤️"));
        for text in ["❤️❤️", "❤️ ok", "❤\u{fe0e}", "👍🏽", "1", ""] {
            assert_eq!(candidate(&raw(text, json!([]))), None, "{text}");
        }
        assert_eq!(
            candidate(&raw(
                "❤️",
                json!([{"type":{"@type":"textEntityTypeCustomEmoji"}}])
            )),
            None
        );
        let mut media = raw("❤️", json!([]));
        media["content"]["@type"] = json!("messageDocument");
        assert_eq!(candidate(&media), None);
    }

    #[test]
    fn resolves_only_confirmed_builtin_and_negative_caches_404() {
        let now = Instant::now();
        let (mut inbox, view, mut resolver) = setup();
        resolver.report(&view, now);
        assert!(resolver.poll(&mut inbox, now, false).is_none());
        let req = resolver.poll(&mut inbox, now, true).unwrap();
        assert_eq!(req["emoji"], "❤️");
        assert_eq!(inbox.messages[0].asset.0, 0);
        assert!(
            resolver.poll(&mut inbox, now, true).is_none(),
            "one in flight"
        );
        let mut wrong = supported(&req);
        wrong["sticker"]["emoji"] = json!("😂");
        assert_eq!(animation(&wrong, "❤️"), None);
        wrong = supported(&req);
        wrong["fitzpatrick_type"] = json!(2);
        assert_eq!(animation(&wrong, "❤️"), None);
        let v = supported(&req);
        resolver.complete(&mut inbox, &v, now);
        assert!(resolver.poll(&mut inbox, now, true).is_none());
        assert_eq!(inbox.messages[0].asset, (4, 55, 0));
        assert!(inbox.messages[0].sticker);

        let (mut inbox, view, mut resolver) = setup();
        resolver.report(&view, now);
        let req = resolver.poll(&mut inbox, now, true).unwrap();
        resolver.complete(
            &mut inbox,
            &json!({"@type":"error","code":404,"@extra":req["@extra"]}),
            now,
        );
        assert!(resolver.poll(&mut inbox, now, true).is_none());
        assert_eq!(resolver.recent.len(), 1);
        assert!(!inbox.messages[0].sticker);
    }

    #[test]
    fn rejects_hidden_stale_revision_and_account_change() {
        let now = Instant::now();
        let (mut inbox, mut view, mut resolver) = setup();
        view.emoji_scope = false;
        resolver.report(&view, now);
        assert!(resolver.poll(&mut inbox, now, true).is_none());
        view.emoji_scope = true;
        resolver.report(&view, now);
        let req = resolver.poll(&mut inbox, now, true).unwrap();
        inbox.revision += 1;
        resolver.complete(&mut inbox, &supported(&req), now);
        assert!(resolver.recent.is_empty());
        assert!(resolver.poll(&mut inbox, now, true).is_none());
        view.revision = inbox.revision;
        resolver.report(&view, now);
        let req = resolver.poll(&mut inbox, now, true).unwrap();
        resolver.account(83);
        resolver.complete(&mut inbox, &supported(&req), now);
        assert!(resolver.recent.is_empty());
        assert_eq!(inbox.messages[0].asset.0, 0);
        resolver.report(&view, now);
        assert!(resolver
            .poll(&mut inbox, now + Duration::from_secs(3), true)
            .is_none());
    }

    #[test]
    fn in_flight_answer_follows_current_visible_emoji_but_not_edited_or_expired_rows() {
        let now = Instant::now();
        let (mut inbox, view, mut resolver) = setup();
        resolver.report(&view, now);
        let slow = resolver.poll(&mut inbox, now, true).unwrap();
        let settled = now + Duration::from_secs(3);
        resolver.complete(&mut inbox, &supported(&slow), settled);
        assert!(resolver.poll(&mut inbox, settled, false).is_none());
        assert_eq!(
            inbox.messages[0].asset.1, 55,
            "a slow bounded reply still works on a stable viewport"
        );

        let (mut inbox, mut view, mut resolver) = setup();
        resolver.report(&view, now);
        let q = resolver.poll(&mut inbox, now, true).unwrap();
        inbox.revision += 1;
        view.revision = inbox.revision;
        resolver.report(&view, now + Duration::from_millis(300));
        resolver.complete(&mut inbox, &supported(&q), now + Duration::from_millis(350));
        assert!(resolver
            .poll(&mut inbox, now + Duration::from_millis(351), false)
            .is_none());
        assert_eq!(
            inbox.messages[0].asset.1, 55,
            "same precise emoji remains visible after a harmless patch"
        );

        let (mut inbox, mut view, mut resolver) = setup();
        resolver.report(&view, now);
        let q = resolver.poll(&mut inbox, now, true).unwrap();
        inbox.messages[0].builtin_emoji = Some("🔥".into());
        inbox.revision += 1;
        view.revision = inbox.revision;
        resolver.report(&view, now + Duration::from_millis(300));
        resolver.complete(&mut inbox, &supported(&q), now + Duration::from_millis(350));
        assert!(
            resolver.recent.is_empty(),
            "an edited visible cell is not the previous emoji"
        );

        let (mut inbox, view, mut resolver) = setup();
        resolver.report(&view, now);
        let old = resolver.poll(&mut inbox, now, true).unwrap();
        let retry = now + REQUEST_TIMEOUT + Duration::from_millis(10);
        resolver.report(&view, retry);
        let fresh = resolver
            .poll(&mut inbox, retry, true)
            .expect("an expired request cannot hold the only permit");
        assert_ne!(
            old["@extra"]["builtin_emoji"],
            fresh["@extra"]["builtin_emoji"]
        );
        resolver.complete(&mut inbox, &supported(&old), retry);
        assert!(resolver.recent.is_empty());
        resolver.complete(&mut inbox, &supported(&fresh), retry);
        assert!(resolver.poll(&mut inbox, retry, false).is_none());
        assert_eq!(inbox.messages[0].asset.1, 55);
    }
}
