//! `WAL_D3D11_TRACE=1`: what a Direct3D 11 game asks the device for, where a picture stays
//! black without an error of its own (a movie texture never made or never filled):
//! `D3D11CreateDevice` (imported by the executable), then on its device every
//! `CreateTexture2D` (size, DXGI format, usage, bind and CPU access flags, result: the first
//! [`FIRST`], every failure) and on its immediate context every failed `Map`.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};

use crate::{iat, log};

type P = *mut c_void;

/// `ID3D11Device::CreateTexture2D`, `ID3D11DeviceContext::Map`.
const CREATE_TEXTURE_2D: usize = 5;
const MAP: usize = 14;
/// Texture creations logged before only the failures are.
const FIRST: u64 = 300;

static CREATE_DEVICE: AtomicUsize = AtomicUsize::new(0);
static CREATE_TEXTURE_ORIG: AtomicUsize = AtomicUsize::new(0);
static MAP_ORIG: AtomicUsize = AtomicUsize::new(0);
static TEXTURES: AtomicU64 = AtomicU64::new(0);
static MAP_FAILURES: AtomicU64 = AtomicU64::new(0);

/// `D3D11_TEXTURE2D_DESC` as eleven `u32`s: width, height, mip levels, array size, format,
/// sample count, sample quality, usage, bind flags, CPU access flags, misc flags.
pub(crate) fn describe(d: &[u32; 11]) -> String {
    let usage = match d[7] {
        0 => "default",
        1 => "immutable",
        2 => "dynamic",
        3 => "staging",
        _ => "?",
    };
    format!(
        "{}x{} mips {} array {} format {} samples {} {usage} bind {:#x} cpu {:#x} misc {:#x}",
        d[0], d[1], d[2], d[3], format_name(d[4]), d[5], d[8], d[9], d[10]
    )
}

/// The DXGI formats of pictures and movies by name, the others by number.
pub(crate) fn format_name(format: u32) -> String {
    let name = match format {
        28 => "R8G8B8A8_UNORM",
        29 => "R8G8B8A8_UNORM_SRGB",
        49 => "R8G8_UNORM",
        61 => "R8_UNORM",
        87 => "B8G8R8A8_UNORM",
        88 => "B8G8R8X8_UNORM",
        103 => "NV12",
        107 => "YUY2",
        _ => return format.to_string(),
    };
    name.to_string()
}

/// Entry `index` of `object`'s vtable replaced by `f` once, the original kept in `orig`.
unsafe fn patch(object: P, index: usize, f: usize, orig: &AtomicUsize) {
    if object.is_null() || orig.load(Ordering::Relaxed) != 0 {
        return;
    }
    unsafe {
        let entry = (*(object as *const *mut usize)).add(index);
        let mut old = 0;
        if VirtualProtect(entry.cast(), size_of::<usize>(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return;
        }
        orig.store(*entry, Ordering::Relaxed);
        *entry = f;
        VirtualProtect(entry.cast(), size_of::<usize>(), old, &mut old);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn create_device(
    adapter: P,
    driver: u32,
    software: P,
    flags: u32,
    levels: *const u32,
    count: u32,
    sdk: u32,
    device: *mut P,
    level: *mut u32,
    context: *mut P,
) -> i32 {
    type F = unsafe extern "system" fn(P, u32, P, u32, *const u32, u32, u32, *mut P, *mut u32, *mut P) -> i32;
    let original: F = unsafe { std::mem::transmute(CREATE_DEVICE.load(Ordering::Relaxed)) };
    let hr = unsafe { original(adapter, driver, software, flags, levels, count, sdk, device, level, context) };
    let got = if level.is_null() || hr < 0 { 0 } else { unsafe { *level } };
    log!("d3d11 trace: D3D11CreateDevice(driver {driver}, flags {flags:#x}) -> {:#x}, feature level {got:#x}", hr as u32);
    if hr >= 0 {
        unsafe {
            if !device.is_null() {
                patch(*device, CREATE_TEXTURE_2D, create_texture_2d as *const () as usize, &CREATE_TEXTURE_ORIG);
            }
            if !context.is_null() {
                patch(*context, MAP, map as *const () as usize, &MAP_ORIG);
            }
        }
    }
    hr
}

unsafe extern "system" fn create_texture_2d(this: P, desc: *const [u32; 11], initial: P, texture: *mut P) -> i32 {
    let original: unsafe extern "system" fn(P, *const [u32; 11], P, *mut P) -> i32 = unsafe { std::mem::transmute(CREATE_TEXTURE_ORIG.load(Ordering::Relaxed)) };
    let hr = unsafe { original(this, desc, initial, texture) };
    let n = TEXTURES.fetch_add(1, Ordering::Relaxed);
    if (n < FIRST || hr < 0) && !desc.is_null() {
        let data = if initial.is_null() { "" } else { ", initial data" };
        log!("d3d11 trace: CreateTexture2D #{n} {}{data} -> {:#x}", describe(unsafe { &*desc }), hr as u32);
    }
    hr
}

unsafe extern "system" fn map(this: P, resource: P, subresource: u32, kind: u32, flags: u32, mapped: P) -> i32 {
    let original: unsafe extern "system" fn(P, P, u32, u32, u32, P) -> i32 = unsafe { std::mem::transmute(MAP_ORIG.load(Ordering::Relaxed)) };
    let hr = unsafe { original(this, resource, subresource, kind, flags, mapped) };
    // DXGI_ERROR_WAS_STILL_DRAWING with D3D11_MAP_FLAG_DO_NOT_WAIT is an answer, not a failure
    if hr < 0 && hr as u32 != 0x887a_000a && MAP_FAILURES.fetch_add(1, Ordering::Relaxed) < 50 {
        log!("d3d11 trace: Map({resource:?}, subresource {subresource}, type {kind}, flags {flags:#x}) -> {:#x}", hr as u32);
    }
    hr
}

pub fn init() {
    if !std::env::var("WAL_D3D11_TRACE").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    match unsafe { iat::hook("d3d11.dll", "D3D11CreateDevice", create_device as *const () as usize) } {
        Some(o) => {
            CREATE_DEVICE.store(o, Ordering::Relaxed);
            log!("d3d11 trace: devices' textures and maps logged");
        }
        None => log!("d3d11 trace: D3D11CreateDevice not imported by the game"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_descriptions() {
        let nv12 = [1280, 720, 1, 1, 103, 1, 0, 2, 8, 0x10000, 0];
        assert_eq!(describe(&nv12), "1280x720 mips 1 array 1 format NV12 samples 1 dynamic bind 0x8 cpu 0x10000 misc 0x0");
        assert_eq!(format_name(61), "R8_UNORM");
        assert_eq!(format_name(2), "2");
    }
}
