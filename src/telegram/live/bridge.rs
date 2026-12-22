use super::*;
#[path="sticker_ui.rs"] mod sticker_ui;
#[path = "dialog_rows.rs"]
mod dialog_rows;
#[path = "draft_ui.rs"]
mod draft_ui;
#[path = "pictures.rs"]
mod pictures;
#[path = "player.rs"]
mod player;
#[cfg(all(target_os = "android", feature = "animated-tgs"))]
pub(crate) use player::emoji_lifecycle;
#[path = "projection.rs"]
mod projection;
#[path = "selection.rs"]
mod selection;
pub(super) fn available_reactions(v: &Value) -> Vec<String> { selection::available(v) }
#[path = "timeline.rs"]
mod timeline;
#[path = "vault.rs"]
mod vault;
thread_local! {static PIPE:RefCell<Option<std::rc::Weak<RefCell<Channel>>>>=const{RefCell::new(None)};}
use crate::{AlertState, AuthCopyStage, ConnectionCaptionKind, ListItem, MainWindow, MessageItem, Pick, PresenceSubtitleKind, PresenceSubtitleView, PrivatePresenceKind, Telegram};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
#[derive(Default)]
struct Cache {
    badges: HashMap<i32,i64>,
    folder_ids: Vec<i64>,
    folder_counts: HashMap<i64,i32>,
    navigation: u64,
    open: u64,
    recent: std::collections::VecDeque<(i32, Instant, Vec<MessageItem>)>,
    latest: HashMap<i32, MessageItem>,
    marked: std::collections::HashSet<i32>,
    thumbs: HashMap<attachments::Key, Image>,
    thumb_rows: HashMap<attachments::Key, Vec<usize>>,
    portrait_rows: HashMap<i32, Vec<usize>>,
    message_rows: HashMap<i64, usize>,
    reaction_seq: u64,
    edit_attempt:u64,
    submitted_edit:Option<(u64,String)>,
    reactions: Vec<selection::Pending>,
    photos: HashMap<i64, Image>,
    pictures: pictures::Subscriptions,
    contact_presence: HashMap<i32, PresenceSubtitleView>,
    dialog_positions: HashMap<i32, usize>,
    filtered_positions: HashMap<i32, usize>,
    gallery_images: HashMap<String, Image>,
    me: i64,
    drafts: HashMap<i32, slint::SharedString>,
    draft_serial: u64,
    draft_waiting: HashMap<i32,u64>,
    draft_dirty: Option<i32>,
    draft_timer: slint::Timer,
    rows: Vec<ListItem>,
    unread_total: u64,
    list_index: i32,
    list_open: u64,
    band: (usize, usize, usize),
    refill: bool,
    // Only the main list and archive have stable indices across folder edits.
    saved_lists: HashMap<i32, Vec<ListItem>>,
}
thread_local! {static CACHE: RefCell<Cache>=RefCell::new(Cache::default());}

fn contact_presence(handle: i32) -> PresenceSubtitleView {
    CACHE.with_borrow(|c| c.contact_presence.get(&handle).cloned().unwrap_or_default())
}

fn replace_contact_presence(views: HashMap<i32, PresenceSubtitleView>) -> bool {
    CACHE.with_borrow_mut(|c| {
        if c.contact_presence == views {
            false
        } else {
            c.contact_presence = views;
            true
        }
    })
}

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
    if previous != 0 { draft_ui::flush(); }
    let draft = CACHE.with_borrow_mut(|c| {
        c.navigation = c.navigation.wrapping_add(1);
        c.drafts.get(&next).cloned().unwrap_or_default()
    });
    g.set_draft(draft);
    CACHE.with_borrow_mut(|c| {
        c.thumbs.clear();
        c.thumb_rows.clear();
        c.message_rows.clear();
        c.reactions.clear();
        c.portrait_rows.clear();
        c.open = c.open.wrapping_add(1);
    });
    g.set_selected(next);
    dialog_rows::update_badge(g);
    g.set_revision(0);
    g.set_more(false);
    if next != 0 {
        g.set_group_chat(false);
        g.set_messages(ModelRc::default());
    }
}
fn subtitle_view(subtitle: presence::Subtitle) -> PresenceSubtitleView {
    use presence::PrivatePresence;
    match subtitle {
        presence::Subtitle::Raw(text) => PresenceSubtitleView {
            kind: PresenceSubtitleKind::Raw,
            raw: text.into(),
            ..Default::default()
        },
        presence::Subtitle::Private(status) => {
            let mut view = PresenceSubtitleView {
                kind: PresenceSubtitleKind::PrivateUser,
                ..Default::default()
            };
            view.private_kind = match status {
                PrivatePresence::Online => PrivatePresenceKind::Online,
                PrivatePresence::Recently => PrivatePresenceKind::Recently,
                PrivatePresence::WithinWeek => PrivatePresenceKind::WithinWeek,
                PrivatePresence::WithinMonth => PrivatePresenceKind::WithinMonth,
                PrivatePresence::LastSeen { day_month, local_time } => {
                    view.day_month = day_month.into();
                    view.local_time = local_time.into();
                    PrivatePresenceKind::LastSeen
                }
                PrivatePresence::Offline => PrivatePresenceKind::Offline,
                PrivatePresence::Bot => PrivatePresenceKind::Bot,
                PrivatePresence::Service => PrivatePresenceKind::Service,
            };
            view
        }
        presence::Subtitle::GroupOrChannel { channel, members, online } => PresenceSubtitleView {
            kind: if channel { PresenceSubtitleKind::Channel } else { PresenceSubtitleKind::Group },
            has_members: members.is_some(),
            members: members.unwrap_or_default(),
            has_online: online.is_some(),
            online: online.unwrap_or_default(),
            ..Default::default()
        },
    }
}

fn select_chat(ui: &MainWindow, pipe: &Rc<RefCell<Channel>>, h: i32, title: SharedString, around: Option<i64>) {
    if !pipe.borrow().send(Command::History(h, open_id().wrapping_add(1), around)) {
        return;
    }
    let g = ui.global::<Telegram>();
    ui.invoke_dismiss_input();
    let pick = ui.global::<Pick>();
    // Never cache the body of an edit as an ordinary draft on chat change.
    if !pick.get_edit_key().is_empty() { g.set_draft("".into()); }
    pick.invoke_reset();
    player::leave_chat(&ui);
    timeline::reset(&ui);
    ui.global::<crate::Dock>().invoke_reset_pins();
    ui.global::<crate::Dock>().set_chat(h);
    change_chat(&g, h);
    g.set_photo(Default::default());
    g.set_initials(title.chars().take(1).collect::<String>().into());
    g.set_presence_subtitle(subtitle_view(presence::Subtitle::Raw(String::new())));
    // This callback runs before the first navigation frame. Avoid
    // cloning a potentially long list of Slint rows and images.
    let tapped = CACHE.with_borrow(|c| c.dialog_positions.get(&h)
        .and_then(|i| c.rows.get(*i)).filter(|r| r.id == h).cloned());
    if let Some(row) = tapped {
        g.set_photo(row.photo);
        g.set_group_chat(row.category == 1);
        g.set_initials(row.initials);
        let subtitle = match row.category {
            1 | 2 => presence::Subtitle::GroupOrChannel {
                channel: row.category == 2,
                members: None,
                online: None,
            },
            _ => presence::Subtitle::Raw("личный чат".into()),
        };
        g.set_presence_subtitle(subtitle_view(subtitle));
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
    g.invoke_show_notice("".into());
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

fn auth_stage_copy(s: &State) -> (&'static str, AuthCopyStage, bool) {
    match s {
        State::Starting => ("", AuthCopyStage::Starting, false),
        State::WaitingForParameters => ("key", AuthCopyStage::LocalDatabase, true),
        State::WaitingForPhone => ("phone", AuthCopyStage::Phone, false),
        State::WaitingForEmail => ("email", AuthCopyStage::Email, false),
        State::WaitingForEmailCode => ("email-code", AuthCopyStage::EmailCode, true),
        State::WaitingForCode => ("code", AuthCopyStage::ConfirmationCode, true),
        State::WaitingForPassword => ("password", AuthCopyStage::Password, true),
        State::Ready => ("ready", AuthCopyStage::Idle, false),
        State::LoggingOut => ("", AuthCopyStage::LoggingOut, false),
        _ => ("", AuthCopyStage::Unsupported, false),
    }
}
fn stage_ui(g: &Telegram, s: State) {
    let (phase, copy_stage, secret) = auth_stage_copy(&s);
    g.set_ready(s == State::Ready);
    g.set_busy(false);
    g.invoke_show_chat_load_notice(if cfg!(debug_assertions) && s == State::Ready {
        crate::ChatLoadNoticeKind::InboxLoading
    } else {
        crate::ChatLoadNoticeKind::None
    });
    g.set_phase(phase.into());
    g.set_secret(secret);
    g.set_login_end_heading("".into());
    g.set_auth_copy_stage(copy_stage);
}
fn privacy_view(snapshot: privacy::Snapshot) -> crate::PrivacyView {
    use crate::{PhoneVisibility, PrivacyStatus, PrivacyView};
    use privacy::{Read, Visibility};
    fn status<T>(field: Read<T>) -> PrivacyStatus {
        match field {
            Read::Idle => PrivacyStatus::Idle,
            Read::Loading => PrivacyStatus::Loading,
            Read::Known(_) => PrivacyStatus::Ready,
            Read::Unknown => PrivacyStatus::Unknown,
            Read::Failed => PrivacyStatus::Failed,
        }
    }
    PrivacyView {
        phone_status: status(snapshot.phone),
        phone: match snapshot.phone {
            Read::Known(Visibility::Everyone) => PhoneVisibility::Everyone,
            Read::Known(Visibility::Contacts) => PhoneVisibility::Contacts,
            Read::Known(Visibility::Nobody) => PhoneVisibility::Nobody,
            _ => PhoneVisibility::Special,
        },
        inactivity_status: status(snapshot.inactivity_days),
        inactivity_days: match snapshot.inactivity_days {
            Read::Known(days) => days,
            _ => 0,
        },
    }
}

fn storage_view(snapshot: super::storage::Snapshot) -> crate::StorageView {
    use super::storage::{format_bytes, Snapshot};
    use crate::{StorageMetricValue, StorageStatus, StorageView};
    fn field(value: Option<u64>, display: impl FnOnce(u64) -> String) -> StorageMetricValue {
        match value {
            Some(value) => StorageMetricValue { known: true, display: display(value).into() },
            None => StorageMetricValue::default(),
        }
    }
    match snapshot {
        Snapshot::Idle => StorageView::default(),
        Snapshot::Loading => StorageView { status: StorageStatus::Loading, ..StorageView::default() },
        Snapshot::Ready(values) => StorageView {
            status: StorageStatus::Ready,
            files: field(values.files, format_bytes),
            database: field(values.database, format_bytes),
            file_count: field(values.count, |count| count.to_string()),
        },
        Snapshot::Failed => StorageView { status: StorageStatus::Failed, ..StorageView::default() },
    }
}

fn premium_status(premium: Option<bool>) -> crate::PremiumStatus {
    use crate::PremiumStatus;
    match premium {
        Some(true) => PremiumStatus::Active,
        Some(false) => PremiumStatus::Inactive,
        None => PremiumStatus::Unknown,
    }
}

fn clear(g: &Telegram) {
    g.invoke_clear_returns();
    g.set_connection_kind(ConnectionCaptionKind::Quiet);
    g.set_presence_subtitle(PresenceSubtitleView::default());
    CACHE.with_borrow_mut(|c| *c = Cache::default());
    g.set_saved_id(0);
    g.set_peer_open(false);
    g.set_peer_info("".into());
    g.set_account(Default::default());
    g.set_phone("".into());
    g.set_letter("".into());
    g.set_premium_status(crate::PremiumStatus::Unknown);
    g.set_devices(Default::default());
    g.set_storage(Default::default());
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
    g.set_contact_presence_revision(g.get_contact_presence_revision().wrapping_add(1));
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
    g.set_privacy_snapshot(Default::default());
    g.set_unread("".into());
    g.set_back_unread("".into());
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
        c.reactions.retain(|p| p.open == c.open && c.message_rows.contains_key(&p.id));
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
fn publish_counts(ui:&MainWindow) {
    let counts=CACHE.with_borrow(|c|c.folder_ids.iter().map(|id|c.folder_counts.get(id).copied().unwrap_or(0)).collect::<Vec<_>>());
    ui.global::<crate::Dock>().set_counts(ModelRc::new(VecModel::from(counts)));
}

fn display(ui: &MainWindow, update: Update) {
    let d=ui.global::<crate::Dock>();
    let g = ui.global::<Telegram>();
    match update {
        Update::Queue(seq,rows) => player::queue::loaded(ui,seq,rows),
        Update::QueueFile(seq,file) => player::queue::ready(ui,seq,file),
        Update::Draft(h,text) => draft_ui::incoming(ui,h,text),
        Update::DraftResult(h,seq,ok) => draft_ui::result(&g,h,seq,ok),
        Update::Edited(open,id,attempt,ok) => {
            let pick=ui.global::<Pick>();
            if open!=open_id() || pick.get_edit_key().parse::<i64>().ok()!=Some(id) { return; }
            let submitted=CACHE.with_borrow_mut(|c|{
                if c.submitted_edit.as_ref().is_some_and(|(n,_)|*n==attempt) { c.submitted_edit.take().map(|(_,s)|s) } else {None}
            });
            // Telegram saved this message's text: the editor is done with it,
            // even if an earlier answer for the same attempt was a failure.
            // Only the latest attempt counts; an older one may carry older text.
            if ok && CACHE.with_borrow(|c|c.edit_attempt==attempt) {
                pick.set_saving_edit(false);
                CACHE.with_borrow_mut(|c|c.submitted_edit=None);
                pick.set_edit_key("".into());
                pick.set_edit_text("".into());
                pick.set_edit_snippet("".into());
                g.set_draft(draft_ui::saved(g.get_selected()));
                return;
            }
            if !pick.get_saving_edit() { return; }
            let Some(text)=submitted else {return;};
            pick.set_saving_edit(false);
            if ok {
                // The editor is read-only while this exact attempt is in flight.
                // A late IME composition must not re-arm an acknowledged edit.
                pick.set_edit_key("".into());
                pick.set_edit_text("".into());
                pick.set_edit_snippet("".into());
                g.set_draft(draft_ui::saved(g.get_selected()));
            } else {
                g.set_draft(text.into());
                g.invoke_show_notice("Не удалось сохранить изменение. Текст остался в поле ввода.".into());
            }
        }
        Update::StickerCatalog(req,layout)=>sticker_ui::catalog(ui,req,layout),
        Update::StickerCells(req,rows)=>sticker_ui::cells(ui,req,rows),
        Update::StickerIssue(req,section,status)=>{
            let p=ui.global::<crate::StickerPanel>();
            if p.get_request_id()==req && p.get_tab()>=0 {
                p.set_status_kind(sticker_ui::status(status));
                if let Some(section)=section {
                    let model=p.get_sections();
                    let match_index=model.iter().position(|s|s.key.as_str()==section.key);
                    if let Some(i)=match_index {
                        if let Some(mut item)=model.row_data(i) {
                            item.unavailable=true;
                            model.set_row_data(i,item);
                        }
                    }
                }
            }
        }
        Update::StickerCategories(req,cats)=>{
            let p=ui.global::<crate::StickerPanel>();
            if p.get_request_id()==req && p.get_tab()==0 {
                p.set_chips(ModelRc::new(VecModel::from(cats.into_iter().map(|(key,label,symbol)|crate::StickerChip{key:key.into(),label:label.into(),symbol:symbol.into()}).collect::<Vec<_>>())));
            }
        }
        Update::StickerRows(req,labels,status) => {
            let p=ui.global::<crate::StickerPanel>();
            if p.get_request_id()==req && matches!(p.get_tab(),0..=2) {
                p.set_status_kind(sticker_ui::status(status)); p.set_items(ModelRc::new(VecModel::from(labels.into_iter().map(|(s, animated)|crate::StickerItem{label:s.into(),preview:Image::default(),animated}).collect::<Vec<_>>())));
            }
        }
        Update::StickerMotion(req, index, file) => player::picker_motion::receive(ui, req, index, file),
        Update::StickerImage(req,index,img,_permit)=>sticker_ui::image(ui,req,index,&img),
        Update::Gallery(e, k, data) => vault::receive(ui, e, &k, data, None),
        Update::GalleryUser(e, data, status) => {
            let view = status.map(|value| subtitle_view(presence::Subtitle::Private(value)));
            vault::receive(ui, e, "user", data, view);
        }
        Update::GallerySearch(ticket, outcome) => {
            vault::finish_search(&ui.global::<crate::Vault>(), ticket, outcome);
        }
        Update::GalleryImage(e, id, img, _permit) => vault::image(ui, e, id, img),
        Update::GalleryShelfImage(e,generation,id,img,_permit) => vault::shelf_image(ui,e,generation,id,img),
        #[cfg(target_os = "android")]
        Update::GalleryShelfPending(pending) => {
            if g.get_ready() { vault::shelf_pending(ui, pending); }
        }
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
            g.set_premium_status(premium_status(p.premium));
            g.set_profile_ready(true);
        }
        Update::Save(ok, text) => {
            g.set_saving(false);
            if ok {
                g.set_editing(false);
                if g.get_return_to_peer() { g.invoke_restore_return(); }
            }
            g.invoke_show_notice(text.into())
        }
        Update::Alert(i, on) => {
            let mut rows = g.get_alerts().iter().collect::<Vec<_>>();
            rows.resize(3, AlertState::Unknown);
            if let Some(v) = rows.get_mut(i as usize) {
                *v = if on { AlertState::Enabled } else { AlertState::Disabled }
            }
            g.set_alerts(ModelRc::new(VecModel::from(rows)))
        }
        Update::Folders(names,ids) => {
            let prior=CACHE.with_borrow_mut(|c|{
                let old=c.folder_ids.get(d.get_folder().wrapping_sub(1) as usize).copied();
                c.folder_ids=ids;
                old.map(|key|c.folder_ids.iter().position(|v|*v==key).map_or(0,|i|i as i32+1))
            });
            let labels=ModelRc::new(VecModel::from(names.into_iter().map(SharedString::from).collect::<Vec<_>>()));
            g.set_folders(labels.clone());
            d.set_names(labels);
            publish_counts(ui);
            if let Some(i)=prior { g.invoke_change_list(i); }
        }
        Update::FolderCount(id,n)=>{
            CACHE.with_borrow_mut(|c|{c.folder_counts.insert(id,n);});
            publish_counts(ui);
        }
        Update::Statuses(ids)=>{
            CACHE.with_borrow_mut(|c|c.badges=ids.into_iter().collect());
            d.set_revision(d.get_revision().wrapping_add(1));
        }
        Update::PinFailure(h) => if g.get_selected()==h {
            d.set_more(false);
            d.set_busy(false);
            if d.get_panel() { g.invoke_show_notice("Не удалось загрузить закреплённые сообщения".into()); }
        }
        Update::Pinned(h,query,append,total,more,rows) => {
            if h!=g.get_selected() || d.get_query()!=query.as_str() {return;}
            d.set_busy(false);
            let mut list=if append {d.get_rows().iter().collect::<Vec<_>>()} else {Vec::new()};
            let mut seen=list.iter().map(|r|r.key.to_string()).collect::<std::collections::HashSet<_>>();
            for row in rows {
                let key=row.id.to_string();
                if !seen.insert(key.clone()){continue;}
                let date=chrono::DateTime::from_timestamp(row.date,0).map(|t|t.with_timezone(&chrono::Local).format("%d.%m.%Y   %H:%M").to_string()).unwrap_or_default();
                list.push(crate::PinnedRow{key:key.into(),body:row.text.into(),author:row.author.into(),stamp:date.into(),outgoing:row.outgoing});
            }
            // Do not request a redundant final cursor for an already complete list.
            d.set_more(more && (total <= 0 || list.len() < total as usize));
            if query.is_empty(){
                d.set_total(total.max(list.len() as i32));
                if !append {
                    let latest=list.first().cloned().unwrap_or_default();
                    if latest.key!=d.get_head().key {d.set_hidden(false);}
                    d.set_head(latest);
                    if list.is_empty() && !more { d.invoke_close(); }
                }
            }
            d.set_rows(ModelRc::new(VecModel::from(list)));
        }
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
                g.invoke_show_notice("Не удалось создать ссылку".into());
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
            let mut views = HashMap::new();
            let rows = rows
                .into_iter()
                .map(|(id, title, status, photo)| {
                    let mut row = person(id, title, String::new());
                    row.initials = row.initials.to_uppercase().into();
                    row.online = matches!(&status, Some(presence::PrivatePresence::Online));
                    if let Some(status) = status {
                        views.insert(id, subtitle_view(presence::Subtitle::Private(status)));
                    }
                    row.marked = marked.contains(&id);
                    row.peer_badge = photo.to_string().into();
                    row.photo =
                        CACHE.with_borrow(|c| c.photos.get(&photo).cloned().unwrap_or_default());
                    row
                })
                .collect::<Vec<_>>();
            let mut letters = rows.iter().map(|r| r.initials.clone()).collect::<Vec<_>>();
            letters.dedup();
            // The keyed views are ready before Slint sees the new rows. No
            // RefCell borrow survives into a property setter/lookup callback.
            let presence_changed = replace_contact_presence(views);
            g.set_contact_letters(ModelRc::new(VecModel::from(letters)));
            g.set_chosen(rows.iter().filter(|r| r.marked).count() as i32);
            g.set_contacts(ModelRc::new(VecModel::from(rows)));
            if presence_changed {
                g.set_contact_presence_revision(g.get_contact_presence_revision().wrapping_add(1));
            }
            pictures::contacts(&g);
        }
        Update::ShelfJump(epoch, generation, handle, id, own) => {
            let vault = ui.global::<crate::Vault>();
            if vault.get_epoch() == epoch && vault.get_shelf_generation() == generation
                && player::profile_visible(ui)
            {
                let same = g.get_selected() == handle;
                let title = if own { "Избранное".into() } else { g.get_title() };
                if g.get_tab() != 0 || g.get_picker() { g.invoke_drill(0); }
                g.set_picker(false);
                g.set_peer_open(false);
                if same {
                    ui.global::<crate::Timeline>().invoke_jump(id.to_string().into());
                } else if let Some(pipe) = PIPE.with_borrow(|p| p.as_ref().and_then(std::rc::Weak::upgrade)) {
                    select_chat(ui, &pipe, handle, title, Some(id));
                }
            }
        }
        Update::Open(id, title) => {
            if g.get_tab() != 0 || g.get_picker() { g.invoke_drill(0); }
            g.set_picker(false);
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
            g.invoke_show_notice(text.into())
        }
        Update::AuthNotice(kind, owner) => {
            let (_, scope, _) = auth_stage_copy(&owner);
            if !g.get_opened() || g.get_ready() || g.get_auth_copy_stage() != scope
                || !matches!(scope, AuthCopyStage::Starting | AuthCopyStage::LocalDatabase
                    | AuthCopyStage::Phone | AuthCopyStage::Email | AuthCopyStage::EmailCode
                    | AuthCopyStage::ConfirmationCode | AuthCopyStage::Password)
            {
                return;
            }
            let copy = match kind {
                AuthErrorKind::RateLimited => crate::AuthNoticeKind::RateLimited,
                AuthErrorKind::InvalidPhone => crate::AuthNoticeKind::InvalidPhone,
                AuthErrorKind::InvalidConfirmationCode => crate::AuthNoticeKind::InvalidConfirmationCode,
                AuthErrorKind::ExpiredCode => crate::AuthNoticeKind::ExpiredCode,
                AuthErrorKind::InvalidPassword => crate::AuthNoticeKind::InvalidPassword,
                AuthErrorKind::AppCredentials => crate::AuthNoticeKind::AppCredentials,
                AuthErrorKind::LocalDatabase => crate::AuthNoticeKind::LocalDatabase,
                AuthErrorKind::RequestFailed => crate::AuthNoticeKind::RequestFailed,
            };
            g.set_busy(false);
            g.invoke_show_auth_notice(copy);
        }
        Update::ReactionMenu(open, id, seq, items) => {
            let p = ui.global::<Pick>();
            if open == open_id() && p.get_reaction_serial() == seq && p.get_menu_key().parse::<i64>() == Ok(id) {
                let labels: Vec<slint::SharedString> = items.into_iter().map(Into::into).collect();
                p.set_menu_reactions(ModelRc::new(VecModel::from(labels)));
                p.set_reactions_ready(true);
            }
        }
        Update::Reaction(open, token, ok) => {
            let current = CACHE.with_borrow_mut(|c| {
                open == c.open && selection::settle(&mut c.reactions, token, ok)
            });
            if current && !ok {
                g.invoke_show_notice("Не удалось изменить реакцию".into());
            }
        }
        Update::Connection(phase) => g.set_connection_kind(match phase {
            ConnectionPhase::Quiet => ConnectionCaptionKind::Quiet,
            ConnectionPhase::WaitingForNetwork => ConnectionCaptionKind::WaitingForNetwork,
            ConnectionPhase::ConnectingToProxy => ConnectionCaptionKind::ConnectingToProxy,
            ConnectionPhase::Connecting => ConnectionCaptionKind::Connecting,
            ConnectionPhase::Updating => ConnectionCaptionKind::Updating,
            ConnectionPhase::Unknown => ConnectionCaptionKind::Unknown,
        }),
        Update::Status(h, subtitle, group) => {
            if h == g.get_selected() {
                g.set_group_chat(group);
                g.set_presence_subtitle(subtitle_view(subtitle))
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
        Update::Storage(snapshot) => {
            g.set_storage(storage_view(snapshot));
        }
        Update::Devices(snapshot) => {
            use super::devices::Snapshot;
            use crate::{DeviceRow, DevicesStatus, DevicesView};
            g.set_devices(match snapshot {
                Snapshot::Idle => DevicesView::default(),
                Snapshot::Loading => DevicesView {
                    status: DevicesStatus::Loading,
                    ..DevicesView::default()
                },
                Snapshot::Ready(rows) => DevicesView {
                    status: DevicesStatus::Ready,
                    rows: ModelRc::new(VecModel::from(rows.into_iter().map(|row| DeviceRow {
                        device: row.device.into(),
                        client: row.client.into(),
                        system: row.system.into(),
                        current: row.current,
                    }).collect::<Vec<_>>())),
                },
                Snapshot::Failed => DevicesView {
                    status: DevicesStatus::Failed,
                    ..DevicesView::default()
                },
            });
        }
        Update::Privacy(snapshot) => g.set_privacy_snapshot(privacy_view(snapshot)),
        Update::Rejected(h, text) => {
            let restore = |draft: slint::SharedString| {
                if draft.is_empty() {
                    text.clone().into()
                } else {
                    format!("{text}\n{draft}").into()
                }
            };
            let restored: SharedString = restore(draft_ui::saved(h));
            draft_ui::local(&g,h,restored.clone());
            if g.get_selected()==h && ui.global::<Pick>().get_edit_key().is_empty() {
                g.set_draft(restored);
            }
            g.invoke_show_notice("Не отправлено. Текст возвращён в черновик.".into());
        }
        Update::Photo(id, rgba, evicted, _permit) => {
            if let Some(old) = evicted {
                pictures::publish(ui, old, None);
            }
            let image = Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                &rgba, 128, 128,
            ));
            pictures::publish(ui, id, Some(image));
            if CACHE.with_borrow(|c|c.badges.values().any(|&v|v==id || Some(v)==evicted)) {
                d.set_revision(d.get_revision().wrapping_add(1));
            }
        }
        Update::Rows(index, open, rows) => dialog_rows::apply(&g, index, open, rows),
        Update::Invalidate(h) => CACHE.with_borrow_mut(|c| {
            c.recent.retain(|(id, _, _)| *id != h);
            c.latest.remove(&h);
        }),
        Update::History(patch) => {
            projection::apply(ui, patch);
            #[cfg(all(target_os = "android", feature = "animated-tgs"))]
            player::emoji_rows_updated(ui);
        },
        #[cfg(all(target_os = "android", feature = "animated-tgs"))]
        Update::StandaloneEmojiSent(open,handle,id,symbol) => {
            if id>0 && g.get_ready() && g.get_selected()==handle && g.get_tab()==0 && !g.get_peer_open() && open_id()==open {
                ui.global::<crate::Timeline>().invoke_standalone_emoji_sent(id.to_string().into(),symbol.into());
            }
        }
        Update::End(text) => {
            vault::reset(&ui.global::<crate::Vault>());
            player::reset(ui);
            timeline::reset(ui);
            ui.global::<crate::Dock>().invoke_reset();
            clear(&g);
            g.set_login_end_heading(text.into());
            g.set_auth_copy_stage(AuthCopyStage::Ended);
            g.invoke_show_notice("".into());
        }
    }
}

/// A pushed page returns here rather than guessing from the active tab.
#[derive(Clone)]
struct PageReturn {
    tab: i32,
    section: i32,
    title: SharedString,
    chat: i32,
    chat_title: SharedString,
    peer: bool,
    picker: bool,
}
fn bind_returns(ui: &MainWindow) {
    let path = Rc::new(RefCell::new(Vec::<PageReturn>::new()));
    let g = ui.global::<Telegram>();
    let weak = ui.as_weak();
    let stack = path.clone();
    g.on_save_return(move || {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<Telegram>();
        stack.borrow_mut().push(PageReturn {
            tab: g.get_tab(), section: g.get_section(), title: g.get_section_name(),
            chat: g.get_selected(), chat_title: g.get_title(),
            peer: g.get_peer_open(), picker: g.get_picker(),
        });
        g.set_can_return(true);
        g.set_return_to_peer(g.get_peer_open());
    });
    let weak = ui.as_weak();
    let stack = path.clone();
    g.on_clear_returns(move || {
        stack.borrow_mut().clear();
        if let Some(ui) = weak.upgrade() {
            let g = ui.global::<Telegram>();
            g.set_can_return(false);
            g.set_return_to_peer(false);
        }
    });
    let weak = ui.as_weak();
    g.on_restore_return(move || {
        let Some(ui) = weak.upgrade() else { return false };
        let Some(page) = path.borrow_mut().pop() else { return false };
        let g = ui.global::<Telegram>();
        let next = path.borrow();
        g.set_can_return(!next.is_empty());
        g.set_return_to_peer(next.last().is_some_and(|page| page.peer));
        drop(next);
        g.set_edit_request(false);
        g.set_call_info(false);
        g.set_picker(page.picker);
        g.set_tab(page.tab);
        g.set_section(page.section);
        g.set_section_name(page.title);
        if page.tab == 0 && page.chat > 0 && page.chat != g.get_selected() {
            g.invoke_select(page.chat, page.chat_title);
        }
        g.set_peer_open(page.peer && g.get_selected() == page.chat && page.chat > 0);
        if g.get_peer_open() {
            g.set_peer_info("Загрузка…".into());
            g.invoke_peer(g.get_selected());
        }
        true
    });
}

#[path = "emoji.rs"]
mod emoji;
fn bind_notice_deadline(ui: &MainWindow) {
    let weak = ui.as_weak();
    let last = std::cell::Cell::new(None);
    let timer = RefCell::new(None::<slint::Timer>);
    ui.global::<Telegram>().on_notice_deadline(move |serial, armed| {
        if last.replace(Some((serial, armed))) == Some((serial, armed)) {
            return;
        }
        let retired = timer.borrow_mut().take();
        drop(retired);
        if !armed {
            return;
        }

        // Give each deadline its own timer identity and immutable serial.
        // An older expiry may already be in the GUI loop's timer batch.
        let next = slint::Timer::default();
        let weak = weak.clone();
        next.start(slint::TimerMode::SingleShot, Duration::from_millis(3800), move || {
            if let Some(ui) = weak.upgrade() {
                let g = ui.global::<Telegram>();
                if g.get_ready() {
                    g.invoke_dismiss_notice(serial);
                }
            }
        });
        *timer.borrow_mut() = Some(next);
    });
}

fn client_base(base: PathBuf) -> PathBuf {
    #[cfg(all(feature = "public-client", not(target_os = "android")))]
    return base.join("SkitGramPublic");
    #[cfg(not(all(feature = "public-client", not(target_os = "android"))))]
    base
}

fn account_dir(base: &std::path::Path) -> PathBuf {
    let dir = base.join("SkitGram").join("account-1");
    #[cfg(feature = "public-client")]
    let dir = dir.join(app_namespace().to_string());
    dir
}

#[cfg(windows)]
pub(crate) fn desktop_account_dir(local: &std::path::Path) -> PathBuf {
    account_dir(&client_base(local.to_owned()))
}

pub fn bind(ui: &MainWindow, base: Option<PathBuf>) -> Session {
    draft_ui::bind(ui);
    bind_notice_deadline(ui);
    bind_returns(ui);
    native_notifications::bind(ui);
    ui.global::<crate::Emoji>().on_parts(emoji::parts);
    let base = base.map(client_base);
    let channel = Rc::new(RefCell::new(Channel::default()));
    let deck=ui.global::<crate::Dock>();
    deck.on_badge(|h,_|CACHE.with_borrow(|c|c.badges.get(&h).and_then(|id|c.photos.get(id)).cloned().unwrap_or_default()));
    let weak=ui.as_weak();
    deck.on_list(move |i|if let Some(ui)=weak.upgrade(){ui.global::<Telegram>().invoke_change_list(i);});
    let weak=ui.as_weak();
    let pipe=channel.clone();
    deck.on_pins(move |action,value|{
        let Some(ui)=weak.upgrade() else{return};
        let g=ui.global::<Telegram>();
        let d=ui.global::<crate::Dock>();
        match action.as_str() {
            "jump"=>{ui.invoke_dismiss_input();ui.global::<crate::Timeline>().invoke_jump(value);}
            "dismiss"=>ui.invoke_dismiss_input(),
            _=>if !pipe.borrow().send(Command::Pins(g.get_selected(),action.to_string(),value.to_string())) {
                d.set_more(false);d.set_busy(false);g.invoke_show_notice("Клиент занят. Повторите попытку.".into());
            }
        }
    });
    let g = ui.global::<Telegram>();
    let pipe = channel.clone();
    ui.global::<crate::Preferences>().on_system_notifications_changed(move |on| {
        pipe.borrow().send(Command::SystemNotifications(on));
    });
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
    selection::bind(ui, channel.clone());
    let panel=ui.global::<crate::StickerPanel>();
    sticker_ui::bind(ui,channel.clone(),base.as_deref());
    panel.on_insert(|s,symbol,a,b|{
        let (value,cursor)=stickers::insert(s.as_str(),symbol.as_str(),a,b);
        crate::EmojiEdit{value:value.into(),cursor}
    });
    let pipe=channel.clone(); let weak=ui.as_weak();
    let reports = channel.clone(); let window=ui.as_weak();
    panel.on_visible_window(move |req, first, end, lo, hi| {
        reports.borrow().reports.post(|mail| mail.picker_window = Some((req, first, end)));
        if let Some(ui) = window.upgrade() { sticker_ui::window(&ui,req,first,end,false);player::picker_motion::visible(&ui, req, lo, hi); }
    });
    panel.on_load(move |tab,req|{
        let Some(ui)=weak.upgrade() else {return};
        let g=ui.global::<Telegram>();
        sticker_ui::reset(req);
        player::picker_motion::reset(&ui, req);
        if !pipe.borrow().send(Command::StickerLoad(req,tab,g.get_selected(),open_id())) {
            ui.global::<crate::StickerPanel>().set_status_kind(crate::PickerStatusKind::LoadFailed);
        }
    });
    let pipe=channel.clone(); let weak=ui.as_weak();
    panel.on_send(move |req,index|{
        let Some(ui)=weak.upgrade() else {return false;};
        let (g,p,pick)=(ui.global::<Telegram>(),ui.global::<crate::StickerPanel>(),ui.global::<Pick>());
        if !g.get_ready() || g.get_tab()!=0 || g.get_selected()==0 || p.get_request_id()!=req ||
            !matches!(p.get_tab(),0|2) || index<0 || p.get_items().row_data(index as usize).is_none_or(|r|r.label.is_empty()) || !pick.get_edit_key().is_empty() {return false;}
        let ok=pipe.borrow().send(Command::StickerSend(req,index,g.get_selected(),open_id(),pick.get_reply().parse().ok()));
        if ok {pick.set_reply("".into());} ok
    });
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
        let photos = channel.clone();
        let owner = ui.as_weak();
        let folder = path.parent().unwrap().to_owned();
        ui.global::<crate::Timeline>().on_pick_photos(move || {
            let Some(ui) = owner.upgrade() else { return false };
            let g = ui.global::<Telegram>();
            let (h,open,epoch) = (g.get_selected(),open_id(),g.get_epoch());
            if !g.get_ready() || h <= 0 { return false; }
            let reply = ui.global::<Pick>().get_reply().parse::<i64>().ok();
            let pipe = std::rc::Rc::downgrade(&photos);
            photo::choose_album(&ui, &folder, move |ui, files| {
                let g=ui.global::<Telegram>();
                if g.get_ready() && g.get_selected()==h && g.get_epoch()==epoch && open_id()==open
                    && pipe.upgrade().is_some_and(|p|p.borrow().send(Command::Photos(h,open,files,reply))) {
                    let pick = ui.global::<Pick>();
                    if reply.is_some() && pick.get_reply().parse::<i64>().ok()==reply {
                        pick.set_reply("".into());
                    }
                }
            })
        });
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
        g.invoke_show_settings_notice(crate::SettingsNoticeKind::LocalStorageUnavailable)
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
                    g.invoke_show_settings_notice(crate::SettingsNoticeKind::SaveFailed)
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
                    g.invoke_show_settings_notice(crate::SettingsNoticeKind::SaveFailed)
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
        ui.global::<crate::Dock>().invoke_reset();
            clear(&g);
        g.set_opened(true);
        stage_ui(&g, State::Starting);
        let epoch = g.get_epoch();
        let want_notices = ui.global::<crate::Preferences>().get_system_notifications();
        let window = ui.as_weak();
        let dir = account_dir(base);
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
            let end = run(dir, rx, &emit, false, want_notices, reports);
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
            g.invoke_show_notice("".into())
        } else {
            g.invoke_show_notice("Клиент занят. Повторите попытку.".into())
        }
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_select(move |h, title| {
        let Some(ui) = weak.upgrade() else { return };
        select_chat(&ui, &pipe, h, title, None);
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            let g = ui.global::<Telegram>();
            let h = g.get_selected();
            if pipe.borrow().send(if h > 0 {
                Command::History(h, open_id().wrapping_add(1), None)
            } else {
                Command::Refresh
            }) {
                if h > 0 {
                    player::leave_chat(&ui);
                    CACHE.with_borrow_mut(|c| c.open = c.open.wrapping_add(1));
                    g.set_revision(0);
                }
                g.invoke_show_chat_load_notice(if h > 0 {
                    crate::ChatLoadNoticeKind::TimelineLoading
                } else if cfg!(debug_assertions) {
                    crate::ChatLoadNoticeKind::InboxLoading
                } else {
                    crate::ChatLoadNoticeKind::None
                });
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
        let key = pick.get_edit_key();
        if !key.is_empty() || !pick.get_edit_text().is_empty() || pick.get_saving_edit() {
            let Ok(id) = key.parse::<i64>() else {return false;};
            if id <= 0 {return false;}
            if pick.get_saving_edit() {return false;}
            let n=CACHE.with_borrow_mut(|c|{c.edit_attempt=c.edit_attempt.wrapping_add(1);c.edit_attempt});
            let ok=pipe.borrow().send(Command::Edit(h,id,open_id(),n,s.clone()));
            if ok {CACHE.with_borrow_mut(|c|c.submitted_edit=Some((n,s))); pick.set_saving_edit(true);}
            return ok;
        }
        let ok = pipe
            .borrow()
            .send(Command::Send(h, s, pick.get_reply().parse().ok()));
        if ok {
            draft_ui::sent(&g,h);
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
                .invoke_show_notice("Проверьте имя пользователя".into());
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
    g.on_contact_presence(|handle, _revision| contact_presence(handle));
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
                    g.invoke_show_notice("Приглашения переданы на отправку".into());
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
                g.invoke_show_notice("Клиент занят. Повторите попытку.".into());
                return;
            }
            let loading = CACHE.with_borrow_mut(|c| {
                c.list_open = open;
                c.refill = false;
                c.band = (0, c.band.2, c.band.2);
                if c.list_index != i {
                    pictures::switch(c, i);
                    c.unread_total = c.rows.iter().map(dialog_rows::unread).sum();
                }
                c.rows.is_empty()
            });
            g.set_list_loading(loading);
            ui.global::<crate::Dock>().set_folder(i.max(0));
            g.set_folder_title(if i>0 { g.get_folders().row_data(i as usize-1).unwrap_or_default() }else{Default::default()});
            g.set_archive(i == -1);
            g.set_query("".into());
            g.set_filter_id(0);
            // Clearing marks already publishes the new filtered list.
            g.invoke_batch(crate::ChatAction::Clear, 0, 0);
            dialog_rows::update_badge(&g);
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
                    .invoke_show_notice("Клиент занят. Повторите попытку.".into())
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
    let gifts_window=ui.as_weak();
    ui.global::<crate::Vault>().on_featured_gifts(move |_|{
        let Some(ui)=gifts_window.upgrade() else{return Default::default()};
        let rows=ui.global::<crate::Vault>().get_gifts();
        let mut ids=Vec::new();
        for featured in [true,false] {
            for (i,row) in rows.iter().enumerate(){
                if ids.len()>=4 {break;}
                if row.collectible && row.featured==featured {ids.push(i as i32);}
            }
        }
        ModelRc::new(VecModel::from(ids))
    });
    ui.global::<crate::Vault>().on_gift_order(|_| ModelRc::new(VecModel::from(pictures::gift_order())));
    ui.global::<crate::Vault>().on_subset(|rows, key| {
        let items = rows
            .iter()
            .filter(|r| r.albums.contains(key.as_str()))
            .collect::<Vec<_>>();
        ModelRc::new(VecModel::from(items))
    });
    ui.global::<crate::Vault>().on_request(move |k, arg| {
        let Some(ui) = weak.upgrade() else { return };
        let v = ui.global::<crate::Vault>();
        if k == "open" {
            vault::reset(&v);
        } else if k == "leave-media" {
            vault::clear_band(&v);
        }
        let arg=if k=="thumbs" {
            let Some(ids)=vault::request_band(&v,arg.as_str()) else {return;};
            ids
        } else {arg.to_string()};
        pipe.borrow().send(Command::Gallery(v.get_epoch(),v.get_owner(),k.to_string(),arg));
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    ui.global::<crate::Vault>().on_search(move |query| {
        let Some(ui) = weak.upgrade() else { return };
        vault::begin_search(&ui.global::<crate::Vault>(), query.as_str(), |ticket, raw| {
            pipe.borrow().send(Command::GallerySearch(ticket, raw))
        });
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
    let weak = ui.as_weak();
    g.on_refresh_storage(move || {
        if !pipe.borrow().send(Command::RefreshStorage) {
            if let Some(ui) = weak.upgrade() {
                ui.global::<Telegram>().set_storage(crate::StorageView {
                    status: crate::StorageStatus::Failed,
                    ..Default::default()
                });
            }
        }
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_refresh_devices(move || {
        if !pipe.borrow().send(Command::RefreshDevices) {
            if let Some(ui) = weak.upgrade() {
                ui.global::<Telegram>().set_devices(crate::DevicesView {
                    status: crate::DevicesStatus::Failed,
                    ..Default::default()
                });
            }
        }
    });
    let pipe = channel.clone();
    let weak = ui.as_weak();
    g.on_refresh_privacy(move || {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<Telegram>();
        let snapshot = g.get_privacy_snapshot();
        use crate::{PrivacyStatus, PrivacyView};
        if !g.get_ready() || snapshot.phone_status == PrivacyStatus::Loading
            || snapshot.inactivity_status == PrivacyStatus::Loading
        {
            return;
        }
        let status = if pipe.borrow().send(Command::RefreshPrivacy) {
            PrivacyStatus::Loading
        } else {
            PrivacyStatus::Failed
        };
        g.set_privacy_snapshot(PrivacyView {
            phone_status: status,
            inactivity_status: status,
            ..Default::default()
        });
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
        if recorder.get_queue_open() {recorder.set_queue_open(false);return;}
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
        let deck=ui.global::<crate::Dock>();
        if deck.get_panel() { deck.invoke_back(); return; }
        // System back first closes an open message menu.
        if pick.get_menu() >= 0 {
            pick.invoke_close_menu();
            return;
        }
        // These dialog layers are rendered on top of profiles, not beside them.
        if g.get_confirm_key() || g.get_confirm_photo() || g.get_confirm_logout() {
            g.set_confirm_key(false);
            g.set_confirm_photo(false);
            g.set_confirm_logout(false);
            return;
        }
        if g.get_adding() || g.get_call_info() || g.get_call_confirm() || g.get_call_sheet() {
            if g.get_adding() { g.set_adding(false); }
            else if g.get_call_info() { g.set_call_info(false); }
            else if g.get_call_confirm() { g.set_call_confirm(false); }
            else { g.set_call_sheet(false); }
            return;
        }
        let v = ui.global::<crate::Vault>();
        if g.get_peer_open() || (matches!(g.get_tab(), 2 | 3) && g.get_section() < 0 && !g.get_editing()) {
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
        let stickers = ui.global::<crate::StickerPanel>();
        if stickers.get_tab() >= 0 {
            stickers.invoke_show(-1, ui.global::<crate::Metrics>().get_mobile());
            return;
        }
        if g.get_peer_open() {
            g.set_peer_open(false)
        } else if g.get_call_edit() {
            g.set_call_edit(false);
            g.invoke_directory_action("reset".into(), 0);
        } else if g.get_picker() {
            g.set_picker(false)
        } else if g.get_saving() {
            return;
        } else if g.get_editing() {
            g.set_editing(false);
            if g.get_return_to_peer() { g.invoke_restore_return(); }
        } else if g.get_section() >= 0 {
            g.set_section(-1);
            g.set_section_name("".into());
        } else if g.get_tab() != 0 && g.invoke_restore_return() {
            return;
        } else if g.get_tab() == 3 {
            g.set_tab(g.get_origin())
        } else if g.get_tab() != 0 {
            g.set_tab(0)
        } else if g.get_selected() != 0 {
            if !pick.get_edit_key().is_empty() || !pick.get_reply().is_empty() {
                if pick.get_saving_edit() { return; }
                if !pick.get_edit_key().is_empty() {
                    pick.set_edit_key("".into());
                    pick.set_edit_text("".into());
                    g.set_draft(draft_ui::saved(g.get_selected()));
                }
                pick.set_reply("".into());
                pick.set_snippet("".into());
                pick.set_reply_author(Default::default());
                return;
            }
            pipe.borrow().send(Command::Back);
            player::leave_chat(&ui);
            ui.global::<crate::Dock>().invoke_reset_pins();
            ui.global::<crate::Dock>().set_chat(0);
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
            g.invoke_show_notice("".into());
            g.invoke_restore_return();
        } else if g.get_chat_edit() {
            g.set_chat_edit(false);
            g.invoke_batch(crate::ChatAction::Clear, 0, 0)
        } else if g.get_expanded() {
            g.set_query("".into());
            g.set_filter_id(0);
            g.set_expanded(false)
        } else if !g.get_archive() && g.invoke_restore_return() {
            return;
        } else if g.get_archive() || !g.get_folder_title().is_empty() {
            g.set_folder_title("".into());
            g.invoke_change_list(0)
        } else if !g.get_ready() {
            vault::reset(&ui.global::<crate::Vault>());
            g.invoke_clear_auth_notice();
            ui.global::<crate::Dock>().invoke_reset();
            clear(&g);
            pipe.borrow_mut().stop();
        }
    });
    Session(channel)
}

#[cfg(test)]
mod command_queue {
    use super::*;

    #[cfg(not(target_os="android"))]
    #[test]
    fn composer_bindings_send_catalogue_and_keep_failed_long_edits() {
        use slint::platform::{self, software_renderer::{MinimalSoftwareWindow, RepaintBufferType}, Platform, WindowAdapter};
        struct Headless(Rc<MinimalSoftwareWindow>);
        impl Platform for Headless {
            fn create_window_adapter(&self)->Result<Rc<dyn WindowAdapter>,slint::PlatformError> { Ok(self.0.clone()) }
        }
        let window=MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        platform::set_platform(Box::new(Headless(window))).unwrap();
        let ui=MainWindow::new().unwrap();
        let session=bind(&ui,None); // no TDLib worker, login, account data or network
        let (tx,rx)=mpsc::channel();
        session.0.borrow_mut().sender=Some(tx);
        let (g,p,pick)=(ui.global::<Telegram>(),ui.global::<crate::StickerPanel>(),ui.global::<Pick>());
        g.set_ready(true); g.set_tab(0); change_chat(&g,1);
        let open=open_id();
        p.invoke_show(0,true);
        let req=p.get_request_id();
        assert!(matches!(rx.try_recv(),Ok(Command::StickerLoad(r,0,1,o)) if r==req && o==open));
        display(&ui,Update::StickerRows(req,vec![("🙂".into(),false)],stickers::Status::SearchEmpty));
        assert!(p.invoke_send(req,0));
        assert!(matches!(rx.try_recv(),Ok(Command::StickerSend(r,0,1,o,None)) if r==req && o==open));
        p.invoke_show(-1,true);
        assert!(matches!(rx.try_recv(),Ok(Command::StickerLoad(_, -1, 1, _))));
        display(&ui,Update::StickerRows(req,vec![("stale".into(),false)],stickers::Status::SearchFailed));
        assert_eq!(p.get_items().row_count(),0);
        assert_eq!(p.get_status_kind(),crate::PickerStatusKind::Loading);
        let result=p.invoke_insert("Я здесь".into(),"👋".into(),2,2);
        assert_eq!(result.value,"Я👋 здесь"); assert_eq!(result.cursor,6);
        let text=format!("{}\nпоследняя строка","я".repeat(3500));
        for key in ["bad", "0", ""] {
            pick.set_edit_text(text.as_str().into());
            pick.set_edit_key(key.into());
            assert!(!g.invoke_send(1,text.as_str().into()));
            assert!(rx.try_recv().is_err());
        }
        pick.set_edit_key("17".into()); pick.set_edit_text(text.as_str().into());
        g.set_draft(text.as_str().into());
        assert!(g.invoke_send(1,g.get_draft()));
        let Ok(Command::Edit(1,17,_,token,submitted))=rx.try_recv() else {panic!("expected edit")};
        assert_eq!(submitted,text); assert!(pick.get_saving_edit());
        display(&ui,Update::Edited(open,17,token,false));
        assert!(!pick.get_saving_edit()); assert_eq!(pick.get_edit_key(),"17"); assert_eq!(g.get_draft().as_str(),text);
        assert!(g.invoke_send(1,g.get_draft()));
        let Ok(Command::Edit(1,17,_,token,_))=rx.try_recv() else {panic!("expected retry")};
        g.set_draft("late IME composition".into());
        display(&ui,Update::Edited(open,17,token.wrapping_sub(1),true));
        assert!(pick.get_saving_edit());
        display(&ui,Update::Edited(open,17,token,true));
        assert!(g.get_draft().is_empty()); assert!(pick.get_edit_key().is_empty());

        // The worker is simulated. A switch must flush before the debounce timer,
        // never applying a stale server echo to an unsent local change.
        display(&ui,Update::Draft(1,"remote".into()));
        assert_eq!(g.get_draft(),"remote");
        let dock=ui.global::<crate::Dock>();
        g.set_draft("local\n🦀".into());
        dock.invoke_draft_edited(g.get_draft());
        display(&ui,Update::Draft(1,"stale".into()));
        assert_eq!(g.get_draft(),"local\n🦀");
        change_chat(&g,2);
        let Ok(Command::SaveDraft(1,seq,body))=rx.try_recv() else {panic!("expected a draft")};
        assert_eq!(body,"local\n🦀");
        assert!(g.get_draft().is_empty());
        display(&ui,Update::DraftResult(1,seq,true));
        change_chat(&g,1);
        assert_eq!(g.get_draft(),"local\n🦀");
        pick.set_edit_key("17".into());
        dock.invoke_draft_edited("not a draft".into());
        assert_eq!(dock.invoke_saved_draft(),"local\n🦀");
        pick.set_edit_key("".into());
        display(&ui,Update::Draft(1,String::new()));
        assert!(g.get_draft().is_empty());
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn back_restores_settings_through_a_calls_chat_and_profile_editor() {
        use slint::platform::{self, software_renderer::{MinimalSoftwareWindow, RepaintBufferType}, Platform, WindowAdapter};
        struct Headless(Rc<MinimalSoftwareWindow>);
        impl Platform for Headless {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> { Ok(self.0.clone()) }
        }
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        platform::set_platform(Box::new(Headless(window))).unwrap();
        let ui = MainWindow::new().unwrap();
        let session = bind(&ui, None);
        let (tx, _rx) = mpsc::channel();
        session.0.borrow_mut().sender = Some(tx);
        let g = ui.global::<Telegram>();
        g.set_ready(true);
        g.invoke_navigate(2);
        g.invoke_drill(1);
        assert!(g.get_can_return());
        assert_eq!(g.get_tab(), 1);
        g.invoke_drill(0);
        change_chat(&g, 13);
        g.invoke_back();
        assert_eq!(g.get_tab(), 1);
        assert_eq!(g.get_selected(), 0);
        g.invoke_back();
        assert_eq!(g.get_tab(), 2);
        assert!(!g.get_can_return());

        g.invoke_settings_page(1, "Папки с чатами".into());
        g.invoke_drill(0);
        g.invoke_back();
        assert_eq!(g.get_tab(), 2);
        assert_eq!(g.get_section(), 1);
        assert_eq!(g.get_section_name(), "Папки с чатами");

        g.invoke_navigate(0);
        change_chat(&g, 14);
        g.set_peer_open(true);
        // Return first from the confirmation, then the call sheet, then the profile.
        g.set_call_sheet(true);
        g.set_confirm_photo(true);
        g.invoke_back();
        assert!(!g.get_confirm_photo() && g.get_call_sheet() && g.get_peer_open());
        g.invoke_back();
        assert!(!g.get_call_sheet() && g.get_peer_open());
        g.invoke_edit_from_peer();
        assert!(g.get_return_to_peer());
        g.set_editing(true);
        g.invoke_back();
        assert!(!g.get_editing());
        assert!(!g.get_return_to_peer());
        assert!(g.get_peer_open());
        assert_eq!(g.get_selected(), 14);
        assert_eq!(g.get_tab(), 0);

        g.invoke_edit_from_peer();
        g.set_editing(true);
        display(&ui, Update::Save(false, "Перепроверьте"));
        assert!(g.get_editing(), "failed save retains editor and origin");
        display(&ui, Update::Save(true, "Сохранено"));
        assert!(!g.get_editing() && g.get_peer_open());

        g.set_peer_open(false);
        g.set_title("Исходный чат".into());
        g.set_picker(true);
        display(&ui, Update::Open(22, "Следующий чат".into()));
        assert!(!g.get_picker());
        assert_eq!(g.get_selected(), 22);
        g.invoke_back();
        assert!(g.get_picker());
        assert_eq!(g.get_selected(), 14);
        assert_eq!(g.get_title(), "Исходный чат");
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn profile_uses_recorder_and_jumps_without_losing_the_media_origin() {
        use slint::platform::{self, software_renderer::{MinimalSoftwareWindow, RepaintBufferType}, Platform, WindowAdapter};
        struct Headless(Rc<MinimalSoftwareWindow>);
        impl Platform for Headless {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> { Ok(self.0.clone()) }
        }
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        platform::set_platform(Box::new(Headless(window))).unwrap();
        let ui = MainWindow::new().unwrap();
        let session = bind(&ui, None);
        let (tx, rx) = mpsc::channel();
        session.0.borrow_mut().sender = Some(tx);
        let g = ui.global::<Telegram>();
        let vault = ui.global::<crate::Vault>();
        let recorder = ui.global::<crate::Recorder>();
        let id = 7_000_123_456_i64;
        g.set_ready(true);
        g.set_selected(14);
        g.set_peer_open(true);
        vault.set_owner(14);
        vault.set_epoch(5);
        vault.set_shelf_generation(8);
        vault.set_shelf(2);
        vault.set_entries(ModelRc::new(VecModel::from(vec![crate::Entry {
            title: "Test audio".into(), message: id.to_string().into(), chat: "421".into(), kind: 6, ..Default::default()
        }])));
        vault.invoke_playback(id.to_string().into());
        let Some(Command::Fetch(audio)) = rx.try_recv().ok() else { panic!("no playback command"); };
        assert_eq!(audio.message, id);
        assert_eq!(audio.kind, 6);
        assert!(!recorder.get_showing() && g.get_peer_open());
        assert_eq!(recorder.get_loading(), audio.key());
        assert_eq!(g.get_messages().row_count(), 0, "not part of loaded history");

        vault.set_shelf(0);
        vault.set_shelf_generation(9);
        vault.set_media(ModelRc::new(VecModel::from(vec![crate::Tile {
            message: id.to_string().into(), chat: "421".into(), kind: 1, ratio: 10_000, ..Default::default()
        }])));
        vault.invoke_playback(id.to_string().into());
        let Some(Command::Fetch(photo)) = rx.try_recv().ok() else { panic!("no media command"); };
        assert_ne!(audio.shelf, photo.shelf);
        assert!(recorder.get_profile() && recorder.get_showing());
        assert_eq!(recorder.get_current().kind, 1);
        g.invoke_back();
        assert!(!recorder.get_showing() && g.get_peer_open(), "viewer back must leave the profile open");

        // Fake the worker response for a Saved Messages result outside the selected history.
        g.set_peer_open(false);
        g.set_tab(2);
        display(&ui, Update::ShelfJump(5, 9, 21, id, true));
        assert_eq!(g.get_selected(), 21);
        assert_eq!(g.get_tab(), 0);
        assert!(rx.try_iter().any(|c| matches!(c, Command::History(21, _, Some(n)) if n == id)));
    }

    // Exercise lazy item construction and actual frame layout, not only navigation flags.
    #[cfg(not(target_os = "android"))]
    #[test]
    fn wide_settings_and_peer_profile_draw_without_an_account() {
        use slint::platform::{self, software_renderer::{MinimalSoftwareWindow, RepaintBufferType}, Platform, WindowAdapter};
        use std::{cell::Cell, time::Duration};
        struct Offscreen(Rc<MinimalSoftwareWindow>, Rc<Cell<u64>>);
        impl Platform for Offscreen {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                Ok(self.0.clone())
            }
            fn duration_since_start(&self) -> Duration { Duration::from_millis(self.1.get()) }
        }
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let ms = Rc::new(Cell::new(1_u64));
        platform::set_platform(Box::new(Offscreen(win.clone(), ms.clone()))).unwrap();
        let ui = MainWindow::new().unwrap();
        crate::preferences::bind(&ui, None);
        let session = bind(&ui, None); // Never start TDLib; the local queue is our fake peer.
        let (tx, rx) = mpsc::channel();
        session.0.borrow_mut().sender = Some(tx);
        let g = ui.global::<Telegram>();
        g.set_opened(true);
        g.set_ready(true);
        g.set_profile_ready(true);
        ui.show().unwrap();
        ui.window().set_size(slint::PhysicalSize::new(1140, 760));
        let frame = |width: u32, height: u32, delay: u64| {
            let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(width, height);
            ms.set(ms.get() + delay);
            platform::update_timers_and_animations();
            win.request_redraw();
            assert!(win.draw_if_needed(|r| { r.render(pixels.make_mut_slice(), width as usize); }));
            assert!(pixels.as_slice().iter().any(|p| p.r != p.b || p.g != p.r), "frame should contain UI");
        };
        let draw = |width, height| {
            for delay in [16, 260, 440] {
                frame(width, height, delay);
            }
        };
        let opened = |id| rx.try_iter().any(|c| matches!(c, Command::Gallery(_, owner, ref k, _) if owner == id && k == "open"));
        g.invoke_navigate(2);
        draw(1140, 760);
        assert!(opened(0), "wide settings must mount the actual own gallery");
        assert!(!ui.get_compact(), "wide fixture must exercise the split pane");
        // Press the Edit button rendered over the right pane, not a second page/tab.
        use slint::platform::{PointerEventButton, WindowEvent};
        let position = slint::LogicalPosition::new(1090.0, 35.0);
        let button = PointerEventButton::Left;
        ui.window().dispatch_event(WindowEvent::PointerPressed { position, button });
        ui.window().dispatch_event(WindowEvent::PointerReleased { position, button });
        assert!(g.get_editing(), "the own profile in wide settings has a clickable editor");
        assert_eq!(g.get_tab(), 2, "editing stays inside Settings");
        g.invoke_back();

        let p = ui.global::<crate::Preferences>();
        g.invoke_settings_page(0, "Оформление".into());
        p.invoke_change("preset".into(), 2, "".into());
        assert_eq!(p.get_preset(), 2);
        draw(1140, 760);
        g.invoke_back();
        g.invoke_settings_page(4, "Данные и память".into());
        draw(1140, 760);
        g.invoke_back();

        g.invoke_navigate(0);
        change_chat(&g, 17);
        g.set_group_chat(false);
        g.set_title("Fixture".into());
        use i_slint_core::accessibility::AccessibleStringProperty::{Id, ItemSelected};
        use i_slint_core::item_tree::ItemRc;
        fn find(item: ItemRc, id: &str) -> Option<ItemRc> {
            if item.accessible_string_property(Id).is_some_and(|s| s.as_str() == id) {
                return Some(item);
            }
            let mut child = item.first_child();
            while let Some(node) = child {
                child = node.next_sibling();
                if let Some(found) = find(node, id) { return Some(found); }
            }
            None
        }
        let item = |id| {
            let component = i_slint_core::window::WindowInner::from_pub(ui.window()).component();
            find(ItemRc::new(component, 0), id).unwrap_or_else(|| panic!("missing profile item: {id}"))
        };
        let origin = |id| {
            let node = item(id);
            node.map_to_window(node.geometry().origin)
        };
        let first = "profile-tab-0";
        let gifts = "profile-tab-1";
        let strip = "profile-shelves";
        // Settle a pending tab animation before testing the profile route itself.
        draw(1140, 760);
        g.set_peer_open(true);
        frame(1140, 760, 16);
        let wide_start = origin(strip).x;
        draw(1140, 760);
        assert_eq!(wide_start, origin(strip).x, "wide profile must not translate");
        assert!(opened(17), "peer profile must mount the actual peer gallery");
        let v = ui.global::<crate::Vault>();
        v.set_shelves(ModelRc::new(VecModel::from(
            (0..7).map(|kind| crate::Shelf {
                kind, label: format!("Synthetic shelf {kind}").into(), ..Default::default()
            }).collect::<Vec<_>>(),
        )));
        v.set_gifts(ModelRc::new(VecModel::from(vec![crate::Tile {
            title:"Gift".into(), ..Default::default()
        }])));
        ui.window().set_size(slint::PhysicalSize::new(980, 720));
        draw(980, 720);

        let click = |position| {
            ui.window().dispatch_event(WindowEvent::PointerPressed { position, button });
            ui.window().dispatch_event(WindowEvent::PointerReleased { position, button });
        };
        let gift_origin = origin(gifts);
        click(slint::LogicalPosition::new(gift_origin.x + 12.0, gift_origin.y + 12.0));
        assert!(item(gifts).accessible_string_property(ItemSelected).is_some_and(|s| s.as_str() == "true"));
        let start = origin(first);
        let pos = slint::LogicalPosition::new(start.x + 10.0, start.y + 12.0);
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position: pos, delta_x: 0.0, delta_y: -42.0,
        });
        draw(980, 720);
        let scrolled = origin(first);
        assert!(scrolled.x < start.x - 25.0, "vertical wheel must move an overflowing strip horizontally");
        click(pos); // first tab is clipped at the left but still clickable at pos
        draw(980, 720);
        assert!(item(first).accessible_string_property(ItemSelected).is_some_and(|s| s.as_str() == "true"));
        assert_eq!(origin(first).x, scrolled.x, "selecting a partially visible tab must retain the offset");

        let drag_start = slint::LogicalPosition::new(pos.x + 95.0, pos.y);
        let drag_end = slint::LogicalPosition::new(pos.x + 30.0, pos.y);
        ui.window().dispatch_event(WindowEvent::PointerPressed { position: drag_start, button });
        ui.window().dispatch_event(WindowEvent::PointerMoved { position: drag_end });
        ui.window().dispatch_event(WindowEvent::PointerReleased { position: drag_end, button });
        draw(980, 720);
        assert_eq!(origin(first).x, scrolled.x, "desktop mouse drag must not scroll the strip");

        g.set_peer_open(false);
        ui.window().set_size(slint::PhysicalSize::new(540, 720));
        draw(540, 720);
        assert!(ui.get_compact(), "narrow fixture must exercise the single pane");
        g.set_peer_open(true);
        frame(540, 720, 16);
        let narrow_start = origin(strip).x;
        draw(540, 720);
        assert!(narrow_start > origin(strip).x + 8.0, "narrow profile should retain its entry animation");

        // Match native Android sample order. A y-dominant gesture on the
        // rail must stay there regardless of the viewport's x limits.
        let metrics=ui.global::<crate::Metrics>();
        metrics.set_mobile(true);
        v.set_loaded_stories(true);
        v.set_stories(ModelRc::new(VecModel::from(vec![crate::Tile::default(); 45])));
        v.set_shelves(ModelRc::new(VecModel::from(
            (0..7).map(|kind| crate::Shelf {
                kind, label: format!("Synthetic shelf {kind}").into(), ..Default::default()
            }).collect::<Vec<_>>(),
        )));
        draw(540,720);
        let begin_touch=|position:slint::LogicalPosition| {
            metrics.set_touch_y(position.y);
            metrics.set_gesture(metrics.get_gesture()+1);
            metrics.set_touching(true);
            ui.window().dispatch_event(WindowEvent::PointerPressed {position,button});
        };
        let move_touch=|position:slint::LogicalPosition| {
            metrics.set_touch_y(position.y);
            ui.window().dispatch_event(WindowEvent::PointerMoved {position});
        };
        let end_touch=|position:slint::LogicalPosition| {
            metrics.set_touching(false);
            ui.window().dispatch_event(WindowEvent::PointerReleased {position,button});
        };
        let initial=origin(strip);
        let before=origin(first).x;
        let point=|dx,dy| slint::LogicalPosition::new(initial.x+125.0+dx,initial.y+18.0+dy);
        begin_touch(point(0.0,0.0));
        move_touch(point(-42.0,-105.0));
        assert!(origin(first).x < before-25.0, "x component of a vertical-dominant rail touch must translate tabs");
        assert_eq!(origin(strip).y,initial.y,"dy over the rail must not move the vertical parent");
        move_touch(point(160.0,-140.0));
        assert_eq!(origin(first).x,before,"left edge must clamp");
        assert_eq!(origin(strip).y,initial.y,"dy must not escape the horizontal edge");
        end_touch(point(160.0,-140.0));
        draw(540,720);
        assert_eq!(origin(strip).y,initial.y);
        begin_touch(point(0.0,100.0));
        move_touch(point(0.0,60.0));
        move_touch(point(0.0,0.0));
        end_touch(point(0.0,0.0));
        draw(540,720);
        assert!(origin(strip).y < initial.y-20.0,"a new gesture outside the rail must scroll vertically");

        v.set_shelf(0);
        v.set_shelf_generation(5);
        v.set_media(ModelRc::new(VecModel::from((1..=90).map(|id| crate::Tile {
            key:id.to_string().into(),..Default::default()
        }).collect::<Vec<_>>())));
        let e=v.get_epoch();
        assert!(vault::request_band(&v,"5:0:12:90").is_some());
        vault::shelf_image(&ui,e,5,1,image::RgbaImage::new(4,4));
        assert_eq!(v.get_media().row_data(0).unwrap().pic.size().width,4);
        assert!(vault::request_band(&v,"5:40:12:90").is_some());
        assert_eq!(v.get_media().row_data(0).unwrap().pic.size().width,0,"old offscreen row must drop RGBA");
        vault::shelf_image(&ui,e,4,41,image::RgbaImage::new(4,4));
        vault::shelf_image(&ui,e,5,1,image::RgbaImage::new(4,4));
        assert_eq!(v.get_media().row_data(40).unwrap().pic.size().width,0,"old shelf result must not apply");
        assert_eq!(v.get_media().row_data(0).unwrap().pic.size().width,0,"offscreen result must not attach");
        vault::shelf_image(&ui,e,5,41,image::RgbaImage::new(4,4));
        assert_eq!(v.get_media().row_data(40).unwrap().pic.size().width,4);
        vault::clear_band(&v);
        assert_eq!(v.get_media().row_data(40).unwrap().pic.size().width,0,"closing must release the band");
        ui.hide().unwrap();
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn settings_touch_drag_and_editor_exit_clear_native_focus() {
        use i_slint_core::{
            accessibility::AccessibleStringProperty::Id,
            input::MouseEvent,
            item_tree::ItemRc,
            lengths::logical_point_from_api,
            window::WindowInner,
            InternalToken,
        };
        use slint::platform::{
            self,
            software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
            Key, Platform, PointerEventButton, WindowAdapter, WindowEvent,
        };
        use std::{cell::Cell, time::Duration};

        struct Offscreen(Rc<MinimalSoftwareWindow>, Rc<Cell<u64>>);
        impl Platform for Offscreen {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                Ok(self.0.clone())
            }
            fn duration_since_start(&self) -> Duration {
                Duration::from_millis(self.1.get())
            }
        }
        fn find(item: ItemRc, id: &str) -> Option<ItemRc> {
            if item.accessible_string_property(Id).is_some_and(|s| s.as_str() == id) {
                return Some(item);
            }
            let mut child = item.first_child();
            while let Some(node) = child {
                child = node.next_sibling();
                if let Some(result) = find(node, id) { return Some(result); }
            }
            None
        }
        let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let ms = Rc::new(Cell::new(1_u64));
        platform::set_platform(Box::new(Offscreen(win.clone(), ms.clone()))).unwrap();
        let ui = MainWindow::new().unwrap();
        crate::preferences::bind(&ui, None);
        let _session = bind(&ui, None); // Never start TDLib or use a saved profile.
        let g = ui.global::<Telegram>();
        let prefs = ui.global::<crate::Preferences>();
        let metrics = ui.global::<crate::Metrics>();
        metrics.set_mobile(true);
        g.set_opened(true);
        g.set_ready(true);
        ui.show().unwrap();
        // Match a narrow phone-sized settings layout rather than the wide split pane.
        ui.window().set_size(slint::PhysicalSize::new(400, 760));
        let update = |delay| {
            ms.set(ms.get() + delay);
            platform::update_timers_and_animations();
            let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(400, 760);
            win.request_redraw();
            assert!(win.draw_if_needed(|r| { r.render(pixels.make_mut_slice(), 400); }));
        };
        let runtime = WindowInner::from_pub(ui.window());
        let item = |id| {
            find(ItemRc::new(runtime.component(), 0), id)
                .unwrap_or_else(|| panic!("missing visible settings item {id}"))
        };
        let center = |id| {
            let item = item(id);
            let area = item.geometry();
            let o = item.map_to_window(area.origin);
            (o.x + area.width()/2.0, o.y + area.height()/2.0)
        };
        let point = |(x, y)| logical_point_from_api(slint::LogicalPosition::new(x, y));
        let down = |at| runtime.process_mouse_input(MouseEvent::Pressed {
            position: point(at), button: PointerEventButton::Left, click_count: 0, is_touch: true,
        });
        let step = |at| runtime.process_mouse_input(MouseEvent::Moved { position: point(at), is_touch: true });
        let up = |at| {
            runtime.process_mouse_input(MouseEvent::Released {
                position: point(at), button: PointerEventButton::Left, click_count: 0, is_touch: true,
            });
            // Mirror NativeActivity's completion of each touch; skip Exit
            // when the original text editor retains focus for selection.
            if !runtime.text_input_focused() { runtime.process_mouse_input(MouseEvent::Exit); }
        };
        let tap = |id| {
            let at = center(id); down(at); update(140); up(at); update(240);
        };
        let escape = || {
            ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Escape.into() });
            ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Escape.into() });
        };
        g.invoke_navigate(2);
        g.invoke_settings_page(4, "Данные и память".into());
        update(360);
        let row = item("settings-autoplay-gif");
        let bounds = row.geometry();
        let origin = row.map_to_window(bounds.origin);
        // Right-aligned track: 14px row padding plus 37px track radius.
        let (x, y) = (origin.x + bounds.width() - 51.0, origin.y + bounds.height()/2.0);
        let left = (x - 13.0, y);
        let right = (x + 13.0, y);
        assert!(prefs.get_gifs());

        down(right);
        update(150); // exercise Flickable's real delayed touch forwarding
        step((x + 4.0, y));
        assert!(prefs.get_switch_dragging());
        assert!(prefs.get_gifs(), "no settings commits during move");
        step((left.0, y + 10.0)); // small incidental dy after horizontal lock
        up((left.0, y + 10.0));
        assert!(!prefs.get_gifs());
        assert!(!prefs.get_switch_dragging());
        update(220);

        down(left); update(150); step((x - 4.0, y)); step(right); up(right);
        assert!(prefs.get_gifs(), "drag both directions, one commit each");
        update(220);
        down(right); update(150); step((right.0, y + 18.0)); up((right.0, y + 30.0));
        assert!(prefs.get_gifs(), "vertical scroll must not toggle");
        update(360);

        g.invoke_settings_page(0, "Оформление".into());
        update(350);
        tap("settings-custom-colors");
        tap("settings-accent-input");
        assert!(runtime.text_input_focused(), "touch must focus the actual colour input");
        let colour = item("settings-accent-input");
        let keyboard = |height| ui.window().set_virtual_keyboard(
            slint::LogicalPosition::new(0.0, 760.0-height),
            slint::LogicalSize::new(400.0, height),
            InternalToken,
        );
        keyboard(160.0);
        update(180);
        escape(); // IME layer only, but detach text focus even with mock inset still visible
        assert_eq!(g.get_section(), 0);
        assert!(!runtime.text_input_focused());
        let typed = |s: &'static str| ui.window().dispatch_event(WindowEvent::KeyPressed { text: s.into() });
        let old = colour.downcast::<i_slint_core::items::TextInput>().unwrap();
        let before = old.as_pin_ref().text();
        typed("Q");
        assert_eq!(old.as_pin_ref().text(), before, "the IME's old owner cannot accept typing");

        keyboard(0.0);
        update(310);
        tap("settings-accent-input");
        assert!(runtime.text_input_focused());
        tap("settings-custom-colors"); // physical close, while a field owns the native focus
        assert!(!runtime.text_input_focused());
        assert!(find(ItemRc::new(runtime.component(), 0), "settings-accent-input").is_none());
        typed("Z");
        assert_eq!(old.as_pin_ref().text(), before);
        escape();
        assert_eq!(g.get_tab(), 2);
        assert_eq!(g.get_section(), -1);
        assert!(!runtime.text_input_focused());
        ui.hide().unwrap();
    }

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
