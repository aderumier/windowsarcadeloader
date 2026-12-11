//! Servers the cabinet starts beside the game (`WAL_TYPEX_SERVERS`): Usagi Online's launcher
//! (game.exe) starts the game with its local message relay and lobby daemons, which the game
//! connects to before anything else (its network check screen never ends without them).
//!
//! `WAL_TYPEX_SERVERS=<program> <args>;...`: programs of the game directory (paths relative to
//! it), each started by the game's payload in its own folder, without a window, ended with the
//! game: with the payload as a helper ([`wal_payload_common::helper`]), the cabinet's drives
//! redirected for them too (Usagi's daemons read `d:/config/gameconf.txt`).

use std::path::Path;

use wal_payload_common::{helper, log};

pub(crate) fn init() {
    let Ok(list) = std::env::var("WAL_TYPEX_SERVERS") else { return };
    let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) else { return };
    for entry in list.split(';').map(str::trim).filter(|e| !e.is_empty()) {
        let (program, args) = entry.split_once(' ').unwrap_or((entry, ""));
        if helper::spawn(&dir, program, args) {
            log!("servers: {entry} started");
        }
    }
}
