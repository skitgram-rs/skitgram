use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Subtitle {
    Raw(String),
    Private(PrivatePresence),
    GroupOrChannel {
        channel: bool,
        members: Option<i32>,
        online: Option<i32>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PrivatePresence {
    Online,
    Recently,
    WithinWeek,
    WithinMonth,
    LastSeen { day_month: String, local_time: String },
    Offline,
    Bot,
    Service,
}

#[derive(Default)]
pub(super) struct Presence {
    chat: i64,
    handle: i32,
    peer: i64,
    kind: String,
    channel: bool,
    online: Option<i32>,
    members: Option<i32>,
    status: Value,
    previous: Option<Subtitle>,
    typing: std::collections::BTreeMap<i64, Instant>,
}
// TDLib reserves zero for unknown online counts and supergroup member counts,
// but an explicit zero on basicGroup.member_count is a count.
pub(super) fn known_count(value: &Value, zero_known: bool) -> Option<i32> {
    value
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .filter(|&n| n > 0 || (zero_known && n == 0))
}

fn count(n: i64, forms: [&str; 3]) -> String {
    let i = if (11..=14).contains(&(n % 100)) {
        2
    } else {
        match n % 10 {
            1 => 0,
            2..=4 => 1,
            _ => 2,
        }
    };
    format!("{n} {}", forms[i])
}
fn user_presence(
    s: &Value,
    now: i64,
    format_local: impl FnOnce(chrono::DateTime<chrono::Utc>) -> (String, String),
) -> PrivatePresence {
    match s["@type"].as_str().unwrap_or("") {
        "userStatusOnline" if s["expires"].as_i64().unwrap_or(0) > now => PrivatePresence::Online,
        "userStatusRecently" => PrivatePresence::Recently,
        "userStatusLastWeek" => PrivatePresence::WithinWeek,
        "userStatusLastMonth" => PrivatePresence::WithinMonth,
        "userStatusOffline" => s["was_online"]
            .as_i64()
            .filter(|n| *n > 0)
            .and_then(|n| chrono::DateTime::from_timestamp(n, 0))
            .map(|t| {
                let (day_month, local_time) = format_local(t);
                PrivatePresence::LastSeen { day_month, local_time }
            })
            .unwrap_or(PrivatePresence::Offline),
        _ => PrivatePresence::Offline,
    }
}

fn last_seen_parts<Tz: chrono::TimeZone>(local: chrono::DateTime<Tz>) -> (String, String)
where
    Tz::Offset: std::fmt::Display,
{
    // Keep comparisons at the same displayed precision as the old string.
    (local.format("%d.%m").to_string(), local.format("%H:%M").to_string())
}

pub(super) fn local_user_presence(s: &Value, now: i64) -> PrivatePresence {
    user_presence(s, now, |t| last_seen_parts(t.with_timezone(&chrono::Local)))
}

// The gallery fallback still consumes the legacy Russian string.
pub(super) fn user_label(s: &Value, now: i64) -> String {
    match local_user_presence(s, now) {
        PrivatePresence::Online => "в сети".into(),
        PrivatePresence::Recently => "был(а) недавно".into(),
        PrivatePresence::WithinWeek => "был(а) на этой неделе".into(),
        PrivatePresence::WithinMonth => "был(а) в этом месяце".into(),
        PrivatePresence::LastSeen { day_month, local_time } => format!("был(а) {day_month} в {local_time}"),
        PrivatePresence::Offline | PrivatePresence::Bot | PrivatePresence::Service => "не в сети".into(),
    }
}
impl Presence {
    pub fn open(&mut self, c: &Client, id: i64, h: i32) {
        *self = Self {
            chat: id,
            handle: h,
            ..Default::default()
        };
        c.send(json!({"@type":"getChat","chat_id":id,"@extra":{"status":h}}));
    }
    pub fn event(&mut self, c: &Client, v: &Value) {
        if self.handle == 0 {
            return;
        }
        let t = v["@type"].as_str().unwrap_or("");
        let reply = v["@extra"]["status"] == self.handle;
        if reply && t == "chat" {
            let ty = &v["type"];
            self.kind = ty["@type"].as_str().unwrap_or("").into();
            self.channel = ty["is_channel"] == true;
            let (field, request) = match self.kind.as_str() {
                "chatTypePrivate" => ("user_id", "getUser"),
                "chatTypeBasicGroup" => ("basic_group_id", "getBasicGroup"),
                "chatTypeSupergroup" => ("supergroup_id", "getSupergroup"),
                _ => return,
            };
            self.peer = ty[field].as_i64().unwrap_or(0);
            let mut q = json!({"@type":request,"@extra":{"status":self.handle}});
            q[field] = json!(self.peer);
            c.send(q);
        }
        if v["chat_id"] == self.chat {
            if t == "updateChatOnlineMemberCount" {
                self.online = known_count(&v["online_member_count"], false)
            }
            if t == "updateChatAction" {
                if let Some(uid) = v["sender_id"]["user_id"].as_i64() {
                    if v["action"]["@type"] == "chatActionTyping" {
                        self.typing.insert(uid, Instant::now());
                    } else {
                        self.typing.remove(&uid);
                    }
                }
            }
        }
        if self.peer == 0 {
            return;
        }
        if self.kind == "chatTypePrivate" {
            if t == "updateUserStatus" && v["user_id"] == self.peer && self.status["@type"] != "bot"
            {
                self.status = v["status"].clone()
            }
            let user = if t == "updateUser" {
                &v["user"]
            } else if reply && t == "user" {
                v
            } else {
                return;
            };
            if user["id"] == self.peer {
                self.status = if user["type"]["@type"] == "userTypeBot" {
                    json!({"@type":"bot"})
                } else {
                    user["status"].clone()
                }
            }
        } else {
            let group = match (self.kind.as_str(), t) {
                ("chatTypeBasicGroup", "updateBasicGroup") => &v["basic_group"],
                ("chatTypeSupergroup", "updateSupergroup") => &v["supergroup"],
                (_, "basicGroup" | "supergroup") if reply => v,
                _ => return,
            };
            if group["id"] == self.peer {
                self.members = known_count(
                    &group["member_count"],
                    self.kind == "chatTypeBasicGroup",
                )
            }
        }
    }
    fn raw_label(&self, names: &HashMap<i64, String>) -> String {
        let private = self.kind == "chatTypePrivate";
        if !self.typing.is_empty() {
            if private {
                return "печатает…".into();
            }
            let n = self.typing.len();
            if n > 2 {
                return count(
                    n as i64,
                    [
                        "человек печатает…",
                        "человека печатают…",
                        "человек печатают…",
                    ],
                );
            }
            let who = self
                .typing
                .keys()
                .filter_map(|id| names.get(id)?.split_whitespace().next())
                .collect::<Vec<_>>();
            if who.len() == n {
                return format!(
                    "{} {}",
                    who.join(" и "),
                    if n == 1 {
                        "печатает…"
                    } else {
                        "печатают…"
                    }
                );
            }
            return if n == 1 {
                "печатает…"
            } else {
                "печатают…"
            }
            .into();
        }
        let mut line = if let Some(members) = self.members.filter(|&n| n > 0) {
            count(
                i64::from(members),
                if self.channel {
                    ["подписчик", "подписчика", "подписчиков"]
                } else {
                    ["участник", "участника", "участников"]
                },
            )
        } else if self.channel {
            "канал".into()
        } else {
            "группа".into()
        };
        if let Some(n) = self.online {
            line.push_str(&format!(", {n} в сети"))
        }
        line
    }
    fn label(&self, names: &HashMap<i64, String>) -> Subtitle {
        self.label_with(names, |s| local_user_presence(s, chrono::Utc::now().timestamp()))
    }

    fn label_with(
        &self,
        names: &HashMap<i64, String>,
        private_status: impl FnOnce(&Value) -> PrivatePresence,
    ) -> Subtitle {
        if self.kind == "chatTypePrivate" {
            if self.peer == 777000 {
                return Subtitle::Private(PrivatePresence::Service);
            }
            if self.typing.is_empty() {
                let status = if self.status["@type"] == "bot" {
                    PrivatePresence::Bot
                } else {
                    private_status(&self.status)
                };
                return Subtitle::Private(status);
            }
        }
        if self.typing.is_empty()
            && matches!(self.kind.as_str(), "chatTypeBasicGroup" | "chatTypeSupergroup")
        {
            Subtitle::GroupOrChannel {
                channel: self.channel,
                members: self.members,
                online: self.online,
            }
        } else {
            Subtitle::Raw(self.raw_label(names))
        }
    }

    pub fn typing(&self) -> bool {
        !self.typing.is_empty()
    }
    pub fn tick(&mut self, inbox: &mut Inbox, emit: &impl Fn(Update)) {
        if self.handle == 0 || self.kind.is_empty() {
            return;
        }
        self.typing
            .retain(|_, at| at.elapsed() < Duration::from_secs(6));
        let s = self.label(&inbox.names);
        if self.previous.as_ref() != Some(&s) {
            self.previous = Some(s.clone());
            let group = !self.channel
                && matches!(
                    self.kind.as_str(),
                    "chatTypeBasicGroup" | "chatTypeSupergroup"
                );
            emit(Update::Status(self.handle, s, group));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_title() {
        let p = Presence {
            kind: "chatTypePrivate".into(),
            peer: 777000,
            ..Default::default()
        };
        assert_eq!(
            p.label(&HashMap::new()),
            Subtitle::Private(PrivatePresence::Service)
        );
    }
    #[test]
    fn expiry() {
        let v = json!({"@type":"userStatusOnline","expires":10});
        assert_eq!(user_label(&v, 9), "в сети");
        assert_eq!(user_label(&v, 10), "не в сети");
    }
    #[test]
    fn private_privacy_buckets_and_expiry() {
        let no_date = |_| panic!("only an explicit valid last-seen timestamp may become a date");
        for (kind, expected) in [
            ("userStatusRecently", PrivatePresence::Recently),
            ("userStatusLastWeek", PrivatePresence::WithinWeek),
            ("userStatusLastMonth", PrivatePresence::WithinMonth),
            ("userStatusEmpty", PrivatePresence::Offline),
            ("userStatusUnknown", PrivatePresence::Offline),
        ] {
            let v = json!({"@type":kind,"was_online":1709165220_i64,"by_my_privacy_settings":true});
            assert_eq!(user_presence(&v, 10, no_date), expected);
        }
        for expires in [Value::Null, json!(9), json!(10), json!("11")] {
            let v = json!({"@type":"userStatusOnline","expires":expires});
            assert_eq!(user_presence(&v, 10, no_date), PrivatePresence::Offline);
        }
        let online = json!({"@type":"userStatusOnline","expires":11});
        assert_eq!(user_presence(&online, 10, no_date), PrivatePresence::Online);
        for was_online in [Value::Null, json!(-1), json!(0), json!(i64::MAX), json!("42")] {
            let v = json!({"@type":"userStatusOffline","was_online":was_online});
            assert_eq!(user_presence(&v, 10, no_date), PrivatePresence::Offline);
        }
    }

    #[test]
    fn private_last_seen_keeps_displayed_minute() {
        let zone = chrono::FixedOffset::east_opt(3 * 3600).unwrap();
        let format = |t: chrono::DateTime<chrono::Utc>| last_seen_parts(t.with_timezone(&zone));
        let seen = |t| json!({"@type":"userStatusOffline","was_online":t});
        let first = 1709165220_i64; // 2024-02-29 00:07:00 UTC
        let label = user_presence(&seen(first), 0, format);
        assert_eq!(label, PrivatePresence::LastSeen {
            day_month: "29.02".into(),
            local_time: "03:07".into(),
        });
        assert_eq!(user_presence(&seen(first + 59), 0, format), label);
        assert_ne!(user_presence(&seen(first + 60), 0, format), label);
    }

    #[test]
    fn private_service_and_bot_keep_typing_precedence() {
        let mut p = Presence {
            kind: "chatTypePrivate".into(),
            peer: 777000,
            status: json!({"@type":"bot"}),
            ..Default::default()
        };
        let names = HashMap::from([(1, "Opaque Name".to_string())]);
        let no_status = |_: &Value| panic!("service, bot and typing bypass the raw user status");
        p.typing.insert(1, Instant::now());
        assert_eq!(p.label_with(&names, no_status), Subtitle::Private(PrivatePresence::Service));
        p.peer = 1;
        assert_eq!(p.label_with(&names, no_status), Subtitle::Raw("печатает…".into()));
        p.typing.clear();
        assert_eq!(p.label_with(&names, no_status), Subtitle::Private(PrivatePresence::Bot));
    }

    #[test]
    fn unknown_and_zero_counts() {
        for value in [Value::Null, json!(-1), json!(i64::from(i32::MAX) + 1), json!("8"), json!(1.5)] {
            assert_eq!(known_count(&value, true), None);
            assert_eq!(known_count(&value, false), None);
        }
        assert_eq!(known_count(&json!(0), true), Some(0));
        assert_eq!(known_count(&json!(0), false), None);
        assert_eq!(known_count(&json!(7), false), Some(7));
        assert_eq!(known_count(&json!(i32::MAX), true), Some(i32::MAX));
    }

    #[test]
    fn group_unknown_with_online_and_known_zero() {
        let mut p = Presence {
            kind: "chatTypeBasicGroup".into(),
            online: known_count(&json!(4), false),
            ..Default::default()
        };
        let names = HashMap::new();
        assert_eq!(
            p.label(&names),
            Subtitle::GroupOrChannel { channel: false, members: None, online: Some(4) }
        );
        p.members = known_count(&json!(0), true);
        p.online = known_count(&json!(0), false);
        assert_eq!(
            p.label(&names),
            Subtitle::GroupOrChannel { channel: false, members: Some(0), online: None }
        );
        p.kind = "chatTypeSupergroup".into();
        p.channel = true;
        p.members = known_count(&json!(0), false);
        assert_eq!(
            p.label(&names),
            Subtitle::GroupOrChannel { channel: true, members: None, online: None }
        );
    }

    #[test]
    fn group_summary_yields_to_typing() {
        let mut p = Presence {
            kind: "chatTypeBasicGroup".into(),
            members: Some(112),
            online: Some(4),
            ..Default::default()
        };
        let names = HashMap::from([(1, "Ира К".to_string()), (2, "Боб".to_string())]);
        let summary = Subtitle::GroupOrChannel { channel: false, members: Some(112), online: Some(4) };
        assert_eq!(p.label(&names), summary);
        p.typing.insert(1, Instant::now());
        assert_eq!(p.label(&names), Subtitle::Raw("Ира печатает…".into()));
        p.typing.insert(2, Instant::now());
        assert_eq!(p.label(&names), Subtitle::Raw("Ира и Боб печатают…".into()));
        p.typing.insert(3, Instant::now());
        assert_eq!(p.label(&names), Subtitle::Raw("3 человека печатают…".into()));
        p.typing.clear();
        assert_eq!(p.label(&names), summary);
    }
}
