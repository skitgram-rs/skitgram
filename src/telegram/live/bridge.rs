use super::*;
#[path = "dialog_rows.rs"]
mod dialog_rows;
#[path = "pictures.rs"]
mod pictures;
#[path = "player.rs"]
mod player;
#[path = "projection.rs"]
mod projection;
#[path = "selection.rs"]
mod selection;
#[path = "timeline.rs"]
mod timeline;
#[path = "vault.rs"]
mod vault;
thread_local! {static PIPE:RefCell<Option<std::rc::Weak<RefCell<Channel>>>>=const{RefCell::new(None)};}
use crate::{ListItem, MainWindow, MessageItem, Pick, Telegram};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
#[derive(Default)]
struct Cache {
    navigation: u64,
    open: u64,
    recent: std::collections::VecDeque<(i32, Instant, Vec<MessageItem>)>,
    latest: HashMap<i32, MessageItem>,
    marked: std::collections::HashSet<i32>,
    thumbs: HashMap<attachments::Key, Image>,
    thumb_rows: HashMap<attachments::Key, Vec<usize>>,
    portrait_rows: HashMap<i32, Vec<usize>>,
    message_rows: HashMap<i64, usize>,
    photos: HashMap<i64, Image>,
    pictures: pictures::Subscriptions,
    dialog_positions: HashMap<i32, usize>,
    filtered_positions: HashMap<i32, usize>,
    gallery_images: HashMap<String, Image>,
    me: i64,
    drafts: HashMap<i32, slint::SharedString>,
    rows: Vec<ListItem>,
    list_index: i32,
    list_open: u64,
    band: (usize, usize, usize),
    refill: bool,
    // Only the main list and archive have stable indices across folder edits.
    saved_lists: HashMap<i32, Vec<ListItem>>,
}
thread_local! {static CACHE: RefCell<Cache>=RefCell::new(Cache::default());}
fn publish_band(g: &Telegram) {
    let rows = g.get_rows();
    let (a, b, page) = CACHE.with_borrow(|c| c.band);
    let count = rows.row_count();
    let b = b.min(count);
    let page = page.max(1);
    let a = a.min(b);
    let peers = (a..b)
        .chain(b..count.min(b + page))
        .chain((a.saturating_sub(page)..a).rev())
        .filter_map(|i| rows.row_data(i).map(|row| row.id))
        .collect();
    let filtered = !g.get_query().is_empty() || g.get_filter_id() != 0;
    let report = CACHE.with_borrow_mut(|c| {
        let remaining = c.rows.len().saturating_sub(b);
        if !filtered {
            if remaining <= page * 2 {
                c.refill = true
            }
            if remaining >= page * 4 {
                c.refill = false
            }
        }
        let target = if !filtered && c.refill && count == c.rows.len() {
            (b + 4 * page).min(500)
        } else {
            0
        };
        history::ChatWindow {
            list: c.list_index,
            open: c.list_open,
            peers,
            target,
        }
    });
    PIPE.with_borrow(|p| {
        if let Some(ch) = p.as_ref().and_then(std::rc::Weak::upgrade) {
            ch.borrow().reports.post(|mail| mail.chats = Some(report));
        }
    });
}
fn filter(g: &Telegram) {
    let query = g.get_query().to_lowercase();
    let rows = CACHE.with_borrow(|c| {
        c.rows
            .iter()
            .filter(|r| g.get_filter_id() == 0 || r.category + 1 == g.get_filter_id())
            .filter(|r| query.is_empty() || r.title.to_lowercase().contains(&query))
            .cloned()
            .collect::<Vec<_>>()
    });
    CACHE.with_borrow_mut(|c| {
        c.filtered_positions = rows.iter().enumerate().map(|(i, r)| (r.id, i)).collect();
        c.dialog_positions = c.rows.iter().enumerate().map(|(i, r)| (r.id, i)).collect();
    });
    let recent = rows.iter().take(5).cloned().collect::<Vec<_>>();
    if g.get_recent().iter().ne(recent.iter().cloned()) {
        g.set_recent(ModelRc::new(VecModel::from(recent)));
    }
    let model = g.get_rows();
    if let Some(old) = model
        .as_any()
        .downcast_ref::<VecModel<ListItem>>()
        .filter(|old| old.row_count() <= rows.len())
    {
        let count = old.row_count();
        let mut rows = rows.into_iter();
        for (i, r) in rows.by_ref().take(count).enumerate() {
            if old.row_data(i).as_ref() != Some(&r) {
                old.set_row_data(i, r);
            }
        }
        // One notification per loaded page, even on an empty list.
        if rows.len() != 0 {
            old.extend(rows);
        }
    } else {
        g.set_rows(ModelRc::new(VecModel::from(rows)));
    }
    pictures::dialogs(g);
    publish_band(g);
}
fn to_image(img: &image::RgbaImage) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        img.as_raw(),
        img.width(),
        img.height(),
    ))
}
fn open_id() -> u64 {
    CACHE.with_borrow(|c| c.open)
}
fn change_chat(g: &Telegram, next: i32) {
    let previous = g.get_selected();
    let draft = CACHE.with_borrow_mut(|c| {
        c.navigation = c.navigation.wrapping_add(1);
        if previous != 0 {
            c.drafts.insert(previous, g.get_draft());
        }
        c.drafts.remove(&next).unwrap_or_default()
    });
    g.set_draft(draft);
    CACHE.with_borrow_mut(|c| {
        c.thumbs.clear();
        c.thumb_rows.clear();
        c.message_rows.clear();
        c.portrait_rows.clear();
        c.open = c.open.wrapping_add(1);
    });
    g.set_selected(next);
    g.set_revision(0);
    g.set_more(false);
    if next != 0 {
        g.set_group_chat(false);
        g.set_messages(ModelRc::default());
    }
}
fn time_label(ts: i64, short: bool) -> String {
    if ts <= 0 {
        return String::new();
    }
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| {
            let local = d.with_timezone(&chrono::Local);
            let same = local.date_naive() == chrono::Local::now().date_naive();
            local
                .format(if short || same { "%H:%M" } else { "%d.%m" })
                .to_string()
        })
        .unwrap_or_default()
}
use std::{cell::RefCell, rc::Rc, thread::JoinHandle};

/// User commands are never dropped: the queue has no capacity limit, so
/// `send` fails only after the TDLib worker has stopped. Lossy scroll state
/// goes through `reports` instead and is coalesced there.
#[derive(Default)]
struct Channel {
    reports: history::Reports,
    sender: Option<mpsc::Sender<Command>>,
    worker: Option<JoinHandle<()>>,
}
impl Channel {
    fn stop(&mut self) {
        if let Some(tx) = self.sender.take() {
            let _ = tx.send(Command::Stop);
            self.reports.waker().wake();
        }
    }
    fn send(&self, c: Command) -> bool {
        let sent = self.sender.as_ref().is_some_and(|s| s.send(c).is_ok());
        if sent {
            self.reports.waker().wake();
        }
        sent
    }
}
pub struct Session(Rc<RefCell<Channel>>);
impl Drop for Session {
    fn drop(&mut self) {
        player::shutdown();
        let mut channel = self.0.borrow_mut();
        channel.stop();
        if let Some(worker) = channel.worker.take() {
            let _ = worker.join();
        }
    }
}

fn stage_ui(g: &Telegram, s: State) {
    let (phase,heading,description,hint,secret)=match s{
        State::Starting=>("","Запуск TDLib","Открываем локальное хранилище…","",false),
        State::WaitingForParameters=>("key","Локальная база","Введите прежнюю фразу один раз. После входа дополнительный пароль локальной базы будет снят.","Фраза для этой базы",true),
        State::WaitingForPhone=>("phone","Номер телефона","SkitGram — неофициальный клиент, использующий Telegram API. Введите номер с кодом страны для входа в Telegram.","+7 …",false),
        State::WaitingForEmail=>("email","Электронная почта","Введите адрес для подтверждения входа.","Адрес почты",false),
        State::WaitingForEmailCode=>("email-code","Код из письма","Введите код, полученный по электронной почте.","Код из письма",true),
        State::WaitingForCode=>("code","Подтвердите вход","Проверьте сообщения Telegram на других устройствах или SMS. Никому не передавайте этот код.","Код подтверждения",true),
        State::WaitingForPassword=>("password","Двухэтапная проверка","Введите облачный пароль Telegram.","Пароль Telegram",true),
        State::Ready=>("ready","","","",false),
        State::LoggingOut=>("","Завершение сеанса","Дождитесь закрытия базы.","",false),
        _=>("","Дополнительная проверка","Этот способ входа пока не поддерживается. Используйте существующий аккаунт с входом по номеру.","",false),
    };
    g.set_ready(s == State::Ready);
    g.set_busy(false);
    g.set_notice(
        if cfg!(debug_assertions) && s == State::Ready {
            "Загружаем чаты…"
        } else {
            ""
        }
        .into(),
    );
    g.set_phase(phase.into());
    g.set_heading(heading.into());
    g.set_description(description.into());
    g.set_hint(hint.into());
    g.set_secret(secret);
}
fn clear(g: &Telegram) {
    g.set_connection("".into());
    CACHE.with_borrow_mut(|c| *c = Cache::default());
    g.set_saved_id(0);
    g.set_peer_open(false);
    g.set_peer_info("".into());
    g.set_account(Default::default());
    g.set_phone("".into());
    g.set_letter("".into());
    g.set_premium("".into());
    g.set_sessions("".into());
    g.set_storage("".into());
    g.set_folder_title("".into());
    g.set_folders(Default::default());
    g.set_alerts(Default::default());
    g.set_call_sheet(false);
    g.set_call_edit(false);
    g.set_call_confirm(false);
    g.set_link_pending(false);
    g.set_call_link("".into());
    g.set_call_info(false);
    g.set_call_details(Default::default());
    g.set_adding(false);
    g.set_calls(Default::default());
    g.set_contacts(Default::default());
    g.set_contact_letters(Default::default());
    g.set_recent(Default::default());
    g.set_filter_id(0);
    g.set_chat_edit(false);
    g.set_marked(0);
    g.set_archived(0);
    g.set_archive_badge(0);
    g.set_archive_known(false);
    g.set_archived_title("".into());
    g.set_list_loading(false);
    g.set_archive(false);
    g.set_expanded(false);
    g.set_peek(false);
    g.set_picker(false);
    g.set_confirm_key(false);
    g.set_confirm_photo(false);
    g.set_legacy(false);
    g.set_section(-1);
    g.set_editing(false);
    g.set_profile_ready(false);
    g.set_saving(false);
    g.set_query("".into());
    g.set_draft("".into());
    g.set_tab(0);
    g.set_revision(0);
    g.set_photo(Image::default());
    g.set_my_photo(Image::default());
    g.set_my_name("".into());
    g.set_username("".into());
    g.set_devices("—".into());
    g.set_ttl("—".into());
    g.set_privacy("—".into());
    g.set_unread("".into());
    g.set_epoch(g.get_epoch().wrapping_add(1));
    g.set_opened(false);
    g.set_ready(false);
    g.set_confirm_logout(false);
    g.set_rows(ModelRc::default());
    g.set_messages(ModelRc::default());
    g.set_selected(0);
    g.set_title("".into());
    g.set_more(false);
}
fn person(id: i32, title: String, s: String) -> ListItem {
    ListItem {
        id,
        initials: title.chars().take(1).collect::<String>().into(),
        title: title.into(),
        preview: s.into(),
        ..Default::default()
    }
}
#[cfg(feature = "history-lab")]
#[path = "lab.rs"]
pub mod lab;
fn index_messages(g: &Telegram) {
    let model = g.get_messages();
    CACHE.with_borrow_mut(|c| {
        c.message_rows.clear();
        c.thumb_rows.clear();
        c.portrait_rows.clear();
        for (i, m) in model.iter().enumerate() {
            if let Ok(mid) = m.key.parse() {
                c.message_rows.insert(mid, i);
            }
            if m.thumb_id > 0 || m.media_ratio > 0 {
                c.thumb_rows
                    .entry(attachments::Key::row(&m))
                    .or_default()
                    .push(i);
            }
            if m.portrait_id != 0 {
                c.portrait_rows.entry(m.portrait_id).or_default().push(i)
            }
        }
        c.thumbs.retain(|k, _| c.thumb_rows.contains_key(k));
    });
}
fn update_thumb(ui: &MainWindow, key: attachments::Key, image: Option<Image>) {
    let rows = CACHE.with_borrow_mut(|c| {
        let indices = c.thumb_rows.get(&key)?.clone();
        if let Some(img) = &image {
            c.thumbs.insert(key, img.clone());
        } else {
            c.thumbs.remove(&key);
        }
        Some(indices)
    });
    let model = ui.global::<Telegram>().get_messages();
    for i in rows.into_iter().flatten() {
        if let Some(mut row) = model
            .row_data(i)
            .filter(|m| attachments::Key::row(m) == key)
        {
            row.thumb = image.clone().unwrap_or_default();
            if image.is_some() {
                player::upgrade(ui, &row);
            }
            model.set_row_data(i, row);
        }
    }
}
fn display(ui: &MainWindow, update: Update) {
    let g = ui.global::<Telegram>();
    match update {
        Update::Gallery(e, k, data) => vault::receive(ui, e, &k, data),
        Update::GalleryImage(e, id, img, _permit) => vault::image(ui, e, id, img),
        Update::Player(ticket, path, image) => player::open(ui, ticket, path, image),
        Update::Profile(p) => {
            g.set_account(crate::Account {
                first: p.first.clone().into(),
                last: p.last.into(),
                handle: if p.username.is_empty() {
                    String::new()
                } else {
                    format!("@{}", p.username)
                }
                .into(),
                bio: p.bio.into(),
                birthday: p.birth.into(),
                tint: 0,
            });
            g.set_letter(p.first.chars().take(1).collect::<String>().into());
            g.set_phone(
                if p.phone.is_empty() {
                    String::new()
                } else {
                    format!("+{}", p.phone)
                }
                .into(),
            );
            g.set_premium(
                if p.premium {
                    "Подключён"
                } else {
                    "Не подключён"
                }
                .into(),
            );
            g.set_profile_ready(true);
        }
        Update::Save(ok, text) => {
            g.set_saving(false);
            if ok {
                g.set_editing(false)
            }
            g.set_notice(text.into())
        }
        Update::Alert(i, on) => {
            let mut rows = g.get_alerts().iter().collect::<Vec<_>>();
            rows.resize(3, "…".into());
            if let Some(v) = rows.get_mut(i as usize) {
                *v = if on { "Вкл." } else { "Выкл." }.into()
            }
            g.set_alerts(ModelRc::new(VecModel::from(rows)))
        }
        Update::Folders(names) => g.set_folders(ModelRc::new(VecModel::from(
            names.into_iter().map(Into::into).collect::<Vec<_>>(),
        ))),
        Update::Calls(rows) => {
            let old = g.get_calls();
            let marked = old
                .iter()
                .filter(|r| r.marked)
                .map(|r| (r.id, r.log_key))
                .collect::<Vec<_>>();
            let rows = rows
                .into_iter()
                .map(|(id, title, label, date, key, photo, missed, outgoing)| {
                    let mut row = person(id, title, label);
                    row.log_key = key.to_string().into();
                    row.marked = marked.contains(&(id, row.log_key.clone()));
                    row.time = time_label(date, false).into();
                    row.missed = missed;
                    row.outgoing_call = outgoing;
                    row.peer_badge = photo.to_string().into();
                    row.photo =
                        CACHE.with_borrow(|c| c.photos.get(&photo).cloned().unwrap_or_default());
                    row
                })
                .collect::<Vec<_>>();
            g.set_log_count(rows.iter().filter(|r| r.marked).count() as i32);
            g.set_calls(ModelRc::new(VecModel::from(rows)));
            pictures::calls(&g);
        }
        Update::RemovedCalls(id, keys) => {
            let keep = g
                .get_calls()
                .iter()
                .filter(|r| {
                    r.id != id || !r.log_key.parse::<i64>().is_ok_and(|k| keys.contains(&k))
                })
                .collect::<Vec<_>>();
            g.set_calls(ModelRc::new(VecModel::from(keep)));
            pictures::calls(&g);
        }
        Update::CallLink(link) => {
            g.set_link_pending(false);
            if link.is_empty() {
                g.set_notice("Не удалось создать ссылку".into());
            } else if g.get_call_sheet() {
                g.set_call_link(link.into());
            }
        }
        Update::Contacts(rows) => {
            let old = g.get_contacts();
            let marked = old
                .iter()
                .filter(|r| r.marked)
                .map(|r| r.id)
                .collect::<Vec<_>>();
            let rows = rows
                .into_iter()
                .map(|(id, title, status, photo)| {
                    let mut row = person(id, title, status);
                    row.initials = row.initials.to_uppercase().into();
                    row.online = row.preview == "в сети";
                    row.marked = marked.contains(&id);
                    row.peer_badge = photo.to_string().into();
                    row.photo =
                        CACHE.with_borrow(|c| c.photos.get(&photo).cloned().unwrap_or_default());
                    row
                })
                .collect::<Vec<_>>();
            let mut letters = rows.iter().map(|r| r.initials.clone()).collect::<Vec<_>>();
            letters.dedup();
            g.set_contact_letters(ModelRc::new(VecModel::from(letters)));
            g.set_chosen(rows.iter().filter(|r| r.marked).count() as i32);
            g.set_contacts(ModelRc::new(VecModel::from(rows)));
            pictures::contacts(&g);
        }
        Update::Open(id, title) => {
            g.set_picker(false);
            g.invoke_navigate(0);
            g.invoke_select(id, title.into());
        }
        Update::ArchiveCount(total, unread) => {
            g.set_archive_known(true);
            g.set_archived(total);
            g.set_archive_badge(unread);
        }
        Update::Archive(n, s) => {
            if !g.get_archive_known() {
                g.set_archived(n);
            }
            g.set_archived_title(s.into())
        }
        Update::Legacy(value) => g.set_legacy(value),
        Update::Stage(s) => {
            ui.invoke_dismiss_input();
            stage_ui(&g, s)
        }
        Update::Notice(text) => {
            g.set_busy(false);
            g.set_notice(text.into())
        }
        Update::Connection(label) => g.set_connection(label.into()),
        Update::Status(h, s, group) => {
            if h == g.get_selected() {
                g.set_group_chat(group);
                g.set_subtitle(s.into())
            }
        }
        Update::Thumb(open, key, img, _permit) => {
            if open == open_id() {
                update_thumb(ui, key, Some(to_image(&img)))
            }
        }
        Update::Evict(open, keys) => {
            if open == open_id() {
                for k in keys {
                    update_thumb(ui, k, None)
                }
            }
        }
        Update::Peer(h, s) => {
            if g.get_peer_open() && g.get_selected() == h {
                g.set_peer_info(s.into())
            }
        }
        Update::Me(name, handle, id, saved) => {
            g.set_saved_id(saved);
            g.set_my_name(name.into());
            g.set_username(handle.into());
            g.set_my_photo(CACHE.with_borrow_mut(|c| {
                c.me = id;
                c.photos.get(&id).cloned().unwrap_or_default()
            }));
        }
        Update::Settings(key, value) => match key {
            "storage" => g.set_storage(value.into()),
            "sessions" => g.set_sessions(value.into()),
            "devices" => g.set_devices(value.into()),
            "privacy" => g.set_privacy(value.into()),
            "ttl" => g.set_ttl(value.into()),
            _ => {}
        },
        Update::Rejected(h, text) => {
            let restore = |draft: slint::SharedString| {
                if draft.is_empty() {
                    text.clone().into()
                } else {
                    format!("{text}\n{draft}").into()
                }
            };
            if g.get_selected() == h {
                g.set_draft(restore(g.get_draft()))
            } else {
                CACHE.with_borrow_mut(|c| {
                    let draft = c.drafts.remove(&h).unwrap_or_default();
                    c.drafts.insert(h, restore(draft));
                });
            }
            g.set_notice("Не отправлено. Текст возвращён в черновик.".into());
        }
        Update::Photo(id, rgba, evicted, _permit) => {
            if let Some(old) = evicted {
                pictures::publish(ui, old, None);
            }
            let image = Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                &rgba, 128, 128,
            ));
            pictures::publish(ui, id, Some(image));
        }
        Update::Rows(index, open, rows) => dialog_rows::apply(&g, index, open, rows),
        Update::Invalidate(h) => CACHE.with_borrow_mut(|c| {
            c.recent.retain(|(id, _, _)| *id != h);
            c.latest.remove(&h);
        }),
        Update::History(patch) => projection::apply(ui, patch),
        Update::End(text) => {
            vault::reset(&ui.global::<crate::Vault>());
            player::reset(ui);
            timeline::reset(ui);
            clear(&g);
            g.set_heading(text.into());
            g.set_description("Откройте Telegram для продолжения.".into());
            g.set_hint("".into());
            g.set_notice("".into());
        }
    }
}

#[path = "emoji.rs"]
mod emoji;
pub fn bind(ui: &MainWindow, base: Option<PathBuf>) -> Session {
    ui.global::<crate::Emoji>().on_parts(emoji::parts);
    #[cfg(all(feature = "public-client", not(target_os = "android")))]
    let base = base.map(|p| p.join("SkitGramPublic"));
    let channel = Rc::new(RefCell::new(Channel::default()));
    let g = ui.global::<Telegram>();
    #[cfg(target_os = "windows")]
    {
        let weak = ui.as_weak();
        ui.global::<crate::EditorKeys>().on_shortcut(move |key| {
            // Feed the native editor its canonical shortcut without touching
            // the draft or replacing its cursor, selection or undo stack.
            let text = match key.as_str() {
                "я" | "Я" | "Z" | "\u{1a}" => "z",
                "н" | "Н" | "Y" | "\u{19}" => "y",
                "\u{1}" => "a",
                _ => return false,
            };
            let Some(ui) = weak.upgrade() else {
                return false;
            };
            ui.window()
                .dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.into() });
            true
        });
    }
    PIPE.set(Some(Rc::downgrade(&channel)));
    timeline::bind(ui, channel.clone());
    player::bind(ui, channel.clone(), base.clone());
    ui.global::<crate::Vault>().on_fade(vault::fade);
    selection::bind(ui, channel.clone());
    crate::presentation::bind(ui);
    g.set_available(true);
    if let Some(base) = base.as_ref() {
        let path = if cfg!(target_os = "android") {
            base.clone()
        } else {
            base.join("SkitGram")
        }
        .join("profile-upload.jpg");
        photo::bind(ui, path.clone());
        let pipe = channel.clone();
        let weak = ui.as_weak();
        g.on_upload(move || {
            let Some(ui) = weak.upgrade() else { return };
            let v = ui.global::<crate::Vault>();
            if v.get_posting() {
                v.set_posting(false);
                pipe.borrow().send(Command::PostPhoto(path.clone()));
            } else {
                pipe.borrow().send(Command::Avatar(path.clone()));
            }
        });
    } else {
        g.set_notice("Нет доступа к локальному хранилищу".into())
    }
    if let Some(path) = base
        .as_ref()
        .map(|p| p.join("SkitGram").join("manual-read"))
    {
        g.set_read_enabled(!path.exists());
        let weak = ui.as_weak();
        g.on_toggle_read(move || {
            if let Some(ui) = weak.upgrade() {
                let g = ui.global::<Telegram>();
                let result = if g.get_read_enabled() {
                    std::fs::write(&path, b"manual")
                } else {
                    std::fs::remove_file(&path)
                };
                if result.is_ok() {
                    g.set_read_enabled(!g.get_read_enabled())
                } else {
                    g.set_notice("Не удалось сохранить настройку".into())
                }
            }
        });
    }
    if let Some(path) = base.as_ref().map(|p| p.join("SkitGram/text-size")) {
        g.set_text_offset(
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0)
                .clamp(-2, 2),
        );
        let weak = ui.as_weak();
        g.on_resize_text(move |size| {
            if let Some(ui) = weak.upgrade() {
                let g = ui.global::<Telegram>();
                if std::fs::write(&path, size.to_string()).is_ok() {
                    g.set_text_offset(size)
                } else {
                    g.set_notice("Не удалось сохранить настройку".into())
                }
            }
        });
    }
    let weak = ui.as_weak();
    let pipe = channel.clone();
    g.on_start(move || {
        let (Some(ui), Some(base)) = (weak.upgrade(), base.as_ref()) else {
            return;
        };
        pipe.borrow_mut().stop();
        ui.invoke_dismiss_input();
        let g = ui.global::<Telegram>();
        vault::reset(&ui.global::<crate::Vault>());
        player::reset(&ui);
        timeline::reset(&ui);
        clear(&g);
        g.set_opened(true);
        stage_ui(&g, State::Starting);
        let epoch = g.get_epoch();
        let window = ui.as_weak();
        let dir = base.join("SkitGram").join("account-1");
        #[cfg(feature = "public-client")]
        let dir = dir.join(app_credentials().0.to_string());
        let (tx, rx) = mpsc::channel();
        let mut ch = pipe.borrow_mut();
        ch.sender = Some(tx);
        ch.reports = Default::default();
        let reports = ch.reports.clone();
        ch.worker = Some(std::thread::spawn(move || {
            let emit = |u| {
                let _ = window.upgrade_in_event_loop(move |ui| {
                    let g = ui.global::<Telegram>();
                    if g.get_opened() && g.get_epoch() == epoch {
                        display(&ui, u)
                    }
                });
            };
            let end = run(dir, rx, &emit, false, reports);
            emit(Update::End(end));
        }));
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_submit(move |value| {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<Telegram>();
        if g.get_busy() {
            return;
        }
        let input = value.to_string();
        let command = match g.get_phase().as_str() {
            "key" => Command::Unlock(input),
            "phone" => Command::Submit(State::WaitingForPhone, input),
            "email" => Command::Submit(State::WaitingForEmail, input),
            "email-code" => Command::Submit(State::WaitingForEmailCode, input),
            "code" => Command::Submit(State::WaitingForCode, input),
            "password" => Command::Submit(State::WaitingForPassword, input),
            _ => return,
        };
        if pipe.borrow().send(command) {
            g.set_busy(true);
            g.set_notice("".into())
        } else {
            g.set_notice("Клиент занят. Повторите попытку.".into())
        }
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_select(move |h, title| {
        let Some(ui) = weak.upgrade() else { return };
        if pipe
            .borrow()
            .send(Command::History(h, open_id().wrapping_add(1)))
        {
            let g = ui.global::<Telegram>();
            ui.invoke_dismiss_input();
            ui.global::<Pick>().invoke_reset();
            player::reset(&ui);
            timeline::reset(&ui);
            change_chat(&g, h);
            g.set_photo(Default::default());
            g.set_initials(title.chars().take(1).collect::<String>().into());
            g.set_subtitle("".into());
            if let Some(row) = g.get_rows().iter().find(|r| r.id == h) {
                g.set_photo(row.photo);
                g.set_group_chat(row.category == 1);
                g.set_initials(row.initials);
                g.set_subtitle(
                    match row.category {
                        1 => "группа",
                        2 => "канал",
                        _ => "личный чат",
                    }
                    .into(),
                );
            }
            g.set_title(title);
            g.set_more(false);
            let initial = CACHE.with_borrow(|c| {
                c.recent
                    .iter()
                    .find(|(id, t, _)| *id == h && t.elapsed() < Duration::from_secs(120))
                    .map(|(_, _, items)| items.clone())
                    .unwrap_or_else(|| c.latest.get(&h).cloned().into_iter().collect())
            });
            g.set_messages(ModelRc::new(VecModel::from(initial)));
            index_messages(&g);
            g.set_notice("".into());
        }
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            let g = ui.global::<Telegram>();
            let h = g.get_selected();
            if pipe.borrow().send(if h > 0 {
                Command::History(h, open_id().wrapping_add(1))
            } else {
                Command::Refresh
            }) {
                if h > 0 {
                    player::reset(&ui);
                    CACHE.with_borrow_mut(|c| c.open = c.open.wrapping_add(1));
                    g.set_revision(0);
                }
                g.set_notice(
                    if h > 0 {
                        "Загружаем сообщения…"
                    } else if cfg!(debug_assertions) {
                        "Загружаем чаты…"
                    } else {
                        ""
                    }
                    .into(),
                );
            }
        }
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_send(move |h, text| {
        let Some(ui) = weak.upgrade() else {
            return false;
        };
        let g = ui.global::<Telegram>();
        if !g.get_ready() || g.get_tab() != 0 || h == 0 || g.get_selected() != h {
            return false;
        }
        let s: String = text.into();
        if s.trim().is_empty() || s.chars().count() > 4096 {
            return false;
        }
        let pick = ui.global::<Pick>();
        // A message picked with "Изменить" is replaced instead of sending a new one.
        if let Ok(id) = pick.get_edit_key().parse::<i64>() {
            let ok = pipe.borrow().send(Command::Message(h, id, MessageOp::Edit(s)));
            if ok {
                pick.set_edit_key("".into());
                pick.set_edit_text("".into());
            }
            return ok;
        }
        let ok = pipe
            .borrow()
            .send(Command::Send(h, s, pick.get_reply().parse().ok()));
        if ok {
            pick.set_reply("".into());
        }
        ok
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_seen(move |h, rev| {
        let Some(ui) = weak.upgrade() else {
            return false;
        };
        let g = ui.global::<Telegram>();
        if !g.get_read_enabled()
            || !g.get_opened()
            || !g.get_ready()
            || g.get_tab() != 0
            || g.get_selected() != h
            || !i_slint_core::window::WindowInner::from_pub(ui.window()).active()
        {
            return false;
        }
        let Some(ids) = timeline::seen(&ui) else {
            return false;
        };
        ids.is_empty()
            || pipe
                .borrow()
                .send(Command::Seen(h, open_id(), rev as u32, ids))
    });
    let weak = ui.as_weak();
    let portraits = channel.clone();
    let directory = ui.as_weak();
    g.on_directory_band(move |calls, missed, indexed, query, start, count| {
        let Some(ui) = directory.upgrade() else {
            return;
        };
        let g = ui.global::<Telegram>();
        let rows = if calls {
            g.get_calls()
        } else {
            g.get_contacts()
        };
        let top = (start - 4).max(0) * 62;
        let bottom = (start + count + 3) * 62;
        let needle = query.trim().to_lowercase();
        let mut y = 0;
        let mut previous = None;
        let mut files = Vec::new();
        // Direct lookup for the common fixed-height, unfiltered list.
        let skip = if !indexed && needle.is_empty() && (!calls || !missed) {
            top / 62
        } else {
            0
        };
        y += skip * 62;
        for i in skip as usize..rows.row_count() {
            if y >= bottom {
                break;
            }
            let Some(row) = rows.row_data(i) else {
                continue;
            };
            if calls && missed && !row.missed {
                continue;
            }
            if !calls && !needle.is_empty() && !row.title.to_lowercase().contains(&needle) {
                continue;
            }
            if indexed && previous.as_ref() != Some(&row.initials) {
                y += 24;
                previous = Some(row.initials);
            }
            y += 62;
            if y <= top || row.photo.size().width != 0 {
                continue;
            }
            if let Ok(id) = row.peer_badge.parse::<i64>() {
                if id > 0 {
                    files.push(id);
                }
            }
        }
        let current = portraits.borrow();
        current.reports.post(|mail| {
            let free = 96usize.saturating_sub(mail.portraits.len());
            mail.portraits.extend(files.into_iter().take(free));
        });
    });
    g.on_chat_window(move |a, b, page, n| {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<Telegram>();
        if n > 0 && n as usize == g.get_rows().row_count() {
            CACHE.with_borrow_mut(|c| {
                c.band = (
                    a.max(0) as usize,
                    b.max(0) as usize,
                    page.clamp(1, 100) as usize,
                )
            });
            publish_band(&g);
        }
    });
    let weak = ui.as_weak();
    g.on_dismiss(move || {
        if let Some(ui) = weak.upgrade() {
            ui.invoke_dismiss_input()
        }
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_save(move |a| {
        if let Some(ui) = weak.upgrade() {
            let g = ui.global::<Telegram>();
            if !g.get_saving() && g.get_profile_ready() {
                ui.invoke_dismiss_input();
                let p = Profile {
                    first: a.first.trim().into(),
                    last: a.last.trim().into(),
                    bio: a.bio.to_string(),
                    birth: a.birthday.trim().into(),
                    username: a.handle.trim().trim_start_matches('@').into(),
                    ..Default::default()
                };
                g.set_saving(pipe.borrow().send(Command::Save(p)));
            }
        }
    });
    let pipe = channel.clone();
    g.on_toggle_alert(move |i| {
        pipe.borrow().send(Command::Toggle(i));
    });
    let pipe = channel.clone();
    g.on_remove_key(move || {
        pipe.borrow().send(Command::RemoveKey);
    });
    let pipe = channel.clone();
    g.on_open_saved(move || {
        pipe.borrow().send(Command::Saved);
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_add_by_name(move |name| {
        let name = name.trim().trim_start_matches('@');
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            pipe.borrow().send(Command::AddByName(name.to_owned()));
        } else if let Some(ui) = weak.upgrade() {
            ui.global::<Telegram>()
                .set_notice("Проверьте имя пользователя".into());
        }
    });
    let pipe = channel.clone();
    g.on_load_people(move || {
        pipe.borrow().send(Command::Contacts);
    });
    let weak = ui.as_weak();
    g.on_letter_offset(move |initial| {
        let Some(ui) = weak.upgrade() else { return 0 };
        let g = ui.global::<Telegram>();
        let mut previous = None;
        let mut y = 0;
        for row in g.get_contacts().iter() {
            if row.initials == initial {
                return y;
            }
            if previous.as_ref() != Some(&row.initials) {
                y += 24;
            }
            previous = Some(row.initials);
            y += 62;
        }
        0
    });
    g.on_matches_name(|name, q| name.to_lowercase().contains(&q.trim().to_lowercase()));
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_directory_action(move |kind, index| {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<Telegram>();
        let contacts = g.get_contacts();
        let logs = g.get_calls();
        let toggle = |model: &ModelRc<ListItem>| {
            if let Some(mut item) = model.row_data(index as usize) {
                item.marked = !item.marked;
                model.set_row_data(index as usize, item);
            }
        };
        let clear = |model: &ModelRc<ListItem>| {
            for (i, mut row) in model.iter().enumerate() {
                if row.marked {
                    row.marked = false;
                    model.set_row_data(i, row);
                }
            }
        };
        match kind.as_str() {
            "select" => toggle(&contacts),
            "mark" => toggle(&logs),
            "reset" => {
                clear(&logs);
                g.set_call_confirm(false);
            }
            "new" => {
                clear(&contacts);
                g.set_call_link("".into());
                g.set_call_sheet(true);
                pipe.borrow().send(Command::Contacts);
            }
            "link" => {
                if !g.get_link_pending() && pipe.borrow().send(Command::CallLink) {
                    g.set_link_pending(true);
                }
            }
            "invite" => {
                let ids = contacts
                    .iter()
                    .filter(|r| r.marked)
                    .map(|r| r.id)
                    .collect::<Vec<_>>();
                let link = g.get_call_link().to_string();
                if !ids.is_empty()
                    && link.starts_with("https://t.me/")
                    && pipe.borrow().send(Command::Invite(ids, link))
                {
                    g.set_call_sheet(false);
                    g.set_notice("Приглашения переданы на отправку".into());
                }
            }
            "delete" => {
                let keys = logs
                    .iter()
                    .filter(|r| r.marked && (!g.get_missed_only() || r.missed))
                    .filter_map(|r| Some((r.id, r.log_key.parse().ok()?)))
                    .collect::<Vec<_>>();
                if !keys.is_empty() && pipe.borrow().send(Command::RemoveCalls(keys)) {
                    g.set_call_edit(false);
                    clear(&logs);
                }
                g.set_call_confirm(false);
            }
            "all" => {
                for (i, mut row) in logs.iter().enumerate() {
                    row.marked = !g.get_missed_only() || row.missed;
                    logs.set_row_data(i, row);
                }
            }
            "sort" => {
                let mut rows = contacts.iter().collect::<Vec<_>>();
                rows.sort_by_cached_key(|r| (index == 1 && !r.online, r.title.to_lowercase()));
                g.set_contacts(ModelRc::new(VecModel::from(rows)));
                pictures::contacts(&g);
            }
            _ => {}
        }
        g.set_chosen(contacts.iter().filter(|r| r.marked).count() as i32);
        g.set_log_count(logs.iter().filter(|r| r.marked).count() as i32);
    });
    let pipe = channel.clone();
    g.on_load_calls(move || {
        pipe.borrow().send(Command::Calls);
    });
    let pipe = channel.clone();
    g.on_open_user(move |i| {
        pipe.borrow().send(Command::Contact(i));
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_find_contacts(move || {
        if let Some(ui) = weak.upgrade() {
            ui.global::<Telegram>().set_picker(true);
            pipe.borrow().send(Command::Contacts);
        }
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_change_list(move |i| {
        if let Some(ui) = weak.upgrade() {
            let g = ui.global::<Telegram>();
            let open = CACHE.with_borrow(|c| c.list_open.wrapping_add(1));
            if !pipe.borrow().send(Command::List(i, open)) {
                g.set_notice("Клиент занят. Повторите попытку.".into());
                return;
            }
            let loading = CACHE.with_borrow_mut(|c| {
                c.list_open = open;
                c.refill = false;
                c.band = (0, c.band.2, c.band.2);
                if c.list_index != i {
                    pictures::switch(c, i);
                }
                c.rows.is_empty()
            });
            g.set_list_loading(loading);
            g.set_archive(i == -1);
            g.set_query("".into());
            g.set_filter_id(0);
            // Clearing marks already publishes the new filtered list.
            g.invoke_batch(crate::ChatAction::Clear, 0, 0);
        }
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_batch(move |kind, id, delta| {
        if let Some(ui) = weak.upgrade() {
            use crate::ChatAction::*;
            let g = ui.global::<Telegram>();
            if kind == Toggle {
                let position = CACHE.with_borrow_mut(|c| {
                    let &i = c.dialog_positions.get(&id)?;
                    let &visible = c.filtered_positions.get(&id)?;
                    let row = c.rows.get_mut(i).filter(|r| r.id == id)?;
                    if !c.marked.insert(id) {
                        c.marked.remove(&id);
                    }
                    row.marked = c.marked.contains(&id);
                    Some((visible, row.clone(), c.marked.len()))
                });
                if let Some((index, row, count)) = position {
                    g.set_marked(count as i32);
                    for model in [g.get_rows(), g.get_recent()] {
                        if model.row_data(index).is_some_and(|r| r.id == id) {
                            model.set_row_data(index, row.clone());
                        }
                    }
                }
                return;
            }
            let n = CACHE.with_borrow_mut(|c| {
                match kind {
                    Toggle => unreachable!(),
                    Clear => c.marked.clear(),
                    Reorder => {
                        pipe.borrow().send(Command::Batch(kind, vec![id], delta));
                    }
                    _ => {
                        pipe.borrow()
                            .send(Command::Batch(kind, c.marked.drain().collect(), delta));
                    }
                }
                for row in &mut c.rows {
                    row.marked = c.marked.contains(&row.id)
                }
                c.marked.len()
            });
            g.set_marked(n as i32);
            filter(&g)
        }
    });
    let weak = ui.as_weak();
    g.on_filter(move || {
        if let Some(ui) = weak.upgrade() {
            filter(&ui.global::<Telegram>());
        }
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    ui.global::<crate::Timeline>().on_retry(move || {
        if let Some(ui) = weak.upgrade() {
            if !pipe.borrow().send(Command::Retry(open_id())) {
                ui.global::<Telegram>()
                    .set_notice("Клиент занят. Повторите попытку.".into())
            }
        }
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    ui.global::<crate::Vault>()
        .on_marked(|s, n| s.split(',').any(|x| x.parse::<i32>() == Ok(n)));
    ui.global::<crate::Vault>().on_toggle(|s, n| {
        let mut ids = s
            .split(',')
            .filter_map(|x| x.parse::<i32>().ok())
            .collect::<Vec<_>>();
        if ids.contains(&n) {
            ids.retain(|i| *i != n)
        } else {
            ids.push(n)
        }
        ids.iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(",")
            .into()
    });
    ui.global::<crate::Vault>().on_subset(|rows, key| {
        let mut items = rows
            .iter()
            .filter(|r| key == "reverse" || r.albums.contains(key.as_str()))
            .collect::<Vec<_>>();
        if key == "reverse" {
            items.sort_by_key(|r| r.date);
        }
        ModelRc::new(VecModel::from(items))
    });
    ui.global::<crate::Vault>().on_request(move |k, arg| {
        let Some(ui) = weak.upgrade() else { return };
        let v = ui.global::<crate::Vault>();
        if k == "open" {
            vault::reset(&v);
        }
        pipe.borrow().send(Command::Gallery(
            v.get_epoch(),
            v.get_owner(),
            k.to_string(),
            arg.to_string(),
        ));
    });
    let pipe = channel.clone();
    g.on_peer(move |h| {
        pipe.borrow().send(Command::Peer(h));
    });
    let pipe = channel.clone();
    g.on_settings(move || {
        pipe.borrow().send(Command::Settings);
    });
    let pipe = channel.clone();
    g.on_logout(move || {
        pipe.borrow().send(Command::Logout);
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_back(move || {
        let Some(ui) = weak.upgrade() else { return };
        let recorder = ui.global::<crate::Recorder>();
        if recorder.get_showing() {
            if recorder.get_menu() {
                recorder.set_menu(false)
            } else if recorder.get_album() {
                recorder.set_album(false)
            } else {
                recorder.invoke_viewer(0)
            }
            return;
        }
        ui.invoke_dismiss_input();
        let g = ui.global::<Telegram>();
        let pick = ui.global::<Pick>();
        // System back first closes an open message menu.
        if pick.get_menu() >= 0 {
            pick.invoke_close_menu();
            return;
        }
        let v = ui.global::<crate::Vault>();
        if g.get_peer_open() || g.get_tab() == 3 || g.get_tab() == 2 {
            if v.get_panel() != 0 {
                v.set_panel(0);
                return;
            }
            if v.get_large() {
                v.set_large(false);
                return;
            }
        }
        if ui.global::<crate::Recorder>().get_busy() {
            ui.global::<crate::Recorder>().invoke_stop(false);
            return;
        }
        if pick.get_panel() != 0 {
            pick.set_panel(0);
            return;
        }
        if pick.get_count() > 0 {
            pick.invoke_act("cancel".into());
            return;
        }
        if g.get_confirm_key() || g.get_confirm_photo() {
            g.set_confirm_key(false);
            g.set_confirm_photo(false)
        } else if g.get_peer_open() {
            g.set_peer_open(false)
        } else if g.get_call_info() {
            g.set_call_info(false)
        } else if g.get_adding() {
            g.set_adding(false)
        } else if g.get_call_sheet() {
            g.set_call_sheet(false)
        } else if g.get_call_confirm() {
            g.set_call_confirm(false)
        } else if g.get_call_edit() {
            g.set_call_edit(false);
            g.invoke_directory_action("reset".into(), 0);
        } else if g.get_picker() {
            g.set_picker(false)
        } else if g.get_confirm_logout() {
            g.set_confirm_logout(false)
        } else if g.get_saving() {
            return;
        } else if g.get_editing() {
            g.set_editing(false)
        } else if g.get_section() >= 0 {
            g.set_section(-1);
            g.set_section_name("".into());
            g.set_tab(2)
        } else if g.get_tab() == 3 {
            g.set_tab(g.get_origin())
        } else if g.get_tab() != 0 {
            g.set_tab(0)
        } else if g.get_selected() != 0 {
            pipe.borrow().send(Command::Back);
            player::reset(&ui);
            change_chat(&g, 0);
            // Keep the outgoing page intact until its slide finishes.
            let window = ui.as_weak();
            let navigation = CACHE.with_borrow(|c| c.navigation);
            let epoch = g.get_epoch();
            slint::Timer::single_shot(std::time::Duration::from_millis(365), move || {
                if let Some(ui) = window.upgrade() {
                    let g = ui.global::<Telegram>();
                    if g.get_selected() == 0
                        && g.get_epoch() == epoch
                        && CACHE.with_borrow(|c| c.navigation == navigation)
                    {
                        g.set_title("".into());
                        g.set_group_chat(false);
                        g.set_messages(ModelRc::default());
                        timeline::reset(&ui);
                    }
                }
            });
            g.set_notice("".into());
        } else if g.get_chat_edit() {
            g.set_chat_edit(false);
            g.invoke_batch(crate::ChatAction::Clear, 0, 0)
        } else if g.get_expanded() {
            g.set_query("".into());
            g.set_filter_id(0);
            g.set_expanded(false)
        } else if g.get_archive() || !g.get_folder_title().is_empty() {
            g.set_folder_title("".into());
            g.invoke_change_list(0)
        } else if !g.get_ready() {
            vault::reset(&ui.global::<crate::Vault>());
            clear(&g);
            pipe.borrow_mut().stop();
        }
    });
    Session(channel)
}

#[cfg(test)]
mod command_queue {
    use super::*;

    #[test]
    fn user_commands_survive_a_busy_worker() {
        let (tx, rx) = mpsc::channel();
        let channel = Channel {
            sender: Some(tx),
            ..Default::default()
        };
        // The old bounded queue held 16 commands and dropped the rest.
        assert!((0..100).all(|_| channel.send(Command::Refresh)));
        assert_eq!(rx.try_iter().count(), 100);
        drop(rx);
        assert!(!channel.send(Command::Refresh));
    }
}
