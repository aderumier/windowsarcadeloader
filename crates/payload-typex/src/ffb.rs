//! Force feedback computed from the game's memory (`WAL_TYPEX_FFB=<game>`), sent to the launcher
//! as [`output`] states (the launcher plays them on player 1's wheel or gamepad). A thread reads
//! the game every 16 ms and sends the effects on change, and again every second.
//!
//! Battle Gear 4 plays these only with `WAL_TYPEX_FFB_MODE=emulated` (else its steering board's
//! effects, `wheel.rs`).
//!
//! `battle-gear-4` (Battle Gear 4 Tuned 2.08): the race flag (+0x4A9508), the wall and car
//! contact flags (+0x42EBB2, +0x42EBB3) and the speed (float, +0x3F3000, km/h). In a race:
//! centering spring; a wall or car hit on the left (wall 0x10, car 0x08) pushes the wheel to the
//! right, on the right (wall 0x20, car 0x02) to the left, with a force of speed / 180 (full from
//! 180 km/h); a car contact (0x01) vibrates as much. `WAL_TYPEX_FFB_SPRING` (0-100, default
//! 100) scales the spring.
//! `battle-gear-4-original` (Battle Gear 4, 2005): the same, at the race flag +0x40F2C0, the
//! contact flags +0x3CF862 / +0x3CF863 and the speed +0x3CF97C (the player's car record at
//! +0x3CF860, found in a race).
//!
//! `chase-hq-2` (Chase H.Q. 2): the wheel motor command of the game's I/O output word (the
//! 32-bit value at [+0x130B558] + 0x45), lamp bits (0x4001, 0x10, 0x400, 0x200, 0x80, 0x08,
//! 0x100) cleared: 15 levels each way (codes below), levels 16-30 push to the right with
//! (31 - level) / 15 of full force, 1-15 to the left with (16 - level) / 15.
//!
//! `wacky-races` (Wacky Races): the same, its output word at [+0x7E00590] + 0x45, lamp bits
//! 0x10, 0x400, 0x200, 0x80, 0x08, 0x100, 0x4000, its own codes, levels 16-30 pushing to the left,
//! 1-15 to the right.
//!
//! `d1gp` (D1GP Arcade): the game drives its TouchSense wheel through the Immersion library,
//! answered by [`crate::immersion`]. Its force is a spring whose center follows the car (the
//! self-aligning torque), every frame: played as a constant force toward that center, 2 x the
//! distance from the wheel (player 1's `lx`, `WAL_DINPUT_WHEEL_AXIS`) up to the spring's
//! saturation. Its project effects (data/game.ifr) vibrate: `crash*` (impacts) 70% for
//! 300 ms, `tire1` (skids) 50%, `dirt0` (off road) 40%, `engine*` 12%, the menu's `select` /
//! `click*` 30% for 150 ms; `tire0` (the normal grip, a slope: the spring plays it) and
//! `steer*` (friction) are not played.
//! `WAL_TYPEX_FFB_SPRING` (0-100, default 100) scales the force.
//!
//! `WAL_TYPEX_FFB_TRACE=1` logs the values read when they change.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use wal_payload_common::{log, send_output};
use wal_protocol::{Axis, output};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// `WAL_TYPEX_FFB_MODE=emulated`: the forces made from the game's memory, not its steering
/// board's effects.
pub(crate) fn emulated() -> bool {
    std::env::var("WAL_TYPEX_FFB_MODE").is_ok_and(|v| v.trim().eq_ignore_ascii_case("emulated"))
}

pub(crate) fn init() {
    let Ok(game) = std::env::var("WAL_TYPEX_FFB") else { return };
    // Battle Gear 4: the steering board's own effects (wheel.rs) unless `emulated`
    if game.trim().starts_with("battle-gear-4") && !emulated() {
        log!("ffb: {} from its steering board (WAL_TYPEX_FFB_MODE=real)", game.trim());
        return;
    }
    let base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    let trace = std::env::var("WAL_TYPEX_FFB_TRACE").is_ok_and(|v| v == "1");
    match game.trim() {
        "battle-gear-4" | "battle-gear-4-original" => {
            let spring = std::env::var("WAL_TYPEX_FFB_SPRING").ok().and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(100).clamp(0, 100);
            let at = if game.trim() == "battle-gear-4" { &BG4_TUNED } else { &BG4_ORIGINAL };
            log!("ffb: {game} (spring {spring}%)");
            let mut game = BattleGear4 { base, at, spring, trace, racing: false, traced: (0, 0, 0, 0) };
            std::thread::spawn(move || run(|| game.effects()));
        }
        "chase-hq-2" => {
            log!("ffb: Chase H.Q. 2");
            let mut game = MotorWord { base, trace, traced: -1, game: &CHASE_HQ_2 };
            std::thread::spawn(move || run(|| game.effects()));
        }
        "d1gp" => {
            let spring = std::env::var("WAL_TYPEX_FFB_SPRING").ok().and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(100).clamp(0, 100);
            crate::immersion::init();
            log!("ffb: D1GP Arcade (force {spring}%)");
            let mut game = D1gp::new(spring, trace);
            std::thread::spawn(move || run(|| game.effects()));
        }
        "wacky-races" => {
            log!("ffb: Wacky Races");
            let mut game = MotorWord { base, trace, traced: -1, game: &WACKY_RACES };
            std::thread::spawn(move || run(|| game.effects()));
        }
        other => log!("ffb: unknown game {other:?}"),
    }
}

/// Effect states sent to the launcher: constant, spring, vibration.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
struct Effects {
    constant: i32,
    spring: i32,
    vibration: i32,
}

/// Reads the game every 16 ms, sends the effects on change and every second (a launcher
/// connecting late gets the state).
fn run(mut effects: impl FnMut() -> Effects) {
    let mut sent: Option<Effects> = None;
    let mut last_send = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(16));
        let e = effects();
        let refresh = last_send.elapsed() > Duration::from_secs(1);
        if sent == Some(e) && !refresh {
            continue;
        }
        let old = sent.unwrap_or(Effects { constant: i32::MIN, spring: i32::MIN, vibration: i32::MIN });
        for (id, value, before) in [
            (output::FFB_CONSTANT, e.constant, old.constant),
            (output::FFB_SPRING, e.spring, old.spring),
            (output::FFB_VIBRATION, e.vibration, old.vibration),
        ] {
            if refresh || value != before {
                send_output(0, id, value);
            }
        }
        sent = Some(e);
        last_send = Instant::now();
    }
}

/// `size_of::<T>()` bytes at `address` of the game, None when unreadable (a pointer not set
/// yet).
fn read<T: Copy + Default>(address: usize) -> Option<T> {
    let mut value = T::default();
    let mut done = 0;
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), address as *const _, (&mut value as *mut T).cast(), size_of::<T>(), &mut done)
    };
    (ok != 0 && done == size_of::<T>()).then_some(value)
}

/// A Battle Gear 4 version's addresses (RVAs): race flag, wall and car contact flags, speed.
struct Bg4Addresses {
    race: usize,
    wall: usize,
    car: usize,
    speed: usize,
}

const BG4_TUNED: Bg4Addresses = Bg4Addresses { race: 0x4A9508, wall: 0x42EBB2, car: 0x42EBB3, speed: 0x3F3000 };
const BG4_ORIGINAL: Bg4Addresses = Bg4Addresses { race: 0x40F2C0, wall: 0x3CF862, car: 0x3CF863, speed: 0x3CF97C };

struct BattleGear4 {
    base: usize,
    at: &'static Bg4Addresses,
    spring: i32,
    trace: bool,
    racing: bool,
    traced: (u8, u8, u8, i32),
}

impl BattleGear4 {
    fn effects(&mut self) -> Effects {
        let racing = read::<u8>(self.base + self.at.race).unwrap_or(0) != 0;
        let wall = read::<u8>(self.base + self.at.wall).unwrap_or(0);
        let car = read::<u8>(self.base + self.at.car).unwrap_or(0);
        let speed = read::<f32>(self.base + self.at.speed).unwrap_or(0.0);
        if racing != self.racing {
            log!("ffb: race {}", if racing { "started" } else { "ended" });
            self.racing = racing;
        }
        if self.trace {
            let now = (racing as u8, wall, car, speed as i32 / 10 * 10);
            if now != self.traced {
                log!("ffb: race {} wall {wall:#04x} car {car:#04x} speed {speed:.0}", racing as u8);
                self.traced = now;
            }
        }
        let force = if speed.is_finite() { ((speed / 180.0).clamp(0.0, 1.0) * output::FFB_MAX as f32) as i32 } else { 0 };
        let mut e = Effects::default();
        if racing {
            e.spring = output::FFB_MAX * self.spring / 100;
            if wall & 0x10 != 0 || car & 0x08 != 0 {
                e.constant = force;
            } else if wall & 0x20 != 0 || car & 0x02 != 0 {
                e.constant = -force;
            }
            if car & 0x01 != 0 {
                e.vibration = force;
            }
        }
        e
    }
}

/// A game whose wheel motor command is in its I/O output word (32 bits at [base + `pointer`]
/// + 0x45): lamp bits cleared, the code gives a level, 30 down to 1.
struct MotorGame {
    pointer: usize,
    lamps: &'static [i32],
    /// Codes of levels 30 down to 1.
    codes: [i32; 30],
    /// Levels 16-30 push to the right (else to the left; 1-15 the other way).
    high_right: bool,
}

const CHASE_HQ_2: MotorGame = MotorGame {
    pointer: 0x130B558,
    lamps: &[0x4001, 0x10, 0x400, 0x200, 0x80, 0x08, 0x100],
    codes: [
        28672, 24640, 28736, 16624, 30720, 26688, 30784, 24608, 28704, 24672, 28768, 26656, 30752, 26720, 30816,
        20480, 16448, 20544, 18432, 22528, 18496, 22592, 16416, 20512, 16480, 20576, 18464, 22560, 18528, 22624,
    ],
    high_right: true,
};

const WACKY_RACES: MotorGame = MotorGame {
    pointer: 0x7E00590,
    lamps: &[0x10, 0x400, 0x200, 0x80, 0x08, 0x100, 0x4000],
    codes: [
        4096, 64, 4160, 2048, 6144, 2112, 6208, 32, 4128, 96, 4192, 2080, 6176, 2144, 6240,
        12288, 8256, 12352, 10240, 14336, 10304, 14400, 8224, 12320, 8288, 12384, 10272, 14368, 10336, 14432,
    ],
    high_right: false,
};

struct MotorWord {
    base: usize,
    trace: bool,
    traced: i32,
    game: &'static MotorGame,
}

impl MotorWord {
    fn effects(&mut self) -> Effects {
        let g = self.game;
        let Some(raw) = read::<u32>(self.base + g.pointer).and_then(|p| read::<i32>(p as usize + 0x45)) else {
            return Effects::default();
        };
        let mut code = raw;
        for &lamp in g.lamps {
            if code & lamp == lamp {
                code -= lamp;
            }
        }
        let level = g.codes.iter().position(|c| *c == code).map_or(0, |i| 30 - i as i32);
        if self.trace && level != self.traced {
            log!("ffb: output {raw:#x} motor code {code} level {level}");
            self.traced = level;
        }
        let (force, high) = match level {
            16..=30 => (output::FFB_MAX * (31 - level) / 15, true),
            1..=15 => (output::FFB_MAX * (16 - level) / 15, false),
            _ => (0, true),
        };
        let constant = if high == g.high_right { force } else { -force };
        Effects { constant, ..Effects::default() }
    }
}

struct D1gp {
    spring: i32,
    /// The steering axis (`Axis` index), bit 7 set when inverted.
    axis: u8,
    trace: bool,
    traced: (i32, i32),
}

impl D1gp {
    fn new(spring: i32, trace: bool) -> Self {
        let mut axis = Axis::LeftX as u8;
        if let Ok(name) = std::env::var("WAL_DINPUT_WHEEL_AXIS") {
            let name = name.trim();
            let (a, inverted) = name.strip_prefix('-').map_or((name, false), |a| (a, true));
            if let Some(a) = Axis::from_name(a) {
                axis = a as u8 | if inverted { 0x80 } else { 0 };
            }
        }
        D1gp { spring, axis, trace, traced: (0, 0) }
    }

    fn effects(&mut self) -> Effects {
        use crate::immersion::{EFFECTS, SPRING_CENTER, SPRING_MIDDLE, SPRING_ON, SPRING_SATURATION};
        let mut e = Effects::default();
        let middle = SPRING_MIDDLE.load(Ordering::Relaxed);
        if SPRING_ON.load(Ordering::Relaxed) && middle > 0 {
            let target = SPRING_CENTER.load(Ordering::Relaxed) as f32 / middle as f32 - 1.0;
            let v = wal_payload_common::input(0).axis(Axis::ALL[(self.axis & 0x7F) as usize]) as f32 / 32768.0;
            let wheel = if self.axis & 0x80 != 0 { -v } else { v };
            let saturation = SPRING_SATURATION.load(Ordering::Relaxed) as f32 / 10000.0;
            let force = (2.0 * (target - wheel)).clamp(-saturation, saturation);
            e.constant = (force * (output::FFB_MAX * self.spring / 100) as f32) as i32;
        }
        let mut effects = EFFECTS.lock().unwrap();
        effects.retain(|(name, start)| pulse(name).is_none_or(|ms| start.elapsed() < Duration::from_millis(ms)));
        let level = effects
            .iter()
            .map(|(name, _)| match name.as_str() {
                n if n.starts_with("crash") => 70,
                "tire1" => 50,
                "dirt0" => 40,
                n if n.starts_with("engine") => 12,
                "select" => 30,
                n if n.starts_with("click") => 30,
                _ => 0,
            })
            .max()
            .unwrap_or(0);
        e.vibration = output::FFB_MAX * level / 100;
        if self.trace {
            let now = (e.constant / 1000 * 1000, e.vibration);
            if now != self.traced {
                log!("ffb: constant {} vibration {}", e.constant, e.vibration);
                self.traced = now;
            }
        }
        e
    }
}

/// The one-shot effects and how long they play (ms).
fn pulse(name: &str) -> Option<u64> {
    match name {
        n if n.starts_with("crash") => Some(300),
        n if n == "select" || n.starts_with("click") => Some(150),
        _ => None,
    }
}
