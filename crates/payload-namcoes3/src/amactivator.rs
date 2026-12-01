//! The AMActivator library (`amactivator.dll`, Bandai Namco's newer cabinets: JoJo's Bizarre
//! Adventure: Last Survivor, Mobile Suit Gundam Extreme Vs. 2 OverBoost), its imports by the
//! game answered: the USB key unlocked, the cabinet signature and its one-time key valid.

use wal_payload_common::{iat, log};

/// The AMActivator library (v28: the USB key's BitLocker unlock, the cabinet signature and its
/// one-time key), answered as bananatools' `platform/amactivator.c`: done, valid, never busy.
mod activator {
    use std::ffi::c_void;

    pub(super) static HANDLE: [u8; 0x3E8] = [0; 0x3E8];
    pub(super) extern "system" fn create() -> *const c_void {
        HANDLE.as_ptr().cast()
    }
    pub(super) extern "system" fn nothing(_h: usize) {}
    pub(super) extern "system" fn set(_h: usize, _value: usize, _len: usize) -> u64 {
        0
    }
    pub(super) extern "system" fn yes(_h: usize) -> bool {
        true
    }
    pub(super) extern "system" fn no(_h: usize) -> bool {
        false
    }
    pub(super) extern "system" fn generation(_h: usize) -> i32 {
        1
    }
    /// `GetSignatureLastStatus`, `GetOneTimeKeyLastStatus`: 3 (done)
    pub(super) extern "system" fn status(_h: usize) -> i32 {
        3
    }
    pub(super) extern "system" fn one_time_key(_h: usize) -> i32 {
        99_999_999
    }
    pub(super) extern "system" fn expiration(_h: usize) -> u32 {
        u32::MAX
    }
}

pub(crate) fn hook(base: usize, game: &str) {
    let hooks: &[(&str, usize)] = &[
        ("AMActivator_Create", activator::create as *const () as usize),
        ("AMActivator_Destroy", activator::nothing as *const () as usize),
        ("AMActivator_Update", activator::nothing as *const () as usize),
        ("AMActivator_SetDevelopmentMode", activator::nothing as *const () as usize),
        ("AMActivator_IsBusy", activator::no as *const () as usize),
        ("AMActivator_SetUSBSerialID", activator::set as *const () as usize),
        ("AMActivator_SetUSBProductID", activator::set as *const () as usize),
        ("AMActivator_SetUSBVendorID", activator::set as *const () as usize),
        ("AMActivator_SetUSBBitLockerPassword", activator::set as *const () as usize),
        ("AMActivator_BitLockerLock", activator::yes as *const () as usize),
        ("AMActivator_BitLockerUnlock", activator::yes as *const () as usize),
        ("AMActivator_RequestSignature", activator::yes as *const () as usize),
        ("AMActivator_RequestOneTimeKey", activator::yes as *const () as usize),
        ("AMActivator_Restore", activator::yes as *const () as usize),
        ("AMActivator_GetSignatureGeneration", activator::generation as *const () as usize),
        ("AMActivator_GetSignatureLastStatus", activator::status as *const () as usize),
        ("AMActivator_GetOneTimeKeyLastStatus", activator::status as *const () as usize),
        ("AMActivator_GetOneTimeKey", activator::one_time_key as *const () as usize),
        ("AMActivator_GetOneTimeKeyExpiration", activator::expiration as *const () as usize),
    ];
    let mut hooked = 0;
    for &(name, f) in hooks {
        if unsafe { iat::hook_module(base, "amactivator.dll", name, f) }.is_some() {
            hooked += 1;
        }
    }
    if hooked > 0 {
        log!("{game}: AMActivator answered ({hooked} functions)");
    }
}

static REQUEST_SIGNATURE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `AMActivator_RequestSignature(activator)` (EXVS2-POC's hook): the signature's expiration
/// (+344) set to 2099, the library's own request then.
extern "system" fn request_signature(h: usize) -> bool {
    if h != 0 {
        unsafe { *((h + 344) as *mut u64) = 4_070_908_800 };
    }
    let real: extern "system" fn(usize) -> bool = unsafe { std::mem::transmute(REQUEST_SIGNATURE.load(std::sync::atomic::Ordering::Relaxed)) };
    real(h)
}

extern "system" fn poc_one_time_key(_h: usize) -> i32 {
    23_323_300
}

extern "system" fn poc_expiration(_h: usize) -> u64 {
    4_070_908_800
}

/// EXVS2-POC's AMActivator hooks (Mobile Suit Gundam Extreme Vs. 2 OverBoost): the library's
/// own object (`Create`), USB key and requests; its background work (`Update`) off, the one-time
/// key and signature done and valid until 2099.
pub(crate) fn hook_library(base: usize, game: &str) {
    let hooks: &[(&str, usize)] = &[
        ("AMActivator_Update", activator::nothing as *const () as usize),
        ("AMActivator_GetOneTimeKeyLastStatus", activator::status as *const () as usize),
        ("AMActivator_GetOneTimeKey", poc_one_time_key as *const () as usize),
        ("AMActivator_GetOneTimeKeyExpiration", poc_expiration as *const () as usize),
        ("AMActivator_GetSignatureLastStatus", activator::status as *const () as usize),
        ("AMActivator_GetSignatureGeneration", activator::generation as *const () as usize),
    ];
    let mut hooked = 0;
    for &(name, f) in hooks {
        if unsafe { iat::hook_module(base, "amactivator.dll", name, f) }.is_some() {
            hooked += 1;
        }
    }
    if let Some(real) = unsafe { iat::hook_module(base, "amactivator.dll", "AMActivator_RequestSignature", request_signature as *const () as usize) } {
        REQUEST_SIGNATURE.store(real, std::sync::atomic::Ordering::Relaxed);
        hooked += 1;
    }
    log!("{game}: AMActivator's library answered ({hooked} functions)");
}
