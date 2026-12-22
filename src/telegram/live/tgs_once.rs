//! Native-rate, demand-started one-shot producer for verified Android emoji.
//! The loop owner and this owner share one rlottie permit. No per-row timer.
use super::{tgs_input, tgs_native, Permit, Pixels};
use crate::telegram::live::builtin_emoji_seam::{FrameBoundary, Mailbox, Offer, Published};
use std::io::Read;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[path = "tgs_once_clock.rs"]
mod clock;
use clock::{FramePlan, OnceClock};
const ACK_LIMIT: Duration = Duration::from_secs(2);

pub(crate) enum Signal {
    Ready,
    End(Outcome),
}
#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum Outcome { Complete, Unusable, Interrupted }
#[derive(Default)]
struct Control {
    cancelled: bool,
    receipt: Option<(u16, Instant)>,
}
pub(crate) struct Sample {
    pub index: u16,
    pub last: bool,
    pub pixels: Pixels,
}
#[derive(Default)]
pub(crate) struct Run {
    inbox: Mailbox<Sample>,
    control: Mutex<Control>,
    changed: Condvar,
}
impl Run {
    pub fn spawn(
        permit: Permit,
        path: String,
        mut notify: impl FnMut(Signal) -> bool + Send + 'static,
    ) -> Option<Arc<Self>> {
        let run = Arc::new(Self::default());
        let worker = run.clone();
        std::thread::Builder::new()
            .name("skit-emoji-once".into())
            .spawn(move || {
                let result = {
                    let _permit = permit;
                    render(&worker, &path, &mut notify)
                };
                // Free the native lane before waking the UI for another intent.
                let _ = notify(Signal::End(result));
            })
            .ok()?;
        Some(run)
    }

    pub fn take(&self) -> Option<Sample> {
        self.inbox.take().map(|message| message.value)
    }

    pub fn acknowledge(&self, sample: u16, publication: Instant) {
        let mut state = self.control.lock().unwrap();
        if !state.cancelled {
            state.receipt = Some((sample, publication));
            self.changed.notify_one();
        }
    }

    pub fn cancel(&self) {
        self.inbox.cancel();
        self.control.lock().unwrap().cancelled = true;
        self.changed.notify_one();
    }

    fn cancelled(&self) -> bool { self.control.lock().unwrap().cancelled }

    fn wait(&self, duration: Duration, receipt: bool) -> Option<Option<(u16, Instant)>> {
        let state = self.control.lock().unwrap();
        let (mut state, _) = self.changed.wait_timeout_while(state, duration, |s| {
            !s.cancelled && (!receipt || s.receipt.is_none())
        }).unwrap();
        (!state.cancelled).then(|| state.receipt.take())
    }
}

fn prepare(run: &Run,path: &str) -> Option<(tgs_native::Native, OnceClock, usize, usize)> {
    let source = std::fs::File::open(path).ok()?;
    let metadata = source.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > tgs_input::MAX_PACKED as u64 { return None; }
    let mut compressed = Vec::new();
    source.take(tgs_input::MAX_PACKED as u64 + 1).read_to_end(&mut compressed).ok()?;
    let vector = tgs_input::decode(&compressed).ok()?;
    drop(compressed);
    if run.cancelled() { return None; }
    let (decoder,frames) = tgs_native::Native::open(&vector)?;
    let clock = OnceClock::new_native(vector.frames as u16, frames as u16, vector.fps)?;
    let (w,h) = vector.size;
    let longest = w.max(h);
    let (w,h) = ((w * 256 / longest).clamp(1, w), (h * 256 / longest).clamp(1, h));
    Some((decoder,clock,w,h))
}
fn render(run: &Run, path: &str, notify: &mut impl FnMut(Signal) -> bool) -> Outcome {
    if run.cancelled() { return Outcome::Interrupted; }
    let asset=prepare(run,path);
    if run.cancelled() { return Outcome::Interrupted; }
    let Some((mut decoder,mut clock,w,h))=asset else {return Outcome::Unusable;};
    let mut argb = vec![0u32; w * h];
    let mut rgba = Pixels::new(w as u32,h as u32);
    let last = clock.last();
    let mut initial_alpha = 0;
    let coverage = |pixels: &[u32]| pixels.iter().map(|p| p >> 24).sum::<u32>();
    if drive(run,&mut clock,notify,|index| {
        decoder.draw(index as usize,w,h,&mut argb);
        // A clip may fade out even before its out point. Use the original
        // resting pose as the poster when only a glint or nothing remains.
        // Inspect only the boundaries and reuse the worker's pixel buffer.
        if index == 0 {
            initial_alpha = coverage(&argb);
        } else if index == last && coverage(&argb) * 4 < initial_alpha {
            decoder.draw(0,w,h,&mut argb);
        }
        for (&p,b) in argb.iter().zip(rgba.make_mut_bytes().chunks_exact_mut(4)) {
            b.copy_from_slice(&[(p >> 16) as u8,(p >> 8) as u8,p as u8,(p >> 24) as u8]);
        }
        rgba.clone()
    }).is_some() {Outcome::Complete} else {Outcome::Interrupted}
}

fn drive(
    run: &Run,
    clock: &mut OnceClock,
    notify: &mut impl FnMut(Signal) -> bool,
    mut draw: impl FnMut(u16) -> Pixels,
) -> Option<()> {
    let started = Instant::now();
    loop {
        if run.cancelled() { return None; }
        match clock.plan(started.elapsed()) {
            FramePlan::Draw {index, final_frame} => {
                let pixels = draw(index);
                if run.cancelled() { return None; }
                let boundary = if index == 0 { FrameBoundary::Zero }
                    else if final_frame { FrameBoundary::Final } else { FrameBoundary::Middle };
                let result = run.inbox.offer(Published {boundary, value: Sample {index,last: final_frame,pixels}});
                if !matches!(result,Offer::Kick | Offer::Coalesced) || !clock.offered(index) { return None; }
                if result == Offer::Kick && !notify(Signal::Ready) { return None; }
            }
            FramePlan::WaitUntil(due) => {
                let _ = run.wait(due.saturating_sub(started.elapsed()),false)?;
            }
            FramePlan::WaitForPresentation => {
                let (index,at) = run.wait(ACK_LIMIT,true)??;
                if !clock.displayed(index,at.saturating_duration_since(started)) {return None;}
            }
            FramePlan::Complete => return Some(()),
        }
    }
}
