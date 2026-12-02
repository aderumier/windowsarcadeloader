//! The Price is Right Shell Game (`data\game.exe` 1.41, Direct3D 9, 32-bit, the same engine as
//! Robin Hood): `WAL_ARCADEPC_BOARD=shellgame`, x86 build.
//!
//! - **Working directory.** The game reads `.\game.ini` and `cfg\sg*.CFG` from the dump's root
//!   (the cabinet's `start.bat` runs `data\game.exe` from there); the launcher starts it in
//!   `data`: the payload goes up one folder before the game's code runs.
//! - **Board.** With `game.ini`'s `HIDENABLE=1` (the profile answers it, whatever the file
//!   says) the game opens `COM1`, `COM2`... until a board answers (9600 bauds), from a thread
//!   (`0x45e010`). Packets of 10 bytes both ways: `55 cmd sub w0 w1 w2 AA`, the three words
//!   big-endian. The game's polls: `72 00` while the board is offline (the board answers `C0`,
//!   its version in the six bytes, and is online), then `64 02` and `71 02` at each tick (the
//!   board answers `90 02`, its switches, and `B0`, its dispenser). Its other packets need no
//!   answer: `13 n on` the lamps, `23 02 n` pay `n` tickets, `23 03` / `23 04` the coin meters.
//! - **Switches** (`90 02`, active low): `w1:w2` is the input word, read at `0x45d690`: bit 3
//!   coin 1, bit 2 coin 2, bit 5 service credit (the board's thread counts each press), bit 9
//!   test, bit 16 left, bit 18 centre, bit 19 right.
//! - **Tickets.** `B0`'s `w1` is the tickets the dispenser still owes (the game shows
//!   `TICKETS OWED`): paid at once, always 0.
//! - **Dongle.** A HASP HL, its API linked in the executable: the profile's patches log in at
//!   once and its memory (file `0xfff5`, offset 0x20) reads `GWSG` ... `UNIV` with region 1
//!   (else the boot stops on `SECURITY ERROR`).
//! - **Free play.** `coinfree` of the operator settings (`cfg\sg*.CFG`), loaded at `0x45d210`:
//!   the common `WAL_FREEPLAY` replaces the loaded value.
//!
//! Natives: `left center right coin coin2 service test`.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{input, log, serial};

/// Any COM port the game tries (COM1 first).
const PORT: &str = "COM*";
/// The load of `coinfree` (`mov eax, [eax+8]; mov ecx, [eax]`), relative to the executable:
/// replaced with `mov ecx, value`.
const FREE_PLAY_LOAD: usize = 0x5d225;

const HEAD: u8 = 0x55;
const TAIL: u8 = 0xAA;
/// The game's polls.
const QUERY_VERSION: u8 = 0x72;
const QUERY_SWITCHES: u8 = 0x64;
const QUERY_DISPENSER: u8 = 0x71;
/// The board's answers.
const VERSION: u8 = 0xC0;
const SWITCHES: u8 = 0x90;
const DISPENSER: u8 = 0xB0;
const PAY: u8 = 0x23;
/// The board's version, shown in the operator menu.
const VERSION_TEXT: &[u8; 6] = b"WAL100";

const NATIVES: &[(&str, u32)] = &[
    ("coin", 1 << 3),
    ("coin2", 1 << 2),
    ("service", 1 << 5),
    ("test", 1 << 9),
    ("left", 1 << 16),
    ("center", 1 << 18),
    ("right", 1 << 19),
];

const DEFAULTS: &[(&str, &str)] = &[
    // the three cabinet buttons: the stick's left / down / right and the pad's bottom row
    ("left", "left"),
    ("down", "center"),
    ("right", "right"),
    ("b1", "left"),
    ("b2", "center"),
    ("b3", "right"),
    ("start", "center"),
    ("coin", "coin"),
    ("service", "service"),
    ("test", "test"),
];

fn map() -> &'static ButtonMap<u32> {
    static MAP: OnceLock<ButtonMap<u32>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

static POLLS: AtomicU64 = AtomicU64::new(0);

/// A 10-byte packet.
fn packet(cmd: u8, sub: u8, w: [u16; 3]) -> [u8; 10] {
    let [a, b, c] = w.map(u16::to_be_bytes);
    [HEAD, cmd, sub, a[0], a[1], b[0], b[1], c[0], c[1], TAIL]
}

/// The switches' packet: the held inputs' bits cleared.
fn switches(held: u32) -> [u8; 10] {
    let word = !held;
    packet(SWITCHES, 2, [0xFFFF, (word >> 16) as u16, word as u16])
}

fn held() -> u32 {
    let mut bits = 0;
    map().for_each_pressed(&input(0), |b| bits |= b);
    bits
}

fn handler(p: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    // the game writes one packet per call; several are handled alike
    for p in p.chunks(10).filter(|p| p.len() == 10 && p[0] == HEAD && p[9] == TAIL) {
        match p[1] {
            QUERY_VERSION => {
                let v = VERSION_TEXT;
                out.extend_from_slice(&packet(VERSION, 0, [u16::from_be_bytes([v[0], v[1]]), u16::from_be_bytes([v[2], v[3]]), u16::from_be_bytes([v[4], v[5]])]));
                log!("shellgame: board version asked");
            }
            QUERY_SWITCHES => {
                if POLLS.fetch_add(1, Ordering::Relaxed) == 0 {
                    log!("shellgame: first poll of the board");
                }
                out.extend_from_slice(&switches(held()));
            }
            // nothing owed: the tickets are paid at once
            QUERY_DISPENSER => out.extend_from_slice(&packet(DISPENSER, 0, [0, 0, 0])),
            PAY if p[2] == 2 => log!("shellgame: {} ticket(s) paid", u16::from_be_bytes([p[3], p[4]])),
            _ => {}
        }
    }
    out
}

pub fn init() {
    let ok = std::env::set_current_dir("..").is_ok();
    log!("shellgame: working directory {:?}", if ok { std::env::current_dir().ok() } else { None });
    if let Some(on) = wal_payload_common::free_play("WAL_ARCADEPC_FREEPLAY") {
        wal_payload_common::patches::apply_list(&format!("{FREE_PLAY_LOAD:#x}:B9{:02X}000000", on as u8));
        log!("shellgame: free play {}", if on { "on" } else { "off" });
    }
    serial::install(PORT, handler);
    log!("shellgame: board on {PORT}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets() {
        assert_eq!(packet(VERSION, 0, [0x5741, 0x4c31, 0x3030]), [0x55, 0xC0, 0, 0x57, 0x41, 0x4c, 0x31, 0x30, 0x30, 0xAA]);
        // left held: bit 16 cleared (w1 bit 0)
        assert_eq!(switches(1 << 16), [0x55, 0x90, 2, 0xFF, 0xFF, 0xFF, 0xFE, 0xFF, 0xFF, 0xAA]);
        assert_eq!(handler(&packet(QUERY_DISPENSER, 2, [0; 3])), packet(DISPENSER, 0, [0; 3]).to_vec());
        assert!(handler(&packet(0x13, 1, [1, 0, 0])).is_empty());
    }
}
