//! The `shader` chain for Direct3D 8 games. Direct3D 8's pixel shaders (ps.1.x) cannot run the
//! passes: at each `Present` the back buffer is copied to a system memory surface (`CopyRects`),
//! its pixels made BGRA and drawn through the Direct3D 11 chain (`shader_d3d11::present_pixels`,
//! a device of the payload's own) over the game's window. The game's own `Present` still runs
//! under it (its pacing). The copy waits for the GPU each frame: cheap for these games' 640x480
//! pictures (Chaos Breaker).
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::log;

type P = *mut c_void;

macro_rules! com {
    ($obj:expr, $slot:expr, fn($($t:ty),*) -> $ret:ty $(, $arg:expr)*) => {{
        let obj = $obj;
        let f: unsafe extern "system" fn(P $(, $t)*) -> $ret = unsafe { std::mem::transmute(*(*(obj as *const *const usize)).add($slot)) };
        unsafe { f(obj $(, $arg)*) }
    }};
}

const DEV_GET_BACK_BUFFER: usize = 16;
const DEV_CREATE_IMAGE_SURFACE: usize = 27;
const DEV_COPY_RECTS: usize = 28;
const SURF_GET_DESC: usize = 8;
const SURF_LOCK_RECT: usize = 9;
const SURF_UNLOCK_RECT: usize = 10;
const D3DLOCK_READONLY: u32 = 0x10;

fn release(p: P) {
    if !p.is_null() {
        com!(p, 2, fn() -> u32);
    }
}

/// D3DSURFACE_DESC (Direct3D 8)
#[repr(C)]
#[derive(Default)]
struct Desc {
    format: u32,
    kind: u32,
    usage: u32,
    pool: u32,
    size: u32,
    multisample: u32,
    width: u32,
    height: u32,
}

/// The system memory copy of the back buffer, for one device and size.
struct Copy {
    device: usize,
    size: (u32, u32, u32),
    surface: usize,
    pixels: Vec<u8>,
}

static COPY: Mutex<Option<Copy>> = Mutex::new(None);
static FAILED: AtomicBool = AtomicBool::new(false);

/// The copy released (before the device's `Reset`).
pub fn reset() {
    if let Some(c) = COPY.lock().unwrap().take() {
        release(c.surface as P);
    }
}

/// `row` of a back buffer of `format` as BGRA into `out` (false: a format not read).
fn to_bgra(format: u32, row: &[u8], out: &mut [u8]) -> bool {
    let px = out.chunks_exact_mut(4);
    match format {
        // A8R8G8B8, X8R8G8B8: B G R A in memory
        21 | 22 => {
            for (o, i) in px.zip(row.chunks_exact(4)) {
                o.copy_from_slice(&[i[0], i[1], i[2], 255]);
            }
        }
        // R8G8B8
        20 => {
            for (o, i) in px.zip(row.chunks_exact(3)) {
                o.copy_from_slice(&[i[0], i[1], i[2], 255]);
            }
        }
        // R5G6B5
        23 => {
            for (o, i) in px.zip(row.chunks_exact(2)) {
                let v = u16::from_le_bytes([i[0], i[1]]) as u32;
                let (r, g, b) = ((v >> 11) & 31, (v >> 5) & 63, v & 31);
                o.copy_from_slice(&[(b * 255 / 31) as u8, (g * 255 / 63) as u8, (r * 255 / 31) as u8, 255]);
            }
        }
        // X1R5G5B5, A1R5G5B5
        24 | 25 => {
            for (o, i) in px.zip(row.chunks_exact(2)) {
                let v = u16::from_le_bytes([i[0], i[1]]) as u32;
                let (r, g, b) = ((v >> 10) & 31, (v >> 5) & 31, v & 31);
                o.copy_from_slice(&[(b * 255 / 31) as u8, (g * 255 / 31) as u8, (r * 255 / 31) as u8, 255]);
            }
        }
        _ => return false,
    }
    true
}

fn bytes_per_pixel(format: u32) -> Option<usize> {
    match format {
        21 | 22 => Some(4),
        20 => Some(3),
        23..=25 => Some(2),
        _ => None,
    }
}

/// The device's picture drawn through the chain over `window` before the game's `Present`.
/// False: not drawn (the game's picture shown as before).
pub fn present(dev: P, window: P) -> bool {
    if !crate::shader::active() || FAILED.load(Ordering::Relaxed) || window.is_null() {
        return false;
    }
    let mut back: P = std::ptr::null_mut();
    if com!(dev, DEV_GET_BACK_BUFFER, fn(u32, u32, *mut P) -> i32, 0, 0, &mut back) < 0 || back.is_null() {
        return false;
    }
    let mut d = Desc::default();
    let ok = com!(back, SURF_GET_DESC, fn(*mut Desc) -> i32, &mut d) >= 0;
    let done = ok && copy_and_draw(dev, back, &d, window);
    release(back);
    done
}

fn copy_and_draw(dev: P, back: P, d: &Desc, window: P) -> bool {
    let Some(bpp) = bytes_per_pixel(d.format).filter(|_| d.multisample == 0) else {
        FAILED.store(true, Ordering::Relaxed);
        log!("shader: d3d8 back buffer format {} (multisample {}) not read: chain off", d.format, d.multisample);
        return false;
    };
    let mut guard = COPY.lock().unwrap();
    let size = (d.width, d.height, d.format);
    if guard.as_ref().is_some_and(|c| c.device != dev as usize || c.size != size) {
        release(guard.take().unwrap().surface as P);
    }
    if guard.is_none() {
        let mut surface: P = std::ptr::null_mut();
        let hr = com!(dev, DEV_CREATE_IMAGE_SURFACE, fn(u32, u32, u32, *mut P) -> i32, d.width, d.height, d.format, &mut surface);
        log!("shader: d3d8 {}x{} (format {}) copied for the chain: {hr:#x}", d.width, d.height, d.format);
        if hr < 0 || surface.is_null() {
            FAILED.store(true, Ordering::Relaxed);
            return false;
        }
        *guard = Some(Copy { device: dev as usize, size, surface: surface as usize, pixels: vec![0; (d.width * d.height * 4) as usize] });
    }
    let c = guard.as_mut().unwrap();
    let surface = c.surface as P;
    if com!(dev, DEV_COPY_RECTS, fn(P, *const u8, u32, P, *const u8) -> i32, back, std::ptr::null(), 0, surface, std::ptr::null()) < 0 {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| log!("shader: d3d8 CopyRects of the back buffer failed"));
        return false;
    }
    #[repr(C)]
    struct Locked {
        pitch: i32,
        bits: *const u8,
    }
    let mut locked = Locked { pitch: 0, bits: std::ptr::null() };
    if com!(surface, SURF_LOCK_RECT, fn(*mut Locked, *const i32, u32) -> i32, &mut locked, std::ptr::null(), D3DLOCK_READONLY) < 0 || locked.bits.is_null() {
        return false;
    }
    let (w, h) = (d.width as usize, d.height as usize);
    for y in 0..h {
        let row = unsafe { std::slice::from_raw_parts(locked.bits.offset(y as isize * locked.pitch as isize), w * bpp) };
        to_bgra(d.format, row, &mut c.pixels[y * w * 4..(y + 1) * w * 4]);
    }
    com!(surface, SURF_UNLOCK_RECT, fn() -> i32);
    crate::shader_d3d11::present_pixels(window, &c.pixels, d.width, d.height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_made_bgra() {
        let mut out = [0u8; 8];
        assert!(to_bgra(22, &[1, 2, 3, 0, 4, 5, 6, 0], &mut out));
        assert_eq!(out, [1, 2, 3, 255, 4, 5, 6, 255]);
        // R5G6B5: pure red, pure blue
        assert!(to_bgra(23, &[0x00, 0xF8, 0x1F, 0x00], &mut out));
        assert_eq!(out, [0, 0, 255, 255, 255, 0, 0, 255]);
        assert!(!to_bgra(50, &[0; 4], &mut out));
    }
}
