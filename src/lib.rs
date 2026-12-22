slint::include_modules!();
mod presentation;
mod preferences;
mod i18n;

#[cfg(not(feature = "private-client"))]
mod chat_list;
#[cfg(not(feature = "private-client"))]
pub mod demo_data;
#[cfg(all(test, not(feature = "tdlib"), not(target_os = "android")))]
mod demo_test;
pub mod domain;
pub mod graphics;
pub mod navigation;
#[cfg(feature = "tdlib")]
pub mod plugins;
#[cfg(not(feature = "private-client"))]
mod recording;
pub mod telegram;

#[cfg(not(feature = "private-client"))]
use preview::bind_ui;
#[cfg(not(feature = "private-client"))]
mod preview {
    use super::*;
    struct AppData {
        seed: demo_data::DemoLists,
        chats: RefCell<chat_list::ChatList>,
    }
    use navigation::{DetailRoute, MainTab, NavigationState, SettingsSection};
    use slint::{ModelRc, SharedString, VecModel};
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::rc::Rc;

    fn to_list_item(item: demo_data::DemoListItem) -> ListItem {
        ListItem {
            id: item.id,
            photo: Default::default(),
            pinned: false,
            marked: false,
            initials: SharedString::from(item.initials),
            title: SharedString::from(item.title),
            preview: SharedString::from(item.preview),
            time: SharedString::from(item.time),
            unread_count: SharedString::from(item.unread_count),
            read_status: SharedString::from(item.read_status),
            peer_badge: SharedString::from(item.peer_badge),
            archived: item.archived,
            saved: item.id == -1,
            category: item.category,
            ..Default::default()
        }
    }

    fn to_message_item(message: demo_data::DemoMessage) -> MessageItem {
        MessageItem {
            key: Default::default(),
            picked: false,
            author: message.sender.clone().into(),
            letter: message.sender.chars().take(1).collect::<String>().into(),
            reply_name: Default::default(),
            reply_text: Default::default(),
            portrait_id: 0,
            portrait: Default::default(),
            caption: Default::default(),
            sticker: false,
            media_ratio: 0,
            thumb: Default::default(),
            thumb_id: 0,
            clip: message.clip,
            sender: SharedString::from(message.sender),
            emoji: crate::presentation::emoji_size(&message.text),
            text: SharedString::from(message.text),
            time: SharedString::from(message.time),
            outgoing: message.outgoing,
            show_sender: message.show_sender,
            read_status: SharedString::from(message.read_status),
            ..Default::default()
        }
    }

    fn refresh_list(ui: &MainWindow, tab: MainTab, query: &str, chat_filter: i32, data: &AppData) {
        if tab == MainTab::Chats {
            let chats = data.chats.borrow();
            let visible = chats.visible(ui.get_archive_open(), query, chat_filter);
            let archived = chats.visible(true, "", 0);
            ui.set_archived_count(archived.len() as i32);
            let (unread_titles, read_titles): (Vec<_>, Vec<_>) = archived
                .iter()
                .partition(|row| !row.unread_count.is_empty());
            let titles = |rows: Vec<&demo_data::DemoListItem>| {
                rows.into_iter()
                    .map(|row| row.title.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            ui.set_archive_unread(titles(unread_titles).into());
            ui.set_archive_preview(titles(read_titles).into());
            ui.set_selected_count(chats.selected.len() as i32);
            let unread = chats.unread();
            ui.set_active_unread_count(match unread {
                0 => "".into(),
                100.. => "99+".into(),
                n => n.to_string().into(),
            });
            let rows = visible
                .into_iter()
                .map(|row| {
                    let mut item = to_list_item(row);
                    item.pinned = chats.pinned(item.id);
                    item.marked = chats.selected.contains(&item.id);
                    item
                })
                .collect::<Vec<_>>();
            ui.set_chat_items(ModelRc::new(VecModel::from(rows)));
            return;
        }
        let items = if tab == MainTab::Calls {
            &data.seed.calls
        } else {
            &data.seed.settings
        };
        let filtered = demo_data::filter_items(items, query, None, None);
        ui.set_search_empty(!query.trim().is_empty() && filtered.is_empty());
        let model = ModelRc::new(VecModel::from(
            filtered.into_iter().map(to_list_item).collect::<Vec<_>>(),
        ));
        if tab == MainTab::Calls {
            ui.set_call_items(model);
        } else {
            ui.set_settings_items(model);
        }
    }

    fn refresh_contacts(ui: &MainWindow, query: &str, data: &AppData) {
        let filtered = demo_data::filter_items(&data.seed.contacts, query, None, None);
        ui.set_contact_items(ModelRc::new(VecModel::from(
            filtered.into_iter().map(to_list_item).collect::<Vec<_>>(),
        )));
    }

    pub(super) fn bind_ui(ui: &MainWindow) {
        #[cfg(all(feature = "tdlib", not(feature = "private-client")))]
        {
            let window = ui.as_weak();
            std::thread::spawn(move || {
                let label = match telegram::native::check() {
                    Ok(version) => format!("TDLib {version} · демо"),
                    Err(_) => "TDLib недоступна · демо".to_owned(),
                };
                let _ = window.upgrade_in_event_loop(move |ui| ui.set_engine_label(label.into()));
            });
        }
        #[cfg(target_os = "android")]
        {
            ui.global::<Metrics>().set_mobile(true);
            ui.set_pane_breakpoint(760.0);
        }
        ui.set_glass_review(std::env::var("SKITGRAM_GLASS_REVIEW").as_deref() == Ok("1"));
        let weak = ui.as_weak();
        ui.on_name_changed(move |name| {
            if let Some(ui) = weak.upgrade() {
                ui.set_profile_initials(name.trim().chars().take(1).collect::<String>().into());
            }
        });
        let navigation = Rc::new(RefCell::new(NavigationState::default()));

        let seed = demo_data::lists();
        let data = Rc::new(AppData {
            chats: RefCell::new(chat_list::ChatList::new(seed.chats.clone())),
            seed,
        });
        let initial_chat_id = data.seed.chats.first().map_or(1, |chat| chat.id);
        let initial_chat_title = data
            .seed
            .chats
            .first()
            .map(|chat| SharedString::from(chat.title.as_str()))
            .unwrap_or_default();
        ui.set_chat_initials(
            initial_chat_title
                .chars()
                .take(1)
                .collect::<String>()
                .into(),
        );
        ui.set_active_title(initial_chat_title);
        refresh_list(ui, MainTab::Chats, "", 0, &data);
        ui.set_contact_items(ModelRc::new(VecModel::from(
            data.seed
                .contacts
                .iter()
                .cloned()
                .map(to_list_item)
                .collect::<Vec<_>>(),
        )));
        ui.set_call_items(ModelRc::new(VecModel::from(
            data.seed
                .calls
                .iter()
                .cloned()
                .map(to_list_item)
                .collect::<Vec<_>>(),
        )));
        ui.set_settings_items(ModelRc::new(VecModel::from(
            data.seed
                .settings
                .iter()
                .cloned()
                .map(to_list_item)
                .collect::<Vec<_>>(),
        )));

        let message_histories = Rc::new(RefCell::new(
            data.seed
                .chats
                .iter()
                .map(|chat| (chat.id, demo_data::messages(chat.id)))
                .collect::<HashMap<_, _>>(),
        ));
        let active_chat_id = Rc::new(Cell::new(initial_chat_id));
        let drafts = Rc::new(RefCell::new(HashMap::<i32, SharedString>::new()));
        let initial_messages = message_histories
            .borrow()
            .get(&initial_chat_id)
            .cloned()
            .unwrap_or_default();
        ui.set_message_items(ModelRc::new(VecModel::from(
            initial_messages
                .into_iter()
                .map(to_message_item)
                .collect::<Vec<_>>(),
        )));

        let weak = ui.as_weak();
        let lists = data.clone();
        let histories = message_histories.clone();
        let active = active_chat_id.clone();
        let saved_drafts = drafts.clone();
        ui.on_chat_action(move |action, id, delta| {
            let Some(ui) = weak.upgrade() else { return };
            let mut chats = lists.chats.borrow_mut();
            let archive = ui.get_archive_open();
            match action {
                ChatAction::Toggle => chats.toggle(id, archive),
                ChatAction::Reorder => chats.reorder(id, delta),
                ChatAction::Read => chats.mark_read(archive),
                ChatAction::Archive => chats.move_selected(!archive),
                ChatAction::Delete => {
                    let deleted = chats.delete_selected();
                    for id in &deleted {
                        histories.borrow_mut().insert(*id, Vec::new());
                        saved_drafts.borrow_mut().remove(id);
                    }
                    if deleted.contains(&active.get()) {
                        ui.set_draft("".into());
                        ui.set_active_title("".into());
                        ui.set_active_chat_id(0);
                        active.set(0);
                        ui.set_message_items(ModelRc::default());
                    }
                }
                ChatAction::Clear => chats.selected.clear(),
            }
            drop(chats);
            refresh_list(
                &ui,
                MainTab::Chats,
                &ui.get_search_query(),
                ui.get_chat_filter(),
                &lists,
            );
        });

        let weak_ui = ui.as_weak();
        let state = navigation.clone();
        let list_data = data.clone();
        ui.on_select_tab(move |index| {
            let Some(tab) = MainTab::from_index(index) else {
                return;
            };
            state.borrow_mut().select_tab(tab);
            if let Some(ui) = weak_ui.upgrade() {
                ui.invoke_dismiss_input();
                ui.set_editing_profile(false);
                ui.set_chat_editing(false);
                list_data.chats.borrow_mut().selected.clear();
                if tab == MainTab::Profile && ui.get_active_tab() != MainTab::Profile.index() {
                    ui.set_profile_origin(ui.get_active_tab());
                }
                ui.set_active_tab(tab.index());
                ui.set_popup_kind(0);
                ui.set_detail_open(false);
                ui.set_detail_kind(0);
                ui.set_chat_list_expanded(false);
                ui.set_chat_filter(0);
                ui.set_archive_open(false);
                // Clear search when switching tabs to avoid stale filters / layout jumps.
                ui.set_search_query(SharedString::default());
                ui.set_search_empty(false);
                refresh_list(&ui, tab, "", ui.get_chat_filter(), &list_data);
            }
        });

        let weak_ui = ui.as_weak();
        let state = navigation.clone();
        let list_data = data.clone();
        ui.on_search_changed(move |query| {
            if let Some(ui) = weak_ui.upgrade() {
                let query = query.to_string();
                let tab = state.borrow().active_tab();
                refresh_list(&ui, tab, &query, ui.get_chat_filter(), &list_data);
            }
        });

        let weak_ui = ui.as_weak();
        let list_data = data.clone();
        ui.on_contact_search(move |query| {
            if let Some(ui) = weak_ui.upgrade() {
                refresh_contacts(&ui, &query, &list_data);
            }
        });

        let weak_ui = ui.as_weak();
        let list_data = data.clone();
        ui.on_chat_filter_changed(move |chat_filter| {
            if let Some(ui) = weak_ui.upgrade() {
                let query = ui.get_search_query().to_string();
                refresh_list(&ui, MainTab::Chats, &query, chat_filter, &list_data);
            }
        });

        let weak_ui = ui.as_weak();
        let list_data = data.clone();
        ui.on_archive_changed(move |archive_open| {
            if let Some(ui) = weak_ui.upgrade() {
                ui.set_archive_open(archive_open);
                let query = ui.get_search_query().to_string();
                refresh_list(
                    &ui,
                    MainTab::Chats,
                    &query,
                    ui.get_chat_filter(),
                    &list_data,
                );
            }
        });

        let weak_ui = ui.as_weak();
        let state = navigation.clone();
        let histories = message_histories.clone();
        let active_chat = active_chat_id.clone();
        let list_data = data.clone();
        ui.on_open_chat(move |chat_id, title, _unread_count| {
            let mut nav = state.borrow_mut();
            nav.select_tab(MainTab::Chats);
            nav.push(DetailRoute::Conversation(i64::from(chat_id)));
            drop(nav);
            let previous = active_chat.replace(chat_id);
            {
                let mut chats = list_data.chats.borrow_mut();
                if let Some(row) = chats.rows.iter_mut().find(|r| r.id == chat_id) {
                    row.unread_count.clear();
                }
            }
            let chat_messages = {
                let mut all_histories = histories.borrow_mut();
                all_histories
                    .entry(chat_id)
                    .or_insert_with(|| demo_data::messages(chat_id))
                    .clone()
            };
            if let Some(ui) = weak_ui.upgrade() {
                ui.invoke_dismiss_input();
                if previous != chat_id {
                    let mut drafts = drafts.borrow_mut();
                    if previous != 0 {
                        drafts.insert(previous, ui.get_draft());
                    }
                    ui.set_draft(drafts.remove(&chat_id).unwrap_or_default());
                }
                ui.set_contact_query(SharedString::default());
                if ui.get_active_tab() != MainTab::Chats.index() {
                    ui.set_chat_list_expanded(false);
                    ui.set_chat_filter(0);
                    ui.set_archive_open(false);
                    ui.set_search_query(SharedString::default());
                }
                ui.set_active_tab(MainTab::Chats.index());
                ui.set_popup_kind(0);
                ui.set_detail_open(true);
                ui.set_active_chat_id(chat_id);
                ui.set_chat_initials(title.chars().take(1).collect::<String>().into());
                ui.set_active_title(title);
                // Reading a chat updates its badge without discarding the list context.
                refresh_list(
                    &ui,
                    MainTab::Chats,
                    &ui.get_search_query(),
                    ui.get_chat_filter(),
                    &list_data,
                );
                ui.set_message_items(ModelRc::new(VecModel::from(
                    chat_messages
                        .into_iter()
                        .map(to_message_item)
                        .collect::<Vec<_>>(),
                )));
                ui.set_detail_kind(0);
            }
        });

        let weak_ui = ui.as_weak();
        let state = navigation.clone();
        ui.on_open_contact(move |user_id, title| {
            state
                .borrow_mut()
                .push(DetailRoute::ContactProfile(i64::from(user_id)));
            if let Some(ui) = weak_ui.upgrade() {
                ui.invoke_dismiss_input();
                ui.set_contact_id(user_id);
                ui.set_contact_initials(title.chars().take(1).collect::<String>().into());
                ui.set_popup_title(title);
                ui.set_detail_kind(1);
                ui.set_popup_kind(2);
            }
        });

        let weak_ui = ui.as_weak();
        let state = navigation.clone();
        let list_data = data.clone();
        ui.on_open_contact_picker(move || {
            state.borrow_mut().push(DetailRoute::ContactPicker);
            if let Some(ui) = weak_ui.upgrade() {
                ui.invoke_dismiss_input();
                ui.set_popup_kind(3);
                ui.set_popup_title("Новое сообщение".into());
                ui.set_contact_query(SharedString::default());
                refresh_contacts(&ui, "", &list_data);
            }
        });

        let weak_ui = ui.as_weak();
        let state = navigation.clone();
        let list_data = data.clone();
        ui.on_open_settings(move |index, title| {
            let Some(section) = SettingsSection::from_index(index) else {
                return;
            };
            let mut nav = state.borrow_mut();
            nav.select_tab(MainTab::Settings);
            nav.push(DetailRoute::Settings(section));
            drop(nav);
            if let Some(ui) = weak_ui.upgrade() {
                ui.invoke_dismiss_input();
                ui.set_editing_profile(false);
                ui.set_chat_editing(false);
                list_data.chats.borrow_mut().selected.clear();
                ui.set_active_tab(MainTab::Settings.index());
                ui.set_popup_kind(0);
                ui.set_settings_title(title);
                ui.set_search_query(SharedString::default());
                refresh_list(&ui, MainTab::Settings, "", ui.get_chat_filter(), &list_data);
                ui.set_detail_kind(2);
                ui.set_settings_section(index);
                ui.set_detail_open(true);
            }
        });

        let weak_ui = ui.as_weak();
        let state = navigation.clone();
        let list_data = data.clone();
        ui.on_go_back(move || {
            let mut nav = state.borrow_mut();
            let popped = nav.detail().cloned();
            nav.back();
            let current_route = nav.detail().cloned();
            let root_tab = nav.active_tab();
            drop(nav);

            if let Some(ui) = weak_ui.upgrade() {
                ui.invoke_dismiss_input();
                let popup_kind = match current_route {
                    Some(DetailRoute::ContactProfile(_)) => 2,
                    Some(DetailRoute::ContactPicker) => 3,
                    _ => 0,
                };
                ui.set_popup_kind(popup_kind);
                ui.set_active_tab(root_tab.index());

                if popup_kind == 3 {
                    ui.set_popup_title("Новое сообщение".into());
                    refresh_contacts(&ui, &ui.get_contact_query(), &list_data);
                } else if matches!(popped, Some(DetailRoute::ContactPicker)) {
                    ui.set_contact_query(SharedString::default());
                    refresh_contacts(&ui, "", &list_data);
                }

                if matches!(
                    popped,
                    Some(DetailRoute::Conversation(_) | DetailRoute::Settings(_))
                ) {
                    ui.set_detail_open(false);
                    ui.set_detail_kind(0);
                }
            }
        });

        let weak_ui = ui.as_weak();
        let histories = message_histories.clone();
        let active_chat = active_chat_id.clone();
        let lists = data.clone();
        recording::bind(ui);
        ui.on_send_message(move |text, clip| {
            if text.trim().is_empty() {
                return;
            }
            let chat_id = active_chat.get();
            if chat_id == 0 {
                return;
            }
            let model = {
                let mut all_histories = histories.borrow_mut();
                let history = all_histories
                    .entry(chat_id)
                    .or_insert_with(|| demo_data::messages(chat_id));
                history.push(demo_data::DemoMessage {
                    clip,
                    sender: "Вы".into(),
                    text: text.to_string(),
                    time: "сейчас".into(),
                    outgoing: true,
                    show_sender: false,
                    read_status: "✓".into(),
                });
                history
                    .iter()
                    .cloned()
                    .map(to_message_item)
                    .collect::<Vec<_>>()
            };
            if let Some(ui) = weak_ui.upgrade() {
                let mut chats = lists.chats.borrow_mut();
                if !chats.rows.iter().any(|r| r.id == chat_id) {
                    if let Some(row) = lists.seed.chats.iter().find(|r| r.id == chat_id) {
                        chats.rows.push(row.clone());
                    }
                }
                if let Some(row) = chats.rows.iter_mut().find(|r| r.id == chat_id) {
                    row.preview = text.to_string();
                    row.time = "сейчас".into();
                    row.read_status = "✓".into();
                    row.unread_count.clear();
                }
                drop(chats);
                refresh_list(
                    &ui,
                    MainTab::Chats,
                    &ui.get_search_query(),
                    ui.get_chat_filter(),
                    &lists,
                );
                ui.set_message_items(ModelRc::new(VecModel::from(model)));
                ui.set_status(
                    "Демо: сообщение добавлено локально — Telegram ещё не подключён".into(),
                );
            }
        });
    }
}
#[cfg(target_os = "windows")]
pub mod desktop_frame;
#[cfg(target_os = "windows")]
mod desktop_tray;
#[cfg(all(windows, feature = "private-client"))]
mod desktop_instance;

#[doc(hidden)]
pub fn configure_text_fallbacks() {
    // Mathematical alphanumerics include the decorative script letters
    // often used in Telegram names. Only use families installed on this OS.
    i_slint_renderer_skia::add_system_text_fallbacks(&[
        "Noto Sans Math", "Cambria Math", "Noto Sans Symbols 2", "Noto Sans Symbols",
        "Segoe UI Symbol", "Noto Sans CJK SC", "Noto Sans CJK TC", "Noto Sans CJK JP",
        "Noto Sans CJK KR", "Microsoft YaHei", "Microsoft JhengHei", "Yu Gothic",
        "Malgun Gothic", "SimSun-ExtB",
    ]);
    // Last resort on every platform, so such names never show empty boxes.
    i_slint_renderer_skia::add_bundled_text_fallbacks(&[
        include_bytes!("../ui/fonts/NotoSansMath-Regular.ttf"),
        include_bytes!("../ui/fonts/NotoSerifTibetan-Regular.ttf"),
    ]);
}

#[cfg(not(target_os = "android"))]
pub fn run_desktop() -> Result<(), slint::PlatformError> {
    let local = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from);
    #[cfg(all(windows, feature = "private-client"))]
    let local = local.map(std::path::absolute).transpose().map_err(|_| desktop_tray::interactive_problem(
        "Не удалось определить локальную папку SkitGram."))?;
    // Drop this after the worker's Session has stopped and joined, even when
    // the outer executable is renamed or Slint's visible window is hidden.
    #[cfg(all(windows, feature = "private-client"))]
    let mut instance = match local.as_deref() {
        Some(base) => match desktop_instance::claim(&telegram::live::desktop_account_dir(base)) {
            Ok(desktop_instance::Launch::Primary(lease)) => Some(lease),
            Ok(desktop_instance::Launch::Restored) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Err(
                desktop_tray::interactive_problem("SkitGram уже запущен, но открыть его окно не удалось. Попробуйте открыть его из системного трея.")),
            Err(_) => return Err(desktop_tray::interactive_problem(
                "Не удалось безопасно открыть локальную папку SkitGram. База не открыта.")),
        },
        None => None, // existing offline route: no base means no TDLib worker
    };
    #[cfg(all(windows, feature = "private-client"))]
    telegram::live::notifications_windows::bind_process_identity();
    let app_dir = local.as_ref().map(|p| p.join("SkitGram"));
    let frost = graphics::select_renderer(app_dir.as_deref());
    configure_text_fallbacks();
    let ui = MainWindow::new()?;
    presentation::bind(&ui);
    preferences::bind(&ui, app_dir.clone());
    graphics::bind(&ui, app_dir, frost);
    graphics::watch_fallback(&ui);
    #[cfg(not(feature = "private-client"))]
    bind_ui(&ui);
    #[cfg(feature = "private-client")]
    let _session = telegram::live::bind(&ui, local);
    #[cfg(all(not(windows), feature = "private-client"))]
    ui.global::<Telegram>().invoke_start();
    #[cfg(windows)]
    {
        ui.show()?;
        desktop_frame::schedule(&ui);
        let tray = desktop_tray::Tray::install(&ui);
        #[cfg(feature = "private-client")]
        let _activation = if let Some(lease) = instance.as_mut() {
            let weak = ui.as_weak();
            Some(lease.listen(move |request| {
                let weak = weak.clone();
                slint::invoke_from_event_loop(move || {
                    request.complete(|| weak.upgrade().is_some_and(|ui| desktop_tray::restore_running(&ui)));
                }).is_ok()
            }).map_err(|_| desktop_tray::interactive_problem(
                "Не удалось запустить восстановление окна SkitGram. База не открыта."))?)
        } else { None };
        #[cfg(feature = "private-client")]
        ui.global::<Telegram>().invoke_start();
        if tray.is_some() {
            // The listener stops before the tray disappears; the lease survives Session drop.
            return slint::run_event_loop_until_quit();
        }
        ui.run()
    }
    #[cfg(not(windows))]
    ui.run()
}

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: slint::android::AndroidApp) {
    // android-activity 0.6 stores the Application in ndk_context. JNI UI calls need the Activity.
    ACTIVITY.set(app.activity_as_ptr().cast());
    #[cfg(feature = "private-client")]
    telegram::live::notifications_android::init(&app);
    #[cfg(feature = "private-client")]
    let private_dir = app.internal_data_path();
    let app_dir = app.internal_data_path();
    #[cfg(not(feature = "animated-tgs"))]
    slint::android::init(app).expect("failed to initialize Slint Android backend");
    #[cfg(feature = "animated-tgs")]
    slint::platform::set_platform(Box::new(i_slint_backend_android_activity::AndroidPlatform::new_with_event_listener(
        app,telegram::live::emoji_lifecycle
    ))).expect("failed to initialize Slint Android backend");
    configure_text_fallbacks();
    let ui = MainWindow::new().expect("failed to create main window");
    {
        use i_slint_backend_android_activity::{
            dismiss_soft_keyboard, observe_back, observe_gesture_bottom, set_app_back_layer,
        };
        let weak = ui.as_weak();
        observe_back(move |layer| {
            if let Some(ui) = weak.upgrade() {
                let nav = ui.global::<Telegram>();
                if layer <= 0 {
                    nav.set_back_preparing(layer < 0 && ui.get_app_back_layer() == 3);
                    return;
                }
                nav.set_back_preparing(false);
                ui.invoke_commit_back(layer);
            }
        });
        let weak = ui.as_weak();
        observe_gesture_bottom(move |overlay| {
            if let Some(ui) = weak.upgrade() {
                ui.global::<Metrics>().set_gesture_bottom_overlay(overlay);
            }
        });
        ui.on_publish_back_layer(set_app_back_layer);
        set_app_back_layer(ui.get_app_back_layer());
        ui.global::<Metrics>().on_hide_ime(dismiss_soft_keyboard);
    }
    presentation::bind(&ui);
    // The Android backend always draws with Skia.
    let app_dir = app_dir.map(|p| p.join("SkitGram"));
    preferences::bind(&ui, app_dir.clone());
    graphics::bind(&ui, app_dir, true);
    #[cfg(not(feature = "private-client"))]
    bind_ui(&ui);
    #[cfg(feature = "private-client")]
    {
        ui.global::<Metrics>().set_mobile(true);
        ui.set_pane_breakpoint(760.0);
    }
    #[cfg(feature = "private-client")]
    {
        use i_slint_backend_android_activity::{observe_touch, TouchSample};
        let weak = ui.as_weak();
        let mut speed = touch_speed::Speed::default();
        observe_touch(move |phase, time, x, y| {
            let Some(window) = weak.upgrade() else { return };
            let metrics = window.global::<Metrics>();
            if let TouchSample::History = phase {
                speed.moved(time, x, y);
                return;
            }
            // Same logical units and origin as Flickable's local pointer delta.
            // Read only from gesture handlers; no per-sample layout binding.
            // Cancel has no meaningful last position. Preserve the last
            // rendered sample rather than jumping the captured list to y=0.
            if !matches!(phase, TouchSample::Cancel) {
                metrics.set_touch_y(y);
            }
            if let TouchSample::Move = phase {
                speed.moved(time, x, y);
                metrics.set_touch_axis(speed.axis());
                return;
            }
            match phase {
                TouchSample::Down => {
                    speed.down(time, x, y);
                    metrics.set_touch_start_x(x);
                    metrics.set_touch_start_y(y);
                    metrics.set_touch_axis(0);
                    metrics.set_gesture(metrics.get_gesture().wrapping_add(1));
                    metrics.set_touching(true);
                }
                TouchSample::Up | TouchSample::Cancel => {
                    let v = if matches!(phase, TouchSample::Up) {
                        speed.finish(time, x, y)
                    } else {
                        0.
                    };
                    metrics.set_touch_axis(speed.axis());
                    metrics.set_release_speed(v);
                    metrics.set_release_ms(touch_speed::coast_ms(v));
                    metrics.set_touching(false);
                    metrics.set_release_gesture(metrics.get_gesture());
                }
                TouchSample::Move | TouchSample::History => unreachable!(),
            }
        });
    }
    #[cfg(feature = "glass-lab")]
    let lab_dir = private_dir.clone().expect("private test directory");
    #[cfg(feature = "private-client")]
    let _session = telegram::live::bind(&ui, private_dir);
    #[cfg(feature = "glass-lab")]
    glass_lab::run(&ui, lab_dir);
    #[cfg(all(feature = "private-client", not(feature = "glass-lab")))]
    ui.global::<Telegram>().invoke_start();
    ui.run().expect("Slint UI failed");
}

#[cfg(target_os = "android")]
thread_local! { static ACTIVITY: std::cell::Cell<*mut std::ffi::c_void> = const {std::cell::Cell::new(std::ptr::null_mut())}; }

#[cfg(any(test, all(target_os = "android", feature = "private-client")))]
mod touch_speed;

#[cfg(all(target_os = "android", feature = "glass-lab"))]
mod glass_lab;

#[cfg(all(test, not(target_os = "android"), feature = "private-client"))]
mod android_back_test;
