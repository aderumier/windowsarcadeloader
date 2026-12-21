//! Arcade PC: PC-based arcade games without a cabinet I/O API to replace (Galaxy Rangers).
//!
//! Galaxy Rangers (Unity, 64-bit): the dump's community `Assembly-CSharp.dll` reads the guns
//! as XInput pads (`Controls.ini`). Our 64-bit payload is that `xinput1_3.dll`: four pads from
//! the virtual sticks, the real keyboard and mouse filtered (docs §6.3i).
//!
//! Native inputs for `native_map`: `trigger reload change start coin offscreen` (every player)
//! and player 1's operator keys `menu menu_up menu_down menu_left menu_right`.
//!
//! Top Gun (32-bit, `WAL_ARCADEPC_BOARD=syfire`): the payload emulates its dongle and its COM1
//! I/O board; natives `trigger offscreen coin settings left right replenish refill door`.
//! Games with one of the DemulShooter BepInEx plugins (Quick Shot Arcade): the profile's
//! `WAL_DEMUL_PORT` makes the payload the plugin's TCP client (the guns) and the poster of its
//! keyboard keys; natives `trigger reload action change offscreen key_<name>` (docs §6.3i).
//! Polar Wars (32-bit, `WAL_ARCADEPC_BOARD=unrealio`): the payload is its UnrealIO board's
//! `UnrealHid.dll`; natives `trigger start coin` and the operator's `setting left right up`.
//! Hog Wild (32-bit, `WAL_ARCADEPC_BOARD=interface`): the payload is its `Interface.dll` (the
//! original library forwarded, its parallel port board emulated); natives `coin start service
//! test accelerator brake gear_high gear_low view steer_left steer_right`, the left stick steers.
//! Pigs Might Fly (32-bit, `WAL_ARCADEPC_BOARD=gamewax`): the payload is its USB board, no Shell;
//! natives `start lever coin`.
//! Space Warp 66 (64-bit, `WAL_ARCADEPC_BOARD=spacewarp`): the payload is its two serial boards;
//! natives `coin start left right up down menu ok`, the mouse (`rx`), left stick and `left` /
//! `right` turn the spinner.

use super::{Payload, System};

pub struct ArcadePc;

impl System for ArcadePc {
    fn name(&self) -> &'static str {
        "arcadepc"
    }

    fn payloads(&self) -> &'static [Payload] {
        &[Payload { file: "wal_arcadepc32.dll", install_as: "xinput1_3.dll" }]
    }

    fn payloads64(&self) -> Option<&'static [Payload]> {
        Some(&[
            Payload { file: "wal_arcadepc.dll", install_as: "xinput1_3.dll" },
            // The House of the Dead: Remake's arcade mode (C#, loaded by the payload)
            Payload { file: "WAL.HotdArcade.dll", install_as: "WAL.HotdArcade.dll" },
        ])
    }

    fn hidden(&self) -> &'static [&'static str] {
        // the community build's device list, rewritten at each start
        &["InputDevices.txt"]
    }
}
