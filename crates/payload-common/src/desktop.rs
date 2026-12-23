//! A desktop of another size for the game: `WAL_DESKTOP_SIZE=<w>x<h>`.
//!
//! Portrait cabinet games (Top Gun: Unity at 1080x1920) render at the size of their monitor,
//! and Unity makes no window taller than the desktop: on a 1920x1080 screen the game rendered
//! 1080x1080 and its UI, laid out for 1080x1920, was cut. The game and the DLLs of its
//! directory see a `<w>x<h>` desktop instead (`GetSystemMetrics`, the monitors' areas, the
//! work area, the display modes), and their top-level windows, sized and placed on it, are
//! fitted onto the real screen (aspect kept, centered; the DLLs of its directory loaded later
//! too: `late_hooks.rs`). Direct3D stretches the back buffer the
//! game renders at its own size to that smaller window. DXGI (DXVK) resizes the window to the
//! back buffer itself (`ResizeTarget`: `MoveWindow`): its imports are hooked too. The windows'
//! size limits (`WM_GETMINMAXINFO`, Wine's X size hints) are fitted too. The d3d9 shim reports
//! the desktop as the display mode (`GetAdapterDisplayMode`, the device's `GetDisplayMode`).
//! A mode change to the desktop's size (`ChangeDisplaySettings*`: Unity 5's full screen) is done
//! without changing anything: a portrait mode is none of a landscape screen's (Spider-Man
//! Homecoming, 1080x1920: a black screen on NVIDIA's drivers); `GetDeviceCaps` gives the
//! desktop's size.
//!
//! `WAL_DESKTOP_ACTIVE=1`: the top-level windows never see their deactivation. A window the
//! window manager does not manage (Wine's X11 `Managed=N`: a panel pushed the full-height window
//! down otherwise) may never get the focus: Unity minimized its full screen window (Shooty
//! Skies, Flappy Tickets); shown, a window is told it is active and has the focus (Unity
//! ignored the keys posted to it otherwise). The game's input is the launcher's, not the
//! window's focus. Without `WAL_DESKTOP_SIZE` it applies alone: the process's windows are
//! subclassed as they appear (Tomb Raider on Batocera's Wayland: the focus lost on a reload,
//! Unity paused its full screen window).
//!
//! `WAL_DESKTOP_CLIENT=1`: the top-level windows' client areas answer in desktop units too
//! (`GetClientRect`: the fitted window's client size unscaled, `GetWindowRect`, `ClientToScreen`:
//! places on the desktop). Harikiri Professional Baseball's test menu makes its back buffer and then its window
//! the client size it reads (scaled again on each turn otherwise), its game subtracts its
//! window's origin from its touch position, already in desktop coordinates. `WM_SIZE` gives
//! that client size too. `WAL_DESKTOP_CLIENT_POINTS=1`: `ClientToScreen` takes the client's
//! points in those units (SDL2 reads its size as its client's corner on the screen).
//!
//! `WAL_DESKTOP_STRETCH=1`: with `WAL_KEEP_ASPECT_RATIO=0` (Batocera ES's KEEP ASPECT RATIO off)
//! the desktop is stretched over the whole screen instead (each axis its own scale): a wide game
//! filling a 4:3 screen (DCOP: Unity's 1920x1080 full screen, which letterboxes in a window of
//! another shape).

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{iat, log};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{DEVMODEA, DEVMODEW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXFULLSCREEN, SM_CXMAXIMIZED, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYFULLSCREEN, SM_CYMAXIMIZED, SM_CYSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SPI_GETWORKAREA,
};

type P = *mut c_void;

/// The game's desktop size.
static SIZE: OnceLock<(i32, i32)> = OnceLock::new();

/// The desktop size the game sees (`WAL_DESKTOP_SIZE`), if any.
pub fn size() -> Option<(i32, i32)> {
    SIZE.get().copied()
}

/// `WAL_DESKTOP_CLIENT`: the client size the game's window answers (the desktop's), for the
/// payload's own mouse messages in the game's units.
pub fn client_size() -> Option<(i32, i32)> {
    if CLIENT.load(Ordering::Relaxed) { size() } else { None }
}

static ORIG_METRICS: AtomicUsize = AtomicUsize::new(0);
static ORIG_SPI_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_SPI_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_MONITOR_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_MONITOR_W: AtomicUsize = AtomicUsize::new(0);
/// `WAL_DESKTOP_ACTIVE=1`.
static ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// `WAL_DESKTOP_CLIENT=1`.
static CLIENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// `WAL_DESKTOP_CLIENT_POINTS=1`: `ClientToScreen`'s points in the client's desktop units.
static POINTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static ORIG_ENUM_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_ENUM_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_ENUM_EX_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_ENUM_EX_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_CHANGE_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_CHANGE_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_CHANGE_EX_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_CHANGE_EX_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_DEVICE_CAPS: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_SET_POS: AtomicUsize = AtomicUsize::new(0);
static ORIG_MOVE: AtomicUsize = AtomicUsize::new(0);
static ORIG_SET_PLACEMENT: AtomicUsize = AtomicUsize::new(0);
static ORIG_CLIENT_TO_SCREEN: AtomicUsize = AtomicUsize::new(0);
static ORIG_CLIENT_RECT: AtomicUsize = AtomicUsize::new(0);
static ORIG_WINDOW_RECT: AtomicUsize = AtomicUsize::new(0);

fn screen() -> (i32, i32) {
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

/// The real screen's size (the payload's own calls are not hooked).
pub fn screen_size() -> (i32, i32) {
    screen()
}

/// `WAL_DESKTOP_STRETCH=1` with `WAL_KEEP_ASPECT_RATIO=0`: the desktop stretched over the screen.
pub fn stretched() -> bool {
    static STRETCH: OnceLock<bool> = OnceLock::new();
    *STRETCH.get_or_init(|| {
        std::env::var("WAL_DESKTOP_STRETCH").is_ok_and(|v| v.trim() == "1") && std::env::var("WAL_KEEP_ASPECT_RATIO").is_ok_and(|v| v.trim() == "0")
    })
}

/// The game's desktop on the real screen: horizontal and vertical scales (the same unless
/// stretched), left and top offsets.
fn fit() -> (f64, f64, f64, f64) {
    let (dw, dh) = size().unwrap_or(screen());
    let (sw, sh) = screen();
    if stretched() {
        return (sw as f64 / dw as f64, sh as f64 / dh as f64, 0.0, 0.0);
    }
    let scale = (sw as f64 / dw as f64).min(sh as f64 / dh as f64);
    (scale, scale, (sw as f64 - dw as f64 * scale) / 2.0, (sh as f64 - dh as f64 * scale) / 2.0)
}

/// The game's whole desktop on the real screen (left, top, width, height), `None` without one.
pub fn screen_rect() -> Option<(i32, i32, i32, i32)> {
    let (dw, dh) = size()?;
    let (sx, sy, left, top) = fit();
    Some((left.round() as i32, top.round() as i32, (dw as f64 * sx).round() as i32, (dh as f64 * sy).round() as i32))
}

/// A window of the game's desktop on the real screen: its size scaled, centered (one game
/// window; the positions callers pass back may come from `GetWindowRect`, real ones).
fn to_screen(x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
    // With the native border the presentation surface covers the monitor. The compositor
    // fits the desktop's portrait/landscape picture into it; logical desktop units stay intact.
    if crate::border::config().is_some() { let (sw,sh)=screen(); return (0,0,sw,sh); }
    let (sx, sy, _, _) = fit();
    let (sw, sh) = screen();
    // stretched, a window as wide or as tall as the desktop is the whole screen: UE4 sized its
    // window from its window's height read back (1600x1200 -> 2133x1200 on a 4:3 screen),
    // scaled again it grew on each turn
    let full = size().is_some_and(|(dw, dh)| stretched() && (w >= dw || h >= dh));
    let (nw, nh) = if full { (sw, sh) } else { ((w as f64 * sx).round() as i32, (h as f64 * sy).round() as i32) };
    let (nx, ny) = ((sw - nw) / 2, (sh - nh) / 2);
    log!("desktop: window {w}x{h} at {x},{y} -> {nw}x{nh} at {nx},{ny}");
    (nx, ny, nw, nh)
}

const CW_USEDEFAULT: i32 = i32::MIN;
const WS_CHILD: u32 = 0x4000_0000;
const SWP_NOSIZE: u32 = 0x1;
const SWP_NOMOVE: u32 = 0x2;

fn top_level(parent: P, style: u32) -> bool {
    parent.is_null() && style & WS_CHILD == 0
}

type CreateWindow<T> = unsafe extern "system" fn(u32, *const T, *const T, u32, i32, i32, i32, i32, P, P, P, P) -> P;

/// A child window covering the whole desktop (`<w>x<h>` at 0,0) of a top-level window: its
/// parent's real client area. Umihara Kawase Fresh!, Cotton Rock 'n' Roll draw OpenGL into a
/// 1920x1080 child of their fitted window (on a 1600x1200 screen its top left only showed).
fn desktop_child(parent: P, x: i32, y: i32, w: i32, h: i32) -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    let (dw, dh) = size()?;
    if parent.is_null() || (x, y, w, h) != (0, 0, dw, dh) || !is_top_level(parent) {
        return None;
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { GetClientRect(parent, &mut r) } == 0 || r.right <= 0 || r.bottom <= 0 || (r.right, r.bottom) == (dw, dh) {
        return None;
    }
    log!("desktop: child window {w}x{h} at 0,0 -> {}x{} (its parent's client area)", r.right, r.bottom);
    Some((0, 0, r.right, r.bottom))
}

/// The child windows [`desktop_child`] fitted: their client size answers in desktop units too
/// (`WAL_DESKTOP_CLIENT`: Umihara Kawase Fresh! letterboxed its 16:9 viewport in the 4:3 child).
static CHILDREN: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// A fitted child: remembered and subclassed, its `WM_SIZE` in desktop units too (GLUT sizes its
/// viewport from it), sent again for a child created at its size.
fn fitted_child(hwnd: P, created: bool) {
    if hwnd.is_null() {
        return;
    }
    {
        let mut children = CHILDREN.lock().unwrap();
        if children.contains(&(hwnd as usize)) {
            return;
        }
        children.push(hwnd as usize);
    }
    subclass(hwnd);
    if created {
        size_again(hwnd);
    }
}

fn is_fitted_child(hwnd: P) -> bool {
    CHILDREN.lock().unwrap().contains(&(hwnd as usize))
}

/// A window created with a size, top-level: fitted.
fn created(ex: u32, style: u32, parent: P, x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
    if !top_level(parent, style) {
        return desktop_child(parent, x, y, w, h).unwrap_or((x, y, w, h));
    }
    if w == CW_USEDEFAULT || w <= 0 || h <= 0 {
        return (x, y, w, h);
    }
    let (x, y) = if x == CW_USEDEFAULT { (0, 0) } else { (x, y) };
    // made a borderless popup (`WAL_WINDOW_POPUP`): its client area is the window, the frame
    // its size counted left out (Harikiri's 1040x807 framed window, 1024x768 inside, fitted
    // 1463x1135 at 228,-27 over a 1920x1080 screen)
    let (w, h) = if crate::window::popup() { without_frame(w, h, frame(style, ex)) } else { (w, h) };
    to_screen(x, y, w, h)
}

/// Native Windows: a window fitted to the game's whole desktop not covering the screen (a 4:3
/// desktop on a 16:9 screen): black strips beside it and the taskbar behind it (Harikiri's
/// 1440x1080 window: the desktop's windows and the taskbar each side of it).
fn strips_beside(hwnd: P, placed: (i32, i32, i32, i32)) {
    if crate::registry::under_wine() || !strips_needed(placed, screen_rect(), screen()) {
        return;
    }
    crate::bezel::black_strips();
    crate::window::mark_fullscreen(hwnd as _);
}

/// A window placed over the whole fitted desktop, which leaves some of the screen uncovered.
fn strips_needed(placed: (i32, i32, i32, i32), desktop: Option<(i32, i32, i32, i32)>, (sw, sh): (i32, i32)) -> bool {
    desktop.is_some_and(|d| d == placed && (d.2, d.3) != (sw, sh))
}

/// The frame `style` and `ex` put around a client area (left, top, right, bottom widths).
fn frame(style: u32, ex: u32) -> (i32, i32, i32, i32) {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AdjustWindowRectEx(&mut r, style, 0, ex) } == 0 {
        return (0, 0, 0, 0);
    }
    (-r.left, -r.top, r.right, r.bottom)
}

/// A window's size less its frame (a frame larger than the window: the size kept).
fn without_frame(w: i32, h: i32, (l, t, r, b): (i32, i32, i32, i32)) -> (i32, i32) {
    let (cw, ch) = (w - l - r, h - t - b);
    if cw > 0 && ch > 0 { (cw, ch) } else { (w, h) }
}

#[cfg(test)]
mod frame_tests {
    #[test]
    fn client_size_of_a_framed_window() {
        // Harikiri: WS_OVERLAPPEDWINDOW around 1024x768 on Windows 10 (8 pixel frame, caption)
        assert_eq!(super::without_frame(1040, 807, (8, 31, 8, 8)), (1024, 768));
        assert_eq!(super::without_frame(1024, 768, (0, 0, 0, 0)), (1024, 768));
        assert_eq!(super::without_frame(10, 10, (8, 31, 8, 8)), (10, 10));
    }

    #[test]
    fn strips_beside_a_fitted_desktop_only() {
        let screen = (1920, 1080);
        assert!(super::strips_needed((240, 0, 1440, 1080), Some((240, 0, 1440, 1080)), screen));
        // a smaller window of the game (a dialog): nothing
        assert!(!super::strips_needed((660, 300, 600, 480), Some((240, 0, 1440, 1080)), screen));
        // a desktop of the screen's aspect: covered
        assert!(!super::strips_needed((0, 0, 1920, 1080), Some((0, 0, 1920, 1080)), screen));
        assert!(!super::strips_needed((240, 0, 1440, 1080), None, screen));
    }
}

/// A `CreateWindowEx` class argument's name (an atom's too: Unity passes its class's atom).
unsafe fn class_name_a(class: *const u8) -> Option<String> {
    if class as usize >> 16 == 0 {
        return crate::window::atom_class_name(class as usize);
    }
    Some(unsafe { std::ffi::CStr::from_ptr(class.cast()) }.to_string_lossy().into_owned())
}

unsafe fn class_name_w(class: *const u16) -> Option<String> {
    if class as usize >> 16 == 0 {
        return crate::window::atom_class_name(class as usize);
    }
    Some(String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(class, (0..).take_while(|&i| *class.add(i) != 0).count()) }))
}

unsafe extern "system" fn create_a(
    ex: u32, class: *const u8, title: *const u8, style: u32, x: i32, y: i32, w: i32, h: i32, parent: P, menu: P, inst: P, param: P,
) -> P {
    let orig: CreateWindow<u8> = unsafe { std::mem::transmute(ORIG_CREATE_A.load(Ordering::Relaxed)) };
    // Unity's first window left at its own size (`window.rs`): fitted (320x240 -> 180x135 on a
    // portrait desktop) its window procedure took the other size before its screen manager
    // existed (Plants vs Zombies The Last Stand: crash reading 0x1560)
    if unsafe { class_name_a(class) }.is_some_and(|c| crate::window::unity_first_window(&c, w, h)) {
        let hwnd = unsafe { orig(ex, class, title, style, x, y, w, h, parent, menu, inst, param) };
        if !hwnd.is_null() {
            subclass(hwnd);
            managed_again();
        }
        return hwnd;
    }
    let child = !top_level(parent, style) && desktop_child(parent, x, y, w, h).is_some();
    let (x, y, w, h) = created(ex, style, parent, x, y, w, h);
    let hwnd = unsafe { orig(ex, class, title, style, x, y, w, h, parent, menu, inst, param) };
    if child {
        fitted_child(hwnd, true);
    }
    if !hwnd.is_null() && top_level(parent, style) {
        subclass(hwnd);
        size_again(hwnd);
        managed_again();
        strips_beside(hwnd, (x, y, w, h));
    }
    hwnd
}

unsafe extern "system" fn create_w(
    ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: P, menu: P, inst: P, param: P,
) -> P {
    let orig: CreateWindow<u16> = unsafe { std::mem::transmute(ORIG_CREATE_W.load(Ordering::Relaxed)) };
    // Unity's first window left at its own size (`window.rs`): fitted (320x240 -> 180x135 on a
    // portrait desktop) its window procedure took the other size before its screen manager
    // existed (Plants vs Zombies The Last Stand: crash reading 0x1560)
    if unsafe { class_name_w(class) }.is_some_and(|c| crate::window::unity_first_window(&c, w, h)) {
        let hwnd = unsafe { orig(ex, class, title, style, x, y, w, h, parent, menu, inst, param) };
        if !hwnd.is_null() {
            subclass(hwnd);
            managed_again();
        }
        return hwnd;
    }
    let child = !top_level(parent, style) && desktop_child(parent, x, y, w, h).is_some();
    let (x, y, w, h) = created(ex, style, parent, x, y, w, h);
    let hwnd = unsafe { orig(ex, class, title, style, x, y, w, h, parent, menu, inst, param) };
    if child {
        fitted_child(hwnd, true);
    }
    if !hwnd.is_null() && top_level(parent, style) {
        subclass(hwnd);
        size_again(hwnd);
        managed_again();
        strips_beside(hwnd, (x, y, w, h));
    }
    hwnd
}

/// `WAL_DESKTOP_CLIENT`: the `WM_SIZE` that `CreateWindowEx` sent before [`subclass`] sent
/// again, its client size now in desktop units (Friction sets its viewport from it: 1600x1200 of
/// its 1920x1080 back buffer on a 4:3 screen, the picture in the left of the window).
fn size_again(hwnd: P) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, SendMessageW};
    const WM_SIZE: u32 = 0x0005;
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if CLIENT.load(Ordering::Relaxed) && unsafe { GetClientRect(hwnd, &mut r) } != 0 && r.right > 0 && r.bottom > 0 {
        unsafe { SendMessageW(hwnd, WM_SIZE, 0, ((r.bottom as isize & 0xFFFF) << 16) | (r.right as isize & 0xFFFF)) };
    }
}

fn is_top_level(hwnd: P) -> bool {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }.is_null()
}

unsafe extern "system" fn set_window_pos(hwnd: P, after: P, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32 {
    let orig: unsafe extern "system" fn(P, P, i32, i32, i32, i32, u32) -> i32 = unsafe { std::mem::transmute(ORIG_SET_POS.load(Ordering::Relaxed)) };
    if is_top_level(hwnd) && flags & SWP_NOSIZE == 0 {
        let (nx, ny, nw, nh) = to_screen(if flags & SWP_NOMOVE != 0 { 0 } else { x }, if flags & SWP_NOMOVE != 0 { 0 } else { y }, cx, cy);
        return unsafe { orig(hwnd, after, nx, ny, nw, nh, flags & !SWP_NOMOVE) };
    }
    // a child's size alone (SWP_NOMOVE): taken as at 0,0
    let (px, py) = if flags & SWP_NOMOVE != 0 { (0, 0) } else { (x, y) };
    if flags & SWP_NOSIZE == 0
        && let Some((nx, ny, nw, nh)) = desktop_child(unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }, px, py, cx, cy)
    {
        fitted_child(hwnd, false);
        return unsafe { orig(hwnd, after, nx, ny, nw, nh, flags) };
    }
    unsafe { orig(hwnd, after, x, y, cx, cy, flags) }
}

unsafe extern "system" fn move_window(hwnd: P, x: i32, y: i32, cx: i32, cy: i32, repaint: i32) -> i32 {
    let orig: unsafe extern "system" fn(P, i32, i32, i32, i32, i32) -> i32 = unsafe { std::mem::transmute(ORIG_MOVE.load(Ordering::Relaxed)) };
    if is_top_level(hwnd) {
        let (nx, ny, nw, nh) = to_screen(x, y, cx, cy);
        return unsafe { orig(hwnd, nx, ny, nw, nh, repaint) };
    }
    if let Some((nx, ny, nw, nh)) = desktop_child(unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }, x, y, cx, cy) {
        fitted_child(hwnd, false);
        return unsafe { orig(hwnd, nx, ny, nw, nh, repaint) };
    }
    unsafe { orig(hwnd, x, y, cx, cy, repaint) }
}

/// `SetWindowPlacement`: a top-level window's normal place (WINDOWPLACEMENT's rcNormalPosition,
/// +28) fitted as `SetWindowPos` (Guilty Gear Xrd's Unreal Engine 3 sized its window to the
/// 1920x1080 desktop with it, unscaled on a 1600x1200 screen).
unsafe extern "system" fn set_window_placement(hwnd: P, placement: *const u8) -> i32 {
    let orig: unsafe extern "system" fn(P, *const u8) -> i32 = unsafe { std::mem::transmute(ORIG_SET_PLACEMENT.load(Ordering::Relaxed)) };
    if placement.is_null() || !is_top_level(hwnd) {
        return unsafe { orig(hwnd, placement) };
    }
    let mut copy = [0u8; 44];
    unsafe { std::ptr::copy_nonoverlapping(placement, copy.as_mut_ptr(), copy.len()) };
    let r = unsafe { &mut *(copy.as_mut_ptr().add(28) as *mut RECT) };
    if r.right > r.left && r.bottom > r.top {
        let (x, y, w, h) = to_screen(r.left, r.top, r.right - r.left, r.bottom - r.top);
        *r = RECT { left: x, top: y, right: x + w, bottom: y + h };
    }
    unsafe { orig(hwnd, copy.as_ptr()) }
}

/// `ClientToScreen` (`WAL_DESKTOP_CLIENT`): a point of the game's desktop (its fitted window's
/// client origin is the desktop's top left).
unsafe extern "system" fn client_to_screen(hwnd: P, point: *mut windows_sys::Win32::Foundation::POINT) -> i32 {
    let orig: unsafe extern "system" fn(P, *mut windows_sys::Win32::Foundation::POINT) -> i32 =
        unsafe { std::mem::transmute(ORIG_CLIENT_TO_SCREEN.load(Ordering::Relaxed)) };
    let logical = if crate::border::config().is_some() && is_top_level(hwnd) && !point.is_null() {
        Some(unsafe { ((*point).x,(*point).y) })
    } else { None };
    let ok = unsafe { orig(hwnd, point) };
    if ok != 0 && let Some((x,y))=logical {
        unsafe { (*point).x=x;(*point).y=y; }
        return ok;
    }
    if ok != 0 && !point.is_null() {
        let p = unsafe { &mut *point };
        if POINTS.load(Ordering::Relaxed) && (is_top_level(hwnd) || is_fitted_child(hwnd)) {
            // `WAL_DESKTOP_CLIENT_POINTS=1`: a point of a client area in desktop units
            // (GetClientRect's): the client origin's place on the desktop added (scaling the
            // whole point: SDL2's client corner 1920x1080 became 2304x972, its window's size)
            let mut origin = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
            unsafe { orig(hwnd, &mut origin) };
            let (ox, oy) = from_screen(origin.x as f64, origin.y as f64);
            let (dx, dy) = (p.x - origin.x, p.y - origin.y);
            (p.x, p.y) = (ox.round() as i32 + dx, oy.round() as i32 + dy);
        } else {
            let (x, y) = from_screen(p.x as f64, p.y as f64);
            (p.x, p.y) = (x.round() as i32, y.round() as i32);
        }
    }
    ok
}

/// `GetClientRect` (`WAL_DESKTOP_CLIENT`): a top-level window's client size in desktop units.
unsafe extern "system" fn client_rect(hwnd: P, rect: *mut RECT) -> i32 {
    let orig: unsafe extern "system" fn(P, *mut RECT) -> i32 = unsafe { std::mem::transmute(ORIG_CLIENT_RECT.load(Ordering::Relaxed)) };
    let ok = unsafe { orig(hwnd, rect) };
    if ok != 0 && !rect.is_null() && (is_top_level(hwnd) || is_fitted_child(hwnd)) {
        if crate::border::config().is_some() && let Some((w,h))=size() {
            unsafe { *rect=RECT { left:0,top:0,right:w,bottom:h }; }
            return ok;
        }
        let (sx, sy, _, _) = fit();
        let r = unsafe { &mut *rect };
        // a client area larger than its window (SDL2's borderless window answers WM_NCCALCSIZE
        // with its own size, in the desktop's units: scaled again, Rolling Gunner's 1920x1080
        // became 2765x875): the window's
        let mut w = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if is_top_level(hwnd)
            && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut w) } != 0
            && (r.right - r.left > w.right - w.left || r.bottom - r.top > w.bottom - w.top)
        {
            (r.left, r.top, r.right, r.bottom) = (0, 0, w.right - w.left, w.bottom - w.top);
        }
        r.right = r.left + (f64::from(r.right - r.left) / sx).round() as i32;
        r.bottom = r.top + (f64::from(r.bottom - r.top) / sy).round() as i32;
    }
    ok
}

/// `GetWindowRect` (`WAL_DESKTOP_CLIENT`): a top-level window's place on the desktop.
unsafe extern "system" fn window_rect(hwnd: P, rect: *mut RECT) -> i32 {
    let orig: unsafe extern "system" fn(P, *mut RECT) -> i32 = unsafe { std::mem::transmute(ORIG_WINDOW_RECT.load(Ordering::Relaxed)) };
    let ok = unsafe { orig(hwnd, rect) };
    if ok != 0 && !rect.is_null() && is_top_level(hwnd) {
        if crate::border::config().is_some() && let Some((w,h))=size() {
            unsafe { *rect=RECT { left:0,top:0,right:w,bottom:h }; }
            return ok;
        }
        let r = unsafe { &mut *rect };
        let (left, top) = from_screen(r.left as f64, r.top as f64);
        let (right, bottom) = from_screen(r.right as f64, r.bottom as f64);
        (r.left, r.top, r.right, r.bottom) = (left.round() as i32, top.round() as i32, right.round() as i32, bottom.round() as i32);
    }
    ok
}

unsafe extern "system" fn metrics(index: i32) -> i32 {
    let orig: unsafe extern "system" fn(i32) -> i32 = unsafe { std::mem::transmute(ORIG_METRICS.load(Ordering::Relaxed)) };
    let (w, h) = size().unwrap_or((0, 0));
    match index {
        SM_CXSCREEN | SM_CXFULLSCREEN | SM_CXMAXIMIZED | SM_CXVIRTUALSCREEN => w,
        SM_CYSCREEN | SM_CYFULLSCREEN | SM_CYMAXIMIZED | SM_CYVIRTUALSCREEN => h,
        SM_XVIRTUALSCREEN | SM_YVIRTUALSCREEN => 0,
        _ => unsafe { orig(index) },
    }
}

fn desktop_rect(r: *mut RECT) {
    if let (false, Some((w, h))) = (r.is_null(), size()) {
        unsafe { *r = RECT { left: 0, top: 0, right: w, bottom: h } };
    }
}

unsafe extern "system" fn spi_a(action: u32, param: u32, pv: P, flags: u32) -> i32 {
    let orig: unsafe extern "system" fn(u32, u32, P, u32) -> i32 = unsafe { std::mem::transmute(ORIG_SPI_A.load(Ordering::Relaxed)) };
    let r = unsafe { orig(action, param, pv, flags) };
    if action == SPI_GETWORKAREA {
        desktop_rect(pv.cast());
    }
    r
}

unsafe extern "system" fn spi_w(action: u32, param: u32, pv: P, flags: u32) -> i32 {
    let orig: unsafe extern "system" fn(u32, u32, P, u32) -> i32 = unsafe { std::mem::transmute(ORIG_SPI_W.load(Ordering::Relaxed)) };
    let r = unsafe { orig(action, param, pv, flags) };
    if action == SPI_GETWORKAREA {
        desktop_rect(pv.cast());
    }
    r
}

/// MONITORINFO: cbSize, rcMonitor (+4), rcWork (+20), dwFlags.
fn monitor_rects(info: *mut u8) {
    if !info.is_null() {
        desktop_rect(unsafe { info.add(4) }.cast());
        desktop_rect(unsafe { info.add(20) }.cast());
    }
}

unsafe extern "system" fn monitor_a(monitor: P, info: *mut u8) -> i32 {
    let orig: unsafe extern "system" fn(P, *mut u8) -> i32 = unsafe { std::mem::transmute(ORIG_MONITOR_A.load(Ordering::Relaxed)) };
    let r = unsafe { orig(monitor, info) };
    if r != 0 {
        monitor_rects(info);
    }
    r
}

unsafe extern "system" fn monitor_w(monitor: P, info: *mut u8) -> i32 {
    let orig: unsafe extern "system" fn(P, *mut u8) -> i32 = unsafe { std::mem::transmute(ORIG_MONITOR_W.load(Ordering::Relaxed)) };
    let r = unsafe { orig(monitor, info) };
    if r != 0 {
        monitor_rects(info);
    }
    r
}

/// The window procedures replaced by [`window_proc`]: window, original.
static PROCS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

thread_local! {
    /// The messages (window, message, parameters) [`window_proc`] is passing on to the
    /// procedure behind it.
    static IN_ORIG: std::cell::RefCell<Vec<(usize, u32, usize, isize)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `SetWindowLong(Ptr)W(GWLP_WNDPROC)` on a window [`subclass`]ed: the new procedure goes
/// behind [`window_proc`], which stays in front (SDL2 replaces the procedure of the window it
/// created: its `WM_NCCALCSIZE` and `WM_SIZE` then never passed here). The previous procedure
/// answered is [`window_proc`], as `GetWindowLong` gives it.
fn set_proc(hwnd: P, index: i32, value: isize) -> Option<isize> {
    const GWLP_WNDPROC: i32 = -4;
    if index != GWLP_WNDPROC || value == 0 || value as usize == window_proc as *const () as usize {
        return None;
    }
    let mut procs = PROCS.lock().unwrap();
    let entry = procs.iter_mut().find(|(h, _)| *h == hwnd as usize)?;
    entry.1 = value as usize;
    Some(window_proc as *const () as usize as isize)
}

static ORIG_SET_LONG_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_SET_LONG_PTR_W: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn set_long_w(hwnd: P, index: i32, value: isize) -> isize {
    if let Some(previous) = set_proc(hwnd, index, value) {
        return previous;
    }
    let orig: unsafe extern "system" fn(P, i32, isize) -> isize = unsafe { std::mem::transmute(ORIG_SET_LONG_W.load(Ordering::Relaxed)) };
    unsafe { orig(hwnd, index, value) }
}

unsafe extern "system" fn set_long_ptr_w(hwnd: P, index: i32, value: isize) -> isize {
    if let Some(previous) = set_proc(hwnd, index, value) {
        return previous;
    }
    let orig: unsafe extern "system" fn(P, i32, isize) -> isize = unsafe { std::mem::transmute(ORIG_SET_LONG_PTR_W.load(Ordering::Relaxed)) };
    unsafe { orig(hwnd, index, value) }
}

/// Puts [`window_proc`] in front of a top-level window's procedure.
fn subclass(hwnd: P) {
    use windows_sys::Win32::UI::WindowsAndMessaging::GWLP_WNDPROC;
    #[cfg(target_pointer_width = "64")]
    use windows_sys::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW as set_long;
    #[cfg(target_pointer_width = "32")]
    use windows_sys::Win32::UI::WindowsAndMessaging::SetWindowLongW as set_long;
    let mut procs = PROCS.lock().unwrap();
    if procs.iter().any(|(h, _)| *h == hwnd as usize) {
        return;
    }
    let orig = unsafe { set_long(hwnd, GWLP_WNDPROC, window_proc as *const () as usize as _) } as usize;
    if orig != 0 {
        procs.push((hwnd as usize, orig));
        drop(procs);
        activate_hidden(hwnd);
    }
}

/// `WAL_DESKTOP_ACTIVE`: a hidden window of the game's (no owner, the executable's), never shown
/// (the split screen's, kept off the screen) told it is active and has the focus: never activated,
/// Mario Party's center never set its own active flag (its window procedure's, on
/// `WM_ACTIVATEAPP`) and drew nothing after its boot logo.
fn activate_hidden(hwnd: P) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GW_OWNER, GWLP_HINSTANCE, GetWindow, IsWindowVisible, PostMessageW};
    #[cfg(target_pointer_width = "64")]
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW as get_long;
    #[cfg(target_pointer_width = "32")]
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongW as get_long;
    if !ACTIVE.load(Ordering::Relaxed) || unsafe { IsWindowVisible(hwnd) } != 0 || !unsafe { GetWindow(hwnd, GW_OWNER) }.is_null() {
        return;
    }
    let exe = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    if unsafe { get_long(hwnd, GWLP_HINSTANCE) } as usize != exe {
        return;
    }
    const WM_ACTIVATE: u32 = 0x0006;
    const WM_SETFOCUS: u32 = 0x0007;
    const WM_ACTIVATEAPP: u32 = 0x001C;
    unsafe {
        PostMessageW(hwnd, WM_ACTIVATEAPP, 1, 0);
        PostMessageW(hwnd, WM_ACTIVATE, 1, 0);
        PostMessageW(hwnd, WM_SETFOCUS, 0, 0);
    }
    log!("desktop: hidden window {:#x} told it is active", hwnd as usize);
}

/// The window's size limits (`WM_GETMINMAXINFO`, which Wine gives the window manager) and
/// the window's moves (`WM_WINDOWPOSCHANGING`, in which Unity puts its render size back): those
/// beyond the real screen are fitted as the window.
unsafe extern "system" fn window_proc(hwnd: P, msg: u32, wparam: usize, lparam: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallWindowProcW, WM_GETMINMAXINFO};
    let Some(orig) = PROCS.lock().unwrap().iter().find(|(h, _)| *h == hwnd as usize).map(|(_, o)| *o) else {
        return 0;
    };
    // called back by the procedure behind this one with the message it is handling: that
    // procedure keeps this one as its previous one (SDL2: Rolling Gunner's window; calling it
    // again recursed until the stack overflowed): the chain ends here
    if IN_ORIG.with(|s| s.borrow().contains(&(hwnd as usize, msg, wparam, lparam))) {
        return unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // `WAL_DESKTOP_ACTIVE`: the window's deactivation not seen (WM_ACTIVATEAPP false, WM_ACTIVATE
    // inactive, WM_KILLFOCUS)
    const WM_ACTIVATE: u32 = 0x0006;
    const WM_KILLFOCUS: u32 = 0x0008;
    const WM_ACTIVATEAPP: u32 = 0x001C;
    if ACTIVE.load(Ordering::Relaxed) && ((msg == WM_ACTIVATEAPP && wparam == 0) || (msg == WM_ACTIVATE && wparam & 0xFFFF == 0) || msg == WM_KILLFOCUS) {
        return 0;
    }
    // shown: told it is active and has the focus (an unmanaged window never gets them: Unity
    // then ignored its keys, Shooty Skies' joysticks)
    const WM_SETFOCUS: u32 = 0x0007;
    const WM_SHOWWINDOW: u32 = 0x0018;
    if ACTIVE.load(Ordering::Relaxed) && msg == WM_SHOWWINDOW && wparam != 0 {
        use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;
        unsafe {
            PostMessageW(hwnd, WM_ACTIVATEAPP, 1, 0);
            PostMessageW(hwnd, WM_ACTIVATE, 1, 0);
            PostMessageW(hwnd, WM_SETFOCUS, 0, 0);
        }
    }
    // `WAL_DESKTOP_CLIENT`: the client size of `WM_SIZE` in desktop units too, as
    // `GetClientRect` gives it (Fantasy Soccer's Unreal Engine on Batocera's Xwayland: its back
    // buffer resized to the 1600x1200 window, its 1920x1080 view drawn into the top left).
    // With the Sinden frame (the window forced to the screen, `GetClientRect` the desktop's
    // size): the desktop's size (Plants vs. Zombies: The Last Stand's Unity 4 reset its device
    // to the 1920x1080 screen instead of its 1080x1920, the far scenery drawn see-through)
    const WM_SIZE: u32 = 0x0005;
    let sinden = crate::border::config().and_then(|_| size());
    let lparam = if let Some((w, h)) = sinden.filter(|_| msg == WM_SIZE && (is_top_level(hwnd) || is_fitted_child(hwnd))) {
        ((h as isize & 0xFFFF) << 16) | (w as isize & 0xFFFF)
    } else if CLIENT.load(Ordering::Relaxed) && msg == WM_SIZE && (is_top_level(hwnd) || is_fitted_child(hwnd)) {
        let (sx, sy, _, _) = fit();
        let (w, h) = ((lparam & 0xFFFF) as f64 / sx, ((lparam >> 16) & 0xFFFF) as f64 / sy);
        ((h.round() as isize & 0xFFFF) << 16) | (w.round() as isize & 0xFFFF)
    } else {
        lparam
    };
    // `WM_NCCALCSIZE`: the window's proposed place (its client area's on return)
    const WM_NCCALCSIZE: u32 = 0x0083;
    let proposed = (msg == WM_NCCALCSIZE && wparam != 0 && lparam != 0 && is_top_level(hwnd)).then(|| unsafe { *(lparam as *const RECT) });
    IN_ORIG.with(|s| s.borrow_mut().push((hwnd as usize, msg, wparam, lparam)));
    let r = unsafe { CallWindowProcW(Some(std::mem::transmute::<usize, _>(orig)), hwnd, msg, wparam, lparam) };
    IN_ORIG.with(|s| s.borrow_mut().pop());
    // a client area larger than the window (SDL2's borderless window answers its own size, in
    // the desktop's units: a 1920x1080 client in the 1600x1200 window): the window's
    if let Some(p) = proposed {
        let c = unsafe { &mut *(lparam as *mut RECT) };
        if c.right - c.left > p.right - p.left || c.bottom - c.top > p.bottom - p.top {
            *c = p;
        }
    }
    // Unity's procedure puts its own size back (WM_WINDOWPOSCHANGING): fitted again
    if msg == windows_sys::Win32::UI::WindowsAndMessaging::WM_WINDOWPOSCHANGING && lparam != 0 {
        let pos = lparam as *mut windows_sys::Win32::UI::WindowsAndMessaging::WINDOWPOS;
        let (sw, sh) = screen();
        unsafe {
            if (*pos).flags & SWP_NOSIZE == 0 && ((*pos).cx > sw || (*pos).cy > sh) {
                let (x, y, w, h) = to_screen((*pos).x, (*pos).y, (*pos).cx, (*pos).cy);
                ((*pos).x, (*pos).y, (*pos).cx, (*pos).cy) = (x, y, w, h);
                (*pos).flags &= !SWP_NOMOVE;
            }
        }
    }
    if msg == WM_GETMINMAXINFO && lparam != 0 {
        let (sx, sy, _, _) = fit();
        let (sw, sh) = screen();
        // MINMAXINFO: reserved, max size (+8), max position, min track size (+24), max track (+32)
        for offset in [8, 24, 32] {
            let point = (lparam as usize + offset) as *mut [i32; 2];
            let [x, y] = unsafe { point.read_unaligned() };
            if x > sw || y > sh {
                unsafe { point.write_unaligned([(x as f64 * sx).round() as i32, (y as f64 * sy).round() as i32]) };
            }
        }
    }
    r
}

/// `WAL_DESKTOP_ACTIVE` without a desktop size: the windows of this process subclassed as they
/// appear (no window creation hooks then), for the deactivation `window_proc` hides.
fn active_only() {
    if !std::env::var("WAL_DESKTOP_ACTIVE").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    ACTIVE.store(true, Ordering::Relaxed);
    std::thread::spawn(|| {
        loop {
            subclass_existing();
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    });
    log!("desktop: the windows never see their deactivation");
}

/// The top-level windows of this process already created: subclassed.
fn subclass_existing() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId};
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> i32 {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessId() } {
            subclass(hwnd);
        }
        1
    }
    unsafe { EnumWindows(Some(each), 0) };
}

/// The display modes: the current one and the only one, the desktop's size.
const ENUM_CURRENT_SETTINGS: u32 = u32::MAX;
const ENUM_REGISTRY_SETTINGS: u32 = u32::MAX - 1;

fn only_mode(mode: u32) -> bool {
    matches!(mode, 0 | ENUM_CURRENT_SETTINGS | ENUM_REGISTRY_SETTINGS)
}

unsafe extern "system" fn enum_a(device: *const u8, mode: u32, dm: *mut DEVMODEA) -> i32 {
    let orig: unsafe extern "system" fn(*const u8, u32, *mut DEVMODEA) -> i32 = unsafe { std::mem::transmute(ORIG_ENUM_A.load(Ordering::Relaxed)) };
    if !only_mode(mode) {
        return 0;
    }
    let r = unsafe { orig(device, ENUM_CURRENT_SETTINGS, dm) };
    if let (true, false, Some((w, h))) = (r != 0, dm.is_null(), size()) {
        unsafe { ((*dm).dmPelsWidth, (*dm).dmPelsHeight) = (w as u32, h as u32) };
    }
    r
}

unsafe extern "system" fn enum_w(device: *const u16, mode: u32, dm: *mut DEVMODEW) -> i32 {
    let orig: unsafe extern "system" fn(*const u16, u32, *mut DEVMODEW) -> i32 = unsafe { std::mem::transmute(ORIG_ENUM_W.load(Ordering::Relaxed)) };
    if !only_mode(mode) {
        return 0;
    }
    let r = unsafe { orig(device, ENUM_CURRENT_SETTINGS, dm) };
    if let (true, false, Some((w, h))) = (r != 0, dm.is_null(), size()) {
        unsafe { ((*dm).dmPelsWidth, (*dm).dmPelsHeight) = (w as u32, h as u32) };
    }
    r
}

unsafe extern "system" fn enum_ex_a(device: *const u8, mode: u32, dm: *mut DEVMODEA, flags: u32) -> i32 {
    let orig: unsafe extern "system" fn(*const u8, u32, *mut DEVMODEA, u32) -> i32 =
        unsafe { std::mem::transmute(ORIG_ENUM_EX_A.load(Ordering::Relaxed)) };
    if !only_mode(mode) {
        return 0;
    }
    let r = unsafe { orig(device, ENUM_CURRENT_SETTINGS, dm, flags) };
    if let (true, false, Some((w, h))) = (r != 0, dm.is_null(), size()) {
        unsafe { ((*dm).dmPelsWidth, (*dm).dmPelsHeight) = (w as u32, h as u32) };
    }
    r
}

unsafe extern "system" fn enum_ex_w(device: *const u16, mode: u32, dm: *mut DEVMODEW, flags: u32) -> i32 {
    let orig: unsafe extern "system" fn(*const u16, u32, *mut DEVMODEW, u32) -> i32 =
        unsafe { std::mem::transmute(ORIG_ENUM_EX_W.load(Ordering::Relaxed)) };
    if !only_mode(mode) {
        return 0;
    }
    let r = unsafe { orig(device, ENUM_CURRENT_SETTINGS, dm, flags) };
    if let (true, false, Some((w, h))) = (r != 0, dm.is_null(), size()) {
        unsafe { ((*dm).dmPelsWidth, (*dm).dmPelsHeight) = (w as u32, h as u32) };
    }
    r
}

/// A mode change to the desktop's own size (a portrait game's full screen: no mode of the real
/// screen, NVIDIA's drivers give a black screen): done, nothing changed. Others: the real call.
const DISP_CHANGE_SUCCESSFUL: i32 = 0;
const DM_PELSWIDTH: u32 = 0x0008_0000;
const DM_PELSHEIGHT: u32 = 0x0010_0000;

fn desktop_mode(fields: u32, w: u32, h: u32) -> bool {
    let Some((dw, dh)) = size() else { return false };
    (fields & DM_PELSWIDTH == 0 || w == dw as u32) && (fields & DM_PELSHEIGHT == 0 || h == dh as u32)
}

unsafe extern "system" fn change_a(dm: *const DEVMODEA, flags: u32) -> i32 {
    if dm.is_null() || unsafe { desktop_mode((*dm).dmFields, (*dm).dmPelsWidth, (*dm).dmPelsHeight) } {
        return DISP_CHANGE_SUCCESSFUL;
    }
    let orig: unsafe extern "system" fn(*const DEVMODEA, u32) -> i32 = unsafe { std::mem::transmute(ORIG_CHANGE_A.load(Ordering::Relaxed)) };
    unsafe { orig(dm, flags) }
}

unsafe extern "system" fn change_w(dm: *const DEVMODEW, flags: u32) -> i32 {
    if dm.is_null() || unsafe { desktop_mode((*dm).dmFields, (*dm).dmPelsWidth, (*dm).dmPelsHeight) } {
        return DISP_CHANGE_SUCCESSFUL;
    }
    let orig: unsafe extern "system" fn(*const DEVMODEW, u32) -> i32 = unsafe { std::mem::transmute(ORIG_CHANGE_W.load(Ordering::Relaxed)) };
    unsafe { orig(dm, flags) }
}

unsafe extern "system" fn change_ex_a(device: *const u8, dm: *const DEVMODEA, hwnd: P, flags: u32, param: P) -> i32 {
    if dm.is_null() || unsafe { desktop_mode((*dm).dmFields, (*dm).dmPelsWidth, (*dm).dmPelsHeight) } {
        return DISP_CHANGE_SUCCESSFUL;
    }
    let orig: unsafe extern "system" fn(*const u8, *const DEVMODEA, P, u32, P) -> i32 = unsafe { std::mem::transmute(ORIG_CHANGE_EX_A.load(Ordering::Relaxed)) };
    unsafe { orig(device, dm, hwnd, flags, param) }
}

unsafe extern "system" fn change_ex_w(device: *const u16, dm: *const DEVMODEW, hwnd: P, flags: u32, param: P) -> i32 {
    if dm.is_null() || unsafe { desktop_mode((*dm).dmFields, (*dm).dmPelsWidth, (*dm).dmPelsHeight) } {
        return DISP_CHANGE_SUCCESSFUL;
    }
    let orig: unsafe extern "system" fn(*const u16, *const DEVMODEW, P, u32, P) -> i32 = unsafe { std::mem::transmute(ORIG_CHANGE_EX_W.load(Ordering::Relaxed)) };
    unsafe { orig(device, dm, hwnd, flags, param) }
}

/// `GetDeviceCaps`: the screen's size in pixels, the desktop's.
unsafe extern "system" fn device_caps(dc: P, index: i32) -> i32 {
    const HORZRES: i32 = 8;
    const VERTRES: i32 = 10;
    const DESKTOPVERTRES: i32 = 117;
    const DESKTOPHORZRES: i32 = 118;
    if let Some((w, h)) = size() {
        match index {
            HORZRES | DESKTOPHORZRES => return w,
            VERTRES | DESKTOPVERTRES => return h,
            _ => {}
        }
    }
    let orig: unsafe extern "system" fn(P, i32) -> i32 = unsafe { std::mem::transmute(ORIG_DEVICE_CAPS.load(Ordering::Relaxed)) };
    unsafe { orig(dc, index) }
}

/// `WAL_DESKTOP_UNMANAGED=1`: the game's windows not managed by the window manager (Wine's X11
/// `Managed=N`): placed by the payload at the top of the screen (GNOME's top bar pushed the
/// full-height portrait window down, the picture cut at the bottom). Wine reads the option once,
/// when its X11 driver starts in the process, from `AppDefaults\<exe name>`: the payload sets it
/// for its own executable's name before (first thing at its start: a game run by `wal-loader`),
/// and removes it after, at the game's first window (or 15 s): another game with the same name
/// (`game.exe`) is managed. Use it with `WAL_DESKTOP_ACTIVE` (an unmanaged window never gets the
/// focus).
pub fn unmanaged() {
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegSetValueExW, REG_SZ};
    if !std::env::var("WAL_DESKTOP_UNMANAGED").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    let mut path = [0u16; 260];
    let n = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW(std::ptr::null_mut(), path.as_mut_ptr(), path.len() as u32) } as usize;
    let exe = String::from_utf16_lossy(&path[..n]);
    let exe = exe.rsplit(['\\', '/']).next().unwrap_or("").to_string();
    let _ = UNMANAGED_EXE.set(exe.clone());
    let Some(key) = managed_key() else {
        log!("desktop: cannot set {exe}'s X11 Managed option");
        return;
    };
    let value = wide("N");
    unsafe {
        RegSetValueExW(key, wide("Managed").as_ptr(), 0, REG_SZ, value.as_ptr().cast(), (value.len() * 2) as u32);
        RegCloseKey(key);
    }
    log!("desktop: {exe}'s windows not managed by the window manager");
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(15));
        managed_again();
    });
}

/// `WAL_DESKTOP_UNMANAGED`'s executable name.
static UNMANAGED_EXE: OnceLock<String> = OnceLock::new();

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// The executable's `AppDefaults\<exe>\X11 Driver` key, for setting values.
fn managed_key() -> Option<windows_sys::Win32::System::Registry::HKEY> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, RegCreateKeyExW};
    let path = wide(&format!("Software\\Wine\\AppDefaults\\{}\\X11 Driver", UNMANAGED_EXE.get()?));
    let mut key = std::ptr::null_mut();
    let r = unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, std::ptr::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, std::ptr::null(), &mut key, std::ptr::null_mut()) };
    (r == 0).then_some(key)
}

/// The option removed, once (the X11 driver has read it).
fn managed_again() {
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegDeleteValueW};
    static DONE: std::sync::Once = std::sync::Once::new();
    if UNMANAGED_EXE.get().is_none() {
        return;
    }
    DONE.call_once(|| match managed_key() {
        Some(key) => {
            let r = unsafe { RegDeleteValueW(key, wide("Managed").as_ptr()) };
            unsafe { RegCloseKey(key) };
            log!("desktop: X11 Managed option removed ({r})");
        }
        None => log!("desktop: X11 Managed option not removed"),
    });
}

pub fn init() {
    let Some((w, h)) = std::env::var("WAL_DESKTOP_SIZE").ok().and_then(|v| {
        let (w, h) = v.trim().split_once('x')?;
        Some((w.trim().parse::<i32>().ok()?, h.trim().parse::<i32>().ok()?))
    }) else {
        active_only();
        return;
    };
    if w <= 0 || h <= 0 {
        return;
    }
    let _ = SIZE.set((w, h));
    // the game and the DLLs of its directory (Unity's player)
    let exe = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    let mut modules = crate::workarea::game_modules(exe);
    // the swap chain's window resizes (DXVK's ResizeTarget: MoveWindow) and monitor queries
    for dll in [windows_sys::w!("dxgi.dll"), windows_sys::w!("d3d11.dll")] {
        let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(dll) } as usize;
        if base != 0 && !modules.contains(&base) {
            modules.push(base);
        }
    }
    // with the native border the window covers the screen: its rectangles always answer in
    // desktop units (Elevator Action Invasion's Unreal Engine laid out its portrait picture in
    // the real, screen-wide window otherwise: the left part of a 1920x1080 swap chain)
    let client = crate::border::config().is_some() || std::env::var("WAL_DESKTOP_CLIENT").is_ok_and(|v| v.trim() == "1");
    CLIENT.store(std::env::var("WAL_DESKTOP_CLIENT").is_ok_and(|v| v.trim() == "1"), Ordering::Relaxed);
    ACTIVE.store(std::env::var("WAL_DESKTOP_ACTIVE").is_ok_and(|v| v.trim() == "1"), Ordering::Relaxed);
    POINTS.store(std::env::var("WAL_DESKTOP_CLIENT_POINTS").is_ok_and(|v| v.trim() == "1"), Ordering::Relaxed);
    let hooks: [(&str, usize, &AtomicUsize); 23] = [
        ("SetWindowLongW", set_long_w as *const () as usize, &ORIG_SET_LONG_W),
        ("SetWindowLongPtrW", set_long_ptr_w as *const () as usize, &ORIG_SET_LONG_PTR_W),
        ("SetWindowPlacement", set_window_placement as *const () as usize, &ORIG_SET_PLACEMENT),
        ("GetWindowRect", if client { window_rect as *const () as usize } else { 0 }, &ORIG_WINDOW_RECT),
        ("ClientToScreen", if client { client_to_screen as *const () as usize } else { 0 }, &ORIG_CLIENT_TO_SCREEN),
        ("GetClientRect", if client { client_rect as *const () as usize } else { 0 }, &ORIG_CLIENT_RECT),
        ("SetWindowPos", set_window_pos as *const () as usize, &ORIG_SET_POS),
        ("MoveWindow", move_window as *const () as usize, &ORIG_MOVE),
        ("CreateWindowExA", create_a as *const () as usize, &ORIG_CREATE_A),
        ("CreateWindowExW", create_w as *const () as usize, &ORIG_CREATE_W),
        ("GetSystemMetrics", metrics as *const () as usize, &ORIG_METRICS),
        ("SystemParametersInfoA", spi_a as *const () as usize, &ORIG_SPI_A),
        ("SystemParametersInfoW", spi_w as *const () as usize, &ORIG_SPI_W),
        ("GetMonitorInfoA", monitor_a as *const () as usize, &ORIG_MONITOR_A),
        ("GetMonitorInfoW", monitor_w as *const () as usize, &ORIG_MONITOR_W),
        ("EnumDisplaySettingsA", enum_a as *const () as usize, &ORIG_ENUM_A),
        ("EnumDisplaySettingsW", enum_w as *const () as usize, &ORIG_ENUM_W),
        ("EnumDisplaySettingsExA", enum_ex_a as *const () as usize, &ORIG_ENUM_EX_A),
        ("EnumDisplaySettingsExW", enum_ex_w as *const () as usize, &ORIG_ENUM_EX_W),
        ("ChangeDisplaySettingsA", change_a as *const () as usize, &ORIG_CHANGE_A),
        ("ChangeDisplaySettingsW", change_w as *const () as usize, &ORIG_CHANGE_W),
        ("ChangeDisplaySettingsExA", change_ex_a as *const () as usize, &ORIG_CHANGE_EX_A),
        ("ChangeDisplaySettingsExW", change_ex_w as *const () as usize, &ORIG_CHANGE_EX_W),
    ];
    let user32 = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(windows_sys::w!("user32.dll")) };
    for (name, f, orig) in hooks.iter().filter(|h| h.1 != 0) {
        let cname = format!("{name}\0");
        let real = unsafe { windows_sys::Win32::System::LibraryLoader::GetProcAddress(user32, cname.as_ptr()) }.map_or(0, |p| p as usize);
        for &base in &modules {
            if let Some(o) = unsafe { iat::hook_module(base, "user32.dll", name, *f) } {
                // the popup window's SetWindowLong(Ptr)W found in one module (the game's
                // executable) stays the original: the real function imported by dxgi.dll /
                // d3d11.dll, hooked after, skipped it (Pengo! Online's own WS_POPUP | WS_BORDER: a
                // white line on Batocera). The others keep the last module's, as these games
                // were set up with: created as a popup, Zombie Crisis's Unreal no longer resized
                // its 1280x720 swap chain when it made its window a popup (its picture cut off)
                let keep = name.starts_with("SetWindowLong") && orig.load(Ordering::Relaxed) != 0 && o == real;
                if o != *f && !keep {
                    orig.store(o, Ordering::Relaxed);
                }
            }
        }
        // the DLLs of the game's directory it loads later too (Ogre's render system makes the
        // window: Crazy Speed Arcade's RenderSystem_Direct3D9.dll)
        crate::late_hooks::hook("user32.dll", name, *f, orig);
        // not imported by these modules: the original for the others' calls
        if orig.load(Ordering::Relaxed) == 0 {
            let cname = format!("{name}\0");
            if let Some(p) = unsafe { windows_sys::Win32::System::LibraryLoader::GetProcAddress(user32, cname.as_ptr()) } {
                orig.store(p as usize, Ordering::Relaxed);
            }
        }
    }
    // gdi32's screen size (Unity 5's player)
    for &base in &modules {
        if let Some(o) = unsafe { iat::hook_module(base, "gdi32.dll", "GetDeviceCaps", device_caps as *const () as usize) } {
            if o != device_caps as *const () as usize {
                ORIG_DEVICE_CAPS.store(o, Ordering::Relaxed);
            }
        }
    }
    if ORIG_DEVICE_CAPS.load(Ordering::Relaxed) == 0 {
        let gdi32 = unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryW(windows_sys::w!("gdi32.dll")) };
        if let Some(p) = unsafe { windows_sys::Win32::System::LibraryLoader::GetProcAddress(gdi32, c"GetDeviceCaps".as_ptr().cast()) } {
            ORIG_DEVICE_CAPS.store(p as usize, Ordering::Relaxed);
        }
    }
    subclass_existing();
    let (sw, sh) = screen();
    log!("desktop: the game sees a {w}x{h} desktop, fitted on the {sw}x{sh} screen ({} module(s))", modules.len());
}

/// A point of the game's desktop from a point of the real screen (the gun).
pub fn from_screen(x: f64, y: f64) -> (f64, f64) {
    let (sx, sy, ox, oy) = fit();
    ((x - ox) / sx, (y - oy) / sy)
}

#[cfg(test)]
mod unity_placeholder_tests {
    #[test]
    fn class_names_read_and_unity_window_kept() {
        let a = c"UnityWndClass";
        let w: Vec<u16> = "UnityWndClass\0".encode_utf16().collect();
        let name_a = unsafe { super::class_name_a(a.as_ptr().cast()) }.unwrap();
        let name_w = unsafe { super::class_name_w(w.as_ptr()) }.unwrap();
        assert_eq!(name_a, "UnityWndClass");
        assert_eq!(name_w, "UnityWndClass");
        // a class registered and passed as its atom (Unity 5's player): its name
        let atom = crate::window::register_test_class("WalAtomTestClass");
        assert_eq!(unsafe { super::class_name_w(atom as *const u16) }.as_deref(), Some("WalAtomTestClass"));
        // an atom of no class
        assert!(unsafe { super::class_name_a(0 as *const u8) }.is_none());
        // the test process has no UnityPlayer.dll: a monolithic player's first window
        assert!(crate::window::unity_first_window(&name_a, 320, 240));
        assert!(!crate::window::unity_first_window(&name_a, 180, 135));
    }
}

/// Native Windows: the game marked DPI aware (per monitor, else system), before its first
/// window. A game without the manifest entry (Unity 4: Monster Eye 5D) sees a display scaled
/// to 150% as a smaller screen (1920x1200 as 1280x800): its window, sized from
/// `GetSystemMetrics`, covered two thirds of the screen. `WAL_DPI_AWARE=0`: left as it is.
pub fn dpi_aware() {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress, LoadLibraryA};
    if crate::registry::under_wine() || std::env::var("WAL_DPI_AWARE").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    unsafe {
        let mut user32 = GetModuleHandleA(c"user32.dll".as_ptr().cast());
        if user32.is_null() {
            user32 = LoadLibraryA(c"user32.dll".as_ptr().cast());
        }
        if user32.is_null() {
            return;
        }
        // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 (Windows 10 1703)
        if let Some(f) = GetProcAddress(user32, c"SetProcessDpiAwarenessContext".as_ptr().cast()) {
            let f: unsafe extern "system" fn(isize) -> i32 = std::mem::transmute(f);
            if f(-4) != 0 {
                log!("desktop: DPI aware (per monitor)");
                return;
            }
        }
        if let Some(f) = GetProcAddress(user32, c"SetProcessDPIAware".as_ptr().cast()) {
            let f: unsafe extern "system" fn() -> i32 = std::mem::transmute(f);
            let ok = f() != 0;
            log!("desktop: DPI aware (system) {}", if ok { "set" } else { "not set" });
        }
    }
}
