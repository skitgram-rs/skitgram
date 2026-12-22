//! Account-local header data. Keep TDLib identifiers on the worker side.
use super::*;
#[derive(Default)]
pub(super) struct Pins {
    serial: u64,
    chat: i64,
    handle: i32,
    before: i64,
    query: String,
    busy: bool,
}
pub(super) struct Pin {
    pub id:i64, pub text:String, pub date:i64, pub outgoing:bool, pub author:String,
}
impl Pins {
    pub fn open(&mut self,c:&Client,chat:i64,h:i32,query:String) {
        self.serial=self.serial.wrapping_add(1);
        self.chat=chat;
        self.handle=h;
        self.before=0;
        self.query=query;
        self.busy=false;
        if chat!=0 {self.fetch(c);}
    }
    pub fn fetch(&mut self,c:&Client) {
        if self.busy || self.chat==0 {return;}
        self.busy=true;
        c.send(json!({"@type":"searchChatMessages","chat_id":self.chat,
            "query":self.query,"from_message_id":self.before,"offset":0,"limit":40,
            "filter":{"@type":"searchMessagesFilterPinned"},
            "@extra":{"pin_page":self.serial,"cursor":self.before}}));
    }
    pub fn command(&mut self,c:&Client,h:i32,action:&str,value:String){
        if h!=self.handle || h<=0 {return;}
        match action {
            "search"=>self.open(c,self.chat,h,value),
            "more" if self.before>0=>self.fetch(c),
            "clear"=>c.send(json!({"@type":"unpinAllChatMessages","chat_id":self.chat,
                "@extra":{"unpin_all":self.chat}})),
            _=>{}
        }
    }
    pub fn event(&mut self,c:&Client,v:&Value,inbox:&Inbox,emit:&impl Fn(Update)) -> bool {
        let extra=&v["@extra"];
        if let Some(serial)=extra["pin_page"].as_u64() {
            if serial!=self.serial || self.chat==0 || extra["cursor"]!=self.before {return true;}
            self.busy=false;
            if v["@type"]=="error" {
                emit(Update::PinFailure(self.handle));
                return true;
            }
            let append=self.before!=0;
            let next=v["next_from_message_id"].as_i64().unwrap_or_default();
            self.before=if next==self.before {0} else {next};
            let rows=v["messages"].as_array().into_iter().flatten().filter_map(|m|{
                let id=m["id"].as_i64()?;
                if id<=0 || m["chat_id"]!=self.chat {return None;}
                let sender=&m["sender_id"];
                let name=sender["user_id"].as_i64().and_then(|i|inbox.names.get(&i))
                    .or_else(||sender["chat_id"].as_i64().and_then(|i|inbox.chats.get(&i).map(|x|&x.title)));
                let text=preview_payload(&m["content"]).filter(|s|!s.is_empty()).map(str::to_owned).unwrap_or_else(||preview(m));
                Some(Pin{id,text,date:m["date"].as_i64().unwrap_or_default(),
                    outgoing:m["is_outgoing"]==true,author:name.cloned().unwrap_or_default()})
            }).collect::<Vec<_>>();
            let total=v["total_count"].as_i64().unwrap_or_default().max(0);
            emit(Update::Pinned(self.handle,self.query.clone(),append,total as i32,self.before>0,rows));
            return true;
        }
        let clear=extra["unpin_all"].as_i64();
        if self.chat!=0 && clear==Some(self.chat) {
            if v["@type"]=="error" {emit(Update::Notice("Не удалось открепить сообщения. Проверьте права в чате."));}
            else {self.open(c,self.chat,self.handle,String::new());}
            return true;
        }
        if self.chat!=0 && v["chat_id"]==self.chat && v["@type"]=="updateMessageIsPinned" {
            self.open(c,self.chat,self.handle,self.query.clone());
        }
        false
    }
}

pub(super) fn emoji_id(u:&Value)->i64 {
    let status=&u["emoji_status"];
    let until=status["expiration_date"].as_i64().unwrap_or_default();
    if until>0 && until<=chrono::Utc::now().timestamp(){return 0;}
    let t=&status["type"];
    let id=match t["@type"].as_str(){
        Some("emojiStatusTypeCustomEmoji")=>&t["custom_emoji_id"],
        Some("emojiStatusTypeUpgradedGift")=>&t["model_custom_emoji_id"],
        _=>&status["custom_emoji_id"],
    };
    id.as_i64().or_else(||id.as_str()?.parse().ok()).unwrap_or_default()
}

#[derive(Default)]
pub(super) struct Statuses {
    by_user:HashMap<i64,i64>,
    files:HashMap<i64,i64>,
    pending:std::collections::HashSet<i64>,
    visible:Vec<i64>,
    published:Vec<(i32,i64)>,
}
impl Statuses {
    fn publish(&mut self,mapped:Vec<(i32,i64)>,emit:&impl Fn(Update)) {
        if self.published!=mapped {
            self.published=mapped.clone();
            emit(Update::Statuses(mapped));
        }
    }
    pub fn band(&mut self,c:&Client,peers:Vec<i64>,inbox:&mut Inbox,emit:&impl Fn(Update)) {
        self.visible=peers;
        self.refresh(c,inbox,emit);
    }
    pub fn refresh(&mut self,c:&Client,inbox:&mut Inbox,emit:&impl Fn(Update)) {
        let mut ids=Vec::new();
        let mut mapped=Vec::new();
        for uid in self.visible.iter().copied().chain(inbox.selected) {
            let Some(&id)=self.by_user.get(&uid) else {continue};
            if let Some(&file)=self.files.get(&id){
                inbox.media.request(c,file);
                mapped.push((inbox.handles.insert(uid),file));
            } else if self.pending.insert(id) {ids.push(id);}
        }
        for part in ids.chunks(64) {
            c.send(json!({"@type":"getCustomEmojiStickers","custom_emoji_ids":part,"@extra":{"status_ids":part}}));
        }
        self.publish(mapped,emit);
    }
    pub fn event(&mut self,c:&Client,v:&Value,inbox:&mut Inbox,emit:&impl Fn(Update))->bool {
        if v["@type"]=="updateUser" {
            let u=&v["user"];
            if let Some(uid)=u["id"].as_i64() {
                let id=emoji_id(u);
                let old=if id==0 {self.by_user.remove(&uid)} else {self.by_user.insert(uid,id)};
                if old.unwrap_or_default()!=id && (self.visible.contains(&uid)||inbox.selected==Some(uid)) {
                    self.refresh(c,inbox,emit);
                }
            }
        }
        let Some(ids)=v["@extra"]["status_ids"].as_array() else {return false};
        for id in ids.iter().filter_map(Value::as_i64){self.pending.remove(&id);}
        for st in v["stickers"].as_array().into_iter().flatten(){
            let key=&st["full_type"]["custom_emoji_id"];
            if let Some(id)=key.as_i64().or_else(||key.as_str()?.parse().ok()){
                let file=inbox.media.status_file(&st["thumbnail"]["file"]);
                if file>0 {self.files.insert(id,file);}
            }
        }
        if v["@type"]!="error" {
            // Publish only resolved images, never retry a missing ID in a response loop.
            let mapped=self.visible.iter().copied().chain(inbox.selected).filter_map(|uid|{
                let &file=self.files.get(self.by_user.get(&uid)?)?;
                inbox.media.request(c,file);
                Some((inbox.handles.insert(uid),file))
            }).collect();
            self.publish(mapped,emit);
        }
        true
    }
}

#[test]
fn status_model_and_custom_ids_preserve_int64(){
    assert_eq!(emoji_id(&json!({"emoji_status":{"type":{"@type":"emojiStatusTypeCustomEmoji","custom_emoji_id":"6111222333444555666"}}})),6111222333444555666);
    assert_eq!(emoji_id(&json!({"emoji_status":{"type":{"@type":"emojiStatusTypeUpgradedGift","model_custom_emoji_id":"123"}}})),123);
    assert_eq!(emoji_id(&json!({"emoji_status":{"expiration_date":1,"type":{"@type":"emojiStatusTypeCustomEmoji","custom_emoji_id":"42"}}})),0);
}
