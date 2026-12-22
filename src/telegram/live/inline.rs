use super::*;
#[path = "animation.rs"]
mod animation;
#[cfg(feature = "animated-tgs")]
#[path = "tgs_preview.rs"]
pub(super) mod tgs_preview;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Current {
    ticket: Option<playback::Ticket>,
    previous: Option<i32>,
    preview: bool,
    key: String,
    paused: bool,
    progress: i32,
    #[cfg(windows)]
    seconds: i32,
    notified: bool,
    movie: bool,
    seek: Option<f32>,
    rate: Option<f64>,
    #[cfg(windows)]
    gain: Option<f64>,
    frame: Option<Pixels>,
    frame_seen: bool,
    gif: bool,
    done: bool,
    failed: bool,
}
type State = Arc<Mutex<Current>>;
thread_local! {static ACTIVE:RefCell<Option<State>>=const{RefCell::new(None)};}

thread_local! {static CLOCK:slint::Timer=slint::Timer::default();}
pub(super) fn start_clock(ui: &MainWindow) {
    let weak = ui.as_weak();
    CLOCK.with(|clock| {
        clock.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(33),
            move || {
                if let Some(ui) = weak.upgrade() {
                    tick(&ui)
                } else {
                    shutdown();
                }
            },
        )
    });
}
pub(super) fn shutdown() {
    CLOCK.with(|clock| clock.stop());
    if let Some(state) = ACTIVE.take() {
        let mut s = state.lock().unwrap();
        s.done = true;
        #[cfg(target_os = "android")]
        if !s.gif {
            android(31, "");
        }
    }
}
fn stop(r: &Recorder) {
    shutdown();
    r.set_scrubbing(false);
    r.set_queue_open(false);
    r.set_queue_pending(false);
    r.set_queue(Default::default());
    r.set_track_seconds(0);
    r.set_queue_request(r.get_queue_request().wrapping_add(1));
    r.set_playing(Default::default());
    r.set_audio_kind(0);
    r.set_source_chat(0);
    r.set_source_name(Default::default());
    r.set_source_key(Default::default());
    r.set_track(Default::default());
    r.set_artist(Default::default());
    r.set_rate(1.);
    r.set_note_image(Default::default());
    r.set_fraction(0.);
    r.set_note_paused(false);
}
pub(super) fn tap(r: &Recorder, key: &str) -> bool {
    if r.get_playing() != key || key.is_empty() {
        stop(r);
        return false;
    }
    let pause = !r.get_note_paused();
    ACTIVE.with_borrow(|s| {
        if let Some(s) = s {
            let mut s = s.lock().unwrap();
            s.paused = pause;
            s.previous = None;
            #[cfg(target_os = "android")]
            if !s.gif {
                android(if pause { 32 } else { 33 }, "");
            }
        }
    });
    r.set_note_paused(pause);
    true
}
pub(super) fn seek(f: f32) {
    let f = f.clamp(0., 1.);
    ACTIVE.with_borrow(|slot| {
        if let Some(state) = slot {
            let mut s = state.lock().unwrap();
            if s.gif {
                return;
            }
            s.frame = None;
            s.progress = (f * 10000.) as i32;
            s.previous = None;
            #[cfg(windows)]
            {
                s.seek = Some(f);
            }
            #[cfg(target_os = "android")]
            android(36, &s.progress.to_string());
        }
    });
}
fn is_audio(t:playback::Ticket)->bool {matches!(t.kind,3|5|6)}
pub(super) fn portable()->bool {
    ACTIVE.with_borrow(|a|a.as_ref().and_then(|s|s.lock().unwrap().ticket).is_some_and(is_audio))
}
pub(super) fn gain(_value:f32) {
    #[cfg(windows)]
    ACTIVE.with_borrow(|a| if let Some(s)=a {
        s.lock().unwrap().gain=Some(_value.clamp(0.,1.) as f64);
    });
}
pub(super) fn speed(r:&Recorder){
    let rate=if r.get_rate()<1.25 {1.5} else if r.get_rate()<1.75 {2.}else{1.};
    ACTIVE.with_borrow(|a|if let Some(s)=a {
        s.lock().unwrap().rate=Some(rate as f64);
        #[cfg(target_os="android")]
        android(43,&rate.to_string());
    });
    r.set_rate(rate);
}
pub(super) fn reconcile(ui: &MainWindow) {
    let ticket =
        ACTIVE.with_borrow(|slot| slot.as_ref().and_then(|state| state.lock().unwrap().ticket));
    if ticket.is_some_and(|t| {
        // A playing audio session owns its open file after the source list
        // is unmounted. Still reject a changed/removed item in the live chat.
        (!is_audio(t) || (t.shelf.is_none() && valid_scope(ui,t))) && valid(ui,t).is_none()
    }) {
        stop(&ui.global::<Recorder>());
    }
}
pub(super) fn play(r: &Recorder, ticket: playback::Ticket, file: playback::MediaFile) {
    let key = r.get_loading();
    stop(r);
    r.set_loading(Default::default());
    r.set_playing(key.clone());
    let state = Arc::new(Mutex::new(Current {
        ticket: Some(ticket),
        #[cfg(windows)]
        gain: Some(if r.get_muted(){0.}else{r.get_volume() as f64}),
        movie: matches!(ticket.kind, 2 | 4),
        gif: file.gif,
        key: key.to_string(),
        ..Default::default()
    }));
    ACTIVE.set(Some(state.clone()));
    start_decoder(state, ticket.kind, file, None);
}

// A preview never takes ACTIVE, advances playback progress or reports Listened.
// The decoder and its pending pixels are released when the row leaves the viewport.
pub(super) struct Preview {
    state: State,
    pub slot: i32,
    #[cfg(feature = "animated-tgs")]
    tgs: Option<tgs_preview::Tgs>,
}
impl Preview {
    pub fn new(slot: i32, kind: i32, file: playback::MediaFile) -> Self {
        let state = Arc::new(Mutex::new(Current {
            preview: true,
            gif: file.gif,
            ..Default::default()
        }));
        #[cfg(feature = "animated-tgs")]
        if file.tgs {
            return Self { state, slot, tgs: Some(tgs_preview::Tgs::new(file.path)) };
        }
        start_decoder(state.clone(), kind, file, Some(slot));
        Self {
            state, slot,
            #[cfg(feature = "animated-tgs")]
            tgs: None,
        }
    }
    pub fn frame(&self, round: bool) -> Option<Image> {
        #[cfg(feature = "animated-tgs")]
        if let Some(tgs) = &self.tgs {
            return tgs.frame().map(Image::from_rgba8_premultiplied);
        }
        let mut s = self.state.lock().unwrap();
        #[cfg(target_os = "android")]
        if !s.gif && !s.done {
            s.frame = sample(Some(256), Some(self.slot)).ok().and_then(|v| v.1);
        }
        let mut buf = s.frame.take()?;
        drop(s);
        if round {
            crate::telegram::live::circle_mask(buf.make_mut_bytes(), 256);
        }
        Some(Image::from_rgba8(buf))
    }
    pub fn finished(&self) -> bool {
        #[cfg(feature = "animated-tgs")]
        if let Some(tgs) = &self.tgs {
            return tgs.finished();
        }
        let s = self.state.lock().unwrap();
        s.done && s.frame.is_none()
    }
}
impl Drop for Preview {
    fn drop(&mut self) {
        #[cfg(feature = "animated-tgs")]
        if self.tgs.is_some() {
            return;
        }
        let mut s = self.state.lock().unwrap();
        s.done = true;
        #[cfg(target_os = "android")]
        if !s.gif {
            android_preview(self.slot, "");
        }
    }
}
fn start_decoder(state: State, kind: i32, file: playback::MediaFile, slot: Option<i32>) {
    let round = kind == 3;
    let movie = matches!(kind, 2 | 4);
    let looped = kind == 4 || slot.is_some();
    let path = file.path;
    if file.gif {
        std::thread::spawn(move || {
            let failed = animation::show(&state, &path).is_err();
            let mut s = state.lock().unwrap();
            if failed || slot.is_some() {
                s.done = true;
                s.failed = failed;
            }
        });
        return;
    }
    #[cfg(target_os = "android")]
    if let Some(slot) = slot {
        if android_preview(slot, &path) < 0 {
            state.lock().unwrap().done = true;
        }
    } else if android(
        if looped {
            38
        } else if movie {
            37
        } else if round {
            35
        } else {
            34
        },
        &path,
    ) < 0
    {
        let mut s = state.lock().unwrap();
        s.failed = true;
        s.done = true;
    }
    #[cfg(windows)]
    std::thread::spawn(move || {
        use windows::Win32::System::WinRT::*;
        let res = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.and_then(|_| {
            let result = run(&state, path, round, movie, looped);
            unsafe { RoUninitialize() };
            result
        });
        let mut s = state.lock().unwrap();
        s.done = true;
        s.failed |= res.is_err();
    });
}

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

#[cfg(target_os = "android")]
fn sample(side: Option<u32>, slot: Option<i32>) -> jni::errors::Result<(i32, Option<Pixels>)> {
    let ctx = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast())? };
    let mut env = vm.attach_current_thread()?;
    let a = unsafe { jni::objects::JObject::from_raw(crate::ACTIVITY.get().cast()) };
    let result = (|| {
        let status = if slot.is_some() {
            0
        } else {
            env.call_method(&a, "noteStatus", "()I", &[])?.i()?
        };
        let Some(side) = side.filter(|_| status >= 0) else {
            return Ok((status, None));
        };
        let arr = if let Some(slot) = slot {
            env.call_method(
                &a,
                "previewFrame",
                "(I)[B",
                &[jni::objects::JValue::Int(slot)],
            )?
        } else {
            env.call_method(&a, "noteFrame", "()[B", &[])?
        }
        .l()?;
        if arr.is_null() {
            return Ok((status, None));
        }
        let arr = env.auto_local(jni::objects::JByteArray::from(arr));
        if env.get_array_length(&*arr)? != (side * side * 4) as i32 {
            return Ok((status, None));
        }
        let mut buf = Pixels::new(side, side);
        env.get_byte_array_region(&*arr, 0, bytemuck::cast_slice_mut(buf.make_mut_bytes()))?;
        Ok((status, Some(buf)))
    })();
    if result.is_err() {
        let _ = env.exception_clear();
    }
    result
}

impl Current {
    // -3 is an intermediate sample while the Android UI thread changes tracks
    // or seeks. It must not end playback or count as listening.
    #[cfg(any(target_os = "android", test))]
    fn sample(&mut self, value: i32, frame: Option<Pixels>) -> bool {
        match value {
            -3 => {
                self.previous = None;
                return false;
            }
            ..=-1 => {
                self.done = true;
                self.failed = value == -2;
            }
            _ => {
                self.progress = value.min(10000);
                self.frame = frame;
            }
        }
        true
    }
    fn advanced(&mut self) -> bool {
        let active = !self.paused && self.seek.is_none();
        let advanced = active && self.previous.is_some_and(|p| self.progress > p);
        self.previous = active.then_some(self.progress);
        advanced
    }
}

pub(super) fn tick(ui: &MainWindow) {
    let Some(state) = ACTIVE.with_borrow(Clone::clone) else {
        return;
    };
    let g = ui.global::<Telegram>();
    let r = ui.global::<Recorder>();
    let mut s = state.lock().unwrap();
    let Some(ticket) = s.ticket else { return };
    let scope=if is_audio(ticket){g.get_ready() && r.get_serial()==ticket.seq}else{valid_scope(ui,ticket)};
    let valid = scope && !r.get_busy() && r.get_playing() == s.key.as_str();
    #[cfg(target_os = "android")]
    if valid && !s.done && !s.gif {
        let side =
            (!s.paused && (s.movie || (ticket.kind == 3 && r.get_source_chat()==g.get_selected() && g.get_tab()==0))).then_some(if s.movie { 640 } else { 256 });
        let (position, frame) = sample(side, None).unwrap_or((-2, None));
        if !s.sample(position, frame) {
            return;
        }
    }
    if !valid || s.done {
        let failed = s.failed && valid;
        let movie = s.movie;
        drop(s);
        if valid && !failed && ticket.kind==6 && queue::advance(&r,false,true) {
            CLOCK.with(|clock| clock.stop());
            return;
        }
        stop(&r);
        if failed {
            if movie {
                r.set_load_failed(true);
            }
            if ticket.shelf.is_some() { ui.global::<crate::Vault>().set_notice(crate::GalleryNoticeKind::PlaybackFailed); }
            g.invoke_show_media_notice(crate::MediaNoticeKind::PlaybackFailed)
        }
        return;
    }
    if ticket.kind==6 && r.get_track_seconds()<=0 {
        #[cfg(target_os="android")]
        let seconds = android(44,"");
        #[cfg(windows)]
        let seconds = s.seconds;
        #[cfg(not(any(windows,target_os="android")))]
        let seconds = 0;
        if seconds>0 {r.set_track_seconds(seconds);}
    }
    let advancing = s.advanced();
    if s.frame.is_some() {
        s.frame_seen = true;
    }
    let notify =
        !s.notified && advancing && (ticket.kind == 5 || (ticket.kind == 3 && s.frame_seen));
    let fraction = (s.progress as f32 / 10000.).clamp(0., 1.);
    let frame = s.frame.take();
    drop(s);
    if notify {
        let sent = PIPE.with_borrow(|p| {
            p.as_ref()
                .and_then(std::rc::Weak::upgrade)
                .is_some_and(|ch| ch.borrow().send(Command::Listened(ticket)))
        });
        if sent {
            state.lock().unwrap().notified = true;
        }
    }
    let changed = r.get_fraction() != fraction;
    if changed {
        r.set_fraction(fraction);
    }
    let updated = frame.is_some();
    if let Some(mut buf) = frame {
        if ticket.kind == 3 {
            crate::telegram::live::circle_mask(buf.make_mut_bytes(), 256);
        }
        r.set_note_image(Image::from_rgba8(buf));
    }
    if changed || updated {
        ui.window().request_redraw();
    }
}

#[cfg(test)]
#[test]
fn pending_seek_does_not_finish_or_mark_played() {
    let mut s = Current::default();
    assert!(s.sample(21, None));
    assert!(!s.advanced());
    assert!(!s.sample(-3, None));
    assert!(!s.done && !s.failed && s.progress == 21);
    s.sample(5200, None);
    assert!(!s.advanced());
    s.sample(5230, None);
    assert!(s.advanced());
    s.paused = true;
    s.sample(5500, None);
    assert!(!s.advanced());
    s.paused = false;
    assert!(!s.advanced());
    s.sample(-2, None);
    assert!(s.done && s.failed);
    let mut ended = Current::default();
    ended.sample(-1, None);
    assert!(ended.done && !ended.failed);
}

#[cfg(windows)]
fn run(
    state: &State,
    path: String,
    round: bool,
    movie: bool,
    looped: bool,
) -> windows::core::Result<()> {
    use windows::{
        core::{Interface, HSTRING},
        Graphics::{DirectX::Direct3D11::IDirect3DSurface, Imaging::SoftwareBitmap},
        Media::{Core::MediaSource, Playback::*},
        Storage::StorageFile,
        Win32::{
            Graphics::{
                Direct3D::*,
                Direct3D11::*,
                Dxgi::{Common::*, IDXGISurface},
            },
            System::WinRT::Direct3D11::*,
        },
    };
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.join()?;
    let player = MediaPlayer::new()?;
    struct Close(MediaPlayer);
    impl Drop for Close {
        fn drop(&mut self) {
            let _ = self.0.Close();
        }
    }
    let _close = Close(player.clone());
    let preview = state.lock().unwrap().preview;
    let side = if movie && !preview { 640 } else { 256 };
    let surface = if round || movie {
        unsafe {
            let mut dev = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                None,
            )?;
            let mut tex = None;
            dev.unwrap().CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: side,
                    Height: side,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut tex),
            )?;
            let dx: IDXGISurface = tex.unwrap().cast()?;
            player.SetIsVideoFrameServerEnabled(true)?;
            Some(CreateDirect3D11SurfaceFromDXGISurface(&dx)?.cast::<IDirect3DSurface>()?)
        }
    } else {
        None
    };
    if looped {
        player.SetIsLoopingEnabled(true)?;
        player.SetIsMuted(true)?;
    }
    let session = player.PlaybackSession()?;
    let end = state.clone();
    player.MediaEnded(&windows::Foundation::TypedEventHandler::new(move |_, _| {
        if !looped {
            end.lock().unwrap().done = true;
        }
        Ok(())
    }))?;
    let err = state.clone();
    player.MediaFailed(&windows::Foundation::TypedEventHandler::new(move |_, _| {
        let mut s = err.lock().unwrap();
        s.done = true;
        s.failed = true;
        Ok(())
    }))?;
    player.SetSource(&MediaSource::CreateFromStorageFile(&file)?)?;
    if state.lock().unwrap().done {
        return Ok(());
    }
    if let Some(gain)=state.lock().unwrap().gain.take() {player.SetVolume(gain)?;}
    player.Play()?;
    let mut paused = false;
    loop {
        let (done, pause) = {
            let s = state.lock().unwrap();
            (s.done, s.paused)
        };
        if done {
            break;
        }
        if let Some(gain)=state.lock().unwrap().gain.take() {player.SetVolume(gain)?;}
        let rate=state.lock().unwrap().rate.take();
        if let Some(speed)=rate {session.SetPlaybackRate(speed)?;}
        let seek = state.lock().unwrap().seek.take();
        if let Some(f) = seek {
            let mut duration = session.NaturalDuration()?;
            duration.Duration = (duration.Duration as f64 * f as f64) as i64;
            session.SetPosition(duration)?;
        }
        if pause != paused {
            if pause {
                player.Pause()?
            } else {
                player.Play()?
            }
            paused = pause;
        }
        if !paused {
            let duration = session.NaturalDuration()?.Duration.max(1);
            let pos = session.Position()?.Duration;
            {
                let mut s=state.lock().unwrap();
                s.seconds=(duration/10_000_000) as i32;
                if !s.paused && s.seek.is_none() {s.progress = (pos * 10000 / duration) as i32;}
            }
            if let Some(surface) = surface
                .as_ref()
                .filter(|_| state.lock().unwrap().frame.is_none())
            {
                if player.CopyFrameToVideoSurface(surface).is_ok() {
                    use windows::Storage::Streams::{Buffer, DataReader};
                    let bitmap = SoftwareBitmap::CreateCopyFromSurfaceAsync(surface)?.join()?;
                    let buf = Buffer::Create(side * side * 4)?;
                    bitmap.CopyToBuffer(&buf)?;
                    let mut pixels = Pixels::new(side, side);
                    DataReader::FromBuffer(&buf)?.ReadBytes(pixels.make_mut_bytes())?;
                    for p in pixels.make_mut_bytes().chunks_exact_mut(4) {
                        p.swap(0, 2);
                        p[3] = 255;
                    }
                    let mut s = state.lock().unwrap();
                    if !s.done && !s.paused && s.seek.is_none() {
                        s.frame = Some(pixels);
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(if preview { 66 } else { 35 }));
    }
    Ok(())
}
