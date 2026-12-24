//! Monster Retsuden Oreca Battle (game code KEP): the game is `arkkep.dll` (ARK engine, exports
//! `dll_entry_init` / `dll_entry_main`), run by `wal-avs-boot.exe`; its game code proper is
//! `game.dll` (Direct3D 9, the window), which arkkep.dll loads later: the common hooks start then,
//! on it. The payload is the card printer's library `CPUSBXPKM.dll`, which arkkep.dll imports
//! (the dump's needs the printer's USB driver `MUsbPrIf.dll`): it loads with the game.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use wal_payload_common::{iat, log};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

static ACTIVE: AtomicBool = AtomicBool::new(false);

fn module(name: &str) -> usize {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe { GetModuleHandleW(name.as_ptr()) as usize }
}

/// arkkep.dll's base, when this process runs it (it imports this DLL: it is mapped first).
pub fn ark_module() -> usize {
    module("arkkep.dll")
}

#[allow(dead_code)]
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

type LoadLibraryW = unsafe extern "system" fn(*const u16) -> usize;
type LoadLibraryA = unsafe extern "system" fn(*const u8) -> usize;
static ORIG_LOAD_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_LOAD_A: AtomicUsize = AtomicUsize::new(0);

/// game.dll loaded: the common hooks start on it.
fn loaded(name: &str, base: usize) {
    if base != 0 && name.rsplit(['\\', '/']).next().unwrap_or(name).eq_ignore_ascii_case("game.dll") && iat::game_module() != base {
        iat::set_game_module(base);
        wal_payload_common::start("konami");
        crate::kep_cards::init(base);
        crate::kep_binder::init();
        log!("konami: Monster Retsuden Oreca Battle (game.dll loaded)");
    }
}

unsafe extern "system" fn load_library_w(name: *const u16) -> usize {
    let original: LoadLibraryW = unsafe { std::mem::transmute(ORIG_LOAD_W.load(Ordering::Relaxed)) };
    let base = unsafe { original(name) };
    if !name.is_null() {
        let len = (0..).take_while(|&i| unsafe { *name.add(i) } != 0).count();
        loaded(&String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name, len) }), base);
    }
    base
}

unsafe extern "system" fn load_library_a(name: *const u8) -> usize {
    let original: LoadLibraryA = unsafe { std::mem::transmute(ORIG_LOAD_A.load(Ordering::Relaxed)) };
    let base = unsafe { original(name) };
    if !name.is_null() {
        loaded(&unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_string_lossy(), base);
    }
    base
}

// ── QR codes (libzxing.dll, cdecl) ────────────────────────────────────────────────────────────
//
// arkkep's QR worker decodes each camera frame with `libzxing::Decode(640, 480, pixels)`, then
// reads the text with `GetData(NULL)` (its length) and `GetData(buf)`. The camera is off
// (`-nocam`, blank frames): a card scanned (`scan`) is the next decode's result.

static SCAN: Mutex<Option<Vec<u8>>> = Mutex::new(None);

/// The card's QR payload, read by the game's next decode.
pub(crate) fn scan(payload: Vec<u8>) {
    log!("kep: card scanned ({} bytes: {})", payload.len(), payload.iter().map(|b| format!("{b:02x}")).collect::<String>());
    *SCAN.lock().unwrap() = Some(payload);
}

unsafe extern "C" fn zxing_decode(_w: i32, _h: i32, _pixels: *const c_void) -> bool {
    SCAN.lock().unwrap().is_some()
}

unsafe extern "C" fn zxing_get_data(buf: *mut u8) -> u32 {
    let mut scan = SCAN.lock().unwrap();
    let Some(data) = scan.as_ref() else { return 0 };
    let n = data.len() as u32;
    if !buf.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), buf, data.len()) };
        *scan = None;
    }
    n
}

/// arkkep.dll's hooks, from this DLL's `DllMain` (before the common payload starts).
pub fn init(payload: *mut c_void) {
    ACTIVE.store(true, Ordering::Relaxed);
    let ark = ark_module();
    iat::set_game_module(ark);
    crate::kbt::init(payload);
    crate::kep_io::init(ark);
    for (name, f, orig) in [
        ("LoadLibraryW", load_library_w as *const () as usize, &ORIG_LOAD_W),
        ("LoadLibraryA", load_library_a as *const () as usize, &ORIG_LOAD_A),
    ] {
        if let Some(o) = unsafe { iat::hook_module(ark, "kernel32.dll", name, f) } {
            orig.store(o, Ordering::Relaxed);
        }
    }
    for (name, f) in [
        ("?Decode@libzxing@@YA_NHHPBX@Z", zxing_decode as *const () as usize),
        ("?GetData@libzxing@@YAIPAE@Z", zxing_get_data as *const () as usize),
    ] {
        if unsafe { iat::hook_module(ark, "libzxing.dll", name, f) }.is_none() {
            log!("kep: {name} not imported");
        }
    }
    log!("kep: arkkep.dll hooked");
}

// ── Card printer (CPUSBXPKM.dll's exports, stdcall) ───────────────────────────────────────────
//
// One printer (entry: u16 index, u16 type (Otoca D'or: 0x870), char serial[6], u16), firmware 316C62-318B61-336A11
// (arkkep checks it), paper always left. Each printed card (1072x712, 24-bit BGR rows, stride
// 0xc90, bottom-up) is saved as `printer\card-NNNN.bmp` in the game folder, then the job's
// callback is told it is done (status 0).

/// Printer status codes: 0 OK, 0xc9 bad parameter.
const OK: i32 = 0;
const BAD_PARAMETER: i32 = 0xc9;
const PAPER_LEFT: u16 = 500;
static PRINTED: AtomicUsize = AtomicUsize::new(0);

#[unsafe(no_mangle)]
pub extern "system" fn cpux_init() -> i32 {
    OK
}

#[unsafe(no_mangle)]
pub extern "system" fn cpux_search_printers(buf: *mut u8, size: u32, needed: *mut u32, count: *mut i32) -> i32 {
    unsafe {
        if !needed.is_null() {
            *needed = 12;
        }
        if !count.is_null() {
            *count = 1;
        }
        if !buf.is_null() && size >= 12 {
            let mut entry = [0u8; 12];
            // Otoca D'or's arkkep keeps only a printer of type 0x870 ("invalid printerID")
            if crate::ncg::active() {
                entry[2..4].copy_from_slice(&0x870u16.to_le_bytes());
            }
            entry[4..10].copy_from_slice(b"KEP001");
            std::ptr::copy_nonoverlapping(entry.as_ptr(), buf, 12);
        }
    }
    OK
}

#[unsafe(no_mangle)]
pub extern "system" fn cpu9_check_printer(status: *mut u32, _entry: usize) -> i32 {
    if status.is_null() {
        return BAD_PARAMETER;
    }
    unsafe { *status = 0 };
    OK
}

#[unsafe(no_mangle)]
pub extern "system" fn cpu9_check_paper_remain(out: *mut u16, _entry: usize) -> i32 {
    if out.is_null() {
        return BAD_PARAMETER;
    }
    unsafe { std::slice::from_raw_parts_mut(out, 4).fill(PAPER_LEFT) };
    OK
}

#[unsafe(no_mangle)]
pub extern "system" fn cpu9_get_fw_info(out: *mut u8, _entry: usize) -> i32 {
    if out.is_null() {
        return BAD_PARAMETER;
    }
    // three 6-character versions (arkkep formats them "%6c-%6c-%6c")
    unsafe { std::ptr::copy_nonoverlapping(b"316C62318B61336A11".as_ptr(), out, 18) };
    OK
}

#[unsafe(no_mangle)]
pub extern "system" fn cpu9_get_media_type(out: *mut u16, _entry: usize) -> i32 {
    if out.is_null() {
        return BAD_PARAMETER;
    }
    let media: u16 = std::env::var("WAL_KONAMI_KEP_MEDIA").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(2);
    unsafe { std::slice::from_raw_parts_mut(out, 2).fill(media) };
    log!("kep: printer media type {media}");
    OK
}

#[unsafe(no_mangle)]
pub extern "system" fn cpu9_get_total_print_count(out: *mut i32, _entry: usize) -> i32 {
    if out.is_null() {
        return BAD_PARAMETER;
    }
    unsafe { *out = PRINTED.load(Ordering::Relaxed) as i32 };
    OK
}

type PrintCallback = unsafe extern "system" fn(i32, usize, usize, usize, usize);

#[unsafe(no_mangle)]
pub extern "system" fn cpua_send_image_print(info: *const u8, image: *const u32, _opts: usize, _count: i32, callback: usize, job: i32, _entry: usize) -> i32 {
    if info.is_null() || image.is_null() {
        return BAD_PARAMETER;
    }
    let (w, h) = unsafe { (std::ptr::read_unaligned(info.add(0xc) as *const u16) as u32, std::ptr::read_unaligned(info.add(0xe) as *const u16) as u32) };
    let (pixels, stride) = unsafe { (*image as *const u8, *image.add(1) as usize) };
    PRINTED.fetch_add(1, Ordering::Relaxed);
    if !pixels.is_null() && (w * 3) as usize <= stride && w > 0 && h > 0 {
        let row = (w * 3) as usize;
        let mut data = Vec::with_capacity(row * h as usize);
        for y in 0..h as usize {
            data.extend_from_slice(unsafe { std::slice::from_raw_parts(pixels.add(y * stride), row) });
        }
        let name = crate::kep_cards::next_card_name();
        let path = format!("{name}.bmp");
        match wal_payload_common::chcusb::write_bmp24(&path, w, h, &data) {
            Ok(()) => log!("kep: card printed ({w}x{h}, job {job}): {path}"),
            Err(e) => log!("kep: card printed, {path}: {e}"),
        }
        crate::kep_cards::printed(&name);
    } else {
        log!("kep: card print of {w}x{h}, stride {stride}: no picture saved");
    }
    if callback != 0 {
        let callback: PrintCallback = unsafe { std::mem::transmute(callback) };
        unsafe { callback(0, job as usize, 0, 0, 0) };
    }
    OK
}
