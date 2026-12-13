//! Native Windows: a game started without standard handles (no console, the launcher's own
//! output not inherited) has no C runtime stdout / stderr: the UCRT's `_write` to them calls
//! the invalid parameter handler, and Unity's handler ends the game (`0xc0000409`, Chrono
//! Regalia: the player prints its first lines to stdout before it opens its `-logFile`). Such
//! a descriptor is opened on `NUL`. Wine always gives the game its handles.

use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

use crate::log;

/// `_get_osfhandle`'s answer for a descriptor without handle (-1: not open, -2: no console).
fn without_handle(osf: isize) -> bool {
    osf == -1 || osf == -2
}

/// Descriptors 1 and 2 of the UCRT (`ucrtbase.dll`, the one Unity and MSVC 2015+ games use).
pub fn init() {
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

#[cfg(test)]
mod tests {
    use super::without_handle;

    #[test]
    fn descriptors_without_handle() {
        assert!(without_handle(-1));
        assert!(without_handle(-2));
        assert!(!without_handle(0x1c4));
    }
}
