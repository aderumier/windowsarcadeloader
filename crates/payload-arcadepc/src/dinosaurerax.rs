//! Dinosaur Era X-Treme (`DinosaurEraX.exe`, Unity 5.6, Mono, 32-bit), the four water guns
//! cabinet: `WAL_ARCADEPC_BOARD=dinosaurerax`.
//!
//! The game's hardware, its own code (`BackstageFramework`), reaches it through Mono's
//! `DllImport`s (`payload-common`'s `mono_imports.rs`), resolved to the payload's:
//!
//! - **Board search** (`BoysUSB.dll`, hidapi: `hid_open`, `hid_close`): the boot loader
//!   (`BootLoaderBuilder.UartHandle`) opens each board it knows and copies the settings of the
//!   one found (`StreamingAssets/BackstageSetting/Uart/UartSetting_<n>`) over the board's
//!   (`Uart/Uart_*.ini`). Only the second (`0483:5750`, the dump's own settings) answers: the
//!   copy changes nothing.
//! - **Board** (`TOPUSB.dll`: `USB_Routine`, `CloseUSB`, stdcall): 32-byte reports, `AA`, the
//!   inputs at `Uart_ReadSetting.ini`'s places (bit n of a byte: `1 << (n - 1)`), the frame
//!   count at 30, the sum's complement of the bytes before at 31. Byte 1 the operator's keys
//!   (menu / down 4, up 3, right 2, left / OK / service coin 1), byte 2 the water levels (low
//!   water warning off 8, normal 6), then each player's six bytes from 3: its coin (8) and start
//!   (7), its gun's two potentiometers (16 bits each, big endian). The PC's reports (the places of
//!   `Uart_WriteSetting.ini`): each player's water guns, gun and start lamps, gun shaker and
//!   seat motors, the fog, to the network outputs.
//! - **Guns.** The potentiometers go through the gun calibration of `GunAdjustData.ini`
//!   (`UartADData<n>`: the service menu's 13 points, at +-70 % of the screen): the profile's
//!   file is a linear one (point (u, v) at `2048 + 1000 u`, `2048 + 1000 v`), so each gun's place
//!   on the picture is sent as `2048 + 1000 (2x - 1) / 0.7` (y from the bottom).
//! - **Triggers.** The board has no trigger (the cabinet's guns shoot water); the game shoots
//!   while its debug key is held (`HandleKeyboardInput`, `SoftDebugKey.PlayerShootButtonKey`:
//!   Z X C V). `HandleKeyboardInput.ReceiveInput` is replaced: those keys are the players'
//!   triggers, the other keys never pressed (the real keyboard is filtered).
//! - **Dongle.** The developer's switch `C:\Boys` (the HASP retool request and the licence time
//!   skipped): the payload creates it.
//! - **Free play** (`WAL_FREEPLAY`): `Value_FreeGame` of the operator menu's database
//!   (`BackstageDataBase.db`, `GlobalSettingTable`), set through the game's own `sqlite3.dll`.
//!
//! Natives: `trigger start coin` (each player), `menu up left right` (the operator's; left is
//! the menu's OK).

use std::ffi::{c_char, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::mono::{P, mono};
use wal_payload_common::{gun, input, log, mono_imports, outputs};

const PLAYERS: usize = 4;
const REPORT: usize = 32;
/// The board the payload is (`UartProtocol.GetIDList`'s second: the dump's settings).
const VENDOR: i32 = 0x0483;
const PRODUCT: i32 = 0x5750;
/// The calibration's points (the service menu's, at +-`SCALE` of the screen) and the profile's
/// linear potentiometer values for them.
const SCALE: f32 = 0.7;
const AD_CENTRE: f32 = 2048.0;
const AD_SPAN: f32 = 1000.0;

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Trigger,
    Start,
    Coin,
    /// An operator's key: its bit of byte 1.
    Key(u8),
}

const NATIVES: &[(&str, Native)] = &[
    ("trigger", Native::Trigger),
    ("start", Native::Start),
    ("coin", Native::Coin),
    ("menu", Native::Key(0x08)),
    ("up", Native::Key(0x04)),
    ("right", Native::Key(0x02)),
    ("left", Native::Key(0x01)),
];

const DEFAULTS: &[(&str, &str)] = &[
    ("b1", "trigger"),
    ("start", "start"),
    ("coin", "coin"),
    ("test", "menu"),
    ("service", "left"),
    ("down", "menu"),
    ("up", "up"),
    ("left", "left"),
    ("right", "right"),
];

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

// The board

static FRAMES: AtomicU8 = AtomicU8::new(0);
/// Each gun's potentiometers last sent, `x << 16 | y` (0: none yet), kept while it points off
/// the picture.
static AIM: [AtomicU32; PLAYERS] = [const { AtomicU32::new(0) }; PLAYERS];

/// The potentiometers' value for a place on the picture (`f`: 0..1 from the left / top).
fn ad(f: f32, up: bool) -> u16 {
    let percent = (2.0 * f - 1.0) / SCALE * if up { -1.0 } else { 1.0 };
    (AD_CENTRE + AD_SPAN * percent).round().clamp(0.0, 65535.0) as u16
}

/// Player `player`'s potentiometers (x, y).
fn aim(player: usize) -> (u16, u16) {
    if let Some((x, y)) = gun::gun_of_player_in_picture(player) {
        let (x, y) = (ad(x, false), ad(y, true));
        AIM[player].store((x as u32) << 16 | y as u32, Ordering::Relaxed);
        return (x, y);
    }
    let v = AIM[player].load(Ordering::Relaxed);
    if v == 0 {
        return (AD_CENTRE as u16, AD_CENTRE as u16);
    }
    ((v >> 16) as u16, v as u16)
}

/// The board's report: the inputs now.
fn report() -> [u8; REPORT] {
    let mut r = [0u8; REPORT];
    r[0] = 0xAA;
    // the water tank: no low water warning, the level normal
    r[2] = 0x80 | 0x20;
    for player in 0..PLAYERS {
        let at = 3 + 6 * player;
        map().for_each_pressed(&input(player), |n| match n {
            Native::Coin => r[at] |= 0x80,
            Native::Start => r[at] |= 0x40,
            Native::Key(key) if player == 0 => r[1] |= key,
            _ => {}
        });
        let (x, y) = aim(player);
        r[at + 1..at + 3].copy_from_slice(&x.to_be_bytes());
        r[at + 3..at + 5].copy_from_slice(&y.to_be_bytes());
    }
    r[30] = FRAMES.fetch_add(1, Ordering::Relaxed);
    r[31] = !r[..31].iter().fold(0u8, |a, b| a.wrapping_add(*b));
    r
}

/// The PC's report to the network outputs (`Uart_WriteSetting.ini`'s places).
fn write_outputs(w: &[u8]) {
    const P: [&str; PLAYERS] = ["P1", "P2", "P3", "P4"];
    for (i, p) in P.iter().enumerate() {
        let bits = w[6 + 5 * i];
        outputs::set(&format!("{p}_WaterFire"), (bits & 0xC0 != 0) as i32);
        outputs::set(&format!("{p}_LmpGun"), (bits & 0x20 != 0) as i32);
        outputs::set(&format!("{p}_LmpStart"), (bits & 0x10 != 0) as i32);
        let motor = w[8 + 5 * i];
        outputs::set(&format!("{p}_GunMotor"), motor as i32);
        outputs::set(&format!("{p}_CtmRecoil"), (motor != 0) as i32);
        outputs::set(&format!("{p}_SeatMotor"), w[9 + 5 * i] as i32);
    }
    outputs::set("WaterFog", (w[2] & 0x80 != 0) as i32);
    outputs::set("MachineTopLight", (w[2] & 0x10 != 0) as i32);
}

/// `USB_Routine(write, read, vendor, product, length, handle)`: one exchange, 1 when the board
/// answered.
extern "system" fn usb_routine(write: *const u8, read: *mut u8, vendor: i32, product: i32, length: i32, _handle: *mut i32) -> i32 {
    if (vendor, product) != (VENDOR, PRODUCT) || read.is_null() || length <= 0 {
        return 0;
    }
    let n = (length as usize).min(REPORT);
    if !write.is_null() && n == REPORT && outputs::enabled() {
        write_outputs(unsafe { std::slice::from_raw_parts(write, REPORT) });
    }
    let r = report();
    unsafe { std::ptr::copy_nonoverlapping(r.as_ptr(), read, n) };
    1
}

extern "system" fn close_usb(_handle: i32) {}

/// The device `hid_open` gives: any non-null pointer.
static DEVICE: u8 = 0;

extern "C" fn hid_open(vendor: u16, product: u16, _serial: *const c_void) -> *const c_void {
    if (vendor as i32, product as i32) == (VENDOR, PRODUCT) {
        log!("dinosaurerax: hid_open {vendor:04X}:{product:04X}: the board");
        &DEVICE as *const u8 as *const c_void
    } else {
        std::ptr::null()
    }
}

extern "C" fn hid_close(_device: *const c_void) {}

fn resolve(name: &str, module: &str) -> Option<usize> {
    let f = |f: usize| Some(f);
    match (module, name) {
        ("topusb.dll", "USB_Routine") => f(usb_routine as *const () as usize),
        ("topusb.dll", "CloseUSB") => f(close_usb as *const () as usize),
        ("boysusb.dll", "hid_open") => f(hid_open as *const () as usize),
        ("boysusb.dll", "hid_close") => f(hid_close as *const () as usize),
        _ => None,
    }
}

// The triggers: the game's debug keys

/// `HandleKeyboardInput.SoftKey`'s offset.
static SOFT_KEY: AtomicUsize = AtomicUsize::new(0);

/// `SoftDebugKey.PlayerShootButtonKey`: Unity's `KeyCode`s of Z, X, C, V.
const SHOOT_KEYS: [i32; PLAYERS] = [122, 120, 99, 118];

/// `HandleKeyboardInput.ReceiveInput()`: a shoot key is its player's trigger.
extern "C" fn receive_input(this: *const u8) -> i32 {
    let key = unsafe { *(this.add(SOFT_KEY.load(Ordering::Relaxed)) as *const i32) };
    let Some(player) = SHOOT_KEYS.iter().position(|k| *k == key) else { return 0 };
    let mut held = false;
    map().for_each_pressed(&input(player), |n| held |= n == Native::Trigger);
    held as i32
}

/// Once Mono has loaded the game: `HandleKeyboardInput.ReceiveInput` replaced.
fn mono_hooks() {
    let start = Instant::now();
    let (m, image) = loop {
        // mono.dll is loaded before Unity starts it: its images only after the root domain
        if let Some(m) = mono().filter(|m| !m.domain().is_null()) {
            let image = m.image("Assembly-CSharp");
            if !image.is_null() {
                break (m, image);
            }
        }
        if start.elapsed() > Duration::from_secs(120) {
            log!("dinosaurerax: Assembly-CSharp not loaded: no triggers");
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    // attached from a thread started now: this mono.dll crashes attaching a thread created
    // before its garbage collector started
    let image = image as usize;
    let _ = std::thread::spawn(move || {
        let image = image as P;
        if !m.attach() {
            log!("dinosaurerax: Mono thread attach failed: no triggers");
            return;
        }
        let class = m.class(image, "", "HandleKeyboardInput");
        let field = m.field(class, "SoftKey");
        if field.is_null() {
            log!("dinosaurerax: HandleKeyboardInput.SoftKey not found: no triggers");
            return;
        }
        SOFT_KEY.store(m.offset(field), Ordering::Relaxed);
        let ok = m.replace(m.method(class, "ReceiveInput", 0), receive_input as *const () as usize);
        log!("dinosaurerax: HandleKeyboardInput.ReceiveInput {}", if ok { "replaced: the triggers" } else { "not replaced: no triggers" });
    })
    .join();
}

// Free play

type Open = unsafe extern "C" fn(*const c_char, *mut *mut c_void) -> i32;
type Exec = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_void, *const c_void, *mut *mut c_char) -> i32;
type Close = unsafe extern "C" fn(*mut c_void) -> i32;

/// `Value_FreeGame` of the operator menu's settings, through the game's `sqlite3.dll`.
fn free_play() {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    const DB: &std::ffi::CStr = c"DinosaurEraX_Data/StreamingAssets/BackstageSetting/BackstageDataBase.db";
    let Some(free) = wal_payload_common::free_play("WAL_DINOSAURERAX_FREEPLAY") else { return };
    let path: Vec<u16> = "DinosaurEraX_Data\\Plugins\\sqlite3.dll\0".encode_utf16().collect();
    let lib = unsafe { LoadLibraryW(path.as_ptr()) };
    if lib.is_null() {
        log!("dinosaurerax: sqlite3.dll not loaded: free play left to the game");
        return;
    }
    let get = |name: &std::ffi::CStr| unsafe { GetProcAddress(lib, name.as_ptr().cast()) };
    let (Some(open), Some(exec), Some(close)) = (get(c"sqlite3_open"), get(c"sqlite3_exec"), get(c"sqlite3_close")) else {
        log!("dinosaurerax: sqlite3.dll's functions not found: free play left to the game");
        return;
    };
    let (open, exec, close): (Open, Exec, Close) = unsafe { (std::mem::transmute(open), std::mem::transmute(exec), std::mem::transmute(close)) };
    let sql = format!("UPDATE GlobalSettingTable SET Name1 = '{}' WHERE Key0 = 'Value_FreeGame';\0", free as u8);
    let mut db = std::ptr::null_mut();
    let rc = unsafe { open(DB.as_ptr(), &mut db) };
    if rc != 0 || db.is_null() {
        log!("dinosaurerax: the settings database not opened ({rc}): free play left to the game");
        return;
    }
    let rc = unsafe { exec(db, sql.as_ptr().cast(), std::ptr::null(), std::ptr::null(), std::ptr::null_mut()) };
    unsafe { close(db) };
    log!("dinosaurerax: free play {} ({rc})", if free { "on" } else { "off" });
}

/// A screen not 16:9 (before `payload-common` starts): the game, laid out for 16:9 (its
/// interface, the gun calibration), gets a desktop of the screen's largest 16:9 rectangle (the
/// profile's `{aspect_width}` x `{aspect_height}` full screen), fitted on the screen and
/// stretched over it with KEEP ASPECT RATIO off (`WAL_DESKTOP_SIZE`, `WAL_DESKTOP_STRETCH`).
pub fn prepare() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    if sw <= 0 || sh <= 0 || sw * 9 == sh * 16 {
        return;
    }
    let (w, h) = if sw * 9 > sh * 16 { (sh * 16 / 9, sh) } else { (sw, sw * 9 / 16) };
    unsafe {
        std::env::set_var("WAL_DESKTOP_SIZE", format!("{w}x{h}"));
        std::env::set_var("WAL_DESKTOP_STRETCH", "1");
    }
}

pub fn init() {
    // the developer's switch: no dongle, no licence time
    if std::fs::metadata("C:\\Boys").is_err() {
        match std::fs::write("C:\\Boys", b"") {
            Ok(()) => log!("dinosaurerax: C:\\Boys created"),
            Err(e) => log!("dinosaurerax: C:\\Boys: {e}"),
        }
    }
    free_play();
    mono_imports::hook(resolve);
    std::thread::spawn(mono_hooks);
    log!("dinosaurerax: board (TOPUSB), four water guns");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn potentiometers() {
        // the picture's centre, the calibration's corners (+-70 %), its edges
        assert_eq!(ad(0.5, false), 2048);
        assert_eq!(ad(0.15, false), 1048);
        assert_eq!(ad(0.85, true), 1048);
        assert_eq!(ad(0.0, false), 619);
        assert_eq!(ad(0.0, true), 3477);
    }
}
