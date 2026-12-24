//! Monster Retsuden Oreca Battle's cards: each is a QR code of 40 bytes, read by the cabinet's
//! camera (here: given to arkkep's QR decoder, `kep::scan`).
//!
//! - **Monster cards** are made by the game's own functions (game.dll, `thiscall` on its card
//!   database at rva 0xc46704): `make(code, card, -1, 0, 0)` (rva 0x2e0c0) builds a fresh card of
//!   a monster (its table's template: level 1, its skills; random parts), `encode(card, out)`
//!   (rva 0x2f300) writes it as the printer does (scrambled, its checksum).
//! - **Printed cards**: the game's QR writer (rva 0x1670d0, `thiscall(data, len, ecc)`) is
//!   hooked: the data of the card being printed is saved with its picture
//!   (`printer\card-NNNN.qr`, hex, beside `card-NNNN.bmp`).

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::{log, patches};

const DATABASE_RVA: usize = 0xc46704;
const MAKE_RVA: usize = 0x2e0c0;
const ENCODE_RVA: usize = 0x2f300;
const QR_WRITER_RVA: usize = 0x1670d0;
/// The QR writer's first instructions (`mov eax, [esp+8]; mov edx, [esp+4]`).
const QR_WRITER_PROLOGUE: [u8; 8] = [0x8b, 0x44, 0x24, 0x08, 0x8b, 0x54, 0x24, 0x04];
/// `make`'s and `encode`'s first bytes, checked before calling them (another build: no cards).
const MAKE_START: [u8; 5] = [0x55, 0x8b, 0x6c, 0x24, 0x08];
const ENCODE_START: [u8; 3] = [0x83, 0xec, 0x18];

pub const CARD_LEN: usize = 40;
pub const DIR: &str = "printer";

static GAME: AtomicUsize = AtomicUsize::new(0);
static ORIG_QR: AtomicUsize = AtomicUsize::new(0);
/// The data of the last QR code the game made (the card being printed).
static LAST_QR: Mutex<Option<Vec<u8>>> = Mutex::new(None);

type QrWriter = unsafe extern "thiscall" fn(*mut c_void, *const u8, u32, u32) -> usize;
type Make = unsafe extern "thiscall" fn(usize, i32, *mut u8, i32, i32, u32) -> bool;
type Encode = unsafe extern "thiscall" fn(usize, *const u8, *mut u8) -> bool;

unsafe extern "thiscall" fn qr_writer(this: *mut c_void, data: *const u8, len: u32, ecc: u32) -> usize {
    if !data.is_null() && (1..=0x200).contains(&len) {
        let bytes = unsafe { std::slice::from_raw_parts(data, len as usize) }.to_vec();
        log!("kep: QR code made ({len} bytes): {}", hex(&bytes));
        *LAST_QR.lock().unwrap() = Some(bytes);
    }
    let original: QrWriter = unsafe { std::mem::transmute(ORIG_QR.load(Ordering::Relaxed)) };
    unsafe { original(this, data, len, ecc) }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    (s.len() % 2 == 0).then(|| (0..s.len() / 2).map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()).collect::<Option<Vec<u8>>>())?
}

/// game.dll loaded: the QR writer hooked.
pub fn init(game: usize) {
    GAME.store(game, Ordering::Relaxed);
    match unsafe { patches::detour(game + QR_WRITER_RVA, &QR_WRITER_PROLOGUE, qr_writer as *const () as usize) } {
        Some(t) => ORIG_QR.store(t, Ordering::Relaxed),
        None => log!("kep: QR writer of another build, printed cards not recorded"),
    }
}

/// The data of the card about to be printed (Otoca D'or's card encoder, `ncg.rs`).
pub fn set_last_qr(bytes: Vec<u8>) {
    *LAST_QR.lock().unwrap() = Some(bytes);
}

/// The next free `printer\card-NNNN` name (without extension).
pub fn next_card_name() -> String {
    let _ = std::fs::create_dir_all(DIR);
    (1..)
        .map(|n| format!("{DIR}\\card-{n:04}"))
        .find(|p| !std::path::Path::new(&format!("{p}.bmp")).exists() && !std::path::Path::new(&format!("{p}.qr")).exists())
        .unwrap()
}

/// A card printed (`name` its picture's path without extension): its QR data saved beside it.
pub fn printed(name: &str) {
    if let Some(data) = LAST_QR.lock().unwrap().take() {
        match std::fs::write(format!("{name}.qr"), hex(&data)) {
            Ok(()) => log!("kep: printed card's code saved: {name}.qr"),
            Err(e) => log!("kep: {name}.qr: {e}"),
        }
    }
}

fn starts_with(at: usize, bytes: &[u8]) -> bool {
    wal_payload_common::crash::readable(at, bytes.len()) && unsafe { std::slice::from_raw_parts(at as *const u8, bytes.len()) } == bytes
}

/// A fresh card of monster `code` (the game's `make` and `encode`), once the game's card
/// database is loaded.
pub fn monster_card(code: u32) -> Option<[u8; CARD_LEN]> {
    let game = GAME.load(Ordering::Relaxed);
    if game == 0 || !starts_with(game + MAKE_RVA, &MAKE_START) || !starts_with(game + ENCODE_RVA, &ENCODE_START) {
        return None;
    }
    let db = game + DATABASE_RVA;
    // its records' vector (begin, end): empty until the database is loaded
    let (begin, end) = unsafe { (*((db + 0x18) as *const usize), *((db + 0x1c) as *const usize)) };
    if begin == 0 || end <= begin {
        return None;
    }
    let make: Make = unsafe { std::mem::transmute(game + MAKE_RVA) };
    let encode: Encode = unsafe { std::mem::transmute(game + ENCODE_RVA) };
    let mut card = [0u8; 0x100];
    let mut out = [0u8; CARD_LEN];
    if !unsafe { make(db, code as i32, card.as_mut_ptr(), -1, 0, 0) } {
        log!("kep: no monster {code}");
        return None;
    }
    if !unsafe { encode(db, card.as_ptr(), out.as_mut_ptr()) } {
        log!("kep: monster {code} not encoded");
        return None;
    }
    Some(out)
}

/// A monster card of the game's table (`data/card/chd.bin`): its code, card number
/// (`OB03-045`: series 3) and stars (its name there is Japanese; the English one is a picture,
/// `kep_art`).
#[derive(Clone)]
pub struct Monster {
    pub code: u32,
    pub number: String,
    pub stars: u8,
}

impl Monster {
    /// Its series: `OB03` → "Chapter 3"-like groups by the number's prefix.
    pub fn series(&self) -> &str {
        self.number.split('-').next().unwrap_or("")
    }
}

/// The game's LZSS (Okumura's: a 4096-byte ring from 0xfee, 3-18 byte matches) after a header of
/// three dwords (the plain size first).
fn unlzss(data: &[u8]) -> Option<Vec<u8>> {
    let size = u32::from_le_bytes(data.get(..4)?.try_into().ok()?) as usize;
    let data = &data[12..];
    let mut ring = [0u8; 4096];
    let mut r = 4096 - 18;
    let mut out = Vec::with_capacity(size);
    let (mut i, mut flags) = (0usize, 0u32);
    while i < data.len() && out.len() < size {
        flags >>= 1;
        if flags & 0x100 == 0 {
            flags = data[i] as u32 | 0xff00;
            i += 1;
        }
        if flags & 1 != 0 {
            let c = *data.get(i)?;
            i += 1;
            out.push(c);
            ring[r] = c;
            r = (r + 1) & 4095;
        } else {
            let (a, b) = (*data.get(i)? as usize, *data.get(i + 1)? as usize);
            i += 2;
            let p = a | ((b & 0xf0) << 4);
            for k in 0..(b & 0xf) + 3 {
                let c = ring[(p + k) & 4095];
                out.push(c);
                ring[r] = c;
                r = (r + 1) & 4095;
            }
        }
    }
    Some(out)
}

/// The game's monster cards (those with a card number), from `data/card/chd.bin` (the run
/// directory's: the game's).
pub fn monsters() -> Vec<Monster> {
    let Some(text) = std::fs::read("data\\card\\chd.bin").ok().and_then(|d| unlzss(&d)) else {
        log!("kep: data\\card\\chd.bin unreadable, no monster cards");
        return Vec::new();
    };
    let mut list = Vec::new();
    for line in text.split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.first() == Some(&b'#') {
            continue;
        }
        // (Shift-JIS keeps ',' a byte of its own)
        let fields: Vec<&[u8]> = line.split(|&b| b == b',').collect();
        let (Some(code), Some(number), Some(stars)) = (fields.first(), fields.get(2), fields.get(14)) else { continue };
        let (Ok(code), Ok(stars)) = (std::str::from_utf8(code).unwrap_or("").trim().parse::<u32>(), std::str::from_utf8(stars).unwrap_or("").trim().parse::<u8>()) else {
            continue;
        };
        let number = String::from_utf8_lossy(number).trim().to_string();
        // (code 0, OB00-000: the summon, no card)
        if number.is_empty() || stars == 0 || code == 0 || number.ends_with("-000") {
            continue;
        }
        list.push(Monster { code, number, stars });
    }
    log!("kep: {} monster cards", list.len());
    list
}
