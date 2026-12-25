//! Wheel force feedback on Windows: SDL3's haptic API (DirectInput force feedback underneath),
//! the effects of the Linux evdev backend (`ffb.rs`): a constant force, a spring (stiffness,
//! center, saturation; else the device's autocenter), a damper (else friction) and a vibration
//! (a sine of the game's period), each created once, then updated in place, playing until
//! replaced. The wheel's own centering is turned off: the game centers it. Gamepads keep their
//! SDL rumble (input.rs).
//!
//! The spring of a wheel whose position is known (a calibrated one: `steer`) is played by the
//! launcher, as a part of the constant force: a Logitech PRO's driver takes DirectInput's spring
//! without an error and plays nothing. Its stiffness is over the game's steering lock, not the
//! wheel's whole travel. A little damping goes with it: a direct drive wheel would swing.
//!
//! The direction is SDL's steering axis, which SDL maps to evdev's 0x4000 on Linux: the same
//! sign as `ffb.rs` (a positive protocol value pushes right; `ffb.invert` swaps it).

use sdl3::sys::haptic::*;
use sdl3::sys::joystick::{SDL_GetJoystickFromID, SDL_GetJoystickPathForID, SDL_GetJoysticks};
use wal_protocol::output;

use crate::config::FfbConfig;

const DEFAULT_PERIOD_MS: i32 = 60;

/// Between two updates of the launcher's spring.
const STEER_PERIOD: std::time::Duration = std::time::Duration::from_millis(4);
/// The damping of the launcher's spring: the part of its stiffness that brakes a wheel turning at
/// half the lock per second.
const SPRING_DAMPING: f64 = 0.08;
/// The least change of the constant force sent to the wheel (of 0x7FFF).
const LEAST_CHANGE: i32 = 60;

/// The launcher's spring: its force (positive pushes right) of a wheel at `pos` (-1..=1 over the
/// game's lock) turning at `speed` (per second), its center there, stiffness and most force in
/// SDL levels.
fn spring_force(pos: f64, speed: f64, center: f64, stiffness: i16, most: f64) -> f64 {
    let k = stiffness as f64;
    (-(pos - center) * k - speed * SPRING_DAMPING * k.abs()).clamp(-most, most)
}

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
    /// The steering's last position (-1..=1 over the game's lock), when, and its speed (per
    /// second, smoothed): none until `steer`, the wheel's own spring then.
    steering: Option<(f64, std::time::Instant, f64)>,
    /// The constant force's level last sent.
    sent: i32,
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
                steering: None,
                sent: 0,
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

    /// The steering's position (-32768..=32767 over the game's lock), at each turn of the
    /// session's loop: the launcher's spring follows it.
    pub fn steer(&mut self, pos: i32) {
        let pos = pos as f64 / 32768.0;
        let now = std::time::Instant::now();
        self.steering = Some(match self.steering {
            None => (pos, now, 0.0),
            Some((last, at, speed)) => {
                let elapsed = now - at;
                if elapsed < STEER_PERIOD {
                    return;
                }
                (pos, now, speed * 0.6 + (pos - last) / elapsed.as_secs_f64() * 0.4)
            }
        });
        if self.state.spring != 0 {
            self.play_constant(false);
        }
    }

    /// The constant force and the launcher's spring, sent if changed enough (`always`: if
    /// changed at all).
    fn play_constant(&mut self, always: bool) {
        let s = self.state;
        let mut force = self.level(Slot::Constant, s.constant) as f64;
        if let (Some((pos, _, speed)), true) = (self.steering, s.spring != 0) {
            let center = s.spring_center.clamp(-output::FFB_MAX, output::FFB_MAX) as f64 / output::FFB_MAX as f64;
            let most = self.saturation(Slot::Spring, s.spring_saturation) as f64 / 2.0;
            force += spring_force(pos, speed, center, self.level(Slot::Spring, s.spring), most);
        }
        let force = force.clamp(-32767.0, 32767.0) as i32;
        if force == self.sent || !always && (force - self.sent).abs() < LEAST_CHANGE {
            return;
        }
        self.sent = force;
        self.play(Slot::Constant);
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
            match slot {
                Slot::Constant => self.play_constant(true),
                Slot::Spring if self.steering.is_some() => self.play_constant(true),
                _ => self.play(slot),
            }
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
                let v = if self.invert { self.sent } else { -self.sent };
                let mut e: SDL_HapticEffect = unsafe { std::mem::zeroed() };
                e.constant = SDL_HapticConstant {
                    r#type: SDL_HAPTIC_CONSTANT,
                    direction: Self::direction(),
                    length: SDL_HAPTIC_INFINITY,
                    delay: 0,
                    button: 0,
                    interval: 0,
                    level: v as i16,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_spring() {
        // back to the center from both sides, nothing there
        assert_eq!(spring_force(0.5, 0.0, 0.0, 16000, 32767.0), -8000.0);
        assert_eq!(spring_force(-0.5, 0.0, 0.0, 16000, 32767.0), 8000.0);
        assert_eq!(spring_force(0.0, 0.0, 0.0, 16000, 32767.0), 0.0);
        // to a moved center, no harder than its saturation
        assert_eq!(spring_force(0.0, 0.0, 0.25, 16000, 32767.0), 4000.0);
        assert_eq!(spring_force(1.0, 0.0, 0.0, 32767, 5000.0), -5000.0);
        // braked on its way back
        assert!(spring_force(0.5, -2.0, 0.0, 16000, 32767.0) > -8000.0);
    }
}
