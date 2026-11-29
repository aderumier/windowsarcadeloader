//! Need for Speed Heat Takedown's sound (`AkSoundEngine.dll`, Wwise 2021).
//!
//! * Its seat shaker (a Buttkicker), off unless `WAL_NFS_BUTTKICKER=1`. The game plays a loud
//!   low rumble (`Buttkicker_Start`, 20-200 Hz, near full scale) for the whole race, on its
//!   Wwise bus `MasterButt`, whose audio device `SystemButt` its `SoundbankLoader` adds as a
//!   second output (`AkSoundEngine.AddOutput`, no device id: the system's default device). The
//!   cabinet's own sound card wiring sends it to the shaker's amp; on a PC it plays on the
//!   speakers, mixed with the game's sound. The output is not added
//!   (`CSharp_AddOutput__SWIG_3`): the bus is not played. The music's low end (`Music_LFE`,
//!   its `SystemLFE` output) is kept.
//! * Its level, `WAL_NFS_GAIN` dB on its outputs (`SetOutputVolume`: the main one and the
//!   ones added, `SystemLFE`). The mix is made for the cabinet's amplifier: the `Master` bus
//!   at -24.8 dB, `Music_LFE` at -22.5 dB, the race's peaks near -20 dBFS on a PC.
//! * Its operator volume at its top step (`WAL_NFS_FULL_VOLUME`, default on): the operator
//!   menu's game and attract volumes (21 steps, 15 by default) set the game parameters
//!   `MenuOp_GameVol` / `MenuOp_AttractVol` (0-100, the step over 20) through
//!   `AkSoundEngine.SetRTPCValue(string, float)` (`CSharp_SetRTPCValue__SWIG_9`); their curves
//!   lower the buses below 100 (-2.5 dB at 75). The common Volume option lowers the sound.

use std::sync::OnceLock;

use wal_payload_common::log;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

/// The `SystemButt` audio device's shareset id (Wwise's FNV-1 hash of its lower-case name,
/// `Init.txt`).
const SYSTEM_BUTT: u32 = 2305542705;
const AK_SUCCESS: i32 = 1;
const AK_FAIL: i32 = 2;
const OPERATOR_VOLUMES: [&str; 2] = ["MenuOp_GameVol", "MenuOp_AttractVol"];
const TOP: f32 = 100.0;

fn env_flag(name: &str, default: bool) -> bool {
    std::env::var(name).map_or(default, |v| v.trim() != "0")
}

/// `WAL_NFS_BUTTKICKER=0`: the shaker's output dropped.
fn shaker_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| !env_flag("WAL_NFS_BUTTKICKER", true))
}

fn full_volume() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_flag("WAL_NFS_FULL_VOLUME", true))
}

/// `WAL_NFS_GAIN` (dB) as a linear volume, `None` at 0 dB.
fn gain() -> Option<f32> {
    static GAIN: OnceLock<Option<f32>> = OnceLock::new();
    *GAIN.get_or_init(|| {
        let db = std::env::var("WAL_NFS_GAIN").ok().and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(0.0);
        (db != 0.0).then(|| 10f32.powf(db.clamp(-60.0, 40.0) / 20.0))
    })
}

pub fn resolve(name: &str) -> Option<usize> {
    match name {
        "CSharp_AddOutput__SWIG_3" if shaker_off() || gain().is_some() => Some(add_output as *const () as usize),
        "CSharp_SetRTPCValue__SWIG_9" if full_volume() || gain().is_some() => Some(set_rtpc_value as *const () as usize),
        _ => None,
    }
}

/// An `AkSoundEngine.dll` export (0: absent).
fn export(name: &'static std::ffi::CStr) -> usize {
    let module = unsafe { GetModuleHandleW(windows_sys::w!("AkSoundEngine.dll")) };
    unsafe { GetProcAddress(module, name.as_ptr().cast()) }.map_or(0, |f| f as usize)
}

/// The gain on the output of `shareset` / `device` (0 / 0: the main output).
fn apply_gain(shareset: u32, device: u32) {
    let Some(volume) = gain() else { return };
    static FNS: OnceLock<(usize, usize)> = OnceLock::new();
    let (get_id, set_volume) = *FNS.get_or_init(|| (export(c"CSharp_GetOutputID__SWIG_0"), export(c"CSharp_SetOutputVolume")));
    if get_id == 0 || set_volume == 0 {
        return;
    }
    let get_id: unsafe extern "C" fn(u32, u32) -> u64 = unsafe { std::mem::transmute(get_id) };
    let set_volume: unsafe extern "C" fn(u64, f32) -> i32 = unsafe { std::mem::transmute(set_volume) };
    let id = unsafe { get_id(shareset, device) };
    let result = unsafe { set_volume(id, volume) };
    log!("adrenaline: output {shareset}/{device} (id {id:#x}) volume {volume:.2} (WAL_NFS_GAIN): {result}");
}

/// `AddOutput(AkOutputSettings)`: `settings` the native `AkOutputSettings`, its shareset and
/// device id first.
unsafe extern "C" fn add_output(settings: *const u32) -> i32 {
    type F = unsafe extern "C" fn(*const u32) -> i32;
    static ORIG: OnceLock<usize> = OnceLock::new();
    if settings.is_null() {
        return AK_FAIL;
    }
    let (shareset, device) = unsafe { (*settings, *settings.add(1)) };
    if shareset == SYSTEM_BUTT && shaker_off() {
        log!("adrenaline: seat shaker output (SystemButt) not added (WAL_NFS_BUTTKICKER=0)");
        return AK_SUCCESS;
    }
    let orig = *ORIG.get_or_init(|| export(c"CSharp_AddOutput__SWIG_3"));
    if orig == 0 {
        return AK_FAIL;
    }
    let result = unsafe { std::mem::transmute::<usize, F>(orig)(settings) };
    if result == AK_SUCCESS && shareset != SYSTEM_BUTT {
        apply_gain(shareset, device);
    }
    result
}

/// `SetRTPCValue(string, float)`: `rtpc` the name (LPWStr), `value` its value. Its first call
/// (the sound engine running, its main output there) sets the main output's gain.
unsafe extern "C" fn set_rtpc_value(rtpc: *const u16, value: f32) -> i32 {
    type F = unsafe extern "C" fn(*const u16, f32) -> i32;
    static ORIG: OnceLock<usize> = OnceLock::new();
    static MAIN_GAIN: OnceLock<()> = OnceLock::new();
    MAIN_GAIN.get_or_init(|| apply_gain(0, 0));
    let mut value = value;
    if full_volume() && !rtpc.is_null() {
        let len = (0..).take_while(|&i| unsafe { *rtpc.add(i) } != 0).count();
        let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(rtpc, len) });
        if OPERATOR_VOLUMES.contains(&name.as_str()) && value != TOP {
            log!("adrenaline: {name} {value} -> {TOP} (operator volume at its top step, WAL_NFS_FULL_VOLUME)");
            value = TOP;
        }
    }
    let orig = *ORIG.get_or_init(|| export(c"CSharp_SetRTPCValue__SWIG_9"));
    if orig == 0 {
        return AK_FAIL;
    }
    unsafe { std::mem::transmute::<usize, F>(orig)(rtpc, value) }
}
