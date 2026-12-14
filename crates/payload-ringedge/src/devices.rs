//! The RingEdge kernel drivers amLib talks to, emulated with IAT hooks on the game executable
//! (`CreateFileA/W`, `DeviceIoControl`, `CloseHandle`, the SetupDi device enumeration):
//!
//! * `\\.\mxsram` (amSram, amBackup: the battery-backed SRAM): the real file `SRAM.bin` of the
//!   save folder, read and written by the game itself; `DeviceIoControl` gives the driver
//!   version (`0x9C406000`) and the size (`IOCTL_DISK_GET_DRIVE_GEOMETRY`, 2 MB).
//! * The SMBus driver (amEeprom, amDipsw, amHm), found by its device interface class
//!   `5c49e1fe-3fec-4b8d-a4b5-76be7025d842`: version (`0x9C406008`), I2C block transfers
//!   (`0x9C40200C`: `{u8 status, u8 protocol (9 read, 8 write), u16 address, u16 register, u8
//!   length, u8 data[32]}`) and byte transfers (`0x9C402004`). The EEPROM (address 0x57) is
//!   `E2PROM.bin` of the save folder; other devices read as zero, but the PCA9535 I/O
//!   expander's push switches (TEST, SERVICE: [`smbus_byte`]) and DIP switches
//!   ([`dip_switches`]).
//! * `\\.\columba` (amPlatform): physical memory reads (`0x9C406104`: `{u64 address, u32 1,
//!   u32 size}`, the bytes back) of the BIOS area, where amPlatform finds the SMBIOS tables
//!   (legacy `_DMI_` entry point) and reads the BIOS version and date, the system manufacturer
//!   (`NEC`: RingEdge, `Supermicro`: RingWide) and the platform id (third OEM string: `AAL`
//!   RingEdge, `AAM` RingWide (`WAL_RINGEDGE_PLATFORM`);
//!   with `WAL_RINGEDGE_BOARD=ringedge2` a fifth one, `AAL2`: RingEdge 2).
//!   A small SMBIOS image is served at 0xF0000.
//! * `\\.\mxsuperio` (amHm: hardware monitor): a Winbond-like Super I/O chip ([`superio`]),
//!   other calls logged.
//! * `\\.\mxjvs` (amJvs' driver mode): a serial port of the JVS board (configured with the comm
//!   calls), each packet exchanged with `DeviceIoControl` `0x9C402000` (packet in, reply out).
//!
//! The EEPROM's static record (amLib's system data record 0, written by the system at install,
//! zero in a new `E2PROM.bin`) is written with `WAL_RINGEDGE_REGION` ([`write_static_record`]),
//! the SRAM's credit settings record (record 7, made by the system menu) with
//! `WAL_RINGEDGE_CREDIT_RECORD=1` ([`write_credit_record`]), the game's own settings (its test
//! menu's, in the EEPROM) with `WAL_RINGEDGE_GAME_SETTINGS` ([`write_game_settings`]).
//!
//! Save folder: `WAL_RINGEDGE_SAVE` (default `sv`, relative to the game directory).
//!
//! The cabinet's user profile folder `C:\Documents and Settings\AppUser\` (Medal no Gunman
//! keeps its boot state there: `gunman_initialize.txt`, `gunman_lamp_sate.txt`...; without it
//! every boot ends on "Error Information" and hands over to the test menu) is the save folder's
//! `AppUser`, the files staying with the dump.

use std::ffi::c_void;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::{iat, log, serial};

type P = *mut c_void;

const SRAM_SIZE: u64 = 2 * 1024 * 1024;
const EEPROM_SIZE: usize = 8192;
const EEPROM_ADDRESS: u16 = 0x57;
const SMBUS_GUID_DATA1: u32 = 0x5c49e1fe;

/// Fake handles: odd values, never real handles.
const H_SMBUS: usize = 0x5245_0001;
const H_SUPERIO: usize = 0x5245_0005;
const H_COLUMBA: usize = 0x5245_0009;
/// Fake device information set of the SetupDi enumeration.
const H_DEVINFO: usize = 0x5245_1001;

/// Path given for the SMBus device interface.
const SMBUS_PATH: &str = "\\\\.\\mxsmbus";

/// The real handle of `\\.\mxsram` (the SRAM file).
static SRAM_HANDLE: AtomicUsize = AtomicUsize::new(0);
static EEPROM: Mutex<Option<std::fs::File>> = Mutex::new(None);
/// The EEPROM's credit record reads FREE PLAY ([`free_play_record`]).
static FREE_PLAY_RECORD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `WAL_RINGEDGE_BOARD=ringedge2`: a RingEdge 2 board.
fn ringedge2() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("WAL_RINGEDGE_BOARD").is_ok_and(|b| b == "ringedge2"))
}

/// The save folder, absolute (the game changes its current directory).
pub(crate) fn save_dir() -> String {
    static DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::var("WAL_RINGEDGE_SAVE").unwrap_or_else(|_| "sv".into());
        match std::env::current_dir() {
            Ok(cwd) if std::path::Path::new(&dir).is_relative() => cwd.join(dir).to_string_lossy().into_owned(),
            _ => dir,
        }
    })
    .clone()
}

fn is_fake(h: P) -> bool {
    matches!(h as usize, H_SMBUS | H_SUPERIO | H_COLUMBA)
}

// Original functions, by hook index.
const CREATE_A: usize = 0;
const CREATE_W: usize = 1;
const IOCTL: usize = 2;
const CLOSE: usize = 3;
const CLASS_DEVS: usize = 4;
const ENUM_IF: usize = 5;
const IF_DETAIL: usize = 6;
const DESTROY: usize = 7;
const ENUM_INFO: usize = 8;
const DEVICE_ID: usize = 9;
const FIND_FIRST: usize = 10;
const ATTRIBUTES: usize = 11;
const DELETE: usize = 12;
const LIST_DETAIL: usize = 13;
const MAKE_DIRS: usize = 14;
static ORIG: [AtomicUsize; 15] = [const { AtomicUsize::new(0) }; 15];

fn orig<F: Copy>(idx: usize) -> F {
    let p = ORIG[idx].load(Ordering::Relaxed);
    unsafe { std::mem::transmute_copy(&p) }
}

pub(crate) fn init() {
    // read now: an environment lookup inside a hook sets the thread's last error
    let _ = ringedge2();
    let _ = dip_switches();
    let dir = save_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::create_dir_all(format!("{dir}/AppUser"));
    // the SRAM file: created at its full size, the game formats it
    let sram = format!("{dir}/SRAM.bin");
    if let Ok(f) = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&sram) {
        if f.metadata().map(|m| m.len()).unwrap_or(0) < SRAM_SIZE {
            let _ = f.set_len(SRAM_SIZE);
        }
        write_credit_record(&f);
    }
    let eeprom = format!("{dir}/E2PROM.bin");
    match std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&eeprom) {
        Ok(f) => {
            if f.metadata().map(|m| m.len()).unwrap_or(0) < EEPROM_SIZE as u64 {
                let _ = f.set_len(EEPROM_SIZE as u64);
            }
            write_static_record(&f);
            write_game_settings(&f);
            // the common free play option through the system menu's credit settings
            if std::env::var("WAL_RINGEDGE_FREEPLAY_EEPROM").is_ok_and(|v| v.trim() == "1") && wal_payload_common::free_play("WAL_RINGEDGE_FREEPLAY") == Some(true) {
                FREE_PLAY_RECORD.store(true, std::sync::atomic::Ordering::Relaxed);
                write_free_play_record(&f);
            }
            *EEPROM.lock().unwrap() = Some(f);
        }
        Err(e) => log!("devices: cannot open {eeprom}: {e}"),
    }
    let hooks: [(&str, &str, usize); 15] = [
        ("kernel32.dll", "CreateFileA", create_file_a as *const () as usize),
        ("kernel32.dll", "CreateFileW", create_file_w as *const () as usize),
        ("kernel32.dll", "DeviceIoControl", device_io_control as *const () as usize),
        ("kernel32.dll", "CloseHandle", close_handle as *const () as usize),
        ("setupapi.dll", "SetupDiGetClassDevsA", get_class_devs as *const () as usize),
        ("setupapi.dll", "SetupDiEnumDeviceInterfaces", enum_interfaces as *const () as usize),
        ("setupapi.dll", "SetupDiGetDeviceInterfaceDetailA", interface_detail as *const () as usize),
        ("setupapi.dll", "SetupDiDestroyDeviceInfoList", destroy_info_list as *const () as usize),
        ("setupapi.dll", "SetupDiEnumDeviceInfo", enum_device_info as *const () as usize),
        ("setupapi.dll", "CM_Get_Device_ID_ExA", device_id as *const () as usize),
        ("kernel32.dll", "FindFirstFileA", find_first_file_a as *const () as usize),
        ("kernel32.dll", "GetFileAttributesA", get_file_attributes_a as *const () as usize),
        ("kernel32.dll", "DeleteFileA", delete_file_a as *const () as usize),
        ("setupapi.dll", "SetupDiGetDeviceInfoListDetailA", list_detail as *const () as usize),
        ("imagehlp.dll", "MakeSureDirectoryPathExists", make_sure_directory_path_exists as *const () as usize),
    ];
    for (i, (dll, name, f)) in hooks.into_iter().enumerate() {
        // the device enumeration's hooks: for the sound chip or the USB devices only
        if matches!(i, ENUM_INFO | DEVICE_ID | LIST_DETAIL) && sound_device_id().is_none() && usb_devices().is_none() {
            continue;
        }
        match unsafe { iat::hook(dll, name, f) } {
            Some(o) => ORIG[i].store(o, Ordering::Relaxed),
            // most games do not import it
            None if i == MAKE_DIRS => {}
            None => log!("devices: {dll}!{name} not imported"),
        }
    }
    if graphic_device().is_some() {
        match unsafe { iat::hook("user32.dll", "EnumDisplayDevicesA", enum_display_devices_a as *const () as usize) } {
            Some(o) => ENUM_DISPLAY_DEVICES.store(o, Ordering::Relaxed),
            None => log!("devices: user32.dll!EnumDisplayDevicesA not imported"),
        }
    }
    log!("devices: SRAM and EEPROM in {dir}");
    crate::pcp::init_ds_file(&dir);
}

// ── The graphics chip ───────────────────────────────────────────────────────────────────────

/// `WAL_RINGEDGE_GRAPHIC_DEVICE=<vendor>:<device>` (hex, HwInfo.ini's graphic-device): the PCI
/// id of the display adapters amPlatformGetGraphicInfo reads (EnumDisplayDevicesA's DeviceID,
/// `PCI\VEN_..&DEV_..`), and their name. Border Break Air Burst wants the RingEdge's GeForce
/// 9600 GS (`10de:0623`), else "Error 0905 Graphic Function Not Found".
fn graphic_device() -> Option<&'static (String, String)> {
    static ID: std::sync::OnceLock<Option<(String, String)>> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let v = std::env::var("WAL_RINGEDGE_GRAPHIC_DEVICE").ok()?;
        let (vendor, device) = v.trim().split_once(':')?;
        let (vendor, device) = (vendor.to_ascii_uppercase(), device.to_ascii_uppercase());
        let name = if vendor == "10DE" { "NVIDIA GeForce 9600 GS" } else { "Display adapter" };
        Some((format!("PCI\\VEN_{vendor}&DEV_{device}&SUBSYS_00000000&REV_A1"), name.to_string()))
    })
    .as_ref()
}

static ENUM_DISPLAY_DEVICES: AtomicUsize = AtomicUsize::new(0);

/// `EnumDisplayDevicesA`: the adapters (no device name asked) with the cabinet's chip id.
unsafe extern "system" fn enum_display_devices_a(device: *const u8, index: u32, info: *mut u8, flags: u32) -> i32 {
    let f: unsafe extern "system" fn(*const u8, u32, *mut u8, u32) -> i32 = unsafe { std::mem::transmute(ENUM_DISPLAY_DEVICES.load(Ordering::Relaxed)) };
    let ok = unsafe { f(device, index, info, flags) };
    if ok != 0 && device.is_null() && !info.is_null() {
        if let Some((id, name)) = graphic_device() {
            // DISPLAY_DEVICEA { cb, DeviceName[32], DeviceString[128], StateFlags, DeviceID[128], DeviceKey[128] }
            let put = |at: usize, text: &str| unsafe {
                let bytes = &text.as_bytes()[..text.len().min(127)];
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), info.add(at), bytes.len());
                *info.add(at + bytes.len()) = 0;
            };
            put(36, name);
            put(168, id);
        }
    }
    ok
}

/// Device name of a path opened by the game (`\\.\mxsram` -> `mxsram`), lower case.
fn device_name(path: &str) -> Option<String> {
    let name = path.strip_prefix("\\\\.\\")?;
    Some(name.to_ascii_lowercase())
}

/// The save folder's file for a path in the cabinet's `C:\Documents and Settings\AppUser\`.
fn app_user_file(path: &str) -> Option<Vec<u16>> {
    const PREFIX: &str = "c:\\documents and settings\\appuser\\";
    let path = path.replace('/', "\\");
    let head = path.get(..PREFIX.len())?;
    if !head.eq_ignore_ascii_case(PREFIX) {
        return None;
    }
    let file = format!("{}\\AppUser\\{}", save_dir(), &path[PREFIX.len()..]);
    // its folder as the game made it in the real profile (Border Break's billing writes
    // `temp\cacert.pem` after MakeSureDirectoryPathExists, which is not redirected)
    if let Some(parent) = std::path::Path::new(&file).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    Some(file.encode_utf16().chain([0]).collect())
}

/// The handle for a device path, `None` for other files.
fn open_device(path: &str, access: u32, share: u32) -> Option<P> {
    let name = device_name(path)?;
    let h = match name.as_str() {
        "mxsram" => {
            let file: Vec<u16> = format!("{}\\SRAM.bin", save_dir()).encode_utf16().chain([0]).collect();
            let create: unsafe extern "system" fn(*const u16, u32, u32, P, u32, u32, P) -> P = orig(CREATE_W);
            // OPEN_EXISTING (made by init), the game's access and sharing
            let h = unsafe { create(file.as_ptr(), access, share, std::ptr::null_mut(), 3, 0x80, std::ptr::null_mut()) };
            if h as isize != -1 {
                SRAM_HANDLE.store(h as usize, Ordering::Relaxed);
            }
            h
        }
        "mxsmbus" => H_SMBUS as P,
        "mxsuperio" => H_SUPERIO as P,
        "columba" => H_COLUMBA as P,
        _ => return None,
    };
    log!("devices: {path} opened ({:#x})", h as usize);
    Some(h)
}

unsafe extern "system" fn create_file_a(name: *const u8, a: u32, s: u32, sa: P, d: u32, f: u32, t: P) -> P {
    if !name.is_null() {
        let path = unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_string_lossy().into_owned();
        if let Some(h) = open_device(&path, a, s) {
            return h;
        }
        if let Some(file) = app_user_file(&path) {
            return unsafe { orig::<unsafe extern "system" fn(*const u16, u32, u32, P, u32, u32, P) -> P>(CREATE_W)(file.as_ptr(), a, s, sa, d, f, t) };
        }
        if let Some(file) = crate::pcp::ds_file_replacement(&path) {
            let file: Vec<u16> = file.to_string_lossy().encode_utf16().chain([0]).collect();
            return unsafe { orig::<unsafe extern "system" fn(*const u16, u32, u32, P, u32, u32, P) -> P>(CREATE_W)(file.as_ptr(), a, s, sa, d, f, t) };
        }
    }
    unsafe { orig::<unsafe extern "system" fn(*const u8, u32, u32, P, u32, u32, P) -> P>(CREATE_A)(name, a, s, sa, d, f, t) }
}

/// The save folder's path (ANSI) of a game path in the cabinet's user profile folder.
fn app_user_file_a(name: *const u8) -> Option<Vec<u8>> {
    if name.is_null() {
        return None;
    }
    let path = unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_string_lossy().into_owned();
    let file = app_user_file(&path)?;
    let mut bytes = String::from_utf16_lossy(&file[..file.len() - 1]).into_bytes();
    bytes.push(0);
    Some(bytes)
}

// the profile folder's lookups (the C runtime's stat is FindFirstFileA: Border Break's billing
// checks the files it wrote there), as its CreateFileA
unsafe extern "system" fn find_first_file_a(name: *const u8, data: P) -> P {
    let file = app_user_file_a(name);
    let name = file.as_ref().map_or(name, |f| f.as_ptr());
    unsafe { orig::<unsafe extern "system" fn(*const u8, P) -> P>(FIND_FIRST)(name, data) }
}

unsafe extern "system" fn get_file_attributes_a(name: *const u8) -> u32 {
    let file = app_user_file_a(name);
    let name = file.as_ref().map_or(name, |f| f.as_ptr());
    unsafe { orig::<unsafe extern "system" fn(*const u8) -> u32>(ATTRIBUTES)(name) }
}

/// `MakeSureDirectoryPathExists` (imagehlp): Border Break's billing makes
/// `C:\Documents and Settings\AppUser\temp\` for its `cacert.pem`. Native Windows 10/11's
/// `C:\Documents and Settings` is a locked link to `C:\Users`: no `AppUser` made there, the
/// billing never started ("Error 1000"; Wine makes it in the prefix). The save folder's instead.
unsafe extern "system" fn make_sure_directory_path_exists(path: *const u8) -> i32 {
    let dir = app_user_file_a(path);
    let path = dir.as_ref().map_or(path, |d| d.as_ptr());
    unsafe { orig::<unsafe extern "system" fn(*const u8) -> i32>(MAKE_DIRS)(path) }
}

unsafe extern "system" fn delete_file_a(name: *const u8) -> i32 {
    let file = app_user_file_a(name);
    let name = file.as_ref().map_or(name, |f| f.as_ptr());
    unsafe { orig::<unsafe extern "system" fn(*const u8) -> i32>(DELETE)(name) }
}

unsafe extern "system" fn create_file_w(name: *const u16, a: u32, s: u32, sa: P, d: u32, f: u32, t: P) -> P {
    if !name.is_null() {
        let mut len = 0;
        while unsafe { *name.add(len) } != 0 {
            len += 1;
        }
        let path = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name, len) });
        if let Some(h) = open_device(&path, a, s) {
            return h;
        }
        if let Some(file) = app_user_file(&path) {
            return unsafe { orig::<unsafe extern "system" fn(*const u16, u32, u32, P, u32, u32, P) -> P>(CREATE_W)(file.as_ptr(), a, s, sa, d, f, t) };
        }
        if let Some(file) = crate::pcp::ds_file_replacement(&path) {
            let file: Vec<u16> = file.to_string_lossy().encode_utf16().chain([0]).collect();
            return unsafe { orig::<unsafe extern "system" fn(*const u16, u32, u32, P, u32, u32, P) -> P>(CREATE_W)(file.as_ptr(), a, s, sa, d, f, t) };
        }
    }
    unsafe { orig::<unsafe extern "system" fn(*const u16, u32, u32, P, u32, u32, P) -> P>(CREATE_W)(name, a, s, sa, d, f, t) }
}

unsafe extern "system" fn close_handle(h: P) -> i32 {
    if is_fake(h) {
        return 1;
    }
    if h as usize == SRAM_HANDLE.load(Ordering::Relaxed) {
        SRAM_HANDLE.store(0, Ordering::Relaxed);
    }
    unsafe { orig::<unsafe extern "system" fn(P) -> i32>(CLOSE)(h) }
}

/// Number of unknown calls logged per device.
static UNKNOWN_LOGGED: AtomicUsize = AtomicUsize::new(0);

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
}

unsafe extern "system" fn device_io_control(
    h: P,
    code: u32,
    input: *const u8,
    in_size: u32,
    output: *mut u8,
    out_size: u32,
    returned: *mut u32,
    ov: P,
) -> i32 {
    let sram = h as usize != 0 && h as usize == SRAM_HANDLE.load(Ordering::Relaxed);
    // \\.\mxjvs: the JVS board of the serial emulation, one packet per call
    if code == 0x9C40_2000 && !input.is_null() && !output.is_null() {
        let packet = unsafe { std::slice::from_raw_parts(input, in_size as usize) };
        if let Some(reply) = serial::transact(h, packet) {
            let n = reply.len().min(out_size as usize);
            unsafe { std::ptr::copy_nonoverlapping(reply.as_ptr(), output, n) };
            return unsafe { complete(returned, ov, n) };
        }
    }
    if !sram && !is_fake(h) {
        let f: unsafe extern "system" fn(P, u32, *const u8, u32, *mut u8, u32, *mut u32, P) -> i32 = orig(IOCTL);
        return unsafe { f(h, code, input, in_size, output, out_size, returned, ov) };
    }
    let req = if input.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(input, in_size as usize) } };
    let out = if output.is_null() { &mut [][..] } else { unsafe { std::slice::from_raw_parts_mut(output, out_size as usize) } };
    let reply: Option<usize> = match (h as usize, code) {
        // driver versions: 1.x
        (_, 0x9C40_6000 | 0x9C40_6008) if out.len() >= 4 => {
            out[..4].copy_from_slice(&0x0001_0001u32.to_le_bytes());
            Some(4)
        }
        // access unit (RingEdge 2's amSram): 4 bytes, its backup records are 4-byte aligned
        (_, 0x9C40_6004) if sram && out.len() >= 4 => {
            let unit: u32 = if ringedge2() { 4 } else { 512 };
            out[..4].copy_from_slice(&unit.to_le_bytes());
            Some(4)
        }
        // IOCTL_DISK_GET_DRIVE_GEOMETRY: 4096 sectors of 512 bytes
        (_, 0x0007_0000) if sram && out.len() >= 24 => {
            out[..24].fill(0);
            out[0..8].copy_from_slice(&1u64.to_le_bytes()); // cylinders
            out[8..12].copy_from_slice(&12u32.to_le_bytes()); // FixedMedia
            out[12..16].copy_from_slice(&1u32.to_le_bytes()); // tracks per cylinder
            out[16..20].copy_from_slice(&((SRAM_SIZE / 512) as u32).to_le_bytes());
            out[20..24].copy_from_slice(&512u32.to_le_bytes());
            Some(24)
        }
        (H_SMBUS, 0x9C40_200C) if req.len() >= 7 && out.len() >= 7 => Some(smbus_block(req, out)),
        (H_SMBUS, 0x9C40_2004) if req.len() >= 7 && out.len() >= 7 => Some(smbus_byte(req, out)),
        (H_SUPERIO, 0x9C40_2004 | 0x9C40_200C) if req.len() >= 3 && out.len() >= req.len() => Some(superio(code, req, out)),
        (H_SUPERIO, 0x9C40_A010) if req.len() >= 3 => {
            superio_write(req);
            Some(0)
        }
        (H_COLUMBA, 0x9C40_6104) if req.len() >= 16 => {
            let address = u64::from_le_bytes(req[0..8].try_into().unwrap());
            let size = (u32::from_le_bytes(req[12..16].try_into().unwrap()) as usize).min(out.len());
            read_bios(address, &mut out[..size]);
            Some(size)
        }
        _ => None,
    };
    let Some(n) = reply else {
        if UNKNOWN_LOGGED.fetch_add(1, Ordering::Relaxed) < 200 {
            log!("devices: {:#x} ioctl {code:#x} in [{}] out {out_size} not emulated", h as usize, hex(req));
        }
        unsafe { windows_sys::Win32::Foundation::SetLastError(1) }; // ERROR_INVALID_FUNCTION
        return 0;
    };
    unsafe { complete(returned, ov, n) }
}

/// Success with `n` bytes; overlapped calls (amDipsw, amJvs) complete at once.
unsafe fn complete(returned: *mut u32, ov: P, n: usize) -> i32 {
    if !returned.is_null() {
        unsafe { *returned = n as u32 };
    }
    if !ov.is_null() {
        let o = ov as *mut windows_sys::Win32::System::IO::OVERLAPPED;
        unsafe {
            (*o).Internal = 0;
            (*o).InternalHigh = n;
            if !(*o).hEvent.is_null() {
                windows_sys::Win32::System::Threading::SetEvent((*o).hEvent);
            }
        }
    }
    1
}

/// SMBus traces: `WAL_RINGEDGE_SMBUS_TRACE=<n>` first transfers (default 0).
fn smbus_trace(what: &str, req: &[u8], out: &[u8]) {
    static LIMIT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let limit = *LIMIT.get_or_init(|| std::env::var("WAL_RINGEDGE_SMBUS_TRACE").ok().and_then(|v| v.parse().ok()).unwrap_or(0));
    if COUNT.fetch_add(1, Ordering::Relaxed) < limit {
        log!("smbus: {what} <- [{}] -> [{}]", hex(req), hex(out));
    }
}

/// I2C block transfer: `{status, protocol, address u16, register u16, length, data[32]}`.
fn smbus_block(req: &[u8], out: &mut [u8]) -> usize {
    let n = req.len().min(out.len());
    out[..n].copy_from_slice(&req[..n]);
    let protocol = req[1];
    let address = u16::from_le_bytes([req[2], req[3]]);
    let register = u16::from_le_bytes([req[4], req[5]]) as usize;
    let len = (req[6] as usize).min(32).min(n.saturating_sub(7));
    out[0] = 0; // success
    if address == EEPROM_ADDRESS {
        let mut guard = EEPROM.lock().unwrap();
        if let Some(f) = guard.as_mut() {
            let at = (register % EEPROM_SIZE) as u64;
            let _ = f.seek(SeekFrom::Start(at));
            match protocol {
                9 => {
                    let buf = &mut out[7..7 + len];
                    buf.fill(0xFF);
                    let _ = f.read(buf);
                    free_play_record(register, buf);
                }
                8 => {
                    let _ = f.write_all(&req[7..7 + len]);
                    let _ = f.flush();
                }
                _ => log!("smbus: EEPROM protocol {protocol:#x}"),
            }
        }
    } else if protocol == 9 {
        out[7..7 + len].fill(0);
    }
    smbus_trace("block", req, &out[..n]);
    n
}

/// `WAL_RINGEDGE_FREEPLAY_EEPROM=1` with the common free play option (`WAL_RINGEDGE_FREEPLAY`,
/// else `WAL_FREEPLAY`): the EEPROM's credit record (amSysData record 1 at 0x20, its copy at
/// 0x220, 32 bytes: CRC-32 of bytes 4-31, then the system menu's credit settings) with FREE
/// PLAY on (byte 0xa, amCredit's configuration copied at amCreditInit: its coin and credit
/// checks skipped), written at start (a new EEPROM: amLib's default settings, as maimai GreeN
/// writes them, with it) and read so ([`free_play_record`]: a later change in the system menu).
/// Off: the system menu's setting.
fn write_free_play_record(mut f: &std::fs::File) {
    let mut record = [0u8; 32];
    if f.seek(SeekFrom::Start(0x20)).and_then(|_| f.read_exact(&mut record)).is_err() || u32::from_le_bytes(record[..4].try_into().unwrap()) != crc32(&record[4..]) {
        record = [0; 32];
        record[8..24].copy_from_slice(&[0, 1, 0, 1, 1, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0]);
    }
    record[0xa] = 1;
    let crc = crc32(&record[4..]);
    record[..4].copy_from_slice(&crc.to_le_bytes());
    for at in [0x20, 0x220] {
        if f.seek(SeekFrom::Start(at)).and_then(|_| f.write_all(&record)).is_err() {
            log!("devices: cannot write the EEPROM's credit record");
            return;
        }
    }
    log!("devices: free play (the EEPROM's credit record)");
}

/// The credit record read with FREE PLAY on ([`write_free_play_record`]), its CRC made again.
fn free_play_record(register: usize, record: &mut [u8]) {
    if !FREE_PLAY_RECORD.load(std::sync::atomic::Ordering::Relaxed) || !matches!(register, 0x20 | 0x220) || record.len() != 32 {
        return;
    }
    if u32::from_le_bytes(record[..4].try_into().unwrap()) != crc32(&record[4..]) || record[0xa] == 1 {
        return;
    }
    record[0xa] = 1;
    let crc = crc32(&record[4..]);
    record[..4].copy_from_slice(&crc.to_le_bytes());
}

/// The PCA9535 I/O expander of the main board (amDipsw).
const PCA9535_ADDRESS: u8 = 0x20;
/// Its input port 1: the board's push switches, active low.
const PUSHSW_TEST: u8 = 0x04;
const PUSHSW_SERVICE: u8 = 0x08;

/// The main board's DIP switches, PCA9535 input port 0 (active low): `WAL_RINGEDGE_DIPSW`
/// (hex, the switches on as amDipsw returns them; default FF, all on). Games read their
/// monitor resolution there: all on, Virtua Tennis 4, Koihime Enbu and Under Night render
/// 1920x1080 (all off: 640x480, 640x480, 1280x720). Ge-Sen Love Plus Pengo! only accepts bits
/// 0x70 at 0x00, 0x10 or 0x40 ("ERROR 0910 Wrong Resolution Setting" otherwise).
/// The EEPROM's static record (amLibReadStaticInfo: record 0 at 0, its copy at 0x200, 32
/// bytes: CRC-32 of bytes 4-31, the region at 12, the serial number at 15). Without it amLib
/// takes a region of 0: Dream Raiders ANDs it with the keychip's region, error 0903 "wrong
/// region". `WAL_RINGEDGE_REGION=<hex>` writes it with that region, when it differs.
/// `WAL_RINGEDGE_BOARD_SERIAL`: the board's serial number in it (16 characters, default
/// `INVALID_SERIALNO`); Border Break Scramble's billing (alpbExInitialize) only starts with a
/// well formed one (`XXXX-XXX########`: upper case letters or digits, then 8 digits), else
/// "Error 21" at boot.
fn write_static_record(mut f: &std::fs::File) {
    let Some(region) = std::env::var("WAL_RINGEDGE_REGION").ok().and_then(|v| u8::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok()) else {
        return;
    };
    let mut serial = *b"INVALID_SERIALNO";
    if let Some(v) = std::env::var("WAL_RINGEDGE_BOARD_SERIAL").ok().filter(|v| v.trim().len() == 16) {
        serial.copy_from_slice(v.trim().as_bytes());
    }
    let mut record = [0u8; 32];
    if f.seek(SeekFrom::Start(0)).is_ok() && f.read_exact(&mut record).is_ok() && u32::from_le_bytes(record[..4].try_into().unwrap()) == crc32(&record[4..]) && record[12] == region && record[15..31] == serial {
        return;
    }
    let mut record = [0u8; 32];
    record[12] = region;
    record[15..31].copy_from_slice(&serial);
    let crc = crc32(&record[4..]);
    record[..4].copy_from_slice(&crc.to_le_bytes());
    for at in [0, 0x200] {
        if f.seek(SeekFrom::Start(at)).and_then(|_| f.write_all(&record)).is_err() {
            log!("devices: cannot write the EEPROM's static record");
            return;
        }
    }
    log!("devices: EEPROM static record written, region {region:02X}");
}

/// The SRAM's credit settings record (amSysData record 7 at 0, its copy at 0x1000, 512 bytes:
/// CRC-32 of bytes 4-511, then the settings), made by the system menu: a new `SRAM.bin` has
/// none. Dream Raiders reads it at boot and stops on error 0025 "main board malfunctioning"
/// without it (the error screen then spins: amCredit is not initialized yet).
/// `WAL_RINGEDGE_CREDIT_RECORD=1` writes an all-zero one (the game's defaults) when neither
/// copy is valid.
fn write_credit_record(mut f: &std::fs::File) {
    if std::env::var("WAL_RINGEDGE_CREDIT_RECORD").is_err() {
        return;
    }
    let mut record = [0u8; 512];
    for at in [0, 0x1000] {
        if f.seek(SeekFrom::Start(at)).is_ok() && f.read_exact(&mut record).is_ok() && u32::from_le_bytes(record[..4].try_into().unwrap()) == crc32(&record[4..]) {
            return;
        }
    }
    let mut record = [0u8; 512];
    let crc = crc32(&record[4..]);
    record[..4].copy_from_slice(&crc.to_le_bytes());
    for at in [0, 0x1000] {
        if f.seek(SeekFrom::Start(at)).and_then(|_| f.write_all(&record)).is_err() {
            log!("devices: cannot write the SRAM's credit record");
            return;
        }
    }
    log!("devices: SRAM credit record written");
}

/// The game's test menu settings in the EEPROM (Dream Raiders: a record at 0x1000, its copy
/// at 0x408 after it: CRC-32 of the next 0x404 bytes, the game id, then the settings, each
/// `u8 type, u8 name length (with its NUL), name, value` (type 0: i32)).
/// `WAL_RINGEDGE_GAME_SETTINGS=<name>=<value>,...` sets those integers at each boot (the cabinet
/// settings of the profile: a test menu change of them does not last), in a valid record only:
/// a new EEPROM gets the game's defaults on its first boot, the values on the next one.
fn write_game_settings(mut f: &std::fs::File) {
    const RECORDS: [u64; 2] = [0x1000, 0x1408];
    const LEN: usize = 0x408;
    let Ok(spec) = std::env::var("WAL_RINGEDGE_GAME_SETTINGS") else { return };
    let settings: Vec<(&str, i32)> = spec
        .split(',')
        .filter_map(|s| {
            let (name, value) = s.split_once('=')?;
            Some((name.trim(), value.trim().parse().ok()?))
        })
        .collect();
    let mut record = vec![0u8; LEN];
    let valid = |r: &[u8]| u32::from_le_bytes(r[..4].try_into().unwrap()) == crc32(&r[4..]);
    if !RECORDS.iter().any(|&at| f.seek(SeekFrom::Start(at)).is_ok() && f.read_exact(&mut record).is_ok() && valid(&record)) {
        log!("devices: no valid game settings record in the EEPROM (first boot?)");
        return;
    }
    let original = record.clone();
    for (name, value) in &settings {
        let mut key = vec![0u8, name.len() as u8 + 1];
        key.extend_from_slice(name.as_bytes());
        key.push(0);
        match record[8..].windows(key.len()).position(|w| w == key.as_slice()) {
            Some(i) if 8 + i + key.len() + 4 <= LEN => {
                let at = 8 + i + key.len();
                record[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            _ => log!("devices: game setting {name} not in the EEPROM record"),
        }
    }
    if record == original {
        return;
    }
    let crc = crc32(&record[4..]);
    record[..4].copy_from_slice(&crc.to_le_bytes());
    for at in RECORDS {
        if f.seek(SeekFrom::Start(at)).and_then(|_| f.write_all(&record)).is_err() {
            log!("devices: cannot write the EEPROM's game settings");
            return;
        }
    }
    log!("devices: game settings written: {spec}");
}

/// CRC-32 (IEEE), amBackup's record checksum.
fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, &b| (0..8).fold(crc ^ b as u32, |c, _| if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 }))
}

fn dip_switches() -> u8 {
    static VALUE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *VALUE.get_or_init(|| {
        std::env::var("WAL_RINGEDGE_DIPSW").ok().and_then(|v| u8::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok()).unwrap_or(0xFF)
    })
}

/// Byte transfer (`0x9C402004`): `{status, protocol (5 read, 4 write), address, register, 0,
/// data}`. The PCA9535's input port 1 has the main board's TEST and SERVICE push switches (the
/// test menu reads them; the game reads the JVS board's), from any player's test / service.
/// Other reads are zero (input port 0: the DIP switches).
fn smbus_byte(req: &[u8], out: &mut [u8]) -> usize {
    let n = req.len().min(out.len());
    out[..n].copy_from_slice(&req[..n]);
    out[0] = 0;
    if req[1] == 5 && req[2] == PCA9535_ADDRESS && req[3] == 1 && n > 5 {
        let pressed = (0..wal_protocol::MAX_PLAYERS).fold(0, |a, p| a | wal_payload_common::input(p).buttons);
        let mut port = 0xFF;
        if pressed & wal_protocol::button::TEST != 0 {
            port &= !PUSHSW_TEST;
        }
        if pressed & wal_protocol::button::SERVICE != 0 {
            port &= !PUSHSW_SERVICE;
        }
        out[5] = port;
    } else if req[1] == 5 && req[2] == PCA9535_ADDRESS && req[3] == 0 && n > 5 {
        // the DIP switches, active low
        out[5] = !dip_switches();
    }
    smbus_trace("byte", req, &out[..n]);
    n
}

// ── mxsuperio: the hardware monitor's Super I/O chip ─────────────────────────────────────

/// The hardware monitor registers of the 2 chips, written by amHm (`0x9C40A010`).
static MONITOR: Mutex<[[u8; 256]; 2]> = Mutex::new(monitor_defaults());
/// Bank 5 of the chips' registers 0x50..0x5F (the bank selected in register 0x4E).
static MONITOR_BANK5: Mutex<[[u8; 16]; 2]> = Mutex::new([[0, 0xBB, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]; 2]);

/// The battery's voltage register (16 mV steps): 0xBB, 3.0 V. Border Break Scramble's billing
/// stops on a battery under 1.5 V (alpb CheckBattery, amHmReadVoltageInternal reading bank 5
/// register 0x51, or 0x24 on the other chip).
const VBAT: u8 = 0xBB;

const fn monitor_defaults() -> [[u8; 256]; 2] {
    let mut r = [[0u8; 256]; 2];
    r[0][0x48] = 0x2D;
    r[1][0x48] = 0x2D;
    r[0][0x24] = VBAT;
    r[1][0x24] = VBAT;
    r
}

/// `0x9C402004` `{chip, 0x0B, register, data}`: configuration registers, the chip id
/// (0x20:0x21 = 0xA020, a Winbond hardware monitor: amHm accepts 0xA020 and 0xA230);
/// `0x9C40200C` `{chip, register, data}`: the hardware monitor registers ([`MONITOR`]: 0x48
/// is the monitor's address, 0x10..0x6F), written with `0x9C40A010`. Transformers: Human
/// Alliance does not start without a hardware monitor (amHmInit).
fn superio(code: u32, req: &[u8], out: &mut [u8]) -> usize {
    let n = req.len();
    out[..n].copy_from_slice(req);
    let (reg, data) = if code == 0x9C40_2004 { (req[2], 3) } else { (req[1], 2) };
    let value = match (code, reg) {
        (0x9C40_2004, 0x20) => 0xA0,
        (0x9C40_2004, 0x21) => 0x20,
        (0x9C40_200C, _) => {
            let chip = req[0] as usize & 1;
            let regs = MONITOR.lock().unwrap();
            if regs[chip][0x4E] & 7 == 5 && (0x50..0x60).contains(&reg) {
                MONITOR_BANK5.lock().unwrap()[chip][reg as usize - 0x50]
            } else {
                regs[chip][reg as usize]
            }
        }
        _ => 0,
    };
    if data < n {
        out[data] = value;
    }
    smbus_trace("superio", req, &out[..n]);
    n
}

/// `0x9C40A010` `{chip, register, data}`: a hardware monitor register write.
fn superio_write(req: &[u8]) {
    let chip = req[0] as usize & 1;
    let mut regs = MONITOR.lock().unwrap();
    if regs[chip][0x4E] & 7 == 5 && (0x50..0x60).contains(&req[1]) {
        MONITOR_BANK5.lock().unwrap()[chip][req[1] as usize - 0x50] = req[2];
    } else {
        regs[chip][req[1] as usize] = req[2];
    }
    drop(regs);
    smbus_trace("superio write", req, &[]);
}

// ── columba: the BIOS area with an SMBIOS table ──────────────────────────────────────────

const BIOS_BASE: u64 = 0xF0000;
/// amPlatform reads 64 KB from the table address and wants them all: the table at 0xF0000, the
/// entry point after it, inside the first 32 KB it searches.
const DMI_TABLE: usize = 0;
const DMI_ENTRY: usize = 0x7000;

/// One SMBIOS structure: type, formatted area after the header, strings.
fn smbios_struct(out: &mut Vec<u8>, kind: u8, handle: u16, formatted: &[u8], strings: &[&str]) {
    out.push(kind);
    out.push(4 + formatted.len() as u8);
    out.extend_from_slice(&handle.to_le_bytes());
    out.extend_from_slice(formatted);
    for s in strings {
        out.extend_from_slice(s.as_bytes());
        out.push(0);
    }
    if strings.is_empty() {
        out.push(0);
    }
    out.push(0);
}

/// The 64 KB at 0xF0000: the structure table and its `_DMI_` entry point.
fn bios_image() -> &'static [u8] {
    static IMAGE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    IMAGE.get_or_init(|| {
        let platform = std::env::var("WAL_RINGEDGE_PLATFORM").unwrap_or_else(|_| "AAL".into());
        let mut table = Vec::new();
        // BIOS: vendor, version, release date (string numbers 1-3)
        smbios_struct(&mut table, 0, 0, &[1, 2, 0, 0xE8, 3, 0x0F, 0, 0, 0, 0, 0, 0, 0, 0], &["American Megatrends Inc.", "080015", "07/30/2010"]);
        // system: manufacturer, product; amPlatform's board type is the manufacturer with the
        // platform id: NEC + AAL RingEdge, Supermicro + AAM RingWide (NEC + AAM: no board)
        let (maker, product) = if platform == "AAM" { ("Supermicro", "RINGWIDE") } else { ("NEC", "RINGEDGE") };
        smbios_struct(&mut table, 1, 1, &[1, 2, 0, 0], &[maker, product]);
        // OEM strings: the third is the platform id, the fifth `AAL2` on a RingEdge 2 (amBackup's
        // SRAM layout: 4-byte aligned records)
        if ringedge2() {
            smbios_struct(&mut table, 11, 2, &[5], &["SEGA", "RINGEDGE2", &platform, "-", "AAL2"]);
        } else {
            smbios_struct(&mut table, 11, 2, &[3], &["SEGA", "RINGEDGE", &platform]);
        }
        // inactive structures, a table of a real BIOS's size: the 2009 amPlatform (Medal no
        // Gunman) stops at its length with a count that also adds a byte of each structure's
        // strings, before the OEM strings of a 121-byte table (no platform id: no backup)
        for handle in 4..8 {
            smbios_struct(&mut table, 126, handle, &[0; 251], &[]);
        }
        smbios_struct(&mut table, 127, 3, &[], &[]);
        let mut image = vec![0u8; 0x10000];
        let mut entry = [0u8; 15];
        entry[..5].copy_from_slice(b"_DMI_");
        entry[6..8].copy_from_slice(&(table.len() as u16).to_le_bytes());
        entry[8..12].copy_from_slice(&((BIOS_BASE as u32) + DMI_TABLE as u32).to_le_bytes());
        entry[12..14].copy_from_slice(&4u16.to_le_bytes());
        entry[14] = 0x24;
        entry[5] = 0u8.wrapping_sub(entry.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
        image[DMI_ENTRY..DMI_ENTRY + 15].copy_from_slice(&entry);
        image[DMI_TABLE..DMI_TABLE + table.len()].copy_from_slice(&table);
        image
    })
}

/// Physical memory: the BIOS image, zero elsewhere.
fn read_bios(address: u64, out: &mut [u8]) {
    let image = bios_image();
    for (i, b) in out.iter_mut().enumerate() {
        let a = address + i as u64;
        *b = a.checked_sub(BIOS_BASE).and_then(|o| image.get(o as usize)).copied().unwrap_or(0);
    }
}

// ── SetupDi: one device, the SMBus driver ─────────────────────────────────────────────────

/// Class of the last `SetupDiGetClassDevsA` (GUID Data1).
static CLASS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn get_class_devs(guid: *const u32, enumerator: P, parent: P, flags: u32) -> P {
    let data1 = if guid.is_null() { 0 } else { unsafe { *guid } };
    if data1 == USB_GUID_DATA1 && usb_devices().is_some() {
        log!("devices: SetupDiGetClassDevsA USB devices: {:?}", usb_devices().unwrap_or_default());
        return H_USB as P;
    }
    if data1 != SMBUS_GUID_DATA1 {
        log!("devices: SetupDiGetClassDevsA class {data1:#010x}: passed through");
        let f: unsafe extern "system" fn(*const u32, P, P, u32) -> P = orig(CLASS_DEVS);
        return unsafe { f(guid, enumerator, parent, flags) };
    }
    CLASS.store(data1 as usize, Ordering::Relaxed);
    H_DEVINFO as P
}

unsafe extern "system" fn enum_interfaces(set: P, info: P, guid: P, index: u32, data: *mut u32) -> i32 {
    if set as usize != H_DEVINFO {
        let f: unsafe extern "system" fn(P, P, P, u32, *mut u32) -> i32 = orig(ENUM_IF);
        return unsafe { f(set, info, guid, index, data) };
    }
    if index > 0 {
        unsafe { windows_sys::Win32::Foundation::SetLastError(259) }; // ERROR_NO_MORE_ITEMS
        return 0;
    }
    // SP_DEVICE_INTERFACE_DATA { cbSize, InterfaceClassGuid, Flags, Reserved }
    if !data.is_null() {
        unsafe { *data.add(5) = 1 }; // SPINT_ACTIVE
    }
    1
}

unsafe extern "system" fn interface_detail(set: P, data: P, detail: *mut u8, size: u32, required: *mut u32, info: P) -> i32 {
    if set as usize != H_DEVINFO {
        let f: unsafe extern "system" fn(P, P, *mut u8, u32, *mut u32, P) -> i32 = orig(IF_DETAIL);
        return unsafe { f(set, data, detail, size, required, info) };
    }
    let path = SMBUS_PATH.as_bytes();
    let needed = 4 + path.len() as u32 + 1;
    if !required.is_null() {
        unsafe { *required = needed };
    }
    if detail.is_null() || size < needed {
        unsafe { windows_sys::Win32::Foundation::SetLastError(122) }; // ERROR_INSUFFICIENT_BUFFER
        return 0;
    }
    // SP_DEVICE_INTERFACE_DETAIL_DATA_A { cbSize, DevicePath[] }
    unsafe {
        std::ptr::copy_nonoverlapping(path.as_ptr(), detail.add(4), path.len());
        *detail.add(4 + path.len()) = 0;
    }
    1
}

// ── The sound chip: an HD Audio device ──────────────────────────────────────────────────────

/// `WAL_RINGEDGE_SOUND_DEVICE=<vendor>:<device>` (hex, HwInfo.ini's sound-device): the HD Audio
/// codec amPlatformGetSoundInfo looks for. It enumerates every present device
/// (SetupDiGetClassDevsExA, all classes) for an instance id starting with `HDAUDIO`; Wine has
/// none, and Border Break stops on "Error 0906 Sound Function Not Found". The first device of
/// each enumeration gets that codec's id.
fn sound_device_id() -> Option<&'static str> {
    static ID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let v = std::env::var("WAL_RINGEDGE_SOUND_DEVICE").ok()?;
        let (vendor, device) = v.trim().split_once(':')?;
        let (vendor, device) = (vendor.to_ascii_uppercase(), device.to_ascii_uppercase());
        Some(format!("HDAUDIO\\FUNC_01&VEN_{vendor}&DEV_{device}&SUBSYS_{vendor}{device}&REV_1000\\4&1A2B3C4D&0&0001"))
    })
    .as_deref()
}

/// The device instance of the last enumeration's first device.
static FIRST_DEVINST: AtomicUsize = AtomicUsize::new(usize::MAX);

// ── USB devices ─────────────────────────────────────────────────────────────────────────────

/// GUID_DEVINTERFACE_USB_DEVICE's first field.
const USB_GUID_DATA1: u32 = 0xa5dc_bf10;
/// The USB device set's handle, its devices' instances.
const H_USB: usize = 0x5245_1002;
const USB_DEVINST: u32 = 0x5245_2000;

/// `WAL_RINGEDGE_USB_DEVICES=<vendor>:<product>,...` (hex; `none`: no device): the present USB
/// devices amPlatformGetSearchDevInfo enumerates (SetupDiGetClassDevsA, USB device interfaces),
/// answered here instead of by Wine, whose USB enumeration can block the boot for long seconds
/// (Border Break Scramble, right after its JVS board; its cabinet's aim control is the USB HID
/// device `0ca3:000b`).
fn usb_devices() -> Option<&'static [(String, String)]> {
    static DEVICES: std::sync::OnceLock<Option<Vec<(String, String)>>> = std::sync::OnceLock::new();
    DEVICES
        .get_or_init(|| {
            let v = std::env::var("WAL_RINGEDGE_USB_DEVICES").ok()?;
            Some(v.split(',').filter_map(|d| d.trim().split_once(':')).map(|(v, p)| (v.to_ascii_uppercase(), p.to_ascii_uppercase())).collect())
        })
        .as_deref()
}

unsafe extern "system" fn list_detail(set: P, detail: *mut u8) -> i32 {
    if set as usize != H_USB {
        let f: unsafe extern "system" fn(P, *mut u8) -> i32 = orig(LIST_DETAIL);
        return unsafe { f(set, detail) };
    }
    // SP_DEVINFO_LIST_DETAIL_DATA_A { cbSize, ClassGuid, RemoteMachineHandle, ... }: local
    if !detail.is_null() {
        unsafe { std::ptr::write_unaligned(detail.add(20) as *mut usize, 0) };
    }
    1
}

unsafe extern "system" fn enum_device_info(set: P, index: u32, info: *mut u32) -> i32 {
    if set as usize == H_USB {
        if index as usize >= usb_devices().map_or(0, |d| d.len()) {
            unsafe { windows_sys::Win32::Foundation::SetLastError(259) }; // ERROR_NO_MORE_ITEMS
            return 0;
        }
        if !info.is_null() {
            unsafe { *info.add(5) = USB_DEVINST + index };
        }
        return 1;
    }
    let f: unsafe extern "system" fn(P, u32, *mut u32) -> i32 = orig(ENUM_INFO);
    let ok = unsafe { f(set, index, info) };
    // SP_DEVINFO_DATA { cbSize, ClassGuid, DevInst, Reserved }
    if ok != 0 && index == 0 && !info.is_null() {
        FIRST_DEVINST.store(unsafe { *info.add(5) } as usize, Ordering::Relaxed);
    }
    ok
}

unsafe extern "system" fn device_id(inst: u32, buf: *mut u8, len: u32, flags: u32, machine: P) -> u32 {
    let usb = inst.checked_sub(USB_DEVINST).and_then(|i| usb_devices()?.get(i as usize).map(|d| (i, d)));
    let usb = usb.map(|(i, (v, p))| format!("USB\\VID_{v}&PID_{p}\\5&1A2B3C4D&0&{}", i + 1));
    let id = usb.as_deref().or(sound_device_id().filter(|_| inst as usize == FIRST_DEVINST.load(Ordering::Relaxed)));
    let Some(id) = id else {
        let f: unsafe extern "system" fn(u32, *mut u8, u32, u32, P) -> u32 = orig(DEVICE_ID);
        return unsafe { f(inst, buf, len, flags, machine) };
    };
    if buf.is_null() || (len as usize) <= id.len() {
        return 0x1A; // CR_BUFFER_SMALL
    }
    unsafe {
        std::ptr::copy_nonoverlapping(id.as_ptr(), buf, id.len());
        *buf.add(id.len()) = 0;
    }
    0
}

unsafe extern "system" fn destroy_info_list(set: P) -> i32 {
    if set as usize == H_DEVINFO || set as usize == H_USB {
        return 1;
    }
    unsafe { orig::<unsafe extern "system" fn(P) -> i32>(DESTROY)(set) }
}
