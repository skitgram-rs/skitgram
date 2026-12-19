//! Read-only account privacy summary for TDLib 1.8.61. Never forwards identities.
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const EXTRA: &str = "skitgram_privacy";
const TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Visibility {
    Everyone,
    Contacts,
    Nobody,
    Special,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Read<T> {
    #[default]
    Idle,
    Loading,
    Known(T),
    Unknown,
    Failed,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub phone: Read<Visibility>,
    pub inactivity_days: Read<i32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    AllowAll,
    RestrictAll,
    AllowContacts,
    Conditional,
}

fn rule(value: &Value) -> Option<Rule> {
    fn has_ids(value: &Value, key: &str) -> bool {
        value[key].as_array().is_some_and(|ids| ids.iter().all(Value::is_i64))
    }
    Some(match value["@type"].as_str()? {
        "userPrivacySettingRuleAllowAll" => Rule::AllowAll,
        "userPrivacySettingRuleRestrictAll" => Rule::RestrictAll,
        "userPrivacySettingRuleAllowContacts" => Rule::AllowContacts,
        "userPrivacySettingRuleAllowBots" | "userPrivacySettingRuleRestrictBots"
        | "userPrivacySettingRuleRestrictContacts" => Rule::Conditional,
        "userPrivacySettingRuleAllowUsers" | "userPrivacySettingRuleRestrictUsers"
            if has_ids(value, "user_ids") => Rule::Conditional,
        "userPrivacySettingRuleAllowChatMembers" | "userPrivacySettingRuleRestrictChatMembers"
            if has_ids(value, "chat_ids") => Rule::Conditional,
        // The Premium rule in this pinned schema is only defined for chat invites.
        _ => return None,
    })
}

fn visibility(value: &Value) -> Option<Visibility> {
    if value["@type"] != "userPrivacySettingRules" {
        return None;
    }
    let rules = value["rules"].as_array()?;
    // First match wins, no match is denied. Validate all tags, even unreachable
    // ones; future/unsupported constructors must not be presented as known policy.
    let mut parsed = rules.iter().map(rule);
    let first = match parsed.next() {
        Some(entry) => Some(entry?),
        None => None,
    };
    let second = match parsed.next() {
        Some(entry) => Some(entry?),
        None => None,
    };
    if !parsed.all(|entry| entry.is_some()) {
        return None;
    }
    Some(match (first, second) {
        (None | Some(Rule::RestrictAll), _) => Visibility::Nobody,
        (Some(Rule::AllowAll), _) => Visibility::Everyone,
        (Some(Rule::AllowContacts), None | Some(Rule::RestrictAll)) => Visibility::Contacts,
        _ => Visibility::Special,
    })
}

fn inactivity_days(value: &Value) -> Option<i32> {
    if value["@type"] != "accountTtl" {
        return None;
    }
    let days = value["days"].as_i64()?;
    (30..=730).contains(&days).then_some(days as i32)
}

struct Pending {
    id: u64,
    deadline: Instant,
    view: Snapshot,
}

#[derive(Default)]
pub(super) struct Requests {
    sequence: u64,
    pending: Option<Pending>,
}

pub(super) fn owns(value: &Value) -> bool {
    value["@extra"].get(EXTRA).is_some()
}

impl Requests {
    pub fn begin(&mut self, now: Instant) -> Option<(Snapshot, [Value; 2])> {
        if self.pending.is_some() {
            return None;
        }
        let id = self.sequence.checked_add(1)?;
        self.sequence = id;
        let view = Snapshot { phone: Read::Loading, inactivity_days: Read::Loading };
        self.pending = Some(Pending { id, deadline: now + TIMEOUT, view });
        Some((view, [
            json!({"@type": "getUserPrivacySettingRules",
                "setting": {"@type": "userPrivacySettingShowPhoneNumber"},
                "@extra": {(EXTRA): id, "field": "phone"}}),
            json!({"@type": "getAccountTtl", "@extra": {(EXTRA): id, "field": "inactivity"}}),
        ]))
    }

    pub fn invalidate(&mut self) {
        self.pending = None;
    }

    pub fn expire(&mut self, now: Instant) -> Option<Snapshot> {
        if !self.pending.as_ref().is_some_and(|p| now >= p.deadline) {
            return None;
        }
        let mut view = self.pending.take()?.view;
        if view.phone == Read::Loading {
            view.phone = Read::Failed;
        }
        if view.inactivity_days == Read::Loading {
            view.inactivity_days = Read::Failed;
        }
        Some(view)
    }

    pub fn reply(&mut self, value: &Value, now: Instant) -> Option<Snapshot> {
        fn state<T>(response: &Value, parse: impl FnOnce(&Value) -> Option<T>) -> Read<T> {
            if response["@type"] == "error" {
                Read::Failed
            } else {
                parse(response).map_or(Read::Unknown, Read::Known)
            }
        }
        let extra = &value["@extra"];
        let pending = self.pending.as_mut()?;
        if extra[EXTRA].as_u64() != Some(pending.id) {
            return None;
        }
        if now >= pending.deadline {
            return self.expire(now);
        }
        let current = &mut pending.view;
        match extra["field"].as_str()? {
            "phone" if current.phone == Read::Loading => current.phone = state(value, visibility),
            "inactivity" if current.inactivity_days == Read::Loading =>
                current.inactivity_days = state(value, inactivity_days),
            _ => return None,
        }
        let next = *current;
        if next.phone != Read::Loading && next.inactivity_days != Read::Loading {
            self.invalidate();
        }
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(items: Value) -> Value {
        json!({"@type":"userPrivacySettingRules","rules":items})
    }

    #[test]
    fn exact_simple_visibility_first_match_and_known_complex_rules() {
        let any = json!({"@type":"userPrivacySettingRuleAllowAll"});
        let deny = json!({"@type":"userPrivacySettingRuleRestrictAll"});
        let contacts = json!({"@type":"userPrivacySettingRuleAllowContacts"});
        let exception = json!({"@type":"userPrivacySettingRuleRestrictUsers","user_ids":[17]});
        assert_eq!(visibility(&rules(json!([]))), Some(Visibility::Nobody));
        assert_eq!(visibility(&rules(json!([deny, any]))), Some(Visibility::Nobody));
        assert_eq!(visibility(&rules(json!([contacts, deny, any]))), Some(Visibility::Contacts));
        assert_eq!(visibility(&rules(json!([any, exception]))), Some(Visibility::Everyone));
        assert_eq!(visibility(&rules(json!([exception, any]))), Some(Visibility::Special));
        assert_eq!(visibility(&rules(json!([contacts]))), Some(Visibility::Contacts));
    }

    #[test]
    fn wrong_missing_or_future_rules_are_unknown_and_inactivity_is_bounded() {
        for server_value in [
            json!({"@type":"else","rules":[]}),
            rules(Value::Null),
            rules(json!([{"@type":"userPrivacySettingRuleNew"}])),
            rules(json!([{"@type":"userPrivacySettingRuleAllowPremiumUsers"}])),
            rules(json!([{"@type":"userPrivacySettingRuleAllowUsers","user_ids":12}])),
        ] {
            assert_eq!(visibility(&server_value), None);
        }
        for days in [30, 180, 730] {
            assert_eq!(inactivity_days(&json!({"@type":"accountTtl","days":days})), Some(days));
        }
        for days in [-1, 0, 29, 731] {
            assert_eq!(inactivity_days(&json!({"@type":"accountTtl","days":days})), None);
        }
        assert_eq!(inactivity_days(&json!({"@type":"accountTtl","days":"90"})), None);
        assert_eq!(inactivity_days(&json!({"@type":"messageAutoDeleteTime","days":90})), None);
    }

    #[test]
    fn collects_independent_out_of_order_reads_and_ignores_duplicates() {
        let now = Instant::now();
        let mut req = Requests::default();
        let (loading, [phone, ttl]) = req.begin(now).unwrap();
        assert_eq!(loading, Snapshot {phone:Read::Loading,inactivity_days:Read::Loading});
        assert!(req.begin(now).is_none());
        assert_eq!(phone["@type"], "getUserPrivacySettingRules");
        assert_eq!(phone["setting"]["@type"], "userPrivacySettingShowPhoneNumber");
        assert_eq!(ttl["@type"], "getAccountTtl");
        let ttl = json!({"@type":"accountTtl","days":180,"@extra":ttl["@extra"]});
        let phone = json!({"@type":"userPrivacySettingRules","rules":[],"@extra":phone["@extra"]});
        assert!(owns(&ttl) && owns(&phone));
        assert_eq!(req.reply(&ttl, now), Some(Snapshot {phone:Read::Loading,inactivity_days:Read::Known(180)}));
        assert!(req.reply(&ttl, now).is_none());
        assert_eq!(req.reply(&phone, now), Some(Snapshot {phone:Read::Known(Visibility::Nobody),inactivity_days:Read::Known(180)}));
        assert!(req.reply(&phone, now).is_none());
    }

    #[test]
    fn timeout_and_account_reset_discard_previous_values_and_late_fields() {
        let now = Instant::now();
        let mut req = Requests::default();
        let (_, [last_phone, old_ttl]) = req.begin(now).unwrap();
        let reply = json!({"@type":"userPrivacySettingRules","rules":[],"@extra":last_phone["@extra"]});
        req.reply(&reply, now).unwrap();
        assert_eq!(req.expire(now + TIMEOUT), Some(Snapshot {phone:Read::Known(Visibility::Nobody),inactivity_days:Read::Failed}));
        assert_eq!(req.expire(now + TIMEOUT), None);
        let (loading, [request, _]) = req.begin(now + TIMEOUT).unwrap();
        assert_eq!(loading.phone, Read::Loading);
        let late = json!({"@type":"accountTtl","days":180,"@extra":old_ttl["@extra"]});
        assert_eq!(req.reply(&late, now + TIMEOUT), None);
        assert_eq!(req.reply(&json!({"@type":"error","@extra":request["@extra"]}), now + TIMEOUT).unwrap().phone, Read::Failed);
        req.invalidate();
        assert_eq!(req.reply(&reply, now + TIMEOUT), None);
        let (_, [phone, ttl]) = req.begin(now + TIMEOUT).unwrap();
        let unknown = json!({"@type":"userPrivacySettingRules","@extra":phone["@extra"]});
        assert_eq!(req.reply(&unknown, now + TIMEOUT).unwrap().phone, Read::Unknown);
        let invalid = json!({"@type":"accountTtl","days":0,"@extra":ttl["@extra"]});
        assert_eq!(req.reply(&invalid, now + TIMEOUT).unwrap().inactivity_days, Read::Unknown);
    }
}
