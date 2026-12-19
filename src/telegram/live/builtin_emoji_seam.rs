//! Android standalone built-in TGS send/replay seam. No worker, timer or decode.
use serde_json::Value;
use std::{collections::VecDeque,time::{Duration,Instant}};

const LIMIT: usize = 16;
const WAIT: Duration = Duration::from_secs(30);
const EARLY: Duration = Duration::from_secs(4);

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(super) struct Scope {pub account:i64,pub chat:i64,pub open:u64}

struct Submitted {sequence:u64,scope:Scope,symbol:String,at:Instant}
struct Temporary {id:i64,request:Submitted}
struct Early {old:i64,at:Instant,terminal:Option<(i64,String)>}

#[derive(Default)]
pub(super) struct Deliveries {
    scope: Option<Scope>,
    submitted: VecDeque<Submitted>,
    temporary: VecDeque<Temporary>,
    early: VecDeque<Early>,
    minted: VecDeque<i64>,
}
fn add<T>(v:&mut VecDeque<T>,x:T){if v.len()==LIMIT{v.pop_front();}v.push_back(x);}
fn terminal_symbol(
    m:&Value,scope:Scope,identify:impl FnOnce(&Value)->Option<String>,
)->Option<(i64,String)>{
    if m["chat_id"].as_i64()!=Some(scope.chat) || m["is_outgoing"]!=true
        || !m["sending_state"].is_null(){return None;}
    Some((m["id"].as_i64().filter(|&id|id>0)?,identify(m)?))
}

impl Deliveries {
    fn sync(&mut self,scope:Option<Scope>,now:Instant){
        if self.scope!=scope{
            self.scope=scope;self.submitted.clear();self.temporary.clear();
            self.early.clear();self.minted.clear();
        }
        self.submitted.retain(|p|now.saturating_duration_since(p.at)<WAIT);
        self.temporary.retain(|p|now.saturating_duration_since(p.request.at)<WAIT);
        self.early.retain(|p|now.saturating_duration_since(p.at)<EARLY);
    }

    pub fn submit(&mut self,scope:Scope,sequence:u64,symbol:String,now:Instant){
        self.sync(Some(scope),now);
        if sequence!=0 && !symbol.is_empty() && symbol.len()<=96{
            add(&mut self.submitted,Submitted{sequence,scope,symbol,at:now});
        }
    }

    pub fn forget(&mut self,sequence:u64){
        self.submitted.retain(|item|item.sequence!=sequence);
    }

    fn finish(&mut self,request:Submitted,delivered:Option<(i64,String)>)->Option<(i64,String)>{
        let (id,symbol)=delivered?;
        if symbol!=request.symbol || self.scope!=Some(request.scope) || self.minted.contains(&id){
            return None;
        }
        add(&mut self.minted,id);
        Some((id,symbol))
    }

    /// The caller uses the existing real Worker submission sequence and only
    /// feeds the trusted TDLib result stream. Generating history rows is not a send.
    pub fn observed(
        &mut self,scope:Option<Scope>,v:&Value,now:Instant,
        identify:impl Fn(&Value)->Option<String>,
    )->Option<(i64,String)>{
        self.sync(scope,now);
        let scope=scope?;
        match v["@type"].as_str()?{
            "message"=>{
                let seq=v["@extra"]["request"].as_u64()?;
                let i=self.submitted.iter().position(|p|p.sequence==seq)?;
                let request=self.submitted.remove(i)?;
                if v["chat_id"].as_i64()!=Some(scope.chat)||v["is_outgoing"]!=true{
                    return None;
                }
                if v["sending_state"].is_null(){
                    return self.finish(request,terminal_symbol(v,scope,&identify));
                }
                if v["sending_state"]["@type"]!="messageSendingStatePending"
                    || identify(v).as_deref()!=Some(request.symbol.as_str()){
                    return None;
                }
                let old=v["id"].as_i64().filter(|&id|id!=0)?;
                if let Some(i)=self.early.iter().position(|p|p.old==old){
                    let terminal=self.early.remove(i)?.terminal;
                    return self.finish(request,terminal);
                }
                self.temporary.retain(|p|p.id!=old);
                add(&mut self.temporary,Temporary{id:old,request});
                None
            }
            "updateMessageSendSucceeded"|"updateMessageSendFailed"=>{
                let m=&v["message"];
                if m["chat_id"].as_i64()!=Some(scope.chat)||m["is_outgoing"]!=true{return None;}
                let old=v["old_message_id"].as_i64().filter(|&id|id!=0)?;
                let terminal=if v["@type"]=="updateMessageSendSucceeded"{
                    terminal_symbol(m,scope,&identify)
                }else{None};
                if let Some(i)=self.temporary.iter().position(|p|p.id==old){
                    let request=self.temporary.remove(i)?.request;
                    return self.finish(request,terminal);
                }
                // A reversed terminal order alone is never authorization.
                // Keep only an early candidate while a real matching send is pending;
                // the later echoed temporary message still has to supply this ID.
                if let Some(symbol)=identify(m){
                    if self.submitted.iter().any(|p|p.symbol==symbol)
                        && !self.early.iter().any(|p|p.old==old){
                        add(&mut self.early,Early{old,at:now,terminal});
                    }
                }
                None
            }
            _=>None,
        }
    }
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(super) enum FrameBoundary {Zero,Middle,Final}
pub(super) struct Published<P>{pub boundary:FrameBoundary,pub value:P}
struct Stage<P>{closed:bool,posted:bool,item:Option<Published<P>>}

/// Per-run shared slot. Callers post to the UI only on Kick. The same lock
/// transfers payload and clears the kick flag so a new producer cannot be lost.
pub(super) struct Mailbox<P>(std::sync::Mutex<Stage<P>>);
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(super) enum Offer {Kick,Coalesced,Protected,Closed}
impl<P> Default for Mailbox<P>{
    fn default()->Self {Self(std::sync::Mutex::new(Stage{closed:false,posted:false,item:None}))}
}
impl<P> Mailbox<P>{
    pub fn offer(&self,value:Published<P>)->Offer{
        let mut s=self.0.lock().unwrap();
        if s.closed{return Offer::Closed;}
        if s.item.as_ref().is_some_and(|p|p.boundary!=FrameBoundary::Middle){
            return Offer::Protected;
        }
        s.item=Some(value);
        if std::mem::replace(&mut s.posted,true){Offer::Coalesced}else{Offer::Kick}
    }
    pub fn take(&self)->Option<Published<P>>{
        let mut s=self.0.lock().unwrap();s.posted=false;s.item.take()
    }
    pub fn cancel(&self){
        let mut s=self.0.lock().unwrap();s.item=None;s.posted=false;s.closed=true;
    }
}
