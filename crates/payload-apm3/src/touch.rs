//! A touch screen game (`WAL_APM3_TOUCH=1`: Otoshu DX, Unity 2018 IL2CPP). The screen's touches
//! are player 1's gun (the mouse, or the pointer `lx` / `ly`) and the `touch` input (its
//! trigger, the profile's `native_map`), posted as the game window's left mouse button: Unity
//! reads touch screens' presses as its mouse. The real mouse and keyboard never reach the game
//! (`input_filter`, the Unity player's cursor polls answered with the payload's cursor).
//! A dot where it touches over the Direct3D 11 picture (the game shows no cursor): the common
//! crosshair option (`WAL_CROSSHAIR=1`, off by default; `WAL_CROSSHAIR_SIZE` its diameter in
//! percent of the picture's height, 1.5; `WAL_CROSSHAIR_COLOR` `RRGGBB`, red).
//! The `pinch_in` / `pinch_out` inputs turn the mouse wheel where it touches, a notch every
//! 60 ms while held: the zoom of the games whose window takes the wheel as a two finger pinch.
//! `WAL_APM3_POINTER_PINCH=1`: they are also a two finger pinch, the window's pointer
//! messages (`WM_POINTERDOWN` / `UPDATE` / `UP`, pointers 2 and 3 on both sides of the touch
//! point, closing or opening, again while held), the game's `GetPointerInfo` answered for them
//! (Tapping Skill Test: the cabinet's touch screen, some rounds take no wheel). With a touch
//! surface (the profile's `input.touch`: a touchpad or touchscreen's fingers), one finger
//! touches where it is and two are a two finger pinch where they are.
//! `WAL_APM3_TOUCH_POINTER=pedals-right-stick`: the pointer is the mouse mapped to the pedals or
//! the right stick, whichever moved last (`gun::pedals_or_right_stick`): the left stick stays
//! the game's lever (Otoshu DX: the ship moves and shoots with the lever and buttons while the
//! touch drags it).
//! `WAL_APM3_WM_TOUCH=1`: the touches are also Windows touch input (`WM_TOUCH`,
//! `wal_payload_common::wm_touch`), Unity's `Input.touches`, which the mouse never fills: Otoshu
//! DX's rhythm sections judge those only (a touch beginning on the note's place at the line).
//! `WAL_APM3_TOUCH_TAPS=<x>,<y>[|<x>,<y>...];...`: the `tap1` to `tap4` inputs touch these places
//! (fractions of the picture) while held, each place its own touch point (`WM_TOUCH` only; a tap
//! with several places touches them all at once): buttons for the rhythm lanes. `WAL_APM3_TOUCH_TAPS_WHEN=<module>+<rva>,<offset>,...`: only while the byte at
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

const WM_POINTERUPDATE: u32 = 0x0245;
const WM_POINTERDOWN: u32 = 0x0246;
const WM_POINTERUP: u32 = 0x0247;
/// `POINTER_MESSAGE_FLAG_INRANGE | INCONTACT | FIRSTBUTTON` (`wParam`'s high word).
const POINTER_FLAGS_CONTACT: usize = 0x0002 | 0x0004 | 0x0010;
/// The pinch's pointer ids (the mouse is 1).
const PINCH_IDS: [u32; 2] = [2, 3];
/// A pinch's fingers' distance from the touch point, in picture heights: closed, open.
const PINCH_SPAN: (f32, f32) = (0.03, 0.25);
/// A pinch's turns (8 ms each) from one end of its span to the other.
const PINCH_STROKE_TURNS: u32 = 30;

static REAL_GET_POINTER_INFO: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `GetPointerInfo(id, POINTER_INFO*)`: the pinch's pointers are touches (`PT_TOUCH`).
unsafe extern "system" fn get_pointer_info(id: u32, info: *mut u32) -> i32 {
    if PINCH_IDS.contains(&id) {
        if !info.is_null() {
            // POINTER_INFO (96 bytes on 64-bit, 88 on 32-bit): pointerType, pointerId, the rest 0
            unsafe { std::ptr::write_bytes(info.cast::<u8>(), 0, if cfg!(target_pointer_width = "64") { 96 } else { 88 }) };
            unsafe { *info = 2 };
            unsafe { *info.add(1) = id };
        }
        return 1;
    }
    match REAL_GET_POINTER_INFO.load(std::sync::atomic::Ordering::Relaxed) {
        0 => 0,
        real => {
            let real: unsafe extern "system" fn(u32, *mut u32) -> i32 = unsafe { std::mem::transmute(real) };
            unsafe { real(id, info) }
        }
    }
}

/// Posts pointer message `message` of pointer `id` at client point (`x`, `y`).
fn post_pointer(hwnd: *mut core::ffi::c_void, message: u32, id: u32, (x, y): (i32, i32)) {
    use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;
    let mut at = POINT { x, y };
    unsafe { ClientToScreen(hwnd, &mut at) };
    let flags = if message == WM_POINTERUP { 0x0002 } else { POINTER_FLAGS_CONTACT };
    let lparam = ((at.y as u16 as isize) << 16) | at.x as u16 as isize;
    unsafe { PostMessageW(hwnd, message, flags << 16 | id as usize, lparam) };
}

pub(crate) fn enabled() -> bool {
    crate::env("WAL_APM3_TOUCH").is_some_and(|v| v == "1")
}

/// `WAL_APM3_TOUCH_TAPS`: the places of `tap1`.. (fractions of the picture), several per tap
/// (`|` between them) touched together.
fn taps() -> Vec<Vec<(f32, f32)>> {
    crate::env("WAL_APM3_TOUCH_TAPS")
        .unwrap_or_default()
        .split(';')
        .map(|tap| {
            tap.split('|')
                .filter_map(|p| {
                    let (x, y) = p.split_once(',')?;
                    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
                })
                .collect::<Vec<_>>()
        })
        .filter(|places| !places.is_empty())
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
    wal_payload_common::crash::watch_window(gun::find_window);
    let pointer = pointer();
    let pointer_pinch = crate::env("WAL_APM3_POINTER_PINCH").is_some_and(|v| v == "1");
    if pointer_pinch {
        let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
        let real = unsafe { wal_payload_common::iat::hook_module(exe, "user32.dll", "GetPointerInfo", get_pointer_info as *const () as usize) };
        if let Some(real) = real {
            REAL_GET_POINTER_INFO.store(real, std::sync::atomic::Ordering::Relaxed);
        }
        log!("touch: pinch_in / pinch_out a two finger pinch (GetPointerInfo {})", if real.is_some() { "hooked" } else { "import not found" });
    }
    let taps = if wm { taps() } else { Vec::new() };
    let taps_when = crate::env("WAL_APM3_TOUCH_TAPS_WHEN");
    if !taps.is_empty() {
        log!("touch: tap points {taps:?} (while {taps_when:?})");
    }
    std::thread::spawn(move || {
        // the taps held at the last turn (bit n: tap n + 1)
        let mut taps_was = 0u32;
        let (mut was, mut last, mut pinch_turn, mut wheel_turn) = (false, (i32::MIN, i32::MIN), 0u32, 0u32);
        // the pointer pinch's stroke: its center and direction
        let (mut pinch_center, mut pinch_dir) = ((0i32, 0i32), 0i32);
        // the touch surface's two fingers down (pointers 2 and 3), where they are
        let mut pinch_fingers: Vec<(i32, i32)> = Vec::new();
        // a finger was on the touch surface at the last turn
        let mut finger_was = false;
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
            // the touch surface's fingers (the profile's `input.touch`): one touches there, two
            // are a two finger pinch (pointers 2 and 3)
            let fingers = wal_payload_common::touches();
            let finger_at = |&(x, y): &(u16, u16)| ((x as f32 / 65535.0 * cw as f32) as i32, (y as f32 / 65535.0 * ch as f32) as i32);
            if pointer_pinch {
                let two: Vec<(i32, i32)> = fingers.iter().take(2).map(finger_at).collect();
                if two.len() == 2 {
                    let message = if pinch_fingers.is_empty() { WM_POINTERDOWN } else { WM_POINTERUPDATE };
                    if pinch_fingers.is_empty() {
                        log!("touch: two fingers at {:?}", two);
                    }
                    for (id, &at) in PINCH_IDS.into_iter().zip(&two) {
                        post_pointer(hwnd, message, id, at);
                    }
                    pinch_fingers = two;
                } else if !pinch_fingers.is_empty() {
                    for (id, &at) in PINCH_IDS.into_iter().zip(&pinch_fingers) {
                        post_pointer(hwnd, WM_POINTERUP, id, at);
                    }
                    pinch_fingers.clear();
                }
            }
            let one_finger = (fingers.len() == 1).then(|| fingers[0]);
            let position = match one_finger {
                Some((x, y)) => Some((x as f32 / 65535.0, y as f32 / 65535.0)),
                // a finger lifted: the touch ends where it was (the mouse's place after)
                None if fingers.is_empty() && !finger_was => pointer(),
                None => None,
            };
            finger_was = !fingers.is_empty();
            if let Some((x, y)) = position {
                let at = ((x * cw as f32) as i32, (y * ch as f32) as i32);
                if at != last {
                    last = at;
                    post_mouse(hwnd, WM_MOUSEMOVE, at.0, at.1, if was { MK_LBUTTON } else { 0 });
                    if wm && was {
                        touch_point(hwnd, at, touch_id, TOUCHEVENTF_MOVE | TOUCHEVENTF_INRANGE | TOUCHEVENTF_PRIMARY);
                    }
                }
            }
            let touch = crate::touch_held() || one_finger.is_some();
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
                    for (i, places) in taps.iter().enumerate() {
                        let (now, before) = (held >> i & 1 != 0, taps_was >> i & 1 != 0);
                        if !now && !before {
                            continue;
                        }
                        let flags = match (before, now) {
                            (false, true) => TOUCHEVENTF_DOWN | TOUCHEVENTF_INRANGE,
                            (true, true) => TOUCHEVENTF_MOVE | TOUCHEVENTF_INRANGE,
                            _ => TOUCHEVENTF_UP,
                        };
                        for (j, &(x, y)) in places.iter().enumerate() {
                            let mut at = POINT { x: (x * cw as f32) as i32, y: (y * ch as f32) as i32 };
                            unsafe { ClientToScreen(hwnd, &mut at) };
                            points.push(wm_touch::Point { id: 100 + (i * 8 + j) as u32, x: at.x, y: at.y, flags });
                        }
                    }
                    wm_touch::post(hwnd, &points);
                    taps_was = held;
                }
            }
            if pointer_pinch {
                let dir = crate::pinch_held();
                // a stroke: both fingers down, closing (in) or opening (out), lifted at its end
                let fingers = |turn: u32, center: (i32, i32), dir: i32| {
                    let t = turn.min(PINCH_STROKE_TURNS) as f32 / PINCH_STROKE_TURNS as f32;
                    let t = if dir > 0 { t } else { 1.0 - t };
                    let d = ((PINCH_SPAN.0 + (PINCH_SPAN.1 - PINCH_SPAN.0) * t) * ch as f32) as i32;
                    [(center.0 - d, center.1), (center.0 + d, center.1)]
                };
                if pinch_turn > 0 && (dir != pinch_dir || pinch_turn > PINCH_STROKE_TURNS) {
                    // the stroke ends (released, other way, or done): fingers up where they are
                    for (id, at) in PINCH_IDS.into_iter().zip(fingers(pinch_turn - 1, pinch_center, pinch_dir)) {
                        post_pointer(hwnd, WM_POINTERUP, id, at);
                    }
                    pinch_turn = 0;
                }
                if dir != 0 && last.0 != i32::MIN {
                    if pinch_turn == 0 {
                        (pinch_center, pinch_dir) = (last, dir);
                        log!("touch: pinch {} at {:?}", if dir > 0 { "out" } else { "in" }, last);
                    }
                    let message = if pinch_turn == 0 { WM_POINTERDOWN } else { WM_POINTERUPDATE };
                    for (id, at) in PINCH_IDS.into_iter().zip(fingers(pinch_turn, pinch_center, dir)) {
                        post_pointer(hwnd, message, id, at);
                    }
                    pinch_turn += 1;
                }
            }
            // the wheel's notches too (rounds zooming by the wheel, not by a pinch)
            match crate::pinch_held() {
                0 => wheel_turn = 0,
                dir if last.0 != i32::MIN => {
                    if wheel_turn % PINCH_TURNS == 0 {
                        post_wheel(hwnd, dir as i16 * WHEEL_DELTA, last.0, last.1);
                    }
                    wheel_turn += 1;
                }
                _ => {}
            }
        }
    });
}

