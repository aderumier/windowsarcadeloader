//! `WAL_RINGEDGE_IC_CARD=<port>` (e.g. `COM2`): Border Break's IC card reader/writer (a Maxell
//! contactless reader) on that serial port, with one card in a file. The game checks the
//! reader at boot ("CHECKING IC CARD R/W": no answer to its wake-up within about 3 seconds is
//! "error 23", the reader's error bit in the card slot manager).
//!
//! Protocol (Air Burst's nrs.exe: commands FUN_006d3210, reply parser FUN_006d2e80): the host
//! writes a raw command (opcode, then big-endian parameters; no framing, no checksum), the
//! reader answers a status byte and, by status and command, a fixed number of bytes (the host
//! counts them: a reply too long never completes).
//!
//! | command | reply |
//! |---|---|
//! | `F7` wake-up, `28` start, `38` end, `68 a b` setting (`68 01 xx`: antenna), `B8 CF` baud | `0A` |
//! | `48` status | `1A 40` (bit 0x40: ready) |
//! | `4D` inventory | `0B 00 <type> 00 00 <id:4>` a card (type FF: 4 KB), `5A` none |
//! | `2D <id:4> <key:4>` select | `8B` |
//! | `0D <block:2>` read 128 bytes from block (8 bytes) `block` | `2B <128 bytes>` |
//! | `ED` write session | `8B 00 00` (write pointer 0) |
//! | `8D <n:2>` skip | `8B <pointer:2>` (pointer + n) |
//! | `CD <8 bytes>` write at the pointer | `8B <pointer:2>` (pointer + 1) |
//! | `AD <id:4>` halt | `8B` (the card answers `4D` again after the next `28`) |
//!
//! A read (FUN_005942b0): `68 01 xx` (one of 7 antennas), `28`, then for each card `4D`, `2D`,
//! `0D` the 64-byte header (blocks 0-7) and the data (block 8 on, up to 0xfc0 bytes), `AD`;
//! `4D` answered `5A` on every antenna, then `38`. A write (FUN_00594c20) reads the card again
//! and writes only the 8-byte units that differ (`ED`, `8D`, `CD`), verified by reading them.
//! The game never writes the header.
//!
//! The card: `WAL_RINGEDGE_IC_CARD_FILE` (default `iccard.bin` in the save folder
//! `WAL_RINGEDGE_SAVE`, default `sv`), its 4096 bytes, written back when the game halts it.
//! Created blank when absent: the header has `BPU` at 0x10 and a card serial (big-endian at
//! 0x2c, which the game accepts in 0x1300-0x1310 or from 0x1400: 0x1400), the data zero (a blank
//! card: the game offers to register a new pilot on it, FUN_004935c0). The card input inserts
//! and removes it (the slot's sensor: [`slot_sensor`]); `WAL_RINGEDGE_IC_CARD_INSERTED=1` puts it in at start. Without
//! `WAL_RINGEDGE_IC_CARD_FILE` and the card input never pressed the reader stays empty.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use wal_payload_common::{log, serial};

const SIZE: usize = 4096;
/// the card type answered to `4D`: 0xff, a 4 KB card (FUN_005924f0: 0xfc0 data bytes)
const TYPE: u8 = 0xFF;
const ID: u32 = 0x5342_0001;
const SERIAL: u32 = 0x1400;

static INSERTED: AtomicBool = AtomicBool::new(false);
/// `WAL_RINGEDGE_IC_CARD_LOG=1`: every command (but the reads) and its reply in the log
static TRACE: AtomicBool = AtomicBool::new(false);

struct Reader {
    /// the bytes of the command being written (the game writes them one at a time)
    command: Vec<u8>,
    card: Option<Box<[u8; SIZE]>>,
    /// halted by `AD` (no answer to `4D` until the next `28`)
    halted: bool,
    pointer: usize,
    dirty: bool,
}

static READER: Mutex<Reader> = Mutex::new(Reader { command: Vec::new(), card: None, halted: false, pointer: 0, dirty: false });

fn card_path() -> PathBuf {
    let save = std::env::var("WAL_RINGEDGE_SAVE").unwrap_or_else(|_| "sv".into());
    let file = std::env::var("WAL_RINGEDGE_IC_CARD_FILE").unwrap_or_else(|_| "iccard.bin".into());
    PathBuf::from(save.trim()).join(file.trim())
}

fn blank() -> Box<[u8; SIZE]> {
    let mut card = Box::new([0u8; SIZE]);
    card[0x10..0x13].copy_from_slice(b"BPU");
    card[0x2c..0x30].copy_from_slice(&SERIAL.to_be_bytes());
    card
}

fn load() -> Box<[u8; SIZE]> {
    let path = card_path();
    match std::fs::read(&path) {
        Ok(bytes) => {
            let mut card = blank();
            let n = bytes.len().min(SIZE);
            card[..n].copy_from_slice(&bytes[..n]);
            card
        }
        Err(_) => {
            let card = blank();
            save(&card);
            log!("iccard: new blank card {}", path.display());
            card
        }
    }
}

fn save(card: &[u8; SIZE]) {
    let path = card_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&path, card) {
        log!("iccard: cannot write {}: {e}", path.display());
    }
}

pub(crate) fn init() {
    let Ok(port) = std::env::var("WAL_RINGEDGE_IC_CARD") else { return };
    let port = port.trim();
    if port.is_empty() || port == "0" {
        return;
    }
    let inserted = std::env::var("WAL_RINGEDGE_IC_CARD_INSERTED").is_ok_and(|v| v.trim() == "1");
    INSERTED.store(inserted, Ordering::Relaxed);
    TRACE.store(std::env::var("WAL_RINGEDGE_IC_CARD_LOG").is_ok_and(|v| v.trim() == "1"), Ordering::Relaxed);
    serial::install(port, reply);
    wal_payload_common::jvs_board::set_switches_hook(slot_sensor);
    log!("iccard: IC card reader/writer on {port}, card {} {}", card_path().display(), if inserted { "inserted" } else { "out" });
    // the card input inserts / removes the card
    std::thread::spawn(|| {
        let mut held = false;
        loop {
            let pressed = wal_payload_common::input(0).pressed(wal_protocol::button::CARD);
            if pressed && !held {
                let now = !INSERTED.load(Ordering::Relaxed);
                INSERTED.store(now, Ordering::Relaxed);
                log!("iccard: card {}", if now { "inserted" } else { "removed" });
            }
            held = pressed;
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    });
}

/// The card slot's sensor, player 1's button 8 on the JVS board (switch byte 2, 0x04: the
/// input test's CARD IN, bit 0x8000 of the game's switches): on while the card is in, the game
/// reads it then (the insert-card screen sends nothing to the reader before). Button 8 is
/// the touch's input, which must not reach the sensor.
fn slot_sensor(players: &mut [wal_payload_common::jvs_board::Switches]) {
    if let Some(p1) = players.first_mut() {
        p1.1 = (p1.1 & !0x04) | if INSERTED.load(Ordering::Relaxed) { 0x04 } else { 0 };
    }
}

/// A command's length from its first byte.
fn length(command: u8) -> usize {
    match command {
        0xB8 => 2,
        0x68 | 0x0D | 0x8D => 3,
        0xAD => 5,
        0x2D | 0xCD => 9,
        _ => 1,
    }
}

fn pointer_reply(pointer: usize) -> Vec<u8> {
    let p = (pointer as u16).to_be_bytes();
    vec![0x8B, p[0], p[1]]
}

impl Reader {
    fn flush(&mut self) {
        if self.dirty {
            if let Some(card) = &self.card {
                save(card);
                log!("iccard: card written");
            }
            self.dirty = false;
        }
    }

    fn execute(&mut self, c: &[u8]) -> Vec<u8> {
        let inserted = INSERTED.load(Ordering::Relaxed);
        if !inserted {
            self.flush();
            self.card = None;
        }
        match c[0] {
            // reader status: ready (bit 0x40)
            0x48 => vec![0x1A, 0x40],
            // start of a pass: every card in the field answers again
            0x28 | 0xF7 => {
                self.halted = false;
                vec![0x0A]
            }
            0x38 => {
                self.flush();
                vec![0x0A]
            }
            0x4D => {
                if !inserted || self.halted {
                    return vec![0x5A];
                }
                if self.card.is_none() {
                    self.card = Some(load());
                }
                let mut out = vec![0x0B, 0x00, TYPE, 0x00, 0x00];
                out.extend_from_slice(&ID.to_be_bytes());
                out
            }
            0x2D => vec![0x8B],
            0xAD => {
                self.halted = true;
                self.flush();
                vec![0x8B]
            }
            0x0D => {
                let block = u16::from_be_bytes([c[1], c[2]]) as usize;
                let mut out = vec![0x2B];
                out.extend((0..128).map(|i| {
                    let at = block * 8 + i;
                    self.card.as_ref().and_then(|card| card.get(at).copied()).unwrap_or(0)
                }));
                out
            }
            0xED => {
                self.pointer = 0;
                pointer_reply(0)
            }
            0x8D => {
                self.pointer += u16::from_be_bytes([c[1], c[2]]) as usize;
                pointer_reply(self.pointer)
            }
            0xCD => {
                let at = self.pointer * 8;
                if let Some(card) = self.card.as_mut() {
                    // never the header (the game does not write it)
                    if at >= 0x40 && at + 8 <= SIZE {
                        card[at..at + 8].copy_from_slice(&c[1..9]);
                        self.dirty = true;
                    }
                }
                self.pointer += 1;
                pointer_reply(self.pointer)
            }
            // wake-up, settings, baud rate: done
            _ => vec![0x0A],
        }
    }
}

fn reply(bytes: &[u8]) -> Vec<u8> {
    let mut reader = READER.lock().unwrap();
    let mut out = Vec::new();
    for &b in bytes {
        reader.command.push(b);
        if reader.command.len() < length(reader.command[0]) {
            continue;
        }
        let command = std::mem::take(&mut reader.command);
        let answer = reader.execute(&command);
        if TRACE.load(Ordering::Relaxed) && command[0] != 0x0D {
            log!("iccard: {command:02X?} -> {:02X?}", &answer[..answer.len().min(9)]);
        }
        out.extend(answer);
    }
    out
}
