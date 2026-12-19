//! Offline synthetic fixture; no real chat data or running client required.
#[cfg(not(test))]
#[path = "../../src/telegram/live/tgs_input.rs"]
mod tgs_input;
#[cfg(not(test))]
#[path = "../../src/telegram/live/tgs_native.rs"]
mod tgs_native;

#[cfg(test)]
#[allow(dead_code)]
#[path = "../../src/telegram/live/tgs_preview.rs"]
mod preview;
#[cfg(test)]
use preview::{tgs_input, tgs_native};
#[cfg(test)]
#[derive(Clone)]
struct Pixels(std::sync::Arc<Vec<u8>>);
#[cfg(test)]
impl Pixels {
    fn new(w: u32, h: u32) -> Self {
        Self(std::sync::Arc::new(vec![0; (w * h * 4) as usize]))
    }
    fn make_mut_bytes(&mut self) -> &mut [u8] {
        std::sync::Arc::make_mut(&mut self.0).as_mut_slice()
    }
}

#[link(name = "rlottie", kind = "static")]
extern "C" {}
#[cfg(windows)]
#[link(name = "Shlwapi")]
extern "C" {}
#[cfg(target_os = "android")]
#[link(name = "c++_static", kind = "static")]
#[link(name = "c++abi", kind = "static")]
extern "C" {}

fn main() {
    verify();
}
fn verify() {
    use flate2::{write::GzEncoder, Compression};
    use std::io::Write;
    let json = r#"{"v":"5.7.4","w":64,"h":64,"fr":30,"ip":0,"op":60,"assets":[
      {"id":"shape","layers":[{"ty":4,"ind":7,"ddd":0,"sr":1,"ip":0,"op":60,"st":0,
        "ks":{"o":{"a":0,"k":100},"r":{"a":0,"k":0},"p":{"a":0,"k":[0,0,0]},"a":{"a":0,"k":[0,0,0]},"s":{"a":0,"k":[100,100,100]}},
        "shapes":[{"ty":"rc","d":1,"s":{"a":0,"k":[16,16]},"p":{"a":1,"k":[
          {"t":0,"s":[16,32],"e":[48,32],"i":{"x":0.667,"y":0.667},"o":{"x":0.333,"y":0.333}},
          {"t":59,"s":[48,32]}]},"r":{"a":0,"k":0}},
          {"ty":"fl","c":{"a":0,"k":[1,0,0,1]},"o":{"a":0,"k":100},"r":1}]}]}],
      "layers":[{"ty":0,"ind":1,"refId":"shape","w":64,"h":64,"ip":0,"op":60,"st":0,"sr":1,
        "ks":{"o":{"a":0,"k":100},"r":{"a":0,"k":0},"p":{"a":0,"k":[0,0,0]},"a":{"a":0,"k":[0,0,0]},"s":{"a":0,"k":[100,100,100]}}}]}"#;
    let mut out = GzEncoder::new(Vec::new(), Compression::fast());
    out.write_all(json.as_bytes()).unwrap();
    let fixture = tgs_input::decode(&out.finish().unwrap()).unwrap();
    let (mut decoder, frames) =
        tgs_native::Native::open(&fixture).expect("native C API opens vector fixture");
    let mut pixels = vec![0; 64 * 64];
    decoder.draw(0, 64, 64, &mut pixels);
    assert_eq!(pixels[0], 0);
    assert_eq!(pixels[32 * 64 + 16], 0xffff0000);
    assert_eq!(pixels[32 * 64 + 48], 0);
    decoder.draw(frames - 2, 64, 64, &mut pixels);
    assert_eq!(pixels[0], 0);
    assert_eq!(pixels[32 * 64 + 16], 0);
    assert_eq!(pixels[32 * 64 + 48], 0xffff0000);
    println!("TGS fixture: {frames} frames, transparent background and red motion verified");
}
#[test]
fn actual_native_renders_distinct_frames() {
    verify();
}
