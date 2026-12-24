//! Dirty Drivin' (2011 build 1.14), `WAL_RAWTHRILLS_GAME=dirtydrivin`.
//!
//! Without its cabinet hardware (the Raw Thrills HID board, the FTDI coin board, PortTalk) the
//! game drives the truck from its developer keyboard device (`0x8ad0b0`): held keys ramp its
//! steering (`+0x4c`, -1 left..1 right) and throttle (`+0x48`, 0..1) floats. Those ramps are
//! removed and a thread of ours writes the floats from the virtual stick.
//!
//! Brake: the cabinet has no brake pedal, but the truck's physics have a brake (only a
//! developer's gamepad gives it): the developer keyboard's brake function in its table
//! (`0x74413c`, `0x451610` always 0) is ours ([`brake`]), the pedal's travel, braking then
//! reversing once stopped. The game brakes only without gas: the throttle is the gas less the
//! brake when the gas is pressed more, else 0.
//!
//! Auto gas (the operator's AutoGas): after 10 s with the gas under half the truck drove off at
//! full gas by itself (`0x4aa620`, once a frame, thiscall on the player). Off by default
//! (`WAL_RAWTHRILLS_AUTO_GAS=1`: the game's): the function only clears the player's auto gas
//! flag and its time (`+0x129c`, `+0x12a4`).
//!
//! The rest goes where the cabinet's would:
//! * START and the crank are the developer key Space, VIEW is V: the game polls its keys with
//!   `GetAsyncKeyState`, hooked in its imports (every other key reads up: the PC's keyboard
//!   no longer drives the game).
//! * coins through the coin board's callback (`0x41eef0`, by type: coin 1, coin 2, bill),
//!   which counts them in the audits and credits them;
//! * TEST, SERVICE, volume up / down through the switch latches its switch table takes every
//!   frame (`0x98c490..`, to `0x98c380..`).
//!
//! Build fixes: the hardware init result ignored, no reboot, no watchdog/Watson, no hang on
//! a missing device.
//!
//! Force feedback: the force the game's thread gives the wheel every 4 ms (`0x5a52f0`), read
//! from its parts: the force before the gain (`0x88735c`, > 0 pushing right), the vibrations'
//! sum (`0x8875bc`) and the operator's strength (`0x887358`, brought in over 3 s at the race's
//! start: read before it, the wheel jerked to the left there), turned round on a mirrored track
//! (picture flags `0x99e0c8 & 0x200`). The vibrations are scaled by `WAL_RAWTHRILLS_FFB_RUMBLE`
//! (percent, default 100) and added to the force, as the cabinet's motor played them.
//!
//! Lights: the cabinet's 21 lights, worked out each frame without their boards (once the
//! boards' object `0x9a1f70` exists): 16 intensities (`0x9a2050`, 0..4095, by the board's
//! channel), then five on (0) / off flags (`0x9a200c`). Sent as `lamp0..lamp20` (on at any
//! level), each by its Cabinet Light Test name (`LampLeft1`...: from half the intensity on, the
//! fog lights at any) and the intensities as `brightLeft1`... (0..255).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use wal_payload_common::{log, mapping::ButtonMap};
use wal_protocol::{Axis, button};

use crate::common::{FfbSender, Site, matches, set_motor, write};

/// Checked sites and their replacement.
const PATCHES: &[(Site, &[u8])] = &[
    // the cabinet hardware init result ignored
    ((0x403b00, &[0x75, 0x3b]), &[0xeb, 0x3b]),
    ((0x465447, &[0x8b, 0x54, 0x24, 0x10]), &[0xeb, 0x0b, 0x90, 0x90]),
    // no hang on a missing device (`jmp $`)
    ((0x4bc9e8, &[0x75, 0x08]), &[0xeb, 0x08]),
    ((0x5b5bf5, &[0x74, 0x1c]), &[0x90, 0x90]),
    ((0x639b5c, &[0x75, 0x2a]), &[0xeb, 0x2a]),
    ((0x6f236e, &[0x8b, 0x46, 0x10]), &[0x90, 0x90, 0x90]),
    ((0x6fb88f, &[0x75, 0x07]), &[0x90, 0x90]),
    // the developer keyboard's throttle and steering ramps: the floats are ours
    ((0x4514bb, &[0xd9, 0x44, 0x24, 0x08]), &[0x90; 4]),
    ((0x4514c0, &[0xd9, 0x5f, 0x48]), &[0x90; 3]),
    ((0x45159a, &[0xd9, 0x04, 0x24, 0xd9, 0x59, 0x4c]), &[0x90; 6]),
    ((0x4515ac, &[0xd9, 0x04, 0x24, 0xd9, 0x59, 0x4c]), &[0x90; 6]),
];

/// The developer keyboard's throttle and steering floats.
const THROTTLE: usize = 0x8ad0f8;
const STEERING: usize = 0x8ad0fc;
/// The coin board's callback: `cdecl (type)`, 0 coin 1, 1 coin 2, 2 bill.
const COIN: usize = 0x41eef0;
/// Switch latches: TEST, SERVICE, volume up, volume down.
const LATCHES: usize = 0x98c490;
/// The developer keyboard's brake in its table of functions (`0x451610`, always 0).
const BRAKE_SLOT: Site = (0x74413c, &[0x10, 0x16, 0x45, 0x00]);
/// The player's auto gas (thiscall, once a frame); the player's auto gas flag and its time.
const AUTO_GAS: Site = (0x4aa620, &[0x51, 0x33, 0xd2, 0x39, 0x15, 0x70, 0xfd, 0x96, 0x00, 0x75, 0x16]);
/// The wheel force function (checked: its thread's globals below are this build's).
const WHEEL_FORCE: Site = (0x5a52f0, &[0x83, 0xec, 0x0c, 0x83, 0xb9, 0xb8, 0x04, 0x00, 0x00, 0x00]);
/// The vibrations' sum, the force before the gain (> 0 right), the gain; the picture's flags.
const VIBRATIONS: usize = 0x8875bc;
const FORCE: usize = 0x88735c;
const GAIN: usize = 0x887358;
const PICTURE: usize = 0x99e0c8;
/// The code working the lights out (checked), the levels, the on / off flags, the boards.
const LIGHTS: Site = (0x46e490, &[0x83, 0xec, 0x08, 0x53, 0x55, 0x8b, 0x6c, 0x24, 0x14, 0x56, 0x57, 0x33, 0xdb, 0x8d, 0x7d, 0x1c]);
const LIGHT_LEVELS: usize = 0x9a2050;
const LIGHT_OFF: usize = 0x9a200c;
const BOARDS: usize = 0x9a1f70;
/// Each light's name (Cabinet Light Test order), its intensity channel (`None`: an on / off
/// light, its flag's index), lit at any intensity.
const LAMPS: [(&str, &str, Option<usize>, bool); 21] = [
    ("LampLeft1", "brightLeft1", Some(0), false),
    ("LampLeft2", "brightLeft2", Some(1), false),
    ("LampLeft3", "brightLeft3", Some(2), false),
    ("LampLeft4", "brightLeft4", Some(3), false),
    ("LampRight1", "brightRight1", Some(4), false),
    ("LampRight2", "brightRight2", Some(5), false),
    ("LampRight3", "brightRight3", Some(6), false),
    ("LampRight4", "brightRight4", Some(7), false),
    ("LampFog1", "brightFog1", Some(14), true),
    ("LampFog2", "brightFog2", Some(8), true),
    ("LampFog3", "brightFog3", Some(9), true),
    ("LampFog4", "brightFog4", Some(15), true),
    ("LampSpeaker1", "brightSpeaker1", Some(10), false),
    ("LampSpeaker2", "brightSpeaker2", Some(11), false),
    ("LampSpeaker3", "brightSpeaker3", Some(12), false),
    ("LampLargeDials", "brightLargeDials", Some(13), false),
    ("LampView1", "", None, false),
    ("LampSmallDialR", "", None, false),
    ("LampSmallDialL", "", None, false),
    ("LampBase", "", None, false),
    ("LampExtra", "", None, false),
];

const VK_SPACE: i32 = 0x20;
const VK_V: i32 = 0x56;

/// Board input.
#[derive(Clone, Copy, PartialEq)]
enum Native {
    /// A developer key (virtual key).
    Key(i32),
    /// A coin type.
    Coin(u8),
    /// A switch latch (index).
    Latch(u8),
}

const NATIVES: &[(&str, Native)] = &[
    ("start", Native::Key(VK_SPACE)),
    ("crank", Native::Key(VK_SPACE)),
    ("view", Native::Key(VK_V)),
    ("coin1", Native::Coin(0)),
    ("coin2", Native::Coin(1)),
    ("bill", Native::Coin(2)),
    ("test", Native::Latch(0)),
    ("service", Native::Latch(1)),
    ("volup", Native::Latch(2)),
    ("voldown", Native::Latch(3)),
];

/// Virtual stick -> board, overridden by the profile `native_map`.
const DEFAULT_MAP: &[(&str, &str)] = &[
    ("start", "start"),
    ("coin", "coin1"),
    ("service", "service"),
    ("test", "test"),
    ("b1", "view"),
    ("b2", "crank"),
    ("b4", "bill"),
    ("up", "volup"),
    ("down", "voldown"),
];

const POLL: Duration = Duration::from_millis(4);

static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
/// Developer keys held (bit 0 Space, bit 1 V).
static KEYS: AtomicU32 = AtomicU32::new(0);
/// The brake pedal, 0..1 (f32 bits).
static BRAKE: AtomicU32 = AtomicU32::new(0);

/// The developer keyboard's brake (thiscall, ret 4: its argument asks the calibrated or the raw
/// value, the same here).
unsafe extern "fastcall" fn brake(_this: usize, _edx: usize, _raw: u32) -> f32 {
    f32::from_bits(BRAKE.load(Ordering::Relaxed))
}

fn env_on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.trim(), "1" | "true" | "on"))
}

/// Patches Dirty Drivin' when `WAL_RAWTHRILLS_GAME=dirtydrivin`.
pub(crate) fn init(name: &str) -> bool {
    if !name.eq_ignore_ascii_case("dirtydrivin") {
        return false;
    }
    if let Some(((site, _), _)) = PATCHES.iter().find(|(s, _)| !matches(*s)) {
        log!("dirtydrivin: unexpected code at {site:#x}, not this build, left alone");
        return true;
    }
    for ((at, _), code) in PATCHES {
        write(*at, code);
    }
    if matches(BRAKE_SLOT) && matches(AUTO_GAS) {
        write(BRAKE_SLOT.0, &(brake as *const () as usize as u32).to_le_bytes());
        if env_on("WAL_RAWTHRILLS_AUTO_GAS") {
            log!("dirtydrivin: brake pedal, auto gas on (the game's)");
        } else {
            // mov dword [ecx + 0x129c], 0; mov dword [ecx + 0x12a4], 0; ret
            write(AUTO_GAS.0, &[0xc7, 0x81, 0x9c, 0x12, 0, 0, 0, 0, 0, 0, 0xc7, 0x81, 0xa4, 0x12, 0, 0, 0, 0, 0, 0, 0xc3]);
            log!("dirtydrivin: brake pedal, auto gas off");
        }
    } else {
        log!("dirtydrivin: unexpected brake / auto gas code, left alone");
    }
    if unsafe { wal_payload_common::iat::hook("user32.dll", "GetAsyncKeyState", get_async_key_state as *const () as usize) }.is_none() {
        log!("dirtydrivin: GetAsyncKeyState not imported, no START / VIEW");
    }
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULT_MAP));
    std::thread::spawn(run);
    log!("dirtydrivin: inputs from the virtual sticks, keyboard controls off");
    true
}

/// The game's key poll: Space and V as the board's buttons, every other key up.
unsafe extern "system" fn get_async_key_state(vk: i32) -> i16 {
    let bit = match vk {
        VK_SPACE => 1,
        VK_V => 2,
        _ => return 0,
    };
    if KEYS.load(Ordering::Relaxed) & bit != 0 { i16::MIN } else { 0 }
}

fn run() {
    let map = MAP.get().expect("map set by init");
    let coin: unsafe extern "C" fn(u32) = unsafe { std::mem::transmute(COIN) };
    let mut coins_held = [false; 3];
    let mut ffb = FfbSender::default();
    let force_parts = matches(WHEEL_FORCE);
    let rumble = std::env::var("WAL_RAWTHRILLS_FFB_RUMBLE").ok().and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(100.0).clamp(0.0, 200.0) / 100.0;
    log!("dirtydrivin: {}", if force_parts { format!("force feedback with its gain and vibrations ({:.0}%)", rumble * 100.0) } else { "unexpected wheel force code: no force feedback".into() });
    let lights = wal_payload_common::outputs::enabled() && matches(LIGHTS);
    let mut lights_sent: Option<[i32; 21]> = None;
    loop {
        let stick = wal_payload_common::input(0);
        let mut keys = 0;
        let mut coins = [false; 3];
        let mut latches = [false; 4];
        map.for_each_pressed(&stick, |n| match n {
            Native::Key(VK_SPACE) => keys |= 1,
            Native::Key(_) => keys |= 2,
            Native::Coin(c) => coins[c as usize] = true,
            Native::Latch(l) => latches[l as usize] = true,
        });
        if wal_payload_common::input(1).pressed(button::COIN) {
            coins[1] = true;
        }
        KEYS.store(keys, Ordering::Relaxed);
        for (c, (&down, held)) in coins.iter().zip(coins_held.iter_mut()).enumerate() {
            if down && !*held {
                unsafe { coin(c as u32) };
            }
            *held = down;
        }
        for (i, &down) in latches.iter().enumerate() {
            if down {
                unsafe { ((LATCHES + i * 4) as *mut u32).write_volatile(1) };
            }
        }
        let steering = stick.axis(Axis::LeftX) as f32 / 32768.0;
        // the game brakes only without gas: the pedal pressed most wins
        let (gas, brake) = (stick.axis(Axis::Accel).max(0) as f32 / 32767.0, stick.axis(Axis::Brake).max(0) as f32 / 32767.0);
        BRAKE.store(brake.to_bits(), Ordering::Relaxed);
        unsafe {
            (STEERING as *mut f32).write_volatile(steering);
            (THROTTLE as *mut f32).write_volatile(if gas > brake { gas - brake } else { 0.0 });
        }
        if force_parts {
            set_motor(wheel_force(rumble));
        }
        ffb.poll();
        if lights {
            send_lights(&mut lights_sent);
        }
        std::thread::sleep(POLL);
    }
}

/// The wheel's force (-1..1, > 0 pushing left): the force and the vibrations scaled by
/// `rumble`, with the game's gain, turned round on a mirrored track.
fn wheel_force(rumble: f32) -> f32 {
    let read = |at: usize| unsafe { (at as *const f32).read_volatile() };
    let mut gain = read(GAIN);
    if unsafe { (PICTURE as *const u32).read_volatile() } & 0x200 != 0 {
        gain = -gain;
    }
    let force = (-read(FORCE) + read(VIBRATIONS) * rumble) * gain;
    if force.is_finite() { force } else { 0.0 }
}

/// The cabinet's lights to the network outputs, on change.
fn send_lights(sent: &mut Option<[i32; 21]>) {
    use wal_payload_common::outputs;
    if unsafe { (BOARDS as *const usize).read_volatile() } == 0 {
        return;
    }
    let mut levels = [0i32; 21];
    let mut off_index = 0;
    for (i, (_, _, channel, _)) in LAMPS.iter().enumerate() {
        levels[i] = match channel {
            // upwards: the light test's half is 2047
            Some(c) => {
                let v = unsafe { ((LIGHT_LEVELS + c * 4) as *const i32).read_volatile() };
                if v <= 0 { 0 } else { ((v + 15) / 16).min(255) }
            }
            None => {
                let off = unsafe { ((LIGHT_OFF + off_index * 4) as *const i32).read_volatile() };
                off_index += 1;
                if off != 0 { 0 } else { 255 }
            }
        };
    }
    if *sent == Some(levels) {
        return;
    }
    *sent = Some(levels);
    let mut bits = 0u64;
    for (i, ((lamp, bright, channel, dim), level)) in LAMPS.iter().zip(levels).enumerate() {
        if level > 0 {
            bits |= 1 << i;
        }
        if channel.is_some() {
            outputs::set(bright, level);
        }
        outputs::set(lamp, (level >= if *dim { 1 } else { 128 }) as i32);
    }
    outputs::lamps(bits, LAMPS.len());
}
