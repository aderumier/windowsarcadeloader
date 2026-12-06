//! MOCAP SPORTS (IMS, ims.exe 2009-11-05): boxing, tennis and baseball with two motion
//! controllers. The payload is the game's `libacio.dll`: the card readers (`icca.rs`) and the
//! two IMSI controllers (ACIO nodes 0x10 player 1, 0x11 player 2: a stick, two buttons, a
//! 2-axis rate sensor and a 3-axis motion sensor). The game also loads `dllibacio.dll`
//! (`LoadLibraryW` + `GetProcAddress`), its HBHI board's bus (test, service, coins, the
//! players' START, security plug): that load gets this DLL too (`hbhi.rs`, [`packet`]). Its
//! `libbms.dll` imports (the BM-System client) are pointed at this DLL's functions (`bms.rs`).
//!
//! The IMSI status (`ac_io_imsi_get_control_status_buffer(node, buf)`, 0x30 bytes): +4 bit
//! 0x40 button 1, +6 bit 0x40 button 2; +0xa/+0xb the stick's x/y (u8, centre measured at boot,
//! the default calibration's range 0x59..0xa4 / 0x64..0xa5); +0xc/+0xd the rate sensor (u8,
//! centre measured at boot); +0x10/+0x14/+0x18 the motion sensor's x, z and y (i32, 1/2048
//! units). The boot measures the centres from 10 steady polls (60 s, error otherwise): at rest
//! every value stays constant.
//!
//! The motion sensor is an accelerometer (2048 = 1 g). A swing is its high-passed value
//! (`f = 0.9 f + delta / 2048`, per poll) past 1.0 on one axis (ims.exe 0x4b6b00): x+ 0x01
//! (overhand throw: pitch, serve), y+ 0x04 (upward swing), z+ 0x10 / z- 0x20 (forehand /
//! backhand: bat swing, punches); the sports also read the absolute values (0x472560: swing
//! strength), the menus a forward push (x >= 0.5 g for 5 polls, 0x4dc6f0: next item). A
//! gesture button sends one acceleration pulse on its axis ([`pulse`]).
//!
//! The stick spans the game's calibration (setting.dat's, read from its controller objects): the
//! dump's 0x1c..0xe4 is wider than the defaults, its menus move past 65% of it.
//!
//! The boot: the JOYSTICK CALIBRATION check (setting.dat's calibrated flag, error 0x35), the
//! CLOCK check (the operator's clock, error 0x3e; the PC's clock is the host's) and the SYSTEM
//! DATA CHECKs 1 (ims.exe's own SHA-1 trailer) and 2 (ValidCheck.dat's file hashes, minutes)
//! are passed. The sound setup reads each wave device's volume with the device's number as its
//! handle (`waveOutGetVolume(0)`), which Wine refuses: the boot failed and its cleanup crashed.
//! The game's wave volume calls are answered here (the PC's volume never touched).
//!
//! Native inputs for `native_map`: `test service coin start button1 button2 forehand backhand
//! overhand upswing up down left right` (players 1 and 2).

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{iat, log};
use wal_protocol::Axis;
use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static MODULE: AtomicUsize = AtomicUsize::new(0);
static ORIG_LOAD_LIBRARY_W: AtomicUsize = AtomicUsize::new(0);

/// ims.exe's CLOCK check (`jne` at 0x4cdf62): the build this module knows.
const CLOCK_CHECK: usize = 0x4cdf62;

/// ims.exe (its build: the CLOCK check's code).
pub fn detected() -> bool {
    if !crate::file_name(std::ptr::null_mut()).eq_ignore_ascii_case("ims.exe") {
        return false;
    }
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    exe == 0x400000 && unsafe { std::slice::from_raw_parts(CLOCK_CHECK as *const u8, 2) } == [0x75, 0xe2]
}

pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Test,
    Service,
    Coin,
    Start,
    Button1,
    Button2,
    /// A swing: its index in [`SWINGS`].
    Swing(usize),
    Up,
    Down,
    Left,
    Right,
}

const NATIVES: &[(&str, Native)] = &[
    ("test", Native::Test),
    ("service", Native::Service),
    ("coin", Native::Coin),
    ("start", Native::Start),
    ("button1", Native::Button1),
    ("button2", Native::Button2),
    ("forehand", Native::Swing(0)),
    ("backhand", Native::Swing(1)),
    ("overhand", Native::Swing(2)),
    ("upswing", Native::Swing(3)),
    ("up", Native::Up),
    ("down", Native::Down),
    ("left", Native::Left),
    ("right", Native::Right),
];

/// The virtual stick: b1-b4 (top row) the four swings, b5/b6 the controller's buttons.
const DEFAULT_MAP: &[(&str, &str)] = &[
    ("test", "test"),
    ("service", "service"),
    ("coin", "coin"),
    ("start", "start"),
    ("up", "up"),
    ("down", "down"),
    ("left", "left"),
    ("right", "right"),
    ("b1", "forehand"),
    ("b2", "backhand"),
    ("b3", "overhand"),
    ("b4", "upswing"),
    ("b5", "button1"),
    ("b6", "button2"),
];

/// The swings: the motion sensor's axis (0 x, 1 z, 2 y: status +0x10, +0x14, +0x18) and the
/// direction.
const SWINGS: [(usize, i32); 4] = [(1, 1), (1, -1), (0, 1), (2, 1)];
/// A swing's acceleration pulse (2048 = 1 g): up in [`RISE`] polls (the high-passed value past
/// 1.0 at once), held [`HOLD`] polls, back to rest in [`FALL`] (slow enough for the high-passed
/// value to stay above -1.0: no opposite swing read). At rest every axis reads 0 (the game
/// reads `|x| + |y| + |z| > 1 g` as the controller moving).
const SWING: i32 = 0x1800;
const RISE: i32 = 2;
const HOLD: i32 = 4;
const FALL: i32 = 40;

/// The acceleration `age` polls into a swing, `None` once over.
fn pulse(age: i32) -> Option<i32> {
    if age < RISE {
        Some(SWING * (age + 1) / RISE)
    } else if age < RISE + HOLD {
        Some(SWING)
    } else if age < RISE + HOLD + FALL {
        Some(SWING * (RISE + HOLD + FALL - age) / FALL)
    } else {
        None
    }
}

/// The game's controller objects (players 1 and 2): their stick calibration (+0x58 max x,
/// +0x59 min x, +0x5a max y, +0x5b min y; setting.dat's, the dump's 0x1c..0xe4) and the centre
/// measured at boot (+0x52 x, +0x53 y).
const CONTROLLERS: usize = 0x5f2b34;

struct Controller {
    /// The swing in progress: its axis, direction and age (polls).
    swing: Option<(usize, i32, i32)>,
    /// The swing buttons held (a swing starts on a press).
    held: [bool; 4],
}

struct State {
    maps: [ButtonMap<Native>; 2],
    controllers: [Controller; 2],
    coin_held: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap();
    let state = guard.get_or_insert_with(|| State {
        maps: [ButtonMap::new(NATIVES, DEFAULT_MAP), ButtonMap::with_defaults(NATIVES, DEFAULT_MAP)],
        controllers: std::array::from_fn(|_| Controller { swing: None, held: [false; 4] }),
        coin_held: false,
    });
    f(state)
}

/// One stick axis's raw byte: `t` -1..1 (toward the raw minimum / maximum; the d-pad `low` /
/// `high` at the ends) onto the game's calibration (`min`, `centre`, `max`), the full range
/// without one.
fn stick_byte(t: f32, low: bool, high: bool, (min, centre, max): (u8, u8, u8)) -> u8 {
    let t = if low { -1.0 } else if high { 1.0 } else { t.clamp(-1.0, 1.0) };
    let (min, centre, max) = (min as f32, centre as f32, max as f32);
    let v = if t < 0.0 { centre + t * (centre - min) } else { centre + t * (max - centre) };
    v.round().clamp(0.0, 255.0) as u8
}

/// The calibration of `player`'s stick axis (0 x, 1 y): (min, centre, max).
fn calibration(player: usize, axis: usize) -> (u8, u8, u8) {
    let ctrl = unsafe { ((CONTROLLERS + player * 4) as *const usize).read() };
    if ctrl == 0 {
        return (0x10, 0x80, 0xf0);
    }
    let b = |o: usize| unsafe { ((ctrl + o) as *const u8).read() };
    let (max, min, centre) = (b(0x58 + axis * 2), b(0x59 + axis * 2), b(0x52 + axis));
    if min < centre && centre < max { (min, centre, max) } else { (0x10, 0x80, 0xf0) }
}

/// A new status is always there.
#[unsafe(no_mangle)]
pub extern "C" fn ac_io_imsi_update_control_status_buffer(_node: u32) -> bool {
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn ac_io_imsi_get_control_status_buffer(node: u32, out: *mut u8) {
    if out.is_null() {
        return;
    }
    let player = (node as usize).wrapping_sub(0x10).min(1);
    let mut buf = [0u8; 0x30];
    let stick = wal_payload_common::input(player);
    with_state(|s| {
        let (mut b1, mut b2) = (false, false);
        let (mut up, mut down, mut left, mut right) = (false, false, false, false);
        let mut swings = [false; 4];
        s.maps[player].for_each_pressed(&stick, |n| match n {
            Native::Button1 => b1 = true,
            Native::Button2 => b2 = true,
            Native::Swing(i) => swings[i] = true,
            Native::Up => up = true,
            Native::Down => down = true,
            Native::Left => left = true,
            Native::Right => right = true,
            _ => {}
        });
        let c = &mut s.controllers[player];
        for (i, &down) in swings.iter().enumerate() {
            if down && !c.held[i] && c.swing.is_none() {
                c.swing = Some((SWINGS[i].0, SWINGS[i].1, 0));
            }
            c.held[i] = down;
        }
        let mut motion = [0i32; 3];
        if let Some((axis, sign, age)) = c.swing {
            match pulse(age) {
                Some(a) => {
                    motion[axis] = sign * a;
                    c.swing = Some((axis, sign, age + 1));
                }
                None => c.swing = None,
            }
        }
        if b1 {
            buf[4] |= 0x40;
        }
        if b2 {
            buf[6] |= 0x40;
        }
        // x grows to the right; y downwards (the virtual stick's y is up-positive)
        let x = stick.axis(Axis::LeftX) as f32 / 32767.0;
        let y = -(stick.axis(Axis::LeftY) as f32) / 32767.0;
        buf[0xa] = stick_byte(x, left, right, calibration(player, 0));
        buf[0xb] = stick_byte(y, up, down, calibration(player, 1));
        buf[0xc] = 0x80;
        buf[0xd] = 0x80;
        for (i, v) in motion.iter().enumerate() {
            buf[0x10 + i * 4..0x14 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
    });
    unsafe { std::ptr::copy_nonoverlapping(buf.as_ptr(), out, buf.len()) };
}

/// The HBHI status packet: byte 1 test 0x20, service 0x10, coin mech 0x04; byte 8 player 1's
/// START 0x01, player 2's 0x02 (ims.exe 0x4b7270).
pub(crate) fn packet() -> [u8; 15] {
    free_play();
    let mut raw = [0u8; 15];
    with_state(|s| {
        let mut coin = false;
        for player in 0..2 {
            let stick = wal_payload_common::input(player);
            s.maps[player].for_each_pressed(&stick, |n| match n {
                Native::Test => raw[1] |= 0x20,
                Native::Service => raw[1] |= 0x10,
                Native::Coin => {
                    raw[1] |= 0x04;
                    coin = true;
                }
                Native::Start => raw[8] |= 1 << player,
                _ => {}
            });
        }
        if coin && !s.coin_held {
            crate::hbhi::coin_inserted();
        }
        s.coin_held = coin;
    });
    raw
}

/// The test menu's FREE PLAY (COIN OPTIONS): setting.dat's item 13 of the settings object
/// (0x5f2a78; an item's first byte its value), held at the common free play option
/// (`WAL_KONAMI_FREEPLAY`, else `WAL_FREEPLAY`; unset: the game's own). Set from the board's
/// first polls, before the game hands its coin options to BM-System.
const FREE_PLAY_ITEM: usize = 0x5f2a78 + 13 * 4;

fn free_play() {
    static WANTED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    let Some(on) = *WANTED.get_or_init(|| wal_payload_common::free_play("WAL_KONAMI_FREEPLAY")) else { return };
    let item = unsafe { (FREE_PLAY_ITEM as *const usize).read() };
    if item == 0 {
        return;
    }
    let value = unsafe { &mut *(item as *mut u8) };
    if *value != u8::from(on) {
        *value = u8::from(on);
        log!("ims: free play {}", if on { "on" } else { "off" });
    }
}

type LoadLibraryW = unsafe extern "system" fn(*const u16) -> *mut c_void;

/// `LoadLibraryW("dllibacio.dll")`: this DLL (loaded again by its own path).
unsafe extern "system" fn load_library_w(name: *const u16) -> *mut c_void {
    let original: LoadLibraryW = unsafe { std::mem::transmute(ORIG_LOAD_LIBRARY_W.load(Ordering::Relaxed)) };
    if !name.is_null() {
        let len = (0..).take_while(|&i| unsafe { *name.add(i) } != 0).count();
        let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name, len) });
        if text.rsplit(['\\', '/']).next().is_some_and(|f| f.eq_ignore_ascii_case("dllibacio.dll")) {
            let mut buf = [0u16; 261];
            let n = unsafe { GetModuleFileNameW(MODULE.load(Ordering::Relaxed) as _, buf.as_mut_ptr(), 260) } as usize;
            buf[n] = 0;
            log!("ims: dllibacio.dll (the HBHI bus) is the payload");
            return unsafe { original(buf.as_ptr()) };
        }
    }
    unsafe { original(name) }
}

/// The wave devices' volume (`waveOutGetVolume` / `waveOutSetVolume`, a device number or a
/// handle): kept here, full by default.
static WAVE_VOLUME: AtomicU32 = AtomicU32::new(0xffff_ffff);

unsafe extern "system" fn wave_out_get_volume(_device: usize, volume: *mut u32) -> u32 {
    if !volume.is_null() {
        unsafe { *volume = WAVE_VOLUME.load(Ordering::Relaxed) };
    }
    0
}

unsafe extern "system" fn wave_out_set_volume(_device: usize, volume: u32) -> u32 {
    WAVE_VOLUME.store(volume, Ordering::Relaxed);
    0
}

/// Writes `new` at `at` when the code there is `expected`.
fn patch(what: &str, at: usize, expected: &[u8], new: &[u8]) {
    let current = unsafe { std::slice::from_raw_parts(at as *const u8, expected.len()) };
    if current != expected {
        log!("ims: {what}: code differs ({current:02x?}), not patched");
        return;
    }
    let mut old = 0;
    unsafe {
        VirtualProtect(at as *const c_void, new.len(), PAGE_EXECUTE_READWRITE, &mut old);
        std::ptr::copy_nonoverlapping(new.as_ptr(), at as *mut u8, new.len());
        VirtualProtect(at as *const c_void, new.len(), old, &mut old);
    }
    log!("ims: {what}");
}

pub fn init(module: *mut c_void) {
    ACTIVE.store(true, Ordering::Relaxed);
    MODULE.store(module as usize, Ordering::Relaxed);
    let mut hooked = 0;
    for (name, address) in crate::otomedius::exports(module) {
        if name.starts_with("bms_") && unsafe { iat::hook("libbms.dll", &name, address) }.is_some() {
            hooked += 1;
        }
    }
    log!("ims: {hooked} libbms imports answered by the payload");
    match unsafe { iat::hook("kernel32.dll", "LoadLibraryW", load_library_w as *const () as usize) } {
        Some(o) => ORIG_LOAD_LIBRARY_W.store(o, Ordering::Relaxed),
        None => log!("ims: LoadLibraryW import not found, the HBHI bus is the dump's dllibacio.dll"),
    }
    unsafe {
        iat::hook("winmm.dll", "waveOutGetVolume", wave_out_get_volume as *const () as usize);
        iat::hook("winmm.dll", "waveOutSetVolume", wave_out_set_volume as *const () as usize);
    }
    // DiagnosticsDataCheck1 (0x4ce030): setting.dat's joystick calibrated flag (error 0x35):
    // the sticks span the default calibration
    patch("joystick calibration check passed", 0x4ce0bb, &[0x75, 0x0e], &[0xeb, 0x0e]);
    // the CLOCK check (0x4cdf30): the operator set the clock (error 0x3e)
    patch("clock check passed", CLOCK_CHECK, &[0x75, 0xe2], &[0xeb, 0xe2]);
    // SYSTEM DATA CHECK 1 (0x4cf420, thiscall): ims.exe's SHA-1 against its trailer (error
    // 0x36): status 2 (passed) at once
    patch(
        "system data check 1 passed",
        0x4cf420,
        &[0x81, 0xec, 0x24, 0x02, 0x00, 0x00, 0xa1, 0x28, 0x92, 0x5e, 0x00, 0x33, 0xc4],
        &[0xc7, 0x41, 0x20, 0x02, 0x00, 0x00, 0x00, 0xb8, 0x02, 0x00, 0x00, 0x00, 0xc3],
    );
    // SYSTEM DATA CHECK 2 (0x4cf5e0): ValidCheck.dat's hashes of the data files (minutes,
    // error 0x37); its call (stdcall, 2 arguments) answers true, the taboo word list kept
    patch("system data check 2 passed", 0x4cf955, &[0xe8, 0x26, 0x04, 0xfe, 0xff], &[0x83, 0xc4, 0x08, 0xb0, 0x01]);
}
