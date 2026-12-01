//! Taiko no Tatsujin Nijiro Version (Bandai Namco, 2020, Direct3D 12, 64-bit), `Taiko.exe`
//! (ALL.Net SBWY 12.00, MUCHA S121). The game imports nothing of ours: the payload is loaded at
//! the executable's entry point (`wal-loader64`, profile `payload_loader`). It reproduces the
//! cabinet devices of bananatools' `taikohook` (public domain), all reached through the game's
//! `AMFrameWork.dll`, whose imports are hooked:
//!
//! - the USB dongle (`nbamUsbFinder.dll`): serial `284111080001`.
//! - the USIO board (`bnusio.dll`): the switches (test, service, the operator's up / down /
//!   enter), the coin and service counters, and the two drums on the eight analog inputs
//!   (player 1 0..3, player 2 4..7: left rim, left face, right face, right rim). A hit is a
//!   short pulse ([`HIT_TIME`]): holding a button is one hit.
//! - the Banapassport reader (`bngrw.dll`, `bngrw.rs` in callback mode).
//! - the QR code reader on COM5 ([`qr_reader`]).
//! - the AMCUS auth daemon (`IAuth`) in-process (`amcus.rs`), its ALL.Net answer pointing at
//!   the game server (`wal_namcoes3srv::taiko`, HTTPS): the game checks the server's
//!   certificate against its own CA, so its OpenSSL check is off (`SSL_CTX_set_verify`, mode
//!   0).
//! - the dongle's authentication (its serial among the cabinets of the shop's CabinetInfo file,
//!   which MUCHA's updater writes; error 5-51 otherwise) passed: a patch of the game.
//! - the game's own XInput pads (developer controls) neutral, its keyboard hidden: input from
//!   the launcher only.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::{iat, log};
use wal_protocol::button;

pub(crate) const GAME: &str = "Taiko.exe";

const GAME_ID: &str = "SBWY";
const GAME_CD: &str = "S121";
const SERIAL: &str = "284111080001";

/// The player's card, made once (F: the game's save drive, `WindowsLoader\F`).
const CARD_FILE: &str = "F:\\banapass.txt";
/// The game server's players.
const SERVER_DIR: &str = "F:\\taikosrv";

/// How long a hit stays on the drum's analog input.
const HIT_TIME: Duration = Duration::from_millis(40);
/// A hit's strength on the analog input: full scale (the test mode's sensitivities are thresholds
/// of 0..100 % of 0xFFFF).
const HIT_VALUE: u16 = 0xFFFF;

// --- the USB dongle ---

unsafe extern "system" fn usb_finder_ok() -> u64 {
    0
}

/// `nbamUsbFinderGetSerialNumber(index, out)`: the dongle's serial.
unsafe extern "system" fn usb_finder_serial(_index: i32, out: *mut u8) -> u64 {
    if !out.is_null() {
        unsafe {
            std::ptr::copy_nonoverlapping(SERIAL.as_ptr(), out, SERIAL.len());
            *out.add(SERIAL.len()) = 0;
        }
    }
    0
}

// --- the USIO board ---

/// `bnusio_GetSwIn` bits: the operator's switches (low byte), player 1's (next byte).
const SW_TEST: u32 = 0x80;
const SW_ENTER: u32 = 0x02 << 8;
const SW_DOWN: u32 = 0x10 << 8;
const SW_UP: u32 = 0x20 << 8;
const SW_SERVICE: u32 = 0x40 << 8;

/// The drum inputs of a player, in analog input order: left rim (ka), left face (don), right
/// face (don), right rim (ka).
const DRUM: [u32; 4] = [button::B1, button::B2, button::B3, button::B4];

struct Board {
    test_on: bool,
    test_held: bool,
    coins: u16,
    coin_held: bool,
    services: u16,
    service_held: bool,
    /// Each drum input: held at the last poll, when its hit ends.
    drum_held: [bool; 8],
    hit_until: [Option<Instant>; 8],
}

static BOARD: Mutex<Board> = Mutex::new(Board {
    test_on: false,
    test_held: false,
    coins: 0,
    coin_held: false,
    services: 0,
    service_held: false,
    drum_held: [false; 8],
    hit_until: [None; 8],
});

/// The inputs read again (each call of the board's functions).
fn poll() -> std::sync::MutexGuard<'static, Board> {
    let mut b = BOARD.lock().unwrap();
    let p1 = wal_payload_common::input(0);
    let p2 = wal_payload_common::input(1);
    // the cabinet's test switch latches
    let test = p1.pressed(button::TEST);
    if test && !b.test_held {
        b.test_on = !b.test_on;
        log!("taiko: test switch {}", if b.test_on { "on" } else { "off" });
    }
    b.test_held = test;
    let coin = p1.pressed(button::COIN) || p2.pressed(button::COIN);
    if coin && !b.coin_held {
        b.coins = b.coins.wrapping_add(1) & 0x3FFF;
    }
    b.coin_held = coin;
    let service = p1.pressed(button::SERVICE);
    if service && !b.service_held {
        b.services = b.services.wrapping_add(1) & 0x3FFF;
    }
    b.service_held = service;
    let now = Instant::now();
    for (i, held) in DRUM.iter().map(|&d| p1.pressed(d)).chain(DRUM.iter().map(|&d| p2.pressed(d))).enumerate() {
        if held && !b.drum_held[i] {
            b.hit_until[i] = Some(now + HIT_TIME);
        }
        b.drum_held[i] = held;
    }
    b
}

unsafe extern "system" fn usio_zero() -> i32 {
    0
}

unsafe extern "system" fn usio_firmware() -> i32 {
    126
}

unsafe extern "system" fn usio_reset() -> i32 {
    0
}

unsafe extern "system" fn usio_communication(_arg: u64) -> i32 {
    0
}

unsafe extern "system" fn usio_set_system_error(_err: u16) -> i32 {
    0
}

unsafe extern "system" fn usio_set_pl_counter(_count: u16) {}

unsafe extern "system" fn usio_set_gout(_id: u8, _value: u8) -> i32 {
    0
}

unsafe extern "system" fn usio_set_coin_lock(_id: u8, _value: u8) -> i32 {
    0
}

unsafe extern "system" fn usio_get_sw_in() -> u32 {
    let b = poll();
    let p1 = wal_payload_common::input(0);
    let mut sw = 0;
    if b.test_on {
        sw |= SW_TEST;
    }
    for (bit, sw_bit) in [(button::SERVICE, SW_SERVICE), (button::UP, SW_UP), (button::DOWN, SW_DOWN), (button::START, SW_ENTER)] {
        if p1.pressed(bit) {
            sw |= sw_bit;
        }
    }
    sw
}

unsafe extern "system" fn usio_get_analog_in(id: u8) -> u16 {
    let b = poll();
    match b.hit_until.get(id as usize).copied().flatten() {
        Some(until) if Instant::now() < until => HIT_VALUE,
        _ => 0,
    }
}

unsafe extern "system" fn usio_get_coin(id: u8) -> u16 {
    if id == 0 { poll().coins } else { 0 }
}

unsafe extern "system" fn usio_get_service(id: u8) -> u16 {
    if id == 0 { poll().services } else { 0 }
}

fn hook_usio(amfw: usize) {
    let hooks: [(&str, usize); 17] = [
        ("bnusio_Open", usio_zero as *const () as usize),
        ("bnusio_Close", usio_zero as *const () as usize),
        ("bnusio_ClearSram", usio_zero as *const () as usize),
        ("bnusio_GetFirmwareVersion", usio_firmware as *const () as usize),
        ("bnusio_ResetIoBoard", usio_reset as *const () as usize),
        ("bnusio_Communication", usio_communication as *const () as usize),
        ("bnusio_SetSystemError", usio_set_system_error as *const () as usize),
        ("bnusio_GetSystemError", usio_zero as *const () as usize),
        ("bnusio_SetPLCounter", usio_set_pl_counter as *const () as usize),
        ("bnusio_SetGout", usio_set_gout as *const () as usize),
        ("bnusio_SetCoinLock", usio_set_coin_lock as *const () as usize),
        ("bnusio_GetSwIn", usio_get_sw_in as *const () as usize),
        ("bnusio_GetAnalogIn", usio_get_analog_in as *const () as usize),
        ("bnusio_GetCoin", usio_get_coin as *const () as usize),
        ("bnusio_GetCoinError", usio_zero as *const () as usize),
        ("bnusio_GetService", usio_get_service as *const () as usize),
        ("bnusio_GetServiceError", usio_zero as *const () as usize),
    ];
    for (name, f) in hooks {
        if unsafe { iat::hook_module(amfw, "bnusio.dll", name, f) }.is_none() {
            log!("taiko: {name} not hooked");
        }
    }
}

// --- the Banapassport reader's other functions ---

type ReplyCallback = unsafe extern "C" fn(i32, i32, *mut c_void) -> isize;

/// `BngRwGetFwVersion()`: the reader's firmware.
unsafe extern "system" fn bngrw_fw_version() -> u32 {
    0x0001_0000
}

/// `BngRwDevReset(reader, callback, context)`: done, its callback called after a moment (as
/// `BngRwAttach`).
unsafe extern "system" fn bngrw_dev_reset(_reader: u32, callback: Option<ReplyCallback>, context: *mut c_void) -> i32 {
    if let Some(callback) = callback {
        let context = context as usize;
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            unsafe { callback(0, 0, context as *mut c_void) };
        });
    }
    1
}

// --- the game's pads ---

/// XINPUT_STATE: packet number, then the pad state: neutral.
unsafe extern "system" fn xinput_get_state(_index: u32, state: *mut u8) -> u32 {
    if !state.is_null() {
        unsafe { std::ptr::write_bytes(state, 0, 16) };
    }
    0
}

unsafe extern "system" fn xinput_set_state(_index: u32, _vibration: *mut c_void) -> u32 {
    0
}

/// No pad connected (ERROR_DEVICE_NOT_CONNECTED) for the capability query.
unsafe extern "system" fn xinput_get_capabilities(_index: u32, _flags: u32, _caps: *mut c_void) -> u32 {
    1167
}

// --- the AMCUS daemon ---

static CO_CREATE_INSTANCE: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn co_create_instance(clsid: *const u8, outer: *mut c_void, context: u32, iid: *const u8, out: *mut *mut c_void) -> i32 {
    if !clsid.is_null() && unsafe { std::slice::from_raw_parts(clsid, 16) } == crate::amcus::CLSID {
        if !out.is_null() {
            let object = crate::amcus::daemon(&crate::amcus::OBJECT_NEW);
            unsafe { *out = (object as *const crate::amcus::Object).cast_mut().cast() };
        }
        log!("taiko: in-process AMCUS auth (IAuth)");
        return 0;
    }
    type F = unsafe extern "system" fn(*const u8, *mut c_void, u32, *const u8, *mut *mut c_void) -> i32;
    let real: F = unsafe { std::mem::transmute(CO_CREATE_INSTANCE.load(Ordering::Relaxed)) };
    unsafe { real(clsid, outer, context, iid, out) }
}

// --- the server certificate ---

static SSL_CTX_SET_VERIFY: AtomicUsize = AtomicUsize::new(0);

/// `SSL_CTX_set_verify(ctx, mode, callback)`: the server's certificate not checked (mode 0,
/// `SSL_VERIFY_NONE`): it is the game server's, made at start.
unsafe extern "C" fn ssl_ctx_set_verify(ctx: *mut c_void, _mode: i32, callback: *mut c_void) {
    let real: unsafe extern "C" fn(*mut c_void, i32, *mut c_void) = unsafe { std::mem::transmute(SSL_CTX_SET_VERIFY.load(Ordering::Relaxed)) };
    unsafe { real(ctx, 0, callback) }
}

// --- the network adapters ---

static WSA_ADDRESS_TO_STRING: AtomicUsize = AtomicUsize::new(0);

/// `WSAAddressToStringW(address, length, info, out, out_length)`: AMFrameWork lists the
/// machine's adapter addresses and calls it until it succeeds; Wine's fails on some (an IPv6
/// address, an adapter without any: null, 0 bytes): the main thread looped forever, the watchdog rebooted the cabinet. A
/// failure: the address written by hand (IPv4 dotted, IPv6 hex groups), else `0.0.0.0`.
unsafe extern "system" fn wsa_address_to_string(address: *const u8, length: u32, info: *mut c_void, out: *mut u16, out_length: *mut u32) -> i32 {
    type F = unsafe extern "system" fn(*const u8, u32, *mut c_void, *mut u16, *mut u32) -> i32;
    let real: F = unsafe { std::mem::transmute(WSA_ADDRESS_TO_STRING.load(Ordering::Relaxed)) };
    let r = unsafe { real(address, length, info, out, out_length) };
    if r == 0 || out_length.is_null() {
        return r;
    }
    // an adapter without address: none (null, 0 bytes)
    let bytes = if address.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(address, length as usize) } };
    let family = bytes.first().copied().unwrap_or(0) as u16 | (bytes.get(1).copied().unwrap_or(0) as u16) << 8;
    let text = match (family, bytes.len()) {
        (2, 8..) => format!("{}.{}.{}.{}", bytes[4], bytes[5], bytes[6], bytes[7]),
        (23, 24..) => bytes[8..24].chunks(2).map(|g| format!("{:x}", u16::from_be_bytes([g[0], g[1]]))).collect::<Vec<_>>().join(":"),
        _ => "0.0.0.0".to_string(),
    };
    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log!("taiko: WSAAddressToStringW failed on family {family} ({length} bytes): {text}");
    }
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let room = unsafe { *out_length } as usize;
    unsafe { *out_length = wide.len() as u32 };
    if out.is_null() || room < wide.len() {
        unsafe extern "system" {
            fn WSASetLastError(code: i32);
        }
        // WSAEFAULT: the caller grows its buffer
        unsafe { WSASetLastError(10014) };
        return -1;
    }
    unsafe { std::ptr::copy_nonoverlapping(wide.as_ptr(), out, wide.len()) };
    0
}

// --- the game's errors ---

static RAISE_ERROR: AtomicUsize = AtomicUsize::new(0);

/// The game's error raise (`major-minor`, the operator screen "エラーが発生しています"): each
/// error logged once, where from.
unsafe extern "system" fn raise_error(major: i32, minor: i32, flag: u8) {
    static SEEN: Mutex<Vec<(i32, i32)>> = Mutex::new(Vec::new());
    if !SEEN.lock().unwrap().contains(&(major, minor)) {
        SEEN.lock().unwrap().push((major, minor));
        use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
        let mut frames = [std::ptr::null_mut(); 4];
        let n = unsafe { RtlCaptureStackBackTrace(1, 4, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
        let game = crate::module_base();
        let at: Vec<String> = frames[..n].iter().map(|f| format!("{:#x}", (*f as usize).wrapping_sub(game))).collect();
        log!("taiko: game error {major}-{minor}, from game+{}", at.join(" "));
    }
    let real: unsafe extern "system" fn(i32, i32, u8) = unsafe { std::mem::transmute(RAISE_ERROR.load(Ordering::Relaxed)) };
    unsafe { real(major, minor, flag) }
}

// --- the sound ---

static SOUND_INIT: AtomicUsize = AtomicUsize::new(0);
static IS_FREE_PLAY: AtomicUsize = AtomicUsize::new(0);
/// The common free play option: 0 unset (the operator's setting), 1 off, 2 on.
static FREE_PLAY: AtomicUsize = AtomicUsize::new(0);

/// `PlayDataManager.IsFreePlay` (`+0x1f69a0`): the test mode's FREE PLAY (`ItemFreePlay` of
/// F:\Setting1.bin), or the common free play option when set.
unsafe extern "system" fn is_free_play(this: usize, ctx: usize) -> u8 {
    match FREE_PLAY.load(Ordering::Relaxed) {
        1 => 0,
        2 => 1,
        _ => {
            let original: unsafe extern "system" fn(usize, usize) -> u8 = unsafe { std::mem::transmute(IS_FREE_PLAY.load(Ordering::Relaxed)) };
            unsafe { original(this, ctx) }
        }
    }
}

/// The sound system's start (`+0x552160`, its 32-byte settings): WASAPI in shared mode (the
/// settings' byte 0x19, exclusive mode, cleared). Exclusive mode fails under Wine: no mixer
/// thread, every sound bank load waits forever, the scenes with sounds (entry, test mode...)
/// never end loading (black screen, the loading overlay).
unsafe extern "system" fn sound_init(a: usize, settings: *const u8, c: usize, d: usize) -> usize {
    type F = unsafe extern "system" fn(usize, *const u8, usize, usize) -> usize;
    let real: F = unsafe { std::mem::transmute(SOUND_INIT.load(Ordering::Relaxed)) };
    if settings.is_null() {
        return unsafe { real(a, settings, c, d) };
    }
    let mut copy = [0u8; 32];
    unsafe { std::ptr::copy_nonoverlapping(settings, copy.as_mut_ptr(), 32) };
    if copy[0x19] != 0 {
        log!("taiko: sound in shared mode (exclusive asked)");
        copy[0x19] = 0;
    }
    unsafe { real(a, copy.as_ptr(), c, d) }
}

// --- the scenes ---

static SCENE_LOOP: AtomicUsize = AtomicUsize::new(0);

/// The class name of the object at `object` (its vtable's RTTI), `?` if none.
fn class_name(object: usize) -> String {
    let base = crate::module_base();
    let read = |at: usize| -> Option<usize> { wal_payload_common::crash::readable(at, 8).then(|| unsafe { *(at as *const usize) }) };
    let name = (|| {
        let vtable = read(object)?;
        let col = read(vtable - 8)?;
        let td = base + (read(col + 12)? & 0xffff_ffff);
        if !wal_payload_common::crash::readable(td + 16, 64) {
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts((td + 16) as *const u8, 64) };
        let end = bytes.iter().position(|b| *b == 0)?;
        Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
    })();
    name.unwrap_or_else(|| "?".into())
}

/// The player's card, put on the reader by itself at each entry screen
/// (`WAL_NAMCOES3_AUTO_CARD=1`).
static AUTO_CARD: std::sync::OnceLock<&'static crate::banapass::Card> = std::sync::OnceLock::new();

/// The game's scene loop (`+0x216450`, run once by the main thread): its manager's current scene
/// (+0x20) logged at each change.
unsafe extern "system" fn scene_loop(manager: usize) -> u32 {
    std::thread::spawn(move || {
        let mut last = 0;
        loop {
            let scene = if wal_payload_common::crash::readable(manager + 0x20, 8) { unsafe { *((manager + 0x20) as *const usize) } } else { 0 };
            if scene != last && scene != 0 {
                let name = class_name(scene);
                log!("taiko: scene {name}");
                // the entry screen ("hit a drum to begin"): the player's card read first
                if let Some(card) = AUTO_CARD.get().filter(|_| name.contains("SceneEntry@")) {
                    crate::bngrw::insert(card, Duration::from_secs(8));
                    log!("taiko: card inserted automatically");
                }
                last = scene;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let real: unsafe extern "system" fn(usize) -> u32 = unsafe { std::mem::transmute(SCENE_LOOP.load(Ordering::Relaxed)) };
    unsafe { real(manager) }
}

// --- the Lua errors ---

static LUA_ERROR: AtomicUsize = AtomicUsize::new(0);
static LUA_TOLSTRING: AtomicUsize = AtomicUsize::new(0);

/// `lua_error(L)` (the game's scripts, LuaJIT): the error message logged (each one once).
unsafe extern "C" fn lua_error(state: *mut c_void) -> i32 {
    let tolstring = LUA_TOLSTRING.load(Ordering::Relaxed);
    if tolstring != 0 {
        let f: unsafe extern "C" fn(*mut c_void, i32, *mut usize) -> *const i8 = unsafe { std::mem::transmute(tolstring) };
        let msg = unsafe { f(state, -1, std::ptr::null_mut()) };
        if !msg.is_null() {
            let text = unsafe { std::ffi::CStr::from_ptr(msg) }.to_string_lossy().into_owned();
            static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
            let mut seen = SEEN.lock().unwrap();
            if !seen.contains(&text) && seen.len() < 50 {
                log!("taiko: Lua error: {text}");
                seen.push(text);
            }
        }
    }
    let real: unsafe extern "C" fn(*mut c_void) -> i32 = unsafe { std::mem::transmute(LUA_ERROR.load(Ordering::Relaxed)) };
    unsafe { real(state) }
}

// --- the cabinet's reboot ---

/// `ExitWindowsEx`: AMFrameWork's reboot of the cabinet (`wineboot --kill` under Wine: the game
/// and every program of its prefix stopped). Refused; where from logged.
unsafe extern "system" fn exit_windows(flags: u32, reason: u32) -> i32 {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let mut frames = [std::ptr::null_mut(); 12];
    let n = unsafe { RtlCaptureStackBackTrace(0, 12, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
    let (game, amfw) = (crate::module_base(), crate::module("AMFrameWork.dll"));
    let at: Vec<String> = frames[..n]
        .iter()
        .map(|f| {
            let f = *f as usize;
            if f >= amfw && f < amfw + 0x10_0000 {
                format!("amfw+{:#x}", f - amfw)
            } else if f >= game && f < game + 0x100_0000 {
                format!("game+{:#x}", f - game)
            } else {
                format!("{f:#x}")
            }
        })
        .collect();
    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log!("taiko: reboot ({flags:#x}, reason {reason:#x}) refused, from {}", at.join(" "));
    }
    0
}

/// The game's TLS 1.0 (`TLSv1_method` #170, `TLSv1_client_method` #172 of its OpenSSL 1.0.2)
/// made TLS 1.2 (#350, #341), the version the server speaks (bananatools' `taikohook`
/// network hook).
fn tls12(base: usize) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let ssleay = unsafe { GetModuleHandleW(windows_sys::w!("ssleay32.dll")) };
    for (old, new) in [(170u16, 350u16), (172, 341)] {
        let Some(f) = (unsafe { GetProcAddress(ssleay, new as usize as *const u8) }) else {
            log!("taiko: ssleay32 #{new} not found");
            continue;
        };
        if unsafe { iat::hook_ordinal(base, "SSLEAY32.dll", old, f as usize) }.is_none() {
            log!("taiko: ssleay32 #{old} not hooked");
        }
    }
}

// --- the QR code reader ---

/// The Yoko EP3000 QR code reader on COM5 (AMFrameWork's QrReader, bananatools' `board/qr.c`):
/// each command frame (`57 00 cmd ... 00 55 00`: 17 a setting, 18 start decoding, 19 stop) is
/// answered `31 00 00 00 55 00`, success; no code is ever read. Without it: error 8-1 "code
/// reader disconnect", then the boot's network check never ends (error 22-1).
fn qr_reader(packet: &[u8]) -> Vec<u8> {
    let frames = packet.windows(2).filter(|w| w == &[0x57, 0x00]).count().max(1);
    [0x31, 0x00, 0x00, 0x00, 0x55, 0x00].repeat(frames)
}

pub(crate) fn attach(base: usize) {
    // AMFrameWork's backup data (AMFWConfig.ini: F:\amframework\BackupDataA.dat and its mirror on
    // G:): its folders made, else error 21-10 "disk write error"
    for dir in ["F:\\amframework", "G:\\amframework"] {
        if let Err(e) = std::fs::create_dir_all(dir) {
            log!("taiko: {dir}: {e}");
        }
    }
    let amfw = crate::module("AMFrameWork.dll");
    if amfw == 0 {
        log!("taiko: AMFrameWork.dll not loaded, no cabinet devices");
        return;
    }
    for (name, f) in [
        ("nbamUsbFinderInitialize", usb_finder_ok as *const () as usize),
        ("nbamUsbFinderGetSerialNumber", usb_finder_serial as *const () as usize),
    ] {
        if unsafe { iat::hook_module(amfw, "nbamUsbFinder.dll", name, f) }.is_none() {
            log!("taiko: {name} not hooked");
        }
    }
    hook_usio(amfw);
    // the serial ports AMFrameWork opens: the QR code reader on COM5, the others absent
    wal_payload_common::serial::install_in("COM5", qr_reader, &[amfw]);
    match unsafe { iat::hook_module(amfw, "WS2_32.dll", "WSAAddressToStringW", wsa_address_to_string as *const () as usize) } {
        Some(o) => WSA_ADDRESS_TO_STRING.store(o, Ordering::Relaxed),
        None => log!("taiko: WSAAddressToStringW not hooked"),
    }
    if unsafe { iat::hook_module(amfw, "user32.dll", "ExitWindowsEx", exit_windows as *const () as usize) }.is_none() {
        log!("taiko: ExitWindowsEx not hooked");
    }
    for (name, f) in [
        ("XInputGetState", xinput_get_state as *const () as usize),
        ("XInputSetState", xinput_set_state as *const () as usize),
        ("XInputGetCapabilities", xinput_get_capabilities as *const () as usize),
    ] {
        unsafe { iat::hook_module(base, "XINPUT9_1_0.dll", name, f) };
    }
    wal_payload_common::input_filter::init(base, |_| false);

    // the Banapassport reader: the card button, or by itself at the entry screen
    crate::bngrw::init_callbacks(amfw);
    // AMFrameWork's two reader functions the other games do not import (else error 7-1 "card
    // R/W disconnect")
    for (name, f) in [("BngRwGetFwVersion", bngrw_fw_version as *const () as usize), ("BngRwDevReset", bngrw_dev_reset as *const () as usize)] {
        if unsafe { iat::hook_module(amfw, "bngrw.dll", name, f) }.is_none() {
            log!("taiko: {name} not hooked");
        }
    }
    let card = crate::bpreader::player_card_in(CARD_FILE);
    let auto = std::env::var("WAL_NAMCOES3_AUTO_CARD").is_ok_and(|v| v.trim() == "1");
    if auto {
        let _ = AUTO_CARD.set(card);
    }
    std::thread::spawn(move || loop {
        if wal_payload_common::input(0).pressed(button::CARD) {
            crate::bngrw::insert(card, Duration::from_secs(3));
        }
        std::thread::sleep(Duration::from_millis(50));
    });

    // the cabinet authentication and the game server
    crate::amcus::set_identity(crate::amcus::Identity { game_id: GAME_ID, game_cd: GAME_CD, game_ver: (12, 0), serial: SERIAL, scheme: "", path: "", net_id: "" });
    crate::amcus::set_cacfg_version("00.18");
    crate::amcus::settle_idle();
    for module in [base, amfw] {
        match unsafe { iat::hook_module(module, "ole32.dll", "CoCreateInstance", co_create_instance as *const () as usize) } {
            Some(o) => {
                let _ = CO_CREATE_INSTANCE.compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed);
            }
            None => log!("taiko: CoCreateInstance not hooked"),
        }
    }
    match unsafe { iat::hook_ordinal(base, "SSLEAY32.dll", 21, ssl_ctx_set_verify as *const () as usize) } {
        Some(o) => SSL_CTX_SET_VERIFY.store(o, Ordering::Relaxed),
        None => log!("taiko: SSL_CTX_set_verify not hooked, server certificate checked"),
    }
    tls12(base);
    {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        let lua = unsafe { GetModuleHandleW(windows_sys::w!("lua51.dll")) };
        if let Some(f) = unsafe { GetProcAddress(lua, b"lua_tolstring\0".as_ptr()) } {
            LUA_TOLSTRING.store(f as usize, Ordering::Relaxed);
        }
        match unsafe { iat::hook_module(base, "lua51.dll", "lua_error", lua_error as *const () as usize) } {
            Some(o) => LUA_ERROR.store(o, Ordering::Relaxed),
            None => log!("taiko: lua_error not hooked"),
        }
    }
    match unsafe { wal_payload_common::patches::detour(base + 0x552160, &[0x48, 0x89, 0x6c, 0x24, 0x20, 0x48, 0x89, 0x4c, 0x24, 0x08], sound_init as *const () as usize) } {
        Some(t) => SOUND_INIT.store(t, Ordering::Relaxed),
        None => log!("taiko: sound start not hooked"),
    }
    // The cabinet updater (the game's network start: 2 wait, 3, 4 startup authentication, 5 the
    // initial data, telops, folders..., 6 end and the CabinetInfo file saved) goes back to idle
    // (1) after the startup authentication of a cabinet's first boot, its initial data never
    // asked: the boot scene ends on error 22-1 "network auth error", the game offline. Woken
    // again instead (state 2, then 5: `mov ebx, ecx` -> `inc ecx` before its state store).
    crate::patches::patch("cabinet updater after startup", base, 0x42fb7, &[0x8b, 0xd9, 0x89, 0x8e, 0xf0, 0x02, 0x00, 0x00], &[0xff, 0xc1, 0x89, 0x8e, 0xf0, 0x02, 0x00, 0x00]);
    // The boot scene's network check: error 22-1 when the cabinet updater has not ended 3 s
    // after the boot (its timer starts at 0 on a first boot, the updater takes about 10 s with
    // the startup authentication, initial data, telops and folders): the error call removed,
    // the scene waits for the updater's end.
    crate::patches::patch("boot 22-1", base, 0x213e84, &[0xe8, 0x17, 0xb2, 0xe0, 0xff], &[0x90; 5]);
    // Free play: the common option (`WAL_FREEPLAY`, default on; unset: the test mode's setting)
    FREE_PLAY.store(match wal_payload_common::free_play("WAL_NAMCOES3_FREEPLAY") { None => 0, Some(false) => 1, Some(true) => 2 }, Ordering::Relaxed);
    match unsafe { wal_payload_common::patches::detour(base + 0x1f69a0, &[0x48, 0x89, 0x4c, 0x24, 0x08, 0x53, 0x48, 0x83, 0xec, 0x20], is_free_play as *const () as usize) } {
        Some(t) => IS_FREE_PLAY.store(t, Ordering::Relaxed),
        None => log!("taiko: free play not hooked"),
    }
    match unsafe { wal_payload_common::patches::detour(base + 0x216450, &[0x48, 0x8b, 0xc4, 0x55, 0x41, 0x54], scene_loop as *const () as usize) } {
        Some(t) => SCENE_LOOP.store(t, Ordering::Relaxed),
        None => log!("taiko: scene loop not hooked"),
    }
    match unsafe { wal_payload_common::patches::detour(base + 0x1f0a0, &[0x48, 0x83, 0xec, 0x48, 0x44, 0x8b, 0xd2], raise_error as *const () as usize) } {
        Some(t) => RAISE_ERROR.store(t, Ordering::Relaxed),
        None => log!("taiko: error function not hooked"),
    }
    // The device check's dongle authentication: the dongle among the shop's cabinets of the
    // CabinetInfo file (F:, written by MUCHA's cabinet updater, never on a standalone cabinet;
    // the startup authentication's answer adds the dongle to the list in memory only, and the
    // check reads the file's): error 5-51 "first auth error". Passed (`jg` -> `jmp`).
    // The shop's closing time (the test mode's CLOSE TIME SETTING, by default every day at 24:00):
    // near and after it the Banapassport is refused (its icon NG, "communication failed" at the
    // entry), the cabinet closed. The schedule read as OFF (`je` -> `jmp` after its
    // `ScheduleTypeItem` read): a home cabinet open at any hour.
    crate::patches::patch("closing time", base, 0x4bf7d, &[0x0f, 0x84, 0xfb, 0x03, 0x00, 0x00], &[0xe9, 0xfc, 0x03, 0x00, 0x00, 0x90]);
    crate::patches::patch("dongle authentication", base, 0x215d3f, &[0x7f, 0x33], &[0xeb, 0x33]);
    let verbose = std::env::var("WAL_NAMCOES3_SERVER_LOG").is_ok_and(|v| v == "1");
    let name = std::env::var("WAL_NAMCOES3_PROFILE_NAME").ok().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "PLAYER".into());
    wal_namcoes3srv::taiko::start(&crate::amcus::game_server(), SERVER_DIR, &name, |line| log!("{line}"), verbose);
    log!("taiko: cabinet devices ready");
}
