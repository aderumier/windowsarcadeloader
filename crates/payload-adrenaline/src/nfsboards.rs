//! Need for Speed Heat Takedown's other cabinet boards, next to the steering board
//! (`steering.rs`), emulated on their own serial ports so the game drives them itself; their
//! lights are the network outputs (`WAL_OUTPUTS`).
//!
//! - **LED strips board** ([`LED_PORT`], Sarbakan's `SBK.LEDSystem.LedControllerLib`): product
//!   6, firmware 9 (pixels red, green, blue: firmware 10 adds an alpha byte), card 0 (`CardId`
//!   is 14 minus the reported one), 12 V present, [`LED_CHANNELS`] strips of 400 pixels.
//!   `PASS_THRU_CMD` (2) gives strips: index, pixel count (u16), the pixels; each strip's
//!   average colour is `strip<n>_r` / `_g` / `_b`. `SET_OUTPUT` (6) switches the board's two
//!   12 V outputs (`ledboard_out1`, `ledboard_out2`), `GET_OUTPUT` (7) answers them.
//! - **Spotlight board** ([`SPOT_PORT`], `SBK.SpotlightControllerLib`): product 25, card 0
//!   (`CardId` is the reported one minus 1). `SET_COLOR` (3: red, green, blue) is
//!   `spotlight_r` / `_g` / `_b`, `SET_CHASER_MODE` (4) `spotlight_chaser`.
//!
//! Frames as the steering board's (`FE 00 cmd len(u16) payload.. sum`), written by the game in
//! pieces (the `FE`, the message, the sum: `SerialProtocol_Leds`): gathered per port. Each port
//! is exclusive (a second open refused while it is open, as a real port): the managers probe
//! every listed port, a board another manager holds is not theirs.

use std::sync::Mutex;

use wal_payload_common::{log, outputs, serial};

pub const LED_PORT: &str = "COM4";
pub const SPOT_PORT: &str = "COM5";
const DLE: u8 = 0xFE;

const GET_TARGET_INFO: u8 = 1;
const PASS_THRU: u8 = 2;
const GET_CTRL_INFO: u8 = 5;
const SET_OUTPUT: u8 = 6;
const GET_OUTPUT: u8 = 7;
const GET_CARD_ID: u8 = 2;
const SET_COLOR: u8 = 3;
const SET_CHASER: u8 = 4;

const LED_CHANNELS: u8 = 8;
const LED_PIXELS: u16 = 400;

/// The boards' ports, each listed after the steering board's.
pub const PORTS: [&str; 2] = [LED_PORT, SPOT_PORT];

fn frame(cmd: u8, payload: &[u8]) -> Vec<u8> {
    let mut body = vec![0, cmd, payload.len() as u8, (payload.len() >> 8) as u8];
    body.extend_from_slice(payload);
    let sum = body.iter().fold(DLE, |s, b| s ^ b);
    body.push(sum);
    let mut out = vec![DLE];
    for b in body {
        out.push(b);
        if b == DLE {
            out.push(DLE);
        }
    }
    out
}

/// The length of the complete frame at the start of `b` (`FE`, header, payload, sum, the sum
/// escaped as `FE FE`), if all there; junk before a `FE` is a frame of its own length.
fn frame_len(b: &[u8]) -> Option<usize> {
    if b.first() != Some(&DLE) {
        return Some(b.iter().position(|&x| x == DLE).unwrap_or(b.len()));
    }
    let len = usize::from(u16::from_le_bytes([*b.get(3)?, *b.get(4)?]));
    let sum = 5 + len;
    let end = if *b.get(sum)? == DLE { sum + 2 } else { sum + 1 };
    (b.len() >= end).then_some(end)
}

/// The complete frames of `pending` plus `data`, the rest kept.
fn gather(pending: &mut Vec<u8>, data: &[u8]) -> Vec<Vec<u8>> {
    pending.extend_from_slice(data);
    let mut frames = Vec::new();
    while let Some(n) = frame_len(pending) {
        if n == 0 {
            break;
        }
        let f: Vec<u8> = pending.drain(..n).collect();
        if f[0] == DLE {
            frames.push(f);
        }
    }
    frames
}

/// Each strip's average colour of a `PASS_THRU_CMD` payload (3 bytes a pixel).
fn strip_colours(payload: &[u8]) -> Vec<(u8, [u8; 3])> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 3 <= payload.len() {
        let strip = payload[at];
        let count = usize::from(u16::from_le_bytes([payload[at + 1], payload[at + 2]]));
        at += 3;
        let pixels = &payload[at..(at + count * 3).min(payload.len())];
        at += count * 3;
        let n = (pixels.len() / 3).max(1) as u32;
        let mut sum = [0u32; 3];
        for p in pixels.chunks_exact(3) {
            for c in 0..3 {
                sum[c] += u32::from(p[c]);
            }
        }
        out.push((strip, sum.map(|s| (s / n) as u8)));
    }
    out
}

static LED_PENDING: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static LED_OUTPUTS: Mutex<[u8; 2]> = Mutex::new([0; 2]);
static SPOT_PENDING: Mutex<Vec<u8>> = Mutex::new(Vec::new());

fn led_handler(data: &[u8]) -> Vec<u8> {
    let frames = gather(&mut LED_PENDING.lock().unwrap(), data);
    let mut out = Vec::new();
    for f in frames {
        let (cmd, payload) = (f[2], &f[5..f.len() - if f.ends_with(&[DLE, DLE]) { 2 } else { 1 }]);
        match cmd {
            // firmware 9.0, hardware 1.0, product 6
            GET_TARGET_INFO => out.extend(frame(cmd, &[9, 0, 1, 0, 6, 0])),
            // card 14 (the game's 0), 12 V monitored present, the strips
            GET_CTRL_INFO => out.extend(frame(cmd, &[14, 0, LED_CHANNELS, LED_PIXELS as u8, (LED_PIXELS >> 8) as u8])),
            PASS_THRU => {
                for (strip, [r, g, b]) in strip_colours(payload) {
                    outputs::set(&format!("strip{strip}_r"), i32::from(r));
                    outputs::set(&format!("strip{strip}_g"), i32::from(g));
                    outputs::set(&format!("strip{strip}_b"), i32::from(b));
                }
                out.extend(frame(cmd, &[]));
            }
            SET_OUTPUT => {
                let mut o = LED_OUTPUTS.lock().unwrap();
                *o = [payload.first().copied().unwrap_or(0), payload.get(1).copied().unwrap_or(0)];
                outputs::set("ledboard_out1", i32::from(o[0] != 0));
                outputs::set("ledboard_out2", i32::from(o[1] != 0));
                out.extend(frame(cmd, &[]));
            }
            GET_OUTPUT => out.extend(frame(cmd, &*LED_OUTPUTS.lock().unwrap())),
            _ => out.extend(frame(cmd, &[])),
        }
    }
    out
}

fn spot_handler(data: &[u8]) -> Vec<u8> {
    let frames = gather(&mut SPOT_PENDING.lock().unwrap(), data);
    let mut out = Vec::new();
    for f in frames {
        let (cmd, payload) = (f[2], &f[5..f.len() - if f.ends_with(&[DLE, DLE]) { 2 } else { 1 }]);
        match cmd {
            GET_TARGET_INFO => out.extend(frame(cmd, &[1, 0, 1, 0, 25, 0])),
            // card 1 (the game's 0)
            GET_CARD_ID => out.extend(frame(cmd, &[1])),
            SET_COLOR => {
                for (i, c) in ["r", "g", "b"].iter().enumerate() {
                    outputs::set(&format!("spotlight_{c}"), i32::from(payload.get(i).copied().unwrap_or(0)));
                }
                out.extend(frame(cmd, &[]));
            }
            SET_CHASER => {
                outputs::set("spotlight_chaser", i32::from(payload.first().is_some_and(|&b| b != 0)));
                out.extend(frame(cmd, &[]));
            }
            _ => out.extend(frame(cmd, &[])),
        }
    }
    out
}

pub fn init() {
    serial::install_in(LED_PORT, led_handler, &[]);
    serial::install_in(SPOT_PORT, spot_handler, &[]);
    log!("nfs: LED strips board on {LED_PORT}, spotlight board on {SPOT_PORT}");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The game's writes of one frame: the `FE`, the message (its length filled), the sum.
    fn pieces(msg: &[u8]) -> Vec<Vec<u8>> {
        let sum = msg.iter().fold(DLE, |s, b| s ^ b);
        let mut last = vec![sum];
        if sum == DLE {
            last.push(DLE);
        }
        vec![vec![DLE], msg.to_vec(), last]
    }

    fn reply_of(handler: fn(&[u8]) -> Vec<u8>, msg: &[u8]) -> Vec<u8> {
        let p = pieces(msg);
        assert!(handler(&p[0]).is_empty() && handler(&p[1]).is_empty());
        handler(&p[2])
    }

    #[test]
    fn led_board_identified_from_pieces() {
        // TargetInfoMsg: header (4) + payload (6) + the sum = the game's 11 bytes, no FE
        let r = reply_of(led_handler, &[0, GET_TARGET_INFO, 0, 0]);
        assert_eq!(&r[..11], &[DLE, 0, 1, 6, 0, 9, 0, 1, 0, 6, 0]);
        let r = reply_of(led_handler, &[0, GET_CTRL_INFO, 0, 0]);
        assert_eq!(r[5], 14); // CardId 14 - 14 = 0
        assert_eq!(r[6], 0); // 12 V present
    }

    #[test]
    fn strips_averaged() {
        // strip 2: two pixels (255 0 0) and (1 254 0): an unescaped FE in the pixels
        let p = [2, 2, 0, 255, 0, 0, 1, 254, 0];
        assert_eq!(strip_colours(&p), vec![(2, [128, 127, 0])]);
        let mut msg = vec![0, PASS_THRU, p.len() as u8, 0];
        msg.extend_from_slice(&p);
        assert_eq!(reply_of(led_handler, &msg), frame(PASS_THRU, &[]));
    }

    #[test]
    fn spotlight_identified() {
        let r = reply_of(spot_handler, &[0, GET_TARGET_INFO, 0, 0]);
        assert_eq!(u16::from_le_bytes([r[9], r[10]]), 25);
        assert_eq!(reply_of(spot_handler, &[0, GET_CARD_ID, 0, 0])[5], 1);
    }
}
