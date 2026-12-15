use crate::{MainWindow, Recorder};
use slint::ComponentHandle;
use std::time::Duration;

fn notice(ui: &MainWindow, text: &'static str) {
    ui.global::<Recorder>().set_status(text.into());
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::from_secs(2), move || {
        if let Some(ui) = weak.upgrade() {
            let r = ui.global::<Recorder>();
            if !r.get_busy() && r.get_status() == text {
                r.set_status("".into());
            }
        }
    });
}

#[cfg(not(windows))]
pub fn bind(ui: &MainWindow) {
    let weak = ui.as_weak();
    ui.global::<Recorder>().on_start(move |_| {
        if let Some(ui) = weak.upgrade() {
            notice(&ui, "Запись доступна в Windows");
        }
    });
}

#[cfg(windows)]
pub use desktop::bind;

#[cfg(windows)]
mod desktop {
    use super::*;
    use std::{
        cell::RefCell,
        path::PathBuf,
        rc::Rc,
        sync::{mpsc, Arc, Mutex},
        time::Instant,
    };
    use windows::{
        core::{Result, HSTRING},
        Media::{
            Capture::{MediaCapture, MediaCaptureInitializationSettings, StreamingCaptureMode},
            MediaProperties::{AudioEncodingQuality, MediaEncodingProfile, VideoEncodingQuality},
        },
        Storage::StorageFile,
        Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    };

    struct Clip(PathBuf);
    impl Drop for Clip {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    pub fn bind(ui: &MainWindow) {
        let r = ui.global::<Recorder>();
        let clips = Arc::new(Mutex::new(Vec::<Clip>::new()));
        let library = clips.clone();
        r.on_play(move |id| {
            if let Some(clip) = library.lock().unwrap().get((id - 1) as usize) {
                let _ = std::process::Command::new("explorer.exe")
                    .arg(&clip.0)
                    .spawn();
            }
        });
        let stop = Rc::new(RefCell::new(None::<mpsc::Sender<bool>>));
        let current = stop.clone();
        r.on_stop(move |keep| {
            if let Some(tx) = current.borrow_mut().take() {
                let _ = tx.send(keep);
            }
        });
        let weak = ui.as_weak();
        r.on_start(move |video| {
            let Some(ui) = weak.upgrade() else { return };
            let r = ui.global::<Recorder>();
            if r.get_busy() {
                return;
            }
            let chat = ui.get_active_chat_id();
            let (tx, rx) = mpsc::channel();
            *stop.borrow_mut() = Some(tx);
            r.set_busy(true);
            r.set_status("Подключение…".into());
            let weak = ui.as_weak();
            let clips = clips.clone();
            std::thread::spawn(move || {
                let result = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.and_then(|_| {
                    let result = capture(video, rx, &weak);
                    unsafe { RoUninitialize() };
                    result
                });
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    let r = ui.global::<Recorder>();
                    r.set_busy(false);
                    r.set_status("".into());
                    if ui.get_active_chat_id() != chat || ui.get_active_tab() != 0 {
                        return;
                    }
                    match result {
                        Ok(Some((file, secs))) => {
                            let mut files = clips.lock().unwrap();
                            files.push(file);
                            let id = files.len() as i32;
                            drop(files);
                            let kind = if video {
                                "Видео"
                            } else {
                                "Голосовое"
                            };
                            ui.invoke_send_message(
                                format!("▶ {kind}  {}:{:02}", secs / 60, secs % 60).into(),
                                id,
                            );
                        }
                        Ok(None) => (),
                        Err(err) => {
                            eprintln!("MediaCapture: {err}");
                            notice(
                                &ui,
                                if video {
                                    "Проверьте камеру и микрофон"
                                } else {
                                    "Проверьте микрофон"
                                },
                            );
                        }
                    }
                });
            });
        });
    }

    fn capture(
        video: bool,
        rx: mpsc::Receiver<bool>,
        weak: &slint::Weak<MainWindow>,
    ) -> Result<Option<(Clip, u64)>> {
        let settings = MediaCaptureInitializationSettings::new()?;
        settings.SetStreamingCaptureMode(if video {
            StreamingCaptureMode::AudioAndVideo
        } else {
            StreamingCaptureMode::Audio
        })?;
        let camera = MediaCapture::new()?;
        camera.InitializeWithSettingsAsync(&settings)?.join()?;
        if !matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)) {
            return Ok(None);
        }
        let (ext, profile) = if video {
            (
                "mp4",
                MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD720p)?,
            )
        } else {
            (
                "m4a",
                MediaEncodingProfile::CreateM4a(AudioEncodingQuality::Medium)?,
            )
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("SkitGram-{stamp}.{ext}"));
        std::fs::File::create_new(&path)?;
        let clip = Clip(path);
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(clip.0.as_os_str()))?.join()?;
        if !matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)) {
            return Ok(None);
        }
        camera
            .StartRecordToStorageFileAsync(&profile, &file)?
            .join()?;
        let start = Instant::now();
        let keep = loop {
            let secs = start.elapsed().as_secs();
            if secs >= 60 {
                break None;
            }
            if weak
                .upgrade_in_event_loop(move |ui| {
                    ui.global::<Recorder>()
                        .set_status(format!("🔴 Запись  0:{secs:02}").into());
                })
                .is_err()
            {
                break Some(false);
            }
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(keep) => break Some(keep),
                Err(mpsc::RecvTimeoutError::Disconnected) => break Some(false),
                _ => (),
            }
        };
        let duration = start.elapsed();
        camera.StopRecordAsync()?.join()?;
        camera.Close()?;
        let keep = keep.unwrap_or_else(|| {
            let _ = weak.upgrade_in_event_loop(|ui| {
                ui.global::<Recorder>()
                    .set_status("1:00 · Отпустите кнопку".into());
            });
            rx.recv().unwrap_or(false)
        });
        Ok((keep && duration.as_millis() >= 200).then_some((clip, duration.as_secs().max(1))))
    }
}
