//! Demand-started, shared TGS lane for both the chat and composer. Drops cancel
//! the decoder; no waiting workers or queue of predecoded frames exist.
#[path = "tgs_input.rs"]
pub(super) mod tgs_input;
#[path = "tgs_native.rs"]
pub(super) mod tgs_native;
use super::Pixels;
use std::cell::RefCell;
use std::io::Read;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

#[cfg(all(target_os = "android", feature = "animated-tgs"))]
#[path = "tgs_once.rs"]
pub(crate) mod once;

#[cfg(not(all(target_os = "android", feature = "animated-tgs")))]
static ACTIVE: AtomicBool = AtomicBool::new(false);

// Android keeps exactly one pending one-shot lane request. Holding priority
// and registering its wake are one transaction; drop cannot lose that wake.
#[cfg(all(target_os = "android", feature = "animated-tgs"))]
type Wake = Box<dyn FnOnce() + Send>;
#[cfg(all(target_os = "android", feature = "animated-tgs"))]
#[derive(Default)]
struct Lane {
    active: bool,
    pending: Option<(u64, Option<Wake>)>,
}
#[cfg(all(target_os = "android", feature = "animated-tgs"))]
static LANE: Mutex<Lane> = Mutex::new(Lane { active: false, pending: None });
pub(crate) struct Permit;
impl Permit {
    #[cfg(not(all(target_os = "android", feature = "animated-tgs")))]
    fn take() -> Option<Self> {
        ACTIVE.compare_exchange(false,true,Ordering::Acquire,Ordering::Relaxed).ok().map(|_| Self)
    }

    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    fn take() -> Option<Self> {
        let mut lane = LANE.lock().unwrap();
        if lane.active || lane.pending.is_some() { return None; }
        lane.active = true;
        Some(Self)
    }

    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    pub(crate) fn prioritize(token: u64, wake: impl FnOnce() + Send + 'static) -> Option<Self> {
        let mut lane = LANE.lock().unwrap();
        if lane.active {
            lane.pending = Some((token,Some(Box::new(wake))));
            return None;
        }
        lane.pending = None;
        lane.active = true;
        Some(Self)
    }

    #[cfg(all(target_os = "android", feature = "animated-tgs"))]
    pub(crate) fn abandon(token: u64) {
        let mut lane = LANE.lock().unwrap();
        if lane.pending.as_ref().is_some_and(|(current,_)| *current == token) { lane.pending = None; }
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        #[cfg(not(all(target_os = "android", feature = "animated-tgs")))]
        ACTIVE.store(false,Ordering::Release);
        #[cfg(all(target_os = "android", feature = "animated-tgs"))]
        {
            let wake = {
                let mut lane = LANE.lock().unwrap();
                lane.active = false;
                lane.pending.as_mut().and_then(|(_,wake)| wake.take())
            };
            if let Some(wake) = wake { wake(); }
        }
    }
}
#[derive(Default)]
struct State {
    cancelled: AtomicBool,
    done: AtomicBool,
    frame: Mutex<Option<Pixels>>,
}
pub(super) struct Tgs {
    path: RefCell<Option<String>>,
    state: Arc<State>,
}
impl Tgs {
    pub fn new(path: String) -> Self {
        Self {
            path: RefCell::new(Some(path)),
            state: Arc::new(State::default()),
        }
    }
    pub fn frame(&self) -> Option<Pixels> {
        if self.path.borrow().is_some() {
            if let Some(permit) = Permit::take() {
                let path = self.path.take()?;
                let state = self.state.clone();
                let job = move || {
                    let _permit = permit;
                    let _ = render(&state, &path);
                    state.done.store(true, Ordering::Release);
                };
                if std::thread::Builder::new()
                    .name("skit-tgs-preview".into())
                    .spawn(job)
                    .is_err()
                {
                    self.state.done.store(true, Ordering::Release);
                }
            }
        }
        self.state.frame.try_lock().ok()?.take()
    }
    pub fn finished(&self) -> bool {
        self.state.done.load(Ordering::Acquire)
            && self.state.frame.try_lock().is_ok_and(|f| f.is_none())
    }
}
impl Drop for Tgs {
    fn drop(&mut self) {
        self.state.cancelled.store(true, Ordering::Relaxed);
    }
}
fn render(state: &State, path: &str) -> Option<()> {
    let source = std::fs::File::open(path).ok()?;
    if source.metadata().ok()?.len() > tgs_input::MAX_PACKED as u64 {
        return None;
    }
    let mut compressed = Vec::new();
    source
        .take(tgs_input::MAX_PACKED as u64 + 1)
        .read_to_end(&mut compressed)
        .ok()?;
    let vector = tgs_input::decode(&compressed).ok()?;
    drop(compressed);
    let stopped = || state.cancelled.load(Ordering::Relaxed);
    if stopped() {
        return None;
    }
    let (mut decoder, frames) = tgs_native::Native::open(&vector)?;
    let (fps, (w, h)) = (vector.fps, vector.size);
    drop(vector);
    // Keep source aspect ratio; choose a small bounded surface for a preview.
    let longest = w.max(h);
    let w = (w * 256 / longest).clamp(1, w);
    let h = (h * 256 / longest).clamp(1, h);
    let mut argb = vec![0u32; w * h];
    let mut rgba = [
        Pixels::new(w as u32, h as u32),
        Pixels::new(w as u32, h as u32),
    ];
    let interval = Duration::from_secs_f64(1.0 / fps.min(15.0));
    let now = Instant::now();
    let mut due = now;
    let mut index = None;
    let mut buffer = 0;
    while !stopped() {
        let now_latest = Instant::now();
        if state.frame.lock().ok()?.is_some() {
            // A minimized or suspended UI stops consuming; drop the decoder
            // rather than keep a sleeping/polling decoder alive indefinitely.
            if now_latest.saturating_duration_since(due) > Duration::from_secs(2) {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
            continue;
        }
        if now_latest < due {
            std::thread::sleep(
                due.saturating_duration_since(now_latest)
                    .min(Duration::from_millis(25)),
            );
            continue;
        }
        let next = (now.elapsed().as_secs_f64() * fps).floor() as usize % frames;
        due = now_latest + interval;
        if index == Some(next) {
            continue;
        }
        index = Some(next);
        decoder.draw(next, w, h, &mut argb);
        for (&p, b) in argb
            .iter()
            .zip(rgba[buffer].make_mut_bytes().chunks_exact_mut(4))
        {
            b.copy_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8]);
        }
        if stopped() {
            break;
        }
        *state.frame.lock().ok()? = Some(rgba[buffer].clone());
        buffer ^= 1;
    }
    Some(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_worker_permit_and_no_waiting_queue() {
        let first = Permit::take().unwrap();
        for _ in 0..10_000 {
            assert!(Permit::take().is_none());
        }
        drop(first);
        assert!(Permit::take().is_some());
    }
}
