//! A game's helper programs (daemons the cabinet starts beside the game) run with the payload,
//! reduced to the cabinet's drives: under Wine a profile's `drives` are Wine drives every
//! process sees, on Windows they exist only in processes whose file calls the payload
//! redirects. Usagi Online's lobby and relay daemons read `d:/config/gameconf.txt`: started
//! without the payload on Windows they found no D:, came up as slaves and the game's network
//! check never ended.
//!
//! [`spawn`] starts a program of the game folder through `wal-loader` with this payload, in a job
//! that ends it with the game, `WAL_HELPER_PROCESS=1` in its environment only (and the game's
//! executable, `WAL_HELPER_GAME_EXE`: its drive folders are the game folder's). In the helper,
//! [`is_helper`] is true and [`init`] installs the log, crash reports and the profile's drives:
//! no connection to the launcher (the game has it), no patches, no devices; the system's
//! payload adds its own default drive (Type X's D:).

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW,
};

use crate::log;

const VAR: &str = "WAL_HELPER_PROCESS";

/// Whether this process is a helper started by [`spawn`].
pub fn is_helper() -> bool {
    std::env::var(VAR).is_ok_and(|v| v.trim() == "1")
}

/// The helper's payload: log, crash reports and the profile's cabinet drives (`WAL_DRIVES`).
pub fn init(name: &'static str) {
    crate::start_helper(name);
    crate::drive::init_drives();
}

/// This payload's DLL (payload-common is linked into it).
fn payload_path() -> Option<PathBuf> {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW,
    };
    let mut module = std::ptr::null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    if unsafe { GetModuleHandleExW(flags, payload_path as *const () as *const u16, &mut module) } == 0 {
        return None;
    }
    let mut buf = [0u16; 1024];
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

/// This process's environment with `WAL_HELPER_PROCESS=1`, as a CreateProcessW block.
fn helper_environment() -> Vec<u16> {
    let mut block: Vec<u16> = Vec::new();
    for (k, v) in std::env::vars_os() {
        if k.to_string_lossy().eq_ignore_ascii_case(VAR) || k.to_string_lossy().eq_ignore_ascii_case("WAL_HELPER_GAME_EXE") {
            continue;
        }
        block.extend(k.encode_wide());
        block.push(u16::from(b'='));
        block.extend(v.encode_wide());
        block.push(0);
    }
    block.extend(format!("{VAR}=1").encode_utf16());
    block.push(0);
    // the game's executable: the helper's cabinet folders are the game folder's (`drive`)
    if let Ok(exe) = std::env::current_exe() {
        block.extend("WAL_HELPER_GAME_EXE=".encode_utf16());
        block.extend(exe.as_os_str().encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

/// Starts `program` (a path relative to `dir`, the game's folder) with `args` in its own folder,
/// without a window, with this payload as a helper; it ends with the game. Without `wal-loader`
/// in `dir` (or the payload's path) it starts without the payload. `false`: not started.
pub fn spawn(dir: &Path, program: &str, args: &str) -> bool {
    let path = dir.join(program.replace('/', "\\"));
    let Some(cwd) = path.parent() else { return false };
    let loader = dir.join("wal-loader.exe");
    let line = match payload_path().filter(|_| loader.is_file()) {
        Some(payload) => format!("\"{}\" \"{}\" \"{}\" {}", loader.display(), payload.display(), path.display(), args.trim()),
        None => {
            log!("helper: no wal-loader: {program} without the payload");
            format!("\"{}\" {}", path.display(), args.trim())
        }
    };
    let mut line: Vec<u16> = std::ffi::OsStr::new(&line).encode_wide().chain([0]).collect();
    let cwd: Vec<u16> = cwd.as_os_str().encode_wide().chain([0]).collect();
    let env = helper_environment();
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let flags = CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT;
        if CreateProcessW(std::ptr::null(), line.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 0, flags, env.as_ptr().cast(), cwd.as_ptr(), &si, &mut pi) == 0 {
            log!("helper: cannot start {program} (error {})", windows_sys::Win32::Foundation::GetLastError());
            return false;
        }
        // the job handle stays open until the game exits: the helper (and its loader) die with it
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), std::mem::size_of_val(&limits) as u32);
        AssignProcessToJobObject(job, pi.hProcess);
        windows_sys::Win32::Foundation::CloseHandle(pi.hThread);
        windows_sys::Win32::Foundation::CloseHandle(pi.hProcess);
    }
    true
}
