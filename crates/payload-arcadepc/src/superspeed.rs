//! SuperSpeed (Golden Dragon Amusements, 2012, `Bin\Release\SuperSpeed.exe`, Ogre 1.7, Direct3D
//! 9, 32-bit): its cabinet emulated by the payload (`WAL_ARCADEPC_BOARD=superspeed`, x86 build).
//!
//! **The COM1 board** (115200 bauds 8N1): the game asks, the board answers, one transaction at a
//! time (20 ms to answer, 100 ms for the security check). Every packet starts `FF FF 00` and a
//! command byte; checksums are the 8-bit sum of the data bytes after the header.
//! - `CC` (the poll, ~500 per second): answered `DD`, then the steering, the gas and the brake
//!   (16-bit big endian: steering 100 full left, 514 centre, 929 full right; gas 87..876; brake
//!   419..765, the factory ranges of `Media\SuperSpeed\Config\ComSetting.xml`), two button bytes
//!   (active high, below) and the coins inserted since the last report (signed byte), then the
//!   checksum. A frame with an axis over 1050 (steering 1500) is ignored by the game.
//! - `AB 01`: the coins acknowledged (sent after a `DD` with coins): no answer; the board
//!   reports each coin once.
//! - `BB` (four words: the calibration, steering min / max, brake min, gas min) and `AA` (five
//!   output bytes: lamps, motor: the force feedback below): answered `EE 01`. A `BB` left
//!   unanswered counts as a failed security check.
//! - `AF` + 8 random bytes `c` (every 60 s of game time): the board's challenge. The answer is
//!   `AE` + 8 bytes `r` + checksum, `r0` anything, then `r[i] = c[i-1] ^ T[idx(s)]` with
//!   `s = r[i-1]` for the first and `s = r[i-1] ^ c7` after,
//!   `idx(s) = (((s >> 2) + (s >> 6)) & 7) * 8 + ((s + (s >> 4)) & 7)`, `T` the game's 64-byte
//!   table (RVA 0x1c7c18, read from the game). Four failed checks in a row: the game quits.
//!
//! **Force feedback** (`AA`, [`outputs`]): the steering's resistance (o4, 0..200, from the
//! front wheels' load in a race) the centering spring and a damper; the collision jolts (o2) a
//! 120 ms push away from the hit; the vibration motor (o1 bit 1, strength o3: wall hits,
//! landings) a vibration.
//!
//! Buttons (byte 6): `01` menu up, `02` menu right, `04` menu down, `08` menu left, `10` START,
//! `20` VIEW, `40` gear up, `80` gear down; byte 7: `01` the operator's settings menu
//! (SHEZHI), `02` the adjust key (TIAOZHENG). In the menus the gas also confirms.
//!
//! **The USB dongle**: a thread reads the security key about every second and the game quits
//! without it; its comparison (RVA 0x15ca40, `__thiscall`, no stack arguments) answers "key
//! present" (`mov al, 1; ret`).
//!
//! **The display**: Ogre's `Renderers.cfg` (hidden by the profile) is written windowed at the
//! game's 1920x1080 (the profile's `WAL_D3D9_WINDOWED_SIZE` adds that mode to the adapter's
//! list, Ogre refuses a mode it lacks), anti-aliasing off (the renderer breaks with it).
//!
//! **The console**: the engine (`GameEngine_st.dll`) opens a console for its debug output, a
//! window over the game: its `AllocConsole` succeeds without one.
//!
//! **Free play** (`WAL_FREEPLAY`): `<free val>` of `Media\SuperSpeed\Config\GameSetting.xml`,
//! set at each start.
//!
//! Natives: `up down left right` (menu), `start`, `view`, `gearup`, `geardown`, `settings`,
//! `adjust`, `coin`; the wheel `lx`, the gas `accel`, the brake `brake`.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{input, log, send_output, serial};
use wal_protocol::{Axis, output};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};

const PORT: &str = "COM1";

/// The factory ranges (`ComSetting.xml`): steering left / centre / right, gas, brake.
const STEER: (i32, i32, i32) = (100, 514, 929);
const GAS: (i32, i32) = (87, 876);
const BRAKE: (i32, i32) = (419, 765);

/// The board's challenge table in the game (RVA).
const TABLE_RVA: usize = 0x1C_7C18;
/// The first bytes of that table (to check it is SuperSpeed's).
const TABLE_START: [u8; 4] = [0x67, 0x8A, 0x96, 0xC3];

/// The dongle's comparison (RVA, its prologue).
const DONGLE_RVA: usize = 0x15_CA40;
const DONGLE_CODE: [u8; 6] = [0x55, 0x8B, 0xEC, 0x83, 0xEC, 0x78];

#[derive(Clone, Copy, PartialEq)]
enum Native {
    /// A button: its byte (0 or 1 of the two) and bit.
    Button(usize, u8),
    Coin,
}

const NATIVES: &[(&str, Native)] = &[
    ("up", Native::Button(0, 0x01)),
    ("right", Native::Button(0, 0x02)),
    ("down", Native::Button(0, 0x04)),
    ("left", Native::Button(0, 0x08)),
    ("start", Native::Button(0, 0x10)),
    ("view", Native::Button(0, 0x20)),
    ("gearup", Native::Button(0, 0x40)),
    ("geardown", Native::Button(0, 0x80)),
    ("settings", Native::Button(1, 0x01)),
    ("adjust", Native::Button(1, 0x02)),
    ("coin", Native::Coin),
];

/// The panel: b1 view, b2 START, b3 gear up, b4 gear down; the d-pad the menus; service the
/// adjust key, test the settings menu.
const DEFAULTS: &[(&str, &str)] = &[
    ("start", "start"),
    ("b1", "view"),
    ("b2", "start"),
    ("b3", "gearup"),
    ("b4", "geardown"),
    ("up", "up"),
    ("down", "down"),
    ("left", "left"),
    ("right", "right"),
    ("coin", "coin"),
    ("service", "adjust"),
    ("test", "settings"),
];

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

fn sum(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |s, b| s.wrapping_add(*b))
}

/// A board packet: the header, the command, the data and their checksum.
fn packet(command: u8, data: &[u8]) -> Vec<u8> {
    let mut p = vec![0xFF, 0xFF, 0x00, command];
    p.extend_from_slice(data);
    p.push(sum(data));
    p
}

/// Coins inserted, not reported yet; the coin button's last state.
static COINS: AtomicU32 = AtomicU32::new(0);
static COIN_HELD: Mutex<bool> = Mutex::new(false);
static POLLS: AtomicU64 = AtomicU64::new(0);
/// The game's challenge table (address), 0 when not SuperSpeed's.
static TABLE: AtomicUsize = AtomicUsize::new(0);

/// The poll's answer: the axes, the buttons, the coins.
fn report() -> Vec<u8> {
    let stick = input(0);
    let lx = stick.axis(Axis::LeftX) as i32;
    let steer = if lx < 0 { STEER.1 + (STEER.1 - STEER.0) * lx / 32767 } else { STEER.1 + (STEER.2 - STEER.1) * lx / 32767 };
    let pedal = |a: Axis, (min, max): (i32, i32)| min + (max - min) * (stick.axis(a).max(0) as i32) / 32767;
    let (gas, brake) = (pedal(Axis::Accel, GAS), pedal(Axis::Brake, BRAKE));
    let mut buttons = [0u8; 2];
    let mut coin = false;
    map().for_each_pressed(&stick, |n| match n {
        Native::Button(at, bit) => buttons[at] |= bit,
        Native::Coin => coin = true,
    });
    {
        let mut held = COIN_HELD.lock().unwrap();
        if coin && !*held {
            COINS.fetch_add(1, Ordering::Relaxed);
        }
        *held = coin;
    }
    let coins = COINS.swap(0, Ordering::Relaxed).min(0x7F) as u8;
    if coins != 0 {
        log!("superspeed: {coins} coin(s)");
    }
    let mut data = Vec::with_capacity(9);
    for v in [steer, gas, brake] {
        data.extend_from_slice(&(v.clamp(0, 1023) as u16).to_be_bytes());
    }
    data.extend_from_slice(&buttons);
    data.push(coins);
    if POLLS.fetch_add(1, Ordering::Relaxed) == 0 {
        log!("superspeed: first poll answered");
    }
    packet(0xDD, &data)
}

/// The table index of a byte of the answer.
fn index(s: u8) -> usize {
    ((((s >> 2).wrapping_add(s >> 6)) & 7) as usize) * 8 + ((s.wrapping_add(s >> 4)) & 7) as usize
}

/// The answer to the board's challenge `c` with the table `t`.
fn answer(c: &[u8; 8], t: &[u8; 64]) -> [u8; 8] {
    let mut r = [0u8; 8];
    let mut s = r[0];
    for i in 1..8 {
        r[i] = c[i - 1] ^ t[index(s)];
        s = r[i] ^ c[7];
    }
    r
}

/// The game's own check of an answer (`0x4d38b0`), to log a wrong one.
fn check(c: &[u8; 8], r: &[u8; 8], t: &[u8; 64]) -> bool {
    let mut s = r[0];
    for i in 1..8 {
        if r[i] != c[i - 1] ^ t[index(s)] {
            return false;
        }
        s = r[i] ^ c[7];
    }
    true
}

fn challenge(c: &[u8; 8]) -> Vec<u8> {
    let at = TABLE.load(Ordering::Relaxed);
    if at == 0 {
        log!("superspeed: security check: no table, unanswered");
        return Vec::new();
    }
    let t: &[u8; 64] = unsafe { &*(at as *const [u8; 64]) };
    let r = answer(c, t);
    log!("superspeed: security check {c:02X?} answered {r:02X?}{}", if check(c, &r, t) { "" } else { " (WRONG)" });
    packet(0xAE, &r)
}

/// The last output bytes (`AA`).
static OUTPUTS: Mutex<[u8; 5]> = Mutex::new([0; 5]);

/// The force feedback state: the spring sent (and when), the collision kick's end.
struct Ffb {
    spring: i32,
    sent: Option<Instant>,
    kick_end: Option<Instant>,
    /// The last kick (its byte) and when: the game sends the same jolt in two packets.
    last_kick: (u8, Instant),
    vibration: i32,
}

static FFB: Mutex<Option<Ffb>> = Mutex::new(None);

/// How long a collision kick pushes the wheel.
const KICK: Duration = Duration::from_millis(120);

fn ffb<R>(f: impl FnOnce(&mut Ffb) -> R) -> R {
    let mut guard = FFB.lock().unwrap();
    let state = guard.get_or_insert_with(|| Ffb {
        spring: -1,
        sent: None,
        kick_end: None,
        last_kick: (0, Instant::now()),
        vibration: 0,
    });
    f(state)
}

/// The game's outputs (`AA`): `o0` the lamps (bit 6 the brake lamp, bit 4 START), `o1` bit 1
/// the vibration motor (a wall hit 0.3 s, a landing 0.2 s) at strength `o3` (0..255), `o2` a
/// collision jolt (low nibble 1..3 a hit on the right, high nibble on the left: the level), `o4`
/// the steering's resistance (0..200: 20 at rest, 110..190 in a race with Friction 5, from the
/// front wheels' load). `WAL_SUPERSPEED_OUTPUT_LOG=1` logs their changes.
fn outputs(o: [u8; 5]) {
    static LOG: OnceLock<bool> = OnceLock::new();
    {
        let mut last = OUTPUTS.lock().unwrap();
        if *last != o && *LOG.get_or_init(|| std::env::var("WAL_SUPERSPEED_OUTPUT_LOG").is_ok_and(|v| v.trim() == "1")) {
            log!("superspeed: outputs {o:02X?}");
        }
        *last = o;
    }
    ffb(|f| {
        // the motor's resistance: the centering spring and a damper
        let spring = o[4].min(200) as i32 * output::FFB_MAX / 200;
        if spring != f.spring {
            f.spring = spring;
            f.sent = Some(Instant::now());
            send_output(0, output::FFB_SPRING, spring);
            send_output(0, output::FFB_DAMPER, spring / 2);
        }
        // the vibration motor
        let vibration = if o[1] & 0x02 != 0 { o[3] as i32 * output::FFB_MAX / 255 } else { 0 };
        if vibration != f.vibration {
            if f.vibration == 0 {
                send_output(0, output::FFB_VIBRATION_PERIOD, 40);
            }
            f.vibration = vibration;
            send_output(0, output::FFB_VIBRATION, vibration);
        }
        // a collision jolt, once per jolt (the game repeats it in the next packet)
        let jolt = o[2];
        if jolt != 0 && !(f.last_kick.0 == jolt && f.last_kick.1.elapsed() < Duration::from_millis(150)) {
            f.last_kick = (jolt, Instant::now());
            let (level, right_hit) = if jolt & 0x0F != 0 { ((jolt & 0x0F) as i32, true) } else { ((jolt >> 4) as i32, false) };
            // pushed away from the hit
            let force = level.min(3) * output::FFB_MAX / 3 * if right_hit { -1 } else { 1 };
            send_output(0, output::FFB_CONSTANT, force);
            f.kick_end = Some(Instant::now() + KICK);
        }
    });
}

/// Ends the collision kick; the spring sent again every second (a launcher connecting late).
/// Called on each poll.
fn ffb_tick() {
    ffb(|f| {
        if f.kick_end.is_some_and(|end| Instant::now() >= end) {
            f.kick_end = None;
            send_output(0, output::FFB_CONSTANT, 0);
        }
        if f.sent.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            // before the game's first outputs: its resting resistance (20 of 200)
            if f.spring < 0 {
                f.spring = 20 * output::FFB_MAX / 200;
            }
            f.sent = Some(Instant::now());
            send_output(0, output::FFB_SPRING, f.spring);
            send_output(0, output::FFB_DAMPER, f.spring / 2);
        }
    });
}

/// The bytes the game wrote, not a whole packet yet.
static RX: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// The game's packets; their answers.
fn handle(data: &[u8]) -> Vec<u8> {
    let mut rx = RX.lock().unwrap();
    rx.extend_from_slice(data);
    let mut reply = Vec::new();
    loop {
        while rx.len() >= 3 && rx[..3] != [0xFF, 0xFF, 0x00] {
            rx.remove(0);
        }
        if rx.len() < 4 {
            break;
        }
        // the packet's length: the header and command, the data, the checksum
        let len = match rx[3] {
            0xCC => 4,
            0xAB => 5,
            0xAA => 10,
            0xBB => 13,
            0xAF => 13,
            other => {
                log!("superspeed: unknown command {other:02X}");
                rx.drain(..4);
                continue;
            }
        };
        if rx.len() < len {
            break;
        }
        let p: Vec<u8> = rx.drain(..len).collect();
        match p[3] {
            0xCC => {
                ffb_tick();
                reply.extend(report());
            }
            0xAB => {}
            0xBB => {
                let w: Vec<u16> = p[4..12].chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                log!("superspeed: calibration {w:?}");
                reply.extend([0xFF, 0xFF, 0x00, 0xEE, 0x01]);
            }
            0xAA => {
                outputs(p[4..9].try_into().unwrap());
                reply.extend([0xFF, 0xFF, 0x00, 0xEE, 0x01]);
            }
            0xAF => reply.extend(challenge(p[4..12].try_into().unwrap())),
            _ => {}
        }
    }
    reply
}

/// Writes `code` at `at` if `expected` is there.
fn patch(name: &str, at: usize, expected: &[u8], code: &[u8]) {
    let current = unsafe { std::slice::from_raw_parts_mut(at as *mut u8, expected.len()) };
    if current != expected {
        log!("superspeed: {name}: not the expected code ({current:02X?}), left alone");
        return;
    }
    let mut old = 0;
    unsafe {
        VirtualProtect(at as *const _, code.len(), PAGE_EXECUTE_READWRITE, &mut old);
        std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len());
        VirtualProtect(at as *const _, code.len(), old, &mut old);
    }
    log!("superspeed: {name} patched");
}

/// `AllocConsole` of the game's engine (`GameEngine_st.dll`, its debug output): no console window
/// over the game.
unsafe extern "system" fn alloc_console() -> i32 {
    1
}

/// Ogre's `Renderers.cfg`: windowed at the game's 1920x1080, no anti-aliasing (the profile
/// hides the dump's, full screen).
fn renderers() {
    let vsync = std::env::var("WAL_SUPERSPEED_VSYNC").map_or(true, |v| v.trim() != "0");
    let text = format!(
        "Render System=Direct3D9 Rendering Subsystem\r\n\r\n[Direct3D9 Rendering Subsystem]\r\n\
         Allow NVPerfHUD=No\r\nFSAA=0\r\nFloating-point mode=Fastest\r\nFull Screen=No\r\n\
         Resource Creation Policy=Create on all devices\r\nVSync={}\r\nVSync Interval=1\r\n\
         Video Mode=1920 x 1080 @ 32-bit colour\r\nsRGB Gamma Conversion=No\r\n",
        if vsync { "Yes" } else { "No" }
    );
    if let Err(e) = std::fs::write("Renderers.cfg", text) {
        log!("superspeed: Renderers.cfg not written: {e}");
    }
}

/// The free play option: `<free val>` of GameSetting.xml.
fn free_play() {
    let Some(free) = wal_payload_common::free_play("WAL_ARCADEPC_FREEPLAY") else { return };
    let path = "..\\..\\Media\\SuperSpeed\\Config\\GameSetting.xml";
    let Ok(text) = std::fs::read_to_string(path) else {
        log!("superspeed: {path} not found, free play left to the game's settings");
        return;
    };
    let Some(start) = text.find("<free val=\"").map(|i| i + "<free val=\"".len()) else { return };
    let Some(end) = text[start..].find('"').map(|i| start + i) else { return };
    let wanted = if free { "1" } else { "0" };
    if &text[start..end] == wanted {
        return;
    }
    let new = format!("{}{wanted}{}", &text[..start], &text[end..]);
    match std::fs::write(path, new) {
        Ok(()) => log!("superspeed: free play {free}"),
        Err(e) => log!("superspeed: {path} not written: {e}"),
    }
}

pub fn init() {
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    patch("dongle check", exe + DONGLE_RVA, &DONGLE_CODE, &[0xB0, 0x01, 0xC3, 0x90, 0x90, 0x90]);
    let table = exe + TABLE_RVA;
    if unsafe { std::slice::from_raw_parts(table as *const u8, 4) } == TABLE_START {
        TABLE.store(table, Ordering::Relaxed);
    } else {
        log!("superspeed: not SuperSpeed's challenge table");
    }
    let engine = unsafe { GetModuleHandleW(windows_sys::w!("GameEngine_st.dll")) } as usize;
    if engine == 0 || unsafe { wal_payload_common::iat::hook_module(engine, "kernel32.dll", "AllocConsole", alloc_console as *const () as usize) }.is_none() {
        log!("superspeed: the engine's AllocConsole not hooked");
    }
    renderers();
    free_play();
    // the real keyboard and mouse never reach the game's window messages
    wal_payload_common::input_filter::init(exe, |_| false);
    serial::install(PORT, handle);
    log!("superspeed: COM1 board, dongle present");
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: [u8; 64] = [
        0x67, 0x8A, 0x96, 0xC3, 0xDA, 0x43, 0xAD, 0x02, 0x2B, 0xBC, 0xEF, 0xB1, 0x02, 0x62, 0x83, 0x72, 0x72, 0xE2, 0xFA, 0x91, 0xFE, 0xB0,
        0xF6, 0x52, 0xD5, 0x3A, 0x20, 0x78, 0x78, 0x1E, 0x86, 0x42, 0xFB, 0xB8, 0xCC, 0xB6, 0xB8, 0x6B, 0x75, 0xD2, 0xDB, 0x32, 0xA2, 0xB8,
        0x4F, 0x82, 0x61, 0x92, 0x26, 0x90, 0x85, 0x9B, 0x41, 0x09, 0x15, 0x52, 0xFC, 0xE5, 0xCC, 0x00, 0xCC, 0xD3, 0x49, 0xF2,
    ];

    #[test]
    fn challenge_answer() {
        let c = [1, 2, 3, 4, 5, 6, 7, 8];
        let r = answer(&c, &T);
        assert!(check(&c, &r, &T));
        assert_eq!(packet(0xAE, &r), [0xFF, 0xFF, 0x00, 0xAE, 0x00, 0x66, 0xBA, 0x0A, 0x92, 0xC6, 0x83, 0xB1, 0xB6]);
    }

    #[test]
    fn poll_checksum() {
        assert_eq!(sum(&[0x02, 0x02, 0x00, 0x57, 0x01, 0xA3, 0x00, 0x00, 0x00]), 0xFF);
    }
}
