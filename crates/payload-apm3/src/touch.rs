//! A touch screen game (`WAL_APM3_TOUCH=1`: Otoshu DX, Unity 2018 IL2CPP). The screen's touches
//! are player 1's gun (the mouse, or the pointer `lx` / `ly`) and the `touch` input (its
//! trigger, the profile's `native_map`), posted as the game window's left mouse button: Unity
//! reads touch screens' presses as its mouse. The real mouse and keyboard never reach the game
//! (`input_filter`, the Unity player's cursor polls answered with the payload's cursor).
//! A dot where it touches over the Direct3D 11 picture (the game shows no cursor): the common
//! crosshair option (`WAL_CROSSHAIR=1`, off by default; `WAL_CROSSHAIR_SIZE` its diameter in
//! percent of the picture's height, 1.5; `WAL_CROSSHAIR_COLOR` `RRGGBB`, red).
//! The `pinch_in` / `pinch_out` inputs turn the mouse wheel where it touches, a notch every
//! 60 ms while held: the zoom of the games whose window takes the wheel as a two finger pinch
//! (Tapping Skill Test).
//! `WAL_APM3_TOUCH_POINTER=pedals-right-stick`: the pointer is the mouse mapped to the pedals or
//! the right stick, whichever moved last (`gun::pedals_or_right_stick`): the left stick stays
//! the game's lever (Otoshu DX: the ship moves and shoots with the lever and buttons while the
//! touch drags it).
//! `WAL_APM3_WM_TOUCH=1`: the touches are also Windows touch input (`WM_TOUCH`,
//! `wal_payload_common::wm_touch`), Unity's `Input.touches`, which the mouse never fills: Otoshu
//! DX's rhythm sections judge those only (a touch beginning on the note's place at the line).
//! `WAL_APM3_TOUCH_TAPS=<x>,<y>;...`: the `tap1` to `tap4` inputs touch these places (fractions
//! of the picture) while held, each its own touch point (`WM_TOUCH` only): buttons for the
//! rhythm lanes. `WAL_APM3_TOUCH_TAPS_WHEN=<module>+<rva>,<offset>,...`: only while the byte at
//! the end of that pointer chain (as `WAL_APM3_PEEK`'s) is not 0 (Otoshu DX: a rhythm section
//! is on), the buttons keep their other inputs meanwhile.

use std::time::Duration;

use wal_payload_common::input_filter::{own_mouse, post_mouse, post_raw_buttons, post_wheel};
use wal_payload_common::wm_touch::{self, TOUCHEVENTF_DOWN, TOUCHEVENTF_INRANGE, TOUCHEVENTF_MOVE, TOUCHEVENTF_PRIMARY, TOUCHEVENTF_UP};
use wal_payload_common::{gun, log, pointer_d3d11};
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE};

/// `wParam`'s left button flag.
const MK_LBUTTON: usize = 0x0001;
/// A mouse wheel notch.
const WHEEL_DELTA: i16 = 120;
/// The touch thread's turns between two wheel notches of a held pinch (8 ms each).
const PINCH_TURNS: u32 = 8;

pub(crate) fn enabled() -> bool {
    crate::env("WAL_APM3_TOUCH").is_some_and(|v| v == "1")
}

/// `WAL_APM3_TOUCH_TAPS`: the places of `tap1`.. (fractions of the picture).
fn taps() -> Vec<(f32, f32)> {
    crate::env("WAL_APM3_TOUCH_TAPS")
        .unwrap_or_default()
        .split(';')
        .filter_map(|p| {
            let (x, y) = p.split_once(',')?;
            Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
        })
        .take(crate::TAPS)
        .collect()
}

/// The byte at the end of pointer chain `<module>+<rva>,<offset>,...` (the module's address
/// plus rva read as a pointer, plus each offset read as a pointer but the last), if readable.
fn chain_byte(chain: &str) -> Option<u8> {
    let (module, rest) = chain.split_once('+')?;
    let mut parts = rest.split(',').map(|p| usize::from_str_radix(p.trim().trim_start_matches("0x"), 16).ok());
    let wide: Vec<u16> = module.encode_utf16().chain(Some(0)).collect();
    let base = unsafe { GetModuleHandleW(wide.as_ptr()) } as usize;
    if base == 0 {
        return None;
    }
    let mut address = base + parts.next()??;
    for offset in parts {
        let p = unsafe { *(address as *const usize) };
        if p < 0x10000 {
            return None;
        }
        address = p + offset?;
    }
    Some(unsafe { *(address as *const u8) })
}

/// Where the touch pointer is in the game's picture (`WAL_APM3_TOUCH_POINTER`).
fn pointer() -> fn() -> Option<(f32, f32)> {
    match crate::env("WAL_APM3_TOUCH_POINTER").as_deref() {
        Some("pedals-right-stick") => gun::pedals_or_right_stick_in_picture,
        _ => gun::gun_in_picture,
    }
}

pub(crate) fn start() {
    let unity = unsafe { GetModuleHandleW(windows_sys::w!("UnityPlayer.dll")) } as usize;
    wal_payload_common::input_filter::init(unity, |_| false);
    own_mouse(unity);
    let wm = crate::env("WAL_APM3_WM_TOUCH").is_some_and(|v| v == "1");
    if wm {
        wm_touch::install(unity);
    }
    log!("touch: player 1's gun touches the screen (Unity player {unity:#x})");
    if wal_payload_common::crosshairs(false) {
        let size = crate::env("WAL_CROSSHAIR_SIZE").and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.5);
        let color = crate::env("WAL_CROSSHAIR_COLOR")
            .and_then(|v| u32::from_str_radix(&v, 16).ok().filter(|_| v.len() == 6))
            .map_or([1.0, 0.125, 0.125], |n| [(n >> 16) as u8, (n >> 8) as u8, n as u8].map(|c| c as f32 / 255.0));
        pointer_d3d11::init(pointer_d3d11::Dot {
            color,
            size: (size / 100.0).clamp(0.005, 0.2),
            position: pointer(),
            crosshair: false,
        });
    }
    let pointer = pointer();
    let taps = if wm { taps() } else { Vec::new() };
    let taps_when = crate::env("WAL_APM3_TOUCH_TAPS_WHEN");
    if !taps.is_empty() {
        log!("touch: tap points {taps:?} (while {taps_when:?})");
    }
    std::thread::spawn(move || {
        // the taps held at the last turn (bit n: tap n + 1)
        let mut taps_was = 0u32;
        let (mut was, mut last, mut pinch_turn) = (false, (i32::MIN, i32::MIN), 0u32);
        // the touch point's id: a new one at each touch
        let mut touch_id = 0u32;
        let touch_point = |hwnd, (x, y): (i32, i32), id, flags| {
            let mut at = POINT { x, y };
            unsafe { ClientToScreen(hwnd, &mut at) };
            wm_touch::post(hwnd, &[wm_touch::Point { id, x: at.x, y: at.y, flags }]);
        };
        loop {
            std::thread::sleep(Duration::from_millis(8));
            let hwnd = gun::find_window();
            if hwnd.is_null() {
                continue;
            }
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            unsafe { GetClientRect(hwnd, &mut r) };
            // the game's client units: a stretched desktop's (`WAL_DESKTOP_CLIENT`)
            let (cw, ch) = wal_payload_common::desktop::client_size().unwrap_or((r.right, r.bottom));
            if let Some((x, y)) = pointer() {
                let at = ((x * cw as f32) as i32, (y * ch as f32) as i32);
                if at != last {
                    last = at;
                    post_mouse(hwnd, WM_MOUSEMOVE, at.0, at.1, if was { MK_LBUTTON } else { 0 });
                    if wm && was {
                        touch_point(hwnd, at, touch_id, TOUCHEVENTF_MOVE | TOUCHEVENTF_INRANGE | TOUCHEVENTF_PRIMARY);
                    }
                }
            }
            let touch = crate::touch_held();
            if touch != was && last.0 != i32::MIN {
                log!("touch: {} at {:?}", if touch { "down" } else { "up" }, last);
                post_mouse(hwnd, if touch { WM_LBUTTONDOWN } else { WM_LBUTTONUP }, last.0, last.1, if touch { MK_LBUTTON } else { 0 });
                post_raw_buttons(hwnd, if touch { 1 } else { 2 });
                if wm {
                    if touch {
                        touch_id = touch_id.wrapping_add(1);
                    }
                    let flags = if touch { TOUCHEVENTF_DOWN | TOUCHEVENTF_INRANGE } else { TOUCHEVENTF_UP };
                    touch_point(hwnd, last, touch_id, flags | TOUCHEVENTF_PRIMARY);
                }
            }
            was = touch;
            if !taps.is_empty() {
                let on = taps_when.as_deref().is_none_or(|chain| chain_byte(chain).is_some_and(|b| b != 0));
                let held = if on { crate::taps_held() } else { 0 };
                if held != taps_was {
                    let mut points = Vec::new();
                    for (i, &(x, y)) in taps.iter().enumerate() {
                        let (now, before) = (held >> i & 1 != 0, taps_was >> i & 1 != 0);
                        if !now && !before {
                            continue;
                        }
                        let flags = match (before, now) {
                            (false, true) => TOUCHEVENTF_DOWN | TOUCHEVENTF_INRANGE,
                            (true, true) => TOUCHEVENTF_MOVE | TOUCHEVENTF_INRANGE,
                            _ => TOUCHEVENTF_UP,
                        };
                        let mut at = POINT { x: (x * cw as f32) as i32, y: (y * ch as f32) as i32 };
                        unsafe { ClientToScreen(hwnd, &mut at) };
                        points.push(wm_touch::Point { id: 100 + i as u32, x: at.x, y: at.y, flags });
                    }
                    wm_touch::post(hwnd, &points);
                    taps_was = held;
                }
            }
            match crate::pinch_held() {
                0 => pinch_turn = 0,
                dir if last.0 != i32::MIN => {
                    if pinch_turn % PINCH_TURNS == 0 {
                        post_wheel(hwnd, dir as i16 * WHEEL_DELTA, last.0, last.1);
                    }
                    pinch_turn += 1;
                }
                _ => {}
            }
        }
    });
}

