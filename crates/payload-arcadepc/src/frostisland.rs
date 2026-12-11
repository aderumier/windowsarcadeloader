//! Frost Island (UNIS, 2013, Virtools, 32-bit; two water guns): `WAL_ARCADEPC_BOARD=frostisland`.
//! The dump has no player and no root composition (the cabinet's `main.vmo`): the loader's
//! `wal-virtools.exe` plays the game's object files from the profile's boot script, and this
//! board stands in for what `main.vmo` did with the cabinet's I/O board (USB HID,
//! `USB_C8051F320RunTime.dll`), all through the engine (`CK2.dll`) before each
//! `CKContext::Process` (the host looks it up with `GetProcAddress`, ours in its place):
//!
//! - **Guns.** Each water gun's two potentiometers (8 bits) are the `Player1X` / `Player1Y` /
//!   `Player2X` / `Player2Y` rows of `UART_Read_ControlData` (`nmo/UNIS_UART.nmo`, column 1):
//!   with `Setting/WaterShooterConfig.ini`'s `MouseControl=0` (the cabinet's mode) the guns'
//!   scripts (`Point_Left`, `Point_Right` of `MousePicking.nmo`) read them through the operator
//!   calibration (`Setting/dianweiqi.ini`, the profile's: linear, 0..255 across the screen) and
//!   place the gun's mark, where the game picks what the water hits (it sprays as long as the
//!   player plays). On the 1280x720 picture player 1 picks at `5 x + 30`, `2.8125 y + 29`,
//!   player 2 at `5 x`, `2.8125 y`: the payload writes the values putting the pick where the
//!   gun points (kept while it points off the picture).
//! - **Buttons.** `main.vmo` turned the board's buttons into messages to every behavioral
//!   object (`SendMessageBroadcast`), named as the board's fields: `KeyLeft` / `KeyRight`
//!   (player 1's / player 2's start; the operator menu's left / right), `KeyMiddle` (the
//!   console's middle button), `KeyM` (the operator menu), `KeyUp` / `KeyDown` (the menu's
//!   moves). Held, a message again after 30 frames, then every 10 (`Setting/Config.ini`'s
//!   `ButtonWait`, `ButtonFrame`).
//! - **Coins.** `UNIS_keyboard.nmo`'s `KeyEvent Coin In_0000<n>` puts a coin in `UNIS_Coins` at
//!   a key of the engine's DirectInput keyboard (`dx5inputmanager.dll`: the payload's fake one,
//!   `WAL_DINPUT_DISABLE`, `WAL_DINPUT_LATE`), the same key as the player's start (`1`, `2`:
//!   a coin started a game at once): the board moves the coin keys to `5` / `6` in the scripts
//!   and holds them for the coin buttons.
//! - **Free play** (the common `WAL_FREEPLAY`, default on): the operator menu's Free Play
//!   (`UNIS_GameSetting` and `Menu Save Value`, row 0 column 0) kept on, or off.
//! - **Outputs** (`WAL_OUTPUTS`): `UART_Write_ControlData`'s start lamps, guns' valves and
//!   shakers (`P1_LmpStart`, `P1_GunValve`, `P1_GunMotor`...).
//!
//! The engine's DLLs (render engines, managers, building blocks) are loaded by `CK2.dll` and
//! `VxMath.dll`, never through the program's hooked `LoadLibrary`: every DLL of the game's
//! folder gets the payload's hooks as it loads (the Direct3D 9 rasterizer: screenshots, the
//! desktop's fit).
//!
//! Natives: `start coin middle menu up down left right` (each player).

use std::ffi::{CString, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{gun, input, log, outputs};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

type P = *mut c_void;

const PLAYERS: usize = 2;
const CKCID_BEOBJECT: u32 = 19;
const CKCID_DATAARRAY: u32 = 52;
/// The game's picture (`Setting/Config.ini` `Size`), the 2D frames' and picks' pixels.
const WIDTH: f32 = 1280.0;
const HEIGHT: f32 = 720.0;
/// Where each player's pick is for raw 0 (pixels), and the pixels per raw step.
const PICK_ORIGIN: [(f32, f32); PLAYERS] = [(30.0, 29.0), (0.0, 0.0)];
const PICK_STEP: (f32, f32) = (5.0, 2.8125);
/// Frames before a held button's message comes again, then between them.
const REPEAT_WAIT: u32 = 30;
const REPEAT_EVERY: u32 = 10;

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Start,
    Coin,
    Middle,
    Menu,
    Up,
    Down,
    Left,
    Right,
}

const NATIVES: &[(&str, Native)] = &[
    ("start", Native::Start),
    ("coin", Native::Coin),
    ("middle", Native::Middle),
    ("menu", Native::Menu),
    ("up", Native::Up),
    ("down", Native::Down),
    ("left", Native::Left),
    ("right", Native::Right),
];

const DEFAULTS: &[(&str, &str)] = &[
    ("start", "start"),
    // the trigger joins too (the gun's only button)
    ("b1", "start"),
    ("b2", "middle"),
    ("coin", "coin"),
    ("service", "coin"),
    ("test", "menu"),
    ("up", "up"),
    ("down", "down"),
    ("left", "left"),
    ("right", "right"),
];

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

fn free_play_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| wal_payload_common::free_play("WAL_ARCADEPC_FREEPLAY").unwrap_or(true))
}

/// The engine's entry points.
struct Ck {
    find: unsafe extern "thiscall" fn(P, *const u8, u32, P) -> P,
    message_manager: unsafe extern "thiscall" fn(P) -> P,
    add_message_type: unsafe extern "thiscall" fn(P, *const u8) -> i32,
    send_broadcast: unsafe extern "thiscall" fn(P, i32, u32, P) -> P,
    rows: unsafe extern "thiscall" fn(P) -> i32,
    element: unsafe extern "thiscall" fn(P, i32, i32) -> *mut i32,
    element_text: unsafe extern "thiscall" fn(P, i32, i32, *mut u8) -> i32,
    script_count: unsafe extern "thiscall" fn(P) -> i32,
    script: unsafe extern "thiscall" fn(P, i32) -> P,
    sub_count: unsafe extern "thiscall" fn(P) -> i32,
    sub: unsafe extern "thiscall" fn(P, i32) -> P,
    name: unsafe extern "thiscall" fn(P) -> *const u8,
    input_data: unsafe extern "thiscall" fn(P, i32) -> *mut i32,
}

fn ck() -> Option<&'static Ck> {
    static CK: OnceLock<Option<Ck>> = OnceLock::new();
    CK.get_or_init(|| unsafe {
        let m = GetModuleHandleA(c"CK2.dll".as_ptr().cast());
        if m.is_null() {
            return None;
        }
        let f = |name: &str| {
            let n = CString::new(name).unwrap();
            GetProcAddress(m, n.as_ptr().cast()).map(|f| f as usize)
        };
        Some(Ck {
            find: std::mem::transmute(f("?GetObjectByNameAndParentClass@CKContext@@QAEPAVCKObject@@PADIPAV2@@Z")?),
            message_manager: std::mem::transmute(f("?GetMessageManager@CKContext@@QAEPAVCKMessageManager@@XZ")?),
            add_message_type: std::mem::transmute(f("?AddMessageType@CKMessageManager@@QAEHPAD@Z")?),
            send_broadcast: std::mem::transmute(f("?SendMessageBroadcast@CKMessageManager@@QAEPAVCKMessage@@HIPAVCKBeObject@@@Z")?),
            rows: std::mem::transmute(f("?GetRowCount@CKDataArray@@QAEHXZ")?),
            element: std::mem::transmute(f("?GetElement@CKDataArray@@QAEPAIHH@Z")?),
            element_text: std::mem::transmute(f("?GetElementStringValue@CKDataArray@@QAEHHHPAD@Z")?),
            script_count: std::mem::transmute(f("?GetScriptCount@CKBeObject@@QAEHXZ")?),
            script: std::mem::transmute(f("?GetScript@CKBeObject@@QAEPAVCKBehavior@@H@Z")?),
            sub_count: std::mem::transmute(f("?GetSubBehaviorCount@CKBehavior@@QAEHXZ")?),
            sub: std::mem::transmute(f("?GetSubBehavior@CKBehavior@@QAEPAV1@H@Z")?),
            name: std::mem::transmute(f("?GetName@CKObject@@QAEPADXZ")?),
            input_data: std::mem::transmute(f("?GetInputParameterReadDataPtr@CKBehavior@@QAEPAXH@Z")?),
        })
    })
    .as_ref()
}

impl Ck {
    fn find(&self, ctx: P, name: &str, class: u32) -> P {
        let n = CString::new(name).unwrap();
        unsafe { (self.find)(ctx, n.as_ptr().cast(), class, std::ptr::null_mut()) }
    }

    /// The rows of `array` whose first column is one of `names` (-1: none).
    fn rows_named<const N: usize>(&self, array: P, names: [&str; N]) -> [i32; N] {
        let mut out = [-1; N];
        for r in 0..unsafe { (self.rows)(array) } {
            let mut buf = [0u8; 128];
            unsafe { (self.element_text)(array, r, 0, buf.as_mut_ptr()) };
            let end = buf.iter().position(|&b| b == 0).unwrap_or(0);
            if let Some(i) = names.iter().position(|n| n.as_bytes() == &buf[..end]) {
                out[i] = r;
            }
        }
        out
    }

    /// An integer cell.
    fn cell(&self, array: P, row: i32, col: i32) -> Option<*mut i32> {
        let p = unsafe { (self.element)(array, row, col) };
        (row >= 0 && !p.is_null()).then_some(p)
    }

    fn message_type(&self, ctx: P, name: &str) -> i32 {
        let n = CString::new(name).unwrap();
        unsafe { (self.add_message_type)((self.message_manager)(ctx), n.as_ptr().cast()) }
    }

    fn broadcast(&self, ctx: P, name: &str) {
        let ty = self.message_type(ctx, name);
        unsafe { (self.send_broadcast)((self.message_manager)(ctx), ty, CKCID_BEOBJECT, std::ptr::null_mut()) };
    }
}

impl Ck {
    /// The behaviors named `name` in the tree of `b`.
    fn behaviors(&self, b: P, name: &[u8], depth: usize, out: &mut Vec<P>) {
        if b.is_null() || depth > 16 {
            return;
        }
        let n = unsafe { (self.name)(b) };
        if !n.is_null() && unsafe { std::ffi::CStr::from_ptr(n.cast()) }.to_bytes() == name {
            out.push(b);
        }
        for i in 0..unsafe { (self.sub_count)(b) } {
            self.behaviors(unsafe { (self.sub)(b, i) }, name, depth + 1, out);
        }
    }

    /// Player `p`'s coin key (`KeyEvent Coin In_0000<p+1>`'s `Key Event`, the start's key `1` /
    /// `2` there) moved to [`COIN_KEYS`]; false while its object is not there.
    fn move_coin_key(&self, ctx: P, p: usize) -> bool {
        let obj = self.find(ctx, &format!("KeyEvent Coin In_0000{}", p + 1), CKCID_BEOBJECT);
        if obj.is_null() || unsafe { (self.script_count)(obj) } < 1 {
            return false;
        }
        let mut found = Vec::new();
        self.behaviors(unsafe { (self.script)(obj, 0) }, b"Key Event", 0, &mut found);
        for b in found {
            let key = unsafe { (self.input_data)(b, 0) };
            if !key.is_null() {
                log!("frostisland: player {} coin key {} -> {}", p + 1, unsafe { *key }, COIN_KEYS[p]);
                unsafe { *key = COIN_KEYS[p] as i32 };
            }
        }
        true
    }
}

/// The coin keys (DirectInput: `5`, `6`).
const COIN_KEYS: [u8; PLAYERS] = [0x06, 0x07];

/// The fake DirectInput keyboard: the coins held.
fn keyboard(keys: &mut [u8; 256]) {
    for p in 0..PLAYERS {
        map().for_each_pressed(&input(p), |n| {
            if n == Native::Coin {
                keys[COIN_KEYS[p] as usize] = 0x80;
            }
        });
    }
}

/// The arrays found, their rows.
struct Arrays {
    /// `UART_Read_ControlData` and its gun rows (x, y of each player).
    read: P,
    guns: [i32; 4],
    /// `UART_Write_ControlData` and its output rows.
    write: P,
    outs: [i32; 6],
    setting: P,
    saved: P,
}

/// The board's state between frames.
struct Board {
    arrays: Option<Arrays>,
    frames: u64,
    /// Each player's raw gun values (kept off the picture).
    raw: [(i32, i32); PLAYERS],
    /// Frames each message's button has been held.
    held: Vec<(&'static str, u32)>,
    /// The coin keys moved, per player.
    coin_keys: [bool; PLAYERS],
}

unsafe impl Send for Board {}

static BOARD: Mutex<Board> = Mutex::new(Board { arrays: None, frames: 0, raw: [(128, 128); PLAYERS], held: Vec::new(), coin_keys: [false; PLAYERS] });

const OUT_ROWS: [&str; 6] = ["Player1Lamp", "Player2Lamp", "Player1Gun", "Player2Gun", "Player1Shake", "Player2Shake"];

fn find_arrays(ck: &Ck, ctx: P) -> Option<Arrays> {
    let read = ck.find(ctx, "UART_Read_ControlData", CKCID_DATAARRAY);
    let write = ck.find(ctx, "UART_Write_ControlData", CKCID_DATAARRAY);
    let setting = ck.find(ctx, "UNIS_GameSetting", CKCID_DATAARRAY);
    let saved = ck.find(ctx, "Menu Save Value", CKCID_DATAARRAY);
    if read.is_null() || write.is_null() || setting.is_null() || saved.is_null() {
        return None;
    }
    let guns = ck.rows_named(read, ["Player1X", "Player1Y", "Player2X", "Player2Y"]);
    let outs = ck.rows_named(write, OUT_ROWS);
    log!("frostisland: board arrays found (gun rows {guns:?})");
    Some(Arrays { read, guns, write, outs, setting, saved })
}

/// One frame of the board, before the behaviors run.
fn frame(ctx: P) {
    let Some(ck) = ck() else { return };
    let mut board = BOARD.lock().unwrap();
    board.frames += 1;
    if board.arrays.is_none() {
        if board.frames % 30 != 1 {
            return;
        }
        board.arrays = find_arrays(ck, ctx);
    }
    let Some(a) = board.arrays.as_ref() else { return };
    let (read, guns, write, outs, setting, saved) = (a.read, a.guns, a.write, a.outs, a.setting, a.saved);

    for p in 0..PLAYERS {
        if !board.coin_keys[p] && board.frames % 30 == 0 {
            board.coin_keys[p] = ck.move_coin_key(ctx, p);
        }
    }

    // the guns
    for p in 0..PLAYERS {
        if let Some((fx, fy)) = gun::gun_of_player_in_picture(p) {
            let raw = |f: f32, size: f32, origin: f32, step: f32| ((f * size - origin) / step).round().clamp(0.0, 255.0) as i32;
            board.raw[p] = (raw(fx, WIDTH, PICK_ORIGIN[p].0, PICK_STEP.0), raw(fy, HEIGHT, PICK_ORIGIN[p].1, PICK_STEP.1));
        }
        let (x, y) = board.raw[p];
        for (row, v) in [(guns[2 * p], x), (guns[2 * p + 1], y)] {
            if let Some(c) = ck.cell(read, row, 1) {
                unsafe { *c = v };
            }
        }
    }

    // free play
    let free = free_play_on() as i32;
    for array in [setting, saved] {
        if let Some(c) = ck.cell(array, 0, 0)
            && unsafe { *c } != free
        {
            unsafe { *c = free };
            log!("frostisland: free play {}", if free == 1 { "on" } else { "off" });
        }
    }

    // the buttons: their messages to every behavioral object (the coins: the keyboard's)
    let mut pressed: Vec<&'static str> = Vec::new();
    for p in 0..PLAYERS {
        map().for_each_pressed(&input(p), |n| {
            let m = match n {
                Native::Coin => return,
                Native::Start => if p == 0 { "KeyLeft" } else { "KeyRight" },
                Native::Middle => "KeyMiddle",
                Native::Menu => "KeyM",
                Native::Up => "KeyUp",
                Native::Down => "KeyDown",
                Native::Left => "KeyLeft",
                Native::Right => "KeyRight",
            };
            if !pressed.contains(&m) {
                pressed.push(m);
            }
        });
    }
    let mut held = Vec::new();
    for msg in pressed {
        let frames = board.held.iter().find(|(m, _)| *m == msg).map_or(0, |(_, f)| *f);
        if frames == 0 || (frames >= REPEAT_WAIT && (frames - REPEAT_WAIT) % REPEAT_EVERY == 0) {
            ck.broadcast(ctx, msg);
        }
        held.push((msg, frames + 1));
    }
    board.held = held;

    // the outputs
    if outputs::enabled() {
        let names = ["P1_LmpStart", "P2_LmpStart", "P1_GunValve", "P2_GunValve", "P1_GunMotor", "P2_GunMotor"];
        for (row, name) in outs.iter().zip(names) {
            if let Some(c) = ck.cell(write, *row, 1) {
                outputs::set(name, unsafe { *c });
            }
        }
    }
}

static ORIG_GET_PROC_ADDRESS: AtomicUsize = AtomicUsize::new(0);
static ORIG_PROCESS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "thiscall" fn process(ctx: P) -> i32 {
    frame(ctx);
    let orig: unsafe extern "thiscall" fn(P) -> i32 = unsafe { std::mem::transmute(ORIG_PROCESS.load(Ordering::Relaxed)) };
    unsafe { orig(ctx) }
}

/// The host's `CKContext::Process` is ours.
unsafe extern "system" fn get_proc_address(module: P, name: *const u8) -> usize {
    let orig: unsafe extern "system" fn(P, *const u8) -> usize = unsafe { std::mem::transmute(ORIG_GET_PROC_ADDRESS.load(Ordering::Relaxed)) };
    let f = unsafe { orig(module, name) };
    if f != 0 && (name as usize) >> 16 != 0 && unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes() == b"?Process@CKContext@@QAEHXZ" {
        ORIG_PROCESS.store(f, Ordering::Relaxed);
        log!("frostisland: board on CKContext::Process");
        return process as *const () as usize;
    }
    f
}

pub fn init() {
    wal_payload_common::dinput::set_keyboard(keyboard);
    wal_payload_common::dinput::buffered_keyboard();
    wal_payload_common::late_hooks::watch_all_loads();
    wal_payload_common::late_hooks::hook("kernel32.dll", "GetProcAddress", get_proc_address as *const () as usize, &ORIG_GET_PROC_ADDRESS);
    log!("frostisland: board ready (free play {})", free_play_on());
}
