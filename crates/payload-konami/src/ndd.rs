//! Silent Scope: Bone Eater (game code NDD, 2014, 64-bit, AVS2 2.16.3): the game is
//! `modules/arkndd.dll` (exports `dll_entry_init` / `dll_entry_main`), run by
//! `wal-avs-boot64.exe` from `game/`; arkndd.dll loads `gamendd.dll` (the game proper: Direct3D
//! 11, its windows), on which the common hooks start. The payload is its `libacio.dll`. spice2x
//! (the open-source reference: `acio/bmpu`, `acio/nddb`, `games/silentscope`) has the boards'
//! layout. The picture on one wide screen: `ndd_screen.rs`, `ndd_fit.rs`; its texts under Wine:
//! `ndd_text.rs`; the e-Amusement card by itself: `ndd_card.rs`.
//!
//! * BMPU board: a 56-byte status buffer. Byte 7: test 0x10, service 0x02, coin mech 0x01; byte
//!   5: start 0x01, up 0x02, down 0x04, left 0x08, right 0x10; byte 4: the scope's right sensor
//!   0x80, its left one 0x40, the trigger 0x20; bytes 8-9 the gun's x (big endian, 0xffff at
//!   the left: inverted), 10-11 its y (0 at the top), of which the game keeps the top 12 bits.
//!   The test menu's gun calibration is set to that full range (0-4095), the gun calibrated.
//! * NDDB board (the rifle's recoil solenoid): `P1_GunRecoil` while the game drives it.
//! * COM2: the projector (its lamp time, temperatures and lamp current).
//!
//! The player's rifle is player 1's left stick (a lightgun or the mouse) across the screen, its
//! trigger and scope buttons.
//!
//! Native inputs for `native_map`: `service test coin start up down left right trigger scope
//! scope_left`.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{iat, log};
use wal_protocol::Axis;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Service,
    Test,
    Coin,
    Start,
    Up,
    Down,
    Left,
    Right,
    Trigger,
    Scope,
    ScopeLeft,
}

const NATIVES: &[(&str, Native)] = &[
    ("service", Native::Service),
    ("test", Native::Test),
    ("coin", Native::Coin),
    ("start", Native::Start),
    ("up", Native::Up),
    ("down", Native::Down),
    ("left", Native::Left),
    ("right", Native::Right),
    ("trigger", Native::Trigger),
    ("scope", Native::Scope),
    ("scope_left", Native::ScopeLeft),
];

const DEFAULT_MAP: &[(&str, &str)] = &[
    ("service", "service"),
    ("test", "test"),
    ("coin", "coin"),
    ("start", "start"),
    ("up", "up"),
    ("down", "down"),
    ("left", "left"),
    ("right", "right"),
    ("b1", "trigger"),
    ("b2", "scope"),
    ("b3", "scope_left"),
];

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULT_MAP))
}

static ACTIVE: AtomicBool = AtomicBool::new(false);

fn module(name: &str) -> usize {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe { GetModuleHandleW(name.as_ptr()) as usize }
}

/// This copy is the `libacio.dll` of arkndd.dll (loaded with it: its import).
pub(crate) fn detected(module_handle: crate::HINSTANCE) -> bool {
    crate::file_name(module_handle).eq_ignore_ascii_case("libacio.dll") && module("arkndd.dll") != 0
}

/// The board functions answer for Bone Eater (`bsch.rs`'s BMPU exports ask).
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub(crate) fn init(_module: crate::HINSTANCE) {
    ACTIVE.store(true, Ordering::Relaxed);
    crate::icca::set_touch_uid();
    let ark = module("arkndd.dll");
    for (name, f, orig) in [
        ("LoadLibraryA", load_library_a as *const () as usize, &ORIG_LOAD_A),
        ("LoadLibraryW", load_library_w as *const () as usize, &ORIG_LOAD_W),
        ("LoadLibraryExA", load_library_ex_a as *const () as usize, &ORIG_LOAD_EX_A),
        ("LoadLibraryExW", load_library_ex_w as *const () as usize, &ORIG_LOAD_EX_W),
    ] {
        if let Some(o) = unsafe { iat::hook_module(ark, "kernel32.dll", name, f) } {
            orig.store(o, Ordering::Relaxed);
        }
    }
    crate::ndd_screen::watch();
    crate::ark::trace_log(ark);
    settings();
    // the game's TrueType collections face by face (Wine's GDI+: "No font loaded" otherwise)
    if !crate::ark::split_font_collections_gdiplus() {
        FONT_IMPORTS.store(true, Ordering::Relaxed);
    }
    wal_payload_common::serial::install_in("COM2", projector, &[ark]);
}

// ---- the game DLL ----

type LoadLibraryA = unsafe extern "system" fn(*const u8) -> usize;
type LoadLibraryW = unsafe extern "system" fn(*const u16) -> usize;
type LoadLibraryExA = unsafe extern "system" fn(*const u8, usize, u32) -> usize;
type LoadLibraryExW = unsafe extern "system" fn(*const u16, usize, u32) -> usize;
static ORIG_LOAD_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_LOAD_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_LOAD_EX_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_LOAD_EX_W: AtomicUsize = AtomicUsize::new(0);
pub(crate) static GAME: AtomicUsize = AtomicUsize::new(0);
/// gdiplus.dll's code not detoured: the game DLL's import hooked instead.
static FONT_IMPORTS: AtomicBool = AtomicBool::new(false);

/// arkndd.dll loaded `base`: when gamendd.dll, the common hooks start on it. A first copy,
/// loaded before this payload starts, is unloaded and loaded again (maybe at the same address):
/// only arkndd.dll's own load is the game's.
fn loaded(base: usize) {
    let game = module("gamendd.dll");
    if base != 0 && game == base {
        LOADS.lock().unwrap().push(base);
        // the UI animations' types are Japanese words, converted from UTF-8 to the ANSI code page
        // then compared with Shift-JIS ones: on any other system no animation loaded, and the
        // screens they reveal (the mode select first) stayed black
        wal_payload_common::codepage::install_module(game, 932);
        crate::ndd_text::install(game);
        crate::ndd_screen::fit_layers(game);
    }
    if base == 0 || game != base || GAME.swap(game, Ordering::Relaxed) != 0 {
        return;
    }
    iat::set_game_module(game);
    wal_payload_common::start("konami");
    if FONT_IMPORTS.load(Ordering::Relaxed) {
        crate::ark::split_font_collections(game);
    }
    crate::ndd_screen::init(game);
    log!("konami: BMPU and NDDB boards, projector emulated (Silent Scope: Bone Eater)");
    log!("ndd: gamendd.dll loads {:x?}, fonts {}", LOADS.lock().unwrap(), if FONT_IMPORTS.load(Ordering::Relaxed) { "by import" } else { "gdiplus detoured" });
}
static LOADS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

unsafe extern "system" fn load_library_a(name: *const u8) -> usize {
    let original: LoadLibraryA = unsafe { std::mem::transmute(ORIG_LOAD_A.load(Ordering::Relaxed)) };
    let base = unsafe { original(name) };
    loaded(base);
    base
}

unsafe extern "system" fn load_library_w(name: *const u16) -> usize {
    let original: LoadLibraryW = unsafe { std::mem::transmute(ORIG_LOAD_W.load(Ordering::Relaxed)) };
    let base = unsafe { original(name) };
    loaded(base);
    base
}

unsafe extern "system" fn load_library_ex_a(name: *const u8, file: usize, flags: u32) -> usize {
    let original: LoadLibraryExA = unsafe { std::mem::transmute(ORIG_LOAD_EX_A.load(Ordering::Relaxed)) };
    let base = unsafe { original(name, file, flags) };
    loaded(base);
    base
}

unsafe extern "system" fn load_library_ex_w(name: *const u16, file: usize, flags: u32) -> usize {
    let original: LoadLibraryExW = unsafe { std::mem::transmute(ORIG_LOAD_EX_W.load(Ordering::Relaxed)) };
    let base = unsafe { original(name, file, flags) };
    loaded(base);
    base
}

// ---- the test menu's settings ----

/// `conf/nvram/testmode-v.xml` (the AVS nvram mount, from `game/`): the gun calibrated at the
/// board's full range, the clock set, free play from `WAL_KONAMI_FREEPLAY`. A cabinet that
/// never ran gets the dump's template (`prop/testmode-v.xml`). `conf/raw/dx`: the cabinet
/// marker arkndd.dll opens (its contents unused).
fn settings() {
    const XML: &str = "conf/nvram/testmode-v.xml";
    const CRC: &str = "conf/nvram/testmode-v.crc";
    let _ = std::fs::create_dir_all("conf/nvram");
    // the engine's shader cache there (a file, `AHSLDiskCacheDX11`): without its folder, every
    // shader compiled again at each start, the missions' first seconds a cyan checkerboard
    let _ = std::fs::create_dir_all("conf/raw/aska");
    let _ = std::fs::OpenOptions::new().create(true).append(true).open("conf/raw/dx");
    if !std::path::Path::new(XML).is_file()
        && let Ok(template) = std::fs::read("prop/testmode-v.xml")
    {
        let _ = std::fs::write(XML, &template);
        let _ = std::fs::write(CRC, crate::ark::crc32(&template).to_le_bytes());
    }
    let changed = crate::ark::edit_settings(XML, CRC, |xml| {
        let Some(at) = xml.find("<guncontrolleCheck>") else { return };
        let mut rest = xml[at..].to_string();
        crate::ark::set_current(&mut rest, "calibrated", 1);
        for side in ["left", "right"] {
            for (field, value) in [("Min", 0), ("Max", 4095), ("Nut", 2047)] {
                for axis in ["X", "Y"] {
                    crate::ark::set_current(&mut rest, &format!("{side}Calibration{field}{axis}"), value);
                }
            }
        }
        xml.replace_range(at.., &rest);
    });
    if changed {
        log!("ndd: test menu settings set (gun calibration full range, free play {:?})", wal_payload_common::free_play("WAL_KONAMI_FREEPLAY"));
    }
}

// ---- BMPU ----

/// The BMPU status buffer, and whether a coin was inserted (the coin input's press).
pub(crate) fn bmpu_status() -> ([u8; 56], bool) {
    static COIN_HELD: AtomicBool = AtomicBool::new(false);
    let stick = wal_payload_common::input(0);
    let mut b = [0u8; 56];
    let mut coin = false;
    map().for_each_pressed(&stick, |n| match n {
        Native::Test => b[7] |= 0x10,
        Native::Service => b[7] |= 0x02,
        Native::Coin => coin = true,
        Native::Start => b[5] |= 0x01,
        Native::Up => b[5] |= 0x02,
        Native::Down => b[5] |= 0x04,
        Native::Left => b[5] |= 0x08,
        Native::Right => b[5] |= 0x10,
        Native::Scope => b[4] |= 0x80,
        Native::ScopeLeft => b[4] |= 0x40,
        Native::Trigger => b[4] |= 0x20,
    });
    if coin {
        b[7] |= 0x01;
    }
    let inserted = coin && !COIN_HELD.swap(true, Ordering::Relaxed);
    if !coin {
        COIN_HELD.store(false, Ordering::Relaxed);
    }
    let full = |a: Axis| (stick.axis(a) as i32 + 0x8000) as u16;
    let (x, y) = (0xffff - full(Axis::LeftX), full(Axis::LeftY));
    b[8..10].copy_from_slice(&x.to_be_bytes());
    b[10..12].copy_from_slice(&y.to_be_bytes());
    (b, inserted)
}

/// Player 1 looking through the scope (a scope sensor's input held): the rifle's aim, fractions
/// of the screen (0..1, left to right, top to bottom).
pub(crate) fn scoped() -> Option<(f32, f32)> {
    let stick = wal_payload_common::input(0);
    let mut scope = false;
    map().for_each_pressed(&stick, |n| scope |= matches!(n, Native::Scope | Native::ScopeLeft));
    scope.then(aim)
}

/// Player 1's aim, fractions of the screen.
pub(crate) fn aim() -> (f32, f32) {
    let stick = wal_payload_common::input(0);
    let at = |a: Axis| (stick.axis(a) as f32 + 32768.0) / 65535.0;
    (at(Axis::LeftX), at(Axis::LeftY))
}

#[unsafe(no_mangle)]
pub extern "C" fn ac_io_bmpu_control_led_bright_pack(_a: i32, _b: i32, _c: i32) -> bool {
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn ac_io_bmpu_create_get_status_thread() -> bool {
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn ac_io_bmpu_destroy_get_status_thread() -> bool {
    true
}

// ---- NDDB: the rifle's recoil ----

static SOLENOID: AtomicU32 = AtomicU32::new(0);

#[unsafe(no_mangle)]
pub extern "C" fn ac_io_nddb_control_pwm(_a: i32, _b: i32) {}

#[unsafe(no_mangle)]
pub extern "C" fn ac_io_nddb_control_solenoide(_a: i32, on: i32) {
    let on = (on != 0) as u32;
    if SOLENOID.swap(on, Ordering::Relaxed) != on {
        wal_payload_common::outputs::set("P1_GunRecoil", on as i32);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ac_io_nddb_create_get_status_thread() -> bool {
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn ac_io_nddb_destroy_get_status_thread() -> bool {
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn ac_io_nddb_get_control_status_buffer(_out: *mut u8) {}

#[unsafe(no_mangle)]
pub extern "C" fn ac_io_nddb_req_solenoide_control(_buffer: *mut u8) -> bool {
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn ac_io_nddb_update_control_status_buffer() -> bool {
    true
}

// ---- COM2: the projector ----

/// A request: an id, its command, two zero bytes, the data's length, the data, a checksum (the
/// bytes' sum). Answers: id 0x23, the command, its data. 0x8a the common data (98 bytes, the
/// lamp's hours at 94), 0x99 a temperature (the sensor echoed, 25 / 35 degrees), 0x9b the lamp
/// current (the item echoed, 1000: below is a lamp anomaly).
fn projector(packet: &[u8]) -> Vec<u8> {
    static PENDING: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    let mut pending = PENDING.lock().unwrap();
    pending.extend_from_slice(packet);
    let mut out = Vec::new();
    while pending.len() >= 5 {
        let size = 5 + pending[4] as usize + 1;
        if pending.len() < size {
            break;
        }
        let request: Vec<u8> = pending.drain(..size).collect();
        let (command, data) = (request[1], &request[5..size - 1]);
        let mut answer = match command {
            0x8a => vec![0u8; 98],
            0x99 => {
                let sensor = data.first().copied().unwrap_or(0);
                let mut a = vec![sensor];
                a.extend_from_slice(&(if sensor == 0 { 25u32 } else { 35 }).to_le_bytes());
                a
            }
            0x9b => {
                let mut a = vec![0u8; 3];
                let n = data.len().min(3);
                a[..n].copy_from_slice(&data[..n]);
                a.extend_from_slice(&1000u32.to_le_bytes());
                a
            }
            _ => Vec::new(),
        };
        let mut reply = vec![0x23, command, 0, 0, answer.len() as u8];
        reply.append(&mut answer);
        let sum = reply.iter().fold(0u8, |s, &b| s.wrapping_add(b));
        reply.push(sum);
        out.extend_from_slice(&reply);
    }
    out
}
