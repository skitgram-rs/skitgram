use super::*;
use slint::SharedString;
thread_local! {static ACTIVE:RefCell<Option<Gallery>>=const{RefCell::new(None)};}
struct Gallery {
    ticket: playback::Ticket,
    own_saved_shelf: bool,
    keys: Vec<SharedString>,
    path: Option<playback::MediaFile>,
}
pub(super) fn shutdown() {
    ACTIVE.set(None)
}

fn credit_data(
    outgoing: bool,
    own_saved_shelf: bool,
    sender: &SharedString,
    sent: &SharedString,
    fallback_title: impl FnOnce() -> SharedString,
) -> crate::ViewerCreditData {
    use crate::ViewerCreditAuthorKind as Kind;
    let (author_kind, author) = if outgoing {
        (Kind::Outgoing, SharedString::default())
    } else if own_saved_shelf {
        (Kind::SavedMessages, SharedString::default())
    } else {
        (Kind::Raw, if sender.is_empty() { fallback_title() } else { sender.clone() })
    };
    crate::ViewerCreditData { author_kind, author, sent: sent.clone() }
}

fn set_credit(g: &Telegram, r: &Recorder, m: &MessageItem, own_saved_shelf: bool) {
    r.set_credit_data(credit_data(m.outgoing, own_saved_shelf, &m.sender, &m.sent, || g.get_title()));
}
fn album_row(kind: i32, from_chat: bool, caption: &str) -> crate::ViewerAlbumRow {
    use crate::ViewerAlbumKind as Kind;
    let kind = match kind { 1 => Kind::Photo, 4 => Kind::Gif, _ => Kind::Video };
    let preview = if from_chat {
        caption.chars().take(36).collect::<String>().into()
    } else {
        SharedString::default()
    };
    crate::ViewerAlbumRow { kind, from_chat, preview }
}

fn typed_album(dates: Vec<SharedString>, rows: Vec<crate::ViewerAlbumRow>) -> crate::ViewerAlbumData {
    debug_assert_eq!(dates.len(), rows.len());
    crate::ViewerAlbumData {
        typed: true,
        dates: ModelRc::new(VecModel::from(dates)),
        rows: ModelRc::new(VecModel::from(rows)),
    }
}

// Comparing the actual opaque keys (not dates or localized captions) keeps
// the edge press valid during metadata refresh, but not during list replacement.
fn publish_album_order(keys: Vec<SharedString>) -> bool {
    ACTIVE.with_borrow_mut(|slot| {
        let Some(view) = slot.as_mut() else { return true; };
        if view.keys == keys { return false; }
        view.keys = keys;
        true
    })
}

// Paint the tapped row alone. Populating neighbours is intentionally independent
// of both the tap and completion of the download.
pub(super) fn preview(ui: &MainWindow, ticket: playback::Ticket, m: MessageItem) {
    let r = ui.global::<Recorder>();
    let g = ui.global::<Telegram>();
    let own_saved_shelf = ticket.shelf.is_some() && ui.global::<crate::Vault>().get_owner() == 0;
    set_credit(&g, &r, &m, own_saved_shelf);
    let key: SharedString = if ticket.shelf.is_some() { ticket.message.to_string().into() } else { m.key.clone() };
    r.set_profile(ticket.shelf.is_some());
    r.set_full(m.thumb.clone());
    r.set_current(m);
    r.set_album(false);
    r.set_menu(false);
    r.set_original_ready(false);
    r.set_load_failed(false);
    r.set_position(0);
    r.invoke_use_typed_choices(typed_album(vec![SharedString::default()], vec![crate::ViewerAlbumRow::default()]), true);
    ACTIVE.set(Some(Gallery {
        ticket,
        own_saved_shelf,
        keys: vec![key],
        path: None,
    }));
    r.set_showing(true);
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::ZERO, move || {
        if let Some(ui) = weak.upgrade().filter(|_| active(ticket)) {
            reconcile(&ui)
        }
    });
}
fn active(ticket: playback::Ticket) -> bool {
    ACTIVE.with_borrow(|slot| slot.as_ref().is_some_and(|v| v.ticket == ticket))
}
pub(super) fn reconcile(ui: &MainWindow) {
    let r = ui.global::<Recorder>();
    if !r.get_showing() {
        return;
    }
    let Some((ticket, own_saved_shelf)) = ACTIVE.with_borrow(|s| s.as_ref().map(|v| (v.ticket, v.own_saved_shelf))) else {
        return;
    };
    let g = ui.global::<Telegram>();
    let Some(current) = valid(ui, ticket) else {
        close(&r);
        return;
    };
    set_credit(&g, &r, &current, own_saved_shelf);
    if !r.get_original_ready() && current.thumb.size().width > 0 {
        r.set_full(current.thumb.clone());
    }
    r.set_current(current.clone());
    let mut keys = vec![];
    let mut dates = vec![];
    let mut rows = vec![];
    if ticket.shelf.is_some() {
        let v = ui.global::<crate::Vault>();
        for tile in v.get_media().iter().filter(|tile| matches!(tile.kind, 1 | 2 | 4)) {
            if tile.message.parse::<i64>() == Ok(ticket.message) { r.set_position(keys.len() as i32); }
            dates.push(time_label(tile.date as i64, false).into());
            rows.push(album_row(tile.kind, false, ""));
            keys.push(tile.message);
        }
        let order_changed = publish_album_order(keys);
        r.invoke_use_typed_choices(typed_album(dates, rows), order_changed);
        return;
    }
    for m in g
        .get_messages()
        .iter()
        .filter(|m| matches!(m.kind, 1 | 2 | 4))
    {
        if m.key == current.key {
            r.set_position(keys.len() as i32)
        }
        keys.push(m.key);
        dates.push(m.sent);
        rows.push(album_row(m.kind, true, m.caption.as_str()));
    }
    let order_changed = publish_album_order(keys);
    r.invoke_use_typed_choices(typed_album(dates, rows), order_changed);
}
pub(super) fn upgrade(ui: &MainWindow, row: &MessageItem) {
    let r = ui.global::<Recorder>();
    if r.get_showing()
        && !r.get_original_ready()
        && r.get_current().key == row.key
        && r.get_current().media_version == row.media_version
        && row.thumb.size().width > 0
    {
        r.set_full(row.thumb.clone());
        r.set_current(row.clone());
    }
}
pub(super) fn ready(
    ui: &MainWindow,
    ticket: playback::Ticket,
    path: playback::MediaFile,
    image: Option<(image::RgbaImage, decoders::Permit)>,
) {
    if !active(ticket) {
        return;
    }
    let r = ui.global::<Recorder>();
    if path.path.is_empty() || (ticket.kind == 1 && image.is_none()) {
        r.set_load_failed(true);
        r.set_loading(Default::default());
        return;
    }
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(v) = slot {
            v.path = Some(path.clone());
        }
    });
    r.set_original_ready(true);
    r.set_load_failed(false);
    if let Some((img, _permit)) = image {
        r.set_full(to_image(&img));
        r.set_loading(Default::default());
    } else {
        inline::play(&r, ticket, path);
        inline::start_clock(ui);
    }
}
pub(super) fn close(r: &Recorder) {
    cancel_waiting();
    shutdown();
    r.set_showing(false);
    r.set_profile(false);
    SHELF_ROW.set(None);
    r.set_menu(false);
    r.set_album(false);
    r.set_original_ready(false);
    r.set_load_failed(false);
    r.invoke_use_plain_choices(Default::default());
    r.set_current(Default::default());
    r.set_full(Default::default());
    r.set_loading(Default::default());
    r.set_serial(r.get_serial().wrapping_add(1));
    inline::tap(r, "");
}
pub(super) fn bind(ui: &MainWindow) {
    let weak = ui.as_weak();
    ui.global::<Recorder>().on_viewer(move|code|{
 let Some(ui)=weak.upgrade()else{return};
 let r=ui.global::<Recorder>();let g=ui.global::<Telegram>();
 r.set_menu(false);r.set_album(false);
 let data=ACTIVE.with_borrow(|slot|{
 let v=slot.as_ref()?;
 if !valid_scope(&ui,v.ticket){return None}
 let index=if code>=100{code-100}else{r.get_position()};
 Some((v.keys.get(index as usize)?.clone(),v.path.clone(),v.ticket))
 });
 let Some((key,path,ticket))=data else{close(&r);return};
 let shelf=ticket.shelf;
 let Some((i,row))=(if shelf.is_some() {valid(&ui,ticket).map(|row|(0,row))} else {key.parse().ok().and_then(|id|indexed(&g,id))})else{close(&r);return};
 let replay=|key:SharedString|{if shelf.is_some(){open_shelf(&ui,key)}else{r.invoke_open(key)}};
 match code{
 100.. =>if key.parse::<i64>()!=Ok(ticket.message){replay(key)},
 0=>close(&r),
 1=>{
     close(&r);
     if let Some(shelf)=shelf {
         ui.global::<crate::Vault>().invoke_request("source".into(),format!("{}:{}",shelf.generation,ticket.message).into());
     } else {timeline::locate(&ui,key);}
 },
 2|3 if shelf.is_none() && (code==3||row.exportable)=>{close(&r);let p=ui.global::<Pick>();p.invoke_act("cancel".into());p.invoke_range(i as i32,i as i32);if p.get_count()==1{p.set_panel(code-1)}},
 4|5 if row.exportable=>{
 let Some(path)=path else{return};
 #[cfg(target_os="android")] android(if code==5{7}else if row.kind==1{40}else if path.gif{42}else{41},&path.path);
 #[cfg(windows)] let path=path.path;
 #[cfg(windows)] {
 use std::os::windows::process::CommandExt;
 let ok=if code==5{win::save(&ui,path);true}else{
 std::process::Command::new("powershell.exe").creation_flags(0x08000000).env("SKITGRAM_FILE",path).env("IS_PHOTO",row.kind.to_string()).args(["-NoProfile","-STA","-Command",r#"Add-Type -AssemblyName PresentationCore
if($env:IS_PHOTO -eq '1'){[Windows.Clipboard]::SetImage([Windows.Media.Imaging.BitmapFrame]::Create([Uri]::new($env:SKITGRAM_FILE)))}else{$files=[Collections.Specialized.StringCollection]::new();[void]$files.Add($env:SKITGRAM_FILE);[Windows.Clipboard]::SetFileDropList($files)}"#]).spawn().is_ok()};
 if !ok{g.invoke_show_media_notice(crate::MediaNoticeKind::CopyStartFailed)}
 }
 },
 6=>r.invoke_open_viewer_album(),
 8 if r.get_load_failed()=>replay(key),
 7 if matches!(row.kind,2|4)=>{let Some(path)=path else{return};let key=ticket.key();if !inline::tap(&r,&key){r.set_loading(key.into());inline::play(&r,ticket,path);inline::start_clock(&ui);}},
 _=>()
 }
 });
}
