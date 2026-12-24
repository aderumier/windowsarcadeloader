//! `WAL_RUNTIMES=<folder>` (native Windows, set by the launcher): COM classes of the runtime DLLs
//! in the loader's folder (`runtimes/<arch>`), never registered in Windows. XACT engines and
//! XAudio2 2.0-2.7 are COM objects: a game's `CoCreateInstance` of one finds no class (Arcana
//! Heart 2's XACT 3.5 engine stayed null, the game crashed at its first sound category). A
//! `CoCreateInstance` answering "class not registered" asks those DLLs' `DllGetClassObject` for
//! the class and makes the object from its factory (Wine: the prefix's `xact` verb registers
//! them; nothing to do). The game's own folder is asked first: the dump's DLLs (Exception's
//! `XAudio2_3.dll`) before the runtimes' copies.
//!
//! DirectPlay: Windows 10/11 registers its classes to stub DLLs that ask to install the DirectPlay
//! feature (Battle Gear 4's "Play"). Its classes come from the real DLLs of
//! `runtimes/x86/directplay` first, before Windows' registration, and a `LoadLibrary` of one of
//! its DLLs (Battle Gear 4 loads `dpnhpast.dll` itself) loads the folder's one. A DirectPlay 8
//! session hosted (`IDirectPlay8Peer/Server::Host`) never returned (Valve Limit R, Chase H.Q. 2:
//! waiting on the `dpnsvr.exe` it started, no picture): hosted without it (`DPNSESSION_NODPNSVR`,
//! the cabinets of a link connect to the host's port directly).

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::core::GUID;

use crate::{iat, log};

type P = *mut c_void;
type HRESULT = i32;
type CoCreateFn = unsafe extern "system" fn(*const GUID, P, u32, *const GUID, *mut P) -> HRESULT;
type GetClassObjectFn = unsafe extern "system" fn(*const GUID, *const GUID, *mut P) -> HRESULT;

const REGDB_E_CLASSNOTREG: HRESULT = 0x8004_0154_u32 as i32;
const IID_ICLASS_FACTORY: GUID = GUID::from_u128(0x00000001_0000_0000_c000_000000000046);
/// The COM servers among the runtime DLLs.
const SERVERS: [&str; 2] = ["xactengine", "xaudio2_"];

static ORIG_CO_CREATE: AtomicUsize = AtomicUsize::new(0);
static ORIG_LOAD_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_LOAD_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_LOAD_EX_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_LOAD_EX_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_PROCESS_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_PROCESS_W: AtomicUsize = AtomicUsize::new(0);

/// DirectPlay's DLLs, loaded from the runtimes' DirectPlay folder instead of Windows' stubs.
const DIRECTPLAY_DLLS: [&str; 6] = ["dpnet", "dpnhpast", "dpnhupnp", "dplayx", "dpwsockx", "dpmodemx"];

/// DirectPlay's classes: DirectPlay 8 (Client, Server, Peer, Address, LobbiedApplication,
/// LobbyClient, ThreadPool), its service providers (TCP/IP, IPX, modem, serial, Bluetooth), its NAT
/// helpers (UPnP, PAST) and DirectPlay 1-7 / Lobby (dplayx).
const DIRECTPLAY_CLASSES: [u128; 16] = [
    0x743f1dc6_5aba_429f_8bdf_c54d03253dc2,
    0xda825e1b_6830_43d7_835d_0b5ad82956a2,
    0x286f484d_375e_4458_a272_b138e2f80a6a,
    0x934a9523_a3ca_4bc5_ada0_d6d95d979421,
    0x667955ad_6b3b_43ca_b949_bc69b5baff7f,
    0x3b2b6775_70b6_45af_8dea_a209c69559f3,
    0xfc47060e_6153_4b34_b975_8e4121eb7f3c,
    0xebfe7ba0_628d_11d2_ae0f_006097b01411,
    0x53934290_628d_11d2_ae0f_006097b01411,
    0x6d4a3650_628d_11d2_ae0f_006097b01411,
    0x743b5d60_628d_11d2_ae0f_006097b01411,
    0x995513af_3027_4b9a_956e_c772b3f78006,
    0xb9c2e9c4_68c1_4d42_a7a1_e76a26982ad6,
    0x963ab779_16a1_477c_a36d_cb5e711938f7,
    0xd1eb6d20_8923_11d0_9d97_00a0c90a43cb,
    0x2fe8f810_b2a5_11d0_a787_0000f803abfc,
];

/// DirectPlay's NAT helpers (UPnP, PAST): left out. They reserve the game's port on the
/// Internet box for an hour (UPnP), and a host whose port the box already gave to another PC
/// closes its socket at once: the cabinets never joined (Wacky Races; a game alone reserves it
/// too). A link on the local network has no use for the box; DirectPlay goes without them as on
/// a PC where they are missing.
const NAT_HELPER_CLASSES: [u128; 2] = [0xb9c2e9c4_68c1_4d42_a7a1_e76a26982ad6, 0x963ab779_16a1_477c_a36d_cb5e711938f7];

fn nat_helper_left_out(what: &str) {
    static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !TOLD.swap(true, Ordering::Relaxed) {
        log!("com: DirectPlay's NAT helper ({what}) left out: the game's port not reserved on the Internet box");
    }
}

/// Windows' own NAT helper DLL (DirectPlay's Windows feature loads it by name).
fn is_nat_helper_dll(name: &str) -> bool {
    let file = name.rsplit(['\\', '/']).next().unwrap_or(name);
    file.eq_ignore_ascii_case("dpnathlp.dll") || file.eq_ignore_ascii_case("dpnathlp")
}

/// `None` for a NAT helper DLL (ERROR_MOD_NOT_FOUND), else `orig`'s answer.
unsafe fn unless_nat_helper(name: String, orig: impl FnOnce() -> P) -> P {
    if is_nat_helper_dll(&name) {
        nat_helper_left_out(&name);
        unsafe { windows_sys::Win32::Foundation::SetLastError(126) };
        return std::ptr::null_mut();
    }
    orig()
}

fn is_directplay(clsid: &GUID) -> bool {
    DIRECTPLAY_CLASSES.iter().any(|c| {
        let g = GUID::from_u128(*c);
        g.data1 == clsid.data1 && g.data2 == clsid.data2 && g.data3 == clsid.data3 && g.data4 == clsid.data4
    })
}

pub fn init() {
    let Ok(dir) = std::env::var("WAL_RUNTIMES") else { return };
    if dir.trim().is_empty() || crate::registry::under_wine() {
        return;
    }
    // the game and its folder's DLLs, chained with the other CoCreateInstance hooks (the
    // DirectShow shims': an IAT hook of the executable alone was replaced by theirs, whose
    // original was the real function: HyperSports 2011 Remake's XAudio2 2.4 never served,
    // "[AMSPORTS] error")
    crate::late_hooks::hook("ole32.dll", "CoCreateInstance", co_create_instance as *const () as usize, &ORIG_CO_CREATE);
    log!("com: classes of the runtime DLLs in {dir} served to the game (XACT, XAudio2)");
    let path = std::env::var("PATH").unwrap_or_default();
    log!("com: PATH starts with {}", path.split(';').take(3).collect::<Vec<_>>().join(";"));
    if directplay_dir().is_some() {
        unsafe { hook_load_library(crate::iat::game_module()) };
        log!("com: DirectPlay from {}", directplay_dir().unwrap_or_default());
        watch_stub_loads();
        preload_imported_directplay();
    }
}

/// Windows' DirectPlay stubs (system folder: their load opens the "install an optional feature"
/// window) logged as they load, with their loader's return addresses.
fn watch_stub_loads() {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    #[repr(C)]
    struct Loaded {
        flags: u32,
        full_name: *const UnicodeString,
        base_name: *const UnicodeString,
        base: usize,
    }
    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum: u16,
        buffer: *const u16,
    }
    type Callback = unsafe extern "system" fn(u32, *const Loaded, *mut c_void);
    type Register = unsafe extern "system" fn(u32, Callback, *mut c_void, *mut *mut c_void) -> i32;

    unsafe extern "system" fn notified(reason: u32, data: *const Loaded, _context: *mut c_void) {
        let Some(data) = (unsafe { data.as_ref() }).filter(|_| reason == 1) else { return };
        let Some(name) = (unsafe { data.full_name.as_ref() }) else { return };
        let path = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name.buffer, name.length as usize / 2) });
        if !is_system_directplay_stub(&path) {
            return;
        }
        let mut frames = [std::ptr::null_mut::<c_void>(); 24];
        let n = unsafe { windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(0, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
        let callers: Vec<String> = frames[..n].iter().filter_map(|f| crate::crash::symbolize(*f as usize)).filter(|s| !s.to_ascii_lowercase().starts_with("ntdll")).take(8).collect();
        log!("com: Windows' DirectPlay stub {path} loaded, by {}", callers.join(" < "));
    }

    let ntdll = unsafe { GetModuleHandleA(c"ntdll.dll".as_ptr().cast()) };
    let Some(register) = (unsafe { GetProcAddress(ntdll, c"LdrRegisterDllNotification".as_ptr().cast()) }) else { return };
    let register: Register = unsafe { std::mem::transmute(register) };
    let mut cookie = std::ptr::null_mut();
    unsafe { register(0, notified, std::ptr::null_mut(), &mut cookie) };
}

/// A DirectPlay DLL of Windows' system folders (`System32`, `SysWOW64`): its stub.
fn is_system_directplay_stub(path: &str) -> bool {
    let l = path.to_ascii_lowercase().replace('/', "\\");
    let (dir, file) = l.rsplit_once('\\').unwrap_or(("", &l));
    let stem = file.strip_suffix(".dll").unwrap_or(file);
    (dir.ends_with("\\system32") || dir.ends_with("\\syswow64")) && DIRECTPLAY_DLLS.contains(&stem)
}

/// The DirectPlay DLLs the game's folder DLLs import (their import tables: Sega Rally 2's
/// MUSASHI\MGNetWk.dll imports DPLAYX.dll) loaded from the DirectPlay folder before them: the
/// loader binds those imports to the module already loaded, not to Windows' stub of the system
/// folder (its "install an optional feature" window, native Windows).
fn preload_imported_directplay() {
    let Some(dir) = game_dir() else { return };
    let mut wanted: Vec<&str> = Vec::new();
    for file in dlls_in(&dir, 1) {
        let Ok(data) = std::fs::read(&file) else { continue };
        for stem in directplay_imports(&pe_imports(&data)) {
            if !wanted.contains(&stem) {
                log!("com: {} imports {stem}.dll", file.display());
                wanted.push(stem);
            }
        }
        // loaded by name (`LoadLibrary("dpnhpast.dll")`): Virtools' dx7soundmanager.dll probes
        // the DirectX version with it (Veggie Blast: Windows' stub, its DirectPlay install
        // window over the game, the game stalled). A module of that name already loaded is the
        // one a bare-name load gets.
        for stem in directplay_names(&data) {
            if !wanted.contains(&stem) {
                log!("com: {} names {stem}.dll", file.display());
                wanted.push(stem);
            }
        }
    }
    for stem in wanted {
        if let Some(path) = directplay_path(stem) {
            let module = unsafe { load_ex_w(&path) };
            log!("com: {stem}.dll preloaded ({})", if module.is_null() { "failed" } else { "ok" });
        }
    }
}

fn game_dir() -> Option<std::path::PathBuf> {
    let mut buf = [0u16; 1024];
    let n = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let exe = std::path::PathBuf::from(String::from_utf16_lossy(&buf[..n]));
    exe.parent().map(|p| p.to_path_buf())
}

/// The `.dll` files of `dir` and of its subfolders down to `depth` levels.
fn dlls_in(dir: &std::path::Path, depth: u32) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    for e in entries.flatten() {
        let path = e.path();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            if depth > 0 {
                out.extend(dlls_in(&path, depth - 1));
            }
        } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) {
            out.push(path);
        }
    }
    out
}

/// The DirectPlay DLL stems among imported DLL names (`DPLAYX.dll` -> `dplayx`); the
/// DirectPlay DLLs themselves import each other and are not the game's.
fn directplay_imports(imports: &[String]) -> Vec<&'static str> {
    DIRECTPLAY_DLLS
        .iter()
        .copied()
        .filter(|stem| imports.iter().any(|i| i.to_ascii_lowercase().strip_suffix(".dll") == Some(stem)))
        .collect()
}

/// The DirectPlay DLLs a file names as text (`dpnhpast.dll`, any case, ANSI).
fn directplay_names(data: &[u8]) -> Vec<&'static str> {
    let lower: Vec<u8> = data.iter().map(u8::to_ascii_lowercase).collect();
    DIRECTPLAY_DLLS
        .iter()
        .copied()
        .filter(|stem| {
            let name = format!("{stem}.dll");
            lower.windows(name.len()).any(|w| w == name.as_bytes())
        })
        .collect()
}

/// The DLL names a PE file's import table lists (its file bytes); empty when it is not one.
fn pe_imports(data: &[u8]) -> Vec<String> {
    let u16_at = |at: usize| data.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let mut out = Vec::new();
    let Some(pe) = u32_at(0x3C) else { return out };
    if data.get(pe..pe + 4) != Some(b"PE\0\0") {
        return out;
    }
    let (Some(sections), Some(opt_size)) = (u16_at(pe + 6), u16_at(pe + 20)) else { return out };
    let opt = pe + 24;
    let dirs = match u16_at(opt) {
        Some(0x10b) => opt + 96,
        Some(0x20b) => opt + 112,
        _ => return out,
    };
    let table: Vec<(usize, usize, usize, usize)> = (0..sections)
        .filter_map(|i| {
            let at = opt + opt_size + i * 40;
            Some((u32_at(at + 12)?, u32_at(at + 8)?, u32_at(at + 16)?, u32_at(at + 20)?))
        })
        .collect();
    let offset = |rva: usize| table.iter().find(|(va, vs, rs, _)| rva >= *va && rva < va + (*vs).max(*rs)).map(|(va, _, _, raw)| rva - va + raw);
    let Some(mut at) = u32_at(dirs + 8).filter(|r| *r != 0).and_then(offset) else { return out };
    for _ in 0..512 {
        let Some(rva) = u32_at(at + 12).filter(|r| *r != 0) else { break };
        if let Some(start) = offset(rva) {
            if let Some(len) = data.get(start..).and_then(|d| d.iter().take(260).position(|b| *b == 0)) {
                out.push(String::from_utf8_lossy(&data[start..start + len]).into_owned());
            }
        }
        at += 20;
    }
    out
}

#[cfg(test)]
mod preload_tests {
    #[test]
    fn nat_helper_dll_by_name_or_path() {
        assert!(super::is_nat_helper_dll("dpnathlp.dll"));
        assert!(super::is_nat_helper_dll(r"C:\Windows\SysWOW64\DPNATHLP.DLL"));
        assert!(!super::is_nat_helper_dll("dpnet.dll"));
    }

    #[test]
    fn directplay_imports_found() {
        let imports = ["KERNEL32.dll".to_string(), "DPLAYX.dll".to_string(), "WSOCK32.dll".to_string()];
        assert_eq!(super::directplay_imports(&imports), vec!["dplayx"]);
        assert!(super::directplay_imports(&["user32.dll".to_string()]).is_empty());
    }

    #[test]
    fn directplay_names_found() {
        assert_eq!(super::directplay_names(b"Couldn't LoadLibrary\0DPNHPAST.DLL\0D3D8.DLL"), vec!["dpnhpast"]);
        assert!(super::directplay_names(b"dsound.dll").is_empty());
    }

    #[test]
    fn own_executable_imports_read() {
        let data = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let imports = super::pe_imports(&data);
        assert!(imports.iter().any(|i| i.eq_ignore_ascii_case("kernel32.dll")), "{imports:?}");
        assert!(super::pe_imports(b"not a PE file").is_empty());
    }
}

/// The runtimes' DirectPlay folder, when it has DirectPlay.
fn directplay_dir() -> Option<String> {
    let runtimes = std::env::var("WAL_RUNTIMES").ok()?;
    let dir = format!("{}\\directplay", runtimes.trim_end_matches(['\\', '/']));
    std::path::Path::new(&dir).join("dpnet.dll").is_file().then_some(dir)
}

/// A module's `LoadLibrary*` imports redirected for DirectPlay's DLLs.
unsafe fn hook_load_library(module: usize) {
    let hooks: [(&str, usize, &AtomicUsize); 4] = [
        ("LoadLibraryA", load_library_a as *const () as usize, &ORIG_LOAD_A),
        ("LoadLibraryW", load_library_w as *const () as usize, &ORIG_LOAD_W),
        ("LoadLibraryExA", load_library_ex_a as *const () as usize, &ORIG_LOAD_EX_A),
        ("LoadLibraryExW", load_library_ex_w as *const () as usize, &ORIG_LOAD_EX_W),
    ];
    for (name, f, orig) in hooks {
        if let Some(o) = unsafe { iat::hook_module(module, "kernel32.dll", name, f) } {
            // the first hooked module's original (kernel32's function) serves them all
            let _ = orig.compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed);
        }
    }
}

/// A DirectPlay DLL's `CreateProcessA/W`: its `dpnsvr.exe` (started to host a session) is the
/// folder's, not Windows' stub found first in the system folder (Chase H.Q. 2: NETWORK SYSTEM
/// ERROR).
unsafe fn hook_create_process(module: usize) {
    for (name, f, orig) in [
        ("CreateProcessA", create_process_a as *const () as usize, &ORIG_CREATE_PROCESS_A),
        ("CreateProcessW", create_process_w as *const () as usize, &ORIG_CREATE_PROCESS_W),
    ] {
        if let Some(o) = unsafe { iat::hook_module(module, "kernel32.dll", name, f) } {
            let _ = orig.compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed);
        }
    }
}

/// The DirectPlay server a command line starts (`dpnsvr.exe`, DirectPlay 8's; `dplaysvr.exe`,
/// DirectPlay 4's lobby server), by name or from the system folder (Windows' stubs: their
/// "install an optional feature" window), as its lowercase file name.
fn directplay_server(app: &str, command: &str) -> Option<&'static str> {
    let first = |t: &str| -> String {
        let t = t.trim();
        let token = match t.strip_prefix('"') {
            Some(rest) => rest.split('"').next().unwrap_or_default(),
            None => t.split(' ').next().unwrap_or_default(),
        };
        token.to_ascii_lowercase()
    };
    let target = if app.is_empty() { first(command) } else { first(app) };
    let file = target.rsplit(['\\', '/']).next().unwrap_or_default();
    ["dpnsvr.exe", "dplaysvr.exe"].into_iter().find(|s| *s == file)
}

/// The folder's DirectPlay server when `app` / `command` start one ([`directplay_server`]):
/// Chase H.Q. 2's `dpnsvr.exe` (NETWORK SYSTEM ERROR with Windows' stub), Sega Rally 2's
/// `dplaysvr.exe`.
fn dpnsvr_path(app: &str, command: &str) -> Option<String> {
    let server = directplay_server(app, command)?;
    let path = format!("{}\\{server}", directplay_dir()?);
    log!("com: {server} started as {path}");
    Some(path)
}

#[cfg(test)]
mod stub_tests {
    #[test]
    fn system_folder_directplay_only() {
        assert!(super::is_system_directplay_stub("C:\\WINDOWS\\SysWOW64\\DPLAYX.dll"));
        assert!(super::is_system_directplay_stub("C:\\Windows\\System32\\dpwsockx.dll"));
        assert!(!super::is_system_directplay_stub("C:\\windowslauncher\\runtimes\\x86\\directplay\\dplayx.dll"));
        assert!(!super::is_system_directplay_stub("C:\\Windows\\SysWOW64\\dsound.dll"));
    }
}

#[cfg(test)]
mod directplay_server_tests {
    use super::directplay_server;

    #[test]
    fn both_servers_by_name_or_path() {
        assert_eq!(directplay_server("", "dpnsvr.exe"), Some("dpnsvr.exe"));
        assert_eq!(directplay_server("C:\\Windows\\SysWOW64\\DPLAYSVR.EXE", ""), Some("dplaysvr.exe"));
        assert_eq!(directplay_server("", "\"C:\\Windows\\system32\\dplaysvr.exe\" /x"), Some("dplaysvr.exe"));
        assert_eq!(directplay_server("", "notdpnsvr.exe"), None);
        assert_eq!(directplay_server("", "game.exe dpnsvr.exe"), None);
    }
}

unsafe extern "system" fn create_process_a(app: *const u8, command: *mut u8, pa: P, ta: P, inherit: i32, flags: u32, env: P, dir: *const u8, si: P, pi: P) -> i32 {
    type F = unsafe extern "system" fn(*const u8, *mut u8, P, P, i32, u32, P, *const u8, P, P) -> i32;
    let orig: F = unsafe { std::mem::transmute(ORIG_CREATE_PROCESS_A.load(Ordering::Relaxed)) };
    if let Some(path) = dpnsvr_path(&ansi_str(app), &ansi_str(command)) {
        let path = std::ffi::CString::new(path).unwrap_or_default();
        return unsafe { orig(path.as_ptr().cast(), command, pa, ta, inherit, flags, env, dir, si, pi) };
    }
    unsafe { orig(app, command, pa, ta, inherit, flags, env, dir, si, pi) }
}

unsafe extern "system" fn create_process_w(app: *const u16, command: *mut u16, pa: P, ta: P, inherit: i32, flags: u32, env: P, dir: *const u16, si: P, pi: P) -> i32 {
    type F = unsafe extern "system" fn(*const u16, *mut u16, P, P, i32, u32, P, *const u16, P, P) -> i32;
    let orig: F = unsafe { std::mem::transmute(ORIG_CREATE_PROCESS_W.load(Ordering::Relaxed)) };
    if let Some(path) = dpnsvr_path(&wide_str(app), &wide_str(command)) {
        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        return unsafe { orig(path.as_ptr(), command, pa, ta, inherit, flags, env, dir, si, pi) };
    }
    unsafe { orig(app, command, pa, ta, inherit, flags, env, dir, si, pi) }
}

/// The DirectPlay folder's path for a DLL name of DirectPlay (`dpnhpast.dll`, `C:\..\dpnet`).
fn directplay_path(name: &str) -> Option<Vec<u16>> {
    let base = name.rsplit(['\\', '/']).next()?.to_ascii_lowercase();
    let stem = base.strip_suffix(".dll").unwrap_or(&base);
    if !DIRECTPLAY_DLLS.contains(&stem) {
        return None;
    }
    let path = format!("{}\\{stem}.dll", directplay_dir()?);
    log!("com: {name} loaded from the DirectPlay folder");
    Some(path.encode_utf16().chain([0]).collect())
}

fn wide_str(s: *const u16) -> String {
    if s.is_null() {
        return String::new();
    }
    let mut n = 0;
    while unsafe { *s.add(n) } != 0 {
        n += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(s, n) })
}

fn ansi_str(s: *const u8) -> String {
    if s.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(s.cast()) }.to_string_lossy().into_owned()
}

unsafe fn load_ex_w(path: &[u16]) -> P {
    let orig: unsafe extern "system" fn(*const u16, P, u32) -> P = unsafe { std::mem::transmute(ORIG_LOAD_EX_W.load(Ordering::Relaxed)) };
    let module = if ORIG_LOAD_EX_W.load(Ordering::Relaxed) != 0 {
        unsafe { orig(path.as_ptr(), std::ptr::null_mut(), windows_sys::Win32::System::LibraryLoader::LOAD_WITH_ALTERED_SEARCH_PATH) }
    } else {
        unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryExW(path.as_ptr(), std::ptr::null_mut(), windows_sys::Win32::System::LibraryLoader::LOAD_WITH_ALTERED_SEARCH_PATH) as P }
    };
    if !module.is_null() {
        // the DirectPlay DLLs load each other and create each other's classes
        unsafe { hook_load_library(module as usize) };
        unsafe { hook_create_process(module as usize) };
        unsafe { iat::hook_module(module as usize, "ole32.dll", "CoCreateInstance", co_create_instance as *const () as usize) };
    }
    module
}

unsafe extern "system" fn load_library_a(name: *const u8) -> P {
    if let Some(path) = directplay_path(&ansi_str(name)) {
        return unsafe { load_ex_w(&path) };
    }
    let orig: unsafe extern "system" fn(*const u8) -> P = unsafe { std::mem::transmute(ORIG_LOAD_A.load(Ordering::Relaxed)) };
    unsafe { unless_nat_helper(ansi_str(name), || orig(name)) }
}

unsafe extern "system" fn load_library_w(name: *const u16) -> P {
    if let Some(path) = directplay_path(&wide_str(name)) {
        return unsafe { load_ex_w(&path) };
    }
    let orig: unsafe extern "system" fn(*const u16) -> P = unsafe { std::mem::transmute(ORIG_LOAD_W.load(Ordering::Relaxed)) };
    unsafe { unless_nat_helper(wide_str(name), || orig(name)) }
}

unsafe extern "system" fn load_library_ex_a(name: *const u8, file: P, flags: u32) -> P {
    if let Some(path) = directplay_path(&ansi_str(name)) {
        return unsafe { load_ex_w(&path) };
    }
    let orig: unsafe extern "system" fn(*const u8, P, u32) -> P = unsafe { std::mem::transmute(ORIG_LOAD_EX_A.load(Ordering::Relaxed)) };
    unsafe { unless_nat_helper(ansi_str(name), || orig(name, file, flags)) }
}

unsafe extern "system" fn load_library_ex_w(name: *const u16, file: P, flags: u32) -> P {
    if let Some(path) = directplay_path(&wide_str(name)) {
        return unsafe { load_ex_w(&path) };
    }
    let orig: unsafe extern "system" fn(*const u16, P, u32) -> P = unsafe { std::mem::transmute(ORIG_LOAD_EX_W.load(Ordering::Relaxed)) };
    unsafe { unless_nat_helper(wide_str(name), || orig(name, file, flags)) }
}

/// The `DllGetClassObject` of each COM server DLL of the runtimes folder and of its DirectPlay
/// folder (loaded on first need).
fn servers(directplay: bool) -> &'static Mutex<Option<Vec<(String, usize)>>> {
    static RUNTIMES: Mutex<Option<Vec<(String, usize)>>> = Mutex::new(None);
    static DIRECTPLAY: Mutex<Option<Vec<(String, usize)>>> = Mutex::new(None);
    if directplay { &DIRECTPLAY } else { &RUNTIMES }
}

/// The COM server DLLs of `dirs`, as full paths: the folders in order (the game's own folder
/// before the loader's runtimes: the dump's DLLs first), in each the newest version first (a class
/// of several versions comes from the last one); a DLL name found in an earlier folder is skipped.
fn server_files(dirs: &[String], directplay: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut names: Vec<String> = entries
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| {
                let l = n.to_ascii_lowercase();
                l.ends_with(".dll") && (directplay || SERVERS.iter().any(|s| l.starts_with(s)))
            })
            .filter(|n| !seen.contains(&n.to_ascii_lowercase()))
            .collect();
        names.sort_by_key(|n| n.to_ascii_lowercase());
        names.reverse();
        for name in names {
            seen.push(name.to_ascii_lowercase());
            out.push(format!("{}\\{name}", dir.trim_end_matches(['\\', '/'])));
        }
    }
    out
}

fn load_servers(directplay: bool) -> Vec<(String, usize)> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
    let runtimes = std::env::var("WAL_RUNTIMES").unwrap_or_default();
    let dirs = if directplay {
        vec![format!("{}\\directplay", runtimes.trim_end_matches(['\\', '/']))]
    } else {
        // the dump's own XAudio2 / XACT DLLs (Exception's XAudio2_3.dll) before the runtimes'
        let game = game_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        vec![game, runtimes]
    };
    let files = server_files(&dirs, directplay);
    log!("com: {} COM server DLL(s) in {}", files.len(), dirs.join(", "));
    let mut out = Vec::new();
    for file in files {
        let path: Vec<u16> = file.encode_utf16().chain([0]).collect();
        let module = unsafe { LoadLibraryExW(path.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module.is_null() {
            continue;
        }
        // an XACT engine creates its XAudio2 object through its own CoCreateInstance
        unsafe { iat::hook_module(module as usize, "ole32.dll", "CoCreateInstance", co_create_instance as *const () as usize) };
        if directplay {
            unsafe { hook_load_library(module as usize) };
            unsafe { hook_create_process(module as usize) };
        }
        if let Some(get) = unsafe { GetProcAddress(module, c"DllGetClassObject".as_ptr().cast()) } {
            out.push((file, get as usize));
        }
    }
    out
}

#[cfg(test)]
mod server_files_tests {
    #[test]
    fn dump_folder_first() {
        let base = std::env::temp_dir().join(format!("wal-com-servers-{}", std::process::id()));
        let (game, runtimes) = (base.join("game"), base.join("runtimes"));
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(&runtimes).unwrap();
        for f in ["XAudio2_3.dll", "SDL.dll", "game.exe"] {
            std::fs::write(game.join(f), b"").unwrap();
        }
        for f in ["xaudio2_3.dll", "xaudio2_7.dll", "xactengine3_3.dll", "d3dx9_43.dll"] {
            std::fs::write(runtimes.join(f), b"").unwrap();
        }
        let dirs = [game.to_string_lossy().into_owned(), runtimes.to_string_lossy().into_owned()];
        let names: Vec<String> = super::server_files(&dirs, false).iter().map(|f| f.rsplit('\\').next().unwrap().to_string()).collect();
        // the dump's XAudio2_3 first, the runtimes' copy of it skipped, newest first in a folder
        assert_eq!(names, ["XAudio2_3.dll", "xaudio2_7.dll", "xactengine3_3.dll"]);
        assert!(super::server_files(&[base.join("none").to_string_lossy().into_owned()], false).is_empty());
        std::fs::remove_dir_all(&base).unwrap();
    }
}

/// The object of class `clsid` from the runtime DLLs, when one of them serves it.
unsafe fn create_local(directplay: bool, clsid: *const GUID, outer: P, iid: *const GUID, out: *mut P) -> Option<HRESULT> {
    if directplay {
        let c = unsafe { &*clsid };
        log!("com: DirectPlay class {:08x}-{:04x}-{:04x} asked", c.data1, c.data2, c.data3);
    }
    // copied, the lock released: a factory's object may create another class itself (an XACT
    // engine its XAudio2), through this function again
    let list = {
        let mut guard = servers(directplay).lock().unwrap_or_else(|e| e.into_inner());
        guard.get_or_insert_with(|| load_servers(directplay)).clone()
    };
    for (name, get) in list.iter() {
        let get: GetClassObjectFn = unsafe { std::mem::transmute(*get) };
        let mut factory: P = std::ptr::null_mut();
        if unsafe { get(clsid, &IID_ICLASS_FACTORY, &mut factory) } < 0 || factory.is_null() {
            continue;
        }
        // IClassFactory::CreateInstance, Release
        let vtable = unsafe { *(factory as *const *const usize) };
        let create: unsafe extern "system" fn(P, P, *const GUID, *mut P) -> HRESULT = unsafe { std::mem::transmute(*vtable.add(3)) };
        let release: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(*vtable.add(2)) };
        let hr = unsafe { create(factory, outer, iid, out) };
        unsafe { release(factory) };
        let c = unsafe { &*clsid };
        log!("com: class {:08x}-{:04x}-{:04x} from {name} -> {hr:#x}", c.data1, c.data2, c.data3);
        return Some(hr);
    }
    None
}

static ORIG_PEER_HOST: AtomicUsize = AtomicUsize::new(0);
static ORIG_SERVER_HOST: AtomicUsize = AtomicUsize::new(0);
type HostFn = unsafe extern "system" fn(P, *const u32, P, u32, P, P, P, u32) -> HRESULT;
const IID_IDIRECTPLAY8_PEER: u128 = 0x5102dacf_241b_11d3_aea7_006097b01411;
const IID_IDIRECTPLAY8_SERVER: u128 = 0x5102dace_241b_11d3_aea7_006097b01411;
/// DPN_APPLICATION_DESC's dwFlags: no DPNSVR (port enumeration helper) for the session.
const DPNSESSION_NODPNSVR: u32 = 0x40;

fn same_guid(a: &GUID, b: u128) -> bool {
    let b = GUID::from_u128(b);
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

/// `Host` (Peer slot 9, Server slot 13) of a DirectPlay 8 object made for interface `iid`.
unsafe fn hook_host(iid: *const GUID, object: P) {
    if iid.is_null() || object.is_null() {
        return;
    }
    let iid = unsafe { &*iid };
    let (slot, orig, replacement) = if same_guid(iid, IID_IDIRECTPLAY8_PEER) {
        (9, &ORIG_PEER_HOST, peer_host as *const () as usize)
    } else if same_guid(iid, IID_IDIRECTPLAY8_SERVER) {
        (13, &ORIG_SERVER_HOST, server_host as *const () as usize)
    } else {
        return;
    };
    if slot == 9 {
        unsafe { keep_peer(object) };
    }
    let entry = unsafe { (*(object as *const *mut usize)).add(slot) };
    if unsafe { entry.read() } == replacement {
        return;
    }
    let mut old = 0;
    unsafe {
        use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
        if VirtualProtect(entry.cast(), size_of::<usize>(), PAGE_READWRITE, &mut old) == 0 {
            return;
        }
        orig.store(entry.read(), Ordering::Relaxed);
        entry.write(replacement);
        VirtualProtect(entry.cast(), size_of::<usize>(), old, &mut old);
    }
    log!("com: DirectPlay 8 sessions hosted without dpnsvr");
}

unsafe fn host(orig: &AtomicUsize, this: P, desc: *const u32, devices: P, count: u32, security: P, credentials: P, context: P, flags: u32) -> HRESULT {
    let f: HostFn = unsafe { std::mem::transmute(orig.load(Ordering::Relaxed)) };
    // the descriptor copied (dwSize bytes), dwFlags with DPNSESSION_NODPNSVR
    let mut copy = Vec::new();
    let mut desc = desc;
    if !desc.is_null() {
        let size = unsafe { desc.read() } as usize;
        if (8..=0x400).contains(&size) {
            copy = unsafe { std::slice::from_raw_parts(desc, size.div_ceil(4)) }.to_vec();
            copy[1] |= DPNSESSION_NODPNSVR;
            desc = copy.as_ptr();
        }
    }
    let hr = unsafe { f(this, desc, devices, count, security, credentials, context, flags) };
    log!("com: DirectPlay 8 Host -> {hr:#x}");
    drop(copy);
    hr
}

unsafe extern "system" fn peer_host(this: P, desc: *const u32, devices: P, count: u32, security: P, credentials: P, context: P, flags: u32) -> HRESULT {
    unsafe { host(&ORIG_PEER_HOST, this, desc, devices, count, security, credentials, context, flags) }
}

unsafe extern "system" fn server_host(this: P, desc: *const u32, devices: P, count: u32, security: P, credentials: P, context: P, flags: u32) -> HRESULT {
    unsafe { host(&ORIG_SERVER_HOST, this, desc, devices, count, security, credentials, context, flags) }
}

unsafe extern "system" fn co_create_instance(clsid: *const GUID, outer: P, ctx: u32, iid: *const GUID, out: *mut P) -> HRESULT {
    let orig: CoCreateFn = unsafe { std::mem::transmute(ORIG_CO_CREATE.load(Ordering::Relaxed)) };
    if !clsid.is_null() && NAT_HELPER_CLASSES.iter().any(|&c| same_guid(unsafe { &*clsid }, c)) {
        nat_helper_left_out(if same_guid(unsafe { &*clsid }, NAT_HELPER_CLASSES[0]) { "UPnP" } else { "PAST" });
        if !out.is_null() {
            unsafe { *out = std::ptr::null_mut() };
        }
        return REGDB_E_CLASSNOTREG;
    }
    // DirectPlay: the real DLLs before Windows' stubs
    if !clsid.is_null() && !out.is_null() && is_directplay(unsafe { &*clsid }) {
        if let Some(local) = unsafe { create_local(true, clsid, outer, iid, out) } {
            if local >= 0 {
                unsafe { hook_host(iid, *out) };
            }
            return local;
        }
    }
    let hr = unsafe { orig(clsid, outer, ctx, iid, out) };
    // `WAL_COM_TRACE=1`: every class the game creates, and the result
    if !clsid.is_null() && std::env::var("WAL_COM_TRACE").is_ok_and(|v| v == "1") {
        let c = unsafe { &*clsid };
        log!("com: CoCreateInstance {:08x}-{:04x}-{:04x}-{:02x}{:02x} -> {hr:#x}", c.data1, c.data2, c.data3, c.data4[0], c.data4[1]);
    }
    if hr == REGDB_E_CLASSNOTREG && !clsid.is_null() && !out.is_null() {
        if let Some(local) = unsafe { create_local(false, clsid, outer, iid, out) } {
            return local;
        }
    }
    hr
}

// ------------------------------------------------------------------------------------------
// DirectPlay's sessions closed before the launcher ends the game
// ------------------------------------------------------------------------------------------
// A peer killed leaves its session without a word: the other cabinets notice only at
// DirectPlay's keep-alive, some 30 s in which their race stands still (Wacky Races: the next
// cabinet hosts only then). At the launcher's quit (`Message::Quit`) the peers alive are closed
// first. They are kept from their creation to their last Release (the peer vtable's Release
// slot), without a reference of their own; their Initialize's handler is wrapped so that none
// of the game's code runs once it ends (Close calls it: hosting anew, saving, quitting).

const CLSID_DIRECTPLAY8_PEER: u128 = 0x286f484d_375e_4458_a272_b138e2f80a6a;
static ORIG_PEER_CO_CREATE: AtomicUsize = AtomicUsize::new(0);

/// Linked, the DirectPlay 8 peers the game makes followed, wherever they come from (Wine's own
/// dpnet too: the runtimes' DirectPlay above is native Windows' only).
pub fn track_directplay_peers() {
    // the switch read (not `link::linked`: its master looked for later, by the game's payload)
    if std::env::var("WAL_LINK").is_ok_and(|v| v.trim() == "1") {
        crate::late_hooks::hook("ole32.dll", "CoCreateInstance", peer_co_create as *const () as usize, &ORIG_PEER_CO_CREATE);
    }
}

unsafe extern "system" fn peer_co_create(clsid: *const GUID, outer: P, ctx: u32, iid: *const GUID, out: *mut P) -> HRESULT {
    let orig: CoCreateFn = unsafe { std::mem::transmute(ORIG_PEER_CO_CREATE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(clsid, outer, ctx, iid, out) };
    if hr < 0 || clsid.is_null() || out.is_null() || unsafe { (*out).is_null() } || !same_guid(unsafe { &*clsid }, CLSID_DIRECTPLAY8_PEER) {
        return hr;
    }
    // the peer interface asked, or found from the object
    let object = unsafe { *out };
    if !iid.is_null() && same_guid(unsafe { &*iid }, IID_IDIRECTPLAY8_PEER) {
        unsafe { keep_peer(object) };
        return hr;
    }
    type QueryFn = unsafe extern "system" fn(P, *const GUID, *mut P) -> HRESULT;
    let query: QueryFn = unsafe { std::mem::transmute((*(object as *const *const usize)).read()) };
    let mut peer: P = std::ptr::null_mut();
    if unsafe { query(object, &GUID::from_u128(IID_IDIRECTPLAY8_PEER), &mut peer) } >= 0 && !peer.is_null() {
        unsafe { keep_peer(peer) };
        // kept without a reference of its own
        let release: RefFn = unsafe { std::mem::transmute((*(peer as *const *const usize)).add(PEER_RELEASE).read()) };
        unsafe { release(peer) };
    }
    hr
}

/// IDirectPlay8Peer's vtable slots.
const PEER_ADDREF: usize = 1;
const PEER_RELEASE: usize = 2;
const PEER_INITIALIZE: usize = 3;
const PEER_CLOSE: usize = 24;

static PEERS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static ORIG_PEER_ADDREF: AtomicUsize = AtomicUsize::new(0);
static ORIG_PEER_RELEASE: AtomicUsize = AtomicUsize::new(0);
static ORIG_PEER_INITIALIZE: AtomicUsize = AtomicUsize::new(0);
static ENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

type RefFn = unsafe extern "system" fn(P) -> u32;
type HandlerFn = unsafe extern "system" fn(P, u32, P) -> HRESULT;
type InitializeFn = unsafe extern "system" fn(P, P, Option<HandlerFn>, u32) -> HRESULT;

/// A vtable slot replaced; its original kept in `orig` (once: the vtable is shared).
unsafe fn patch_slot(object: P, slot: usize, orig: &AtomicUsize, replacement: usize) -> bool {
    let entry = unsafe { (*(object as *const *mut usize)).add(slot) };
    if unsafe { entry.read() } == replacement {
        return true;
    }
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let mut old = 0;
    if unsafe { VirtualProtect(entry.cast(), size_of::<usize>(), PAGE_READWRITE, &mut old) } == 0 {
        return false;
    }
    unsafe {
        orig.store(entry.read(), Ordering::Relaxed);
        entry.write(replacement);
        VirtualProtect(entry.cast(), size_of::<usize>(), old, &mut old);
    }
    true
}

/// A DirectPlay 8 peer the game made: kept, to be closed at the quit.
unsafe fn keep_peer(peer: P) {
    let mut peers = PEERS.lock().unwrap();
    let hooked = unsafe {
        patch_slot(peer, PEER_RELEASE, &ORIG_PEER_RELEASE, peer_release as *const () as usize)
            && patch_slot(peer, PEER_INITIALIZE, &ORIG_PEER_INITIALIZE, peer_initialize as *const () as usize)
    };
    if !hooked {
        log!("com: a DirectPlay peer not followed: its session not closed at the end");
        return;
    }
    ORIG_PEER_ADDREF.store(unsafe { (*(peer as *const *const usize)).add(PEER_ADDREF).read() }, Ordering::Relaxed);
    if !peers.contains(&(peer as usize)) {
        peers.push(peer as usize);
        log!("com: a DirectPlay peer followed: its session closed at the end");
    }
}

unsafe extern "system" fn peer_release(this: P) -> u32 {
    let addref: RefFn = unsafe { std::mem::transmute(ORIG_PEER_ADDREF.load(Ordering::Relaxed)) };
    let release: RefFn = unsafe { std::mem::transmute(ORIG_PEER_RELEASE.load(Ordering::Relaxed)) };
    let mut peers = PEERS.lock().unwrap();
    let Some(at) = peers.iter().position(|&p| p == this as usize) else {
        drop(peers);
        return unsafe { release(this) };
    };
    // its count read without the last Release: that one made outside the lock, the peer no
    // longer kept (never closed while it is destroyed)
    unsafe { addref(this) };
    if unsafe { release(this) } > 1 {
        let left = unsafe { release(this) };
        return left;
    }
    peers.swap_remove(at);
    drop(peers);
    unsafe { release(this) }
}

/// The game's message handler and context, wrapped.
struct GameHandler {
    context: P,
    handler: HandlerFn,
}

unsafe extern "system" fn peer_handler(context: P, id: u32, message: P) -> HRESULT {
    if ENDING.load(Ordering::Acquire) {
        return 0; // DPN_OK: a received buffer given back at once
    }
    // the session's changes logged (DPN_MSGID_*): when the other cabinets come and go
    let change = match id {
        0xffff0007 => Some("a player joined"),
        0xffff0009 => Some("a player left"),
        0xffff000d => Some("the host migrated"),
        0xffff0016 => Some("the session ended"),
        _ => None,
    };
    if let Some(change) = change {
        log!("com: DirectPlay: {change}");
    }
    let game = unsafe { &*(context as *const GameHandler) };
    unsafe { (game.handler)(game.context, id, message) }
}

unsafe extern "system" fn peer_initialize(this: P, context: P, handler: Option<HandlerFn>, flags: u32) -> HRESULT {
    let orig: InitializeFn = unsafe { std::mem::transmute(ORIG_PEER_INITIALIZE.load(Ordering::Relaxed)) };
    let Some(handler) = handler else { return unsafe { orig(this, context, None, flags) } };
    // never freed: a few bytes per Initialize
    let game = Box::into_raw(Box::new(GameHandler { context, handler }));
    unsafe { orig(this, game.cast(), Some(peer_handler), flags) }
}

/// The DirectPlay peers alive closed (the game about to be ended): on another thread, waited
/// for 2 s at most (Close waits for the handlers running, which may wait for a lock of the
/// game's held elsewhere).
pub fn close_directplay() {
    let peers: Vec<usize> = {
        let peers = PEERS.lock().unwrap();
        let addref = ORIG_PEER_ADDREF.load(Ordering::Relaxed);
        if peers.is_empty() || addref == 0 {
            return;
        }
        let addref: RefFn = unsafe { std::mem::transmute(addref) };
        peers.iter().inspect(|&&p| unsafe { _ = addref(p as P) }).copied().collect()
    };
    ENDING.store(true, Ordering::Release);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for peer in peers {
            type CloseFn = unsafe extern "system" fn(P, u32) -> HRESULT;
            let close: CloseFn = unsafe { std::mem::transmute((*(peer as *const *const usize)).add(PEER_CLOSE).read()) };
            let hr = unsafe { close(peer as P, 0) };
            log!("com: DirectPlay's session closed before the end ({hr:#x})");
            let release: RefFn = unsafe { std::mem::transmute(ORIG_PEER_RELEASE.load(Ordering::Relaxed)) };
            unsafe { release(peer as P) };
        }
        let _ = tx.send(());
    });
    if rx.recv_timeout(std::time::Duration::from_secs(2)).is_err() {
        log!("com: DirectPlay's sessions not closed within 2 s");
    }
}
