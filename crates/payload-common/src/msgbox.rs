//! The game's message boxes logged (caption, text, type) before they are shown: a box behind the
//! game's full screen window is a silent hang on native Windows (JoJo's Last Survivor's main
//! thread waiting in one, its engine's hang detector killing it a minute later).
use std::sync::atomic::{AtomicUsize, Ordering};

static ORIG_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_EX_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_EX_W: AtomicUsize = AtomicUsize::new(0);

type P = *mut core::ffi::c_void;

pub fn init() {
    let hook = |name: &'static str, f: usize, orig: &'static AtomicUsize| crate::late_hooks::hook("user32.dll", name, f, orig);
    hook("MessageBoxA", message_box_a as *const () as usize, &ORIG_A);
    hook("MessageBoxW", message_box_w as *const () as usize, &ORIG_W);
    hook("MessageBoxExA", message_box_ex_a as *const () as usize, &ORIG_EX_A);
    hook("MessageBoxExW", message_box_ex_w as *const () as usize, &ORIG_EX_W);
}

/// One log line for a box: its text's lines joined.
fn line(caption: &str, text: &str, kind: u32) -> String {
    let text: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    format!("msgbox: '{caption}': {} (type 0x{kind:x})", text.join(" / "))
}

fn narrow(p: *const u8) -> String {
    if p.is_null() {
        return String::new();
    }
    let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, len) }).into_owned()
}

fn wide(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
}

unsafe extern "system" fn message_box_a(hwnd: P, text: *const u8, caption: *const u8, kind: u32) -> i32 {
    crate::log!("{}", line(&narrow(caption), &narrow(text), kind));
    crate::crash::log_caller_frames("msgbox:");
    let orig: unsafe extern "system" fn(P, *const u8, *const u8, u32) -> i32 = unsafe { std::mem::transmute(ORIG_A.load(Ordering::Relaxed)) };
    unsafe { orig(hwnd, text, caption, kind) }
}

unsafe extern "system" fn message_box_w(hwnd: P, text: *const u16, caption: *const u16, kind: u32) -> i32 {
    crate::log!("{}", line(&wide(caption), &wide(text), kind));
    crate::crash::log_caller_frames("msgbox:");
    let orig: unsafe extern "system" fn(P, *const u16, *const u16, u32) -> i32 = unsafe { std::mem::transmute(ORIG_W.load(Ordering::Relaxed)) };
    unsafe { orig(hwnd, text, caption, kind) }
}

unsafe extern "system" fn message_box_ex_a(hwnd: P, text: *const u8, caption: *const u8, kind: u32, lang: u16) -> i32 {
    crate::log!("{}", line(&narrow(caption), &narrow(text), kind));
    crate::crash::log_caller_frames("msgbox:");
    let orig: unsafe extern "system" fn(P, *const u8, *const u8, u32, u16) -> i32 = unsafe { std::mem::transmute(ORIG_EX_A.load(Ordering::Relaxed)) };
    unsafe { orig(hwnd, text, caption, kind, lang) }
}

unsafe extern "system" fn message_box_ex_w(hwnd: P, text: *const u16, caption: *const u16, kind: u32, lang: u16) -> i32 {
    crate::log!("{}", line(&wide(caption), &wide(text), kind));
    crate::crash::log_caller_frames("msgbox:");
    let orig: unsafe extern "system" fn(P, *const u16, *const u16, u32, u16) -> i32 = unsafe { std::mem::transmute(ORIG_EX_W.load(Ordering::Relaxed)) };
    unsafe { orig(hwnd, text, caption, kind, lang) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_line_per_box() {
        assert_eq!(super::line("Error", "First line\r\n\r\n  second  \n", 0x10), "msgbox: 'Error': First line / second (type 0x10)");
    }

    #[test]
    fn strings_read() {
        assert_eq!(super::narrow(b"abc\0".as_ptr()), "abc");
        let w: Vec<u16> = "déf\0".encode_utf16().collect();
        assert_eq!(super::wide(w.as_ptr()), "déf");
        assert_eq!(super::wide(std::ptr::null()), "");
    }
}
