//! Horse Riders 2 (Konami, 2009, game code I23): `game.exe` (Direct3D 9) imports three functions
//! of `EloPubIf.dll`, the Elo touch screen driver's library: the payload is installed as it.
//!
//! * Elo: `EloGetScreenInfo` one screen, `EloGetBeep` / `EloSetBeep` done. The touch screen is
//!   the Windows mouse to the game: its window's mouse messages (a `WH_GETMESSAGE` hook), posted
//!   from player 1's pointer and the `touch` native ([`touch_thread`]); the real mouse's are
//!   dropped. `WAL_CROSSHAIR=1`: a red dot where it touches (the common crosshairs).
//! * The cabinet I/O is a "MiCom" serial bus on COM2 (57600 8N1, `yaqexio/micom`): frames
//!   `0xAA node type cmd seq len data.. sum` (sum of the bytes after `0xAA`; `0xAA` / `0xFF`
//!   escaped as `0xFF, !byte`). The bus starts with `0xAA` bytes the boards echo. Answers carry
//!   `node | 0x80` and the request's type, command and sequence ([`micom`]). Two boards: node 1,
//!   the sub I/O board (type 0x300: switches, coins, card sleeve dispenser), node 2 (type 3,
//!   firmware `arw13t100.dat`). Type 0 commands: 1 init (answer 2), 2 version (type, version,
//!   product code, date and time strings: no firmware update wanted). Node 1's 0x14 is the I/O
//!   status: three switch bytes (bit n = byte n/8, bit n%8: 4 service, 5 test, 16 the ACTION
//!   button), the two coin slots' counters (16-bit big endian).
//! * The "creco" cameras (the card readers, COM1): frames `0xAA n1 n2 n3 part1 part2 part3 sum`
//!   (sum from `0xAA` on, same escapes), the command in part 1. Answered as present and idle:
//!   2 version "CRECO", 6 calibration, 3 / 5 status (nothing on the readers) ([`creco`]).
//! * Patches of the executable: the security plugs reported present (`0x5ce6d0`: their status
//!   bytes cleared), the boot ROM CHECK's re-hash skipped (`0x462530`, TEST > ROM CHECK still
//!   works), the offline cabinet address check passing (`0x5b8a80`: "router" error 5-2500), the
//!   attract's e-AMUSEMENT status box hidden (`0x402b60`), the touch calibration left out
//!   (`0x44e300`: the mouse is the game's pixel).
//! * The shop's center station: the same `game.exe` with `-center` (the profile's background
//!   program), its own cabinet drives (`nvram_center` in place of `nvram`, its settings make it
//!   the center), its own names for the kernel objects, its window hidden, no sound and no
//!   inputs. The two stations are linked on this PC (`link.rs`): game station 127.0.0.10
//!   (cabinet 1), center 127.0.0.11.
//!
//! Native inputs for `native_map`: `test service coin action touch`.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{iat, log, serial};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};

type P = *mut c_void;

/// The center station (`-center` on the command line).
static CENTER: AtomicBool = AtomicBool::new(false);

pub fn detected(module: HINST) -> bool {
    crate::file_name(module).eq_ignore_ascii_case("EloPubIf.dll")
}

type HINST = windows_sys::Win32::Foundation::HINSTANCE;

fn command_line() -> String {
    use windows_sys::Win32::System::Environment::GetCommandLineW;
    let p = unsafe { GetCommandLineW() };
    let mut n = 0;
    while unsafe { *p.add(n) } != 0 {
        n += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
}

/// Before the common payload starts: the station's role, its drives and its link address.
pub fn pre_start() {
    let center = command_line().split_whitespace().any(|w| w.eq_ignore_ascii_case("-center"));
    CENTER.store(center, Ordering::Relaxed);
    // SAFETY: DllMain, before any thread of the payload reads the environment
    unsafe {
        if center && let Ok(drives) = std::env::var(wal_protocol::env::DRIVES) {
            std::env::set_var(wal_protocol::env::DRIVES, drives.replace("\\nvram\\", "\\nvram_center\\"));
        }
        // the two stations linked on this PC
        std::env::set_var("WAL_LINK", "1");
        std::env::set_var("WAL_CABINET", if center { "2" } else { "1" });
        std::env::set_var("WAL_LINK_ADDRESS", if center { "127.0.0.11" } else { "127.0.0.10" });
        std::env::set_var("WAL_LINK_MASTER", "127.0.0.10");
        if center {
            // the shop's big screen: no sound
            std::env::set_var("WAL_VOLUME", "0");
            // test screenshots of its own
            if let Ok(dir) = std::env::var("WAL_SCREENSHOT_DIR") {
                std::env::set_var("WAL_SCREENSHOT_DIR", format!("{dir}\\center"));
            }
        }
    }
}

// ---- inputs ----

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Test,
    Service,
    Coin,
    Action,
    Touch,
}

const NATIVES: &[(&str, Native)] = &[
    ("test", Native::Test),
    ("service", Native::Service),
    ("coin", Native::Coin),
    ("action", Native::Action),
    ("touch", Native::Touch),
];

const DEFAULT_MAP: &[(&str, &str)] = &[
    ("test", "test"),
    ("service", "service"),
    ("coin", "coin"),
    ("start", "action"),
    ("b2", "action"),
    ("b1", "touch"),
];

/// Switch bits of the I/O status (TEST > I/O CHECK > INPUT CHECK): the game station's ACTION
/// button, test, service.
const SW_SERVICE: u32 = 1 << 4;
const SW_TEST: u32 = 1 << 5;
const SW_ACTION: u32 = 1 << 16;

static TOUCH: AtomicBool = AtomicBool::new(false);
static COINS: AtomicU16 = AtomicU16::new(0);

struct Inputs {
    map: ButtonMap<Native>,
    coin_held: bool,
}

static INPUTS: Mutex<Option<Inputs>> = Mutex::new(None);

/// The switches (and the coin counter, the touch state) from player 1's stick.
fn switches() -> u32 {
    if CENTER.load(Ordering::Relaxed) {
        return 0;
    }
    let mut guard = INPUTS.lock().unwrap();
    let inputs = guard.get_or_insert_with(|| Inputs { map: ButtonMap::new(NATIVES, DEFAULT_MAP), coin_held: false });
    let (mut bits, mut coin, mut touch) = (0u32, false, false);
    inputs.map.for_each_pressed(&wal_payload_common::input(0), |n| match n {
        Native::Test => bits |= SW_TEST,
        Native::Service => bits |= SW_SERVICE,
        Native::Coin => coin = true,
        Native::Action => bits |= SW_ACTION,
        Native::Touch => touch = true,
    });
    if coin && !inputs.coin_held {
        COINS.fetch_add(1, Ordering::Relaxed);
    }
    inputs.coin_held = coin;
    TOUCH.store(touch, Ordering::Relaxed);
    bits
}

/// Logs `line` the first time `key` is seen.
fn log_once(line: String, key: u32) {
    static SEEN: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap();
    if !seen.contains(&key) {
        seen.push(key);
        log!("{line}");
    }
}

// ---- MiCom bus (COM2) ----

const SYNC: u8 = 0xAA;
const ESC: u8 = 0xFF;

/// `0xAA` then the bytes escaped.
fn escape(body: &[u8]) -> Vec<u8> {
    let mut out = vec![SYNC];
    for &b in body {
        if b == SYNC || b == ESC {
            out.extend([ESC, !b]);
        } else {
            out.push(b);
        }
    }
    out
}

/// The frames of `rx` (each without its `0xAA`, unescaped) whose length `complete` accepts:
/// `complete(frame)` is `Some(total)` once the header tells the frame's size.
fn frames(rx: &mut Vec<u8>, complete: fn(&[u8]) -> Option<usize>) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let Some(start) = rx.iter().position(|&b| b == SYNC) else {
            rx.clear();
            return out;
        };
        rx.drain(..start);
        // unescape up to the next sync byte or the frame's end
        let (mut frame, mut i, mut esc) = (Vec::new(), 1, false);
        let mut done = None;
        while i < rx.len() {
            let b = rx[i];
            i += 1;
            if b == SYNC {
                // a new frame: this one was cut short
                done = Some(i - 1);
                frame.clear();
                break;
            }
            if b == ESC {
                esc = true;
                continue;
            }
            frame.push(if esc { !b } else { b });
            esc = false;
            if complete(&frame).is_some_and(|n| frame.len() >= n) {
                done = Some(i);
                break;
            }
        }
        match done {
            Some(end) => {
                rx.drain(..end);
                if !frame.is_empty() {
                    out.push(frame);
                }
            }
            None => return out,
        }
    }
}

/// The last answer of each node (command 0xFF: send it again).
static LAST: Mutex<[Vec<u8>; 16]> = Mutex::new([const { Vec::new() }; 16]);
static MICOM_RX: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// The boards' types (version answer): node 1 the sub I/O board, node 2 the other one.
const TYPES: [u32; 2] = [0x300, 0x3];

fn version(node: u8) -> Vec<u8> {
    let mut v = vec![0u8; 44];
    v[..4].copy_from_slice(&TYPES[(node == 2) as usize].to_le_bytes());
    // major 1, minor 0, revision 0
    v[5] = 1;
    v[12..12 + 3].copy_from_slice(b"WAL");
    v
}

/// The I/O status (node 1, command 0x14).
fn status() -> Vec<u8> {
    let sw = switches();
    let coins = COINS.load(Ordering::Relaxed);
    let mut s = vec![0u8; 14];
    s[..3].copy_from_slice(&sw.to_le_bytes()[..3]);
    s[3..5].copy_from_slice(&coins.to_be_bytes());
    s
}

fn micom_answer(f: &[u8]) -> Option<Vec<u8>> {
    let (node, kind, cmd, seq, len) = (f[0], f[1], f[2], f[3], f[4] as usize);
    let data = &f[5..5 + len];
    if f[5 + len] != f[..5 + len].iter().fold(0u8, |s, b| s.wrapping_add(*b)) {
        log!("hr2: micom checksum error {f:02x?}");
        return None;
    }
    let n = (node & 0x0f) as usize;
    if cmd == 0xff {
        return Some(LAST.lock().unwrap()[n].clone());
    }
    let body = match (node, kind, cmd) {
        (_, 0, 1) => vec![2],
        (_, 0, 2) => version(node),
        (1, 1, 0x14) => status(),
        (1, 1, 0x48) => vec![0; 0x21],
        // the card sleeve dispenser: ready
        (1, 1, 0x62 | 0x72 | 0x92) => vec![2, 0],
        (2, 1, 0x34) if len > 0 => vec![0; (data[0] as usize).min(0x3c)],
        _ => {
            log_once(format!("hr2: micom node {node} type {kind} cmd {cmd:#04x} data {data:02x?} answered [0]"), (node as u32) << 16 | (kind as u32) << 8 | cmd as u32);
            vec![0]
        }
    };
    let mut reply = vec![node | 0x80, kind, cmd, seq, body.len() as u8];
    reply.extend(&body);
    reply.push(reply.iter().fold(0u8, |s, b| s.wrapping_add(*b)));
    let out = escape(&reply);
    LAST.lock().unwrap()[n] = out.clone();
    Some(out)
}

fn micom(data: &[u8]) -> Vec<u8> {
    // the bus start: 0xAA bytes, echoed
    if !data.is_empty() && data.iter().all(|&b| b == SYNC) {
        return data.to_vec();
    }
    let mut rx = MICOM_RX.lock().unwrap();
    rx.extend_from_slice(data);
    let frames = frames(&mut rx, |f| (f.len() >= 5).then(|| f[4] as usize + 6));
    frames.iter().filter_map(|f| micom_answer(f)).flatten().collect()
}

// ---- creco cameras (COM1) ----

static CRECO_RX: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// An answer: part 1 `[cmd, arg]`, parts 2 and 3.
fn creco_frame(head: [u8; 2], part2: &[u8], part3: &[u8]) -> Vec<u8> {
    let mut f = vec![SYNC, 2, part2.len() as u8, part3.len() as u8];
    f.extend(head);
    f.extend(part2);
    f.extend(part3);
    f.push(f.iter().fold(0u8, |s, b| s.wrapping_add(*b)));
    escape(&f[1..])
}

fn creco_answer(f: &[u8]) -> Option<Vec<u8>> {
    // f: n1 n2 n3 part1 part2 part3 sum
    let total = 3 + f[0] as usize + f[1] as usize + f[2] as usize;
    let sum = f[..total].iter().fold(SYNC, |s, b| s.wrapping_add(*b));
    if sum != f[total] {
        log!("hr2: creco checksum error {f:02x?}");
        return None;
    }
    if f[0] == 0 {
        return None;
    }
    let cmd = f[3];
    let arg = if f[0] > 1 { f[4] } else { 0 };
    let head = [cmd, arg];
    Some(match cmd {
        1 | 0xfb => creco_frame(head, &[0], &[0]),
        2 => {
            const V: [u8; 9] = [9, 5, 14, b'C', b'R', b'E', b'C', b'O', 0];
            creco_frame(head, &V, &V)
        }
        3 => creco_frame(head, &[0; 15], &[0; 15]),
        5 => creco_frame(head, &[0; 16], &[0; 16]),
        6 => {
            const CAL: [u8; 8] = [0x80, 0xc8, 0xa0, 0xa0, 0x00, 0x10, 0x01, 0x01];
            creco_frame(head, &CAL, &CAL)
        }
        0xfc => {
            let v = [if f[0] > 2 { f[5] } else { 0 }, if f[0] > 3 { f[6] } else { 0 }];
            creco_frame(head, &v, &v)
        }
        _ => {
            log_once(format!("hr2: creco cmd {cmd:#04x} {f:02x?} answered empty"), 0x100_0000 | cmd as u32);
            creco_frame(head, &[], &[])
        }
    })
}

fn creco(data: &[u8]) -> Vec<u8> {
    let mut rx = CRECO_RX.lock().unwrap();
    rx.extend_from_slice(data);
    let frames = frames(&mut rx, |f| (f.len() >= 3).then(|| 4 + f[0] as usize + f[1] as usize + f[2] as usize));
    frames.iter().filter_map(|f| creco_answer(f)).flatten().collect()
}

// ---- patches ----

fn patch(at: usize, expected: &[u8], new: &[u8], what: &str) {
    let p = at as *mut u8;
    if unsafe { std::slice::from_raw_parts(p, expected.len()) } != expected {
        log!("hr2: {what}: unexpected code, not patched");
        return;
    }
    let mut old = 0;
    unsafe {
        VirtualProtect(p.cast(), new.len(), PAGE_EXECUTE_READWRITE, &mut old);
        std::ptr::copy_nonoverlapping(new.as_ptr(), p, new.len());
        VirtualProtect(p.cast(), new.len(), old, &mut old);
    }
    log!("hr2: {what}");
}

fn patches() {
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    // the plugs' check: `sub esp, 0x14` -> their status bytes (+0x41 black, +0x62 white) cleared
    patch(exe + 0x1ce6d0, &[0x83, 0xec, 0x14], &[0xc6, 0x41, 0x41, 0x00, 0xc6, 0x41, 0x62, 0x00, 0xc3], "security plugs present");
    // ROM CHECK at boot: `jne` -> `jmp` past the files' re-hash
    patch(exe + 0x62530, &[0x0f, 0x85, 0x80, 0, 0, 0], &[0x90, 0xe9, 0x80, 0, 0, 0], "boot ROM CHECK skipped");
    // the cabinet address check (a link-local address: offline): true
    patch(exe + 0x1b8a80, &[0x8b, 0x44, 0x24, 0x04], &[0xb0, 0x01, 0xc3, 0x90], "offline address check passes");
    // the attract's e-AMUSEMENT status box: not drawn
    patch(exe + 0x2b60, &[0x83, 0xec, 0x18, 0x56, 0x8b, 0xf1], &[0x32, 0xc0, 0xc3, 0x90, 0x90, 0x90], "e-AMUSEMENT status box hidden");
    // the touch calibration: off (the mouse is the game's pixel)
    patch(exe + 0x4e300, &[0x74, 0x36], &[0xeb, 0x36], "touch calibration off");
}

// ---- touch screen (the mouse) ----

const MOUSE_MARK: usize = 0x0A00_0000;

static ORIG_HOOK: AtomicUsize = AtomicUsize::new(0);
static GAME_HOOK: AtomicUsize = AtomicUsize::new(0);

/// The game's `WH_GETMESSAGE` hook: the real mouse's messages become `WM_NULL` first.
unsafe extern "system" fn get_message_hook(code: i32, wparam: usize, lparam: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, WM_MOUSEFIRST, WM_MOUSELAST, WM_NULL};
    if code >= 0 && lparam != 0 {
        let msg = unsafe { &mut *(lparam as *mut MSG) };
        if (WM_MOUSEFIRST..=WM_MOUSELAST).contains(&msg.message) && msg.wParam & MOUSE_MARK != MOUSE_MARK {
            msg.message = WM_NULL;
        }
    }
    let f: unsafe extern "system" fn(i32, usize, isize) -> isize = unsafe { std::mem::transmute(GAME_HOOK.load(Ordering::Relaxed)) };
    unsafe { f(code, wparam, lparam) }
}

unsafe extern "system" fn set_windows_hook_ex_a(id: i32, proc_: usize, module: P, thread: u32) -> P {
    let f: unsafe extern "system" fn(i32, usize, P, u32) -> P = unsafe { std::mem::transmute(ORIG_HOOK.load(Ordering::Relaxed)) };
    // WH_GETMESSAGE
    if id == 3 && GAME_HOOK.compare_exchange(0, proc_, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        return unsafe { f(id, get_message_hook as *const () as usize, module, thread) };
    }
    unsafe { f(id, proc_, module, thread) }
}

/// The game's application object (`0x19758d4`): its extra I/O class (+0x30c), which the mouse
/// messages reach, is created after the window (a message before it: a null object).
const APP: usize = 0x19758d4;
const APP_EXTRA_IO: usize = 0x30c;

fn game_ready() -> bool {
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    let app = unsafe { *((exe - 0x400000 + APP) as *const usize) };
    app != 0 && unsafe { *((app + APP_EXTRA_IO) as *const usize) } != 0
}

/// The game's picture: 1360x768 (its Direct3D back buffer).
const GAME_W: i32 = 1360;
const GAME_H: i32 = 768;

/// The touch: player 1's pointer (the mouse, a gun, the pad's pointer) over the game's picture,
/// posted as the window's mouse; the touch native presses its left button.
fn touch_thread() {
    use wal_payload_common::input_filter::post_mouse;
    use wal_payload_common::{gun, screenshot};
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE};
    const MK_LBUTTON: usize = 1;
    let (mut touched, mut last) = (false, (i32::MIN, i32::MIN));
    loop {
        std::thread::sleep(Duration::from_millis(8));
        let hwnd = gun::find_window();
        if hwnd.is_null() || !game_ready() {
            continue;
        }
        // the touch native, also read between the board's polls
        switches();
        let stick = wal_payload_common::input(0);
        let (sw, sh) = gun::screen_size();
        let (sx, sy) = gun::on_screen(&stick, (sw, sh));
        let (u, v) = screenshot::to_picture(sx / sw, sy / sh);
        // the game's pixels (its 1360x768 picture, whatever the window's size: the touch
        // calibration is off, the mouse is its pixel)
        let at = ((u * GAME_W as f32) as i32, (v * GAME_H as f32) as i32);
        let touch = TOUCH.load(Ordering::Relaxed);
        let buttons = if touch { MK_LBUTTON } else { 0 };
        if at != last {
            post_mouse(hwnd, WM_MOUSEMOVE, at.0, at.1, buttons);
            last = at;
        }
        if touch != touched {
            post_mouse(hwnd, if touch { WM_LBUTTONDOWN } else { WM_LBUTTONUP }, at.0, at.1, buttons);
            touched = touch;
        }
    }
}

// ---- center station: its own kernel object names, hidden window ----

static NAMES: OnceLock<[AtomicUsize; 7]> = OnceLock::new();

fn origs() -> &'static [AtomicUsize; 7] {
    NAMES.get_or_init(|| std::array::from_fn(|_| AtomicUsize::new(0)))
}

/// `name` prefixed for the center station (null stays null).
fn center_name(name: *const u8) -> Option<Vec<u8>> {
    if name.is_null() {
        return None;
    }
    let mut n = 0;
    while unsafe { *name.add(n) } != 0 {
        n += 1;
    }
    let s = unsafe { std::slice::from_raw_parts(name, n) };
    // Global\ / Local\ kept in front
    let (ns, rest) = match s.iter().position(|&b| b == b'\\') {
        Some(i) => s.split_at(i + 1),
        None => (&s[..0], s),
    };
    let mut out = ns.to_vec();
    out.extend_from_slice(b"walhr2c_");
    out.extend_from_slice(rest);
    out.push(0);
    Some(out)
}

macro_rules! named {
    ($fn:ident, $idx:expr, ($($a:ident: $t:ty),*), name: $n:ident) => {
        unsafe extern "system" fn $fn($($a: $t,)* $n: *const u8) -> P {
            let f: unsafe extern "system" fn($($t,)* *const u8) -> P = unsafe { std::mem::transmute(origs()[$idx].load(Ordering::Relaxed)) };
            let renamed = center_name($n);
            unsafe { f($($a,)* renamed.as_ref().map_or($n, |r| r.as_ptr())) }
        }
    };
}

named!(create_mutex_a, 0, (sa: P, owner: i32), name: name);
named!(create_event_a, 1, (sa: P, manual: i32, initial: i32), name: name);
named!(create_semaphore_a, 2, (sa: P, initial: i32, max: i32), name: name);
named!(create_file_mapping_a, 3, (file: P, sa: P, protect: u32, high: u32, low: u32), name: name);
named!(open_mutex_a, 4, (access: u32, inherit: i32), name: name);
named!(open_event_a, 5, (access: u32, inherit: i32), name: name);
named!(open_file_mapping_a, 6, (access: u32, inherit: i32), name: name);

fn center_objects() {
    let exe = iat::game_module();
    let hooks: [(&str, usize); 7] = [
        ("CreateMutexA", create_mutex_a as *const () as usize),
        ("CreateEventA", create_event_a as *const () as usize),
        ("CreateSemaphoreA", create_semaphore_a as *const () as usize),
        ("CreateFileMappingA", create_file_mapping_a as *const () as usize),
        ("OpenMutexA", open_mutex_a as *const () as usize),
        ("OpenEventA", open_event_a as *const () as usize),
        ("OpenFileMappingA", open_file_mapping_a as *const () as usize),
    ];
    for (i, (name, hook)) in hooks.into_iter().enumerate() {
        if let Some(o) = unsafe { iat::hook_module(exe, "kernel32.dll", name, hook) } {
            origs()[i].store(o, Ordering::Relaxed);
        }
    }
}

// ---- each station's own network card address ----

/// The station's card MAC address: the two stations on one PC would have the PC's card's.
fn mac() -> [u8; 6] {
    [0x00, 0x0c, 0x29, 0x48, 0x52, if CENTER.load(Ordering::Relaxed) { 0x21 } else { 0x20 }]
}

static ORIG_ADAPTERS: AtomicUsize = AtomicUsize::new(0);

/// The station's card: one operational Ethernet interface, index 1 (the PC's own cards, their
/// states, are not the cabinet's).
unsafe extern "system" fn get_if_table(table: *mut windows_sys::Win32::NetworkManagement::IpHelper::MIB_IFTABLE, size: *mut u32, _order: i32) -> u32 {
    use windows_sys::Win32::NetworkManagement::IpHelper::{MIB_IFROW, MIB_IFTABLE};
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    if size.is_null() {
        return ERROR_INVALID_PARAMETER;
    }
    let needed = std::mem::size_of::<MIB_IFTABLE>() as u32;
    if table.is_null() || unsafe { *size } < needed {
        unsafe { *size = needed };
        return ERROR_INSUFFICIENT_BUFFER;
    }
    unsafe {
        std::ptr::write_bytes(table as *mut u8, 0, needed as usize);
        (*table).dwNumEntries = 1;
        let row: &mut MIB_IFROW = &mut (*table).table[0];
        row.dwIndex = 1;
        // MIB_IF_TYPE_ETHERNET, 1500 bytes, 100 Mbit/s, up and operational
        row.dwType = 6;
        row.dwMtu = 1500;
        row.dwSpeed = 100_000_000;
        row.dwPhysAddrLen = 6;
        row.bPhysAddr[..6].copy_from_slice(&mac());
        row.dwAdminStatus = 1;
        row.dwOperStatus = 5;
        let descr = b"WAL card";
        row.bDescr[..descr.len()].copy_from_slice(descr);
        row.dwDescrLen = descr.len() as u32;
    }
    0
}

static ORIG_IP_TABLE: AtomicUsize = AtomicUsize::new(0);

/// The station's address (the link's) on interface 1, a /24, then the loopback.
unsafe extern "system" fn get_ip_addr_table(table: *mut windows_sys::Win32::NetworkManagement::IpHelper::MIB_IPADDRTABLE, size: *mut u32, order: i32) -> u32 {
    let f: unsafe extern "system" fn(*mut windows_sys::Win32::NetworkManagement::IpHelper::MIB_IPADDRTABLE, *mut u32, i32) -> u32 =
        unsafe { std::mem::transmute(ORIG_IP_TABLE.load(Ordering::Relaxed)) };
    let r = unsafe { f(table, size, order) };
    if r == 0 && !table.is_null() {
        let n = unsafe { (*table).dwNumEntries } as usize;
        let rows = unsafe { std::slice::from_raw_parts_mut((*table).table.as_mut_ptr(), n) };
        for row in rows.iter_mut() {
            let a = row.dwAddr.to_ne_bytes();
            if a == [127, 0, 0, 1] {
                continue;
            }
            row.dwIndex = 1;
            row.dwMask = u32::from_ne_bytes([255, 255, 255, 0]);
            row.dwBCastAddr = 1;
        }
    }
    r
}

unsafe extern "system" fn get_adapters_info(info: *mut windows_sys::Win32::NetworkManagement::IpHelper::IP_ADAPTER_INFO, size: *mut u32) -> u32 {
    let f: unsafe extern "system" fn(*mut windows_sys::Win32::NetworkManagement::IpHelper::IP_ADAPTER_INFO, *mut u32) -> u32 =
        unsafe { std::mem::transmute(ORIG_ADAPTERS.load(Ordering::Relaxed)) };
    let r = unsafe { f(info, size) };
    let mut a = if r == 0 { info } else { std::ptr::null_mut() };
    while !a.is_null() {
        unsafe {
            let info = &mut *a;
            info.Address[..6].copy_from_slice(&mac());
            info.AddressLength = 6;
            a = info.Next;
        }
    }
    r
}

fn station_mac() {
    let exe = iat::game_module();
    unsafe { iat::hook_module(exe, "iphlpapi.dll", "GetIfTable", get_if_table as *const () as usize) };
    // after the link's (its station address)
    if let Some(o) = unsafe { iat::hook_module(exe, "iphlpapi.dll", "GetIpAddrTable", get_ip_addr_table as *const () as usize) } {
        ORIG_IP_TABLE.store(o, Ordering::Relaxed);
    }
    // the game's own (the link's, chained) and its libraries'
    for module in ["game", "eam3util.dll", "libavs-win32.dll", "libavs-win32-ea3.dll"] {
        let base = if module == "game" {
            exe
        } else {
            let wide: Vec<u16> = module.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe { GetModuleHandleW(wide.as_ptr()) as usize }
        };
        if base == 0 {
            continue;
        }
        if let Some(o) = unsafe { iat::hook_module(base, "iphlpapi.dll", "GetAdaptersInfo", get_adapters_info as *const () as usize) } {
            let _ = ORIG_ADAPTERS.compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed);
        }
    }
    log!("hr2: station card address {:02x?}", mac());
}

/// e-Amusement's network adapter search without WMI (`CEamuseUtil::SetNoWMIMode`): under Wine
/// the WMI search finds the card and renews its DHCP lease, which never returns (the boot stays
/// on "connecting to the center server"); without it the library takes its offline adapter, as
/// on a cabinet whose card it does not find.
fn no_wmi() {
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    let eam = unsafe { GetModuleHandleW(windows_sys::w!("eam3util.dll")) };
    match unsafe { GetProcAddress(eam, c"?SetNoWMIMode@CEamuseUtil@@SAXXZ".as_ptr().cast()) } {
        Some(f) => {
            let f: unsafe extern "C" fn() = unsafe { std::mem::transmute(f) };
            unsafe { f() };
            log!("hr2: e-Amusement adapter search without WMI");
        }
        None => log!("hr2: eam3util.dll has no SetNoWMIMode"),
    }
}

/// The game's settings (`0xa87e88`, from setting.bin) and their NETWORK OPTIONS e-AMUSEMENT
/// byte (+0x54).
const SETTINGS: usize = 0xa87e88;
const SETTING_EAMUSE: usize = 0x54;
/// COIN OPTIONS (+0x38): FREE PLAY (1 on), then the coin slot, start and continue prices.
const SETTING_COIN_MODE: usize = 0x38;
const COIN_MODE_FREE: u32 = 1;
const COIN_MODE_COIN: u32 = 0;

/// e-AMUSEMENT OFF (NETWORK OPTIONS), as the operator would set it: Konami's servers are gone
/// (else error 5-2002, "cannot communicate with the center server"). `WAL_KONAMI_EAMUSEMENT=1`
/// keeps the setting.
fn eamuse_off() {
    let keep = std::env::var("WAL_KONAMI_EAMUSEMENT").is_ok_and(|v| v.trim() == "1");
    let free = wal_payload_common::free_play("WAL_KONAMI_FREEPLAY");
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize - 0x400000;
    let (mut logged, mut free_done) = (false, free.is_none());
    loop {
        let settings = unsafe { *((exe + SETTINGS) as *const usize) };
        // loaded from setting.bin: COIN OPTIONS' coin slot price (+0x3c) is never 0
        let loaded = settings != 0 && unsafe { *((settings + SETTING_COIN_MODE + 4) as *const u32) } != 0;
        if loaded && !free_done {
            let mode = (settings + SETTING_COIN_MODE) as *mut u32;
            let old = unsafe { mode.read_volatile() };
            let new = if free == Some(true) { COIN_MODE_FREE } else if old == COIN_MODE_FREE { COIN_MODE_COIN } else { old };
            unsafe { mode.write_volatile(new) };
            log!("hr2: COIN OPTIONS free play {}", if new == COIN_MODE_FREE { "on" } else { "off" });
            free_done = true;
        }
        if !keep && settings != 0 {
            let flag = (settings + SETTING_EAMUSE) as *mut u8;
            if unsafe { flag.read_volatile() } != 0 {
                unsafe { flag.write_volatile(0) };
                if !logged {
                    log!("hr2: e-AMUSEMENT set OFF (NETWORK OPTIONS)");
                    logged = true;
                }
            }
        }
        if keep && free_done {
            return;
        }
        // fast until the settings are loaded (the boot reads them at once)
        std::thread::sleep(Duration::from_millis(if loaded { 50 } else { 1 }));
    }
}

/// The center station's window: kept hidden (off screen, not shown).
fn hide_center_window() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(Duration::from_millis(200));
            let hwnd = wal_payload_common::gun::find_window();
            if !hwnd.is_null() {
                unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
        }
    });
}

/// The game's failed checks (`RaiseException(0, ...)`): logged with the game code on the stack.
unsafe extern "system" fn assert_logger(info: *mut windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let (record, context) = unsafe { (&*(*info).ExceptionRecord, &*(*info).ContextRecord) };
    let code = record.ExceptionCode as u32;
    // the game's checks (`RaiseException(0, ...)`), AVS's aborts (a breakpoint)
    if (code == 0 || code == 0x8000_0003) && COUNT.fetch_add(1, Ordering::Relaxed) < 8 {
        let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
        let mut frames = Vec::new();
        for i in 0..256 {
            let v = unsafe { *((context.Esp as usize + i * 4) as *const usize) };
            if (exe + 0x1000..exe + 0x21b000).contains(&v) {
                frames.push(format!("{:#x}", v - exe + 0x400000));
                if frames.len() >= 12 {
                    break;
                }
            }
        }
        log!("hr2: exception {code:#x} at {:#x}, game code on the stack: {}", record.ExceptionAddress as usize, frames.join(" "));
    }
    0
}

// ---- the game's AVS log (`WAL_KONAMI_AVS_LOG=1`) ----

unsafe extern "C" {
    fn _snprintf(buf: *mut u8, n: usize, fmt: *const u8, ...) -> i32;
}

/// `fmt` with up to 8 arguments (cdecl: the caller's extra arguments are on its stack).
unsafe fn format(fmt: *const u8, a: [usize; 8]) -> String {
    let mut buf = [0u8; 1024];
    let n = unsafe { _snprintf(buf.as_mut_ptr(), buf.len() - 1, fmt, a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7]) };
    let n = if n < 0 { buf.len() - 1 } else { n as usize };
    String::from_utf8_lossy(&buf[..n.min(buf.len() - 1)]).trim_end().to_string()
}

unsafe fn c_str(p: *const u8) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(p.cast()) }.to_string_lossy().into_owned()
}

macro_rules! avs_log {
    ($fn:ident, $level:literal) => {
        unsafe extern "C" fn $fn(module: *const u8, fmt: *const u8, a0: usize, a1: usize, a2: usize, a3: usize, a4: usize, a5: usize, a6: usize, a7: usize) {
            let line = unsafe { format(fmt, [a0, a1, a2, a3, a4, a5, a6, a7]) };
            if !line.is_empty() {
                log!("avs {} {}: {line}", $level, unsafe { c_str(module) });
            }
        }
    };
}

avs_log!(log_misc, "M");
avs_log!(log_info, "I");
avs_log!(log_warning, "W");

unsafe extern "C" fn log_assert(file: *const u8, line: u32, expr: *const u8) {
    log!("avs assert {}:{line}: {}", unsafe { c_str(file) }, unsafe { c_str(expr) });
}

fn avs_log() {
    if !std::env::var("WAL_KONAMI_AVS_LOG").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    let exe = iat::game_module();
    for (name, f) in [
        ("log_body_misc", log_misc as *const () as usize),
        ("log_body_info", log_info as *const () as usize),
        ("log_body_warning", log_warning as *const () as usize),
        ("log_assert_body", log_assert as *const () as usize),
    ] {
        unsafe { iat::hook_module(exe, "libavs-win32.dll", name, f) };
    }
    crate::avs::init_in(unsafe { GetModuleHandleW(windows_sys::w!("eam3util.dll")) } as usize);
}

/// The game's speaker volume (TEST > SOUND OPTIONS, at boot) set on the sound card's master
/// line: left alone (the PC's volume is the player's); its `waveOutSetVolume` (this program's
/// sound) still applies.
unsafe extern "system" fn mixer_set_control_details(_mixer: P, _details: P, _flags: u32) -> u32 {
    0
}

static ORIG_EXIT: AtomicUsize = AtomicUsize::new(0);
static ORIG_TERMINATE: AtomicUsize = AtomicUsize::new(0);

/// The game code on the stack (its return addresses), for the logs.
fn game_stack(esp: usize) -> String {
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    let mut frames = Vec::new();
    for i in 0..512 {
        let v = unsafe { *((esp + i * 4) as *const usize) };
        if (exe + 0x1000..exe + 0x21b000).contains(&v) {
            frames.push(format!("{:#x}", v - exe + 0x400000));
            if frames.len() >= 16 {
                break;
            }
        }
    }
    frames.join(" ")
}

unsafe extern "system" fn exit_process(code: u32) {
    let marker = 0usize;
    log!("hr2: ExitProcess({code}), game code on the stack: {}", game_stack(&marker as *const usize as usize));
    let f: unsafe extern "system" fn(u32) = unsafe { std::mem::transmute(ORIG_EXIT.load(Ordering::Relaxed)) };
    unsafe { f(code) }
}

unsafe extern "system" fn terminate_process(process: P, code: u32) -> i32 {
    let marker = 0usize;
    log!("hr2: TerminateProcess({process:?}, {code}), game code on the stack: {}", game_stack(&marker as *const usize as usize));
    let f: unsafe extern "system" fn(P, u32) -> i32 = unsafe { std::mem::transmute(ORIG_TERMINATE.load(Ordering::Relaxed)) };
    unsafe { f(process, code) }
}

pub fn init() {
    unsafe { windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler(1, Some(assert_logger)) };
    let exe = iat::game_module();
    if let Some(o) = unsafe { iat::hook_module(exe, "kernel32.dll", "ExitProcess", exit_process as *const () as usize) } {
        ORIG_EXIT.store(o, Ordering::Relaxed);
    }
    if let Some(o) = unsafe { iat::hook_module(exe, "kernel32.dll", "TerminateProcess", terminate_process as *const () as usize) } {
        ORIG_TERMINATE.store(o, Ordering::Relaxed);
    }
    unsafe { iat::hook_module(exe, "winmm.dll", "mixerSetControlDetails", mixer_set_control_details as *const () as usize) };
    avs_log();
    // AVS's backup data (D:\avs_backup\dev\nvram) survives a SquashFS image (whole seconds)
    crate::f24::backup_times();
    // the cabinet drives of the game's libraries: AVS's backup data (D:\avs_backup), the
    // mirrored settings files (E:\G23\BACKUP), e-Amusement's logs (E:\log)
    for module in ["libavs-win32.dll", "libavs-win32-ea3.dll", "eam3util.dll", "libmirrorfile.dll", "libutil.dll", "libconfig.dll", "libbreed.dll", "libamcode.dll"] {
        wal_payload_common::drive::redirect_module(module);
    }
    let center = CENTER.load(Ordering::Relaxed);
    patches();
    serial::install("COM2", micom);
    if center {
        // the center's camera port: present, silent (no cameras on the shop's screen)
        serial::install_sink("COM1");
    } else {
        serial::install("COM1", creco);
    }
    wal_payload_common::link::init();
    station_mac();
    no_wmi();
    std::thread::spawn(eamuse_off);
    if center {
        center_objects();
        hide_center_window();
        log!("konami: Horse Riders 2 center station (MiCom I/O board emulated)");
        return;
    }
    let exe = iat::game_module();
    if let Some(o) = unsafe { iat::hook_module(exe, "user32.dll", "SetWindowsHookExA", set_windows_hook_ex_a as *const () as usize) } {
        ORIG_HOOK.store(o, Ordering::Relaxed);
    }
    wal_payload_common::input_filter::own_mouse(0);
    std::thread::spawn(touch_thread);
    // a red dot where the pointer touches (the common crosshair option, `WAL_CROSSHAIR`)
    wal_payload_common::crosshair::init();
    log!("konami: Horse Riders 2 game station (MiCom I/O board, creco cameras, Elo touch screen emulated)");
}

// ---- EloPubIf.dll (cdecl, 0 = success) ----

#[unsafe(no_mangle)]
pub extern "C" fn EloGetScreenInfo(monitors: *mut u32, count: *mut i32) -> i32 {
    if !monitors.is_null() {
        unsafe { *monitors = 1 };
    }
    if !count.is_null() {
        unsafe { *count = 1 };
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn EloGetBeep(beep: *mut i32, _screen: i32) -> i32 {
    if !beep.is_null() {
        unsafe { std::ptr::write_bytes(beep, 0, 3) };
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn EloSetBeep(_beep: *const i32, _screen: i32) -> i32 {
    0
}
