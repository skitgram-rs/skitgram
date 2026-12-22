//! Android one-shot owner. All Slint and transfer ownership lives on the UI thread.
use super::{inline::tgs_preview::{once::{Outcome, Run, Signal}, Permit}, *};
use std::collections::VecDeque;
use std::sync::Arc;

const PENDING: usize = 6;
const STILLS: usize = 6; // At most six 256px RGBA last frames per live chat.
const RESOLVE_AGE: Duration = Duration::from_secs(12);
const FETCH_AGE: Duration = Duration::from_secs(16);
const MOUNT_GRACE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq)]
struct Scope {
    epoch: i32,
    open: u64,
    chat: i32,
}
impl Scope {
    fn current(ui: &MainWindow) -> Self {
        let g = ui.global::<Telegram>();
        Self {epoch:g.get_epoch(),open:open_id(),chat:g.get_selected()}
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    scope: Scope,
    id: i64,
    asset: i64,
    version: i32,
}
fn typed(scope: Scope,id: i64,row: &MessageItem) -> Option<Key> {
    let asset: i64 = row.regular_asset.parse().ok()?;
    (id>0 && asset>0 && row.regular_tgs && row.kind==4 && row.sticker && row.emoji>0 && row.reply_name.is_empty())
        .then_some(Key {scope,id,asset,version:row.media_version})
}
struct Request {scope: Scope,id: i64,symbol:SharedString,created: Instant}
struct Still {key: Key,frame: Image,model: ModelRc<Image>,file: Option<playback::MediaFile>}
enum Source {
    Fetch(playback::Ticket),
    File(playback::MediaFile),
}
struct Playing {
    nonce: u64,
    key: Key,
    source: Source,
    run: Option<Arc<Run>>,
    model: ModelRc<Image>,
    finished: bool,
    drew: bool,
    refresh_tried: bool,
}
impl Drop for Playing {
    fn drop(&mut self) {
        Permit::abandon(self.nonce);
        if let Some(run)=&self.run {run.cancel();}
        if let Source::Fetch(ticket)=&self.source { release_transfer(*ticket,true); }
    }
}
#[derive(Default)]
struct Owner {
    next_nonce: u64,
    resumed: bool,
    surface: bool,
    has_focus: bool,
    view: Option<(planner::Viewport,bool)>,
    pending: VecDeque<Request>,
    seen: VecDeque<(Scope,i64)>,
    active: Option<Playing>,
    stills: VecDeque<Still>,
    // Retain pixels only, never a previous chat model or media handle.
    posters: VecDeque<(Key,Image)>,
    rejected: VecDeque<Key>,
}
thread_local! {
    static OWNER: RefCell<Owner> = RefCell::new(Owner::default());
    static FETCH_LIMIT: slint::Timer = slint::Timer::default();
}
fn set_frame(model: &ModelRc<Image>,image: Image) {
    if model.row_count()==1 { model.set_row_data(0,image); }
}
fn release_transfer(ticket: playback::Ticket,cancel: bool) {
    let owned=AUTO.with_borrow_mut(|auto| {
        if auto.once_waiting!=Some(ticket){return false;}
        auto.once_waiting=None;
        true
    });
    if owned {
        FETCH_LIMIT.with(|timer|timer.stop());
        if cancel {cancel_preview(Some((ticket,Instant::now())));}
    }
}
// Same owner/negative serial as generic chat prefetch. Positive foreground
// player always wins; the TDLib worker repeats this guard across the queue.
fn fetch(ui: &MainWindow,key: Key, refresh: bool) -> Option<playback::Ticket> {
    if WAITING.with_borrow(|waiting|waiting.is_some()) {return None;}
    let (ticket,displaced)=AUTO.with_borrow_mut(|auto|{
        auto.serial=auto.serial.wrapping_sub(1).min(-1);
        let t=playback::Ticket {shelf:None,chat:key.scope.chat,generation:key.scope.open,
            message:key.id,seq:auto.serial,kind:4,version:key.version};
        auto.once_waiting=Some(t);
        (t,auto.waiting.take())
    });
    cancel_preview(displaced);
    if !PIPE.with_borrow(|p|p.as_ref().and_then(std::rc::Weak::upgrade)
        .is_some_and(|p|p.borrow().send(Command::FetchBuiltinTgs(ticket,key.asset,refresh)))) {
        release_transfer(ticket,false);
        return None;
    }
    let weak=ui.as_weak();
    FETCH_LIMIT.with(|timer|timer.start(slint::TimerMode::SingleShot,FETCH_AGE,move||{
        if let Some(ui)=weak.upgrade() {received(&ui,ticket,Default::default());}
    }));
    Some(ticket)
}
fn scope_allowed(owner: &Owner,ui: &MainWindow) -> bool {
    owner.resumed && owner.surface && owner.has_focus && allow_builtin_emoji(ui)
        && ui.global::<crate::Metrics>().get_mobile()
        && ui.global::<Pick>().get_count()==0 && ui.global::<Pick>().get_panel()==0
        && ui.global::<Pick>().get_menu()<0
}
fn visible(owner:&Owner,scope:Scope,i:usize)->bool{
    owner.view.as_ref().is_some_and(|(v,on)|*on && v.open==scope.open
        && v.handle==scope.chat && v.cover.valid() && v.visible.contains(&i))
}
fn valid(owner:&Owner,ui:&MainWindow,key:Key)->bool{
    scope_allowed(owner,ui) && Scope::current(ui)==key.scope
        && indexed(&ui.global::<Telegram>(),key.id).is_some_and(|(i,row)|
            visible(owner,key.scope,i) && typed(key.scope,key.id,&row)==Some(key))
}
fn discard_active() {
    // Drop cancels producer/transfer; Slint row notifications happen after
    // Owner's RefCell borrow is gone. Keep a previously completed replay still.
    let stopped=OWNER.with_borrow_mut(|owner| {
        owner.active.take().filter(|p|p.drew).map(|p|{
            let previous=owner.stills.iter().find(|s|s.key==p.key)
                .map(|s|s.frame.clone()).unwrap_or_default();
            (p.model.clone(),previous)
        })
    });
    if let Some((model,previous))=stopped {set_frame(&model,previous);}
}
pub(super) fn pause() {
    discard_active();
    OWNER.with_borrow_mut(|owner|owner.pending.clear());
}
pub(super) fn reset() {
    pause();
    let stills=OWNER.with_borrow_mut(|o|{o.seen.clear();o.rejected.clear();o.view=None;std::mem::take(&mut o.stills)});
    for still in stills {set_frame(&still.model,Image::default());}
}
pub(crate) fn lifecycle(event: &i_slint_backend_android_activity::android_activity::PollEvent<'_>) {
    use i_slint_backend_android_activity::android_activity::{MainEvent,PollEvent};
    let withdraw=OWNER.with_borrow_mut(|o|match event {
        PollEvent::Main(MainEvent::Resume {..}) => {o.resumed=true;false},
        PollEvent::Main(MainEvent::InitWindow {..}) => {o.surface=true;false},
        PollEvent::Main(MainEvent::GainedFocus) => {o.has_focus=true;false},
        PollEvent::Main(MainEvent::Pause) => {o.resumed=false;true},
        PollEvent::Main(MainEvent::TerminateWindow {..}) => {o.surface=false;true},
        PollEvent::Main(MainEvent::LostFocus) => {o.has_focus=false;true},
        PollEvent::Main(MainEvent::Destroy) => {o.resumed=false;o.surface=false;o.has_focus=false;true},
        _=>false,
    });
    if withdraw {pause();}
}
pub(super) fn held(ui:&MainWindow,m:&crate::domain::MessageView)->Option<ModelRc<Image>>{
    if !m.regular_tgs {return None;}
    let key=Key {scope:Scope::current(ui),id:m.id,asset:m.asset.1,version:m.media_version};
    OWNER.with_borrow(|o| {
        o.active.as_ref().filter(|p|p.key==key).map(|p|p.model.clone())
            .or_else(||o.stills.iter().find(|s|s.key==key).map(|s|s.model.clone()))
            .or_else(||o.posters.iter().find(|(k,_)| key.asset>0 && k.asset==key.asset &&
                k.scope.epoch==key.scope.epoch && k.version==key.version)
                .map(|(_,image)|ModelRc::new(slint::VecModel::from(vec![image.clone()]))))
    })
}
pub(super) fn observe(ui:&MainWindow,view:&planner::Viewport,on:bool){
    let (active,pending)=OWNER.with_borrow_mut(|o|{
        o.view=Some((view.clone(),on));
        (o.active.is_some(),!o.pending.is_empty())
    });
    if active && OWNER.with_borrow(|o|o.active.as_ref().is_some_and(|p|!valid(o,ui,p.key))) {
        discard_active();
    }
    // A delivery can arrive while the emoji tray is closing. Keep that
    // short-lived intent until the visible chat is ready. Lifecycle pauses
    // and changing chat still clear it immediately.
    if pending {next(ui);}
}
fn sent(ui:&MainWindow,raw:SharedString,symbol:SharedString){
    let Ok(id)=raw.parse() else{return};
    if !ui.global::<crate::Preferences>().get_emoji_autoplay() || symbol.is_empty() || symbol.len()>96 {return;}
    let s=Scope::current(ui);
    let admitted=OWNER.with_borrow_mut(|o|{
        if id<=0 || !o.resumed || !o.surface || !o.has_focus
            || o.seen.contains(&(s,id)) {return false;}
        o.seen.push_back((s,id));
        if o.seen.len()>32 {o.seen.pop_front();}
        if o.pending.len()==PENDING {o.pending.pop_front();}
        o.pending.push_back(Request {scope:s,id,symbol,created:Instant::now()});
        true
    });
    if admitted { next(ui); }
}
// The delivery can arrive before projection, and a resolved TGS asset
// does not necessarily change the visible indices of the list.
pub(super) fn rows_updated(ui:&MainWindow) {
    if OWNER.with_borrow(|o| !o.pending.is_empty()) {next(ui);}
}
fn next(ui:&MainWindow){
    // Pull a typed, truly visible intent. Near/overscan/history cannot arm one.
    let item=OWNER.with_borrow_mut(|o|{
        if o.active.is_some() || !scope_allowed(o,ui) || !ui.global::<crate::Preferences>().get_emoji_autoplay() {return None;}
        let scope=Scope::current(ui);
        let g=ui.global::<Telegram>();
        let view=o.view.as_ref()?;
        if !view.1 || view.0.open!=scope.open || view.0.handle!=scope.chat {return None;}
        let items=&mut o.pending;
        items.retain(|p|p.scope==scope && p.created.elapsed()<RESOLVE_AGE);
        let mut chosen=None;
        items.retain(|p|{
            match indexed(&g,p.id) {
                Some((i,row)) if view.0.visible.contains(&i) => {
                    // The ID alone is not authority: edit/replacement can
                    // change the normalized single emoji before asset readiness.
                    if builtin_emoji::local_text(&row.text).as_deref()!=Some(p.symbol.as_str()){
                        return false;
                    }
                    if let Some(key)=typed(scope,p.id,&row) {
                        if chosen.is_none(){chosen=Some((key,row.frames));return false;}
                    }
                    true
                }
                _ => p.created.elapsed()<MOUNT_GRACE,
            }
        });
        chosen
    });
    if let Some((key,model))=item {let _=start(ui,key,model,None);}
}
fn replay(ui:&MainWindow,raw:SharedString)->bool{
    let Ok(id)=raw.parse() else{return false};
    let scope=Scope::current(ui);
    let Some((_,row))=indexed(&ui.global::<Telegram>(),id) else{return false};
    let Some(key)=typed(scope,id,&row) else{return false};
    if !OWNER.with_borrow(|o|valid(o,ui,key) && !o.rejected.contains(&key)) {return false;}
    let remembered=OWNER.with_borrow(|o|{
        let p=o.active.as_ref().filter(|p|p.key==key)?;
        if let Source::File(file)=&p.source { Some(file.clone()) } else {None}
    });
    // Promote an in-flight fetch for the same key without requesting it a
    // second time; zero has not been produced, so that request already replays.
    if OWNER.with_borrow(|o|o.active.as_ref().is_some_and(|p|p.key==key && matches!(&p.source,Source::Fetch(_)))) {
        return true;
    }
    discard_active();
    OWNER.with_borrow_mut(|o|o.pending.retain(|p|p.scope!=scope || p.id!=id));
    start(ui,key,row.frames,remembered)
}
fn start(ui:&MainWindow,key:Key,model:ModelRc<Image>,remembered:Option<playback::MediaFile>)->bool{
    if model.row_count()!=1 || !OWNER.with_borrow(|o|valid(o,ui,key) && !o.rejected.contains(&key)) {return false;}
    let from_cache=remembered.or_else(||OWNER.with_borrow(|o|o.stills.iter()
        .find(|s|s.key==key).and_then(|s|s.file.clone())));
    let source=if let Some(file)=from_cache {Source::File(file)}
        else {let Some(t)=fetch(ui,key,false) else {return false};Source::Fetch(t)};
    let nonce=OWNER.with_borrow_mut(|o|{
        o.next_nonce=o.next_nonce.wrapping_add(1).max(1);
        let nonce=o.next_nonce;
        o.active=Some(Playing {nonce,key,source,run:None,model,finished:false,drew:false,refresh_tried:false});
        nonce
    });
    launch(ui,nonce);
    true
}
fn launch(ui:&MainWindow,nonce:u64){
    let path=OWNER.with_borrow(|o|{
        let p=o.active.as_ref().filter(|p|p.nonce==nonce && p.run.is_none() && valid(o,ui,p.key))?;
        let Source::File(file)=&p.source else{return None};
        Some(file.path.clone())
    });
    let Some(path)=path else{return};
    let weak=ui.as_weak();
    // Cancel ordinary *TGS* decode only; keep GIF/voice/video previews and
    // their models. This lane cannot be held by the covered closed picker.
    AUTO.with_borrow_mut(|auto|{
        for clip in &mut auto.clips {
            if clip.file.as_ref().is_some_and(playback::MediaFile::is_tgs) {clip.stop();}
        }
    });
    let Some(permit)=Permit::prioritize(nonce,move||{
        let _=weak.upgrade_in_event_loop(move|ui|launch(&ui,nonce));
    }) else{return};
    let weak=ui.as_weak();
    let result=Run::spawn(permit,path,move|signal|
        weak.upgrade_in_event_loop(move|ui|match signal {
            Signal::Ready=>ready(&ui,nonce),
            Signal::End(result)=>ended(&ui,nonce,result),
        }).is_ok());
    if let Some(run)=result {
        OWNER.with_borrow_mut(|o|if let Some(p)=o.active.as_mut().filter(|p|p.nonce==nonce){p.run=Some(run);});
    } else {ended(ui,nonce,Outcome::Interrupted);}
}
pub(super) fn received(ui:&MainWindow,ticket:playback::Ticket,file:playback::MediaFile)->bool{
    let nonce=OWNER.with_borrow(|o|o.active.as_ref().and_then(|p|
        (matches!(&p.source,Source::Fetch(t) if *t==ticket)).then_some((p.nonce,p.key))));
    let Some((nonce,key))=nonce else {return false;};
    release_transfer(ticket,true);
    if !file.bounded_sticker || !file.is_tgs() || file.path.is_empty()
        || !OWNER.with_borrow(|o|valid(o,ui,key)) {
        // Empty/default is transport timeout or refusal, not rejected vector bytes.
        let outcome=if !file.path.is_empty() {Outcome::Unusable} else {Outcome::Interrupted};
        ended(ui,nonce,outcome);
    } else {
        OWNER.with_borrow_mut(|o|{
            if let Some(p)=o.active.as_mut().filter(|p|p.nonce==nonce){p.source=Source::File(file);}
        });
        launch(ui,nonce);
    }
    true
}
fn ready(ui:&MainWindow,nonce:u64){
    let owner=OWNER.with_borrow(|o|{
        let p=o.active.as_ref().filter(|p|p.nonce==nonce)?;
        if !valid(o,ui,p.key){return Some(None);}
        Some(p.run.as_ref().map(|r|(r.clone(),p.model.clone(),p.key)))
    });
    let (run,model,key)=match owner {
        Some(Some(pair))=>pair,
        Some(None)=>{discard_active();return;}
        None=>return,
    };
    let Some(frame)=run.take() else{return};
    OWNER.with_borrow_mut(|o|{
        if let Some(p)=o.active.as_mut().filter(|p|p.nonce==nonce){p.drew=true;}
    });
    let image=Image::from_rgba8_premultiplied(frame.pixels);
    set_frame(&model,image.clone());
    if frame.index==0 || frame.last {
        OWNER.with_borrow_mut(|o|{
            o.posters.retain(|(k,_)| k.scope.epoch==key.scope.epoch && k.asset!=key.asset);
            o.posters.push_front((key,image.clone()));
            o.posters.truncate(12);
        });
    }
    if frame.last {
        let replaced=OWNER.with_borrow_mut(|o|{
            let p=o.active.as_mut().filter(|p|p.nonce==nonce)?;
            let Source::File(file)=&p.source else{return None};
            p.finished=true;
            let key=p.key;
            let file=file.clone();
            o.stills.retain(|s|s.key!=key);
            o.stills.push_front(Still{key,frame:image,model,file:Some(file)});
            if o.stills.len()>STILLS {o.stills.pop_back()} else {None}
        });
        if let Some(evicted)=replaced {set_frame(&evicted.model,Image::default());}
    }
    if frame.index==0 || frame.last {run.acknowledge(frame.index,Instant::now());}
    ui.window().request_redraw();
}
fn ended(ui:&MainWindow,nonce:u64,outcome:Outcome){
    let state=OWNER.with_borrow(|o|o.active.as_ref().filter(|p|p.nonce==nonce).map(|p|
        (p.finished,p.key,p.refresh_tried,matches!(&p.source,Source::File(_)),valid(o,ui,p.key))));
    let Some((finished,key,refresh_tried,had_file,allowed))=state else {return;};
    if finished {
        OWNER.with_borrow_mut(|o|{o.active.take();});
    } else if outcome==Outcome::Unusable && allowed {
        // A missing/corrupt previous local copy must never swallow every tap.
        // Keep the accepted final pixels, but forget the reusable file path.
        OWNER.with_borrow_mut(|o|{
            for still in &mut o.stills {if still.key==key {still.file=None;}}
        });
        if had_file && !refresh_tried {
            // At most one typed retry. Even when TDLib returns the same
            // corrupt file, the next failure exits to the old menu route.
            if let Some(ticket)=fetch(ui,key,true){
                OWNER.with_borrow_mut(|o|{
                    if let Some(p)=o.active.as_mut().filter(|p|p.nonce==nonce){
                        if let Some(run)=p.run.take(){run.cancel();}
                        p.source=Source::Fetch(ticket);
                        p.refresh_tried=true;
                    }
                });
                return;
            }
        }
        OWNER.with_borrow_mut(|o|{
            if !o.rejected.contains(&key){
                if o.rejected.len()==32 {o.rejected.pop_front();}
                o.rejected.push_back(key);
            }
        });
        discard_active();
    } else {
        discard_active();
    }
    next(ui);
}
pub(super) fn bind(ui:&MainWindow){
    let t=ui.global::<crate::Timeline>();
    let weak=ui.as_weak();
    t.on_replay_standalone_emoji(move|raw|weak.upgrade().is_some_and(|ui|replay(&ui,raw)));
    let weak=ui.as_weak();
    t.on_standalone_emoji_sent(move|raw,symbol|if let Some(ui)=weak.upgrade(){sent(&ui,raw,symbol);});
}
