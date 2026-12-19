//! The narrow, synchronous subset of Samsung rlottie's C API.
use super::tgs_input::{Vector, MAX_FRAMES, MAX_SIDE};
use std::ffi::{c_char, c_void};
use std::ptr::NonNull;

extern "C" {
    fn lottie_animation_from_data(
        data: *const c_char,
        key: *const c_char,
        path: *const c_char,
    ) -> *mut c_void;
    fn lottie_animation_destroy(anim: *mut c_void);
    fn lottie_animation_get_size(anim: *const c_void, width: *mut usize, height: *mut usize);
    fn lottie_animation_get_totalframe(anim: *const c_void) -> usize;
    fn lottie_animation_get_framerate(anim: *const c_void) -> f64;
    fn lottie_animation_render(
        anim: *mut c_void,
        n: usize,
        buf: *mut u32,
        w: usize,
        h: usize,
        stride: usize,
    );
}

pub struct Native(NonNull<c_void>);
impl Native {
    pub fn open(vector: &Vector) -> Option<(Self, usize)> {
        // Input lives across the call. rlottie copies the data; no lookup key
        // or filesystem resource directory. Both cache and loader are off.
        let handle = Self(NonNull::new(unsafe {
            lottie_animation_from_data(vector.data.as_ptr(), c"".as_ptr(), c"".as_ptr())
        })?);
        let (mut w, mut h) = (0, 0);
        let f = unsafe {
            lottie_animation_get_size(handle.0.as_ptr(), &mut w, &mut h);
            lottie_animation_get_totalframe(handle.0.as_ptr())
        };
        let fps = unsafe { lottie_animation_get_framerate(handle.0.as_ptr()) };
        ((w, h) == vector.size
            && (1..=MAX_FRAMES).contains(&f)
            && f.abs_diff(vector.frames) <= 1
            && (fps - vector.fps).abs() <= 0.001)
            .then_some((handle, f))
    }
    pub fn draw(&mut self, frame: usize, w: usize, h: usize, pixels: &mut [u32]) {
        assert!(
            (1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h) && pixels.len() == w * h
        );
        pixels.fill(0);
        // Pixel stride exactly matches the owned allocation. The sync API does
        // not retain it. Reuse the same allocation until this decoder drops.
        unsafe { lottie_animation_render(self.0.as_ptr(), frame, pixels.as_mut_ptr(), w, h, w * 4) }
    }
}
impl Drop for Native {
    fn drop(&mut self) {
        unsafe { lottie_animation_destroy(self.0.as_ptr()) }
    }
}
