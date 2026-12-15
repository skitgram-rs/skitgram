//! Seed data for the disconnected prototype. This module is independent of Slint;
//! a future repository can replace these functions without moving layout code.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DemoListItem {
    pub id: i32,
    pub initials: String,
    pub title: String,
    pub preview: String,
    pub time: String,
    pub unread_count: String,
    pub read_status: String,
    /// Reserved for Premium, gifts, or other verified account badges; blank in demo data.
    pub peer_badge: String,
    pub archived: bool,
    /// 0 = unfiltered / not applicable, 1 = personal, 2 = group.
    pub category: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DemoMessage {
    pub clip: i32,
    pub sender: String,
    pub text: String,
    pub time: String,
    pub outgoing: bool,
    pub show_sender: bool,
    pub read_status: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DemoLists {
    pub chats: Vec<DemoListItem>,
    pub contacts: Vec<DemoListItem>,
    pub calls: Vec<DemoListItem>,
    pub settings: Vec<DemoListItem>,
}

pub fn lists() -> DemoLists {
    DemoLists {
        chats: chats(),
        contacts: contacts(),
        calls: calls(),
        settings: settings(),
    }
}

pub fn filter_items(
    items: &[DemoListItem],
    query: &str,
    category: Option<i32>,
    archived: Option<bool>,
) -> Vec<DemoListItem> {
    let query = query.trim().to_lowercase();
    items
        .iter()
        .filter(|item| category.map_or(true, |category| item.category == category))
        .filter(|item| archived.map_or(true, |archived| item.archived == archived))
        .filter(|item| {
            query.is_empty()
                || item.title.to_lowercase().contains(&query)
                || item.preview.to_lowercase().contains(&query)
                || item.initials.to_lowercase().contains(&query)
        })
        .cloned()
        .collect()
}

fn item(
    id: i32,
    initials: &str,
    title: &str,
    preview: &str,
    time: &str,
    unread_count: &str,
    category: i32,
) -> DemoListItem {
    DemoListItem {
        id,
        initials: initials.into(),
        title: title.into(),
        preview: preview.into(),
        time: time.into(),
        unread_count: unread_count.into(),
        read_status: if category != 0 && unread_count.is_empty() {
            "✓✓".into()
        } else {
            String::new()
        },
        peer_badge: String::new(),
        archived: false,
        category,
    }
}

pub fn chats() -> Vec<DemoListItem> {
    let mut archived = item(
        5,
        "M",
        "Старые заметки",
        "Архивная переписка",
        "12/01",
        "",
        2,
    );
    archived.archived = true;
    let mut rows = vec![
        item(
            1,
            "R",
            "Rustaceans",
            "Как идёт наш клиент?",
            "10:42",
            "3",
            2,
        ),
        item(2, "A", "Алексей", "Макет выглядит отлично", "09:15", "", 1),
        item(
            3,
            "S",
            "SkitGram — идеи",
            "Темы, реакции, папки…",
            "Вчера",
            "1",
            2,
        ),
        item(4, "M", "Мария", "Отправила заметки по профилю", "Вт", "", 1),
        item(-1, "И", "Избранное", "Личные заметки", "", "", 1),
        item(
            103,
            "И",
            "Илья",
            "Отправлю ссылку на встречу после обеда",
            "Вт",
            "2",
            1,
        ),
        item(104, "Е", "Елена", "Спасибо за фотографии!", "Пн", "", 1),
        item(
            6,
            "Д",
            "Дизайн интерфейсов",
            "Какие варианты навигации проверим на этой неделе?",
            "Пн",
            "12",
            2,
        ),
        item(
            7,
            "К",
            "Книжный клуб",
            "Выбираем книгу для следующего обсуждения",
            "Вс",
            "",
            2,
        ),
        item(
            8,
            "П",
            "Прогулки у моря",
            "Завтра встречаемся на набережной",
            "Сб",
            "5",
            2,
        ),
        item(9, "М", "Музыка", "Собрал плейлист на выходные", "Пт", "", 2),
        item(10, "Ф", "Фотография", "Вечерний свет в городе", "Чт", "", 2),
        archived,
    ];
    for row in &mut rows {
        if row.id == -1 || row.id == 4 {
            row.read_status.clear();
        }
    }
    rows
}

pub fn contacts() -> Vec<DemoListItem> {
    vec![
        item(4, "М", "Мария", "В сети", "", "", 0),
        item(2, "А", "Алексей", "Был недавно", "", "", 0),
        item(103, "И", "Илья", "В сети", "", "", 0),
        item(104, "Е", "Елена", "Была сегодня", "", "", 0),
    ]
}

pub fn calls() -> Vec<DemoListItem> {
    vec![
        item(
            2,
            "А",
            "Алексей",
            "Исходящий · сегодня, 10:18",
            "10:18",
            "",
            0,
        ),
        item(4, "М", "Мария", "Входящий · вчера, 18:42", "Вчера", "", 0),
        item(
            103,
            "И",
            "Илья",
            "Пропущенный · вчера, 16:07",
            "Вчера",
            "",
            0,
        ),
        item(104, "Е", "Елена", "Исходящий · понедельник", "Пн", "", 0),
    ]
}

pub fn settings() -> Vec<DemoListItem> {
    vec![
        item(0, "A", "Оформление", "Темы, размеры, анимации", "", "", 0),
        item(1, "F", "Папки чатов", "Списки и фильтры", "", "", 0),
        item(2, "N", "Уведомления", "Звуки и счётчики", "", "", 0),
        item(
            3,
            "P",
            "Конфиденциальность",
            "Контакты и безопасность",
            "",
            "",
            0,
        ),
        item(4, "D", "Данные и память", "Медиа и хранилище", "", "", 0),
        item(5, "V", "Устройства", "Активные сеансы", "", "", 0),
        item(6, "L", "Язык", "Язык интерфейса", "", "", 0),
        item(7, "P", "Premium и подарки", "Особые возможности", "", "", 0),
    ]
}

fn message(sender: &str, text: &str, time: &str, outgoing: bool, show_sender: bool) -> DemoMessage {
    DemoMessage {
        clip: 0,
        sender: sender.into(),
        text: text.into(),
        time: time.into(),
        outgoing,
        show_sender,
        read_status: if outgoing {
            "✓✓".into()
        } else {
            String::new()
        },
    }
}

pub fn messages(chat_id: i32) -> Vec<DemoMessage> {
    let group_chat = chat_id == 1 || chat_id == 3;
    match chat_id {
        -1 => Vec::new(), // Saved Messages is local to this session.
        5..=10 | 103 | 104 => {
            let row = chats().into_iter().find(|r| r.id == chat_id).unwrap();
            let outgoing = !row.read_status.is_empty();
            vec![message(
                if outgoing { "Вы" } else { &row.title },
                &row.preview,
                &row.time,
                outgoing,
                false,
            )]
        }
        2 => vec![
            message(
                "Алексей",
                "Макет выглядит отлично — особенно широкий вариант.",
                "09:12",
                false,
                false,
            ),
            message(
                "Вы",
                "Спасибо! Сейчас перевожу список и настройки на модели.",
                "09:14",
                true,
                false,
            ),
            message(
                "Алексей",
                "Хороший следующий шаг. Главное — сохранить удобство на телефоне.",
                "09:15",
                false,
                false,
            ),
        ],
        3 => vec![
            message(
                "Мария",
                "Собрала идеи для следующей версии.",
                "Вчера",
                false,
                true,
            ),
            message(
                "Вы",
                "Добавлю фильтры, профили и нормальный список настроек.",
                "Вчера",
                true,
                false,
            ),
            message(
                "Илья",
                "Не забудьте оставить демо-режим до подключения TDLib.",
                "Вчера",
                false,
                true,
            ),
        ],
        4 => vec![
            message(
                "Мария",
                "Отправила заметки по экрану профиля.",
                "Вт",
                false,
                false,
            ),
            message(
                "Вы",
                "Отлично, спасибо — посмотрю при проработке профилей.",
                "Вт",
                true,
                false,
            ),
        ],
        _ => vec![
            message(
                "Мария",
                "Кто-нибудь уже пробовал писать клиент на Rust?",
                "10:34",
                false,
                group_chat,
            ),
            message(
                "Вы",
                "Начинаю с небольшого клиента — сначала интерфейс и архитектура.",
                "10:36",
                true,
                false,
            ),
            message(
                "Илья",
                "Отличная идея. Давайте проверим адаптивный макет на телефоне.",
                "10:39",
                false,
                group_chat,
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn demo_chat_rows_have_unique_ids_and_valid_filter_categories() {
        let chats = chats();
        let ids: HashSet<_> = chats.iter().map(|chat| chat.id).collect();
        assert_eq!(ids.len(), chats.len());
        assert!(chats.iter().all(|chat| matches!(chat.category, 1 | 2)));
        assert!(chats.iter().all(|chat| !chat.title.is_empty()));
    }

    #[test]
    fn settings_rows_match_the_navigation_section_indices() {
        let rows = settings();
        assert_eq!(rows.len(), 8);
        for (index, row) in rows.iter().enumerate() {
            assert_eq!(row.id, index as i32);
        }
    }

    #[test]
    fn each_seeded_chat_has_its_own_message_history() {
        for chat in chats() {
            let history = messages(chat.id);
            if chat.id == -1 {
                assert!(history.is_empty());
                continue;
            }
            assert!(!history.is_empty());
            assert!(history.iter().all(|message| !message.text.is_empty()));
        }
    }

    #[test]
    fn list_search_is_case_insensitive_and_searches_preview_text() {
        let rows = chats();
        assert_eq!(filter_items(&rows, "АЛЕКСЕЙ", None, Some(false)).len(), 1);
        assert_eq!(
            filter_items(&rows, "наш клиент", None, Some(false))[0].id,
            1
        );
        assert!(filter_items(&rows, "nothing matches", None, Some(false)).is_empty());
    }

    #[test]
    fn chat_category_filter_composes_with_text_search() {
        let rows = chats();
        assert!(filter_items(&rows, "", Some(1), Some(false))
            .iter()
            .all(|row| row.category == 1));
        let personal = filter_items(&rows, "Макет", Some(1), Some(false));
        assert_eq!(personal.len(), 1);
        assert_eq!(personal[0].id, 2);
        assert!(filter_items(&rows, "Макет", Some(2), Some(false)).is_empty());
    }

    #[test]
    fn archived_chats_are_separate_from_the_regular_list() {
        let rows = chats();
        let active = filter_items(&rows, "", None, Some(false));
        let archived = filter_items(&rows, "", None, Some(true));
        assert!(active.iter().all(|row| !row.archived));
        assert_eq!(archived.len(), 1);
        assert!(archived[0].archived);
    }
}
