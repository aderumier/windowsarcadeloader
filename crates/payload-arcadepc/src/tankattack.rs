//! Allied Tank Attack / Tank Attack II (Injoy Motion, Unity 3.3 / Mono, 32-bit,
//! `TankII-single.exe`): `WAL_ARCADEPC_BOARD=tankattack`, x86 build.
//!
//! On the cabinet a separate I/O program fed the game through `MemAPI32.dll`'s shared memory
//! (`GDEGetBit` / `GDESetBit`, register 0x30: the controls, encoded, at 911-925, decoded by
//! `VectorUtility.dll`; credits, the start / continue handshake at 456, the page at 36, the seat
//! belts at 457, the motion seat). The dump is a community package whose `MemAPI32.dll`,
//! `MyMemAPI.dll`, `VectorUtility.dll` and `Plugins\Memapi32.dll` (one library) are that whole
//! board: coins and credits (`tankattack.ini` `[Coin]`), starts, continues, the encoded controls,
//! read from XInput pads (`xinput1_4.dll`, else `xinput1_3.dll`: the profile disables the first,
//! the payload is the second) and keys (`GetAsyncKeyState`).
//!
//! * Pads: players 1 and 2 (pads 1 and 2), from their virtual sticks: the yoke on the left stick
//!   (x turns, y raises / lowers the cannon: the library's right stick y; the directions at full
//!   deflection: up raises), fire (A), change weapon
//!   (B), the forward pedal (RT, also the `accel` axis), brake / back (LT, also `brake`), start,
//!   coin (BACK).
//! * Keys: the real keyboard filtered (`input_filter`, the executable's messages and every
//!   `GetAsyncKeyState`); service = the library's service credit (F9).
//! * `tankattack.ini` (hidden from the run directory by the profile, the run directory's own):
//!   `FreePlay` from the common option, `CoinPlay` / `CoinContinue` from
//!   `WAL_TANKATTACK_COIN_PLAY` / `WAL_TANKATTACK_COIN_CONTINUE`, seat belts fastened
//!   (`SeatBelt=3`: a game needs them), the pads on. Written before the library loads (the
//!   payload is loaded at the executable's entry point).
//! * Screen: Unity 3.3 takes its size from the registry (`HKCU\Software\InjoyMotion\Tanks_II`,
//!   `Screenmanager Resolution Width` / `Height`, fullscreen; 16:9 only: a 1280x1024 fullscreen
//!   became 1280x720): the largest 16:9 size of the screen (or `WAL_DESKTOP_SIZE`), windowed,
//!   written before the player reads it; the profile's window options place it over the screen
//!   (stretched on a 4:3 screen, `WAL_KEEP_ASPECT_RATIO`). The game's own `MoveWindow` to its
//!   size (`Procedures.Start`, a Mono `DllImport`: not an import of a module) is left out
//!   (`mono_imports`), and Unity's own resizes to its size are undone (a thread puts the window
//!   back over the screen: the 16:9 picture centered, the whole screen with
//!   `WAL_KEEP_ASPECT_RATIO=0`; Direct3D stretches the picture to it).
//!
//! Natives: `fire change start coin forward brake service`.

use std::sync::OnceLock;

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{input, input_filter, log};
use wal_protocol::Axis;

use crate::pads::Gamepad;

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Fire,
    Change,
    Start,
    Coin,
    Forward,
    Brake,
    Service,
}

const NATIVES: &[(&str, Native)] = &[
    ("fire", Native::Fire),
    ("change", Native::Change),
    ("start", Native::Start),
    ("coin", Native::Coin),
    ("forward", Native::Forward),
    ("brake", Native::Brake),
    ("service", Native::Service),
];

const DEFAULTS: &[(&str, &str)] = &[
    ("b1", "fire"),
    ("b2", "change"),
    ("b5", "fire"),
    ("b6", "change"),
    ("b7", "forward"),
    ("b8", "brake"),
    ("start", "start"),
    ("coin", "coin"),
    ("service", "service"),
];

const XINPUT_GAMEPAD_START: u16 = 0x0010;
const XINPUT_GAMEPAD_BACK: u16 = 0x0020;
const XINPUT_GAMEPAD_A: u16 = 0x1000;
const XINPUT_GAMEPAD_B: u16 = 0x2000;
/// The library's `ServiceCoin` key.
const VK_F9: i32 = 0x78;

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

/// Player `player`'s pad (pads.rs' `XInputGetState`).
pub(crate) fn gamepad(player: usize) -> Gamepad {
    let stick = input(player);
    let mut pad = Gamepad {
        lx: stick.axis(Axis::LeftX),
        // the cannon: the yoke's y (the left stick's, up = raise) and the right stick's
        ry: stick.axis(Axis::LeftY).saturating_neg().saturating_add(stick.axis(Axis::RightY).saturating_neg()),
        left_trigger: stick.axis_u8(Axis::Brake),
        right_trigger: stick.axis_u8(Axis::Accel),
        ..Default::default()
    };
    // the directions (keyboard, d-pad): the yoke at full deflection
    use wal_protocol::button;
    if stick.pressed(button::LEFT) {
        pad.lx = -32767;
    } else if stick.pressed(button::RIGHT) {
        pad.lx = 32767;
    }
    if stick.pressed(button::UP) {
        pad.ry = 32767;
    } else if stick.pressed(button::DOWN) {
        pad.ry = -32767;
    }
    map().for_each_pressed(&stick, |n| match n {
        Native::Fire => pad.buttons |= XINPUT_GAMEPAD_A,
        Native::Change => pad.buttons |= XINPUT_GAMEPAD_B,
        Native::Start => pad.buttons |= XINPUT_GAMEPAD_START,
        Native::Coin => pad.buttons |= XINPUT_GAMEPAD_BACK,
        Native::Forward => pad.right_trigger = 255,
        Native::Brake => pad.left_trigger = 255,
        Native::Service => {}
    });
    pad
}

/// The keys the library sees held: the service credit.
fn key_held(vk: i32) -> bool {
    let mut held = false;
    if vk == VK_F9 {
        map().for_each_pressed(&input(0), |n| held |= n == Native::Service);
    }
    held
}

fn env_number(name: &str, default: u32) -> u32 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

/// `tankattack.ini` beside the executable, `keys` set in their sections (the file's other lines
/// kept: the library's counters).
fn settings(keys: &[(&str, &str, String)]) {
    const NAME: &str = "tankattack.ini";
    let text = std::fs::read_to_string(NAME).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    for (section, key, value) in keys {
        let header = format!("[{section}]");
        let start = match lines.iter().position(|l| l.trim().eq_ignore_ascii_case(&header)) {
            Some(i) => i,
            None => {
                lines.push(header);
                lines.len() - 1
            }
        };
        let end = lines[start + 1..].iter().position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |i| start + 1 + i);
        let line = format!("{key}={value}");
        match lines[start + 1..end].iter().position(|l| l.split('=').next().is_some_and(|k| k.trim().eq_ignore_ascii_case(key))) {
            Some(i) => lines[start + 1 + i] = line,
            None => lines.insert(end, line),
        }
    }
    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    match std::fs::write(NAME, out) {
        Ok(()) => log!("tankattack: {NAME}: {}", keys.iter().map(|(_, k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")),
        Err(e) => log!("tankattack: {NAME}: {e}"),
    }
}

/// Unity's screen settings: the screen's largest 16:9 size, windowed.
fn screen() {
    use windows_sys::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD, RegCloseKey, RegCreateKeyExW, RegSetValueExW};
    let (sw, sh) = wal_payload_common::desktop::size().unwrap_or_else(wal_payload_common::desktop::screen_size);
    let (w, h) = if sw * 9 <= sh * 16 { (sw, sw * 9 / 16) } else { (sh * 16 / 9, sh) };
    let mut key: HKEY = std::ptr::null_mut();
    let path: Vec<u16> = "Software\\InjoyMotion\\Tanks_II\0".encode_utf16().collect();
    let status = unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, std::ptr::null(), 0, KEY_SET_VALUE, std::ptr::null(), &mut key, std::ptr::null_mut()) };
    if status != 0 {
        log!("tankattack: registry: error {status}");
        return;
    }
    for (name, value) in [("Screenmanager Resolution Width", w as u32), ("Screenmanager Resolution Height", h as u32), ("Screenmanager Is Fullscreen mode", 0)] {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        unsafe { RegSetValueExW(key, name.as_ptr(), 0, REG_DWORD, value.to_le_bytes().as_ptr(), 4) };
    }
    unsafe { RegCloseKey(key) };
    log!("tankattack: screen {sw}x{sh}: window {w}x{h}");
}

/// `MoveWindow(hwnd, x, y, w, h, repaint)` of the game's code: the payload placed the window.
unsafe extern "system" fn move_window(_hwnd: *mut std::ffi::c_void, _x: i32, _y: i32, _w: i32, _h: i32, _repaint: i32) -> i32 {
    1
}

fn resolve(name: &str, module: &str) -> Option<usize> {
    (module == "user32.dll" && name == "MoveWindow").then_some(move_window as *const () as usize)
}

/// Keeps the game's window over the screen (Unity sizes it to its picture).
fn keep_window() {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, HWND_TOP, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos};
    let (sw, sh) = wal_payload_common::desktop::screen_size();
    let stretch = std::env::var("WAL_KEEP_ASPECT_RATIO").is_ok_and(|v| v.trim() == "0");
    let (l, t, w, h) = if stretch || sw * 9 == sh * 16 {
        (0, 0, sw, sh)
    } else if sw * 9 < sh * 16 {
        let h = sw * 9 / 16;
        (0, (sh - h) / 2, sw, h)
    } else {
        let w = sh * 16 / 9;
        ((sw - w) / 2, 0, w, sh)
    };
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let hwnd = wal_payload_common::gun::find_window();
            if hwnd.is_null() {
                continue;
            }
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            unsafe { GetWindowRect(hwnd, &mut r) };
            if (r.left, r.top, r.right - r.left, r.bottom - r.top) != (l, t, w, h) {
                unsafe { SetWindowPos(hwnd, HWND_TOP, l, t, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
                log!("tankattack: window {}x{} at {},{} -> {w}x{h} at {l},{t}", r.right - r.left, r.bottom - r.top, r.left, r.top);
            }
        }
    });
}

pub(crate) fn init(exe: usize) {
    screen();
    keep_window();
    wal_payload_common::mono_imports::hook(resolve);
    let free = wal_payload_common::free_play("WAL_TANKATTACK_FREEPLAY").unwrap_or(false);
    settings(&[
        ("Coin", "CoinPlay", env_number("WAL_TANKATTACK_COIN_PLAY", 1).clamp(1, 9).to_string()),
        ("Coin", "CoinContinue", env_number("WAL_TANKATTACK_COIN_CONTINUE", 1).clamp(1, 9).to_string()),
        ("Coin", "FreePlay", (free as u8).to_string()),
        ("Game", "SeatBelt", "3".to_string()),
        ("Input", "Gamepad", "1".to_string()),
    ]);
    crate::pads::custom(gamepad);
    // Unity 3.3: the player is the executable
    input_filter::init(exe, key_held);
    log!("tankattack: pads and service key from the virtual sticks");
}
