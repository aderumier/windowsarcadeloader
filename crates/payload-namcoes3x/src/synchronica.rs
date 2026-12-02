//! Synchronica (Bandai Namco, 2015, `app\sync_release.exe` REV3.67.08, Direct3D 11, 32-bit): a
//! touch screen rhythm game. The payload is the game's `bngrw.dll` (the Banapassport reader).
//!
//! * USB dongle: the Namco key enumeration (0x863890, `(index, out) -> count`, the 0x628-byte
//!   device record: id at +0x22, 12-wchar serial at +0x428) answers one key 0x0c10 whose
//!   serial the dongle checker (0x4e5a50) accepts: 12 digits, "2731" (0xaab), then "1".
//! * I/O board: NA-JV on COM3 (`jvs.rs`): the operator switches and the coin.

use wal_payload_common::log;
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::{game_base, safe_read};

/// PE timestamp and image size of `sync_release.exe` (REV3.67.08).
const BUILD: (u32, u32) = (0x5d7a_046a, 0xec_3000);

/// The executable's preferred base: the addresses below are virtual addresses at it.
const IMAGE_BASE: usize = 0x40_0000;

/// The USB key enumeration.
const USB_KEY_ENUM: usize = 0x86_3890;

/// The dongle's serial: "2731" (the title), "1", then the key's own digits.
const SERIAL: &[u8; 12] = b"273110000001";

pub(crate) fn is_synchronica() -> bool {
    let base = game_base();
    let Some(pe) = safe_read::<u32>(base + 0x3c).map(|p| p as usize) else { return false };
    if pe > 0x1000 || safe_read::<u32>(base + pe) != Some(0x4550) {
        return false;
    }
    (safe_read::<u32>(base + pe + 8), safe_read::<u32>(base + pe + 24 + 56)) == (Some(BUILD.0), Some(BUILD.1))
}

/// The address of virtual address `va` of the executable, where it is loaded.
fn at(va: usize) -> usize {
    game_base() + va - IMAGE_BASE
}

pub(crate) fn init() {
    wal_payload_common::start("namcoes3-synchronica");
    log!("synchronica: Synchronica REV3.67.08");
    // mov eax, usb_key_enum; jmp eax
    let mut jump = [0xB8, 0, 0, 0, 0, 0xFF, 0xE0];
    jump[1..5].copy_from_slice(&(usb_key_enum as *const () as usize as u32).to_le_bytes());
    unsafe { patch(USB_KEY_ENUM, &[0x55, 0x8b, 0xec, 0x81, 0xec, 0x6c, 0x06, 0x00, 0x00], &jump, "usb key enumeration") };
    wal_payload_common::input_filter::init(game_base(), |_| false);
    wal_payload_common::input_filter::own_mouse(game_base());
    touch_screen();
    // the I/O library opens the board's port itself
    let wajvio = unsafe { GetModuleHandleA(c"wajvio.dll".as_ptr().cast()) } as usize;
    crate::jvs::init(&[game_base(), wajvio]);
    if let Some(free) = wal_payload_common::free_play("WAL_NAMCOES3_FREEPLAY") {
        free_play(free);
    }
}

/// The game settings (test mode, `F:\save\game_setting.xml`): a pointer to the pointer to
/// them; their free play byte.
const GAME_SETTING: usize = 0x11f_0b64;
const FREE_PLAY: usize = 4;

/// Free play on or off whatever the test mode says: the I/O manager's copy of the setting
/// (0x7a0db5, `movzx edx, byte [ecx+4]`, its credits) is the option, and the setting itself is
/// kept at it (the test mode and the attract's credit line show it).
fn free_play(free: bool) {
    unsafe { patch(0x7a_0db5, &[0x0f, 0xb6, 0x51, 0x04], &[0x31, 0xd2, 0xb2, free as u8], "free play") };
    log!("synchronica: free play {}", if free { "on" } else { "off" });
    std::thread::spawn(move || loop {
        let setting = safe_read::<u32>(at(GAME_SETTING)).and_then(|p| safe_read::<u32>(p as usize)).unwrap_or(0) as usize;
        if setting != 0 && safe_read::<u8>(setting + FREE_PLAY).is_some_and(|v| v != free as u8) {
            unsafe { *((setting + FREE_PLAY) as *mut u8) = free as u8 };
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    });
}

/// The touch screen: a ready 10-finger digitizer (`GetSystemMetrics`), the game's imports of
/// the touch functions answered, the fingers posted as `WM_TOUCH` (`wm_touch_screen`).
fn touch_screen() {
    use wal_payload_common::iat::hook_module;
    use wal_payload_common::wm_touch_screen as touch;
    let base = game_base();
    unsafe {
        if let Some(real) = hook_module(base, "user32.dll", "GetSystemMetrics", touch::get_system_metrics as *const () as usize) {
            touch::GET_SYSTEM_METRICS.store(real, std::sync::atomic::Ordering::Relaxed);
        }
        hook_module(base, "user32.dll", "RegisterTouchWindow", touch::register_touch_window as *const () as usize);
        hook_module(base, "user32.dll", "GetTouchInputInfo", touch::get_touch_input_info as *const () as usize);
        hook_module(base, "user32.dll", "CloseTouchInputHandle", touch::close_touch_input_handle as *const () as usize);
    }
    touch::start("synchronica", "WAL_SYNCHRONICA_TOUCH");
    std::thread::spawn(window_size);
    // a dot where player 1's gun (the mouse) touches: the game shows no cursor
    if wal_payload_common::crosshairs(true) {
        let size = std::env::var("WAL_CROSSHAIR_SIZE").ok().and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(1.5);
        wal_payload_common::pointer_d3d11::init(wal_payload_common::pointer_d3d11::Dot {
            color: [1.0, 0.125, 0.125],
            size: (size / 100.0).clamp(0.005, 0.2),
            position: wal_payload_common::gun::gun_in_picture,
            crosshair: false,
        });
    }
}

/// The window's size for the touches: the game scales them by the client size its window
/// procedure (0x469b40, its object in `GWLP_USERDATA`) takes from `WM_SIZE` (0x469ba8). The
/// window reaches its screen size while it is created (the payload's window hooks), before the
/// object is attached: without a `WM_SIZE` after it, every touch is at infinity. One is sent
/// once the object is there.
fn window_size() {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowLongA, SendMessageW, WM_SIZE};
    const GWLP_USERDATA: i32 = -21;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let hwnd = wal_payload_common::gun::find_window();
        if hwnd.is_null() || unsafe { GetWindowLongA(hwnd, GWLP_USERDATA) } == 0 {
            continue;
        }
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetClientRect(hwnd, &mut r) };
        if r.right <= 0 || r.bottom <= 0 {
            continue;
        }
        let size = (r.right as u32 & 0xffff) | (r.bottom as u32 & 0xffff) << 16;
        unsafe { SendMessageW(hwnd, WM_SIZE, 0, size as isize) };
        log!("synchronica: window size {}x{} given to the game (its touches)", r.right, r.bottom);
        return;
    }
}

/// The USB key enumeration: one key, record `index` written to `out`.
unsafe extern "C" fn usb_key_enum(_index: i32, out: *mut u8) -> i32 {
    if !out.is_null() {
        unsafe {
            std::ptr::write_bytes(out, 0, 0x628);
            *(out.add(0x22) as *mut u16) = 0x0c10;
            let wide = out.add(0x428) as *mut u16;
            for (i, b) in SERIAL.iter().enumerate() {
                *wide.add(i) = *b as u16;
            }
        }
    }
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| log!("synchronica: usb key: 1 device, serial {}", String::from_utf8_lossy(SERIAL)));
    1
}

/// Writes `replacement` at virtual address `va` when the code there is `expected`.
unsafe fn patch(va: usize, expected: &[u8], replacement: &[u8], name: &str) {
    let address = at(va) as *mut u8;
    if unsafe { std::slice::from_raw_parts(address, expected.len()) } != expected {
        log!("synchronica: {name}: unexpected code at {va:#x}, not patched");
        return;
    }
    let mut old = 0;
    unsafe {
        VirtualProtect(address.cast(), replacement.len(), PAGE_EXECUTE_READWRITE, &mut old);
        std::ptr::copy_nonoverlapping(replacement.as_ptr(), address, replacement.len());
        VirtualProtect(address.cast(), replacement.len(), old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), address.cast(), replacement.len());
    }
    log!("synchronica: {name} patched");
}
