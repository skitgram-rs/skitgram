//! Application-facing backend boundary.
//!
//! The current implementation is local demo data. A real account backend should
//! be added behind this boundary (recommended direction: TDLib), so UI code does
//! not depend directly on Telegram's protocol types.

#[derive(Clone, Debug)]
pub struct Chat {
    pub id: i64,
    pub title: String,
    pub preview: String,
    pub unread: u32,
}

#[derive(Clone, Debug)]
pub struct Message {
    pub id: u64,
    pub chat_id: i64,
    pub author: String,
    pub text: String,
    pub outgoing: bool,
    pub time: String,
}

pub trait TelegramBackend {
    fn chats(&self) -> &[Chat];
    fn messages(&self, chat_id: i64) -> Vec<Message>;
    fn send_message(&mut self, chat_id: i64, text: String) -> Result<(), String>;
}

#[derive(Default)]
pub struct DemoBackend {
    chats: Vec<Chat>,
    messages: Vec<Message>,
    next_id: u64,
}

impl DemoBackend {
    pub fn new() -> Self {
        let chats = vec![
            Chat { id: 1, title: "Rustaceans 🦀".into(), preview: "Всем привет! Как идёт проект?".into(), unread: 2 },
            Chat { id: 2, title: "Алексей".into(), preview: "Посмотрел макет, выглядит отлично.".into(), unread: 0 },
            Chat { id: 3, title: "Идеи для клиента".into(), preview: "Поиск, темы, уведомления…".into(), unread: 0 },
        ];
        let messages = vec![
            Message { id: 1, chat_id: 1, author: "Мария".into(), text: "Привет! Кто-нибудь уже пробовал писать десктопные приложения на Rust?".into(), outgoing: false, time: "10:41".into() },
            Message { id: 2, chat_id: 1, author: "Вы".into(), text: "Начинаю с небольшого Telegram-клиента — сначала интерфейс и архитектура.".into(), outgoing: true, time: "10:43".into() },
            Message { id: 3, chat_id: 1, author: "Илья".into(), text: "Хороший план. Для настоящего аккаунта посмотри в сторону TDLib.".into(), outgoing: false, time: "10:45".into() },
            Message { id: 4, chat_id: 2, author: "Алексей".into(), text: "Посмотрел макет, выглядит отлично.".into(), outgoing: false, time: "09:18".into() },
            Message { id: 5, chat_id: 3, author: "Вы".into(), text: "Поиск, темы, уведомления — добавим постепенно.".into(), outgoing: true, time: "Вчера".into() },
        ];
        Self { chats, messages, next_id: 6 }
    }
}

impl TelegramBackend for DemoBackend {
    fn chats(&self) -> &[Chat] {
        &self.chats
    }

    fn messages(&self, chat_id: i64) -> Vec<Message> {
        self.messages.iter().filter(|message| message.chat_id == chat_id).cloned().collect()
    }

    fn send_message(&mut self, chat_id: i64, text: String) -> Result<(), String> {
        let chat = self.chats.iter_mut().find(|chat| chat.id == chat_id)
            .ok_or_else(|| "Чат не найден".to_string())?;
        chat.preview = text.clone();
        self.messages.push(Message {
            id: self.next_id,
            chat_id,
            author: "Вы".into(),
            text,
            outgoing: true,
            time: "сейчас".into(),
        });
        self.next_id += 1;
        Ok(())
    }
}
