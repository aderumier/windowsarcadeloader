//! Global VR USBIO board: the `CUSBIO` class exported by `USBIOExtreme.dll`.
//!
//! The game keeps an 8-byte `CUSBIO` object: `{u32 device count, record *records}`. `Init`
//! fills it and returns non-zero when a board is found (else the game falls back to
//! DirectInput guns), `Update(i)` refreshes the 0x34-byte input record `i`, which the game
//! reads directly. Far Cry Paradise Lost only reads record 0, one board for both guns:
//!
//! | offset | content |
//! |---|---|
//! | 0x06 / 0x07 | gun 1 Y / X, 8 bits (0 on both = gun missing) |
//! | 0x08 / 0x09 | gun 2 Y / X |
//! | 0x0E | bit 0/1 gun 1/2 grenade, bit 2/3 panel buttons 1/2 |
//! | 0x0F | bit 0/1 panel buttons 3/4, bit 2/3 gun 1/2 trigger |
//! | 0x10 / 0x14 | coin counters 1 / 2 (u32, total since boot) |
//!
//! The methods are exported under their MSVC names by `USBIOExtreme.def` (thiscall: `this`
//! in ECX).
//!
//! The gun axes go through the game's calibration (`arcade_calibration.txt`: min, max for gun
//! 1 X, gun 1 Y, gun 2 X, gun 2 Y): the axes are sent as 1..=255 (0 would read as a missing
//! gun), so the profile installs a calibration for that range. With a letterboxed picture
//! (`WAL_D3D9_ASPECT`, keep aspect ratio on) the aim is mapped onto the picture ([`Letterbox`]).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use wal_payload_common::{log, mapping::ButtonMap};
use wal_protocol::{Axis, StickState};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

const RECORD_SIZE: usize = 0x34;
const DEVICES: usize = 1;

/// Native inputs of a player's gun and of the cabinet panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Native {
    Trigger,
    Grenade,
    /// The player's start: panel button 1 (player 1) or 2 (player 2).
    Start,
    /// Panel button 3 (player 1) or 4 (player 2).
    Action,
    /// Panel button 1-4, whatever the player.
    Panel(u8),
    Coin,
}

const NATIVES: &[(&str, Native)] = &[
    ("trigger", Native::Trigger),
    ("grenade", Native::Grenade),
    ("start", Native::Start),
    ("action", Native::Action),
    ("panel1", Native::Panel(1)),
    ("panel2", Native::Panel(2)),
    ("panel3", Native::Panel(3)),
    ("panel4", Native::Panel(4)),
    ("coin", Native::Coin),
];

/// Virtual stick -> USBIO, overridden by the profile `native_map`.
const DEFAULT_MAP: &[(&str, &str)] =
    &[("b1", "trigger"), ("b2", "grenade"), ("start", "start"), ("b3", "action"), ("coin", "coin")];

static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
/// Input records handed to the game (leaked: they live as long as the game).
static RECORDS: OnceLock<usize> = OnceLock::new();
static COINS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static COIN_HELD: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
static LAST: [AtomicU32; 2] = [const { AtomicU32::new(u32::MAX) }; 2];

/// The shortest time between two counted coins of a player, as a coin mechanism's: the
/// presses in between wait their turn. Coins counted 4 a second just after the frontend's start
/// froze it (Redline Rampage, Anark player under Wine).
const COIN_SPACING: std::time::Duration = std::time::Duration::from_millis(500);

pub(crate) fn init() {
    map();
    // The board counts the coins by itself: the game does not poll it while loading.
    std::thread::spawn(|| {
        let mut pending = [0u32; 2];
        let mut last = [None::<std::time::Instant>; 2];
        loop {
            for player in 0..2 {
                let mut coin = false;
                map().for_each_pressed(&wal_payload_common::input(player), |n| coin |= n == Native::Coin);
                if coin != COIN_HELD[player].swap(coin, Ordering::Relaxed) && coin {
                    pending[player] += 1;
                }
                if pending[player] > 0 && last[player].is_none_or(|t| t.elapsed() >= COIN_SPACING) {
                    pending[player] -= 1;
                    last[player] = Some(std::time::Instant::now());
                    let total = COINS[player].fetch_add(1, Ordering::Relaxed) + 1;
                    log!("usbio: coin {} ({total})", player + 1);
                    // Far Cry Paradise Lost: its coins are keyboard encoder presses
                    crate::keyboard::coin(player);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });
}

fn map() -> &'static ButtonMap<Native> {
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULT_MAP))
}

fn records() -> *mut u8 {
    *RECORDS.get_or_init(|| Box::leak(vec![0u8; RECORD_SIZE * DEVICES].into_boxed_slice()).as_mut_ptr() as usize)
        as *mut u8
}

/// The picture's place on the screen (fractions: x, y, width, height): a centered
/// `WAL_D3D9_ASPECT` rectangle (unless `WAL_KEEP_ASPECT_RATIO=0`), the window being the
/// screen (Far Cry Paradise Lost); else the whole screen.
struct Letterbox([f32; 4]);

impl Letterbox {
    fn get() -> &'static Letterbox {
        static BOX: OnceLock<Letterbox> = OnceLock::new();
        BOX.get_or_init(|| {
            let aspect = wal_payload_common::screenshot::d3d9_aspect().filter(|_| crate::keyboard::active());
            let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN) as f32, GetSystemMetrics(SM_CYSCREEN) as f32) };
            let Some((aw, ah)) = aspect.map(|(w, h)| (w as f32, h as f32)).filter(|_| sw > 0.0 && sh > 0.0) else {
                return Letterbox([0.0, 0.0, 1.0, 1.0]);
            };
            // the largest centered rectangle of that aspect (as the d3d9 shim's)
            let (w, h) = if sw * ah > sh * aw { (sh * aw / ah / sw, 1.0) } else { (1.0, sw * ah / aw / sh) };
            log!("usbio: aim mapped onto the {aw}:{ah} picture, {w:.3}x{h:.3} of the {sw}x{sh} screen");
            Letterbox([(1.0 - w) / 2.0, (1.0 - h) / 2.0, w, h])
        })
    }
}

/// Virtual stick axis (-32768..=32767) -> USBIO gun axis, 1..=255, onto the picture's `start`,
/// `size` (screen fractions) of that axis.
fn gun_axis(v: i16, start: f32, size: f32) -> u8 {
    let screen = (v as i32 + 32768) as f32 / 65535.0;
    let picture = ((screen - start) / size).clamp(0.0, 1.0);
    (1.0 + picture * 254.0).round() as u8
}

/// Builds record 0 from players 1 and 2.
fn fill(rec: &mut [u8; RECORD_SIZE]) {
    let map = map();
    let [bx, by, bw, bh] = Letterbox::get().0;
    let (mut e, mut f) = (0u8, 0u8);
    for player in 0..2 {
        let stick: StickState = wal_payload_common::input(player);
        rec[6 + player * 2] = gun_axis(stick.axis(Axis::LeftY), by, bh);
        rec[7 + player * 2] = gun_axis(stick.axis(Axis::LeftX), bx, bw);
        let bit = player as u8;
        map.for_each_pressed(&stick, |n| match n {
            Native::Trigger => f |= 0x04 << bit,
            Native::Grenade => e |= 0x01 << bit,
            Native::Start => e |= 0x04 << bit,
            Native::Action => f |= 0x01 << bit,
            Native::Panel(p @ 1..=2) => e |= 0x04 << (p - 1),
            Native::Panel(p) => f |= 0x01 << (p - 3),
            Native::Coin => {}
        });
    }
    rec[0x0E] = e;
    rec[0x0F] = f;
    // the game counts the coins from the counter increments
    rec[0x10..0x14].copy_from_slice(&COINS[0].load(Ordering::Relaxed).to_le_bytes());
    rec[0x14..0x18].copy_from_slice(&COINS[1].load(Ordering::Relaxed).to_le_bytes());
    // board status seen by the real driver once a board is open
    rec[0x28..0x2C].copy_from_slice(&2u32.to_le_bytes());

    let buttons = (e as u32) | (f as u32) << 8;
    if LAST[0].swap(buttons, Ordering::Relaxed) != buttons {
        log!("usbio: buttons 0x0E={e:#04x} 0x0F={f:#04x}");
    }
}

/// `CUSBIO::CUSBIO()`
#[unsafe(no_mangle)]
pub unsafe extern "thiscall" fn cusbio_new(this: *mut u32) -> *mut u32 {
    // PGA TOUR's trackball board (pga_trackball.rs): the engine's object, nothing to set
    if crate::pga_trackball::active() {
        return this;
    }
    unsafe {
        *this = 0;
        *this.add(1) = 0;
    }
    this
}

/// `CUSBIO::~CUSBIO()`
#[unsafe(no_mangle)]
pub unsafe extern "thiscall" fn cusbio_drop(_this: *mut u32) {}

/// `int CUSBIO::CUSBIO_Init()`: number of boards found.
#[unsafe(no_mangle)]
pub unsafe extern "thiscall" fn cusbio_init(this: *mut u32) -> i32 {
    if crate::pga_trackball::active() {
        return unsafe { crate::pga_trackball::init(this.cast()) };
    }
    let rec = records();
    unsafe {
        *this = DEVICES as u32;
        *this.add(1) = rec as u32;
    }
    log!("usbio: init, {DEVICES} board, records at {rec:p}");
    DEVICES as i32
}

/// `void CUSBIO::CUSBIO_Update(int device)`
#[unsafe(no_mangle)]
pub unsafe extern "thiscall" fn cusbio_update(this: *mut u32, device: i32) {
    if device != 0 {
        return;
    }
    let rec = unsafe { *this.add(1) } as *mut [u8; RECORD_SIZE];
    if rec.is_null() {
        return;
    }
    // PGA TOUR Golf Team Challenge: the record is its trackball report
    if crate::pga_trackball::team_challenge() {
        unsafe { crate::pga_trackball::fill_report(rec.cast()) };
    } else {
        fill(unsafe { &mut *rec });
    }
}

/// `char *CUSBIO::CUSBIO_GetLastError(int device)`: NULL, no error.
#[unsafe(no_mangle)]
pub unsafe extern "thiscall" fn cusbio_last_error(_this: *mut u32, _device: i32) -> *const u8 {
    std::ptr::null()
}

/// `void CUSBIO::CUSBIO_Close()`
#[unsafe(no_mangle)]
pub unsafe extern "thiscall" fn cusbio_close(_this: *mut u32) {
    log!("usbio: close");
}

/// `void CUSBIO::SetEncoderThreadState(int)`: the board's encoder (trackball) thread, none here.
#[unsafe(no_mangle)]
pub unsafe extern "thiscall" fn cusbio_encoder_thread(_this: *mut u32, _state: i32) {}

/// `void CUSBIO::SetInputMode(int device, u8 mode)`: the cabinets' `GvrIO.dll` imports it (not
/// exported: Windows refused to load the DLL, the frontend's exception, 0xc000041d), nothing to
/// set here.
#[unsafe(no_mangle)]
pub unsafe extern "thiscall" fn cusbio_input_mode(_this: *mut u32, _device: i32, _mode: u8) {}

#[cfg(test)]
mod export_tests {
    /// The names the games' programs import from the DLLs the payload is installed as: all
    /// exported (native Windows refuses to start a program missing one: 0xc0000139).
    #[test]
    fn imported_names_exported() {
        let def = include_str!("../USBIOExtreme.def");
        for name in ["\"?SetInputMode@CUSBIO@@QAEXHE@Z\"", "GVRInputRawSetDispenseBit", "GVRInputRawSetPauseLight", "GVRInputRawHandleDeviceChanged"] {
            assert!(def.lines().any(|l| l.trim_start().starts_with(&format!("{name} "))), "{name} not exported");
        }
    }
}

/// `void CUSBIO::SetOutputValue(int device, u8 output, u8 value, u8)`: lamps and coin meters
/// (Need for Speed Carbon's coin monitor), nothing to drive.
#[unsafe(no_mangle)]
pub unsafe extern "thiscall" fn cusbio_output(_this: *mut u32, _device: i32, _output: u8, _value: u8, _extra: u8) {}
