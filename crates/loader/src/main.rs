//! `wal-loader <payload.dll> <game.exe> [args...]`
//!
//! Starts the game suspended and makes it load the payload DLL before running any of its own
//! code: the entry point is patched with a jump to a small stub (allocated in the game) that
//! calls `LoadLibraryW(payload)`, restores the entry point bytes and jumps back to it. No
//! remote thread is used (unreliable under Wine before the process is initialized).
//!
//! An IL-only .NET executable's entry point never runs under Wine: its loader starts
//! `mscoree._CorExeMain` instead (`fixup_imports_ilonly`). Its payload is a user APC
//! (`LoadLibraryW(payload)`) queued on the suspended main thread: Wine's initial thread delivers
//! it once the process's DLLs are attached (`NtContinue(context, TRUE)`), before
//! `_CorExeMain`.
//!
//! For games that do not import a driver DLL the payload could replace. The loader waits for
//! the game and exits with its exit code. Built for the game's bitness (i686, x86-64 as
//! `wal-loader64.exe`).
//!
//! The game is started with `SW_SHOWNORMAL` (as `start` and Explorer do; `CreateProcess`
//! without it gives `SW_SHOWDEFAULT`, 10): Aliens Extermination passes its `WinMain` show
//! command as `main`'s argc, glut32's `glutInit` then read 10 arguments and crashed.

#![cfg_attr(not(windows), allow(dead_code))]

mod debug;
mod teratoma;

pub(crate) use wal_inject::{NtQueryInformationProcess, ProcessBasicInformation, read, wide, write};
use wal_inject::inject;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CreateProcessW, GetExitCodeProcess, INFINITE, PROCESS_INFORMATION, ResumeThread, STARTF_USESHOWWINDOW, STARTF_USESTDHANDLES, STARTUPINFOW,
    TerminateProcess, WaitForSingleObject,
};

/// `WAL_DESKTOP_UNMANAGED=1`: the game's X11 `Managed=N` option (`AppDefaults\<exe>\X11 Driver`)
/// set before it starts. The payload sets it too, at its start, but Wine's X11 driver may
/// already have read it then: Mario & Sonic at Tokyo 2020's DLLs start the driver before its
/// entry point, GNOME then placed its full-height window below the top bar. The payload removes
/// the option at the game's first window.
fn unmanaged(exe: &str) {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW,
    };
    if !std::env::var("WAL_DESKTOP_UNMANAGED").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
    let path = wide(&format!("Software\\Wine\\AppDefaults\\{name}\\X11 Driver"));
    let value = wide("N");
    unsafe {
        let mut key = std::ptr::null_mut();
        if RegCreateKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, std::ptr::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, std::ptr::null(), &mut key, std::ptr::null_mut()) == 0 {
            RegSetValueExW(key, wide("Managed").as_ptr(), 0, REG_SZ, value.as_ptr().cast(), (value.len() * 2) as u32);
            RegCloseKey(key);
        }
    }
}

/// Windows command line quoting.
/// Native Windows: an inheritable `NUL` handle, the game's standard handles. A GUI game started
/// without them has no C runtime stdout: Unity's player (its own static CRT) prints its first
/// lines there before it opens its `-logFile`, the CRT's invalid parameter handler then ends it
/// (`0xc0000409`, Chrono Regalia). Not the loader's own handles (a pipe nobody reads would block
/// the game); none under Wine, which gives every process its handles.
fn nul_handle() -> Option<windows_sys::Win32::Foundation::HANDLE> {
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    unsafe {
        let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
        if !ntdll.is_null() && GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast()).is_some() {
            return None;
        }
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: std::ptr::null_mut(), bInheritHandle: 1 };
        let name = wide("NUL");
        // GENERIC_READ | GENERIC_WRITE
        let h = CreateFileW(name.as_ptr(), 0x8000_0000 | 0x4000_0000, FILE_SHARE_READ | FILE_SHARE_WRITE, &sa, OPEN_EXISTING, 0, std::ptr::null_mut());
        (h != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE && !h.is_null()).then_some(h)
    }
}

/// The game's `STARTUPINFO` flags: its show command, and its standard handles when given.
fn startup_flags(std_handles: bool) -> u32 {
    STARTF_USESHOWWINDOW | if std_handles { STARTF_USESTDHANDLES } else { 0 }
}

fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: wal-loader <payload.dll> <game.exe> [args...]");
        std::process::exit(2);
    }
    let payload = std::path::absolute(&args[0]).map(|p| p.display().to_string()).unwrap_or_else(|_| args[0].clone());
    let cmdline: Vec<String> = args[1..].iter().map(|a| quote(a)).collect();
    let mut cmdline = wide(&cmdline.join(" "));
    unmanaged(&args[1]);

    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = size_of::<STARTUPINFOW>() as u32;
        si.wShowWindow = 1; // SW_SHOWNORMAL
        let nul = nul_handle();
        si.dwFlags = startup_flags(nul.is_some());
        if let Some(h) = nul {
            si.hStdInput = h;
            si.hStdOutput = h;
            si.hStdError = h;
        }
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessW(
            std::ptr::null(),
            cmdline.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            nul.is_some() as i32,
            // WAL_LOADER_DEBUG=1: DEBUG_ONLY_THIS_PROCESS (see `debug.rs`)
            CREATE_SUSPENDED | if debug::wanted() { 2 } else { 0 },
            std::ptr::null(),
            std::ptr::null(),
            &si,
            &mut pi,
        );
        if ok == 0 {
            eprintln!("wal-loader: cannot start {}: error {}", args[1], GetLastError());
            std::process::exit(1);
        }
        let teratoma = std::env::var("WAL_LOADER_TERATOMA").is_ok_and(|s| s == "1");
        let result = if teratoma {
            teratoma::boot(&pi, &args[1], &payload)
        } else {
            inject(pi.hProcess, pi.hThread, &payload).map(|done| eprintln!("wal-loader: {done}"))
        };
        if let Err(e) = result {
            eprintln!("wal-loader: {e}");
            TerminateProcess(pi.hProcess, 1);
            std::process::exit(1);
        }
        if !teratoma {
            ResumeThread(pi.hThread);
        }
        let mut code = 0u32;
        if debug::wanted() {
            code = debug::run(pi.hProcess);
        } else {
            WaitForSingleObject(pi.hProcess, INFINITE);
            GetExitCodeProcess(pi.hProcess, &mut code);
        }
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
        std::process::exit(code as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_handles_flag_only_when_given() {
        assert_eq!(startup_flags(false), STARTF_USESHOWWINDOW);
        assert_eq!(startup_flags(true), STARTF_USESHOWWINDOW | STARTF_USESTDHANDLES);
    }
}
