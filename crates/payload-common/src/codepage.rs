//! `WAL_ANSI_CODEPAGE=<cp>`: the game's own `MultiByteToWideChar` / `WideCharToMultiByte` calls
//! on the ANSI code page (CP_ACP, CP_THREAD_ACP) use `<cp>` instead (932 = Shift-JIS).
//! Japanese games convert Shift-JIS file names themselves: Raiden IV's movie
//! "raiden4_ｃ50.m1v" was not found under a western code page (white intro). The d3dx9 DLL
//! shipped with the game is hooked too: K-On! draws Shift-JIS text with its `DrawTextA`.
//! The game's ANSI glyph calls (`gdi32!GetGlyphOutlineA`, `GetCharABCWidthsA`) take their
//! double-byte characters (lead byte high) in that code page too, converted for the wide ones
//! (Otomedius draws its texts glyph by glyph; its news ticker stays garbled, its text is not
//! Shift-JIS).
//! `WAL_ANSI_CODEPAGE_DLLS=<name>,...` also hooks named, late-loaded game DLLs,
//! including their GetACP calls (Source engine keeps its text conversion in DLLs).

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use crate::{iat, log};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

const CP_ACP: u32 = 0;
const CP_THREAD_ACP: u32 = 3;

static CODEPAGE: AtomicU32 = AtomicU32::new(0);
static ORIG_MB2WC: AtomicUsize = AtomicUsize::new(0);
static ORIG_WC2MB: AtomicUsize = AtomicUsize::new(0);

pub fn init() {
    let Some(cp) = std::env::var("WAL_ANSI_CODEPAGE").ok().and_then(|v| v.trim().parse::<u32>().ok()) else {
        return;
    };
    CODEPAGE.store(cp, Ordering::Relaxed);
    // the game, and the D3DX library it ships (its ANSI DrawTextA/CreateFontA convert there)
    let mut modules = vec![crate::iat::game_module()];
    for v in 24..=43 {
        let name: Vec<u16> = format!("d3dx9_{v}.dll\0").encode_utf16().collect();
        let base = unsafe { GetModuleHandleW(name.as_ptr()) } as usize;
        if base != 0 {
            modules.push(base);
        }
    }
    for base in modules {
        install(base, false);
    }
    if let Ok(names) = std::env::var("WAL_ANSI_CODEPAGE_DLLS") {
        let mut pending: Vec<String> = names.split(',').map(str::trim)
            .filter(|s| !s.is_empty()).map(str::to_owned).collect();
        std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !pending.is_empty() && std::time::Instant::now() < deadline {
                pending.retain(|name| {
                    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
                    let base = unsafe { GetModuleHandleW(wide.as_ptr()) } as usize;
                    if base == 0 { return true; }
                    install(base, true);
                    log!("codepage: ANSI conversions in {name} use code page {cp}");
                    false
                });
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            for name in pending { log!("codepage: module not loaded: {name}"); }
        });
    }
    log!("codepage: game ANSI conversions use code page {cp}");
}

/// The ANSI conversions of one module, loaded by the game, use `cp`.
pub fn install_module(base: usize, cp: u32) {
    CODEPAGE.store(cp, Ordering::Relaxed);
    install(base, false);
}

fn install(base: usize, report_acp: bool) {
    unsafe {
        if let Some(o) = iat::hook_module(base, "kernel32.dll", "MultiByteToWideChar", mb2wc as *const () as usize) {
            ORIG_MB2WC.compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed).ok();
        }
        if let Some(o) = iat::hook_module(base, "kernel32.dll", "WideCharToMultiByte", wc2mb as *const () as usize) {
            ORIG_WC2MB.compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed).ok();
        }
        if report_acp {
            iat::hook_module(base, "kernel32.dll", "GetACP", get_acp as *const () as usize);
        }
        iat::hook_module(base, "gdi32.dll", "GetGlyphOutlineA", glyph_outline_a as *const () as usize);
        iat::hook_module(base, "gdi32.dll", "GetCharABCWidthsA", char_abc_widths_a as *const () as usize);
    }
}

unsafe extern "system" fn get_acp() -> u32 { CODEPAGE.load(Ordering::Relaxed) }

fn codepage(cp: u32) -> u32 {
    if cp == CP_ACP || cp == CP_THREAD_ACP || cp == system_acp() { CODEPAGE.load(Ordering::Relaxed) } else { cp }
}

/// Windows' own ANSI code page: native D3DX converts with the code page of its font's character
/// set, the system's (1252 on a western Windows) rather than CP_ACP (K-On!'s Shift-JIS texts
/// drawn as Western glyphs); under Wine the game's locale makes it the game's already.
fn system_acp() -> u32 {
    static ACP: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ACP.get_or_init(|| unsafe { windows_sys::Win32::Globalization::GetACP() })
}

unsafe extern "system" fn mb2wc(cp: u32, flags: u32, src: *const u8, src_len: i32, dst: *mut u16, dst_len: i32) -> i32 {
    let orig: unsafe extern "system" fn(u32, u32, *const u8, i32, *mut u16, i32) -> i32 =
        unsafe { std::mem::transmute(ORIG_MB2WC.load(Ordering::Relaxed)) };
    unsafe { orig(codepage(cp), flags, src, src_len, dst, dst_len) }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn wc2mb(
    cp: u32,
    flags: u32,
    src: *const u16,
    src_len: i32,
    dst: *mut u8,
    dst_len: i32,
    default_char: *const u8,
    used_default: *mut i32,
) -> i32 {
    let orig: unsafe extern "system" fn(u32, u32, *const u16, i32, *mut u8, i32, *const u8, *mut i32) -> i32 =
        unsafe { std::mem::transmute(ORIG_WC2MB.load(Ordering::Relaxed)) };
    unsafe { orig(codepage(cp), flags, src, src_len, dst, dst_len, default_char, used_default) }
}

/// A character code of the ANSI glyph functions (lead byte high for a double-byte one) as UTF-16.
fn wide_char(code: u32) -> u32 {
    let bytes = if code > 0xff { vec![(code >> 8) as u8, code as u8] } else { vec![code as u8] };
    let mut wide = [0u16; 2];
    let n = unsafe {
        windows_sys::Win32::Globalization::MultiByteToWideChar(
            CODEPAGE.load(Ordering::Relaxed), 0, bytes.as_ptr(), bytes.len() as i32, wide.as_mut_ptr(), 2,
        )
    };
    if n >= 1 { wide[0] as u32 } else { code }
}

const GGO_GLYPH_INDEX: u32 = 0x80;

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn glyph_outline_a(
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    code: u32,
    format: u32,
    metrics: *mut windows_sys::Win32::Graphics::Gdi::GLYPHMETRICS,
    size: u32,
    buffer: *mut core::ffi::c_void,
    matrix: *const windows_sys::Win32::Graphics::Gdi::MAT2,
) -> u32 {
    let code = if format & GGO_GLYPH_INDEX != 0 { code } else { wide_char(code) };
    unsafe { windows_sys::Win32::Graphics::Gdi::GetGlyphOutlineW(dc, code, format, metrics, size, buffer, matrix) }
}

unsafe extern "system" fn char_abc_widths_a(
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    first: u32,
    last: u32,
    out: *mut windows_sys::Win32::Graphics::Gdi::ABC,
) -> i32 {
    if out.is_null() || last < first {
        return 0;
    }
    for (i, code) in (first..=last).enumerate() {
        let c = wide_char(code);
        if unsafe { windows_sys::Win32::Graphics::Gdi::GetCharABCWidthsW(dc, c, c, out.add(i)) } == 0 {
            return 0;
        }
    }
    1
}
