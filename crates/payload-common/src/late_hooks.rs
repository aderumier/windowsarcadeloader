//! Import hooks of the game's modules, kept for the DLLs of its directory it loads later.
//!
//! The window, display mode and OpenGL options hook the imports of the game's executable and
//! of the DLLs of its directory loaded when the payload starts ([`hook`]). A game loading its
//! renderer later (SiN, Quake II's engine: `ref_gl.dll` at the game's start, its window, mode
//! change and buffer swaps) gets them too: the game's `LoadLibrary` calls are hooked, and each
//! DLL of the game's directory they load gets the hooks recorded so far.
//!
//! `WAL_LATE_HOOKS_ALL=1` (native Windows): every DLL of the game's directory as it loads, whoever loads it
//! ([`watch_all_loads`]): the Source engine's `bin\engine.dll` and `shaderapidx9.dll` are loaded
//! by `tier0.dll` / `vstdlib.dll`, imports of `launcher.dll` whose `LoadLibrary` is not hooked
//! (Half-Life 2 Survivor's window and device escaped the desktop and Direct3D options).

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{iat, log};
use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleA, GetProcAddress};

/// The hooks applied: DLL, function, replacement, the original function's slot.
type Hook = (&'static str, &'static str, usize, &'static AtomicUsize);
static HOOKS: Mutex<Vec<Hook>> = Mutex::new(Vec::new());
/// The modules hooked (bases).
static DONE: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// The game's directory (lower case, with its last backslash).
static DIR: Mutex<String> = Mutex::new(String::new());

static ORIG_LOAD: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

fn path(base: usize) -> String {
    let mut buf = [0u16; 520];
    let n = unsafe { GetModuleFileNameW(base as _, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    drive_form(&String::from_utf16_lossy(&buf[..n]).to_lowercase())
}

/// A lowercase path of the launcher's mounted image (native Windows) in its drive's form: the
/// image's network drive `\\mount\<letter>` names `\\mount\z\musashi\mgnetwk.dll` what the game
/// loads from `z:\musashi\` (Sega Rally 2's subfolder DLLs: not hooked, its DirectPlay classes
/// asked of Windows, which offered to install DirectPlay).
fn drive_form(path: &str) -> String {
    let Some(rest) = path.strip_prefix("\\\\mount\\") else { return path.to_string() };
    let mut chars = rest.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), Some('\\')) if letter.is_ascii_alphabetic() => format!("{letter}:\\{}", chars.as_str()),
        _ => path.to_string(),
    }
}

#[cfg(test)]
mod drive_form_tests {
    #[test]
    fn mount_share_as_its_drive() {
        assert_eq!(super::drive_form("\\\\mount\\z\\musashi\\mgnetwk.dll"), "z:\\musashi\\mgnetwk.dll");
        assert_eq!(super::drive_form("z:\\game.dll"), "z:\\game.dll");
        assert_eq!(super::drive_form("\\\\server\\z\\game.dll"), "\\\\server\\z\\game.dll");
        assert_eq!(super::drive_form("\\\\mount\\zz\\game.dll"), "\\\\mount\\zz\\game.dll");
    }
}

/// The real `dll!name` (its export).
fn export(dll: &str, name: &str) -> usize {
    let cdll = format!("{dll}\0");
    let cname = format!("{name}\0");
    let module = unsafe { GetModuleHandleA(cdll.as_ptr()) };
    (!module.is_null()).then(|| unsafe { GetProcAddress(module, cname.as_ptr()) }).flatten().map_or(0, |p| p as usize)
}

/// The module holding address `a`.
fn module_of(a: usize) -> usize {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW,
    };
    let mut module = std::ptr::null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    unsafe { GetModuleHandleExW(flags, a as *const u16, &mut module) };
    module as usize
}

/// The payload's hook of function `name` when `found` is that function (its original or its
/// export): a .NET runtime's `GetProcAddress` of a P/Invoke (`registry.rs`) answers with it, the
/// program's file calls then go through the drive and folder redirects as its imports would
/// (Need for Speed Carbon's shell read `C:\Config\GvrShellPlugInList.xml`, a `c_folders`
/// folder on native Windows: not found, its frontend stuck on "Please Wait...").
pub fn replacement(name: &[u8], found: usize) -> Option<usize> {
    let hooks = HOOKS.lock().ok()?.clone();
    let candidates: Vec<(&str, usize, usize, usize)> = hooks.iter().map(|&(dll, n, f, orig)| (n, f, orig.load(Ordering::Relaxed), export(dll, n))).collect();
    let hook = pick(name, found, &candidates)?;
    // a hook made before its DLL was loaded (glview's glViewport, the .NET runtime's opengl32
    // loaded later: Cut The Rope called address 0): `found` is its original
    if let Some(&(_, _, _, orig)) = hooks.iter().find(|h| h.1.as_bytes() == name && h.2 == hook) {
        let _ = orig.compare_exchange(0, found, Ordering::Relaxed, Ordering::Relaxed);
    }
    Some(hook)
}

/// [`replacement`] among (function, hook, original, export).
fn pick(name: &[u8], found: usize, hooks: &[(&str, usize, usize, usize)]) -> Option<usize> {
    if found == 0 {
        return None;
    }
    hooks.iter().find(|(n, _, orig, export)| n.as_bytes() == name && (*orig == found || *export == found)).map(|&(_, f, _, _)| f)
}

#[cfg(test)]
mod replacement_tests {
    #[test]
    fn hooks_answer_their_original_only() {
        let hooks = [("CreateFileW", 0x100, 0x7000, 0x7000), ("GetFileAttributesW", 0x200, 0x7100, 0x7200)];
        assert_eq!(super::pick(b"CreateFileW", 0x7000, &hooks), Some(0x100));
        // the export when the original slot held another (an API set's) address
        assert_eq!(super::pick(b"GetFileAttributesW", 0x7200, &hooks), Some(0x200));
        // another module's function of that name
        assert_eq!(super::pick(b"CreateFileW", 0x9000, &hooks), None);
        assert_eq!(super::pick(b"ReadFile", 0x7000, &hooks), None);
        assert_eq!(super::pick(b"CreateFileW", 0, &hooks), None);
    }
}

/// `SizeOfImage` of the module at `base`.
fn image_size(base: usize) -> usize {
    unsafe {
        let nt = base + (*((base + 0x3c) as *const u32)) as usize;
        *((nt + 0x50) as *const u32) as usize
    }
}

/// An import slot's value before Windows resolved it: the RVA of the import's name (inside the
/// module's image, in no loaded module) or an ordinal (`IMAGE_ORDINAL_FLAG`).
fn unresolved(value: usize, image_size: usize, in_module: bool) -> bool {
    const ORDINAL_FLAG: usize = 1 << (usize::BITS - 1);
    !in_module && ((value != 0 && value < image_size) || (value & ORDINAL_FLAG != 0 && value & !ORDINAL_FLAG <= 0xffff))
}

#[cfg(test)]
mod unresolved_tests {
    #[test]
    fn name_rvas_and_ordinals_only() {
        // Half-Life 2 Survivor's engine.dll: DirectInput8Create's name at RVA 0x2c816c
        assert!(super::unresolved(0x2c816c, 0x3c5000, false));
        assert!(super::unresolved(1 << (usize::BITS - 1) | 12, 0x3c5000, false));
        // a function: in a module, or beyond the image's size
        assert!(!super::unresolved(0x74666fa0, 0x3c5000, true));
        assert!(!super::unresolved(0x2c816c, 0x3c5000, true));
        assert!(!super::unresolved(0x7555d340, 0x3c5000, false));
        assert!(!super::unresolved(0, 0x3c5000, false));
    }
}

/// `earlier`: the hooks recorded before this one.
fn apply(base: usize, (dll, name, f, orig): Hook, earlier: &[Hook]) {
    if let Some(o) = unsafe { iat::hook_module(base, dll, name, f) } {
        if o == f {
            return;
        }
        if unresolved(o, image_size(base), module_of(o) != 0) {
            // a DLL hooked at its load notification, before Windows filled its imports in (the
            // slot still holds the name's RVA): no one's hook, the hook stays (Half-Life 2
            // Survivor's engine.dll: 0x2c816c put back after DirectInput8Create was resolved,
            // called, crash). The original comes from the DLL's exports.
            return;
        }
        if o != export(dll, name) && module_of(o) != crate::workarea::this_module() {
            // another DLL's hook (Unity Doorstop's GetProcAddress in the executable, BepInEx's
            // loader: winhttp.dll): kept, never the original of ours. That DLL calls the real
            // function through its own imports, hooked too: chained to its hook, endless.
            unsafe { iat::hook_module(base, dll, name, o) };
            return;
        }
        let prev = orig.load(Ordering::Relaxed);
        if prev == 0 {
            orig.store(o, Ordering::Relaxed);
        } else if o != prev && o != export(dll, name) && !earlier.iter().any(|h| h.0 == dll && h.1 == name && h.2 == o) {
            // the slot held another hook of the payload this one does not call (the Unity
            // runtime's GetProcAddress, Mono's DllImports resolved to the emulated serial ports
            // and dongles: replaced, the game opened the machine's real COM1): kept. One recorded
            // before it is in its chain, put on top of it in the game's modules, maybe through a
            // hook of those modules only (Crazy Speed Arcade on Batocera: the fake desktop's
            // CreateWindowExA calls the work area's, which calls the popup window's; kept in
            // Ogre's render system, its window was not fitted on the screen)
            unsafe { iat::hook_module(base, dll, name, o) };
        }
    }
}

/// `dll!name` of the game's modules (and of the DLLs of its directory it loads later) replaced
/// by `f`, the original function in `orig` (from the DLL's exports when none imports it yet).
pub fn hook(dll: &'static str, name: &'static str, f: usize, orig: &'static AtomicUsize) {
    let modules = crate::workarea::game_modules(iat::game_module());
    {
        let mut dir = DIR.lock().unwrap();
        if dir.is_empty() {
            let exe = path(iat::game_module());
            *dir = exe.rsplit_once('\\').map(|(d, _)| format!("{d}\\")).unwrap_or_default();
        }
    }
    // DONE not held while hooking: a hook may call the game's LoadLibrary, hooked by `loaded`
    let earlier = HOOKS.lock().unwrap().clone();
    for &base in &modules {
        // a module loaded since the last hook (and not yet seen by `loaded`, its notification
        // still to come on another thread): the earlier hooks too, it is taken as done (Half-Life
        // 2 Survivor's engine.dll got only the code page's late hook: no window, no device hooks)
        if !DONE.lock().unwrap().contains(&base) {
            for (i, h) in earlier.iter().enumerate() {
                apply(base, *h, &earlier[..i]);
            }
        }
        apply(base, (dll, name, f, orig), &earlier);
        let mut done = DONE.lock().unwrap();
        if !done.contains(&base) {
            done.push(base);
        }
    }
    if orig.load(Ordering::Relaxed) == 0 {
        // the last hook recorded of the function, chained as in the modules it is applied to
        // later (Veggie Blast's IL-only executable imports nothing: the Sinden frame's
        // GetProcAddress replaced the Direct3D 9 shims' in its rasterizer, calling the real one)
        let below = earlier.iter().rev().find(|h| h.0 == dll && h.1 == name).map(|h| h.2);
        orig.store(below.unwrap_or_else(|| export(dll, name)), Ordering::Relaxed);
    }
    HOOKS.lock().unwrap().push((dll, name, f, orig));
    hook_loads(&modules);
}

/// The `LoadLibrary` imports of `modules` hooked (once each).
fn hook_loads(modules: &[usize]) {
    let hooks: [(&str, usize); 4] = [
        ("LoadLibraryA", load_a as *const () as usize),
        ("LoadLibraryW", load_w as *const () as usize),
        ("LoadLibraryExA", load_ex_a as *const () as usize),
        ("LoadLibraryExW", load_ex_w as *const () as usize),
    ];
    for &base in modules {
        for (i, (name, f)) in hooks.into_iter().enumerate() {
            if let Some(o) = unsafe { iat::hook_module(base, "kernel32.dll", name, f) } {
                if o != f && o != export("kernel32.dll", name) && crate::workarea::is_payload(module_of(o)) {
                    // another hook of the payload (the Unity runtime's LoadLibrary, Mono's
                    // stand-ins for the emulated libraries of the other architecture: replaced,
                    // Disney Crossy Road's board never started, no coins), or of its other copy
                    // (PGA TOUR Golf Team Challenge's card reader wrapper: its dongle module
                    // loaded, "NO PLAYERS' CARD READER"): kept
                    unsafe { iat::hook_module(base, "kernel32.dll", name, o) };
                    continue;
                }
                if o != f && ORIG_LOAD[i].load(Ordering::Relaxed) == 0 {
                    ORIG_LOAD[i].store(o, Ordering::Relaxed);
                }
            }
        }
    }
}

/// A module just loaded: the hooks, when it is a new DLL of the game's directory.
fn loaded(module: usize) {
    loaded_from(module, false)
}

/// A DLL of the game the payload loads itself: the hooks, wherever its path (Beach Head 2000's
/// `ShellControl.ocx` from a `c_folders` folder, `\\mount\z\ORION\...` on Windows, not the
/// game's `Z:\Orion\`: its registry calls not redirected, PGA TOUR's stats path 256 bytes of
/// garbage, crash).
pub fn adopt(module: usize) {
    loaded_from(module, true)
}

fn loaded_from(module: usize, any_dir: bool) {
    if module == 0 {
        return;
    }
    let mut done = DONE.lock().unwrap();
    if done.contains(&module) {
        return;
    }
    let dir = DIR.lock().unwrap().clone();
    let file = path(module);
    // not this payload, installed under a DLL's name the game loads (Unity's xinput1_3.dll): its
    // own calls are the real functions' (the fake desktop's real screen size)
    if (!any_dir && (dir.is_empty() || !file.starts_with(&dir))) || module == crate::workarea::this_module() {
        return;
    }
    done.push(module);
    drop(done);
    let hooks = HOOKS.lock().unwrap().clone();
    for (i, h) in hooks.iter().enumerate() {
        apply(module, *h, &hooks[..i]);
    }
    hook_loads(&[module]);
    log!("late hooks: {} ({} hooks)", file.rsplit('\\').next().unwrap_or(&file), hooks.len());
}

/// Every DLL of the game's directory hooked as it loads, whoever loads it: a .NET host's
/// P/Invoke libraries are loaded by its runtime, never through a hooked `LoadLibrary` (Veggie
/// Blast's Virtools engine `ck2.dll`, then its Direct3D 9 rasterizer: no Sinden frame).
/// `LdrRegisterDllNotification`, called with the DLL's imports resolved, before its `DllMain`.
pub fn watch_all_loads() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let mut first = false;
    ONCE.call_once(|| first = true);
    if !first {
        return;
    }
    #[repr(C)]
    struct Loaded {
        flags: u32,
        full_name: *const u16,
        base_name: *const u16,
        base: usize,
    }
    type Callback = unsafe extern "system" fn(u32, *const Loaded, *mut core::ffi::c_void);
    type Register = unsafe extern "system" fn(u32, Callback, *mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> i32;
    const LOADED: u32 = 1;
    const UNLOADED: u32 = 2;

    unsafe extern "system" fn notified(reason: u32, data: *const Loaded, _context: *mut core::ffi::c_void) {
        let Some(data) = (unsafe { data.as_ref() }) else { return };
        match reason {
            LOADED => loaded(data.base),
            // unloaded: a DLL loaded later at its address is another one, hooked again
            UNLOADED => DONE.lock().unwrap().retain(|&m| m != data.base),
            _ => {}
        }
    }

    let ntdll = unsafe { GetModuleHandleA(c"ntdll.dll".as_ptr().cast()) };
    let Some(register) = (unsafe { GetProcAddress(ntdll, c"LdrRegisterDllNotification".as_ptr().cast()) }) else {
        return;
    };
    let register: Register = unsafe { std::mem::transmute(register) };
    let mut cookie = std::ptr::null_mut();
    unsafe { register(0, notified, std::ptr::null_mut(), &mut cookie) };
}

fn orig(i: usize) -> usize {
    let o = ORIG_LOAD[i].load(Ordering::Relaxed);
    if o != 0 {
        return o;
    }
    let names = [c"LoadLibraryA", c"LoadLibraryW", c"LoadLibraryExA", c"LoadLibraryExW"];
    let k32 = unsafe { GetModuleHandleA(c"kernel32.dll".as_ptr().cast()) };
    unsafe { GetProcAddress(k32, names[i].as_ptr().cast()) }.map_or(0, |p| p as usize)
}

/// Native Windows: a DLL loaded by its path whose dependencies are not found (Windows searches
/// the executable's folder, Wine also the DLL's own): loaded again with
/// `LOAD_WITH_ALTERED_SEARCH_PATH`, its folder searched first (Half-Life 2 Survivor's
/// `bin\engine.dll` and the root's `ac.dll` / `nesys.dll` needing each other).
fn retry_from_folder(name: &[u16]) -> usize {
    use windows_sys::Win32::Foundation::{ERROR_MOD_NOT_FOUND, GetLastError};
    let error = unsafe { GetLastError() };
    if crate::registry::under_wine() {
        return 0;
    }
    let text = String::from_utf16_lossy(name);
    if !(text.contains('\\') || text.contains('/')) {
        return 0;
    }
    if error != ERROR_MOD_NOT_FOUND {
        static LOGGED: AtomicUsize = AtomicUsize::new(0);
        if LOGGED.fetch_add(1, Ordering::Relaxed) < 20 {
            log!("late hooks: {text} not loaded: error {error}");
        }
        unsafe { windows_sys::Win32::Foundation::SetLastError(error) };
        return 0;
    }
    let mut path: Vec<u16> = text.replace('/', "\\").encode_utf16().collect();
    path.push(0);
    let f: unsafe extern "system" fn(*const u16, usize, u32) -> usize = unsafe { std::mem::transmute(orig(3)) };
    // LOAD_WITH_ALTERED_SEARCH_PATH
    let m = unsafe { f(path.as_ptr(), 0, 0x8) };
    log!("late hooks: {text} loaded with its folder's DLLs: {}", if m != 0 { "ok" } else { "failed" });
    m
}

fn wide_of(p: *const u16) -> Vec<u16> {
    if p.is_null() {
        return Vec::new();
    }
    let n = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
    unsafe { std::slice::from_raw_parts(p, n) }.to_vec()
}

fn wide_of_ansi(p: *const u8) -> Vec<u16> {
    if p.is_null() {
        return Vec::new();
    }
    unsafe { std::ffi::CStr::from_ptr(p.cast()) }.to_string_lossy().encode_utf16().collect()
}

unsafe extern "system" fn load_a(name: *const u8) -> usize {
    let f: unsafe extern "system" fn(*const u8) -> usize = unsafe { std::mem::transmute(orig(0)) };
    let mut m = unsafe { f(name) };
    if m == 0 {
        m = retry_from_folder(&wide_of_ansi(name));
    }
    loaded(m);
    m
}

unsafe extern "system" fn load_w(name: *const u16) -> usize {
    let f: unsafe extern "system" fn(*const u16) -> usize = unsafe { std::mem::transmute(orig(1)) };
    let mut m = unsafe { f(name) };
    if m == 0 {
        m = retry_from_folder(&wide_of(name));
    }
    loaded(m);
    m
}

unsafe extern "system" fn load_ex_a(name: *const u8, file: usize, flags: u32) -> usize {
    let f: unsafe extern "system" fn(*const u8, usize, u32) -> usize = unsafe { std::mem::transmute(orig(2)) };
    let mut m = unsafe { f(name, file, flags) };
    if m == 0 && flags == 0 {
        m = retry_from_folder(&wide_of_ansi(name));
    }
    // not data or image resource loads (LOAD_LIBRARY_AS_DATAFILE..., the low bits set)
    if flags & 0x62 == 0 {
        loaded(m);
    }
    m
}

unsafe extern "system" fn load_ex_w(name: *const u16, file: usize, flags: u32) -> usize {
    let f: unsafe extern "system" fn(*const u16, usize, u32) -> usize = unsafe { std::mem::transmute(orig(3)) };
    let mut m = unsafe { f(name, file, flags) };
    if m == 0 && flags == 0 {
        m = retry_from_folder(&wide_of(name));
    }
    if flags & 0x62 == 0 {
        loaded(m);
    }
    m
}

#[cfg(test)]
mod chain_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static FIRST: AtomicUsize = AtomicUsize::new(0);
    static SECOND: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn first() -> u32 {
        7
    }
    unsafe extern "system" fn second() -> u32 {
        8
    }

    /// Two hooks of one function (the DirectShow shims' and com_local's CoCreateInstance): the
    /// later one's original is the earlier hook, never the real function.
    #[test]
    fn later_hook_calls_the_earlier() {
        super::hook("kernel32.dll", "GetCurrentProcessorNumber", first as *const () as usize, &FIRST);
        super::hook("kernel32.dll", "GetCurrentProcessorNumber", second as *const () as usize, &SECOND);
        assert_eq!(FIRST.load(Ordering::Relaxed), super::export("kernel32.dll", "GetCurrentProcessorNumber"));
        assert_eq!(SECOND.load(Ordering::Relaxed), first as *const () as usize);
    }
}

/// `WAL_LATE_HOOKS_ALL=1` (native Windows: under Wine gamescope places the game): [`watch_all_loads`].
pub fn init_env() {
    if std::env::var("WAL_LATE_HOOKS_ALL").is_ok_and(|v| v.trim() == "1") && !crate::registry::under_wine() {
        watch_all_loads();
        log!("late hooks: every DLL of the game's directory as it loads");
    }
}
