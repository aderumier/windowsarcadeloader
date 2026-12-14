//! Sega RingEdge payload, loaded by `wal-loader` (the games link Sega's amLib statically and
//! import no driver DLL).
//!
//! * The kernel drivers amLib opens: SRAM, SMBus (EEPROM, DIP switches), super I/O, DMI
//!   (`devices.rs`), saved in `WAL_RINGEDGE_SAVE` (default `sv`).
//! * The system services it asks over PCP: keychip and master (`pcp.rs`).
//! * The JVS I/O board (Sega 837-14572) on the JVS driver `\\.\mxjvs` (`WAL_TYPEX_JVS_PORT`:
//!   `COM4` for games using the serial port), the board shared with Type X (payload-common
//!   `jvs_board.rs`).
//! * amLib's own log (`WAL_RINGEDGE_AMLOG`, `amlog.rs`).
//! * The card daemon and its magnetic card reader (`WAL_RINGEDGE_CARD_DAEMON`, `card.rs`).
//! * A CTR-251500 serial touch panel (`WAL_RINGEDGE_TOUCH`, `touch.rs`), a 3M MicroTouch one
//!   (`WAL_RINGEDGE_MICROTOUCH`, `microtouch.rs`); the game's Windows mouse from player 1's
//!   pointer (`WAL_RINGEDGE_MOUSE`, `mouse.rs`).
//! * Medal cabinet boards: Medal no Gunman's (`gunman.rs`), Lady Luck's (`satellite.rs`).
//! * Cabinets linked across PCs (`WAL_LINK`, payload-common `link.rs`): K.O. Drive's
//!   (`kodrive.rs`), Sega Racing Classic's (`racingclassic.rs`), Sonic & Sega All-Stars Racing's
//!   (`ssasr.rs`), the others' (amNetwork's address: the cabinet's link address, `pcp.rs`).
//! * Profile code patches (`WAL_PATCHES`), free play ones (`WAL_RINGEDGE_FREEPLAY_PATCHES`, with
//!   the common free play option); `WAL_RINGEDGE_CWD`: the game's working directory,
//!   relative to its own.

#![allow(non_snake_case)]

mod allnetproc;
mod amlog;
mod bbserver;
mod card;
mod devices;
mod diva;
mod ffb;
mod happy_playground;
mod iccard;
mod kodrive;
mod gun_outputs;
mod gunman;
mod lamp;
mod maimai;
mod maimai_server;
mod microtouch;
mod mouse;
mod mushiking;
mod mushiking_binder;
mod mushiking_mgcard;
mod pcp;
mod racingclassic;
mod rawmouse;
mod rfid;
mod satellite;
mod sfcserver;
mod ssasr;
mod touch;

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use wal_payload_common::{log, patches, serial};
use windows_sys::Win32::Foundation::{HINSTANCE, TRUE};
use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(_module: HINSTANCE, reason: u32, _reserved: *mut c_void) -> i32 {
    // a program of the game folder the game started (payload-common helper.rs): only the
    // cabinet's drives
    if reason == DLL_PROCESS_ATTACH && wal_payload_common::helper::attach("ringedge helper") {
        return 1;
    }
    if reason == DLL_PROCESS_ATTACH {
        // the game's card daemon (picodaemon.exe): its card reader only
        if card::daemon() {
            return TRUE;
        }
        // maimai's player 1 screen alone: the Direct3D 9 shims' settings (read at start)
        maimai::screen_env();
        wal_payload_common::start("ringedge");
        gun_outputs::init();
        // the game's working directory, relative to its own (its files are found from there)
        if let Ok(dir) = std::env::var("WAL_RINGEDGE_CWD") {
            let ok = std::env::set_current_dir(dir.trim()).is_ok();
            log!("ringedge: working directory {} ({:?})", dir.trim(), if ok { std::env::current_dir().ok() } else { None });
        }
        patches::apply();
        zero_heap();
        // WAL_RINGEDGE_OFFLINE=1: the game's network check, ALL.Net and the in-shop network
        // skipped, with its own patches (WAL_RINGEDGE_OFFLINE_PATCHES, the WAL_PATCHES format)
        if std::env::var("WAL_RINGEDGE_OFFLINE").is_ok_and(|v| v.trim() == "1")
            && let Ok(list) = std::env::var("WAL_RINGEDGE_OFFLINE_PATCHES")
        {
            log!("ringedge: offline cabinet");
            patches::apply_list(&list);
        }
        // the common free play option (WAL_RINGEDGE_FREEPLAY, else WAL_FREEPLAY): the game's own
        // free play check patched (WAL_RINGEDGE_FREEPLAY_PATCHES, the WAL_PATCHES format)
        if wal_payload_common::free_play("WAL_RINGEDGE_FREEPLAY") == Some(true)
            && let Ok(list) = std::env::var("WAL_RINGEDGE_FREEPLAY_PATCHES")
        {
            log!("ringedge: free play");
            patches::apply_list(&list);
        }
        amlog::init();
        // the cabinets on other PCs (WAL_LINK): K.O. Drive's, Sega Racing Classic's, Sonic & Sega
        // All-Stars Racing's, the other games' (the link's address their own, amNetwork's answer)
        kodrive::init();
        racingclassic::init();
        ssasr::init();
        wal_payload_common::link::init();
        // JVS sense line: amJvs reads DSR (0x20) as "board addressed"
        serial::MODEM_STATUS[0].store(0x10, Ordering::Relaxed);
        serial::MODEM_STATUS[1].store(0x30, Ordering::Relaxed);
        wal_payload_common::jvs_board::init("mxjvs");
        happy_playground::init();
        // Border Break Scramble's IC card reader/writer (`WAL_RINGEDGE_IC_CARD`)
        iccard::init();
        // Border Break Scramble's aim control, a raw input mouse (`WAL_RINGEDGE_RAW_MOUSE`)
        rawmouse::init();
        // ports the game opens beside its I/O board, present but silent
        if let Ok(ports) = std::env::var("WAL_RINGEDGE_SILENT_PORTS") {
            serial::install_sink(&ports);
        }
        devices::init();
        wal_payload_common::cg::init();
        ffb::init();
        card::start_daemon();
        touch::init();
        gunman::init();
        satellite::init();
        microtouch::init();
        mushiking::init();
        mushiking_mgcard::init();
        mouse::init();
        // Project DIVA Arcade's network, Aime reader (WAL_RINGEDGE_DIVA=1), touch panel and lamp
        // control board
        diva::init();
        wal_payload_common::elo::init();
        lamp::init();
        // maimai GreeN's LED boards, touch sensors and Aime readers (WAL_RINGEDGE_MAIMAI=1)
        maimai::init();
        // the serial ports the SetupDi enumeration lists (WAL_RINGEDGE_COMPORTS)
        wal_payload_common::comports::init();
        // the touch pointer of the touch screen games (the common crosshair option, `WAL_CROSSHAIR`;
        // Gacchu Guts' card binder draws it after itself: one overlay a payload)
        if !mushiking_binder::active() {
            wal_payload_common::crosshair::init();
        }
        pcp::start();
        log!("ringedge: initialized");
    }
    TRUE
}

static ORIG_ALLOCATE_HEAP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `WAL_RINGEDGE_ZERO_HEAP=1` (debugging): every heap block zeroed (`HEAP_ZERO_MEMORY` added to
/// `RtlAllocateHeap`), for games reading fields they never set.
fn zero_heap() {
    if !std::env::var("WAL_RINGEDGE_ZERO_HEAP").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    match unsafe { wal_payload_common::cg::hotpatch(c"ntdll.dll", c"RtlAllocateHeap", allocate_heap as *const () as usize) } {
        Some(o) => {
            ORIG_ALLOCATE_HEAP.store(o, Ordering::Relaxed);
            log!("ringedge: heap blocks zeroed");
        }
        None => log!("ringedge: ntdll.dll!RtlAllocateHeap not hot patchable"),
    }
}

unsafe extern "system" fn allocate_heap(heap: *mut c_void, flags: u32, size: usize) -> *mut c_void {
    let orig: unsafe extern "system" fn(*mut c_void, u32, usize) -> *mut c_void = unsafe { std::mem::transmute(ORIG_ALLOCATE_HEAP.load(Ordering::Relaxed)) };
    // HEAP_ZERO_MEMORY
    unsafe { orig(heap, flags | 0x8, size) }
}
