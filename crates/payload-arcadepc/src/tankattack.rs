//! Allied Tank Attack / Tank Attack II (Injoy Motion, Unity 3.3 / Mono, 32-bit,
//! `TankII-single.exe`): `WAL_ARCADEPC_BOARD=tankattack`, x86 build.
//!
//! On the cabinet a separate I/O program fed the game through `MemAPI32.dll`'s shared memory
//! (`WinPC32`: `GDEGetBit` / `GDESetBit`, register 0x30), the controls encoded at 911-916 and
//! decoded through `VectorUtility.dll` (`WinPC32.MyProtectCode`, loaded by `LoadLibrary`: its
//! `InitialVector3` failing quits the game). Neither library nor the I/O program is in the dump:
//! the payload takes the game's I/O layer over (Mono, [`Mono::replace`]), before the game's first
//! scene:
//!
//! * `WinPC32.Initialize` / `CloseVram` / `GDEGetBit_WinPC32` / `GDESetBit_WinPC32`: the
//!   payload's registers (`MemAPI32.dll` never loaded).
//! * `MyProtectCode.InitialVector3` (true), `FreeVector3`, `GetVector3Version` /
//!   `SetVector3Version`: nothing (`VectorUtility.dll` never loaded).
//! * `WinPC32_Connecter.DecodeController` (each frame, after the game's writes): the I/O program.
//!   It fills `m_ControlData` (the decoded controls `WinPC32_Connecter.GetWinPC32BitsData` reads
//!   the next frame): the yokes (0 / 1 player 1's turn / cannon, 2 / 3 player 2's, 0..65535,
//!   32767 centered, high turns right and lowers the cannon), change weapon (4 / 5), fire
//!   (6 / 7), credits (8, games), coins (9, the ones short of a credit), the starts (10 / 11), coins per game / continue (12 / 13), free
//!   play (14), language (15, 0), the pedals (16 / 17). The page (36): 4 while a game can start
//!   (a credit, free play: the title then takes start) or is on, else 2 (the opening movie). It
//!   answers the game's requests: a start, a continue or player 2's (456 = 1: its coins taken,
//!   456 = 0), the game over's idle (36 = 5). Seat belts fastened (457 = 3).
//!
//! Credits: native `coin` adds a coin, `service` a credit (at any time); a game takes
//! `WAL_TANKATTACK_COIN_PLAY` coins, a continue `WAL_TANKATTACK_COIN_CONTINUE`; free play
//! (`WAL_FREEPLAY`, off by default) takes none.
//!
//! * Controls, players 1 and 2 from their virtual sticks: the yoke on the left stick (x turns,
//!   y raises / lowers the cannon, the right stick's y too; the directions at full deflection),
//!   fire, change weapon, start; player 1's pedals (forward, brake; also the `accel` / `brake`
//!   axes). The real keyboard is filtered (`input_filter`, the game's debug keys included).
//! * Screen: Unity 3.3 takes its size from the registry (`HKCU\Software\InjoyMotion\Tanks_II`,
//!   `Screenmanager Resolution Width` / `Height`, fullscreen; 16:9 only: a 1280x1024 fullscreen
//!   became 1280x720): the largest 16:9 size of the screen (or `WAL_DESKTOP_SIZE`), windowed,
//!   written before the player reads it; it still makes its device full screen (mainData's
//!   default): made windowed at that size (`screenshot::set_windowed_size`; full screen, a
//!   1920x1080 mode on a 1920x1200 screen cut the picture's bottom). The profile's window
//!   options place it over the screen
//!   (stretched on a 4:3 screen, `WAL_KEEP_ASPECT_RATIO`). The game's own `MoveWindow` to its
//!   size (`Procedures.Start`, a Mono `DllImport`: not an import of a module) is left out
//!   (`mono_imports`), and Unity's own resizes to its size are undone (a thread puts the window
//!   back over the screen: the 16:9 picture centered, the whole screen with
//!   `WAL_KEEP_ASPECT_RATIO=0`; Direct3D stretches the picture to it).
//!
//! Natives: `fire change start coin forward brake service`.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::mono::{self, Mono, P, mono};
use wal_payload_common::{input, input_filter, log};
use wal_protocol::Axis;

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

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

/// The I/O program's registers (`GDEGetBit` / `GDESetBit` offsets).
const REGISTERS: usize = 4096;
static REGS: [AtomicI32; REGISTERS] = [const { AtomicI32::new(0) }; REGISTERS];
/// The page: 2 idle, 4 a game can start or is on, 5 the game's request to go idle.
const PAGE: u32 = 36;
const PAGE_IDLE: i32 = 2;
const PAGE_PLAYING: i32 = 4;
const PAGE_TO_IDLE: i32 = 5;
/// The game's start / continue request (1), answered (0).
const TO_PLAY: u32 = 456;
const SEAT_BELTS: u32 = 457;

fn reg(offset: u32) -> i32 {
    REGS.get(offset as usize).map_or(0, |r| r.load(Ordering::Relaxed))
}

fn set_reg(offset: u32, value: i32) {
    if let Some(r) = REGS.get(offset as usize) {
        r.store(value, Ordering::Relaxed);
    }
}

/// Coins inserted, not yet spent.
static COINS: AtomicU32 = AtomicU32::new(0);
/// A game taken (its start), until the game over's idle.
static PLAYING: AtomicBool = AtomicBool::new(false);

struct Found {
    /// `WinPC32.InitializedWinPC32` (a static bool).
    initialized: *mut u8,
    /// `WinPC32_Connecter`'s class and its `m_ControlData` field (the array set by its static
    /// constructor).
    connecter: P,
    control_data: P,
}
unsafe impl Send for Found {}
unsafe impl Sync for Found {}
static FOUND: OnceLock<Found> = OnceLock::new();

struct Prices {
    free: bool,
    play: u32,
    cont: u32,
}

fn prices() -> &'static Prices {
    static PRICES: OnceLock<Prices> = OnceLock::new();
    PRICES.get_or_init(|| Prices {
        free: wal_payload_common::free_play("WAL_TANKATTACK_FREEPLAY").unwrap_or(false),
        play: env_number("WAL_TANKATTACK_COIN_PLAY", 1).clamp(1, 9),
        cont: env_number("WAL_TANKATTACK_COIN_CONTINUE", 1).clamp(1, 9),
    })
}

// The replaced methods (Mono's x86 managed calls: arguments on the stack, the caller pops).

/// `WinPC32.Initialize()`: the registers ready.
extern "C" fn initialize() -> i32 {
    if let Some(f) = FOUND.get()
        && !f.initialized.is_null()
    {
        unsafe { f.initialized.write(1) };
    }
    if reg(PAGE) == 0 {
        set_reg(PAGE, PAGE_IDLE);
    }
    set_reg(SEAT_BELTS, 3);
    log!("tankattack: I/O initialized");
    1
}

/// `WinPC32.CloseVram()`.
extern "C" fn close() -> i32 {
    if let Some(f) = FOUND.get()
        && !f.initialized.is_null()
    {
        unsafe { f.initialized.write(0) };
    }
    1
}

/// `WinPC32.GDEGetBit_WinPC32(offset)`.
extern "C" fn get_bit(offset: u32) -> i32 {
    reg(offset)
}

/// `WinPC32.GDESetBit_WinPC32(offset, value)`.
extern "C" fn set_bit(offset: u32, value: i32) -> i32 {
    if offset == PAGE || offset == TO_PLAY {
        if reg(offset) != value {
            log!("tankattack: the game sets {offset} = {value}");
        }
    }
    set_reg(offset, value);
    1
}

/// `MyProtectCode.InitialVector3()`.
extern "C" fn yes() -> i32 {
    1
}

/// `MyProtectCode.FreeVector3()`, `GetVector3Version`, `SetVector3Version`.
extern "C" fn nothing() -> i32 {
    0
}

/// Edges of a native's button, per player.
fn edge(held: &AtomicBool, now: bool) -> bool {
    !held.swap(now, Ordering::Relaxed) && now
}

/// A yoke axis (-32768..32767) as the game's 0..65535, 32767 centered.
fn yoke(v: i32) -> i32 {
    (32767 + v).clamp(0, 65535)
}

/// `WinPC32_Connecter.DecodeController()`: the I/O program, once a frame.
extern "C" fn io_frame() {
    let (Some(m), Some(f)) = (mono(), FOUND.get()) else { return };
    let array = unsafe { mono::read::<usize>(m.static_addr(f.connecter, f.control_data), 0) } as *mut u8;
    if array.is_null() {
        return;
    }
    let len = unsafe { mono::read::<usize>(array, 3 * size_of::<usize>()) };
    let put = |i: usize, v: i32| {
        if i < len {
            unsafe { mono::write::<i32>(array, mono::ARRAY_DATA + 4 * i, v) };
        }
    };
    let p = prices();

    // coins and service credits, from either player
    static COIN_HELD: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
    static SERVICE_HELD: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
    for player in 0..2 {
        let stick = input(player);
        let (mut coin, mut service) = (false, false);
        map().for_each_pressed(&stick, |n| match n {
            Native::Coin => coin = true,
            Native::Service => service = true,
            _ => {}
        });
        if edge(&COIN_HELD[player], coin) {
            let c = (COINS.load(Ordering::Relaxed) + 1).min(99);
            COINS.store(c, Ordering::Relaxed);
            log!("tankattack: coin (player {}), {c} coins", player + 1);
        }
        if edge(&SERVICE_HELD[player], service) {
            let c = (COINS.load(Ordering::Relaxed) + p.play).min(99);
            COINS.store(c, Ordering::Relaxed);
            log!("tankattack: service credit, {c} coins");
        }
    }

    // the game's requests: idle after a game (36 = 5), a start or a continue (456 = 1)
    if reg(PAGE) == PAGE_TO_IDLE {
        PLAYING.store(false, Ordering::Relaxed);
        set_reg(PAGE, PAGE_IDLE);
        log!("tankattack: game over, idle");
    }
    let playing = PLAYING.load(Ordering::Relaxed);
    let price = if playing { p.cont } else { p.play };
    if reg(TO_PLAY) == 1 {
        let coins = COINS.load(Ordering::Relaxed);
        if p.free || coins >= price {
            if !p.free {
                COINS.store(coins - price, Ordering::Relaxed);
            }
            PLAYING.store(true, Ordering::Relaxed);
            log!("tankattack: {} ({} coins left)", if playing { "continue / player 2" } else { "game started" }, COINS.load(Ordering::Relaxed));
        } else {
            log!("tankattack: start refused ({coins} coins, {price} a game)");
        }
        set_reg(TO_PLAY, 0);
    }
    // the page: 4 while a game can start (a credit, free play) or is on, else 2 (the title's
    // opening movie, its start not taken)
    let playing = PLAYING.load(Ordering::Relaxed);
    let can_start = p.free || COINS.load(Ordering::Relaxed) >= p.play;
    let page = if playing || can_start { PAGE_PLAYING } else { PAGE_IDLE };
    if reg(PAGE) != page {
        set_reg(PAGE, page);
        log!("tankattack: page {page}");
    }
    let price = if playing { p.cont } else { p.play };
    let coins = COINS.load(Ordering::Relaxed);
    put(8, (coins / price) as i32);
    put(9, (coins % price) as i32);
    put(12, p.play as i32);
    put(13, p.cont as i32);
    put(14, p.free as i32);
    put(15, 0);

    // the controls
    use wal_protocol::button;
    for player in 0..2 {
        let stick = input(player);
        let mut turn = stick.axis(Axis::LeftX) as i32;
        // up raises the cannon (the sticks' y: down positive)
        let mut raise = -(stick.axis(Axis::LeftY) as i32) - stick.axis(Axis::RightY) as i32;
        if stick.pressed(button::LEFT) {
            turn = -32768;
        } else if stick.pressed(button::RIGHT) {
            turn = 32767;
        }
        if stick.pressed(button::UP) {
            raise = 32767;
        } else if stick.pressed(button::DOWN) {
            raise = -32768;
        }
        let (mut fire, mut change, mut start, mut forward, mut brake) = (false, false, false, false, false);
        map().for_each_pressed(&stick, |n| match n {
            Native::Fire => fire = true,
            Native::Change => change = true,
            Native::Start => start = true,
            Native::Forward => forward = true,
            Native::Brake => brake = true,
            _ => {}
        });
        put(2 * player, yoke(turn));
        // high values lower the cannon (the yoke pushed forward)
        put(2 * player + 1, yoke(-raise));
        put(4 + player, change as i32);
        put(6 + player, fire as i32);
        put(10 + player, start as i32);
        if player == 0 {
            let pedal = |pressed: bool, axis: Axis| if pressed { 255 } else { stick.axis_u8(axis) as i32 };
            let (acc, brk) = (pedal(forward, Axis::Accel), pedal(brake, Axis::Brake));
            put(16, if acc > 32 { acc } else { 0 });
            put(17, if brk > 32 { brk } else { 0 });
        }
    }
}

/// Replaces the game's I/O layer (Assembly-CSharp loaded: before its first scene).
fn setup(m: &Mono) -> bool {
    let image = m.image("Assembly-CSharp");
    let winpc = m.class(image, "", "WinPC32");
    let protect = m.class(image, "", "WinPC32/MyProtectCode");
    let connecter = m.class(image, "", "WinPC32_Connecter");
    if winpc.is_null() || protect.is_null() || connecter.is_null() {
        log!("tankattack: WinPC32 classes not found");
        return false;
    }
    let _ = FOUND.set(Found {
        initialized: m.static_addr(winpc, m.field(winpc, "InitializedWinPC32")),
        connecter,
        control_data: m.field(connecter, "m_ControlData"),
    });
    let f = |p: extern "C" fn() -> i32| p as *const () as usize;
    let replaced = [
        ("WinPC32.Initialize", m.replace(m.method(winpc, "Initialize", 0), f(initialize))),
        ("WinPC32.CloseVram", m.replace(m.method(winpc, "CloseVram", 0), f(close))),
        ("WinPC32.GDEGetBit_WinPC32", m.replace(m.method(winpc, "GDEGetBit_WinPC32", 1), get_bit as *const () as usize)),
        ("WinPC32.GDESetBit_WinPC32", m.replace(m.method(winpc, "GDESetBit_WinPC32", 2), set_bit as *const () as usize)),
        ("MyProtectCode.InitialVector3", m.replace(m.method(protect, "InitialVector3", 0), f(yes))),
        ("MyProtectCode.FreeVector3", m.replace(m.method(protect, "FreeVector3", 0), f(nothing))),
        ("MyProtectCode.GetVector3Version", m.replace(m.method(protect, "GetVector3Version", 2), f(nothing))),
        ("MyProtectCode.SetVector3Version", m.replace(m.method(protect, "SetVector3Version", 4), f(nothing))),
        ("WinPC32_Connecter.DecodeController", m.replace(m.method(connecter, "DecodeController", 0), io_frame as *const () as usize)),
    ];
    let failed: Vec<&str> = replaced.iter().filter(|(_, ok)| !ok).map(|(n, _)| *n).collect();
    if failed.is_empty() {
        log!("tankattack: I/O layer replaced (MemAPI32, VectorUtility, the I/O program)");
    } else {
        log!("tankattack: not replaced: {}", failed.join(", "));
    }
    true
}

fn env_number(name: &str, default: u32) -> u32 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

fn no_keys(_vk: i32) -> bool {
    false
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
    // the player takes full screen from its settings (mainData's default) whatever the
    // registry: a 1920x1080 mode on a 1920x1200 screen, Wine scaling it, the window put over
    // the screen in it cut at the bottom; its device made windowed at that size instead
    wal_payload_common::screenshot::set_windowed_size(w as u32, h as u32);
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
    let p = prices();
    log!("tankattack: free play {}, {} coins a game, {} a continue", p.free, p.play, p.cont);
    // Mono's Assembly-CSharp: the I/O layer replaced before the first scene's scripts run
    std::thread::spawn(|| {
        loop {
            if let Some(m) = mono()
                && !m.image("Assembly-CSharp").is_null()
                && m.attach()
            {
                setup(m);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    });
    // Unity 3.3: the player is the executable
    input_filter::init(exe, no_keys);
}
