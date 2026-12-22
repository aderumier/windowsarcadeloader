//! Force feedback on a wheel through its evdev node (as linuxloader's evdevFfb.c): a constant
//! force, a spring (the device's FF_SPRING, its stiffness, center and saturation; else its
//! autocenter), a damper (FF_DAMPER, else FF_FRICTION) and a vibration (a sine of the game's
//! period). Each effect is uploaded once, then updated in place; it plays until replaced. The
//! wheel's own centering spring is turned off: the game centers it. Gamepads rumble through
//! SDL instead (input.rs).
//!
//! Each kind of effect has its own gain (`ffb.gain_constant`, `gain_spring`, `gain_damper`,
//! `gain_vibration`: percent, 0..=200), over the overall `ffb.gain`.

use evdev::{Device, FFCondition, FFEffect, FFEffectCode, FFEffectData, FFEffectKind, FFEnvelope, FFReplay, FFTrigger, FFWaveform};
use wal_protocol::output;

use crate::config::FfbConfig;

const DEFAULT_PERIOD_MS: i32 = 60;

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

impl Default for State {
    fn default() -> Self {
        State { constant: 0, spring: 0, spring_center: 0, spring_saturation: output::FFB_MAX, damper: 0, vibration: 0, period: 0 }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Constant,
    Spring,
    Damper,
    Vibration,
}

pub struct Wheel {
    dev: Device,
    path: String,
    has_spring: bool,
    has_autocenter: bool,
    /// FF_DAMPER, else FF_FRICTION, else none.
    damper_kind: Option<FFEffectCode>,
    has_sine: bool,
    invert: bool,
    /// Overall gain (100 when the device's FF_GAIN plays it), percent.
    gain: i32,
    /// Constant, spring, damper, vibration gains, percent.
    gains: [i32; 4],
    effects: [Option<FFEffect>; 4],
    /// The damper uploaded by hand (`raw_damper`), its id.
    damper_id: Option<i16>,
    state: State,
    /// The game's part of the wheel's travel, per mille (its steering lock: `set_travel`).
    travel: i64,
}

impl Wheel {
    /// The wheel at `path` (an evdev node supporting a constant force), else None.
    pub fn open(path: &str, cfg: &FfbConfig) -> Option<Wheel> {
        let mut dev = Device::open(path).ok()?;
        let ff = dev.supported_ff()?;
        if !ff.contains(FFEffectCode::FF_CONSTANT) {
            return None;
        }
        let (has_spring, has_autocenter, has_sine, has_gain) = (
            ff.contains(FFEffectCode::FF_SPRING),
            ff.contains(FFEffectCode::FF_AUTOCENTER),
            ff.contains(FFEffectCode::FF_PERIODIC) && ff.contains(FFEffectCode::FF_SINE),
            ff.contains(FFEffectCode::FF_GAIN),
        );
        let damper_kind = [FFEffectCode::FF_DAMPER, FFEffectCode::FF_FRICTION].into_iter().find(|c| ff.contains(*c));
        if has_gain {
            let _ = dev.set_ff_gain((0xFFFF * cfg.gain.min(100) / 100) as u16);
        }
        // the game centers the wheel itself
        if has_autocenter {
            let _ = dev.set_ff_autocenter(0);
        }
        eprintln!(
            "ffb: wheel {path} ({}){}{}{}",
            dev.name().unwrap_or("?"),
            if has_spring { ", spring" } else if has_autocenter { ", autocenter" } else { "" },
            match damper_kind {
                Some(FFEffectCode::FF_DAMPER) => ", damper",
                Some(_) => ", friction",
                None => "",
            },
            if has_sine { ", sine" } else { "" }
        );
        let pct = |v: u32| v.min(200) as i32;
        Some(Wheel {
            dev,
            path: path.to_string(),
            has_spring,
            has_autocenter,
            damper_kind,
            has_sine,
            invert: cfg.invert,
            // without FF_GAIN, the levels are scaled
            gain: if has_gain { 100 } else { cfg.gain.min(100) as i32 },
            gains: [pct(cfg.gain_constant), pct(cfg.gain_spring), pct(cfg.gain_damper), pct(cfg.gain_vibration)],
            effects: [None, None, None, None],
            damper_id: None,
            state: State::default(),
            travel: 1000,
        })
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
        if self.state == before {
            return;
        }
        self.play(slot);
    }

    /// `v` (protocol scale) as an evdev level, under the overall gain and the slot's own.
    fn level(&self, slot: Slot, v: i32) -> i16 {
        let v = v.clamp(-output::FFB_MAX, output::FFB_MAX) as i64 * self.gains[slot as usize] as i64 / 100 * self.gain as i64 / 100;
        (v * 0x7FFF / output::FFB_MAX as i64).clamp(-0x7FFF, 0x7FFF) as i16
    }

    /// `v` (0..=FFB_MAX) as an evdev saturation, under the overall gain and the slot's own.
    fn saturation(&self, slot: Slot, v: i32) -> u16 {
        let v = v.clamp(0, output::FFB_MAX) as i64 * self.gains[slot as usize] as i64 / 100 * self.gain as i64 / 100;
        (v * 0xFFFF / output::FFB_MAX as i64).min(0xFFFF) as u16
    }

    fn play(&mut self, slot: Slot) {
        let s = self.state;
        let kind = match slot {
            Slot::Constant => {
                // direction 0x4000: positive levels pull to the left; the protocol's positive
                // value pushes to the right
                let v = if self.invert { s.constant } else { -s.constant };
                FFEffectKind::Constant { level: self.level(slot, v), envelope: no_envelope() }
            }
            Slot::Spring if self.has_spring => {
                let l = self.level(slot, s.spring);
                let sat = self.saturation(slot, s.spring_saturation);
                // the center along the axis: its positive side the wheel turned right
                // the game's travel (its lock) is part of the wheel's
                let center = (s.spring_center.clamp(-output::FFB_MAX, output::FFB_MAX) as i64 * self.travel / 1000 * 0x7FFF
                    / output::FFB_MAX as i64) as i16;
                let c = FFCondition { right_saturation: sat, left_saturation: sat, right_coefficient: l, left_coefficient: l, deadband: 0, center };
                FFEffectKind::Spring { condition: [c, c] }
            }
            Slot::Spring => {
                if self.has_autocenter {
                    let _ = self.dev.set_ff_autocenter((self.level(slot, s.spring.max(0)) as u16).saturating_mul(2));
                }
                return;
            }
            Slot::Damper => {
                let Some(code) = self.damper_kind else { return };
                let l = self.level(slot, s.damper.max(0));
                if code == FFEffectCode::FF_DAMPER {
                    // the evdev crate's damper has no conditions: uploaded by hand
                    if let Err(e) = self.raw_damper(l) {
                        eprintln!("ffb: {}: damper failed: {e}", self.path);
                    }
                    return;
                }
                let c = FFCondition { right_saturation: 0xFFFF, left_saturation: 0xFFFF, right_coefficient: l, left_coefficient: l, deadband: 0, center: 0 };
                FFEffectKind::Friction { condition: [c, c] }
            }
            Slot::Vibration if self.has_sine => FFEffectKind::Periodic {
                waveform: FFWaveform::Sine,
                period: if s.period > 0 { s.period.min(0xFFFF) as u16 } else { DEFAULT_PERIOD_MS as u16 },
                magnitude: self.level(slot, s.vibration.max(0)),
                offset: 0,
                phase: 0,
                envelope: no_envelope(),
            },
            Slot::Vibration => return,
        };
        let data = FFEffectData {
            direction: 0x4000,
            trigger: FFTrigger::default(),
            // length 0: until stopped
            replay: FFReplay { length: 0, delay: 0 },
            kind,
        };
        let effect = &mut self.effects[slot as usize];
        let result = match effect {
            Some(e) => e.update(data),
            None => self.dev.upload_ff_effect(data).and_then(|mut e| {
                e.play(1)?;
                *effect = Some(e);
                Ok(())
            }),
        };
        if let Err(e) = result {
            eprintln!("ffb: {}: effect {} failed: {e}", self.path, slot as usize);
        }
    }
}

impl Wheel {
    /// FF_DAMPER of coefficient `level` on both sides, uploaded through EVIOCSFF (new, then
    /// updated in place under its id), started once.
    fn raw_damper(&mut self, level: i16) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        let c = RawCondition { right_saturation: 0xFFFF, left_saturation: 0xFFFF, right_coeff: level, left_coeff: level, deadband: 0, center: 0 };
        let mut e = RawEffect {
            kind: FFEffectCode::FF_DAMPER.0,
            id: self.damper_id.unwrap_or(-1),
            direction: 0x4000,
            trigger: [0; 2],
            replay: [0; 2],
            union: RawUnion { condition: [c, c] },
        };
        let fd = self.dev.as_raw_fd();
        // EVIOCSFF: _IOW('E', 0x80, struct ff_effect); the kernel writes the new id back
        let request = (1u64 << 30) | ((std::mem::size_of::<RawEffect>() as u64) << 16) | (0x45 << 8) | 0x80;
        if unsafe { libc::ioctl(fd, request as _, &mut e as *mut RawEffect) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if self.damper_id.is_none() {
            self.damper_id = Some(e.id);
            let ev = libc::input_event { time: libc::timeval { tv_sec: 0, tv_usec: 0 }, type_: 0x15, code: e.id as u16, value: 1 };
            let size = std::mem::size_of::<libc::input_event>();
            if unsafe { libc::write(fd, &ev as *const _ as *const libc::c_void, size) } != size as isize {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

/// `struct ff_condition_effect`.
#[repr(C)]
#[derive(Clone, Copy)]
struct RawCondition {
    right_saturation: u16,
    left_saturation: u16,
    right_coeff: i16,
    left_coeff: i16,
    deadband: u16,
    center: i16,
}

/// `struct ff_effect`'s union: its largest member (periodic, with a pointer) sets its size.
#[repr(C)]
union RawUnion {
    condition: [RawCondition; 2],
    _periodic: [u64; 4],
}

/// `struct ff_effect`.
#[repr(C)]
struct RawEffect {
    kind: u16,
    id: i16,
    direction: u16,
    trigger: [u16; 2],
    replay: [u16; 2],
    union: RawUnion,
}

// the launcher is 64-bit: the kernel's struct ff_effect is 48 bytes
const _: () = assert!(std::mem::size_of::<RawEffect>() == 48);

fn no_envelope() -> FFEnvelope {
    FFEnvelope { attack_length: 0, attack_level: 0, fade_length: 0, fade_level: 0 }
}
