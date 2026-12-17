use super::*;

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
                    g.set_notice("Нет текста для копирования".into())
                }
                return s.into();
            }
            "reply" if rows.len() == 1 => {
                let row = &rows[0];
                pick.set_reply(row.key.clone());
                pick.set_reply_author(if row.outgoing {
                    "себе".into()
                } else if row.sender.is_empty() {
                    g.get_title()
                } else {
                    row.sender.clone()
                });
                let s = text();
                pick.set_snippet(if s.is_empty() {
                    "Медиа".into()
                } else {
                    s.split_whitespace().collect::<Vec<_>>().join(" ").into()
                });
            }
            "edit" if rows.len() == 1 && rows[0].outgoing => {
                let s = text();
                if s.is_empty() {
                    return Default::default();
                }
                pick.set_reply("".into());
                pick.set_edit_text(s.into());
                pick.set_edit_key(rows[0].key.clone());
            }
            "pin" if rows.len() == 1 => {
                let Ok(id) = rows[0].key.parse::<i64>() else {
                    return Default::default();
                };
                if !pipe.borrow().send(Command::Message(g.get_selected(), id, MessageOp::Pin)) {
                    g.set_notice("Клиент занят".into());
                    return Default::default();
                }
                g.set_notice("Сообщение закреплено".into());
            }
            react if react.starts_with("react:") && rows.len() == 1 => {
                let Ok(id) = rows[0].key.parse::<i64>() else {
                    return Default::default();
                };
                let emoji = react["react:".len()..].to_string();
                if !pipe
                    .borrow()
                    .send(Command::Message(g.get_selected(), id, MessageOp::React(emoji)))
                {
                    g.set_notice("Клиент занят".into());
                    return Default::default();
                }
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
                    g.set_notice("Выберите до 100 сообщений".into());
                    return Default::default();
                }
                if !pipe
                    .borrow()
                    .send(Command::Manage(g.get_selected(), ids, dest))
                {
                    g.set_notice("Клиент занят".into());
                    return Default::default();
                }
            }
            _ => return Default::default(),
        }
        update(&model, None);
        pick.set_panel(0);
        pick.set_count(0);
        Default::default()
    });
}
