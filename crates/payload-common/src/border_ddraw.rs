//! The native Sinden frame of DirectDraw games presenting with a `Blt` of their back buffer to
//! the primary surface (Dream Hunting). With the frame the display mode is not changed and the
//! game's window is screen-sized (window.rs): the primary is the screen's size and the game's
//! `Blt` drew its mode's picture 1:1 in its top left corner, no frame. That `Blt` is drawn
//! instead into a primary-sized surface of ours holding the frame (drawn at its creation), the
//! back buffer scaled into the picture inside the frame (its aspect kept: [`picture`]), then
//! copied whole to the primary. `IDirectDrawSurface`'s `Blt` is hooked in its vtables (one per
//! interface version in Wine's ddraw.dll), found on a surface of a DirectDraw object of ours;
//! [`init`] goes before [`crate::crosshair::init_ddraw`] (whose `Blt` then calls this one).
//!
//! `WAL_DDRAW_SCALE=1` (set by the launcher on Windows when the game runs on Windows' own
//! DirectDraw: no d7vk, no dgVoodoo): the same without the frame. Windows' DirectDraw does not
//! scale and the display mode change is refused: Suggoi! Arcana Heart 2 and Dragon Dance drew
//! their 1280x720 / 640x480 picture in the top left corner of the screen. The picture is scaled
//! onto the whole primary instead (aspect kept, centered, black around). Windows' DirectDraw
//! changes the display mode itself (`SetDisplayMode`, not the game's `ChangeDisplaySettings`):
//! Arcana Heart 2 put the screen in 1024x768. The mode is emulated: `SetDisplayMode` changes
//! nothing and keeps the size, `GetDisplayMode` answers it, and before a `Flip` of the primary
//! the back buffer's corner of that size is scaled over the whole back buffer. A depth buffer
//! of the mode's size is made the screen's (Re-Volt: refused attached to the screen-sized back
//! buffer, the game quit).
//! `WAL_DDRAW_TRACE=1`: the first 40 `Blt` / `BltFast` / `Flip` calls logged (surfaces, sizes,
//! caps); `=<n>`: the first n.
//!
//! `WAL_DDRAW_MODE_EMULATION=0`: Windows changes the mode (Dragon Dance: after its mode change
//! its picture goes to a system memory surface of the mode's size that only a real mode change
//! shows: black otherwise).
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::log;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress, LoadLibraryA};
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};

type P = *mut c_void;
type Blt = unsafe extern "system" fn(P, *const [i32; 4], P, *const [i32; 4], u32, P) -> i32;

/// `IDirectDrawSurface` vtable slots.
const BLT: usize = 5;
const GET_CAPS: usize = 14;
const GET_SURFACE_DESC: usize = 22;
const GET_DD_INTERFACE: usize = 36;
const DDSCAPS_PRIMARYSURFACE: u32 = 0x200;
const DDBLT_COLORFILL: u32 = 0x400;
const DDBLT_WAIT: u32 = 0x100_0000;

/// `Blt` of each surface interface (1, 2, 3, 4, 7).
static ORIGINAL: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
/// IDirectDrawSurface, 2, 3, 4, 7.
const IIDS: [[u8; 16]; 5] = [
    guid(0x6c14_db81, 0xa733, 0x11ce, [0xa5, 0x21, 0x00, 0x20, 0xaf, 0x0b, 0xe5, 0x60]),
    guid(0x5780_5885, 0x6eec, 0x11cf, [0x94, 0x41, 0xa8, 0x23, 0x03, 0xc1, 0x0e, 0x27]),
    guid(0xda04_4e00, 0x69b2, 0x11d0, [0xa1, 0xd5, 0x00, 0xaa, 0x00, 0xb8, 0xdf, 0xbb]),
    guid(0x0b2b_8630, 0xad35, 0x11d0, [0x8e, 0xa6, 0x00, 0x60, 0x97, 0x97, 0xea, 0x5b]),
    guid(0x0667_5a80, 0x3b9b, 0x11d2, [0xb9, 0x2f, 0x00, 0x60, 0x97, 0x97, 0xea, 0x5b]),
];
const IID_IDIRECTDRAW7: [u8; 16] = guid(0x15e6_5ec0, 0x3b9c, 0x11d2, [0xb9, 0x2f, 0x00, 0x60, 0x97, 0x97, 0xea, 0x5b]);

const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
    let (a, b, c) = (a.to_le_bytes(), b.to_le_bytes(), c.to_le_bytes());
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]
}

macro_rules! com {
    ($obj:expr, $slot:expr, fn($($t:ty),*) -> $ret:ty $(, $arg:expr)*) => {{
        let obj = $obj;
        let f: unsafe extern "system" fn(P $(, $t)*) -> $ret = unsafe { std::mem::transmute(*(*(obj as *const *const usize)).add($slot)) };
        unsafe { f(obj $(, $arg)*) }
    }};
}

/// The surface of ours the picture is composed in.
struct Composed {
    /// Its interface of the game's version (`Blt` to the primary takes the same).
    surface: usize,
    version: usize,
    /// The primary's size.
    size: (u32, u32),
}

unsafe impl Send for Composed {}

static COMPOSED: Mutex<Option<Composed>> = Mutex::new(None);

/// `WAL_DDRAW_SCALE=1`: the picture scaled onto the primary without the frame.
static SCALE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Where the `sw` x `sh` picture goes on the `w` x `h` primary: in the frame, else (scaling)
/// the largest centered rectangle of its aspect (the whole primary within 1%). `None`: the
/// game's own copy.
fn place(w: u32, h: u32, sw: u32, sh: u32) -> Option<[i32; 4]> {
    if let Some(rect) = picture(w, h, sw, sh) {
        return Some(rect);
    }
    if !SCALE.load(Ordering::Relaxed) || (sw, sh) == (w, h) {
        return None;
    }
    let (w64, h64, sw64, sh64) = (w as i64, h as i64, sw as i64, sh as i64);
    let (pw, ph) = if (sw64 * h64 - sh64 * w64).abs() * 100 <= sh64 * w64 {
        (w64, h64)
    } else if w64 * sh64 > h64 * sw64 {
        (h64 * sw64 / sh64, h64)
    } else {
        (w64, w64 * sh64 / sw64)
    };
    let (x, y) = (((w64 - pw) / 2) as i32, ((h64 - ph) / 2) as i32);
    Some([x, y, x + pw as i32, y + ph as i32])
}

/// The picture's rectangle (left, top, right, bottom) of a `aw`:`ah` source on a `w` x `h`
/// screen with the frame: the largest centered one in the frame's opening. `None` without the
/// frame.
pub fn picture(w: u32, h: u32, aw: u32, ah: u32) -> Option<[i32; 4]> {
    let ([l, t, r, b], ..) = crate::border::geometry(w, h)?;
    let (iw, ih) = ((r - l) as i64, (b - t) as i64);
    let (aw, ah) = (aw.max(1) as i64, ah.max(1) as i64);
    let (pw, ph) = if iw * ah > ih * aw { (ih * aw / ah, ih) } else { (iw, iw * ah / aw) };
    let (x, y) = (l + ((iw - pw) / 2) as i32, t + ((ih - ph) / 2) as i32);
    Some([x, y, x + pw as i32, y + ph as i32])
}

/// An 8-bit channel at `mask`'s bits.
fn channel(c: u32, mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let max = mask >> mask.trailing_zeros();
    ((c * max + 127) / 255) << mask.trailing_zeros() & mask
}

/// A color fill of `rect` of `surface` (interface version `v`).
unsafe fn fill(surface: P, v: usize, rect: Option<[i32; 4]>, color: u32) -> i32 {
    // DDBLTFX (100 bytes): dwFillColor at 80
    let mut fx = [0u32; 25];
    fx[0] = 100;
    fx[20] = color;
    let original: Blt = unsafe { std::mem::transmute(ORIGINAL[v].load(Ordering::Relaxed)) };
    let rect = rect.filter(|r| r[2] > r[0] && r[3] > r[1]);
    unsafe { original(surface, rect.as_ref().map_or(std::ptr::null(), |r| r), std::ptr::null_mut(), std::ptr::null(), DDBLT_COLORFILL | DDBLT_WAIT, fx.as_mut_ptr().cast()) }
}

/// A surface of `primary`'s DirectDraw object, its size and pixel format (`desc`: its
/// DDSURFACEDESC(2)), with the frame drawn: its interface of version `v`.
unsafe fn compose_surface(primary: P, v: usize, desc: &[u32; 31]) -> Option<usize> {
    let (w, h) = (desc[3], desc[2]);
    let mut surface7: P = std::ptr::null_mut();
    if com!(primary, 0, fn(*const [u8; 16], *mut P) -> i32, &IIDS[4], &mut surface7) < 0 || surface7.is_null() {
        return None;
    }
    let mut unknown: P = std::ptr::null_mut();
    let hr = com!(surface7, GET_DD_INTERFACE, fn(*mut P) -> i32, &mut unknown);
    com!(surface7, 2, fn() -> u32);
    if hr < 0 || unknown.is_null() {
        return None;
    }
    let mut dd7: P = std::ptr::null_mut();
    let hr = com!(unknown, 0, fn(*const [u8; 16], *mut P) -> i32, &IID_IDIRECTDRAW7, &mut dd7);
    com!(unknown, 2, fn() -> u32);
    if hr < 0 || dd7.is_null() {
        return None;
    }
    // DDSURFACEDESC2: DDSD_CAPS | DDSD_HEIGHT | DDSD_WIDTH | DDSD_PIXELFORMAT, the primary's
    // pixel format (72, 32 bytes), DDSCAPS_OFFSCREENPLAIN | DDSCAPS_VIDEOMEMORY
    let mut new = [0u32; 31];
    new[0] = 124;
    new[1] = 0x1 | 0x2 | 0x4 | 0x1000;
    new[2] = h;
    new[3] = w;
    new[18..26].copy_from_slice(&desc[18..26]);
    new[26] = 0x40 | 0x4000;
    let mut created: P = std::ptr::null_mut();
    let hr = com!(dd7, 6, fn(*mut [u32; 31], *mut P, P) -> i32, &mut new, &mut created, std::ptr::null_mut());
    com!(dd7, 2, fn() -> u32);
    if hr < 0 || created.is_null() {
        log!("sinden: no {w}x{h} DirectDraw surface ({hr:#x}), no frame");
        return None;
    }
    let mut surface: P = std::ptr::null_mut();
    let hr = com!(created, 0, fn(*const [u8; 16], *mut P) -> i32, &IIDS[v], &mut surface);
    com!(created, 2, fn() -> u32);
    if hr < 0 || surface.is_null() {
        return None;
    }
    // black, then the colored ring (its black outline left)
    let Some((_, bx, by, rgb)) = crate::border::geometry(w, h) else {
        if SCALE.load(Ordering::Relaxed) {
            unsafe { fill(surface, v, None, 0) };
            return Some(surface as usize);
        }
        com!(surface, 2, fn() -> u32);
        return None;
    };
    let (ox, oy) = crate::border::outline(w, h);
    let color = channel(rgb >> 16 & 0xff, desc[22]) | channel(rgb >> 8 & 0xff, desc[23]) | channel(rgb & 0xff, desc[24]);
    unsafe { fill(surface, v, None, 0) };
    for strip in crate::border::strips(w as i32, h as i32, bx, by, ox, oy) {
        unsafe { fill(surface, v, Some(strip), color) };
    }
    Some(surface as usize)
}

/// The back buffer `src` (`src_rect`) about to be copied to `dst_rect` of the primary `dst`:
/// composed with the frame and copied to the primary instead, the result (`None`: not done).
unsafe fn present(dst: P, src: P, src_rect: *const [i32; 4], v: usize) -> Option<i32> {
    unsafe { present_to(dst, src, src_rect, v, dst) }
}

/// [`present`], the composed picture copied to `target` (the primary, or its back buffer).
unsafe fn present_to(dst: P, src: P, src_rect: *const [i32; 4], v: usize, target: P) -> Option<i32> {
    let mut caps = [0u32; 4];
    if com!(dst, GET_CAPS, fn(*mut [u32; 4]) -> i32, &mut caps) < 0 || caps[0] & DDSCAPS_PRIMARYSURFACE == 0 {
        return None;
    }
    // DDSURFACEDESC (108 bytes), DDSURFACEDESC2 (124) for the interfaces 4 and 7: height 8,
    // width 12, pixel format 72 (red / green / blue masks 88 / 92 / 96)
    let mut desc = [0u32; 31];
    desc[0] = if v >= 3 { 124 } else { 108 };
    if com!(dst, GET_SURFACE_DESC, fn(*mut [u32; 31]) -> i32, &mut desc) < 0 {
        return None;
    }
    let (w, h) = (desc[3], desc[2]);
    let source = if src_rect.is_null() {
        let mut s = [0u32; 31];
        s[0] = desc[0];
        if com!(src, GET_SURFACE_DESC, fn(*mut [u32; 31]) -> i32, &mut s) < 0 {
            return None;
        }
        [0, 0, s[3] as i32, s[2] as i32]
    } else {
        unsafe { *src_rect }
    };
    let (sw, sh) = ((source[2] - source[0]).max(1) as u32, (source[3] - source[1]).max(1) as u32);
    let rect = place(w, h, sw, sh)?;
    let mut guard = COMPOSED.lock().unwrap();
    if guard.as_ref().is_some_and(|c| c.size != (w, h) || c.version != v) {
        let old = guard.take().unwrap();
        com!(old.surface as P, 2, fn() -> u32);
    }
    if guard.is_none() {
        let surface = unsafe { compose_surface(dst, v, &desc) }?;
        let [l, t, r, b] = rect;
        let place = if crate::border::config().is_some() { "in the frame of" } else { "on" };
        log!("ddraw: {sw}x{sh} picture scaled to {}x{} at {l},{t} {place} the {w}x{h} primary", r - l, b - t);
        *guard = Some(Composed { surface, version: v, size: (w, h) });
    }
    let composed = guard.as_ref()?.surface as P;
    let original: Blt = unsafe { std::mem::transmute(ORIGINAL[v].load(Ordering::Relaxed)) };
    let hr = unsafe { original(composed, &rect, src, &source, DDBLT_WAIT, std::ptr::null_mut()) };
    if hr < 0 {
        // lost (a mode or device change): made again
        let old = guard.take().unwrap();
        com!(old.surface as P, 2, fn() -> u32);
        return None;
    }
    Some(unsafe { original(target, std::ptr::null(), composed, std::ptr::null(), DDBLT_WAIT, std::ptr::null_mut()) })
}

/// The first calls logged (`WAL_DDRAW_TRACE=1`: 40, `=<n>`: n).
fn trace(what: &str, v: usize, dst: P, rect: *const [i32; 4], src: P, flags: u32) {
    static LEFT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
    if LEFT.load(Ordering::Relaxed) == -1 {
        // "1": 40 calls, a larger number: that many
        let n = std::env::var("WAL_DDRAW_TRACE").ok().and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0);
        LEFT.store(if n == 1 { 40 } else { n.max(0) }, Ordering::Relaxed);
    }
    if LEFT.load(Ordering::Relaxed) <= 0 {
        return;
    }
    LEFT.fetch_sub(1, Ordering::Relaxed);
    let mut caps = [0u32; 4];
    com!(dst, GET_CAPS, fn(*mut [u32; 4]) -> i32, &mut caps);
    let rect = if rect.is_null() { None } else { Some(unsafe { *rect }) };
    let size = |s: P| {
        if s.is_null() {
            return (0, 0);
        }
        let mut d = [0u32; 31];
        d[0] = if v >= 3 { 124 } else { 108 };
        com!(s, GET_SURFACE_DESC, fn(*mut [u32; 31]) -> i32, &mut d);
        (d[3], d[2])
    };
    log!("ddraw: {what} v{v} dst {dst:?} {:?} caps {:#x} rect {rect:?} src {src:?} {:?} flags {flags:#x}", size(dst), caps[0], size(src));
}

unsafe extern "system" fn blt<const V: usize>(dst: P, dst_rect: *const [i32; 4], src: P, src_rect: *const [i32; 4], flags: u32, fx: P) -> i32 {
    trace("Blt", V, dst, dst_rect, src, flags);
    if !src.is_null() && src != dst && flags & DDBLT_COLORFILL == 0 && !other_api() {
        if let Some(hr) = unsafe { present(dst, src, src_rect, V) } {
            return hr;
        }
    }
    let original: Blt = unsafe { std::mem::transmute(ORIGINAL[V].load(Ordering::Relaxed)) };
    let dst_rect = unsafe { clamped(dst, dst_rect, src, src_rect, V) };
    unsafe { original(dst, dst_rect, src, src_rect, flags, fx) }
}

/// The game draws with Direct3D or OpenGL (loaded at run time: the launcher saw only DirectDraw
/// in its executable's imports): DirectDraw's pictures are not its own, left alone without the
/// frame. Half-Life 2: Survivor (Source engine, `shaderapidx9.dll`): its attract movies'
/// DirectShow renderer (VMR-7, `quartz.dll`) copies them to the primary within its window,
/// that copy scaled onto the whole screen was never seen.
fn other_api() -> bool {
    use std::sync::atomic::AtomicBool;
    static SEEN: AtomicBool = AtomicBool::new(false);
    if crate::border::config().is_some() {
        return false;
    }
    if SEEN.load(Ordering::Relaxed) {
        return true;
    }
    let loaded = [c"d3d8.dll", c"d3d9.dll", c"d3d11.dll", c"opengl32.dll"].iter().find(|d| !unsafe { GetModuleHandleA(d.as_ptr().cast()) }.is_null());
    if let Some(d) = loaded {
        SEEN.store(true, Ordering::Relaxed);
        log!("ddraw: {} loaded, the game draws with it: DirectDraw's pictures not scaled", d.to_string_lossy());
    }
    loaded.is_some()
}

/// With the mode emulated, a copy to the window's (screen sized) rectangle of a smaller surface
/// (of the mode's size (Dragon Dance's system memory surface after
/// its mode change: the copy failed, a black screen)): to the whole surface.
unsafe fn clamped(dst: P, dst_rect: *const [i32; 4], src: P, src_rect: *const [i32; 4], v: usize) -> *const [i32; 4] {
    let _ = src_rect;
    if dst_rect.is_null() || src.is_null() || MODE.lock().unwrap().is_none() {
        return dst_rect;
    }
    let size = |s: P| {
        let mut d = [0u32; 31];
        d[0] = if v >= 3 { 124 } else { 108 };
        (com!(s, GET_SURFACE_DESC, fn(*mut [u32; 31]) -> i32, &mut d) >= 0).then_some((d[3] as i32, d[2] as i32))
    };
    let r = unsafe { *dst_rect };
    match (size(dst), size(src)) {
        (Some(d), Some(s)) if r[0] <= 0 && r[1] <= 0 && (r[2] > d.0 || r[3] > d.1) => {
            static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, Ordering::Relaxed) {
                log!("ddraw: {}x{} copy to {r:?} made to the whole {}x{} surface", s.0, s.1, d.0, d.1);
            }
            std::ptr::null()
        }
        _ => dst_rect,
    }
}

/// The display mode the game set (emulated: `WAL_DDRAW_SCALE`).
static MODE: Mutex<Option<(u32, u32)>> = Mutex::new(None);
/// `IDirectDraw` slots: GetDisplayMode, SetDisplayMode; `IDirectDrawSurface`: Flip, GetAttachedSurface.
const DD_GET_DISPLAY_MODE: usize = 12;
const DD_SET_DISPLAY_MODE: usize = 21;
const FLIP: usize = 11;
const GET_ATTACHED_SURFACE: usize = 12;
const DDSCAPS_BACKBUFFER: u32 = 0x4;
/// IDirectDraw2, 4, 7 (IDirectDraw's is the object DirectDrawCreate gives).
const DD_IIDS: [[u8; 16]; 3] = [
    guid(0xb3a6_f3e0, 0x2b43, 0x11cf, [0xa2, 0xde, 0x00, 0xaa, 0x00, 0xb9, 0x33, 0x56]),
    guid(0x9c59_509a, 0x39bd, 0x11d1, [0x8c, 0x4a, 0x00, 0xc0, 0x4f, 0xd9, 0x30, 0xc5]),
    IID_IDIRECTDRAW7,
];
/// Originals: GetDisplayMode / SetDisplayMode of IDirectDraw, 2, 4, 7; Flip of each surface version.
static ORIG_GET_MODE: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
static ORIG_SET_MODE: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
static ORIG_FLIP: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];

fn keep_mode(w: u32, h: u32, bpp: u32) -> i32 {
    let mut mode = MODE.lock().unwrap();
    if *mode != Some((w, h)) {
        log!("ddraw: display mode {w}x{h} {bpp} bits emulated (not changed)");
    }
    *mode = Some((w, h));
    0
}

unsafe extern "system" fn set_mode1(_dd: P, w: u32, h: u32, bpp: u32) -> i32 {
    keep_mode(w, h, bpp)
}

unsafe extern "system" fn set_mode(_dd: P, w: u32, h: u32, bpp: u32, _refresh: u32, _flags: u32) -> i32 {
    keep_mode(w, h, bpp)
}

/// The mode's size in the DDSURFACEDESC(2) GetDisplayMode filled (height 8, width 12).
unsafe extern "system" fn get_mode<const V: usize>(dd: P, desc: *mut u32) -> i32 {
    let original: unsafe extern "system" fn(P, *mut u32) -> i32 = unsafe { std::mem::transmute(ORIG_GET_MODE[V].load(Ordering::Relaxed)) };
    let hr = unsafe { original(dd, desc) };
    if hr >= 0 && !desc.is_null() && let Some((w, h)) = *MODE.lock().unwrap() {
        unsafe {
            *desc.add(2) = h;
            *desc.add(3) = w;
        }
    }
    hr
}

static ORIG_CREATE_SURFACE: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
const DD_CREATE_SURFACE: usize = 6;
const DDSCAPS_ZBUFFER: u32 = 0x20000;

/// A depth buffer of the emulated mode's size made the screen's: the primary's flip chain is the
/// screen's size (the mode kept), and a depth buffer of another size is not attached to its back
/// buffer (Re-Volt quit at its start, its 640x480 one refused); the game draws in the corner
/// (its viewport) and the corner is scaled at the flip ([`flip`]). DDSURFACEDESC(2): height 2,
/// width 3, caps 26.
unsafe extern "system" fn create_surface<const V: usize>(dd: P, desc: *mut u32, out: *mut P, outer: P) -> i32 {
    let mode = *MODE.lock().unwrap();
    if !desc.is_null() && let Some((w, h)) = mode {
        unsafe {
            if *desc.add(26) & DDSCAPS_ZBUFFER != 0 && *desc.add(1) & 0x6 == 0x6 && (*desc.add(3), *desc.add(2)) == (w, h) {
                use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
                let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN) as u32, GetSystemMetrics(SM_CYSCREEN) as u32);
                if sw >= w && sh >= h && (sw, sh) != (w, h) {
                    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                    if !LOGGED.swap(true, Ordering::Relaxed) {
                        log!("ddraw: {w}x{h} depth buffer made {sw}x{sh} (the back buffer's size)");
                    }
                    *desc.add(3) = sw;
                    *desc.add(2) = sh;
                }
            }
        }
    }
    let original: unsafe extern "system" fn(P, *mut u32, *mut P, P) -> i32 = unsafe { std::mem::transmute(ORIG_CREATE_SURFACE[V].load(Ordering::Relaxed)) };
    unsafe { original(dd, desc, out, outer) }
}

/// Before a flip of the primary: its back buffer's mode-sized corner scaled over it.
unsafe extern "system" fn flip<const V: usize>(primary: P, target: P, flags: u32) -> i32 {
    trace("Flip", V, primary, std::ptr::null(), target, flags);
    // (the lock not held while scaling: its surfaces' CreateSurface takes it, [`create_surface`])
    let mode = *MODE.lock().unwrap();
    if let Some((w, h)) = mode {
        // DDSCAPS (interfaces 1-3), DDSCAPS2 (4, 7)
        let caps = [DDSCAPS_BACKBUFFER, 0, 0, 0];
        let mut back: P = std::ptr::null_mut();
        if com!(primary, GET_ATTACHED_SURFACE, fn(*const [u32; 4], *mut P) -> i32, &caps, &mut back) >= 0 && !back.is_null() {
            let rect = [0, 0, w as i32, h as i32];
            unsafe { present_to(primary, back, &rect, V, back) };
            com!(back, 2, fn() -> u32);
        }
    }
    let original: unsafe extern "system" fn(P, P, u32) -> i32 = unsafe { std::mem::transmute(ORIG_FLIP[V].load(Ordering::Relaxed)) };
    unsafe { original(primary, target, flags) }
}

static ORIG_BLT_FAST: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
const BLT_FAST: usize = 7;

unsafe extern "system" fn blt_fast<const V: usize>(dst: P, _x: u32, _y: u32, src: P, src_rect: *const [i32; 4], flags: u32) -> i32 {
    trace("BltFast", V, dst, src_rect, src, flags);
    let original: unsafe extern "system" fn(P, u32, u32, P, *const [i32; 4], u32) -> i32 = unsafe { std::mem::transmute(ORIG_BLT_FAST[V].load(Ordering::Relaxed)) };
    unsafe { original(dst, _x, _y, src, src_rect, flags) }
}

/// `IDirectDraw*::EnumDisplayModes`.
const DD_ENUM_DISPLAY_MODES: usize = 8;
static ORIG_ENUM_MODES: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
type EnumModesCallback = unsafe extern "system" fn(*mut u8, P) -> i32;

/// A display mode of an enumeration: width, height, bits per pixel (DDSURFACEDESC(2): height 8,
/// width 12, the pixel format's bit count 84).
fn mode_of(desc: &[u8]) -> (u32, u32, u32) {
    let at = |o: usize| u32::from_le_bytes(desc[o..o + 4].try_into().unwrap());
    (at(12), at(8), at(84))
}

/// The 16-bit (RGB 565) copies to add after `modes`: one per 32-bit mode without a 16-bit one
/// (native Windows' DirectDraw lists none: Burning Striker's "800x600x16 not supported").
fn sixteen_bit_copies(modes: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let listed: Vec<(u32, u32, u32)> = modes.iter().map(|d| mode_of(d)).collect();
    let mut out: Vec<Vec<u8>> = Vec::new();
    for d in modes {
        let (w, h, bpp) = mode_of(d);
        if bpp != 32 || listed.contains(&(w, h, 16)) || out.iter().any(|c| mode_of(c) == (w, h, 16)) {
            continue;
        }
        let mut c = d.clone();
        let put = |c: &mut Vec<u8>, o: usize, v: u32| c[o..o + 4].copy_from_slice(&v.to_le_bytes());
        put(&mut c, 16, w * 2); // lPitch
        put(&mut c, 84, 16);
        put(&mut c, 88, 0xF800);
        put(&mut c, 92, 0x07E0);
        put(&mut c, 96, 0x001F);
        put(&mut c, 100, 0);
        out.push(c);
    }
    out
}

#[cfg(test)]
mod sixteen_bit_tests {
    fn mode(w: u32, h: u32, bpp: u32) -> Vec<u8> {
        let mut d = vec![0u8; 124];
        d[8..12].copy_from_slice(&h.to_le_bytes());
        d[12..16].copy_from_slice(&w.to_le_bytes());
        d[84..88].copy_from_slice(&bpp.to_le_bytes());
        d
    }

    #[test]
    fn copies_of_32_bit_modes_only() {
        let modes = vec![mode(800, 600, 32), mode(640, 480, 32), mode(640, 480, 16), mode(1024, 768, 8)];
        let copies = super::sixteen_bit_copies(&modes);
        assert_eq!(copies.len(), 1);
        assert_eq!(super::mode_of(&copies[0]), (800, 600, 16));
        assert_eq!(u32::from_le_bytes(copies[0][16..20].try_into().unwrap()), 1600);
    }
}

struct Collected {
    size: usize,
    modes: Vec<Vec<u8>>,
}

unsafe extern "system" fn collect_mode(desc: *mut u8, ctx: P) -> i32 {
    let c = unsafe { &mut *(ctx as *mut Collected) };
    if !desc.is_null() {
        c.modes.push(unsafe { std::slice::from_raw_parts(desc, c.size) }.to_vec());
    }
    1 // DDENUMRET_OK
}

/// The system's modes, then the 16-bit copies, given to the game's callback.
unsafe extern "system" fn enum_modes<const V: usize>(dd: P, flags: u32, filter: *mut u8, ctx: P, callback: Option<EnumModesCallback>) -> i32 {
    let original: unsafe extern "system" fn(P, u32, *mut u8, P, Option<EnumModesCallback>) -> i32 =
        unsafe { std::mem::transmute(ORIG_ENUM_MODES[V].load(Ordering::Relaxed)) };
    let Some(callback) = callback else {
        return unsafe { original(dd, flags, filter, ctx, None) };
    };
    // DDSURFACEDESC (IDirectDraw, 2) or DDSURFACEDESC2 (4, 7)
    let mut collected = Collected { size: if V >= 2 { 124 } else { 108 }, modes: Vec::new() };
    let hr = unsafe { original(dd, flags, filter, &mut collected as *mut Collected as P, Some(collect_mode)) };
    if hr < 0 {
        return hr;
    }
    let copies = sixteen_bit_copies(&collected.modes);
    if !copies.is_empty() {
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            log!("ddraw: {} 16-bit copies of the display modes listed", copies.len());
        }
    }
    for mut d in collected.modes.into_iter().chain(copies) {
        if unsafe { callback(d.as_mut_ptr(), ctx) } == 0 {
            break; // DDENUMRET_CANCEL
        }
    }
    hr
}

/// The mode emulation's methods hooked in the vtables of `dd` (IDirectDraw) and `surface`.
#[allow(unused_unsafe)]
unsafe fn emulate_mode(dd: P, surface: P) {
    unsafe {
        patch_slot(dd, DD_ENUM_DISPLAY_MODES, enum_modes::<0> as *const () as usize, &ORIG_ENUM_MODES[0]);
        patch_slot(dd, DD_SET_DISPLAY_MODE, set_mode1 as *const () as usize, &ORIG_SET_MODE[0]);
        patch_slot(dd, DD_GET_DISPLAY_MODE, get_mode::<0> as *const () as usize, &ORIG_GET_MODE[0]);
        patch_slot(dd, DD_CREATE_SURFACE, create_surface::<0> as *const () as usize, &ORIG_CREATE_SURFACE[0]);
        let gets = [get_mode::<1> as *const () as usize, get_mode::<2> as *const () as usize, get_mode::<3> as *const () as usize];
        let creates = [create_surface::<1> as *const () as usize, create_surface::<2> as *const () as usize, create_surface::<3> as *const () as usize];
        for (i, iid) in DD_IIDS.iter().enumerate() {
            let mut other: P = std::ptr::null_mut();
            if com!(dd, 0, fn(*const [u8; 16], *mut P) -> i32, iid, &mut other) >= 0 && !other.is_null() {
                let enums = [enum_modes::<1> as *const () as usize, enum_modes::<2> as *const () as usize, enum_modes::<3> as *const () as usize];
                patch_slot(other, DD_ENUM_DISPLAY_MODES, enums[i], &ORIG_ENUM_MODES[i + 1]);
                patch_slot(other, DD_SET_DISPLAY_MODE, set_mode as *const () as usize, &ORIG_SET_MODE[i + 1]);
                patch_slot(other, DD_GET_DISPLAY_MODE, gets[i], &ORIG_GET_MODE[i + 1]);
                patch_slot(other, DD_CREATE_SURFACE, creates[i], &ORIG_CREATE_SURFACE[i + 1]);
                com!(other, 2, fn() -> u32);
            }
        }
        let flips: [usize; 5] = [flip::<0> as *const () as usize, flip::<1> as *const () as usize, flip::<2> as *const () as usize, flip::<3> as *const () as usize, flip::<4> as *const () as usize];
        let fasts: [usize; 5] = [blt_fast::<0> as *const () as usize, blt_fast::<1> as *const () as usize, blt_fast::<2> as *const () as usize, blt_fast::<3> as *const () as usize, blt_fast::<4> as *const () as usize];
        let tracing = std::env::var("WAL_DDRAW_TRACE").is_ok_and(|v| v.trim() == "1");
        patch_slot(surface, FLIP, flips[0], &ORIG_FLIP[0]);
        if tracing {
            patch_slot(surface, BLT_FAST, fasts[0], &ORIG_BLT_FAST[0]);
        }
        for (i, iid) in IIDS.iter().enumerate().skip(1) {
            let mut other: P = std::ptr::null_mut();
            if com!(surface, 0, fn(*const [u8; 16], *mut P) -> i32, iid, &mut other) >= 0 && !other.is_null() {
                if tracing {
                    patch_slot(other, BLT_FAST, fasts[i], &ORIG_BLT_FAST[i]);
                }
                patch_slot(other, FLIP, flips[i], &ORIG_FLIP[i]);
                com!(other, 2, fn() -> u32);
            }
        }
    }
}

/// `Blt` replaced in `surface`'s vtable by `f`.
unsafe fn patch(surface: P, f: usize, original: &AtomicUsize) {
    unsafe { patch_slot(surface, BLT, f, original) }
}

/// Method `slot` replaced in `obj`'s vtable by `f`.
unsafe fn patch_slot(obj: P, slot: usize, f: usize, original: &AtomicUsize) {
    unsafe {
        let slot = (*(obj as *const *mut usize)).add(slot);
        let mut old = 0;
        VirtualProtect(slot as *const _, 4, PAGE_EXECUTE_READWRITE, &mut old);
        if *slot != f {
            original.store(*slot, Ordering::Relaxed);
            *slot = f;
        }
        VirtualProtect(slot as *const _, 4, old, &mut old);
    }
}

/// The frame of a DirectDraw game presenting with a `Blt` to its primary surface, when the
/// frame is on (or `WAL_DDRAW_SCALE`). Whether it is drawn (once: later calls answer the same).
pub fn init() -> bool {
    static DONE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DONE.get_or_init(hook)
}

#[allow(unused_unsafe)]
fn hook() -> bool {
    SCALE.store(std::env::var("WAL_DDRAW_SCALE").is_ok_and(|v| v.trim() == "1"), Ordering::Relaxed);
    if crate::border::config().is_none() && !SCALE.load(Ordering::Relaxed) {
        return false;
    }
    unsafe {
        let mut module = GetModuleHandleA(c"ddraw.dll".as_ptr().cast());
        if module.is_null() {
            module = LoadLibraryA(c"ddraw.dll".as_ptr().cast());
        }
        let Some(create) = GetProcAddress(module, c"DirectDrawCreate".as_ptr().cast()) else {
            log!("sinden: no DirectDrawCreate, no frame");
            return false;
        };
        let create: unsafe extern "system" fn(P, *mut P, P) -> i32 = std::mem::transmute(create);
        let mut dd: P = std::ptr::null_mut();
        if create(std::ptr::null_mut(), &mut dd, std::ptr::null_mut()) < 0 || dd.is_null() {
            log!("sinden: DirectDrawCreate failed, no frame");
            return false;
        }
        // SetCooperativeLevel(NULL, DDSCL_NORMAL), CreateSurface (an 8x8 offscreen surface)
        com!(dd, 20, fn(P, u32) -> i32, std::ptr::null_mut(), 0x8);
        let mut desc = [0u32; 27];
        desc[0] = 108;
        desc[1] = 0x1 | 0x2 | 0x4; // DDSD_CAPS | DDSD_HEIGHT | DDSD_WIDTH
        desc[2] = 8;
        desc[3] = 8;
        desc[26] = 0x40 | 0x800; // DDSCAPS_OFFSCREENPLAIN | DDSCAPS_SYSTEMMEMORY
        let mut surface: P = std::ptr::null_mut();
        let hr = com!(dd, 6, fn(*mut [u32; 27], *mut P, P) -> i32, &mut desc, &mut surface, std::ptr::null_mut());
        if hr < 0 || surface.is_null() {
            log!("sinden: no DirectDraw surface ({hr:#x}), no frame");
            com!(dd, 2, fn() -> u32);
            return false;
        }
        let blts: [usize; 5] = [blt::<0> as *const () as usize, blt::<1> as *const () as usize, blt::<2> as *const () as usize, blt::<3> as *const () as usize, blt::<4> as *const () as usize];
        patch(surface, blts[0], &ORIGINAL[0]);
        for (i, iid) in IIDS.iter().enumerate().skip(1) {
            let mut other: P = std::ptr::null_mut();
            if com!(surface, 0, fn(*const [u8; 16], *mut P) -> i32, iid, &mut other) >= 0 && !other.is_null() {
                patch(other, blts[i], &ORIGINAL[i]);
                com!(other, 2, fn() -> u32);
            }
        }
        let emulation = !std::env::var("WAL_DDRAW_MODE_EMULATION").is_ok_and(|v| v.trim() == "0");
        if SCALE.load(Ordering::Relaxed) && crate::border::config().is_none() && emulation {
            emulate_mode(dd, surface);
        }
        com!(surface, 2, fn() -> u32);
        com!(dd, 2, fn() -> u32);
    }
    if crate::border::config().is_some() {
        log!("sinden: frame drawn around the DirectDraw primary surface's picture");
    } else if SCALE.load(Ordering::Relaxed) {
        log!("ddraw: pictures copied to the primary surface scaled onto it");
    }
    true
}
