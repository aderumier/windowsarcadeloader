//! Drone Racing Genesis (SEGA Amusements, 2022, Unity IL2CPP, 64-bit): the cabinet's control
//! board, its shell (`shell_mib.rs`, protocol `DRN`) and the shell's security check.
//! `WAL_EUROPAR_BOARD=drone`.
//!
//! * **Control board.** `IOManager.init` takes the first joystick of `Input.GetJoystickNames()`
//!   and picks its buttons by its name: an Xbox, PlayStation or "4Axes 12Key GamePad" pad, or
//!   the cabinet's board, a joystick without a name (`segaJoystick`: `Button8` start / decide /
//!   boost, `Button9` view / shot, `Button6` roll, `Button2` SERVICE; the InputManager's
//!   `ButtonN` being `joystick button N-1`). `IOManager.update` reads it with `Input.GetButton`,
//!   the stick with `Input.GetAxis`, crossed (`"Vertical"` is its X, +1 left; `"Horizontal"` its
//!   Y, +1 pushed forward: up in menus, a dive in races) and the throttle lever with `"ZAxis"`
//!   (+1 released, -1 full), each through `ShellData.ini`'s calibration (`[Joystick]`,
//!   `[Throttle]`, 0..4095 as -1..1: the profile's covers the whole range). It also reads the
//!   keyboard (`Input.GetKey`: Z X V B S Space Tab, debug keys). UnityPlayer registers Unity's
//!   input functions with IL2CPP's `il2cpp_add_internal_call` (found with `GetProcAddress`):
//!   the payload's take their place. They show one joystick without a name, its buttons and axes
//!   from player 1's virtual stick, no keyboard or mouse.
//! * **Test mode.** The cabinet's TEST and coins are the shell's (its operator menu):
//!   `IOManager.update` never sets the TEST bit, and `RootScene` clears its `_enableTestSW` once
//!   the shell is connected. `IOManager.getRawInputPadOn` is replaced: TEST added for one frame
//!   per press, `_enableTestSW` set again while TEST is held; the game's own test mode opens
//!   (from attract, not during its video). In it the stick moves, the trigger enters, TEST goes
//!   back.
//! * **Shell.** `sega.CommandShell` connects to 127.0.0.1:18888 (`shell_mib.rs`, `DRN`): coins
//!   and credits (free play: `ShellData.ini`'s `[Credit] Freeplay`, written before the game
//!   reads it), the cabinet's configuration, the security challenges.
//! * **Security.** The shell's answers are checked by
//!   `Sega.Sequrity.SecurityChallengeSuccessful` (a keyed scramble): it accepts any answer
//!   (IL2CPP's method replaced, once the game runs: the first joystick list asked).

use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};

use wal_payload_common::{iat, il2cpp, log};
use wal_protocol::{Axis, button};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

type P = *mut c_void;

static UNITY_GET_PROC_ADDRESS: AtomicUsize = AtomicUsize::new(0);
static ADD_INTERNAL_CALL: AtomicUsize = AtomicUsize::new(0);

const SHELL_DATA: &str = "C:/Sega/ShellData/ShellData.ini";

/// The board's buttons (`Input.GetButton` names) and the virtual buttons pressing them.
const BUTTONS: [(&str, u32); 4] = [
    ("Button2", button::SERVICE),
    // a big button: start, decide in menus, boost in races
    ("Button8", button::START | button::B1),
    ("Button9", button::B2),
    ("Button6", button::B3),
];

/// The shell's cabinet configuration (`SHELL_MSG_SET_SKU`): cabinet type 0, view 0 (the races'
/// first view is the test menu's GAME SETTING > INITIAL PERSPECTIVE: the view sent changes
/// nothing).
pub(crate) fn sku() -> Vec<u8> {
    vec![0, 0]
}

/// The text of an IL2CPP string (its length after the object header, then UTF-16).
fn managed_string(s: P) -> String {
    if s.is_null() {
        return String::new();
    }
    let header = 2 * size_of::<usize>();
    let len = unsafe { *(s.cast::<u8>().add(header) as *const i32) }.max(0) as usize;
    let chars = unsafe { std::slice::from_raw_parts(s.cast::<u8>().add(header + 4) as *const u16, len) };
    String::from_utf16_lossy(chars)
}

fn board() -> wal_protocol::StickState {
    wal_payload_common::input(0)
}

/// `bool Input.GetButton(string)`
unsafe extern "C" fn get_button(name: P) -> u8 {
    let name = managed_string(name);
    let buttons = board().buttons;
    if buttons & button::TEST != 0 {
        enable_test_switch();
    }
    BUTTONS.iter().any(|&(n, b)| n == name && buttons & b != 0) as u8
}

/// `RootScene._enableTestSW` set again (TEST held): set from `IOManager.update`'s buttons,
/// before `RootScene` checks it and asks for the pressed buttons.
fn enable_test_switch() {
    let Some(i) = il2cpp::il2cpp() else { return };
    let root = ROOT_SCENE.load(Ordering::Relaxed) as P;
    let offset = ENABLE_TEST_SW.load(Ordering::Relaxed);
    if let Some(scene) = i.get_static::<usize>(root, "_thisGameObject").filter(|&s| s != 0 && offset != 0) {
        unsafe { *((scene + offset) as *mut u8) = 1 };
    }
}

/// The `IOManager` and `RootScene` classes (IL2CPP classes live as long as the game).
static IO_MANAGER: AtomicUsize = AtomicUsize::new(0);
static ROOT_SCENE: AtomicUsize = AtomicUsize::new(0);
static ENABLE_TEST_SW: AtomicUsize = AtomicUsize::new(0);

/// The `IOManager.Pad.TestSW` bit.
const TEST_SW: u32 = 1 << 8;

/// `uint IOManager.getRawInputPadOn()` (replaced): the board's newly pressed buttons
/// (`raw_pad_old`'s `buttons_on`), TEST added in the frame it is pressed. The cabinet's TEST is
/// the shell's (its operator menu): `IOManager.update` never sets it; the game's own test mode
/// (`TestModeScene`) opens on this bit with `RootScene._enableTestSW` set again.
extern "C" fn raw_input_pad_on(_method: P) -> u32 {
    let Some(i) = il2cpp::il2cpp() else { return 0 };
    let io = IO_MANAGER.load(Ordering::Relaxed) as P;
    // PadValue: buttons_now, buttons_on, buttons_off, 4 floats
    let on = i.get_static::<[u32; 7]>(io, "raw_pad_old").map_or(0, |pad| pad[1]);
    // a press is seen during one frame (the test menu enters an item per frame it sees TEST)
    let held = board().buttons & button::TEST != 0;
    let frame = frame_count();
    if held && !TEST_HELD.swap(true, Ordering::Relaxed) {
        TEST_FRAME.store(frame, Ordering::Relaxed);
    } else if !held {
        TEST_HELD.store(false, Ordering::Relaxed);
    }
    if !held || TEST_FRAME.load(Ordering::Relaxed) != frame {
        return on;
    }
    on | TEST_SW
}

static TEST_HELD: AtomicBool = AtomicBool::new(false);
static TEST_FRAME: AtomicI64 = AtomicI64::new(-1);
static FRAME_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Unity's `Time.frameCount` (0 if unknown: a press is then seen until released).
fn frame_count() -> i64 {
    let f = FRAME_COUNT.load(Ordering::Relaxed);
    if f == 0 {
        return 0;
    }
    let get: extern "C" fn() -> i32 = unsafe { std::mem::transmute(f) };
    get() as i64
}

/// `float Input.GetAxis(string)`, `GetAxisRaw`: the stick (-1..1) and the throttle lever.
unsafe extern "C" fn get_axis(name: P) -> f32 {
    let stick = board();
    let centred = |v: i16| (v as f32 / 32767.0).clamp(-1.0, 1.0);
    match managed_string(name).as_str() {
        // the board's axes are crossed: "Vertical" is the stick's X (+1 left), "Horizontal" its
        // Y (+1 pushed forward: up in menus, a dive in races)
        "Horizontal" => -centred(stick.axis(Axis::LeftY)),
        "Vertical" => -centred(stick.axis(Axis::LeftX)),
        // the lever is turned over too: +1 released, -1 full
        "ZAxis" => 1.0 - 2.0 * (stick.axis(Axis::Accel).max(0) as f32 / 32767.0),
        _ => 0.0,
    }
}

/// The keyboard's keys and the mouse's buttons (`GetKey*`, `GetMouseButton*`), the buttons'
/// edges (`GetButtonDown` / `Up`: the UI's, not the board's): nothing pressed.
unsafe extern "C" fn nothing_pressed(_key: usize) -> u8 {
    0
}

/// `string[] Input.GetJoystickNames()`: the board, a joystick without a name.
unsafe extern "C" fn get_joystick_names() -> P {
    let Some(i) = il2cpp::il2cpp() else { return std::ptr::null_mut() };
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(security);
    let string = i.class(i.image("mscorlib"), "System", "String");
    let names = i.array(string, 1);
    if !names.is_null() {
        unsafe { *(names.cast::<u8>().add(il2cpp::ARRAY_DATA) as *mut P) = i.string("") };
    }
    names
}

/// `Sega.Sequrity.SecurityChallengeSuccessful(byte[])`: true.
extern "C" fn challenge_successful(_answer: P, _method: P) -> u8 {
    1
}

fn security() {
    let Some(i) = il2cpp::il2cpp() else { return };
    let class = i.class(i.image("Assembly-CSharp"), "Sega", "Sequrity");
    let code = i.method(class, "SecurityChallengeSuccessful", 1);
    let ok = i.replace(code, challenge_successful as *const () as usize);
    log!("drone: shell security answers {}", if ok { "accepted" } else { "check NOT found" });
    let image = i.image("Assembly-CSharp");
    let io = i.class(image, "", "IOManager");
    let root = i.class(image, "", "RootScene");
    IO_MANAGER.store(io as usize, Ordering::Relaxed);
    ROOT_SCENE.store(root as usize, Ordering::Relaxed);
    FRAME_COUNT.store(i.icall("UnityEngine.Time::get_frameCount()"), Ordering::Relaxed);
    if FRAME_COUNT.load(Ordering::Relaxed) == 0 {
        FRAME_COUNT.store(i.icall("UnityEngine.Time::get_frameCount"), Ordering::Relaxed);
    }
    ENABLE_TEST_SW.store(i.offset(root, "_enableTestSW").unwrap_or(0), Ordering::Relaxed);
    let ok = ENABLE_TEST_SW.load(Ordering::Relaxed) != 0
        && i.replace(i.method(io, "getRawInputPadOn", 0), raw_input_pad_on as *const () as usize);
    log!("drone: frame counter {}", if FRAME_COUNT.load(Ordering::Relaxed) != 0 { "found" } else { "NOT found" });
    log!("drone: TEST {}", if ok { "opens the game's test mode" } else { "NOT wired (test mode not found)" });
    crate::drone_shaker::init();
}

unsafe extern "C" fn add_internal_call(name: *const c_char, method: P) {
    let orig: unsafe extern "C" fn(*const c_char, P) = unsafe { std::mem::transmute(ADD_INTERNAL_CALL.load(Ordering::Relaxed)) };
    let call = if name.is_null() { &[][..] } else { unsafe { CStr::from_ptr(name) }.to_bytes() };
    // without its signature, if any ("UnityEngine.Input::GetAxis(System.String)")
    let short = call.split(|&b| b == b'(').next().unwrap_or(call);
    let ours: Option<usize> = match short.strip_prefix(b"UnityEngine.Input::") {
        Some(b"GetAxis" | b"GetAxisRaw") => Some(get_axis as *const () as usize),
        Some(b"GetButton") => Some(get_button as *const () as usize),
        Some(
            b"GetButtonDown" | b"GetButtonUp" | b"GetKeyInt" | b"GetKeyString" | b"GetKeyDownInt" | b"GetKeyDownString"
            | b"GetKeyUpInt" | b"GetKeyUpString" | b"GetMouseButton" | b"GetMouseButtonDown" | b"GetMouseButtonUp",
        ) => Some(nothing_pressed as *const () as usize),
        Some(b"GetJoystickNames") => Some(get_joystick_names as *const () as usize),
        _ => None,
    };
    match ours {
        Some(f) => {
            log!("drone: {} is the payload's", String::from_utf8_lossy(call));
            unsafe { orig(name, f as P) }
        }
        None => unsafe { orig(name, method) },
    }
}

unsafe extern "system" fn unity_get_proc_address(module: P, name: *const u8) -> P {
    let orig: unsafe extern "system" fn(P, *const u8) -> P = unsafe { std::mem::transmute(UNITY_GET_PROC_ADDRESS.load(Ordering::Relaxed)) };
    let f = unsafe { orig(module, name) };
    if !f.is_null() && (name as usize) >> 16 != 0 && unsafe { CStr::from_ptr(name.cast()) }.to_bytes() == b"il2cpp_add_internal_call" {
        ADD_INTERNAL_CALL.store(f as usize, Ordering::Relaxed);
        return add_internal_call as *const () as P;
    }
    f
}

pub(crate) fn init() {
    let free_play = wal_payload_common::free_play("WAL_EUROPAR_FREEPLAY").unwrap_or(false);
    crate::mib::write_free_play(SHELL_DATA, free_play);
    crate::shell_mib::init(&crate::shell_mib::DRN, free_play);
    let unity = unsafe { GetModuleHandleW(windows_sys::w!("UnityPlayer.dll")) } as usize;
    match unsafe { iat::hook_module(unity, "kernel32.dll", "GetProcAddress", unity_get_proc_address as *const () as usize) } {
        Some(o) => UNITY_GET_PROC_ADDRESS.store(o, Ordering::Relaxed),
        None => log!("drone: UnityPlayer does not import GetProcAddress: no board input"),
    }
    log!("drone: shell, board, free play {free_play}");
}
