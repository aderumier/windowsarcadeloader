//! Direct3D 9 and 8 shims. `d3d9!Direct3DCreate9(Ex)` / `d3d8!Direct3DCreate8` are hooked in
//! the game executable (import table, or `GetProcAddress` for games loading d3d9 at run time
//! such as DxLib's Direct3D 9Ex) and the device methods are wrapped (shared vtables):
//!
//! * `WAL_SCREENSHOT=<seconds>`: periodic screenshots for automated tests: every `<seconds>`
//!   the back buffer is written as `shot-NNNN.bmp` in the working directory
//!   (`WAL_SCREENSHOT_DIR` overrides it).
//!   `WAL_MEMDUMP=<rva>-<rva>`: each shot also writes that range of the game executable's
//!   memory as `mem-NNNN.bin` (finding the variables behind what a frame shows).
//! * `WAL_D3D9_FULLSCREEN_SIZE=<w>x<h>`: fullscreen devices are created (and reset) with this
//!   back buffer size. For games asking a display mode Wine cannot emulate (Type X2 1280x768);
//!   Wine's fullscreen scaling then fits it to the monitor.
//! * `WAL_D3D9_BORDERLESS_SIZE=<w>x<h>`: with `WAL_D3D_BORDERLESS` (native Windows), the back
//!   buffer size of a fullscreen device made borderless (its picture scaled to the screen).
//! * `WAL_D3D9_RESET_SKIP=1`: a windowed `Reset` to a back buffer no larger than the device's not
//!   done ([`reset_skipped`]).
//! * `WAL_D3D9_FULLSCREEN=1`: windowed devices are created (and reset) fullscreen instead,
//!   with the same back buffer size, for games that only run in a window under Wine (not the
//!   tiny devices, under 64x64, of a video renderer).
//! * `WAL_D3D9_WINDOWED_SIZE=<w>x<h>`: devices are created (and reset) windowed with this back
//!   buffer size, which window mode stretches to the window (fullscreen ones made windowed). For
//!   games drawing a smaller picture in the corner of their back buffer (Yatagarasu: 854x480 of
//!   1280x720), whose size no fullscreen mode has. `Present` source/destination rectangles are
//!   dropped: whole back buffer to the whole window (Yatagarasu presents to 0,0 1280x720).
//!   A fullscreen game's window left hidden or without a size (fullscreen Direct3D would have
//!   shown and sized it: Street Fighter IV) is shown borderless over the whole screen.
//!   `WAL_D3D9_KEEP_WINDOW=1`: a hidden window that has a size is shown where it is (a portrait
//!   window `WAL_WINDOW_SIZE` sized, in a bezel: Sonic Dash Extreme).
//!   `WAL_D3D9_KEEP_WINDOW=desktop`: a hidden window is shown borderless over the game's desktop
//!   (`WAL_DESKTOP_SIZE`) as fitted on the screen, whatever its size (Plants vs. Zombies: The
//!   Last Stand's Unity 4 creates its device on its 320x240 window, hidden: shown at that size,
//!   its render targets were made for it, the background without textures; over the whole
//!   screen, its portrait picture stretched).
//!   The adapter's display modes also list that size (60 Hz) when the monitor has none: games
//!   checking for their mode before creating the device run on any screen (Music GunGun! 2:
//!   1920x1080, "Direct3D device enumeration failed" on a 1280x720 screen).
//! * `WAL_D3D_BORDERLESS=1` (the Windows launcher's default): a real Windows desktop keeps its
//!   mode. Fullscreen devices (d3d8 and d3d9, and DXGI swap chains: `dxgi_size.rs`) are created
//!   windowed with the game's own back buffer size, their window a borderless popup over the
//!   picture's rectangle of the screen (black strip windows around it: `bezel.rs`), Direct3D
//!   stretching the whole back buffer to the whole window (native Direct3D refuses a present to
//!   a part of the window without `D3DSWAPEFFECT_COPY`: a Windows user's Fast & Furious window
//!   stayed undrawn, invisible). Without `WAL_D3D9_ASPECT` the picture keeps its back buffer's
//!   aspect, unless `WAL_KEEP_ASPECT_RATIO=0` and the game is not 4:3 (a wide game stretched over
//!   a 4:3 screen; 4:3 games always keep it); with it, the whole screen and its letterbox.
//!   `WAL_D3D9_WINDOWED_SIZE` wins over it.
//! * `WAL_D3D9_MAX_FPS=<n>`: `Present` waits so that frames come at most `n` per second (d3d9
//!   and d3d8; 60 by default in the launcher's defaults, 0: no limit). Games timed by frames
//!   rely on vsync, which a window does not always get: Elevator Action under Xwayland ran at
//!   ~400 frames per second, Street Fighter IV at up to 800 on a setup without vsync.
//! * `WAL_D3D9_ASPECT=<w>:<h>`: windowed devices present to the largest centered rectangle of
//!   that aspect ratio in the window, black bars around. For games stretching a 4:3 picture over
//!   a wide back buffer (Elevator Action: 1280x768), with `WAL_D3D9_WINDOWED_SIZE` and a
//!   screen-sized window. The d3d9 picture is composed in a swap chain of its own, black
//!   around it, on a child window covering the game's: Proton's DXVK leaves the window outside a
//!   `Present` destination rectangle unpainted (Dariusburst: white bars) ([`letterbox`]).
//!   `WAL_KEEP_ASPECT_RATIO=0` (Batocera ES's KEEP ASPECT RATIO off)
//!   turns it off: the picture stretched to the whole window ([`d3d9_aspect`]).
//! * `WAL_D3D9_SOURCE=<x>,<y>,<w>,<h>`: windowed devices present only that rectangle of the back
//!   buffer (when the game gives none), scaled to the window. For games drawing a picture
//!   letterboxed in their back buffer (Phantom Breaker: Another Code, 16:9 in 800x600).
//! * `WAL_D3D9_BEZEL=<image.png>` (a path from the game's working directory, or absolute): with
//!   `WAL_D3D9_ASPECT`, the image drawn around the picture in the letterbox, scaled to the
//!   window with its aspect kept, black around it (maimai FiNALE's player 1 screen alone,
//!   [`letterbox_bezel`]).
//!
//! * `WAL_D3D9_QUERY_FIX=1`: `IDirect3DQuery9::GetData` writes at most the requested size.
//!   KOF '98 UMFE / 2002 UM poll an event query into a 1-byte variable at the top of their
//!   stack frame; DXVK writes the whole 4-byte BOOL, overwriting the saved EBP (crash after the
//!   first frame).
//!
//! * `WAL_D3D9_UPDATE_TEXTURE_FIX=1`: an `UpdateTexture` DXVK refuses is done level by level
//!   with `UpdateSurface` (Koihime Enbu: 1-level system memory sprites into full mip chain
//!   textures, the characters stayed invisible).
//!
//! * `WAL_D3D9_LOCK_SLACK=1`: a dynamic texture's `LockRect` returns a buffer of twice the
//!   level's size, copied to the texture at `UnlockRect`: for games writing past the locked
//!   rectangle (Pleasant Goat and Big Big Wolf Happy Happy Playground copies its movies' chroma
//!   planes at the luma's width: the driver's buffer ended there on Windows, an access violation
//!   a few minutes into its attract; Wine's and older drivers' had room after it).
//! * `WAL_D3D9_TRACE=1`: logs the device caps' TextureCaps, texture creations, viewports and
//!   presents per second
//!   (finding how a game sizes its pictures).
//! * `WAL_D3D9_POW2=1`: device caps report power-of-two textures only (conditional
//!   non-power-of-two), as the GPUs of the time.
//! * `WAL_D3D9_MULTITHREADED=1`: devices are created with `D3DCREATE_MULTITHREADED`, for
//!   games using the device from more than one thread without it.
//! * `WAL_HANG_REPORT=1`: each `Present` is the hang reporter's heartbeat
//!   ([`crate::crash::heartbeat`]): a main loop stopped for 5 s logs where its thread waits.
//!
//! * `set_overlay(draw, reset)`: payloads draw over the d3d9 back buffer before each `Present`
//!   (and before the screenshot): Elevator Action Death Parade's elevator doors and bezel.
//!   `draw(device, window)` may return a swap chain of its own (an additional swap chain, its
//!   own window) in which it composed the screen from the game's back buffer: that one is
//!   presented (and captured by `WAL_SCREENSHOT`) instead of the game's.
//!   `reset(device)` is called before the device is reset (release default-pool resources).
//!   Needs the shims enabled by one of the options above.
//!
//! Direct3D 8 differs in the vtable slots and structure layouts only (see `mod d3d8`).

use std::ffi::c_void;
use std::io::Write;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::log;

type HRESULT = i32;
type P = *mut c_void;

const D3D_GET_ADAPTER_MODE_COUNT: usize = 6;
const D3D_ENUM_ADAPTER_MODES: usize = 7;
const D3D_GET_ADAPTER_DISPLAY_MODE: usize = 8;
const D3D_CREATE_DEVICE: usize = 16;
const D3D_CREATE_DEVICE_EX: usize = 20;
const DEV_GET_DISPLAY_MODE: usize = 8;
const D3D9_WINDOWED: usize = if cfg!(target_pointer_width = "64") { 10 } else { 8 };
const D3D9_HWND: usize = if cfg!(target_pointer_width = "64") { 8 } else { 7 };
const DEV_RESET: usize = 16;
const DEV_PRESENT: usize = 17;
const DEV_PRESENT_EX: usize = 121;
const DEV_CREATE_QUERY: usize = 118;
const QUERY_GET_DATA: usize = 7;
const DEV_RESET_EX: usize = 132;
const DEV_GET_BACK_BUFFER: usize = 18;
const DEV_GET_RENDER_TARGET_DATA: usize = 32;
const DEV_CREATE_OFFSCREEN_PLAIN_SURFACE: usize = 36;
const DEV_CREATE_RENDER_TARGET: usize = 28;
const DEV_STRETCH_RECT: usize = 34;
const SURF_GET_DESC: usize = 12;
const SURF_LOCK_RECT: usize = 13;
const SURF_UNLOCK_RECT: usize = 14;
const RELEASE: usize = 2;
const D3D_GET_DEVICE_CAPS: usize = 14;
const DEV_GET_DEVICE_CAPS: usize = 7;
const DEV_CREATE_TEXTURE: usize = 23;
const DEV_SET_VIEWPORT: usize = 47;
const DEV_UPDATE_SURFACE: usize = 30;
const DEV_UPDATE_TEXTURE: usize = 31;
/// IDirect3DResource9::GetType, IDirect3DBaseTexture9::GetLevelCount, IDirect3DTexture9
/// GetLevelDesc / GetSurfaceLevel.
const RES_GET_TYPE: usize = 10;
const TEX_GET_LEVEL_COUNT: usize = 13;
const TEX_GET_LEVEL_DESC: usize = 17;
const TEX_GET_SURFACE_LEVEL: usize = 18;
const D3DRTYPE_TEXTURE: u32 = 3;
/// D3DCAPS9.TextureCaps (dword 15)
const CAPS_TEXTURE_CAPS: usize = 15;
const D3DPTEXTURECAPS_POW2: u32 = 0x2;
const D3DPTEXTURECAPS_NONPOW2CONDITIONAL: u32 = 0x100;
const D3DPOOL_SYSTEMMEM: u32 = 2;
const D3DFMT_A8R8G8B8: u32 = 21;
const D3DFMT_X8R8G8B8: u32 = 22;
const D3DFMT_R5G6B5: u32 = 23;
const D3DFMT_X1R5G5B5: u32 = 24;
const D3DFMT_A1R5G5B5: u32 = 25;

/// Back buffer formats the capture converts.
fn supported(format: u32) -> bool {
    matches!(format, D3DFMT_X8R8G8B8 | D3DFMT_A8R8G8B8 | D3DFMT_R5G6B5 | D3DFMT_X1R5G5B5 | D3DFMT_A1R5G5B5 | D3DFMT_A2R10G10B10)
}

/// 10 bits a channel (Chase H.Q. 2's back buffer).
const D3DFMT_A2R10G10B10: u32 = 35;

/// An `A2R10G10B10` pixel as BGRX (8 bits a channel).
fn bgrx_from_10bit(v: u32) -> [u8; 4] {
    [(v >> 2 & 0xff) as u8, (v >> 12 & 0xff) as u8, (v >> 22 & 0xff) as u8, 0]
}
const D3DLOCK_READONLY: u32 = 0x10;

static ORIG_CREATE9: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_DEVICE: AtomicUsize = AtomicUsize::new(0);
static ORIG_PRESENT: AtomicUsize = AtomicUsize::new(0);
/// `IDirect3DSwapChain9::Present`: games presenting through the device's implicit swap chain
/// (Super Dragon Ball Heroes' engine) instead of the device's `Present`.
static ORIG_CHAIN_PRESENT: AtomicUsize = AtomicUsize::new(0);
static ORIG_RESET: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE9EX: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_DEVICE_EX: AtomicUsize = AtomicUsize::new(0);
static ORIG_PRESENT_EX: AtomicUsize = AtomicUsize::new(0);
static ORIG_RESET_EX: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET_PROC_ADDRESS: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_QUERY: AtomicUsize = AtomicUsize::new(0);
static ORIG_QUERY_GET_DATA: AtomicUsize = AtomicUsize::new(0);
static ORIG_D3D_CAPS: AtomicUsize = AtomicUsize::new(0);
static ORIG_MODE_COUNT: AtomicUsize = AtomicUsize::new(0);
static ORIG_ENUM_MODES: AtomicUsize = AtomicUsize::new(0);
static ORIG_DISPLAY_MODE: AtomicUsize = AtomicUsize::new(0);
static ORIG_DEV_DISPLAY_MODE: AtomicUsize = AtomicUsize::new(0);
static ORIG_DEV_CAPS: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_TEXTURE: AtomicUsize = AtomicUsize::new(0);
static ORIG_SET_VIEWPORT: AtomicUsize = AtomicUsize::new(0);
static ORIG_UPDATE_TEXTURE: AtomicUsize = AtomicUsize::new(0);
static TRACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static POW2: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static MULTITHREADED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static QUERY_FIX: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static UPDATE_TEXTURE_FIX: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static LOCK_SLACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static FULLSCREEN_SIZE: Mutex<Option<(u32, u32)>> = Mutex::new(None);
/// `WAL_D3D9_BORDERLESS_SIZE`: the back buffer of a fullscreen device made borderless.
static BORDERLESS_SIZE: Mutex<Option<(u32, u32)>> = Mutex::new(None);
/// A fullscreen device could not be created (a display mode the screen does not have: Xorg
/// only offers the output's real modes, a TV has no 1280x800): devices are windowed from then on.
static WINDOWED_FALLBACK: AtomicBool = AtomicBool::new(false);
/// `WAL_D3D_BORDERLESS`: a device's window to place over its picture's rectangle of the screen.
static BORDERLESS_COVER: AtomicBool = AtomicBool::new(false);
/// `WAL_D3D_BORDERLESS`: the picture's aspect on the screen (the window is placed on it; the
/// device presents its whole back buffer to its whole window: native Direct3D presents to a
/// destination rectangle only with `D3DSWAPEFFECT_COPY`, nothing reached the window otherwise),
/// none when stretched. The last device's back buffer size.
static BORDERLESS_ASPECT: Mutex<Option<(u32, u32)>> = Mutex::new(None);
static BORDERLESS_PICTURE: Mutex<Option<(u32, u32)>> = Mutex::new(None);
/// `WAL_D3D9_ASPECT` given by the profile (the borderless aspect never replaces it).
static ASPECT_FIXED: AtomicBool = AtomicBool::new(false);
static WINDOWED_SIZE: Mutex<Option<(u32, u32)>> = Mutex::new(None);
/// `WAL_D3D9_KEEP_WINDOW=1`: see [`show_device_window`].
static KEEP_WINDOW: AtomicBool = AtomicBool::new(false);
/// `WAL_D3D9_KEEP_WINDOW=desktop`: see [`show_device_window`].
static DESKTOP_WINDOW: AtomicBool = AtomicBool::new(false);
static FORCE_FULLSCREEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static ASPECT: Mutex<Option<(u32, u32)>> = Mutex::new(None);
static SOURCE: Mutex<Option<[i32; 4]>> = Mutex::new(None);
/// `WAL_D3D9_MAX_FPS`: minimum time between two presents.
static FRAME_PERIOD: Mutex<Option<Duration>> = Mutex::new(None);
/// The device's window (hDeviceWindow, else the focus window): `Present` with a null window
/// draws to it.
static DEVICE_WINDOW: AtomicUsize = AtomicUsize::new(0);

/// The last Direct3D device's window (0 before any).
pub fn device_window() -> usize {
    DEVICE_WINDOW.load(Ordering::Relaxed)
}
/// The focus window of the device being created (the back buffer size of a 0x0 one).
static FOCUS_WINDOW: AtomicUsize = AtomicUsize::new(0);
/// `set_overlay`: called with the device before each d3d9 `Present`, and before its resets.
static OVERLAY: AtomicUsize = AtomicUsize::new(0);
static OVERLAY_RESET: AtomicUsize = AtomicUsize::new(0);

/// Draws over the back buffer of the game's Direct3D 9 device before each `Present`:
/// `draw(device, window)` returns the swap chain to present instead of the game's when it
/// composed the screen in a swap chain of its own; `reset(device)` runs before the device is
/// reset.
pub fn set_overlay(draw: unsafe fn(P, P) -> Option<P>, reset: unsafe fn(P)) {
    OVERLAY_RESET.store(reset as usize, Ordering::Relaxed);
    OVERLAY.store(draw as usize, Ordering::Relaxed);
}

/// Stops drawing over the picture.
pub fn clear_overlay() {
    OVERLAY.store(0, Ordering::Relaxed);
}

unsafe fn draw_overlay(dev: P, window: P) -> Option<P> {
    let f = OVERLAY.load(Ordering::Relaxed);
    if f == 0 {
        return None;
    }
    let f: unsafe fn(P, P) -> Option<P> = unsafe { std::mem::transmute(f) };
    let window = if window.is_null() { DEVICE_WINDOW.load(Ordering::Relaxed) as P } else { window };
    unsafe { f(dev, window) }
}

/// Presents the overlay's swap chain (captured first when a screenshot is due).
unsafe fn present_overlay(dev: P, chain: P) -> HRESULT {
    const CHAIN_PRESENT: usize = 3;
    const CHAIN_GET_BACK_BUFFER: usize = 5;
    // The common compositor already fits the frame directly from the untouched game surface.
    let composed = LETTERBOX.lock().unwrap().as_ref().is_some_and(|l| l.chain==chain as usize);
    let clean = if composed { false } else { unsafe { border_begin(dev, Some(chain)) } };
    if let Some(path) = screenshot_due() {
        let get: unsafe extern "system" fn(P, u32, u32, *mut P) -> HRESULT = unsafe { std::mem::transmute(method(chain, CHAIN_GET_BACK_BUFFER)) };
        let mut back: P = std::ptr::null_mut();
        if unsafe { get(chain, 0, 0, &mut back) } >= 0 && !back.is_null() {
            if let Err(e) = unsafe { capture_surface(dev, back, &path) } {
                log!("screenshot: {path}: {e}");
            }
            unsafe { release(back) };
        }
    }
    let present: unsafe extern "system" fn(P, P, P, P, P, u32) -> HRESULT = unsafe { std::mem::transmute(method(chain, CHAIN_PRESENT)) };
    let hr = unsafe { present(chain, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0) };
    unsafe { border_end(dev, Some(chain), clean) };
    hr
}

/// [`PRESENTING`] set while a device `Present` runs.
struct PresentingGuard(bool);

impl PresentingGuard {
    fn new() -> Self {
        PresentingGuard(PRESENTING.with(|p| p.replace(true)))
    }
}

impl Drop for PresentingGuard {
    fn drop(&mut self) {
        let before = self.0;
        PRESENTING.with(|p| p.set(before));
    }
}

unsafe fn overlay_reset(dev: P) {
    border_reset();
    letterbox_reset();
    crate::shader_d3d9::reset();
    crate::rotate_d3d9::reset();
    let f = OVERLAY_RESET.load(Ordering::Relaxed);
    if f != 0 {
        let f: unsafe fn(P) = unsafe { std::mem::transmute(f) };
        unsafe { f(dev) };
    }
}

struct State {
    interval: Duration,
    last: Option<Instant>,
    count: u32,
    dir: String,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

unsafe fn method(obj: P, slot: usize) -> usize {
    unsafe { *(*(obj as *const *const usize)).add(slot) }
}

unsafe fn release(obj: P) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(method(obj, RELEASE)) };
        unsafe { f(obj) };
    }
}

unsafe fn patch(obj: P, slot: usize, replacement: usize, orig: &AtomicUsize) {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    if orig.load(Ordering::Relaxed) != 0 {
        return;
    }
    let entry = unsafe { (*(obj as *const *mut usize)).add(slot) };
    let mut old = 0;
    unsafe {
        VirtualProtect(entry.cast(), size_of::<usize>(), PAGE_READWRITE, &mut old);
        orig.store(*entry, Ordering::Relaxed);
        *entry = replacement;
        VirtualProtect(entry.cast(), size_of::<usize>(), old, &mut old);
    }
}

pub fn init() {
    let parse_size = |var| {
        std::env::var(var).ok().and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
        })
    };
    let size = parse_size("WAL_D3D9_FULLSCREEN_SIZE");
    *FULLSCREEN_SIZE.lock().unwrap() = size;
    *BORDERLESS_SIZE.lock().unwrap() = parse_size("WAL_D3D9_BORDERLESS_SIZE");
    let windowed_size = parse_size("WAL_D3D9_WINDOWED_SIZE");
    *WINDOWED_SIZE.lock().unwrap() = windowed_size;
    KEEP_WINDOW.store(std::env::var("WAL_D3D9_KEEP_WINDOW").is_ok_and(|v| v.trim() == "1"), Ordering::Relaxed);
    DESKTOP_WINDOW.store(std::env::var("WAL_D3D9_KEEP_WINDOW").is_ok_and(|v| v.trim() == "desktop"), Ordering::Relaxed);
    let aspect = d3d9_aspect();
    *ASPECT.lock().unwrap() = aspect;
    ASPECT_FIXED.store(aspect_setting().is_some(), Ordering::Relaxed);
    let source = std::env::var("WAL_D3D9_SOURCE").ok().and_then(|v| {
        let n: Vec<i32> = v.split(',').filter_map(|c| c.trim().parse().ok()).collect();
        (n.len() == 4 && n[2] > 0 && n[3] > 0).then(|| [n[0], n[1], n[0] + n[2], n[1] + n[3]])
    });
    *SOURCE.lock().unwrap() = source;
    let max_fps = std::env::var("WAL_D3D9_MAX_FPS").ok().and_then(|v| v.trim().parse::<f64>().ok()).filter(|f| *f > 0.0);
    *FRAME_PERIOD.lock().unwrap() = max_fps.map(|f| Duration::from_secs_f64(1.0 / f));
    let force = std::env::var("WAL_D3D9_FULLSCREEN").is_ok_and(|v| v == "1");
    FORCE_FULLSCREEN.store(force, Ordering::Relaxed);
    let secs = std::env::var("WAL_SCREENSHOT").ok().and_then(|v| v.parse::<f64>().ok());
    if let Some(secs) = secs {
        let dir = std::env::var("WAL_SCREENSHOT_DIR").unwrap_or_else(|_| ".".into());
        *STATE.lock().unwrap() = Some(State { interval: Duration::from_secs_f64(secs.max(0.5)), last: None, count: 0, dir });
    }
    let query_fix = std::env::var("WAL_D3D9_QUERY_FIX").is_ok_and(|v| v == "1");
    QUERY_FIX.store(query_fix, Ordering::Relaxed);
    let update_texture_fix = std::env::var("WAL_D3D9_UPDATE_TEXTURE_FIX").is_ok_and(|v| v == "1");
    UPDATE_TEXTURE_FIX.store(update_texture_fix, Ordering::Relaxed);
    let lock_slack = std::env::var("WAL_D3D9_LOCK_SLACK").is_ok_and(|v| v == "1");
    LOCK_SLACK.store(lock_slack, Ordering::Relaxed);
    let trace = std::env::var("WAL_D3D9_TRACE").is_ok_and(|v| v == "1");
    TRACE.store(trace, Ordering::Relaxed);
    let pow2 = std::env::var("WAL_D3D9_POW2").is_ok_and(|v| v == "1");
    POW2.store(pow2, Ordering::Relaxed);
    let multithreaded = std::env::var("WAL_D3D9_MULTITHREADED").is_ok_and(|v| v == "1");
    MULTITHREADED.store(multithreaded, Ordering::Relaxed);
    if crate::border::config().is_none() && !crate::shader::active() && secs.is_none() && size.is_none() && windowed_size.is_none() && aspect.is_none() && source.is_none() && max_fps.is_none() && !force && !query_fix && !update_texture_fix && !lock_slack && !trace && !pow2 && !multithreaded && !borderless() {
        return;
    }
    // the game and the DLLs of its directory (engines creating the device themselves), also
    // those it loads later (Ogre's RenderSystem_Direct3D9.dll, loaded by OgreMain.dll: Crazy
    // Speed Arcade)
    // Direct3DCreate9Ex too: games importing only the 9Ex entry point (Mario Kart GP DX)
    // never resolve Direct3DCreate9, so their devices would escape the shims.
    let hooks: [(&'static str, &'static str, usize, &'static AtomicUsize); 4] = [
        ("d3d9.dll", "Direct3DCreate9", create9 as *const () as usize, &ORIG_CREATE9),
        ("d3d9.dll", "Direct3DCreate9Ex", create9ex as *const () as usize, &ORIG_CREATE9EX),
        ("d3d8.dll", "Direct3DCreate8", d3d8::create8 as *const () as usize, &d3d8::ORIG_CREATE8),
        ("kernel32.dll", "GetProcAddress", get_proc_address as *const () as usize, &ORIG_GET_PROC_ADDRESS),
    ];
    for (dll, name, f, orig) in hooks {
        crate::late_hooks::hook(dll, name, f, orig);
    }
    log!("d3d9: shims enabled (screenshot every {secs:?}s, fullscreen size {size:?}, windowed size {windowed_size:?}, force fullscreen {force})");
}

/// Games loading d3d9/d3d8 at run time get the wrapped creation functions.
unsafe extern "system" fn get_proc_address(module: P, name: *const u8) -> usize {
    let orig: unsafe extern "system" fn(P, *const u8) -> usize =
        unsafe { std::mem::transmute(ORIG_GET_PROC_ADDRESS.load(Ordering::Relaxed)) };
    let f = unsafe { orig(module, name) };
    if f == 0 || (name as usize) >> 16 == 0 {
        return f; // not found, or by ordinal
    }
    let (slot, wrapper): (&AtomicUsize, usize) = match unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes() {
        b"Direct3DCreate9" => (&ORIG_CREATE9, create9 as *const () as usize),
        b"Direct3DCreate9Ex" => (&ORIG_CREATE9EX, create9ex as *const () as usize),
        b"Direct3DCreate8" => (&d3d8::ORIG_CREATE8, d3d8::create8 as *const () as usize),
        _ => return f,
    };
    if slot.swap(f, Ordering::Relaxed) == 0 {
        log!("d3d: shims on {} (GetProcAddress)", unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_string_lossy());
    }
    wrapper
}

unsafe extern "system" fn create9ex(sdk: u32, out: *mut P) -> HRESULT {
    let orig: unsafe extern "system" fn(u32, *mut P) -> HRESULT = unsafe { std::mem::transmute(ORIG_CREATE9EX.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(sdk, out) };
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        unsafe {
            patch(*out, D3D_CREATE_DEVICE, create_device as *const () as usize, &ORIG_CREATE_DEVICE);
            patch(*out, D3D_CREATE_DEVICE_EX, create_device_ex as *const () as usize, &ORIG_CREATE_DEVICE_EX);
            patch_modes(*out);
        }
    }
    hr
}

/// Device methods wrapped on every created device (9 and 9Ex devices share their vtable in
/// DXVK and wined3d).
unsafe fn wrap_device(dev: P) {
    // Windows' Direct3D 9: the device's vtable is its own copy (in the heap), copied again from
    // d3d9.dll's templates (Valve Limit R: the hooks gone after its first frames, Present never
    // reached): the templates get the same hooks
    let before = unsafe { vtable_snapshot(dev) };
    unsafe { wrap_device_slots(dev) };
    if let Some(before) = before {
        unsafe { patch_vtable_templates(dev, &before) };
    }
}

const VTABLE_SLOTS: usize = 119;

/// The device's vtable entries, when it lies outside d3d9.dll's image (a copy of a template).
unsafe fn vtable_snapshot(dev: P) -> Option<Vec<usize>> {
    if crate::registry::under_wine() {
        return None;
    }
    let (base, size) = d3d9_image()?;
    let vt = unsafe { *(dev as *const *const usize) };
    if (base..base + size).contains(&(vt as usize)) {
        return None;
    }
    Some(unsafe { std::slice::from_raw_parts(vt, VTABLE_SLOTS) }.to_vec())
}

/// d3d9.dll's image (base, size).
fn d3d9_image() -> Option<(usize, usize)> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
    let base = unsafe { GetModuleHandleA(c"d3d9.dll".as_ptr().cast()) } as usize;
    if base == 0 {
        return None;
    }
    // PE header: e_lfanew, then SizeOfImage at optional header + 56
    let pe = base + unsafe { ((base + 0x3c) as *const u32).read_unaligned() } as usize;
    let size = unsafe { ((pe + 24 + 56) as *const u32).read_unaligned() } as usize;
    Some((base, size))
}

/// The hooked slots (those changed since `before`) written in every d3d9.dll table with the
/// device's original IUnknown, Reset and Present entries.
unsafe fn patch_vtable_templates(dev: P, before: &[usize]) {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualProtect, VirtualQuery};
    let Some((base, size)) = d3d9_image() else { return };
    let vt = unsafe { *(dev as *const *const usize) };
    let now = unsafe { std::slice::from_raw_parts(vt, VTABLE_SLOTS) };
    let hooked: Vec<usize> = (0..VTABLE_SLOTS).filter(|&i| now[i] != before[i]).collect();
    if hooked.is_empty() {
        return;
    }
    let word = size_of::<usize>();
    let inside = |v: usize| (base..base + size).contains(&v);
    let key: Vec<usize> = (0..=DEV_PRESENT.max(DEV_RESET)).filter(|&i| inside(before[i])).collect();
    let mut found = 0;
    let mut addr = base;
    while addr < base + size {
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { VirtualQuery(addr as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
            break;
        }
        let start = info.BaseAddress as usize;
        let end = (start + info.RegionSize).min(base + size);
        // readable (Windows' DLLs keep their read-only data in .text)
        let readable = info.State == MEM_COMMIT && matches!(info.Protect & 0xff, 0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80);
        if readable {
            let mut p = start;
            while p + VTABLE_SLOTS * word <= end {
                let table = p as *mut usize;
                // the device's entries that are d3d9.dll's own (another hook may have replaced
                // some before ours: Gouketsuji Ichizoku's Type X2 build found no template, its
                // frames then never reached the payload); 8 of the first 18 at least
                let same = key.len() >= 8 && key.iter().all(|&i| unsafe { table.add(i).read() } == before[i]);
                if same {
                    for &i in &hooked {
                        let slot = unsafe { table.add(i) };
                        if unsafe { slot.read() } != before[i] {
                            continue;
                        }
                        let mut old = 0;
                        if unsafe { VirtualProtect(slot.cast(), word, PAGE_READWRITE, &mut old) } != 0 {
                            unsafe { slot.write(now[i]) };
                            unsafe { VirtualProtect(slot.cast(), word, old, &mut old) };
                        }
                    }
                    found += 1;
                    p += VTABLE_SLOTS * word;
                } else {
                    p += word;
                }
            }
        }
        addr = start + info.RegionSize;
    }
    log!("d3d9: device vtable copied from d3d9.dll: {found} template(s) hooked too ({} slots, {} of d3d9.dll's entries compared)", hooked.len(), key.len());
}

unsafe fn wrap_device_slots(dev: P) {
    unsafe {
        patch(dev, DEV_PRESENT, present as *const () as usize, &ORIG_PRESENT);
        patch(dev, DEV_RESET, reset as *const () as usize, &ORIG_RESET);
        // the implicit swap chain's Present too (swap chains share their vtable)
        const DEV_GET_SWAP_CHAIN: usize = 14;
        const CHAIN_PRESENT: usize = 3;
        let get: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = std::mem::transmute(method(dev, DEV_GET_SWAP_CHAIN));
        let mut chain: P = std::ptr::null_mut();
        if get(dev, 0, &mut chain) >= 0 && !chain.is_null() {
            patch(chain, CHAIN_PRESENT, chain_present as *const () as usize, &ORIG_CHAIN_PRESENT);
            release(chain);
        }
        if TRACE.load(Ordering::Relaxed) || POW2.load(Ordering::Relaxed) {
            patch(dev, DEV_GET_DEVICE_CAPS, dev_caps as *const () as usize, &ORIG_DEV_CAPS);
        }
        if TRACE.load(Ordering::Relaxed) || LOCK_SLACK.load(Ordering::Relaxed) {
            patch(dev, DEV_CREATE_TEXTURE, create_texture as *const () as usize, &ORIG_CREATE_TEXTURE);
        }
        if TRACE.load(Ordering::Relaxed) {
            patch(dev, DEV_SET_VIEWPORT, set_viewport as *const () as usize, &ORIG_SET_VIEWPORT);
        }
        if UPDATE_TEXTURE_FIX.load(Ordering::Relaxed) {
            patch(dev, DEV_UPDATE_TEXTURE, update_texture as *const () as usize, &ORIG_UPDATE_TEXTURE);
        }
        if QUERY_FIX.load(Ordering::Relaxed) {
            patch(dev, DEV_CREATE_QUERY, create_query as *const () as usize, &ORIG_CREATE_QUERY);
        }
        if crate::desktop::size().is_some() {
            patch(dev, DEV_GET_DISPLAY_MODE, dev_display_mode as *const () as usize, &ORIG_DEV_DISPLAY_MODE);
        }
    }
}

/// TextureCaps of the caps just read: logged, and power of two only with `WAL_D3D9_POW2`.
unsafe fn fix_caps(caps: *mut u32) {
    if caps.is_null() {
        return;
    }
    let tc = unsafe { caps.add(CAPS_TEXTURE_CAPS) };
    let old = unsafe { *tc };
    if POW2.load(Ordering::Relaxed) {
        unsafe { *tc |= D3DPTEXTURECAPS_POW2 | D3DPTEXTURECAPS_NONPOW2CONDITIONAL };
    }
    if TRACE.load(Ordering::Relaxed) {
        log!("d3d9: TextureCaps {old:#x} -> {:#x}", unsafe { *tc });
    }
}

unsafe extern "system" fn d3d_caps(d3d: P, adapter: u32, kind: u32, caps: *mut u32) -> HRESULT {
    let orig: unsafe extern "system" fn(P, u32, u32, *mut u32) -> HRESULT = unsafe { std::mem::transmute(ORIG_D3D_CAPS.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(d3d, adapter, kind, caps) };
    if hr < 0 {
        static LOGGED: AtomicUsize = AtomicUsize::new(0);
        if LOGGED.fetch_add(1, Ordering::Relaxed) < 4 {
            log!("d3d9: GetDeviceCaps adapter {adapter} type {kind} failed {hr:#x}");
        }
    } else if TRACE.load(Ordering::Relaxed) || POW2.load(Ordering::Relaxed) {
        unsafe { fix_caps(caps) };
    }
    hr
}

unsafe extern "system" fn dev_caps(dev: P, caps: *mut u32) -> HRESULT {
    let orig: unsafe extern "system" fn(P, *mut u32) -> HRESULT = unsafe { std::mem::transmute(ORIG_DEV_CAPS.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(dev, caps) };
    if hr >= 0 {
        unsafe { fix_caps(caps) };
    }
    hr
}

unsafe extern "system" fn create_texture(
    dev: P, w: u32, h: u32, levels: u32, usage: u32, format: u32, pool: u32, out: *mut P, shared: P,
) -> HRESULT {
    let orig: unsafe extern "system" fn(P, u32, u32, u32, u32, u32, u32, *mut P, P) -> HRESULT =
        unsafe { std::mem::transmute(ORIG_CREATE_TEXTURE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(dev, w, h, levels, usage, format, pool, out, shared) };
    if hr >= 0 && LOCK_SLACK.load(Ordering::Relaxed) && usage & D3DUSAGE_DYNAMIC != 0 && !out.is_null() && !unsafe { *out }.is_null() {
        unsafe { lock_slack::watch(*out) };
    }
    if !TRACE.load(Ordering::Relaxed) {
        return hr;
    }
    // the game's many small textures are noise: from 256 pixels
    if w >= 256 || h >= 256 {
        log!("d3d9: texture {w}x{h} levels {levels} usage {usage:#x} format {format} pool {pool}: {hr:#x}");
    }
    hr
}

const D3DUSAGE_DYNAMIC: u32 = 0x200;

/// `WAL_D3D9_LOCK_SLACK`: the dynamic textures' locks in buffers with room after the level.
mod lock_slack {
    use super::{HRESULT, P, patch};
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const TEX_GET_LEVEL_DESC: usize = 17;
    const TEX_LOCK_RECT: usize = 19;
    const TEX_UNLOCK_RECT: usize = 20;
    static ORIG_LOCK: AtomicUsize = AtomicUsize::new(0);
    static ORIG_UNLOCK: AtomicUsize = AtomicUsize::new(0);

    /// A locked level: the texture's memory and its size, the buffer the game got.
    struct Lock {
        bits: usize,
        size: usize,
        shadow: Vec<u8>,
    }

    /// The watched textures; their locked levels by (texture, level).
    static WATCHED: Mutex<Option<HashSet<usize>>> = Mutex::new(None);
    static LOCKS: Mutex<Option<HashMap<(usize, u32), Lock>>> = Mutex::new(None);

    /// The bytes of a locked level (its rows at their pitch) and the buffer given instead.
    pub(super) fn sizes(pitch: i32, height: u32) -> Option<(usize, usize)> {
        let size = usize::try_from(pitch).ok()?.checked_mul(height as usize)?;
        (size > 0).then_some((size, size * 2))
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn lock_buffer_sizes() {
            // a 360x288 L8 chroma plane at a 384-byte pitch: the 720-byte rows written fit
            let (size, room) = super::sizes(384, 288).unwrap();
            assert_eq!(size, 384 * 288);
            assert!(room >= 287 * 384 + 720);
            assert_eq!(super::sizes(-4, 10), None);
            assert_eq!(super::sizes(0, 10), None);
        }
    }

    pub(super) unsafe fn watch(tex: P) {
        WATCHED.lock().unwrap().get_or_insert_with(HashSet::new).insert(tex as usize);
        unsafe {
            patch(tex, TEX_LOCK_RECT, lock_rect as *const () as usize, &ORIG_LOCK);
            patch(tex, TEX_UNLOCK_RECT, unlock_rect as *const () as usize, &ORIG_UNLOCK);
        }
    }

    unsafe fn level_height(tex: P, level: u32) -> Option<u32> {
        // D3DSURFACE_DESC: Format, Type, Usage, Pool, MultiSampleType, MultiSampleQuality,
        // Width, Height
        let mut desc = [0u32; 8];
        let get: unsafe extern "system" fn(P, u32, *mut u32) -> HRESULT = unsafe { std::mem::transmute(super::method(tex, TEX_GET_LEVEL_DESC)) };
        (unsafe { get(tex, level, desc.as_mut_ptr()) } >= 0).then_some(desc[7])
    }

    /// D3DLOCKED_RECT: Pitch, pBits.
    unsafe extern "system" fn lock_rect(tex: P, level: u32, locked: *mut usize, rect: *const i32, flags: u32) -> HRESULT {
        let orig: unsafe extern "system" fn(P, u32, *mut usize, *const i32, u32) -> HRESULT = unsafe { std::mem::transmute(ORIG_LOCK.load(Ordering::Relaxed)) };
        let hr = unsafe { orig(tex, level, locked, rect, flags) };
        if hr < 0 || locked.is_null() || !rect.is_null() || !WATCHED.lock().unwrap().as_ref().is_some_and(|w| w.contains(&(tex as usize))) {
            return hr;
        }
        let pitch = unsafe { *locked } as i32;
        let bits = unsafe { *locked.add(1) };
        let Some((size, room)) = unsafe { level_height(tex, level) }.and_then(|h| sizes(pitch, h)) else { return hr };
        let mut locks = LOCKS.lock().unwrap();
        let lock = locks.get_or_insert_with(HashMap::new).entry((tex as usize, level)).or_insert_with(|| Lock { bits, size, shadow: Vec::new() });
        lock.bits = bits;
        lock.size = size;
        lock.shadow.resize(room, 0);
        // the level's contents, for a lock that only changes a part of it
        unsafe { std::ptr::copy_nonoverlapping(bits as *const u8, lock.shadow.as_mut_ptr(), size) };
        unsafe { *locked.add(1) = lock.shadow.as_mut_ptr() as usize };
        hr
    }

    unsafe extern "system" fn unlock_rect(tex: P, level: u32) -> HRESULT {
        let orig: unsafe extern "system" fn(P, u32) -> HRESULT = unsafe { std::mem::transmute(ORIG_UNLOCK.load(Ordering::Relaxed)) };
        if let Some(lock) = LOCKS.lock().unwrap().as_mut().and_then(|l| l.get_mut(&(tex as usize, level))) {
            if lock.bits != 0 {
                unsafe { std::ptr::copy_nonoverlapping(lock.shadow.as_ptr(), lock.bits as *mut u8, lock.size) };
                lock.bits = 0;
            }
        }
        unsafe { orig(tex, level) }
    }
}

/// D3DVIEWPORT9: X, Y, Width, Height, MinZ, MaxZ.
unsafe extern "system" fn set_viewport(dev: P, vp: *const u32) -> HRESULT {
    let orig: unsafe extern "system" fn(P, *const u32) -> HRESULT = unsafe { std::mem::transmute(ORIG_SET_VIEWPORT.load(Ordering::Relaxed)) };
    if !vp.is_null() {
        static LAST: Mutex<[u32; 4]> = Mutex::new([0; 4]);
        let v = unsafe { [*vp, *vp.add(1), *vp.add(2), *vp.add(3)] };
        let mut last = LAST.lock().unwrap();
        if *last != v {
            *last = v;
            log!("d3d9: viewport {}x{} at {},{}", v[2], v[3], v[0], v[1]);
        }
    }
    unsafe { orig(dev, vp) }
}

unsafe extern "system" fn create_query(dev: P, kind: u32, out: *mut P) -> HRESULT {
    let orig: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT =
        unsafe { std::mem::transmute(ORIG_CREATE_QUERY.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(dev, kind, out) };
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        unsafe { patch(*out, QUERY_GET_DATA, query_get_data as *const () as usize, &ORIG_QUERY_GET_DATA) };
    }
    hr
}

/// A refused `UpdateTexture` between 2D textures: the levels of the same size copied one by
/// one with `UpdateSurface`.
unsafe extern "system" fn update_texture(dev: P, src: P, dst: P) -> HRESULT {
    let orig: unsafe extern "system" fn(P, P, P) -> HRESULT = unsafe { std::mem::transmute(ORIG_UPDATE_TEXTURE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(dev, src, dst) };
    if hr >= 0 || src.is_null() || dst.is_null() {
        return hr;
    }
    unsafe {
        let get_type: unsafe extern "system" fn(P) -> u32 = std::mem::transmute(method(src, RES_GET_TYPE));
        let dst_type: unsafe extern "system" fn(P) -> u32 = std::mem::transmute(method(dst, RES_GET_TYPE));
        if get_type(src) != D3DRTYPE_TEXTURE || dst_type(dst) != D3DRTYPE_TEXTURE {
            return hr;
        }
        // D3DSURFACE_DESC: Format, Type, Usage, Pool, MultiSampleType, MultiSampleQuality, Width, Height
        let levels = |t: P| -> Vec<[u32; 8]> {
            let count: unsafe extern "system" fn(P) -> u32 = std::mem::transmute(method(t, TEX_GET_LEVEL_COUNT));
            let desc: unsafe extern "system" fn(P, u32, *mut [u32; 8]) -> HRESULT = std::mem::transmute(method(t, TEX_GET_LEVEL_DESC));
            (0..count(t)).map(|l| { let mut d = [0; 8]; desc(t, l, &mut d); d }).collect()
        };
        let (s, d) = (levels(src), levels(dst));
        // the destination's level of the source's top level size
        let Some(first) = s.first().and_then(|top| d.iter().position(|l| l[6..8] == top[6..8])) else {
            return hr;
        };
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            log!("d3d9: UpdateTexture refused ({hr:#x}): source {} levels {:?}, destination {} levels {:?}; copied level by level", s.len(), s[0], d.len(), d[0]);
        }
        let surface: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = std::mem::transmute(method(src, TEX_GET_SURFACE_LEVEL));
        let dst_surface: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = std::mem::transmute(method(dst, TEX_GET_SURFACE_LEVEL));
        let update: unsafe extern "system" fn(P, P, P, P, P) -> HRESULT = std::mem::transmute(method(dev, DEV_UPDATE_SURFACE));
        let mut result = 0;
        for (i, j) in (0..s.len()).zip(first..d.len()) {
            let (mut a, mut b): (P, P) = (std::ptr::null_mut(), std::ptr::null_mut());
            if surface(src, i as u32, &mut a) >= 0 && dst_surface(dst, j as u32, &mut b) >= 0 {
                let r = update(dev, a, std::ptr::null_mut(), b, std::ptr::null_mut());
                if r < 0 {
                    result = r;
                }
            }
            release(a);
            release(b);
        }
        result
    }
}

/// Query results (BOOL, UINT64, structures) into a scratch buffer, `size` bytes copied back.
unsafe extern "system" fn query_get_data(query: P, data: *mut u8, size: u32, flags: u32) -> HRESULT {
    let orig: unsafe extern "system" fn(P, *mut u8, u32, u32) -> HRESULT =
        unsafe { std::mem::transmute(ORIG_QUERY_GET_DATA.load(Ordering::Relaxed)) };
    if data.is_null() || size == 0 || size >= 64 {
        return unsafe { orig(query, data, size, flags) };
    }
    let mut buf = [0u8; 64];
    let hr = unsafe { orig(query, buf.as_mut_ptr(), size, flags) };
    if hr == 0 {
        // S_OK: data available (S_FALSE leaves the caller's buffer untouched)
        unsafe { std::ptr::copy_nonoverlapping(buf.as_ptr(), data, size as usize) };
    }
    hr
}

/// The fullscreen request's fields of the game's D3DPRESENT_PARAMETERS (format, Windowed,
/// refresh rate), saved before the payload makes them windowed and put back once Direct3D has
/// made the device: the game sees its own request. The Rumble Fish 2 compares Windowed with
/// the mode it chose on every frame: windowed, it reset its device on every frame until its
/// resources' release crashed (Game.exe+0x231e1).
struct Asked(P, [u32; 3]);

impl Asked {
    unsafe fn save(params: P, windowed_index: usize) -> Option<Asked> {
        let p = params as *const u32;
        if params.is_null() || unsafe { *p.add(windowed_index) } != 0 {
            return None;
        }
        Some(Asked(params, unsafe { [*p.add(2), *p.add(windowed_index), *p.add(windowed_index + 4)] }))
    }

    unsafe fn restore(self, windowed_index: usize) {
        let p = self.0 as *mut u32;
        unsafe {
            *p.add(2) = self.1[0];
            *p.add(windowed_index) = self.1[1];
            *p.add(windowed_index + 4) = self.1[2];
        }
    }
}

unsafe extern "system" fn create_device_ex(d3d: P, adapter: u32, kind: u32, window: P, flags: u32, params: P, mode: P, out: *mut P) -> HRESULT {
    let orig: unsafe extern "system" fn(P, u32, u32, P, u32, P, P, *mut P) -> HRESULT =
        unsafe { std::mem::transmute(ORIG_CREATE_DEVICE_EX.load(Ordering::Relaxed)) };
    FOCUS_WINDOW.store(window as usize, Ordering::Relaxed);
    let asked = unsafe { Asked::save(params, D3D9_WINDOWED) };
    unsafe { override_size(params) };
    unsafe { crate::rotate_d3d9::prepare(params, window) };
    let mut fallback = DisplayModeEx::default();
    let mode = unsafe { fullscreen_mode(params, mode, &mut fallback) };
    let hr = unsafe { orig(d3d, adapter, kind, window, flags, params, mode, out) };
    let hr = unsafe { asked_again("CreateDeviceEx", hr, params, window, || orig(d3d, adapter, kind, window, flags, params, mode, out)) };
    let hr = unsafe { restored_after(hr, asked, |hr| create_device_ex_done(hr, window, flags, params, out)) };
    hr
}

unsafe fn create_device_ex_done(hr: HRESULT, window: P, flags: u32, params: P, out: *mut P) -> HRESULT {
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        unsafe {
            remember_window(params, window);
            show_device_window();
            cover_borderless(DEVICE_WINDOW.load(Ordering::Relaxed) as P);
            wrap_device(*out);
            patch(*out, DEV_PRESENT_EX, present_ex as *const () as usize, &ORIG_PRESENT_EX);
            patch(*out, DEV_RESET_EX, reset_ex as *const () as usize, &ORIG_RESET_EX);
        }
    } else {
        unsafe { log_failure(hr, params, flags) };
    }
    hr
}

unsafe extern "system" fn present_ex(dev: P, src: P, dst: P, window: P, dirty: P, flags: u32) -> HRESULT {
    pace_present();
    count_present();
    let composed = unsafe { draw_overlay(dev, window) };
    if composed.is_none() {
        unsafe { maybe_capture(dev) };
    }
    let orig: unsafe extern "system" fn(P, P, P, P, P, u32) -> HRESULT = unsafe { std::mem::transmute(ORIG_PRESENT_EX.load(Ordering::Relaxed)) };
    if let Some(chain) = composed {
        return unsafe { present_overlay(dev, chain) };
    }
    // `WAL_ROTATE`: the picture turned in a screen-sized swap chain of its own
    if let Some(chain) = unsafe { crate::rotate_d3d9::compose(dev, window, DEVICE_WINDOW.load(Ordering::Relaxed) as P) } {
        return unsafe { present_overlay(dev, chain) };
    }
    let framed = unsafe { framed_destination(dst) };
    if (dst.is_null() || framed.is_some())
        && let Some(chain) = unsafe { letterbox(dev, src, window, framed) }
    {
        return unsafe { present_overlay(dev, chain) };
    }
    let (src, dst) = whole_window(src, dst);
    let mut rect = [0i32; 4];
    let dst = unsafe { aspect_rect(dst, window, &mut rect) };
    let mut source = [0i32; 4];
    let src = source_rect(src, &mut source);
    let clean = unsafe { border_begin(dev, None) };
    let hr = unsafe { orig(dev, src, dst, window, dirty, flags) };
    unsafe { border_end(dev, None, clean) };
    hr
}

/// D3DDISPLAYMODEEX
#[repr(C)]
#[derive(Default)]
struct DisplayModeEx {
    size: u32,
    width: u32,
    height: u32,
    refresh: u32,
    format: u32,
    scanline_ordering: u32,
}

/// 9Ex fullscreen devices need a display mode: games made fullscreen by the shims pass none.
unsafe fn fullscreen_mode(params: P, mode: P, fallback: &mut DisplayModeEx) -> P {
    if params.is_null() { return mode; }
    let p = params as *const u32;
    if unsafe { *p.add(D3D9_WINDOWED) } != 0 { return std::ptr::null_mut(); }
    if !mode.is_null() { return mode; }
    unsafe {
        // display modes have no alpha: A8R8G8B8 back buffers are shown in X8R8G8B8
        let format = if *p.add(2) == D3DFMT_A8R8G8B8 { D3DFMT_X8R8G8B8 } else { *p.add(2) };
        *fallback = DisplayModeEx { size: 24, width: *p, height: *p.add(1), refresh: *p.add(D3D9_WINDOWED+4), format, scanline_ordering: 1 };
    }
    fallback as *mut DisplayModeEx as P
}

unsafe extern "system" fn reset_ex(dev: P, params: P, mode: P) -> HRESULT {
    unsafe { overlay_reset(dev) };
    let asked = unsafe { Asked::save(params, D3D9_WINDOWED) };
    unsafe { override_size(params) };
    unsafe { crate::rotate_d3d9::prepare(params, FOCUS_WINDOW.load(Ordering::Relaxed) as P) };
    let mut fallback = DisplayModeEx::default();
    let mode = unsafe { fullscreen_mode(params, mode, &mut fallback) };
    let orig: unsafe extern "system" fn(P, P, P) -> HRESULT = unsafe { std::mem::transmute(ORIG_RESET_EX.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(dev, params, mode) };
    cover_after_reset(hr, asked.is_some());
    unsafe { restored_after(hr, asked, |hr| hr) }
}

/// A full screen `Reset` made borderless: the window placed over its picture again (Pop Moto's
/// 640x480 device reset to 1280x720: its window, centred by the game at that size, kept it,
/// the desktop around it on native Windows).
fn cover_after_reset(hr: HRESULT, asked_fullscreen: bool) {
    if covers_again(hr, asked_fullscreen, BORDERLESS_COVER.load(Ordering::Relaxed)) {
        cover_borderless(DEVICE_WINDOW.load(Ordering::Relaxed) as P);
    }
}

fn covers_again(hr: HRESULT, asked_fullscreen: bool, borderless: bool) -> bool {
    hr >= 0 && asked_fullscreen && borderless
}

/// `done` (what follows the call, reading the parameters as Direct3D got them), then the game's
/// fullscreen request put back ([`Asked`]).
unsafe fn restored_after(hr: HRESULT, asked: Option<Asked>, done: impl FnOnce(HRESULT) -> HRESULT) -> HRESULT {
    let hr = done(hr);
    if let Some(a) = asked {
        unsafe { a.restore(D3D9_WINDOWED) };
    }
    hr
}

/// Next screenshot path when one is due (`WAL_SCREENSHOT`; Direct3D 11: `pointer_d3d11`).
pub(crate) fn screenshot_due() -> Option<String> {
    let mut state = STATE.lock().unwrap();
    match state.as_mut() {
        Some(s) if s.last.is_none_or(|t| t.elapsed() >= s.interval) => {
            s.last = Some(Instant::now());
            s.count += 1;
            Some(format!("{}\\shot-{:04}.bmp", s.dir, s.count))
        }
        _ => None,
    }
}

/// D3DPRESENT_PARAMETERS: back buffer size at +0/+4, Windowed at +8 dwords... (x86 layout:
/// Width, Height, Format, Count, MultiSample, MultiSampleQuality, SwapEffect, hDeviceWindow,
/// Windowed, ...). Direct3D 8 has no MultiSampleQuality: Windowed is dword 7.
unsafe fn override_size(params: P) {
    unsafe { override_size_at(params, D3D9_WINDOWED) }
}

/// Format is dword 2 and FullScreen_RefreshRateInHz is 4 dwords after Windowed in both layouts.
unsafe fn override_size_at(params: P, windowed_index: usize) {
    if params.is_null() {
        return;
    }
    let p = params as *mut u32;
    let hwnd_index = if windowed_index == d3d8::WINDOWED { 6 } else { D3D9_HWND };
    if crate::border::config().is_some() && unsafe { *p == 0 || *p.add(1) == 0 } {
        // a back buffer of the window's size, the window forced to the screen for the Sinden
        // frame: the size the game gave its window (SEGA Golden Gun: 0x0 in a 1360x768 window,
        // its picture drawn at that size in a corner of a screen-sized back buffer otherwise)
        let window = match unsafe { *(p.add(hwnd_index).cast::<usize>()) } {
            0 => FOCUS_WINDOW.load(Ordering::Relaxed),
            hwnd => hwnd,
        };
        if let Some((w, h)) = crate::window::requested(window as P) {
            unsafe {
                *p = w;
                *p.add(1) = h;
            }
            log!("d3d: back buffer 0x0 -> {w}x{h} (the game's window size, Sinden frame)");
        }
    }
    if FORCE_FULLSCREEN.load(Ordering::Relaxed) && unsafe { *p.add(windowed_index) } != 0 {
        let (mut w, mut h) = unsafe { (*p, *p.add(1)) };
        if w == 0 || h == 0 {
            // a back buffer of the window's size (SEGA Golden Gun: 0x0 in a 1360x768 window):
            // fullscreen needs it explicit
            let window = match unsafe { *(p.add(hwnd_index).cast::<usize>()) } {
                0 => FOCUS_WINDOW.load(Ordering::Relaxed),
                hwnd => hwnd,
            };
            let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
            if window != 0 && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(window as P, &mut r) } != 0 {
                (w, h) = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
                unsafe {
                    *p = w;
                    *p.add(1) = h;
                }
            }
        }
        // a helper's tiny device stays windowed (After Dark's videos: 8x8 devices of the video
        // renderer, made fullscreen they took the screen from the game's device)
        if w >= 128 && h >= 128 {
            unsafe {
                *p.add(windowed_index) = 0;
                if *p.add(2) == 0 {
                    *p.add(2) = D3DFMT_X8R8G8B8; // D3DFMT_UNKNOWN is windowed only
                }
                if *p.add(windowed_index + 4) == 0 {
                    *p.add(windowed_index + 4) = 60;
                }
            }
            log!("d3d: windowed {w}x{h} device made fullscreen");
        }
    }
    if let Some((w, h)) = *WINDOWED_SIZE.lock().unwrap() {
        let (old_w, old_h, old_windowed) = unsafe { (*p, *p.add(1), *p.add(windowed_index)) };
        unsafe {
            *p = w;
            *p.add(1) = h;
            make_windowed(params, windowed_index);
        }
        log!("d3d: back buffer {old_w}x{old_h} (windowed {old_windowed}) -> windowed {w}x{h}");
    }
    // the Sinden frame, the shader chain: drawn in the letterbox's additional swap chain, which
    // a fullscreen device refuses (DXVK: D3DERR_INVALIDCALL, Contra: Evolution's Reset)
    if crate::border::config().is_some() || crate::shader::active() {
        unsafe { make_windowed(params,windowed_index) };
    }
    if borderless() && unsafe { *p.add(windowed_index) } == 0 && let Some((w, h)) = *BORDERLESS_SIZE.lock().unwrap() {
        let (old_w, old_h) = unsafe { (*p, *p.add(1)) };
        unsafe {
            *p = w;
            *p.add(1) = h;
        }
        log!("d3d: borderless back buffer {old_w}x{old_h} -> {w}x{h}");
    }
    if borderless() && WINDOWED_SIZE.lock().unwrap().is_none() {
        if unsafe { *p == 0 || *p.add(1) == 0 } {
            // the window's size: the size the game gave it (the window itself is made
            // screen-sized), else its client area
            let window = match unsafe { *(p.add(hwnd_index).cast::<usize>()) } {
                0 => FOCUS_WINDOW.load(Ordering::Relaxed),
                hwnd => hwnd,
            };
            let size = crate::window::requested(window as P).or_else(|| {
                let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
                (window != 0 && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(window as P, &mut r) } != 0)
                    .then(|| ((r.right - r.left) as u32, (r.bottom - r.top) as u32))
            });
            if let Some((w, h)) = size.filter(|&(w, h)| w > 0 && h > 0) {
                unsafe {
                    *p = w;
                    *p.add(1) = h;
                }
                log!("d3d: back buffer 0x0 -> {w}x{h} (the game's window size)");
            }
        }
        let (w, h) = unsafe { (*p, *p.add(1)) };
        // a helper's tiny device left alone (a video renderer's 8x8), and a placeholder
        // window's (Unity's first 320x240 window, 180x135 in a portrait game desktop: Crossy
        // Road's window procedure crashed when the cover resized it during `CreateDevice`)
        if covers_device(w, h) {
            if unsafe { *p.add(windowed_index) } == 0 {
                unsafe { make_windowed(params, windowed_index) };
                log!("d3d: fullscreen {w}x{h} device made windowed, borderless over the screen");
            }
            // its window placed over the picture's rectangle once the device is made
            BORDERLESS_COVER.store(true, Ordering::Relaxed);
            *BORDERLESS_PICTURE.lock().unwrap() = Some((w, h));
            borderless_aspect(w, h);
        }
    }
    let windowed = unsafe { *p.add(windowed_index) } != 0;
    if !windowed && let Some((w, h)) = *FULLSCREEN_SIZE.lock().unwrap() {
        let (old_w, old_h) = unsafe { (*p, *p.add(1)) };
        unsafe {
            *p = w;
            *p.add(1) = h;
        }
        log!("d3d9: fullscreen back buffer {old_w}x{old_h} -> {w}x{h}");
    }
    if !windowed && WINDOWED_FALLBACK.load(Ordering::Relaxed) {
        unsafe { make_windowed(params, windowed_index) };
    }
}

/// Direct3D 8 dynamic textures created with D3DUSAGE_SOFTWAREPROCESSING added (set before the
/// game's device): the Raw Thrills `sdaemon.exe` racing games on native Windows drivers.
pub fn d3d8_software_dynamic_textures() {
    d3d8::SOFTWARE_DYNAMIC.store(true, Ordering::Relaxed);
}

/// A device the borderless cover takes: at least 320x240.
fn covers_device(w: u32, h: u32) -> bool {
    w >= 320 && h >= 240
}

#[cfg(test)]
mod window_thread_tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn own_window_now_other_later() {
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow};
        let atom = crate::window::register_test_class("WalWindowThreadTest");
        let hwnd = unsafe { CreateWindowExW(0, atom as usize as *const u16, std::ptr::null(), 0, 0, 0, 10, 10, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null()) };
        assert!(!hwnd.is_null());
        static RAN_ON: AtomicU32 = AtomicU32::new(0);
        super::on_window_thread(hwnd as _, |_| RAN_ON.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst));
        assert_eq!(RAN_ON.load(Ordering::SeqCst), unsafe { GetCurrentThreadId() });
        // from another thread: not run there (it would wait for this thread's messages)
        let window = hwnd as usize;
        let other = std::thread::spawn(move || {
            assert!(super::other_threads_window(window as _));
            unsafe { GetCurrentThreadId() }
        })
        .join()
        .unwrap();
        assert_ne!(other, unsafe { GetCurrentThreadId() });
        unsafe { DestroyWindow(hwnd) };
    }
}

#[cfg(test)]
mod ten_bit_tests {
    #[test]
    fn channels_kept_high_bits() {
        // red full, green half, blue none, alpha set
        let v = 0b11 << 30 | 0x3ff << 20 | 0x200 << 10;
        assert_eq!(super::bgrx_from_10bit(v), [0, 0x80, 0xff, 0]);
        assert!(super::supported(35));
    }
}

#[cfg(test)]
mod cover_tests {
    use super::covers_device;

    #[test]
    fn pending_cover_placed_once() {
        use std::sync::atomic::Ordering;
        // no picture yet: nothing placed, the slot emptied all the same
        super::PENDING_COVER.store(0x1234, Ordering::Relaxed);
        super::cover_pending();
        assert_eq!(super::PENDING_COVER.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn covered_again_after_a_borderless_full_screen_reset() {
        assert!(super::covers_again(0, true, true));
        assert!(!super::covers_again(0, false, true)); // a windowed reset: the game's window
        assert!(!super::covers_again(0, true, false));
        assert!(!super::covers_again(-1, true, true));
    }

    #[test]
    fn tiny_and_placeholder_devices_left_alone() {
        assert!(!covers_device(8, 8));
        assert!(!covers_device(180, 135));
        assert!(covers_device(320, 240));
        assert!(covers_device(1080, 1920));
    }
}

/// `WAL_D3D9_WINDOWED_SIZE` set by a board (the size it gave the game), before the game's
/// device; the profile's `WAL_D3D9_WINDOWED_SIZE` wins.
pub fn set_windowed_size(w: u32, h: u32) {
    let mut size = WINDOWED_SIZE.lock().unwrap();
    if size.is_none() {
        *size = Some((w, h));
        log!("d3d9: windowed size {w}x{h}");
    }
}

/// `WAL_D3D_BORDERLESS=1`.
pub fn borderless() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("WAL_D3D_BORDERLESS").is_ok_and(|v| v.trim() == "1"))
}

/// `WAL_D3D_BORDERLESS`: the picture's aspect from a `w`x`h` back buffer (the profile's
/// `WAL_D3D9_ASPECT` wins): kept, unless `WAL_KEEP_ASPECT_RATIO=0` stretches a game that is not
/// 4:3 (logged when it changes).
fn borderless_aspect(w: u32, h: u32) {
    if ASPECT_FIXED.load(Ordering::Relaxed) {
        return;
    }
    let stretch = std::env::var("WAL_KEEP_ASPECT_RATIO").is_ok_and(|v| v.trim() == "0") && w * 3 != h * 4;
    let aspect = (!stretch).then_some((w, h));
    let mut current = BORDERLESS_ASPECT.lock().unwrap();
    if *current != aspect {
        match aspect {
            Some(_) => log!("d3d: picture kept at {w}:{h} on the screen"),
            None => log!("d3d: {w}x{h} picture stretched over the screen"),
        }
        *current = aspect;
    }
}

/// `WAL_D3D_BORDERLESS`: the device's top-level window made a borderless popup over its
/// picture's rectangle of the screen ([`cover_aspect`]).
///
/// Native Windows: placed at the device's first `Present`, not in `CreateDevice`: the game's
/// window procedure gets the move and size messages at once, before the game has its device
/// (Otomedius, Silent Hill The Arcade: null reads in their `WM_MOVE` / `WM_SIZE`).
pub(crate) fn cover_borderless(hwnd: P) {
    if !BORDERLESS_COVER.load(Ordering::Relaxed) || hwnd.is_null() || !unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetParent(hwnd as _) }.is_null() {
        return;
    }
    if !crate::registry::under_wine() {
        PENDING_COVER.store(hwnd as usize, Ordering::Relaxed);
        // no `Present` seen a second later: placed all the same (KOF Maximum Impact
        // Regulation A on Windows' d3d8: no `Present` reached the hook, its 640x480 picture
        // stretched over the whole 16:9 screen from its first logo)
        let window = hwnd as usize;
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            if PENDING_COVER.compare_exchange(window, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
                log!("d3d: no Present a second after the device: its window placed now");
                cover_now(window as P);
            }
        });
        return;
    }
    cover_now(hwnd);
}

fn cover_now(hwnd: P) {
    // (the lock not held while the window is placed: its `WM_SIZE` makes Silent Hill: The
    // Arcade reset its device, whose `Reset` takes it: the game hung before its first frame)
    let picture = *BORDERLESS_PICTURE.lock().unwrap();
    if let Some((w, h)) = picture {
        unsafe { cover_aspect(hwnd, w, h) };
    }
}

/// The window [`cover_borderless`] places at the next `Present` (native Windows).
static PENDING_COVER: AtomicUsize = AtomicUsize::new(0);

fn cover_pending() {
    let hwnd = PENDING_COVER.swap(0, Ordering::Relaxed);
    if hwnd != 0 {
        cover_now(hwnd as P);
    }
}

/// Present parameters made windowed, same back buffer (Direct3D stretches it to the window).
unsafe fn make_windowed(params: P, windowed_index: usize) {
    let p = params as *mut u32;
    unsafe {
        // a fullscreen back buffer of 16 or 24 bits (D3DFMT_R8G8B8, R5G6B5, X1R5G5B5,
        // A1R5G5B5, A4R4G4B4, X4R4G4B4): a window on a 32-bit desktop presents none, the
        // windowed device is not made (native Direct3D 8/9)
        if *p.add(windowed_index) == 0 && matches!(*p.add(2), 20 | 23 | 24 | 25 | 26 | 30) {
            log!("d3d: fullscreen back buffer format {} -> X8R8G8B8 (windowed)", *p.add(2));
            *p.add(2) = D3DFMT_X8R8G8B8;
        }
        *p.add(windowed_index) = 1;
        *p.add(windowed_index + 4) = 0; // refresh rate: 0 when windowed
        // Direct3D 8: FullScreen_PresentationInterval must be 0 when windowed (SuperCars asked
        // 1: D3DERR_INVALIDCALL); Direct3D 9's PresentationInterval stays
        if windowed_index == d3d8::WINDOWED {
            *p.add(windowed_index + 5) = 0;
        }
    }
}

/// A failed fullscreen device creation: retried windowed, the game window made a borderless
/// window over the whole screen. True when `params` were changed (worth a retry).
unsafe fn fullscreen_fallback(hr: HRESULT, params: P, windowed_index: usize, device_window_index: usize, focus: P) -> bool {
    if params.is_null() || unsafe { *(params as *const u32).add(windowed_index) } != 0 {
        return false;
    }
    let p = params as *const u32;
    let (w, h) = unsafe { (*p, *p.add(1)) };
    WINDOWED_FALLBACK.store(true, Ordering::Relaxed);
    unsafe { make_windowed(params, windowed_index) };
    let device_window = unsafe { *(p.add(device_window_index).cast::<usize>()) } as P;
    let hwnd = if device_window.is_null() { focus } else { device_window };
    unsafe { cover_screen(hwnd) };
    log!("d3d: fullscreen {w}x{h} device failed ({hr:#x}): windowed {w}x{h} device over the whole screen");
    true
}

/// `WAL_D3D_BORDERLESS`, a picture Direct3D stretches to its whole window (d3d8, d3d9, DXGI): `hwnd`
/// a borderless window over the largest centered rectangle of the `w`x`h` picture's aspect
/// ([`borderless_aspect`]), black strips around it; the whole screen when stretched.
/// The window borderless mode enlarged and its picture's size (hwnd, width << 32 | height).
static COVERED: Mutex<Option<(usize, u32, u32)>> = Mutex::new(None);

/// The client size a window made screen-sized keeps for its game: its picture's (Source engine
/// games set their viewport from it: a screen-sized one on a 1360x768 back buffer, its top left
/// shown).
pub(crate) fn covered_client(hwnd: P) -> Option<(u32, u32)> {
    (*COVERED.lock().unwrap()).filter(|c| c.0 == hwnd as usize).map(|c| (c.1, c.2))
}

pub(crate) unsafe fn cover_aspect(hwnd: P, w: u32, h: u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetSystemMetrics, GetWindowLongW, HWND_TOP, SM_CXSCREEN, SM_CYSCREEN, SWP_FRAMECHANGED, SWP_SHOWWINDOW,
        SetWindowLongW, SetWindowPos, WS_CAPTION, WS_POPUP, WS_THICKFRAME,
    };
    if hwnd.is_null() {
        return;
    }
    if w >= 128 && h >= 128 {
        borderless_aspect(w, h);
        *COVERED.lock().unwrap() = Some((hwnd as usize, w, h));
    }
    let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    // (the profile's `WAL_D3D9_ASPECT` letterboxes in the device's present: the whole screen)
    // (`WAL_ROTATE` lays the turned picture and its bezel out over the window: the whole screen
    // too; fitted to the picture, Raiden III's and KOF Sky Stage's were drawn in a 4:3 window,
    // the desktop beside it)
    let composed = crate::rotate::angle().is_some() || crate::rotate_d3d9::screens().is_some();
    let aspect = if ASPECT_FIXED.load(Ordering::Relaxed) || composed { None } else { *BORDERLESS_ASPECT.lock().unwrap() };
    let [l, t, r, b] = match aspect {
        // within 1% of the screen's aspect: the whole screen (Magician's Dead's 1360x768 kept
        // 4-pixel strips beside a 1912x1080 window, which Windows kept its taskbar over)
        Some((aw, ah)) if (aw as f64 / ah as f64 - sw as f64 / sh as f64).abs() * (sh as f64 / sw as f64) < 0.01 => [0, 0, sw, sh],
        Some((aw, ah)) => fit(sw, sh, aw, ah),
        None => [0, 0, sw, sh],
    };
    crate::window::retarget(l, t, r - l, b - t);
    let full = (r - l, b - t) == (sw, sh);
    let topmost = borderless_topmost();
    on_window_thread(hwnd, move |hwnd| unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(hwnd, GWL_STYLE, ((style & !(WS_CAPTION | WS_THICKFRAME)) | WS_POPUP) as i32);
        let after = if topmost { windows_sys::Win32::UI::WindowsAndMessaging::HWND_TOPMOST } else { HWND_TOP };
        SetWindowPos(hwnd, after, l, t, r - l, b - t, SWP_SHOWWINDOW | SWP_FRAMECHANGED);
        if !full {
            crate::bezel::black_strips();
            // Windows keeps its taskbar over an active window smaller than the screen
            crate::window::mark_fullscreen(hwnd);
        }
    });
    log!("d3d: window {hwnd:?} at {l},{t} {}x{} for its {w}x{h} picture", r - l, b - t);
}

/// `WAL_D3D_TOPMOST=1`, native Windows: the borderless window of a fullscreen device made
/// topmost, over the other topmost windows as an exclusive fullscreen device was. Twisted's and
/// Need for Speed Carbon's races (`NSR_S1.exe`, `CarbonReleaseorig.exe`) stayed under their
/// frontend's topmost AnarkMediaPlayer window: the race ran, the frontend's logo showed.
fn borderless_topmost() -> bool {
    !crate::registry::under_wine() && std::env::var("WAL_D3D_TOPMOST").is_ok_and(|v| v == "1")
}

/// Whether a window is another thread's (its style and position changes wait for that thread's
/// messages).
fn other_threads_window(hwnd: P) -> bool {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let owner = unsafe { GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) };
    owner != 0 && owner != unsafe { GetCurrentThreadId() }
}

/// `change` run now on the window's own thread, else on a thread of its own: a style or
/// position change of another thread's window waits for that thread's messages (Arctic
/// Thunder's drawing thread presents first while its main thread sleeps until that thread is
/// set up, no message read: both stuck, its watchdog ended the game, exit code 3).
fn on_window_thread(hwnd: P, change: impl FnOnce(P) + Send + 'static) {
    if !other_threads_window(hwnd) {
        change(hwnd);
        return;
    }
    let window = hwnd as usize;
    std::thread::spawn(move || change(window as P));
}

/// `hwnd` as a borderless window covering the primary screen.
pub(crate) unsafe fn cover_screen(hwnd: P) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetSystemMetrics, GetWindowLongW, HWND_TOP, SM_CXSCREEN, SM_CYSCREEN, SWP_FRAMECHANGED, SWP_SHOWWINDOW,
        SetWindowLongW, SetWindowPos, WS_CAPTION, WS_POPUP, WS_THICKFRAME,
    };
    if hwnd.is_null() {
        return;
    }
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    on_window_thread(hwnd, move |hwnd| unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(hwnd, GWL_STYLE, ((style & !(WS_CAPTION | WS_THICKFRAME)) | WS_POPUP) as i32);
        SetWindowPos(hwnd, HWND_TOP, 0, 0, w, h, SWP_SHOWWINDOW | SWP_FRAMECHANGED);
    });
}

unsafe extern "system" fn reset(dev: P, params: P) -> HRESULT {
    unsafe { overlay_reset(dev) };
    let asked = unsafe { Asked::save(params, D3D9_WINDOWED) };
    unsafe { override_size(params) };
    unsafe { crate::rotate_d3d9::prepare(params, FOCUS_WINDOW.load(Ordering::Relaxed) as P) };
    if unsafe { reset_skipped(dev, params) } {
        return unsafe { restored_after(0, asked, |hr| hr) };
    }
    let orig: unsafe extern "system" fn(P, P) -> HRESULT = unsafe { std::mem::transmute(ORIG_RESET.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(dev, params) };
    if hr != 0 {
        unsafe { log_call_failure("Reset", hr, params, 0) };
    }
    cover_after_reset(hr, asked.is_some());
    unsafe { restored_after(hr, asked, |hr| hr) }
}

/// `WAL_D3D9_RESET_SKIP=1`: a `Reset` to a windowed back buffer no larger not done, the device
/// keeps its back buffer (the game draws over its whole size, scaled to the window). The King
/// of Fighters XIII creates its device at the desktop's size and resets it to 1280x720: Windows' Direct3D 9 refused it (D3DERR_INVALIDCALL: resources of the
/// default pool still held, which DXVK lets go), the device lost, a small picture.
unsafe fn reset_skipped(dev: P, params: P) -> bool {
    if params.is_null() || !std::env::var("WAL_D3D9_RESET_SKIP").is_ok_and(|v| v.trim() == "1") {
        return false;
    }
    let p = params as *const u32;
    let (w, h, windowed) = unsafe { (*p, *p.add(1), *p.add(8)) };
    if windowed == 0 || w == 0 || h == 0 {
        return false;
    }
    // the back buffer's size (IDirect3DDevice9::GetBackBuffer, IDirect3DSurface9::GetDesc:
    // Width at 24, Height at 28)
    const DEV_GET_BACK_BUFFER: usize = 18;
    const SURFACE_GET_DESC: usize = 12;
    let get: unsafe extern "system" fn(P, u32, u32, u32, *mut P) -> HRESULT = unsafe { std::mem::transmute(method(dev, DEV_GET_BACK_BUFFER)) };
    let mut back: P = std::ptr::null_mut();
    if unsafe { get(dev, 0, 0, 0, &mut back) } < 0 || back.is_null() {
        return false;
    }
    let mut desc = [0u32; 8];
    let describe: unsafe extern "system" fn(P, *mut u32) -> HRESULT = unsafe { std::mem::transmute(method(back, SURFACE_GET_DESC)) };
    let ok = unsafe { describe(back, desc.as_mut_ptr()) } >= 0;
    unsafe { release(back) };
    let (bw, bh) = (desc[6], desc[7]);
    if !ok || w > bw || h > bh {
        return false;
    }
    log!("d3d9: Reset to {w}x{h} not done: the {bw}x{bh} back buffer kept");
    true
}

/// D3DDISPLAYMODE.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct DisplayMode {
    width: u32,
    height: u32,
    refresh: u32,
    format: u32,
}

/// The monitor's mode count, and whether the windowed size (60 Hz) must be added to its modes.
unsafe fn modes_missing_windowed(d3d: P, adapter: u32, format: u32) -> (u32, Option<(u32, u32)>) {
    let count: unsafe extern "system" fn(P, u32, u32) -> u32 = unsafe { std::mem::transmute(ORIG_MODE_COUNT.load(Ordering::Relaxed)) };
    let enumerate: unsafe extern "system" fn(P, u32, u32, u32, *mut DisplayMode) -> HRESULT =
        unsafe { std::mem::transmute(ORIG_ENUM_MODES.load(Ordering::Relaxed)) };
    let n = unsafe { count(d3d, adapter, format) };
    let Some((w, h)) = *WINDOWED_SIZE.lock().unwrap() else { return (n, None) };
    if adapter != 0 {
        return (n, None);
    }
    let has = (0..n).any(|i| {
        let mut m = DisplayMode::default();
        let ok = unsafe { enumerate(d3d, adapter, format, i, &mut m) } >= 0;
        ok && (m.width, m.height, m.refresh) == (w, h, 60)
    });
    (n, (!has).then_some((w, h)))
}

static MODE_ADDED_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `WAL_DESKTOP_SIZE` (no windowed size): the primary adapter's only display mode is the game's
/// desktop (60 Hz), as GDI's (`desktop.rs`). Crossy Road (Unity 5.1, Direct3D 9) takes its start
/// size (1080x1920) only from these modes, else its default 1024x768.
fn desktop_only_mode(adapter: u32) -> Option<(u32, u32)> {
    if adapter != 0 || WINDOWED_SIZE.lock().unwrap().is_some() {
        return None;
    }
    crate::desktop::size().map(|(w, h)| (w as u32, h as u32))
}

unsafe extern "system" fn adapter_mode_count(d3d: P, adapter: u32, format: u32) -> u32 {
    if desktop_only_mode(adapter).is_some() {
        return 1;
    }
    let (n, extra) = unsafe { modes_missing_windowed(d3d, adapter, format) };
    if let Some((w, h)) = extra {
        if !MODE_ADDED_LOGGED.swap(true, Ordering::Relaxed) {
            log!("d3d9: display mode {w}x{h} at 60 Hz added to the {n} modes of the monitor (windowed size)");
        }
    }
    n + extra.is_some() as u32
}

unsafe extern "system" fn enum_adapter_modes(d3d: P, adapter: u32, format: u32, index: u32, mode: *mut DisplayMode) -> HRESULT {
    if let Some((width, height)) = desktop_only_mode(adapter) {
        if index != 0 || mode.is_null() {
            return 0x8876086Cu32 as HRESULT; // D3DERR_INVALIDCALL
        }
        unsafe { *mode = DisplayMode { width, height, refresh: 60, format } };
        return 0;
    }
    let (n, extra) = unsafe { modes_missing_windowed(d3d, adapter, format) };
    match extra {
        Some((width, height)) if index == n && !mode.is_null() => {
            unsafe { *mode = DisplayMode { width, height, refresh: 60, format } };
            0
        }
        _ => {
            let enumerate: unsafe extern "system" fn(P, u32, u32, u32, *mut DisplayMode) -> HRESULT =
                unsafe { std::mem::transmute(ORIG_ENUM_MODES.load(Ordering::Relaxed)) };
            unsafe { enumerate(d3d, adapter, format, index, mode) }
        }
    }
}

/// `GetAdapterDisplayMode` with a desktop of another size (`WAL_DESKTOP_SIZE`): the primary
/// adapter's current mode is the game's desktop. Harikiri Professional Baseball sizes its back
/// buffer to it.
unsafe extern "system" fn adapter_display_mode(d3d: P, adapter: u32, mode: *mut DisplayMode) -> HRESULT {
    let orig: unsafe extern "system" fn(P, u32, *mut DisplayMode) -> HRESULT = unsafe { std::mem::transmute(ORIG_DISPLAY_MODE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(d3d, adapter, mode) };
    if hr >= 0 && adapter == 0 {
        unsafe { desktop_mode(mode) };
    }
    hr
}

/// `IDirect3DDevice9::GetDisplayMode` with `WAL_DESKTOP_SIZE`: the game's desktop too (the
/// same game scales its touch screen to the device's display mode).
unsafe extern "system" fn dev_display_mode(dev: P, swap_chain: u32, mode: *mut DisplayMode) -> HRESULT {
    let orig: unsafe extern "system" fn(P, u32, *mut DisplayMode) -> HRESULT = unsafe { std::mem::transmute(ORIG_DEV_DISPLAY_MODE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(dev, swap_chain, mode) };
    if hr >= 0 {
        unsafe { desktop_mode(mode) };
    }
    hr
}

/// A display mode just read made the game's desktop (`WAL_DESKTOP_SIZE`; logged the first time).
unsafe fn desktop_mode(mode: *mut DisplayMode) {
    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Some((w, h)) = crate::desktop::size() else { return };
    if mode.is_null() {
        return;
    }
    let m = unsafe { &mut *mode };
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log!("d3d9: display mode {}x{} -> {w}x{h} (the game's desktop)", m.width, m.height);
    }
    (m.width, m.height) = (w as u32, h as u32);
}

/// The adapter's display modes list the windowed size (see `WAL_D3D9_WINDOWED_SIZE`); its
/// current mode is the game's desktop (`WAL_DESKTOP_SIZE`).
unsafe fn patch_modes(d3d: P) {
    if WINDOWED_SIZE.lock().unwrap().is_some() || crate::desktop::size().is_some() {
        unsafe {
            patch(d3d, D3D_GET_ADAPTER_MODE_COUNT, adapter_mode_count as *const () as usize, &ORIG_MODE_COUNT);
            patch(d3d, D3D_ENUM_ADAPTER_MODES, enum_adapter_modes as *const () as usize, &ORIG_ENUM_MODES);
        }
    }
    if crate::desktop::size().is_some() {
        unsafe { patch(d3d, D3D_GET_ADAPTER_DISPLAY_MODE, adapter_display_mode as *const () as usize, &ORIG_DISPLAY_MODE) };
    }
}

unsafe extern "system" fn create9(sdk: u32) -> P {
    let orig: unsafe extern "system" fn(u32) -> P = unsafe { std::mem::transmute(ORIG_CREATE9.load(Ordering::Relaxed)) };
    let d3d = unsafe { orig(sdk) };
    if !d3d.is_null() {
        unsafe { patch(d3d, D3D_CREATE_DEVICE, create_device as *const () as usize, &ORIG_CREATE_DEVICE) };
        unsafe { patch_modes(d3d) };
        // its failures logged (Fruit Ninja FX on native Windows: "Required shader model isn't
        // supported", its GetDeviceCaps failed); the caps changed with the trace / POW2 only
        unsafe { patch(d3d, D3D_GET_DEVICE_CAPS, d3d_caps as *const () as usize, &ORIG_D3D_CAPS) };
    }
    d3d
}

const D3DERR_DEVICELOST: u32 = 0x8876_0868;
const D3DERR_NOTAVAILABLE: u32 = 0x8876_086a;

/// A device refused by native Windows' Direct3D 9 asked again (Wine never refuses them so).
/// Another program's full screen window in front (a front end come back for a moment):
/// D3DERR_NOTAVAILABLE, or D3DERR_DEVICELOST for a windowed device (it has no full screen of its
/// own to lose; Dirty Drivin' then fell back to its small window's size, 680x384, for good): the
/// game's window put in front, asked again for about a second. D3DERR_DEVICELOST otherwise (the
/// screen not ready): asked again for up to 10 s (Monster Eye 5D's Unity got it on the box twice
/// in a row, then fell back to Direct3D 11 for good: its rebuilt shaders are Direct3D 9 only,
/// a black screen).
unsafe fn asked_again(what: &str, mut hr: HRESULT, params: P, window: P, mut again: impl FnMut() -> HRESULT) -> HRESULT {
    let windowed = !params.is_null() && unsafe { *(params as *const u32).add(D3D9_WINDOWED) } != 0;
    let in_front = |hr: HRESULT| hr as u32 == D3DERR_NOTAVAILABLE || (hr as u32 == D3DERR_DEVICELOST && windowed);
    if in_front(hr) {
        let device_window = if params.is_null() { std::ptr::null_mut() } else { unsafe { *(params as *const u32).add(D3D9_HWND).cast::<P>() } };
        let wnd = if window.is_null() { device_window } else { window };
        let raised = unsafe { raise_for_device(wnd) };
        log!("d3d9: {what} refused ({hr:#x}) with another program in front: the game's window {}, asked again", if raised { "put in front" } else { "left there" });
        for _ in 0..10 {
            unsafe { wait_handling_sent_messages(100) };
            hr = again();
            log!("d3d9: {what} asked again -> {hr:#x}");
            if !in_front(hr) {
                break;
            }
        }
    }
    if hr as u32 == D3DERR_DEVICELOST {
        log!("d3d9: {what}: device lost, tried again for up to 10 s");
        for attempt in 1..=40 {
            std::thread::sleep(std::time::Duration::from_millis(250));
            hr = again();
            if hr as u32 != D3DERR_DEVICELOST {
                log!("d3d9: {what} after {attempt} more attempt(s): {hr:#x}");
                break;
            }
        }
    }
    hr
}

/// The window's top level window put in front, when this thread owns it (from another thread
/// it would wait for the window's, which may be waiting for the device).
unsafe fn raise_for_device(wnd: P) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{BringWindowToTop, GA_ROOT, GetAncestor, GetWindowThreadProcessId, IsWindow, SetForegroundWindow};
    if wnd.is_null() || unsafe { IsWindow(wnd as _) } == 0 {
        return false;
    }
    let top = unsafe { GetAncestor(wnd as _, GA_ROOT) };
    let top = if top.is_null() { wnd as _ } else { top };
    if unsafe { GetWindowThreadProcessId(top, std::ptr::null_mut()) } != unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() } {
        return false;
    }
    unsafe {
        BringWindowToTop(top);
        SetForegroundWindow(top);
    }
    true
}

/// `ms` waited, the messages sent to this thread's windows handled meanwhile (the other
/// program leaves its full screen once it sees it lost the front; the posted ones left).
unsafe fn wait_handling_sent_messages(ms: u64) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, PM_NOREMOVE, PM_QS_SENDMESSAGE, PeekMessageW};
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    while std::time::Instant::now() < end {
        let mut m: MSG = unsafe { std::mem::zeroed() };
        unsafe { PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE) };
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

unsafe extern "system" fn create_device(d3d: P, adapter: u32, kind: u32, window: P, flags: u32, params: P, out: *mut P) -> HRESULT {
    let orig: unsafe extern "system" fn(P, u32, u32, P, u32, P, *mut P) -> HRESULT =
        unsafe { std::mem::transmute(ORIG_CREATE_DEVICE.load(Ordering::Relaxed)) };
    // D3DCREATE_MULTITHREADED
    let flags = if MULTITHREADED.load(Ordering::Relaxed) { flags | 0x4 } else { flags };
    FOCUS_WINDOW.store(window as usize, Ordering::Relaxed);
    let asked = unsafe { Asked::save(params, D3D9_WINDOWED) };
    unsafe { override_size(params) };
    unsafe { crate::rotate_d3d9::prepare(params, window) };
    if !params.is_null() {
        let p = params as *mut u32;
        if let Some(fixed) = sane_quality(unsafe { *p.add(4) }, unsafe { *p.add(5) }) {
            log!("d3d9: multisample quality {} without multisampling made 0", unsafe { *p.add(5) });
            unsafe { *p.add(5) = fixed };
        }
    }
    let mut hr = unsafe { orig(d3d, adapter, kind, window, flags, params, out) };
    hr = unsafe { asked_again("CreateDevice", hr, params, window, || orig(d3d, adapter, kind, window, flags, params, out)) };
    if hr < 0 {
        log!("d3d9: CreateDevice adapter {adapter} type {kind} focus window {window:?} refused {hr:#x}");
        unsafe { log_failure(hr, params, flags) };
        if unsafe { fullscreen_fallback(hr, params, D3D9_WINDOWED, D3D9_HWND, window) } {
            hr = unsafe { orig(d3d, adapter, kind, window, flags, params, out) };
        }
    }
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        unsafe { remember_window(params, window) };
        unsafe { show_device_window() };
        cover_borderless(DEVICE_WINDOW.load(Ordering::Relaxed) as P);
        unsafe { log_device("d3d9", params, D3D9_WINDOWED, window) };
        unsafe { wrap_device(*out) };
        if borderless() {
            unsafe { wrap_swap_chain(*out) };
        }
    } else {
        unsafe { log_failure(hr, params, flags) };
    }
    unsafe { restored_after(hr, asked, |hr| hr) }
}

static ORIG_SWAP_PRESENT: AtomicUsize = AtomicUsize::new(0);

/// Borderless: the device's swap chain's own `Present` (Source engine games present through it,
/// never through the device's) gets the whole-picture rule of [`whole_window`].
unsafe fn wrap_swap_chain(dev: P) {
    // IDirect3DDevice9::GetSwapChain
    let get: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = unsafe { std::mem::transmute(*(*(dev as *const *const usize)).add(14)) };
    let mut chain: P = std::ptr::null_mut();
    if unsafe { get(dev, 0, &mut chain) } < 0 || chain.is_null() {
        return;
    }
    // IDirect3DSwapChain9::Present
    unsafe { patch(chain, 3, swap_present as *const () as usize, &ORIG_SWAP_PRESENT) };
    let release: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(*(*(chain as *const *const usize)).add(2)) };
    unsafe { release(chain) };
}

unsafe extern "system" fn swap_present(chain: P, src: P, dst: P, window: P, dirty: P, flags: u32) -> HRESULT {
    count_present();
    let orig: unsafe extern "system" fn(P, P, P, P, P, u32) -> HRESULT = unsafe { std::mem::transmute(ORIG_SWAP_PRESENT.load(Ordering::Relaxed)) };
    let (src, dst) = whole_window(src, dst);
    unsafe { orig(chain, src, dst, window, dirty, flags) }
}

/// The `MultiSampleQuality` a device is made with: 0 without multisampling (type 0), as the
/// system's Direct3D 9 requires (D3DERR_INVALIDCALL: HyperSports 2011 Remake's leftover
/// quality on native Windows; Wine's ignores it). `None`: kept.
fn sane_quality(kind: u32, quality: u32) -> Option<u32> {
    (kind == 0 && quality != 0).then_some(0)
}

#[cfg(test)]
mod quality_tests {
    #[test]
    fn quality_cleared_without_multisampling() {
        assert_eq!(super::sane_quality(0, 3), Some(0));
        assert_eq!(super::sane_quality(0, 0), None);
        assert_eq!(super::sane_quality(4, 2), None);
    }
}

unsafe fn log_failure(hr: HRESULT, params: P, flags: u32) {
    unsafe { log_call_failure("CreateDevice", hr, params, flags) }
}

unsafe fn log_call_failure(call: &str, hr: HRESULT, params: P, flags: u32) {
    if params.is_null() {
        return;
    }
    let p = params as *const u32;
    unsafe {
        log!(
            "d3d9: {call} failed {hr:#x}: {}x{} format {} buffers {} multisample {}/{} swap {} windowed {} depth {}/{} flags {:#x} refresh {} interval {:#x}, behavior {flags:#x}",
            *p, *p.add(1), *p.add(2), *p.add(3), *p.add(4), *p.add(5), *p.add(6), *p.add(8), *p.add(9), *p.add(10), *p.add(11), *p.add(12), *p.add(13)
        );
    }
    // its device window (32-bit layout: the handle after the swap effect), for refusals of a
    // windowed device on native Windows (HyperSports 2011 Remake: D3DERR_INVALIDCALL)
    #[cfg(target_arch = "x86")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongW, GetWindowRect, GWL_STYLE, IsWindow};
        let hwnd = unsafe { *p.add(7) } as usize as windows_sys::Win32::Foundation::HWND;
        let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let valid = !hwnd.is_null() && unsafe { IsWindow(hwnd) } != 0;
        if valid {
            unsafe { GetWindowRect(hwnd, &mut r) };
        }
        let style = if valid { (unsafe { GetWindowLongW(hwnd, GWL_STYLE) }) as u32 } else { 0 };
        log!("d3d9: {call} device window {hwnd:?} (valid {valid}, style {style:#x}, {},{} {}x{})", r.left, r.top, r.right - r.left, r.bottom - r.top);
    }
}

unsafe fn maybe_capture(dev: P) {
    if let Some(path) = screenshot_due() {
        if let Err(e) = unsafe { capture(dev, &path) } {
            log!("screenshot: {path}: {e}");
        }
    }
}

/// `WAL_D3D9_MAX_FPS`: waits until one frame period after the previous present (sleep, then
/// spin for the last 2 ms: Sleep is coarse); late frames do not pile up.
fn pace_present() {
    static NEXT: Mutex<Option<Instant>> = Mutex::new(None);
    let Some(period) = *FRAME_PERIOD.lock().unwrap() else { return };
    let mut next = NEXT.lock().unwrap();
    let now = Instant::now();
    if let Some(deadline) = *next {
        if deadline > now {
            let wait = deadline - now;
            if wait > Duration::from_millis(2) {
                std::thread::sleep(wait - Duration::from_millis(2));
            }
            while Instant::now() < deadline {
                std::hint::spin_loop();
            }
        }
    }
    let now = Instant::now();
    *next = Some(match *next {
        Some(deadline) if now < deadline + period => deadline + period,
        _ => now + period,
    });
}

/// `WAL_D3D9_TRACE`: presents per second, logged every 5 s.
fn count_present() {
    cover_pending();
    static STATS: Mutex<Option<(Instant, u32)>> = Mutex::new(None);
    if !TRACE.load(Ordering::Relaxed) {
        return;
    }
    let mut stats = STATS.lock().unwrap();
    let (start, n) = stats.get_or_insert((Instant::now(), 0));
    *n += 1;
    let secs = start.elapsed().as_secs_f64();
    if secs >= 5.0 {
        log!("d3d9: {:.1} presents/s", *n as f64 / secs);
        *stats = None;
    }
}

/// The game's frames in the log (the first one, then every 30 s): their count and the window
/// they go to (its size, visible or not), to tell a game rendering behind the screen from a
/// stuck one.
fn log_presents(window: P) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect, IsWindowVisible};
    static STATS: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
    let mut stats = STATS.lock().unwrap();
    let first = stats.is_none();
    let (last, n) = stats.get_or_insert((Instant::now(), 0));
    *n += 1;
    if !first && last.elapsed() < Duration::from_secs(30) {
        return;
    }
    *last = Instant::now();
    let hwnd = if window.is_null() { DEVICE_WINDOW.load(Ordering::Relaxed) as P } else { window };
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let visible = unsafe {
        GetWindowRect(hwnd, &mut r);
        IsWindowVisible(hwnd) != 0
    };
    let foreground = unsafe { GetForegroundWindow() } == hwnd;
    log!(
        "d3d9: {n} frame(s) presented, window {hwnd:?} {}x{} at {},{}, visible {}, foreground {}",
        r.right - r.left,
        r.bottom - r.top,
        r.left,
        r.top,
        visible as u8,
        foreground as u8
    );
}

thread_local! {
    /// Inside a device `Present` or the payload's own swap chain presents: a swap chain's
    /// `Present` then is not the game's frame.
    static PRESENTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The game's frame presented through its device's swap chain: the overlay and screenshots.
unsafe extern "system" fn chain_present(chain: P, src: P, dst: P, window: P, dirty: P, flags: u32) -> HRESULT {
    let orig: unsafe extern "system" fn(P, P, P, P, P, u32) -> HRESULT = unsafe { std::mem::transmute(ORIG_CHAIN_PRESENT.load(Ordering::Relaxed)) };
    if PRESENTING.with(|p| p.get()) {
        return unsafe { orig(chain, src, dst, window, dirty, flags) };
    }
    const CHAIN_GET_DEVICE: usize = 8;
    let get: unsafe extern "system" fn(P, *mut P) -> HRESULT = unsafe { std::mem::transmute(method(chain, CHAIN_GET_DEVICE)) };
    let mut dev: P = std::ptr::null_mut();
    if unsafe { get(chain, &mut dev) } < 0 || dev.is_null() {
        return unsafe { orig(chain, src, dst, window, dirty, flags) };
    }
    PRESENTING.with(|p| p.set(true));
    pace_present();
    count_present();
    let composed = unsafe { draw_overlay(dev, window) };
    if composed.is_none() {
        unsafe { maybe_capture(dev) };
    }
    let hr = match composed {
        Some(own) => unsafe { present_overlay(dev, own) },
        None => unsafe { orig(chain, src, dst, window, dirty, flags) },
    };
    PRESENTING.with(|p| p.set(false));
    unsafe { release(dev) };
    hr
}

unsafe extern "system" fn present(dev: P, src: P, dst: P, window: P, dirty: P) -> HRESULT {
    let _presenting = PresentingGuard::new();
    if std::env::var_os("WAL_HANG_REPORT").is_some() {
        crate::crash::heartbeat();
    }
    pace_present();
    count_present();
    log_presents(window);
    let composed = unsafe { draw_overlay(dev, window) };
    if composed.is_none() {
        unsafe { maybe_capture(dev) };
    }
    let orig: unsafe extern "system" fn(P, P, P, P, P) -> HRESULT = unsafe { std::mem::transmute(ORIG_PRESENT.load(Ordering::Relaxed)) };
    if let Some(chain) = composed {
        return unsafe { present_overlay(dev, chain) };
    }
    // `WAL_ROTATE`: the picture turned in a screen-sized swap chain of its own
    if let Some(chain) = unsafe { crate::rotate_d3d9::compose(dev, window, DEVICE_WINDOW.load(Ordering::Relaxed) as P) } {
        return unsafe { present_overlay(dev, chain) };
    }
    let framed = unsafe { framed_destination(dst) };
    if (dst.is_null() || framed.is_some())
        && let Some(chain) = unsafe { letterbox(dev, src, window, framed) }
    {
        return unsafe { present_overlay(dev, chain) };
    }
    let (src, dst) = whole_window(src, dst);
    let mut rect = [0i32; 4];
    let dst = unsafe { aspect_rect(dst, window, &mut rect) };
    let mut source = [0i32; 4];
    let src = source_rect(src, &mut source);
    let clean = unsafe { border_begin(dev, None) };
    let hr = unsafe { orig(dev, src, dst, window, dirty) };
    unsafe { border_end(dev, None, clean) };
    hr
}

/// `WAL_D3D9_WINDOWED_SIZE`: the device's window, hidden or without a size (a fullscreen game
/// leaves that to fullscreen Direct3D), shown borderless over the whole screen.
unsafe fn show_device_window() {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetSystemMetrics, GetWindowLongW, GetWindowRect, HWND_TOP, IsWindowVisible, SM_CXSCREEN, SM_CYSCREEN,
        SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowLongW, SetWindowPos, WS_CAPTION, WS_POPUP, WS_THICKFRAME,
    };
    if WINDOWED_SIZE.lock().unwrap().is_none() && crate::border::config().is_none() {
        return;
    }
    let hwnd = DEVICE_WINDOW.load(Ordering::Relaxed) as P;
    if hwnd.is_null() || !top_level(unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32) {
        return;
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetWindowRect(hwnd, &mut r) };
    let sized = r.right > r.left && r.bottom > r.top;
    if sized && unsafe { IsWindowVisible(hwnd) } != 0 {
        return;
    }
    if sized && KEEP_WINDOW.load(Ordering::Relaxed) {
        unsafe { SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0, SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE) };
        log!("d3d9: device window {hwnd:?} shown at its size {}x{}", r.right - r.left, r.bottom - r.top);
        return;
    }
    // the game's desktop as fitted on the screen, else the whole screen
    let (x, y, w, h) = match crate::desktop::screen_rect().filter(|_| DESKTOP_WINDOW.load(Ordering::Relaxed)) {
        Some(rect) => rect,
        None => unsafe { (0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) },
    };
    let held = unsafe { hold_unity_size(hwnd) };
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(hwnd, GWL_STYLE, ((style & !(WS_CAPTION | WS_THICKFRAME)) | WS_POPUP) as i32);
        SetWindowPos(hwnd, HWND_TOP, x, y, w, h, SWP_SHOWWINDOW | SWP_FRAMECHANGED);
    }
    if held {
        unsafe { release_unity_size(hwnd) };
    }
    log!("d3d9: device window {hwnd:?} ({}x{}, hidden or empty) shown at {x},{y} {w}x{h}", r.right - r.left, r.bottom - r.top);
}

/// The window procedure of Unity's window while [`show_device_window`] resizes it.
static HELD_PROC: AtomicUsize = AtomicUsize::new(0);

/// Native Windows: Unity's window (`UnityWndClass`) not told of the size [`show_device_window`]
/// gives it before its device exists. Its `WM_SIZE` resizes the screen manager, not made yet
/// (Plants vs. Zombies: The Last Stand's Unity 4 crashed reading 0x1560 at its fitted portrait
/// window); Unity sizes its window itself once its device is made. True when held.
unsafe fn hold_unity_size(hwnd: P) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
    if crate::registry::under_wine() {
        return false;
    }
    let mut class = [0u16; 64];
    let n = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) } as usize;
    if String::from_utf16_lossy(&class[..n.min(class.len())]) != "UnityWndClass" {
        return false;
    }
    let orig = unsafe { set_window_proc(hwnd, size_held as *const () as usize) };
    if orig == 0 {
        return false;
    }
    HELD_PROC.store(orig, Ordering::Relaxed);
    true
}

unsafe fn release_unity_size(hwnd: P) {
    unsafe { set_window_proc(hwnd, HELD_PROC.load(Ordering::Relaxed)) };
    log!("d3d9: Unity's window resized before its device: its WM_SIZE held back");
}

/// `hwnd`'s window procedure replaced by `proc`, the previous one returned.
unsafe fn set_window_proc(hwnd: P, proc: usize) -> usize {
    use windows_sys::Win32::UI::WindowsAndMessaging::GWLP_WNDPROC;
    #[cfg(target_pointer_width = "64")]
    let previous = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(hwnd, GWLP_WNDPROC, proc as isize) } as usize;
    #[cfg(target_pointer_width = "32")]
    let previous = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetWindowLongW(hwnd, GWLP_WNDPROC, proc as i32) } as u32 as usize;
    previous
}

unsafe extern "system" fn size_held(hwnd: P, msg: u32, wparam: usize, lparam: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallWindowProcW, DefWindowProcW, WM_SIZE};
    // WM_EXITSIZEMOVE takes the client size the same way
    if msg == WM_SIZE || msg == 0x0232 {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    unsafe { CallWindowProcW(Some(std::mem::transmute::<usize, _>(HELD_PROC.load(Ordering::Relaxed))), hwnd, msg, wparam, lparam) }
}

/// Whether a device window of that style is a top-level one, which `show_device_window` may
/// show over the screen. A child window (a panel of its program's window: Need for Speed
/// Underground's frontend, its window not shown yet when the device is made) is placed by its
/// program: made a screen-sized popup, it was out of the frontend's fit, nothing on screen.
fn top_level(style: u32) -> bool {
    style & windows_sys::Win32::UI::WindowsAndMessaging::WS_CHILD == 0
}

#[cfg(test)]
mod device_window_tests {
    use windows_sys::Win32::UI::WindowsAndMessaging::{WS_CHILD, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE};

    #[test]
    fn child_panels_left_to_their_program() {
        assert!(super::top_level(WS_OVERLAPPEDWINDOW));
        assert!(super::top_level(WS_POPUP | WS_VISIBLE));
        assert!(!super::top_level(WS_CHILD | WS_VISIBLE));
    }
}

/// Device window of D3DPRESENT_PARAMETERS (hDeviceWindow, dword 7), else the focus window.
unsafe fn remember_window(params: P, focus: P) {
    let device_window = if params.is_null() { 0 } else { (unsafe { *(params as *const usize).byte_add(D3D9_HWND * 4) }) as usize };
    DEVICE_WINDOW.store(if device_window != 0 { device_window } else { focus as usize }, Ordering::Relaxed);
}

/// `WAL_D3D9_ASPECT` (`<w>:<h>`), unless `WAL_KEEP_ASPECT_RATIO=0`: the aspect windowed
/// devices present with (payloads mapping a pointer onto the picture use it too).
pub fn d3d9_aspect() -> Option<(u32, u32)> {
    if std::env::var("WAL_KEEP_ASPECT_RATIO").is_ok_and(|v| v.trim() == "0") {
        return None;
    }
    aspect_setting()
}

/// `WAL_D3D9_ASPECT`, whatever `WAL_KEEP_ASPECT_RATIO`.
pub fn aspect_setting() -> Option<(u32, u32)> {
    let v = std::env::var("WAL_D3D9_ASPECT").ok()?;
    let (w, h) = v.split_once(':')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?)).filter(|&(w, h)| w > 0 && h > 0)
}

/// The picture's place on the screen (fractions: x, y, width, height) with [`d3d9_aspect`], the
/// window being the screen, or the game's desktop fitted onto the screen (`WAL_DESKTOP_SIZE`);
/// else the whole screen. A pointer spanning the screen (mouse, gun) is mapped into the picture
/// with [`to_picture`].
pub fn picture_rect() -> [f32; 4] {
    // the real screen (the desktop module answers the game's own calls with its desktop)
    let (sw, sh) = crate::desktop::screen_size();
    let (sw, sh) = (sw as f32, sh as f32);
    // a desktop stretched over the screen (`WAL_DESKTOP_STRETCH`) is the whole screen
    let desktop = crate::desktop::size().filter(|_| !crate::desktop::stretched());
    // the aspect presented (the profile's), or the borderless window's picture
    let aspect = (*ASPECT.lock().unwrap()).or(*BORDERLESS_ASPECT.lock().unwrap()).or(d3d9_aspect()).or(desktop.map(|(w, h)| (w as u32, h as u32)));
    let Some((aw, ah)) = aspect.map(|(w, h)| (w as f32, h as f32)).filter(|&(w, h)| w > 0.0 && h > 0.0 && sw > 0.0 && sh > 0.0) else {
        return [0.0, 0.0, 1.0, 1.0];
    };
    // the largest centered rectangle of that aspect (as `fit`)
    let (w, h) = if sw * ah > sh * aw { (sh * aw / ah / sw, 1.0) } else { (1.0, sw * ah / aw / sh) };
    [(1.0 - w) / 2.0, (1.0 - h) / 2.0, w, h]
}

/// A point of the screen (fractions) -> its place in the picture (fractions, held at its edges).
pub fn to_picture(x: f32, y: f32) -> (f32, f32) {
    let [px, py, w, h] = picture_rect();
    (((x - px) / w).clamp(0.0, 1.0), ((y - py) / h).clamp(0.0, 1.0))
}

/// `WAL_D3D9_ASPECT`: destination `rect` centered in the presentation window's client area
/// (logged the first time), when the game gives none.
unsafe fn aspect_rect(dst: P, window: P, rect: &mut [i32; 4]) -> P {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Some((aw, ah)) = *ASPECT.lock().unwrap() else { return dst };
    if !dst.is_null() || aw == 0 || ah == 0 {
        return dst;
    }
    let hwnd = if window.is_null() { DEVICE_WINDOW.load(Ordering::Relaxed) as P } else { window };
    let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if hwnd.is_null() || unsafe { GetClientRect(hwnd, &mut client) } == 0 {
        return dst;
    }
    let (cw, ch) = (client.right - client.left, client.bottom - client.top);
    if cw <= 0 || ch <= 0 {
        return dst;
    }
    *rect = fit(cw, ch, aw, ah);
    let [x, y, w, h] = [rect[0], rect[1], rect[2] - rect[0], rect[3] - rect[1]];
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log!("d3d9: Present to {w}x{h} at {x},{y} of the {cw}x{ch} window ({aw}:{ah})");
    }
    // native Windows: the bars, never drawn, showed what was under the window (Photo Finish
    // Racing: the desktop's icons each side of its picture): painted black now and then
    static PRESENTS: AtomicUsize = AtomicUsize::new(0);
    if PRESENTS.fetch_add(1, Ordering::Relaxed) % 120 == 0 && !crate::registry::under_wine() {
        unsafe { paint_bars(hwnd, (cw, ch), *rect) };
    }
    rect.as_mut_ptr().cast()
}

/// The parts of a `client`-sized window around `picture` (left, top, right, bottom).
fn bars(client: (i32, i32), picture: [i32; 4]) -> Vec<[i32; 4]> {
    let (cw, ch) = client;
    let [l, t, r, b] = picture;
    [[0, 0, l, ch], [r, 0, cw, ch], [l, 0, r, t], [l, b, r, ch]].into_iter().filter(|q| q[2] > q[0] && q[3] > q[1]).collect()
}

unsafe fn paint_bars(hwnd: P, client: (i32, i32), picture: [i32; 4]) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{FillRect, GetDC, GetStockObject, ReleaseDC, BLACK_BRUSH};
    let parts = bars(client, picture);
    if parts.is_empty() {
        return;
    }
    unsafe {
        let dc = GetDC(hwnd as _);
        if dc.is_null() {
            return;
        }
        let brush = GetStockObject(BLACK_BRUSH);
        for [left, top, right, bottom] in parts {
            FillRect(dc, &RECT { left, top, right, bottom }, brush as _);
        }
        ReleaseDC(hwnd as _, dc);
    }
}

#[cfg(test)]
mod bar_tests {
    #[test]
    fn side_and_top_bars() {
        assert_eq!(super::bars((1920, 1080), [240, 0, 1680, 1080]), vec![[0, 0, 240, 1080], [1680, 0, 1920, 1080]]);
        assert_eq!(super::bars((1280, 1024), [0, 32, 1280, 992]), vec![[0, 0, 1280, 32], [0, 992, 1280, 1024]]);
        assert!(super::bars((800, 600), [0, 0, 800, 600]).is_empty());
    }
}

/// The largest centered rectangle of aspect `aw`:`ah` in `cw`x`ch` (left, top, right, bottom).
fn fit(cw: i32, ch: i32, aw: u32, ah: u32) -> [i32; 4] {
    let (aw, ah) = (aw as i64, ah as i64);
    let (w, h) = if cw as i64 * ah > ch as i64 * aw { ((ch as i64 * aw / ah) as i32, ch) } else { (cw, (cw as i64 * ah / aw) as i32) };
    let (x, y) = ((cw - w) / 2, (ch - h) / 2);
    [x, y, x + w, y + h]
}

const DEV_CREATE_ADDITIONAL_SWAP_CHAIN: usize = 13;
const DEV_COLOR_FILL: usize = 35;
const CHAIN_GET_BACK_BUFFER: usize = 5;
const D3DTEXF_LINEAR: u32 = 2;

/// The letterbox's swap chain (on its own window) for a device and window client size.
struct Letterbox {
    device: usize,
    window: usize,
    size: (i32, i32),
    chain: usize,
}

static LETTERBOX: Mutex<Option<Letterbox>> = Mutex::new(None);
static LETTERBOX_WINDOW: AtomicUsize = AtomicUsize::new(0);
static LETTERBOX_FAILED: AtomicBool = AtomicBool::new(false);
static LETTERBOX_STRETCH_LOGGED: AtomicBool = AtomicBool::new(false);

/// `WAL_D3D9_ASPECT`: the back buffer (its `WAL_D3D9_SOURCE` part) scaled into the centered
/// rectangle of that aspect of a swap chain the size of the game window's client area, black
/// around, on a child window covering that area. The swap chain to present, `None`
/// without an aspect (or when it cannot be created: a `Present` destination rectangle then).
unsafe fn letterbox(dev: P, src: P, window: P, picture: Option<(u32, u32)>) -> Option<P> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, SW_HIDE, ShowWindow};
    let aspect = *ASPECT.lock().unwrap();
    if aspect.is_none() && crate::border::config().is_none() && !crate::shader::active() { return None; }
    if LETTERBOX_FAILED.load(Ordering::Relaxed) {
        return None;
    }
    let hwnd = if window.is_null() { DEVICE_WINDOW.load(Ordering::Relaxed) as P } else { window };
    let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if hwnd.is_null() || unsafe { GetClientRect(hwnd, &mut client) } == 0 {
        return None;
    }
    let (cw, ch) = (client.right - client.left, client.bottom - client.top);
    if cw <= 0 || ch <= 0 {
        return None;
    }

    let desktop_aspect=crate::desktop::size().filter(|_| crate::border::config().is_some()).map(|(w,h)|(w as u32,h as u32));
    let (aw, ah) = aspect.or(picture).or(desktop_aspect).unwrap_or((cw as u32, ch as u32));
    let overlay = letterbox_window(hwnd);
    if overlay.is_null() {
        LETTERBOX_FAILED.store(true, Ordering::Relaxed);
        return None;
    }
    let mut state = LETTERBOX.lock().unwrap();
    if state.as_ref().is_some_and(|l| l.device != dev as usize || l.window != overlay as usize || l.size != (cw, ch)) {
        unsafe { release(state.take().unwrap().chain as P) };
    }
    if state.is_none() {
        // D3DPRESENT_PARAMETERS: the client size, discard, the letterbox window, windowed, no
        // depth, presentation interval default
        #[repr(C)]
        struct Params { width:u32,height:u32,format:u32,count:u32,multi:u32,quality:u32,swap:u32,window:P,windowed:i32,depth:i32,depth_format:u32,flags:u32,refresh:u32,interval:u32 }
        let mut params = Params { width:cw as u32,height:ch as u32,format:D3DFMT_X8R8G8B8,count:1,multi:0,quality:0,swap:1,window:overlay,windowed:1,depth:0,depth_format:0,flags:0,refresh:0,interval:0 };
        let create: unsafe extern "system" fn(P, *mut u32, *mut P) -> HRESULT = unsafe { std::mem::transmute(method(dev, DEV_CREATE_ADDITIONAL_SWAP_CHAIN)) };
        let mut chain: P = std::ptr::null_mut();
        let hr = unsafe { create(dev, (&mut params as *mut Params).cast(), &mut chain) };
        let rect = fit(cw, ch, aw, ah);
        log!("d3d9: letterbox {cw}x{ch} swap chain: {hr:#x}, picture {}x{} at {},{} ({aw}:{ah})", rect[2] - rect[0], rect[3] - rect[1], rect[0], rect[1]);
        if hr < 0 || chain.is_null() {
            LETTERBOX_FAILED.store(true, Ordering::Relaxed);
            unsafe { ShowWindow(overlay, SW_HIDE) };
            return None;
        }
        // the game's window stays shown (The Swarm stops drawing once its window is hidden),
        // its child covering it
        *state = Some(Letterbox { device: dev as usize, window: overlay as usize, size: (cw, ch), chain: chain as usize });
    }
    let chain = state.as_ref().unwrap().chain as P;
    drop(state);

    let get_back: unsafe extern "system" fn(P, u32, u32, u32, *mut P) -> HRESULT = unsafe { std::mem::transmute(method(dev, DEV_GET_BACK_BUFFER)) };
    let get_chain_back: unsafe extern "system" fn(P, u32, u32, *mut P) -> HRESULT = unsafe { std::mem::transmute(method(chain, CHAIN_GET_BACK_BUFFER)) };
    let fill: unsafe extern "system" fn(P, P, *const i32, u32) -> HRESULT = unsafe { std::mem::transmute(method(dev, DEV_COLOR_FILL)) };
    let stretch: unsafe extern "system" fn(P, P, *const i32, P, *const i32, u32) -> HRESULT = unsafe { std::mem::transmute(method(dev, DEV_STRETCH_RECT)) };
    let (mut back, mut target): (P, P) = (std::ptr::null_mut(), std::ptr::null_mut());
    if unsafe { get_back(dev, 0, 0, 0, &mut back) } < 0 || back.is_null() {
        return None;
    }
    if unsafe { get_chain_back(chain, 0, 0, &mut target) } < 0 || target.is_null() {
        unsafe { release(back) };
        return None;
    }
    // A multisampled buffer must be resolved at its original size before it can be scaled.
    let back = unsafe { border_resolve(dev,back) };
    let mut source = [0i32; 4];
    let src = source_rect(src, &mut source);
    let mut rect = fit(cw, ch, aw, ah);
    unsafe {
        fill(dev, target, std::ptr::null(), 0xFF00_0000);
        if let Some((outer,bx,by,rgb))=crate::border::outer_geometry(cw as u32,ch as u32) {
            let (ox,oy)=crate::border::outline(cw as u32,ch as u32);
            for strip in crate::border::strips(cw,ch,bx,by,ox,oy) { fill(dev,target,strip.as_ptr(),0xff000000|rgb); }
            border_bezel9(dev,target,outer);
            let [x,y,r,b]=outer;
            rect=[x+rect[0]*(r-x)/cw,y+rect[1]*(b-y)/ch,x+rect[2]*(r-x)/cw,y+rect[3]*(b-y)/ch];
        }
        letterbox_bezel(dev, target, cw, ch);
        if crate::border::config().is_some() {
            let (fw, fh) = (cw as f32, ch as f32);
            *FRAMED_PICTURE.lock().unwrap() = Some([rect[0] as f32 / fw, rect[2] as f32 / fw, rect[1] as f32 / fh, rect[3] as f32 / fh]);
        }
        // `WAL_SHADER`: the picture drawn through the shader chain (stretched when it cannot run)
        let hr = if crate::shader_d3d9::draw(dev, back, src as *const i32, target, rect) { 0 } else { stretch(dev, back, src as *const i32, target, rect.as_ptr(), D3DTEXF_LINEAR) };
        if hr < 0 && !LETTERBOX_STRETCH_LOGGED.swap(true, Ordering::Relaxed) {
            log!("d3d9: letterbox StretchRect failed: {hr:#x}");
        }
        release(back);
        release(target);
    }
    letterbox_place(overlay, cw, ch);
    Some(chain)
}

static FRAMED_PICTURE: Mutex<Option<[f32; 4]>> = Mutex::new(None);

/// With the Sinden frame, the part of the game's window the letterbox shows its picture in
/// (left, right, top, bottom fractions), for guns aiming over the whole screen.
pub fn framed_picture() -> Option<[f32; 4]> {
    *FRAMED_PICTURE.lock().unwrap()
}

/// With the Sinden frame, a game's own `Present` destination (Block King Ball Shooter: its 4:3
/// picture at the window's left edge) is dropped: the picture goes centered inside the frame,
/// black around, at that destination's aspect. That aspect, `None` without the frame or a
/// destination.
unsafe fn framed_destination(dst: P) -> Option<(u32, u32)> {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if dst.is_null() || crate::border::config().is_none() {
        return None;
    }
    let [l, t, r, b] = unsafe { std::ptr::read(dst as *const [i32; 4]) };
    let (w, h) = (r - l, b - t);
    if w <= 0 || h <= 0 {
        return None;
    }
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log!("d3d9: Present destination {w}x{h} at {l},{t} centered inside the Sinden frame");
    }
    Some((w as u32, h as u32))
}

/// The letterbox's swap chain released (before a device `Reset`).
fn letterbox_reset() {
    if let Some(l) = LETTERBOX.lock().unwrap().take() {
        unsafe { release(l.chain as P) };
    }
}

/// The letterbox's window: a child of the game's window (created once per parent), its messages
/// handled. A child, not a topmost popup: Batocera's openbox kept the game's screen-sized window
/// (its fullscreen layer) above a topmost one, the game's unpresented window showed white.
fn letterbox_window(parent: P) -> P {
    child_window(&LETTERBOX_WINDOW, parent, "WalLetterbox")
}

/// A disabled child window covering `parent` (kept in `slot`, made again for another parent),
/// for a swap chain of the payload's over the game's picture: the letterbox, the D3D11 shader chain.
pub(crate) fn child_window(slot: &AtomicUsize, parent: P, name: &str) -> P {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetParent, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, WNDCLASSW,
        WS_CHILD, WS_CLIPSIBLINGS, WS_DISABLED,
    };
    let mut hwnd = slot.load(Ordering::Relaxed) as P;
    if !hwnd.is_null() && unsafe { GetParent(hwnd) } != parent {
        // a new game window (its swap chain, on the old letterbox window, is then recreated)
        unsafe { DestroyWindow(hwnd) };
        hwnd = std::ptr::null_mut();
    }
    if hwnd.is_null() {
        let class: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let instance = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) };
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(DefWindowProcW),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        unsafe { RegisterClassW(&wc) };
        // disabled: the mouse goes to the game's window. No WM_PARENTNOTIFY: a parent of
        // another thread (Unity 3.5's render thread presents, its main thread owns the window
        // and waits for that frame: Happy Water Sprite II) would never answer it.
        let style = WS_CHILD | WS_CLIPSIBLINGS | WS_DISABLED;
        hwnd = unsafe { CreateWindowExW(windows_sys::Win32::UI::WindowsAndMessaging::WS_EX_NOPARENTNOTIFY, class.as_ptr(), class.as_ptr(), style, 0, 0, 1, 1, parent, std::ptr::null_mut(), instance, std::ptr::null()) };
        log!("{name}: window {hwnd:?}");
        slot.store(hwnd as usize, Ordering::Relaxed);
    }
    // it belongs to the game's render thread, which may have no message loop
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while !hwnd.is_null() && unsafe { PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) } != 0 {
        unsafe { DispatchMessageW(&msg) };
    }
    hwnd
}

/// Keeps the letterbox window shown over the whole client area of its parent (`w`x`h`).
/// The parent does not clip its children (`WS_CLIPCHILDREN` removed): Wine then composited both
/// windows' Vulkan surfaces offscreen, a black screen on Batocera's NVIDIA Xorg (Blazing Angels);
/// without it the parent's stays on screen, the letterbox's copied over it (Dariusburst).
pub(crate) fn letterbox_place(hwnd: P, w: i32, h: i32) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetClientRect, GetParent, GetWindowLongW, HWND_TOP, IsWindowVisible, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowLongW,
        SetWindowPos, WS_CLIPCHILDREN,
    };
    let parent = unsafe { GetParent(hwnd) };
    let style = unsafe { GetWindowLongW(parent, GWL_STYLE) } as u32;
    if !parent.is_null() && style & WS_CLIPCHILDREN != 0 {
        // a parent of another thread is sent WM_STYLECHANGING/WM_STYLECHANGED: changed from a
        // thread of its own, the presenting thread not waiting for that thread's next message
        // loop (Happy Water Sprite II: Unity's main thread waits for the render thread's frame)
        let other = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(parent, std::ptr::null_mut()) }
            != unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        let (window, clipped) = (parent as usize, (style & !WS_CLIPCHILDREN) as i32);
        let change = move || unsafe { SetWindowLongW(window as _, GWL_STYLE, clipped) };
        if other {
            std::thread::spawn(change);
        } else {
            change();
        }
        log!("d3d9: letterbox parent {parent:?} no longer clips its children (style {style:#x})");
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(hwnd, &mut r) };
    if unsafe { IsWindowVisible(hwnd) } != 0 && (r.right, r.bottom) == (w, h) {
        return;
    }
    unsafe { SetWindowPos(hwnd, HWND_TOP, 0, 0, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW) };
}

/// `WAL_D3D9_SOURCE`: the back buffer rectangle presented, when the game gives none.
fn source_rect(src: P, rect: &mut [i32; 4]) -> P {
    let Some(r) = *SOURCE.lock().unwrap() else { return src };
    if !src.is_null() {
        return src;
    }
    *rect = r;
    rect.as_mut_ptr().cast()
}

/// `Present` rectangles, dropped with `WAL_D3D9_WINDOWED_SIZE` (logged the first time).
fn whole_window(src: P, dst: P) -> (P, P) {
    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if src.is_null() && dst.is_null() {
        return (src, dst);
    }
    if WINDOWED_SIZE.lock().unwrap().is_none() {
        // borderless: a present of the whole picture 1:1 (a destination of its size at 0,0:
        // Half-Life 2 Survivor's Source engine, KOF Sky Stage) in the window made screen-sized,
        // the picture stretched over it instead
        let picture = if borderless() { *BORDERLESS_ASPECT.lock().unwrap() } else { None };
        let rect = |r: P| if r.is_null() { None } else { Some(unsafe { std::ptr::read(r as *const [i32; 4]) }) };
        static LOGGED_RECTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if borderless() && !LOGGED_RECTS.swap(true, Ordering::Relaxed) {
            log!("d3d9: Present rectangles: source {:?}, destination {:?}, picture {picture:?}", rect(src), rect(dst));
        }
        let whole = |r: Option<[i32; 4]>, (w, h): (u32, u32)| r.is_some_and(|r| r[0] == 0 && r[1] == 0 && r[2] == w as i32 && r[3] == h as i32);
        if let Some(size) = picture
            && whole(rect(dst), size)
            && (src.is_null() || whole(rect(src), size))
        {
            static LOGGED_WHOLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED_WHOLE.swap(true, Ordering::Relaxed) {
                log!("d3d9: Present of the whole {}x{} picture stretched over the window", size.0, size.1);
            }
            return (std::ptr::null_mut(), std::ptr::null_mut());
        }
        return (src, dst);
    }
    if !LOGGED.swap(true, Ordering::Relaxed) {
        let rect = |r: P| if r.is_null() { None } else { Some(unsafe { std::ptr::read(r as *const [i32; 4]) }) };
        log!("d3d9: Present rectangles dropped (source {:?}, destination {:?})", rect(src), rect(dst));
    }
    (std::ptr::null_mut(), std::ptr::null_mut())
}

/// D3DSURFACE_DESC
#[repr(C)]
#[derive(Default)]
struct SurfaceDesc {
    format: u32,
    kind: u32,
    usage: u32,
    pool: u32,
    multisample: u32,
    multisample_quality: u32,
    width: u32,
    height: u32,
}

unsafe fn capture(dev: P, path: &str) -> Result<(), String> {
    unsafe {
        let get_back_buffer: unsafe extern "system" fn(P, u32, u32, u32, *mut P) -> HRESULT =
            std::mem::transmute(method(dev, DEV_GET_BACK_BUFFER));
        let mut back: P = std::ptr::null_mut();
        if get_back_buffer(dev, 0, 0, 0, &mut back) < 0 || back.is_null() {
            return Err("GetBackBuffer failed".into());
        }
        capture_surface(dev, back, path)
    }
}

/// Writes render target `back` (released) as a BMP.
unsafe fn capture_surface(dev: P, back: P, path: &str) -> Result<(), String> {
    unsafe {
        let get_desc: unsafe extern "system" fn(P, *mut SurfaceDesc) -> HRESULT = std::mem::transmute(method(back, SURF_GET_DESC));
        let mut desc = SurfaceDesc::default();
        get_desc(back, &mut desc);
        if !supported(desc.format) {
            release(back);
            return Err(format!("unsupported back buffer format {}", desc.format));
        }
        // a multisampled back buffer: GetRenderTargetData refuses it, resolved first
        let mut back = back;
        if desc.multisample != 0 {
            let create_rt: unsafe extern "system" fn(P, u32, u32, u32, u32, u32, i32, *mut P, P) -> HRESULT =
                std::mem::transmute(method(dev, DEV_CREATE_RENDER_TARGET));
            let mut resolved: P = std::ptr::null_mut();
            if create_rt(dev, desc.width, desc.height, desc.format, 0, 0, 0, &mut resolved, std::ptr::null_mut()) < 0 {
                release(back);
                return Err("CreateRenderTarget failed".into());
            }
            let stretch: unsafe extern "system" fn(P, P, P, P, P, u32) -> HRESULT = std::mem::transmute(method(dev, DEV_STRETCH_RECT));
            let hr = stretch(dev, back, std::ptr::null_mut(), resolved, std::ptr::null_mut(), 0);
            release(back);
            back = resolved;
            if hr < 0 {
                release(back);
                return Err(format!("StretchRect failed {hr:#x}"));
            }
        }
        let create: unsafe extern "system" fn(P, u32, u32, u32, u32, *mut P, P) -> HRESULT =
            std::mem::transmute(method(dev, DEV_CREATE_OFFSCREEN_PLAIN_SURFACE));
        let mut sys: P = std::ptr::null_mut();
        if create(dev, desc.width, desc.height, desc.format, D3DPOOL_SYSTEMMEM, &mut sys, std::ptr::null_mut()) < 0 {
            release(back);
            return Err("CreateOffscreenPlainSurface failed".into());
        }
        let get_data: unsafe extern "system" fn(P, P, P) -> HRESULT = std::mem::transmute(method(dev, DEV_GET_RENDER_TARGET_DATA));
        let hr = get_data(dev, back, sys);
        release(back);
        if hr < 0 {
            release(sys);
            return Err(format!("GetRenderTargetData failed {hr:#x}"));
        }
        #[repr(C)]
        struct Locked {
            pitch: i32,
            bits: *const u8,
        }
        let mut locked = Locked { pitch: 0, bits: std::ptr::null() };
        let lock: unsafe extern "system" fn(P, *mut Locked, P, u32) -> HRESULT = std::mem::transmute(method(sys, SURF_LOCK_RECT));
        if lock(sys, &mut locked, std::ptr::null_mut(), D3DLOCK_READONLY) < 0 {
            release(sys);
            return Err("LockRect failed".into());
        }
        let pixels = read_pixels(locked.bits, locked.pitch, desc.width, desc.height, desc.format);
        let unlock: unsafe extern "system" fn(P) -> HRESULT = std::mem::transmute(method(sys, SURF_UNLOCK_RECT));
        unlock(sys);
        release(sys);
        save(path, desc.width, desc.height, &pixels)
    }
}

/// Copies a locked surface as BGRX (16-bit formats expanded).
unsafe fn read_pixels(bits: *const u8, pitch: i32, w: u32, h: u32, format: u32) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    let bpp = if matches!(format, D3DFMT_X8R8G8B8 | D3DFMT_A8R8G8B8 | D3DFMT_A2R10G10B10) { 4 } else { 2 };
    let mut pixels = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = unsafe { std::slice::from_raw_parts(bits.offset(y as isize * pitch as isize), w * bpp) };
        if format == D3DFMT_A2R10G10B10 {
            for px in row.chunks_exact(4) {
                pixels.extend_from_slice(&bgrx_from_10bit(u32::from_le_bytes([px[0], px[1], px[2], px[3]])));
            }
            continue;
        }
        if bpp == 4 {
            pixels.extend_from_slice(row);
            continue;
        }
        for px in row.chunks_exact(2) {
            let v = u16::from_le_bytes([px[0], px[1]]) as u32;
            let (r, g, b) = if format == D3DFMT_R5G6B5 {
                ((v >> 11) * 255 / 31, (v >> 5 & 63) * 255 / 63, (v & 31) * 255 / 31)
            } else {
                ((v >> 10 & 31) * 255 / 31, (v >> 5 & 31) * 255 / 31, (v & 31) * 255 / 31)
            };
            pixels.extend_from_slice(&[b as u8, g as u8, r as u8, 0]);
        }
    }
    pixels
}

fn save(path: &str, w: u32, h: u32, pixels: &[u8]) -> Result<(), String> {
    write_bmp(path, w, h, pixels).map_err(|e| e.to_string())?;
    log!("screenshot: {path} ({w}x{h})");
    memdump(&path.replace("shot-", "mem-").replace(".bmp", ".bin"));
    Ok(())
}

/// `WAL_MEMDUMP=<rva>-<rva>`: the game executable's memory in that range (unreadable pages
/// as zeros), written next to the screenshot.
fn memdump(path: &str) {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, VirtualQuery};
    let Ok(range) = std::env::var("WAL_MEMDUMP") else { return };
    let hex = |v: &str| usize::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok();
    let Some((Some(start), Some(end))) = range.split_once('-').map(|(a, b)| (hex(a), hex(b))) else {
        log!("memdump: bad range {range:?}");
        return;
    };
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    let mut out = vec![0u8; end.saturating_sub(start)];
    let mut off = 0;
    while off < out.len() {
        let addr = base + start + off;
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { VirtualQuery(addr as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
            break;
        }
        let n = (info.BaseAddress as usize + info.RegionSize - addr).min(out.len() - off);
        if info.State == MEM_COMMIT {
            let src = unsafe { std::slice::from_raw_parts(addr as *const u8, n) };
            out[off..off + n].copy_from_slice(src);
        }
        off += n;
    }
    if let Err(e) = std::fs::write(path, &out) {
        log!("memdump: {path}: {e}");
    }
}

/// 32-bit top-down BMP (BGRX rows, as in X8R8G8B8 surfaces).
pub fn write_bmp(path: &str, w: u32, h: u32, bgrx: &[u8]) -> std::io::Result<()> {
    let mut f = std::fs::File::create(path)?;
    let size = 54 + bgrx.len() as u32;
    f.write_all(b"BM")?;
    f.write_all(&size.to_le_bytes())?;
    f.write_all(&0u32.to_le_bytes())?;
    f.write_all(&54u32.to_le_bytes())?;
    f.write_all(&40u32.to_le_bytes())?;
    f.write_all(&(w as i32).to_le_bytes())?;
    f.write_all(&(-(h as i32)).to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&32u16.to_le_bytes())?;
    f.write_all(&[0u8; 24])?;
    f.write_all(bgrx)
}

/// Direct3D 8: same shims. Slots: IDirect3D8::CreateDevice 15; IDirect3DDevice8 Reset 14,
/// Present 15, GetBackBuffer 16, CreateImageSurface 27, CopyRects 28; IDirect3DSurface8
/// GetDesc 8, LockRect 9, UnlockRect 10.
mod d3d8 {
    /// Each patched vtable entry's original (address of the entry, its function): the game's
    /// objects may have other vtables than the first one patched, or their entry replaced after
    /// it (Windows' application compatibility shims, apphelp.dll: KOF Maximum Impact Regulation
    /// A's second `CreateDevice` went through apphelp's own entry straight to Direct3D 8, a
    /// fullscreen device: the screen put in 640x480, the picture zoomed and cut).
    static ORIGS: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());

    /// Method `slot` of `obj`'s vtable replaced by `f` (whatever an earlier object's patch did).
    unsafe fn patch(obj: P, slot: usize, f: usize, first: &AtomicUsize) {
        use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
        let entry = unsafe { (*(obj as *const *mut usize)).add(slot) };
        if unsafe { *entry } == f {
            return;
        }
        let mut origs = ORIGS.lock().unwrap();
        let mut old = 0;
        unsafe {
            VirtualProtect(entry.cast(), size_of::<usize>(), PAGE_READWRITE, &mut old);
            let previous = *entry;
            // an entry's first original kept: what replaced our patch since is a hook leading
            // back to it (two_screens.rs's Present wraps ours on each device: recorded as the
            // original, the two called each other, Lethal Enforcers 3 and Wartran Troopers
            // black); apphelp's own entry goes straight to Direct3D 8 as the first one did
            if !origs.iter().any(|e| e.0 == entry as usize) {
                origs.push((entry as usize, previous));
            }
            let _ = first.compare_exchange(0, previous, Ordering::Relaxed, Ordering::Relaxed);
            *entry = f;
            VirtualProtect(entry.cast(), size_of::<usize>(), old, &mut old);
        }
    }

    /// The original of method `slot` for `obj` (its own vtable's).
    fn original(obj: P, slot: usize, first: &AtomicUsize) -> usize {
        let entry = unsafe { (*(obj as *const *const usize)).add(slot) } as usize;
        ORIGS.lock().unwrap().iter().find(|e| e.0 == entry).map_or_else(|| first.load(Ordering::Relaxed), |e| e.1)
    }
    use super::*;

    const D3D_CREATE_DEVICE: usize = 15;
    const DEV_RESET: usize = 14;
    const DEV_PRESENT: usize = 15;
    const DEV_GET_BACK_BUFFER: usize = 16;
    const DEV_CREATE_IMAGE_SURFACE: usize = 27;
    const DEV_COPY_RECTS: usize = 28;
    const SURF_GET_DESC: usize = 8;
    const SURF_LOCK_RECT: usize = 9;
    const SURF_UNLOCK_RECT: usize = 10;
    /// D3DPRESENT_PARAMETERS (8): Width, Height, Format, Count, MultiSample, SwapEffect,
    /// hDeviceWindow, Windowed, ...
    pub(super) const WINDOWED: usize = 7;

    pub static ORIG_CREATE8: AtomicUsize = AtomicUsize::new(0);
    static ORIG_CREATE_DEVICE: AtomicUsize = AtomicUsize::new(0);
    static ORIG_PRESENT: AtomicUsize = AtomicUsize::new(0);
    static ORIG_RESET: AtomicUsize = AtomicUsize::new(0);
    static ORIG_CREATE_TEXTURE: AtomicUsize = AtomicUsize::new(0);
    const DEV_CREATE_TEXTURE: usize = 20;
    /// [`super::d3d8_software_dynamic_textures`].
    pub(super) static SOFTWARE_DYNAMIC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// `CreateTexture` of a dynamic texture (`Usage` exactly D3DUSAGE_DYNAMIC): with
    /// D3DUSAGE_SOFTWAREPROCESSING too.
    unsafe extern "system" fn create_texture(dev: P, w: u32, h: u32, levels: u32, usage: u32, format: u32, pool: u32, out: *mut P) -> HRESULT {
        const DYNAMIC: u32 = 0x200;
        const SOFTWARE_PROCESSING: u32 = 0x10;
        let usage = if usage == DYNAMIC {
            static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, Ordering::Relaxed) {
                log!("d3d8: dynamic textures created with software processing usage");
            }
            DYNAMIC | SOFTWARE_PROCESSING
        } else {
            usage
        };
        let orig: unsafe extern "system" fn(P, u32, u32, u32, u32, u32, u32, *mut P) -> HRESULT =
            unsafe { std::mem::transmute(original(dev, DEV_CREATE_TEXTURE, &ORIG_CREATE_TEXTURE)) };
        unsafe { orig(dev, w, h, levels, usage, format, pool, out) }
    }

    pub unsafe extern "system" fn create8(sdk: u32) -> P {
        let orig: unsafe extern "system" fn(u32) -> P = unsafe { std::mem::transmute(ORIG_CREATE8.load(Ordering::Relaxed)) };
        let d3d = unsafe { orig(sdk) };
        if !d3d.is_null() {
            let (vtable, entry) = unsafe { (*(d3d as *const usize), *(*(d3d as *const *const usize)).add(D3D_CREATE_DEVICE)) };
            log!("d3d8: Direct3DCreate8 {d3d:?}, vtable {vtable:#x}, CreateDevice {entry:#x}{}", crate::crash::symbolize(entry).map(|s| format!(" ({s})")).unwrap_or_default());
            unsafe { patch(d3d, D3D_CREATE_DEVICE, create_device as *const () as usize, &ORIG_CREATE_DEVICE) };
            if !crate::registry::under_wine() {
                unsafe {
                    patch(d3d, MODE_COUNT, mode_count as *const () as usize, &ORIG_MODE_COUNT);
                    patch(d3d, ENUM_MODES, enum_modes as *const () as usize, &ORIG_ENUM_MODES);
                    patch(d3d, CHECK_DEVICE_TYPE, check_device_type as *const () as usize, &ORIG_CHECK_DEVICE_TYPE);
                }
            }
        }
        d3d
    }

    // IDirect3D8: GetAdapterModeCount, EnumAdapterModes, CheckDeviceType
    const MODE_COUNT: usize = 6;
    const ENUM_MODES: usize = 7;
    const CHECK_DEVICE_TYPE: usize = 9;
    static ORIG_MODE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static ORIG_ENUM_MODES: AtomicUsize = AtomicUsize::new(0);
    static ORIG_CHECK_DEVICE_TYPE: AtomicUsize = AtomicUsize::new(0);
    const R5G6B5: u32 = 23;
    const X8R8G8B8: u32 = 22;

    /// Native Windows 10/11 Direct3D 8 lists no 16-bit display mode (Wine does): a game picking its
    /// R5G6B5 mode found none (GigaWing Generations: a 32767x32767 device, then a crash). Each
    /// mode is listed a second time as R5G6B5 (the device is made windowed in 32-bit colour).
    fn has_16bit(d3d: P, adapter: u32, count: u32) -> bool {
        let enum_modes: unsafe extern "system" fn(P, u32, u32, *mut [u32; 4]) -> HRESULT =
            unsafe { std::mem::transmute(original(d3d, ENUM_MODES, &ORIG_ENUM_MODES)) };
        (0..count).any(|i| {
            let mut m = [0u32; 4];
            (unsafe { enum_modes(d3d, adapter, i, &mut m) }) >= 0 && m[3] == R5G6B5
        })
    }

    unsafe extern "system" fn mode_count(d3d: P, adapter: u32) -> u32 {
        let orig: unsafe extern "system" fn(P, u32) -> u32 = unsafe { std::mem::transmute(original(d3d, MODE_COUNT, &ORIG_MODE_COUNT)) };
        let n = unsafe { orig(d3d, adapter) };
        if n == 0 || has_16bit(d3d, adapter, n) { n } else { n * 2 }
    }

    unsafe extern "system" fn enum_modes(d3d: P, adapter: u32, index: u32, mode: *mut [u32; 4]) -> HRESULT {
        let orig: unsafe extern "system" fn(P, u32, u32, *mut [u32; 4]) -> HRESULT = unsafe { std::mem::transmute(original(d3d, ENUM_MODES, &ORIG_ENUM_MODES)) };
        let count: unsafe extern "system" fn(P, u32) -> u32 = unsafe { std::mem::transmute(original(d3d, MODE_COUNT, &ORIG_MODE_COUNT)) };
        let n = unsafe { count(d3d, adapter) };
        if index < n || has_16bit(d3d, adapter, n) {
            return unsafe { orig(d3d, adapter, index, mode) };
        }
        let hr = unsafe { orig(d3d, adapter, index - n, mode) };
        if hr >= 0 && !mode.is_null() {
            unsafe { (*mode)[3] = R5G6B5 };
        }
        hr
    }

    unsafe extern "system" fn check_device_type(d3d: P, adapter: u32, kind: u32, display: u32, back: u32, windowed: i32) -> HRESULT {
        let orig: unsafe extern "system" fn(P, u32, u32, u32, u32, i32) -> HRESULT =
            unsafe { std::mem::transmute(original(d3d, CHECK_DEVICE_TYPE, &ORIG_CHECK_DEVICE_TYPE)) };
        let hr = unsafe { orig(d3d, adapter, kind, display, back, windowed) };
        if hr < 0 && (display == R5G6B5 || back == R5G6B5) {
            let fix = |f: u32| if f == R5G6B5 { X8R8G8B8 } else { f };
            return unsafe { orig(d3d, adapter, kind, fix(display), fix(back), windowed) };
        }
        hr
    }

    unsafe extern "system" fn create_device(d3d: P, adapter: u32, kind: u32, window: P, flags: u32, params: P, out: *mut P) -> HRESULT {
        let orig: unsafe extern "system" fn(P, u32, u32, P, u32, P, *mut P) -> HRESULT =
            unsafe { std::mem::transmute(original(d3d, D3D_CREATE_DEVICE, &ORIG_CREATE_DEVICE)) };
        super::FOCUS_WINDOW.store(window as usize, Ordering::Relaxed);
        unsafe { override_size_at(params, WINDOWED) };
        unsafe { crate::rotate_d3d8::prepare(params, window) };
        let mut hr = unsafe { orig(d3d, adapter, kind, window, flags, params, out) };
        if hr < 0 && unsafe { super::fullscreen_fallback(hr, params, WINDOWED, 6, window) } {
            hr = unsafe { orig(d3d, adapter, kind, window, flags, params, out) };
        }
        if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
            if !params.is_null() {
                let p = params as *const u32;
                let device_window = unsafe { *p.add(6) } as usize as P;
                // `Present`'s window when it passes none (the aspect's rectangle)
                super::DEVICE_WINDOW.store(if device_window.is_null() { window } else { device_window } as usize, Ordering::Relaxed);
                super::cover_borderless(if device_window.is_null() { window } else { device_window });
                unsafe {
                    log!(
                        "d3d8: device {}x{} windowed {}, focus window {}, device window {}",
                        *p, *p.add(1), *p.add(WINDOWED), describe_window(window), describe_window(device_window)
                    );
                }
            }
            unsafe {
                patch(*out, DEV_PRESENT, present as *const () as usize, &ORIG_PRESENT);
                patch(*out, DEV_RESET, reset as *const () as usize, &ORIG_RESET);
                if SOFTWARE_DYNAMIC.load(Ordering::Relaxed) {
                    patch(*out, DEV_CREATE_TEXTURE, create_texture as *const () as usize, &ORIG_CREATE_TEXTURE);
                }
            }
        } else if !params.is_null() {
            let p = params as *const u32;
            unsafe {
                log!(
                    "d3d8: CreateDevice failed {hr:#x}: {}x{} format {} buffers {} multisample {} swap {} windowed {} refresh {} interval {:#x}, behavior {flags:#x}",
                    *p, *p.add(1), *p.add(2), *p.add(3), *p.add(4), *p.add(5), *p.add(7), *p.add(11), *p.add(12)
                );
            }
        }
        hr
    }

    unsafe extern "system" fn reset(dev: P, params: P) -> HRESULT {
        crate::border_d3d8::reset();
        crate::shader_d3d8::reset();
        crate::overlay_d3d8::reset();
        crate::rotate_d3d8::reset();
        unsafe { override_size_at(params, WINDOWED) };
        unsafe { crate::rotate_d3d8::prepare(params, super::FOCUS_WINDOW.load(Ordering::Relaxed) as P) };
        let orig: unsafe extern "system" fn(P, P) -> HRESULT = unsafe { std::mem::transmute(original(dev, DEV_RESET, &ORIG_RESET)) };
        unsafe { orig(dev, params) }
    }

    unsafe extern "system" fn present(dev: P, src: P, dst: P, window: P, dirty: P) -> HRESULT {
        if std::env::var_os("WAL_HANG_REPORT").is_some() {
            crate::crash::heartbeat();
        }
        super::pace_present();
        super::count_present();
        // the payload's picture over the game (a card binder)
        crate::overlay_d3d8::draw(dev);
        if let Some(path) = screenshot_due() {
            if let Err(e) = unsafe { capture(dev, &path) } {
                log!("screenshot: {path}: {e}");
            }
        }
        // `WAL_ROTATE`: the picture turned in a screen-sized swap chain of its own
        if let Some(hr) = unsafe { crate::rotate_d3d8::present(dev, window, super::DEVICE_WINDOW.load(Ordering::Relaxed) as P) } {
            return hr;
        }
        // `WAL_SHADER`: the picture through the shader chain (Direct3D 11) over the game's window,
        // the game's own Present still run under it
        crate::shader_d3d8::present(dev, if window.is_null() { super::DEVICE_WINDOW.load(Ordering::Relaxed) as P } else { window });
        let orig: unsafe extern "system" fn(P, P, P, P, P) -> HRESULT = unsafe { std::mem::transmute(original(dev, DEV_PRESENT, &ORIG_PRESENT)) };
        // as Direct3D 9's: the windowed size's rectangles dropped, the picture presented to the
        // centered rectangle of `WAL_D3D9_ASPECT` (Photo Finish Racing: a screen-sized window,
        // GNOME kept a 4:3 one under its top bar)
        let (src, dst) = super::whole_window(src, dst);
        let mut rect = [0i32; 4];
        let dst = unsafe { super::aspect_rect(dst, window, &mut rect) };
        let clean=crate::border_d3d8::begin(dev);
        let result=unsafe { orig(dev, src, dst, window, dirty) };
        crate::border_d3d8::end(dev,clean);
        result
    }

    /// D3DSURFACE_DESC (8)
    #[repr(C)]
    #[derive(Default)]
    struct SurfaceDesc {
        format: u32,
        kind: u32,
        usage: u32,
        pool: u32,
        size: u32,
        multisample: u32,
        width: u32,
        height: u32,
    }

    unsafe fn capture(dev: P, path: &str) -> Result<(), String> {
        unsafe {
            let get_back_buffer: unsafe extern "system" fn(P, u32, u32, *mut P) -> HRESULT =
                std::mem::transmute(method(dev, DEV_GET_BACK_BUFFER));
            let mut back: P = std::ptr::null_mut();
            if get_back_buffer(dev, 0, 0, &mut back) < 0 || back.is_null() {
                return Err("GetBackBuffer failed".into());
            }
            let get_desc: unsafe extern "system" fn(P, *mut SurfaceDesc) -> HRESULT = std::mem::transmute(method(back, SURF_GET_DESC));
            let mut desc = SurfaceDesc::default();
            get_desc(back, &mut desc);
            if !supported(desc.format) {
                release(back);
                return Err(format!("unsupported back buffer format {}", desc.format));
            }
            let create: unsafe extern "system" fn(P, u32, u32, u32, *mut P) -> HRESULT =
                std::mem::transmute(method(dev, DEV_CREATE_IMAGE_SURFACE));
            let mut sys: P = std::ptr::null_mut();
            if create(dev, desc.width, desc.height, desc.format, &mut sys) < 0 {
                release(back);
                return Err("CreateImageSurface failed".into());
            }
            let copy: unsafe extern "system" fn(P, P, P, u32, P, P) -> HRESULT = std::mem::transmute(method(dev, DEV_COPY_RECTS));
            let hr = copy(dev, back, std::ptr::null_mut(), 0, sys, std::ptr::null_mut());
            release(back);
            if hr < 0 {
                release(sys);
                return Err(format!("CopyRects failed {hr:#x}"));
            }
            #[repr(C)]
            struct Locked {
                pitch: i32,
                bits: *const u8,
            }
            let mut locked = Locked { pitch: 0, bits: std::ptr::null() };
            let lock: unsafe extern "system" fn(P, *mut Locked, P, u32) -> HRESULT = std::mem::transmute(method(sys, SURF_LOCK_RECT));
            if lock(sys, &mut locked, std::ptr::null_mut(), D3DLOCK_READONLY) < 0 {
                release(sys);
                return Err("LockRect failed".into());
            }
            let pixels = read_pixels(locked.bits, locked.pitch, desc.width, desc.height, desc.format);
            let unlock: unsafe extern "system" fn(P) -> HRESULT = std::mem::transmute(method(sys, SURF_UNLOCK_RECT));
            unlock(sys);
            release(sys);
            save(path, desc.width, desc.height, &pixels)
        }
    }
}

/// A window's handle, parent, style, visibility and screen rectangle, for the device logs.
fn describe_window(hwnd: P) -> String {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GWL_STYLE, GetParent, GetWindowLongW, GetWindowRect, IsWindowVisible};
    if hwnd.is_null() {
        return "null".into();
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe {
        GetWindowRect(hwnd, &mut r);
        format!(
            "{hwnd:?} (parent {:?}, style {:#x} ex {:#x}, visible {}, {},{} {}x{})",
            GetParent(hwnd),
            GetWindowLongW(hwnd, GWL_STYLE),
            GetWindowLongW(hwnd, GWL_EXSTYLE),
            IsWindowVisible(hwnd),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top
        )
    }
}


/// Logs a created device: back buffer size, windowed, focus and device windows.
unsafe fn log_device(api: &str, params: P, windowed_index: usize, window: P) {
    if params.is_null() {
        return;
    }
    let p = params as *const u32;
    let hwnd_index=if windowed_index==d3d8::WINDOWED { 6 } else { D3D9_HWND };
    let device_window = unsafe { *(p.add(hwnd_index).cast::<usize>()) } as P;
    unsafe {
        log!(
            "{api}: device {}x{} windowed {}, focus window {}, device window {}",
            *p, *p.add(1), *p.add(windowed_index), describe_window(window), describe_window(device_window)
        );
    }
}


struct BorderSurface {
    device: usize,
    size: (u32, u32, u32),
    surface: usize,
}
static BORDER_SURFACE: Mutex<Option<BorderSurface>> = Mutex::new(None);
fn border_reset() {
    if let Some((_, tex, states)) = BORDER_BEZEL9.lock().unwrap().take() {
        unsafe {
            release(tex as P);
            release(states as P);
        }
    }
    if let Some(s) = BORDER_SURFACE.lock().unwrap().take() {
        unsafe { release(s.surface as P) };
    }
}
unsafe fn border_back(dev: P, chain: Option<P>) -> Option<P> {
    let mut back: P = std::ptr::null_mut();
    let hr = if let Some(chain) = chain {
        let get: unsafe extern "system" fn(P, u32, u32, *mut P) -> HRESULT =
            unsafe { std::mem::transmute(method(chain, 5)) };
        unsafe { get(chain, 0, 0, &mut back) }
    } else {
        let get: unsafe extern "system" fn(P, u32, u32, u32, *mut P) -> HRESULT =
            unsafe { std::mem::transmute(method(dev, DEV_GET_BACK_BUFFER)) };
        unsafe { get(dev, 0, 0, 0, &mut back) }
    };
    (hr >= 0 && !back.is_null()).then_some(back)
}
unsafe fn border_begin(dev: P, chain: Option<P>) -> bool {
    if crate::border::config().is_none() {
        return false;
    }
    let Some(back) = (unsafe { border_back(dev, chain) }) else {
        return false;
    };
    let desc_fn: unsafe extern "system" fn(P, *mut SurfaceDesc) -> HRESULT =
        unsafe { std::mem::transmute(method(back, SURF_GET_DESC)) };
    let mut desc = SurfaceDesc::default();
    if unsafe { desc_fn(back, &mut desc) } < 0 {
        unsafe { release(back) };
        return false;
    }
    let Some((rect, bx, by, rgb)) = crate::border::geometry(desc.width, desc.height) else {
        unsafe { release(back) };
        return false;
    };
    let mut state = BORDER_SURFACE.lock().unwrap();
    let size = (desc.width, desc.height, desc.format);
    if state
        .as_ref()
        .is_some_and(|s| s.device != dev as usize || s.size != size)
    {
        unsafe { release(state.take().unwrap().surface as P) };
    }
    if state.is_none() {
        let create: unsafe extern "system" fn(
            P,
            u32,
            u32,
            u32,
            u32,
            u32,
            i32,
            *mut P,
            P,
        ) -> HRESULT = unsafe { std::mem::transmute(method(dev, DEV_CREATE_RENDER_TARGET)) };
        let mut surface: P = std::ptr::null_mut();
        if unsafe {
            create(
                dev,
                desc.width,
                desc.height,
                desc.format,
                0,
                0,
                0,
                &mut surface,
                std::ptr::null_mut(),
            )
        } < 0
        {
            unsafe { release(back) };
            return false;
        }
        *state = Some(BorderSurface {
            device: dev as usize,
            size,
            surface: surface as usize,
        });
    }
    let clean = state.as_ref().unwrap().surface as P;
    let stretch: unsafe extern "system" fn(P, P, *const i32, P, *const i32, u32) -> HRESULT =
        unsafe { std::mem::transmute(method(dev, DEV_STRETCH_RECT)) };
    let fill: unsafe extern "system" fn(P, P, *const i32, u32) -> HRESULT =
        unsafe { std::mem::transmute(method(dev, DEV_COLOR_FILL)) };
    let ok = unsafe { stretch(dev, back, std::ptr::null(), clean, std::ptr::null(), 0) } >= 0;
    if ok {
        unsafe { fill(dev, back, std::ptr::null(), 0xff000000) };
        let (ox, oy) = crate::border::outline(desc.width, desc.height);
        for strip in crate::border::strips(desc.width as i32, desc.height as i32, bx, by, ox, oy) {
            unsafe { fill(dev, back, strip.as_ptr(), 0xff000000 | rgb) };
        }
        unsafe {
            stretch(
                dev,
                clean,
                std::ptr::null(),
                back,
                rect.as_ptr(),
                D3DTEXF_LINEAR,
            )
        };
    }
    unsafe { release(back) };
    ok
}
unsafe fn border_end(dev: P, chain: Option<P>, saved: bool) {
    if !saved {
        return;
    }
    let Some(back) = (unsafe { border_back(dev, chain) }) else {
        return;
    };
    if let Some(clean) = BORDER_SURFACE.lock().unwrap().as_ref() {
        let stretch: unsafe extern "system" fn(P, P, *const i32, P, *const i32, u32) -> HRESULT =
            unsafe { std::mem::transmute(method(dev, DEV_STRETCH_RECT)) };
        unsafe {
            stretch(
                dev,
                clean.surface as P,
                std::ptr::null(),
                back,
                std::ptr::null(),
                0,
            )
        };
    }
    unsafe { release(back) };
}

static BORDER_BEZEL9: Mutex<Option<(usize, usize, usize)>> = Mutex::new(None);

/// `WAL_D3D9_BEZEL`'s image (read once).
fn letterbox_bezel_image() -> Option<&'static crate::d3d9_quads::Image> {
    static IMAGE: std::sync::OnceLock<Option<crate::d3d9_quads::Image>> = std::sync::OnceLock::new();
    IMAGE
        .get_or_init(|| {
            let path = std::env::var("WAL_D3D9_BEZEL").ok().filter(|p| !p.trim().is_empty())?;
            match crate::images_d3d11::read_png(std::path::Path::new(path.trim())) {
                Ok(image) => {
                    log!("d3d9: bezel {} ({}x{})", path.trim(), image.w, image.h);
                    Some(crate::d3d9_quads::Image { w: image.w, h: image.h, bgra: image.bgra })
                }
                Err(e) => {
                    log!("d3d9: bezel {}: {e}", path.trim());
                    None
                }
            }
        })
        .as_ref()
}

/// The device's texture of `WAL_D3D9_BEZEL` and its state block.
static LETTERBOX_BEZEL: Mutex<Option<(usize, usize, usize)>> = Mutex::new(None);

/// `WAL_D3D9_BEZEL`: its image drawn on the letterbox's target (`cw`x`h`), aspect kept, before
/// the picture over it.
unsafe fn letterbox_bezel(dev: P, target: P, cw: i32, ch: i32) {
    let Some(image) = letterbox_bezel_image() else { return };
    let mut state = LETTERBOX_BEZEL.lock().unwrap();
    if state.as_ref().is_some_and(|s| s.0 != dev as usize) {
        let (_, tex, states) = state.take().unwrap();
        unsafe {
            release(tex as P);
            release(states as P);
        }
    }
    if state.is_none() {
        let tex = unsafe { crate::d3d9_quads::texture(dev, image) };
        let states = unsafe { crate::d3d9_quads::state_block(dev) };
        if tex.is_null() || states.is_null() {
            unsafe {
                release(tex);
                release(states);
            }
            return;
        }
        *state = Some((dev as usize, tex as usize, states as usize));
    }
    let (_, tex, states) = state.unwrap();
    let r = fit(cw, ch, image.w, image.h);
    unsafe {
        crate::d3d9_quads::draw_on(dev, states as P, target, |_, _| {
            crate::d3d9_quads::quad(dev, tex as P, (r[0] as f32, r[1] as f32, (r[2] - r[0]) as f32, (r[3] - r[1]) as f32));
        });
    }
}
unsafe fn border_bezel9(dev: P, target: P, rect: [i32; 4]) {
    let Some(image) = crate::border::backdrop() else {
        return;
    };
    let mut state = BORDER_BEZEL9.lock().unwrap();
    if state.as_ref().is_some_and(|s| s.0 != dev as usize) {
        let (_, tex, states) = state.take().unwrap();
        unsafe {
            release(tex as P);
            release(states as P);
        }
    }
    if state.is_none() {
        let image = crate::d3d9_quads::Image {
            w: image.w,
            h: image.h,
            bgra: image.bgra.clone(),
        };
        let tex = unsafe { crate::d3d9_quads::texture(dev, &image) };
        let states = unsafe { crate::d3d9_quads::state_block(dev) };
        if tex.is_null() || states.is_null() {
            unsafe {
                release(tex);
                release(states);
            };
            return;
        }
        *state = Some((dev as usize, tex as usize, states as usize));
    }
    let (_, tex, states) = state.unwrap();
    unsafe {
        crate::d3d9_quads::draw_on(dev, states as P, target, |_, _| {
            crate::d3d9_quads::quad(
                dev,
                tex as P,
                (
                    rect[0] as f32,
                    rect[1] as f32,
                    (rect[2] - rect[0]) as f32,
                    (rect[3] - rect[1]) as f32,
                ),
            );
        });
    }
}


/// Returns a referenced resolved surface, releasing the original reference on success.
/// Non-MSAA surfaces pass through without an extra GPU copy.
unsafe fn border_resolve(dev:P,back:P)->P {
    let get_desc:unsafe extern "system" fn(P,*mut SurfaceDesc)->HRESULT=unsafe { std::mem::transmute(method(back,SURF_GET_DESC)) };
    let mut desc=SurfaceDesc::default();
    if unsafe { get_desc(back,&mut desc) }<0 || desc.multisample==0 { return back; }
    let mut state=BORDER_SURFACE.lock().unwrap();
    let size=(desc.width,desc.height,desc.format);
    if state.as_ref().is_some_and(|s|s.device!=dev as usize||s.size!=size) {
        unsafe { release(state.take().unwrap().surface as P); }
    }
    if state.is_none() {
        let create:unsafe extern "system" fn(P,u32,u32,u32,u32,u32,i32,*mut P,P)->HRESULT=unsafe { std::mem::transmute(method(dev,DEV_CREATE_RENDER_TARGET)) };
        let mut surface=std::ptr::null_mut();
        if unsafe { create(dev,desc.width,desc.height,desc.format,0,0,0,&mut surface,std::ptr::null_mut()) }<0 { return back; }
        *state=Some(BorderSurface { device:dev as usize,size,surface:surface as usize });
    }
    let resolved=state.as_ref().unwrap().surface as P;
    let stretch:unsafe extern "system" fn(P,P,*const i32,P,*const i32,u32)->HRESULT=unsafe { std::mem::transmute(method(dev,DEV_STRETCH_RECT)) };
    if unsafe { stretch(dev,back,std::ptr::null(),resolved,std::ptr::null(),0) }<0 { return back; }
    let addref:unsafe extern "system" fn(P)->u32=unsafe { std::mem::transmute(method(resolved,1)) };
    unsafe { addref(resolved);release(back); }
    resolved
}
