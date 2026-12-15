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
pub fn save(path: &str) -> std::io::Result<()> {
    Process::new("powershell.exe")
        .creation_flags(0x08000000)
        .env("SKITGRAM_FILE", path)
        .args([
            "-NoProfile",
            "-STA",
            "-Command",
            r#"Add-Type -AssemblyName System.Windows.Forms
$d=New-Object Windows.Forms.SaveFileDialog
$d.FileName=[IO.Path]::GetFileName($env:SKITGRAM_FILE)
if($d.ShowDialog() -eq 'OK'){[IO.File]::Copy($env:SKITGRAM_FILE,$d.FileName,$true)}"#,
        ])
        .spawn()?;
    Ok(())
}
