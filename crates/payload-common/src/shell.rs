//! The game's `ShellExecute` calls of a `steam:` URL not run: the Source engine games (Left 4
//! Dead: Survivors' `engine.dll`, `launcher.dll`, `steam_api.dll`) ask the shell to start Steam,
//! which a cabinet has not; on Windows the shell's "open with" picker came up over the game.
//! Nor the commands changing the PC itself: Mario Kart Arcade GP DX runs `ipconfig /release`
//! and `/renew` (`cmd.exe /c`) while it loads, which took a Windows PC off its network.
//! The other calls are logged and run.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::log;

type P = *mut core::ffi::c_void;

static ORIG_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_EX_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_EX_W: AtomicUsize = AtomicUsize::new(0);

/// A shell "success" instance handle (> 32).
const DONE: usize = 42;

fn steam(file: &str) -> bool {
    file.trim_start().to_ascii_lowercase().starts_with("steam:")
}

fn ansi(p: *const u8) -> String {
    if p.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(p.cast()) }.to_string_lossy().into_owned() }
}

fn wide(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    while unsafe { *p.add(n) } != 0 {
        n += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
}

/// A command line changing the PC's network or power state (`ipconfig /release`, `/renew`,
/// `netsh`, `route`, `shutdown`), run directly or through `cmd.exe`.
fn changes_pc(file: &str, params: &str) -> bool {
    let line = format!("{file} {params}").to_ascii_lowercase();
    let words: Vec<&str> = line.split(|c: char| c.is_whitespace() || c == '"' || c == '&' || c == '|').filter(|w| !w.is_empty()).collect();
    let program = |w: &str| {
        let name = w.rsplit(['\\', '/']).next().unwrap_or(w);
        name.strip_suffix(".exe").unwrap_or(name).to_string()
    };
    words.iter().enumerate().any(|(i, w)| match program(w).as_str() {
        "ipconfig" => words[i + 1..].iter().any(|a| matches!(*a, "/release" | "/renew" | "/release6" | "/renew6" | "-release" | "-renew")),
        "netsh" | "route" | "shutdown" => true,
        _ => false,
    })
}

/// Logs the call; true when it is not run.
fn skipped(verb: &str, file: &str, params: &str) -> bool {
    let why = if steam(file) {
        Some("no Steam")
    } else if changes_pc(file, params) {
        Some("it changes the PC")
    } else {
        None
    };
    log!("shell: ShellExecute {verb:?} {file:?} {params:?}{}", why.map_or(String::new(), |w| format!(": not run ({w})")));
    why.is_some()
}

#[cfg(test)]
mod changes_pc_tests {
    use super::changes_pc;

    #[test]
    fn network_and_power_commands() {
        assert!(changes_pc("cmd.exe", "/c ipconfig /release"));
        assert!(changes_pc("cmd.exe", "/c ipconfig /renew"));
        assert!(changes_pc("C:\\Windows\\System32\\ipconfig.exe", "/release"));
        assert!(changes_pc("netsh", "interface ip set address"));
        assert!(changes_pc("cmd", "/c shutdown -r -t 0"));
        assert!(!changes_pc("cmd.exe", "/c ipconfig /all"));
        assert!(!changes_pc("explorer.exe", "C:\\game"));
        assert!(!changes_pc("notepad.exe", "routes.txt"));
    }
}

unsafe extern "system" fn shell_execute_a(hwnd: P, verb: *const u8, file: *const u8, params: *const u8, dir: *const u8, show: i32) -> usize {
    if skipped(&ansi(verb), &ansi(file), &ansi(params)) {
        return DONE;
    }
    let orig: unsafe extern "system" fn(P, *const u8, *const u8, *const u8, *const u8, i32) -> usize = unsafe { std::mem::transmute(ORIG_A.load(Ordering::Relaxed)) };
    unsafe { orig(hwnd, verb, file, params, dir, show) }
}

unsafe extern "system" fn shell_execute_w(hwnd: P, verb: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> usize {
    if skipped(&wide(verb), &wide(file), &wide(params)) {
        return DONE;
    }
    let orig: unsafe extern "system" fn(P, *const u16, *const u16, *const u16, *const u16, i32) -> usize = unsafe { std::mem::transmute(ORIG_W.load(Ordering::Relaxed)) };
    unsafe { orig(hwnd, verb, file, params, dir, show) }
}

/// SHELLEXECUTEINFO, in pointer-sized slots: cbSize + fMask, hwnd, lpVerb, lpFile, lpParameters,
/// lpDirectory, nShow, hInstApp, ..., hProcess (filled with SEE_MASK_NOCLOSEPROCESS: none).
#[cfg(target_arch = "x86")]
const SLOTS: (usize, usize, usize, usize, usize) = (3, 4, 5, 8, 14);
#[cfg(target_pointer_width = "64")]
const SLOTS: (usize, usize, usize, usize, usize) = (2, 3, 4, 7, 13);

unsafe fn ex_skipped(info: *mut usize, text: impl Fn(usize) -> String) -> bool {
    if info.is_null() {
        return false;
    }
    let (v, f, a, inst, process) = SLOTS;
    let (verb, file, params) = unsafe { (*info.add(v), *info.add(f), *info.add(a)) };
    if !skipped(&text(verb), &text(file), &text(params)) {
        return false;
    }
    unsafe {
        *info.add(inst) = DONE;
        *info.add(process) = 0;
    }
    true
}

unsafe extern "system" fn shell_execute_ex_a(info: *mut usize) -> i32 {
    if unsafe { ex_skipped(info, |p| ansi(p as *const u8)) } {
        return 1;
    }
    let orig: unsafe extern "system" fn(*mut usize) -> i32 = unsafe { std::mem::transmute(ORIG_EX_A.load(Ordering::Relaxed)) };
    unsafe { orig(info) }
}

unsafe extern "system" fn shell_execute_ex_w(info: *mut usize) -> i32 {
    if unsafe { ex_skipped(info, |p| wide(p as *const u16)) } {
        return 1;
    }
    let orig: unsafe extern "system" fn(*mut usize) -> i32 = unsafe { std::mem::transmute(ORIG_EX_W.load(Ordering::Relaxed)) };
    unsafe { orig(info) }
}

/// Hooks the shell functions of the game's modules, and of those it loads later.
pub fn init() {
    crate::late_hooks::hook("shell32.dll", "ShellExecuteA", shell_execute_a as *const () as usize, &ORIG_A);
    crate::late_hooks::hook("shell32.dll", "ShellExecuteW", shell_execute_w as *const () as usize, &ORIG_W);
    crate::late_hooks::hook("shell32.dll", "ShellExecuteExA", shell_execute_ex_a as *const () as usize, &ORIG_EX_A);
    crate::late_hooks::hook("shell32.dll", "ShellExecuteExW", shell_execute_ex_w as *const () as usize, &ORIG_EX_W);
}
