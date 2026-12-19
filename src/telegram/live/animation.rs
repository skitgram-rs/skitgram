//! Decode legacy GIFs on demand. The decoder owns at most one canvas and one
//! pending Slint frame. Telegram's MP4 animations use the native player.
use super::{Pixels, State};
use image::{codecs::gif::GifDecoder, AnimationDecoder, ImageDecoder, Limits};
use std::io::{BufRead, BufReader, Seek};
use std::time::{Duration, Instant};

fn decoder<R: BufRead + Seek>(reader: R) -> image::ImageResult<GifDecoder<R>> {
    let mut decoder = GifDecoder::new(reader)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(1536);
    limits.max_image_height = Some(1536);
    limits.max_alloc = Some(32 * 1024 * 1024);
    decoder.set_limits(limits)?;
    Ok(decoder)
}

// A new selection cancels the previous state. Serialize the large allocations
// even when a pending decode has not reached its cancellation point yet.
static LANE: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub(super) fn show(state: &State, path: &str) -> Result<(), ()> {
    // At most three independent previews. Never let a looping preview
    // monopolise the foreground GIF decoder, even during a quick reopen.
    let preview = state.lock().unwrap().preview;
    let _lane = if preview {
        None
    } else {
        Some(LANE.lock().map_err(|_| ())?)
    };
    if state.lock().unwrap().done {
        return Ok(());
    }
    let input = BufReader::new(std::fs::File::open(path).map_err(|_| ())?);
    if input.get_ref().metadata().map_err(|_| ())?.len() > 32 * 1024 * 1024 {
        return Err(());
    }
    play_frames(state, input, preview)
}
fn play_frames(state: &State, mut input: impl BufRead + Seek, preview: bool) -> Result<(), ()> {
    let mut due = Instant::now();
    loop {
        input.rewind().map_err(|_| ())?;
        let mut frames = decoder(&mut input).map_err(|_| ())?.into_frames();
        let mut count = 0;
        loop {
            let wait = {
                let s = state.lock().unwrap();
                if s.done {
                    return Ok(());
                }
                if s.paused || s.frame.is_some() {
                    Duration::from_millis(25)
                } else {
                    due.saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(25))
                }
            };
            if !wait.is_zero() {
                std::thread::sleep(wait);
                continue;
            }
            let Some(frame) = frames.next() else { break };
            let frame = frame.map_err(|_| ())?;
            let (n, d) = frame.delay().numer_denom_ms();
            let delay = Duration::from_millis(u64::from(n / d.max(1)).clamp(33, 60000));
            let mut img = frame.into_buffer();
            if preview && img.width().max(img.height()) > 320 {
                let scale = 320. / img.width().max(img.height()) as f32;
                img = image::imageops::thumbnail(
                    &img,
                    ((img.width() as f32 * scale) as u32).max(1),
                    ((img.height() as f32 * scale) as u32).max(1),
                );
            }
            let pixels = Pixels::clone_from_slice(img.as_raw(), img.width(), img.height());
            let mut s = state.lock().unwrap();
            if s.done {
                return Ok(());
            }
            s.frame = Some(pixels);
            due = Instant::now() + delay;
            count += 1;
        }
        // Keep a still image on screen without re-decoding it in a loop.
        match count {
            0 => return Err(()),
            1 => return Ok(()),
            _ => (),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    #[test]
    fn replay_after_preview_decodes_from_first_frame_and_never_marks_listened() {
        let mut bytes = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut bytes);
            for red in [12, 244] {
                enc.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                    4,
                    4,
                    image::Rgba([red, 0, 0, 255]),
                )))
                .unwrap();
            }
        }
        for preview in [true, false] {
            let state = State::default();
            let worker = state.clone();
            let data = bytes.clone();
            let job = std::thread::spawn(move || play_frames(&worker, Cursor::new(data), preview));
            let mut seen = Vec::new();
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline && seen.len() < 2 {
                if let Some(frame) = state.lock().unwrap().frame.take() {
                    seen.push(frame.as_bytes()[0]);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            state.lock().unwrap().done = true;
            job.join().unwrap().unwrap();
            assert_eq!(seen, [12, 244]);
            assert!(!state.lock().unwrap().notified);
        }
    }
    #[test]
    fn bounded_animated_gif() {
        let mut bytes = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut bytes);
            for red in [1, 255] {
                enc.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                    2,
                    2,
                    image::Rgba([red, 0, 0, 255]),
                )))
                .unwrap();
            }
        }
        let frames = decoder(Cursor::new(&bytes))
            .unwrap()
            .into_frames()
            .collect_frames()
            .unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1].buffer().get_pixel(0, 0).0, [255, 0, 0, 255]);
        bytes[6..8].copy_from_slice(&4096u16.to_le_bytes());
        assert!(decoder(Cursor::new(bytes)).is_err());
    }
}
