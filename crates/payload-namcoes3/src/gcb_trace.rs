//! `WAL_NAMCOES3_GCB_TRACE=1`: every call of Mobile Suit Gundam U.C. Card Builder into its
//! cabinet libraries logged (arguments, result, caller), for bring-up: the imports of
//! `bnAS6DB.dll` (coin selector), `libUIMT.dll` (touch panel), `nbamsavdat.dll` (backup data)
//! and the `API_*` functions of `Y3CodeReaderNE.dll` (card reader) the game resolves with
//! `GetProcAddress`. Each wrapper forwards eight argument slots (the Windows x64 convention: four
//! registers, then the caller's stack; the callee reads only its own).

use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::{iat, log};

type Raw = unsafe extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64) -> u64;

macro_rules! traced {
    ($( $id:ident = $name:literal ),* $(,)?) => {
        $(
            #[allow(non_snake_case)]
            mod $id {
                use super::*;
                pub(super) static REAL: AtomicUsize = AtomicUsize::new(0);
                pub(super) unsafe extern "system" fn wrap(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, h: u64) -> u64 {
                    let real: Raw = unsafe { std::mem::transmute(REAL.load(Ordering::Relaxed)) };
                    let r = unsafe { real(a, b, c, d, e, f, g, h) };
                    super::logged($name, [a, b, c, d, e, f], r);
                    r
                }
            }
        )*
        const TRACED: &[(&str, &AtomicUsize, Raw)] = &[ $( ($name, &$id::REAL, $id::wrap as Raw) ),* ];
    };
}

traced! {
    as6_finalize = "bnAS6DBFinalize",
    as6_api = "bnAS6DBGetAPIVersion",
    as6_error = "bnAS6DBGetErrorInfo",
    as6_input = "bnAS6DBGetInputInfo",
    as6_init = "bnAS6DBInitialize",
    as6_lockout = "bnAS6DBReqControlFlagsLockout",
    as6_update = "bnAS6DBUpdate",
    ui_info = "UI_GetDeviceInformation",
    ui_restart = "UI_RestartDevice",
    sav_new = "nbamSavdatNew",
    sav_write = "nbamSavdatWrite",
    sav_api = "nbamSavdatGetAPIVersion",
    sav_read = "nbamSavdatRead",
    sav_delete = "nbamSavdatDelete",
    y3_block_read = "API_BlockRead",
    y3_block_write = "API_BlockWrite",
    y3_checksum = "API_CalcCheckSum",
    y3_calibration = "API_Calibration",
    y3_clear_error = "API_ClearError",
    y3_close = "API_Close",
    y3_connect = "API_Connect",
    y3_dll_version = "API_DLLVersion",
    y3_debug_reset = "API_DebugReset",
    y3_firmware_update = "API_FirmwareUpdate",
    y3_block_read_result = "API_GetBlockReadResult",
    y3_board_type = "API_GetBoardType",
    y3_calibration_result = "API_GetCalibrationResult",
    y3_card_data_size = "API_GetCardDataSize",
    y3_card_info = "API_GetCardInfo",
    y3_checksum_result = "API_GetCheckSumResult",
    y3_counter = "API_GetCounter",
    y3_debug_param = "API_GetDebugParam",
    y3_error_message = "API_GetErrorMessage",
    y3_firm_date = "API_GetFirmDate",
    y3_firm_name = "API_GetFirmName",
    y3_firm_version = "API_GetFirmVersion",
    y3_last_error = "API_GetLastError",
    y3_mem_counter = "API_GetMemCounter",
    y3_mem_status = "API_GetMemStatus",
    y3_parameter = "API_GetParameter",
    y3_proc_time = "API_GetProcTime",
    y3_status = "API_GetStatus",
    y3_sys_control = "API_GetSysControl",
    y3_target_code = "API_GetTargetCode",
    y3_reset = "API_Reset",
    y3_set_command = "API_SetCommand",
    y3_set_device = "API_SetDevice",
    y3_set_parameter = "API_SetParameter",
    y3_set_sys_control = "API_SetSysControl",
    y3_start = "API_Start",
    y3_stop = "API_Stop",
    y3_system_command = "API_SystemCommand",
}

/// Repeated calls (the polls) are logged the first times only.
fn logged(name: &str, args: [u64; 6], r: u64) {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static COUNT: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);
    let n = {
        let mut guard = COUNT.lock().unwrap();
        let map = guard.get_or_insert_with(HashMap::new);
        let n = map.entry(name.to_string()).or_insert(0);
        *n += 1;
        *n
    };
    if n <= 20 || n.is_power_of_two() {
        let a: Vec<String> = args.iter().map(|v| format!("{v:#x}")).collect();
        log!("gcb trace: {name}({}) -> {r:#x} [#{n}]", a.join(", "));
    }
}

fn find(name: &str) -> Option<&'static (&'static str, &'static AtomicUsize, Raw)> {
    TRACED.iter().find(|(n, ..)| *n == name)
}

static GET_PROC_ADDRESS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn get_proc_address(module: usize, name: *const u8) -> usize {
    let real: unsafe extern "system" fn(usize, *const u8) -> usize = unsafe { std::mem::transmute(GET_PROC_ADDRESS.load(Ordering::Relaxed)) };
    let f = unsafe { real(module, name) };
    if f == 0 || (name as usize) < 0x10000 {
        return f;
    }
    let text = unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_string_lossy();
    // (API_GetFirmVersion returns a float: the wrapper would lose it)
    if text.starts_with("API_") && text != "API_GetFirmVersion" {
        if let Some((n, slot, wrap)) = find(&text) {
            slot.store(f, Ordering::Relaxed);
            log!("gcb trace: {n} resolved");
            return *wrap as usize;
        }
    }
    f
}

static SEND: AtomicUsize = AtomicUsize::new(0);
static RECV: AtomicUsize = AtomicUsize::new(0);

fn hex(data: &[u8]) -> String {
    data.iter().take(256).map(|b| format!("{b:02x}")).collect()
}

/// `send` (ws2_32 #19): the TCP data the seat sends (the shop server's protocol).
unsafe extern "system" fn send(s: usize, buf: *const u8, len: i32, flags: i32) -> i32 {
    let real: unsafe extern "system" fn(usize, *const u8, i32, i32) -> i32 = unsafe { std::mem::transmute(SEND.load(Ordering::Relaxed)) };
    let r = unsafe { real(s, buf, len, flags) };
    if !buf.is_null() && len > 0 {
        log!("gcb trace: send({s:#x}, {len}) -> {r} {}", hex(unsafe { std::slice::from_raw_parts(buf, len as usize) }));
    }
    r
}

/// `recv` (ws2_32 #16).
unsafe extern "system" fn recv(s: usize, buf: *mut u8, len: i32, flags: i32) -> i32 {
    let real: unsafe extern "system" fn(usize, *mut u8, i32, i32) -> i32 = unsafe { std::mem::transmute(RECV.load(Ordering::Relaxed)) };
    let r = unsafe { real(s, buf, len, flags) };
    if !buf.is_null() && r > 0 {
        log!("gcb trace: recv({s:#x}, {len}) -> {r} {}", hex(unsafe { std::slice::from_raw_parts(buf, r as usize) }));
    }
    r
}

static ERROR_MESSAGE: AtomicUsize = AtomicUsize::new(0);

/// The game's error message lookup (+0x408e50, `AppServerRequestErrorMessage.cpp`: the code, 193
/// for "19-3"): the code and the callers logged.
unsafe extern "system" fn error_message(out: usize, code: u32) -> usize {
    unsafe extern "system" {
        fn RtlCaptureStackBackTrace(skip: u32, count: u32, frames: *mut usize, hash: *mut u32) -> u16;
    }
    let mut frames = [0usize; 12];
    let n = unsafe { RtlCaptureStackBackTrace(0, 12, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
    let base = crate::GAME_BASE.load(Ordering::Relaxed);
    let stack: Vec<String> = frames[..n].iter().map(|f| format!("{:#x}", f.wrapping_sub(base) + 0x1_4000_0000)).collect();
    log!("gcb trace: error message {code} ({}-{}) from {}", code / 10, code % 10, stack.join(" "));
    let real: unsafe extern "system" fn(usize, u32) -> usize = unsafe { std::mem::transmute(ERROR_MESSAGE.load(Ordering::Relaxed)) };
    unsafe { real(out, code) }
}

fn game_stack() -> String {
    unsafe extern "system" {
        fn RtlCaptureStackBackTrace(skip: u32, count: u32, frames: *mut usize, hash: *mut u32) -> u16;
    }
    let mut frames = [0usize; 10];
    let n = unsafe { RtlCaptureStackBackTrace(1, 10, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
    let base = crate::GAME_BASE.load(Ordering::Relaxed);
    frames[..n].iter().map(|f| format!("{:#x}", f.wrapping_sub(base) + 0x1_4000_0000)).collect::<Vec<_>>().join(" ")
}

/// The game's error raise (+0x515160, the error id): written again here, the id and the callers
/// logged (its body: the error manager +0x5117f0, then +0x2936a0(manager->0x38, id)).
unsafe extern "system" fn raise_error(id: u32) {
    log!("gcb trace: error {id:#x} raised from {}", game_stack());
    let base = crate::GAME_BASE.load(Ordering::Relaxed);
    let manager: unsafe extern "system" fn() -> usize = unsafe { std::mem::transmute(base + 0x5117f0) };
    let raise: unsafe extern "system" fn(usize, u32) = unsafe { std::mem::transmute(base + 0x2936a0) };
    unsafe { raise(*((manager() + 0x38) as *const usize), id) }
}

static SHOP_DATA: AtomicUsize = AtomicUsize::new(0);

/// +0x5108c0 (cfg, out): the data the requests need (a string at cfg+0x20 not empty): logged.
unsafe extern "system" fn shop_data(cfg: usize, out: usize) -> u8 {
    let text = unsafe { std::ffi::CStr::from_ptr(*((cfg + 0x20) as *const *const i8)) }.to_string_lossy().into_owned();
    let real: unsafe extern "system" fn(usize, usize) -> u8 = unsafe { std::mem::transmute(SHOP_DATA.load(Ordering::Relaxed)) };
    let r = unsafe { real(cfg, out) };
    log!("gcb trace: data {cfg:#x} '{text}' -> {r} from {}", game_stack());
    r
}

static RAISE: AtomicUsize = AtomicUsize::new(0);

/// +0x2936a0 (manager, id): every error raised, logged.
unsafe extern "system" fn raise(manager: usize, id: u32) {
    log!("gcb trace: error manager raise {id:#x} from {}", game_stack());
    let real: unsafe extern "system" fn(usize, u32) = unsafe { std::mem::transmute(RAISE.load(Ordering::Relaxed)) };
    unsafe { real(manager, id) }
}

static CREATE_FACTORY: AtomicUsize = AtomicUsize::new(0);
static CREATE_SWAP_CHAIN: AtomicUsize = AtomicUsize::new(0);

/// IDXGIFactory::CreateSwapChain (slot 10): each swap chain's window and vtable logged.
unsafe extern "system" fn create_swap_chain(factory: usize, device: usize, desc: *const u8, out: *mut usize) -> i32 {
    let real: unsafe extern "system" fn(usize, usize, *const u8, *mut usize) -> i32 = unsafe { std::mem::transmute(CREATE_SWAP_CHAIN.load(Ordering::Relaxed)) };
    let r = unsafe { real(factory, device, desc, out) };
    let swap = if out.is_null() { 0 } else { unsafe { *out } };
    let vt = if swap == 0 { 0 } else { unsafe { *(swap as *const usize) } };
    let window = unsafe { *(desc.add(0x30) as *const usize) };
    let effect = unsafe { *(desc.add(0x3c) as *const u32) };
    log!("gcb trace: CreateSwapChain window {window:#x} effect {effect} -> {r:#x} swap {swap:#x} vtable {vt:#x} present {:#x}", if vt == 0 { 0 } else { unsafe { *((vt + 8 * 8) as *const usize) } });
    r
}

unsafe extern "system" fn create_dxgi_factory(iid: usize, out: *mut usize) -> i32 {
    let real: unsafe extern "system" fn(usize, *mut usize) -> i32 = unsafe { std::mem::transmute(CREATE_FACTORY.load(Ordering::Relaxed)) };
    let r = unsafe { real(iid, out) };
    if r >= 0 && !out.is_null() && CREATE_SWAP_CHAIN.load(Ordering::Relaxed) == 0 {
        let vt = unsafe { *(*out as *const *mut usize) };
        let slot = unsafe { vt.add(10) };
        let mut old = 0;
        unsafe {
            windows_sys::Win32::System::Memory::VirtualProtect(slot.cast(), 8, windows_sys::Win32::System::Memory::PAGE_READWRITE, &mut old);
            CREATE_SWAP_CHAIN.store(*slot, Ordering::Relaxed);
            *slot = create_swap_chain as *const () as usize;
            windows_sys::Win32::System::Memory::VirtualProtect(slot.cast(), 8, old, &mut old);
        }
    }
    r
}

pub(crate) fn init(base: usize) {
    match unsafe { iat::hook_module(base, "dxgi.dll", "CreateDXGIFactory", create_dxgi_factory as *const () as usize) } {
        Some(o) => CREATE_FACTORY.store(o, Ordering::Relaxed),
        None => log!("gcb trace: CreateDXGIFactory not hooked"),
    }
    match unsafe { wal_payload_common::patches::detour(base + 0x2936a0, b"\x48\x89\x5c\x24\x08\x57\x48\x83\xec\x20\x8b\xda\x48\x8b\xf9", raise as *const () as usize) } {
        Some(t) => RAISE.store(t, Ordering::Relaxed),
        None => log!("gcb trace: error manager raise not hooked"),
    }
    match unsafe { wal_payload_common::patches::detour(base + 0x5108c0, b"\x48\x83\xec\x28\x48\x8b\x41\x20\x4c\x8b\xc2\x80\x38\x00", shop_data as *const () as usize) } {
        Some(t) => SHOP_DATA.store(t, Ordering::Relaxed),
        None => log!("gcb trace: data check not hooked"),
    }
    if unsafe { wal_payload_common::patches::detour(base + 0x515160, b"\x40\x53\x48\x83\xec\x20\x8b\xd9\xe8\x83\xc6\xff\xff\x8b\xd3", raise_error as *const () as usize) }.is_none() {
        log!("gcb trace: error raise not hooked");
    }
    match unsafe { wal_payload_common::patches::detour(base + 0x408e50, b"\x48\x8b\xc4\x48\x89\x58\x08\x48\x89\x78\x18\x89\x50\x10", error_message as *const () as usize) } {
        Some(t) => ERROR_MESSAGE.store(t, Ordering::Relaxed),
        None => log!("gcb trace: error message lookup not hooked"),
    }
    for (ordinal, slot, f) in [(19, &SEND, send as *const () as usize), (16, &RECV, recv as *const () as usize)] {
        match unsafe { iat::hook_ordinal(base, "ws2_32.dll", ordinal, f) } {
            Some(o) => slot.store(o, Ordering::Relaxed),
            None => log!("gcb trace: ws2_32 #{ordinal} not hooked"),
        }
    }
    for dll in ["bnAS6DB.dll", "libUIMT.dll", "nbamsavdat.dll"] {
        for (name, slot, wrap) in TRACED {
            if let Some(orig) = unsafe { iat::hook_module(base, dll, name, *wrap as usize) } {
                slot.store(orig, Ordering::Relaxed);
            }
        }
    }
    match unsafe { iat::hook_module(base, "kernel32.dll", "GetProcAddress", get_proc_address as *const () as usize) } {
        Some(o) => GET_PROC_ADDRESS.store(o, Ordering::Relaxed),
        None => log!("gcb trace: GetProcAddress not hooked"),
    }
    log!("gcb trace: on");
}
