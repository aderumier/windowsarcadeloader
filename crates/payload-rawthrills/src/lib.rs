//! Raw Thrills PC cabinet payload, loaded by `wal-loader` (the games read their I/O board
//! themselves, no driver DLL to replace).
//!
//! The cabinets have a JAMMA USB I/O board (a HID device: buttons, coins, wheel and pedals,
//! lamps) and a USB watchdog. The games open the board through SetupAPI/HID and parse its
//! reports in an I/O thread of their own.
//!
//! * `sdaemon.rs`: the JAMMA USB board games, The Fast and the Furious, its Drift and Super
//!   Bikes, Nicktoons Nitro Racing and H2O Overdrive (`WAL_RAWTHRILLS_GAME`): the board's
//!   reports built from the virtual sticks and handed to the game's report parser.
//! * `h2o.rs`: the `SetControl` games, The Fast and the Furious SuperCars, Super Alpine Racer,
//!   X-Games Snowboarder, Winter X Games SnoCross: the inputs through the game's `SetControl`.
//! * `sb2.rs`: The Fast and the Furious Super Bikes 2: the board inputs in the game's keyboard
//!   table (the dump reads them as keys), the analog values as its floats.
//! * `cars.rs` / `batman.rs`: Cars and Batman: their RIO board behind libusb0 (`rio.rs`).
//! * `nicktoons_3dnow.rs`: Nicktoons math blocks translated from AMD 3DNow to SSE2.
//! * `dd.rs`: Dirty Drivin': its developer keyboard's floats and keys, the coin board's
//!   callback, the switch latches.
//! * `guitarhero.rs`: Guitar Hero Arcade EDITION: gamepad state from the two virtual sticks.
//! * `tmnt.rs` (64-bit): Teenage Mutant Ninja Turtles: its dongle, RIO 2 board and game-rule
//!   library answered through the Mono imports.
//! * `frogger.rs`: Frogger (2011 "S" engine): the USB I/O board's open, IOCTLs and pipes, the
//!   serial JAMMA button reports, the USB watchdog and the HASP dongle's imports stubbed out.
//! * `D:\` (logs, personal bests) redirected to `WindowsLoader` (`WAL_RAWTHRILLS_DDRIVE`).
//! * The cabinet reboot (`ExitWindowsEx`, H2O Overdrive leaving its service menu): the game is
//!   started again by the launcher instead, the process ended at once (its Direct3D device's
//!   teardown crashed in DXVK).
//! * Profile code patches (`WAL_PATCHES`).

#![allow(non_snake_case)]

#[cfg(target_pointer_width = "32")]
mod batman;
#[cfg(target_pointer_width = "32")]
mod cars;
#[cfg(target_pointer_width = "32")]
mod common;
#[cfg(target_pointer_width = "32")]
mod dd;
#[cfg(target_pointer_width = "32")]
mod frogger;
#[cfg(target_pointer_width = "32")]
mod h2o;
#[cfg(target_pointer_width = "32")]
mod injustice;
#[cfg(target_pointer_width = "32")]
mod injustice_binder;
#[cfg(target_pointer_width = "32")]
mod injustice_cards;
#[cfg(target_pointer_width = "32")]
mod injustice_overlay;
#[cfg(target_pointer_width = "32")]
mod guitarhero;
#[cfg(target_pointer_width = "32")]
mod physics_ffb;
#[cfg(target_pointer_width = "32")]
mod rio;
#[cfg(target_pointer_width = "32")]
mod nicktoons_3dnow;
#[cfg(target_pointer_width = "32")]
mod sb2;
#[cfg(target_pointer_width = "32")]
mod sdaemon;
#[cfg(target_pointer_width = "64")]
mod tmnt;

use std::ffi::c_void;

use wal_payload_common::{drive, log, patches};
use windows_sys::Win32::Foundation::{HINSTANCE, TRUE};
use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(_module: HINSTANCE, reason: u32, _reserved: *mut c_void) -> i32 {
    // a program of the game folder the game started (payload-common helper.rs): only the
    // cabinet's drives
    if reason == DLL_PROCESS_ATTACH && wal_payload_common::helper::attach("rawthrills helper") {
        wal_payload_common::drive::init("WAL_RAWTHRILLS_DDRIVE", "WindowsLoader");
        return 1;
    }
    if reason == DLL_PROCESS_ATTACH {
        wal_payload_common::start("rawthrills");
        patches::apply();
        drive::init("WAL_RAWTHRILLS_DDRIVE", "WindowsLoader");
        reboot_init();
        let game = std::env::var("WAL_RAWTHRILLS_GAME").unwrap_or_default();
        // TMNT, the only 64-bit game: its cabinet libraries answered through Mono's imports
        #[cfg(target_pointer_width = "64")]
        let _ = tmnt::init(game.trim());
        #[cfg(target_pointer_width = "32")]
        if !frogger::init(game.trim()) && !guitarhero::init(game.trim()) && !h2o::init(game.trim()) && !injustice::init(game.trim()) && !sb2::init(game.trim()) && !dd::init(game.trim()) && !cars::init(game.trim()) && !batman::init(game.trim()) {
            sdaemon::init();
        }
        log!("rawthrills: initialized");
    }
    TRUE
}

/// `ExitWindowsEx` (the cabinet reboot): the launcher starts the game again, the process ends
/// at once.
unsafe extern "system" fn exit_windows_ex(flags: u32, _reason: u32) -> i32 {
    log!("rawthrills: the game reboots the cabinet (ExitWindowsEx {flags:#x}): started again");
    wal_payload_common::request_relaunch("");
    // the request reaches the launcher before the connection is torn down
    std::thread::sleep(std::time::Duration::from_millis(300));
    unsafe {
        windows_sys::Win32::System::Threading::TerminateProcess(windows_sys::Win32::System::Threading::GetCurrentProcess(), 0)
    };
    1
}

#[cfg(target_pointer_width = "32")]
static EXIT_PROCESS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `ExitProcess`: logged with the game addresses on the stack (who ends the game).
#[cfg(target_pointer_width = "32")]
unsafe extern "system" fn exit_process(code: u32) {
    let mut sp = 0usize;
    let at = &mut sp as *mut usize as usize;
    let mut callers = Vec::new();
    for i in 0..256 {
        let v = unsafe { ((at + i * 4) as *const usize).read_volatile() };
        if (0x401000..0x700000).contains(&v) {
            callers.push(format!("{v:#x}"));
        }
        if callers.len() >= 12 {
            break;
        }
    }
    log!("rawthrills: ExitProcess({code}) from {}", callers.join(" "));
    let orig: unsafe extern "system" fn(u32) = unsafe { std::mem::transmute(EXIT_PROCESS.load(std::sync::atomic::Ordering::Relaxed)) };
    unsafe { orig(code) }
}

fn reboot_init() {
    #[cfg(target_pointer_width = "32")]
    if let Some(o) = unsafe { wal_payload_common::iat::hook("kernel32.dll", "ExitProcess", exit_process as *const () as usize) } {
        EXIT_PROCESS.store(o, std::sync::atomic::Ordering::Relaxed);
    }
    if unsafe { wal_payload_common::iat::hook("user32.dll", "ExitWindowsEx", exit_windows_ex as *const () as usize) }.is_some() {
        log!("rawthrills: cabinet reboot made a relaunch");
    }
    #[cfg(target_pointer_width = "32")]
    reboot_sites();
    #[cfg(target_pointer_width = "32")]
    volume_buttons();
}

/// The volume buttons only move through the service menu (its navigation with the panel's
/// buttons): outside it they no longer change the game's volume (a d-pad's up / down pressed in a
/// race), the code reading them jumped over to its next input. The volume is the PC's
/// (`WAL_VOLUME`).
#[cfg(target_pointer_width = "32")]
fn volume_buttons() {
    const SITES: [(&str, common::Site, &[u8]); 5] = [
        // VOLUME DOWN, then UP, call the volume change (0x456040)
        ("fnf", (0x4414ac, &[0x68, 0x0f, 0x10, 0x00, 0x00]), &[0xe9, 0x81, 0x00, 0x00, 0x00]),
        // the volume change at the buttons' repeat (0x46f2e0)
        ("drift", (0x45794d, &[0x68, 0x0f, 0x10, 0x00, 0x00]), &[0xe9, 0x9f, 0x00, 0x00, 0x00]),
        ("superbikes", (0x44c251, &[0x68, 0x0f, 0x10, 0x00, 0x00]), &[0xe9, 0x9f, 0x00, 0x00, 0x00]),
        // VOLUME DOWN, then UP, pressed or held (the volume change 0x47fa60)
        ("superbikes2", (0x46ac4a, &[0x68, 0x0f, 0x00, 0x01, 0x00]), &[0xe9, 0x95, 0x01, 0x00, 0x00]),
        // its volume bar (0x447060) left at once
        ("dirtydrivin", (0x44707f, &[0x83, 0x3d, 0x88, 0xc3, 0x98, 0x00, 0x00]), &[0xe9, 0x2e, 0x02, 0x00, 0x00, 0x90, 0x90]),
    ];
    let game = std::env::var("WAL_RAWTHRILLS_GAME").unwrap_or_default();
    let Some((_, site, code)) = SITES.iter().find(|(name, ..)| name.eq_ignore_ascii_case(game.trim())) else { return };
    if !common::matches(*site) {
        log!("rawthrills: unexpected volume button code at {:#x}, left alone", site.0);
        return;
    }
    common::write(site.0, code);
    log!("rawthrills: the volume buttons kept to the service menu");
}

/// The cabinet's reboot after a change of the game's settings (the link's DIP switches, its
/// machine ID) where the dump removed its `ExitWindowsEx`: The Fast and the Furious's reboot
/// function (its call removed), Super Bikes' and SuperCars' (made a `ret`: the game then stood
/// still in an endless loop), Super Bikes 2's endless Sleep after the jumped over call (its
/// "Rebooting!!!" screen left). Each goes to [`reboot`]: the game started again.
#[cfg(target_pointer_width = "32")]
fn reboot_sites() {
    const SITES: [(&str, common::Site); 4] = [
        ("fnf", (0x477b90, &[0x83, 0xec, 0x14, 0x8d, 0x44, 0x24, 0x00, 0x56])),
        ("superbikes", (0x450b10, &[0xc3, 0x90, 0x90, 0x56, 0xc7, 0x44, 0x24, 0x04])),
        ("supercars", (0x460b30, &[0xc3, 0x90, 0x90, 0x68, 0xb4, 0xa0, 0x62, 0x00])),
        ("superbikes2", (0x46989a, &[0x8b, 0x35, 0x7c, 0x71, 0x71, 0x00, 0x6a, 0x64])),
    ];
    let game = std::env::var("WAL_RAWTHRILLS_GAME").unwrap_or_default();
    let Some((_, site)) = SITES.iter().find(|(name, _)| name.eq_ignore_ascii_case(game.trim())) else { return };
    if !common::matches(*site) {
        log!("rawthrills: unexpected reboot code at {:#x}, left alone", site.0);
        return;
    }
    common::redirect(site.0, reboot as *const () as usize);
    log!("rawthrills: the cabinet's reboot (removed in this dump) made a relaunch");
}

#[cfg(target_pointer_width = "32")]
unsafe extern "C" fn reboot() {
    unsafe { exit_windows_ex(0, 0) };
}
