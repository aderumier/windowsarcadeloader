//! What Konami's ARK engine games share (Steel Chronicle Victroopers `sc.rs`, Silent Scope: Bone
//! Eater `ndd.rs`): their TrueType collections for Wine's GDI+, and the test menu settings file
//! (`testmode-v.xml`, its CRC-32 beside it).

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::{iat, log};

type AddMemoryFont = unsafe extern "system" fn(*mut c_void, *const u8, i32) -> i32;
static ORIG_ADD_FONT: AtomicUsize = AtomicUsize::new(0);

/// The game module `module`'s fonts added face by face ([`add_memory_font`]).
pub(crate) fn split_font_collections(module: usize) {
    match unsafe { iat::hook_module(module, "gdiplus.dll", "GdipPrivateAddMemoryFont", add_memory_font as *const () as usize) } {
        Some(o) => ORIG_ADD_FONT.store(o, Ordering::Relaxed),
        None => log!("ark: GdipPrivateAddMemoryFont import not found"),
    }
}

/// The same, for every caller: gdiplus.dll's `GdipPrivateAddMemoryFont` detoured (Silent Scope:
/// Bone Eater loads its game DLL twice, the second copy maybe at the first's address: an import
/// hook is lost with the first). False when its code could not be detoured.
#[cfg(target_arch = "x86_64")]
pub(crate) fn split_font_collections_gdiplus() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let name: Vec<u16> = "gdiplus.dll\0".encode_utf16().collect();
    let gdiplus = unsafe { LoadLibraryW(name.as_ptr()) };
    let Some(f) = (unsafe { GetProcAddress(gdiplus, c"GdipPrivateAddMemoryFont".as_ptr().cast()) }) else { return false };
    match wal_payload_common::mono::detour_at(f as *mut u8, add_memory_font as *const () as usize) {
        Some(trampoline) => {
            ORIG_ADD_FONT.store(trampoline, Ordering::Relaxed);
            true
        }
        None => false,
    }
}

/// `GdipPrivateAddMemoryFont`: the game's fonts are TrueType collections (`.ttc`, three faces
/// each), which Wine's GDI+ does not parse (no family added: the game then reads an
/// uninitialized family count and crashes). Each face is added on its own: a copy of the
/// collection with that face's table directory moved to the start (its table offsets count from
/// the file's start, so the copy is a valid TrueType font of that face).
unsafe extern "system" fn add_memory_font(collection: *mut c_void, memory: *const u8, length: i32) -> i32 {
    let original: AddMemoryFont = unsafe { std::mem::transmute(ORIG_ADD_FONT.load(Ordering::Relaxed)) };
    if memory.is_null() || length < 16 {
        return unsafe { original(collection, memory, length) };
    }
    let data = unsafe { std::slice::from_raw_parts(memory, length as usize) };
    if &data[..4] != b"ttcf" {
        return unsafe { original(collection, memory, length) };
    }
    let be32 = |o: usize| u32::from_be_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]) as usize;
    let faces = be32(8);
    let mut status = 0;
    for i in 0..faces {
        let Some(dir) = data.get(12 + i * 4..16 + i * 4).map(|_| be32(12 + i * 4)) else { break };
        if dir + 12 > data.len() {
            break;
        }
        let tables = u16::from_be_bytes([data[dir + 4], data[dir + 5]]) as usize;
        let size = 12 + 16 * tables;
        if dir + size > data.len() {
            break;
        }
        // kept for the collection's lifetime (GDI+ keeps a pointer to the font's memory)
        let mut font = data.to_vec();
        font.copy_within(dir..dir + size, 0);
        let font = font.leak();
        status = unsafe { original(collection, font.as_ptr(), font.len() as i32) };
    }
    log!("ark: font collection of {faces} faces added face by face (status {status})");
    status
}

/// CRC-32 (IEEE), the checksum of `testmode-v.crc`.
pub(crate) fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// Sets `<name>...<current __type="s32">value</current>` in the test menu settings.
pub(crate) fn set_current(xml: &mut String, name: &str, value: i32) -> bool {
    let open = format!("<{name}>");
    let Some(start) = xml.find(&open) else { return false };
    let Some(end) = xml[start..].find(&format!("</{name}>")).map(|e| start + e) else { return false };
    let tag = "<current __type=\"s32\">";
    let Some(cur) = xml[start..end].find(tag).map(|c| start + c + tag.len()) else { return false };
    let Some(stop) = xml[cur..end].find('<').map(|e| cur + e) else { return false };
    xml.replace_range(cur..stop, &value.to_string());
    true
}

/// The test menu settings at `xml_path` (and its CRC-32 at `crc_path`) changed by `edit`, on
/// the text read as Latin-1 (Shift-JIS, but the tags are ASCII), the clock marked set and free
/// play from `WAL_KONAMI_FREEPLAY` (`1`: on, `0`: off, unset: the dump's). True when it was
/// changed and written back.
pub(crate) fn edit_settings(xml_path: &str, crc_path: &str, edit: impl FnOnce(&mut String)) -> bool {
    let Ok(text) = std::fs::read(xml_path) else {
        log!("ark: no {xml_path}, settings kept");
        return false;
    };
    let mut xml: String = text.iter().map(|&b| b as char).collect();
    edit(&mut xml);
    // the operator clock set (the PC's clock; unset: 5-2503-0000 "set the clock")
    xml = xml.replace("<is_set __type=\"s32\">0</is_set>", "<is_set __type=\"s32\">1</is_set>");
    // `WAL_KONAMI_FREEPLAY`, else the common `WAL_FREEPLAY`; neither: the game's setting
    if let Some(on) = wal_payload_common::free_play("WAL_KONAMI_FREEPLAY") {
        _ = set_current(&mut xml, "freeplay", on as i32);
    }
    let bytes: Vec<u8> = xml.chars().map(|c| c as u8).collect();
    if bytes == text {
        return false;
    }
    let crc = crc32(&bytes);
    std::fs::write(xml_path, &bytes).is_ok() && std::fs::write(crc_path, crc.to_le_bytes()).is_ok()
}

/// `WAL_KONAMI_ARK_LOG=1`: the ARK engine's own trace (`arkSetLog`: `OutputDebugStringA`
/// from the game's `ark*.dll`) in the payload log, as `ark: ...` (its entry flow, card,
/// network steps).
#[cfg(target_arch = "x86_64")]
pub(crate) fn trace_log(ark: usize) {
    if std::env::var("WAL_KONAMI_ARK_LOG").as_deref() != Ok("1") || ark == 0 {
        return;
    }
    unsafe { wal_payload_common::iat::hook_module(ark, "kernel32.dll", "OutputDebugStringA", debug_string as *const () as usize) };
}

#[cfg(target_arch = "x86_64")]
unsafe extern "system" fn debug_string(text: *const std::ffi::c_char) {
    if !text.is_null() {
        let msg = unsafe { std::ffi::CStr::from_ptr(text) }.to_string_lossy();
        wal_payload_common::log!("ark: {}", msg.trim_end());
    }
}
