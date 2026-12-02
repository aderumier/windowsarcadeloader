//! A picture drawn over a Direct3D 8 game before each `Present` (the Direct3D 9 games' is
//! `screenshot::set_overlay`): a canvas of the back buffer's size (BGRA, straight alpha, e.g.
//! a `card_ui` canvas) the payload gives when it changes, in a texture of its own, blended over
//! the frame with a fixed-function textured quad. The device's state is restored.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

type P = *mut c_void;

macro_rules! com {
    ($obj:expr,$slot:expr,fn($($t:ty),*)->$ret:ty $(,$arg:expr)*) => {{
        let obj=$obj;
        let f:unsafe extern "system" fn(P $(,$t)*)->$ret=unsafe { std::mem::transmute(*(*(obj as *const *const usize)).add($slot)) };
        unsafe { f(obj $(,$arg)*) }
    }};
}

/// What the payload's canvas gives for a frame.
pub enum Frame {
    /// Nothing over the game.
    Hidden,
    /// The canvas given last time.
    Unchanged,
    /// A new canvas (`w` x `h` BGRA, straight alpha).
    Pixels(Vec<u8>),
}

/// `draw(w, h, fresh)`: the canvas for a `w` x `h` back buffer; `fresh` when the texture is new
/// (the canvas must be given again).
pub type Draw = fn(i32, i32, bool) -> Frame;

static DRAW: AtomicUsize = AtomicUsize::new(0);

pub fn set(draw: Draw) {
    DRAW.store(draw as usize, Ordering::Relaxed);
}

struct Texture {
    device: usize,
    size: (u32, u32),
    texture: usize,
    /// A canvas was uploaded to it.
    filled: bool,
}

static TEXTURE: Mutex<Option<Texture>> = Mutex::new(None);

fn release(p: P) {
    if !p.is_null() {
        com!(p, 2, fn() -> u32);
    }
}

/// Before the device's `Reset` (the texture is managed: kept, but the device may change).
pub fn reset() {
    if let Some(t) = TEXTURE.lock().unwrap().as_mut() {
        t.filled = false;
    }
}

#[repr(C)]
#[derive(Default)]
struct Desc {
    format: u32,
    kind: u32,
    usage: u32,
    pool: u32,
    size: u32,
    multi: u32,
    width: u32,
    height: u32,
}

fn upload(texture: P, w: u32, h: u32, bgra: &[u8]) -> bool {
    #[repr(C)]
    struct Locked {
        pitch: i32,
        bits: *mut u8,
    }
    let mut locked = Locked { pitch: 0, bits: std::ptr::null_mut() };
    if com!(texture, 16, fn(u32, *mut Locked, P, u32) -> i32, 0, &mut locked, std::ptr::null_mut(), 0) < 0 {
        return false;
    }
    let row = w as usize * 4;
    for y in 0..h as usize {
        if let Some(src) = bgra.get(y * row..(y + 1) * row) {
            unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), locked.bits.offset(y as isize * locked.pitch as isize), row) };
        }
    }
    com!(texture, 17, fn(u32) -> i32, 0);
    true
}

/// Draws the overlay into the back buffer (called before the game's `Present`).
pub fn draw(dev: P) {
    let f = DRAW.load(Ordering::Relaxed);
    if f == 0 {
        return;
    }
    let draw: Draw = unsafe { std::mem::transmute(f) };
    let mut back = std::ptr::null_mut();
    if com!(dev, 16, fn(u32, u32, *mut P) -> i32, 0, 0, &mut back) < 0 {
        return;
    }
    let mut d = Desc::default();
    com!(back, 8, fn(*mut Desc) -> i32, &mut d);
    let mut state = TEXTURE.lock().unwrap();
    if state.as_ref().is_some_and(|t| t.device != dev as usize || t.size != (d.width, d.height)) {
        release(state.take().unwrap().texture as P);
    }
    if state.is_none() {
        let mut texture = std::ptr::null_mut();
        // A8R8G8B8, managed
        if com!(dev, 20, fn(u32, u32, u32, u32, u32, u32, *mut P) -> i32, d.width, d.height, 1, 0, 21, 1, &mut texture) < 0 {
            release(back);
            return;
        }
        *state = Some(Texture { device: dev as usize, size: (d.width, d.height), texture: texture as usize, filled: false });
    }
    let t = state.as_mut().unwrap();
    match draw(d.width as i32, d.height as i32, !t.filled) {
        Frame::Hidden => {
            release(back);
            return;
        }
        Frame::Pixels(bgra) => t.filled = upload(t.texture as P, d.width, d.height, &bgra),
        Frame::Unchanged => {}
    }
    if !t.filled {
        release(back);
        return;
    }
    let mut block = 0;
    if com!(dev, 57, fn(u32, *mut u32) -> i32, 1, &mut block) < 0 {
        release(back);
        return;
    }
    let (mut target, mut depth) = (std::ptr::null_mut(), std::ptr::null_mut());
    com!(dev, 32, fn(*mut P) -> i32, &mut target);
    com!(dev, 33, fn(*mut P) -> i32, &mut depth);
    if com!(dev, 34, fn() -> i32) >= 0 {
        com!(dev, 31, fn(P, P) -> i32, back, std::ptr::null_mut());
        let viewport = [0, 0, d.width, d.height, 0f32.to_bits(), 1f32.to_bits()];
        com!(dev, 40, fn(*const u32) -> i32, viewport.as_ptr());
        // Z, alpha test, fog, lighting off; no culling; all channels written; alpha blending
        // (SRCALPHA, INVSRCALPHA)
        for (key, value) in [(7, 0), (14, 0), (15, 0), (28, 0), (137, 0), (22, 1), (168, 15), (27, 1), (19, 5), (20, 6), (171, 1)] {
            com!(dev, 50, fn(u32, u32) -> i32, key, value);
        }
        com!(dev, 76, fn(u32) -> i32, 0x104); // XYZRHW | TEX1
        com!(dev, 88, fn(u32) -> i32, 0);
        com!(dev, 61, fn(u32, P) -> i32, 0, t.texture as P);
        // the texture's colour and alpha as they are, clamped, point sampled (one texel a pixel)
        for (key, value) in [(1, 2), (2, 2), (4, 2), (5, 2), (13, 3), (14, 3), (16, 1), (17, 1), (18, 0), (11, 0), (24, 0)] {
            com!(dev, 63, fn(u32, u32, u32) -> i32, 0, key, value);
        }
        com!(dev, 63, fn(u32, u32, u32) -> i32, 1, 1, 1); // stage 1 disabled
        let (r, b) = (d.width as f32 - 0.5, d.height as f32 - 0.5);
        let v: [[f32; 6]; 4] = [
            [-0.5, -0.5, 0.0, 1.0, 0.0, 0.0],
            [r, -0.5, 0.0, 1.0, 1.0, 0.0],
            [-0.5, b, 0.0, 1.0, 0.0, 1.0],
            [r, b, 0.0, 1.0, 1.0, 1.0],
        ];
        com!(dev, 72, fn(u32, u32, *const f32, u32) -> i32, 5, 2, v.as_ptr().cast(), 24);
        com!(dev, 35, fn() -> i32);
        com!(dev, 31, fn(P, P) -> i32, target, depth);
    }
    com!(dev, 54, fn(u32) -> i32, block);
    com!(dev, 56, fn(u32) -> i32, block);
    release(target);
    release(depth);
    release(back);
}
