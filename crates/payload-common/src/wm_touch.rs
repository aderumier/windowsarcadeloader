//! Windows touch input (`WM_TOUCH`) for a game window, without a touch screen under Wine: the
//! Unity player reads `Input.touches` from it, which the mouse never fills (Otoshu DX's rhythm
//! sections judge touches only).
//!
//! [`install`] makes a module (the Unity player) see a ready multi-touch screen
//! (`GetSystemMetrics` `SM_DIGITIZER` / `SM_MAXIMUMTOUCHES`) and answers its `GetProcAddress`
//! of `RegisterTouchWindow`, `UnregisterTouchWindow`, `IsTouchWindow`, `GetTouchInputInfo` and
//! `CloseTouchInputHandle` with the payload's: [`post`] queues a frame of touch points and posts
//! `WM_TOUCH` with its handle, `GetTouchInputInfo` returns the frame.

use std::ffi::{CStr, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{iat, log};

pub type P = *mut c_void;

const WM_TOUCH: u32 = 0x0240;
const SM_DIGITIZER: i32 = 94;
const SM_MAXIMUMTOUCHES: i32 = 95;
/// `NID_INTEGRATED_TOUCH | NID_MULTI_INPUT | NID_READY`.
const DIGITIZER_READY: i32 = 0x01 | 0x40 | 0x80;
/// Touch points a frame carries at most.
pub const MAX_POINTS: usize = 10;

pub const TOUCHEVENTF_MOVE: u32 = 0x0001;
pub const TOUCHEVENTF_DOWN: u32 = 0x0002;
pub const TOUCHEVENTF_UP: u32 = 0x0004;
pub const TOUCHEVENTF_INRANGE: u32 = 0x0008;
pub const TOUCHEVENTF_PRIMARY: u32 = 0x0010;

/// `TOUCHINPUT`: the place in hundredths of a screen pixel.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct TouchInput {
    x: i32,
    y: i32,
    source: usize,
    id: u32,
    flags: u32,
    mask: u32,
    time: u32,
    extra: usize,
    cx: u32,
    cy: u32,
}

/// A touch point of a frame: its id (kept while it is down), its screen place, its
/// `TOUCHEVENTF_*` flags.
#[derive(Clone, Copy)]
pub struct Point {
    pub id: u32,
    pub x: i32,
    pub y: i32,
    pub flags: u32,
}

/// The last frames posted (a ring: the game reads each once, right after its message).
const SLOTS: usize = 64;
/// Touch input handles: this mark and the frame's slot.
const HANDLE_MARK: usize = 0x7A70_0000;
static FRAMES: Mutex<Vec<Vec<TouchInput>>> = Mutex::new(Vec::new());
static SEQ: AtomicUsize = AtomicUsize::new(0);
static REAL_GET_PROC: AtomicUsize = AtomicUsize::new(0);
static REAL_METRICS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn register_touch_window(_hwnd: P, _flags: u32) -> i32 {
    1
}

unsafe extern "system" fn unregister_touch_window(_hwnd: P) -> i32 {
    1
}

unsafe extern "system" fn is_touch_window(_hwnd: P, flags: *mut u32) -> i32 {
    if !flags.is_null() {
        unsafe { *flags = 0 };
    }
    1
}

unsafe extern "system" fn get_touch_input_info(handle: usize, count: u32, out: *mut TouchInput, size: i32) -> i32 {
    if handle & !(SLOTS - 1) != HANDLE_MARK || out.is_null() || size as usize != size_of::<TouchInput>() {
        return 0;
    }
    let frames = FRAMES.lock().unwrap();
    let Some(frame) = frames.get(handle & (SLOTS - 1)) else { return 0 };
    let n = frame.len().min(count as usize);
    unsafe { std::ptr::copy_nonoverlapping(frame.as_ptr(), out, n) };
    1
}

unsafe extern "system" fn close_touch_input_handle(_handle: usize) -> i32 {
    1
}

unsafe extern "system" fn get_proc_address(module: P, name: *const u8) -> usize {
    if name as usize > 0xffff {
        let ours = match unsafe { CStr::from_ptr(name.cast()) }.to_bytes() {
            b"RegisterTouchWindow" => register_touch_window as *const () as usize,
            b"UnregisterTouchWindow" => unregister_touch_window as *const () as usize,
            b"IsTouchWindow" => is_touch_window as *const () as usize,
            b"GetTouchInputInfo" => get_touch_input_info as *const () as usize,
            b"CloseTouchInputHandle" => close_touch_input_handle as *const () as usize,
            _ => 0,
        };
        if ours != 0 {
            log!("wm_touch: {} answered", unsafe { CStr::from_ptr(name.cast()) }.to_string_lossy());
            return ours;
        }
    }
    let real: unsafe extern "system" fn(P, *const u8) -> usize = unsafe { std::mem::transmute(REAL_GET_PROC.load(Ordering::Relaxed)) };
    unsafe { real(module, name) }
}

unsafe extern "system" fn get_system_metrics(index: i32) -> i32 {
    match index {
        SM_DIGITIZER => DIGITIZER_READY,
        SM_MAXIMUMTOUCHES => MAX_POINTS as i32,
        _ => {
            let real: unsafe extern "system" fn(i32) -> i32 = unsafe { std::mem::transmute(REAL_METRICS.load(Ordering::Relaxed)) };
            unsafe { real(index) }
        }
    }
}

/// Gives module `base` (the Unity player) a multi-touch screen fed by [`post`].
pub fn install(base: usize) {
    if base == 0 {
        return;
    }
    unsafe {
        if let Some(real) = iat::hook_module(base, "kernel32.dll", "GetProcAddress", get_proc_address as *const () as usize) {
            REAL_GET_PROC.store(real, Ordering::Relaxed);
        }
        if let Some(real) = iat::hook_module(base, "user32.dll", "GetSystemMetrics", get_system_metrics as *const () as usize) {
            REAL_METRICS.store(real, Ordering::Relaxed);
        }
    }
    let mut frames = FRAMES.lock().unwrap();
    frames.resize(SLOTS, Vec::new());
    log!("wm_touch: a multi-touch screen for module {base:#x}");
}

/// Posts a `WM_TOUCH` of `points` (at most [`MAX_POINTS`]) to `hwnd`.
pub fn post(hwnd: P, points: &[Point]) {
    use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;
    if points.is_empty() || REAL_GET_PROC.load(Ordering::Relaxed) == 0 {
        return;
    }
    let time = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() };
    let frame: Vec<TouchInput> = points
        .iter()
        .take(MAX_POINTS)
        .map(|p| TouchInput { x: p.x * 100, y: p.y * 100, source: 1, id: p.id, flags: p.flags, mask: 0, time, extra: 0, cx: 0, cy: 0 })
        .collect();
    let n = frame.len();
    let slot = SEQ.fetch_add(1, Ordering::Relaxed) % SLOTS;
    FRAMES.lock().unwrap()[slot] = frame;
    unsafe { PostMessageW(hwnd, WM_TOUCH, n, (HANDLE_MARK | slot) as isize) };
}
