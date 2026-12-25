//! DirectSound's speaker configuration reported as stereo (native Windows), as Wine does.
//!
//! Windows reports the output device's own (5.1 surround `DSSPEAKER_5POINT1_SURROUND` = 9, direct
//! out = 0, ...); games built for a cabinet's stereo output map it to a channel count and give up
//! on an unknown one: Battle Gear 4 got 0 channels, its sound system failed, no sound banks were
//! loaded and its attract mode never came. `IDirectSound(8)::GetSpeakerConfig` answers
//! `DSSPEAKER_STEREO` (geometry wide): the vtable of the game's DirectSound objects is patched at
//! their creation.
//!
//! The primary buffer's volume is, on Windows (Vista and later), the game's own level in the
//! volume mixer (its audio session's): a game setting it to full at its start (King of Fighters
//! Maximum Impact Regulation A, issue #15) put the user's level, and `WAL_VOLUME`'s, back to
//! 100 %. Full volume asked by a game that never lowered it is left out; a game lowering it
//! (a fade, its own volume setting) has it applied as before from then on.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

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
    if trace() {
        log!("dsound: CreateSoundBuffer flags {flags:#x} bytes {bytes} -> {hr:#x}");
    }
    if hr >= 0 && flags & DSBCAPS_PRIMARYBUFFER != 0 && !out.is_null() && !unsafe { *out }.is_null() {
        // the primary buffer's vtable is its own (the secondary buffers have another one)
        unsafe {
            let vtable = *(*out as *const *mut usize);
            swap(vtable, GET_VOLUME, get_primary_volume as *const () as usize, &ORIG_GET_VOLUME);
            swap(vtable, SET_VOLUME, set_primary_volume as *const () as usize, &ORIG_SET_VOLUME);
        }
    }
    hr
}

const DSBCAPS_PRIMARYBUFFER: u32 = 0x1;
/// `IDirectSoundBuffer::GetVolume` / `SetVolume`.
const GET_VOLUME: usize = 6;
const SET_VOLUME: usize = 15;
/// `DSBVOLUME_MAX`: full volume (hundredths of a decibel below it).
const FULL_VOLUME: i32 = 0;

static ORIG_GET_VOLUME: AtomicUsize = AtomicUsize::new(0);
static ORIG_SET_VOLUME: AtomicUsize = AtomicUsize::new(0);
/// The game's full volume was left out: it reads it back.
static FULL_KEPT: AtomicBool = AtomicBool::new(false);
/// The game lowered its primary buffer's volume once: it handles it, all its changes applied.
static LOWERED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn set_primary_volume(this: P, volume: i32) -> i32 {
    if volume == FULL_VOLUME && !LOWERED.load(Ordering::Relaxed) {
        if !FULL_KEPT.swap(true, Ordering::Relaxed) {
            log!("dsound: the game's full volume left out: its level in Windows' volume mixer kept");
        }
        return 0;
    }
    let orig: unsafe extern "system" fn(P, i32) -> i32 = unsafe { std::mem::transmute(ORIG_SET_VOLUME.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(this, volume) };
    if hr >= 0 {
        FULL_KEPT.store(false, Ordering::Relaxed);
        if !LOWERED.swap(true, Ordering::Relaxed) {
            log!("dsound: the game sets its primary buffer's volume ({volume}): its changes applied to its level in Windows' volume mixer");
        }
    }
    hr
}

unsafe extern "system" fn get_primary_volume(this: P, volume: *mut i32) -> i32 {
    if FULL_KEPT.load(Ordering::Relaxed) && !volume.is_null() {
        unsafe { *volume = FULL_VOLUME };
        return 0;
    }
    let orig: unsafe extern "system" fn(P, *mut i32) -> i32 = unsafe { std::mem::transmute(ORIG_GET_VOLUME.load(Ordering::Relaxed)) };
    unsafe { orig(this, volume) }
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
    // IDirectSound: CreateSoundBuffer 3, GetCaps 4, SetCooperativeLevel 6
    unsafe {
        let vtable = *(ds as *const *mut usize);
        let known = ORIG_CREATE_BUFFER.load(Ordering::Relaxed);
        // not over a hook made since on top of this one (ds3d.rs, a game's own)
        if known == 0 || *vtable.add(3) == known {
            swap(vtable, 3, create_buffer as *const () as usize, &ORIG_CREATE_BUFFER);
        }
    }
    if trace() {
        unsafe {
            let vtable = *(ds as *const *mut usize);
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

#[cfg(test)]
mod primary_volume_tests {
    use super::*;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetDesktopWindow;

    /// The process's level in the volume mixer through a game's primary buffer calls (silent;
    /// passed over without a sound card).
    #[test]
    fn full_volume_leaves_the_mixer_level() {
        if crate::volume::set_session_level(0.3).is_err() {
            return;
        }
        let near = |x: f32| (crate::volume::session_level().unwrap() - x).abs() < 0.01;
        unsafe {
            let dsound = LoadLibraryW(windows_sys::w!("dsound.dll"));
            let create: CreateFn = std::mem::transmute(GetProcAddress(dsound, c"DirectSoundCreate8".as_ptr().cast()).unwrap());
            let mut ds: P = std::ptr::null_mut();
            if create(std::ptr::null(), &mut ds, std::ptr::null_mut()) < 0 {
                return;
            }
            patch(ds);
            let method = |object: P, index: usize| *(*(object as *const *const usize)).add(index);
            let level: unsafe extern "system" fn(P, P, u32) -> i32 = std::mem::transmute(method(ds, 6));
            assert!(level(ds, GetDesktopWindow(), 2) >= 0);
            // the game's: primary, pan and volume controls
            let mut desc = [0u32; 10];
            desc[0] = 32 + size_of::<P>() as u32;
            desc[1] = 0xc1;
            let make: unsafe extern "system" fn(P, *const u32, *mut P, P) -> i32 = std::mem::transmute(method(ds, 3));
            let mut primary: P = std::ptr::null_mut();
            assert!(make(ds, desc.as_ptr(), &mut primary, std::ptr::null_mut()) >= 0);
            let set: unsafe extern "system" fn(P, i32) -> i32 = std::mem::transmute(method(primary, SET_VOLUME));
            let get: unsafe extern "system" fn(P, *mut i32) -> i32 = std::mem::transmute(method(primary, GET_VOLUME));
            assert_eq!(set(primary, 0), 0);
            assert!(near(0.3), "level {:?} after full volume", crate::volume::session_level());
            let mut volume = 1;
            assert_eq!(get(primary, &mut volume), 0);
            assert_eq!(volume, 0);
            // a game lowering it: applied, and full again after
            assert!(set(primary, -1000) >= 0);
            assert!(get(primary, &mut volume) >= 0);
            assert!((volume + 1000).abs() <= 20, "{volume}");
            if !crate::registry::under_wine() {
                assert!(near(0.316), "level {:?} after -10 dB", crate::volume::session_level());
                assert!(set(primary, 0) >= 0);
                assert!(near(1.0));
            }
        }
        let _ = crate::volume::set_session_level(1.0);
    }
}
