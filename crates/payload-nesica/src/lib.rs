//! NESiCAxLive payload.
//!
//! NESiCA games import `iDmacDrv32.dll` (the Taito Type X I/O driver) statically, so this
//! DLL is dropped in its place in the game run directory: it is loaded before the game
//! entry point without any injector, implements the FastIO driver API on top of the
//! virtual arcade stick, and starts the other emulated services (registry, NESYS).
//!
//! NESiCAxLive 2 games import `NxL2Core.dll` instead: the same DLL is installed under that name
//! (system `nesica2`) and implements its API (`nxl2.rs`) on top of the FastIO emulation.
//!
//! Theatrhythm Final Fantasy All-Star Carnival (Unity) calls three native plugins instead: the
//! same DLL is installed under their names (`theatrhythm.rs`).
//!
//! Magician's Dead (Unreal) loads its I/O board DLL and the Leap Motion SDK: this DLL is both
//! (`magiciansdead.rs`, `leap.rs`).
//!
//! Street Fighter V Type Arcade (Unreal) loads Taito's USB I/O library: this DLL is it
//! (`sfv.rs`).
//!
//! Hoshi to Tsubasa no Paradox (Unreal) loads its I/O boards' DLL: this DLL is it (`galaxy.rs`).
//!
//! Groove Coaster (`WAL_NESICA_GAME=groovecoaster` / `groovecoasterex` / `groovecoaster474`): `groovecoaster.rs`.
//!
//! Gunslinger Stratos 2 / 3 (`WAL_NESICA_GAME=gunslinger`, 64-bit, `iDmacDrv64.dll`): `gunslinger.rs`.
//!
//! Love Live! School Idol Festival ~after school ACTIVITY~ Next Stage (`WAL_NESICA_GAME=lovelive`,
//! 64-bit, loaded at its executable's entry point): `lovelive.rs`.
//!
//! Puzzle & Dragons Battle Tournament (`WAL_NESICA_GAME=puzzledragons`): `puzzledragons.rs`.
//!
//! BlazBlue Continuum Shift II (`WAL_NESICA_GAME=bbcs2`): free play (`bbcs2.rs`).
//!
//! Tetote X Connect (Unity) is loaded at its executable's entry point; its native plugins'
//! functions are the payload's (`tetote.rs`).

#![allow(non_snake_case)]

#[cfg(target_pointer_width = "32")]
mod bbcs2;
mod crypttrace;
mod drive;
mod fastio;
// 64-bit only (Hoshi to Tsubasa no Paradox)
#[cfg(target_pointer_width = "64")]
mod galaxy;
#[cfg(target_pointer_width = "64")]
mod galaxy_items;
#[cfg(target_pointer_width = "64")]
mod galaxy_match;
#[cfg(target_pointer_width = "64")]
mod galaxy_server;
#[cfg(target_pointer_width = "64")]
mod galaxy_tables;
mod grip;
mod groovecoaster;
mod groovecoaster_server;
mod gunslinger;
mod hidmouse;
mod lobby;
mod lovelive;
mod lovelive_player;
mod lovelive_server;
// 64-bit only (Magician's Dead; the Leap SDK's MSVC x64 names)
#[cfg(target_pointer_width = "64")]
mod leap;
#[cfg(target_pointer_width = "64")]
mod magiciansdead;
#[cfg(target_pointer_width = "64")]
mod magiciansdead_server;
mod mouse;
mod nesys;
mod nesystrace;
mod nxl2;
#[cfg(target_pointer_width = "32")]
mod puzzledragons;
#[cfg(target_pointer_width = "32")]
mod puzzledragons_server;
mod rfid;
// 64-bit only (Street Fighter V Type Arcade)
#[cfg(target_pointer_width = "64")]
mod sfv;
#[cfg(target_pointer_width = "64")]
mod sfv_english;
mod theatrhythm;
mod theatrhythm_mono;
mod theatrhythm_nesys;
mod theatrhythm_player;
mod theatrhythm_server;
mod tetote;
mod tetote_server;
use wal_payload_common::wm_touch_screen as wmtouch;

use std::ffi::c_void;
use wal_payload_common::{log, patches};
use windows_sys::Win32::Foundation::{HINSTANCE, TRUE};
use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;

pub use fastio::*;

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(module: HINSTANCE, reason: u32, _reserved: *mut c_void) -> i32 {
    // a program of the game folder the game started (payload-common helper.rs): only the
    // cabinet's drives
    if reason == DLL_PROCESS_ATTACH && wal_payload_common::helper::attach("nesica helper") {
        wal_payload_common::drive::init("WAL_NESICA_DDRIVE", "WindowsLoader");
        return 1;
    }
    if reason == DLL_PROCESS_ATTACH {
        wal_payload_common::start("nesica");
        patches::apply();
        wal_payload_common::memdiff::start();
        // The game reads its settings before opening the I/O driver: write them now.
        wal_payload_common::nesica_registry::init();
        drive::init();
        // after drive: its CreateFile hooks chain in front of the D: redirection
        rfid::init();
        fastio::init();
        hidmouse::init();
        grip::init();
        mouse::init();
        lobby::init();
        crypttrace::init();
        nesystrace::init();
        if std::env::var("WAL_NESICA_NESYS").map_or(true, |v| v != "0") {
            nesys::start();
        }
        if std::env::var("WAL_NESICA_CRYPT").map_or(true, |v| v != "0") {
            wal_payload_common::crypto::start();
        }
        if theatrhythm::detected(module) {
            theatrhythm::init();
        }
        #[cfg(target_pointer_width = "64")]
        if magiciansdead::detected(module) {
            magiciansdead::init();
        }
        #[cfg(target_pointer_width = "64")]
        if sfv::detected(module) {
            sfv::init();
        }
        #[cfg(target_pointer_width = "64")]
        if galaxy::detected(module) {
            galaxy::init();
        }
        if tetote::detected() {
            tetote::init();
        }
        if groovecoaster::detected() {
            groovecoaster::init();
        }
        if gunslinger::detected() {
            gunslinger::init();
        }
        if lovelive::detected() {
            lovelive::init();
        }
        #[cfg(target_pointer_width = "32")]
        if puzzledragons::detected() {
            puzzledragons::init();
        }
        #[cfg(target_pointer_width = "32")]
        if bbcs2::detected() {
            bbcs2::init();
        }
        log!("nesica: initialized");
    }
    TRUE
}
