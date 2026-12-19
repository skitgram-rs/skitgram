use super::*;
use std::os::windows::process::CommandExt;
use std::process::Command as Process;
use windows::{
    core::{Result as WinResult, HSTRING},
    Media::{
        Capture::{MediaCapture, MediaCaptureInitializationSettings, StreamingCaptureMode},
        Devices::MediaCapturePauseBehavior,
        MediaProperties::{AudioEncodingQuality, MediaEncodingProfile, VideoEncodingQuality},
    },
    Storage::StorageFile,
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
};

pub fn start(video: bool, path: PathBuf) -> (mpsc::Sender<i32>, Receiver<i32>, Receiver<Vec<u8>>) {
    let (tx, cmd) = mpsc::channel();
    let (frames, preview) = mpsc::sync_channel(1);
    let (events, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let res = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.and_then(|_| {
            let ret = capture(video, path, cmd, &events, frames);
            unsafe { RoUninitialize() };
            ret
        });
        let _ = events.send(res.unwrap_or(-1));
    });
    (tx, rx, preview)
}
use windows::Media::Capture::Frames::{
    MediaFrameReader, MediaFrameReaderStartStatus, MediaFrameSourceKind,
};
fn viewfinder(camera: &MediaCapture) -> WinResult<MediaFrameReader> {
    let sources = camera.FrameSources()?.First()?;
    while sources.HasCurrent()? {
        let src = sources.Current()?.Value()?;
        if src.Info()?.SourceKind()? == MediaFrameSourceKind::Color {
            if let Ok(reader) = camera
                .CreateFrameReaderWithSubtypeAsync(&src, &HSTRING::from("BGRA8"))
                .and_then(|op| op.join())
            {
                if reader.StartAsync().and_then(|op| op.join())
                    == Ok(MediaFrameReaderStartStatus::Success)
                {
                    return Ok(reader);
                }
            }
        }
        sources.MoveNext()?;
    }
    Err(windows::core::Error::empty())
}
fn snapshot(reader: &MediaFrameReader) -> WinResult<Vec<u8>> {
    use windows::Storage::Streams::{Buffer, DataReader};
    let frame = reader.TryAcquireLatestFrame()?;
    let bmp = frame.VideoMediaFrame()?.SoftwareBitmap()?;
    let (w, h) = (bmp.PixelWidth()? as usize, bmp.PixelHeight()? as usize);
    let side = w.min(h);
    if side == 0 || w.max(h) > 4096 {
        return Err(windows::core::Error::empty());
    }
    let mut bytes = vec![0u8; w * h * 4];
    let buf = Buffer::Create(bytes.len() as u32)?;
    bmp.CopyToBuffer(&buf)?;
    DataReader::FromBuffer(&buf)?.ReadBytes(&mut bytes)?;
    let mut out = Vec::with_capacity(280 * 280 * 4);
    for y in 0..280 {
        let row = ((h - side) / 2 + y * side / 280) * w;
        for x in 0..280 {
            let i = (row + (w - side) / 2 + x * side / 280) * 4;
            out.extend_from_slice(&[bytes[i + 2], bytes[i + 1], bytes[i], 255]);
        }
    }
    crate::telegram::live::attachments::circle_mask(&mut out, 280);
    Ok(out)
}
fn capture(
    video: bool,
    path: PathBuf,
    cmd: Receiver<i32>,
    events: &mpsc::Sender<i32>,
    frames: mpsc::SyncSender<Vec<u8>>,
) -> WinResult<i32> {
    let settings = MediaCaptureInitializationSettings::new()?;
    settings.SetStreamingCaptureMode(if video {
        StreamingCaptureMode::AudioAndVideo
    } else {
        StreamingCaptureMode::Audio
    })?;
    if video {
        settings.SetMemoryPreference(windows::Media::Capture::MediaCaptureMemoryPreference::Cpu)?;
    }
    let camera = MediaCapture::new()?;
    camera.InitializeWithSettingsAsync(&settings)?.join()?;
    if !matches!(cmd.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        return Ok(-2);
    }
    let profile = if video {
        let p = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD720p)?;
        p.Video()?.SetWidth(480)?;
        p.Video()?.SetHeight(480)?;
        p
    } else {
        MediaEncodingProfile::CreateM4a(AudioEncodingQuality::Medium)?
    };
    if std::fs::File::create_new(&path).is_err() {
        return Ok(-1);
    }
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
    camera
        .StartRecordToStorageFileAsync(&profile, &file)?
        .join()?;
    let reader = if video {
        viewfinder(&camera).ok()
    } else {
        None
    };
    let mut start = Instant::now();
    let mut elapsed = Duration::ZERO;
    let mut paused = false;
    let keep = loop {
        let ms = (elapsed
            + if paused {
                Duration::ZERO
            } else {
                start.elapsed()
            })
        .as_millis() as i32;
        if events.send(ms).is_err() {
            break false;
        }
        if video && ms >= 60000 {
            camera.StopRecordAsync()?.join()?;
            camera.Close()?;
            return Ok(if cmd.recv() == Ok(21) { -60000 } else { -2 });
        }
        if let Some(reader) = &reader {
            if let Ok(bytes) = snapshot(reader) {
                let _ = frames.try_send(bytes);
            }
        }
        match cmd.recv_timeout(Duration::from_millis(45)) {
            Ok(21) => break true,
            Ok(22) | Err(mpsc::RecvTimeoutError::Disconnected) => break false,
            Ok(23) if !paused => {
                camera
                    .PauseRecordAsync(MediaCapturePauseBehavior::RetainHardwareResources)?
                    .join()?;
                elapsed += start.elapsed();
                paused = true;
            }
            Ok(24) if paused => {
                camera.ResumeRecordAsync()?.join()?;
                start = Instant::now();
                paused = false;
            }
            _ => (),
        }
    };
    if !paused {
        elapsed += start.elapsed();
    }
    camera.StopRecordAsync()?.join()?;
    camera.Close()?;
    Ok(if keep && elapsed.as_millis() >= 400 {
        -(elapsed.as_millis() as i32)
    } else {
        -2
    })
}
// A Windows-only setting. Resolve the real Downloads folder, including Explorer
// redirection. Auto-save applies only to explicit Save actions, never background media.
fn downloads() -> std::io::Result<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::core::GUID;
    const DOWNLOADS: GUID = GUID::from_u128(0x374DE290_123F_4565_9164_39C4925E467B);
    #[link(name = "shell32")]
    extern "system" {
        fn SHGetKnownFolderPath(folder: *const GUID, flags: u32, token: isize, path: *mut *mut u16) -> i32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoTaskMemFree(ptr: *mut std::ffi::c_void);
    }
    let mut ptr = std::ptr::null_mut();
    let result = unsafe { SHGetKnownFolderPath(&DOWNLOADS, 0, 0, &mut ptr) };
    if ptr.is_null() || result < 0 {
        if !ptr.is_null() { unsafe { CoTaskMemFree(ptr.cast()) }; }
        return Err(std::io::Error::other("Windows Downloads folder unavailable"));
    }
    // The successful SHGetKnownFolderPath call owns a NUL-terminated UTF-16 buffer.
    let len = (0..).take_while(|i| unsafe { *ptr.add(*i) } != 0).count();
    let path = PathBuf::from(OsString::from_wide(unsafe { std::slice::from_raw_parts(ptr, len) }));
    unsafe { CoTaskMemFree(ptr.cast()) };
    if !path.is_absolute() || !path.is_dir() {
        return Err(std::io::Error::other("Windows Downloads folder unavailable"));
    }
    Ok(path)
}

fn copy_without_replacing(src: &Path, directory: &Path) -> std::io::Result<PathBuf> {
    use std::fs::{File, OpenOptions};
    use std::io::{self, ErrorKind};
    let filename = src.file_name()
        .filter(|name| !name.to_string_lossy().contains(':'))
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "Invalid source name"))?;
    let mut source = File::open(src)?;
    for index in 1..=999 {
        let path = if index == 1 { directory.join(filename) } else {
            let mut name = src.file_stem().unwrap_or(filename).to_owned();
            name.push(format!(" ({index})"));
            if let Some(ext) = src.extension() {
                name.push(".");
                name.push(ext);
            }
            directory.join(name)
        };
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut target) => {
                let result = io::copy(&mut source, &mut target);
                if let Err(e) = result {
                    drop(target);
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(ErrorKind::AlreadyExists, "No free Downloads filename"))
}

pub(super) fn save(ui: &MainWindow, path: String) {
    let auto = ui.global::<crate::Preferences>().get_save_to_downloads();
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = if auto {
            downloads().and_then(|dir| copy_without_replacing(Path::new(&path), &dir)).map(Some)
        } else {
            show_save_dialog(&path).map(|_| None)
        };
        let notice = match result {
            Ok(Some(_)) => crate::MediaNoticeKind::SavedToDownloads,
            Ok(None) => return, // Native dialog handled the destination or was cancelled.
            Err(_) if auto => crate::MediaNoticeKind::DownloadsSaveFailed,
            Err(_) => crate::MediaNoticeKind::SavePickerFailed,
        };
        let _ = weak.upgrade_in_event_loop(move |ui| ui.global::<Telegram>().invoke_show_media_notice(notice));
    });
}

fn show_save_dialog(path: &str) -> std::io::Result<()> {
    let status = Process::new("powershell.exe")
        .creation_flags(0x08000000)
        .env("SKITGRAM_FILE", path)
        .args([
            "-NoProfile",
            "-STA",
            "-Command",
            r#"Add-Type -AssemblyName System.Windows.Forms
$d=New-Object Windows.Forms.SaveFileDialog
$d.FileName=[IO.Path]::GetFileName($env:SKITGRAM_FILE)
$ErrorActionPreference='Stop'
if($d.ShowDialog() -eq 'OK'){[IO.File]::Copy($env:SKITGRAM_FILE,$d.FileName,$true)}"#,
        ])
        .status()?;
    if status.success() { Ok(()) } else { Err(std::io::Error::other("Save dialog failed")) }
}

#[test]
fn explicit_download_never_overwrites_a_file() {
    let root = std::env::temp_dir().join(format!("skit-save-{}", std::process::id()));
    let output = root.join("output");
    std::fs::create_dir_all(&output).unwrap();
    let src = root.join("Some document.txt");
    let existing = output.join("Some document.txt");
    std::fs::write(&src, b"new").unwrap();
    std::fs::write(&existing, b"original").unwrap();
    let copied = copy_without_replacing(&src, &output).unwrap();
    assert_eq!(copied, output.join("Some document (2).txt"));
    assert_eq!(std::fs::read(&existing).unwrap(), b"original");
    assert_eq!(std::fs::read(&copied).unwrap(), b"new");
    for path in [src, existing, copied] { std::fs::remove_file(path).unwrap(); }
    std::fs::remove_dir(output).unwrap();
    std::fs::remove_dir(root).unwrap();
}
