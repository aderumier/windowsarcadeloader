//! Steering board of Taito Type X driving cabinets (Valve Limit R): the wheel's motor
//! (force feedback) driver on a serial port, which also reports the wheel position.
//!
//! `WAL_TYPEX_WHEEL_PORT=COM1` enables it. The game writes 2-byte commands (38400 baud) and
//! reads a 2-byte reply to each one:
//! * `20 xx` reset: `A0 00` (ready).
//! * `1F xx` motor stop, before the position reports: `1F 00` (bit 7 clear: the board is
//!   already calibrated, the game skips its wheel calibration).
//! * `11 xx` starts the position reports: from then on every command (the motor forces) is
//!   answered with the position, `0x400 | pos` big endian (pos 10 bits, 0 = right; the game
//!   takes the low 10 bits when the first byte has a bit in 0x0C).
//! * other commands before that: `8C A0` (status after calibration).
//!
//! Wheel = player 1's `lx` (`WAL_TYPEX_WHEEL_AXIS`, `-` inverts).
//!
//! Force feedback: the board makes the forces from the effects the game sets (Valve Limit R,
//! Battle Gear 4), each command's argument a value of 0..0x7F (0x80 the middle of the signed
//! ones):
//! * `01`: a constant torque, `0x80` none, above to the left;
//! * `0D`: the game's own torque, the same scale, streamed every frame (Battle Gear 4: with the
//!   wheel turned left it falls below `0x80`, pushing it back);
//! * `02` friction and `04` damper: forces against the wheel's movement (played as the damper);
//! * `03`: a centering spring (Battle Gear 4: stiffer with the speed, `0x80` in its menus);
//! * `05` / `06`: a vibration's frequency (Hz) and amplitude (0..0x7F, as the other arguments;
//!   Valve Limit R pulses it on and off up to `0x32` at 8 Hz).
//!
//! Sent to the launcher as player 1's force feedback outputs (the two torques added), on change
//! and every second again (not with `WAL_TYPEX_FFB_MODE=emulated`: Battle Gear 4's forces from
//! its memory, `ffb.rs`). `WAL_TYPEX_WHEEL_FFB` (percent, default 100; 0 off) scales them;
//! `WAL_TYPEX_WHEEL_LOG=1` logs the commands.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use wal_payload_common::{log, send_output, serial};
use wal_protocol::{Axis, output};

static REPORTING: AtomicBool = AtomicBool::new(false);
/// The wheel axis (`Axis` index) and bit 7 set when inverted.
static AXIS: AtomicU8 = AtomicU8::new(Axis::LeftX as u8);

pub(crate) fn init() {
    let Ok(port) = std::env::var("WAL_TYPEX_WHEEL_PORT") else { return };
    if let Ok(name) = std::env::var("WAL_TYPEX_WHEEL_AXIS") {
        let name = name.trim();
        let (axis, inverted) = name.strip_prefix('-').map_or((name, false), |n| (n, true));
        match Axis::from_name(axis) {
            Some(a) => AXIS.store(a as u8 | if inverted { 0x80 } else { 0 }, Ordering::Relaxed),
            None => log!("wheel: unknown axis {name:?}"),
        }
    }
    serial::install(port.trim(), process);
    log!("wheel: steering board on {}", port.trim());
}

/// Wheel position, 10 bits: 0 = full right, 1023 = full left.
fn position() -> u16 {
    let a = AXIS.load(Ordering::Relaxed);
    let axis = Axis::ALL[(a & 0x7F) as usize];
    let v = wal_payload_common::input(0).axis_u16(axis);
    let v = if a & 0x80 != 0 { !v } else { v };
    (!v) >> 6
}

fn process(packet: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(packet.len());
    for cmd in packet.chunks(2) {
        trace(cmd);
        if cmd.len() == 2 {
            effect(cmd[0], cmd[1]);
        }
        let reply = match cmd[0] {
            0x20 => {
                REPORTING.store(false, Ordering::Relaxed);
                [0xA0, 0x00]
            }
            0x1F if !REPORTING.load(Ordering::Relaxed) => [0x1F, 0x00],
            c => {
                if c == 0x11 && !REPORTING.swap(true, Ordering::Relaxed) {
                    log!("wheel: position reports started");
                }
                if REPORTING.load(Ordering::Relaxed) { (0x400 | position()).to_be_bytes() } else { [0x8C, 0xA0] }
            }
        };
        out.extend_from_slice(&reply);
    }
    out
}

/// `WAL_TYPEX_WHEEL_LOG=1`: each command logged when its argument changes (the first 2000).
fn trace(cmd: &[u8]) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static LAST: std::sync::Mutex<(u32, [i16; 256])> = std::sync::Mutex::new((0, [-1; 256]));
    if !*ON.get_or_init(|| std::env::var("WAL_TYPEX_WHEEL_LOG").is_ok_and(|v| v.trim() == "1")) || cmd.len() < 2 {
        return;
    }
    let mut last = LAST.lock().unwrap();
    if last.0 >= 2000 || last.1[cmd[0] as usize] == cmd[1] as i16 {
        return;
    }
    last.0 += 1;
    last.1[cmd[0] as usize] = cmd[1] as i16;
    log!("wheel: {:02X} {:02X} (position {})", cmd[0], cmd[1], position());
}

/// The effects' values, by command (`01`..`0D`).
static EFFECTS: std::sync::Mutex<Effects> =
    std::sync::Mutex::new(Effects { args: [0, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80], sent: [i32::MIN; 6], refreshed: None });

struct Effects {
    args: [u8; 14],
    sent: [i32; 6],
    refreshed: Option<std::time::Instant>,
}

fn ffb_percent() -> i32 {
    static P: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *P.get_or_init(|| std::env::var("WAL_TYPEX_WHEEL_FFB").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(100).clamp(0, 200))
}

/// The outputs (constant, spring, damper, vibration, its period) from the effects' arguments.
fn outputs(a: &[u8; 14]) -> [i32; 5] {
    let max = output::FFB_MAX;
    let unit = |v: u8| v.min(0x80) as i32 * max / 0x80;
    // 0x80 none, above to the left: the outputs' > 0 to the right
    let torque = -((a[0x01] as i32 - 0x80) + (a[0x0D] as i32 - 0x80));
    let constant = (torque * max / 0x7F).clamp(-max, max);
    let (frequency, amplitude) = (a[0x05] as i32, a[0x06] as i32);
    let (vibration, period) = if frequency > 0 && amplitude > 0 { ((amplitude * max / 0x7F).min(max), 1000 / frequency) } else { (0, 0) };
    [constant, unit(a[0x03]), unit(a[0x02]).max(unit(a[0x04])), vibration, period]
}

/// A command's effect: the outputs on change, every second again.
fn effect(cmd: u8, arg: u8) {
    let percent = ffb_percent();
    if percent == 0 || crate::ffb::emulated() || !matches!(cmd, 0x01..=0x06 | 0x0D) {
        return;
    }
    let mut e = EFFECTS.lock().unwrap();
    e.args[cmd as usize] = arg;
    let o = outputs(&e.args);
    let refresh = e.refreshed.is_none_or(|t| t.elapsed().as_secs() >= 1);
    if refresh {
        e.refreshed = Some(std::time::Instant::now());
    }
    let ids = [output::FFB_CONSTANT, output::FFB_SPRING, output::FFB_DAMPER, output::FFB_VIBRATION, output::FFB_VIBRATION_PERIOD];
    for (i, (id, v)) in ids.into_iter().zip(o).enumerate() {
        let v = if id == output::FFB_VIBRATION_PERIOD { v } else { v * percent / 100 };
        if refresh || e.sent[i] != v {
            if e.sent[i] == i32::MIN {
                log!("wheel: first force feedback output {id} = {v}");
            }
            e.sent[i] = v;
            send_output(0, id, v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects() {
        let mut a = [0u8; 14];
        a[0x01] = 0x80;
        a[0x0D] = 0x80;
        assert_eq!(outputs(&a), [0, 0, 0, 0, 0]);
        // the game's torque below 0x80: pushing to the right
        a[0x0D] = 0x2C;
        assert_eq!(outputs(&a)[0], 0x54 * 10000 / 0x7F);
        a[0x0D] = 0x80;
        a[0x01] = 0xFF;
        assert_eq!(outputs(&a)[0], -10000);
        a[0x03] = 0x80;
        a[0x02] = 0x60;
        a[0x04] = 0x70;
        a[0x05] = 10;
        a[0x06] = 0xFF;
        assert_eq!(&outputs(&a)[1..], &[10000, 0x70 * 10000 / 0x80, 10000, 100]);
    }
}
