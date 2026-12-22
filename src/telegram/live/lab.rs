//! Synthetic bridge used only by the opt-in lab. Never opens a TDLib client.
use super::*;
use std::cell::Cell;

thread_local! { static PROJECTED:Cell<usize>=const{Cell::new(0)}; }
pub(super) fn projected() {
    PROJECTED.set(PROJECTED.get() + 1);
}
pub fn take_projected() -> usize {
    PROJECTED.replace(0)
}

pub struct Feed {
    inbox: Inbox,
    handle: i32,
}
impl Feed {
    pub fn new(count: usize, kind: &str) -> Self {
        let mut inbox = Inbox::default();
        let handle = inbox.handles.insert(1);
        inbox.select(Some(1));
        inbox.more = false;
        inbox.history.confirmed = true;
        for i in 1..=count {
            let text=match kind{
                "long"=>format!("Публикация {i}. {}", "Небольшой абзац с переносом на новую строку. Текст для измерения высоты и прокрутки. ".repeat(6+i%11)),
                "photo"=>String::new(),
                _=>format!("Сообщение {i} · тест"),
            };
            // Screenshots of exact user-reported text, e.g. rare symbols.
            let text=match std::env::var("LAB_TEXT") { Ok(t) if i==count && !t.is_empty() => t, _ => text };
            let mut item = message(
                &json!({"id":i,"chat_id":1,"sender_id":{"user_id":i%3+1},
              "is_outgoing":i%3==0,"date":1700000000+i,
              "content":{"@type":"messageText","text":{"text":text}}}),
                1,
                &inbox.names,
            )
            .unwrap();
            if kind == "photo" {
                item.media_ratio = [7000, 10000, 16000][i % 3];
                item.asset = (1, i as i64, 0);
                item.thumbnail = i as i64;
            }
            // LAB_ALBUM=1: the last three messages form a captioned photo album.
            if kind != "photo" && i + 2 >= count && std::env::var_os("LAB_ALBUM").is_some() {
                item.media_ratio = 10000;
                item.asset = (1, i as i64, 0);
                item.thumbnail = i as i64;
                item.media_album_id = 77;
                item.text = String::new();
                item.caption = if i + 2 == count { "Подпись к альбому".into() } else { String::new() };
            }
            inbox.messages.push(item);
        }
        // An album shares one sender; make the three album items the same author.
        if kind != "photo" && std::env::var_os("LAB_ALBUM").is_some() && count >= 3 {
            let n = inbox.messages.len();
            let (sender, outgoing) = (inbox.messages[n - 1].sender_id.clone(), inbox.messages[n - 1].outgoing);
            for m in &mut inbox.messages[n - 3..] { m.sender_id = sender.clone(); m.outgoing = outgoing; }
        }
        Self { inbox, handle }
    }
    pub fn open(&mut self, ui: &MainWindow, warm: bool) {
        let g = ui.global::<Telegram>();
        timeline::reset(ui);
        change_chat(&g, self.handle);
        self.inbox.generation = open_id();
        self.inbox.history.invalidate();
        g.set_title("Лаборатория".into());
        if warm {
            let recent = CACHE.with_borrow(|c| {
                c.recent
                    .iter()
                    .find(|row| row.0 == self.handle)
                    .unwrap()
                    .2
                    .clone()
            });
            assert_eq!(recent.len(), 12.min(self.inbox.messages.len()));
            g.set_messages(ModelRc::new(VecModel::from(recent)));
        }
    }
    /// An own text message lands at the end, as after Send.
    pub fn arrive(&mut self, ui: &MainWindow, text: &str) {
        let id = self.inbox.messages.len() as i64 + 1;
        let item = message(
            &json!({"id":id,"chat_id":1,"sender_id":{"user_id":1},
              "is_outgoing":true,"date":1700000000+id,
              "content":{"@type":"messageText","text":{"text":text}}}),
            1,
            &self.inbox.names,
        )
        .unwrap();
        self.inbox.messages.push(item);
        self.publish(ui);
    }
    pub fn publish(&mut self, ui: &MainWindow) {
        self.inbox.history_dirty = true;
        self.inbox.flush(&|update| display(ui, update));
    }
    pub fn edit(&mut self, ui: &MainWindow) {
        self.inbox.messages.last_mut().unwrap().text.push('!');
        self.publish(ui);
    }
    pub fn close(&mut self, ui: &MainWindow) {
        change_chat(&ui.global::<Telegram>(), 0);
    }
}

/// Track a real mounted bubble in screen coordinates across a history patch.
pub fn anchor_regression(ui: &MainWindow, mut frame: impl FnMut(f32)) {
    let mut feed = Feed::new(100, "short");
    let older = feed.inbox.messages.drain(..40).collect::<Vec<_>>();
    feed.open(ui, false);
    feed.publish(ui);
    for _ in 0..5 {
        frame(0.);
    }
    for _ in 0..18 {
        frame(33.);
    }
    for _ in 0..3 {
        frame(0.);
    }
    let id = timeline::lab_anchor();
    let mut expected = timeline::lab_y(id);
    let mut worst = 0_f32;
    for phase in 0..4 {
        match phase {
            0 => {
                feed.inbox.messages.splice(0..0, older.iter().cloned());
            }
            1 => {
                let row = feed
                    .inbox
                    .messages
                    .iter_mut()
                    .find(|m| m.id == id - 2)
                    .unwrap();
                row.text = "Строка текста с переносом. ".repeat(7);
            }
            2 => {
                feed.inbox.messages.drain(..23);
            }
            _ => {
                feed.inbox.messages.retain(|m| m.id != id - 2);
            }
        }
        feed.inbox.prepend = phase == 0;
        feed.publish(ui);
        for dy in [17., 13., 7., -11., -15., -11., 0., 0., 0.] {
            frame(dy);
            expected += dy;
            let y = timeline::lab_y(id);
            let drift = (y - expected).abs();
            if drift > 1. {
                println!("phase {phase}, dy {dy}, expected {expected}, got {y}");
            }
            worst = worst.max(drift);
        }
    }
    println!("anchor {id}, max drift {worst}px");
    assert!(worst <= 1.);
}

/// A deterministic delayed-file test through the same Slint callbacks as a real
/// media tap. No worker, network, player or external application is started.
pub fn viewer_regression(ui: &MainWindow, mut frame: impl FnMut(u64) -> u64) -> serde_json::Value {
    use crate::Recorder;
    let (tx, rx) = mpsc::channel();
    let channel = PIPE.with_borrow(|p| p.as_ref().unwrap().upgrade().unwrap());
    channel.borrow_mut().sender = Some(tx);
    let mut feed = Feed::new(8, "photo");
    feed.open(ui, false);
    feed.publish(ui);
    let g = ui.global::<Telegram>();
    let r = ui.global::<Recorder>();
    for i in 0..8 {
        let model = g.get_messages();
        let mut row = model.row_data(i).unwrap();
        row.thumb = to_image(&image::RgbaImage::from_pixel(
            100 + i as u32,
            70,
            image::Rgba([36, 96, 165, 255]),
        ));
        row.caption = format!("Фотография {}", i + 1).into();
        row.exportable = true;
        model.set_row_data(i, row);
    }
    for _ in 0..4 {
        frame(16);
    }
    let next = || match rx.try_recv().unwrap() {
        Command::Fetch(ticket) => ticket,
        _ => panic!("expected file request"),
    };
    let success = |ticket: playback::Ticket, size: u32| {
        let pixels = image::RgbaImage::from_pixel(size, 300, image::Rgba([50, 181, 137, 255]));
        display(
            ui,
            Update::Player(
                ticket,
                playback::MediaFile::local(1, "original.jpg".into()),
                Some((pixels, decoders::Permit::lab())),
            ),
        );
    };
    let mut timings = vec![];
    for _ in 0..10 {
        let start = std::time::Instant::now();
        r.invoke_open("3".into());
        let a = next();
        assert!(r.get_showing() && !r.get_original_ready() && r.get_full().size().width == 102);
        assert!(r.get_credit().contains("Вы"));
        frame(16);
        timings.push(start.elapsed().as_micros() as u64);
        frame(3000);
        assert!(r.get_showing() && r.get_position() == 2 && r.get_choices().row_count() == 8);
        r.invoke_viewer(103);
        let b = next();
        frame(16);
        assert_eq!(r.get_full().size().width, 103);
        r.set_menu(true);
        success(b, 644);
        success(a, 888);
        frame(16);
        assert!(r.get_menu() && r.get_original_ready() && r.get_full().size().width == 644);
        assert_eq!(r.get_current().key, "4");
        r.invoke_viewer(0);
        assert!(!r.get_showing() && r.get_full().size().width == 0);
        r.invoke_open("6".into());
        let c = next();
        r.invoke_viewer(0);
        success(c, 999);
        frame(16);
        assert!(!r.get_showing());
    }
    r.invoke_open("5".into());
    let d = next();
    display(ui, Update::Player(d, Default::default(), None));
    assert!(r.get_load_failed() && r.get_full().size().width == 104 && !r.get_original_ready());
    r.invoke_viewer(8);
    let retry = next();
    feed.inbox.messages.retain(|m| m.id != 5);
    feed.publish(ui);
    success(retry, 311);
    assert!(!r.get_showing());
    feed.close(ui);
    channel.borrow_mut().sender = None;
    serde_json::json!({"preview_frame_us":timings,"delay_ms":3000,"switch":true,"close":true,"offline":true,"retry_delete":true})
}

pub fn lists_regression(ui: &MainWindow, mut frame: impl FnMut()) {
    use slint::platform::WindowEvent;
    let (tx, _rx) = mpsc::channel();
    let channel = PIPE.with_borrow(|p| p.as_ref().unwrap().upgrade().unwrap());
    channel.borrow_mut().sender = Some(tx);
    let g = ui.global::<Telegram>();
    let rows = |start: i32, n: i32| {
        (start..start + n)
            .map(|id| {
                let c = ChatSummary {
                    id: i64::from(id),
                    title: format!("Чат №{id}"),
                    last_message: None,
                    unread_count: 0,
                    is_muted: false,
                };
                (
                    id,
                    c,
                    Meta {
                        photo: i64::from(id),
                        ..Default::default()
                    },
                )
            })
            .collect::<Vec<_>>()
            .into()
    };
    display(ui, Update::Rows(0, 0, rows(1, 500)));
    for _ in 0..4 {
        frame()
    }
    assert_eq!(g.get_rows().row_count(), 500);
    let band = || CACHE.with_borrow(|c| c.band);
    assert!(band().2 > 0 && band().1 < 30);
    let scroll = |delta_y| {
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position: slint::LogicalPosition::new(
                if g.get_tab() == 0 {
                    145.
                } else {
                    ui.window()
                        .size()
                        .to_logical(ui.window().scale_factor())
                        .width
                        / 2.
                },
                290.,
            ),
            delta_x: 0.,
            delta_y,
        })
    };
    scroll(-41000.);
    for _ in 0..14 {
        frame()
    }
    assert!(band().0 > 300, "no scroll {:?}", band());
    scroll(-500.);
    frame();
    g.invoke_change_list(-1);
    display(ui, Update::Rows(-1, 1, rows(601, 8)));
    for _ in 0..14 {
        frame()
    }
    assert_eq!(band().0, 0);
    assert_eq!(g.get_rows().row_count(), 8);
    g.invoke_change_list(0);
    display(ui, Update::Rows(0, 0, rows(900, 2)));
    display(ui, Update::Rows(-1, 1, rows(606, 3)));
    for _ in 0..4 {
        frame()
    }
    assert_eq!(g.get_rows().row_count(), 500);
    assert_eq!(band().0, 0);
    let image = to_image(&image::RgbaImage::new(8, 8));
    pictures::publish(ui, 1, Some(image));
    assert_eq!(g.get_rows().row_data(0).unwrap().photo.size().width, 8);
    pictures::publish(ui, 1, None);
    assert_eq!(g.get_rows().row_data(0).unwrap().photo.size().width, 0);
    scroll(-31000.);
    for _ in 0..12 {
        frame()
    }
    g.set_query("№123".into());
    g.invoke_filter();
    for _ in 0..4 {
        frame()
    }
    assert_eq!(g.get_rows().row_count(), 1);
    assert_eq!(g.get_rows().row_data(0).unwrap().id, 123);
    assert_eq!(band().0, 0);
    let report = channel
        .borrow()
        .reports
        .lock()
        .unwrap()
        .chats
        .take()
        .unwrap();
    assert_eq!(report.target, 0);
    assert_eq!(report.peers, vec![123]);
    g.invoke_batch(crate::ChatAction::Toggle, 123, 0);
    assert_eq!(g.get_marked(), 1);
    assert!(g.get_rows().row_data(0).unwrap().marked);
    g.set_query("".into());
    g.invoke_filter();
    assert!(g.get_rows().row_data(122).unwrap().marked);
    assert!(!g.get_rows().row_data(0).unwrap().marked);
    g.invoke_batch(crate::ChatAction::Clear, 0, 0);
    assert!(!g.get_rows().row_data(122).unwrap().marked);
    // Replacing a TDLib session also replaces the report mailbox.
    channel.borrow_mut().reports = Default::default();
    let reports = channel.borrow().reports.clone();
    display(
        ui,
        Update::Contacts(
            (1..=300)
                .map(|id| (id, format!("Контакт {id}"), None, id as i64))
                .collect(),
        ),
    );
    g.set_tab(4);
    for _ in 0..15 {
        frame()
    }
    let initial = std::mem::take(&mut reports.lock().unwrap().portraits);
    assert!(
        initial.contains(&1) && initial.len() < 30,
        "initial contacts {}",
        initial.len()
    );
    scroll(-3200.);
    for _ in 0..14 {
        frame()
    }
    let later = std::mem::take(&mut reports.lock().unwrap().portraits);
    assert!(later.iter().any(|id| *id > 35) && !later.contains(&1));
    channel.borrow_mut().sender = None;
}

// Identical synthetic worker -> Slint update on both releases. Excludes GPU,
// network and frames. No account data, no desktop clipboard and no TDLib.
pub fn dialog_updates(ui: &MainWindow, n: usize, steps: usize) -> Value {
    let mut i = Inbox::default();
    let g = ui.global::<Telegram>();
    for id in 1..=n as i64 {
        i.order.push(id);
        i.chats.insert(
            id,
            ChatSummary {
                id,
                title: format!("Тест №{id}"),
                last_message: Some("Тестовая строка из списка диалогов".into()),
                unread_count: 0,
                is_muted: false,
            },
        );
        i.meta.insert(
            id,
            Meta {
                peer: id,
                photo: id,
                latest: "Несколько слов и эмодзи ✨".into(),
                date: 1700000000,
                ..Default::default()
            },
        );
    }
    let push = |v| display(ui, v);
    i.dirty = true;
    i.flush(&push);
    assert_eq!(g.get_rows().row_count(), n);
    let initial = g.get_rows();
    let mut updates = vec![];
    for step in 0..steps {
        let at = (step * 31) % n;
        let id = (at + 1) as i64;
        let count = (step + 1) as u32;
        i.chats.get_mut(&id).unwrap().unread_count = count;
        i.dirty = true;
        let start = Instant::now();
        i.flush(&push);
        updates.push(start.elapsed().as_nanos() as u64);
        assert_eq!(
            initial.row_data(at).unwrap().unread_count,
            count.to_string().as_str()
        );
    }
    // Search membership, order-only updates, late avatars, mark and archive
    // transitions exercise the same projection as the visible list.
    g.set_query("Тест №1".into());
    filter(&g);
    let filtered = g.get_rows().row_count();
    i.chats.get_mut(&1).unwrap().title = "Переименован".into();
    i.dirty = true;
    i.flush(&push);
    assert_eq!(g.get_rows().row_count() + 1, filtered);
    g.set_query("".into());
    filter(&g);
    i.order.reverse();
    i.dirty = true;
    i.flush(&push);
    assert_eq!(g.get_rows().row_data(n - 1).unwrap().title, "Переименован");
    i.meta.get_mut(&1).unwrap().photo = 99999;
    i.dirty = true;
    i.flush(&push);
    let image = to_image(&image::RgbaImage::new(8, 8));
    pictures::publish(ui, 1, Some(image.clone()));
    assert_eq!(g.get_rows().row_data(n - 1).unwrap().photo.size().width, 0);
    pictures::publish(ui, 99999, Some(image));
    assert_eq!(g.get_rows().row_data(n - 1).unwrap().photo.size().width, 8);
    json!({"rows":n,"single_update_ns":updates})
}

// Use the real Flickable pointer capture. Moving the viewport directly would
// miss the old press origin being reapplied to the next drag sample.
pub fn continuous_drag(ui: &MainWindow, mut frame: impl FnMut(f32), screen: impl Fn() -> f32) {
    use slint::platform::{PointerEventButton, WindowEvent};
    let mut feed = Feed::new(100, "short");
    let older = feed.inbox.messages.drain(..40).collect::<Vec<_>>();
    feed.open(ui, false);
    feed.publish(ui);
    for _ in 0..6 {
        frame(0.)
    }
    for _ in 0..15 {
        frame(38.)
    }
    for _ in 0..3 {
        frame(0.)
    }
    let metrics = ui.global::<crate::Metrics>();
    assert!(metrics.get_mobile(), "set SKITGRAM_COMPACT=1");
    let pos = |y| slint::LogicalPosition::new(135., y);
    metrics.set_touching(true);
    metrics.set_gesture(metrics.get_gesture() + 1);
    let mut y = 230.;
    metrics.set_touch_y(y);
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position: pos(y),
        button: PointerEventButton::Left,
    });
    frame(0.);
    let drag = |y: f32| {
        metrics.set_touch_y(y);
        ui.window()
            .dispatch_event(WindowEvent::PointerMoved { position: pos(y) });
    };
    let id = timeline::lab_anchor();
    let mut expected = timeline::lab_y(id);
    for _ in 0..4 {
        y += 14.;
        drag(y);
        frame(0.);
    }
    // Slint may consume the first movement for its capture threshold.
    for _ in 0..2 {
        frame(0.)
    }
    let captured = timeline::lab_y(id);
    assert!(
        (28.0..=57.0).contains(&(captured - expected)),
        "drag not captured"
    );
    // Mark one unmodified bubble after pointer capture. Measure the actual
    // selected background in the rendered buffer, not the last UI report.
    let id = timeline::lab_anchor();
    let model = ui.global::<Telegram>().get_messages();
    let pos_i = CACHE.with_borrow(|c| c.message_rows[&id]);
    let mut row = model.row_data(pos_i).unwrap();
    row.picked = true;
    model.set_row_data(pos_i, row);
    for _ in 0..3 {
        frame(0.)
    }
    expected = screen();
    assert!(expected > 48.0, "no marked row");
    let mut worst = 0_f32;
    for phase in 0..4 {
        match phase {
            0 => {
                feed.inbox.messages.splice(0..0, older.iter().cloned());
            }
            1 => {
                feed.inbox
                    .messages
                    .iter_mut()
                    .find(|m| m.id == id - 2)
                    .unwrap()
                    .text = "Текст с переносами. ".repeat(9);
            }
            2 => {
                feed.inbox.messages.drain(..19);
            }
            _ => {
                feed.inbox.messages.retain(|m| m.id != id - 2);
            }
        }
        feed.inbox.prepend = phase == 0;
        feed.publish(ui);
        for dy in [0., 11., 14., 8., -6., -12., -15., 0.] {
            if dy != 0. {
                y += dy;
                drag(y);
                expected += dy;
            }
            frame(0.);
            let actual = screen();
            let error = (actual - expected).abs();
            if error > 1. {
                println!("drag phase {phase}, dy {dy}, expected {expected}, actual {actual}");
            }
            worst = worst.max(error);
        }
    }
    metrics.set_release_speed(0.);
    metrics.set_touching(false);
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: pos(y),
        button: PointerEventButton::Left,
    });
    for _ in 0..3 {
        frame(0.);
    }
    worst = worst.max((screen() - expected).abs());
    println!("continuous drag max drift {worst}px");
    assert!(worst <= 1.);
}

/// A fixed synthetic scene for screenshots: a dialog list and one open chat.
/// No account, network or real conversation is involved.
pub fn showcase(ui: &MainWindow) -> Feed {
    let mut i = Inbox::default();
    let names = [
        "Команда дизайна", "Тестовый чат", "Заметки", "Проект", "Друзья",
        "Новости", "Спорт", "Музыка", "Учёба", "Работа", "Семья", "Канал",
    ];
    for (n, title) in names.iter().enumerate() {
        let id = n as i64 + 1;
        i.order.push(id);
        i.chats.insert(
            id,
            ChatSummary {
                id,
                title: (*title).into(),
                last_message: Some("Тестовая строка из списка диалогов".into()),
                unread_count: [3, 0, 0, 12, 0, 1, 0, 0, 0, 0, 0, 0][n],
                is_muted: n == 5,
            },
        );
        i.meta.insert(
            id,
            Meta {
                peer: id,
                photo: id,
                latest: "Несколько слов для превью ✨".into(),
                date: 1700000000 - n as i64 * 3600,
                ..Default::default()
            },
        );
    }
    i.dirty = true;
    i.flush(&|v| display(ui, v));
    let mut feed = Feed::new(24, "short");
    feed.open(ui, false);
    feed.publish(ui);
    feed
}

pub fn set_graphics(ui: &MainWindow, level: i32) {
    ui.global::<crate::Graphics>().set_level(level);
}
