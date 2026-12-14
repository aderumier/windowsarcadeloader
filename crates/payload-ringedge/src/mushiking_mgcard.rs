//! Mushiking Battle - Gacchu Guts' management card reader (`WAL_RINGEDGE_MUSHIKING_MGCARD=1`):
//! the operator's play counter card, emulated at its library's API.
//!
//! The cabinet's Toppan reader (2 slots, on COM5-COM8 at 9600 baud) holds the operator's
//! management card: plays bought ahead (60000 on a new card), one spent per game. Without it:
//! ERROR 6301 "management card reader not ready". Its library is linked into the game, its
//! functions exported (`OpenCardReader`, `GetCardInfo`, `GetSEGAInfo`, `DecCardCounter` ..,
//! cdecl); they are replaced by a card in slot 1, slot 2 empty.
//!
//! What the game checks (0x48b1f0): the card's SEGA info (16 bytes) starts with `BWU` (the
//! game) and `IDN`; its card info (0x33 bytes) holds a serial (+8, 11 bytes) and the plays
//! left (+0x13, u16, not 0); with the SEGA info's id (+9, 4 bytes) they are looked up in the
//! game's list of the last 100 cards seen, whose plays left may only go down. Each game spends
//! one play (`DecCardCounter(slot, 1)`, then `GetCardCounter` must give one less). A card
//! running low (100 plays) is replaced by a new one (another id and serial). The card is kept
//! in the save folder (`mgcard.bin`: the card info, then the SEGA info).

use std::sync::Mutex;

use wal_payload_common::{log, patches};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

const INFO: usize = 0x33;
const SEGA: usize = 0x10;
const PLAYS: u16 = 60000;
const LOW: u16 = 100;
/// The library's error for "no card".
const NO_CARD: i32 = -14;

static CARD: Mutex<Option<[u8; INFO + SEGA]>> = Mutex::new(None);

fn path() -> String {
    format!("{}\\mgcard.bin", crate::devices::save_dir())
}

fn new_card() -> [u8; INFO + SEGA] {
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_secs() as u32 ^ d.subsec_nanos());
    let mut card = [0u8; INFO + SEGA];
    card[8..0x13].copy_from_slice(format!("WAL{:08}", seed % 100_000_000).as_bytes());
    card[0x13..0x15].copy_from_slice(&PLAYS.to_le_bytes());
    let sega = &mut card[INFO..];
    sega[..6].copy_from_slice(b"BWUIDN");
    sega[9..13].copy_from_slice(&seed.to_le_bytes());
    log!("mgcard: new card {} ({PLAYS} plays)", String::from_utf8_lossy(&card[8..0x13]));
    card
}

fn plays(card: &[u8]) -> u16 {
    u16::from_le_bytes([card[0x13], card[0x14]])
}

/// The card, read or made; `f` with it, then saved when changed.
fn with_card<R>(f: impl FnOnce(&mut [u8; INFO + SEGA]) -> R) -> R {
    let mut guard = CARD.lock().unwrap();
    let card = guard.get_or_insert_with(|| {
        let saved = std::fs::read(path()).ok().and_then(|b| <[u8; INFO + SEGA]>::try_from(b.as_slice()).ok());
        match saved {
            Some(card) if plays(&card) > LOW => card,
            _ => new_card(),
        }
    });
    let before = *card;
    let r = f(card);
    if *card != before || !std::path::Path::new(&path()).exists() {
        let _ = std::fs::write(path(), &card[..]);
    }
    r
}

unsafe extern "C" fn ok0() -> i32 {
    0
}

unsafe extern "C" fn reader_version(a: *mut u32, b: *mut u32) -> i32 {
    unsafe {
        if !a.is_null() {
            *a = 1;
        }
        if !b.is_null() {
            *b = 0;
        }
    }
    0
}

unsafe extern "C" fn is_have_card(slot: i32) -> i32 {
    if slot == 1 { 0 } else { NO_CARD }
}

unsafe extern "C" fn card_info(slot: i32, out: *mut u8) -> i32 {
    if slot != 1 || out.is_null() {
        return NO_CARD;
    }
    with_card(|card| {
        if plays(card) <= LOW {
            *card = new_card();
        }
        unsafe { std::ptr::copy_nonoverlapping(card.as_ptr(), out, INFO) };
    });
    0
}

unsafe extern "C" fn sega_info(slot: i32, out: *mut u8) -> i32 {
    if slot != 1 || out.is_null() {
        return NO_CARD;
    }
    with_card(|card| unsafe { std::ptr::copy_nonoverlapping(card[INFO..].as_ptr(), out, SEGA) });
    0
}

unsafe extern "C" fn dec_counter(slot: i32, n: i32) -> i32 {
    if slot != 1 {
        return NO_CARD;
    }
    with_card(|card| {
        let left = plays(card);
        if n >= 0 && n as u16 <= left {
            card[0x13..0x15].copy_from_slice(&(left - n as u16).to_le_bytes());
            let uses = u16::from_le_bytes([card[4], card[5]]).wrapping_add(1);
            card[4..6].copy_from_slice(&uses.to_le_bytes());
            card[6..8].copy_from_slice(&left.to_le_bytes());
        }
        log!("mgcard: -{n}, {} plays left", plays(card));
    });
    0
}

unsafe extern "C" fn counter(slot: i32) -> i32 {
    if slot != 1 {
        return NO_CARD;
    }
    with_card(|card| plays(card) as i32)
}

pub(crate) fn init() {
    if !std::env::var("WAL_RINGEDGE_MUSHIKING_MGCARD").is_ok_and(|v| v == "1") {
        return;
    }
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    // (export RVA, its first instructions, the replacement)
    // ReaderBeep's first instructions: push [esp+4]; push [the reader] (its address as loaded)
    let beep: Vec<u8> = unsafe { std::slice::from_raw_parts((exe + 0x1297b1) as *const u8, 10) }.to_vec();
    let hooks: [(usize, &[u8], usize); 11] = [
        (0x1299df, &[0x55, 0x8b, 0xec, 0x83, 0xec, 0x10], ok0 as *const () as usize), // OpenCardReader
        (0x129441, &[0x55, 0x8b, 0xec, 0x83, 0xec, 0x10], ok0 as *const () as usize), // CloseCardReader
        (0x129b17, &[0x55, 0x8b, 0xec, 0x83, 0xec, 0x20], reader_version as *const () as usize), // GetReaderVersion
        (0x129a50, &[0x55, 0x8b, 0xec, 0x51, 0x57], card_info as *const () as usize), // GetCardInfo
        (0x1294f2, &[0x83, 0x7c, 0x24, 0x08, 0x00], sega_info as *const () as usize), // GetSEGAInfo
        (0x1291e9, &[0x55, 0x8b, 0xec, 0x51, 0x83, 0x65, 0xfc, 0x00], is_have_card as *const () as usize), // IsHaveCard
        (0x129a72, &[0x55, 0x8b, 0xec, 0x83, 0xec, 0x3c], dec_counter as *const () as usize), // DecCardCounter
        (0x129ae5, &[0x55, 0x8b, 0xec, 0x83, 0xec, 0x38], counter as *const () as usize), // GetCardCounter
        (0x129495, &[0xff, 0x74, 0x24, 0x08, 0xff, 0x74, 0x24, 0x08], ok0 as *const () as usize), // SetLED
        (0x1297b1, if beep.starts_with(&[0xff, 0x74, 0x24, 0x04, 0xff, 0x35]) { &beep } else { &[0; 5] }, ok0 as *const () as usize), // ReaderBeep
        (0x129c5e, &[0x55, 0x8b, 0xec, 0x83, 0xec, 0x0c], ok0 as *const () as usize), // SetFilePath
    ];
    let mut done = 0;
    for (rva, prologue, hook) in hooks {
        if unsafe { patches::detour(exe + rva, prologue, hook) }.is_some() {
            done += 1;
        } else {
            log!("mgcard: library function at {rva:#x} not as expected, not replaced");
        }
    }
    log!("mgcard: management card reader emulated ({done} functions), {} plays left", with_card(|c| plays(c)));
}
