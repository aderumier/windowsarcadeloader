//! Afterlife Arcade (Team 5, a Unity 2018.2 zombie survival FPS, 64-bit, Mono):
//! `WAL_ARCADEPC_BOARD=afterlife`.
//!
//! The dump is the PC game turned coin-op by a community mod: its `Assembly-CSharp.dll` patched
//! to call `CoinOp.dll` (title with INSERT COIN, credits, the game started by a coin, no menus,
//! an operator menu on `F2`), which reads every input itself: XInput pads (XInputDotNetPure's
//! `XInputInterface.dll`, which loads `xinput1_3.dll`: this payload), a DualShock 4 over HID,
//! the keyboard and mouse (Unity's `Input`). Its settings are `CoinOp.ini` beside the executable.
//!
//! * Pads: players 1 and 2 (split screen) are full XInput pads built from their virtual sticks:
//!   both sticks, the triggers, every button (natives `a b x y lb rb lt rt back start l3 r3
//!   dup ddown dleft dright`). The mod's BACK is the coin (`PadCoin=1`), START a player's start.
//! * Mouse: the player's mouse (the launcher's gun, its position a wrapping counter on the
//!   `accel` / `brake` axes) turns the view: its speed is the right stick's deflection
//!   (`WAL_AFTERLIFE_MOUSE_SPEED`: mouse pixels a second at full tilt).
//! * Keyboard: the real one filtered (`input_filter`); native `menu` posts `F2` (the operator
//!   menu, navigated with the pad's d-pad, A and B).
//! * `CoinOp.ini` (the profile hides the dump's: the mod writes its settings and counters there,
//!   through a run directory link into the dump; also `CoinOp_scene.txt`, the scene dump its
//!   title screen writes): the run directory's own, `FreePlay` from the common free play option,
//!   the DualShock's HID reading off (`DS4Direct=0`), `EscQuit=0`, `PadCoin=1`, `AutoStart=0`
//!   (the mod's default is on). Never deleted by the payload: Wine deletes a link's target.
//! * Unity's "Configuration" dialog (the player's resolution dialog, on in the game's player
//!   settings) is clicked through (its `Play!` button), as the mod's `aa_setup.exe` did.

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{input, input_filter, log};
use wal_protocol::{Axis, MAX_PLAYERS};

use crate::pads::Gamepad;

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Button(u16),
    LeftTrigger,
    RightTrigger,
    Menu,
}

const NATIVES: &[(&str, Native)] = &[
    ("dup", Native::Button(0x0001)),
    ("ddown", Native::Button(0x0002)),
    ("dleft", Native::Button(0x0004)),
    ("dright", Native::Button(0x0008)),
    ("start", Native::Button(0x0010)),
    ("back", Native::Button(0x0020)),
    ("l3", Native::Button(0x0040)),
    ("r3", Native::Button(0x0080)),
    ("lb", Native::Button(0x0100)),
    ("rb", Native::Button(0x0200)),
    ("a", Native::Button(0x1000)),
    ("b", Native::Button(0x2000)),
    ("x", Native::Button(0x4000)),
    ("y", Native::Button(0x8000)),
    ("lt", Native::LeftTrigger),
    ("rt", Native::RightTrigger),
    ("menu", Native::Menu),
];

/// The panel in the reference pad layout (top X Y R1 L1, bottom A B R2 L2): the PC game's pad
/// buttons where they are on a pad, the stick clicks it uses (run L3, knife R3) on the
/// shoulders it leaves free.
const DEFAULTS: &[(&str, &str)] = &[
    ("b1", "x"),
    ("b2", "y"),
    ("b3", "r3"),
    ("b4", "l3"),
    ("b5", "a"),
    ("b6", "b"),
    ("b7", "rt"),
    ("b8", "lt"),
    ("start", "start"),
    ("coin", "back"),
    ("service", "back"),
    ("test", "menu"),
    ("up", "dup"),
    ("down", "ddown"),
    ("left", "dleft"),
    ("right", "dright"),
];

/// `F2`, the mod's `OperatorKey`.
const VK_F2: u16 = 0x71;

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

/// Mouse pixels a second turning the view at full tilt.
fn mouse_speed() -> f64 {
    static SPEED: OnceLock<f64> = OnceLock::new();
    *SPEED.get_or_init(|| std::env::var("WAL_AFTERLIFE_MOUSE_SPEED").ok().and_then(|v| v.trim().parse().ok()).filter(|v: &f64| *v > 0.0).unwrap_or(1500.0))
}

/// Each player's mouse: the counter's last value and when it was read, the deflection it gave.
struct Mouse {
    at: Instant,
    position: (i16, i16),
    deflection: (i16, i16),
}

static MICE: Mutex<[Option<Mouse>; MAX_PLAYERS]> = Mutex::new([const { None }; MAX_PLAYERS]);

/// Counter units of a mouse pixel (the profile's `mouse_screen: [32768, 32768]`).
const UNITS_PER_PIXEL: f64 = 2.0;

/// The right stick deflection of `player`'s mouse motion (its speed over the last 10 ms at
/// least: the game and Unity both poll the pads).
fn mouse(player: usize, position: (i16, i16)) -> (i16, i16) {
    let mut mice = MICE.lock().unwrap();
    let now = Instant::now();
    let Some(m) = &mut mice[player] else {
        mice[player] = Some(Mouse { at: now, position, deflection: (0, 0) });
        return (0, 0);
    };
    let elapsed = now.duration_since(m.at).as_secs_f64();
    if elapsed < 0.010 {
        return m.deflection;
    }
    let speed = |now: i16, before: i16| {
        let pixels = now.wrapping_sub(before) as f64 / UNITS_PER_PIXEL;
        (pixels / elapsed / mouse_speed() * 32767.0).clamp(-32767.0, 32767.0) as i16
    };
    // XInput's y goes up, the mouse's down
    m.deflection = (speed(position.0, m.position.0), speed(position.1, m.position.1).saturating_neg());
    m.position = position;
    m.at = now;
    m.deflection
}

/// Player `player`'s pad (pads.rs' `XInputGetState`).
pub(crate) fn gamepad(player: usize) -> Gamepad {
    let stick = input(player);
    let (mx, my) = mouse(player, (stick.axis(Axis::Accel), stick.axis(Axis::Brake)));
    let mut pad = Gamepad {
        lx: stick.axis(Axis::LeftX),
        ly: stick.axis(Axis::LeftY).saturating_neg(),
        rx: stick.axis(Axis::RightX).saturating_add(mx),
        ry: stick.axis(Axis::RightY).saturating_neg().saturating_add(my),
        ..Default::default()
    };
    map().for_each_pressed(&stick, |n| match n {
        Native::Button(bit) => pad.buttons |= bit,
        Native::LeftTrigger => pad.left_trigger = 255,
        Native::RightTrigger => pad.right_trigger = 255,
        Native::Menu => {}
    });
    pad
}

fn menu_held() -> bool {
    let mut held = false;
    map().for_each_pressed(&input(0), |n| held |= n == Native::Menu);
    held
}

/// `CoinOp.ini` with `keys` set (the mod reads `key=value` lines anywhere, `;` comments).
fn coinop_ini(keys: &[(&str, String)]) {
    const NAME: &str = "CoinOp.ini";
    let text = std::fs::read_to_string(NAME).unwrap_or_else(|_| "[CoinOp]\r\n".to_string());
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    for (key, value) in keys {
        let line = lines.iter_mut().find(|l| l.split('=').next().is_some_and(|k| k.trim().eq_ignore_ascii_case(key)));
        match line {
            Some(l) => {
                let comment = l.find(';').map(|c| format!("    {}", &l[c..])).unwrap_or_default();
                *l = format!("{key}={value}{comment}");
            }
            None => lines.insert(1.min(lines.len()), format!("{key}={value}")),
        }
    }
    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    match std::fs::write(NAME, out) {
        Ok(()) => log!("afterlife: {NAME}: {}", keys.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")),
        Err(e) => log!("afterlife: {NAME}: {e}"),
    }
}

/// Clicks `Play!` in this process's Unity "Configuration" dialog; whether it was there.
fn skip_unity_dialog() -> bool {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{BM_CLICK, EnumChildWindows, EnumWindows, GetClassNameW, GetWindowTextW, GetWindowThreadProcessId, PostMessageW};

    fn text(hwnd: HWND, class: bool) -> String {
        let mut buf = [0u16; 128];
        let n = unsafe { if class { GetClassNameW(hwnd, buf.as_mut_ptr(), 128) } else { GetWindowTextW(hwnd, buf.as_mut_ptr(), 128) } };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
    unsafe extern "system" fn button(hwnd: HWND, found: LPARAM) -> i32 {
        let t = text(hwnd, false);
        if t.eq_ignore_ascii_case("Play!") || t.eq_ignore_ascii_case("Play") {
            unsafe { *(found as *mut HWND) = hwnd };
            return 0;
        }
        1
    }
    unsafe extern "system" fn window(hwnd: HWND, found: LPARAM) -> i32 {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid != unsafe { GetCurrentProcessId() } || text(hwnd, true) != "#32770" || !text(hwnd, false).contains("Configuration") {
            return 1;
        }
        let mut play: HWND = std::ptr::null_mut();
        unsafe { EnumChildWindows(hwnd, Some(button), &mut play as *mut HWND as LPARAM) };
        if !play.is_null() {
            unsafe { PostMessageW(play, BM_CLICK, 0, 0) };
            unsafe { *(found as *mut bool) = true };
            return 0;
        }
        1
    }
    let mut found = false;
    unsafe { EnumWindows(Some(window), &mut found as *mut bool as LPARAM) };
    found
}

pub(crate) fn init(unity: usize) {
    std::thread::spawn(|| {
        // the dialog comes up after the engine's start, before the first scene
        for _ in 0..600 {
            if skip_unity_dialog() {
                log!("afterlife: Unity configuration dialog: Play!");
                return;
            }
            if !wal_payload_common::gun::find_window().is_null() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    });
    let mut keys = vec![
        ("DS4Direct", "0".to_string()),
        ("EscQuit", "0".to_string()),
        ("PadCoin", "1".to_string()),
        ("AutoStart", "0".to_string()),
        ("KeyboardMouse", "1".to_string()),
    ];
    if let Some(free) = wal_payload_common::free_play("WAL_AFTERLIFE_FREEPLAY") {
        keys.push(("FreePlay", (free as u8).to_string()));
    }
    coinop_ini(&keys);
    crate::pads::custom(gamepad);
    input_filter::init(unity, |_| false);
    // the operator key: a key message for Unity's Input.GetKeyDown
    std::thread::spawn(|| {
        let mut was = false;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(8));
            let is = menu_held();
            if is != was {
                let hwnd = wal_payload_common::gun::find_window();
                if !hwnd.is_null() {
                    input_filter::post_key(hwnd, VK_F2, is);
                    log!("afterlife: F2 {}", if is { "down" } else { "up" });
                    was = is;
                }
            }
        }
    });
    log!("afterlife: pads, mouse view and operator key from the virtual sticks");
}
