//! A game's log: `<game id>.log` (split screen instances `<game id>-<n>.log`), rewritten at each
//! launch, the launcher's messages (still written where they went) and the payload's lines (tagged
//! with their executable) together. Batocera: in `/userdata/system/logs/openarcadeloader`;
//! elsewhere (Windows, Linux): in `logs` next to the launcher's executable.

use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;

/// The logs folder, created; `None` if it can't be.
pub fn dir() -> Option<PathBuf> {
    let dir = if cfg!(unix) && std::path::Path::new("/userdata/system").is_dir() {
        PathBuf::from("/userdata/system/logs/openarcadeloader")
    } else {
        std::env::current_exe().ok()?.parent()?.join("logs")
    };
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// The game's log, emptied, the launcher's standard error (and the programs it starts that
/// write there) copied into it; `None` without one.
pub fn start(game: &str) -> Option<PathBuf> {
    let path = dir()?.join(format!("{game}.log"));
    File::create(&path).ok()?;
    // appended to: the payload appends its lines too
    let file = std::fs::OpenOptions::new().append(true).open(&path).ok()?;
    if let Some((pipe, out)) = redirect() {
        std::thread::spawn(move || copy(pipe, out, file));
    }
    eprintln!("launcher: log {}", path.display());
    Some(path)
}

/// Every byte read from `pipe` written to `file` and to `out` (where standard error went).
fn copy(mut pipe: File, mut out: Option<File>, mut file: File) {
    let mut buf = [0u8; 4096];
    while let Ok(n) = pipe.read(&mut buf) {
        if n == 0 {
            break;
        }
        let _ = file.write_all(&buf[..n]);
        if let Some(out) = out.as_mut() {
            let _ = out.write_all(&buf[..n]);
        }
    }
}

/// Standard error replaced by a pipe: its read end, and a copy of the former standard error.
#[cfg(unix)]
fn redirect() -> Option<(File, Option<File>)> {
    use std::os::fd::FromRawFd;
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return None;
    }
    let original = unsafe { libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 3) };
    if unsafe { libc::dup2(fds[1], 2) } < 0 {
        return None;
    }
    unsafe { libc::close(fds[1]) };
    let out = (original >= 0).then(|| unsafe { File::from_raw_fd(original) });
    Some((unsafe { File::from_raw_fd(fds[0]) }, out))
}

#[cfg(windows)]
fn redirect() -> Option<(File, Option<File>)> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, SetStdHandle};
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let (mut read, mut write) = (std::ptr::null_mut(), std::ptr::null_mut());
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } == 0 {
        return None;
    }
    // the former standard error (the console, the GUI's pipe) duplicated: the copy closes alone
    let original = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    let mut copy = std::ptr::null_mut();
    let ok = !original.is_null()
        && original as isize != -1
        && unsafe { DuplicateHandle(GetCurrentProcess(), original, GetCurrentProcess(), &mut copy, 0, 0, DUPLICATE_SAME_ACCESS) } != 0;
    if unsafe { SetStdHandle(STD_ERROR_HANDLE, write) } == 0 {
        return None;
    }
    let out = ok.then(|| unsafe { File::from_raw_handle(copy) });
    Some((unsafe { File::from_raw_handle(read) }, out))
}
