//! Windows touches (`WM_TOUCH`) for the touch screen games (Tetote X Connect, Puzzle & Dragons
//! Battle Tournament, Synchronica): the game is told a multi-touch digitizer is ready
//! (`GetSystemMetrics`), its `RegisterTouchWindow` succeeds, and every 8 ms the fingers'
//! presses, moves and releases are posted as one `WM_TOUCH`, read back with the payload's
//! `GetTouchInputInfo`.
//!
//! The fingers (up to 10): each player's gun (`lx` / `ly`: the mouse or a lightgun, players 1
//! and 2) while its `b1` is held, and the fingers on the player's touchpad or touchscreen (the
//! profile's `input.touch`): the whole pad is the picture, or with the game's surface option
//! (`screen`) a touchscreen whose part the picture is.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::{desktop, gun, log};
use wal_protocol::button;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, PostMessageW};

type P = *mut c_void;

/// `TOUCHEVENTF_*`
const TOUCH_MOVE: u32 = 1;
const TOUCH_DOWN: u32 = 2;
const TOUCH_UP: u32 = 4;
const TOUCH_PRIMARY: u32 = 0x10;
const WM_TOUCH: u32 = 0x0240;
/// `SM_DIGITIZER`, `SM_MAXIMUMTOUCHES`
const SM_DIGITIZER: i32 = 94;
const SM_MAXIMUMTOUCHES: i32 = 95;
/// NID_INTEGRATED_TOUCH | NID_MULTI_INPUT | NID_READY
const DIGITIZER: i32 = 0x01 | 0x40 | 0x80;
const MAX_FINGERS: usize = 10;
/// The `HTOUCHINPUT` handles posted: the mark and a slot of the message.
const TOUCH_MARK: usize = 0x57A3_0000;
const TOUCH_SLOTS: usize = 64;

/// A finger's event: id, flags, screen x, y.
type Event = (u32, u32, i32, i32);
/// Each posted `WM_TOUCH`'s events, and when it was posted (`GetTickCount`).
static TOUCH_EVENTS: Mutex<Vec<(u32, Vec<Event>)>> = Mutex::new(Vec::new());
static TOUCH_SEQ: AtomicUsize = AtomicUsize::new(0);
static REGISTERED: AtomicBool = AtomicBool::new(false);
/// The touches' window and the part of the player's picture it shows (fractions: left, top,
/// width, height) when they are not the game window's whole picture ([`set_target`]).
static TARGET: std::sync::OnceLock<fn() -> Option<(usize, [f32; 4])>> = std::sync::OnceLock::new();

/// The touches go to the window `target` names, the fingers in its part of the picture (Mobile
/// Suit Gundam U.C. Card Builder: its touch screen's window, hidden, its picture drawn on the
/// right half of the main one); fingers elsewhere are not posted.
pub fn set_target(target: fn() -> Option<(usize, [f32; 4])>) {
    let _ = TARGET.set(target);
}

/// The button a gun touches with while held (`b1`; [`set_button`]).
static BUTTON: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(button::B1);

/// The guns touch while `b` is held instead of `b1` (Mario Party's satellite: `b1` its seat's
/// jump button).
pub fn set_button(b: u32) {
    BUTTON.store(b, Ordering::Relaxed);
}

/// When a finger last touched the screen.
static LAST_DOWN: Mutex<Option<Instant>> = Mutex::new(None);
/// The original `GetSystemMetrics` (the caller's hook stores it).
pub static GET_SYSTEM_METRICS: AtomicUsize = AtomicUsize::new(0);

struct Config {
    /// The log lines' prefix (the game's module).
    name: &'static str,
    /// The game's surface option: `screen` a touchscreen, else a touchpad.
    surface_env: &'static str,
}

static CONFIG: std::sync::OnceLock<Config> = std::sync::OnceLock::new();

/// A filter that takes a new finger for the payload ([`set_intercept`]).
static INTERCEPT: std::sync::OnceLock<fn() -> bool> = std::sync::OnceLock::new();
/// The same with the finger: its id and place ([`set_intercept_at`]).
static INTERCEPT_AT: std::sync::OnceLock<fn(u32, (f32, f32)) -> bool> = std::sync::OnceLock::new();
/// The fingers down at the last message (id, fractions of the target's part of the picture),
/// the payload's taken ones too.
static DOWN: Mutex<Vec<(u32, (f32, f32))>> = Mutex::new(Vec::new());

/// As [`set_intercept`], `intercept(id, place)` given the new finger (its place in fractions of
/// the target's part of the picture: Mobile Suit Gundam U.C. Card Builder's cards dragged by
/// the fingers on them).
pub fn set_intercept_at(intercept: fn(u32, (f32, f32)) -> bool) {
    let _ = INTERCEPT_AT.set(intercept);
}

/// The fingers down now: id (the guns 1, 2; the touch surface's from 10), place (fractions of
/// the target's part of the picture, [`set_target`]).
pub fn fingers_down() -> Vec<(u32, (f32, f32))> {
    DOWN.lock().unwrap().clone()
}

/// `intercept` runs for each new finger: when it returns true, the finger is the payload's and
/// never reaches the game until it is lifted (Synchronica: the touch on the title that puts the
/// Banapassport card on the reader).
pub fn set_intercept(intercept: fn() -> bool) {
    let _ = INTERCEPT.set(intercept);
}

/// Starts posting the touches (once the game registered its window), `name` the log prefix,
/// `surface_env` the variable of the touch surface option.
pub fn start(name: &'static str, surface_env: &'static str) {
    if CONFIG.set(Config { name, surface_env }).is_ok() {
        std::thread::spawn(touch_loop);
    }
}

/// When a finger last touched the screen.
pub fn last_down() -> Option<Instant> {
    *LAST_DOWN.lock().unwrap()
}

pub unsafe extern "system" fn get_system_metrics(index: i32) -> i32 {
    match index {
        SM_DIGITIZER => DIGITIZER,
        SM_MAXIMUMTOUCHES => MAX_FINGERS as i32,
        _ => {
            let orig: unsafe extern "system" fn(i32) -> i32 = unsafe { std::mem::transmute(GET_SYSTEM_METRICS.load(Ordering::Relaxed)) };
            unsafe { orig(index) }
        }
    }
}

/// The windows the game registered for touches (subclassed, [`touch_proc`]) and their own
/// procedures. The touches go to the first the payload sized (its main window: Mario Party's
/// satellite registers its hidden sub display's window first, its touches there reached no
/// button; the main window is resized after it registered), else the first.
static TOUCH_PROCS: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());

/// The payload's private message carrying a `WM_TOUCH` (`RegisterWindowMessageW`): Windows
/// never delivers a posted `WM_TOUCH` to the window procedure (Tetote X Connect's Unity read no
/// touch on native Windows; Wine does), the subclass turns it into one on the window's thread.
fn wal_touch_message() -> u32 {
    static MSG: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MSG.get_or_init(|| unsafe { windows_sys::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW(windows_sys::w!("WalTouch")) })
}

unsafe extern "system" fn touch_proc(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallWindowProcW, DefWindowProcW, WNDPROC};
    let orig = TOUCH_PROCS.lock().ok().and_then(|p| p.iter().find(|(h, _)| *h == hwnd as usize).map(|&(_, p)| p));
    let Some(orig) = orig else { return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) } };
    let orig: WNDPROC = unsafe { std::mem::transmute(orig) };
    let msg = if msg == wal_touch_message() { WM_TOUCH } else { msg };
    unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
}

/// `hwnd` subclassed once (the touches posted to it are its `WM_TOUCH`), and made the touches'
/// window if it is the first, or the payload sized it and not the current one.
fn subclass_touch_window(hwnd: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWLP_WNDPROC, GetWindowLongPtrW, SetWindowLongPtrW};
    if hwnd.is_null() {
        return;
    }
    let _ = wal_touch_message();
    // the window's procedure recorded before it is replaced, the lock not held while it is: a
    // message sent meanwhile runs [`touch_proc`], which takes the lock (a second window's
    // subclass froze the game's window thread)
    {
        let mut procs = TOUCH_PROCS.lock().unwrap();
        if procs.iter().any(|(h, _)| *h == hwnd as usize) {
            return;
        }
        let old = unsafe { GetWindowLongPtrW(hwnd, GWLP_WNDPROC) } as usize;
        if old == 0 {
            return;
        }
        procs.push((hwnd as usize, old));
    }
    unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, touch_proc as *const () as usize as _) };
}

/// The game's own choice of its touch window among those it registered ([`set_touch_window`]).
static PICK: std::sync::OnceLock<fn() -> Option<usize>> = std::sync::OnceLock::new();

/// A game whose touches belong to one of several registered windows names it (Mario Party's
/// satellite: its main window; it registers its hidden sub display's first).
pub fn set_touch_window(pick: fn() -> Option<usize>) {
    let _ = PICK.set(pick);
}

/// A player's touches to a window of their own (Mario Party's satellite with both its screens:
/// player 2's, the right seat's, to its second window), `None`: the touch window's.
static PLAYER_WINDOW: std::sync::OnceLock<fn(usize) -> Option<usize>> = std::sync::OnceLock::new();

pub fn set_player_window(pick: fn(usize) -> Option<usize>) {
    let _ = PLAYER_WINDOW.set(pick);
}

/// The window the touches go to (see [`TOUCH_PROCS`]), null before the game registered one.
fn touch_hwnd() -> HWND {
    let picked = PICK.get().and_then(|p| p());
    let procs = TOUCH_PROCS.lock().unwrap();
    let h = procs
        .iter()
        .find(|(h, _)| Some(*h) == picked)
        .or_else(|| procs.iter().find(|(h, _)| crate::window::requested(*h as HWND).is_some()))
        .or(procs.first())
        .map_or(0, |&(h, _)| h);
    drop(procs);
    static LAST: AtomicUsize = AtomicUsize::new(0);
    if h != 0 && LAST.swap(h, Ordering::Relaxed) != h {
        log!("{}: touches to window {:#x}", CONFIG.get().map_or("wmtouch", |c| c.name), h);
    }
    h as HWND
}

/// The message a touch is posted as to `hwnd`: the private one to the subclassed window.
fn touch_message_for(hwnd: HWND) -> u32 {
    if TOUCH_PROCS.lock().unwrap().iter().any(|(h, _)| *h == hwnd as usize) { wal_touch_message() } else { WM_TOUCH }
}

pub unsafe extern "system" fn register_touch_window(hwnd: HWND, flags: u32) -> i32 {
    log!("{}: RegisterTouchWindow {hwnd:?} {flags:#x}", CONFIG.get().map_or("wmtouch", |c| c.name));
    subclass_touch_window(hwnd);
    if !REGISTERED.swap(true, Ordering::Relaxed) {
        log!("{}: the game's touch window registered: the touches posted", CONFIG.get().map_or("wmtouch", |c| c.name));
    }
    1
}

#[cfg_attr(target_pointer_width = "64", allow(dead_code))]
pub unsafe extern "system" fn unregister_touch_window(_hwnd: HWND) -> i32 {
    1
}

pub unsafe extern "system" fn close_touch_input_handle(_input: P) -> i32 {
    1
}

/// `TOUCHINPUT` (48 bytes in 64-bit processes, 40 in 32-bit ones): x, y (hundredths of screen
/// pixels), hSource, dwID, dwFlags, dwMask, dwTime, dwExtraInfo, cxContact, cyContact.
pub unsafe extern "system" fn get_touch_input_info(input: P, count: u32, inputs: *mut u8, size: i32) -> i32 {
    const SIZE: usize = if cfg!(target_pointer_width = "64") { 48 } else { 40 };
    const ID: usize = 8 + size_of::<usize>();
    let h = input as usize;
    if h & !0xFFFF != TOUCH_MARK || inputs.is_null() || (size as usize) < SIZE {
        return 0;
    }
    let events = TOUCH_EVENTS.lock().unwrap();
    let Some((time, events)) = events.get(h % TOUCH_SLOTS) else { return 0 };
    // the posted WM_TOUCH reached the game's window procedure (once)
    static READ: AtomicBool = AtomicBool::new(false);
    if !READ.swap(true, Ordering::Relaxed) {
        log!("{}: the game read its first touch", CONFIG.get().map_or("wmtouch", |c| c.name));
    }
    for (i, &(id, flags, x, y)) in events.iter().take(count as usize).enumerate() {
        unsafe {
            let at = inputs.add(i * size as usize);
            std::ptr::write_bytes(at, 0, size as usize);
            let put = |off: usize, v: i32| (at.add(off) as *mut i32).write_unaligned(v);
            put(0, x * 100);
            put(4, y * 100);
            put(ID, id as i32);
            put(ID + 4, flags as i32);
            // dwTime: Synchronica judges the notes' touches by it
            put(ID + 12, *time as i32);
        }
    }
    1
}

/// The game window's client size in the units the game takes: the fake desktop's (the window
/// it made, `WAL_DESKTOP_SIZE`; its touches' client points, `ScreenToClient`, are taken in
/// them), else the size the game asked for when the payload gave its window another (the split
/// screen's: Mario Party's satellite draws at 1280x720 in a 960x540 window and takes its
/// touches' client points as its own pixels: the size its first window asked for), else the
/// window's.
fn client_size(hwnd: HWND) -> (i32, i32) {
    if let Some(size) = desktop::client_size().or_else(desktop::size) {
        return size;
    }
    if let Some((w, h)) = crate::window::requested(hwnd).or_else(crate::window::asked_first) {
        return (w as i32, h as i32);
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(hwnd, &mut r) };
    (r.right, r.bottom)
}

/// A point of the player's touch surface (0..65535 across it) in the game's picture: the whole
/// surface is the picture (a touchpad, by default), or with the surface option `screen` the
/// surface is the screen and the picture its part (a touchscreen: the finger where it shows).
/// The touch surface is a touchscreen (the game's surface option `screen`), else a touchpad.
fn surface_is_screen() -> bool {
    static SCREEN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SCREEN.get_or_init(|| CONFIG.get().is_some_and(|c| std::env::var(c.surface_env).is_ok_and(|v| v.trim() == "screen")))
}

fn surface_in_picture((x, y): (u16, u16)) -> Option<(f32, f32)> {
    let (x, y) = (x as f32 / 65535.0, y as f32 / 65535.0);
    if !surface_is_screen() {
        return Some((x.min(0.9999), y.min(0.9999)));
    }
    let (sw, sh) = gun::screen_size();
    let (sx, sy) = (x * sw, y * sh);
    let (x, y) = match desktop::size() {
        Some((w, h)) => {
            let (x, y) = desktop::from_screen(sx as f64, sy as f64);
            (x as f32 / w as f32, y as f32 / h as f32)
        }
        None => {
            let (left, top, w, h) = gun::client_area(gun::find_window())?;
            ((sx - left) / w, (sy - top) / h)
        }
    };
    ((0.0..1.0).contains(&x) && (0.0..1.0).contains(&y)).then_some((x, y))
}

/// The touch surface's fingers with ids kept while they stay down (the launcher sends their
/// points only): each point takes the id of the nearest finger of the last report, else a new
/// one (from 10).
fn surface_fingers(points: Vec<(f32, f32)>) -> Vec<(u32, (f32, f32))> {
    static LAST: Mutex<Vec<(u32, (f32, f32))>> = Mutex::new(Vec::new());
    let mut last = LAST.lock().unwrap();
    let mut free: Vec<(u32, (f32, f32))> = last.clone();
    let mut now = Vec::new();
    for p in points {
        let nearest = free
            .iter()
            .enumerate()
            .map(|(i, (_, q))| (i, (p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|&(_, d)| d < 0.04)
            .map(|(i, _)| i);
        let id = match nearest {
            Some(i) => free.remove(i).0,
            None => (10..).find(|id| !last.iter().chain(now.iter()).any(|(l, _)| l == id)).unwrap_or(10),
        };
        now.push((id, p));
    }
    *last = now.clone();
    now
}

/// The fingers down now (id, picture fractions): the guns while their `b1` ([`set_button`]) is
/// held (ids 1, 2),
/// the touch surface's (ids 10..).
fn fingers() -> Vec<(u32, (f32, f32))> {
    let mut down = Vec::new();
    for p in 0..2 {
        if crate::input(p).pressed(BUTTON.load(Ordering::Relaxed))
            && let Some(at) = gun::gun_of_player_in_picture(p)
        {
            down.push((p as u32 + 1, at));
        }
    }
    let points: Vec<(f32, f32)> = crate::touches().into_iter().filter_map(surface_in_picture).collect();
    let room = MAX_FINGERS - down.len();
    down.extend(surface_fingers(points).into_iter().take(room));
    down
}

/// Every 8 ms: the fingers' presses, moves and releases posted as one `WM_TOUCH`.
fn touch_loop() {
    let name = CONFIG.get().map_or("wmtouch", |c| c.name);
    // the fingers down at the last message of each window: id, screen point
    let mut last: Vec<(usize, Vec<(u32, (i32, i32))>)> = Vec::new();
    // the fingers the payload took ([`set_intercept`]), until they are lifted
    let mut taken: Vec<u32> = Vec::new();
    loop {
        std::thread::sleep(Duration::from_millis(8));
        let target = TARGET.get().and_then(|f| f());
        // the window the game registered (hidden in the launcher's split screen: no visible
        // game window to find)
        let registered = touch_hwnd();
        let hwnd = match target {
            Some((w, _)) => w as HWND,
            None if !registered.is_null() => registered,
            None => gun::find_window(),
        };
        if hwnd.is_null() || !REGISTERED.load(Ordering::Relaxed) {
            continue;
        }
        let (cw, ch) = match target {
            Some(_) => {
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                unsafe { GetClientRect(hwnd, &mut r) };
                (r.right, r.bottom)
            }
            None => client_size(hwnd),
        };
        static SIZE_LOGGED: AtomicUsize = AtomicUsize::new(0);
        if SIZE_LOGGED.swap(((cw as usize) << 16) | ch as usize, Ordering::Relaxed) != (((cw as usize) << 16) | ch as usize) {
            log!("{name}: touches in {cw}x{ch} client units");
        }
        let mut down = fingers();
        if let Some((_, [l, t, w, h])) = target {
            // a touchpad: the whole pad is the target's part of the picture
            if !surface_is_screen() {
                for (id, (x, y)) in down.iter_mut() {
                    if *id >= 10 {
                        (*x, *y) = (l + *x * w, t + *y * h);
                    }
                }
            }
            down = down
                .into_iter()
                .filter_map(|(id, (x, y))| {
                    let (u, v) = ((x - l) / w, (y - t) / h);
                    ((0.0..1.0).contains(&u) && (0.0..1.0).contains(&v)).then_some((id, (u, v)))
                })
                .collect();
        }
        taken.retain(|id| down.iter().any(|(d, _)| d == id));
        *DOWN.lock().unwrap() = down.clone();
        if INTERCEPT.get().is_some() || INTERCEPT_AT.get().is_some() {
            for &(id, at) in &down {
                let new = !last.iter().any(|(_, l)| l.iter().any(|(l, _)| *l == id)) && !taken.contains(&id);
                if new && (INTERCEPT.get().is_some_and(|f| f()) || INTERCEPT_AT.get().is_some_and(|f| f(id, at))) {
                    log!("{name}: finger {id} taken by the payload");
                    taken.push(id);
                }
            }
        }
        // each finger's window: a player's own ([`set_player_window`]) or the touch window
        let window_of = |id: u32| -> HWND {
            (1..=2)
                .contains(&id)
                .then(|| PLAYER_WINDOW.get().and_then(|f| f(id as usize - 1)))
                .flatten()
                .filter(|&w| w != 0)
                .map_or(hwnd, |w| w as HWND)
        };
        let mut windows: Vec<usize> = vec![hwnd as usize];
        for &(id, _) in &down {
            let w = window_of(id) as usize;
            if !windows.contains(&w) {
                windows.push(w);
            }
        }
        for (w, _) in &last {
            if !windows.contains(w) {
                windows.push(*w);
            }
        }
        for w in windows {
            let whwnd = w as HWND;
            let (ww, wh) = if whwnd == hwnd { (cw, ch) } else { client_size(whwnd) };
            let now: Vec<(u32, (i32, i32))> = down
                .iter()
                .filter(|(id, _)| !taken.contains(id) && window_of(*id) == whwnd)
                .map(|&(id, (x, y))| {
                    let mut p = POINT { x: (x * ww as f32) as i32, y: (y * wh as f32) as i32 };
                    unsafe { ClientToScreen(whwnd, &mut p) };
                    (id, (p.x, p.y))
                })
                .collect();
            let before = last.iter().find(|(lw, _)| *lw == w).map(|(_, l)| l.clone()).unwrap_or_default();
            let mut events: Vec<Event> = Vec::new();
            for &(id, at) in &now {
                match before.iter().find(|(l, _)| *l == id) {
                    None => events.push((id, TOUCH_DOWN, at.0, at.1)),
                    Some((_, was)) if *was != at => events.push((id, TOUCH_MOVE, at.0, at.1)),
                    Some(_) => {}
                }
            }
            for &(id, at) in &before {
                if !now.iter().any(|(n, _)| *n == id) {
                    events.push((id, TOUCH_UP, at.0, at.1));
                }
            }
            if events.iter().any(|e| e.1 == TOUCH_DOWN) {
                *LAST_DOWN.lock().unwrap() = Some(Instant::now());
            }
            for e in events.iter().filter(|e| e.1 != TOUCH_MOVE) {
                log!("{name}: finger {} {} at {:?} (window {w:#x})", e.0, if e.1 == TOUCH_DOWN { "down" } else { "up" }, (e.2, e.3));
            }
            last.retain(|(lw, _)| *lw != w);
            if !now.is_empty() {
                last.push((w, now));
            }
            if events.is_empty() {
                continue;
            }
            events[0].1 |= TOUCH_PRIMARY;
            let count = events.len();
            let seq = TOUCH_SEQ.fetch_add(1, Ordering::Relaxed) % TOUCH_SLOTS;
            {
                let mut slots = TOUCH_EVENTS.lock().unwrap();
                if slots.len() < TOUCH_SLOTS {
                    slots.resize(TOUCH_SLOTS, (0, Vec::new()));
                }
                slots[seq] = (unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() }, events);
            }
            unsafe { PostMessageW(whwnd, touch_message_for(whwnd), count, (TOUCH_MARK | seq) as isize) };
        }
    }
}

#[cfg(test)]
mod subclass_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SendMessageW, WNDCLASSW};

    static GOT: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn game_proc(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
        if msg == WM_TOUCH {
            GOT.store(wparam, Ordering::Relaxed);
            return 0;
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    #[test]
    fn private_message_reaches_the_game_as_wm_touch() {
        let class = windows_sys::w!("WalTouchTest");
        let wc = WNDCLASSW { lpfnWndProc: Some(game_proc), lpszClassName: class, ..unsafe { std::mem::zeroed() } };
        unsafe { RegisterClassW(&wc) };
        let hwnd = unsafe { CreateWindowExW(0, class, class, 0, 0, 0, 10, 10, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null()) };
        assert!(!hwnd.is_null());
        // another window: WM_TOUCH as before
        assert_eq!(touch_message_for(hwnd), WM_TOUCH);
        assert_eq!(unsafe { register_touch_window(hwnd, 0) }, 1);
        let private = touch_message_for(hwnd);
        assert_ne!(private, WM_TOUCH);
        assert!(private >= 0xC000);
        unsafe { SendMessageW(hwnd, private, 3, (TOUCH_MARK | 1) as isize) };
        assert_eq!(GOT.load(Ordering::Relaxed), 3);
        unsafe { DestroyWindow(hwnd) };
    }
}
