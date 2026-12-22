//! Wheel force feedback on Windows: SDL3's haptic API (DirectInput force feedback underneath),
//! the effects of the Linux evdev backend (`ffb.rs`): a constant force, a spring (stiffness,
//! center, saturation; else the device's autocenter), a damper (else friction) and a vibration
//! (a sine of the game's period), each created once, then updated in place, playing until
//! replaced. The wheel's own centering is turned off: the game centers it. Gamepads keep their
//! SDL rumble (input.rs).
//!
//! The direction is SDL's steering axis, which SDL maps to evdev's 0x4000 on Linux: the same
//! sign as `ffb.rs` (a positive protocol value pushes right; `ffb.invert` swaps it).

use sdl3::sys::haptic::*;
use sdl3::sys::joystick::{SDL_GetJoystickFromID, SDL_GetJoystickPathForID, SDL_GetJoysticks};
use wal_protocol::output;

use crate::config::FfbConfig;

const DEFAULT_PERIOD_MS: i32 = 60;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Constant,
    Spring,
    Damper,
    Vibration,
}

/// The effects' state, protocol scale.
#[derive(Clone, Copy, PartialEq, Eq)]
struct State {
    constant: i32,
    spring: i32,
    spring_center: i32,
    spring_saturation: i32,
    damper: i32,
    vibration: i32,
    period: i32,
}

pub struct Wheel {
    haptic: *mut SDL_Haptic,
    name: String,
    features: u32,
    /// SDL_HAPTIC_DAMPER, else SDL_HAPTIC_FRICTION, else none.
    damper_kind: Option<SDL_HapticEffectType>,
    invert: bool,
    /// Overall gain (100 when the device's gain plays it), percent.
    gain: i32,
    /// Constant, spring, damper, vibration gains, percent.
    gains: [i32; 4],
    effects: [Option<SDL_HapticEffectID>; 4],
    state: State,
    /// The game's part of the wheel's travel, per mille (its steering lock: `set_travel`).
    travel: i64,
}

/// The SDL joystick whose device path is `path` (opened by the input hub), if any.
fn joystick_for(path: &str) -> *mut sdl3::sys::joystick::SDL_Joystick {
    unsafe {
        let mut n = 0;
        let ids = SDL_GetJoysticks(&mut n);
        if ids.is_null() {
            return std::ptr::null_mut();
        }
        let mut found = std::ptr::null_mut();
        for i in 0..n.max(0) as usize {
            let id = *ids.add(i);
            let p = SDL_GetJoystickPathForID(id);
            if !p.is_null() && std::ffi::CStr::from_ptr(p).to_string_lossy() == path {
                found = SDL_GetJoystickFromID(id);
                break;
            }
        }
        sdl3::sys::stdinc::SDL_free(ids.cast());
        found
    }
}

impl Wheel {
    /// The wheel at SDL device path `path` (a device with a constant force), else None.
    pub fn open(path: &str, cfg: &FfbConfig) -> Option<Wheel> {
        unsafe {
            sdl3::sys::init::SDL_InitSubSystem(sdl3::sys::init::SDL_INIT_HAPTIC);
            let joystick = joystick_for(path);
            if joystick.is_null() {
                return None;
            }
            let haptic = SDL_OpenHapticFromJoystick(joystick);
            if haptic.is_null() {
                return None;
            }
            let features = SDL_GetHapticFeatures(haptic);
            let has = |t: SDL_HapticEffectType| features & t.0 as u32 != 0;
            if !has(SDL_HAPTIC_CONSTANT) {
                SDL_CloseHaptic(haptic);
                return None;
            }
            let has_gain = has(SDL_HAPTIC_GAIN);
            if has_gain {
                SDL_SetHapticGain(haptic, cfg.gain.min(100) as i32);
            }
            // the game centers the wheel itself
            if has(SDL_HAPTIC_AUTOCENTER) {
                SDL_SetHapticAutocenter(haptic, 0);
            }
            let damper_kind = [SDL_HAPTIC_DAMPER, SDL_HAPTIC_FRICTION].into_iter().find(|t| has(*t));
            let name = {
                let n = SDL_GetHapticName(haptic);
                if n.is_null() { "?".to_string() } else { std::ffi::CStr::from_ptr(n).to_string_lossy().into_owned() }
            };
            eprintln!(
                "ffb: wheel {name}{}{}{}",
                if has(SDL_HAPTIC_SPRING) { ", spring" } else if has(SDL_HAPTIC_AUTOCENTER) { ", autocenter" } else { "" },
                match damper_kind {
                    Some(t) if t == SDL_HAPTIC_DAMPER => ", damper",
                    Some(_) => ", friction",
                    None => "",
                },
                if has(SDL_HAPTIC_SINE) { ", sine" } else { "" }
            );
            let pct = |v: u32| v.min(200) as i32;
            Some(Wheel {
                haptic,
                name,
                features,
                damper_kind,
                invert: cfg.invert,
                gain: if has_gain { 100 } else { cfg.gain.min(100) as i32 },
                gains: [pct(cfg.gain_constant), pct(cfg.gain_spring), pct(cfg.gain_damper), pct(cfg.gain_vibration)],
                effects: [None; 4],
                state: State { constant: 0, spring: 0, spring_center: 0, spring_saturation: output::FFB_MAX, damper: 0, vibration: 0, period: 0 },
                travel: 1000,
            })
        }
    }

    fn has(&self, t: SDL_HapticEffectType) -> bool {
        self.features & t.0 as u32 != 0
    }

    /// The game's steering over `permille` of the wheel's travel (its lock): the spring's
    /// center scaled to it.
    pub fn set_travel(&mut self, permille: i64) {
        self.travel = permille.clamp(1, 1000);
    }

    /// Applies a force feedback output (protocol scale).
    pub fn set(&mut self, id: u16, value: i32) {
        let before = self.state;
        let s = &mut self.state;
        let slot = match id {
            output::FFB_CONSTANT => {
                s.constant = value;
                Slot::Constant
            }
            output::FFB_SPRING => {
                s.spring = value;
                Slot::Spring
            }
            output::FFB_SPRING_CENTER => {
                s.spring_center = value;
                Slot::Spring
            }
            output::FFB_SPRING_SATURATION => {
                s.spring_saturation = value;
                Slot::Spring
            }
            output::FFB_DAMPER => {
                s.damper = value;
                Slot::Damper
            }
            output::FFB_VIBRATION => {
                s.vibration = value;
                Slot::Vibration
            }
            output::FFB_VIBRATION_PERIOD => {
                s.period = value;
                Slot::Vibration
            }
            _ => return,
        };
        if self.state != before {
            self.play(slot);
        }
    }

    /// `v` (protocol scale) as an SDL level, under the overall gain and the slot's own.
    fn level(&self, slot: Slot, v: i32) -> i16 {
        let v = v.clamp(-output::FFB_MAX, output::FFB_MAX) as i64 * self.gains[slot as usize] as i64 / 100 * self.gain as i64 / 100;
        (v * 0x7FFF / output::FFB_MAX as i64).clamp(-0x7FFF, 0x7FFF) as i16
    }

    /// `v` (0..=FFB_MAX) as an SDL saturation, under the overall gain and the slot's own.
    fn saturation(&self, slot: Slot, v: i32) -> u16 {
        let v = v.clamp(0, output::FFB_MAX) as i64 * self.gains[slot as usize] as i64 / 100 * self.gain as i64 / 100;
        (v * 0xFFFF / output::FFB_MAX as i64).min(0xFFFF) as u16
    }

    fn direction() -> SDL_HapticDirection {
        SDL_HapticDirection { r#type: SDL_HAPTIC_STEERING_AXIS, dir: [0; 3] }
    }

    fn condition(kind: SDL_HapticEffectType, coeff: i16, sat: u16, center: i16) -> SDL_HapticEffect {
        let mut e: SDL_HapticEffect = unsafe { std::mem::zeroed() };
        e.condition = SDL_HapticCondition {
            r#type: kind,
            direction: Self::direction(),
            length: SDL_HAPTIC_INFINITY,
            delay: 0,
            button: 0,
            interval: 0,
            right_sat: [sat; 3],
            left_sat: [sat; 3],
            right_coeff: [coeff; 3],
            left_coeff: [coeff; 3],
            deadband: [0; 3],
            center: [center; 3],
        };
        e
    }

    fn play(&mut self, slot: Slot) {
        let s = self.state;
        let effect: SDL_HapticEffect = match slot {
            Slot::Constant => {
                // as `ffb.rs`: the steering axis' positive level pulls left
                let v = if self.invert { s.constant } else { -s.constant };
                let mut e: SDL_HapticEffect = unsafe { std::mem::zeroed() };
                e.constant = SDL_HapticConstant {
                    r#type: SDL_HAPTIC_CONSTANT,
                    direction: Self::direction(),
                    length: SDL_HAPTIC_INFINITY,
                    delay: 0,
                    button: 0,
                    interval: 0,
                    level: self.level(slot, v),
                    attack_length: 0,
                    attack_level: 0,
                    fade_length: 0,
                    fade_level: 0,
                };
                e
            }
            Slot::Spring if self.has(SDL_HAPTIC_SPRING) => {
                // the game's travel (its lock) is part of the wheel's
                let center = (s.spring_center.clamp(-output::FFB_MAX, output::FFB_MAX) as i64 * self.travel / 1000 * 0x7FFF
                    / output::FFB_MAX as i64) as i16;
                Self::condition(SDL_HAPTIC_SPRING, self.level(slot, s.spring), self.saturation(slot, s.spring_saturation), center)
            }
            Slot::Spring => {
                if self.has(SDL_HAPTIC_AUTOCENTER) {
                    // percent
                    let pct = self.level(slot, s.spring.max(0)) as i32 * 100 / 0x7FFF;
                    unsafe { SDL_SetHapticAutocenter(self.haptic, pct) };
                }
                return;
            }
            Slot::Damper => {
                let Some(kind) = self.damper_kind else { return };
                Self::condition(kind, self.level(slot, s.damper.max(0)), 0xFFFF, 0)
            }
            Slot::Vibration if self.has(SDL_HAPTIC_SINE) => {
                let mut e: SDL_HapticEffect = unsafe { std::mem::zeroed() };
                e.periodic = SDL_HapticPeriodic {
                    r#type: SDL_HAPTIC_SINE,
                    direction: Self::direction(),
                    length: SDL_HAPTIC_INFINITY,
                    delay: 0,
                    button: 0,
                    interval: 0,
                    period: if s.period > 0 { s.period.min(0xFFFF) as u16 } else { DEFAULT_PERIOD_MS as u16 },
                    magnitude: self.level(slot, s.vibration.max(0)),
                    offset: 0,
                    phase: 0,
                    attack_length: 0,
                    attack_level: 0,
                    fade_length: 0,
                    fade_level: 0,
                };
                e
            }
            Slot::Vibration => return,
        };
        let ok = unsafe {
            match self.effects[slot as usize] {
                Some(id) => SDL_UpdateHapticEffect(self.haptic, id, &effect),
                None => {
                    let id = SDL_CreateHapticEffect(self.haptic, &effect);
                    if id.0 < 0 {
                        false
                    } else {
                        self.effects[slot as usize] = Some(id);
                        SDL_RunHapticEffect(self.haptic, id, 1)
                    }
                }
            }
        };
        if !ok {
            eprintln!("ffb: {}: effect {} failed: {}", self.name, slot as usize, sdl3::get_error());
        }
    }
}

impl Drop for Wheel {
    fn drop(&mut self) {
        unsafe { SDL_CloseHaptic(self.haptic) };
    }
}
