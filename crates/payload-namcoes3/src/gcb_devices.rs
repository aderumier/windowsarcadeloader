//! Mobile Suit Gundam U.C. Card Builder's cabinet libraries without their devices:
//! - the coin selector (`bnAS6DB.dll`, an AS-6DB on a COM port): its state machine wants the
//!   device's answers, without them its error info says "no link". Replaced: a selector linked,
//!   without fault, no coin (free play).
//! - the touch panel (`libUIMT.dll`, a HID panel): the game asks only its information (the
//!   touches come as Windows touch messages). Replaced: the panel found. The game's touch
//!   functions (user32's) are `wm_touch_screen`'s: the fingers posted as `WM_TOUCH` to the
//!   touch screen's window.
//! - the play card reader (`Y3CodeReaderNE.dll` on COM1, a camera under the card table reporting
//!   up to 32 cards: position, angle, code), its `API_*` functions resolved by `GetProcAddress`.
//!   Replaced: a reader connected (firmware 1.0), idle (status 0) until started, then scanning
//!   (1), the cards of `gcb_cards`' table; its calibration (test menu) passes.
//! - the NAT diagnosis (`Ntl_vc2012.dll`'s `NTLDiagnoseNatSpec`, STUN against the servers of the
//!   game server's `register_pcb` answer): one cabinet, none to reach. Replaced: diagnosed, an
//!   open NAT (endpoint independent mapping and filtering).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use wal_payload_common::wm_touch_screen as touch;
use wal_payload_common::{iat, log};

static GET_PROC_ADDRESS: AtomicUsize = AtomicUsize::new(0);

/// `GetProcAddress`: the play card reader's functions resolved by the game are the payload's.
unsafe extern "system" fn get_proc_address(module: usize, name: *const u8) -> usize {
    let real: unsafe extern "system" fn(usize, *const u8) -> usize = unsafe { std::mem::transmute(GET_PROC_ADDRESS.load(Ordering::Relaxed)) };
    let f = unsafe { real(module, name) };
    if f == 0 || (name as usize) < 0x10000 {
        return f;
    }
    match unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes() {
        b"API_Connect" => y3_connect as *const () as usize,
        b"API_GetFirmVersion" => y3_firm_version as *const () as usize,
        b"API_GetStatus" => y3_status as *const () as usize,
        b"API_Start" => y3_start as *const () as usize,
        b"API_Stop" => y3_stop as *const () as usize,
        b"API_Calibration" => y3_calibration as *const () as usize,
        b"API_GetCardInfo" => crate::gcb_cards::get_card_info as *const () as usize,
        b"API_GetSysControl" => y3_get_sys_control as *const () as usize,
        b"API_GetErrorMessage" => y3_error_message as *const () as usize,
        b"API_SetSysControl" | b"API_Close" | b"API_ClearError" | b"API_GetLastError" | b"API_GetCounter" => nothing as *const () as usize,
        _ => f,
    }
}

unsafe extern "system" fn nothing() -> u64 {
    0
}

/// `bnAS6DBGetErrorInfo(channel, out[8])`: the fault flags (the game: 0/1 no link, 2..7 the
/// coin faults; each set one is a coin error), none.
unsafe extern "system" fn get_error_info(channel: u8, out: *mut u8) {
    if channel < 8 && !out.is_null() {
        unsafe { std::ptr::write_bytes(out, 0, 8) };
    }
}

/// `bnAS6DBGetInputInfo(channel, out[10] u32)`: the coin counters, none.
unsafe extern "system" fn get_input_info(channel: u8, out: *mut u32) {
    if channel < 8 && !out.is_null() {
        unsafe { std::ptr::write_bytes(out, 0, 10) };
    }
}

/// `UI_GetDeviceInformation(info)` (0xe4 bytes): u16 vendor, u16 product, then the panel's
/// strings (model +4, date +0x24, product +0x44, version +0x64, serial +0xa4); 0: found.
unsafe extern "system" fn ui_get_device_information(info: *mut u8) -> i32 {
    if info.is_null() {
        return -1;
    }
    let mut out = [0u8; 0xe4];
    out[0..2].copy_from_slice(&0x23ffu16.to_le_bytes());
    out[2..4].copy_from_slice(&0x1601u16.to_le_bytes());
    for (at, text) in [(4, &b"UIMT"[..]), (0x24, b"20160401"), (0x44, b"UIMT-TOUCH"), (0x64, b"1.00"), (0xa4, b"000000000001")] {
        out[at..at + text.len()].copy_from_slice(text);
    }
    unsafe { std::ptr::copy_nonoverlapping(out.as_ptr(), info, out.len()) };
    0
}

// --- the play card reader (Y3CodeReaderNE) ---

static Y3_STARTED: AtomicBool = AtomicBool::new(false);
/// The calibration's remaining status polls (status 4: calibrating).
static Y3_CALIBRATION: AtomicU32 = AtomicU32::new(0);
/// The reader's handle (the game never reads inside it).
static Y3_HANDLE: u64 = 0x5933;

/// `API_Connect(port)`: the reader's handle (NULL: not connected).
unsafe extern "system" fn y3_connect(_port: *const u8) -> *const u64 {
    log!("gcb: play card reader connected");
    &Y3_HANDLE
}

/// `API_GetFirmVersion(h)`: the version (the game wants 1.0 or more).
unsafe extern "system" fn y3_firm_version(_h: usize) -> f32 {
    1.0
}

/// `API_GetStatus(h)`: 0 idle, 1 scanning, 4 calibrating (0xF0000000 and up: errors).
unsafe extern "system" fn y3_status(_h: usize) -> u32 {
    let left = Y3_CALIBRATION.load(Ordering::Relaxed);
    if left > 0 {
        Y3_CALIBRATION.store(left - 1, Ordering::Relaxed);
        4
    } else {
        Y3_STARTED.load(Ordering::Relaxed) as u32
    }
}

unsafe extern "system" fn y3_start(_h: usize) -> i32 {
    Y3_STARTED.store(true, Ordering::Relaxed);
    0
}

unsafe extern "system" fn y3_stop(_h: usize) -> i32 {
    Y3_STARTED.store(false, Ordering::Relaxed);
    0
}

/// `API_Calibration(h, mode)`: accepted, a few polls calibrating then idle (OK).
unsafe extern "system" fn y3_calibration(_h: usize, _mode: i32) -> i32 {
    Y3_CALIBRATION.store(3, Ordering::Relaxed);
    0
}

/// `API_GetSysControl(h, id, out)`.
unsafe extern "system" fn y3_get_sys_control(_h: usize, _id: u32, out: *mut u32) -> i32 {
    if !out.is_null() {
        unsafe { *out = 0 };
    }
    0
}

/// `API_GetErrorMessage(code, buf, len)`.
unsafe extern "system" fn y3_error_message(_code: u32, buf: *mut u8, len: i32) {
    if !buf.is_null() && len > 0 {
        unsafe { *buf = 0 };
    }
}

/// The touches: the sub (touch) screen's window, the part of the player's picture it shows (its
/// half in `split` / `swap`, the whole picture in `monitors`).
fn touch_target() -> Option<(usize, [f32; 4])> {
    let window = crate::gcb_screens::window(true)?;
    Some((window, crate::gcb_screens::screen_rect(true).unwrap_or([0.0, 0.0, 1.0, 1.0])))
}

/// `NTLDiagnoseNatSpec(params, types[2], detail)`: 0 diagnosed (types: mapping, filtering).
unsafe extern "system" fn ntl_diagnose_nat_spec(_params: usize, types: *mut u32, detail: *mut u64) -> i32 {
    if !types.is_null() {
        unsafe { std::ptr::copy_nonoverlapping([1u32, 1].as_ptr(), types, 2) };
    }
    if !detail.is_null() {
        unsafe { *detail = 0 };
    }
    log!("gcb: NAT diagnosis answered (open)");
    0
}

pub(crate) fn init(base: usize) {
    if unsafe { iat::hook_module(base, "Ntl_vc2012.dll", "NTLDiagnoseNatSpec", ntl_diagnose_nat_spec as *const () as usize) }.is_none() {
        log!("gcb: NTLDiagnoseNatSpec not hooked");
    }
    match unsafe { iat::hook_module(base, "kernel32.dll", "GetProcAddress", get_proc_address as *const () as usize) } {
        Some(o) => GET_PROC_ADDRESS.store(o, Ordering::Relaxed),
        None => log!("gcb: GetProcAddress not hooked"),
    }
    for (name, f) in [
        ("RegisterTouchWindow", touch::register_touch_window as *const () as usize),
        ("GetTouchInputInfo", touch::get_touch_input_info as *const () as usize),
        ("CloseTouchInputHandle", touch::close_touch_input_handle as *const () as usize),
    ] {
        if unsafe { iat::hook_module(base, "user32.dll", name, f) }.is_none() {
            log!("gcb: {name} not hooked");
        }
    }
    touch::set_target(touch_target);
    touch::start("gcb", "WAL_NAMCOES3_GCB_TOUCH");
    for (name, f) in [("UI_GetDeviceInformation", ui_get_device_information as *const () as usize), ("UI_RestartDevice", nothing as *const () as usize)] {
        if unsafe { iat::hook_module(base, "libUIMT.dll", name, f) }.is_none() {
            log!("gcb: {name} not hooked");
        }
    }
    for (name, f) in [
        ("bnAS6DBInitialize", nothing as *const () as usize),
        ("bnAS6DBUpdate", nothing as *const () as usize),
        ("bnAS6DBFinalize", nothing as *const () as usize),
        ("bnAS6DBReqControlFlagsLockout", nothing as *const () as usize),
        ("bnAS6DBGetErrorInfo", get_error_info as *const () as usize),
        ("bnAS6DBGetInputInfo", get_input_info as *const () as usize),
    ] {
        if unsafe { iat::hook_module(base, "bnAS6DB.dll", name, f) }.is_none() {
            log!("gcb: {name} not hooked");
        }
    }
}
