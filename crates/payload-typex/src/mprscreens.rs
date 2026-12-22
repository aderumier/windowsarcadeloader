//! Mario Party Challenge World's second screen. With `/multidisplay` (or
//! `-multidisplay`) on its command line the game opens a second window, "SubDisplay" (the
//! center's roulette screen, owned by the main window), and gives it a Direct3D 11 swap chain of
//! its own when the adapter has a second output (`IDXGIAdapter::EnumOutputs(1)`, the swap chain
//! loop of the renderer's start). The payload answers a second output when there is none (the
//! first one again) and shows the screens as `WAL_TYPEX_MPR_SCREENS` says:
//!
//! - `split` (default): both in the main window, the game screen on the left half, the second
//!   screen on the right half, each 4:3 (black around); the second window kept off the screen
//!   and hidden, its picture drawn into the main one (`wal_payload_common::subwindow_d3d11`)
//!   and its own `Present` skipped (gamescope would flicker between the two windows).
//! - `swap`: as `split`, the second screen on the left.
//! - `game`: the game screen alone (the second window hidden).
//! - `monitors`: the second window where the game puts it (its own monitor).
//!
//! In the launcher's split screen (center and satellites on one PC, `WAL_SPLITSCREEN`) the center
//! runs without `/multidisplay`: its second screen shows the same picture as the first (the
//! cabinet's other side). With it, the two screens fill the halves of the captured picture, shown
//! at 8:3.

use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::subwindow_d3d11::{self, Layout};
use wal_payload_common::{iat, log};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_XVIRTUALSCREEN};

type P = *mut core::ffi::c_void;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Split,
    Swap,
    Game,
    Monitors,
}

fn mode() -> Mode {
    static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("WAL_TYPEX_MPR_SCREENS").unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "swap" => Mode::Swap,
        "game" => Mode::Game,
        "monitors" => Mode::Monitors,
        _ => Mode::Split,
    })
}

/// The second window kept off the screen (its picture drawn into the main one, or not shown).
fn hidden() -> bool {
    mode() != Mode::Monitors
}

static CREATE_WINDOW_EX_W: AtomicUsize = AtomicUsize::new(0);
static SET_WINDOW_POS: AtomicUsize = AtomicUsize::new(0);
static SHOW_WINDOW: AtomicUsize = AtomicUsize::new(0);
static MAIN: AtomicUsize = AtomicUsize::new(0);
static SUB: AtomicUsize = AtomicUsize::new(0);

fn is_sub(hwnd: HWND) -> bool {
    let h = hwnd as usize;
    h != 0 && h == SUB.load(Ordering::Relaxed)
}

/// Off the screen, right of the virtual screen.
fn off_screen_x() -> i32 {
    unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN) + 64 }
}

fn wide_eq(p: *const u16, s: &str) -> bool {
    if p.is_null() || (p as usize) < 0x10000 {
        return false;
    }
    let mut i = 0;
    for c in s.encode_utf16() {
        if unsafe { *p.add(i) } != c {
            return false;
        }
        i += 1;
    }
    unsafe { *p.add(i) == 0 }
}

type CreateW = unsafe extern "system" fn(u32, *const u16, *const u16, u32, i32, i32, i32, i32, HWND, usize, usize, *const core::ffi::c_void) -> HWND;

unsafe extern "system" fn create_window_ex_w(ex: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: HWND, menu: usize, inst: usize, param: *const core::ffi::c_void) -> HWND {
    let real: CreateW = unsafe { std::mem::transmute(CREATE_WINDOW_EX_W.load(Ordering::Relaxed)) };
    if !wide_eq(name, "SubDisplay") {
        return unsafe { real(ex, class, name, style, x, y, w, h, parent, menu, inst, param) };
    }
    let (x, style) = if hidden() { (off_screen_x(), style & !0x1000_0000) } else { (x, style) };
    let hwnd = unsafe { real(ex, class, name, style, x, y, w, h, parent, menu, inst, param) };
    SUB.store(hwnd as usize, Ordering::Relaxed);
    MAIN.store(parent as usize, Ordering::Relaxed);
    // out of DllMain (no loading under the loader lock), before the renderer's start
    static OUTPUTS: std::sync::Once = std::sync::Once::new();
    OUTPUTS.call_once(hook_outputs);
    log!("mpr screens: second screen window {w}x{h} at {x},{y} ({:?})", mode());
    hwnd
}

unsafe extern "system" fn set_window_pos(hwnd: HWND, after: HWND, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32 {
    let real: unsafe extern "system" fn(HWND, HWND, i32, i32, i32, i32, u32) -> i32 = unsafe { std::mem::transmute(SET_WINDOW_POS.load(Ordering::Relaxed)) };
    if hidden() && is_sub(hwnd) {
        // SWP_SHOWWINDOW off, kept off the screen
        return unsafe { real(hwnd, after, off_screen_x(), y, w, h, flags & !0x40) };
    }
    unsafe { real(hwnd, after, x, y, w, h, flags) }
}

unsafe extern "system" fn show_window(hwnd: HWND, cmd: i32) -> i32 {
    let real: unsafe extern "system" fn(HWND, i32) -> i32 = unsafe { std::mem::transmute(SHOW_WINDOW.load(Ordering::Relaxed)) };
    if hidden() && is_sub(hwnd) {
        return unsafe { real(hwnd, 0) };
    }
    unsafe { real(hwnd, cmd) }
}

/// A 4:3 screen in the left or right half of the main window (fractions of it). Captured by the
/// split screen (center and satellites in one launcher window): the whole half, the picture
/// shown at 8:3 by the launcher (no black around, the screens' pixels all kept).
fn half(right: bool) -> [f32; 4] {
    if wal_payload_common::split_capture::active() {
        wal_payload_common::split_capture::set_aspect(8, 3);
        return [if right { 0.5 } else { 0.0 }, 0.0, 0.5, 1.0];
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(MAIN.load(Ordering::Relaxed) as HWND, &mut r) };
    let (w, h) = ((r.right - r.left).max(1) as f32, (r.bottom - r.top).max(1) as f32);
    let hw = w / 2.0;
    let (fw, fh) = if hw * 3.0 > h * 4.0 { (h * 4.0 / 3.0, h) } else { (hw, hw * 3.0 / 4.0) };
    let x = if right { hw } else { 0.0 } + (hw - fw) / 2.0;
    [x / w, (h - fh) / 2.0 / h, fw / w, fh / h]
}

fn layout() -> Option<Layout> {
    let (main, sub) = (MAIN.load(Ordering::Relaxed), SUB.load(Ordering::Relaxed));
    if main == 0 || sub == 0 {
        return None;
    }
    let swap = mode() == Mode::Swap;
    Some(Layout { source: sub, target: main, rect: half(!swap), pointer: None, target_rect: Some(half(swap)) })
}

/// `IDXGIAdapter::EnumOutputs`: a second output (the first one again) when the adapter has one.
static ENUM_OUTPUTS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn enum_outputs(this: P, n: u32, out: *mut P) -> i32 {
    let f: unsafe extern "system" fn(P, u32, *mut P) -> i32 = unsafe { std::mem::transmute(ENUM_OUTPUTS.load(Ordering::Relaxed)) };
    let hr = unsafe { f(this, n, out) };
    if hr < 0 && n == 1 {
        let hr = unsafe { f(this, 0, out) };
        if hr >= 0 {
            log!("mpr screens: second output answered (the first one again)");
        }
        return hr;
    }
    hr
}

/// The adapters' `EnumOutputs` (one vtable for every adapter of the DXGI in use) pointed at
/// [`enum_outputs`], through an adapter of our own factory.
fn hook_outputs() {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    const IID_FACTORY1: windows_sys::core::GUID = windows_sys::core::GUID::from_u128(0x770aae78_f26f_4dba_a829_253c83d1b387);
    let dxgi = unsafe { LoadLibraryW(windows_sys::w!("dxgi.dll")) };
    let Some(create) = (unsafe { GetProcAddress(dxgi, c"CreateDXGIFactory1".as_ptr() as *const u8) }) else {
        log!("mpr screens: no CreateDXGIFactory1");
        return;
    };
    let create: unsafe extern "system" fn(*const windows_sys::core::GUID, *mut P) -> i32 = unsafe { std::mem::transmute(create) };
    let mut factory: P = std::ptr::null_mut();
    if unsafe { create(&IID_FACTORY1, &mut factory) } < 0 || factory.is_null() {
        log!("mpr screens: no DXGI factory");
        return;
    }
    let vt = |o: P, i: usize| unsafe { *(*(o as *const *const usize)).add(i) };
    let mut adapter: P = std::ptr::null_mut();
    let enum_adapters: unsafe extern "system" fn(P, u32, *mut P) -> i32 = unsafe { std::mem::transmute(vt(factory, 7)) };
    if unsafe { enum_adapters(factory, 0, &mut adapter) } >= 0 && !adapter.is_null() {
        let slot = unsafe { (*(adapter as *const *mut usize)).add(7) };
        let mut old = 0;
        unsafe {
            VirtualProtect(slot.cast(), 4, PAGE_READWRITE, &mut old);
            ENUM_OUTPUTS.store(*slot, Ordering::Relaxed);
            *slot = enum_outputs as *const () as usize;
            VirtualProtect(slot.cast(), 4, old, &mut old);
        }
        let release: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(vt(adapter, 2)) };
        unsafe { release(adapter) };
    } else {
        log!("mpr screens: no adapter");
    }
    let release: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(vt(factory, 2)) };
    unsafe { release(factory) };
}

/// The window set up's test of the second screen's flag (`cmp byte [ebx+0x2656],0` then `je`
/// past the second window, 0x604676 in the center, 0x6efb56 in the satellite): the flag the
/// command line sets is another object's (the set up's `ebx` holds the windows, the command
/// line's `ecx` the flag, `0x6040d0`): never set there. The `je` taken out.
fn open_second_window() {
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    const TEST: [u8; 7] = [0x80, 0xBB, 0x56, 0x26, 0x00, 0x00, 0x00];
    let img = unsafe {
        let base = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) as *const u8;
        let pe = base.add(*(base.add(0x3C) as *const u32) as usize);
        std::slice::from_raw_parts(base, *(pe.add(0x50) as *const u32) as usize)
    };
    let Some(at) = img.windows(TEST.len()).position(|w| w == TEST).map(|o| o + 0x20) else {
        log!("mpr screens: second window test not found");
        return;
    };
    if img[at..at + 2] != [0x0F, 0x84] {
        log!("mpr screens: second window test unexpected at {:#x}", img.as_ptr() as usize + at);
        return;
    }
    let p = (img.as_ptr() as usize + at) as *mut u8;
    let mut old = 0;
    unsafe {
        VirtualProtect(p.cast(), 6, PAGE_EXECUTE_READWRITE, &mut old);
        std::ptr::write_bytes(p, 0x90, 6);
        VirtualProtect(p.cast(), 6, old, &mut old);
    }
}

/// Mario Party (center or satellite) as a split screen instance on native Windows: its config's
/// `FullScreen=ON` answered `OFF` (`WAL_INI_KEYS`). Its device reset goes full screen
/// (`ResizeTarget`, `SetFullscreenState` on its window kept hidden): native DXGI refuses it
/// ("resresetDevice() fullscreen SetFullscreenState", ignored: "ERR09 : Unsupported function"),
/// Wine accepts it. Windowed, the same pictures (its back buffers) go to the launcher.
pub(crate) fn windowed_split_on_windows() {
    let mpr = ["WAL_TYPEX_MPR_IO_PORT", "WAL_TYPEX_MPR_CENTER_IO", "WAL_TYPEX_MPR_SATELLITE"].iter().any(|k| std::env::var(k).is_ok_and(|v| !v.trim().is_empty()));
    if !mpr || std::env::var("WAL_SPLIT_SHM").is_err() || wal_payload_common::registry::under_wine() {
        return;
    }
    let keys = std::env::var("WAL_INI_KEYS").unwrap_or_default();
    if keys.to_ascii_lowercase().contains("fullscreen=") {
        return;
    }
    let keys = if keys.trim().is_empty() { "FullScreen=OFF".to_string() } else { format!("{keys};FullScreen=OFF") };
    // SAFETY: the process' first thread at its payload's load, no other reader yet
    unsafe { std::env::set_var("WAL_INI_KEYS", keys) };
}

/// The game started with its second screen (`/multidisplay`).
pub(crate) fn init() {
    let multi = std::env::args().skip(1).any(|a| a.eq_ignore_ascii_case("/multidisplay") || a.eq_ignore_ascii_case("-multidisplay"));
    if !multi {
        // the launcher's split screen: the pictures of the center (4:3) and the satellites
        // (16:9) at one scale, each instance's own aspect (`WAL_SPLITSCREEN_ASPECT`)
        if wal_payload_common::split_capture::active()
            && let Some((w, h)) = std::env::var("WAL_SPLITSCREEN_ASPECT").ok().and_then(|v| {
                let (w, h) = v.trim().split_once(':')?;
                Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?))
            })
        {
            wal_payload_common::split_capture::set_aspect(w, h);
        }
        return;
    }
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    let hooks: [(&str, usize, &AtomicUsize); 3] = [
        ("CreateWindowExW", create_window_ex_w as *const () as usize, &CREATE_WINDOW_EX_W),
        ("SetWindowPos", set_window_pos as *const () as usize, &SET_WINDOW_POS),
        ("ShowWindow", show_window as *const () as usize, &SHOW_WINDOW),
    ];
    for (name, f, slot) in hooks {
        match unsafe { iat::hook_module(base, "user32.dll", name, f) } {
            Some(o) => slot.store(o, Ordering::Relaxed),
            None => log!("mpr screens: {name} not hooked"),
        }
    }
    open_second_window();
    if matches!(mode(), Mode::Split | Mode::Swap) {
        subwindow_d3d11::init(layout);
        subwindow_d3d11::hide_source();
    }
    log!("mpr screens: {:?}", mode());
}
