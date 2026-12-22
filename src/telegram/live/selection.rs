use super::*;

fn reply_author(outgoing: bool, sender: &slint::SharedString) -> crate::ReplyAuthor {
    use crate::{ReplyAuthor, ReplyAuthorKind};
    if outgoing {
        return ReplyAuthor { kind: ReplyAuthorKind::Own, ..Default::default() };
    }
    if sender.as_str().trim().is_empty() {
        return ReplyAuthor::default();
    }
    ReplyAuthor { kind: ReplyAuthorKind::Named, name: sender.clone() }
}

// An unrelated history patch can arrive between a tap, TDLib's ok, and
// updateMessageInteractionInfo. Keep the latest intent per message/emoji
// until both the reply and the matching authoritative count have arrived.
pub(super) struct Pending {
    pub(super) id: i64,
    pub(super) open: u64,
    token: u64,
    emoji: String,
    chosen: bool,
    accepted: bool,
}

fn same_emoji(a: &str, b: &str) -> bool {
    a.trim_end_matches('\u{fe0f}') == b.trim_end_matches('\u{fe0f}')
}

impl Pending {
    // Change the local account's contribution at most once, retaining other
    // people's concurrent reactions. Return true if a correction was needed.
    fn apply(&self, counts: &mut Vec<crate::ReactionCount>) -> bool {
        if let Some(i) = counts.iter().position(|r| same_emoji(&r.emoji, &self.emoji)) {
            let r = &mut counts[i];
            if r.chosen == self.chosen {
                return false;
            }
            r.chosen = self.chosen;
            r.total = r.total.saturating_add(if self.chosen { 1 } else { -1 });
            if r.total <= 0 {
                counts.remove(i);
            }
        } else if self.chosen {
            counts.push(crate::ReactionCount {
                emoji: self.emoji.as_str().into(),
                total: 1,
                chosen: true,
            });
        } else {
            return false;
        }
        true
    }

    fn enqueue(self, queue: &mut Vec<Self>) {
        queue.retain(|p| p.id != self.id || !same_emoji(&p.emoji, &self.emoji));
        queue.push(self);
    }
}

pub(super) fn settle(queue: &mut Vec<Pending>, token: u64, ok: bool) -> bool {
    let Some(i) = queue.iter().position(|p| p.token == token) else {
        return false; // A later tap already superseded this request.
    };
    if ok {
        queue[i].accepted = true;
    } else {
        queue.remove(i);
    }
    true
}

pub(super) fn overlay(
    queue: &mut Vec<Pending>,
    open: u64,
    id: i64,
    counts: &mut Vec<crate::ReactionCount>,
) {
    queue.retain(|p| {
        if p.open != open {
            return false;
        }
        if p.id != id {
            return true;
        }
        let awaiting_update = p.apply(counts);
        awaiting_update || !p.accepted
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap(token: u64, chosen: bool) -> Pending {
        Pending { id: 7, open: 5, emoji: "❤️".into(), chosen, token, accepted: false }
    }

    #[test]
    fn unrelated_patch_and_concurrent_reactions_preserve_our_tap() {
        let mut queue = vec![tap(1, true)];
        let mut counts = vec![crate::ReactionCount { emoji: "❤".into(), total: 4, chosen: false }];
        overlay(&mut queue, 5, 7, &mut counts);
        assert_eq!((counts.len(), counts[0].total, counts[0].chosen), (1, 5, true));
        // Interaction update before the ok must not add another vote.
        overlay(&mut queue, 5, 7, &mut counts);
        assert_eq!(counts[0].total, 5);
        assert!(settle(&mut queue, 1, true));
        overlay(&mut queue, 5, 7, &mut counts);
        assert!(queue.is_empty());
    }

    #[test]
    fn last_tap_wins_even_if_ok_precedes_the_interaction_update() {
        let mut queue = vec![tap(1, true)];
        tap(2, false).enqueue(&mut queue);
        assert!(!settle(&mut queue, 1, false));
        assert!(settle(&mut queue, 2, true));
        let mut counts = vec![crate::ReactionCount { emoji: "❤️".into(), total: 1, chosen: true }];
        overlay(&mut queue, 5, 7, &mut counts);
        assert!(counts.is_empty());
        assert_eq!(queue.len(), 1);
        overlay(&mut queue, 5, 7, &mut counts);
        assert!(queue.is_empty());
    }

    #[test]
    fn rejection_and_switching_chats_discard_local_reactions() {
        let mut queue = vec![tap(1, true)];
        assert!(settle(&mut queue, 1, false));
        let mut counts = vec![];
        overlay(&mut queue, 5, 7, &mut counts);
        assert!(counts.is_empty());
        tap(2, true).enqueue(&mut queue);
        overlay(&mut queue, 6, 7, &mut counts);
        assert!(counts.is_empty() && queue.is_empty());
    }
}

/// Only regular emoji the server permits for this message. Paid stars and
/// custom Premium assets are not ordinary emoji and must never be substituted.
pub(super) fn available(reply: &Value) -> Vec<String> {
    if reply["@type"] != "availableReactions" || !reply["unavailability_reason"].is_null() { return vec![]; }
    let mut list = Vec::<String>::new();
    for field in ["top_reactions", "recent_reactions", "popular_reactions"] {
        for entry in reply[field].as_array().into_iter().flatten().take(96) {
            let t = &entry["type"];
            if t["@type"] != "reactionTypeEmoji" || entry["needs_premium"] == true { continue; }
            let Some(s) = t["emoji"].as_str().filter(|s| !s.is_empty() && s.chars().count() <= 16) else { continue };
            if !list.iter().any(|old| same_emoji(old, s)) { list.push(s.to_owned()); }
            if list.len() >= 48 { return list; }
        }
    }
    list
}
#[test]
fn reaction_wheel_uses_allowed_order_and_drops_duplicates_and_paid() {
    let entry = |s| json!({"type":{"@type":"reactionTypeEmoji","emoji":s}});
    let mut response = json!({"@type":"availableReactions","top_reactions":[entry("❤️")],
        "recent_reactions":[entry("❤"),entry("👍")],"popular_reactions":[{"type":{"@type":"reactionTypePaid"}}]});
    assert_eq!(available(&response), ["❤️", "👍"]);
    response["unavailability_reason"] = json!({"@type":"reactionUnavailabilityReasonAnonymousAdministrator"});
    assert!(available(&response).is_empty());
}
fn selected(model: &ModelRc<MessageItem>) -> Vec<MessageItem> {
    model.iter().filter(|m| m.picked).collect()
}
fn update(model: &ModelRc<MessageItem>, range: Option<(usize, usize)>) {
    let Some(rows) = model.as_any().downcast_ref::<VecModel<MessageItem>>() else {
        return;
    };
    let remove = range.is_some_and(|(a, b)| a == b && rows.row_data(a).is_some_and(|r| r.picked));
    for i in 0..rows.row_count() {
        if range.is_some_and(|(a, b)| i < a || i > b) {
            continue;
        }
        let Some(mut item) = rows.row_data(i) else {
            continue;
        };
        let mark = range.is_some() && !remove && item.key.parse::<i64>().is_ok_and(|id| id > 0);
        if mark != item.picked {
            item.picked = mark;
            rows.set_row_data(i, item);
        }
    }
}
pub(super) fn bind(ui: &MainWindow, pipe: Rc<RefCell<Channel>>) {
    let pick = ui.global::<Pick>();
    pick.on_take_arrival(projection::take_arrival);
    let menu_pipe = pipe.clone();
    let menu_ui = ui.as_weak();
    pick.on_load_reactions(move |key, seq| {
        let Some(ui) = menu_ui.upgrade() else { return };
        let Some(id) = key.parse::<i64>().ok().filter(|id| *id > 0) else { return };
        let chat = ui.global::<Telegram>().get_selected();
        if !menu_pipe.borrow().send(Command::ReactionMenu(chat, open_id(), id, seq)) {
            ui.global::<Pick>().set_menu_reactions(Default::default());
        }
    });
    let weak = ui.as_weak();
    let timer = slint::Timer::default();
    pick.on_hold(move |index| {
        timer.stop();
        if index < 0 {
            return;
        }
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<Telegram>();
        let chat = g.get_selected();
        let Some(item) = g.get_messages().row_data(index as usize) else {
            return;
        };
        let key = item.key;
        let window = ui.as_weak();
        timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(390),
            move || {
                let Some(ui) = window.upgrade() else { return };
                let g = ui.global::<Telegram>();
                if g.get_selected() != chat || g.get_tab() != 0 || !g.get_ready() {
                    return;
                }
                let Some(index) = g.get_messages().iter().position(|m| m.key == key) else {
                    return;
                };
                let pick = ui.global::<Pick>();
                pick.set_held(true);
                pick.invoke_range(index as i32, index as i32);
            },
        );
    });
    let weak = ui.as_weak();
    pick.on_offset(move |x, y| {
        let Some(ui) = weak.upgrade() else { return 0 };
        let win = i_slint_core::window::WindowInner::from_pub(ui.window());
        let Some(item) = win.focus_item.borrow().upgrade() else {
            return 0;
        };
        let Some(input) = item.downcast::<i_slint_core::items::TextInput>() else {
            return 0;
        };
        input.as_pin_ref().byte_offset_for_position(
            i_slint_core::lengths::LogicalPoint::new(x, y),
            &win.window_adapter(),
            &item,
        ) as i32
    });
    let weak = ui.as_weak();
    pick.on_range(move |a, b| {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<Telegram>();
        let model = g.get_messages();
        if a < 0 || b < 0 || a.max(b) as usize >= model.row_count() || g.get_revision() <= 0 {
            return;
        }
        ui.invoke_dismiss_input();
        update(&model, Some((a.min(b) as usize, a.max(b) as usize)));
        let n = selected(&model).len();
        ui.global::<Pick>().set_count(n as i32);
    });
    let weak = ui.as_weak();
    pick.on_act(move |action| {
        let Some(ui) = weak.upgrade() else {
            return Default::default();
        };
        let g = ui.global::<Telegram>();
        let pick = ui.global::<Pick>();
        let model = g.get_messages();
        // The message menu acts on the one message it was opened for.
        let menu_key = pick.get_menu_key();
        let rows = if menu_key.is_empty() {
            selected(&model)
        } else if action.starts_with("react:") || action == "swipe-reply" {
            // A tap must not clone every other row in a long conversation.
            menu_key.parse::<i64>().ok()
                .and_then(|id| CACHE.with_borrow(|c| c.message_rows.get(&id).copied()))
                .and_then(|i| model.row_data(i))
                .filter(|m| m.key == menu_key)
                .into_iter()
                .collect()
        } else {
            model.iter().filter(|m| m.key == menu_key).collect()
        };
        let text = || {
            rows.iter()
                .map(|m| {
                    if m.caption.is_empty() {
                        m.text.as_str()
                    } else {
                        m.caption.as_str()
                    }
                })
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        };
        match action.as_str() {
            "cancel" => {}
            "copy" => {
                let s = text();
                if s.is_empty() {
                    g.invoke_show_notice("Нет текста для копирования".into())
                }
                return s.into();
            }
            "reply" | "swipe-reply" if rows.len() == 1 && !pick.get_saving_edit() => {
                let row = &rows[0];
                if action == "swipe-reply" {
                    if !pick.get_edit_key().is_empty() || pick.get_count() != 0 || row.service {
                        return Default::default();
                    }
                    #[cfg(target_os = "android")]
                    super::notifications_android::reply_haptic();
                }
                pick.set_reply(row.key.clone());
                pick.set_reply_author(reply_author(row.outgoing, &row.sender));
                let s = text();
                pick.set_snippet(if s.is_empty() {
                    "Медиа".into()
                } else {
                    s.split_whitespace().collect::<Vec<_>>().join(" ").into()
                });
            }
            "edit" if rows.len() == 1 && rows[0].outgoing && !pick.get_saving_edit() => {
                let s = text();
                if s.is_empty() {
                    return Default::default();
                }
                pick.set_reply("".into());
                pick.set_edit_snippet(s.split_whitespace().collect::<Vec<_>>().join(" ").into());
                pick.set_edit_text(s.into());
                pick.set_edit_key(rows[0].key.clone());
            }
            "pin" if rows.len() == 1 => {
                let Ok(id) = rows[0].key.parse::<i64>() else {
                    return Default::default();
                };
                if !pipe.borrow().send(Command::Message(g.get_selected(), id, MessageOp::Pin)) {
                    g.invoke_show_notice("Клиент занят".into());
                    return Default::default();
                }
                g.invoke_show_notice("Сообщение закреплено".into());
            }
            react if react.starts_with("react:") && rows.len() == 1 => {
                let Ok(id) = rows[0].key.parse::<i64>() else {
                    return Default::default();
                };
                let emoji = react["react:".len()..].to_string();
                if id <= 0 || emoji.is_empty() || emoji.chars().count() > 16 {
                    return Default::default();
                }
                let mut row = rows[0].clone();
                let mut counts = row.reactions.iter().collect::<Vec<_>>();
                let Some(i) = CACHE.with_borrow(|c| c.message_rows.get(&id).copied()) else {
                    return Default::default();
                };
                if g.get_revision() <= 0 || !model.row_data(i).is_some_and(|r| r.key == row.key) {
                    return Default::default();
                }
                let existing = counts.iter().find(|r| same_emoji(&r.emoji, &emoji));
                let remove = existing.is_some_and(|r| r.chosen);
                let emoji = existing.map(|r| r.emoji.to_string()).unwrap_or(emoji);
                let token = CACHE.with_borrow_mut(|c| {
                    c.reaction_seq = c.reaction_seq.wrapping_add(1);
                    c.reaction_seq
                });
                let op = MessageOp::React(emoji.clone(), remove, token);
                if !pipe.borrow().send(Command::Message(g.get_selected(), id, op)) {
                    g.invoke_show_notice("Клиент занят".into());
                    return Default::default();
                }
                let pending = Pending {
                    id, open: open_id(), token, emoji, chosen: !remove, accepted: false,
                };
                pending.apply(&mut counts);
                CACHE.with_borrow_mut(|c| pending.enqueue(&mut c.reactions));
                row.reactions = ModelRc::new(VecModel::from(counts));
                row.arriving = false;
                model.set_row_data(i, row);
                return Default::default();
            }
            "delete" | "forward" if !rows.is_empty() => {
                let dest = if action == "forward" {
                    if pick.get_panel() != 3 || pick.get_target() <= 0 {
                        return Default::default();
                    }
                    Some(pick.get_target())
                } else {
                    if pick.get_panel() != 2 {
                        return Default::default();
                    }
                    None
                };
                let ids: Vec<i64> = rows.iter().filter_map(|m| m.key.parse().ok()).collect();
                if ids.len() > 100 || ids.len() != rows.len() {
                    g.invoke_show_notice("Выберите до 100 сообщений".into());
                    return Default::default();
                }
                if !pipe
                    .borrow()
                    .send(Command::Manage(g.get_selected(), ids, dest))
                {
                    g.invoke_show_notice("Клиент занят".into());
                    return Default::default();
                }
            }
            _ => return Default::default(),
        }
        if pick.get_count() > 0 { update(&model, None); }
        pick.set_panel(0);
        pick.set_count(0);
        Default::default()
    });
}
