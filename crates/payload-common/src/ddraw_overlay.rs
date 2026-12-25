//! `WAL_DDRAW_OVERLAY=1`: a DirectDraw YUY2 overlay emulated, for CRI Sofdec movie players
//! showing their movies on a flipping YUY2 overlay of the primary surface over a Direct3D 8
//! game (King of Fighters Maximum Impact Regulation A's intro). Windows' DirectDraw has no
//! overlays on today's graphics drivers (the game hung at its intro movie; dgVoodoo2 has none
//! either); Wine's had none, GE-Proton's emulation drew it with a second wined3d swap chain on
//! the game's window (hangs, wined3d needed for d3d8: no DXVK).
//!
//! The game's `DirectDrawCreateEx` object answers one overlay with YUY2 in its capabilities
//! (`GetCaps`, `GetFourCCCodes`); its `CreateSurface` of an overlay gives a flip chain of
//! surfaces of ours in memory (Sofdec writes its frames into the back buffer: `Lock`, `Unlock`,
//! `Flip`); `UpdateOverlay` shows or hides it. The visible frame is drawn:
//! * over the game's Direct3D 8 back buffer before each `Present` (`overlay_d3d8`), at the
//!   overlay's destination rectangle in the back buffer's coordinates (the game's display mode,
//!   not changed): the payload's own scaling then puts it on the screen. Under Wine the game
//!   presents all along its movie;
//! * when the game has presented nothing for a second ([`WINDOW_AFTER_MS`]), at each `Flip`, by
//!   GDI into a borderless topmost window of ours over the game's window (its
//!   mode's picture fitted in it, black around): drawn into the game's own window, the frames
//!   lost to its Direct3D swap chain in Windows' composition (a frame now and then).

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};

use crate::log;
use crate::overlay_d3d8::Frame;

type P = *mut c_void;

const DD_OK: i32 = 0;
const E_NOINTERFACE: i32 = 0x8000_4002_u32 as i32;
/// `DDERR_UNSUPPORTED` (= `E_NOTIMPL`).
const DDERR_UNSUPPORTED: i32 = 0x8000_4001_u32 as i32;
const DDERR_INVALIDPARAMS: i32 = 0x8007_0057_u32 as i32;
const DDERR_NOTFOUND: i32 = 0x8876_00ff_u32 as i32;

const DDSCAPS_BACKBUFFER: u32 = 0x4;
const DDSCAPS_COMPLEX: u32 = 0x8;
const DDSCAPS_FLIP: u32 = 0x10;
const DDSCAPS_FRONTBUFFER: u32 = 0x20;
const DDSCAPS_OVERLAY: u32 = 0x80;
const DDSCAPS_VIDEOMEMORY: u32 = 0x4000;
const DDSCAPS_LOCALVIDMEM: u32 = 0x1000_0000;

const DDSD_CAPS: u32 = 0x1;
const DDSD_HEIGHT: u32 = 0x2;
const DDSD_WIDTH: u32 = 0x4;
const DDSD_PITCH: u32 = 0x8;
const DDSD_BACKBUFFERCOUNT: u32 = 0x20;
const DDSD_LPSURFACE: u32 = 0x800;
const DDSD_PIXELFORMAT: u32 = 0x1000;

const DDCAPS_OVERLAY: u32 = 0x800;
const DDCAPS_OVERLAYFOURCC: u32 = 0x2000;
const DDCAPS_OVERLAYSTRETCH: u32 = 0x4000;

const DDPF_FOURCC: u32 = 0x4;
const DDPF_YUV: u32 = 0x200;
const YUY2: u32 = u32::from_le_bytes(*b"YUY2");

const DDOVER_HIDE: u32 = 0x200;
const DDOVER_SHOW: u32 = 0x4000;
const DDBLT_COLORFILL: u32 = 0x400;

/// `IDirectDraw7` vtable slots.
const DD_CREATE_SURFACE: usize = 6;
const DD_GET_CAPS: usize = 11;
const DD_GET_FOURCC_CODES: usize = 13;

/// The overlay's flip chain: its buffers (YUY2), the front's index among them.
struct Chain {
    width: u32,
    height: u32,
    pitch: u32,
    buffers: Vec<Vec<u8>>,
    /// The buffer shown by surface 0 (the front): surface `i` holds `(i + rotation) % n`.
    rotation: usize,
}

impl Chain {
    fn buffer(&mut self, surface: usize) -> &mut Vec<u8> {
        let n = self.buffers.len();
        &mut self.buffers[(surface + self.rotation) % n]
    }
}

/// What is on the screen: the visible overlay's frame (YUY2), its source and destination.
struct Shown {
    frame: Vec<u8>,
    width: u32,
    height: u32,
    pitch: u32,
    src: [i32; 4],
    dst: [i32; 4],
    /// A frame not yet drawn.
    fresh: bool,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
/// The chain whose front is the visible overlay (its address), 0 when none.
static VISIBLE: AtomicUsize = AtomicUsize::new(0);

/// A surface of the chain, as the game sees it (an `IDirectDrawSurface`, any version: the
/// methods it uses have the same slots in each).
#[repr(C)]
struct Surface {
    vtable: *const usize,
    refs: AtomicU32,
    /// Its place in the chain (0: the front).
    index: usize,
    chain: Arc<Mutex<Chain>>,
    /// The chain's surfaces (all of them, the front first), set once they exist.
    siblings: Mutex<Vec<usize>>,
}

fn surface<'a>(this: P) -> &'a Surface {
    unsafe { &*(this as *const Surface) }
}

static CALLS: AtomicU32 = AtomicU32::new(0);
static FLIPS: AtomicU32 = AtomicU32::new(0);
static DRAWN: AtomicU32 = AtomicU32::new(0);

/// An unexpected method of the game's on a surface of ours: logged (the first ones).
fn unsupported(name: &str) -> i32 {
    if CALLS.fetch_add(1, Ordering::Relaxed) < 20 {
        log!("ddraw overlay: {name} not supported");
    }
    DDERR_UNSUPPORTED
}

unsafe extern "system" fn s_query_interface(this: P, riid: *const [u8; 16], out: *mut P) -> i32 {
    if out.is_null() {
        return DDERR_INVALIDPARAMS;
    }
    // IUnknown and IDirectDrawSurface 1, 2, 3, 4, 7
    const IIDS: [&str; 6] = [
        "00000000-0000-0000-c000-000000000046",
        "6c14db81-a733-11ce-a521-0020af0be560",
        "57805885-6eec-11cf-9441-a82303c10e27",
        "da044e00-69b2-11d0-a1d5-00aa00b8dfbb",
        "0b2b8630-ad35-11d0-8ea6-00609797ea5b",
        "06675a80-3b9b-11d2-b92f-00609797ea5b",
    ];
    let g = unsafe { &*riid };
    let text = format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{}",
        u32::from_le_bytes([g[0], g[1], g[2], g[3]]),
        u16::from_le_bytes([g[4], g[5]]),
        u16::from_le_bytes([g[6], g[7]]),
        g[8],
        g[9],
        g[10..].iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    if IIDS.contains(&text.as_str()) {
        surface(this).refs.fetch_add(1, Ordering::Relaxed);
        unsafe { *out = this };
        return DD_OK;
    }
    if CALLS.fetch_add(1, Ordering::Relaxed) < 20 {
        log!("ddraw overlay: QueryInterface {text} refused");
    }
    unsafe { *out = std::ptr::null_mut() };
    E_NOINTERFACE
}

unsafe extern "system" fn s_add_ref(this: P) -> u32 {
    surface(this).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn s_release(this: P) -> u32 {
    let s = surface(this);
    let left = s.refs.fetch_sub(1, Ordering::Relaxed).saturating_sub(1);
    // the chain's front gone: the overlay with it (the surfaces themselves kept: a game may
    // still hold one of the chain, as DirectDraw frees them with the front)
    if left == 0 && s.index == 0 {
        let chain = Arc::as_ptr(&s.chain) as usize;
        if VISIBLE.compare_exchange(chain, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            *SHOWN.lock().unwrap() = None;
        }
        let mut c = s.chain.lock().unwrap();
        c.buffers.iter_mut().for_each(|b| *b = Vec::new());
        log!("ddraw overlay: released");
        hide_popup();
    }
    left
}

/// `Blt`: a colour fill of the whole surface (Sofdec clears its buffers to black).
unsafe extern "system" fn s_blt(this: P, dst: *const [i32; 4], src: P, _src_rect: *const [i32; 4], flags: u32, fx: *const u32) -> i32 {
    if flags & DDBLT_COLORFILL == 0 || !src.is_null() || fx.is_null() {
        return unsupported("Blt");
    }
    let s = surface(this);
    let mut c = s.chain.lock().unwrap();
    let (w, h, pitch) = (c.width as i32, c.height as i32, c.pitch as usize);
    let [l, t, r, b] = if dst.is_null() { [0, 0, w, h] } else { unsafe { *dst } };
    // DDBLTFX.dwFillColor: one YUY2 pixel pair
    let color = unsafe { *fx.add(20) }.to_le_bytes();
    let buffer = c.buffer(s.index);
    for y in t.clamp(0, h)..b.clamp(0, h) {
        let row = y as usize * pitch;
        for x in (l.clamp(0, w) / 2)..(r.clamp(0, w) + 1) / 2 {
            let at = row + x as usize * 4;
            if let Some(px) = buffer.get_mut(at..at + 4) {
                px.copy_from_slice(&color);
            }
        }
    }
    DD_OK
}

unsafe extern "system" fn s_flip(this: P, _target: P, _flags: u32) -> i32 {
    let s = surface(this);
    let flips = FLIPS.fetch_add(1, Ordering::Relaxed) + 1;
    if flips == 1 || flips % 1800 == 0 {
        log!("ddraw overlay: {flips} flips, {} frames drawn in Present, {} in the window", DRAWN.load(Ordering::Relaxed), PAINTED.load(Ordering::Relaxed));
    }
    let mut c = s.chain.lock().unwrap();
    let n = c.buffers.len();
    c.rotation = (c.rotation + 1) % n;
    if VISIBLE.load(Ordering::Relaxed) == Arc::as_ptr(&s.chain) as usize {
        let front = c.buffer(0).clone();
        if let Some(shown) = SHOWN.lock().unwrap().as_mut() {
            shown.frame = front;
            shown.fresh = true;
        }
        drop(c);
        if window_needed() {
            paint();
        }
    }
    DD_OK
}

/// `GetAttachedSurface`: the next surface of the chain (the back buffer from the front).
unsafe extern "system" fn s_get_attached(this: P, caps: *const u32, out: *mut P) -> i32 {
    if out.is_null() {
        return DDERR_INVALIDPARAMS;
    }
    let s = surface(this);
    let wanted = if caps.is_null() { 0 } else { unsafe { *caps } };
    let siblings = s.siblings.lock().unwrap();
    if siblings.len() < 2 || wanted & (DDSCAPS_BACKBUFFER | DDSCAPS_FLIP | DDSCAPS_FRONTBUFFER | DDSCAPS_OVERLAY) == 0 {
        unsafe { *out = std::ptr::null_mut() };
        return DDERR_NOTFOUND;
    }
    let next = siblings[(s.index + 1) % siblings.len()] as P;
    surface(next).refs.fetch_add(1, Ordering::Relaxed);
    unsafe { *out = next };
    DD_OK
}

unsafe extern "system" fn s_ok(_this: P) -> i32 {
    DD_OK
}

unsafe extern "system" fn s_ok1(_this: P, _a: usize) -> i32 {
    DD_OK
}

fn caps_of(s: &Surface) -> u32 {
    let base = DDSCAPS_OVERLAY | DDSCAPS_FLIP | DDSCAPS_COMPLEX | DDSCAPS_VIDEOMEMORY | DDSCAPS_LOCALVIDMEM;
    match s.index {
        0 => base | DDSCAPS_FRONTBUFFER,
        1 => base | DDSCAPS_BACKBUFFER,
        _ => base,
    }
}

unsafe extern "system" fn s_get_caps(this: P, caps: *mut u32) -> i32 {
    if caps.is_null() {
        return DDERR_INVALIDPARAMS;
    }
    unsafe { *caps = caps_of(surface(this)) };
    DD_OK
}

/// The surface's description into a `DDSURFACEDESC` / `DDSURFACEDESC2` (its `dwSize`).
fn describe(s: &Surface, desc: *mut u32, bits: *mut u8) {
    let size = unsafe { *desc };
    if size != 108 && size != 124 {
        return;
    }
    let c = s.chain.lock().unwrap();
    unsafe {
        std::ptr::write_bytes((desc as *mut u8).add(4), 0, size as usize - 4);
        *desc.add(1) = DDSD_CAPS | DDSD_HEIGHT | DDSD_WIDTH | DDSD_PITCH | DDSD_PIXELFORMAT | DDSD_BACKBUFFERCOUNT | if bits.is_null() { 0 } else { DDSD_LPSURFACE };
        *desc.add(2) = c.height;
        *desc.add(3) = c.width;
        *desc.add(4) = c.pitch;
        *desc.add(5) = if s.index == 0 { c.buffers.len() as u32 - 1 } else { 0 };
        *(desc.add(9) as *mut usize) = bits as usize;
        // ddpfPixelFormat at 72: dwSize, dwFlags, dwFourCC, dwYUVBitCount
        let pf = desc.add(18);
        *pf = 32;
        *pf.add(1) = DDPF_FOURCC | DDPF_YUV;
        *pf.add(2) = YUY2;
        *pf.add(3) = 16;
        // ddsCaps at 104
        *desc.add(26) = caps_of(s);
    }
}

unsafe extern "system" fn s_get_surface_desc(this: P, desc: *mut u32) -> i32 {
    if desc.is_null() {
        return DDERR_INVALIDPARAMS;
    }
    describe(surface(this), desc, std::ptr::null_mut());
    DD_OK
}

unsafe extern "system" fn s_lock(this: P, _rect: *const [i32; 4], desc: *mut u32, _flags: u32, _event: P) -> i32 {
    if desc.is_null() {
        return DDERR_INVALIDPARAMS;
    }
    let s = surface(this);
    let bits = s.chain.lock().unwrap().buffer(s.index).as_mut_ptr();
    describe(s, desc, bits);
    DD_OK
}

unsafe extern "system" fn s_get_pixel_format(_this: P, pf: *mut u32) -> i32 {
    if pf.is_null() {
        return DDERR_INVALIDPARAMS;
    }
    unsafe {
        *pf = 32;
        *pf.add(1) = DDPF_FOURCC | DDPF_YUV;
        *pf.add(2) = YUY2;
        *pf.add(3) = 16;
        std::ptr::write_bytes(pf.add(4), 0, 4);
    }
    DD_OK
}

/// `UpdateOverlay`: the chain shown at `dst` (the game's screen coordinates), or hidden.
unsafe extern "system" fn s_update_overlay(this: P, src: *const [i32; 4], _dst_surface: P, dst: *const [i32; 4], flags: u32, _fx: P) -> i32 {
    let s = surface(this);
    let chain = Arc::as_ptr(&s.chain) as usize;
    if flags & DDOVER_HIDE != 0 {
        if VISIBLE.compare_exchange(chain, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            *SHOWN.lock().unwrap() = None;
            log!("ddraw overlay: hidden");
            hide_popup();
        }
        return DD_OK;
    }
    let mut c = s.chain.lock().unwrap();
    let (w, h, pitch) = (c.width, c.height, c.pitch);
    let src = if src.is_null() { [0, 0, w as i32, h as i32] } else { unsafe { *src } };
    let mut shown = SHOWN.lock().unwrap();
    if flags & DDOVER_SHOW == 0 && VISIBLE.load(Ordering::Relaxed) != chain {
        return DD_OK;
    }
    let dst = if dst.is_null() { shown.as_ref().map_or([0, 0, w as i32, h as i32], |s| s.dst) } else { unsafe { *dst } };
    if VISIBLE.swap(chain, Ordering::Relaxed) != chain {
        SHOWN_AT.store(now_ms(), Ordering::Relaxed);
        log!("ddraw overlay: shown {}x{} at ({},{})-({},{})", w, h, dst[0], dst[1], dst[2], dst[3]);
    }
    let frame = c.buffer(0).clone();
    *shown = Some(Shown { frame, width: w, height: h, pitch, src, dst, fresh: true });
    drop(shown);
    drop(c);
    // the game's window kept screen-sized (the game sets it to its mode's size for the movie)
    let game = crate::screenshot::device_window();
    if game != 0 {
        crate::window::keep_forced_size(game as _);
    }
    DD_OK
}

macro_rules! slot {
    ($f:expr) => {
        $f as *const () as usize
    };
}

/// The surfaces' vtable (`IDirectDrawSurface7`'s 49 methods; the older interfaces' are its
/// first ones, at the same slots).
static VTABLE: std::sync::OnceLock<Vec<usize>> = std::sync::OnceLock::new();

fn vtable() -> *const usize {
    VTABLE
        .get_or_init(|| {
            unsafe extern "system" fn s_unsupported(_this: P) -> i32 {
                unsupported("a method")
            }
            unsafe extern "system" fn s_unlock(_this: P, _rect: P) -> i32 {
                DD_OK
            }
            unsafe extern "system" fn s_no_clipper(_this: P, out: *mut P) -> i32 {
                if !out.is_null() {
                    unsafe { *out = std::ptr::null_mut() };
                }
                DDERR_NOTFOUND
            }
            let mut v = vec![slot!(s_unsupported); 49];
            v[0] = slot!(s_query_interface);
            v[1] = slot!(s_add_ref);
            v[2] = slot!(s_release);
            v[5] = slot!(s_blt);
            v[11] = slot!(s_flip);
            v[12] = slot!(s_get_attached);
            v[13] = slot!(s_ok1); // GetBltStatus
            v[14] = slot!(s_get_caps);
            v[15] = slot!(s_no_clipper); // GetClipper
            v[18] = slot!(s_ok1); // GetFlipStatus
            v[21] = slot!(s_get_pixel_format);
            v[22] = slot!(s_get_surface_desc);
            v[24] = slot!(s_ok); // IsLost
            v[25] = slot!(s_lock);
            v[27] = slot!(s_ok); // Restore
            v[28] = slot!(s_ok1); // SetClipper
            v[32] = slot!(s_unlock);
            v[33] = slot!(s_update_overlay);
            v
        })
        .as_ptr()
}

/// A flip chain of `count` surfaces of `w` x `h` (YUY2): its front.
fn create_chain(w: u32, h: u32, count: usize) -> P {
    let pitch = (w * 2 + 3) & !3;
    let black = [0x10u8, 0x80, 0x10, 0x80].repeat((pitch * h / 4) as usize);
    let chain = Arc::new(Mutex::new(Chain { width: w, height: h, pitch, buffers: vec![black; count], rotation: 0 }));
    let surfaces: Vec<usize> = (0..count)
        .map(|index| {
            let s = Box::new(Surface { vtable: vtable(), refs: AtomicU32::new(if index == 0 { 1 } else { 0 }), index, chain: chain.clone(), siblings: Mutex::new(Vec::new()) });
            Box::into_raw(s) as usize
        })
        .collect();
    for &s in &surfaces {
        *surface(s as P).siblings.lock().unwrap() = surfaces.clone();
    }
    surfaces[0] as P
}

static ORIG_CREATE_EX: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_SURFACE: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET_CAPS: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET_FOURCC: AtomicUsize = AtomicUsize::new(0);

/// `IDirectDraw7::CreateSurface`: an overlay is a chain of ours.
unsafe extern "system" fn create_surface(dd: P, desc: *const u32, out: *mut P, outer: P) -> i32 {
    if !desc.is_null() && !out.is_null() {
        let (size, flags) = unsafe { (*desc, *desc.add(1)) };
        let caps = if flags & DDSD_CAPS != 0 && size >= 108 { unsafe { *desc.add(26) } } else { 0 };
        if caps & DDSCAPS_OVERLAY != 0 {
            let (h, w) = unsafe { (*desc.add(2), *desc.add(3)) };
            let fourcc = if flags & DDSD_PIXELFORMAT != 0 { unsafe { *desc.add(20) } } else { 0 };
            let back = if flags & DDSD_BACKBUFFERCOUNT != 0 { unsafe { *desc.add(5) } } else { 0 };
            if fourcc == YUY2 && w > 0 && h > 0 && w <= 4096 && h <= 4096 {
                unsafe { *out = create_chain(w, h, 1 + back.min(7) as usize) };
                log!("ddraw overlay: YUY2 {w}x{h} overlay, {back} back buffer(s), emulated");
                return DD_OK;
            }
            log!("ddraw overlay: overlay {w}x{h} FourCC {fourcc:#x} not emulated");
        }
    }
    let orig: unsafe extern "system" fn(P, *const u32, *mut P, P) -> i32 = unsafe { std::mem::transmute(ORIG_CREATE_SURFACE.load(Ordering::Relaxed)) };
    unsafe { orig(dd, desc, out, outer) }
}

/// One overlay, YUY2, stretched, in the driver's capabilities (`DDCAPS`).
fn add_overlay_caps(caps: *mut u32) {
    if caps.is_null() || unsafe { *caps } < 144 {
        return;
    }
    unsafe {
        *caps.add(1) |= DDCAPS_OVERLAY | DDCAPS_OVERLAYFOURCC | DDCAPS_OVERLAYSTRETCH;
        *caps.add(17) = (*caps.add(17)).max(1); // dwMaxVisibleOverlays
        *caps.add(34) = 1; // dwMinOverlayStretch
        *caps.add(35) = 20000; // dwMaxOverlayStretch
        *caps.add(33) |= DDSCAPS_OVERLAY; // ddsOldCaps
        if *caps >= 380 {
            *caps.add(91) |= DDSCAPS_OVERLAY; // ddsCaps
        }
    }
}

unsafe extern "system" fn get_caps(dd: P, driver: *mut u32, hel: *mut u32) -> i32 {
    let orig: unsafe extern "system" fn(P, *mut u32, *mut u32) -> i32 = unsafe { std::mem::transmute(ORIG_GET_CAPS.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(dd, driver, hel) };
    if hr >= 0 {
        add_overlay_caps(driver);
    }
    hr
}

/// `GetFourCCCodes`: YUY2 among them.
unsafe extern "system" fn get_fourcc_codes(dd: P, count: *mut u32, codes: *mut u32) -> i32 {
    let orig: unsafe extern "system" fn(P, *mut u32, *mut u32) -> i32 = unsafe { std::mem::transmute(ORIG_GET_FOURCC.load(Ordering::Relaxed)) };
    if count.is_null() {
        return DDERR_INVALIDPARAMS;
    }
    let mut n = 0u32;
    let hr = unsafe { orig(dd, &mut n, std::ptr::null_mut()) };
    let mut list = vec![0u32; n as usize];
    if hr >= 0 && n > 0 {
        unsafe { orig(dd, &mut n, list.as_mut_ptr()) };
        list.truncate(n as usize);
    }
    if !list.contains(&YUY2) {
        list.push(YUY2);
    }
    let room = unsafe { *count } as usize;
    unsafe { *count = list.len() as u32 };
    if !codes.is_null() {
        for (i, &c) in list.iter().take(room).enumerate() {
            unsafe { *codes.add(i) = c };
        }
    }
    DD_OK
}

/// Method `slot` of `obj`'s vtable replaced by `f` (the original kept once).
fn patch(obj: P, slot: usize, f: usize, original: &AtomicUsize) {
    unsafe {
        let at = (*(obj as *const *mut usize)).add(slot);
        if *at == f {
            return;
        }
        let mut old = 0;
        VirtualProtect(at as *const _, 4, PAGE_EXECUTE_READWRITE, &mut old);
        let _ = original.compare_exchange(0, *at, Ordering::Relaxed, Ordering::Relaxed);
        *at = f;
        VirtualProtect(at as *const _, 4, old, &mut old);
    }
}

/// The game's `DirectDrawCreateEx`: its object's capabilities and `CreateSurface` hooked.
unsafe extern "system" fn create_ex(guid: P, out: *mut P, iid: P, outer: P) -> i32 {
    let orig: unsafe extern "system" fn(P, *mut P, P, P) -> i32 = unsafe { std::mem::transmute(ORIG_CREATE_EX.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(guid, out, iid, outer) };
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        let dd = unsafe { *out };
        patch(dd, DD_CREATE_SURFACE, slot!(create_surface), &ORIG_CREATE_SURFACE);
        patch(dd, DD_GET_CAPS, slot!(get_caps), &ORIG_GET_CAPS);
        patch(dd, DD_GET_FOURCC_CODES, slot!(get_fourcc_codes), &ORIG_GET_FOURCC);
        log!("ddraw overlay: the game's DirectDraw object answers one YUY2 overlay");
    }
    hr
}

/// One pixel of a YUY2 frame (BT.601, studio range) as BGRA.
fn pixel(s: &Shown, x: i32, y: i32) -> [u8; 4] {
    let (x, y) = (x.clamp(0, s.width as i32 - 1) as usize, y.clamp(0, s.height as i32 - 1) as usize);
    let at = y * s.pitch as usize + (x / 2) * 4;
    let Some(pair) = s.frame.get(at..at + 4) else { return [0, 0, 0, 255] };
    let yv = if x % 2 == 0 { pair[0] } else { pair[2] } as f32;
    let (u, v) = (pair[1] as f32 - 128.0, pair[3] as f32 - 128.0);
    let c = 1.164 * (yv - 16.0);
    let r = (c + 1.596 * v).clamp(0.0, 255.0) as u8;
    let g = (c - 0.392 * u - 0.813 * v).clamp(0.0, 255.0) as u8;
    let b = (c + 2.017 * u).clamp(0.0, 255.0) as u8;
    [b, g, r, 255]
}

/// When the game last presented (milliseconds since [`START`]), 0: never.
static PRESENTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// When the overlay was last shown.
static SHOWN_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn now_ms() -> u64 {
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

/// How long the overlay is shown without a `Present` of the game before our window is.
const WINDOW_AFTER_MS: u64 = 1000;

/// Whether the overlay needs our window: the game presented nothing for a while since it was
/// shown. KOF MIRA presents all along its movie, its first `Present` some 15 ms after the overlay
/// is shown: the window then never made. Shown for that moment, at the movie's start, it left
/// the screen black once hidden on a Windows 10 PC (issue #15: 3 starts in 10 and each return
/// from the test menu, the game presenting under it, its picture back at Alt+Tab).
fn window_needed() -> bool {
    needs_window(now_ms(), SHOWN_AT.load(Ordering::Relaxed), PRESENTED.load(Ordering::Relaxed))
}

fn needs_window(now: u64, shown: u64, presented: u64) -> bool {
    now.saturating_sub(shown.max(presented)) >= WINDOW_AFTER_MS
}

#[cfg(test)]
mod tests {
    use super::needs_window;

    #[test]
    fn a_window_only_for_a_game_presenting_nothing() {
        // the movie's start: no Present yet, or an old one (back from the test menu)
        assert!(!needs_window(20_015, 20_000, 0));
        assert!(!needs_window(20_015, 20_000, 12_000));
        // presenting all along
        assert!(!needs_window(60_000, 20_000, 59_984));
        // nothing presented since
        assert!(needs_window(21_000, 20_000, 0));
        assert!(needs_window(31_000, 20_000, 30_000));
    }
}

/// The visible overlay over a `w` x `h` back buffer (BGRA, opaque where it is).
fn frame(w: i32, h: i32, fresh: bool) -> Frame {
    PRESENTED.store(now_ms(), Ordering::Relaxed);
    // the game presents (again): the overlay, if any, is drawn in its back buffer
    hide_popup();
    let mut guard = SHOWN.lock().unwrap();
    let Some(s) = guard.as_mut() else { return Frame::Hidden };
    if !s.fresh && !fresh {
        return Frame::Unchanged;
    }
    s.fresh = false;
    if DRAWN.fetch_add(1, Ordering::Relaxed) == 0 {
        log!("ddraw overlay: first frame drawn over a {w}x{h} back buffer");
    }
    let (w, h) = (w.max(1) as usize, h.max(1) as usize);
    let mut out = vec![0u8; w * h * 4];
    let [sl, st, sr, sb] = s.src;
    let (sw, sh) = ((sr - sl).max(1), (sb - st).max(1));
    let [dl, dt, dr, db] = s.dst;
    let (dw, dh) = ((dr - dl).max(1), (db - dt).max(1));
    for y in dt.max(0)..db.min(h as i32) {
        let sy = st + (y - dt) * sh / dh;
        for x in dl.max(0)..dr.min(w as i32) {
            let at = (y as usize * w + x as usize) * 4;
            out[at..at + 4].copy_from_slice(&pixel(s, sl + (x - dl) * sw / dw, sy));
        }
    }
    Frame::Pixels(out)
}

/// The game's display mode the overlay's destination is in: 640x480, or the destination's
/// extent when larger.
fn mode_of(dst: [i32; 4]) -> (i32, i32) {
    if dst[2] <= 640 && dst[3] <= 480 {
        (640, 480)
    } else if dst[2] <= 800 && dst[3] <= 600 {
        (800, 600)
    } else {
        (dst[2].max(1), dst[3].max(1))
    }
}

/// The visible frame drawn straight into the game's window (GDI), its display mode's picture
/// fitted in the window (aspect kept, black around), the overlay at its destination in it:
/// the game presents nothing while its movie plays.
fn paint() {
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{BITMAPINFO, BITMAPINFOHEADER, BLACKNESS, COLORONCOLOR, DIB_RGB_COLORS, GetDC, PatBlt, ReleaseDC, SRCCOPY, SetStretchBltMode, StretchDIBits};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    let game = crate::screenshot::device_window() as HWND;
    if game.is_null() {
        return;
    }
    let (bgra, sw, sh, dst) = {
        let guard = SHOWN.lock().unwrap();
        let Some(s) = guard.as_ref() else { return };
        let [sl, st, sr, sb] = s.src;
        let (sw, sh) = ((sr - sl).clamp(1, s.width as i32), (sb - st).clamp(1, s.height as i32));
        let mut out = Vec::with_capacity((sw * sh * 4) as usize);
        for y in 0..sh {
            for x in 0..sw {
                out.extend_from_slice(&pixel(s, sl + x, st + y));
            }
        }
        (out, sw, sh, s.dst)
    };
    // the game's window kept screen-sized (the game sets it to its mode's size for the movie)
    crate::window::keep_forced_size(game);
    let Some(hwnd) = popup(game) else { return };
    let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { GetClientRect(hwnd, &mut client) } == 0 || client.right <= 0 || client.bottom <= 0 {
        return;
    }
    let (cw, ch) = (client.right, client.bottom);
    let (mw, mh) = mode_of(dst);
    // the mode's picture in the window
    let (pw, ph) = if cw * mh > ch * mw { (ch * mw / mh, ch) } else { (cw, cw * mh / mw) };
    let (px, py) = ((cw - pw) / 2, (ch - ph) / 2);
    let map = |v: i32, m: i32, p: i32| v * p / m;
    let (x0, y0) = (px + map(dst[0], mw, pw), py + map(dst[1], mh, ph));
    let (x1, y1) = (px + map(dst[2], mw, pw), py + map(dst[3], mh, ph));
    let dc = unsafe { GetDC(hwnd) };
    if dc.is_null() {
        return;
    }
    unsafe {
        // black around the overlay
        PatBlt(dc, 0, 0, cw, y0, BLACKNESS);
        PatBlt(dc, 0, y1, cw, ch - y1, BLACKNESS);
        PatBlt(dc, 0, y0, x0, y1 - y0, BLACKNESS);
        PatBlt(dc, x1, y0, cw - x1, y1 - y0, BLACKNESS);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: sw, biHeight: -sh, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
        SetStretchBltMode(dc, COLORONCOLOR);
        StretchDIBits(dc, x0, y0, x1 - x0, y1 - y0, 0, 0, sw, sh, bgra.as_ptr().cast(), &info, DIB_RGB_COLORS, SRCCOPY);
        ReleaseDC(hwnd, dc);
    }
    if PAINTED.fetch_add(1, Ordering::Relaxed) == 0 {
        log!("ddraw overlay: frames drawn in a window over the game's ({cw}x{ch}) at {x0},{y0} {}x{}", x1 - x0, y1 - y0);
    }
}

/// Our window over the game's: borderless, topmost, never active, the game's window's place;
/// the movie drawn into it (GDI drawn into the game's own window lost to its Direct3D swap
/// chain on Windows' composition: a frame seen now and then). Made by a thread of its own
/// (its messages handled), shown while the overlay is visible.
static POPUP: AtomicUsize = AtomicUsize::new(0);

fn popup(game: windows_sys::Win32::Foundation::HWND) -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { GetWindowRect(game, &mut r) } == 0 || r.right <= r.left || r.bottom <= r.top {
        return None;
    }
    let place = (r.left, r.top, r.right - r.left, r.bottom - r.top);
    let hwnd = POPUP.load(Ordering::Relaxed) as HWND;
    if !hwnd.is_null() {
        let mut now = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetWindowRect(hwnd, &mut now) };
        if (now.left, now.top, now.right - now.left, now.bottom - now.top) != place || unsafe { IsWindowVisible(hwnd) } == 0 {
            unsafe { SetWindowPos(hwnd, HWND_TOPMOST, place.0, place.1, place.2, place.3, SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS) };
        }
        POPUP_SHOWN.store(true, Ordering::Relaxed);
        return Some(hwnd);
    }
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, Ordering::Relaxed) {
        return None; // being made
    }
    let owner = game as usize;
    std::thread::spawn(move || unsafe {
        let game = owner as HWND;
        unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
            match msg {
                WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
                WM_NCHITTEST => HTTRANSPARENT as isize,
                _ => unsafe { DefWindowProcA(hwnd, msg, w, l) },
            }
        }
        let class = WNDCLASSA { lpfnWndProc: Some(proc), hInstance: std::ptr::null_mut(), hbrBackground: GetStockObject(BLACK_BRUSH), lpszClassName: c"WalDDrawOverlay".as_ptr().cast(), ..std::mem::zeroed() };
        RegisterClassA(&class);
        let hwnd = CreateWindowExA(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            c"WalDDrawOverlay".as_ptr().cast(),
            c"overlay".as_ptr().cast(),
            WS_POPUP,
            place.0,
            place.1,
            place.2,
            place.3,
            game,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        if hwnd.is_null() {
            log!("ddraw overlay: no window of ours ({})", windows_sys::Win32::Foundation::GetLastError());
            return;
        }
        POPUP.store(hwnd as usize, Ordering::Relaxed);
        // shown only if still needed: the overlay hidden or the game presenting meanwhile
        // (their hide_popup found no window yet)
        if VISIBLE.load(Ordering::Relaxed) != 0 && window_needed() {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
            POPUP_SHOWN.store(true, Ordering::Relaxed);
        }
        log!("ddraw overlay: window {hwnd:?} over the game's at {},{} {}x{}", place.0, place.1, place.2, place.3);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageA(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageA(&msg);
        }
    });
    None
}

/// Our window hidden (the overlay hidden or gone).
static POPUP_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn hide_popup() {
    let hwnd = POPUP.load(Ordering::Relaxed);
    if hwnd != 0 && POPUP_SHOWN.swap(false, Ordering::Relaxed) {
        log!("ddraw overlay: window hidden");
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::ShowWindowAsync(hwnd as _, windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE) };
    }
}

static PAINTED: AtomicU32 = AtomicU32::new(0);

pub fn init() {
    if !std::env::var("WAL_DDRAW_OVERLAY").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    crate::late_hooks::hook("ddraw.dll", "DirectDrawCreateEx", slot!(create_ex), &ORIG_CREATE_EX);
    crate::overlay_d3d8::set(frame);
    log!("ddraw overlay: DirectDraw overlays emulated over Direct3D 8");
}
