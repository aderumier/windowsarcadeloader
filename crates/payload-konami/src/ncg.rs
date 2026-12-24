//! Otoca D'or (game code NCG): the game is `arkkep.dll` (the ARK engine's older build, exports
//! `dll_entry_init` / `dll_entry_main`), run by `wal-avs-boot.exe`; its game code proper is
//! `game.dll` (Direct3D 9, the window). arkkep.dll loads game.dll twice: once to look for a
//! `gameInit` (it has none: unloaded), then for `gameMain`, which runs the game; the common hooks
//! start on that second copy. The payload is the card printer's library `CPUSBXPKM.dll` (the
//! same printer as Monster Retsuden Oreca Battle's, `kep.rs`), which arkkep.dll imports: it loads
//! with the game.
//!
//! - **P4IO.** arkkep.dll drives the board through `p4io.dll` (its SetupAPI search, its `\p4io`
//!   pipe, `DeviceIoControl`): the same board and protocol as Oreca's, emulated on p4io.dll's
//!   imports (`kep_io.rs`).
//! - **Camera.** libcamera.dll (DirectShow): one camera of blank grey frames.
//! - **USB keys.** The account and license keys (ESS.dll's `ess_usbkey_*` checks): plugged in.
//! - **Cards.** arkkep's QR worker gives each camera frame to `QRDecode.dll` (`QRDecoderInit`,
//!   `QRDecode`, `QRGetCount`, `QRGetInfo`): the card scanned (`scan`) is the next decode's result.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use wal_payload_common::{iat, log, patches};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

static ACTIVE: AtomicBool = AtomicBool::new(false);

fn module(name: &str) -> usize {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe { GetModuleHandleW(name.as_ptr()) as usize }
}

/// arkkep.dll's base when this process runs Otoca D'or's build of it (its QR decoder is
/// QRDecode.dll, mapped with it).
pub fn ark_module() -> usize {
    let ark = module("arkkep.dll");
    if ark != 0 && module("qrdecode.dll") != 0 && module("p4io.dll") != 0 { ark } else { 0 }
}

pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

// ── game.dll: the common hooks on the copy that runs ──────────────────────────────────────────

type GetProcAddress = unsafe extern "system" fn(usize, *const u8) -> usize;
static ORIG_GET_PROC: AtomicUsize = AtomicUsize::new(0);
static GAME: AtomicUsize = AtomicUsize::new(0);

/// arkkep's `GetProcAddress`: `gameMain` asked of game.dll starts the common payload there.
unsafe extern "system" fn get_proc_address(module: usize, name: *const u8) -> usize {
    let original: GetProcAddress = unsafe { std::mem::transmute(ORIG_GET_PROC.load(Ordering::Relaxed)) };
    // (a name, not an ordinal)
    if module != 0
        && name as usize > 0xffff
        && unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes() == b"gameMain"
        && GAME.swap(module, Ordering::Relaxed) != module
    {
        iat::set_game_module(module);
        wal_payload_common::start("konami");
        log!("konami: Otoca D'or (game.dll's gameMain at {module:#x})");
        crate::kep_binder::init();
        match unsafe { patches::detour(module + CARD_ENCODER, &CARD_ENCODER_PROLOGUE, card_encoder as *const () as usize) } {
            Some(t) => ORIG_ENCODER.store(t, Ordering::Relaxed),
            None => log!("ncg: card encoder of another build, printed cards not recorded"),
        }
    }
    unsafe { original(module, name) }
}

/// game.dll's card encoder (cdecl `(out, size, symbol, card, kind)`: the 24 bytes of a card's
/// QR code; kind 8 a doll card): the code of the card about to be printed kept for its picture
/// (`printer\card-NNNN.qr`, kep_cards).
const CARD_ENCODER: usize = 0x125fb0;
/// `push ebp; mov ebp, esp; mov ecx, [ebp+0x18]; xor eax, eax`
const CARD_ENCODER_PROLOGUE: [u8; 8] = [0x55, 0x8b, 0xec, 0x8b, 0x4d, 0x18, 0x33, 0xc0];
static ORIG_ENCODER: AtomicUsize = AtomicUsize::new(0);
type CardEncoder = unsafe extern "C" fn(*mut u8, u32, *mut c_void, *const c_void, u32) -> u32;

unsafe extern "C" fn card_encoder(out: *mut u8, size: u32, symbol: *mut c_void, card: *const c_void, kind: u32) -> u32 {
    let original: CardEncoder = unsafe { std::mem::transmute(ORIG_ENCODER.load(Ordering::Relaxed)) };
    let r = unsafe { original(out, size, symbol, card, kind) };
    if !out.is_null() && size >= 24 {
        let bytes = unsafe { std::slice::from_raw_parts(out, 24) }.to_vec();
        log!("ncg: card code made (kind {kind:#x}): {}", crate::kep_cards::hex(&bytes));
        crate::kep_cards::set_last_qr(bytes);
    }
    r
}

// ── QR codes (QRDecode.dll, stdcall) ──────────────────────────────────────────────────────────
//
// arkkep's QR worker: `QRDecoderInit(bitmap info)`, `QRDecode(rect)`, `QRGetCount(&n)`, then
// `QRGetInfo(&info, 0)` (0x60 bytes: +0x08 version, +0x0c error correction level (0 L .. 3 H),
// +0x14 an error (0: none), +0x30 the data length, +0x34 a pointer to {data, mode}); it copies
// the data's full capacity for the version and level (version 2: 32, 26, 20, 14 bytes; 3: 53,
// 42, 32, 24) and the mode (4: 8-bit bytes).

static SCAN: Mutex<Option<Vec<u8>>> = Mutex::new(None);

/// The card's QR data, read by the game's next decode.
pub(crate) fn scan(payload: Vec<u8>) {
    log!("ncg: card scanned ({} bytes: {})", payload.len(), crate::kep_cards::hex(&payload));
    *SCAN.lock().unwrap() = Some(payload);
}

/// The data given to the game (its `QRGetInfo` pointer), the capacity padded with zeros.
struct Decoded {
    data: [u8; 64],
    entry: [usize; 2],
}
static DECODED: Mutex<Decoded> = Mutex::new(Decoded { data: [0; 64], entry: [0; 2] });

/// Version and level whose capacity holds `len` bytes (the smallest).
fn symbol_for(len: usize) -> (u32, u32) {
    const SYMBOLS: [(u32, u32, usize); 8] = [(2, 3, 14), (2, 2, 20), (2, 1, 26), (2, 0, 32), (3, 3, 24), (3, 2, 32), (3, 1, 42), (3, 0, 53)];
    // (a capacity met exactly first: the doll cards are version 3, level H, 24 bytes)
    SYMBOLS.iter().find(|s| s.2 == len).or_else(|| SYMBOLS.iter().find(|s| s.2 >= len)).map(|s| (s.0, s.1)).unwrap_or((3, 0))
}

/// The cards' checksum (and key seed): a u16 at byte 16, out of the sum and of the scrambling.
const SEED_AT: usize = 16;
/// The card number's letters.
const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKLMNPRSTUWXYZ";
/// Doll cards: their type (the u16 at byte 18) and game.dll's key (512 bytes, RVA in the
/// 2019-01-29 build).
const DOLL_CARD: u16 = 0xd011;
const DOLL_KEY: usize = 0x1e9bc0;
/// Rival cards: their type and game.dll's key (FUN_10127400 reads them, FUN_10127610 makes them).
const RIVAL_CARD: u16 = 0x417e;
const RIVAL_KEY: usize = 0x1ea8a0;
/// The binder's rival cards' rarity: the rarest of rivalcard_raritydata.csv (every rival has it).
const RIVAL_RARITY: u32 = 3;

/// A doll card: its card number (8 letters), the doll (dolldata.csv), its level (1-31), its
/// card background, its outfit (six pieces: dollinitdata.csv's for a fresh doll).
pub(crate) struct Doll {
    pub number: String,
    pub doll: u32,
    pub level: u32,
    pub background: u32,
    pub outfit: [u32; 6],
}

/// A fresh card of doll `doll` (1-6): level 1, its starting outfit (dollinitdata.csv), a
/// card number of its own (the server knows none: the game plays it from its code).
pub(crate) fn starter_card(doll: u32) -> Option<Vec<u8>> {
    let outfit = wal_easrv::ncg::doll_outfit(doll);
    doll_card(&Doll { number: format!("{}{doll:02}", wal_easrv::ncg::FRESH_PREFIX), doll, level: 1, background: 1, outfit: [outfit[0], outfit[1], outfit[2], outfit[3], 0, 0] })
}

/// A doll card's QR code bytes, as game.dll's reader decodes them (FUN_10126590): word 0
/// and word 1 bits 0-9 the card number (5 bits a letter), word 1 bits 10-16 the doll, 17-26
/// the background, 27-31 the level, words 2-3 the outfit (10 bits a piece, the last 7), word
/// 4 the checksum and type; XORed with game.dll's key.
pub(crate) fn doll_card(card: &Doll) -> Option<Vec<u8>> {
    let mut id = 0u64;
    for (k, ch) in card.number.bytes().take(8).enumerate() {
        id |= (LETTERS.iter().position(|&l| l == ch.to_ascii_uppercase()).unwrap_or(0) as u64) << (5 * k);
    }
    let o = card.outfit.map(|p| p & 0x3ff);
    let w = [
        id as u32 & 0x3fff_ffff,
        (id >> 30) as u32 & 0x3ff | (card.doll & 0x7f) << 10 | (card.background & 0x3ff) << 17 | (card.level & 0x1f) << 27,
        o[0] | o[1] << 10 | o[2] << 20,
        o[3] | o[4] << 10 | (o[5] & 0x7f) << 20,
        (DOLL_CARD as u32) << 16,
        0,
    ];
    scrambled(w, DOLL_KEY)
}

/// A rival card (rivalcard_basedata.csv's `rival`) as the game prints it (FUN_10127610): word 0
/// and word 1 bits 0-9 a card number (the printing doll card's; here `WAL0R0nn`), word 1 bits
/// 17-28 and word 2 bits 0-11 and word 3 bits 0-3 seven 4-bit values (0: a plain card), word 2
/// bits 12-21 the rival, 22-25 the rarity, word 4 the checksum and type, word 5 the print time.
pub(crate) fn rival_card(rival: u32) -> Option<Vec<u8>> {
    let mut id = 0u64;
    for (k, ch) in format!("WAL0R0{:02}", rival % 100).bytes().enumerate() {
        id |= (LETTERS.iter().position(|&l| l == ch).unwrap_or(0) as u64) << (5 * k);
    }
    let w = [
        id as u32 & 0x3fff_ffff,
        (id >> 30) as u32 & 0x3ff,
        (rival & 0x3ff) << 12 | (RIVAL_RARITY & 0xf) << 22,
        0,
        (RIVAL_CARD as u32) << 16,
        0,
    ];
    scrambled(w, RIVAL_KEY)
}

/// The card's 24 bytes: the checksum set, XORed with game.dll's key at `key` (FUN_10126e70).
fn scrambled(words: [u32; 6], key: usize) -> Option<Vec<u8>> {
    let game = GAME.load(Ordering::Relaxed);
    if game == 0 {
        return None;
    }
    let key = unsafe { std::slice::from_raw_parts((game + key) as *const u8, 0x200) };
    let mut d: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let seed = SEED_AT..SEED_AT + 2;
    let sum = d.iter().enumerate().filter(|(i, _)| !seed.contains(i)).fold(0u16, |a, (_, &b)| a.wrapping_add(b as u16));
    d[seed.clone()].copy_from_slice(&sum.to_le_bytes());
    let mut u = ((sum >> 4) & 0xf) as usize * 13;
    for (i, b) in d.iter_mut().enumerate() {
        if seed.contains(&i) {
            continue;
        }
        u = ((sum & 0xf) as usize * 2 + 1 + u) % 0x200;
        *b ^= key[u];
    }
    Some(d)
}

unsafe extern "system" fn qr_decoder_init(_bmi: *const c_void) -> i32 {
    0
}

unsafe extern "system" fn qr_decode(_rect: *const c_void) -> i32 {
    0
}

unsafe extern "system" fn qr_get_count(count: *mut i32) -> i32 {
    if !count.is_null() {
        unsafe { *count = SCAN.lock().unwrap().is_some() as i32 };
    }
    0
}

unsafe extern "system" fn qr_get_info(info: *mut u8, _index: i32) -> i32 {
    let Some(data) = SCAN.lock().unwrap().take() else { return 1 };
    if info.is_null() {
        return 1;
    }
    let mut decoded = DECODED.lock().unwrap();
    let n = data.len().min(53);
    decoded.data = [0; 64];
    decoded.data[..n].copy_from_slice(&data[..n]);
    decoded.entry = [decoded.data.as_ptr() as usize, 4];
    let (version, level) = symbol_for(n);
    unsafe {
        std::ptr::write_bytes(info, 0, 0x60);
        (info.add(0x08) as *mut u32).write_unaligned(version);
        (info.add(0x0c) as *mut u32).write_unaligned(level);
        (info.add(0x30) as *mut u32).write_unaligned(n as u32);
        (info.add(0x34) as *mut usize).write_unaligned(decoded.entry.as_ptr() as usize);
    }
    log!("ncg: QR decoded (version {version}, level {level}, {n} bytes)");
    0
}

unsafe extern "system" fn qr_free_info(_info: *mut u8) {}

unsafe extern "system" fn qr_decoder_terminate() -> i32 {
    0
}

// ── Camera (libcamera.dll, cdecl) ─────────────────────────────────────────────────────────────
//
// One camera (status 0: done), 640x480 24-bit frames (the QR worker's bitmap), each a blank grey
// picture: the card comes from the QR decoder's hooks.

const FRAME: usize = 640 * 480 * 3;

unsafe extern "C" fn camera_none() {}

unsafe extern "C" fn camera_ok_index(_index: i32) -> i32 {
    0
}

unsafe extern "C" fn camera_count() -> i32 {
    1
}

/// `LibCameraOpen(double fps, int, t_libcamera_open_param*)`.
unsafe extern "C" fn camera_open(_fps: f64, _mode: i32, _param: *const c_void) -> i32 {
    log!("ncg: camera opened");
    0
}

unsafe extern "C" fn camera_buffer_size(_index: i32) -> i32 {
    FRAME as i32
}

unsafe extern "C" fn camera_get_image(_index: i32, buf: *mut u8) -> i32 {
    if !buf.is_null() {
        unsafe { std::ptr::write_bytes(buf, 0x80, FRAME) };
    }
    0
}

unsafe extern "C" fn camera_get_brightness(value: *mut i32, _index: i32) -> i32 {
    if !value.is_null() {
        unsafe { *value = 50 };
    }
    0
}

unsafe extern "C" fn camera_get_brightness_range(min: *mut i32, max: *mut i32, _index: i32) -> i32 {
    unsafe {
        if !min.is_null() {
            *min = 0;
        }
        if !max.is_null() {
            *max = 100;
        }
    }
    0
}

unsafe extern "C" fn camera_set_brightness(_value: i32, _index: i32) -> i32 {
    0
}

unsafe extern "C" fn camera_display_key(_index: i32) -> *const u8 {
    b"WAL CAMERA\0".as_ptr()
}

unsafe extern "C" fn camera_vendor_product(_index: i32) -> *const u8 {
    b"VID_0000&PID_0000\0".as_ptr()
}

// ── USB keys (ESS.dll) ────────────────────────────────────────────────────────────────────────

/// `ess_usbkey_*_check_*_key()`: 0, the key plugged in (-1 / -2: missing or wrong; the security
/// error 5-1503 "account key").
unsafe extern "C" fn usbkey_check() -> i32 {
    0
}

/// arkkep.dll's hooks, from this DLL's `DllMain` (before the common payload starts).
pub fn init(_payload: *mut c_void) {
    ACTIVE.store(true, Ordering::Relaxed);
    let ark = ark_module();
    iat::set_game_module(ark);
    crate::kep_io::init(module("p4io.dll"));
    match unsafe { iat::hook_module(ark, "kernel32.dll", "GetProcAddress", get_proc_address as *const () as usize) } {
        Some(o) => ORIG_GET_PROC.store(o, Ordering::Relaxed),
        None => log!("ncg: GetProcAddress not imported"),
    }
    for (name, f) in [
        ("?QRDecoderInit@@YGHPAUtagBITMAPINFO@@@Z", qr_decoder_init as *const () as usize),
        ("?QRDecode@@YGHPAUIDR_RECT@@@Z", qr_decode as *const () as usize),
        ("?QRGetCount@@YGHPAH@Z", qr_get_count as *const () as usize),
        ("?QRGetInfo@@YGHPAUtagQRInfo@@H@Z", qr_get_info as *const () as usize),
        ("?QRFreeInfo@@YGXPAUtagQRInfo@@@Z", qr_free_info as *const () as usize),
        ("?QRDecoderTerminate@@YGHXZ", qr_decoder_terminate as *const () as usize),
    ] {
        if unsafe { iat::hook_module(ark, "qrdecode.dll", name, f) }.is_none() {
            log!("ncg: {name} not imported");
        }
    }
    for (name, f) in [
        ("?LibCameraInit@@YAXXZ", camera_none as *const () as usize),
        ("?LibCameraGetCameraNr@@YAHXZ", camera_count as *const () as usize),
        ("?LibCameraOpen@@YA?AW4LIBCAMERA_STATUS@@NHPAUt_libcamera_open_param@@@Z", camera_open as *const () as usize),
        ("?LibCameraRun@@YA?AW4LIBCAMERA_STATUS@@H@Z", camera_ok_index as *const () as usize),
        ("?LibCameraStop@@YA?AW4LIBCAMERA_STATUS@@H@Z", camera_ok_index as *const () as usize),
        ("?LibCameraClose@@YAXH@Z", camera_ok_index as *const () as usize),
        ("?LibCameraTest@@YA?AW4LIBCAMERA_STATUS@@H@Z", camera_ok_index as *const () as usize),
        ("?LibCameraGetBufferSize@@YAHH@Z", camera_buffer_size as *const () as usize),
        ("?LibCameraGetImage@@YA?AW4LIBCAMERA_STATUS@@HPAX@Z", camera_get_image as *const () as usize),
        ("?LibCameraGetBrightness@@YA?AW4LIBCAMERA_STATUS@@PAJH@Z", camera_get_brightness as *const () as usize),
        ("?LibCameraGetBrightnessRange@@YA?AW4LIBCAMERA_STATUS@@PAJ0H@Z", camera_get_brightness_range as *const () as usize),
        ("?LibCameraSetBrightness@@YA?AW4LIBCAMERA_STATUS@@JH@Z", camera_set_brightness as *const () as usize),
        ("?LibCameraGetDisplayKey@@YAPADH@Z", camera_display_key as *const () as usize),
        ("?LibCameraGetVenderProductID@@YAPADH@Z", camera_vendor_product as *const () as usize),
    ] {
        if unsafe { iat::hook_module(ark, "libcamera.dll", name, f) }.is_none() {
            log!("ncg: {name} not imported");
        }
    }
    for name in [
        "ess_usbkey_boot_check_account_key",
        "ess_usbkey_boot_check_license_key",
        "ess_usbkey_demoloop_check_account_key",
        "ess_usbkey_demoloop_check_license_key",
    ] {
        if unsafe { iat::hook_module(ark, "ess.dll", name, usbkey_check as *const () as usize) }.is_none() {
            log!("ncg: {name} not imported");
        }
    }
    log!("ncg: arkkep.dll hooked");
}
