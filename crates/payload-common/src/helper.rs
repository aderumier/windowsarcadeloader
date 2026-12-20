//! A game's helper programs (daemons and tools of its folder it starts beside it) run with the
//! payload, reduced to the cabinet's drives: under Wine a profile's `drives` are Wine drives
//! every process sees, on Windows they exist only in processes whose file calls the payload
//! redirects (and a system's own drive, Type X's D:, exists only through the payload on both).
//! Usagi Online's lobby and relay daemons read `d:/config/gameconf.txt`: started without the
//! payload on Windows they found no D:, came up as slaves and the game's network check never
//! ended.
//!
//! Every program of the game folder the game (or a helper) starts with `CreateProcessA` / `W`
//! is started suspended, this payload loaded before its entry point (`wal-inject`, as
//! `wal-loader` does for the game), `WAL_HELPER_PROCESS=1` and the game's executable
//! (`WAL_HELPER_GAME_EXE`) added to its environment; the caller gets the real process. Only
//! while the game has drive redirects (`drive::redirects_active`), for an executable of the
//! payload's bitness, not the loaders; `WAL_HELPERS=0` turns it off. [`spawn`] starts one itself
//! (Type X's `WAL_TYPEX_SERVERS`).
//!
//! In the helper, [`attach`] (first thing in every payload's DllMain) installs the log, crash
//! reports and the cabinet's drives, resolved from the game's folder: no connection to the
//! launcher (the game has it), no patches, no devices; the system's payload adds its own
//! default drive. Programs a system's own code starts with its payload (`wal-loader`: the Type X
//! switcher, ALLS children, RingEdge's card daemon) are not helpers.

use std::ffi::{CStr, c_char, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, PROCESS_INFORMATION, ResumeThread, STARTUPINFOW,
};

use crate::log;

const VAR: &str = "WAL_HELPER_PROCESS";
const GAME_EXE: &str = "WAL_HELPER_GAME_EXE";

/// Whether this process is a helper.
pub fn is_helper() -> bool {
    std::env::var(VAR).is_ok_and(|v| v.trim() == "1")
}

/// In a payload's DllMain, first: a helper gets its reduced payload ([`init`]) and `true` (the
/// system adds its default drive and returns); `false` in the game.
pub fn attach(name: &'static str) -> bool {
    if !is_helper() {
        return false;
    }
    init(name);
    true
}

/// The helper's payload: log, crash reports, the profile's cabinet drives (`WAL_DRIVES`), and
/// its own children as helpers too.
pub fn init(name: &'static str) {
    crate::start_helper(name);
    crate::drive::init_drives();
    hook_children();
}

/// The game's executable: this process's, or in a helper the game's that started it.
pub fn game_exe() -> Option<PathBuf> {
    if is_helper()
        && let Ok(exe) = std::env::var(GAME_EXE)
    {
        return Some(PathBuf::from(exe));
    }
    std::env::current_exe().ok()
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

/// The variables of an environment block (`base`: the caller's, ANSI unless `unicode`; null:
/// this process's) without the helper's, then the helper's, as a CreateProcessW block.
unsafe fn helper_environment(base: *const c_void, unicode: bool) -> Vec<u16> {
    let mut vars: Vec<Vec<u16>> = Vec::new();
    if base.is_null() {
        for (k, v) in std::env::vars_os() {
            let mut entry: Vec<u16> = k.encode_wide().collect();
            entry.push(u16::from(b'='));
            entry.extend(v.encode_wide());
            vars.push(entry);
        }
    } else if unicode {
        let mut p = base as *const u16;
        loop {
            let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
            if len == 0 {
                break;
            }
            vars.push(unsafe { std::slice::from_raw_parts(p, len) }.to_vec());
            p = unsafe { p.add(len + 1) };
        }
    } else {
        let mut p = base as *const c_char;
        loop {
            let s = unsafe { CStr::from_ptr(p) };
            let bytes = s.to_bytes();
            if bytes.is_empty() {
                break;
            }
            vars.push(ansi_to_wide(bytes));
            p = unsafe { p.add(bytes.len() + 1) };
        }
    }
    let name_is = |entry: &[u16], name: &str| {
        let key: String = String::from_utf16_lossy(entry).split('=').next().unwrap_or("").to_string();
        key.eq_ignore_ascii_case(name)
    };
    let mut block: Vec<u16> = Vec::new();
    for entry in vars.iter().filter(|e| !name_is(e, VAR) && !name_is(e, GAME_EXE)) {
        block.extend(entry);
        block.push(0);
    }
    block.extend(format!("{VAR}=1").encode_utf16());
    block.push(0);
    if let Some(exe) = game_exe() {
        block.extend(format!("{GAME_EXE}=").encode_utf16());
        block.extend(exe.as_os_str().encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

/// ANSI (the process code page) to UTF-16.
fn ansi_to_wide(bytes: &[u8]) -> Vec<u16> {
    use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
    let n = unsafe { MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), bytes.len() as i32, std::ptr::null_mut(), 0) };
    let mut wide = vec![0u16; n.max(0) as usize];
    unsafe { MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), bytes.len() as i32, wide.as_mut_ptr(), n) };
    wide
}

/// Whether `path` is a PE executable of this process's bitness.
fn same_bitness(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut dos = [0u8; 64];
    if f.read_exact(&mut dos).is_err() || &dos[..2] != b"MZ" {
        return false;
    }
    let pe = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]) as u64;
    let mut head = [0u8; 6];
    if f.seek(SeekFrom::Start(pe)).is_err() || f.read_exact(&mut head).is_err() || &head[..4] != b"PE\0\0" {
        return false;
    }
    let machine = u16::from_le_bytes([head[4], head[5]]);
    machine == if cfg!(target_pointer_width = "64") { 0x8664 } else { 0x14C }
}

/// The program a CreateProcess call starts, when it is an executable of the game's folder that
/// may be a helper.
fn helper_program(app: Option<&str>, cmdline: Option<&str>, cwd: Option<&str>) -> Option<PathBuf> {
    let first = match app.filter(|a| !a.trim().is_empty()) {
        Some(a) => a.trim().to_string(),
        None => {
            let c = cmdline?.trim_start();
            match c.strip_prefix('"') {
                Some(q) => q.split('"').next()?.to_string(),
                None => c.split([' ', '\t']).next()?.to_string(),
            }
        }
    };
    let mut path = PathBuf::from(first.replace('/', "\\"));
    if path.extension().is_none() {
        path.set_extension("exe");
    }
    let game_dir = game_exe()?.parent()?.to_path_buf();
    if path.is_relative() {
        let base = cwd.map(PathBuf::from).or_else(|| std::env::current_dir().ok())?;
        let in_base = base.join(&path);
        path = if in_base.is_file() { in_base } else { game_dir.join(&path) };
    }
    let path = std::path::absolute(&path).ok()?;
    let lower = |p: &Path| p.to_string_lossy().to_ascii_lowercase();
    let dir = lower(&std::path::absolute(&game_dir).ok()?);
    let name = lower(Path::new(path.file_name()?));
    if !lower(&path).starts_with(&format!("{}\\", dir.trim_end_matches('\\'))) || name.starts_with("wal-loader") || name.starts_with("wal-avs-boot") {
        return None;
    }
    (path.is_file() && same_bitness(&path)).then_some(path)
}

/// Loads this payload into the suspended `pi` and resumes it unless the caller asked for it
/// suspended.
unsafe fn inject_and_resume(pi: &PROCESS_INFORMATION, program: &Path, payload: &Path, resume: bool) {
    match unsafe { wal_inject::inject(pi.hProcess, pi.hThread, &payload.display().to_string()) } {
        Ok(_) => log!("helper: {} started with the payload", program.display()),
        Err(e) => log!("helper: {} started without the payload ({e})", program.display()),
    }
    if resume {
        unsafe { ResumeThread(pi.hThread) };
    }
}

static ORIG_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_W: AtomicUsize = AtomicUsize::new(0);

type CreateA = unsafe extern "system" fn(*const c_char, *mut c_char, *const c_void, *const c_void, i32, u32, *const c_void, *const c_char, *const c_void, *mut PROCESS_INFORMATION) -> i32;
type CreateW = unsafe extern "system" fn(*const u16, *mut u16, *const c_void, *const c_void, i32, u32, *const c_void, *const u16, *const c_void, *mut PROCESS_INFORMATION) -> i32;

/// The game's (or helper's) programs of its folder started as helpers.
pub fn hook_children() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if std::env::var("WAL_HELPERS").is_ok_and(|v| v.trim() == "0") {
            return;
        }
        crate::late_hooks::hook("kernel32.dll", "CreateProcessA", create_a as *const () as usize, &ORIG_A);
        crate::late_hooks::hook("kernel32.dll", "CreateProcessW", create_w as *const () as usize, &ORIG_W);
    });
}

/// The helper program and payload for a call, when it becomes a helper.
fn helper_for(app: Option<String>, cmd: Option<String>, cwd: Option<String>) -> Option<(PathBuf, PathBuf)> {
    if !crate::drive::redirects_active() {
        return None;
    }
    let program = helper_program(app.as_deref(), cmd.as_deref(), cwd.as_deref())?;
    let payload = payload_path()?;
    if loads_payload_itself(&program, &payload) {
        static LOGGED: std::sync::Once = std::sync::Once::new();
        LOGGED.call_once(|| log!("helper: {} loads the payload itself (its {}): started as the game", program.display(), payload.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned())));
        return None;
    }
    Some((program, payload))
}

/// Whether `program` loads this payload itself: the payload is in the place of a DLL the game
/// imports (`payload_install`, a name other than `wal_*`) and a copy of that name is beside
/// `program` (Namco ES3: the HASP library, imported by the cabinet launcher RSLauncher.exe and by
/// the game it starts). Such a program gets the full payload, not a helper's: Time Crisis 5
/// started as a helper had no I/O board ("01-01 I/O PCB ERROR"), both copies taking the
/// helper's environment.
fn loads_payload_itself(program: &Path, payload: &Path) -> bool {
    let Some(name) = payload.file_name() else { return false };
    replaced_import(&name.to_string_lossy()) && program.parent().is_some_and(|dir| dir.join(name).is_file())
}

/// A payload file name that stands for a game DLL (not the loaders' own `wal_*` / `wal-*`).
fn replaced_import(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".dll") && !lower.starts_with("wal_") && !lower.starts_with("wal-")
}

/// Native Windows: a program started from a cabinet folder the payload redirects
/// (`C:\\Gvr\\Games\\HP2\\NFSHP2\\NFSHP2.exe`, in `C:\\Gvr\\...`: Need for Speed's race, which
/// its frontend starts itself) through the redirect: its program, its command line's program
/// and drive path arguments (UltraPin's `VPinball.exe -play C:\\UPin\\...\\afm.upn`: its table
/// opened by a call the file redirect does not see, "Error loading"), and its folder. Wine has
/// these folders on its drives. `None`: nothing to change.
fn redirected_start(app: Option<&str>, cmd: Option<&str>, cwd: Option<&str>) -> Option<(Option<String>, Option<String>, Option<String>)> {
    if crate::registry::under_wine() || !crate::drive::redirects_active() {
        return None;
    }
    redirected_start_with(app, cmd, cwd, &|p: &str| {
        let to = crate::drive::redirected(&p.replace('/', "\\"));
        // (the redirected folders exist only through the redirect on Windows; a check of the
        // path itself would go through it too)
        (!to.eq_ignore_ascii_case(&p.replace('/', "\\"))).then_some(to)
    })
}

/// The arguments `rest` with their drive paths (`X:\\...`, `X:/...`, quoted or not) the redirect
/// changes rewritten; `None`: none changed. Separators between arguments kept.
fn redirected_args(rest: &str, redirect: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let mut out = String::new();
    let mut changed = false;
    let mut chars = rest.char_indices().peekable();
    while let Some(&(start, ch)) = chars.peek() {
        if ch == ' ' || ch == '\t' {
            out.push(ch);
            chars.next();
            continue;
        }
        // one argument: to the next blank outside quotes
        let mut end = rest.len();
        let mut quoted = false;
        for (i, c) in chars.by_ref() {
            if c == '"' {
                quoted = !quoted;
            } else if (c == ' ' || c == '\t') && !quoted {
                end = i;
                out_push_arg(&mut out, &rest[start..end], redirect, &mut changed);
                out.push(c);
                break;
            }
        }
        if end == rest.len() {
            out_push_arg(&mut out, &rest[start..], redirect, &mut changed);
        }
    }
    changed.then_some(out)
}

fn out_push_arg(out: &mut String, arg: &str, redirect: &dyn Fn(&str) -> Option<String>, changed: &mut bool) {
    let bare = arg.trim_matches('"');
    let b = bare.as_bytes();
    let drive_path = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/');
    match drive_path.then(|| redirect(bare)).flatten() {
        Some(to) => {
            *changed = true;
            if arg.starts_with('"') || to.contains(' ') {
                out.push_str(&format!("\"{to}\""));
            } else {
                out.push_str(&to);
            }
        }
        None => out.push_str(arg),
    }
}

fn redirected_start_with(
    app: Option<&str>, cmd: Option<&str>, cwd: Option<&str>, redirect: &dyn Fn(&str) -> Option<String>,
) -> Option<(Option<String>, Option<String>, Option<String>)> {
    let new_app = app.filter(|a| !a.trim().is_empty()).and_then(|a| redirect(a.trim()));
    let new_cmd = cmd.and_then(|c| {
        let c = c.trim_start();
        let (program, rest) = match c.strip_prefix('"') {
            Some(q) => q.split_once('"').unwrap_or((q, "")),
            None => c.split_once([' ', '\t']).map_or((c, ""), |(p, r)| (p, r)),
        };
        let to = redirect(program);
        let args = redirected_args(rest.trim_start(), redirect);
        if to.is_none() && args.is_none() {
            return None;
        }
        let program = to.map_or_else(|| if c.starts_with('"') { format!("\"{program}\"") } else { program.to_string() }, |to| format!("\"{to}\""));
        let rest = args.unwrap_or_else(|| rest.trim_start().to_string());
        Some(if rest.is_empty() { program } else { format!("{program} {rest}") })
    });
    let new_cwd = cwd.filter(|d| !d.trim().is_empty()).and_then(|d| redirect(d.trim()));
    if new_app.is_none() && new_cmd.is_none() && new_cwd.is_none() {
        return None;
    }
    Some((new_app.or(app.map(str::to_string)), new_cmd.or(cmd.map(str::to_string)), new_cwd.or(cwd.map(str::to_string))))
}

/// A program the game started (not as a helper): logged, with the error when it did not start.
fn log_start(app: Option<String>, cmd: Option<String>, cwd: Option<String>, ok: i32) {
    let error = unsafe { GetLastError() };
    // once per program and result (a frontend retrying a failed start in a loop)
    static SEEN: std::sync::Mutex<Vec<(String, bool)>> = std::sync::Mutex::new(Vec::new());
    let key = (format!("{app:?} {cmd:?} {cwd:?}"), ok != 0);
    {
        let mut seen = SEEN.lock().unwrap();
        if seen.contains(&key) {
            unsafe { windows_sys::Win32::Foundation::SetLastError(error) };
            return;
        }
        seen.push(key);
    }
    if ok == 0 {
        log!("process: {app:?} {cmd:?} in {cwd:?} not started (error {error})");
    } else {
        log!("process: {app:?} {cmd:?} in {cwd:?} started");
    }
    unsafe { windows_sys::Win32::Foundation::SetLastError(error) };
}

unsafe extern "system" fn create_a(
    app: *const c_char, cmd: *mut c_char, pa: *const c_void, ta: *const c_void, inherit: i32, flags: u32, env: *const c_void, cwd: *const c_char,
    si: *const c_void, pi: *mut PROCESS_INFORMATION,
) -> i32 {
    let orig: CreateA = unsafe { std::mem::transmute(ORIG_A.load(Ordering::Relaxed)) };
    let text = |p: *const c_char| (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned());
    if let Some((a, c, d)) = redirected_start(text(app).as_deref(), text(cmd).as_deref(), text(cwd).as_deref()) {
        log!("helper: {:?} {:?} in {:?} started through the redirect: {a:?} {c:?} in {d:?}", text(app), text(cmd), text(cwd));
        let z = |s: Option<String>| s.map(|s| std::ffi::CString::new(s).unwrap_or_default().into_bytes_with_nul());
        let (a, mut c, d) = (z(a), z(c), z(d));
        let ptr = |v: &Option<Vec<u8>>| v.as_ref().map_or(std::ptr::null(), |v| v.as_ptr().cast());
        let cmd = c.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr().cast());
        return unsafe { create_a(ptr(&a), cmd, pa, ta, inherit, flags, env, ptr(&d), si, pi) };
    }
    let Some((program, payload)) = helper_for(text(app), text(cmd), text(cwd)) else {
        let ok = unsafe { orig(app, cmd, pa, ta, inherit, flags, env, cwd, si, pi) };
        log_start(text(app), text(cmd), text(cwd), ok);
        return ok;
    };
    let block = unsafe { helper_environment(env, flags & CREATE_UNICODE_ENVIRONMENT != 0) };
    let ok = unsafe { orig(app, cmd, pa, ta, inherit, flags | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT, block.as_ptr().cast(), cwd, si, pi) };
    if ok != 0 && !pi.is_null() {
        let error = unsafe { GetLastError() };
        unsafe { inject_and_resume(&*pi, &program, &payload, flags & CREATE_SUSPENDED == 0) };
        unsafe { windows_sys::Win32::Foundation::SetLastError(error) };
    }
    ok
}

unsafe extern "system" fn create_w(
    app: *const u16, cmd: *mut u16, pa: *const c_void, ta: *const c_void, inherit: i32, flags: u32, env: *const c_void, cwd: *const u16,
    si: *const c_void, pi: *mut PROCESS_INFORMATION,
) -> i32 {
    let orig: CreateW = unsafe { std::mem::transmute(ORIG_W.load(Ordering::Relaxed)) };
    let text = |p: *const u16| {
        (!p.is_null()).then(|| {
            let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
        })
    };
    if let Some((a, c, d)) = redirected_start(text(app).as_deref(), text(cmd).as_deref(), text(cwd).as_deref()) {
        log!("helper: {:?} {:?} in {:?} started through the redirect: {a:?} {c:?} in {d:?}", text(app), text(cmd), text(cwd));
        let z = |s: Option<String>| s.map(|s| s.encode_utf16().chain([0]).collect::<Vec<u16>>());
        let (a, mut c, d) = (z(a), z(c), z(d));
        let ptr = |v: &Option<Vec<u16>>| v.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        let cmd = c.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr());
        return unsafe { create_w(ptr(&a), cmd, pa, ta, inherit, flags, env, ptr(&d), si, pi) };
    }
    let Some((program, payload)) = helper_for(text(app), text(cmd), text(cwd)) else {
        let ok = unsafe { orig(app, cmd, pa, ta, inherit, flags, env, cwd, si, pi) };
        log_start(text(app), text(cmd), text(cwd), ok);
        return ok;
    };
    let block = unsafe { helper_environment(env, flags & CREATE_UNICODE_ENVIRONMENT != 0) };
    let ok = unsafe { orig(app, cmd, pa, ta, inherit, flags | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT, block.as_ptr().cast(), cwd, si, pi) };
    if ok != 0 && !pi.is_null() {
        let error = unsafe { GetLastError() };
        unsafe { inject_and_resume(&*pi, &program, &payload, flags & CREATE_SUSPENDED == 0) };
        unsafe { windows_sys::Win32::Foundation::SetLastError(error) };
    }
    ok
}

/// Starts `program` (a path relative to `dir`, the game's folder) with `args` in its own folder,
/// without a window, as a helper with this payload (without it: not of the payload's bitness);
/// it ends with the game. `false`: not started.
pub fn spawn(dir: &Path, program: &str, args: &str) -> bool {
    let path = dir.join(program.replace('/', "\\"));
    let Some(cwd) = path.parent() else { return false };
    let payload = payload_path().filter(|_| same_bitness(&path));
    let mut line: Vec<u16> = std::ffi::OsStr::new(&format!("\"{}\" {}", path.display(), args.trim())).encode_wide().chain([0]).collect();
    let cwd: Vec<u16> = cwd.as_os_str().encode_wide().chain([0]).collect();
    let env = unsafe { helper_environment(std::ptr::null(), true) };
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let flags = CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED;
        // the original function: not this payload's hook
        let create: CreateW = match ORIG_W.load(Ordering::Relaxed) {
            0 => std::mem::transmute::<usize, CreateW>(CreateProcessW as *const () as usize),
            f => std::mem::transmute::<usize, CreateW>(f),
        };
        if create(std::ptr::null(), line.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 0, flags, env.as_ptr().cast(), cwd.as_ptr(), (&si as *const STARTUPINFOW).cast(), &mut pi) == 0 {
            log!("helper: cannot start {program} (error {})", GetLastError());
            return false;
        }
        // the job handle stays open until the game exits: the helper dies with it
        let job: HANDLE = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), std::mem::size_of_val(&limits) as u32);
        AssignProcessToJobObject(job, pi.hProcess);
        match payload {
            Some(payload) => inject_and_resume(&pi, &path, &payload, true),
            None => {
                log!("helper: {program} without the payload (other bitness)");
                ResumeThread(pi.hThread);
            }
        }
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::replaced_import;

    #[test]
    fn payload_in_a_game_dll_place() {
        assert!(replaced_import("hasp_windows_x64_105293.dll"));
        assert!(replaced_import("BngRw.DLL"));
        assert!(!replaced_import("wal_namcoes3.dll"));
        assert!(!replaced_import("WAL-avs-boot.dll"));
        assert!(!replaced_import("game.exe"));
    }
}

#[cfg(test)]
mod start_tests {
    use super::redirected_start_with;

    #[test]
    fn program_started_through_the_redirect() {
        let redirect = |p: &str| {
            let p = p.replace('/', "\\");
            p.to_ascii_lowercase().starts_with("c:\\gvr").then(|| format!("\\\\mount\\z\\GVR{}", &p[6..]))
        };
        let (a, c, d) = redirected_start_with(
            None,
            Some("C:\\Gvr\\Games\\HP2\\NFSHP2\\NFSHP2.exe -nofrontend -track 3"),
            Some("C:\\Gvr\\Games\\HP2\\NFSHP2"),
            &redirect,
        )
        .unwrap();
        assert_eq!(a, None);
        assert_eq!(c.unwrap(), "\"\\\\mount\\z\\GVR\\Games\\HP2\\NFSHP2\\NFSHP2.exe\" -nofrontend -track 3");
        assert_eq!(d.unwrap(), "\\\\mount\\z\\GVR\\Games\\HP2\\NFSHP2");
        let (a, c, _) = redirected_start_with(Some("c:/gvr/x.exe"), Some("\"c:/gvr/x.exe\""), None, &redirect).unwrap();
        assert_eq!(a.unwrap(), "\\\\mount\\z\\GVR\\x.exe");
        assert_eq!(c.unwrap(), "\"\\\\mount\\z\\GVR\\x.exe\"");
        assert!(redirected_start_with(Some("C:\\Windows\\notepad.exe"), Some("notepad.exe a"), Some("C:\\Windows"), &redirect).is_none());
        // drive path arguments (UltraPin's table), the program elsewhere
        let (_, c, _) = redirected_start_with(
            None,
            Some("\"Z:\\exe\\wal-loader.exe\" \"Z:\\x.dll\" -minimized -play C:\\Gvr\\tables/afm.upn  \"c:\\gvr\\a b\" -n 1"),
            None,
            &redirect,
        )
        .unwrap();
        assert_eq!(
            c.unwrap(),
            "\"Z:\\exe\\wal-loader.exe\" \"Z:\\x.dll\" -minimized -play \\\\mount\\z\\GVR\\tables\\afm.upn  \"\\\\mount\\z\\GVR\\a b\" -n 1"
        );
        assert!(redirected_start_with(None, Some("game.exe -path records\\cabinet -file C:\\Windows\\x"), None, &redirect).is_none());
    }
}
