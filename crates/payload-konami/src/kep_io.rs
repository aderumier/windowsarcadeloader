//! Monster Retsuden Oreca Battle's and Otoca D'or's P4IO board (arkkep.dll's I/O library;
//! Otoca's its p4io.dll), as Dance Dance Revolution's (`ddr.rs`): found with SetupAPI (its class {8B7250A5-4F61-46C9-843A-E66806476A20},
//! the ANSI functions here), opened as `<interface>\p4io`; its version (`DeviceIoControl`
//! 0x22200c) and inputs (0x222004, 16 bytes); `AA <cmd> <seq> <len> <data>` commands written in
//! 65 bytes, each answered `AA <cmd> <seq> <len> <data>`:
//!
//! - `01` the board's type and version (0x2c bytes, checked: `AA 01 33 2C`)
//! - `40` its ids (9 bytes), `41` the security plug (a status byte, 32 bytes: zeros pass the
//!   game's check, which compares them with the 8 zero bytes it starts with)
//! - `12`, `13`, `18` (lamps: the two buttons' lamps), `1C` (mute / watchdog), `50` (the camera's
//!   lighting): nothing to answer.
//!
//! Inputs (16 bytes, 1: pressed): byte 0 bit 2 the left button, byte 1 bit 2 the right one;
//! the lever: byte 0 bit 0 up, bit 1 right, byte 1 bit 0 down, bit 1 left (the test menu's input
//! check); byte 3 bit 0 coin, bit 1 service, bit 4 test; bytes 12-13 the coin counter
//! (big-endian), which arkkep counts credits from.
//!
//! Native inputs for `native_map`: `test service coin left right lever_up lever_down
//! lever_left lever_right`.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{iat, log, serial};

const P4IO_PORT: &str = "P4IO\\p4io";

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Coin,
    /// A bit of the input report's first 4 bytes (as a little-endian word).
    Bit(u8),
}

const NATIVES: &[(&str, Native)] = &[
    ("test", Native::Bit(28)),
    ("service", Native::Bit(25)),
    ("coin", Native::Coin),
    ("left", Native::Bit(2)),
    ("right", Native::Bit(10)),
    ("lever_up", Native::Bit(0)),
    ("lever_right", Native::Bit(1)),
    ("lever_down", Native::Bit(8)),
    ("lever_left", Native::Bit(9)),
];

const DEFAULT_MAP: &[(&str, &str)] = &[
    ("test", "test"),
    ("service", "service"),
    ("coin", "coin"),
    ("b1", "left"),
    ("b2", "right"),
    ("up", "lever_up"),
    ("down", "lever_down"),
    ("left", "lever_left"),
    ("right", "lever_right"),
];

struct Board {
    map: ButtonMap<Native>,
    coin_held: bool,
    coins: u16,
}

static BOARD: Mutex<Option<Board>> = Mutex::new(None);

/// The 16-byte input report.
fn report() -> [u8; 16] {
    let mut guard = BOARD.lock().unwrap();
    let board = guard.get_or_insert_with(|| Board { map: ButtonMap::new(NATIVES, DEFAULT_MAP), coin_held: false, coins: 0 });
    let mut stick = wal_payload_common::input(0);
    // (the card binder open: the game gets no buttons)
    if crate::kep_binder::open() {
        stick = Default::default();
    }
    let mut word = 0u32;
    let mut coin = false;
    board.map.for_each_pressed(&stick, |n| match n {
        Native::Coin => coin = true,
        Native::Bit(b) => word |= 1 << b,
    });
    if coin {
        word |= 1 << 24;
        if !board.coin_held {
            board.coins = board.coins.wrapping_add(1);
        }
    }
    board.coin_held = coin;
    let mut r = [0u8; 16];
    r[..4].copy_from_slice(&word.to_le_bytes());
    r[12..14].copy_from_slice(&board.coins.to_be_bytes());
    r
}

/// A command packet's answer.
fn p4io(packet: &[u8]) -> Vec<u8> {
    let Some(at) = packet.iter().position(|&b| b == 0xaa) else { return Vec::new() };
    let packet = &packet[at..];
    if packet.len() < 4 {
        return Vec::new();
    }
    let (cmd, seq) = (packet[1], packet[2]);
    let body: Vec<u8> = match cmd {
        // type, version, product, date, time
        0x01 => {
            let mut b = vec![0u8; 0x2c];
            b[..3].copy_from_slice(b"KEP");
            b[5..8].copy_from_slice(&[1, 0, 0]);
            b[8..12].copy_from_slice(b"prod");
            b[0x0c..0x16].copy_from_slice(b"2020-07-30");
            b[0x1c..0x24].copy_from_slice(b"10:00:00");
            b
        }
        0x40 => vec![0; 9],
        0x41 => vec![0; 33],
        _ => Vec::new(),
    };
    let mut out = vec![0u8; 64];
    out[..4].copy_from_slice(&[0xaa, cmd, seq, body.len() as u8]);
    out[4..4 + body.len()].copy_from_slice(&body);
    out
}

static ORIG_IOCTL: AtomicUsize = AtomicUsize::new(0);

/// `DeviceIoControl`: the P4IO's inputs (function 0x801, 16 bytes) and version (0x803).
unsafe extern "system" fn device_io_control(h: *mut c_void, code: u32, inb: *const c_void, inn: u32, out: *mut c_void, outn: u32, ret: *mut u32, ov: *mut c_void) -> i32 {
    if serial::port_of(h).as_deref() == Some(P4IO_PORT) {
        let n: u32 = match (code >> 16, (code >> 2) & 0x3fff) {
            (0x22, 0x801) if !out.is_null() && outn >= 16 => {
                std::thread::sleep(std::time::Duration::from_millis(2));
                let r = report();
                unsafe { std::ptr::copy_nonoverlapping(r.as_ptr(), out as *mut u8, 16) };
                16
            }
            (0x22, 0x803) if !out.is_null() && outn > 12 => {
                unsafe { std::ptr::copy_nonoverlapping(b"WAL p4io\0".as_ptr(), out as *mut u8, 9) };
                9
            }
            _ => 0,
        };
        if !ret.is_null() {
            unsafe { *ret = n };
        }
        return (n != 0) as i32;
    }
    let original: unsafe extern "system" fn(*mut c_void, u32, *const c_void, u32, *mut c_void, u32, *mut u32, *mut c_void) -> i32 =
        unsafe { std::mem::transmute(ORIG_IOCTL.load(Ordering::Relaxed)) };
    unsafe { original(h, code, inb, inn, out, outn, ret, ov) }
}

// ── SetupAPI (ANSI) ───────────────────────────────────────────────────────────────────────────

const P4IO_CLASS: [u32; 4] = [0x8b7250a5, 0x46c94f61, 0x68e63a84, 0x206a4706];
/// The fake device info set.
const DEVINFO: usize = 0x5e70_0002;

static ORIG_SETUPAPI: [AtomicUsize; 7] = [const { AtomicUsize::new(0) }; 7];

fn orig<F: Copy>(i: usize) -> F {
    let p = ORIG_SETUPAPI[i].load(Ordering::Relaxed);
    unsafe { std::mem::transmute_copy(&p) }
}

fn is_p4io(guid: *const u8) -> bool {
    if guid.is_null() {
        return false;
    }
    let g = unsafe { std::slice::from_raw_parts(guid, 16) };
    P4IO_CLASS.iter().enumerate().all(|(i, v)| g[i * 4..i * 4 + 4] == v.to_le_bytes())
}

unsafe extern "system" fn get_class_devs_a(guid: *const u8, enumerator: *const u8, hwnd: usize, flags: u32) -> usize {
    if is_p4io(guid) {
        log!("kep: SetupDiGetClassDevsA: the P4IO");
        unsafe { windows_sys::Win32::Foundation::SetLastError(0) };
        return DEVINFO;
    }
    unsafe { orig::<unsafe extern "system" fn(*const u8, *const u8, usize, u32) -> usize>(0)(guid, enumerator, hwnd, flags) }
}

unsafe extern "system" fn enum_device_info(set: usize, index: u32, data: *mut u8) -> i32 {
    if set == DEVINFO {
        if index != 0 {
            unsafe { windows_sys::Win32::Foundation::SetLastError(259) }; // ERROR_NO_MORE_ITEMS
            return 0;
        }
        return 1;
    }
    unsafe { orig::<unsafe extern "system" fn(usize, u32, *mut u8) -> i32>(1)(set, index, data) }
}

unsafe extern "system" fn enum_interfaces(set: usize, dev: usize, guid: *const u8, index: u32, data: *mut u8) -> i32 {
    if set == DEVINFO {
        if index != 0 {
            unsafe { windows_sys::Win32::Foundation::SetLastError(259) };
            return 0;
        }
        return 1;
    }
    unsafe { orig::<unsafe extern "system" fn(usize, usize, *const u8, u32, *mut u8) -> i32>(2)(set, dev, guid, index, data) }
}

/// `SetupDiGetDeviceInterfaceDetailA`: `cbSize`, then the device path.
unsafe extern "system" fn interface_detail_a(set: usize, data: *const u8, detail: *mut u8, size: u32, required: *mut u32, devinfo: *mut u8) -> i32 {
    if set == DEVINFO {
        let path = b"\\\\.\\P4IO\0";
        let needed = 4 + path.len();
        unsafe {
            if !required.is_null() {
                *required = needed as u32;
            }
            if detail.is_null() || (size as usize) < needed {
                windows_sys::Win32::Foundation::SetLastError(122); // ERROR_INSUFFICIENT_BUFFER
                return 0;
            }
            std::ptr::copy_nonoverlapping(path.as_ptr(), detail.add(4), path.len());
        }
        return 1;
    }
    unsafe { orig::<unsafe extern "system" fn(usize, *const u8, *mut u8, u32, *mut u32, *mut u8) -> i32>(3)(set, data, detail, size, required, devinfo) }
}

/// `SetupDiGetDeviceRegistryPropertyA`: an empty value.
unsafe extern "system" fn registry_property_a(set: usize, dev: *mut u8, property: u32, kind: *mut u32, buf: *mut u8, size: u32, required: *mut u32) -> i32 {
    if set == DEVINFO {
        let value: &[u8] = if property == 1 { b"USB\\VID_1CCF&PID_8008\0" } else { b"P4IO\0" };
        unsafe {
            if !required.is_null() {
                *required = value.len() as u32;
            }
            if buf.is_null() || (size as usize) < value.len() {
                windows_sys::Win32::Foundation::SetLastError(122);
                return 0;
            }
            if !kind.is_null() {
                *kind = 1; // REG_SZ
            }
            std::ptr::copy_nonoverlapping(value.as_ptr(), buf, value.len());
        }
        return 1;
    }
    unsafe { orig::<unsafe extern "system" fn(usize, *mut u8, u32, *mut u32, *mut u8, u32, *mut u32) -> i32>(4)(set, dev, property, kind, buf, size, required) }
}

/// `SetupDiGetDeviceInstanceIdA`: the board's device id.
unsafe extern "system" fn instance_id_a(set: usize, dev: *mut u8, buf: *mut u8, size: u32, required: *mut u32) -> i32 {
    if set == DEVINFO {
        let value = b"USB\\VID_1CCF&PID_8008\\0\0";
        unsafe {
            if !required.is_null() {
                *required = value.len() as u32;
            }
            if buf.is_null() || (size as usize) < value.len() {
                windows_sys::Win32::Foundation::SetLastError(122);
                return 0;
            }
            std::ptr::copy_nonoverlapping(value.as_ptr(), buf, value.len());
        }
        return 1;
    }
    unsafe { orig::<unsafe extern "system" fn(usize, *mut u8, *mut u8, u32, *mut u32) -> i32>(5)(set, dev, buf, size, required) }
}

unsafe extern "system" fn destroy_info_list(set: usize) -> i32 {
    if set == DEVINFO {
        return 1;
    }
    unsafe { orig::<unsafe extern "system" fn(usize) -> i32>(6)(set) }
}

/// The board's hooks on arkkep.dll's imports.
pub fn init(ark: usize) {
    serial::install_in(P4IO_PORT, p4io, &[ark]);
    let hooks: [(&str, usize); 7] = [
        ("SetupDiGetClassDevsA", get_class_devs_a as *const () as usize),
        ("SetupDiEnumDeviceInfo", enum_device_info as *const () as usize),
        ("SetupDiEnumDeviceInterfaces", enum_interfaces as *const () as usize),
        ("SetupDiGetDeviceInterfaceDetailA", interface_detail_a as *const () as usize),
        ("SetupDiGetDeviceRegistryPropertyA", registry_property_a as *const () as usize),
        ("SetupDiGetDeviceInstanceIdA", instance_id_a as *const () as usize),
        ("SetupDiDestroyDeviceInfoList", destroy_info_list as *const () as usize),
    ];
    for (i, (name, f)) in hooks.into_iter().enumerate() {
        match unsafe { iat::hook_module(ark, "setupapi.dll", name, f) } {
            Some(o) => ORIG_SETUPAPI[i].store(o, Ordering::Relaxed),
            None => log!("kep: {name} not imported"),
        }
    }
    match unsafe { iat::hook_module(ark, "kernel32.dll", "DeviceIoControl", device_io_control as *const () as usize) } {
        Some(o) => ORIG_IOCTL.store(o, Ordering::Relaxed),
        None => log!("kep: DeviceIoControl not imported"),
    }
}
