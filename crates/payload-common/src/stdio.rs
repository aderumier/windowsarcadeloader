//! Native Windows: a game started without standard handles (no console, the launcher's own
//! output not inherited) has no C runtime stdout / stderr: the UCRT's `_write` to them calls
//! the invalid parameter handler, and Unity's handler ends the game (`0xc0000409`, Chrono
//! Regalia: the player prints its first lines to stdout before it opens its `-logFile`). Such
//! a descriptor is opened on `NUL`. Wine always gives the game its handles.
//!
//! `WAL_GAME_OUTPUT=<file>`: the game's standard output and error written to that file instead
//! (set before the game's C runtime starts: a statically linked one takes them too). Pac-Man
//! Battle Royale Chompionship's runtime reports its fatal errors only there.

use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

use crate::log;

/// `_get_osfhandle`'s answer for a descriptor without handle (-1: not open, -2: no console).
fn without_handle(osf: isize) -> bool {
    osf == -1 || osf == -2
}

/// Descriptors 1 and 2 of the UCRT (`ucrtbase.dll`, the one Unity and MSVC 2015+ games use).
pub fn init() {
    if let Some(path) = output_path(std::env::var("WAL_GAME_OUTPUT").ok()) {
        redirect(&path);
        return;
    }
    if crate::registry::under_wine() {
        return;
    }
    unsafe {
        let ucrt = GetModuleHandleA(c"ucrtbase.dll".as_ptr().cast());
        if ucrt.is_null() {
            return;
        }
        let (Some(osf), Some(open), Some(dup2)) = (
            GetProcAddress(ucrt, c"_get_osfhandle".as_ptr().cast()),
            GetProcAddress(ucrt, c"_open".as_ptr().cast()),
            GetProcAddress(ucrt, c"_dup2".as_ptr().cast()),
        ) else {
            return;
        };
        let osf: unsafe extern "C" fn(i32) -> isize = std::mem::transmute(osf);
        let open: unsafe extern "C" fn(*const u8, i32, ...) -> i32 = std::mem::transmute(open);
        let dup2: unsafe extern "C" fn(i32, i32) -> i32 = std::mem::transmute(dup2);
        let missing: Vec<i32> = [1, 2].into_iter().filter(|&fd| without_handle(osf(fd))).collect();
        if missing.is_empty() {
            return;
        }
        // _O_WRONLY
        let nul = open(c"NUL".as_ptr().cast(), 1);
        if nul < 0 {
            return;
        }
        for &fd in &missing {
            dup2(nul, fd);
        }
        log!("stdio: the game's C runtime descriptors {missing:?} had no handle: opened on NUL");
    }
}

/// `WAL_GAME_OUTPUT`'s file (unset or blank: none).
fn output_path(v: Option<String>) -> Option<String> {
    v.map(|p| p.trim().to_string()).filter(|p| !p.is_empty())
}

/// The process's standard output and error handles on `path` (created, appended to), and the
/// UCRT's descriptors 1 and 2 when it is already loaded.
fn redirect(path: &str) {
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_APPEND_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_ALWAYS};
    // (kernel32's, the windows-sys Console feature not enabled)
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetStdHandle(which: u32, h: windows_sys::Win32::Foundation::HANDLE) -> i32;
    }
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let h = unsafe { CreateFileW(wide.as_ptr(), FILE_APPEND_DATA, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_ALWAYS, 0, std::ptr::null_mut()) };
    if h as isize == -1 {
        log!("stdio: {path} not opened (error {})", unsafe { windows_sys::Win32::Foundation::GetLastError() });
        return;
    }
    unsafe {
        SetStdHandle(STD_OUTPUT_HANDLE, h);
        SetStdHandle(STD_ERROR_HANDLE, h);
        let ucrt = GetModuleHandleA(c"ucrtbase.dll".as_ptr().cast());
        if !ucrt.is_null()
            && let (Some(open), Some(dup2)) = (GetProcAddress(ucrt, c"_open".as_ptr().cast()), GetProcAddress(ucrt, c"_dup2".as_ptr().cast()))
        {
            let open: unsafe extern "C" fn(*const u8, i32, ...) -> i32 = std::mem::transmute(open);
            let dup2: unsafe extern "C" fn(i32, i32) -> i32 = std::mem::transmute(dup2);
            let narrow: Vec<u8> = path.bytes().chain([0]).collect();
            // _O_WRONLY | _O_APPEND | _O_CREAT
            let fd = open(narrow.as_ptr(), 0x1 | 0x8 | 0x100, 0x80);
            if fd >= 0 {
                dup2(fd, 1);
                dup2(fd, 2);
            }
        }
    }
    log!("stdio: the game's standard output and error written to {path}");
}

#[cfg(test)]
mod tests {
    use super::{output_path, without_handle};

    #[test]
    fn game_output_file() {
        assert_eq!(output_path(None), None);
        assert_eq!(output_path(Some("  ".into())), None);
        assert_eq!(output_path(Some(" C:\\out.txt ".into())).as_deref(), Some("C:\\out.txt"));
    }

    #[test]
    fn descriptors_without_handle() {
        assert!(without_handle(-1));
        assert!(without_handle(-2));
        assert!(!without_handle(0x1c4));
    }
}
