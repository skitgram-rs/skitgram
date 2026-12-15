use super::*;
use slint::SharedString;
thread_local! {static ACTIVE:RefCell<Option<Gallery>>=const{RefCell::new(None)};}
struct Gallery {
    ticket: playback::Ticket,
    keys: Vec<SharedString>,
    path: Option<playback::MediaFile>,
}
pub(super) fn shutdown() {
    ACTIVE.set(None)
}

fn set_credit(g: &Telegram, r: &Recorder, m: &MessageItem) {
    let author = if m.outgoing {
        "Вы".into()
    } else if m.sender.is_empty() {
        g.get_title()
    } else {
        m.sender.clone()
    };
    r.set_credit(format!("{} · {}", author, m.sent).into());
}
// Paint the tapped row alone. Populating neighbours is intentionally independent
// of both the tap and completion of the download.
pub(super) fn preview(ui: &MainWindow, ticket: playback::Ticket, m: MessageItem) {
    let r = ui.global::<Recorder>();
    let g = ui.global::<Telegram>();
    set_credit(&g, &r, &m);
    let key = m.key.clone();
    r.set_full(m.thumb.clone());
    r.set_current(m);
    r.set_album(false);
    r.set_menu(false);
    r.set_original_ready(false);
    r.set_load_failed(false);
    r.set_position(0);
    r.set_choices(ModelRc::new(VecModel::from(vec![SharedString::default()])));
    ACTIVE.set(Some(Gallery {
        ticket,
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
    let Some(ticket) = ACTIVE.with_borrow(|s| s.as_ref().map(|v| v.ticket)) else {
        return;
    };
    let g = ui.global::<Telegram>();
    let Some(current) = valid(ui, ticket) else {
        close(&r);
        return;
    };
    set_credit(&g, &r, &current);
    if !r.get_original_ready() && current.thumb.size().width > 0 {
        r.set_full(current.thumb.clone());
    }
    r.set_current(current.clone());
    let mut keys = vec![];
    let mut labels = vec![];
    for m in g
        .get_messages()
        .iter()
        .filter(|m| matches!(m.kind, 1 | 2 | 4))
    {
        if m.key == current.key {
            r.set_position(keys.len() as i32)
        }
        keys.push(m.key);
        labels.push(
            format!(
                "{} · {}  {}",
                match m.kind {
                    1 => "Фото",
                    4 => "GIF",
                    _ => "Видео",
                },
                m.sent,
                m.caption.chars().take(36).collect::<String>()
            )
            .into(),
        );
    }
    ACTIVE.with_borrow_mut(|s| {
        if let Some(v) = s {
            v.keys = keys
        }
    });
    r.set_choices(ModelRc::new(VecModel::from(labels)));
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
    r.set_menu(false);
    r.set_album(false);
    r.set_original_ready(false);
    r.set_load_failed(false);
    r.set_choices(Default::default());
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
 if v.ticket.chat!=g.get_selected() || v.ticket.generation!=open_id(){return None}
 let index=if code>=100{code-100}else{r.get_position()};
 Some((v.keys.get(index as usize)?.clone(),v.path.clone(),v.ticket))
 });
 let Some((key,path,ticket))=data else{close(&r);return};
 let Some((i,row))=key.parse().ok().and_then(|id|indexed(&g,id))else{close(&r);return};
 match code{
 100.. =>if key!=r.get_current().key && r.get_loading()!=key{r.invoke_open(key)},
 0=>close(&r),
 1=>{close(&r);timeline::locate(&ui,key);},
 2|3 if code==3||row.exportable=>{close(&r);let p=ui.global::<Pick>();p.invoke_act("cancel".into());p.invoke_range(i as i32,i as i32);if p.get_count()==1{p.set_panel(code-1)}},
 4|5 if row.exportable=>{
 let Some(path)=path else{return};
 #[cfg(target_os="android")] android(if code==5{7}else if row.kind==1{40}else if path.gif{42}else{41},&path.path);
 #[cfg(windows)] let path=path.path;
 #[cfg(windows)] {
 use std::os::windows::process::CommandExt;
 let ok=if code==5{win::save(&path).is_ok()}else{
 std::process::Command::new("powershell.exe").creation_flags(0x08000000).env("SKITGRAM_FILE",path).env("IS_PHOTO",row.kind.to_string()).args(["-NoProfile","-STA","-Command",r#"Add-Type -AssemblyName PresentationCore
if($env:IS_PHOTO -eq '1'){[Windows.Clipboard]::SetImage([Windows.Media.Imaging.BitmapFrame]::Create([Uri]::new($env:SKITGRAM_FILE)))}else{$files=[Collections.Specialized.StringCollection]::new();[void]$files.Add($env:SKITGRAM_FILE);[Windows.Clipboard]::SetFileDropList($files)}"#]).spawn().is_ok()};
 if !ok{g.set_notice("Операция недоступна".into())}
 }
 },
 6=>r.set_album(true),
 8 if r.get_load_failed()=>r.invoke_open(key),
 7 if matches!(row.kind,2|4)=>{let Some(path)=path else{return};if !inline::tap(&r,&key){r.set_loading(key);inline::play(&r,ticket,path);inline::start_clock(&ui);}},
 _=>()
 }
 });
}
