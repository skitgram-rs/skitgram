use super::*;
use crate::{Pick, Recorder};
#[path = "inline.rs"]
mod inline;
#[path = "viewer.rs"]
mod viewer;
#[cfg(windows)]
#[path = "capture_win.rs"]
mod win;

pub(super) fn shutdown() {
    WAITING.set(None);
    WAVES.with_borrow_mut(|waves| waves.clear());
    viewer::shutdown();
    inline::shutdown();
}
thread_local! {static WAITING:RefCell<Option<playback::Ticket>>=const{RefCell::new(None)};}
fn cancel_waiting() {
    if let Some(t) = WAITING.take() {
        PIPE.with_borrow(|p| {
            if let Some(ch) = p.as_ref().and_then(std::rc::Weak::upgrade) {
                ch.borrow().reports.post(|mail| mail.cancel = Some(t));
            }
        });
    }
}
pub(super) fn reset(ui: &MainWindow) {
    WAVES.with_borrow_mut(|waves| waves.clear());
    viewer::close(&ui.global::<Recorder>());
}
fn indexed(g: &Telegram, id: i64) -> Option<(usize, MessageItem)> {
    let i = CACHE.with_borrow(|c| c.message_rows.get(&id).copied())?;
    let item = g.get_messages().row_data(i)?;
    (item.key.parse() == Ok(id)).then_some((i, item))
}
fn valid(ui: &MainWindow, t: playback::Ticket) -> Option<MessageItem> {
    let g = ui.global::<Telegram>();
    let r = ui.global::<Recorder>();
    if g.get_selected() != t.chat
        || open_id() != t.generation
        || r.get_serial() != t.seq
        || g.get_tab() != 0
    {
        return None;
    }
    let (_, m) = indexed(&g, t.message)?;
    (m.media_version == t.version && m.kind == t.kind).then_some(m)
}
pub(super) fn reconcile(ui: &MainWindow) {
    let r = ui.global::<Recorder>();
    if WAITING.with_borrow(|w| w.is_some_and(|t| valid(ui, t).is_none())) {
        cancel_waiting();
        r.set_loading(Default::default());
    }
    inline::reconcile(ui);
    viewer::reconcile(ui);
}
pub(super) fn upgrade(ui: &MainWindow, row: &MessageItem) {
    viewer::upgrade(ui, row)
}
pub(super) fn open(
    ui: &MainWindow,
    t: playback::Ticket,
    file: playback::MediaFile,
    image: Option<(image::RgbaImage, decoders::Permit)>,
) {
    let g = ui.global::<Telegram>();
    let r = ui.global::<Recorder>();
    if valid(ui, t).is_none() || r.get_loading() != t.message.to_string() || r.get_busy() {
        return;
    }
    WAITING.set(None);
    let kind = t.kind;
    if matches!(kind, 1 | 2 | 4) {
        viewer::ready(ui, t, file, image);
        return;
    }
    if matches!(kind, 3 | 5 | 6) && !file.path.is_empty() {
        inline::play(&r, t, file);
        inline::start_clock(ui);
        return;
    }
    r.set_loading(Default::default());
    let path = file.path;
    if path.is_empty() || kind != 7 {
        g.set_notice("Не удалось загрузить файл".into());
        return;
    }
    #[cfg(target_os = "android")]
    if android(kind, &path) < 0 {
        g.set_notice("Не удалось открыть медиа".into());
    }
    #[cfg(windows)]
    if win::save(&path).is_err() {
        g.set_notice("Не удалось открыть медиа".into());
    }
}
#[cfg(target_os = "android")]
fn android(code: i32, path: &str) -> i32 {
    fn call(code: i32, path: &str) -> jni::errors::Result<i32> {
        let ctx = ndk_context::android_context();
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast())? };
        let mut env = vm.attach_current_thread()?;
        let activity = unsafe { jni::objects::JObject::from_raw(crate::ACTIVITY.get().cast()) };
        let text = env.auto_local(env.new_string(path)?);
        let result = env.call_method(
            &activity,
            "media",
            "(ILjava/lang/String;)I",
            &[
                jni::objects::JValue::Int(code),
                jni::objects::JValue::Object(&text),
            ],
        );
        if result.is_err() {
            let _ = env.exception_clear();
        }
        result?.i()
    }
    call(code, path).unwrap_or(-1)
}

struct Session {
    h: i32,
    video: bool,
    path: PathBuf,
    reply: Option<i64>,
    once: bool,
    cancelled: bool,
    #[cfg(windows)]
    frames: Receiver<Vec<u8>>,
    #[cfg(windows)]
    tx: mpsc::Sender<i32>,
    #[cfg(windows)]
    rx: Receiver<i32>,
}
impl Session {
    fn signal(&self, code: i32) {
        #[cfg(windows)]
        {
            let _ = self.tx.send(code);
        }
        #[cfg(target_os = "android")]
        android(code, "");
    }
    fn poll(&self) -> i32 {
        #[cfg(windows)]
        {
            let mut last = 0;
            loop {
                match self.rx.try_recv() {
                    Ok(v) => {
                        last = v;
                        if v < 0 {
                            return v;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => return last,
                    Err(_) => return -1,
                }
            }
        }
        #[cfg(target_os = "android")]
        {
            return android(20, "");
        }
        #[allow(unreachable_code)]
        -1
    }
}
fn share(photo: Image) -> Option<()> {
    use image::ImageEncoder;
    let pixels = photo.to_rgba8()?;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            pixels.as_bytes(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    #[cfg(target_os = "android")]
    {
        let ctx = ndk_context::android_context();
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()).ok()? };
        let mut env = vm.attach_current_thread().ok()?;
        let a = unsafe { jni::objects::JObject::from_raw(crate::ACTIVITY.get().cast()) };
        let bytes = env.auto_local(env.byte_array_from_slice(&png).ok()?);
        if env
            .call_method(
                &a,
                "sharePhoto",
                "([B)V",
                &[jni::objects::JValue::Object(&bytes)],
            )
            .is_err()
        {
            let _ = env.exception_clear();
            return None;
        }
    }
    #[cfg(windows)]
    {
        use std::{
            io::Write,
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };
        let mut child=Command::new("powershell.exe").creation_flags(0x08000000).stdin(Stdio::piped())
            .args(["-NoProfile","-STA","-Command",r#"$ErrorActionPreference='Stop';Add-Type -AssemblyName System.Windows.Forms;$s=New-Object IO.MemoryStream;[Console]::OpenStandardInput().CopyTo($s);$s.Position=0;[Windows.Forms.Clipboard]::SetImage([Drawing.Image]::FromStream($s))"#]).spawn().ok()?;
        std::thread::spawn(move || {
            if let Some(mut input) = child.stdin.take() {
                let _ = input.write_all(&png);
            }
            let _ = child.wait();
        });
    }
    Some(())
}
pub(super) fn bind(ui: &MainWindow, channel: Rc<RefCell<Channel>>, base: Option<PathBuf>) {
    let r = ui.global::<Recorder>();
    let weak = ui.as_weak();
    viewer::bind(ui);
    r.on_seek(inline::seek);
    r.on_waveform(cached_wave);
    let pipe = channel.clone();
    let weak_share = ui.as_weak();
    ui.global::<crate::Vault>().on_share(move |photo| {
        if share(photo).is_none() {
            if let Some(ui) = weak_share.upgrade() {
                ui.global::<Telegram>().set_notice("Фото недоступно".into());
            }
        }
    });

    r.on_open(move |key| {
        let Some(ui) = weak.upgrade() else { return };
        let r = ui.global::<Recorder>();
        let g = ui.global::<Telegram>();
        if r.get_busy() || g.get_selected() == 0 {
            return;
        }
        if inline::tap(&r, &key) {
            return;
        }
        let Ok(message) = key.parse::<i64>() else {
            return;
        };
        let Some((_, row)) = indexed(&g, message).filter(|(_, m)| m.kind > 0) else {
            return;
        };
        let previous = r.get_serial();
        let seq = previous.wrapping_add(1);
        r.set_serial(seq);
        cancel_waiting();
        if r.get_loading() == key {
            r.set_loading(Default::default());
            if r.get_showing() {
                r.set_load_failed(true)
            }
            return;
        }
        let ticket = playback::Ticket {
            chat: g.get_selected(),
            generation: open_id(),
            message,
            seq,
            kind: row.kind,
            version: row.media_version,
        };
        r.set_loading(key);
        if matches!(row.kind, 1 | 2 | 4) {
            viewer::preview(&ui, ticket, row);
        }
        WAITING.set(Some(ticket));
        if !pipe.borrow().send(Command::Fetch(ticket)) {
            open(&ui, ticket, Default::default(), None);
        }
    });
    let active = Rc::new(RefCell::new(None::<Session>));
    let current = active.clone();
    let weak = ui.as_weak();
    r.on_stop(move |keep| {
        let Some(ui) = weak.upgrade() else { return };
        let r = ui.global::<Recorder>();
        cancel_waiting();
        inline::tap(&r, "");
        r.set_serial(r.get_serial().wrapping_add(1));
        r.set_loading(Default::default());
        if let Some(session) = current.borrow_mut().as_mut() {
            if !r.get_finishing() || !keep {
                session.cancelled |= !keep;
                session.once = r.get_once();
                r.set_finishing(true);
                session.signal(if keep && r.get_elapsed() >= 400 {
                    21
                } else {
                    22
                });
            }
        }
    });
    let current = active.clone();
    let weak = ui.as_weak();
    r.on_pause(move || {
        if let (Some(s), Some(ui)) = (current.borrow().as_ref(), weak.upgrade()) {
            let r = ui.global::<Recorder>();
            if !r.get_finishing() {
                s.signal(if r.get_paused() { 24 } else { 23 });
                r.set_paused(!r.get_paused());
            }
        }
    });
    let weak = ui.as_weak();
    let timer = Rc::new(slint::Timer::default());
    r.on_start(move |video| {
        let (Some(ui), Some(dir)) = (weak.upgrade(), base.as_ref()) else {
            return;
        };
        let r = ui.global::<Recorder>();
        let g = ui.global::<Telegram>();
        let h = g.get_selected();
        if active.borrow().is_some() || !g.get_ready() || h == 0 || g.get_tab() != 0 {
            return;
        }
        let dir = dir.join("SkitGram").join("recordings");
        if std::fs::create_dir_all(&dir).is_err() {
            g.set_notice("Нет места для записи".into());
            return;
        }
        let ext = if video { "mp4" } else { "m4a" };
        let path = dir.join(format!(
            "note-{}.{}",
            chrono::Utc::now().timestamp_micros(),
            ext
        ));
        #[cfg(target_os = "android")]
        match android(if video { 11 } else { 10 }, &path.to_string_lossy()) {
            -3 => return,
            n if n < 0 => {
                g.set_notice("Ошибка подключения к службе записи Android".into());
                return;
            }
            _ => {}
        }
        cancel_waiting();
        inline::tap(&r, "");
        r.set_loading(Default::default());
        #[cfg(windows)]
        let (tx, rx, frames) = win::start(video, path.clone());
        *active.borrow_mut() = Some(Session {
            h,
            video,
            path,
            reply: ui.global::<Pick>().get_reply().parse().ok(),
            once: false,
            cancelled: false,
            #[cfg(windows)]
            frames,
            #[cfg(windows)]
            tx,
            #[cfg(windows)]
            rx,
        });
        g.invoke_dismiss();
        r.set_elapsed(0);
        r.set_busy(true);
        r.set_once(false);
        r.set_paused(false);
        r.set_locked(false);
        r.set_finishing(false);
        let weak = weak.clone();
        let clock = Rc::downgrade(&timer);
        let current = active.clone();
        let pipe = channel.clone();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(55),
            move || {
                let Some(ui) = weak.upgrade() else { return };
                let r = ui.global::<Recorder>();
                let g = ui.global::<Telegram>();
                let mut guard = current.borrow_mut();
                let Some(s) = guard.as_ref() else { return };
                let valid = g.get_tab() == 0 && g.get_ready() && g.get_selected() == s.h;
                if !valid && !r.get_finishing() {
                    s.signal(22);
                    r.set_finishing(true);
                }
                #[cfg(windows)]
                if let Ok(bytes) = s.frames.try_recv() {
                    r.set_preview(slint::Image::from_rgba8(slint::SharedPixelBuffer::<
                        slint::Rgba8Pixel,
                    >::clone_from_slice(
                        &bytes, 280, 280
                    )));
                }
                let ms = s.poll();
                if ms >= 0 {
                    if ms > 0 {
                        r.set_elapsed(ms);
                    }
                    return;
                }
                let s = guard.take().unwrap();
                drop(guard);
                if let Some(clock) = clock.upgrade() {
                    clock.stop()
                }
                r.set_busy(false);
                r.set_locked(false);
                r.set_paused(false);
                r.set_finishing(false);
                r.set_preview(Default::default());
                if ms <= -400 && !s.cancelled && valid && s.path.is_file() {
                    if pipe.borrow().send(Command::Recorded(
                        s.h,
                        s.path.clone(),
                        s.video,
                        ((-ms + 500) / 1000).max(1),
                        s.once,
                        s.reply,
                    )) {
                        if s.reply.is_some() {
                            ui.global::<Pick>().set_reply(Default::default());
                        }
                    } else {
                        let _ = std::fs::remove_file(s.path);
                        g.set_notice("Запись не отправлена".into());
                    }
                } else {
                    let _ = std::fs::remove_file(s.path);
                    if ms == -1 {
                        g.set_notice(
                            "Не удалось записать. Проверьте доступ к микрофону и камере.".into(),
                        );
                    }
                }
            },
        );
    });
}

type Wave = (slint::SharedString, usize, ModelRc<f32>);
thread_local! {static WAVES:RefCell<std::collections::VecDeque<Wave>>=RefCell::new(Default::default());}
fn cached_wave(data: slint::SharedString, width: i32) -> ModelRc<f32> {
    let n = width.clamp(1, 90) as usize;
    if data.len() > 4096 {
        return ModelRc::new(VecModel::from(vec![0.; n]));
    }
    WAVES.with_borrow_mut(|cache| {
        let entry = cache
            .iter()
            .position(|(key, w, _)| *w == n && key == &data)
            .and_then(|i| cache.remove(i))
            .unwrap_or_else(|| {
                let values = ModelRc::new(VecModel::from(peaks(&data, n)));
                (data, n, values)
            });
        let result = entry.2.clone();
        cache.push_front(entry);
        cache.truncate(128);
        result
    })
}
fn peaks(data: &str, n: usize) -> Vec<f32> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .unwrap_or_default();
    let count = bytes.len() * 8 / 5;
    (0..n)
        .map(|i| {
            if count == 0 {
                return 0.;
            }
            let start = i * count / n;
            (start..((i + 1) * count / n).max(start + 1))
                .map(|k| {
                    let bit = k * 5;
                    let pair = u16::from_le_bytes([
                        bytes[bit / 8],
                        bytes.get(bit / 8 + 1).copied().unwrap_or(0),
                    ]);
                    (pair >> (bit % 8)) & 31
                })
                .max()
                .unwrap_or(0) as f32
                / 31.
        })
        .collect()
}
#[test]
fn packed_peaks() {
    assert_eq!(peaks("4AM=", 3), [0., 1., 0.]);
    assert_eq!(peaks("4AM=", 1), [1.]);
    assert_eq!(peaks("", 2), [0., 0.]);
}
