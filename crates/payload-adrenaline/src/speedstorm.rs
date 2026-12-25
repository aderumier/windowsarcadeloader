//! Disney Speedstorm Arcade (Unity 6000.0.27, IL2CPP, 64-bit, Sarbakan): a PC mode for its
//! driving cabinet, from the game's own code (`GameAssembly.dll`).
//!
//! The cabinet's boards (steering wheel, LED strips, the pneumatic seat, the Fangli panel, the
//! card dispenser and QR reader, the Matrix dongle) are not emulated one by one: the game's
//! `ControllersManager` has a switch for each, and its input classes read Rewired's actions by
//! name (`Player.GetButton("Dash")`...). The payload turns the boards off, answers those
//! actions from the launcher's virtual stick (wheel, pedals, buttons: keyboard, gamepad or
//! wheel, as each profile maps them) and credits the coins itself:
//!
//! - **Steering board** (`WAL_NFS_FFB` set, the profile's): Need for Speed Heat Takedown's and
//!   Victory Lap's (`steering.rs`, on the game's RS-232 library, `rs232.rs`): the wheel's force
//!   feedback from the game's car info, the coins, the operator's keypad.
//! - **The other boards off.** `ControllersManager.Awake`'s device switches (pneumatic seat,
//!   LED strips, Fangli, QR reader, card dispenser; the steering without `WAL_NFS_FFB`) are
//!   cleared before it runs; its window focus forcing (`ForceFocus`) does nothing; the device id
//!   and board errors report no error (without the steering board: its error neither, and
//!   it is initialised); the seat wait (`InitializationFlowState.WaitSeat`)
//!   is a seat-less run; the Matrix dongle's wait thread and update (they end the game 30
//!   seconds after the start when no dongle answers) do nothing; the webcam pictures are off
//!   (`OperatorUtil.get_TakePicture` false: the same Sarbakan framework as Victory Lap).
//! - **Input.** `Rewired.Player.GetButton`, `GetButtonDown` and `GetAxis` by action name:
//!   `Dash`, `Handbrake`, `Select`, `Start`, `Brake`, `Takedown`, and the axes `Steering`, `Gas`,
//!   `Brake`; one poll per frame (`Time.frameCount`), button edges stable for the whole frame.
//!   Other names are not pressed: the real keyboard and mouse are filtered by the payload
//!   (`payload-common`'s `input_filter`), the pads absent (`XInputGetState`).
//! - **Coins.** The steering board's coin event; without the board, the credit bank's `AddCredit`
//!   once per press of the coin button; the key reading
//!   of `CoinInput` (`OnKeyPressed`) does nothing, so a coin is not counted twice.
//!
//! The code is addressed by its offsets (Rewired's string and integer overloads of `GetButton`
//! share a name and an argument count, so IL2CPP's name lookup cannot tell them apart), checked
//! against the image's build stamp and each method's first bytes: another build gets nothing
//! (logged).

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use wal_payload_common::log;
use wal_payload_common::mono::{RUN_ORIGINAL, hook_at};
use wal_protocol::Axis;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

use crate::{Native, held, speedstorm_binder, speedstorm_wide, steering};

type P = *mut c_void;

/// The `GameAssembly.dll` these offsets are of: its PE time stamp and image size.
const BUILD_TIMESTAMP: u32 = 1_772_729_354;
const BUILD_IMAGE_SIZE: u32 = 84_508_672;

/// `ControllersManager.Awake`, `ForceFocus`.
const CONTROLLERS_AWAKE: usize = 0x5D1D60;
const FORCE_FOCUS: usize = 0x5D2010;
/// `Errors.DeviceIDError`, `BoardError`, `SteeringError`: `HasError()`.
const DEVICE_ERROR: usize = 0x6E5A30;
const BOARD_ERROR: usize = 0x6E4A10;
const STEERING_ERROR: usize = 0x6F78B0;
/// `SteeringManager.get_IsInitDone()`.
const STEERING_READY: usize = 0x7A2180;
/// `InitializationFlowState.<WaitSeat>d__6.MoveNext()`.
const WAIT_SEAT: usize = 0x821330;
/// `CoinInput.Start()`, `OnDestroy()`, `OnKeyPressed(ArcadeInput)`, `Trigger(int, int)`.
const COIN_START: usize = 0x83F310;
const COIN_DESTROY: usize = 0x83F000;
const COIN_KEY: usize = 0x83F290;
const COIN_TRIGGER: usize = 0x83F560;
/// `SBK.NFS.NFSInputManager.Update()`.
const NFS_UPDATE: usize = 0x72BA50;
/// `MatrixManager.WaitThread()`, `Update()`.
const MATRIX_WAIT: usize = 0x25D1880;
const MATRIX_UPDATE: usize = 0x25D17D0;
/// `Rewired.Player.GetButton(string)`, `GetButtonDown(string)`, `GetAxis(string)`.
const GET_BUTTON: usize = 0x2452F70;
const GET_DOWN: usize = 0x2450F20;
const GET_AXIS: usize = 0x24501F0;
/// `OperatorUtil.get_TakePicture()`, `get_FreeMode()` (free play: no coins for a game).
const TAKE_PICTURE: usize = 0x8867D0;
const FREE_MODE: usize = 0x885D50;
/// `TemplateCreditBank.Start()` (the credit bank's instance kept) and `AddCredit(feeder, credits)`:
/// where a coin becomes a credit.
const BANK_START: usize = 0x86EA60;
/// The racer selection state's `OnEnter()`, `OnExit()` and `UnlockRacerCard(string)` (what a scanned
/// QR code ends in: the card id is a racer skin's id), `get_RacerCollection()`.
const RACER_ENTER: usize = 0x5DE9F0;
const RACER_EXIT: usize = 0x5DEFF0;
const UNLOCK_CARD: usize = 0x5DFE90;
const RACER_COLLECTION: usize = 0x86E8B0;
/// `RacerSelectionFlowState.IsRacerSkinScanned(RacerSkin)`: the racer selector's suit buttons
/// (`RacerSelectionWindow.SetupSkinButtons`, its only caller) are unlocked when the player's
/// profile has the suit or this answers true.
const SKIN_SCANNED: usize = 0x5DE800;
/// `CupSelectionFlowState.GetUnlockedCups()`: the cups offered (a `List<Cup>`): the cabinet's
/// (`CupsData.cups`), or a connected player profile's own.
const UNLOCKED_CUPS: usize = 0x5D3320;
/// `CupsData.GetAllCups()`: a new list, `cups` then `unlockableCups`.
const ALL_CUPS: usize = 0x7F6B00;
/// The getter of the game's `CupsData` asset (static).
const CUPS_DATA: usize = 0x86E5E0;
/// The getter of the game's `MapData` asset (static).
const MAP_DATA: usize = 0x82E720;
/// `MapData.LoadMap(string id, Action<MapInfo>, bool)`: every scene change, races and menus.
const LOAD_MAP: usize = 0x729210;
/// `MapData.GetMapWithID(string)`.
const MAP_WITH_ID: usize = 0x728EC0;
const BANK_ADD: usize = 0x86E990;
/// `OperatorUtil.get_CreditsPerSession()`: what a game costs (0: free play is this setting at 0).
const CREDITS: usize = 0x885B00;
/// `AttractModeWindow.GetRightVideo()`: the attract video's path (`streamingAssetsPath` +
/// `/Video/` + its `VideoData` entry: `SS_Attract_Title_No_Txt.mp4`).
const ATTRACT_VIDEO: usize = 0x88E0E0;
/// `UnityEngine.Time.get_frameCount()`.
const FRAME: usize = 0x33C6200;

/// The first 16 bytes of each method (a build's own code).
const SIGNATURES: &[(usize, [u8; 16])] = &[
    (CONTROLLERS_AWAKE, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0x0B, 0x62, 0x3C, 0x04, 0x00, 0x48, 0x8B, 0xD9]),
    (FORCE_FOCUS, [0x40, 0x56, 0x48, 0x83, 0xEC, 0x50, 0x80, 0x3D, 0x5E, 0x5F, 0x3C, 0x04, 0x00, 0x48, 0x8B, 0xF1]),
    (DEVICE_ERROR, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x50, 0x80, 0x3D, 0xAF, 0x30, 0x2B, 0x04, 0x00, 0x48, 0x8B, 0xD9]),
    (BOARD_ERROR, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0xC5, 0x40, 0x2B, 0x04, 0x00, 0x48, 0x8B, 0xD9]),
    (STEERING_ERROR, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x8B, 0xD9, 0x33, 0xC9, 0xE8, 0x90, 0x31, 0x18, 0x00]),
    (STEERING_READY, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x50, 0x80, 0x3D, 0x90, 0x6E, 0x1F, 0x04, 0x00, 0x75, 0x13, 0x48]),
    (WAIT_SEAT, [0x48, 0x89, 0x74, 0x24, 0x10, 0x57, 0x48, 0x83, 0xEC, 0x30, 0x80, 0x3D, 0x66, 0x82, 0x17, 0x04]),
    (COIN_START, [0x48, 0x89, 0x5C, 0x24, 0x10, 0x48, 0x89, 0x74, 0x24, 0x18, 0x48, 0x89, 0x7C, 0x24, 0x20, 0x48]),
    (COIN_DESTROY, [0x48, 0x89, 0x5C, 0x24, 0x10, 0x48, 0x89, 0x74, 0x24, 0x18, 0x48, 0x89, 0x7C, 0x24, 0x20, 0x48]),
    (COIN_KEY, [0x48, 0x89, 0x5C, 0x24, 0x08, 0x57, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0x74, 0xA4, 0x15, 0x04]),
    (COIN_TRIGGER, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x89, 0x51, 0x38, 0x48, 0x8B, 0xD9, 0x33, 0xD2, 0x44, 0x89]),
    (FRAME, [0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x05, 0xDD, 0xF4, 0x5E, 0x01, 0x48, 0x85, 0xC0, 0x75, 0x13]),
    (NFS_UPDATE, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0xBB, 0xD1, 0x26, 0x04, 0x00, 0x48, 0x8B, 0xD9]),
    (FREE_MODE, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0x29, 0x3D, 0x11, 0x04, 0x00, 0x75, 0x13, 0x48]),
    (BANK_START, [0x48, 0x89, 0x5C, 0x24, 0x08, 0x57, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0xC8, 0xAE, 0x12, 0x04]),
    (BANK_ADD, [0x48, 0x89, 0x5C, 0x24, 0x08, 0x48, 0x89, 0x74, 0x24, 0x10, 0x57, 0x48, 0x83, 0xEC, 0x20, 0x80]),
    (RACER_ENTER, [0x48, 0x89, 0x5C, 0x24, 0x18, 0x48, 0x89, 0x6C, 0x24, 0x20, 0x56, 0x48, 0x83, 0xEC, 0x30, 0x80]),
    (RACER_EXIT, [0x48, 0x89, 0x5C, 0x24, 0x18, 0x48, 0x89, 0x74, 0x24, 0x20, 0x41, 0x56, 0x48, 0x83, 0xEC, 0x30]),
    (UNLOCK_CARD, [0x48, 0x89, 0x5C, 0x24, 0x08, 0x57, 0x48, 0x81, 0xEC, 0xA0, 0x00, 0x00, 0x00, 0x80, 0x3D, 0xC1]),
    (ATTRACT_VIDEO, [0x40, 0x55, 0x41, 0x56, 0x48, 0x8B, 0xEC, 0x48, 0x83, 0xEC, 0x28, 0x80, 0x3D, 0x07, 0xBA, 0x10]),
    (SKIN_SCANNED, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0x51, 0x98, 0x3B, 0x04, 0x00, 0x48, 0x8B, 0xD9]),
    (UNLOCKED_CUPS, [0x48, 0x83, 0xEC, 0x28, 0x80, 0x3D, 0xC1, 0x4C, 0x3C, 0x04, 0x00, 0x75, 0x2B, 0x48, 0x8D, 0x0D]),
    (ALL_CUPS, [0x48, 0x89, 0x5C, 0x24, 0x08, 0x57, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0x51, 0x2A, 0x1A, 0x04]),
    (CUPS_DATA, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0x68, 0xB3, 0x12, 0x04, 0x00, 0x75, 0x37, 0x48]),
    (MAP_DATA, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0xBE, 0xAF, 0x16, 0x04, 0x00, 0x75, 0x37, 0x48]),
    (LOAD_MAP, [0x48, 0x89, 0x74, 0x24, 0x20, 0x41, 0x54, 0x41, 0x56, 0x41, 0x57, 0x48, 0x83, 0xEC, 0x20, 0x80]),
    (MAP_WITH_ID, [0x48, 0x89, 0x5C, 0x24, 0x08, 0x48, 0x89, 0x74, 0x24, 0x10, 0x57, 0x48, 0x83, 0xEC, 0x20, 0x80]),
    (RACER_COLLECTION, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0x97, 0xB0, 0x12, 0x04, 0x00, 0x75, 0x37, 0x48]),
    (CREDITS, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x80, 0x3D, 0x57, 0x3F, 0x11, 0x04, 0x00, 0x75, 0x1F, 0x48]),
    (TAKE_PICTURE, [0x48, 0x83, 0xEC, 0x28, 0x80, 0x3D, 0xA5, 0x32, 0x11, 0x04, 0x00, 0x75, 0x13, 0x48, 0x8D, 0x0D]),
    (MATRIX_WAIT, [0x40, 0x53, 0x48, 0x83, 0xEC, 0x50, 0x48, 0x8B, 0xD9, 0x33, 0xD2, 0xB9, 0x30, 0x75, 0x00, 0x00]),
    (MATRIX_UPDATE, [0x4C, 0x8B, 0xDC, 0x53, 0x48, 0x83, 0xEC, 0x50, 0x48, 0x8B, 0xD9, 0x48, 0x8B, 0x41, 0x48, 0x49]),
    (GET_BUTTON, [0x48, 0x89, 0x5C, 0x24, 0x08, 0x57, 0x48, 0x83, 0xEC, 0x30, 0x80, 0x3D, 0x38, 0x75, 0x55, 0x02]),
    (GET_DOWN, [0x48, 0x89, 0x5C, 0x24, 0x08, 0x57, 0x48, 0x83, 0xEC, 0x30, 0x80, 0x3D, 0x8A, 0x95, 0x55, 0x02]),
    (GET_AXIS, [0x48, 0x89, 0x5C, 0x24, 0x08, 0x57, 0x48, 0x83, 0xEC, 0x30, 0x80, 0x3D, 0x22, 0xA3, 0x55, 0x02]),
];

/// `NFSInputManager.Button`'s flags (the action names' values).
const DASH: u32 = 2;
const HANDBRAKE: u32 = 4;
const SELECT: u32 = 8;
const START: u32 = 16;
const BRAKE: u32 = 128;
const TAKEDOWN: u32 = 8192;

/// `ControllersManager`'s device switches (`pneumaticMotionEnabled` ... `CardDispenserEnabled`:
/// six `bool`s from offset 0x40), the steering board's among them.
const DEVICES: usize = 0x40;
const DEVICE_COUNT: usize = 6;
/// `steeringEnabled`, the second one.
const STEERING: usize = 1;

/// `InitializationFlowState.<WaitSeat>d__6`'s state (0x10) and `isMotion` (0x28).
const WAIT_SEAT_STATE: usize = 0x10;
const WAIT_SEAT_MOTION: usize = 0x28;

/// The `CoinInput` object, while it exists.
static COIN: AtomicUsize = AtomicUsize::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);

/// One frame's inputs: the buttons held now and in the previous frame, the axes (steering
/// -1..1 positive right, gas, brake 0..1), and the frame's number.
struct Frame {
    number: i32,
    buttons: u32,
    previous: u32,
    coin: bool,
    axes: [f32; 3],
}

static FRAME_STATE: Mutex<Frame> = Mutex::new(Frame { number: -1, buttons: 0, previous: 0, coin: false, axes: [0.0; 3] });
static GAME: AtomicUsize = AtomicUsize::new(0);

fn at<T>(rva: usize) -> *mut T {
    (GAME.load(Ordering::Relaxed) + rva) as *mut T
}

/// A .NET string (`System.String`: length at 16, UTF-16 from 20) equal to `name`.
fn name_is(string: P, name: &str) -> bool {
    if string.is_null() {
        return false;
    }
    let s = string as *const u8;
    let len = unsafe { (s.add(16) as *const i32).read_unaligned() };
    if len != name.encode_utf16().count() as i32 {
        return false;
    }
    name.encode_utf16().enumerate().all(|(i, c)| unsafe { (s.add(20 + 2 * i) as *const u16).read_unaligned() } == c)
}

/// The button flag of a Rewired action name (0: none of ours).
fn action(name: P) -> u32 {
    [("Dash", DASH), ("Handbrake", HANDBRAKE), ("Select", SELECT), ("Start", START), ("Brake", BRAKE), ("Takedown", TAKEDOWN)]
        .iter()
        .find(|(n, _)| name_is(name, n))
        .map_or(0, |(_, flag)| *flag)
}

/// The inputs once per game frame (the first call of a frame polls: edges are stable all
/// through it).
fn poll() -> std::sync::MutexGuard<'static, Frame> {
    let mut f = FRAME_STATE.lock().unwrap();
    let now = unsafe { std::mem::transmute::<*mut u8, unsafe extern "C" fn(P) -> i32>(at(FRAME))(std::ptr::null_mut()) };
    if now == f.number {
        return f;
    }
    f.number = now;
    f.previous = f.buttons;
    let stick = wal_payload_common::input(0);
    let pedal = |a: Axis| (f32::from(stick.axis(a).max(0)) / 32767.0).clamp(0.0, 1.0);
    let steering = (f32::from(stick.axis(Axis::LeftX)) / 32767.0).clamp(-1.0, 1.0);
    let gas = if held(0, Native::Gas) { 1.0 } else { pedal(Axis::Accel) };
    let brake = if held(0, Native::Brake) { 1.0 } else { pedal(Axis::Brake) };
    f.axes = [steering, gas, brake];
    let mut buttons = 0;
    // the start button also confirms and dashes (the cabinet's menus take any of them)
    if held(0, Native::Start) {
        buttons |= START | SELECT | DASH;
    }
    // the one power-up button: dash (items, nitro) and takedown
    if held(0, Native::Nitro) {
        buttons |= DASH | SELECT | TAKEDOWN;
    }
    if held(0, Native::Select) {
        buttons |= SELECT;
    }
    // the game has no drift input (the car's handbrake input is always 0, a drift comes from its
    // angle): the drift button brakes while steering, which is what starts one
    if held(0, Native::Drift) {
        buttons |= HANDBRAKE | BRAKE;
    }
    if held(0, Native::Takedown) {
        buttons |= TAKEDOWN;
    }
    if brake > 0.2 {
        buttons |= BRAKE;
    }
    // the card binder open: player 1's inputs are its own
    if speedstorm_binder::blocking() {
        buttons = 0;
        f.axes = [0.0; 3];
    }
    if buttons != f.buttons {
        log!("speedstorm: buttons {buttons:#06x}");
    }
    f.buttons = buttons;
    f.coin = (0..wal_protocol::MAX_PLAYERS).any(|p| held(p, Native::Coin));
    f
}

// The game's methods replaced

/// `Player.GetButton(string)`, after the game's own answer (Rewired reads the controllers
/// itself: kept, as the dump's adaptation did): the original's or ours.
extern "C" fn get_button(_this: P, name: P, _method: P, original: i64) -> i64 {
    i64::from(original & 0xFF != 0 || poll().buttons & action(name) != 0)
}

/// `Player.GetButtonDown(string)`: likewise.
extern "C" fn get_down(_this: P, name: P, _method: P, original: i64) -> i64 {
    let f = poll();
    i64::from(original & 0xFF != 0 || (f.buttons & !f.previous) & action(name) != 0)
}

extern "C" fn get_axis(_this: P, name: P, _method: P) -> f32 {
    let f = poll();
    if name_is(name, "Steering") {
        f.axes[0]
    } else if name_is(name, "Gas") {
        f.axes[1]
    } else if name_is(name, "Brake") {
        f.axes[2]
    } else {
        0.0
    }
}

extern "C" fn nothing(_this: P, _method: P) {}

extern "C" fn no_error(_this: P, _method: P) -> bool {
    false
}

extern "C" fn ready(_method: P) -> bool {
    true
}

/// `ControllersManager.Awake`'s prefix: every device switched off, but the steering board
/// when it is emulated.
extern "C" fn controllers_awake(this: usize, _frame: usize) -> i64 {
    let steering = steering::enabled();
    unsafe {
        std::ptr::write_bytes((this + DEVICES) as *mut u8, 0, DEVICE_COUNT);
        *((this + DEVICES + STEERING) as *mut u8) = u8::from(steering);
    }
    log!("speedstorm: PC mode, the cabinet's devices off{}", if steering { ", the steering board emulated" } else { "" });
    RUN_ORIGINAL
}

/// `<WaitSeat>d__6.MoveNext`'s prefix: resumed past its wait, on a cabinet without seat.
extern "C" fn wait_seat(this: usize, _frame: usize) -> i64 {
    unsafe {
        ((this + WAIT_SEAT_STATE) as *mut i32).write_unaligned(1);
        ((this + WAIT_SEAT_MOTION) as *mut u8).write_unaligned(0);
    }
    RUN_ORIGINAL
}

extern "C" fn coin_start(this: usize, _frame: usize) -> i64 {
    COIN.store(this, Ordering::Relaxed);
    RUN_ORIGINAL
}

/// `TemplateCreditBank.Start()`: its instance kept.
extern "C" fn bank_start(this: usize, _frame: usize) -> i64 {
    BANK.store(this, Ordering::Relaxed);
    RUN_ORIGINAL
}

static BANK: AtomicUsize = AtomicUsize::new(0);

/// The racer selection state while it is the game's state (the scanned cards go to it).
static RACER_STATE: AtomicUsize = AtomicUsize::new(0);
/// When the last card was scanned, so a scan during the previous one is ignored.
static CARD_LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
/// A scan's length: `UnlockRacerCard` waits a second, then the game moves to the racer and its
/// suit selector and plays their animations; a card scanned meanwhile cancels the first one's.
const CARD_COOLDOWN: std::time::Duration = std::time::Duration::from_millis(3000);

extern "C" fn racer_enter(this: usize, _frame: usize) -> i64 {
    RACER_STATE.store(this, Ordering::Relaxed);
    RUN_ORIGINAL
}

extern "C" fn racer_exit(this: usize, _frame: usize) -> i64 {
    let _ = RACER_STATE.compare_exchange(this, 0, Ordering::Relaxed, Ordering::Relaxed);
    RUN_ORIGINAL
}

fn read<T: Copy>(address: usize) -> T {
    unsafe { (address as *const T).read_unaligned() }
}

/// A .NET string's text (null: none).
fn net_string(string: usize) -> Option<String> {
    if string == 0 {
        return None;
    }
    let len = read::<i32>(string + 16).clamp(0, 256) as usize;
    let units: Vec<u16> = (0..len).map(|k| read::<u16>(string + 20 + 2 * k)).collect();
    Some(String::from_utf16_lossy(&units))
}

/// The non-null elements of a managed array of objects.
fn array_items(array: usize) -> Vec<usize> {
    if array == 0 {
        return Vec::new();
    }
    let len = read::<usize>(array + 0x18).min(4096);
    (0..len).map(|k| read::<usize>(array + 0x20 + 8 * k)).filter(|&p| p != 0).collect()
}

/// The suits scanned already (`RacerSelectionFlowState.s_RacerSkinScanned`, a `List<RacerSkin>`:
/// its items at 0x10, its size at 0x18).
fn scanned_skins() -> Vec<usize> {
    let Some(i) = wal_payload_common::il2cpp::il2cpp() else { return Vec::new() };
    let class = i.class(i.image("Assembly-CSharp"), "", "RacerSelectionFlowState");
    let Some(list) = i.get_static::<usize>(class, "s_RacerSkinScanned").filter(|&l| l != 0) else { return Vec::new() };
    let size = read::<i32>(list + 0x18).clamp(0, 4096) as usize;
    let mut items = array_items(read::<usize>(list + 0x10));
    items.truncate(size);
    items
}

/// The cards (the binder's, in the game's order): every racer's suits that a card unlocks, or
/// only those of `WAL_SPEEDSTORM_CARD` (suit ids, comma separated). A card is a suit's id (the
/// QR code's `pid`); its racer, rarity and stars are the game's (`RacerData`, `RacerSkin`).
fn cards() -> Vec<speedstorm_binder::Card> {
    let only: Option<Vec<String>> = std::env::var("WAL_SPEEDSTORM_CARD")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(|list| list.split(',').map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect());
    let collection = unsafe { std::mem::transmute::<*mut u8, unsafe extern "C" fn(P) -> usize>(at(RACER_COLLECTION))(std::ptr::null_mut()) };
    if collection == 0 {
        return Vec::new();
    }
    let scanned = scanned_skins();
    let mut cards: Vec<speedstorm_binder::Card> = Vec::new();
    for racer in array_items(read::<usize>(collection + 0x18)) {
        let racer_id = net_string(read::<usize>(racer + 0x18)).unwrap_or_default();
        // the Chinese and the American skins (RacerData: skinsCH 0x20, skinsUSA 0x28)
        for skins in [0x20, 0x28] {
            for skin in array_items(read::<usize>(racer + skins)) {
                // the other region's skins have number ids ("not found"), the default ones are the
                // player's already (RacerSkin: isUnlockedByDefault 0x3C)
                if read::<u8>(skin + 0x3C) != 0 {
                    continue;
                }
                let Some(id) = net_string(read::<usize>(skin + 0x18)) else { continue };
                if id.is_empty() || id.bytes().all(|b| b.is_ascii_digit()) || cards.iter().any(|c| c.id == id) {
                    continue;
                }
                if only.as_ref().is_some_and(|only| !only.contains(&id)) {
                    continue;
                }
                cards.push(speedstorm_binder::Card {
                    id,
                    racer: speedstorm_binder::racer_name(&racer_id),
                    // RacerSkin: cardType 0x30, star 0x38
                    rarity: read::<i32>(skin + 0x30).clamp(0, 255) as u8,
                    stars: read::<i32>(skin + 0x38).clamp(0, 255) as u8,
                    scanned: scanned.contains(&skin),
                });
            }
        }
    }
    cards
}

/// Scans a card: the game's own `UnlockRacerCard`, as its QR reader's callback does (the game
/// then shows the racer and its suit selector on that suit).
fn scan_card(id: &str) {
    let state = RACER_STATE.load(Ordering::Relaxed);
    if state == 0 {
        log!("speedstorm: card: not on the racer selection screen");
        return;
    }
    {
        let mut last = CARD_LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < CARD_COOLDOWN) {
            log!("speedstorm: card: ignored (the previous scan is still running)");
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    let Some(i) = wal_payload_common::il2cpp::il2cpp() else { return };
    log!("speedstorm: card {id}");
    let text = i.string(id);
    unsafe { std::mem::transmute::<*mut u8, unsafe extern "C" fn(usize, P, P) -> P>(at(UNLOCK_CARD))(state, text, std::ptr::null_mut()) };
}

extern "C" fn coin_destroy(this: usize, _frame: usize) -> i64 {
    let _ = COIN.compare_exchange(this, 0, Ordering::Relaxed, Ordering::Relaxed);
    RUN_ORIGINAL
}

/// `NFSInputManager.Update`'s prefix, once a frame: a coin on each press of the coin button.
/// `LoadMap`: whether the map is a race's (its selector category's first flag).
extern "C" fn load_map(this: usize, id: P, _loaded: usize, _flag: usize, _frame: usize) -> i64 {
    let map = unsafe { std::mem::transmute::<*mut u8, unsafe extern "C" fn(usize, P, P) -> usize>(at(MAP_WITH_ID))(this, id, std::ptr::null_mut()) };
    let race = map != 0 && read::<i32>(map + 0x8C) & 1 != 0;
    speedstorm_wide::map_loading(&net_string(id as usize).unwrap_or_default(), race);
    RUN_ORIGINAL
}

extern "C" fn nfs_update(_this: usize, _frame: usize) -> i64 {
    speedstorm_wide::frame();
    let f = poll();
    let coin = COIN.load(Ordering::Relaxed);
    // the steering board emulated: it counts the coins (its coin event)
    let pressed = f.coin && !COIN_HELD.swap(true, Ordering::Relaxed) && !steering::enabled();
    if !f.coin {
        COIN_HELD.store(false, Ordering::Relaxed);
    }
    drop(f);
    let bank = BANK.load(Ordering::Relaxed);
    if pressed && bank != 0 {
        // the coin straight into the credit bank (its coin feeder 0): the game's own coin input
        // reaches it through the cabinet's payment board, off in this mode
        unsafe { std::mem::transmute::<*mut u8, unsafe extern "C" fn(usize, i32, i32, P)>(at(BANK_ADD))(bank, 0, 1, std::ptr::null_mut()) };
        log!("speedstorm: coin -> credit");
    } else if pressed && coin != 0 {
        unsafe { std::mem::transmute::<*mut u8, unsafe extern "C" fn(usize, i32, i32, P)>(at(COIN_TRIGGER))(coin, 0, 1, std::ptr::null_mut()) };
        log!("speedstorm: coin (no credit bank yet)");
    }
    // the card binder: the card button opens it, the card chosen is scanned
    let stick = wal_payload_common::input(0);
    let ready = RACER_STATE.load(Ordering::Relaxed) != 0;
    if let Some(id) = speedstorm_binder::step(&stick, held(0, Native::Card), ready, cards, std::time::Instant::now()) {
        scan_card(&id);
    }
    RUN_ORIGINAL
}

static COIN_HELD: AtomicBool = AtomicBool::new(false);

/// Replaces the method at `rva` by `target` (the whole method).
fn replace(i: &wal_payload_common::il2cpp::Il2Cpp, rva: usize, target: usize) -> bool {
    i.replace(at::<u8>(rva) as usize, target)
}

/// Free play (`WAL_FREEPLAY`, the common option; the system's own `WAL_ADRENALINE_FREEPLAY` wins).
static FREE_PLAY: AtomicBool = AtomicBool::new(true);

/// `OperatorUtil.get_FreeMode()`: games without coins (on), or each game costs its credits (off:
/// the coin button inserts them).
extern "C" fn free_mode(_method: P) -> bool {
    FREE_PLAY.load(Ordering::Relaxed)
}

/// `OperatorUtil.get_CreditsPerSession()`, after the game's own: 0 with free play, else the
/// operator's price, 1 at least (the setting's default is 0: free, whatever `FreeMode` says).
extern "C" fn credits(_method: P, original: i64) -> i64 {
    if FREE_PLAY.load(Ordering::Relaxed) { 0 } else { i64::from((original as i32).max(1)) }
}

/// `IsRacerSkinScanned` with `WAL_SPEEDSTORM_UNLOCK_ALL`: every suit counts as scanned, so all
/// are selectable (the cards still scan: the game's own `UnlockRacerCard`).
extern "C" fn skin_scanned(_skin: P, _method: P) -> bool {
    true
}

/// `GetUnlockedCups` with `WAL_SPEEDSTORM_UNLOCK_ALL`: every cup, the unlockable ones included
/// (this build has none).
extern "C" fn unlocked_cups(_this: P, _method: P) -> usize {
    let data = unsafe { std::mem::transmute::<*mut u8, unsafe extern "C" fn(P) -> usize>(at(CUPS_DATA))(std::ptr::null_mut()) };
    if data == 0 {
        return 0;
    }
    unlock_tracks(data);
    unsafe { std::mem::transmute::<*mut u8, unsafe extern "C" fn(usize, P) -> usize>(at(ALL_CUPS))(data, std::ptr::null_mut()) }
}

/// A cup is its first track, then two drawn from `CupsData.mapPool`, each of another universe.
/// The pool has nine tracks: six more are in the build, never drawn (Toy Story's and Lilo &
/// Stitch's). They join it.
fn unlock_tracks(cups_data: usize) {
    const POOL: usize = 0x28;
    let Some(i) = wal_payload_common::il2cpp::il2cpp() else { return };
    let maps = unsafe { std::mem::transmute::<*mut u8, unsafe extern "C" fn(P) -> usize>(at(MAP_DATA))(std::ptr::null_mut()) };
    if maps == 0 {
        return;
    }
    let list = read::<usize>(maps + 0x18);
    let mut pool = array_items(read::<usize>(cups_data + POOL));
    let known: Vec<String> = pool.iter().filter_map(|&id| net_string(id)).collect();
    if list == 0 || known.is_empty() {
        return;
    }
    // MapInfo: its id, its selector category (a flag: the races'), in the build
    let mut added = Vec::new();
    for map in array_items(read::<usize>(list + 0x10)) {
        let id = read::<usize>(map + 0x30);
        if read::<i32>(map + 0x8C) & 1 == 0 || read::<u8>(map + 0x90) == 0 {
            continue;
        }
        if let Some(name) = net_string(id).filter(|n| !known.contains(n) && !added.contains(n)) {
            pool.push(id);
            added.push(name);
        }
    }
    if added.is_empty() {
        return;
    }
    let array = i.array(i.class(i.image("mscorlib"), "System", "String"), pool.len());
    if array.is_null() {
        return;
    }
    unsafe {
        for (k, id) in pool.iter().enumerate() {
            i.set_reference(array, (array as usize + 0x20 + 8 * k) as *mut P, *id as P);
        }
        i.set_reference(cups_data as P, (cups_data + POOL) as *mut P, array);
    }
    log!("speedstorm: tracks added to the cups' draw: {}", added.join(", "));
}

/// The attract's stand-in videos (the dump's cup previews), the next one's index.
static ATTRACT_VIDEOS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static ATTRACT_NEXT: AtomicUsize = AtomicUsize::new(0);

/// The game's `StreamingAssets` folder: `<exe>_Data\StreamingAssets` next to the executable.
fn streaming_assets() -> Option<std::path::PathBuf> {
    let mut buf = [0u16; 1024];
    let n = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let exe = std::path::PathBuf::from(String::from_utf16_lossy(&buf[..n]));
    Some(exe.parent()?.join(format!("{}_Data", exe.file_stem()?.to_string_lossy())).join("StreamingAssets"))
}

/// The attract's stand-ins when the dump lacks its video (`Video\SS_Attract_Title_No_Txt.mp4`,
/// absent from the dumps: Media Foundation gets an empty file, the window's VideoPlayer never
/// prepares, the attract stays on a still screen): the cup previews (`Video\Cups\*.webm`, the
/// dumps' only gameplay videos; the attract teasers and title videos are one placeholder clip).
/// Empty: the game's own video (present, or no stand-in).
fn attract_videos() -> Vec<String> {
    let Some(assets) = streaming_assets() else { return Vec::new() };
    if assets.join("Video").join("SS_Attract_Title_No_Txt.mp4").is_file() {
        return Vec::new();
    }
    let mut videos: Vec<String> = std::fs::read_dir(assets.join("Video").join("Cups"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("webm")))
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    videos.sort();
    videos
}

/// `AttractModeWindow.GetRightVideo()` without the dump's video: the next cup preview (WebM:
/// Unity's own decoder), one per attract.
extern "C" fn attract_video(_this: P, _method: P) -> P {
    let videos = ATTRACT_VIDEOS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(i) = wal_payload_common::il2cpp::il2cpp() else { return std::ptr::null_mut() };
    let video = &videos[ATTRACT_NEXT.fetch_add(1, Ordering::Relaxed) % videos.len()];
    log!("speedstorm: attract video {video}");
    i.string(video)
}

/// `OperatorUtil.get_TakePicture()`: no webcam picture before a race (the boxes have no camera).
extern "C" fn take_picture(_method: P) -> bool {
    false
}

/// Waits for the game's `GameAssembly.dll` (a thread of the payload's start: the game's own code
/// has not run yet, and IL2CPP's API is not used, it may not be initialised), then installs
/// the hooks. Nothing for another game or another build of this one.
pub fn start() {
    let _ = std::thread::Builder::new().name("speedstorm".into()).spawn(|| {
        // 30 s at most: the other Adrenaline games never load it
        for _ in 0..3000 {
            let module = unsafe { GetModuleHandleW(windows_sys::w!("GameAssembly.dll")) } as usize;
            if module != 0 {
                install(module);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    });
}

fn install(module: usize) {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    GAME.store(module, Ordering::Relaxed);
    // PE header: e_lfanew, then TimeDateStamp (+8) and SizeOfImage (+80) of the NT headers
    let nt = module + unsafe { ((module + 0x3C) as *const u32).read_unaligned() } as usize;
    let stamp = unsafe { ((nt + 8) as *const u32).read_unaligned() };
    let size = unsafe { ((nt + 24 + 56) as *const u32).read_unaligned() };
    if stamp != BUILD_TIMESTAMP || size != BUILD_IMAGE_SIZE {
        return;
    }
    let Some(i) = wal_payload_common::il2cpp::il2cpp() else { return };
    for (rva, expected) in SIGNATURES {
        let code = unsafe { std::slice::from_raw_parts(at::<u8>(*rva), 16) };
        if code != expected {
            log!("speedstorm: method at {rva:#x} differs: nothing changed");
            return;
        }
    }
    let hook = |rva: usize, prefix: usize| hook_at(at(rva), prefix, 0, 1, 0);
    // the free play option: the game's own operator setting is kept when no option is set
    let free = wal_payload_common::free_play("WAL_ADRENALINE_FREEPLAY");
    if let Some(on) = free {
        FREE_PLAY.store(on, Ordering::Relaxed);
        log!("speedstorm: free play {}", if on { "on" } else { "off (coins)" });
    }
    // unlock all suits, cups and tracks (off: the cards unlock them, as on the cabinet)
    let unlock_all = std::env::var("WAL_SPEEDSTORM_UNLOCK_ALL").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if unlock_all {
        log!("speedstorm: all suits, cups and tracks unlocked");
    }
    // the attract's video: the cup previews when the dump lacks it
    let videos = attract_videos();
    let stand_in = !videos.is_empty();
    if stand_in {
        log!("speedstorm: attract video missing: {} cup previews instead", videos.len());
        *ATTRACT_VIDEOS.lock().unwrap_or_else(|e| e.into_inner()) = videos;
    }
    let named = |name: &str, done: bool| {
        if !done {
            log!("speedstorm: {name} not hooked");
        }
        done
    };
    let ok = [
        hook(CONTROLLERS_AWAKE, controllers_awake as *const () as usize),
        hook(WAIT_SEAT, wait_seat as *const () as usize),
        hook(COIN_START, coin_start as *const () as usize),
        hook(BANK_START, bank_start as *const () as usize),
        hook(RACER_ENTER, racer_enter as *const () as usize),
        hook(RACER_EXIT, racer_exit as *const () as usize),
        hook(COIN_DESTROY, coin_destroy as *const () as usize),
        hook(NFS_UPDATE, nfs_update as *const () as usize),
        replace(i, FORCE_FOCUS, nothing as *const () as usize),
        replace(i, COIN_KEY, nothing as *const () as usize),
        replace(i, MATRIX_WAIT, nothing as *const () as usize),
        replace(i, MATRIX_UPDATE, nothing as *const () as usize),
        replace(i, DEVICE_ERROR, no_error as *const () as usize),
        replace(i, BOARD_ERROR, no_error as *const () as usize),
        // the steering board emulated: the game's own answers
        steering::enabled() || replace(i, STEERING_ERROR, no_error as *const () as usize),
        steering::enabled() || replace(i, STEERING_READY, ready as *const () as usize),
        replace(i, TAKE_PICTURE, take_picture as *const () as usize),
        !stand_in || named("GetRightVideo", replace(i, ATTRACT_VIDEO, attract_video as *const () as usize)),
        !unlock_all || named("IsRacerSkinScanned", replace(i, SKIN_SCANNED, skin_scanned as *const () as usize)),
        named("LoadMap", hook_at(at(LOAD_MAP), load_map as *const () as usize, 0, 4, 0)),
        !unlock_all || named("GetUnlockedCups", replace(i, UNLOCKED_CUPS, unlocked_cups as *const () as usize)),
        free.is_none() || replace(i, FREE_MODE, free_mode as *const () as usize),
        free.is_none() || named("CreditsPerSession", hook_at(at(CREDITS), 0, credits as *const () as usize, 1, 0)),
        named("GetButton", hook_at(at(GET_BUTTON), 0, get_button as *const () as usize, 3, 0)),
        named("GetButtonDown", hook_at(at(GET_DOWN), 0, get_down as *const () as usize, 3, 0)),
        replace(i, GET_AXIS, get_axis as *const () as usize),
    ];
    log!("speedstorm: {} of {} methods replaced", ok.iter().filter(|&&r| r).count(), ok.len());
    speedstorm_wide::start();
    speedstorm_binder::init();
}
