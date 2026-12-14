//! `WAL_MAX_CPUS=<n>` (profile `env`): the game executable sees at most `n` processors
//! (`GetSystemInfo` / `GetNativeSystemInfo`: their count and active mask).
//!
//! Crazy Speed Arcade starts 3 network workers per processor into 20-entry arrays (their
//! buffers, their thread handles) followed by its completion port's handle: on 16 processors
//! the 48 workers' entries overwrote the port with a heap pointer then a thread handle, every
//! worker's `GetQueuedCompletionStatus` failed at once (invalid handle) and they spun on all the
//! cores, the main thread starved: the loading screen never left (native Windows).

use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::System::SystemInformation::SYSTEM_INFO;

use crate::{iat, log};

static ORIG_INFO: AtomicUsize = AtomicUsize::new(0);
static ORIG_NATIVE: AtomicUsize = AtomicUsize::new(0);
static MAX: AtomicUsize = AtomicUsize::new(0);

/// `info` with at most `max` processors (0: unchanged): their count and the active mask's lowest bits.
fn clamp(info: &mut SYSTEM_INFO, max: usize) {
    if max == 0 || (info.dwNumberOfProcessors as usize) <= max {
        return;
    }
    info.dwNumberOfProcessors = max as u32;
    let mut mask = info.dwActiveProcessorMask;
    let mut kept = 0;
    let mut out = 0usize;
    while mask != 0 && kept < max {
        let low = mask & mask.wrapping_neg();
        out |= low;
        mask &= !low;
        kept += 1;
    }
    info.dwActiveProcessorMask = out;
}

pub fn init() {
    let Some(max) = std::env::var("WAL_MAX_CPUS").ok().and_then(|v| v.trim().parse::<usize>().ok()).filter(|&n| n > 0) else { return };
    MAX.store(max, Ordering::Relaxed);
    let base = iat::game_module();
    let mut hooked = 0;
    for (name, f, orig) in [
        ("GetSystemInfo", get_system_info as *const () as usize, &ORIG_INFO),
        ("GetNativeSystemInfo", get_native_system_info as *const () as usize, &ORIG_NATIVE),
    ] {
        if let Some(o) = unsafe { iat::hook_module(base, "kernel32.dll", name, f) }.filter(|&o| o != f) {
            orig.store(o, Ordering::Relaxed);
            hooked += 1;
        }
    }
    log!("cpus: the game sees at most {max} processors ({hooked} imports)");
}

unsafe extern "system" fn get_system_info(info: *mut SYSTEM_INFO) {
    let orig: unsafe extern "system" fn(*mut SYSTEM_INFO) = unsafe { std::mem::transmute(ORIG_INFO.load(Ordering::Relaxed)) };
    unsafe { orig(info) };
    if let Some(info) = unsafe { info.as_mut() } {
        clamp(info, MAX.load(Ordering::Relaxed));
    }
}

unsafe extern "system" fn get_native_system_info(info: *mut SYSTEM_INFO) {
    let orig: unsafe extern "system" fn(*mut SYSTEM_INFO) = unsafe { std::mem::transmute(ORIG_NATIVE.load(Ordering::Relaxed)) };
    unsafe { orig(info) };
    if let Some(info) = unsafe { info.as_mut() } {
        clamp(info, MAX.load(Ordering::Relaxed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(n: u32, mask: usize) -> SYSTEM_INFO {
        let mut i: SYSTEM_INFO = unsafe { std::mem::zeroed() };
        i.dwNumberOfProcessors = n;
        i.dwActiveProcessorMask = mask;
        i
    }

    #[test]
    fn sixteen_processors_seen_as_six() {
        // Crazy Speed Arcade: 3 workers per processor, 20 entries: 6 processors at most
        let mut i = info(16, 0xffff);
        clamp(&mut i, 6);
        assert_eq!(i.dwNumberOfProcessors, 6);
        assert_eq!(i.dwActiveProcessorMask, 0x3f);
        assert!(3 * i.dwNumberOfProcessors <= 20);
    }

    #[test]
    fn fewer_processors_unchanged() {
        let mut i = info(4, 0xf);
        clamp(&mut i, 6);
        assert_eq!((i.dwNumberOfProcessors, i.dwActiveProcessorMask), (4, 0xf));
        let mut j = info(16, 0xffff);
        clamp(&mut j, 0);
        assert_eq!(j.dwNumberOfProcessors, 16);
    }

    #[test]
    fn sparse_mask_keeps_its_lowest_processors() {
        let mut i = info(8, 0b1010_1010_1010_1010);
        clamp(&mut i, 3);
        assert_eq!(i.dwActiveProcessorMask, 0b10_1010);
    }
}
