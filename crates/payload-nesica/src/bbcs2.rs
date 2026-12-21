//! BlazBlue Continuum Shift II (`WAL_NESICA_GAME=bbcs2`, 32-bit): the common free play option.
//!
//! The game's system settings (a global object, +0x618: the test menu's coin settings, 0x248
//! bytes) are loaded at its start by +0x30EA0 from the game's backup; their play mode (+0x620:
//! 2 FREE PLAY, 3 EVENT MODE, else coins) decides the title's "INSERT COIN(S)" / "FREE PLAY"
//! and the credits. With free play on, the load's end writes 2 there instead of its own check
//! (a mode 1 cabinet not set up for it goes back to 0). Off: the test menu's setting.

use wal_payload_common::log;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

/// `cmp dword [esi+0x620], 1; jne +0x1C; mov ecx, eax; call` in the settings load.
const SITE: usize = 0x30ee9;
const ORIGINAL: [u8; 12] = [0x83, 0xbe, 0x20, 0x06, 0, 0, 0x01, 0x75, 0x1c, 0x8b, 0xc8, 0xe8];

pub(crate) fn detected() -> bool {
    std::env::var("WAL_NESICA_GAME").is_ok_and(|v| v.trim().eq_ignore_ascii_case("bbcs2"))
}

pub(crate) fn init() {
    if wal_payload_common::free_play("WAL_NESICA_FREEPLAY") != Some(true) {
        return;
    }
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    if unsafe { ((exe + SITE) as *const [u8; 12]).read_unaligned() } != ORIGINAL {
        log!("bbcs2: unknown executable at +{SITE:#x}: free play not set");
        return;
    }
    // mov dword [esi+0x620], 2; jmp +0x19 (the load's end, its result in ebx)
    wal_payload_common::patches::apply_list(&format!("{SITE:x}:C7862006000002000000EB19"));
    log!("bbcs2: free play");
}
