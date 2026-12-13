//! DirectSound's speaker configuration reported as stereo (native Windows), as Wine does.
//!
//! Windows reports the output device's own (5.1 surround `DSSPEAKER_5POINT1_SURROUND` = 9, direct
//! out = 0, ...); games built for a cabinet's stereo output map it to a channel count and give up
//! on an unknown one: Battle Gear 4 got 0 channels, its sound system failed, no sound banks were
//! loaded and its attract mode never came. `IDirectSound(8)::GetSpeakerConfig` answers
//! `DSSPEAKER_STEREO` (geometry wide): the vtable of the game's DirectSound objects is patched at
//! their creation.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::core::GUID;
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};

use crate::log;

type P = *mut c_void;

/// `IDirectSound::GetSpeakerConfig` (IUnknown 3, CreateSoundBuffer, GetCaps, DuplicateSoundBuffer,
/// SetCooperativeLevel, Compact, then GetSpeakerConfig).
const GET_SPEAKER_CONFIG: usize = 8;
/// `DSSPEAKER_COMBINED(DSSPEAKER_STEREO, DSSPEAKER_GEOMETRY_WIDE)`.
const STEREO_WIDE: u32 = 4 | (20 << 16);

static ORIG: AtomicUsize = AtomicUsize::new(0);

static ORIG_CREATE8: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE: AtomicUsize = AtomicUsize::new(0);

/// The game's `DirectSoundCreate8` / `DirectSoundCreate` (by name or by number, `dsound.dll` #11 and
/// #1) wrapped: their first object's vtable patched (DirectSound cannot be made at the payload's
/// start, it waited forever there).
pub fn init() {
    if crate::registry::under_wine() || std::env::var("WAL_DSOUND_SPEAKERS").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    let base = crate::iat::game_module();
    let mut hooked = false;
    for (name, ordinal, f, orig) in [
        ("DirectSoundCreate8", 11u16, create8 as *const () as usize, &ORIG_CREATE8),
        ("DirectSoundCreate", 1u16, create as *const () as usize, &ORIG_CREATE),
    ] {
        let o = unsafe { crate::iat::hook_module(base, "dsound.dll", name, f) }.or_else(|| unsafe { crate::iat::hook_ordinal(base, "dsound.dll", ordinal, f) });
        if let Some(o) = o {
            orig.store(o, Ordering::Relaxed);
            hooked = true;
        }
    }
    if hooked {
        log!("dsound: speaker configuration to be reported as stereo");
    }
}

type CreateFn = unsafe extern "system" fn(*const GUID, *mut P, P) -> i32;

unsafe extern "system" fn create8(device: *const GUID, out: *mut P, outer: P) -> i32 {
    let orig: CreateFn = unsafe { std::mem::transmute(ORIG_CREATE8.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(device, out, outer) };
    if hr >= 0 && !out.is_null() {
        unsafe { patch(*out) };
    }
    hr
}

unsafe extern "system" fn create(device: *const GUID, out: *mut P, outer: P) -> i32 {
    let orig: CreateFn = unsafe { std::mem::transmute(ORIG_CREATE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(device, out, outer) };
    if hr >= 0 && !out.is_null() {
        unsafe { patch(*out) };
    }
    hr
}

static ORIG_CREATE_BUFFER: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET_CAPS: AtomicUsize = AtomicUsize::new(0);
static ORIG_SET_LEVEL: AtomicUsize = AtomicUsize::new(0);

/// `WAL_DSOUND_TRACE=1`: the game's DirectSound calls (buffer creations, caps, cooperative
/// level) logged with their results.
fn trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("WAL_DSOUND_TRACE").is_ok_and(|v| v.trim() == "1"))
}

unsafe fn swap(vtable: *mut usize, index: usize, f: usize, orig: &AtomicUsize) {
    unsafe {
        let slot = vtable.add(index);
        if *slot == f {
            return;
        }
        let mut old = 0;
        if VirtualProtect(slot.cast(), size_of::<usize>(), PAGE_EXECUTE_READWRITE, &mut old) != 0 {
            let _ = orig.compare_exchange(0, *slot, Ordering::Relaxed, Ordering::Relaxed);
            *slot = f;
            VirtualProtect(slot.cast(), size_of::<usize>(), old, &mut old);
        }
    }
}

unsafe extern "system" fn create_buffer(this: P, desc: *const u32, out: *mut P, outer: P) -> i32 {
    let orig: unsafe extern "system" fn(P, *const u32, *mut P, P) -> i32 = unsafe { std::mem::transmute(ORIG_CREATE_BUFFER.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(this, desc, out, outer) };
    // DSBUFFERDESC { dwSize, dwFlags, dwBufferBytes, dwReserved, lpwfxFormat }
    let (flags, bytes) = if desc.is_null() { (0, 0) } else { unsafe { (*desc.add(1), *desc.add(2)) } };
    log!("dsound: CreateSoundBuffer flags {flags:#x} bytes {bytes} -> {hr:#x}");
    hr
}

unsafe extern "system" fn get_caps(this: P, caps: *mut u32) -> i32 {
    let orig: unsafe extern "system" fn(P, *mut u32) -> i32 = unsafe { std::mem::transmute(ORIG_GET_CAPS.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(this, caps) };
    if !caps.is_null() {
        // DSCAPS: dwFlags +4, dwMaxHwMixingAllBuffers +20, ...
        log!("dsound: GetCaps -> {hr:#x} flags {:#x} hw buffers {}", unsafe { *caps.add(1) }, unsafe { *caps.add(5) });
    }
    hr
}

unsafe extern "system" fn set_level(this: P, hwnd: P, level: u32) -> i32 {
    let orig: unsafe extern "system" fn(P, P, u32) -> i32 = unsafe { std::mem::transmute(ORIG_SET_LEVEL.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(this, hwnd, level) };
    log!("dsound: SetCooperativeLevel({hwnd:?}, {level}) -> {hr:#x}");
    hr
}

/// `ds`'s vtable: GetSpeakerConfig replaced (once per vtable).
unsafe fn patch(ds: P) {
    if ds.is_null() {
        return;
    }
    if trace() {
        unsafe {
            let vtable = *(ds as *const *mut usize);
            // IDirectSound: CreateSoundBuffer 3, GetCaps 4, SetCooperativeLevel 6
            swap(vtable, 3, create_buffer as *const () as usize, &ORIG_CREATE_BUFFER);
            swap(vtable, 4, get_caps as *const () as usize, &ORIG_GET_CAPS);
            swap(vtable, 6, set_level as *const () as usize, &ORIG_SET_LEVEL);
        }
    }
    unsafe {
        let vtable = *(ds as *const *mut usize);
        let slot = vtable.add(GET_SPEAKER_CONFIG);
        if *slot == get_speaker_config as *const () as usize {
            return;
        }
        let mut old = 0;
        if VirtualProtect(slot.cast(), size_of::<usize>(), PAGE_EXECUTE_READWRITE, &mut old) != 0 {
            let _ = ORIG.compare_exchange(0, *slot, Ordering::Relaxed, Ordering::Relaxed);
            *slot = get_speaker_config as *const () as usize;
            VirtualProtect(slot.cast(), size_of::<usize>(), old, &mut old);
            log!("dsound: speaker configuration reported as stereo");
        }
    }
}

unsafe extern "system" fn get_speaker_config(this: P, config: *mut u32) -> i32 {
    if config.is_null() {
        // DSERR_INVALIDPARAM: the original's answer
        let orig: unsafe extern "system" fn(P, *mut u32) -> i32 = unsafe { std::mem::transmute(ORIG.load(Ordering::Relaxed)) };
        return unsafe { orig(this, config) };
    }
    unsafe { *config = STEREO_WIDE };
    0
}

/// `dsound.dll` loaded and pinned: never unloaded, whatever the game's `FreeLibrary` calls. A
/// game keeping its `DirectSoundCreate` pointer across a sound restart (Quake Arcade Tournament
/// Edition after its movies) called into the freed DLL on native Windows (Wine keeps its builtin
/// mapped). True when pinned.
pub fn pin_dsound() -> bool {
    pin_module("dsound.dll")
}

fn pin_module(name: &str) -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW, LoadLibraryW};
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    if unsafe { LoadLibraryW(wide.as_ptr()) }.is_null() {
        return false;
    }
    let mut module = std::ptr::null_mut();
    let ok = unsafe { GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN, wide.as_ptr(), &mut module) } != 0;
    if ok {
        crate::log!("dsound: {name} pinned (never unloaded)");
    }
    ok
}

#[cfg(test)]
mod pin_tests {
    #[test]
    fn loaded_module_pinned() {
        assert!(super::pin_module("version.dll"));
        assert!(!super::pin_module("no-such-module-wal.dll"));
    }
}
