//! Silent Scope: Bone Eater on one screen (the cabinet: a portrait main monitor with an LCD in
//! front, the scope's 800x480 LCD in the rifle). Ideas from natemac's Widescreen Edition
//! (GPL-3.0: github.com/natemac/SilentScope-BoneEater-WidescreenEdition), done in the payload:
//!
//! * The main screen at the desktop's size: gamendd.dll's startup call that sets the main display
//!   up (rva 0x194008, `call 0x195540` with 800 x 1280 / 1366, immediates) given that size; its
//!   portrait layers fitted to it by `ndd_fit.rs`.
//! * The scope's picture composed into the main one while the player looks through the scope
//!   (`subwindow_d3d11`): its swap chain's back buffer drawn over the main window's picture, cut
//!   to the scope's opening, its own window never shown.
//!
//! `WAL_NDD_WIDE=0`: the cabinet's portrait main screen.

use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::log;
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClientRect, GetWindowThreadProcessId, InternalGetWindowText};

/// The main window, the scope's (`MultiDisplay[0]`), the second output's (`MultiDisplay[1]`).
static MAIN: AtomicUsize = AtomicUsize::new(0);
static SCOPE: AtomicUsize = AtomicUsize::new(0);
static OUTPUT1: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn wide() -> bool {
    !std::env::var("WAL_NDD_WIDE").is_ok_and(|v| v.trim() == "0")
}

/// `bytes` at `at` replaced by `new` when they are `old`.
fn patch(at: usize, old: &[u8], new: &[u8]) -> bool {
    if unsafe { std::slice::from_raw_parts(at as *const u8, old.len()) } != old {
        return false;
    }
    let mut protect = 0;
    unsafe {
        VirtualProtect(at as *const _, new.len(), PAGE_EXECUTE_READWRITE, &mut protect);
        std::ptr::copy_nonoverlapping(new.as_ptr(), at as *mut u8, new.len());
        VirtualProtect(at as *const _, new.len(), protect, &mut protect);
    }
    true
}

/// The main screen's size patched in each gamendd.dll as it is mapped, before its
/// initialization runs (`LdrRegisterDllNotification`: the setup call runs before `LoadLibrary`
/// returns). 1: patched, 2: its code differs.
static PATCHED: AtomicUsize = AtomicUsize::new(0);

/// The desktop's size.
fn screen() -> (u32, u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN) as u32, GetSystemMetrics(SM_CYSCREEN) as u32) };
    if w >= 640 && h >= 480 { (w, h) } else { (1920, 1080) }
}

/// Each copy of gamendd.dll loaded: its portrait layers fitted to the main screen.
pub(crate) fn fit_layers(game: usize) {
    if PATCHED.load(Ordering::Relaxed) == 1 {
        let (w, h) = screen();
        crate::ndd_fit::install(game, w, h);
    }
}

/// The main window, once found.
pub(crate) fn main_window() -> Option<usize> {
    Some(MAIN.load(Ordering::Relaxed)).filter(|&w| w != 0)
}

fn patch_wide(game: usize) {
    // mov edx, 1280; mov eax, 1366; ...; mov ecx, 800; call
    // the screen's size (any desktop: a 16:10 one drew 1920x1080 into a 1920x1200 window)
    let (w, h) = screen();
    let imm = |op: u8, v: u32| { let b = v.to_le_bytes(); [op, b[0], b[1], b[2], b[3]] };
    let ok = patch(game + 0x193ff4, &[0xba, 0x00, 0x05, 0x00, 0x00], &imm(0xba, h))
        && patch(game + 0x193ff9, &[0xb8, 0x56, 0x05, 0x00, 0x00], &imm(0xb8, h))
        && patch(game + 0x194003, &[0xb9, 0x20, 0x03, 0x00, 0x00], &imm(0xb9, w));
    log!("ndd: main screen patched to {w}x{h}: {ok}");
    PATCHED.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
}

/// Before gamendd.dll loads (the payload's start, from arkndd.dll's imports).
pub(crate) fn watch() {
    if !wide() {
        return;
    }
    #[repr(C)]
    struct Loaded {
        flags: u32,
        full_name: *const UnicodeString,
        base_name: *const UnicodeString,
        base: usize,
    }
    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum: u16,
        buffer: *const u16,
    }
    type Callback = unsafe extern "system" fn(u32, *const Loaded, *mut std::ffi::c_void);
    type Register = unsafe extern "system" fn(u32, Callback, *mut std::ffi::c_void, *mut *mut std::ffi::c_void) -> i32;
    unsafe extern "system" fn notified(reason: u32, data: *const Loaded, _context: *mut std::ffi::c_void) {
        let Some(data) = (unsafe { data.as_ref() }).filter(|_| reason == 1) else { return };
        let Some(name) = (unsafe { data.base_name.as_ref() }).filter(|n| !n.buffer.is_null()) else { return };
        let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name.buffer, (name.length / 2) as usize) });
        if name.eq_ignore_ascii_case("gamendd.dll") {
            patch_wide(data.base);
        }
    }
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    let ntdll = unsafe { GetModuleHandleA(c"ntdll.dll".as_ptr().cast()) };
    let Some(register) = (unsafe { GetProcAddress(ntdll, c"LdrRegisterDllNotification".as_ptr().cast()) }) else { return };
    let register: Register = unsafe { std::mem::transmute(register) };
    let mut cookie = std::ptr::null_mut();
    unsafe { register(0, notified, std::ptr::null_mut(), &mut cookie) };
}

/// gamendd.dll loaded at `game`.
pub(crate) fn init(_game: usize) {
    if wide() {
        log!("ndd: main screen {}", match PATCHED.load(Ordering::Relaxed) { 1 => "the desktop's size", 2 => "kept (code differs)", _ => "kept (not seen loading)" });
    }
    if PATCHED.load(Ordering::Relaxed) == 1 {
        // the sides before the scope's picture
        crate::ndd_fit::init();
    }
    wal_payload_common::subwindow_d3d11::cut(&SCOPE_OPENING);
    wal_payload_common::subwindow_d3d11::init(layout);
    // the scope's window never shown itself (a compositor showing one window: gamescope showed it)
    wal_payload_common::subwindow_d3d11::hide_source();
    // after the scope's composition: the test screenshots (`WAL_SCREENSHOT`) of the main picture
    wal_payload_common::border_d3d11::register(presented);
}

fn title(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    // no WM_GETTEXT sent: the game's window thread may be busy
    let n = unsafe { InternalGetWindowText(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

unsafe extern "system" fn each_window(hwnd: HWND, _: LPARAM) -> i32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid != unsafe { GetCurrentProcessId() } {
        return 1;
    }
    let t = title(hwnd);
    let slot = if t.contains("MultiDisplay[0]") {
        &SCOPE
    } else if t.contains("MultiDisplay[1]") {
        &OUTPUT1
    } else if t.starts_with("ASKA") {
        &MAIN
    } else {
        return 1;
    };
    if std::ptr::eq(slot, &SCOPE) && wide() {
        // its picture drawn into the main one: the window itself hidden (a compositor showing one
        // window, gamescope, showed it instead of the main one), asynchronously (the game's
        // window thread may be busy)
        use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SW_HIDE, ShowWindowAsync};
        if unsafe { IsWindowVisible(hwnd) } != 0 {
            unsafe { ShowWindowAsync(hwnd, SW_HIDE) };
            log!("ndd: scope window {hwnd:?} hidden (its picture composed into the main one)");
        }
    }
    if slot.swap(hwnd as usize, Ordering::Relaxed) != hwnd as usize {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetClientRect(hwnd, &mut r) };
        log!("ndd: window {hwnd:?} '{t}' {}x{}", r.right, r.bottom);
    }
    1
}

fn find_windows() {
    unsafe { EnumWindows(Some(each_window), 0) };
}

/// The opening of the scope's picture (it draws black corners around, for its LCD's frame): its
/// sides, top and bottom, long shallow slopes and short steep ones (measured on a bright sky).
const SCOPE_OPENING: [[f32; 3]; 4] = [[1.0, 0.0, 0.0182], [0.0, 1.0, 0.0076], [0.2705, 0.9627, 0.1676], [0.7993, 0.601, 0.1469]];

/// The scope's picture's height on the screen (a fraction of it) while zoomed.
const SCOPE_HEIGHT: f32 = 0.55;

/// The scope's picture over the main one while the player looks through the scope (a scope
/// sensor held), centered on the rifle's aim (kept on the screen); an empty place otherwise
/// (the scope's picture still captured: its window's own presentation stays skipped).
fn layout() -> Option<wal_payload_common::subwindow_d3d11::Layout> {
    let (main, scope) = (MAIN.load(Ordering::Relaxed), SCOPE.load(Ordering::Relaxed));
    if main == 0 || scope == 0 {
        return None;
    }
    let rect = match crate::ndd::scoped() {
        Some((ax, ay)) => {
            // the scope's 800x480 picture at its aspect
            let (sw, sh) = screen();
            let (h, w) = (SCOPE_HEIGHT, SCOPE_HEIGHT * (800.0 / 480.0) * sh as f32 / sw as f32);
            [(ax - w / 2.0).clamp(0.0, 1.0 - w), (ay - h / 2.0).clamp(0.0, 1.0 - h), w, h]
        }
        None => [0.0; 4],
    };
    Some(wal_payload_common::subwindow_d3d11::Layout { source: scope, target: main, rect, pointer: None, target_rect: None })
}

/// A swap chain's window (`IDXGISwapChain::GetDesc`: `OutputWindow` at +48), and whether it is
/// new (its first presentation, logged with its back buffer's size).
fn swap_window(swap: *mut std::ffi::c_void) -> (usize, bool) {
    let mut desc = [0u8; 72];
    let get_desc: unsafe extern "system" fn(*mut std::ffi::c_void, *mut u8) -> i32 = unsafe { std::mem::transmute(*(*(swap as *const *const usize)).add(12)) };
    if unsafe { get_desc(swap, desc.as_mut_ptr()) } < 0 {
        return (0, false);
    }
    let window = usize::from_le_bytes(desc[48..56].try_into().unwrap());
    static SEEN: std::sync::Mutex<Vec<(usize, usize, u32, u32)>> = std::sync::Mutex::new(Vec::new());
    let dim = |o: usize| u32::from_le_bytes(desc[o..o + 4].try_into().unwrap());
    let key = (swap as usize, window, dim(0), dim(4));
    let mut seen = SEEN.lock().unwrap();
    let new = !seen.contains(&key);
    if new {
        seen.push(key);
        log!("ndd: swap chain {swap:?} of window {window:#x}: {}x{} format {} samples {} buffers {} effect {}", dim(0), dim(4), dim(16), dim(28), dim(40), dim(60));
    }
    (window, new)
}

/// Each `Present`, before it: the main picture's test screenshot.
fn presented(swap: *mut std::ffi::c_void) {
    let (window, new) = swap_window(swap);
    // the windows looked up at a swap chain's first present (the scope's window hidden at once)
    // and every 60 (here: the game holds other threads)
    static PRESENTS: AtomicUsize = AtomicUsize::new(0);
    if PRESENTS.fetch_add(1, Ordering::Relaxed) % 60 == 0 || new {
        find_windows();
    }
    if window != 0 && window == MAIN.load(Ordering::Relaxed) && !FITTED.swap(true, Ordering::Relaxed) {
        // the main window sized to the screen once its swap chain presents: the engine resizes
        // its buffers to the new client (the Widescreen Edition's main window placement)
        fit_main(window);
    }
    if window == MAIN.load(Ordering::Relaxed) {
        wal_payload_common::pointer_d3d11::capture(swap);
    }
}

static FITTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The main window covers the screen.
fn fit_main(window: usize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowLongA, SWP_FRAMECHANGED, SetWindowLongA, WS_CAPTION, WS_POPUP, WS_THICKFRAME};
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    // borderless: its client area the whole screen (a title bar shrank the picture to 1912x1166)
    let style = unsafe { GetWindowLongA(window as HWND, GWL_STYLE) } as u32;
    unsafe { SetWindowLongA(window as HWND, GWL_STYLE, ((style & !(WS_CAPTION | WS_THICKFRAME)) | WS_POPUP) as i32) };
    unsafe { SetWindowPos(window as HWND, std::ptr::null_mut(), 0, 0, w, h, SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS | SWP_FRAMECHANGED) };
    log!("ndd: main window fitted to the screen {w}x{h}");
}
