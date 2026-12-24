//! Nova Usagi (Konami, game code FA5): the payload is fa5.exe's `libacio.dll` (ACIO bus, card
//! reader, PJEI board `pjei.rs`); its `libtouchpanel.dll` imports are pointed at this DLL's
//! functions of the same names (`touchpanel.rs`), as for Otomedius.

use std::ffi::c_void;

use wal_payload_common::{iat, log};

/// The game: fa5.exe.
pub fn detected() -> bool {
    crate::file_name(std::ptr::null_mut()).eq_ignore_ascii_case("fa5.exe")
}

pub fn init(module: *mut c_void) {
    let mut hooked = 0;
    for (name, address) in crate::otomedius::exports(module) {
        if name.starts_with("ac_touchpanel_") && unsafe { iat::hook("libtouchpanel.dll", &name, address) }.is_some() {
            hooked += 1;
        }
    }
    // the e-Amusement services: the loader's server or an external one (WAL_KONAMI_EASRV,
    // WAL_KONAMI_SERVICES), as for Winning Eleven 2008
    crate::winning_eleven::eamuse_init();
    log!("nova usagi: {hooked} libtouchpanel imports answered by the payload");
}
