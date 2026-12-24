//! Shared by the Raw Thrills game modules: code patches, pedal bytes, the cabinet keypad read
//! from the PC's numeric keypad, the wheel motor force sent to the launcher.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::{log, send_output};
use wal_protocol::{Axis, StickState, output};
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_ADD, VK_DECIMAL, VK_MULTIPLY, VK_NUMPAD0, VK_NUMPAD1, VK_NUMPAD2, VK_NUMPAD3,
    VK_NUMPAD4, VK_NUMPAD5, VK_NUMPAD6, VK_NUMPAD7, VK_NUMPAD8, VK_NUMPAD9, VK_RETURN,
};

/// A code site and the bytes expected there (another build: left alone).
pub(crate) type Site = (usize, &'static [u8]);

pub(crate) fn matches((site, expected): Site) -> bool {
    unsafe { std::slice::from_raw_parts(site as *const u8, expected.len()) == expected }
}

pub(crate) fn write(site: usize, code: &[u8]) {
    let at = site as *mut u8;
    let mut old = 0;
    unsafe {
        VirtualProtect(at as _, code.len(), PAGE_EXECUTE_READWRITE, &mut old);
        std::ptr::copy_nonoverlapping(code.as_ptr(), at, code.len());
        VirtualProtect(at as _, code.len(), old, &mut old);
    }
}

/// Replaces the function at `site` by `mov eax, target; jmp eax`.
pub(crate) fn redirect(site: usize, target: usize) {
    let mut code = [0xB8, 0, 0, 0, 0, 0xFF, 0xE0];
    code[1..5].copy_from_slice(&(target as u32).to_le_bytes());
    write(site, &code);
}

/// A pedal's byte, 1 (released) ..= 255: the calibrations take the smallest value seen other
/// than 0 as the minimum (a real pedal never rests at 0).
pub(crate) fn pedal(stick: &StickState, axis: Axis) -> u8 {
    stick.axis_u8(axis).max(1)
}

/// Keypad keys (1-9, *, 0, #) and their virtual keys on the PC's numeric keypad (NumLock on).
const KEYPAD: [&[u16]; 12] = [
    &[VK_NUMPAD1],
    &[VK_NUMPAD2],
    &[VK_NUMPAD3],
    &[VK_NUMPAD4],
    &[VK_NUMPAD5],
    &[VK_NUMPAD6],
    &[VK_NUMPAD7],
    &[VK_NUMPAD8],
    &[VK_NUMPAD9],
    &[VK_DECIMAL, VK_MULTIPLY],
    &[VK_NUMPAD0],
    &[VK_ADD, VK_RETURN],
];
/// No keypad key pressed.
pub(crate) const KEYPAD_NONE: u8 = 0x0F;

/// Index (0..11: 1-9, *, 0, #) of the first keypad key pressed, [`KEYPAD_NONE`] when none.
pub(crate) fn keypad_key() -> u8 {
    KEYPAD
        .iter()
        .position(|vks| vks.iter().any(|vk| unsafe { GetAsyncKeyState(*vk as i32) } as u16 & 0x8000 != 0))
        .map_or(KEYPAD_NONE, |i| i as u8)
}

/// The wheel motor's constant force, -10000 (pushing left) ..= 10000 (pushing right).
static MOTOR: AtomicI32 = AtomicI32::new(0);

/// The game's own motor force (-1..=1, positive pushing left, `f32` bits), for the physics
/// force feedback.
pub(crate) static GAME_FORCE: AtomicU32 = AtomicU32::new(0);
/// The physics force feedback on (`physics_ffb.rs`): its thread sends the forces, the game's
/// own included, [`FfbSender`] nothing.
pub(crate) static PHYSICS: AtomicBool = AtomicBool::new(false);

/// Keeps a game's motor force (-1..=1, positive pushing left) for the launcher.
pub(crate) fn set_motor(force: f32) -> f32 {
    let f = if force.is_nan() { 0.0 } else { force.clamp(-1.0, 1.0) };
    MOTOR.store((-f * output::FFB_MAX as f32) as i32, Ordering::Relaxed);
    GAME_FORCE.store(f.to_bits(), Ordering::Relaxed);
    f
}

/// The sdaemon games' motor force function (`cdecl u8(float)`): kept for the launcher; returns
/// the motor byte the game would send (magnitude x 127, 0x80 set for a negative force).
pub(crate) unsafe extern "C" fn motor_force_byte(force: f32) -> u8 {
    let f = set_motor(force);
    let byte = (f.abs() * 127.0) as u8 & 0x7f;
    if f < 0.0 { byte | 0x80 } else { byte }
}

/// The centering spring's strength, 0 ..= 10000 (games driving one).
static SPRING: AtomicI32 = AtomicI32::new(0);

/// Keeps a game's centering spring strength (0..=1) for the launcher.
pub(crate) fn set_spring(strength: f32) {
    let s = if strength.is_nan() { 0.0 } else { strength.clamp(0.0, 1.0) };
    SPRING.store((s * output::FFB_MAX as f32) as i32, Ordering::Relaxed);
}

/// Sends the motor force (and the spring) on change and every second (a launcher connecting
/// late).
#[derive(Default)]
pub(crate) struct FfbSender {
    sent: Option<(i32, Instant)>,
    spring: Option<(i32, Instant)>,
}

impl FfbSender {
    pub(crate) fn poll(&mut self) {
        if PHYSICS.load(Ordering::Relaxed) {
            return;
        }
        let value = MOTOR.load(Ordering::Relaxed);
        let due = match self.sent {
            Some((v, at)) => v != value || at.elapsed() > Duration::from_secs(1),
            None => value != 0,
        };
        if due {
            if self.sent.is_none() {
                log!("ffb: first motor force {value}");
            }
            send_output(0, output::FFB_CONSTANT, value);
            self.sent = Some((value, Instant::now()));
        }
        let spring = SPRING.load(Ordering::Relaxed);
        let due = match self.spring {
            Some((v, at)) => v != spring || at.elapsed() > Duration::from_secs(1),
            None => spring != 0,
        };
        if due {
            send_output(0, output::FFB_SPRING, spring);
            self.spring = Some((spring, Instant::now()));
        }
    }
}

/// The 4 (or 6) position gear lever of The Fast and the Furious, its Drift and SuperCars, kept
/// here: in neutral at the start as on the cabinet; `shiftup` / `shiftdown` step it (from
/// neutral, `shiftup` gives the 1st), a real H shifter's `gear1`..`gear4` held put it in that
/// gear, all of them released back in neutral. `WAL_RAWTHRILLS_FIRST_GEAR=1` (a player without
/// an H shifter): in 1st at the game's start and at each race's start (the game's screen 0xB or
/// 0xC at `screen`).
pub(crate) struct Lever {
    /// Gear (0 = 1st), `None` neutral.
    gear: Option<usize>,
    up: bool,
    down: bool,
    /// A gear of the H shifter held at the last update.
    h_held: bool,
    in_race: bool,
    /// The 1st asked once at the start (first gear on).
    start: bool,
    first_gear: bool,
    screen: Option<usize>,
}

impl Lever {
    pub(crate) fn new(name: &str, screen: Option<usize>) -> Self {
        let first_gear = std::env::var("WAL_RAWTHRILLS_FIRST_GEAR").is_ok_and(|v| matches!(v.trim(), "1" | "true" | "on"));
        if screen.is_some() {
            log!("{name}: gear lever {}", if first_gear { "in 1st at the start and at each race's start" } else { "in neutral at the start" });
        }
        Lever { gear: None, up: false, down: false, h_held: false, in_race: true, start: first_gear, first_gear, screen }
    }

    /// The gear after the shift buttons' presses and the H shifter's gear `held`, `count`
    /// positions; `None` neutral.
    pub(crate) fn update(&mut self, up: bool, down: bool, held: Option<usize>, count: usize) -> Option<usize> {
        let race = self.screen.is_some_and(|at| matches!(unsafe { std::ptr::read_volatile(at as *const u32) }, 0xb | 0xc));
        let begun = race && !self.in_race;
        self.in_race = race;
        if begun {
            log!("lever: a race begun{}", if self.first_gear { ", the lever in 1st" } else { "" });
        }
        if self.first_gear && (std::mem::take(&mut self.start) || begun) {
            self.gear = Some(0);
        }
        if up && !self.up {
            self.gear = Some(self.gear.map_or(0, |g| g + 1));
        }
        if down && !self.down {
            self.gear = self.gear.map(|g| g.saturating_sub(1));
        }
        match held {
            Some(h) => self.gear = Some(h),
            None if self.h_held => self.gear = None,
            None => {}
        }
        self.h_held = held.is_some();
        (self.up, self.down) = (up, down);
        self.gear = self.gear.map(|g| g.min(count - 1));
        self.gear
    }
}
