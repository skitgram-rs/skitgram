use super::*;
use std::collections::VecDeque;

#[derive(Default, Clone, PartialEq)]
pub(super) struct Profile {
    pub first: String,
    pub last: String,
    pub username: String,
    pub bio: String,
    pub birth: String,
    pub phone: String,
    pub premium: Option<bool>,
}
impl Profile {
    fn edits(&self, p: &Self) -> Result<VecDeque<Value>, &'static str> {
        let mut jobs = VecDeque::new();
        if p.first.trim().is_empty() || p.first.chars().count() > 64 || p.last.chars().count() > 64
        {
            return Err("Проверьте имя и фамилию (до 64 символов).");
        }
        if self.username != p.username {
            if !p.username.is_empty()
                && (!(5..=32).contains(&p.username.len())
                    || !p
                        .username
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'_'))
            {
                return Err(
                    "Проверьте имя пользователя. Допустимы 5–32 латинские буквы, цифры и _.",
                );
            }
            jobs.push_back(json!({"@type":"setUsername","username":p.username}));
        }
        if self.birth != p.birth {
            let date = if p.birth.is_empty() {
                Value::Null
            } else {
                let bad = "Дата в формате ДД.ММ или ДД.ММ.ГГГГ";
                let mut fields = p.birth.split('.');
                let day = fields.next().ok_or(bad)?.parse::<u32>().map_err(|_| bad)?;
                let month = fields.next().ok_or(bad)?.parse::<u32>().map_err(|_| bad)?;
                let year = fields
                    .next()
                    .map(|y| y.parse::<i32>())
                    .transpose()
                    .map_err(|_| bad)?
                    .unwrap_or(0);
                if fields.next().is_some() || (year != 0 && !(1900..=2100).contains(&year)) {
                    return Err(bad);
                }
                let d = chrono::NaiveDate::from_ymd_opt(
                    if year == 0 { 2000 } else { year },
                    month,
                    day,
                )
                .ok_or(bad)?;
                if year != 0 && d > chrono::Local::now().date_naive() {
                    return Err(bad);
                }
                json!({"@type":"birthdate","day":day,"month":month,"year":year})
            };
            jobs.push_back(json!({"@type":"setBirthdate","birthdate":date}));
        }
        if self.bio != p.bio {
            let bio_limit = if self.premium == Some(true) { 140 } else { 70 };
            if p.bio.chars().count() > bio_limit {
                return Err("Сократите текст «О себе».");
            }
            jobs.push_back(json!({"@type":"setBio","bio":p.bio}));
        }
        if self.first != p.first || self.last != p.last {
            jobs.push_back(json!({"@type":"setName","first_name":p.first,"last_name":p.last}));
        }
        Ok(jobs)
    }
}
#[derive(Default)]
pub(super) struct AccountState {
    pub id: i64,
    profile: Profile,
    ready: bool,
    jobs: VecDeque<Value>,
    saving: bool,
    pub folders: Vec<i64>,
    pub alerts: HashMap<i32, Value>,
}
fn own_premium(v: &Value) -> Option<bool> {
    if v["@type"] != "user" || !v["id"].as_i64().is_some_and(|id| id > 0) {
        return None;
    }
    v["is_premium"].as_bool()
}
fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").into()
}
fn scope(i: i32) -> Value {
    json!({"@type":match i{0=>"notificationSettingsScopePrivateChats",1=>"notificationSettingsScopeGroupChats",_=>"notificationSettingsScopeChannelChats"}})
}
impl AccountState {
    pub fn read_alerts(&self, c: &Client) {
        for i in 0..3 {
            c.send(json!({"@type":"getScopeNotificationSettings","scope":scope(i),"@extra":{"alerts":i}}));
        }
    }
    pub fn toggle(&mut self, c: &Client, i: i32) {
        if let Some(mut prefs) = self.alerts.get(&i).cloned() {
            let mute = prefs["mute_for"].as_i64().unwrap_or(0) == 0;
            prefs["mute_for"] = json!(if mute { i32::MAX } else { 0 });
            c.send(json!({"@type":"setScopeNotificationSettings","scope":scope(i),"notification_settings":prefs,"@extra":{"toggle":i}}))
        }
    }
    pub fn save(&mut self, c: &Client, p: Profile, emit: &impl Fn(Update)) {
        if !self.ready || self.saving {
            emit(Update::Save(false, "Дождитесь загрузки профиля."));
            return;
        }
        match self.profile.edits(&p) {
            Ok(jobs) => {
                self.jobs = jobs;
                self.saving = true;
                self.advance(c, emit)
            }
            Err(e) => emit(Update::Save(false, e)),
        }
    }
    fn advance(&mut self, c: &Client, emit: &impl Fn(Update)) {
        if let Some(mut q) = self.jobs.pop_front() {
            q["@extra"] = json!("edit-profile");
            c.send(q)
        } else {
            self.saving = false;
            self.ready = false;
            emit(Update::Save(true, "Профиль сохранён"));
            c.send(json!({"@type":"getMe","@extra":"me"}))
        }
    }
    pub fn event(&mut self, c: &Client, v: &Value, emit: &impl Fn(Update)) -> bool {
        let extra = &v["@extra"];
        let failed = v["@type"] == "error";
        if extra == "edit-profile" {
            if failed
                && v["message"] != "USERNAME_NOT_MODIFIED"
                && v["message"] != "NAME_NOT_MODIFIED"
            {
                self.jobs.clear();
                self.saving = false;
                self.ready = false;
                let reason = match v["message"].as_str() {
                    Some("USERNAME_OCCUPIED") => "Это имя пользователя занято.",
                    Some("USERNAME_INVALID") => "Недопустимое имя пользователя.",
                    Some("ABOUT_TOO_LONG") => "Слишком длинное описание.",
                    _ if v["code"] == 429 => "Лимит изменений Telegram. Повторите позже.",
                    _ => "Не все изменения приняты. Проверьте профиль.",
                };
                emit(Update::Save(false, reason));
                c.send(json!({"@type":"getMe","@extra":"me"}))
            } else {
                self.advance(c, emit)
            }
            return true;
        }
        if extra == "me" && !failed {
            self.id = v["id"].as_i64().unwrap_or(0);
            let p = &mut self.profile;
            p.first = text(&v["first_name"]);
            p.last = text(&v["last_name"]);
            p.phone = text(&v["phone_number"]);
            p.premium = own_premium(v);
            p.username = text(&v["usernames"]["editable_username"]);
            c.send(json!({"@type":"getUserFullInfo","user_id":self.id,"@extra":"my-info"}));
        }
        if extra == "my-info" {
            if failed {
                emit(Update::Notice(
                    "Не удалось загрузить профиль. Попробуйте ещё раз.",
                ));
                return true;
            }
            let p = &mut self.profile;
            p.bio = text(&v["bio"]["text"]);
            let d = &v["birthdate"];
            let year = d["year"].as_i64().unwrap_or(0);
            p.birth = if d.is_object() {
                format!(
                    "{:02}.{:02}{}",
                    d["day"].as_i64().unwrap_or(0),
                    d["month"].as_i64().unwrap_or(0),
                    if year == 0 {
                        String::new()
                    } else {
                        format!(".{year}")
                    }
                )
            } else {
                String::new()
            };
            self.ready = true;
            emit(Update::Profile(p.clone()));
            return true;
        }
        if extra == "remove-key" {
            if failed {
                emit(Update::Notice("Не удалось снять защиту базы."))
            } else {
                emit(Update::Legacy(false));
                emit(Update::Notice("Фраза базы отключена"))
            }
            return true;
        }
        if let Some(i) = extra["alerts"].as_i64() {
            if !failed {
                let mut prefs = v.clone();
                prefs
                    .as_object_mut()
                    .unwrap()
                    .retain(|k, _| k != "@extra" && k != "@client_id");
                emit(Update::Alert(i as i32, prefs["mute_for"] == 0));
                self.alerts.insert(i as i32, prefs);
            }
            return true;
        }
        if let Some(i) = extra["toggle"].as_i64() {
            if failed {
                emit(Update::Notice("Telegram не изменил настройки уведомлений."))
            }
            c.send(json!({"@type":"getScopeNotificationSettings","scope":scope(i as i32),"@extra":{"alerts":i}}));
            return true;
        }
        if v["@type"] == "updateChatFolders" {
            self.folders.clear();
            let labels = v["chat_folders"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|f| {
                    self.folders.push(f["id"].as_i64().unwrap_or(0));
                    text(&f["name"]["text"]["text"])
                })
                .collect();
            emit(Update::Folders(labels,self.folders.clone()));
            return true;
        }
        false
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn premium_requires_a_real_boolean_on_an_own_user_response() {
        let mut user = json!({"@type": "user", "id": 42, "is_premium": true});
        assert_eq!(own_premium(&user), Some(true));
        user["is_premium"] = json!(false);
        assert_eq!(own_premium(&user), Some(false));
        user["is_premium"] = json!("false");
        assert_eq!(own_premium(&user), None);
        user.as_object_mut().unwrap().remove("is_premium");
        assert_eq!(own_premium(&user), None);
        assert_eq!(own_premium(&json!({"@type": "user", "id": 0, "is_premium": true})), None);
        assert_eq!(own_premium(&json!({"@type": "error", "id": 42, "is_premium": true})), None);
    }

    #[test]
    fn premium_bio_limits_stay_70_or_140_and_unknown_is_not_premium() {
        for (premium, max) in [(None, 70), (Some(false), 70), (Some(true), 140)] {
            let profile = Profile { first: "Fixture".into(), premium, ..Default::default() };
            let mut next = profile.clone();
            next.bio = "a".repeat(max);
            assert!(profile.edits(&next).is_ok());
            next.bio.push('a');
            assert!(profile.edits(&next).is_err());
        }
    }

    #[test]
    fn changes_only() {
        let p = Profile {
            first: "Тест".into(),
            ..Default::default()
        };
        assert!(p.edits(&p).unwrap().is_empty());
        let mut next = p.clone();
        next.bio = "О себе".into();
        next.birth = "29.02.2024".into();
        let jobs = p.edits(&next).unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0]["birthdate"]["day"], 29);
        next.birth = "29.02.2023".into();
        assert!(p.edits(&next).is_err());
        next.birth.clear();
        next.username = "invalid name".into();
        assert!(p.edits(&next).is_err());
    }
}
