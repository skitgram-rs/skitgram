use super::*;

#[derive(Default)]
pub(super) struct Presence {
    chat: i64,
    handle: i32,
    peer: i64,
    kind: String,
    channel: bool,
    online: Option<i64>,
    members: i64,
    status: Value,
    previous: String,
    typing: std::collections::BTreeMap<i64, Instant>,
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
pub(super) fn user_label(s: &Value, now: i64) -> String {
    match s["@type"].as_str().unwrap_or("") {
        "userStatusOnline" if s["expires"].as_i64().unwrap_or(0) > now => "в сети".into(),
        "userStatusRecently" => "был(а) недавно".into(),
        "userStatusLastWeek" => "был(а) на этой неделе".into(),
        "userStatusLastMonth" => "был(а) в этом месяце".into(),
        "userStatusOffline" => s["was_online"]
            .as_i64()
            .filter(|n| *n > 0)
            .and_then(|n| chrono::DateTime::from_timestamp(n, 0))
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("был(а) %d.%m в %H:%M")
                    .to_string()
            })
            .unwrap_or("не в сети".into()),
        _ => "не в сети".into(),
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
                self.online = v["online_member_count"].as_i64().filter(|n| *n > 0)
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
                self.members = group["member_count"].as_i64().unwrap_or(0)
            }
        }
    }
    fn label(&self, names: &HashMap<i64, String>) -> String {
        let private = self.kind == "chatTypePrivate";
        if private && self.peer == 777000 {
            return "служебные уведомления".into();
        }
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
        if private {
            if self.status["@type"] == "bot" {
                return "бот".into();
            }
            return user_label(&self.status, chrono::Utc::now().timestamp());
        }
        let mut line = if self.members > 0 {
            count(
                self.members,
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
        if s != self.previous {
            self.previous = s.clone();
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
        assert_eq!(p.label(&HashMap::new()), "служебные уведомления");
    }
    #[test]
    fn expiry() {
        let v = json!({"@type":"userStatusOnline","expires":10});
        assert_eq!(user_label(&v, 9), "в сети");
        assert_eq!(user_label(&v, 10), "не в сети");
    }
    #[test]
    fn group_summary() {
        let mut p = Presence {
            members: 112,
            online: Some(4),
            ..Default::default()
        };
        let names = HashMap::from([(1, "Ира К".to_string())]);
        assert_eq!(p.label(&names), "112 участников, 4 в сети");
        p.typing.insert(1, Instant::now());
        assert_eq!(p.label(&names), "Ира печатает…");
        for id in 2..4 {
            p.typing.insert(id, Instant::now());
        }
        assert_eq!(p.label(&names), "3 человека печатают…");
    }
}
