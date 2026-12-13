//! Native Windows: the Japanese fonts a game asks GDI for by name ("MS UI Gothic", "Meiryo UI",
//! "MS Gothic"...) come with Windows' optional Japanese supplemental fonts, absent from most PCs
//! outside Japan: GDI then picks a font without Japanese glyphs and the game's text is drawn as
//! empty boxes (Tapping Skill Test's menus). Such a face missing on the PC is replaced by Yu
//! Gothic UI (or Yu Gothic), which every Windows 10/11 has. Off under Wine (its prefix's font
//! replacements cover them).

use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Graphics::Gdi::{
    DEFAULT_CHARSET, EnumFontFamiliesExW, GetDC, LOGFONTA, LOGFONTW, ReleaseDC, TEXTMETRICW,
};

use crate::log;

static ORIG_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_A: AtomicUsize = AtomicUsize::new(0);

/// The Japanese faces of the supplemental fonts (lowercase; their Japanese names too).
const JAPANESE: [&str; 14] = [
    "ms gothic", "ms pgothic", "ms ui gothic", "ms mincho", "ms pmincho", "meiryo", "meiryo ui",
    "ｍｓ ゴシック", "ｍｓ ｐゴシック", "ｍｓ 明朝", "ｍｓ ｐ明朝", "メイリオ", "msgothic", "ms_gothic",
];

/// The face used instead of `face` (lowercase), when `face` is a Japanese supplemental font.
fn substitute_for(face: &str, installed: impl Fn(&str) -> bool) -> Option<&'static str> {
    let lower = face.trim().to_lowercase();
    if !JAPANESE.contains(&lower.as_str()) || installed(face) {
        return None;
    }
    ["Yu Gothic UI", "Yu Gothic"].into_iter().find(|f| installed(f))
}

unsafe extern "system" fn found(_: *const LOGFONTW, _: *const TEXTMETRICW, _: u32, found: isize) -> i32 {
    unsafe { *(found as *mut bool) = true };
    0
}

/// Whether the PC has a font family named `face`.
fn installed(face: &str) -> bool {
    let mut lf: LOGFONTW = unsafe { std::mem::zeroed() };
    lf.lfCharSet = DEFAULT_CHARSET as u8;
    for (i, c) in face.encode_utf16().take(31).enumerate() {
        lf.lfFaceName[i] = c;
    }
    let mut yes = false;
    unsafe {
        let dc = GetDC(std::ptr::null_mut());
        EnumFontFamiliesExW(dc, &lf, Some(found), &mut yes as *mut bool as isize, 0);
        ReleaseDC(std::ptr::null_mut(), dc);
    }
    yes
}

fn face_of(name: &[u16]) -> String {
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    String::from_utf16_lossy(&name[..len])
}

fn log_once(face: &str, with: &str) {
    static LOGGED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut logged = LOGGED.lock().unwrap();
    if !logged.iter().any(|f| f == face) {
        logged.push(face.to_string());
        log!("font: {face} not on this PC: {with} instead");
    }
}

unsafe extern "system" fn create_font_indirect_w(lf: *const LOGFONTW) -> usize {
    let original: unsafe extern "system" fn(*const LOGFONTW) -> usize = unsafe { std::mem::transmute(ORIG_W.load(Ordering::Relaxed)) };
    if lf.is_null() {
        return unsafe { original(lf) };
    }
    let mut copy = unsafe { *lf };
    let face = face_of(&copy.lfFaceName);
    if let Some(with) = substitute_for(&face, installed) {
        log_once(&face, with);
        copy.lfFaceName = [0; 32];
        for (i, c) in with.encode_utf16().enumerate() {
            copy.lfFaceName[i] = c;
        }
        return unsafe { original(&copy) };
    }
    unsafe { original(lf) }
}

unsafe extern "system" fn create_font_indirect_a(lf: *const LOGFONTA) -> usize {
    let original: unsafe extern "system" fn(*const LOGFONTA) -> usize = unsafe { std::mem::transmute(ORIG_A.load(Ordering::Relaxed)) };
    if lf.is_null() {
        return unsafe { original(lf) };
    }
    // a narrow face name: its ASCII names only (the Japanese ones are in the game's code page)
    let mut copy = unsafe { *lf };
    let len = copy.lfFaceName.iter().position(|&c| c == 0).unwrap_or(32);
    let face: String = copy.lfFaceName[..len].iter().map(|&c| c as u8 as char).collect();
    if let Some(with) = substitute_for(&face, installed) {
        log_once(&face, with);
        copy.lfFaceName = [0; 32];
        for (i, b) in with.bytes().enumerate() {
            copy.lfFaceName[i] = b as _;
        }
        return unsafe { original(&copy) };
    }
    unsafe { original(lf) }
}

/// The game's `CreateFontIndirectW/A` (native Windows only).
pub fn init() {
    if crate::registry::under_wine() {
        return;
    }
    crate::late_hooks::hook("gdi32.dll", "CreateFontIndirectW", create_font_indirect_w as *const () as usize, &ORIG_W);
    crate::late_hooks::hook("gdi32.dll", "CreateFontIndirectA", create_font_indirect_a as *const () as usize, &ORIG_A);
}

#[cfg(test)]
mod tests {
    use super::substitute_for;

    #[test]
    fn missing_japanese_faces_replaced() {
        let pc = |f: &str| matches!(f, "Yu Gothic UI" | "Yu Gothic" | "Arial");
        assert_eq!(substitute_for("Meiryo UI", pc), Some("Yu Gothic UI"));
        assert_eq!(substitute_for("MS UI Gothic", pc), Some("Yu Gothic UI"));
        assert_eq!(substitute_for("ＭＳ ゴシック", pc), Some("Yu Gothic UI"));
        // not Japanese, or installed: kept
        assert_eq!(substitute_for("Arial", pc), None);
        assert_eq!(substitute_for("Meiryo UI", |f| f == "Meiryo UI"), None);
        // no Yu Gothic either: kept
        assert_eq!(substitute_for("MS Gothic", |_| false), None);
    }
}
