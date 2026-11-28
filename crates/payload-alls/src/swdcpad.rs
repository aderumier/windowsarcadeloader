//! Sega World Drivers Championship's wheel buttons and paddles: on the cabinet they are wired to
//! the indicator board (838-15415, its own USB device), which the game reads as XInput pad 0
//! (`XINPUT1_3.dll` imported by ordinal: #2 `XInputGetState`, #3 `XInputSetState`), not through
//! the I/O board. As segatools' swdchook (zinput.c): the paddles are the shoulders (left LB,
//! right RB), the buttons blue X, green A, red B, yellow Y. Player 1's `b2`-`b5` (blue, green,
//! red, yellow) and `b6` / `b7` (left / right paddle) answered; the other pads absent (the real
//! pads never reach the game).

use std::sync::atomic::{AtomicU32, Ordering};

use wal_payload_common::{iat, input, log};
use wal_protocol::button as b;

const ERROR_SUCCESS: u32 = 0;
const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;

const XINPUT_GAMEPAD_LEFT_SHOULDER: u16 = 0x0100;
const XINPUT_GAMEPAD_RIGHT_SHOULDER: u16 = 0x0200;
const XINPUT_GAMEPAD_A: u16 = 0x1000;
const XINPUT_GAMEPAD_B: u16 = 0x2000;
const XINPUT_GAMEPAD_X: u16 = 0x4000;
const XINPUT_GAMEPAD_Y: u16 = 0x8000;

/// XINPUT_STATE: packet number, then XINPUT_GAMEPAD (buttons, triggers, sticks).
#[repr(C)]
struct State {
    packet: u32,
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    sticks: [i16; 4],
}

static PACKET: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn get_state(index: u32, state: *mut State) -> u32 {
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| log!("swdcpad: XInputGetState({index}) first call"));
    if index != 0 || state.is_null() {
        return ERROR_DEVICE_NOT_CONNECTED;
    }
    let held = input(0).buttons;
    let mut buttons = 0u16;
    for (button, bit) in [
        (b::B2, XINPUT_GAMEPAD_X),
        (b::B3, XINPUT_GAMEPAD_A),
        (b::B4, XINPUT_GAMEPAD_B),
        (b::B5, XINPUT_GAMEPAD_Y),
        (b::B6, XINPUT_GAMEPAD_LEFT_SHOULDER),
        (b::B7, XINPUT_GAMEPAD_RIGHT_SHOULDER),
    ] {
        if held & button != 0 {
            buttons |= bit;
        }
    }
    static LAST: AtomicU32 = AtomicU32::new(0);
    if LAST.swap(buttons as u32, Ordering::Relaxed) != buttons as u32 {
        log!("swdcpad: buttons {buttons:#06x}");
    }
    unsafe {
        *state = State {
            packet: PACKET.fetch_add(1, Ordering::Relaxed),
            buttons,
            left_trigger: 0,
            right_trigger: 0,
            sticks: [0; 4],
        };
    }
    ERROR_SUCCESS
}

unsafe extern "system" fn set_state(index: u32, _vibration: *mut u16) -> u32 {
    if index == 0 { ERROR_SUCCESS } else { ERROR_DEVICE_NOT_CONNECTED }
}

/// Hooks the game executable's XInput imports.
pub(crate) fn init() {
    let exe = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    let got = unsafe { iat::hook_ordinal(exe, "XINPUT1_3.dll", 2, get_state as *const () as usize) };
    unsafe { iat::hook_ordinal(exe, "XINPUT1_3.dll", 3, set_state as *const () as usize) };
    log!("swdcpad: the wheel's buttons and paddles as XInput pad 0 ({})", if got.is_some() { "hooked" } else { "XInputGetState import not found" });
}
