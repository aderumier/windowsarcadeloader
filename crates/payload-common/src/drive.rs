//! Redirects the game's `D:\` accesses (arcade cabinets keep their data on drive D:) to a
//! folder of the game directory, so the Wine prefix needs no D: drive. Other letters work the
//! same ([`init_letter`]: Global VR games run from a `subst W: .` drive).
//!
//! The folder is given by a system-specific environment variable (e.g. `WAL_NESICA_DDRIVE`),
//! relative to the game directory (`.`: the game directory itself) or absolute (Windows path),
//! with a system default (`WindowsLoader`).
//!
//! Done with IAT hooks on the game executable and on the
//! C runtime DLLs it has loaded: games doing `fopen("D:/...")` go through the CRT's own
//! kernel32 imports (Chaos Code crashed on `fseek` of a NULL `FILE` otherwise).
//! `WAL_DRIVE_LATE_DLLS=1` (the default on native Windows, [`late_dlls`]): the DLLs of the game's directory it loads later too
//! (`late_hooks`): Half-Life 2: Survivor's `bin\launcher.dll` reads `D:\config.bin` with its
//! own C runtime.


#![allow(non_snake_case)]

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::paths::{Redirected, rewrite_drive, rewrite_folder};
use crate::{iat, log};
use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameA, GetModuleFileNameW, GetModuleHandleA};

/// C runtimes whose file functions are redirected too, when loaded with the game.
const CRT_MODULES: [&str; 9] = [
    "msvcrt.dll", "msvcr70.dll", "msvcr71.dll", "msvcr80.dll", "msvcr90.dll", "msvcr100.dll",
    "msvcr110.dll", "msvcr120.dll", "ucrtbase.dll",
];

struct Target {
    ansi: Vec<u8>,
    wide: Vec<u16>,
}

static TARGET: OnceLock<Target> = OnceLock::new();
struct Config {
    letter: u8,
    var: String,
    default: String,
}

static CONFIG: OnceLock<Config> = OnceLock::new();

/// The redirected drive of [`init_letter`] (none with [`init_drives`] alone).
fn letter() -> Option<u8> {
    CONFIG.get().map(|c| c.letter)
}

fn target() -> &'static Target {
    TARGET.get_or_init(|| {
        let (var, default) = CONFIG.get().map_or(("WAL_DDRIVE", "WindowsLoader"), |c| (&c.var, &c.default));
        let folder = std::env::var(var).unwrap_or_else(|_| default.to_string());
        let absolute = folder.contains(':') || folder.starts_with('\\');
        let (mut ansi, mut wide) = game_exe_path();
        if absolute {
            ansi.clear();
            wide.clear();
        } else {
            // the directory, with its trailing separator unless it is the target itself
            let keep = if folder == "." { 0 } else { 1 };
            ansi.truncate(ansi.iter().rposition(|c| *c == b'\\').map_or(0, |i| i + keep));
            wide.truncate(wide.iter().rposition(|c| *c == b'\\' as u16).map_or(0, |i| i + keep));
        }
        if folder != "." {
            ansi.extend_from_slice(folder.as_bytes());
            wide.extend(folder.encode_utf16());
        }
        log!("drive: {}:\\ redirected to {}", letter().unwrap_or(b'D') as char, String::from_utf16_lossy(&wide));
        Target { ansi, wide }
    })
}

/// The game's executable path (ANSI, wide): this process's, or in a helper the game's that
/// started it (`WAL_HELPER_GAME_EXE`, [`crate::helper::spawn`]): the cabinet's folders are the
/// game folder's (Usagi Online's daemons in bin\ read D:, the game's WindowsLoader).
fn game_exe_path() -> (Vec<u8>, Vec<u16>) {
    if crate::helper::is_helper()
        && let Ok(exe) = std::env::var("WAL_HELPER_GAME_EXE")
    {
        let wide: Vec<u16> = exe.encode_utf16().collect();
        let ansi = unsafe {
            use windows_sys::Win32::Globalization::{CP_ACP, WideCharToMultiByte};
            let n = WideCharToMultiByte(CP_ACP, 0, wide.as_ptr(), wide.len() as i32, std::ptr::null_mut(), 0, std::ptr::null(), std::ptr::null_mut());
            let mut ansi = vec![0u8; n.max(0) as usize];
            WideCharToMultiByte(CP_ACP, 0, wide.as_ptr(), wide.len() as i32, ansi.as_mut_ptr(), n, std::ptr::null(), std::ptr::null_mut());
            ansi
        };
        return (ansi, wide);
    }
    let mut ansi = vec![0u8; 1024];
    let mut wide = vec![0u16; 1024];
    unsafe {
        let n = GetModuleFileNameA(std::ptr::null_mut(), ansi.as_mut_ptr(), ansi.len() as u32) as usize;
        ansi.truncate(n);
        let n = GetModuleFileNameW(std::ptr::null_mut(), wide.as_mut_ptr(), wide.len() as u32) as usize;
        wide.truncate(n);
    }
    (ansi, wide)
}

/// Whether the game has drive redirects (a system drive, the profile's cabinet drives or
/// folders, the game drive, file replacements): its helper programs need them too
/// ([`crate::helper`]).
pub fn redirects_active() -> bool {
    letter().is_some() || !mapped().is_empty() || !dirs().is_empty() || game_drive().is_some() || std::env::var("WAL_FILE_REDIRECT").is_ok() || !empty_prefixes().is_empty()
}

/// Creates the data folder.
fn prepare_data_dir() {
    let dir = data_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log!("drive: cannot create {dir}: {e}");
    }
}

/// Windows path of the folder holding the redirected drive's data.
pub fn data_dir() -> String {
    String::from_utf16_lossy(&target().wide)
}

/// A folder of the drive's root that is the target folder itself (`D:\\jd6\\...` on a cabinet
/// whose game is `D:\\jd6`): [`skip_folder`].
static SKIP: OnceLock<String> = OnceLock::new();

/// Paths in `folder` of the redirected drive's root land in the target folder itself, the
/// folder name dropped (the dump is that folder's content).
pub fn skip_folder(folder: &str) {
    let _ = SKIP.set(folder.to_ascii_lowercase());
}

/// `path` (a redirected one, `target` its first `target_len` elements) without the skipped
/// folder after the target.
fn skip<T: Copy + Into<u32>>(mut r: Redirected<T>, target_len: usize) -> Redirected<T> {
    let Some(folder) = SKIP.get() else { return r };
    if let Some(v) = r.replaced.as_mut() {
        let n = folder.len();
        let rest = v.get(target_len + 1..target_len + 1 + n);
        let sep = v.get(target_len + 1 + n).map(|c| (*c).into());
        let matches = rest.is_some_and(|r| r.iter().zip(folder.bytes()).all(|(c, f)| {
            let c: u32 = (*c).into();
            c < 128 && (c as u8).to_ascii_lowercase() == f
        }));
        if matches && matches!(sep, Some(0x5c | 0x2f)) {
            v.drain(target_len + 1..target_len + 2 + n);
        }
    }
    r
}

fn ansi(p: *const u8) -> Redirected<u8> {
    if let Some(letter) = letter() {
        let r = skip(unsafe { rewrite_drive(p, letter, &target().ansi) }, target().ansi.len());
        if r.is_replaced() {
            return r;
        }
    }
    if let Some(g) = game_drive() {
        let r = unsafe { rewrite_drive(p, g.letter, &g.ansi) };
        if r.is_replaced() {
            return r;
        }
    }
    for d in mapped() {
        let r = unsafe { rewrite_drive(p, d.letter, &d.ansi) };
        if r.is_replaced() {
            return r;
        }
    }
    for d in dirs() {
        let r = unsafe { rewrite_folder(p, &d.prefix, &d.ansi) };
        if r.is_replaced() {
            return r;
        }
    }
    if let Some(r) = run_fallback_ansi(p) {
        return r;
    }
    Redirected { original: p, replaced: None }
}

/// `path` as the drive and folder redirects give it (itself without one), for a call the hooks do
/// not see (`LoadLibraryW` of a control in a `c_folders` folder: Beach Head 2000's
/// `C:\Orion\ShellControl.ocx` on Windows).
pub fn redirected(path: &str) -> String {
    let w: Vec<u16> = path.encode_utf16().chain([0]).collect();
    match wide(w.as_ptr()).replaced {
        Some(r) => String::from_utf16_lossy(&r[..r.iter().position(|&c| c == 0).unwrap_or(r.len())]),
        None => path.to_string(),
    }
}

fn wide(p: *const u16) -> Redirected<u16> {
    if let Some(letter) = letter() {
        let r = skip(unsafe { rewrite_drive(p, letter, &target().wide) }, target().wide.len());
        if r.is_replaced() {
            return r;
        }
    }
    if let Some(g) = game_drive() {
        let r = unsafe { rewrite_drive(p, g.letter, &g.wide) };
        if r.is_replaced() {
            return r;
        }
    }
    for d in mapped() {
        let r = unsafe { rewrite_drive(p, d.letter, &d.wide) };
        if r.is_replaced() {
            return r;
        }
    }
    for d in dirs() {
        let r = unsafe { rewrite_folder(p, &d.prefix, &d.wide) };
        if r.is_replaced() {
            return r;
        }
    }
    if let Some(r) = run_fallback_wide(p) {
        return r;
    }
    Redirected { original: p, replaced: None }
}

/// A drive of the launcher's `WAL_DRIVES` (the profile's cabinet drives): its folder.
struct MappedDrive {
    letter: u8,
    ansi: Vec<u8>,
    wide: Vec<u16>,
}

/// `WAL_DRIVES=<letter>=<Windows path>|...`: the profile's cabinet drives (E:, Y:...),
/// redirected to their folders whatever Wine's drive letters are (its mount manager gives a
/// letter to each disk it finds and replaces the launcher's link of that letter: a USB disk
/// took E:, Initial D ARCADE STAGE Zero's AMFS drive, amdaemon error 4105).
fn mapped() -> &'static [MappedDrive] {
    static DRIVES: OnceLock<Vec<MappedDrive>> = OnceLock::new();
    DRIVES.get_or_init(|| {
        let Ok(spec) = std::env::var(wal_protocol::env::DRIVES) else { return Vec::new() };
        spec.split('|')
            .filter_map(|entry| {
                let (letter, path) = entry.split_once('=')?;
                let letter = letter.trim().bytes().next()?.to_ascii_uppercase();
                if !letter.is_ascii_uppercase() || path.is_empty() {
                    return None;
                }
                let path = path.trim_end_matches('\\');
                log!("drive: {}:\\ redirected to {path}", letter as char);
                Some(MappedDrive { letter, ansi: ansi_path(path), wide: path.encode_utf16().collect() })
            })
            .collect()
    })
}

/// A folder of the launcher's `WAL_DIRS` (the profile's `c_folders` on native Windows): the
/// folder (lower case, `\\` separators) and its run directory folder.
struct MappedDir {
    prefix: Vec<u16>,
    ansi: Vec<u8>,
    wide: Vec<u16>,
}

/// `WAL_DIRS=<Windows folder>=<Windows path>|...`: folders a game reaches by absolute paths
/// (`C:\\Gvr`), redirected to the run directory (Wine has them as links of its prefix's drive C:;
/// a real Windows drive C: cannot hold them).
fn dirs() -> &'static [MappedDir] {
    static DIRS: OnceLock<Vec<MappedDir>> = OnceLock::new();
    DIRS.get_or_init(|| {
        let Ok(spec) = std::env::var(wal_protocol::env::DIRS) else { return Vec::new() };
        spec.split('|')
            .filter_map(|entry| {
                // the folder holds no '=', its target may (a path with one)
                let (folder, path) = entry.split_once('=')?;
                let folder = folder.trim().replace('/', "\\");
                let folder = folder.trim_end_matches('\\');
                let path = path.trim_end_matches('\\');
                if folder.len() < 3 || path.is_empty() {
                    return None;
                }
                log!("drive: {folder} redirected to {path}");
                let prefix = folder.encode_utf16().map(|c| if (0x41..=0x5A).contains(&c) { c + 0x20 } else { c }).collect();
                Some(MappedDir { prefix, ansi: ansi_path(path), wide: path.encode_utf16().collect() })
            })
            .collect()
    })
}

/// Native Windows: the Sega cabinets' user folder on their Y: drive, `Y:\AppUser`, as `WAL_DIRS`
/// folders (called before the payload's start, which reads them). ALL.Net's billing library
/// makes `C:\Documents and Settings\AppUser\temp\` for its `cacert.pem` and
/// `play_history.csv`, some amLib builds use `C:/Users/AppUser/`. Windows 10/11's
/// `C:\Documents and Settings` is a locked link to `C:\Users`, where a user makes no folder: the
/// billing's initialization failed (`ALPB_EX_STATE_MANAGER::Initialize`, error 0800: Initial D
/// ARCADE STAGE Zero, Mario & Sonic at Rio 2016). Wine makes them in its prefix.
pub fn app_user_on_y() {
    if crate::registry::under_wine() {
        return;
    }
    let Some((target, entries)) = app_user_dirs(&std::env::var(wal_protocol::env::DRIVES).unwrap_or_default()) else { return };
    let _ = std::fs::create_dir_all(&target);
    let dirs = match std::env::var(wal_protocol::env::DIRS) {
        Ok(d) if !d.is_empty() => format!("{d}|{entries}"),
        _ => entries,
    };
    // SAFETY: the payload's start, before the game's threads
    unsafe { std::env::set_var(wal_protocol::env::DIRS, dirs) };
}

/// `<Y: drive's folder>\AppUser` from the launcher's `WAL_DRIVES` (`Y=<folder>|...`) and the
/// `WAL_DIRS` entries of the cabinet's user folders on it.
fn app_user_dirs(drives: &str) -> Option<(String, String)> {
    let y = drives.split('|').find_map(|entry| {
        let (letter, path) = entry.split_once('=')?;
        (letter.trim().eq_ignore_ascii_case("y") && !path.is_empty()).then(|| path.trim_end_matches('\\').to_string())
    })?;
    let target = format!("{y}\\AppUser");
    let entries = ["C:\\Documents and Settings\\AppUser", "C:\\Users\\AppUser"].map(|f| format!("{f}={target}")).join("|");
    Some((target, entries))
}

/// A file of the launcher's `WAL_RUN_FALLBACK`: the run directory's path (full, lower case,
/// `\\` separators) and the dump's file.
#[derive(Clone)]
struct RunFile {
    run: Vec<u16>,
    ansi: Vec<u8>,
    wide: Vec<u16>,
}

/// `WAL_RUN_FALLBACK=<run directory file>=<dump file>|...`: files the Windows launcher could not
/// link into the run directory (the dump on another volume, a SquashFS image's mount, without
/// Developer Mode: a large data file next to the executable): opened in the dump.
fn run_files() -> &'static [RunFile] {
    static FILES: OnceLock<Vec<RunFile>> = OnceLock::new();
    FILES.get_or_init(|| {
        let Ok(spec) = std::env::var(wal_protocol::env::RUN_FALLBACK) else { return Vec::new() };
        let files = parse_run_files(&spec);
        if !files.is_empty() {
            log!("drive: {} run directory file(s) opened in the dump (not linked)", files.len());
        }
        files
    })
}

/// [`run_files`]' `WAL_RUN_FALLBACK` value parsed.
fn parse_run_files(spec: &str) -> Vec<RunFile> {
    spec
        .split('|')
        .filter_map(|entry| {
            // the = starting the dump's absolute path (X:\ or \\server): a name may hold one
            let b = entry.as_bytes();
            let at = (2..b.len()).find(|&i| {
                b[i] == b'=' && (b.get(i + 1..i + 3) == Some(b"\\\\") || (b.get(i + 1).is_some_and(u8::is_ascii_alphabetic) && b.get(i + 2) == Some(&b':')))
            })?;
            let (run, dump) = (&entry[..at], &entry[at + 1..]);
            if run.len() < 3 || dump.is_empty() {
                return None;
            }
            Some(RunFile { run: normalized(&run.encode_utf16().collect::<Vec<_>>()), ansi: ansi_path(dump), wide: dump.encode_utf16().collect() })
        })
        .collect()
}

/// A path lower case (ASCII), `/` as `\\`.
fn normalized(path: &[u16]) -> Vec<u16> {
    path.iter()
        .map(|&c| match c {
            0x2F => 0x5C,
            0x41..=0x5A => c + 0x20,
            _ => c,
        })
        .collect()
}

/// The full path of a NUL terminated wide path (`GetFullPathNameW`: relative to the current
/// directory), normalized.
fn full_normalized(path: &[u16]) -> Option<Vec<u16>> {
    use windows_sys::Win32::Storage::FileSystem::GetFullPathNameW;
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetFullPathNameW(path.as_ptr(), buf.len() as u32, buf.as_mut_ptr(), std::ptr::null_mut()) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    buf.truncate(n);
    Some(normalized(&buf))
}

fn find_run_file(path: &[u16]) -> Option<RunFile> {
    let Some(full) = full_normalized(path) else { return empty_file(path) };
    if let Some(f) = run_files().iter().find(|f| f.run == full) {
        return Some(f.clone());
    }
    if let Some(f) = EXTRA_FILES.lock().unwrap().iter().find(|f| f.run == full).cloned() {
        return Some(f);
    }
    empty_file(path)
}

/// `WAL_EMPTY_FILES=<name prefix>|...`: files the game opens that are missing from its dump,
/// whose names start with one of the prefixes, opened as an empty file: Mushiking Battle's
/// `fs_root\BANK_*\dummy_*.bin` placeholders, never shipped (fopen fails, then `_fileno(NULL)`
/// ends the game: STATUS_INVALID_CRT_PARAMETER).
fn empty_prefixes() -> &'static [String] {
    static PREFIXES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    PREFIXES.get_or_init(|| {
        std::env::var("WAL_EMPTY_FILES")
            .map(|v| v.split('|').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect())
            .unwrap_or_default()
    })
}

/// The empty file opened in their place (one, in the temporary folder), made at the hooks'
/// install ([`empty_file`] runs inside the file hooks: the payload's own file calls go through
/// them too).
static EMPTY_FILE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

fn init_empty_file() {
    if !empty_prefixes().is_empty() {
        EMPTY_FILE.get_or_init(|| {
            let file = std::env::temp_dir().join("wal-empty.bin");
            std::fs::write(&file, []).ok()?;
            Some(file.to_string_lossy().into_owned())
        });
    }
}

fn empty_file(path: &[u16]) -> Option<RunFile> {
    thread_local!(static BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if empty_prefixes().is_empty() || BUSY.with(|b| b.get()) {
        return None;
    }
    let text = String::from_utf16_lossy(path.split(|&c| c == 0).next().unwrap_or(&[]));
    let name = text.rsplit(['\\', '/']).next().unwrap_or("").to_ascii_lowercase();
    if !empty_prefixes().iter().any(|p| name.starts_with(p.as_str())) {
        return None;
    }
    // (the existence check's own file calls come back here: skipped)
    BUSY.with(|b| b.set(true));
    let exists = std::path::Path::new(&text).exists();
    BUSY.with(|b| b.set(false));
    if exists {
        return None;
    }
    let empty = EMPTY_FILE.get()?.as_ref()?;
    log!("drive: {text} missing: opened empty");
    Some(RunFile { run: Vec::new(), ansi: ansi_path(empty), wide: empty.encode_utf16().collect() })
}

/// Files the payload itself redirects ([`redirect_file`]).
static EXTRA_FILES: std::sync::Mutex<Vec<RunFile>> = std::sync::Mutex::new(Vec::new());

/// No `WAL_RUN_FALLBACK` file and no payload file redirect.
fn no_files() -> bool {
    run_files().is_empty() && EXTRA_FILES.lock().unwrap().is_empty() && empty_prefixes().is_empty()
}

/// The payload's own file redirect of `path` ([`redirect_file`]), for hooks that replace the file
/// functions of a module (the serial ports' `CreateFile` of Left 4 Dead: Survivors'
/// `inputsystem.dll`, which also reads the Type X3 key): `None` without one.
pub fn own_redirect_a(path: *const u8) -> Option<Vec<u8>> {
    if EXTRA_FILES.lock().unwrap().is_empty() {
        return None;
    }
    run_fallback_ansi(path).and_then(|r| r.replaced)
}

/// Wide [`own_redirect_a`].
pub fn own_redirect_w(path: *const u16) -> Option<Vec<u16>> {
    if EXTRA_FILES.lock().unwrap().is_empty() {
        return None;
    }
    run_fallback_wide(path).and_then(|r| r.replaced)
}

/// `WAL_FILE_REDIRECT=<from>=<to>|...`: files the game opens replaced by others (paths from the
/// game's folder, or absolute), when the replacement exists: KOF XIII Climax's original
/// `opening.wmv.orig` instead of the remux its dumps carry for older Wine (native Windows gave
/// the remux's movie texture no frame). Read once.
fn file_redirects() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let Ok(spec) = std::env::var("WAL_FILE_REDIRECT") else { return };
        let exe = String::from_utf16_lossy(&game_exe_path().1);
        let dir = exe.rsplit_once('\\').map_or("", |(d, _)| d).to_string();
        let full = |p: &str| {
            let p = p.trim().replace('/', "\\");
            if p.len() > 1 && (p.as_bytes()[1] == b':' || p.starts_with("\\\\")) { p } else { format!("{dir}\\{p}") }
        };
        for entry in spec.split('|').filter(|e| !e.trim().is_empty()) {
            if let Some((from, to)) = entry.split_once('=') {
                let (from, to) = (full(from), full(to));
                // a dump without the replacement keeps its file
                if !std::path::Path::new(&to).is_file() {
                    log!("drive: {from} kept ({to} absent)");
                    continue;
                }
                let run = normalized(&from.encode_utf16().collect::<Vec<_>>());
                EXTRA_FILES.lock().unwrap().push(RunFile { run, ansi: ansi_path(&to), wide: to.encode_utf16().collect() });
                log!("drive: {from} redirected to {to}");
            }
        }
    });
}

/// `from` (an absolute path) opened as `to` by the game's file functions, the hooks installed if
/// needed: a file a game reads where a real Windows user cannot write (Left 4 Dead: Survivors'
/// Type X3 key `C:\TypeX3Temp.dat`).
pub fn redirect_file(from: &str, to: &str) {
    let run = normalized(&from.encode_utf16().collect::<Vec<_>>());
    EXTRA_FILES.lock().unwrap().push(RunFile { run, ansi: ansi_path(to), wide: to.encode_utf16().collect() });
    log!("drive: {from} redirected to {to}");
    init_drives();
}

fn run_fallback_wide(p: *const u16) -> Option<Redirected<u16>> {
    if no_files() || p.is_null() {
        return None;
    }
    let mut len = 0;
    while unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    let path: Vec<u16> = unsafe { std::slice::from_raw_parts(p, len + 1) }.to_vec();
    let file = find_run_file(&path)?;
    Some(Redirected::replaced(file.wide.iter().copied().chain([0]).collect()))
}

fn run_fallback_ansi(p: *const u8) -> Option<Redirected<u8>> {
    use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
    if no_files() || p.is_null() {
        return None;
    }
    let n = unsafe { MultiByteToWideChar(CP_ACP, 0, p, -1, std::ptr::null_mut(), 0) };
    if n <= 0 {
        return None;
    }
    let mut path = vec![0u16; n as usize];
    unsafe { MultiByteToWideChar(CP_ACP, 0, p, -1, path.as_mut_ptr(), n) };
    let file = find_run_file(&path)?;
    Some(Redirected::replaced(file.ansi.iter().copied().chain([0]).collect()))
}

/// `path` in the ANSI code page (the narrow file functions' paths).
fn ansi_path(path: &str) -> Vec<u8> {
    use windows_sys::Win32::Globalization::{CP_ACP, WideCharToMultiByte};
    if path.is_ascii() {
        return path.as_bytes().to_vec();
    }
    let wide: Vec<u16> = path.encode_utf16().collect();
    let mut out = vec![0u8; wide.len() * 4];
    let n = unsafe {
        WideCharToMultiByte(CP_ACP, 0, wide.as_ptr(), wide.len() as i32, out.as_mut_ptr(), out.len() as i32, std::ptr::null(), std::ptr::null_mut())
    };
    out.truncate(n.max(0) as usize);
    out
}

/// `WAL_GAME_DRIVE=<letter>`: the game runs from the root of that drive, as on the cabinet
/// (Battle Gear 4: `E:\`, its data found from the current directory's drive). Paths on that
/// drive go to the game directory, `GetCurrentDirectory` answers its root, and
/// `GetLogicalDrives` / `GetDriveType` report C:, the redirected drive and it as fixed disks.
struct GameDrive {
    letter: u8,
    ansi: Vec<u8>,
    wide: Vec<u16>,
}

fn game_drive() -> Option<&'static GameDrive> {
    static DRIVE: OnceLock<Option<GameDrive>> = OnceLock::new();
    DRIVE
        .get_or_init(|| {
            let letter = std::env::var("WAL_GAME_DRIVE").ok()?.bytes().next()?.to_ascii_uppercase();
            if !letter.is_ascii_uppercase() {
                return None;
            }
            // the game directory, without its trailing separator
            let (mut ansi, mut wide) = game_exe_path();
            ansi.truncate(ansi.iter().rposition(|c| *c == b'\\').unwrap_or(0));
            wide.truncate(wide.iter().rposition(|c| *c == b'\\' as u16).unwrap_or(0));
            log!("drive: {}:\\ redirected to {} (the game's drive)", letter as char, String::from_utf16_lossy(&wide));
            Some(GameDrive { letter, ansi, wide })
        })
        .as_ref()
}

/// `WAL_MOUNT_DRIVE=<letter>` (the launcher, native Windows): the image's drive letter (a local
/// disk, or a network drive reported as a fixed disk: games refusing to save on a remote drive).
fn mount_drive() -> Option<u8> {
    static LETTER: OnceLock<Option<u8>> = OnceLock::new();
    *LETTER.get_or_init(|| {
        let letter = std::env::var("WAL_MOUNT_DRIVE").ok()?.bytes().next()?.to_ascii_uppercase();
        letter.is_ascii_uppercase().then_some(letter)
    })
}

/// Whether `h` is a file of the mounted image (`WAL_MOUNT_DRIVE`): a disk file of the volume
/// whose serial number is the image drive's (a WinFsp local disk's files have no `<letter>:\`
/// final path: the volume has no mount manager name).
pub fn on_mount(h: *mut c_void) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_DISK, GetFileType, GetVolumeInformationByHandleW, GetVolumeInformationW};
    static SERIAL: OnceLock<Option<u32>> = OnceLock::new();
    let Some(serial) = *SERIAL.get_or_init(|| {
        let letter = mount_drive()?;
        let root: Vec<u16> = format!("{}:\\", letter as char).encode_utf16().chain([0]).collect();
        let mut serial = 0u32;
        let ok = unsafe { GetVolumeInformationW(root.as_ptr(), std::ptr::null_mut(), 0, &mut serial, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0) };
        (ok != 0).then_some(serial)
    }) else {
        return false;
    };
    if unsafe { GetFileType(h) } != FILE_TYPE_DISK {
        return false;
    }
    let mut file_serial = 0u32;
    let ok = unsafe { GetVolumeInformationByHandleW(h, std::ptr::null_mut(), 0, &mut file_serial, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0) };
    ok != 0 && file_serial == serial
}

fn drive_bits() -> u32 {
    let mut bits = 1 << 2;
    if let Some(letter) = mount_drive() {
        bits |= 1 << (letter - b'A');
    }
    if let Some(letter) = letter() {
        bits |= 1 << (letter - b'A');
    }
    if let Some(g) = game_drive() {
        bits |= 1 << (g.letter - b'A');
    }
    for d in mapped() {
        bits |= 1 << (d.letter - b'A');
    }
    bits
}

static GAME_DRIVE_ORIG: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];

unsafe extern "system" fn GetLogicalDrives() -> u32 {
    let original: unsafe extern "system" fn() -> u32 = unsafe { std::mem::transmute(GAME_DRIVE_ORIG[0].load(Ordering::Relaxed)) };
    drive_bits() | unsafe { original() }
}

/// DRIVE_FIXED for the reported drives (Wine answers DRIVE_NO_ROOT_DIR for the absent ones).
fn drive_type(first: u32, original: impl FnOnce() -> u32) -> u32 {
    let c = (first as u8).to_ascii_uppercase();
    if c.is_ascii_uppercase() && drive_bits() & (1 << (c - b'A')) != 0 { 3 } else { original() }
}

unsafe extern "system" fn GetDriveTypeA(root: *const u8) -> u32 {
    let original: unsafe extern "system" fn(*const u8) -> u32 = unsafe { std::mem::transmute(GAME_DRIVE_ORIG[1].load(Ordering::Relaxed)) };
    let first = if root.is_null() { 0 } else { u32::from(unsafe { *root }) };
    drive_type(first, || unsafe { original(root) })
}

unsafe extern "system" fn GetDriveTypeW(root: *const u16) -> u32 {
    let original: unsafe extern "system" fn(*const u16) -> u32 = unsafe { std::mem::transmute(GAME_DRIVE_ORIG[2].load(Ordering::Relaxed)) };
    let first = if root.is_null() { 0 } else { u32::from(unsafe { *root }) };
    drive_type(first, || unsafe { original(root) })
}

/// The game drive's root, `X:\` (3 characters): the length without the NUL when it fits, the
/// size needed (with the NUL) otherwise.
unsafe fn current_dir<T: From<u8>>(size: u32, buffer: *mut T) -> u32 {
    let letter = game_drive().map_or(b'C', |g| g.letter);
    if size < 4 || buffer.is_null() {
        return 4;
    }
    for (i, c) in [letter, b':', b'\\', 0].into_iter().enumerate() {
        unsafe { buffer.add(i).write(T::from(c)) };
    }
    3
}

/// Native Windows, a system drive letter ([`init_letter`], Global VR's `W:`): a current
/// directory without a drive reported through that letter when it is in the drive's folder. The image runs
/// from `\\mount\z`, a path without a drive: Need for Speed Carbon's race took its file
/// system's root from the current directory up to its `:`, and with none copied past its stack
/// (it crashed at once, the frontend went back to its attract). Only for the profiles that set
/// `WAL_CWD_LETTER=1`: Twisted's race quit at once with its current directory through the letter.
fn letter_cwd() -> bool {
    letter().is_some()
        && game_drive().is_none()
        && !crate::registry::under_wine()
        && std::env::var("WAL_CWD_LETTER").is_ok_and(|v| v == "1")
}

/// `path` (without its NUL) with `folder` at its start replaced by `<letter>:` (ASCII case
/// ignored), when `folder` is that path or a folder of it.
fn through_letter<T: Copy + Into<u32> + From<u8>>(path: &[T], folder: &[T], letter: u8) -> Option<Vec<T>> {
    let lower = |c: T| -> u32 {
        let c: u32 = c.into();
        if (b'A' as u32..=b'Z' as u32).contains(&c) { c + 32 } else { c }
    };
    let folder = match folder.last() {
        Some(&c) if c.into() == b'\\' as u32 => &folder[..folder.len() - 1],
        _ => folder,
    };
    if folder.is_empty() || path.len() < folder.len() || !path.iter().zip(folder).all(|(&a, &b)| lower(a) == lower(b)) {
        return None;
    }
    let rest = &path[folder.len()..];
    if !rest.is_empty() && rest[0].into() != b'\\' as u32 {
        return None;
    }
    let mut out: Vec<T> = vec![T::from(letter), T::from(b':')];
    if rest.is_empty() {
        out.push(T::from(b'\\'));
    } else {
        out.extend_from_slice(rest);
    }
    Some(out)
}

/// The real current directory, through the drive letter ([`letter_cwd`]) when it is in its
/// folder: `GetCurrentDirectory`'s answer (length without the NUL, or the size needed).
unsafe fn letter_current_dir<T: Copy + Into<u32> + From<u8>>(
    size: u32,
    buffer: *mut T,
    folder: &[T],
    original: impl Fn(u32, *mut T) -> u32,
) -> u32 {
    let mut real = vec![T::from(0); 1024];
    let n = original(real.len() as u32, real.as_mut_ptr()) as usize;
    // a path without a drive alone (`\\server\share`): a lettered one is kept
    let unc = n > 1 && real[0].into() == b'\\' as u32 && real[1].into() == b'\\' as u32;
    let Some(path) = (unc && n < real.len()).then(|| through_letter(&real[..n], folder, letter().unwrap_or(b'W'))).flatten() else {
        return original(size, buffer);
    };
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        let show = |v: &[T]| v.iter().map(|&c| char::from_u32(c.into()).unwrap_or('?')).collect::<String>();
        log!("drive: current directory {} reported as {}", show(&real[..n]), show(&path));
    }
    if buffer.is_null() || (size as usize) <= path.len() {
        return path.len() as u32 + 1;
    }
    for (i, &c) in path.iter().chain([T::from(0)].iter()).enumerate() {
        unsafe { buffer.add(i).write(c) };
    }
    path.len() as u32
}

unsafe extern "system" fn GetCurrentDirectoryA(size: u32, buffer: *mut u8) -> u32 {
    if game_drive().is_none() {
        let original: unsafe extern "system" fn(u32, *mut u8) -> u32 = unsafe { std::mem::transmute(GAME_DRIVE_ORIG[3].load(Ordering::Relaxed)) };
        return unsafe { letter_current_dir(size, buffer, &target().ansi, |s, b| original(s, b)) };
    }
    unsafe { current_dir(size, buffer) }
}

unsafe extern "system" fn GetCurrentDirectoryW(size: u32, buffer: *mut u16) -> u32 {
    if game_drive().is_none() {
        let original: unsafe extern "system" fn(u32, *mut u16) -> u32 = unsafe { std::mem::transmute(GAME_DRIVE_ORIG[4].load(Ordering::Relaxed)) };
        return unsafe { letter_current_dir(size, buffer, &target().wide, |s, b| original(s, b)) };
    }
    unsafe { current_dir(size, buffer) }
}

/// SQLite's open functions (`sqlite3.dll`, a Unity game's `Mono.Data.Sqlite`): its file calls
/// go through kernel32 pointers it copied at its load, before any import hook, so a database on
/// a redirected drive (`D:/SettingData.db`) would open on Wine's own letter (whatever its mount
/// manager gave it: another disk). The path rewritten here as the file functions' are.
static SQLITE_ORIG: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// A UTF-8 path rewritten (through its UTF-16 form), `None` when not on a redirected drive.
fn utf8_redirected(p: *const u8) -> Option<Vec<u8>> {
    if p.is_null() {
        return None;
    }
    let text = unsafe { std::ffi::CStr::from_ptr(p.cast()) }.to_str().ok()?;
    let wide_path: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let r = wide(wide_path.as_ptr());
    let new = r.replaced.as_ref()?;
    let new = String::from_utf16_lossy(&new[..new.len() - 1]);
    log!("drive: sqlite {text} -> {new}");
    Some(new.into_bytes().into_iter().chain([0]).collect())
}

unsafe extern "C" fn sqlite3_open(path: *const u8, db: P) -> i32 {
    let original: unsafe extern "C" fn(*const u8, P) -> i32 = unsafe { std::mem::transmute(SQLITE_ORIG[0].load(Ordering::Relaxed)) };
    let new = utf8_redirected(path);
    unsafe { original(new.as_ref().map_or(path, |v| v.as_ptr()), db) }
}

unsafe extern "C" fn sqlite3_open_v2(path: *const u8, db: P, flags: i32, vfs: *const u8) -> i32 {
    let original: unsafe extern "C" fn(*const u8, P, i32, *const u8) -> i32 = unsafe { std::mem::transmute(SQLITE_ORIG[1].load(Ordering::Relaxed)) };
    let new = utf8_redirected(path);
    unsafe { original(new.as_ref().map_or(path, |v| v.as_ptr()), db, flags, vfs) }
}

unsafe extern "C" fn sqlite3_open16(path: *const u16, db: P) -> i32 {
    let original: unsafe extern "C" fn(*const u16, P) -> i32 = unsafe { std::mem::transmute(SQLITE_ORIG[2].load(Ordering::Relaxed)) };
    let p = wide(path);
    unsafe { original(p.ptr(), db) }
}

/// The payload's stand-in for SQLite's open function `name` (`real` its own), for the
/// `DllImport`s resolved by `mono_imports`; `None` for another function or without a redirect.
pub fn sqlite_import(name: &str, real: usize) -> Option<usize> {
    if real == 0 || (letter().is_none() && game_drive().is_none() && mapped().is_empty() && dirs().is_empty() && no_files()) {
        return None;
    }
    let (i, f) = match name {
        "sqlite3_open" => (0, sqlite3_open as *const () as usize),
        "sqlite3_open_v2" => (1, sqlite3_open_v2 as *const () as usize),
        "sqlite3_open16" => (2, sqlite3_open16 as *const () as usize),
        _ => return None,
    };
    SQLITE_ORIG[i].store(real, Ordering::Relaxed);
    Some(f)
}

static MMIO_ORIG: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// `winmm!mmioOpenA/W`: RIFF files opened by path (Battle Gear 4's music, `E:\data\Sound\Bgm`).
unsafe extern "system" fn mmioOpenA(path: *mut u8, info: P, flags: u32) -> P {
    let original: unsafe extern "system" fn(*mut u8, P, u32) -> P = unsafe { std::mem::transmute(MMIO_ORIG[0].load(Ordering::Relaxed)) };
    let p = ansi(path);
    unsafe { original(p.ptr().cast_mut(), info, flags) }
}

unsafe extern "system" fn mmioOpenW(path: *mut u16, info: P, flags: u32) -> P {
    let original: unsafe extern "system" fn(*mut u16, P, u32) -> P = unsafe { std::mem::transmute(MMIO_ORIG[1].load(Ordering::Relaxed)) };
    let p = wide(path);
    unsafe { original(p.ptr().cast_mut(), info, flags) }
}

/// The game's `mmioOpen` imports, or those of the module at `base` (a game DLL).
fn init_mmio(base: Option<usize>) {
    for (i, (name, f)) in [("mmioOpenA", mmioOpenA as *const () as usize), ("mmioOpenW", mmioOpenW as *const () as usize)].into_iter().enumerate() {
        let hooked = match base {
            None => unsafe { iat::hook("winmm.dll", name, f) },
            Some(base) => unsafe { iat::hook_module(base, "winmm.dll", name, f) },
        };
        if let Some(o) = hooked {
            let _ = MMIO_ORIG[i].compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed);
        }
    }
}

static SHELL_ORIG: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];

/// `shell32!SHCreateDirectoryExA/W`, `SHCreateDirectory`: folders made with their parents
/// (Initial D ARCADE STAGE Zero's amdaemon makes `Y:\SDDF\`: on Windows, no Y: drive, error 3,
/// "create directory" runtime exception, the game on a black screen).
unsafe extern "system" fn SHCreateDirectoryExA(hwnd: P, path: *const u8, sa: P) -> i32 {
    let original: unsafe extern "system" fn(P, *const u8, P) -> i32 = unsafe { std::mem::transmute(SHELL_ORIG[0].load(Ordering::Relaxed)) };
    let p = ansi(path);
    unsafe { original(hwnd, p.ptr(), sa) }
}

unsafe extern "system" fn SHCreateDirectoryExW(hwnd: P, path: *const u16, sa: P) -> i32 {
    let original: unsafe extern "system" fn(P, *const u16, P) -> i32 = unsafe { std::mem::transmute(SHELL_ORIG[1].load(Ordering::Relaxed)) };
    let p = wide(path);
    unsafe { original(hwnd, p.ptr(), sa) }
}

unsafe extern "system" fn SHCreateDirectory(hwnd: P, path: *const u16) -> i32 {
    let original: unsafe extern "system" fn(P, *const u16) -> i32 = unsafe { std::mem::transmute(SHELL_ORIG[2].load(Ordering::Relaxed)) };
    let p = wide(path);
    unsafe { original(hwnd, p.ptr()) }
}

/// `dbghelp!MakeSureDirectoryPathExists` (and imagehlp's): a file's folders made (ALLS
/// amdaemon's billing: `C:\Documents and Settings\AppUser\temp\`, a `WAL_DIRS` folder).
unsafe extern "system" fn MakeSureDirectoryPathExistsDbghelp(path: *const u8) -> i32 {
    let original: unsafe extern "system" fn(*const u8) -> i32 = unsafe { std::mem::transmute(SHELL_ORIG[3].load(Ordering::Relaxed)) };
    let p = ansi(path);
    unsafe { original(p.ptr()) }
}

unsafe extern "system" fn MakeSureDirectoryPathExistsImagehlp(path: *const u8) -> i32 {
    let original: unsafe extern "system" fn(*const u8) -> i32 = unsafe { std::mem::transmute(SHELL_ORIG[4].load(Ordering::Relaxed)) };
    let p = ansi(path);
    unsafe { original(p.ptr()) }
}

/// The game's folder-making imports (shell32, dbghelp, imagehlp).
fn init_shell() {
    let hooks = [
        ("shell32.dll", "SHCreateDirectoryExA", SHCreateDirectoryExA as *const () as usize),
        ("shell32.dll", "SHCreateDirectoryExW", SHCreateDirectoryExW as *const () as usize),
        ("shell32.dll", "SHCreateDirectory", SHCreateDirectory as *const () as usize),
        ("dbghelp.dll", "MakeSureDirectoryPathExists", MakeSureDirectoryPathExistsDbghelp as *const () as usize),
        ("imagehlp.dll", "MakeSureDirectoryPathExists", MakeSureDirectoryPathExistsImagehlp as *const () as usize),
    ];
    for (i, (dll, name, f)) in hooks.into_iter().enumerate() {
        if let Some(o) = unsafe { iat::hook(dll, name, f) } {
            let _ = SHELL_ORIG[i].compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed);
        }
    }
}

static GRAPH_ORIG: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

type Guid = windows_sys::core::GUID;
const CLSID_FILTER_GRAPH: Guid = Guid::from_u128(0xe436ebb3_524f_11ce_9f53_0020af0ba770);
const IID_IGRAPH_BUILDER: Guid = Guid::from_u128(0x56a868a9_0ad4_11ce_b03a_0020af0ba770);
const IID_IFILTER_GRAPH2: Guid = Guid::from_u128(0x36b73882_c2c8_11cf_8b46_00805f6cef60);

fn same(a: &Guid, b: &Guid) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

/// `IGraphBuilder::RenderFile(file, playlist)` (method 13).
unsafe extern "system" fn RenderFile(this: P, file: *const u16, playlist: *const u16) -> i32 {
    let original: unsafe extern "system" fn(P, *const u16, *const u16) -> i32 = unsafe { std::mem::transmute(GRAPH_ORIG[1].load(Ordering::Relaxed)) };
    let f = wide(file);
    unsafe { original(this, f.ptr(), playlist) }
}

/// `IGraphBuilder::AddSourceFilter(file, name, filter)` (method 14).
unsafe extern "system" fn AddSourceFilter(this: P, file: *const u16, name: *const u16, filter: *mut P) -> i32 {
    let original: unsafe extern "system" fn(P, *const u16, *const u16, *mut P) -> i32 = unsafe { std::mem::transmute(GRAPH_ORIG[2].load(Ordering::Relaxed)) };
    let f = wide(file);
    unsafe { original(this, f.ptr(), name, filter) }
}

/// `ole32!CoCreateInstance`: a DirectShow filter graph opens the game's movies itself (Battle
/// Gear 4's attract movie, `E:/data/Scene/demo/attract/attract_demo.wmv`: not found, then a crash
/// on its never created player; Winning Eleven 2008's on D:): its `RenderFile` / `AddSourceFilter`
/// get the redirected drive's and the game drive's paths redirected too (the graph's vtable,
/// shared by its instances, patched once).
unsafe extern "system" fn CoCreateInstance(clsid: *const Guid, outer: P, ctx: u32, iid: *const Guid, out: *mut P) -> i32 {
    let original: unsafe extern "system" fn(*const Guid, P, u32, *const Guid, *mut P) -> i32 = unsafe { std::mem::transmute(GRAPH_ORIG[0].load(Ordering::Relaxed)) };
    let hr = unsafe { original(clsid, outer, ctx, iid, out) };
    let graph = !clsid.is_null() && !iid.is_null() && same(unsafe { &*clsid }, &CLSID_FILTER_GRAPH)
        && (same(unsafe { &*iid }, &IID_IGRAPH_BUILDER) || same(unsafe { &*iid }, &IID_IFILTER_GRAPH2));
    if hr >= 0 && graph && !out.is_null() && GRAPH_ORIG[2].load(Ordering::Relaxed) == 0 {
        unsafe { patch_graph(*out) };
    }
    hr
}

unsafe fn patch_graph(object: P) {
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    if object.is_null() {
        return;
    }
    let vtable = unsafe { *(object as *const *mut usize) };
    for (slot, index, f) in [(13usize, 1usize, RenderFile as *const () as usize), (14, 2, AddSourceFilter as *const () as usize)] {
        let entry = unsafe { vtable.add(slot) };
        let mut old = 0;
        unsafe {
            if VirtualProtect(entry.cast(), size_of::<usize>(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
                continue;
            }
            GRAPH_ORIG[index].store(*entry, Ordering::Relaxed);
            *entry = f;
            VirtualProtect(entry.cast(), size_of::<usize>(), old, &mut old);
        }
    }
    log!("drive: DirectShow filter graph: its file paths on the game's drive redirected");
}

/// Installs the DirectShow hook, and the game drive hooks (game executable only) when
/// `WAL_GAME_DRIVE` is set.
fn init_game_drive() {
    // Winning Eleven 2008's attract movies (`D:/HCK/data/movie`): the redirected drive too
    if let Some(o) = unsafe { iat::hook("ole32.dll", "CoCreateInstance", CoCreateInstance as *const () as usize) } {
        GRAPH_ORIG[0].store(o, Ordering::Relaxed);
    }
    if game_drive().is_none() && mapped().is_empty() && mount_drive().is_none() && !letter_cwd() {
        return;
    }
    let hooks: [(&str, usize); 3] = [
        ("GetLogicalDrives", GetLogicalDrives as *const () as usize),
        ("GetDriveTypeA", GetDriveTypeA as *const () as usize),
        ("GetDriveTypeW", GetDriveTypeW as *const () as usize),
    ];
    for (i, (name, f)) in hooks.into_iter().enumerate() {
        if let Some(o) = unsafe { iat::hook("kernel32.dll", name, f) } {
            GAME_DRIVE_ORIG[i].store(o, Ordering::Relaxed);
        }
    }
    // the current directory is the game drive's root, or through the system's drive letter;
    // with the cabinet drives alone, it is left to Wine
    if game_drive().is_some() || letter_cwd() {
        hook_current_dir();
    }
}

/// `GetCurrentDirectoryA/W` hooked, once (also from [`init_letter`]: the cabinet drives' hooks
/// may be installed before the system sets its letter).
fn hook_current_dir() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let hooks: [(&str, usize); 2] = [
            ("GetCurrentDirectoryA", GetCurrentDirectoryA as *const () as usize),
            ("GetCurrentDirectoryW", GetCurrentDirectoryW as *const () as usize),
        ];
        for (i, (name, f)) in hooks.into_iter().enumerate() {
            if let Some(o) = unsafe { iat::hook("kernel32.dll", name, f) } {
                GAME_DRIVE_ORIG[3 + i].store(o, Ordering::Relaxed);
            }
        }
    });
}

/// `WAL_PIN_CWD=1`: the game's working directory stays its own directory (Type X2
/// `SetCurrentDirectoryA`): `.\sh` and `.\data\sh` go to those folders of the
/// game directory, anything else to the game directory (Gaia Attack 4 steps up with `..\`
/// and no longer finds `data\sound`).
fn pin_cwd() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("WAL_PIN_CWD").is_ok_and(|v| v == "1"))
}

/// The pinned directory for a `SetCurrentDirectory` argument.
fn pinned_dir(requested: &str) -> String {
    let mut exe = vec![0u16; 1024];
    let n = unsafe { GetModuleFileNameW(std::ptr::null_mut(), exe.as_mut_ptr(), exe.len() as u32) } as usize;
    let exe = String::from_utf16_lossy(&exe[..n]);
    let mut dir = exe.rsplit_once('\\').map_or(exe.as_str(), |(d, _)| d).to_string();
    // a game at a drive's root (Windows: the image's mount, `Z:\`): `Z:` alone is that drive's
    // current directory, not its root (Haunted Museum II stayed in data\sh, its sound banks
    // not found: SOUND ERROR)
    if dir.len() == 2 && dir.ends_with(':') {
        dir.push('\\');
    }
    let lower = requested.to_ascii_lowercase().replace('/', "\\");
    let base = dir.trim_end_matches('\\');
    let dir = if lower.starts_with(".\\sh") {
        format!("{base}\\sh")
    } else if lower.starts_with(".\\data\\sh") {
        format!("{base}\\data\\sh")
    } else {
        dir
    };
    log!("drive: SetCurrentDirectory {requested:?} -> {dir}");
    dir
}

fn cwd_ansi(p: *const u8) -> Redirected<u8> {
    if !pin_cwd() || p.is_null() {
        return ansi(p);
    }
    let requested = unsafe { std::ffi::CStr::from_ptr(p.cast()) }.to_string_lossy().into_owned();
    let mut out = pinned_dir(&requested).into_bytes();
    out.push(0);
    Redirected::replaced(out)
}

fn cwd_wide(p: *const u16) -> Redirected<u16> {
    if !pin_cwd() || p.is_null() {
        return wide(p);
    }
    let mut len = 0;
    while unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    let requested = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) });
    let mut out: Vec<u16> = pinned_dir(&requested).encode_utf16().collect();
    out.push(0);
    Redirected::replaced(out)
}

const COUNT: usize = 26;
static ORIG: [AtomicUsize; COUNT] = [const { AtomicUsize::new(0) }; COUNT];

/// `WAL_FILE_TRACE=1`: the game's failed `CreateFileA/W` opens are logged (path, error), to
/// find the file a game stops on (a dump missing a file, an unreadable one).
fn file_trace() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| trace_level(&std::env::var("WAL_FILE_TRACE").unwrap_or_default()) >= 1)
}

/// `WAL_FILE_TRACE=2`: every redirected file call logged (its first path, result, error).
fn file_trace_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| trace_level(&std::env::var("WAL_FILE_TRACE").unwrap_or_default()) >= 2)
}

/// `WAL_FILE_TRACE=3`: as 2, each call's path also logged before it (a call that never returns:
/// KanColle Arcade's directory listing on native Windows).
fn file_trace_before() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| trace_level(&std::env::var("WAL_FILE_TRACE").unwrap_or_default()) >= 3)
}

/// `WAL_FILE_TRACE`'s level: 1 the redirected paths, 2 every call, 3 also before each call
/// (another value: off). The read traces' levels 4 and 5 keep every call logged, a read's
/// handle then matched with its file (WMMT 6 rejected its save file on some runs only).
fn trace_level(v: &str) -> u8 {
    match v.trim() {
        "1" => 1,
        "2" | "4" | "5" => 2,
        "3" => 3,
        _ => 0,
    }
}

fn trace_call(function: &str, path: usize, wide: bool, ret: isize, error: u32) {
    let text = if path == 0 || path < 0x10000 {
        String::new()
    } else if wide {
        let p = path as *const u16;
        let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).take(400).count();
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
    } else {
        let p = path as *const u8;
        let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).take(400).count();
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, len) }).into_owned()
    };
    log!("drive: {function}({text}) -> {ret:#x} (error {error})");
}

fn trace_failed_open(function: &str, path: usize, wide: bool) {
    use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
    let error = unsafe { GetLastError() };
    let text = if path == 0 {
        String::new()
    } else if wide {
        let p = path as *const u16;
        let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
    } else {
        let p = path as *const u8;
        let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, len) }).into_owned()
    };
    log!("drive: {function}({text}) failed: error {error}");
    unsafe { SetLastError(error) };
}

macro_rules! hooks {
    ($($idx:literal $name:ident [$conv:ident; $($p:ident: $pt:ty),+] ($($a:ident: $t:ty),*) -> $ret:ty;)*) => {
        $(
            unsafe extern "system" fn $name($($p: $pt,)+ $($a: $t),*) -> $ret {
                $(let $p = $conv($p);)+
                let original: unsafe extern "system" fn($($pt,)+ $($t),*) -> $ret =
                    unsafe { std::mem::transmute(ORIG[$idx].load(Ordering::Relaxed)) };
                if file_trace_before() {
                    let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                    trace_call(concat!(stringify!($name), " start"), [$($p.ptr() as usize),+][0], stringify!($name).ends_with('W'), 0, 0);
                    unsafe { windows_sys::Win32::Foundation::SetLastError(error) };
                }
                let ret = unsafe { original($($p.ptr(),)+ $($a),*) };
                // The caller reads the original's last error: nothing here may change it (the
                // trace switch's first read, an unset variable, left ERROR_ENVVAR_NOT_FOUND
                // after a failed open, the C runtime's errno EINVAL instead of ENOENT: Time
                // Crisis 5's RSLauncher, OpenSSL's absent openssl.cnf fatal).
                let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                // CreateFileA/W: INVALID_HANDLE_VALUE
                if $idx <= 1 && ret as isize == -1 && file_trace() {
                    trace_failed_open(stringify!($name), [$($p.ptr() as usize),+][0], $idx == 1);
                } else if file_trace_all() {
                    trace_call(stringify!($name), [$($p.ptr() as usize),+][0], stringify!($name).ends_with('W'), ret as isize, error);
                }
                $(drop($p);)+
                unsafe { windows_sys::Win32::Foundation::SetLastError(error) };
                ret
            }
        )*

        /// Installs the `D:` redirection; `var` names the folder variable, `default` its default.
        pub fn init(var: &str, default: &str) {
            init_letter(b'D', var, default)
        }

        /// Installs the redirection of drive `letter`.
        pub fn init_letter(letter: u8, var: &str, default: &str) {
            let _ = CONFIG.set(Config { letter: letter.to_ascii_uppercase(), var: var.to_string(), default: default.to_string() });
            prepare_data_dir();
            install();
            if letter_cwd() {
                hook_current_dir();
            }
        }

        /// Installs the redirection of the launcher's cabinet drives (`WAL_DRIVES`), in every
        /// program the payload runs in; a system's own [`init_letter`] adds its drive to it.
        pub fn init_drives() {
            file_redirects();
            init_empty_file();
            if !mapped().is_empty() || !dirs().is_empty() || !no_files() {
                install();
            } else if windows_dir().is_some() {
                // the ini functions alone (no cabinet drive: the file functions left as they are)
                profile_hooks();
            }
        }

        /// The hooks, once (a second IAT hook would take the first one as the original).
        fn install() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                init_game_drive();
                init_mmio(None);
                init_shell();
                $(
                    if let Some(o) = unsafe { iat::hook("kernel32.dll", stringify!($name), $name as *const () as usize) } {
                        ORIG[$idx].store(o, Ordering::Relaxed);
                    }
                )*
                for crt in CRT_MODULES {
                    redirect_module(crt);
                }
                // the payload's own files on the cabinet drives (the AMEX board's Y:\amex, the
                // image information E:\ICF1)
                if !mapped().is_empty() || !dirs().is_empty() || !no_files() {
                    redirect_self();
                }
                profile_hooks();
                if late_dlls() {
                    $(
                        crate::late_hooks::hook("kernel32.dll", stringify!($name), $name as *const () as usize, &ORIG[$idx]);
                    )*
                    log!("drive: redirect in the game's later DLLs too");
                }
            });
        }

        /// The payload DLL's own file functions (the Rust standard library's kernel32 imports).
        fn redirect_self() {
            use windows_sys::Win32::System::LibraryLoader::{
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW,
            };
            let mut module = std::ptr::null_mut();
            let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
            if unsafe { GetModuleHandleExW(flags, redirect_self as *const () as *const u16, &mut module) } == 0 || module.is_null() {
                log!("drive: the payload's own module not found");
                return;
            }
            let base = module as usize;
            $(
                if let Some(o) = unsafe { iat::hook_module(base, "kernel32.dll", stringify!($name), $name as *const () as usize) } {
                    let _ = ORIG[$idx].compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed);
                }
            )*
        }

        /// Redirects the file functions of another loaded module (a game DLL opening data
        /// files itself, a C runtime); call after `init`. False when it is not loaded.
        pub fn redirect_module(module: &str) -> bool {
            let name = format!("{module}\0");
            let base = unsafe { GetModuleHandleA(name.as_ptr()) } as usize;
            if base == 0 {
                return false;
            }
            log!("drive: redirecting {module} file functions");
            $(
                if let Some(o) = unsafe { iat::hook_module(base, "kernel32.dll", stringify!($name), $name as *const () as usize) } {
                    // the module and the game import the same kernel32 function
                    let _ = ORIG[$idx].compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed);
                }
            )*
            // Winning Eleven 2008's sound.dll opens its banks with mmioOpenA
            init_mmio(Some(base));
            true
        }
    };
}

type P = *mut c_void;

hooks! {
    0 CreateFileA [ansi; path: *const u8] (access: u32, share: u32, sa: P, disposition: u32, flags: u32, template: P) -> P;
    1 CreateFileW [wide; path: *const u16] (access: u32, share: u32, sa: P, disposition: u32, flags: u32, template: P) -> P;
    2 GetFileAttributesA [ansi; path: *const u8] () -> u32;
    3 GetFileAttributesW [wide; path: *const u16] () -> u32;
    4 GetFileAttributesExA [ansi; path: *const u8] (level: i32, info: P) -> i32;
    5 GetFileAttributesExW [wide; path: *const u16] (level: i32, info: P) -> i32;
    6 CreateDirectoryA [ansi; path: *const u8] (sa: P) -> i32;
    7 CreateDirectoryW [wide; path: *const u16] (sa: P) -> i32;
    8 RemoveDirectoryA [ansi; path: *const u8] () -> i32;
    9 RemoveDirectoryW [wide; path: *const u16] () -> i32;
    10 DeleteFileA [ansi; path: *const u8] () -> i32;
    11 DeleteFileW [wide; path: *const u16] () -> i32;
    12 FindFirstFileA [ansi; path: *const u8] (data: P) -> P;
    13 FindFirstFileW [wide; path: *const u16] (data: P) -> P;
    14 FindFirstFileExA [ansi; path: *const u8] (level: i32, data: P, op: i32, filter: P, flags: u32) -> P;
    15 FindFirstFileExW [wide; path: *const u16] (level: i32, data: P, op: i32, filter: P, flags: u32) -> P;
    16 SetCurrentDirectoryA [cwd_ansi; path: *const u8] () -> i32;
    17 SetCurrentDirectoryW [cwd_wide; path: *const u16] () -> i32;
    18 GetDiskFreeSpaceExA [ansi; path: *const u8] (avail: P, total: P, free: P) -> i32;
    19 GetDiskFreeSpaceExW [wide; path: *const u16] (avail: P, total: P, free: P) -> i32;
    20 MoveFileA [ansi; from: *const u8, to: *const u8] () -> i32;
    21 MoveFileW [wide; from: *const u16, to: *const u16] () -> i32;
    22 MoveFileExA [ansi; from: *const u8, to: *const u8] (flags: u32) -> i32;
    23 MoveFileExW [wide; from: *const u16, to: *const u16] (flags: u32) -> i32;
    24 CopyFileA [ansi; from: *const u8, to: *const u8] (fail_if_exists: i32) -> i32;
    25 CopyFileW [wide; from: *const u16, to: *const u16] (fail_if_exists: i32) -> i32;
}

// ── INI files: the profile functions take their file name last ─────────────────────────────

/// Native Windows: `WAL_WINDOWS_DIR`, the cabinet's Windows folder of the ini files named alone
/// (created on first use).
fn windows_dir() -> Option<&'static str> {
    static DIR: OnceLock<Option<String>> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::var(wal_protocol::env::WINDOWS_DIR).ok().filter(|d| !d.trim().is_empty())?;
        if crate::registry::under_wine() {
            return None;
        }
        let _ = std::fs::create_dir_all(&dir);
        log!("drive: ini files named alone in {dir} (the cabinet's Windows folder)");
        Some(dir)
    })
    .as_deref()
}

/// An ini file named alone (no folder, no drive): the profile functions' file of the Windows
/// folder.
fn ini_named_alone(name: &str) -> bool {
    !name.is_empty() && !name.contains(['\\', '/', ':'])
}

/// `file` in [`windows_dir`] when named alone there.
fn in_windows_dir(dir: &str, name: &str) -> Option<String> {
    ini_named_alone(name).then(|| format!("{}\\{name}", dir.trim_end_matches(['\\', '/'])))
}

fn ini_ansi(p: *const u8) -> Redirected<u8> {
    if let Some(dir) = windows_dir()
        && !p.is_null()
        && let Some(path) = in_windows_dir(dir, &unsafe { std::ffi::CStr::from_ptr(p.cast()) }.to_string_lossy())
    {
        return Redirected { original: p, replaced: Some(ansi_path(&path).into_iter().chain([0]).collect()) };
    }
    ansi(p)
}

fn ini_wide(p: *const u16) -> Redirected<u16> {
    if let Some(dir) = windows_dir()
        && !p.is_null()
    {
        let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
        let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) });
        if let Some(path) = in_windows_dir(dir, &name) {
            return Redirected { original: p, replaced: Some(path.encode_utf16().chain([0]).collect()) };
        }
    }
    wide(p)
}

#[cfg(test)]
mod windows_dir_tests {
    #[test]
    fn ini_files_named_alone() {
        assert_eq!(super::in_windows_dir("Z:\\WINDOWS", "WritableConfig.ini").as_deref(), Some("Z:\\WINDOWS\\WritableConfig.ini"));
        assert_eq!(super::in_windows_dir("Z:\\WINDOWS\\", "a.ini").as_deref(), Some("Z:\\WINDOWS\\a.ini"));
        assert_eq!(super::in_windows_dir("Z:\\WINDOWS", ".\\AMCUS\\AMConfig.ini"), None);
        assert_eq!(super::in_windows_dir("Z:\\WINDOWS", "C:\\game.ini"), None);
        assert_eq!(super::in_windows_dir("Z:\\WINDOWS", "x:game.ini"), None);
        assert_eq!(super::in_windows_dir("Z:\\WINDOWS", ""), None);
    }
}

static ORIG_PROFILE: [AtomicUsize; 10] = [const { AtomicUsize::new(0) }; 10];

unsafe fn profile_orig<F: Copy>(i: usize) -> F {
    let f = ORIG_PROFILE[i].load(Ordering::Relaxed);
    unsafe { std::mem::transmute_copy(&f) }
}

unsafe extern "system" fn GetPrivateProfileStringA(app: *const u8, key: *const u8, def: *const u8, out: *mut u8, size: u32, file: *const u8) -> u32 {
    let file = ini_ansi(file);
    let f: unsafe extern "system" fn(*const u8, *const u8, *const u8, *mut u8, u32, *const u8) -> u32 = unsafe { profile_orig(0) };
    let r = unsafe { f(app, key, def, out, size, file.ptr()) };
    if file_trace() {
        let s = |p: *const u8| if p.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(p.cast()) }.to_string_lossy().into_owned() };
        log!("drive: GetPrivateProfileStringA([{}] {} in {}) -> {:?}", s(app), s(key), s(file.ptr()), s(out));
    }
    r
}
unsafe extern "system" fn GetPrivateProfileStringW(app: *const u16, key: *const u16, def: *const u16, out: *mut u16, size: u32, file: *const u16) -> u32 {
    let file = ini_wide(file);
    let f: unsafe extern "system" fn(*const u16, *const u16, *const u16, *mut u16, u32, *const u16) -> u32 = unsafe { profile_orig(1) };
    unsafe { f(app, key, def, out, size, file.ptr()) }
}
unsafe extern "system" fn GetPrivateProfileIntA(app: *const u8, key: *const u8, def: i32, file: *const u8) -> u32 {
    let file = ini_ansi(file);
    let f: unsafe extern "system" fn(*const u8, *const u8, i32, *const u8) -> u32 = unsafe { profile_orig(2) };
    unsafe { f(app, key, def, file.ptr()) }
}
unsafe extern "system" fn GetPrivateProfileIntW(app: *const u16, key: *const u16, def: i32, file: *const u16) -> u32 {
    let file = ini_wide(file);
    let f: unsafe extern "system" fn(*const u16, *const u16, i32, *const u16) -> u32 = unsafe { profile_orig(3) };
    unsafe { f(app, key, def, file.ptr()) }
}
unsafe extern "system" fn WritePrivateProfileStringA(app: *const u8, key: *const u8, value: *const u8, file: *const u8) -> i32 {
    let file = ini_ansi(file);
    let f: unsafe extern "system" fn(*const u8, *const u8, *const u8, *const u8) -> i32 = unsafe { profile_orig(4) };
    unsafe { f(app, key, value, file.ptr()) }
}
unsafe extern "system" fn WritePrivateProfileStringW(app: *const u16, key: *const u16, value: *const u16, file: *const u16) -> i32 {
    let file = ini_wide(file);
    let f: unsafe extern "system" fn(*const u16, *const u16, *const u16, *const u16) -> i32 = unsafe { profile_orig(5) };
    unsafe { f(app, key, value, file.ptr()) }
}
unsafe extern "system" fn GetPrivateProfileSectionA(app: *const u8, out: *mut u8, size: u32, file: *const u8) -> u32 {
    let file = ini_ansi(file);
    let f: unsafe extern "system" fn(*const u8, *mut u8, u32, *const u8) -> u32 = unsafe { profile_orig(6) };
    unsafe { f(app, out, size, file.ptr()) }
}
unsafe extern "system" fn GetPrivateProfileSectionW(app: *const u16, out: *mut u16, size: u32, file: *const u16) -> u32 {
    let file = ini_wide(file);
    let f: unsafe extern "system" fn(*const u16, *mut u16, u32, *const u16) -> u32 = unsafe { profile_orig(7) };
    unsafe { f(app, out, size, file.ptr()) }
}
unsafe extern "system" fn GetPrivateProfileSectionNamesA(out: *mut u8, size: u32, file: *const u8) -> u32 {
    let file = ini_ansi(file);
    let f: unsafe extern "system" fn(*mut u8, u32, *const u8) -> u32 = unsafe { profile_orig(8) };
    unsafe { f(out, size, file.ptr()) }
}
unsafe extern "system" fn GetPrivateProfileSectionNamesW(out: *mut u16, size: u32, file: *const u16) -> u32 {
    let file = ini_wide(file);
    let f: unsafe extern "system" fn(*mut u16, u32, *const u16) -> u32 = unsafe { profile_orig(9) };
    unsafe { f(out, size, file.ptr()) }
}

/// `WAL_DRIVE_LATE_DLLS`: the redirect in the DLLs the game loads later too. On by default on
/// native Windows, where the cabinet drives exist only through the redirect (O.N.G.E.K.I.: Unity
/// loads `mono.dll` after the start, its `Directory.CreateDirectory` found no `Y:\`, a black
/// screen); `0` turns it off. Under Wine its drives are real: only with `1`.
fn late_dlls() -> bool {
    late_dlls_for(std::env::var("WAL_DRIVE_LATE_DLLS").ok().as_deref(), crate::registry::under_wine())
}

fn late_dlls_for(var: Option<&str>, wine: bool) -> bool {
    match var.map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => !wine,
    }
}

#[cfg(test)]
mod late_dll_tests {
    use super::late_dlls_for;

    #[test]
    fn late_dlls_default_on_native_windows_only() {
        assert!(late_dlls_for(None, false));
        assert!(!late_dlls_for(None, true));
        assert!(late_dlls_for(Some("1"), true));
        assert!(!late_dlls_for(Some("0"), false));
    }
}

static ORIG_FREE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// Whether a failed `GetDiskFreeSpace` root is the image's network share or what is left of it:
/// a game taking its install folder's first three characters as the drive root (Need for Speed's
/// race: `\\m` of `\\mount\z\GVR\...`, "not enough free hard drive space").
fn unc_root(root: &[u16]) -> bool {
    root.len() >= 2 && root[0] == b'\\' as u16 && root[1] == b'\\' as u16
}

/// The system drive's root (`C:\`), NUL-terminated: where the game's writes land on Windows.
fn system_root() -> [u16; 4] {
    let mut dir = [0u16; 260];
    let n = unsafe { windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW(dir.as_mut_ptr(), dir.len() as u32) };
    if n >= 3 && dir[1] == b':' as u16 { [dir[0], b':' as u16, b'\\' as u16, 0] } else { [b'C' as u16, b':' as u16, b'\\' as u16, 0] }
}

type FreeA = unsafe extern "system" fn(*const u8, *mut u32, *mut u32, *mut u32, *mut u32) -> i32;
type FreeW = unsafe extern "system" fn(*const u16, *mut u32, *mut u32, *mut u32, *mut u32) -> i32;

unsafe extern "system" fn GetDiskFreeSpaceA(root: *const u8, spc: *mut u32, bps: *mut u32, free: *mut u32, total: *mut u32) -> i32 {
    let f: FreeA = unsafe { std::mem::transmute(ORIG_FREE[0].load(Ordering::Relaxed)) };
    let ok = unsafe { f(root, spc, bps, free, total) };
    if ok != 0 || root.is_null() || crate::registry::under_wine() {
        return ok;
    }
    let r: Vec<u16> = unsafe { std::ffi::CStr::from_ptr(root.cast()) }.to_bytes().iter().map(|&b| b as u16).collect();
    if !unc_root(&r) {
        return ok;
    }
    let sys = system_root();
    let fw: FreeW = unsafe { std::mem::transmute(ORIG_FREE[1].load(Ordering::Relaxed)) };
    log_once_free(&String::from_utf16_lossy(&r));
    unsafe { fw(sys.as_ptr(), spc, bps, free, total) }
}

unsafe extern "system" fn GetDiskFreeSpaceW(root: *const u16, spc: *mut u32, bps: *mut u32, free: *mut u32, total: *mut u32) -> i32 {
    let f: FreeW = unsafe { std::mem::transmute(ORIG_FREE[1].load(Ordering::Relaxed)) };
    let ok = unsafe { f(root, spc, bps, free, total) };
    if ok != 0 || root.is_null() || crate::registry::under_wine() {
        return ok;
    }
    let len = (0..).take_while(|&i| unsafe { *root.add(i) } != 0).count();
    let r = unsafe { std::slice::from_raw_parts(root, len) };
    if !unc_root(r) {
        return ok;
    }
    let sys = system_root();
    log_once_free(&String::from_utf16_lossy(r));
    unsafe { f(sys.as_ptr(), spc, bps, free, total) }
}

fn log_once_free(root: &str) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| log!("drive: GetDiskFreeSpace({root}) answered with the system drive's free space"));
}

fn free_space_hooks() {
    let hooks: [(&'static str, usize); 2] =
        [("GetDiskFreeSpaceA", GetDiskFreeSpaceA as *const () as usize), ("GetDiskFreeSpaceW", GetDiskFreeSpaceW as *const () as usize)];
    let late = late_dlls();
    for (i, (name, f)) in hooks.into_iter().enumerate() {
        if late {
            crate::late_hooks::hook("kernel32.dll", name, f, &ORIG_FREE[i]);
        } else if let Some(o) = unsafe { iat::hook("kernel32.dll", name, f) } {
            ORIG_FREE[i].store(o, Ordering::Relaxed);
        }
        if ORIG_FREE[i].load(Ordering::Relaxed) == 0 {
            let n = format!("{name}\0");
            let k = unsafe { GetModuleHandleA(c"kernel32.dll".as_ptr().cast()) };
            if let Some(real) = unsafe { windows_sys::Win32::System::LibraryLoader::GetProcAddress(k, n.as_ptr()) } {
                ORIG_FREE[i].store(real as usize, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(test)]
mod free_space_tests {
    #[test]
    fn broken_unc_roots() {
        let w = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert!(super::unc_root(&w("\\\\m")));
        assert!(super::unc_root(&w("\\\\mount\\z\\")));
        assert!(!super::unc_root(&w("C:\\")));
        assert!(!super::unc_root(&w("")));
    }
}

/// The INI profile functions redirected too (Super Dragon Ball Heroes' network library reads
/// its settings profiles on X:), in the game and, with `WAL_DRIVE_LATE_DLLS=1`, its DLLs.
fn profile_hooks() {
    // once: a second IAT hook would take the first one as its original
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        profile_hooks_once();
        if !crate::registry::under_wine() {
            free_space_hooks();
        }
    });
}

fn profile_hooks_once() {
    let hooks: [(&'static str, usize); 10] = [
        ("GetPrivateProfileStringA", GetPrivateProfileStringA as *const () as usize),
        ("GetPrivateProfileStringW", GetPrivateProfileStringW as *const () as usize),
        ("GetPrivateProfileIntA", GetPrivateProfileIntA as *const () as usize),
        ("GetPrivateProfileIntW", GetPrivateProfileIntW as *const () as usize),
        ("WritePrivateProfileStringA", WritePrivateProfileStringA as *const () as usize),
        ("WritePrivateProfileStringW", WritePrivateProfileStringW as *const () as usize),
        ("GetPrivateProfileSectionA", GetPrivateProfileSectionA as *const () as usize),
        ("GetPrivateProfileSectionW", GetPrivateProfileSectionW as *const () as usize),
        ("GetPrivateProfileSectionNamesA", GetPrivateProfileSectionNamesA as *const () as usize),
        ("GetPrivateProfileSectionNamesW", GetPrivateProfileSectionNamesW as *const () as usize),
    ];
    let late = late_dlls();
    for (i, (name, f)) in hooks.into_iter().enumerate() {
        if late {
            crate::late_hooks::hook("kernel32.dll", name, f, &ORIG_PROFILE[i]);
        } else if let Some(o) = unsafe { iat::hook("kernel32.dll", name, f) } {
            ORIG_PROFILE[i].store(o, Ordering::Relaxed);
        }
        if ORIG_PROFILE[i].load(Ordering::Relaxed) == 0 {
            // not imported by the game: the real function for later hooks
            let n = format!("{name}\0");
            let k = unsafe { GetModuleHandleA(c"kernel32.dll".as_ptr().cast()) };
            if let Some(real) = unsafe { windows_sys::Win32::System::LibraryLoader::GetProcAddress(k, n.as_ptr()) } {
                ORIG_PROFILE[i].store(real as usize, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(test)]
mod app_user_tests {
    use super::app_user_dirs;

    #[test]
    fn current_directory_through_the_letter() {
        let w = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(super::through_letter(&w("\\\\mount\\z"), &w("\\\\mount\\z\\"), b'W'), Some(w("W:\\")));
        assert_eq!(super::through_letter(&w("\\\\MOUNT\\z\\Data"), &w("\\\\mount\\z"), b'W'), Some(w("W:\\Data")));
        assert_eq!(super::through_letter(&w("\\\\mount\\zz"), &w("\\\\mount\\z"), b'W'), None);
        assert_eq!(super::through_letter(&w("C:\\Games"), &w("\\\\mount\\z"), b'W'), None);
    }

    #[test]
    fn app_user_on_the_y_drive() {
        let (target, entries) = app_user_dirs("E=\\\\mount\\z\\AMFS|Y=\\\\mount\\z\\APPDATA").unwrap();
        assert_eq!(target, "\\\\mount\\z\\APPDATA\\AppUser");
        assert_eq!(
            entries,
            "C:\\Documents and Settings\\AppUser=\\\\mount\\z\\APPDATA\\AppUser|C:\\Users\\AppUser=\\\\mount\\z\\APPDATA\\AppUser"
        );
        assert_eq!(app_user_dirs("y=C:\\saves\\g\\").unwrap().0, "C:\\saves\\g\\AppUser");
        assert!(app_user_dirs("E=\\\\mount\\z\\AMFS").is_none());
        assert!(app_user_dirs("").is_none());
    }
}

#[cfg(test)]
mod trace_tests {
    use super::trace_level;

    #[test]
    fn file_trace_levels() {
        assert_eq!(trace_level(""), 0);
        assert_eq!(trace_level("0"), 0);
        assert_eq!(trace_level("1"), 1);
        assert_eq!(trace_level(" 2"), 2);
        assert_eq!(trace_level("3"), 3);
        assert_eq!(trace_level("4"), 2);
        assert_eq!(trace_level("5"), 2);
        assert_eq!(trace_level("yes"), 0);
    }
}

#[cfg(test)]
mod run_fallback_tests {
    use super::*;

    fn wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn out_wide(r: &Redirected<u16>) -> String {
        let p = r.ptr();
        let mut n = 0;
        while unsafe { *p.add(n) } != 0 {
            n += 1;
        }
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
    }

    #[test]
    fn payload_file_redirect_resolved() {
        EXTRA_FILES.lock().unwrap().push(RunFile { run: normalized(&"C:\\Boys".encode_utf16().collect::<Vec<_>>()), ansi: ansi_path("Z:\\Boys"), wide: "Z:\\Boys".encode_utf16().collect() });
        let r = wide(wide_z("C:\\Boys").as_ptr());
        assert_eq!(out_wide(&r), "Z:\\Boys");
    }

    #[test]
    fn redirected_path_for_calls_past_the_hooks() {
        // a movie DirectShow opens itself (Beach Head 2002's attract): the redirect's path
        EXTRA_FILES.lock().unwrap().push(RunFile { run: normalized(&"C:\\MovieShell".encode_utf16().collect::<Vec<_>>()), ansi: ansi_path("Z:\\MovieShell"), wide: "Z:\\MovieShell".encode_utf16().collect() });
        assert_eq!(super::redirected("C:\\MovieShell"), "Z:\\MovieShell");
        assert_eq!(super::redirected("Q:\\elsewhere\\a.avi"), "Q:\\elsewhere\\a.avi");
    }

    #[test]
    fn skipped_files_opened_in_the_dump() {
        // parsed here, not through the environment: `run_files` keeps the first list it reads
        // (another test's lookup first: an empty one)
        let files = parse_run_files("C:\\run\\game\\SYSTEM.rez=Z:\\SYSTEM.rez|C:\\run\\game\\a=b.dat=Z:\\a=b.dat");
        assert_eq!(files.len(), 2);
        EXTRA_FILES.lock().unwrap().extend(files);
        let r = run_fallback_wide(wide_z("c:/RUN/Game/system.REZ").as_ptr()).expect("redirected");
        assert_eq!(out_wide(&r), "Z:\\SYSTEM.rez");
        let r = run_fallback_wide(wide_z("C:\\run\\game\\a=b.dat").as_ptr()).expect("name with '='");
        assert_eq!(out_wide(&r), "Z:\\a=b.dat");
        assert!(run_fallback_wide(wide_z("C:\\run\\game\\other.rez").as_ptr()).is_none());
        let a = b"C:\\run\\game\\SYSTEM.rez\0";
        let r = run_fallback_ansi(a.as_ptr()).expect("ansi");
        let out = unsafe { std::ffi::CStr::from_ptr(r.ptr().cast()) };
        assert_eq!(out.to_str().unwrap(), "Z:\\SYSTEM.rez");
    }
}
