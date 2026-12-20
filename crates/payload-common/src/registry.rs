//! Registry redirect on native Windows: `HKEY_LOCAL_MACHINE` keys a game or the payload cannot
//! write (no administrator) live in `HKCU\Software\WindowsArcadeLoader\HKLM` instead, as Wine's
//! prefix gave every game a writable HKLM of its own.
//!
//! * Opening an HKLM key looks in the redirect first, then in the real HKLM; a real key opened
//!   for writing without the right to is copied into the redirect (`RegCopyTreeW`) and that copy
//!   returned.
//! * Creating an HKLM key: the redirect's when it has it, else the real one, else (access denied)
//!   a copy in the redirect.
//! * `RegGetValue` of an HKLM subkey's value (a key path and a value in one call, no key opened
//!   through the hooks above): the redirect's value first, then the real HKLM's (Initial D THE
//!   ARCADE's `PlatformName`, written by amdaemon into the redirect: "Platform: Unknown", error
//!   0032 "Main board Malfunctioning").
//!
//! * A .NET program's registry calls (`Microsoft.Win32.RegistryKey`: P/Invokes the runtime finds
//!   by `GetProcAddress`, no import a hook replaces): the runtime's own `GetProcAddress`
//!   (`clr.dll`, `mscorwks.dll`, hooked as it loads) answers the hooks (Need for Speed
//!   Underground's data engine read its key in the PC's HKLM, found nothing, the shell quit),
//!   and the payload's other hooks (`late_hooks::replacement`: the file redirects).
//!
//! The redirect has no 32/64-bit views (`Wow6432Node`): a game sees one registry, as the
//! launcher's imported `.reg` files (`win/host.rs`, rewritten to the same key). Off under Wine
//! (its prefix is writable) and with `WAL_REGISTRY_REDIRECT=0` (an administrator wanting the
//! real HKLM).

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows_sys::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};

use crate::log;

const ERROR_ACCESS_DENIED: u32 = 5;
/// `MAXIMUM_ALLOWED`, the access of `RegOpenKey` / `RegCreateKey`.
const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
const ROOT: &str = "Software\\WindowsArcadeLoader\\HKLM";

type OpenExW = unsafe extern "system" fn(HKEY, *const u16, u32, u32, *mut HKEY) -> u32;
type CreateExW = unsafe extern "system" fn(HKEY, *const u16, u32, *const u16, u32, u32, *const c_void, *mut HKEY, *mut u32) -> u32;
type CopyTreeW = unsafe extern "system" fn(HKEY, *const u16, HKEY) -> u32;
type CloseKey = unsafe extern "system" fn(HKEY) -> u32;

static ORIG_OPEN_EX_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_EX_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_OPEN_EX_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_EX_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_OPEN_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_OPEN_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET_VALUE_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET_VALUE_A: AtomicUsize = AtomicUsize::new(0);

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
/// `RRF_SUBKEY_WOW6464KEY | RRF_SUBKEY_WOW6432KEY`: `RegGetValue`'s view flags.
const RRF_VIEWS: u32 = 0x0001_0000 | 0x0002_0000;

/// `advapi32!name`.
fn export(name: &str) -> usize {
    let name = format!("{name}\0");
    unsafe {
        let mut module = GetModuleHandleA(c"advapi32.dll".as_ptr().cast());
        if module.is_null() {
            module = windows_sys::Win32::System::LibraryLoader::LoadLibraryA(c"advapi32.dll".as_ptr().cast());
        }
        GetProcAddress(module, name.as_ptr()).map_or(0, |f| f as usize)
    }
}

/// The real `RegOpenKeyExW` / `RegCreateKeyExW` (the original below the hooks).
fn open_ex_w() -> OpenExW {
    let mut f = ORIG_OPEN_EX_W.load(Ordering::Relaxed);
    if f == 0 {
        f = export("RegOpenKeyExW");
    }
    unsafe { std::mem::transmute::<usize, OpenExW>(f) }
}

fn create_ex_w() -> CreateExW {
    let mut f = ORIG_CREATE_EX_W.load(Ordering::Relaxed);
    if f == 0 {
        f = export("RegCreateKeyExW");
    }
    unsafe { std::mem::transmute::<usize, CreateExW>(f) }
}

fn close(key: HKEY) {
    let f = export("RegCloseKey");
    if f != 0 {
        unsafe { std::mem::transmute::<usize, CloseKey>(f)(key) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// The redirect's root key (created once).
fn root() -> Option<HKEY> {
    static ROOT_KEY: OnceLock<usize> = OnceLock::new();
    let key = *ROOT_KEY.get_or_init(|| {
        let mut key: HKEY = std::ptr::null_mut();
        let st = unsafe { create_ex_w()(HKEY_CURRENT_USER, wide(ROOT).as_ptr(), 0, std::ptr::null(), 0, KEY_READ | 0x20006 /* KEY_WRITE */, std::ptr::null(), &mut key, std::ptr::null_mut()) };
        if st == 0 { key as usize } else { 0 }
    });
    (key != 0).then_some(key as HKEY)
}

fn is_hklm(key: HKEY) -> bool {
    key == HKEY_LOCAL_MACHINE
}

/// Access rights without the view flags (the redirect has no views).
fn no_view(sam: u32) -> u32 {
    sam & !(KEY_WOW64_32KEY | KEY_WOW64_64KEY)
}

/// A copy of the real `sub` key (if any) in the redirect, opened with `sam`.
unsafe fn redirected_copy(sub: *const u16, options: u32, sam: u32, out: *mut HKEY, disposition: *mut u32) -> u32 {
    let Some(root) = root() else { return ERROR_ACCESS_DENIED };
    let st = unsafe { create_ex_w()(root, sub, 0, std::ptr::null(), options, no_view(sam) | KEY_READ | 0x20006, std::ptr::null(), out, disposition) };
    if st != 0 {
        return st;
    }
    let mut real: HKEY = std::ptr::null_mut();
    if unsafe { open_ex_w()(HKEY_LOCAL_MACHINE, sub, 0, KEY_READ | (sam & (KEY_WOW64_32KEY | KEY_WOW64_64KEY)), &mut real) } == 0 {
        let copy = export("RegCopyTreeW");
        if copy != 0 {
            unsafe { std::mem::transmute::<usize, CopyTreeW>(copy)(real, std::ptr::null(), *out) };
        }
        close(real);
    }
    log!("registry: HKLM\\{} redirected to HKCU\\{ROOT}", unsafe { text(sub) });
    0
}

unsafe fn text(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    while unsafe { *p.add(n) } != 0 {
        n += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
}

/// `Software\Classes\...`: COM classes, the user's own ones (`HKCU\Software\Classes`, merged
/// into `HKEY_CLASSES_ROOT`) instead of the redirect, which COM never reads (PGA TOUR Golf's
/// cabinet database ProgIDs: the pages' `new ActiveXObject` failed); as the launcher's `.reg`
/// imports.
unsafe fn user_classes(sub: *const u16) -> bool {
    const PREFIX: &str = "software\\classes";
    let path = unsafe { text(sub) }.to_ascii_lowercase();
    path.starts_with(PREFIX) && matches!(path.as_bytes().get(PREFIX.len()), None | Some(b'\\'))
}

unsafe extern "system" fn reg_open_key_ex_w(key: HKEY, sub: *const u16, options: u32, sam: u32, out: *mut HKEY) -> u32 {
    let real = open_ex_w();
    if !is_hklm(key) || sub.is_null() {
        return unsafe { real(key, sub, options, sam, out) };
    }
    if unsafe { user_classes(sub) } && unsafe { real(HKEY_CURRENT_USER, sub, options, no_view(sam), out) } == 0 {
        return 0;
    }
    if let Some(root) = root()
        && unsafe { real(root, sub, options, no_view(sam), out) } == 0
    {
        return 0;
    }
    let st = unsafe { real(key, sub, options, sam, out) };
    if st != ERROR_ACCESS_DENIED {
        return st;
    }
    unsafe { redirected_copy(sub, 0, sam, out, std::ptr::null_mut()) }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn reg_create_key_ex_w(
    key: HKEY, sub: *const u16, reserved: u32, class: *const u16, options: u32, sam: u32, sa: *const c_void, out: *mut HKEY, disposition: *mut u32,
) -> u32 {
    let real = create_ex_w();
    if !is_hklm(key) || sub.is_null() {
        return unsafe { real(key, sub, reserved, class, options, sam, sa, out, disposition) };
    }
    if unsafe { user_classes(sub) } {
        return unsafe { real(HKEY_CURRENT_USER, sub, reserved, class, options, no_view(sam), sa, out, disposition) };
    }
    if let Some(root) = root()
        && unsafe { open_ex_w()(root, sub, 0, no_view(sam), out) } == 0
    {
        if !disposition.is_null() {
            unsafe { *disposition = 2 }; // REG_OPENED_EXISTING_KEY
        }
        return 0;
    }
    let st = unsafe { real(key, sub, reserved, class, options, sam, sa, out, disposition) };
    if st != ERROR_ACCESS_DENIED {
        return st;
    }
    unsafe { redirected_copy(sub, options, sam, out, disposition) }
}

/// An ANSI path in UTF-16 (the ANSI code page).
fn ansi_to_wide(p: *const u8) -> Option<Vec<u16>> {
    use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
    if p.is_null() {
        return None;
    }
    let n = unsafe { MultiByteToWideChar(CP_ACP, 0, p, -1, std::ptr::null_mut(), 0) };
    let mut out = vec![0u16; n.max(1) as usize];
    unsafe { MultiByteToWideChar(CP_ACP, 0, p, -1, out.as_mut_ptr(), n) };
    Some(out)
}

unsafe fn orig<F: Copy>(slot: &AtomicUsize, name: &str) -> F {
    let mut f = slot.load(Ordering::Relaxed);
    if f == 0 {
        f = export(name);
    }
    unsafe { std::mem::transmute_copy(&f) }
}

unsafe extern "system" fn reg_open_key_ex_a(key: HKEY, sub: *const u8, options: u32, sam: u32, out: *mut HKEY) -> u32 {
    if !is_hklm(key) || sub.is_null() {
        let f: unsafe extern "system" fn(HKEY, *const u8, u32, u32, *mut HKEY) -> u32 = unsafe { orig(&ORIG_OPEN_EX_A, "RegOpenKeyExA") };
        return unsafe { f(key, sub, options, sam, out) };
    }
    let w = ansi_to_wide(sub).unwrap_or_else(|| vec![0]);
    unsafe { reg_open_key_ex_w(key, w.as_ptr(), options, sam, out) }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn reg_create_key_ex_a(
    key: HKEY, sub: *const u8, reserved: u32, class: *const u8, options: u32, sam: u32, sa: *const c_void, out: *mut HKEY, disposition: *mut u32,
) -> u32 {
    if !is_hklm(key) || sub.is_null() {
        let f: unsafe extern "system" fn(HKEY, *const u8, u32, *const u8, u32, u32, *const c_void, *mut HKEY, *mut u32) -> u32 =
            unsafe { orig(&ORIG_CREATE_EX_A, "RegCreateKeyExA") };
        return unsafe { f(key, sub, reserved, class, options, sam, sa, out, disposition) };
    }
    let w = ansi_to_wide(sub).unwrap_or_else(|| vec![0]);
    let c = ansi_to_wide(class);
    unsafe { reg_create_key_ex_w(key, w.as_ptr(), reserved, c.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()), options, sam, sa, out, disposition) }
}

unsafe extern "system" fn reg_open_key_w(key: HKEY, sub: *const u16, out: *mut HKEY) -> u32 {
    if !is_hklm(key) || sub.is_null() {
        let f: unsafe extern "system" fn(HKEY, *const u16, *mut HKEY) -> u32 = unsafe { orig(&ORIG_OPEN_W, "RegOpenKeyW") };
        return unsafe { f(key, sub, out) };
    }
    unsafe { reg_open_key_ex_w(key, sub, 0, MAXIMUM_ALLOWED, out) }
}

unsafe extern "system" fn reg_open_key_a(key: HKEY, sub: *const u8, out: *mut HKEY) -> u32 {
    if !is_hklm(key) || sub.is_null() {
        let f: unsafe extern "system" fn(HKEY, *const u8, *mut HKEY) -> u32 = unsafe { orig(&ORIG_OPEN_A, "RegOpenKeyA") };
        return unsafe { f(key, sub, out) };
    }
    unsafe { reg_open_key_ex_a(key, sub, 0, MAXIMUM_ALLOWED, out) }
}

unsafe extern "system" fn reg_create_key_w(key: HKEY, sub: *const u16, out: *mut HKEY) -> u32 {
    if !is_hklm(key) || sub.is_null() {
        let f: unsafe extern "system" fn(HKEY, *const u16, *mut HKEY) -> u32 = unsafe { orig(&ORIG_CREATE_W, "RegCreateKeyW") };
        return unsafe { f(key, sub, out) };
    }
    unsafe { reg_create_key_ex_w(key, sub, 0, std::ptr::null(), 0, MAXIMUM_ALLOWED, std::ptr::null(), out, std::ptr::null_mut()) }
}

unsafe extern "system" fn reg_create_key_a(key: HKEY, sub: *const u8, out: *mut HKEY) -> u32 {
    if !is_hklm(key) || sub.is_null() {
        let f: unsafe extern "system" fn(HKEY, *const u8, *mut HKEY) -> u32 = unsafe { orig(&ORIG_CREATE_A, "RegCreateKeyA") };
        return unsafe { f(key, sub, out) };
    }
    unsafe { reg_create_key_ex_a(key, sub, 0, std::ptr::null(), 0, MAXIMUM_ALLOWED, std::ptr::null(), out, std::ptr::null_mut()) }
}

type GetValueW = unsafe extern "system" fn(HKEY, *const u16, *const u16, u32, *mut u32, *mut c_void, *mut u32) -> u32;
type GetValueA = unsafe extern "system" fn(HKEY, *const u8, *const u8, u32, *mut u32, *mut c_void, *mut u32) -> u32;

/// A `RegGetValue` status of the redirect that is the answer: anything but its key or value
/// missing (then the real HKLM's).
fn redirect_answers(status: u32) -> bool {
    status != ERROR_FILE_NOT_FOUND && status != ERROR_PATH_NOT_FOUND
}

/// `RegGetValue`'s flags in the redirect (it has no views).
fn get_flags_no_view(flags: u32) -> u32 {
    flags & !RRF_VIEWS
}

/// `RegGetValue` of an HKLM subkey: the redirect's value first. `get(root, flags)` reads from a
/// root key; the size in and out (`size`) is restored before the real HKLM is read.
unsafe fn get_value(key: HKEY, has_sub: bool, flags: u32, size: *mut u32, classes: bool, get: &dyn Fn(HKEY, u32) -> u32) -> u32 {
    if !is_hklm(key) || !has_sub {
        return get(key, flags);
    }
    let asked = if size.is_null() { 0 } else { unsafe { *size } };
    let mut roots = Vec::with_capacity(2);
    if classes {
        roots.push(HKEY_CURRENT_USER);
    }
    if let Some(root) = root() {
        roots.push(root);
    }
    for root in roots {
        let st = get(root, get_flags_no_view(flags));
        if redirect_answers(st) {
            return st;
        }
        if !size.is_null() {
            unsafe { *size = asked };
        }
    }
    get(key, flags)
}

unsafe extern "system" fn reg_get_value_w(key: HKEY, sub: *const u16, value: *const u16, flags: u32, ty: *mut u32, data: *mut c_void, size: *mut u32) -> u32 {
    let real: GetValueW = unsafe { orig(&ORIG_GET_VALUE_W, "RegGetValueW") };
    let has_sub = !sub.is_null() && unsafe { *sub } != 0;
    let classes = has_sub && unsafe { user_classes(sub) };
    unsafe { get_value(key, has_sub, flags, size, classes, &|root, flags| real(root, sub, value, flags, ty, data, size)) }
}

unsafe extern "system" fn reg_get_value_a(key: HKEY, sub: *const u8, value: *const u8, flags: u32, ty: *mut u32, data: *mut c_void, size: *mut u32) -> u32 {
    let real: GetValueA = unsafe { orig(&ORIG_GET_VALUE_A, "RegGetValueA") };
    let has_sub = !sub.is_null() && unsafe { *sub } != 0;
    let classes = has_sub && ansi_to_wide(sub).is_some_and(|w| unsafe { user_classes(w.as_ptr()) });
    unsafe { get_value(key, has_sub, flags, size, classes, &|root, flags| real(root, sub, value, flags, ty, data, size)) }
}

#[cfg(test)]
mod get_value_tests {
    use super::{get_flags_no_view, redirect_answers};

    #[test]
    fn redirect_value_wins_unless_missing() {
        assert!(redirect_answers(0));
        assert!(redirect_answers(234)); // ERROR_MORE_DATA: the size of the redirect's value
        assert!(redirect_answers(5));
        assert!(!redirect_answers(2));
        assert!(!redirect_answers(3));
    }

    #[test]
    fn views_dropped_in_the_redirect() {
        // RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY -> RRF_RT_REG_SZ
        assert_eq!(get_flags_no_view(0x0000_0002 | 0x0001_0000), 0x0000_0002);
        assert_eq!(get_flags_no_view(0x2000_ffff | 0x0002_0000), 0x2000_ffff);
    }
}

/// `RegCreateKeyExA` of an HKLM key for the payload itself, through the redirect on Windows
/// (its own calls are not hooked: written without administrator rights they went to UAC's
/// VirtualStore, beside the keys the game's hooked reads find: Need for Speed's race "Corrupted
/// files or registry"). Under Wine (or with the redirect off) the real function.
///
/// # Safety
/// As `RegCreateKeyExA`.
#[allow(clippy::too_many_arguments)]
pub unsafe fn create_key_ex_a(
    key: HKEY, sub: *const u8, reserved: u32, class: *const u8, options: u32, sam: u32, sa: *const c_void, out: *mut HKEY, disposition: *mut u32,
) -> u32 {
    if under_wine() || std::env::var("WAL_REGISTRY_REDIRECT").is_ok_and(|v| v.trim() == "0") || root().is_none() {
        let f: unsafe extern "system" fn(HKEY, *const u8, u32, *const u8, u32, u32, *const c_void, *mut HKEY, *mut u32) -> u32 =
            unsafe { orig(&ORIG_CREATE_EX_A, "RegCreateKeyExA") };
        return unsafe { f(key, sub, reserved, class, options, sam, sa, out, disposition) };
    }
    unsafe { reg_create_key_ex_a(key, sub, reserved, class, options, sam, sa, out, disposition) }
}

/// Running under Wine (`ntdll!wine_get_version`).
pub fn under_wine() -> bool {
    unsafe {
        let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
        !ntdll.is_null() && GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast()).is_some()
    }
}

/// Installs the redirect (native Windows only), in the game's modules and the payload's own.
pub fn init() {
    if under_wine() || std::env::var("WAL_REGISTRY_REDIRECT").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let hooks: [(&'static str, usize, &'static AtomicUsize); 10] = [
            ("RegOpenKeyExW", reg_open_key_ex_w as *const () as usize, &ORIG_OPEN_EX_W),
            ("RegCreateKeyExW", reg_create_key_ex_w as *const () as usize, &ORIG_CREATE_EX_W),
            ("RegOpenKeyExA", reg_open_key_ex_a as *const () as usize, &ORIG_OPEN_EX_A),
            ("RegCreateKeyExA", reg_create_key_ex_a as *const () as usize, &ORIG_CREATE_EX_A),
            ("RegOpenKeyW", reg_open_key_w as *const () as usize, &ORIG_OPEN_W),
            ("RegOpenKeyA", reg_open_key_a as *const () as usize, &ORIG_OPEN_A),
            ("RegCreateKeyW", reg_create_key_w as *const () as usize, &ORIG_CREATE_W),
            ("RegCreateKeyA", reg_create_key_a as *const () as usize, &ORIG_CREATE_A),
            ("RegGetValueW", reg_get_value_w as *const () as usize, &ORIG_GET_VALUE_W),
            ("RegGetValueA", reg_get_value_a as *const () as usize, &ORIG_GET_VALUE_A),
        ];
        // the originals first: the redirect's own calls never go through a hook
        for (name, _, orig) in &hooks {
            orig.store(export(name), Ordering::Relaxed);
        }
        let own = own_module();
        for (name, f, orig) in hooks {
            crate::late_hooks::hook("advapi32.dll", name, f, orig);
            if own != 0 {
                unsafe { crate::iat::hook_module(own, "advapi32.dll", name, f) };
            }
        }
        HOOKED.set(hooks.iter().map(|&(n, f, o)| (n, f, o)).collect()).ok();
        watch_runtime();
        log!("registry: HKLM writes without rights go to HKCU\\{ROOT}");
    });
}

/// The redirect's hooks: (function, hook, original).
static HOOKED: OnceLock<Vec<(&'static str, usize, &'static AtomicUsize)>> = OnceLock::new();
/// The .NET runtime's `GetProcAddress` (its import, before the hook).
static RUNTIME_GET_PROC: AtomicUsize = AtomicUsize::new(0);

/// Whether a module is a .NET runtime that resolves P/Invokes (CLR 4, CLR 2 / 1.x).
fn is_runtime(base_name: &str) -> bool {
    let name = base_name.to_ascii_lowercase();
    name == "clr.dll" || name == "mscorwks.dll" || name == "mscorsvr.dll"
}

/// The hook answering `name`, when `found` is that function's original (advapi32's).
fn answer(name: &[u8], found: usize, hooks: &[(&str, usize, usize)]) -> Option<usize> {
    hooks.iter().find(|(n, _, orig)| n.as_bytes() == name && *orig == found).map(|&(_, f, _)| f)
}

unsafe extern "system" fn runtime_get_proc_address(module: *mut c_void, name: *const u8) -> usize {
    let real: unsafe extern "system" fn(*mut c_void, *const u8) -> usize = unsafe { std::mem::transmute(RUNTIME_GET_PROC.load(Ordering::Relaxed)) };
    let found = unsafe { real(module, name) };
    if found == 0 || (name as usize) < 0x10000 {
        return found;
    }
    let Some(hooks) = HOOKED.get() else { return found };
    let current: Vec<(&str, usize, usize)> = hooks.iter().map(|&(n, f, o)| (n, f, o.load(Ordering::Relaxed))).collect();
    let n = unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes();
    match answer(n, found, &current) {
        Some(f) => {
            static LOGGED: AtomicUsize = AtomicUsize::new(0);
            if LOGGED.fetch_add(1, Ordering::Relaxed) < 12 {
                log!("registry: the .NET runtime's {} the redirect's", String::from_utf8_lossy(n));
            }
            f
        }
        // the payload's other hooks (the file redirects: `late_hooks::replacement`)
        None => match crate::late_hooks::replacement(n, found) {
            Some(f) => {
                static LOGGED: AtomicUsize = AtomicUsize::new(0);
                if LOGGED.fetch_add(1, Ordering::Relaxed) < 12 {
                    log!("late hooks: the .NET runtime's {} the payload's", String::from_utf8_lossy(n));
                }
                f
            }
            None => found,
        },
    }
}

/// The runtime's `GetProcAddress` hooked (once).
fn hook_runtime(base: usize, name: &str) {
    if let Some(o) = unsafe { crate::iat::hook_module(base, "kernel32.dll", "GetProcAddress", runtime_get_proc_address as *const () as usize) } {
        if o != runtime_get_proc_address as *const () as usize {
            let _ = RUNTIME_GET_PROC.compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed);
            log!("registry: {name}'s P/Invokes go through the redirect");
        }
    }
}

/// The process's modules: (base, path).
fn loaded_modules() -> Vec<(usize, String)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32};
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut modules = Vec::new();
    let mut entry: MODULEENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<MODULEENTRY32W>() as u32;
    let mut ok = unsafe { Module32FirstW(snapshot, &mut entry) };
    while ok != 0 {
        let n = entry.szExePath.iter().position(|&c| c == 0).unwrap_or(entry.szExePath.len());
        modules.push((entry.modBaseAddr as usize, String::from_utf16_lossy(&entry.szExePath[..n])));
        ok = unsafe { Module32NextW(snapshot, &mut entry) };
    }
    unsafe { CloseHandle(snapshot) };
    modules
}

/// Whether a module's path is in the loader's runtimes folder (`WAL_RUNTIMES`).
fn in_runtimes(path: &str, runtimes: &str) -> bool {
    let runtimes = runtimes.trim_end_matches('\\').to_ascii_lowercase();
    let path = path.strip_prefix("\\\\?\\").unwrap_or(path).to_ascii_lowercase();
    !runtimes.is_empty() && path.strip_prefix(&runtimes).is_some_and(|rest| rest.starts_with('\\'))
}

/// A DLL of the loader's runtimes folder: its registry calls through the redirect. The keys an
/// installer would have written in HKLM (the .NET Framework 1.1's assembly cache,
/// `Software\Microsoft\Fusion\CacheLocation`) live in the redirect, nothing is installed in
/// Windows.
fn hook_registry_imports(base: usize, name: &str) {
    let Some(hooks) = HOOKED.get() else { return };
    let mut n = 0;
    for &(function, f, _) in hooks {
        let hooked = unsafe { crate::iat::hook_module(base, "advapi32.dll", function, f) }.is_some()
            || unsafe { crate::iat::hook_delay_module(base, "advapi32.dll", function, f) }.is_some();
        if hooked {
            n += 1;
        }
    }
    if n > 0 {
        log!("registry: {name} (loader runtime) through the redirect ({n} imports)");
    }
}

/// The .NET runtime hooked when it is loaded, or as it loads (`LdrRegisterDllNotification`,
/// before its `DllMain`).
fn watch_runtime() {
    #[repr(C)]
    struct Unicode {
        length: u16,
        maximum: u16,
        buffer: *const u16,
    }
    #[repr(C)]
    struct Loaded {
        flags: u32,
        full_name: *const Unicode,
        base_name: *const Unicode,
        base: usize,
    }
    type Callback = unsafe extern "system" fn(u32, *const Loaded, *mut c_void);
    type Register = unsafe extern "system" fn(u32, Callback, *mut c_void, *mut *mut c_void) -> i32;

    unsafe extern "system" fn notified(reason: u32, data: *const Loaded, _context: *mut c_void) {
        let Some(data) = (unsafe { data.as_ref() }).filter(|_| reason == 1) else { return };
        let Some(name) = (unsafe { data.base_name.as_ref() }) else { return };
        let wide = unsafe { std::slice::from_raw_parts(name.buffer, name.length as usize / 2) };
        let name = String::from_utf16_lossy(wide);
        if is_runtime(&name) {
            hook_runtime(data.base, &name);
        }
        if let Some(full) = unsafe { data.full_name.as_ref() } {
            let full = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(full.buffer, full.length as usize / 2) });
            if std::env::var("WAL_RUNTIMES").is_ok_and(|r| in_runtimes(&full, &r)) {
                hook_registry_imports(data.base, &name);
            }
        }
    }

    for name in ["clr.dll", "mscorwks.dll", "mscorsvr.dll"] {
        let c = std::ffi::CString::new(name).unwrap();
        let base = unsafe { GetModuleHandleA(c.as_ptr().cast()) } as usize;
        if base != 0 {
            hook_runtime(base, name);
        }
    }
    // the loader's runtime DLLs loaded before the payload (a .NET executable's shim, loaded with it)
    if let Ok(runtimes) = std::env::var("WAL_RUNTIMES") {
        for (base, path) in loaded_modules() {
            if in_runtimes(&path, &runtimes) {
                hook_registry_imports(base, path.rsplit('\\').next().unwrap_or(&path));
            }
        }
    }
    let ntdll = unsafe { GetModuleHandleA(c"ntdll.dll".as_ptr().cast()) };
    let Some(register) = (unsafe { GetProcAddress(ntdll, c"LdrRegisterDllNotification".as_ptr().cast()) }) else { return };
    let register: Register = unsafe { std::mem::transmute(register) };
    let mut cookie = std::ptr::null_mut();
    unsafe { register(0, notified, std::ptr::null_mut(), &mut cookie) };
}

#[cfg(test)]
mod runtime_tests {
    #[test]
    fn runtimes_named() {
        assert!(super::is_runtime("clr.dll"));
        assert!(super::is_runtime("MSCORWKS.DLL"));
        assert!(!super::is_runtime("mscoree.dll"));
        assert!(!super::is_runtime("clrjit.dll"));
    }

    #[test]
    fn loader_runtimes_recognized() {
        let r = "C:\\windowslauncher\\runtimes\\x86";
        assert!(super::in_runtimes("C:\\windowslauncher\\runtimes\\x86\\dotnet11\\v1.1.4322\\fusion.dll", r));
        assert!(super::in_runtimes("\\\\?\\c:\\WindowsLauncher\\runtimes\\x86\\d3dx9_43.dll", "C:\\windowslauncher\\runtimes\\x86\\"));
        assert!(!super::in_runtimes("C:\\windowslauncher\\runtimes\\x86other\\a.dll", r));
        assert!(!super::in_runtimes("C:\\Windows\\SysWOW64\\fusion.dll", r));
        assert!(!super::in_runtimes("C:\\a.dll", ""));
    }

    #[test]
    fn answers_only_the_original() {
        let hooks = [("RegOpenKeyExW", 0x100, 0x900), ("RegCreateKeyExW", 0x200, 0x800)];
        assert_eq!(super::answer(b"RegOpenKeyExW", 0x900, &hooks), Some(0x100));
        // another module's function of that name (not advapi32's): its own
        assert_eq!(super::answer(b"RegOpenKeyExW", 0x500, &hooks), None);
        assert_eq!(super::answer(b"RegQueryValueExW", 0x900, &hooks), None);
    }
}

/// Native Windows: an emulated serial port (`COM20`) listed in the redirect's
/// `HKLM\HARDWARE\DEVICEMAP\SERIALCOMM`, which the game reads before the real one: the ports a
/// game finds by that list (Sega World Drivers Championship's dashboard board, "the first of
/// COM20-COM29 that answers": a PC has no such ports, error 3003; Wine lists 32). The PC's own
/// ports stay hidden (its input comes from the launcher).
pub fn list_serial_port(port: &str) {
    if !serial_listed(port) || under_wine() || std::env::var("WAL_REGISTRY_REDIRECT").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    let Some(root) = root() else { return };
    let mut key: HKEY = std::ptr::null_mut();
    let path = wide("HARDWARE\\DEVICEMAP\\SERIALCOMM");
    let st = unsafe { create_ex_w()(root, path.as_ptr(), 0, std::ptr::null(), 0, KEY_READ | 0x20006, std::ptr::null(), &mut key, std::ptr::null_mut()) };
    if st != 0 {
        return;
    }
    let name = wide(&format!("\\Device\\WalSerial_{port}"));
    let value = wide(port);
    let bytes = (value.len() * 2) as u32;
    unsafe { windows_sys::Win32::System::Registry::RegSetValueExW(key, name.as_ptr(), 0, windows_sys::Win32::System::Registry::REG_SZ, value.as_ptr().cast(), bytes) };
    close(key);
    log!("registry: {port} listed in HARDWARE\\DEVICEMAP\\SERIALCOMM");
}

/// A COM port name (`COM1`..), the ones Windows lists.
fn serial_listed(port: &str) -> bool {
    port.len() > 3 && port[..3].eq_ignore_ascii_case("COM") && port[3..].bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod serial_list_tests {
    use super::serial_listed;

    #[test]
    fn com_ports_only() {
        assert!(serial_listed("COM20"));
        assert!(serial_listed("com3"));
        assert!(!serial_listed("COM"));
        assert!(!serial_listed("amex_jvs"));
        assert!(!serial_listed("COM1x"));
    }
}

/// The payload DLL's own module (its Rust code's registry calls).
fn own_module() -> usize {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW,
    };
    let mut module = std::ptr::null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    if unsafe { GetModuleHandleExW(flags, own_module as *const () as *const u16, &mut module) } == 0 { 0 } else { module as usize }
}
