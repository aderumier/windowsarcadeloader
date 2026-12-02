//! Dino King Battle - King of Jurassic (`Game.exe`, Korean card battle game, 2005, Direct3D 8,
//! 640x480, 32-bit): its cabinet emulated by the payload (`WAL_ARCADEPC_BOARD=dinoking`, x86
//! build).
//!
//! **The COM1 board** (9600 8N1, opened on COM1, else COM2): single bytes both ways. The game's
//! window gets `0x401` from the serial thread; each frame its input code walks the bytes
//! received (`0x407890` buttons, `0x407b60` card dispenser, `0x408830` coins, `0x409fa0` errors):
//! - buttons pressed: 1P yellow `0xE0`, blue `0xD0`, red `0xC8`; 2P yellow `0xC4`, blue `0xC2`,
//!   red `0xC1` (each byte one "pressed" event of the game's button 0..5); released (read by the
//!   input test only): `0x3C 0x3A 0x39` / `0x34 0x32 0x31`;
//! - `'A'`: the test switch (operator menu, its exit); `'B'`: the coin / service switch (one
//!   coin), `'0'` its release;
//! - the card dispenser: the game writes `0x8C` (status), answered `0x80` (cards there; `0x85`:
//!   empty), and `0x90` (give one card), answered `0x88` (card out; `0x82`: jam);
//! - never sent: `'D'` (coin error) and `0xC0` (service switch error) stop the game for good.
//!
//! The game's other writes are the button lamps (`0xA?` / `0xC?`), the coin settings and
//! attract state (`0x20`, `0x48`, `0x60`, `0x1?`): accepted and dropped.
//!
//! **The cards** are read by a camera (DirectShow capture into ColorZip's `DecoderLib.dll`
//! `czDecoder`: each card's colour code, the `ColorCode` columns of `Data\DB\DinoDB.txt` /
//! `SkillDB.txt`). No camera here: the profile's patch makes the camera's setup (`0x429530`)
//! succeed without one, and the cards come from the game's own developer scan (`0x41fea0`,
//! every frame of the card scan): **Shift** + a key scans dino card *n*, **Ctrl** + a key skill
//! card *n* (`'1'`..`'9'` cards 1-9, `'A'`..`'Z'` cards 10-35). The payload answers the game's
//! `GetAsyncKeyState` (the real keyboard filtered) with those keys, held 150 ms, for the card
//! chosen in the player's card binder (`dinoking_binder`, drawn over the game). The players
//! scan in turn (1P, then 2P): a card goes to the player whose scan is on.
//!
//! **Free play** (`WAL_FREEPLAY`): the operator menu's EventMode (`EVENTMODE = TRUE` in the
//! cabinet's `D:\DKOption.txt`): no coins, a colored button starts a game. Set at each start.
//!
//! Natives: `blue`, `yellow`, `red` (per player; in an open binder: scan, tab, close), `coin`,
//! `test`. The binder opens with the virtual `card` button.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{input, log, serial};

use crate::dinoking_binder::{self as binder, Card};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

const PORT: &str = "COM1";

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Blue,
    Yellow,
    Red,
    Coin,
    Test,
}

const NATIVES: &[(&str, Native)] = &[
    ("blue", Native::Blue),
    ("yellow", Native::Yellow),
    ("red", Native::Red),
    ("coin", Native::Coin),
    ("test", Native::Test),
];

/// The panel's top row: blue (rock), yellow (scissors), red (paper), as on the cabinet left to
/// right.
const DEFAULTS: &[(&str, &str)] = &[
    ("b1", "blue"),
    ("b2", "yellow"),
    ("b3", "red"),
    ("start", "blue"),
    ("coin", "coin"),
    ("service", "coin"),
    ("test", "test"),
];

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

/// The board's bytes of each player's blue / yellow / red buttons: (pressed, released).
const BUTTONS: [[(u8, u8); 3]; 2] = [
    [(0xD0, 0x3A), (0xE0, 0x3C), (0xC8, 0x39)],
    [(0xC2, 0x32), (0xC4, 0x34), (0xC1, 0x31)],
];
const TEST: u8 = b'A';
const COIN: u8 = b'B';
const COIN_RELEASE: u8 = b'0';

/// Dispenser status asked / answered "cards there"; one card asked / "card out".
const DISPENSER_STATUS: u8 = 0x8C;
const DISPENSER_READY: u8 = 0x80;
const DISPENSE: u8 = 0x90;
const DISPENSED: u8 = 0x88;

const VK_SHIFT: u32 = 0x10;
const VK_CONTROL: u32 = 0x11;
/// How long a scan's keys are held: the game checks them every frame (repeats of the same card
/// are ignored).
const SCAN_HOLD: Duration = Duration::from_millis(150);

/// The keys held for the game's `GetAsyncKeyState` (bit n: virtual key n).
static HELD: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

pub fn key_held(vk: i32) -> bool {
    (0..256).contains(&vk) && HELD[vk as usize / 64].load(Ordering::Relaxed) & 1 << (vk % 64) != 0
}

fn hold(keys: &[u32]) {
    let mut held = [0u64; 4];
    for &vk in keys {
        held[vk as usize / 64] |= 1 << (vk % 64);
    }
    for (h, k) in HELD.iter().zip(held) {
        h.store(k, Ordering::Relaxed);
    }
}

/// The developer scan key of card `index` (0-based): `'1'`..`'9'`, then `'A'`..`'Z'`.
fn card_key(index: u32) -> u32 {
    if index < 9 { b'1' as u32 + index } else { b'A' as u32 + index - 9 }
}

/// The board's answers to the game's bytes: the card dispenser always has cards and gives them.
fn handle(packet: &[u8]) -> Vec<u8> {
    let mut reply = Vec::new();
    for &b in packet {
        match b {
            DISPENSER_STATUS => reply.push(DISPENSER_READY),
            DISPENSE => {
                log!("dinoking: card dispensed");
                reply.push(DISPENSED);
            }
            _ => {}
        }
    }
    reply
}

/// Holds the developer scan keys of `card` for the game's next frames.
fn scan(card: Card) -> Instant {
    let (modifier, index) = match card {
        Card::Dino(d) => (VK_SHIFT, d),
        Card::Skill(s) => (VK_CONTROL, s),
    };
    hold(&[modifier, card_key(index)]);
    Instant::now() + SCAN_HOLD
}

fn input_thread() {
    // per player: blue, yellow, red, coin, test
    let mut was = [[false; 5]; 2];
    let mut scan_until: Option<Instant> = None;
    loop {
        std::thread::sleep(Duration::from_millis(8));
        let time = Instant::now();
        if scan_until.is_some_and(|t| time >= t) {
            scan_until = None;
            hold(&[]);
        }
        for (player, was) in was.iter_mut().enumerate() {
            let stick = input(player);
            let mut now = [false; 5];
            map().for_each_pressed(&stick, |n| {
                now[match n {
                    Native::Blue => 0,
                    Native::Yellow => 1,
                    Native::Red => 2,
                    Native::Coin => 3,
                    Native::Test => 4,
                }] = true;
            });
            // the card binder: open, it takes the player's colored buttons
            let (open, card) = binder::step(player, &stick, [now[0], now[1], now[2]], time);
            if let Some(card) = card {
                let what = match card {
                    Card::Dino(d) => format!("dino card {}", d + 1),
                    Card::Skill(s) => format!("skill card {}", s + 1),
                };
                log!("dinoking: {}P scans {what}", player + 1);
                scan_until = Some(scan(card));
            }
            if open {
                now[..3].fill(false);
            }
            let mut bytes = Vec::new();
            for (i, &(press, release)) in BUTTONS[player].iter().enumerate() {
                if now[i] != was[i] {
                    bytes.push(if now[i] { press } else { release });
                }
            }
            if now[3] != was[3] {
                bytes.push(if now[3] { COIN } else { COIN_RELEASE });
            }
            if now[4] && !was[4] {
                bytes.push(TEST);
            }
            if !bytes.is_empty() {
                serial::push(PORT, &bytes);
            }
            *was = now;
        }
    }
}

/// `EVENTMODE` of the cabinet's option file (`D:\DKOption.txt`, D: the profile's drive) set to
/// the free play option; a missing file gets the game's defaults.
fn set_free_play() {
    let Some(free) = wal_payload_common::free_play("WAL_ARCADEPC_FREEPLAY") else { return };
    let Some(dir) = std::env::var("WAL_DRIVES").ok().and_then(|v| {
        v.split('|').find_map(|d| d.strip_prefix("D=").map(str::to_string))
    }) else {
        log!("dinoking: no D: drive, free play left to the game's options");
        return;
    };
    let path = format!("{}\\DKOption.txt", dir.trim_end_matches('\\'));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        "SINGLEMAXROUND = 4\nONEGAMECOINS = 4\nSOUNDVOLUME = 10\nBGMVOLUME = 10\nVERSUSMAXROUND = 3\n\
         EVENTMODE = FALSE\nEXHIBITBGM = TRUE\nEXHIBITSND = TRUE\nCONTINUE = FALSE\n"
            .to_string()
    });
    let value = if free { "TRUE" } else { "FALSE" };
    let mut found = false;
    let mut out: Vec<String> = text
        .lines()
        .map(|l| {
            if l.trim_start().to_ascii_uppercase().starts_with("EVENTMODE") {
                found = true;
                format!("EVENTMODE = {value}")
            } else {
                l.to_string()
            }
        })
        .collect();
    if !found {
        out.push(format!("EVENTMODE = {value}"));
    }
    let mut new = out.join("\n");
    new.push('\n');
    if new != text {
        match std::fs::write(&path, new) {
            Ok(()) => log!("dinoking: free play {free} ({path})"),
            Err(e) => log!("dinoking: cannot write {path}: {e}"),
        }
    }
}

pub fn init() {
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    // GetAsyncKeyState: only the card scans' keys; the real keyboard and mouse never reach it
    wal_payload_common::input_filter::init(exe, key_held);
    serial::install(PORT, handle);
    set_free_play();
    binder::init();
    std::thread::spawn(input_thread);
    log!("dinoking: COM1 board, cards from the binders through the developer scan keys");
}
