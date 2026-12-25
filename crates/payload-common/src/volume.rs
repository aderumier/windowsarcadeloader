//! `WAL_VOLUME=<0..100>` (the common Volume option, default 100): the game's sound level in
//! percent. The game process's default audio session gets that volume (mmdevapi's
//! `ISimpleAudioVolume::SetMasterVolume`): Wine applies it to every stream of the session,
//! whatever API the game plays through (DirectSound and the DirectShow renderer on it, XAudio2,
//! WASAPI), before its mix leaves the process (After Dark (2.3)'s sounds and music, all at
//! full volume, saturated once summed).

//!
//! Windows' general volume stays the user's: a game setting it through `IAudioEndpointVolume`
//! (Batman from its test menu's volume at its start, 0 then 43 %, never put back) sets its own
//! session's volume instead (times `WAL_VOLUME`), and reads back what it asked (Windows' real
//! one before it asks). The endpoint volume's vtable (one for every such object of the
//! process) is patched once, from the payload's start and at the game's first
//! `MMDeviceEnumerator` (`CoCreateInstance`, its modules' imports), before it can ask.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};

use crate::log;

type P = *mut c_void;
type Guid = windows_sys::core::GUID;

const CLSID_MM_DEVICE_ENUMERATOR: Guid = Guid::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const IID_IMM_DEVICE_ENUMERATOR: Guid = Guid::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);
const IID_IAUDIO_SESSION_MANAGER: Guid = Guid::from_u128(0xbfa971f1_4d5e_40bb_935e_967039bfbee4);
const IID_IAUDIO_ENDPOINT_VOLUME: Guid = Guid::from_u128(0x5cdf2c82_841e_4546_9722_0cf74078229a);
const CLSCTX_ALL: u32 = 0x17;
const COINIT_MULTITHREADED: u32 = 0;
/// `eRender`, `eConsole`.
const RENDER: i32 = 0;
const CONSOLE: i32 = 0;

/// The `index`th method of a COM object's vtable.
unsafe fn method(object: P, index: usize) -> usize {
    unsafe { *(*(object as *const *const usize)).add(index) }
}

type CoCreateFn = unsafe extern "system" fn(*const Guid, P, u32, *const Guid, *mut P) -> i32;

/// ole32's own `CoCreateInstance` (not the game's hooked import), COM initialized on this
/// thread.
fn co_create() -> Result<CoCreateFn, String> {
    let ole32 = unsafe { LoadLibraryW(windows_sys::w!("ole32.dll")) };
    let (Some(co_init), Some(co_create)) =
        (unsafe { GetProcAddress(ole32, c"CoInitializeEx".as_ptr().cast()) }, unsafe { GetProcAddress(ole32, c"CoCreateInstance".as_ptr().cast()) })
    else {
        return Err("ole32 not found".into());
    };
    let co_init: unsafe extern "system" fn(P, u32) -> i32 = unsafe { std::mem::transmute(co_init) };
    unsafe { co_init(std::ptr::null_mut(), COINIT_MULTITHREADED) };
    Ok(unsafe { std::mem::transmute::<_, CoCreateFn>(co_create) })
}

fn check(hr: i32, what: &str) -> Result<(), String> {
    if hr < 0 { Err(format!("{what} failed ({:#x})", hr as u32)) } else { Ok(()) }
}

/// The default render device (`IMMDevice`). Kept (never released): mmdevapi stays loaded with
/// its patched vtable.
unsafe fn default_device() -> Result<P, String> {
    let co_create = co_create()?;
    let mut enumerator: P = std::ptr::null_mut();
    check(unsafe { co_create(&CLSID_MM_DEVICE_ENUMERATOR, std::ptr::null_mut(), CLSCTX_ALL, &IID_IMM_DEVICE_ENUMERATOR, &mut enumerator) }, "MMDeviceEnumerator")?;
    // IMMDeviceEnumerator::GetDefaultAudioEndpoint
    let get_default: unsafe extern "system" fn(P, i32, i32, *mut P) -> i32 = unsafe { std::mem::transmute(method(enumerator, 4)) };
    let mut device: P = std::ptr::null_mut();
    check(unsafe { get_default(enumerator, RENDER, CONSOLE, &mut device) }, "GetDefaultAudioEndpoint")?;
    Ok(device)
}

/// `iid` of the default render device (`IMMDevice::Activate`).
unsafe fn activate(iid: &Guid) -> Result<P, String> {
    let device = unsafe { default_device() }?;
    let activate: unsafe extern "system" fn(P, *const Guid, u32, P, *mut P) -> i32 = unsafe { std::mem::transmute(method(device, 3)) };
    let mut object: P = std::ptr::null_mut();
    check(unsafe { activate(device, iid, CLSCTX_ALL, std::ptr::null_mut(), &mut object) }, "Activate")?;
    Ok(object)
}

/// The default render device's default session (GUID_NULL, this process): its
/// `ISimpleAudioVolume`, made once and kept (its volume lives as long as the process).
fn session() -> Result<P, String> {
    static SESSION: Mutex<usize> = Mutex::new(0);
    let mut session = SESSION.lock().unwrap();
    if *session == 0 {
        let manager = unsafe { activate(&IID_IAUDIO_SESSION_MANAGER) }?;
        // IAudioSessionManager::GetSimpleAudioVolume(GUID_NULL, not cross-process)
        let get_volume: unsafe extern "system" fn(P, *const Guid, u32, *mut P) -> i32 = unsafe { std::mem::transmute(method(manager, 4)) };
        let mut volume: P = std::ptr::null_mut();
        check(unsafe { get_volume(manager, std::ptr::null(), 0, &mut volume) }, "GetSimpleAudioVolume")?;
        *session = volume as usize;
    }
    Ok(*session as P)
}

/// `WAL_VOLUME`, 0..1.
fn user_level() -> f32 {
    std::env::var("WAL_VOLUME").ok().and_then(|v| v.trim().parse::<f32>().ok()).map_or(1.0, |p| (p / 100.0).clamp(0.0, 1.0))
}

/// The level the game asked of Windows' general volume (f32 bits), [`NOT_ASKED`] before.
static GAME_LEVEL: AtomicU32 = AtomicU32::new(NOT_ASKED);
/// The mute it asked: 0 off, 1 on, 2 not asked.
static GAME_MUTE: AtomicU32 = AtomicU32::new(2);
const NOT_ASKED: u32 = u32::MAX;

fn game_level() -> Option<f32> {
    match GAME_LEVEL.load(Ordering::Relaxed) {
        NOT_ASKED => None,
        bits => Some(f32::from_bits(bits)),
    }
}

/// The session's volume: the user's level times the game's.
fn apply() -> Result<(), String> {
    set_session_level(user_level() * game_level().unwrap_or(1.0))
}

/// The session's level now (the game's in Windows' volume mixer).
#[cfg(test)]
pub(crate) fn session_level() -> Result<f32, String> {
    let volume = session()?;
    // ISimpleAudioVolume::GetMasterVolume
    let get_master: unsafe extern "system" fn(P, *mut f32) -> i32 = unsafe { std::mem::transmute(method(volume, 4)) };
    let mut level = 0.0;
    check(unsafe { get_master(volume, &mut level) }, "GetMasterVolume")?;
    Ok(level)
}

pub(crate) fn set_session_level(level: f32) -> Result<(), String> {
    let volume = session()?;
    // ISimpleAudioVolume::SetMasterVolume
    let set_master: unsafe extern "system" fn(P, f32, *const Guid) -> i32 = unsafe { std::mem::transmute(method(volume, 3)) };
    check(unsafe { set_master(volume, level, std::ptr::null()) }, "SetMasterVolume")
}

/// The game's general volume (`what`: the call) given to its session.
fn game_sets(what: &str, level: f32) -> i32 {
    let level = if level.is_nan() { 0.0 } else { level.clamp(0.0, 1.0) };
    GAME_LEVEL.store(level.to_bits(), Ordering::Relaxed);
    let result = apply();
    static TOLD: AtomicU32 = AtomicU32::new(0);
    if TOLD.fetch_add(1, Ordering::Relaxed) < 10 {
        log!("volume: the game sets Windows' general volume ({what}) to {:.0}%: its own session's instead ({result:?}), Windows' left alone", level * 100.0);
    }
    0 // S_OK as the game expects, its sound at the session's level if that failed
}

fn db_to_level(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

fn level_to_db(level: f32) -> f32 {
    if level > 0.0 { 20.0 * level.log10() } else { -96.0 }
}

/// `IAudioEndpointVolume`'s original methods, by vtable index.
static ORIG: [AtomicUsize; 19] = [const { AtomicUsize::new(0) }; 19];

fn orig(index: usize) -> usize {
    ORIG[index].load(Ordering::Relaxed)
}

unsafe extern "system" fn set_level(_: P, db: f32, _: *const Guid) -> i32 {
    game_sets("dB", db_to_level(db))
}

unsafe extern "system" fn set_scalar(_: P, level: f32, _: *const Guid) -> i32 {
    game_sets("level", level)
}

unsafe extern "system" fn set_channel_level(_: P, _: u32, db: f32, _: *const Guid) -> i32 {
    game_sets("a channel's dB", db_to_level(db))
}

unsafe extern "system" fn set_channel_scalar(_: P, _: u32, level: f32, _: *const Guid) -> i32 {
    game_sets("a channel's level", level)
}

unsafe extern "system" fn get_level(this: P, db: *mut f32) -> i32 {
    match game_level() {
        Some(level) if !db.is_null() => {
            unsafe { *db = level_to_db(level) };
            0
        }
        _ => unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(P, *mut f32) -> i32>(orig(8))(this, db) },
    }
}

unsafe extern "system" fn get_scalar(this: P, level: *mut f32) -> i32 {
    match game_level() {
        Some(l) if !level.is_null() => {
            unsafe { *level = l };
            0
        }
        _ => unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(P, *mut f32) -> i32>(orig(9))(this, level) },
    }
}

unsafe extern "system" fn get_channel_level(this: P, channel: u32, db: *mut f32) -> i32 {
    match game_level() {
        Some(level) if !db.is_null() => {
            unsafe { *db = level_to_db(level) };
            0
        }
        _ => unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(P, u32, *mut f32) -> i32>(orig(12))(this, channel, db) },
    }
}

unsafe extern "system" fn get_channel_scalar(this: P, channel: u32, level: *mut f32) -> i32 {
    match game_level() {
        Some(l) if !level.is_null() => {
            unsafe { *level = l };
            0
        }
        _ => unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(P, u32, *mut f32) -> i32>(orig(13))(this, channel, level) },
    }
}

unsafe extern "system" fn set_mute(_: P, mute: i32, _: *const Guid) -> i32 {
    GAME_MUTE.store((mute != 0) as u32, Ordering::Relaxed);
    // ISimpleAudioVolume::SetMute
    let result = session().and_then(|volume| {
        let f: unsafe extern "system" fn(P, i32, *const Guid) -> i32 = unsafe { std::mem::transmute(method(volume, 5)) };
        check(unsafe { f(volume, (mute != 0) as i32, std::ptr::null()) }, "SetMute")
    });
    static TOLD: AtomicU32 = AtomicU32::new(0);
    if TOLD.fetch_add(1, Ordering::Relaxed) < 5 {
        log!("volume: the game turns Windows' general sound {}: its own session's instead ({result:?})", if mute != 0 { "off" } else { "on" });
    }
    0
}

unsafe extern "system" fn get_mute(this: P, mute: *mut i32) -> i32 {
    match GAME_MUTE.load(Ordering::Relaxed) {
        m @ (0 | 1) if !mute.is_null() => {
            unsafe { *mute = m as i32 };
            0
        }
        _ => unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(P, *mut i32) -> i32>(orig(15))(this, mute) },
    }
}

unsafe fn step(this: P, by: f32) -> i32 {
    let mut level = 1.0f32;
    if game_level().is_none() {
        unsafe { get_scalar(this, &mut level) };
    }
    game_sets("a step", game_level().unwrap_or(level) + by)
}

unsafe extern "system" fn step_up(this: P, _: *const Guid) -> i32 {
    unsafe { step(this, 0.02) }
}

unsafe extern "system" fn step_down(this: P, _: *const Guid) -> i32 {
    unsafe { step(this, -0.02) }
}

/// The endpoint volume's vtable patched (once): every `IAudioEndpointVolume` of the process
/// shares it.
fn patch_endpoint_volume() {
    static DONE: Mutex<bool> = Mutex::new(false);
    let mut done = DONE.lock().unwrap();
    if *done {
        return;
    }
    let object = match unsafe { activate(&IID_IAUDIO_ENDPOINT_VOLUME) } {
        Ok(object) => object,
        Err(e) => {
            log!("volume: Windows' general volume not guarded: {e}");
            return;
        }
    };
    *done = true;
    let table: [(usize, usize); 12] = [
        (6, set_level as *const () as usize),
        (7, set_scalar as *const () as usize),
        (8, get_level as *const () as usize),
        (9, get_scalar as *const () as usize),
        (10, set_channel_level as *const () as usize),
        (11, set_channel_scalar as *const () as usize),
        (12, get_channel_level as *const () as usize),
        (13, get_channel_scalar as *const () as usize),
        (14, set_mute as *const () as usize),
        (15, get_mute as *const () as usize),
        (17, step_up as *const () as usize),
        (18, step_down as *const () as usize),
    ];
    let vtable = unsafe { *(object as *const *mut usize) };
    let mut old = 0;
    unsafe { VirtualProtect(vtable.cast(), 19 * size_of::<usize>(), PAGE_READWRITE, &mut old) };
    for (index, f) in table {
        unsafe {
            ORIG[index].store(*vtable.add(index), Ordering::Relaxed);
            *vtable.add(index) = f;
        }
    }
    unsafe { VirtualProtect(vtable.cast(), 19 * size_of::<usize>(), old, &mut old) };
    log!("volume: Windows' general volume left to the user (a game's changes go to its own session)");
}

static ORIG_CO_CREATE: AtomicUsize = AtomicUsize::new(0);

/// The game's `CoCreateInstance`: its first `MMDeviceEnumerator` patches the endpoint volume
/// before the game can ask it anything.
unsafe extern "system" fn co_create_instance(clsid: *const Guid, outer: P, ctx: u32, iid: *const Guid, out: *mut P) -> i32 {
    let orig: CoCreateFn = unsafe { std::mem::transmute(ORIG_CO_CREATE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(clsid, outer, ctx, iid, out) };
    if hr >= 0 && !clsid.is_null() {
        let c = unsafe { &*clsid };
        let e = CLSID_MM_DEVICE_ENUMERATOR;
        if c.data1 == e.data1 && c.data2 == e.data2 && c.data3 == e.data3 && c.data4 == e.data4 {
            patch_endpoint_volume();
        }
    }
    hr
}

pub fn init() {
    crate::late_hooks::hook("ole32.dll", "CoCreateInstance", co_create_instance as *const () as usize, &ORIG_CO_CREATE);
    let percent = std::env::var("WAL_VOLUME").ok().and_then(|v| v.trim().parse::<f32>().ok()).filter(|p| *p < 100.0);
    // off the loader's thread (COM, mmdevapi's device list)
    std::thread::spawn(move || {
        patch_endpoint_volume();
        if let Some(percent) = percent {
            match apply() {
                Ok(()) => log!("volume: the game's audio at {percent}%"),
                Err(e) => log!("volume: not set: {e}"),
            }
        }
    });
}
