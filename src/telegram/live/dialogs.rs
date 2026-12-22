//! The backend owns the authoritative order. Deltas are ordered on the same
//! UI pipe as the initial snapshot and never reused across list generations.
use super::*;
type Row = (i32, ChatSummary, Meta);

pub(super) struct Patch {
    pub order: Option<Vec<i32>>,
    pub changes: Vec<Row>,
    pub unread: u64,
}

#[cfg(feature = "history-lab")]
impl From<Vec<Row>> for Patch {
    fn from(changes: Vec<Row>) -> Self {
        Self {
            order: Some(changes.iter().map(|r| r.0).collect()),
            unread: changes.iter().map(|r| u64::from(r.1.unread_count)).sum(),
            changes,
        }
    }
}

#[derive(Default)]
pub(super) struct Sent {
    context: Option<(i32, u64, i64, chrono::NaiveDate)>,
    order: Vec<i32>,
    rows: HashMap<i32, (ChatSummary, Meta)>,
}

impl Inbox {
    pub(super) fn dialog_patch(&mut self) -> Option<Patch> {
        let list = self.list_id;
        let sent = &mut self.dialogs;
        // A date rollover changes labels even if the underlying times did not.
        let context = (
            self.list_index,
            self.list_open,
            self.own_user,
            chrono::Local::now().date_naive(),
        );
        let reset = sent.context.replace(context) != Some(context);
        if reset {
            sent.rows.clear()
        }
        let mut order = Vec::with_capacity(self.order.len());
        let mut changes = vec![];
        let mut unread = 0;
        for &id in &self.order {
            let Some(chat) = self.chats.get(&id) else {
                continue;
            };
            let h = self.handles.insert(id);
            order.push(h);
            unread += u64::from(chat.unread_count);
            let m = self.meta.entry(id).or_default();
            m.pinned = self.pinned_in.get(&id).is_some_and(|pins| pins.contains(&list));
            m.online = m.peer != 0
                && m.peer != 777000
                && m.peer != self.own_user
                && !self.bots.contains(&m.peer)
                && self.online_until.contains_key(&m.peer);
            m.typing.clear();
            if let Some(users) = self.composing.get(&id).filter(|u| !u.is_empty()) {
                if m.peer != 0 {
                    m.typing.push_str("печатает…")
                } else if m.subtitle == "группа" {
                    if users.len() == 1 {
                        let name = users
                            .keys()
                            .next()
                            .and_then(|u| self.names.get(u))
                            .map(String::as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Участник");
                        m.typing.push_str(name);
                        m.typing.push_str(" печатает…");
                    } else {
                        m.typing = format!("{} печатают…", users.len())
                    }
                }
            }
            m.author.clear();
            if m.author_id != 0 {
                let name = self
                    .names
                    .get(&m.author_id)
                    .or_else(|| self.chats.get(&m.author_id).map(|a| &a.title))
                    .map(String::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Участник");
                m.author.push_str(name);
            }
            if sent
                .rows
                .get(&h)
                .is_some_and(|(prev, meta)| prev == chat && meta == m)
            {
                continue;
            }
            sent.rows.insert(h, (chat.clone(), m.clone()));
            changes.push((h, chat.clone(), m.clone()));
        }
        let order = (reset || sent.order != order).then(|| {
            let keep = order
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>();
            sent.rows.retain(|h, _| keep.contains(h));
            sent.order.clone_from(&order);
            order
        });
        (order.is_some() || !changes.is_empty()).then_some(Patch {
            order,
            changes,
            unread,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_change_moves_drops_and_reopens() {
        let mut i = Inbox::default();
        for id in 1..=500 {
            i.order.push(id);
            i.chats.insert(
                id,
                ChatSummary {
                    id,
                    title: id.to_string(),
                    last_message: None,
                    unread_count: 0,
                    is_muted: false,
                },
            );
        }
        let first = i.dialog_patch().unwrap();
        assert_eq!(first.changes.len(), 500);
        assert!(i.dialog_patch().is_none());
        i.chats.get_mut(&257).unwrap().unread_count = 2;
        let delta = i.dialog_patch().unwrap();
        assert_eq!((delta.changes.len(), delta.unread), (1, 2));
        assert!(delta.order.is_none());
        i.order.reverse();
        assert!(i.dialog_patch().unwrap().changes.is_empty());
        i.order.retain(|n| *n != 257);
        let removed = i.dialog_patch().unwrap();
        assert_eq!(removed.unread, 0);
        assert_eq!(i.dialogs.rows.len(), 499);
        i.order.push(257);
        assert_eq!(i.dialog_patch().unwrap().changes.len(), 1);
        i.list_open += 1;
        assert_eq!(i.dialog_patch().unwrap().changes.len(), 500);
    }
}
