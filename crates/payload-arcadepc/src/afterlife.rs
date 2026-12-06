//! Afterlife Arcade (Team 5, a Unity 2018.2 zombie survival FPS, 64-bit, Mono):
//! `WAL_ARCADEPC_BOARD=afterlife`.
//!
//! The PC game as released: its title ("INSERT COIN  Press start"), then a PC menu (single
//! player, split screen multiplayer, options, credits, exit), pads through XInputDotNetPure
//! (`XInputInterface.dll`, which loads `xinput1_3.dll`: this payload), a pause menu on START,
//! the game over screen back to the title.
//!
//! * Pads: players 1 and 2 (split screen) are full XInput pads built from their virtual sticks:
//!   both sticks, the triggers, the buttons (natives `a b x y lb rb lt rt back l3 r3 dup ddown
//!   dleft dright`; the d-pad is also the left stick: the game moves with the stick only). START
//!   is never the game's (no pause menu): native `start` is the payload's.
//! * Mouse: the player's mouse (the launcher's gun, its position a wrapping counter on the
//!   `accel` / `brake` axes) turns the view: its speed is the right stick's deflection
//!   (`WAL_AFTERLIFE_MOUSE_SPEED`: mouse pixels a second at full tilt).
//! * Keyboard: the real one filtered (`input_filter`).
//! * Coin-op title: `MainMenu_Script.Update` (the title's "press start" gate and the PC menu)
//!   is replaced (Mono's compiled code jumps to the payload's): its text reads INSERT COIN /
//!   PRESS START (a credit or free play), player 1's start (a credit) calls `Enter` (one player),
//!   player 2's (two credits) `EnterMultiplayer` (split screen): the PC menu never opens.
//!   Native `coin` adds a credit at any time; free play (`WAL_FREEPLAY`): no credits needed.
//! * Unity's "Configuration" dialog (the player's resolution dialog, on in the game's player
//!   settings) is clicked through (its `Play!` button).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::mono::{self, Mono, P, mono};
use wal_payload_common::{input, input_filter, log};
use wal_protocol::{Axis, MAX_PLAYERS};

use crate::pads::Gamepad;

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Button(u16),
    LeftTrigger,
    RightTrigger,
    /// a player's start: the payload's (the title's game start), never the game's (its pause menu)
    Start,
    /// a coin: a credit
    Coin,
}

const NATIVES: &[(&str, Native)] = &[
    ("dup", Native::Button(0x0001)),
    ("ddown", Native::Button(0x0002)),
    ("dleft", Native::Button(0x0004)),
    ("dright", Native::Button(0x0008)),
    ("start", Native::Start),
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
    ("coin", Native::Coin),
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
    ("coin", "coin"),
    ("service", "coin"),
    ("up", "dup"),
    ("down", "ddown"),
    ("left", "dleft"),
    ("right", "dright"),
];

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
        Native::Start | Native::Coin => {}
    });
    // the game moves with the left stick only: the d-pad is its full tilt
    let dpad = |minus: u16, plus: u16| match (pad.buttons & minus != 0, pad.buttons & plus != 0) {
        (true, false) => Some(-32767),
        (false, true) => Some(32767),
        _ => None,
    };
    if let Some(x) = dpad(0x0004, 0x0008) {
        pad.lx = x;
    }
    if let Some(y) = dpad(0x0002, 0x0001) {
        pad.ly = y;
    }
    pad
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

/// Free play (`WAL_FREEPLAY`, on by default): a game starts without credits.
fn free_play() -> bool {
    wal_payload_common::free_play("WAL_AFTERLIFE_FREEPLAY").unwrap_or(true)
}

/// Credits (coins), at most [`MAX_CREDITS`].
static CREDITS: AtomicUsize = AtomicUsize::new(0);
const MAX_CREDITS: usize = 9;

/// Whether `player` holds the native `native`.
fn held(player: usize, native: Native) -> bool {
    let mut held = false;
    map().for_each_pressed(&input(player), |n| held |= n == native);
    held
}

/// The players' coins: each press a credit.
fn coin_thread() {
    let mut was = [false; 2];
    loop {
        std::thread::sleep(std::time::Duration::from_millis(8));
        for (player, was) in was.iter_mut().enumerate() {
            let is = held(player, Native::Coin);
            if is && !*was {
                let n = (CREDITS.load(Ordering::Relaxed) + 1).min(MAX_CREDITS);
                CREDITS.store(n, Ordering::Relaxed);
                log!("afterlife: coin: {n} credit(s)");
            }
            *was = is;
        }
    }
}

/// The game's classes and methods, found once Mono has loaded it.
struct Found {
    enter: P,
    enter_multiplayer: P,
    press_start: usize,
    text_in_children: P,
    text_type: P,
    set_text: P,
}

unsafe impl Send for Found {}
unsafe impl Sync for Found {}

static FOUND: OnceLock<Found> = OnceLock::new();

fn setup(m: &Mono) {
    let game = m.image("Assembly-CSharp");
    let core = m.image("UnityEngine.CoreModule");
    let ui = m.image("UnityEngine.UI");
    let menu = m.class(game, "", "MainMenu_Script");
    let text = m.class(ui, "UnityEngine.UI", "Text");
    let field = m.field(menu, "m_pressStartButton");
    let found = Found {
        enter: m.method(menu, "Enter", 0),
        enter_multiplayer: m.method(menu, "EnterMultiplayer", 0),
        press_start: if field.is_null() { 0 } else { m.offset(field) },
        // (Type, includeInactive): the one-argument one is also GetComponentInChildren<T>(bool)
        text_in_children: m.method(m.class(core, "UnityEngine", "GameObject"), "GetComponentInChildren", 2),
        text_type: m.pin(m.type_object(text)),
        set_text: m.method(text, "set_text", 1),
    };
    if [found.enter, found.enter_multiplayer, found.text_in_children, found.text_type, found.set_text].iter().any(|p| p.is_null()) || found.press_start == 0 {
        log!("afterlife: MainMenu_Script not found: the PC menu stays");
        return;
    }
    let _ = FOUND.set(found);
    let title = m.replace(m.method(menu, "Update", 0), title_update as *const () as usize);
    log!("afterlife: coin-op title (MainMenu_Script.Update replaced): {title}");
}

/// The title screen last seen (its `MainMenu_Script`), whether its game was started.
static TITLE: AtomicUsize = AtomicUsize::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
/// The players' start held at the title's last frame.
static START_HELD: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
/// The title's text shown last (0: none yet), its frames.
static SHOWN: AtomicUsize = AtomicUsize::new(0);
static FRAMES: AtomicUsize = AtomicUsize::new(0);

/// `MainMenu_Script.Update`, each frame of the title screen: its text, the players' start.
unsafe extern "system" fn title_update(this: P) {
    let (Some(m), Some(f)) = (mono(), FOUND.get()) else { return };
    if TITLE.swap(this as usize, Ordering::Relaxed) != this as usize {
        // a new title screen (the start, a game over): its first frame
        STARTED.store(false, Ordering::Relaxed);
        SHOWN.store(0, Ordering::Relaxed);
        for (player, h) in START_HELD.iter().enumerate() {
            h.store(held(player, Native::Start), Ordering::Relaxed);
        }
        log!("afterlife: title screen");
    }
    if STARTED.load(Ordering::Relaxed) {
        return;
    }
    let free = free_play();
    let credits = CREDITS.load(Ordering::Relaxed);
    // the text: when it changes (and every second: a scene's own animation may set it)
    let state = if free { 1 } else { 2 + credits };
    if SHOWN.swap(state, Ordering::Relaxed) != state || FRAMES.fetch_add(1, Ordering::Relaxed) % 60 == 0 {
        // the scene's text box fits a short line only (a longer one wraps out of it: nothing shown)
        let line = if free || credits > 0 { "PRESS START" } else { "INSERT COIN" };
        title_text(m, f, this, line);
    }
    for player in 0..2 {
        let is = held(player, Native::Start);
        if START_HELD[player].swap(is, Ordering::Relaxed) || !is {
            continue;
        }
        let cost = player + 1;
        if !free && credits < cost {
            log!("afterlife: player {} start: {credits} credit(s), {cost} needed", player + 1);
            continue;
        }
        if !free {
            CREDITS.fetch_sub(cost, Ordering::Relaxed);
        }
        STARTED.store(true, Ordering::Relaxed);
        let method = if player == 0 { f.enter } else { f.enter_multiplayer };
        let ok = m.invoke(method, this, &mut []).is_some();
        log!("afterlife: {} game started{}", if player == 0 { "1 player" } else { "2 players" }, if ok { "" } else { ": it threw" });
        title_text(m, f, this, "");
        return;
    }
}

/// The title's "press start" text (`m_pressStartButton`'s `Text`) set to `line`.
fn title_text(m: &Mono, f: &Found, menu: P, line: &str) {
    let button = unsafe { mono::read::<usize>(menu as *const u8, f.press_start) };
    if button == 0 {
        return;
    }
    let mut inactive = true;
    let Some(text) = m.invoke(f.text_in_children, button as P, &mut [f.text_type, (&raw mut inactive).cast()]).filter(|t| !t.is_null()) else { return };
    m.invoke(f.set_text, text, &mut [m.string(line)]);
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
    std::thread::spawn(|| {
        let m = loop {
            if let Some(m) = mono()
                && !m.domain().is_null()
                && !m.image("Assembly-CSharp").is_null()
                && !m.image("UnityEngine.UI").is_null()
                && m.attach()
            {
                break m;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        setup(m);
    });
    std::thread::spawn(coin_thread);
    crate::pads::custom(gamepad);
    input_filter::init(unity, |_| false);
    log!("afterlife: pads and mouse view from the virtual sticks, free play {}", free_play());
}
