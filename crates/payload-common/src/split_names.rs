//! Split screen instances on Windows (`WAL_CABINET`, set by the launcher's split screen): the
//! game's named kernel objects (mutexes, events, semaphores, shared memory) made the instance's
//! own, its number appended to their names. Under Wine each instance has a wineserver of its own
//! (its own prefix): an instance's objects are never another's. On Windows they all share the
//! session's: a game's single-instance mutex stopped the next instances (Mario Party Challenge
//! World's satellites quit at their start, the center's mutex found).

use crate::log;
use std::sync::atomic::{AtomicUsize, Ordering};

type P = *mut core::ffi::c_void;
type H = *mut core::ffi::c_void;

/// The instance's suffix (`-wal<n>`), `None` when not a split screen instance on Windows.
fn suffix() -> Option<&'static str> {
    static SUFFIX: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    SUFFIX
        .get_or_init(|| {
            let n = std::env::var("WAL_CABINET").ok()?;
            (std::env::var("WAL_SPLIT_SHM").is_ok() && !crate::registry::under_wine()).then(|| format!("-wal{}", n.trim()))
        })
        .as_deref()
}

/// `name` (a C string) with the suffix, or null kept.
unsafe fn ansi(name: *const u8) -> Option<Vec<u8>> {
    if name.is_null() {
        return None;
    }
    let mut v = unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes().to_vec();
    v.extend_from_slice(suffix()?.as_bytes());
    v.push(0);
    Some(v)
}

/// `name` (a wide string) with the suffix, or null kept.
unsafe fn wide(name: *const u16) -> Option<Vec<u16>> {
    if name.is_null() {
        return None;
    }
    let mut len = 0;
    while unsafe { *name.add(len) } != 0 {
        len += 1;
    }
    let mut v = unsafe { std::slice::from_raw_parts(name, len) }.to_vec();
    v.extend(suffix()?.encode_utf16());
    v.push(0);
    Some(v)
}

static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn logged(api: &str) {
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log!("split names: the game's named objects made this instance's ({api}, suffix {})", suffix().unwrap_or(""));
    }
}

/// A hooked function: its original, and the replacement (the name argument renamed).
macro_rules! named {
    ($slot:ident, $f:ident, $conv:ident, $ty:ty, ($($a:ident: $t:ty),*), $name:ident, ($($b:ident),*)) => {
        static $slot: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "system" fn $f($($a: $t),*) -> H {
            let real: unsafe extern "system" fn($($t),*) -> H = unsafe { std::mem::transmute($slot.load(Ordering::Relaxed)) };
            let renamed = unsafe { $conv($name) };
            if renamed.is_some() {
                logged(stringify!($f));
            }
            let $name: $ty = renamed.as_ref().map_or($name, |v| v.as_ptr());
            unsafe { real($($b),*) }
        }
    };
}

named!(CMA, create_mutex_a, ansi, *const u8, (attr: P, owner: i32, name: *const u8), name, (attr, owner, name));
named!(CMW, create_mutex_w, wide, *const u16, (attr: P, owner: i32, name: *const u16), name, (attr, owner, name));
named!(OMA, open_mutex_a, ansi, *const u8, (access: u32, inherit: i32, name: *const u8), name, (access, inherit, name));
named!(OMW, open_mutex_w, wide, *const u16, (access: u32, inherit: i32, name: *const u16), name, (access, inherit, name));
named!(CEA, create_event_a, ansi, *const u8, (attr: P, manual: i32, initial: i32, name: *const u8), name, (attr, manual, initial, name));
named!(CEW, create_event_w, wide, *const u16, (attr: P, manual: i32, initial: i32, name: *const u16), name, (attr, manual, initial, name));
named!(OEA, open_event_a, ansi, *const u8, (access: u32, inherit: i32, name: *const u8), name, (access, inherit, name));
named!(OEW, open_event_w, wide, *const u16, (access: u32, inherit: i32, name: *const u16), name, (access, inherit, name));
named!(CSA, create_semaphore_a, ansi, *const u8, (attr: P, initial: i32, max: i32, name: *const u8), name, (attr, initial, max, name));
named!(CSW, create_semaphore_w, wide, *const u16, (attr: P, initial: i32, max: i32, name: *const u16), name, (attr, initial, max, name));
named!(OSA, open_semaphore_a, ansi, *const u8, (access: u32, inherit: i32, name: *const u8), name, (access, inherit, name));
named!(OSW, open_semaphore_w, wide, *const u16, (access: u32, inherit: i32, name: *const u16), name, (access, inherit, name));
named!(CFA, create_file_mapping_a, ansi, *const u8, (file: H, attr: P, protect: u32, hi: u32, lo: u32, name: *const u8), name, (file, attr, protect, hi, lo, name));
named!(CFW, create_file_mapping_w, wide, *const u16, (file: H, attr: P, protect: u32, hi: u32, lo: u32, name: *const u16), name, (file, attr, protect, hi, lo, name));
named!(OFA, open_file_mapping_a, ansi, *const u8, (access: u32, inherit: i32, name: *const u8), name, (access, inherit, name));
named!(OFW, open_file_mapping_w, wide, *const u16, (access: u32, inherit: i32, name: *const u16), name, (access, inherit, name));

/// The game's imports of them hooked (split screen instances on Windows).
pub fn init() {
    if suffix().is_none() {
        return;
    }
    let hooks: [(&str, usize, &AtomicUsize); 16] = [
        ("CreateMutexA", create_mutex_a as *const () as usize, &CMA),
        ("CreateMutexW", create_mutex_w as *const () as usize, &CMW),
        ("OpenMutexA", open_mutex_a as *const () as usize, &OMA),
        ("OpenMutexW", open_mutex_w as *const () as usize, &OMW),
        ("CreateEventA", create_event_a as *const () as usize, &CEA),
        ("CreateEventW", create_event_w as *const () as usize, &CEW),
        ("OpenEventA", open_event_a as *const () as usize, &OEA),
        ("OpenEventW", open_event_w as *const () as usize, &OEW),
        ("CreateSemaphoreA", create_semaphore_a as *const () as usize, &CSA),
        ("CreateSemaphoreW", create_semaphore_w as *const () as usize, &CSW),
        ("OpenSemaphoreA", open_semaphore_a as *const () as usize, &OSA),
        ("OpenSemaphoreW", open_semaphore_w as *const () as usize, &OSW),
        ("CreateFileMappingA", create_file_mapping_a as *const () as usize, &CFA),
        ("CreateFileMappingW", create_file_mapping_w as *const () as usize, &CFW),
        ("OpenFileMappingA", open_file_mapping_a as *const () as usize, &OFA),
        ("OpenFileMappingW", open_file_mapping_w as *const () as usize, &OFW),
    ];
    let mut hooked = Vec::new();
    for (name, f, slot) in hooks {
        if let Some(o) = unsafe { crate::iat::hook("kernel32.dll", name, f) } {
            slot.store(o, Ordering::Relaxed);
            hooked.push(name);
        }
    }
    log!("split names: suffix {} for the game's {}", suffix().unwrap_or(""), if hooked.is_empty() { "(no named object import)".to_string() } else { hooked.join(", ") });
}
