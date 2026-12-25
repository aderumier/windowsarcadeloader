//! IGS's Monster Eye 5D (Unity 4.6.6f2, Mono, 32-bit) (`WAL_ARCADEPC_BOARD=monstereye`): the
//! cabinet's three I/O DLLs, whose files the dump holds encrypted (no copy anywhere on the disk),
//! answered from the game's `DllImport`s (`mono_imports.rs`, Mono's default `StdCall`: each
//! function takes its exact argument size).
//!
//! - **`HunterIO`** (the gun and seat board on COM1, the payload installed under its name):
//!   `CreateHunterIO` true; `AcquireKeyStates` fills the game's `HunterKeyStateBuffer` (per player
//!   the gun's two potentiometers `m_VR_X`/`m_VR_Y`, then the trigger's and the action button's
//!   four state bytes: held, not held, pressed and released since the last call; then the
//!   operator's service, test, up and down keys); `AcquireCoinStates` a coin per player until the
//!   game's `SendCoinACK`. The lamps, the gun motors, the air springs and the air blasts
//!   (`Set*`) go to the network outputs; every reading of the seat and motors is "fine".
//! - **`LightBoardIO`** (the cabinet's light board): every setter accepted (lamps to the outputs).
//! - **`A36Controller`** (IGS's A36 security board): the game runs it in its own fake mode
//!   (`rewrite/fake36.txt`: the players' life stays in the game); the board's answers are the
//!   fake mode's: initialised, no interrupt, its info read, the FPGA cipher a pass-through.
//!
//! Aim: the profile's `rewrite/IOEX.csv` calibrates both guns 1000 km from a 2 km wide screen
//! (the game's gun model is angular: at that distance the screen is linear in the angle), the
//! potentiometer 4000 at the left (top: 100) and 100 at the right (bottom: 4000); see
//! [`vr`].
//!
//! Natives: `trigger action coin` (each player), `service test up down` (the operator's).

use std::sync::OnceLock;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::{gun, input, log, mono_imports, outputs};

const PLAYERS: usize = 2;

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Trigger,
    Action,
    Coin,
    Service,
    Test,
    Up,
    Down,
}

const NATIVES: &[(&str, Native)] = &[
    ("trigger", Native::Trigger),
    ("action", Native::Action),
    ("coin", Native::Coin),
    ("service", Native::Service),
    ("test", Native::Test),
    ("up", Native::Up),
    ("down", Native::Down),
];

const DEFAULTS: &[(&str, &str)] = &[
    ("b1", "trigger"),
    ("b2", "action"),
    ("start", "action"),
    ("coin", "coin"),
    ("service", "service"),
    ("test", "test"),
    ("up", "up"),
    ("down", "down"),
];

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

fn held(player: usize, native: Native) -> bool {
    let mut on = false;
    map().for_each_pressed(&input(player), |n| on |= n == native);
    on
}

/// Whether `player`'s trigger is held (the payload's stage select).
pub(crate) fn trigger_held(player: usize) -> bool {
    held(player, Native::Trigger)
}

/// The potentiometers of the profile's calibration for a place on the picture (fractions from
/// its top left): x 4000 at the left to 100 at the right, y 100 at the top to 4000 at the bottom.
fn vr((x, y): (f32, f32)) -> (i32, i32) {
    let x = 4000.0 - 3900.0 * x.clamp(0.0, 1.0);
    let y = 100.0 + 3900.0 * y.clamp(0.0, 1.0);
    (x.round() as i32, y.round() as i32)
}

/// A key's four state bytes (`KeyStateBuffer`): held, not held, pressed, released.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct KeyState {
    down: u8,
    up: u8,
    pressed: u8,
    released: u8,
}

impl KeyState {
    fn update(&mut self, now: bool) {
        let was = self.down != 0;
        *self = KeyState { down: now as u8, up: !now as u8, pressed: (now && !was) as u8, released: (!now && was) as u8 };
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PlayerState {
    vr_x: i32,
    vr_y: i32,
    trigger: KeyState,
    action: KeyState,
}

/// The game's `HunterKeyStateBuffer`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct KeyStates {
    players: [PlayerState; PLAYERS],
    service: KeyState,
    test: KeyState,
    up: KeyState,
    down: KeyState,
}

static STATES: Mutex<KeyStates> = Mutex::new(KeyStates {
    players: [PlayerState { vr_x: 2050, vr_y: 2050, trigger: KeyState { down: 0, up: 1, pressed: 0, released: 0 }, action: KeyState { down: 0, up: 1, pressed: 0, released: 0 } }; PLAYERS],
    service: KeyState { down: 0, up: 1, pressed: 0, released: 0 },
    test: KeyState { down: 0, up: 1, pressed: 0, released: 0 },
    up: KeyState { down: 0, up: 1, pressed: 0, released: 0 },
    down: KeyState { down: 0, up: 1, pressed: 0, released: 0 },
});

/// A coin per player inserted, until the game's acknowledgement.
static COIN: [AtomicBool; PLAYERS] = [const { AtomicBool::new(false) }; PLAYERS];

fn coin_thread() {
    let mut was = [false; PLAYERS];
    loop {
        std::thread::sleep(Duration::from_millis(8));
        for (player, was) in was.iter_mut().enumerate() {
            let now = held(player, Native::Coin);
            if now && !*was {
                COIN[player].store(true, Ordering::Relaxed);
            }
            *was = now;
        }
    }
}

type Bool = i32;

// --- HunterIO ---

extern "system" fn create_hunter_io(com: i32, rate: f32) -> Bool {
    log!("monstereye: CreateHunterIO(COM{com}, {rate} Hz)");
    1
}

static KEY_READS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

extern "system" fn acquire_key_states(buffer: *mut KeyStates) -> Bool {
    if buffer.is_null() {
        return 0;
    }
    KEY_READS.fetch_add(1, Ordering::Relaxed);
    let mut s = STATES.lock().unwrap();
    let aim = AUTOAIM.lock().unwrap().as_ref().map(|a| (a.target, a.reads, a.player));
    for p in 0..PLAYERS {
        if let Some(place) = gun::gun_of_player_in_picture(p) {
            (s.players[p].vr_x, s.players[p].vr_y) = vr(place);
        }
        s.players[p].trigger.update(held(p, Native::Trigger));
        s.players[p].action.update(held(p, Native::Action));
    }
    if let Some((target, reads, ap)) = aim {
        // the debug auto-aim: player 1 on its target, a shot every 4th read (start and
        // continue too); none, and 24 reads in every 240 (a long fight empties the gun): the
        // gun off the picture's corner and the trigger held, a reload
        let target = target.filter(|_| reads % 240 < 216);
        (s.players[ap].vr_x, s.players[ap].vr_y) = vr(target.unwrap_or((0.0, 0.0)));
        s.players[ap].trigger.update(target.is_none() || reads % 4 < 2);
        if let Some(a) = AUTOAIM.lock().unwrap().as_mut() {
            a.reads += 1;
        }
    }
    s.service.update(held(0, Native::Service));
    s.test.update(held(0, Native::Test));
    s.up.update(held(0, Native::Up));
    s.down.update(held(0, Native::Down));
    unsafe { buffer.write_unaligned(*s) };
    1
}

extern "system" fn acquire_coin_states(p1: *mut Bool, p2: *mut Bool) -> Bool {
    // Unity's main thread, Assembly-CSharp loaded: the stage select's countdown replaced once
    static STAGE_ONCE: std::sync::Once = std::sync::Once::new();
    STAGE_ONCE.call_once(|| {
        if let Some(stage) = std::env::var("WAL_MONSTEREYE_STAGE").ok().and_then(|v| stage_number(&v)) {
            choose_stage(stage);
        }
        if !std::env::var("WAL_MONSTEREYE_STAGE5").is_ok_and(|v| v.trim() == "0") {
            unlock_stage5();
        }
    });
    crate::monstereye_hud::update();
    free_play();
    tunnel_light();
    if std::env::var("WAL_MONSTEREYE_DEBUG").is_ok_and(|v| v.trim() == "1") {
        scene_probe();
    }
    if std::env::var("WAL_MONSTEREYE_NO_POSTFX").is_ok_and(|v| v.trim() == "1") {
        no_postfx();
    }
    if let Ok(off) = std::env::var("WAL_MONSTEREYE_FX_OFF") {
        fx_off(&off);
    }
    if let Ok(hide) = std::env::var("WAL_MONSTEREYE_HIDE_SHADER") {
        hide_shader(&hide);
    }
    if let Ok(cut) = std::env::var("WAL_MONSTEREYE_CUT") {
        jump_cut(cut.trim());
    }
    if let Ok(names) = std::env::var("WAL_MONSTEREYE_PROBE") {
        object_probe(&names);
    }
    if std::env::var("WAL_MONSTEREYE_AUTOAIM").is_ok_and(|v| v.trim() == "1") {
        auto_aim();
    }
    let (c1, c2) = (COIN[0].load(Ordering::Relaxed), COIN[1].load(Ordering::Relaxed));
    unsafe {
        if !p1.is_null() {
            *p1 = c1 as Bool;
        }
        if !p2.is_null() {
            *p2 = c2 as Bool;
        }
    }
    1
}

/// The common free play option (`WAL_MONSTEREYE_FREEPLAY`, else `WAL_FREEPLAY`; unset: the
/// operator's setting): `CoinManager.CoinModeType` held at `FREE_PLAY` (each `Initialize` takes
/// the operator's again), a game and a continue for the start button alone. Unity's main thread,
/// every 500 ms.
fn free_play() {
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    static OPTION: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    if *OPTION.get_or_init(|| wal_payload_common::free_play("WAL_MONSTEREYE_FREEPLAY")) != Some(true) {
        return;
    }
    {
        let mut last = LAST.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(500)) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    let Some(m) = wal_payload_common::mono::mono() else { return };
    let acs = m.image("Assembly-CSharp");
    let holder = m.class_of_type_name(acs, "SingletonClass`1[[CoinManager, Assembly-CSharp]]");
    let at = m.static_addr(holder, m.field(holder, "s_singleton"));
    let coins = if at.is_null() { std::ptr::null_mut() } else { unsafe { *at.cast::<*mut std::ffi::c_void>() } };
    if coins.is_null() {
        return;
    }
    let class = m.class(acs, "", "CoinManager");
    // `CoinMode`: NON, FREE_PLAY, NORMAL
    const FREE_PLAY: i32 = 1;
    let mode = m.invoke(m.method(class, "get_CoinModeType", 0), coins, &mut []).filter(|o| !o.is_null());
    let mode = mode.map(|o| unsafe { *o.cast::<u8>().add(wal_payload_common::mono::BOXED).cast::<i32>() });
    if mode.is_some_and(|v| v != FREE_PLAY) {
        let mut value = FREE_PLAY;
        let mut args = [(&mut value as *mut i32).cast()];
        if m.invoke(m.method(class, "set_CoinModeType", 1), coins, &mut args).is_some() {
            log!("monstereye: free play (coin mode {} before)", mode.unwrap_or(-1));
        }
    }
}

extern "system" fn send_coin_ack(p1: Bool, p2: Bool) -> Bool {
    if p1 != 0 {
        COIN[0].store(false, Ordering::Relaxed);
    }
    if p2 != 0 {
        COIN[1].store(false, Ordering::Relaxed);
    }
    1
}

/// `CheckMotorBroken`, `CheckMotorOverCurrent`: no fault on either gun.
extern "system" fn motors_fine(p1: *mut Bool, p2: *mut Bool) -> Bool {
    unsafe {
        if !p1.is_null() {
            *p1 = 0;
        }
        if !p2.is_null() {
            *p2 = 0;
        }
    }
    1
}

/// `AcquireAirSpringHeights(ref FR, ref FL, ref RR, ref RL)`: the seat at rest.
extern "system" fn air_spring_heights(a: *mut i32, b: *mut i32, c: *mut i32, d: *mut i32) -> Bool {
    for p in [a, b, c, d] {
        if !p.is_null() {
            unsafe { *p = 0 };
        }
    }
    1
}

/// `AcquireGunState(index)`: the gun's trigger.
extern "system" fn acquire_gun_state(index: i32) -> Bool {
    (index >= 0 && (index as usize) < PLAYERS && held(index as usize, Native::Trigger)) as Bool
}

macro_rules! output_fns {
    ($($f:ident($($a:ident),*) => $out:expr;)*) => {
        $(extern "system" fn $f($($a: i32),*) -> Bool {
            let values = [$($a),*];
            for (i, v) in values.iter().enumerate() {
                let name = $out;
                if values.len() == 1 { outputs::set(name, *v) } else { outputs::set(&format!("{name}{}", i + 1), *v) }
            }
            1
        })*
    };
}

output_fns! {
    set_emergency_led(on) => "LmpEmergency";
    set_whiff(on) => "AirBlast";
    set_exhaust(on) => "Exhaust";
    set_air_spring(fr, fl, rr, rl) => "AirSpring";
    set_pwm_leds(r, g, b) => "LmpRGB";
}

extern "system" fn set_gun_action_key_led(idx: i32, on: Bool) -> Bool {
    outputs::set(&format!("P{}_LmpAction", idx + 1), on);
    1
}

extern "system" fn set_gun_shake_mode(idx: i32, mode: i32) -> Bool {
    outputs::set(&format!("P{}_GunRecoil", idx + 1), mode);
    1
}

extern "system" fn set_gun_led_pattern(idx: i32, pos: i32, pattern: i32) -> Bool {
    outputs::set(&format!("P{}_LmpGun{}", idx + 1, pos + 1), pattern);
    1
}

extern "system" fn set_vibration(on: Bool, kind: i32) -> Bool {
    outputs::set("SeatVibration", if on != 0 { kind.max(1) } else { 0 });
    1
}

// stdcall functions by argument size, for the rest: true (the board fine) or 0 / false
extern "system" fn true0() -> Bool {
    1
}
extern "system" fn true1(_: i32) -> Bool {
    1
}
extern "system" fn true2(_: i32, _: i32) -> Bool {
    1
}
extern "system" fn true3(_: i32, _: i32, _: i32) -> Bool {
    1
}
#[cfg_attr(target_arch = "x86", allow(dead_code))]
extern "system" fn true4(_: i32, _: i32, _: i32, _: i32) -> Bool {
    1
}
extern "system" fn true7(_: i32, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32) -> Bool {
    1
}
extern "system" fn true11(_: i32, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32) -> Bool {
    1
}
extern "system" fn zero0() -> i32 {
    0
}
extern "system" fn zero1(_: i32) -> i32 {
    0
}
extern "system" fn zero_float0() -> f32 {
    0.0
}
extern "system" fn void0() {}
extern "system" fn void1(_: i32) {}
extern "system" fn void2(_: i32, _: i32) {}

/// `AcquireAmaStates(ref bool x6)`: the seat's three actuators ready, their sensors fine.
extern "system" fn ama_states(a: *mut Bool, b: *mut Bool, c: *mut Bool, d: *mut Bool, e: *mut Bool, f: *mut Bool) -> Bool {
    for p in [a, b, c, d, e, f] {
        if !p.is_null() {
            unsafe { *p = 1 };
        }
    }
    1
}

/// `AcquireAma*Value(ref int x3)`: 0.
extern "system" fn ama_values(a: *mut i32, b: *mut i32, c: *mut i32) -> Bool {
    air_spring_heights(a, b, c, std::ptr::null_mut())
}

/// `GetIOLastErrorMessage`: a `BSTR`, none (the marshaller takes null as a null string).
extern "system" fn no_message() -> usize {
    0
}

// --- A36Controller (the fake mode) ---

/// The game's `A36Info` (sequential, 4-byte `BOOL`).
#[repr(C)]
struct A36Info {
    bios: [i32; 4],
    fuse0: u8,
    fuse1: u8,
    fpga_fuse: u8,
    fpga_major: i32,
    fpga_minor: i32,
    burning: Bool,
}

extern "system" fn a36_initialize(fake: Bool, _rom: *const u8) -> i32 {
    log!("monstereye: a36ctrl_Initialize (fake {fake})");
    0
}

extern "system" fn a36_get_info(info: *mut A36Info) -> Bool {
    if !info.is_null() {
        unsafe { info.write_unaligned(A36Info { bios: [1, 0, 9, 0], fuse0: 1, fuse1: 1, fpga_fuse: 1, fpga_major: 1, fpga_minor: 0, burning: 0 }) };
    }
    1
}

static A36_NAME: &[u8] = b"MonsterEye\0";
static EMPTY: &[u8] = b"\0";

extern "system" fn a36_project_name() -> *const u8 {
    A36_NAME.as_ptr()
}

extern "system" fn a36_empty_string0() -> *const u8 {
    EMPTY.as_ptr()
}

extern "system" fn a36_empty_string1(_: i32) -> *const u8 {
    EMPTY.as_ptr()
}

/// The FPGA cipher's 16-byte block: a pass-through (the game's own files are plain).
static AES: Mutex<[u8; 16]> = Mutex::new([0; 16]);

extern "system" fn a36_aes_ready() -> i32 {
    1
}

extern "system" fn a36_aes_set(byte: i32, id: i32) {
    if let Ok(i) = usize::try_from(id) {
        if i < 16 {
            AES.lock().unwrap()[i] = byte as u8;
        }
    }
}

extern "system" fn a36_aes_get(byte: *mut u8, id: i32) {
    if let Ok(i) = usize::try_from(id) {
        if i < 16 && !byte.is_null() {
            unsafe { *byte = AES.lock().unwrap()[i] };
        }
    }
}

fn hunter_io(name: &str) -> Option<usize> {
    let f = |p: *const ()| Some(p as usize);
    match name {
        "CreateHunterIO" => f(create_hunter_io as *const ()),
        "ReleaseHunterIO" | "SendEmergencyACK" => f(true0 as *const ()),
        // the emergency stop never pressed
        "AcquireEmergencyState" => f(zero0 as *const ()),
        "AcquireKeyStates" => f(acquire_key_states as *const ()),
        "AcquireCoinStates" => f(acquire_coin_states as *const ()),
        "SendCoinACK" => f(send_coin_ack as *const ()),
        "GetIOLastErrorMessage" => f(no_message as *const ()),
        "GetRS232HasIOError" => f(zero0 as *const ()),
        "SetGunLEDPattern" => f(set_gun_led_pattern as *const ()),
        "SetGunActionKeyLED" => f(set_gun_action_key_led as *const ()),
        "SetEmergencyLED" => f(set_emergency_led as *const ()),
        "SetPWMLEDs" => f(set_pwm_leds as *const ()),
        "SetWhiff" => f(set_whiff as *const ()),
        "SetExhaust" => f(set_exhaust as *const ()),
        "SetGunShakeMode" => f(set_gun_shake_mode as *const ()),
        "SetMotorReset" => f(true2 as *const ()),
        "CheckMotorBroken" | "CheckMotorOverCurrent" => f(motors_fine as *const ()),
        "SetAirSpring" => f(set_air_spring as *const ()),
        "AcquireAirSpringHeights" => f(air_spring_heights as *const ()),
        "AcquireAirSpringHeight" => f(zero1 as *const ()),
        "AcquireGunState" => f(acquire_gun_state as *const ()),
        "SetVibration" => f(set_vibration as *const ()),
        // the seat's actuators (AmaTestIO, HunterMechanicalMotionPlatform)
        "InitailAma" => f(true7 as *const ()),
        "AcquireAmaState" => f(zero0 as *const ()),
        "AcquireAmaStates" => f(ama_states as *const ()),
        "AcquireAmaMaxHeight" | "AcquireAmaHorizonHeight" => f(zero_float0 as *const ()),
        "AcquireAmaValue" | "AcquireAmaSettingValue" | "AcquireAmaMaxValue" | "AcquireAmaHorizonValue" => f(ama_values as *const ()),
        "SetAmaHeight" => f(true3 as *const ()),
        _ => None,
    }
}

fn light_board_io(name: &str) -> Option<usize> {
    let f = |p: *const ()| Some(p as usize);
    match name {
        "CreateLightBoardIO" => f(true2 as *const ()),
        "SetAllLightOff" | "ReleaseLightBoardIO" => f(true0 as *const ()),
        "SetEyeLight" => f(true2 as *const ()),
        // (stdcall: each function takes exactly its arguments' size)
        "SetIconsLight" | "SetTiTleLight" | "SetSkinLight" | "StopLightPattern" => f(true1 as *const ()),
        "SetBackBottomLight" | "SetSideBottomLight" | "SetSeatLight" | "SetWindowLight" => f(true3 as *const ()),
        // the colour read back: the ref arguments left as the game set them
        "GetSideBottomLight" => f(true3 as *const ()),
        "IsPatternPlaying" | "GetInputRawData" | "GetOutputRawData" => f(zero1 as *const ()),
        "SetLightPattern" => f(true11 as *const ()),
        "GetIOLastErrorMessage" => f(no_message as *const ()),
        "ClearIOErrorMessage" => f(void0 as *const ()),
        _ => None,
    }
}

fn a36_controller(name: &str) -> Option<usize> {
    let f = |p: *const ()| Some(p as usize);
    match name {
        "a36ctrl_Initialize" => f(a36_initialize as *const ()),
        "a36ctrl_End" => f(zero0 as *const ()),
        "a36ctrl_GetA36Info" => f(a36_get_info as *const ()),
        "a36ctrl_GetA36ProjectName" => f(a36_project_name as *const ()),
        "a36ctrl_getState" => f(a36_empty_string0 as *const ()),
        "a36ctrl_GetDebugString" => f(a36_empty_string1 as *const ()),
        "a36ctrl_FPGA_AES_ready" => f(a36_aes_ready as *const ()),
        "a36ctrl_FPGA_AES_SetData" => f(a36_aes_set as *const ()),
        "a36ctrl_FPGA_AES_GetData" => f(a36_aes_get as *const ()),
        "a36ctrl_FPGA_AES_Encrypt" => f(true1 as *const ()),
        "a36ctrl_Update" | "a36ctrl_SendInterrupt" | "a36ctrl_ResetIsInterrupted" | "a36ctrl_SendDataTo36" | "gamepc_Initialize"
        | "a36ctrl_36peer_change_rc4_key_test" => f(void0 as *const ()),
        "a36ctrl_send_cmd_test" => f(void2 as *const ()),
        "a36ctrl_send_rc4_key_test" | "a36ctrl_send_cmd_blood" | "a36ctrl_send_cmd_blood_2" | "a36ctrl_send_cmd_power"
        | "a36ctrl_send_cmd_power_2" | "a36ctrl_send_cmd_state" => f(void1 as *const ()),
        // counts, flags and values: none (the fake mode keeps them in the game)
        "a36ctrl_GetDebugStringCount" | "a36ctrl_GetInterruptCount" | "a36ctrl_IsInterrupted" | "a36ctrl_isBloodUpdated"
        | "a36ctrl_getBlood" | "a36ctrl_isBloodUpdated_2" | "a36ctrl_getBlood_2" | "a36ctrl_isPowerUpdated" | "a36ctrl_getPower"
        | "a36ctrl_isPowerUpdated_2" | "a36ctrl_getPower_2" | "a36ctrl_isStateUpdated" => f(zero0 as *const ()),
        _ => None,
    }
}

fn resolve(name: &str, module: &str) -> Option<usize> {
    let found = match module {
        "hunterio.dll" => hunter_io(name),
        "lightboardio.dll" => light_board_io(name),
        "a36controller.dll" => a36_controller(name),
        "motionlib.dll" => motion_lib(name),
        _ => return None,
    };
    if found.is_none() {
        log!("monstereye: {module}!{name} not emulated");
    }
    found
}

pub fn init() {
    mono_imports::stand_in(&["hunterio.dll", "lightboardio.dll", "a36controller.dll", "motionlib.dll"]);
    mono_imports::hook(resolve);
    std::thread::spawn(coin_thread);
    if std::env::var("WAL_MONO_INVOKE_TRACE").is_ok_and(|v| v.trim() == "1" || v.trim() == "2") {
        std::thread::spawn(invoke_trace);
    }
    log!("monstereye: HunterIO, LightBoardIO and A36Controller answered by the payload");
}

// --- stage select: its pictures (NGUI atlases, fonts) are in encrypted files, so the screen
// stays black and its 25 s countdown ends in `UISelectStageLogic.ChooseStageRandomly()`. With
// `WAL_MONSTEREYE_STAGE` the countdown's end enters that stage (`Enter(StageNumber)`) instead:
// the stages whose camera paths survived can be chosen (docs §6.3i, lost camera paths).

static STAGE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static ENTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `StageNumber`: NONE, STAGE_1_1, STAGE_1_2, STAGE_2, STAGE_3, STAGE_4_1, STAGE_5.
fn stage_number(value: &str) -> Option<i32> {
    match value.trim() {
        "1-1" => Some(1),
        "1-2" => Some(2),
        "3" => Some(4),
        "4-1" => Some(5),
        "5" => Some(6),
        _ => None,
    }
}

extern "C" fn choose_stage_at_timeout(this: *mut std::ffi::c_void) {
    let Some(m) = wal_payload_common::mono::mono() else { return };
    let mut stage = STAGE.load(Ordering::Relaxed);
    let mut args = [(&mut stage as *mut i32).cast()];
    let ok = m.invoke(ENTER.load(Ordering::Relaxed) as *mut _, this, &mut args).is_some();
    log!("monstereye: stage select timed out, stage {stage} entered ({ok})");
}

// Stage 5 (Adam City) is only offered once the four others are played (`SelectStage.CanPlayStage`).
// Unlocked from the start by default: `CanPlayStage` replaced, every stage choosable until played
// (`HasPlayedStage`); `WAL_MONSTEREYE_STAGE5=0` keeps the cabinet's rule.
static HAS_PLAYED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

extern "C" fn can_play_stage(stage: i32) -> i32 {
    let Some(m) = wal_payload_common::mono::mono() else { return 1 };
    let mut value = stage;
    let mut args = [(&mut value as *mut i32).cast()];
    let played = m
        .invoke(HAS_PLAYED.load(Ordering::Relaxed) as *mut _, std::ptr::null_mut(), &mut args)
        .filter(|o| !o.is_null())
        .is_some_and(|o| unsafe { *o.cast::<u8>().add(8) } != 0);
    (!played) as i32
}

fn unlock_stage5() {
    let Some(m) = wal_payload_common::mono::mono() else { return };
    let class = m.class(m.image("Assembly-CSharp"), "", "SelectStage");
    let (can, has) = (m.method(class, "CanPlayStage", 1), m.method(class, "HasPlayedStage", 1));
    if can.is_null() || has.is_null() {
        log!("monstereye: SelectStage's CanPlayStage/HasPlayedStage not found");
        return;
    }
    HAS_PLAYED.store(has as usize, Ordering::Relaxed);
    let ok = m.replace(can, can_play_stage as *const () as usize);
    log!("monstereye: stage 5 choosable from the start ({ok})");
}

fn choose_stage(stage: i32) {
    STAGE.store(stage, Ordering::Relaxed);
    let Some(m) = wal_payload_common::mono::mono() else { return };
    let class = m.class(m.image("Assembly-CSharp"), "", "UISelectStageLogic");
    let (enter, random) = (m.method(class, "Enter", 1), m.method(class, "ChooseStageRandomly", 0));
    if enter.is_null() || random.is_null() {
        log!("monstereye: UISelectStageLogic's Enter/ChooseStageRandomly not found");
        return;
    }
    ENTER.store(enter as usize, Ordering::Relaxed);
    let ok = m.replace(random, choose_stage_at_timeout as *const () as usize);
    log!("monstereye: stage select countdown enters stage {stage} ({ok})");
}

// --- debug (WAL_MONSTEREYE_DEBUG=1): every 3 s on Unity's main thread, the stage's scenery roots
// (active or not found) and every camera (position, culling mask, clip planes, clear flags).

/// Debug: the cameras' DeluxeEffect (the post-processing chain) disabled, every second.
/// Debug (`WAL_MONSTEREYE_FX_OFF=bloom,glare,...`): the named `DeluxeEffect` parameter sets
/// (`<name>Param`) turned off in every camera's effect, every second; every 5 s the bloom, glare,
/// fog and god ray settings are logged.
fn fx_off(list: &str) {
    static LAST: Mutex<Option<(std::time::Instant, u32)>> = Mutex::new(None);
    let log_now;
    {
        let mut last = LAST.lock().unwrap();
        if last.is_some_and(|(t, _)| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        let n = last.map_or(0, |(_, n)| n + 1);
        *last = Some((std::time::Instant::now(), n));
        log_now = n % 5 == 0;
    }
    let Some(m) = wal_payload_common::mono::mono() else { return };
    let ue = m.image("UnityEngine");
    let obj = m.class(ue, "UnityEngine", "Object");
    let fx = m.class(m.image("Assembly-CSharp"), "", "DeluxeEffect");
    if fx.is_null() {
        return;
    }
    let mut args = [m.type_object(fx)];
    let Some(all) = m.invoke(m.method(obj, "FindObjectsOfType", 1), std::ptr::null_mut(), &mut args) else { return };
    if all.is_null() {
        return;
    }
    let names = ["bloom", "glare", "fog", "godRay", "colorDodge", "colorCorrection", "toneMapping", "hexagonBlur", "radialBlur", "chromaticAberration"];
    let floats: &[(&str, &[&str])] = &[
        ("bloom", &["threshold", "intensity", "blurSpread"]),
        ("glare", &["threshold", "intensity", "attenuation", "threshold2", "intensity2"]),
        ("fog", &["factor", "heightFactor", "start", "end", "strength", "baseHeight"]),
        ("godRay", &["length", "exposure"]),
        ("toneMapping", &["key", "key2", "white"]),
    ];
    let n = unsafe { *all.cast::<u8>().add(12).cast::<u32>() } as usize;
    for i in 0..n {
        let e = unsafe { *all.cast::<u8>().add(16).cast::<*mut std::ffi::c_void>().add(i) };
        let mut line = format!("monstereye: fx {i}:");
        for name in names {
            let f = m.field(fx, &format!("{name}Param"));
            if f.is_null() {
                continue;
            }
            let param = unsafe { *e.cast::<u8>().add(m.offset(f)).cast::<*mut std::ffi::c_void>() };
            if param.is_null() {
                continue;
            }
            let cls = m.class_of(param);
            let en = m.field(cls, "enabled");
            if en.is_null() {
                continue;
            }
            let at = unsafe { param.cast::<u8>().add(m.offset(en)) };
            if list.split(',').any(|x| x.trim() == name) {
                unsafe { *at = 0 };
            }
            line += &format!(" {name}={}", unsafe { *at });
            for (_, fields) in floats.iter().filter(|(n, _)| *n == name) {
                for fl in fields.iter() {
                    let ff = m.field(cls, fl);
                    if !ff.is_null() {
                        line += &format!(" {fl}={:.3}", unsafe { *param.cast::<u8>().add(m.offset(ff)).cast::<f32>() });
                    }
                }
            }
        }
        if log_now {
            log!("{line}");
        }
    }
}

/// Debug (`WAL_MONSTEREYE_CUT=Cut06`): once the stage plays, `StageManager.JumpCut` to that cut
/// of it (tried every half second until the game takes it: in game only, not in its intro).
fn jump_cut(cut: &str) {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.load(Ordering::Relaxed) || cut.is_empty() {
        return;
    }
    {
        let mut last = LAST.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(500)) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    let Some(m) = wal_payload_common::mono::mono() else { return };
    let acs = m.image("Assembly-CSharp");
    let holder = m.class_of_type_name(acs, "SingletonClass`1[[StageManager, Assembly-CSharp]]");
    let at = m.static_addr(holder, m.field(holder, "s_singleton"));
    let stages = if at.is_null() { std::ptr::null_mut() } else { unsafe { *at.cast::<*mut std::ffi::c_void>() } };
    if stages.is_null() {
        return;
    }
    let class = m.class(acs, "", "StageManager");
    let mut args = [m.string(cut)];
    let done = m.invoke(m.method(class, "JumpCut", 1), stages, &mut args).filter(|o| !o.is_null());
    if done.is_some_and(|o| unsafe { *o.cast::<u8>().add(wal_payload_common::mono::BOXED) } != 0) {
        DONE.store(true, Ordering::Relaxed);
        log!("monstereye: jumped to {cut}");
    }
}

/// Debug (`WAL_MONSTEREYE_HIDE_SHADER=<text>,<text>`): every second, the renderers with a
/// material whose shader name holds one of the texts are disabled (finding what draws a glow).
fn hide_shader(list: &str) {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    let Some(m) = wal_payload_common::mono::mono() else { return };
    let ue = m.image("UnityEngine");
    let (obj, rend) = (m.class(ue, "UnityEngine", "Object"), m.class(ue, "UnityEngine", "Renderer"));
    let (mat, shader) = (m.class(ue, "UnityEngine", "Material"), m.class(ue, "UnityEngine", "Shader"));
    let mono_str = |s: *mut std::ffi::c_void| -> String {
        if s.is_null() {
            return String::new();
        }
        let len = unsafe { *s.cast::<u8>().add(8).cast::<i32>() }.max(0) as usize;
        let chars = unsafe { std::slice::from_raw_parts(s.cast::<u8>().add(12).cast::<u16>(), len) };
        String::from_utf16_lossy(chars)
    };
    let mut args = [m.type_object(rend)];
    let Some(all) = m.invoke(m.method(obj, "FindObjectsOfType", 1), std::ptr::null_mut(), &mut args) else { return };
    if all.is_null() {
        return;
    }
    let texts: Vec<&str> = list.split(',').map(str::trim).filter(|t| !t.is_empty()).collect();
    let n = unsafe { *all.cast::<u8>().add(12).cast::<u32>() } as usize;
    let mut hidden = 0;
    for i in 0..n {
        let r = unsafe { *all.cast::<u8>().add(16).cast::<*mut std::ffi::c_void>().add(i) };
        let Some(mats) = m.invoke(m.method(rend, "get_sharedMaterials", 0), r, &mut []) else { continue };
        if mats.is_null() {
            continue;
        }
        let k = unsafe { *mats.cast::<u8>().add(12).cast::<u32>() } as usize;
        let hit = (0..k).any(|j| {
            let ma = unsafe { *mats.cast::<u8>().add(16).cast::<*mut std::ffi::c_void>().add(j) };
            if ma.is_null() {
                return false;
            }
            let Some(sh) = m.invoke(m.method(mat, "get_shader", 0), ma, &mut []) else { return false };
            if sh.is_null() {
                return false;
            }
            let Some(name) = m.invoke(m.method(obj, "get_name", 0), sh, &mut []) else { return false };
            let name = mono_str(name);
            texts.iter().any(|t| name.contains(t))
        });
        if hit {
            let mut off = false;
            let mut a = [(&mut off as *mut bool).cast()];
            m.invoke(m.method(rend, "set_enabled", 1), r, &mut a);
            hidden += 1;
        }
    }
    let _ = shader;
    static LOGGED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
    if LOGGED.swap(hidden, Ordering::Relaxed) != hidden {
        log!("monstereye: hide shader {list}: {hidden} of {n} renderers");
    }
}

fn no_postfx() {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    let Some(m) = wal_payload_common::mono::mono() else { return };
    let ue = m.image("UnityEngine");
    let (obj, beh) = (m.class(ue, "UnityEngine", "Object"), m.class(ue, "UnityEngine", "Behaviour"));
    // DeluxeEffect, and the classes WAL_MONSTEREYE_FX_CLASSES_OFF names (image effects)
    let extra = std::env::var("WAL_MONSTEREYE_FX_CLASSES_OFF").unwrap_or_default();
    let mut classes = vec!["DeluxeEffect".to_string()];
    classes.extend(extra.split(',').map(|c| c.trim().to_string()).filter(|c| !c.is_empty()));
    for class in &classes {
        let fx = m.class(m.image("Assembly-CSharp"), "", class);
        if fx.is_null() {
            continue;
        }
        let mut args = [m.type_object(fx)];
        let Some(all) = m.invoke(m.method(obj, "FindObjectsOfType", 1), std::ptr::null_mut(), &mut args) else { continue };
        if all.is_null() {
            continue;
        }
        let n = unsafe { *all.cast::<u8>().add(12).cast::<u32>() } as usize;
        for i in 0..n {
            let e = unsafe { *all.cast::<u8>().add(16).cast::<*mut std::ffi::c_void>().add(i) };
            let mut off = false;
            let mut a = [(&mut off as *mut bool).cast()];
            m.invoke(m.method(beh, "set_enabled", 1), e, &mut a);
        }
    }
    // debug: the cameras cleared to magenta (nothing drawn there) instead of their sky
    if std::env::var("WAL_MONSTEREYE_MAGENTA").is_ok_and(|v| v.trim() == "1") {
        let cam = m.class(ue, "UnityEngine", "Camera");
        let Some(cams) = m.invoke(m.method(cam, "get_allCameras", 0), std::ptr::null_mut(), &mut []) else { return };
        let n = unsafe { *cams.cast::<u8>().add(12).cast::<u32>() } as usize;
        for i in 0..n {
            let c = unsafe { *cams.cast::<u8>().add(16).cast::<*mut std::ffi::c_void>().add(i) };
            let depth = m.invoke(m.method(cam, "get_depth", 0), c, &mut []).map(|d| unsafe { *d.cast::<u8>().add(8).cast::<f32>() });
            if depth != Some(0.0) {
                continue;
            }
            let mut flags = 2i32;
            let mut a = [(&mut flags as *mut i32).cast()];
            m.invoke(m.method(cam, "set_clearFlags", 1), c, &mut a);
            let mut colour = [1.0f32, 0.0, 1.0, 1.0];
            let mut a = [colour.as_mut_ptr().cast()];
            m.invoke(m.method(cam, "set_backgroundColor", 1), c, &mut a);
        }
    }
}

/// Debug (`WAL_MONSTEREYE_PROBE=name,name`): every second the named game objects (found by
/// name, active ones only), their world position, their Animation's clip and whether it plays,
/// and every behaviour on them that is disabled: a rebuilt path checked while it runs.
struct AutoAim {
    target: Option<(f32, f32)>,
    reads: u32,
    /// the player that plays (0 or 1): its gun aims
    player: usize,
    /// the hit frame aimed at (its address) and since when; those that did not fall in 4 s,
    /// left alone until then (a parked car's hit frame takes shots for ever)
    held: Option<(usize, std::time::Instant)>,
    left: Vec<(usize, std::time::Instant)>,
}

static AUTOAIM: Mutex<Option<AutoAim>> = Mutex::new(None);

/// A managed array's elements, all of them: `array_items` stops at 64, and Chinatown's crates
/// alone have 125 hit frames.
unsafe fn all_items(array: *const u8) -> Vec<*const u8> {
    use wal_payload_common::mono::read;
    if array.is_null() {
        return Vec::new();
    }
    let ptr = size_of::<usize>();
    let len = unsafe { read::<usize>(array, 3 * ptr) }.min(4096);
    (0..len).map(|i| unsafe { read::<*const u8>(array, 4 * ptr + i * ptr) }).collect()
}

/// Debug (`WAL_MONSTEREYE_AUTOAIM` 1), for headless runs through a stage: player 1 aims at an
/// enabled hit frame on the picture (a weak point first, the nearest to the last target), and
/// fires (`acquire_key_states`). Unity's main thread, every 100 ms.
fn auto_aim() {
    // owners of hit frames that are no monster: the street's crates
    const SCENERY: [&str; 1] = ["Destroyable_"];
    use std::ffi::c_void;
    type P = *mut c_void;
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(100)) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    let Some(m) = wal_payload_common::mono::mono() else { return };
    use wal_payload_common::mono::BOXED;
    let (acs, ue) = (m.image("Assembly-CSharp"), m.image("UnityEngine"));
    let null = std::ptr::null_mut();
    let base = m.class(acs, "", "BaseHitframe");
    let weak_class = m.class(acs, "", "WeaknessHitframe");
    if base.is_null() {
        return;
    }
    let call = |class: P, name: &str, this: P| -> P { m.invoke(m.method(class, name, 0), this, &mut []).unwrap_or(null) };
    let int = |o: P| if o.is_null() { 0 } else { unsafe { *o.cast::<u8>().add(BOXED).cast::<i32>() } };
    let camera = call(m.class(ue, "UnityEngine", "Camera"), "get_main", null);
    let screen = m.class(ue, "UnityEngine", "Screen");
    let (sw, sh) = (int(call(screen, "get_width", null)) as f32, int(call(screen, "get_height", null)) as f32);
    let mut aim = AUTOAIM.lock().unwrap();
    let a = aim.get_or_insert(AutoAim { target: None, reads: 0, player: 0, held: None, left: Vec::new() });
    // the players' health held full while they play: a run never stops at a continue
    let player_class = m.class(acs, "", "PlayerController");
    let mut pargs = [m.type_object(player_class)];
    let players = m.invoke(m.method(m.class(ue, "UnityEngine", "Object"), "FindObjectsOfType", 1), null, &mut pargs).unwrap_or(null);
    let pm = m.class(acs, "", "PlayerManager");
    for i in 0..2i32 {
        let mut ii = i;
        let p = m.invoke(m.method(pm, "GetPlayer", 1), null, &mut [(&mut ii as *mut i32).cast()]).unwrap_or(null);
        if !p.is_null() && int(call(player_class, "get_CurrentState", p)) == 0x10 {
            a.player = i as usize;
            break;
        }
    }
    for p in unsafe { all_items(players.cast()) } {
        const PLAYING: i32 = 0x10;
        if int(call(player_class, "get_CurrentState", p as P)) == PLAYING {
            let mut hp = 1000.0f32;
            let mut args = [(&mut hp as *mut f32).cast()];
            m.invoke(m.method(player_class, "SetHPDirect", 1), p as P, &mut args);
        }
    }
    if camera.is_null() || sw <= 0.0 || sh <= 0.0 {
        a.target = None;
        return;
    }
    let mut args = [m.type_object(base)];
    let all = m.invoke(m.method(m.class(ue, "UnityEngine", "Object"), "FindObjectsOfType", 1), null, &mut args).unwrap_or(null);
    let last = a.target;
    let mut best: Option<(bool, f32, (f32, f32), P)> = None;
    // debug: every 5 s, every enabled hit frame on the picture
    static DUMP: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let dump = {
        let mut d = DUMP.lock().unwrap();
        let due = d.is_none_or(|t| t.elapsed() > Duration::from_secs(5));
        if due {
            *d = Some(std::time::Instant::now());
        }
        due
    };
    let mut listed: Vec<String> = Vec::new();
    for f in unsafe { all_items(all.cast()) } {
        let f = f as P;
        let class = m.class_of(f);
        // the object's own override, else BaseHitframe's (the lookup does not climb)
        let method = |name: &str, args: i32| {
            let own = m.method(class, name, args);
            if own.is_null() { m.method(base, name, args) } else { own }
        };
        let name_of = |o: P| -> String {
            let n = if o.is_null() { null } else { m.invoke(m.method(m.class(ue, "UnityEngine", "Object"), "get_name", 0), o, &mut []).unwrap_or(null) };
            if n.is_null() { return "-".into(); }
            unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(n.cast::<u8>().add(12).cast::<u16>(), (*n.cast::<u8>().add(8).cast::<i32>()).max(0) as usize)) }
        };
        // its owner's object's parent (every owner is named "status"): a monster, or the
        // street's crates and signs
        let owner = m.invoke(m.method(base, "get_CombatObject", 0), f, &mut []).unwrap_or(null);
        let (component, transform) = (m.class(ue, "UnityEngine", "Component"), m.class(ue, "UnityEngine", "Transform"));
        let parent = if owner.is_null() { null } else { call(transform, "get_parent", call(component, "get_transform", owner)) };
        let name = format!("{}/{}", name_of(parent), name_of(f));
        let enabled = m.invoke(method("IsEnabled", 0), f, &mut []).unwrap_or(null);
        if int(enabled) & 0xff == 0 {
            if dump {
                let state = if owner.is_null() { -1 } else { int(call(m.class(acs, "", "CombatObject"), "get_CurrentState", owner)) };
                let on = int(call(m.class(ue, "UnityEngine", "Behaviour"), "get_enabled", f)) & 0xff;
                listed.push(format!("off:{} {:x} state {state} enabled {on}", name_of(parent), owner as usize));
            }
            continue;
        }
        let mut cam = [camera];
        let circle = m.invoke(method("GetProjectCircle", 1), f, &mut cam).unwrap_or(null);
        if circle.is_null() {
            if dump {
                listed.push(format!("no circle:{} {:x}", name_of(parent), owner as usize));
            }
            continue;
        }
        let c = unsafe { circle.cast::<u8>().add(BOXED).cast::<f32>() };
        let (x, y) = unsafe { (*c / sw, 1.0 - *c.add(1) / sh) };
        if !(0.02..0.98).contains(&x) || !(0.02..0.98).contains(&y) {
            if dump {
                listed.push(format!("out:{} {:x}", name_of(parent), owner as usize));
            }
            continue;
        }
        let weak = class == weak_class;
        let scenery = SCENERY.iter().any(|s| name.starts_with(s));
        // WAL_MONSTEREYE_AUTOAIM_MISS <prefix>: only weak points are shot, but those of this name
        // (what a cut does when one set of rings is missed)
        if let Ok(miss) = std::env::var("WAL_MONSTEREYE_AUTOAIM_MISS") {
            let up = call(transform, "get_parent", call(component, "get_transform", f));
            if !weak || [name_of(f), name_of(up)].iter().any(|n| n.starts_with(miss.trim())) {
                continue;
            }
        }
        if dump {
            listed.push(format!("{}{} {:.2},{:.2} r{:.3}", if weak { "*" } else { "" }, name, x, y, unsafe { *c.add(2) } / sh));
        }
        // a broken weak point stays enabled but takes no more shots (IsHittable: HP > 0)
        if weak {
            let hp = m.invoke(m.method(weak_class, "get_HP", 0), f, &mut []).unwrap_or(null);
            if hp.is_null() || unsafe { *hp.cast::<u8>().add(BOXED).cast::<f32>() } <= 0.0 {
                continue;
            }
        }
        if scenery {
            continue;
        }
        if !weak && a.left.iter().any(|l| l.0 == f as usize) {
            continue;
        }
        let d = last.map_or(0.0, |(lx, ly)| (x - lx).hypot(y - ly));
        if best.is_none_or(|(bw, bd, _, _)| (weak, -d) > (bw, -bd)) {
            best = Some((weak, d, (x, y), f));
        }
    }
    a.target = best.map(|b| b.2);
    let now = std::time::Instant::now();
    a.left.retain(|l| l.1 > now);
    a.held = match (best.map(|b| b.3 as usize), a.held) {
        (Some(f), Some((h, since))) if f == h => {
            if since.elapsed() > Duration::from_secs(4) {
                a.left.push((f, now + Duration::from_secs(20)));
            }
            Some((h, since))
        }
        (Some(f), _) => Some((f, now)),
        (None, _) => None,
    };
    if a.reads / 60 != (a.reads.saturating_sub(6)) / 60 {
        // a weak point: its object's name and HP left
        let what = match best {
            Some((true, _, _, f)) => {
                let name = m.invoke(m.method(m.class(ue, "UnityEngine", "Object"), "get_name", 0), f, &mut []).unwrap_or(null);
                let hp = m.invoke(m.method(weak_class, "get_HP", 0), f, &mut []).unwrap_or(null);
                let name = if name.is_null() { "-".into() } else {
                    unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(name.cast::<u8>().add(12).cast::<u16>(), (*name.cast::<u8>().add(8).cast::<i32>()).max(0) as usize)) }
                };
                // what the game's own hit test finds there (a shot from the camera, 8 pixels)
                let (tx, ty) = best.map(|b| b.2).unwrap_or((0.5, 0.5));
                let tr = call(m.class(ue, "UnityEngine", "Component"), "get_transform", camera);
                let pos = call(m.class(ue, "UnityEngine", "Transform"), "get_position", tr);
                let mut circle = [tx * sw, (1.0 - ty) * sh, 8.0f32];
                let mut range = f32::INFINITY;
                let pos_data = if pos.is_null() { null } else { unsafe { pos.cast::<u8>().add(BOXED).cast() } };
                let mut hargs = [pos_data, circle.as_mut_ptr().cast(), (&mut range as *mut f32).cast()];
                let hit = if pos_data.is_null() { null } else {
                    m.invoke(m.method(m.class(acs, "", "BaseHitframeManager"), "ComputeNearestIntersectionHitframe", 3), null, &mut hargs).unwrap_or(null)
                };
                let hit = if hit.is_null() { "nothing".into() } else {
                    let n = m.invoke(m.method(m.class(ue, "UnityEngine", "Object"), "get_name", 0), hit, &mut []).unwrap_or(null);
                    if n.is_null() { "-".into() } else { unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(n.cast::<u8>().add(12).cast::<u16>(), (*n.cast::<u8>().add(8).cast::<i32>()).max(0) as usize)) } }
                };
                let wm = m.class(acs, "", "WeaponManager");
                let mut i0 = a.player as i32;
                let w = m.invoke(m.method(wm, "GetWeapon", 1), null, &mut [(&mut i0 as *mut i32).cast()]).unwrap_or(null);
                let wc = m.class(acs, "", "WeaponController");
                let can = if w.is_null() { -1 } else { int(call(wc, "get_CanShot", w)) & 0xff };
                let wstate = if w.is_null() { -1 } else { int(call(wc, "get_CurrentState", w)) };
                let mut states = Vec::new();
                for p in unsafe { all_items(players.cast()) } {
                    states.push(format!("{:#x}", int(call(player_class, "get_CurrentState", p as P))));
                }
                format!(" {} hp {} (hit test: {}; weapon can shoot {} state {}; players {})", name, if hp.is_null() { -1.0 } else { unsafe { *hp.cast::<u8>().add(BOXED).cast::<f32>() } }, hit, can, wstate, states.join(","))
            }
            _ => String::new(),
        };
        log!("monstereye autoaim: target {:?} weak {:?}{}, {} key reads", a.target, best.map(|b| b.0), what, a.reads);
    }
    if dump && !listed.is_empty() {
        // one entry per kind, the street's crates last
        listed.sort_by_key(|l| l.contains("Destroyable_"));
        let mut counts: Vec<(String, u32)> = Vec::new();
        for l in listed {
            match counts.iter_mut().find(|c| c.0 == l) {
                Some(c) => c.1 += 1,
                None => counts.push((l, 1)),
            }
        }
        log!("monstereye autoaim: hit frames {}", counts.iter().map(|(l, n)| format!("{n}x {l}")).collect::<Vec<_>>().join("; "));
    }
}

fn object_probe(names: &str) {
    use std::ffi::c_void;
    type P = *mut c_void;
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    let Some(m) = wal_payload_common::mono::mono() else { return };
    let ue = m.image("UnityEngine");
    let (go, tr, anim, obj, beh) = (
        m.class(ue, "UnityEngine", "GameObject"),
        m.class(ue, "UnityEngine", "Transform"),
        m.class(ue, "UnityEngine", "Animation"),
        m.class(ue, "UnityEngine", "Object"),
        m.class(ue, "UnityEngine", "Behaviour"),
    );
    let call = |class: P, name: &str, this: P| -> P {
        m.invoke(m.method(class, name, 0), this, &mut []).unwrap_or(std::ptr::null_mut())
    };
    let unboxed = |o: P| unsafe { o.cast::<u8>().add(8) };
    let text = |o: P| -> String {
        if o.is_null() {
            return "-".into();
        }
        unsafe {
            let n = *o.cast::<u8>().add(8).cast::<i32>();
            String::from_utf16_lossy(std::slice::from_raw_parts(o.cast::<u8>().add(12).cast::<u16>(), n.max(0) as usize))
        }
    };
    let mut line = String::new();
    for name in names.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        let mut args = [m.string(name)];
        let found = m.invoke(m.method(go, "Find", 1), std::ptr::null_mut(), &mut args).unwrap_or(std::ptr::null_mut());
        if found.is_null() {
            line += &format!(" {name}=absent");
            continue;
        }
        let t = call(go, "get_transform", found);
        let p = call(tr, "get_position", t);
        let (x, y, z) = if p.is_null() { (f32::NAN, f32::NAN, f32::NAN) } else {
            let v = unboxed(p).cast::<f32>();
            unsafe { (*v, *v.add(1), *v.add(2)) }
        };
        let an = call(go, "get_animation", found);
        let (clip, playing) = if an.is_null() { ("-".to_string(), 0) } else {
            let c = call(anim, "get_clip", an);
            let pl = call(anim, "get_isPlaying", an);
            (if c.is_null() { "null".into() } else { text(call(obj, "get_name", c)) }, if pl.is_null() { -1 } else { unsafe { *unboxed(pl) as i32 } })
        };
        let mut b = [m.type_object(beh)];
        let all = m.invoke(m.method(go, "GetComponents", 1), found, &mut b).unwrap_or(std::ptr::null_mut());
        let mut off = String::new();
        if !all.is_null() {
            let n = unsafe { *all.cast::<u8>().add(12).cast::<u32>() } as usize;
            for i in 0..n {
                let c = unsafe { *all.cast::<u8>().add(16).cast::<P>().add(i) };
                let e = call(beh, "get_enabled", c);
                if !e.is_null() && unsafe { *unboxed(e) } == 0 {
                    let ty = call(obj, "ToString", c);
                    off += &format!("{}/", text(ty));
                }
            }
        }
        line += &format!(" {name}=({x:.1},{y:.1},{z:.1}) clip {clip} playing {playing} off [{off}]");
    }
    log!("monstereye probe:{line}");
}

fn scene_probe() {
    use std::ffi::c_void;
    type P = *mut c_void;
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap();
        let every = std::env::var("WAL_MONSTEREYE_PROBE_SECS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(10.0);
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs_f64(every)) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    let Some(m) = wal_payload_common::mono::mono() else { return };
    let ue = m.image("UnityEngine");
    let (go, cam, comp, tr, obj, beh) = (
        m.class(ue, "UnityEngine", "GameObject"),
        m.class(ue, "UnityEngine", "Camera"),
        m.class(ue, "UnityEngine", "Component"),
        m.class(ue, "UnityEngine", "Transform"),
        m.class(ue, "UnityEngine", "Object"),
        m.class(ue, "UnityEngine", "Behaviour"),
    );
    let call = |class: P, name: &str, this: P| -> P {
        m.invoke(m.method(class, name, 0), this, &mut []).unwrap_or(std::ptr::null_mut())
    };
    // boxed value types and strings: the data after MonoObject's two pointers
    let unboxed = |o: P| unsafe { o.cast::<u8>().add(8) };
    let text = |o: P| -> String {
        if o.is_null() {
            return "?".into();
        }
        unsafe {
            let n = *o.cast::<u8>().add(8).cast::<i32>();
            let chars = std::slice::from_raw_parts(o.cast::<u8>().add(12).cast::<u16>(), n.max(0) as usize);
            String::from_utf16_lossy(chars)
        }
    };
    let vec3 = |o: P| -> (f32, f32, f32) {
        if o.is_null() {
            return (f32::NAN, f32::NAN, f32::NAN);
        }
        let v = unboxed(o).cast::<f32>();
        unsafe { (*v, *v.add(1), *v.add(2)) }
    };
    let int = |o: P| if o.is_null() { -1 } else { unsafe { *unboxed(o).cast::<i32>() } };
    let float = |o: P| if o.is_null() { f32::NAN } else { unsafe { *unboxed(o).cast::<f32>() } };
    let mut line = String::new();
    for name in ["Scene01", "Scene02", "Scene03"] {
        let mut args = [m.string(name)];
        let found = m.invoke(m.method(go, "Find", 1), std::ptr::null_mut(), &mut args).unwrap_or(std::ptr::null_mut());
        line += &format!("{name}={} ", if found.is_null() { "absent/inactive" } else { "active" });
    }
    log!("monstereye probe: {line}cameras {}", int(call(cam, "get_allCamerasCount", std::ptr::null_mut())));
    // the renderers: enabled, visible (drawn by a camera last frame), their shaders
    {
        let mr = m.class(ue, "UnityEngine", "MeshRenderer");
        let (ren, mat, sh) = (m.class(ue, "UnityEngine", "Renderer"), m.class(ue, "UnityEngine", "Material"), m.class(ue, "UnityEngine", "Shader"));
        let mut args = [m.type_object(mr)];
        let all = m.invoke(m.method(obj, "FindObjectsOfType", 1), std::ptr::null_mut(), &mut args).unwrap_or(std::ptr::null_mut());
        if !all.is_null() {
            let n = unsafe { *all.cast::<u8>().add(12).cast::<u32>() } as usize;
            let (mut enabled, mut visible) = (0, 0);
            let mut shaders: std::collections::BTreeMap<String, (u32, u32)> = Default::default();
            for i in 0..n {
                let r = unsafe { *all.cast::<u8>().add(16).cast::<P>().add(i) };
                enabled += int(call(ren, "get_enabled", r)) & 0xff;
                let v = int(call(ren, "get_isVisible", r)) & 0xff;
                visible += v;
                let mt = call(ren, "get_sharedMaterial", r);
                let key = if mt.is_null() {
                    "<no material>".to_string()
                } else {
                    let s = call(mat, "get_shader", mt);
                    if s.is_null() { "<no shader>".into() } else { format!("{} supported {}", text(call(obj, "get_name", s)), int(call(sh, "get_isSupported", s)) & 0xff) }
                };
                let e = shaders.entry(key).or_default();
                e.0 += 1;
                e.1 += v as u32;
            }
            log!("monstereye probe: {n} MeshRenderers, {enabled} enabled, {visible} visible; global max LOD {}", int(call(sh, "get_globalMaximumLOD", std::ptr::null_mut())));
            for (k, (c, v)) in shaders.iter().filter(|(_, (c, _))| *c >= 5) {
                log!("monstereye probe:   {c:5} ({v:4} visible) {k}");
            }
        }
    }
    // WAL_MONSTEREYE_PROBE_NEAR <metres>: the drawn renderers whose bounds are that near the
    // camera, with their material and whether it has a texture (white things)
    if let Some(near) = std::env::var("WAL_MONSTEREYE_PROBE_NEAR").ok().and_then(|v| v.trim().parse::<f32>().ok()) {
        let (ren, mat) = (m.class(ue, "UnityEngine", "Renderer"), m.class(ue, "UnityEngine", "Material"));
        let main = call(cam, "get_main", std::ptr::null_mut());
        let eye = if main.is_null() { (f32::NAN, 0.0, 0.0) } else { vec3(call(tr, "get_position", call(comp, "get_transform", main))) };
        let mut args = [m.type_object(ren)];
        let all = m.invoke(m.method(obj, "FindObjectsOfType", 1), std::ptr::null_mut(), &mut args).unwrap_or(std::ptr::null_mut());
        let n = if all.is_null() { 0 } else { unsafe { *all.cast::<u8>().add(12).cast::<u32>() as usize } };
        for i in 0..n {
            let r = unsafe { *all.cast::<u8>().add(16).cast::<P>().add(i) };
            if int(call(ren, "get_isVisible", r)) & 0xff == 0 {
                continue;
            }
            let b = call(ren, "get_bounds", r);
            if b.is_null() {
                continue;
            }
            let b = unsafe { std::slice::from_raw_parts(unboxed(b).cast::<f32>(), 6) };
            let d = [eye.0 - b[0], eye.1 - b[1], eye.2 - b[2]];
            let away = (0..3).map(|k| (d[k].abs() - b[3 + k]).max(0.0).powi(2)).sum::<f32>().sqrt();
            if away.is_nan() || away > near {
                continue;
            }
            let t = call(comp, "get_transform", r);
            let up = call(tr, "get_parent", t);
            let mt = call(ren, "get_sharedMaterial", r);
            let tex = if mt.is_null() { std::ptr::null_mut() } else { call(mat, "get_mainTexture", mt) };
            log!(
                "monstereye near: {away:.1} m {}/{} size {:.1} {:.1} {:.1} material {} texture {}",
                if up.is_null() { "".into() } else { text(call(obj, "get_name", up)) },
                text(call(obj, "get_name", r)),
                b[3] * 2.0, b[4] * 2.0, b[5] * 2.0,
                if mt.is_null() { "none".into() } else { text(call(obj, "get_name", mt)) },
                if tex.is_null() { "NONE".into() } else { text(call(obj, "get_name", tex)) },
            );
        }
    }
    // the sky and fog the scene's triggers set
    {
        let rs = m.class(ue, "UnityEngine", "RenderSettings");
        if std::env::var("WAL_MONSTEREYE_NO_FOG").is_ok_and(|v| v.trim() == "1") {
            let mut off = false;
            let mut a = [(&mut off as *mut bool).cast()];
            m.invoke(m.method(rs, "set_fog", 1), std::ptr::null_mut(), &mut a);
        }
        let fc = call(rs, "get_fogColor", std::ptr::null_mut());
        let fogc = if fc.is_null() { [0f32; 4] } else { unsafe { *fc.cast::<u8>().add(8).cast::<[f32; 4]>() } };
        let mode = int(call(rs, "get_fogMode", std::ptr::null_mut()));
        log!("monstereye probe: fog mode {mode} colour {fogc:?}");
        let sky = call(rs, "get_skybox", std::ptr::null_mut());
        let shader = if sky.is_null() { "-".to_string() } else {
            let s = call(m.class(ue, "UnityEngine", "Material"), "get_shader", sky);
            if s.is_null() { "<no shader>".into() } else { text(call(obj, "get_name", s)) }
        };
        log!(
            "monstereye probe: skybox '{}' shader '{shader}' fog {} density {} start {} end {}",
            if sky.is_null() { "-".into() } else { text(call(obj, "get_name", sky)) },
            int(call(rs, "get_fog", std::ptr::null_mut())) & 0xff,
            float(call(rs, "get_fogDensity", std::ptr::null_mut())),
            float(call(rs, "get_fogStartDistance", std::ptr::null_mut())),
            float(call(rs, "get_fogEndDistance", std::ptr::null_mut())),
        );
    }
    // WAL_MONSTEREYE_PROBE_NAMES: the world positions of the objects with these names
    if let Ok(names) = std::env::var("WAL_MONSTEREYE_PROBE_NAMES") {
        let names: Vec<&str> = names.split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
        let mut args = [m.type_object(tr)];
        let all = m.invoke(m.method(obj, "FindObjectsOfType", 1), std::ptr::null_mut(), &mut args).unwrap_or(std::ptr::null_mut());
        if !all.is_null() {
            let n = unsafe { *all.cast::<u8>().add(12).cast::<u32>() } as usize;
            for i in 0..n {
                let t = unsafe { *all.cast::<u8>().add(16).cast::<P>().add(i) };
                let name = text(call(obj, "get_name", t));
                if names.iter().any(|w| *w == name) {
                    let (x, y, z) = vec3(call(tr, "get_position", t));
                    let parent = call(tr, "get_parent", t);
                    log!("monstereye probe:   object '{name}' (parent '{}') pos ({x:.1} {y:.1} {z:.1})", if parent.is_null() { "-".into() } else { text(call(obj, "get_name", parent)) });
                }
            }
        }
    }
    let cams = call(cam, "get_allCameras", std::ptr::null_mut());
    if cams.is_null() {
        return;
    }
    let n = unsafe { *cams.cast::<u8>().add(12).cast::<u32>() } as usize;
    for i in 0..n.min(8) {
        let c = unsafe { *cams.cast::<u8>().add(16).cast::<P>().add(i) };
        let t = call(comp, "get_transform", c);
        let (x, y, z) = vec3(call(tr, "get_position", t));
        let (rx, ry, rz) = vec3(call(tr, "get_eulerAngles", t));
        log!(
            "monstereye probe:   camera '{}' enabled {} pos ({x:.1} {y:.1} {z:.1}) rot ({rx:.0} {ry:.0} {rz:.0}) mask {:#x} near {} far {} clear {} depth {} fov {}",
            text(call(obj, "get_name", c)),
            int(call(beh, "get_enabled", c)) & 0xff,
            int(call(cam, "get_cullingMask", c)),
            float(call(cam, "get_nearClipPlane", c)),
            float(call(cam, "get_farClipPlane", c)),
            int(call(cam, "get_clearFlags", c)),
            float(call(cam, "get_depth", c)),
            float(call(cam, "get_fieldOfView", c)),
        );
        if i == 0 {
            let mut t = t;
            for _ in 0..12 {
                if t.is_null() {
                    break;
                }
                let (x, y, z) = vec3(call(tr, "get_localPosition", t));
                let (rx, ry, rz) = vec3(call(tr, "get_localEulerAngles", t));
                let (sx, sy, sz) = vec3(call(tr, "get_localScale", t));
                log!(
                    "monstereye probe:     '{}' local ({x:.1} {y:.1} {z:.1}) rot ({rx:.0} {ry:.0} {rz:.0}) scale ({sx:.2} {sy:.2} {sz:.2})",
                    text(call(obj, "get_name", t))
                );
                t = call(tr, "get_parent", t);
            }
        }
    }
    // the guns: each weapon's sight (screen position, radius), whether it can shoot, and the
    // hitframes registered for hits
    {
        let acs = m.image("Assembly-CSharp");
        let wc = m.class(acs, "", "WeaponController");
        let mut args = [m.type_object(wc)];
        let all = m.invoke(m.method(obj, "FindObjectsOfType", 1), std::ptr::null_mut(), &mut args).unwrap_or(std::ptr::null_mut());
        let screen = m.class(ue, "UnityEngine", "Screen");
        let (sw, sh) = (int(call(screen, "get_width", std::ptr::null_mut())), int(call(screen, "get_height", std::ptr::null_mut())));
        let n = if all.is_null() { 0 } else { (unsafe { *all.cast::<u8>().add(12).cast::<u32>() }) as usize };
        let hfm = m.class(acs, "", "BaseHitframeManager");
        let at = m.static_addr(hfm, m.field(hfm, "s_hitframesRemap"));
        let remap = if at.is_null() { std::ptr::null_mut() } else { unsafe { *at.cast::<P>() } };
        let hitframes = if remap.is_null() { -1 } else { int(call(m.class_of(remap), "get_Count", remap)) };
        log!("monstereye probe: screen {sw}x{sh}, {n} weapons, {hitframes} hitframes registered");
        {
            let st = STATES.lock().unwrap();
            log!(
                "monstereye probe: key reads {}, P1 trigger down {} VR ({} {}), launcher trigger held {}",
                KEY_READS.load(Ordering::Relaxed),
                st.players[0].trigger.down,
                st.players[0].vr_x,
                st.players[0].vr_y,
                held(0, Native::Trigger)
            );
        }
        // the hit search itself (Camera.main's projection of the hitframes): over a grid of
        // sight positions, from weapon 0's fire position
        let main = call(cam, "get_main", std::ptr::null_mut());
        let active = {
            let at = m.static_addr(hfm, m.field(hfm, "s_activeHitframeList"));
            let list = if at.is_null() { std::ptr::null_mut() } else { unsafe { *at.cast::<P>() } };
            if list.is_null() { -1 } else { int(call(m.class_of(list), "get_Count", list)) }
        };
        // the weakness groups showing (enabled), with their combat object, and where their
        // first hitframe stands on screen
        {
            let whg = m.class(acs, "", "WeaknessHitframeGroup");
            let mut args = [m.type_object(whg)];
            let groups = m.invoke(m.method(obj, "FindObjectsOfType", 1), std::ptr::null_mut(), &mut args).unwrap_or(std::ptr::null_mut());
            let k = if groups.is_null() { 0 } else { (unsafe { *groups.cast::<u8>().add(12).cast::<u32>() }) as usize };
            let mut shown = Vec::new();
            for i in 0..k {
                let g = unsafe { *groups.cast::<u8>().add(16).cast::<P>().add(i) };
                if int(call(beh, "get_enabled", g)) & 0xff == 0 {
                    continue;
                }
                let co = call(whg, "get_CombatObject", g);
                let (x, y, z) = vec3(call(tr, "get_position", call(comp, "get_transform", g)));
                shown.push(format!(
                    "{} of {} at ({x:.1} {y:.1} {z:.1}) {:.1} s left",
                    text(call(obj, "get_name", g)),
                    if co.is_null() { "-".into() } else { text(call(obj, "get_name", co)) },
                    float(call(whg, "get_RemainSeconds", g))
                ));
            }
            log!("monstereye probe: {k} weakness groups, showing: {}", shown.join("; "));
        }
        let mut grid = String::new();
        if n > 0 && !main.is_null() {
            let w = unsafe { *all.cast::<u8>().add(16).cast::<P>() };
            let (fx, fy, fz) = vec3(call(wc, "get_FirePosition", w));
            let mut fire = [fx, fy, fz];
            let range = float(call(wc, "get_ShotRange", w));
            let mut sq = range * range;
            let search = m.method(hfm, "ComputeNearestIntersectionHitframe", 3);
            let mut hits = 0;
            for gy in 0..9 {
                for gx in 0..16 {
                    let mut circle = [(gx as f32 + 0.5) * sw as f32 / 16.0, (gy as f32 + 0.5) * sh as f32 / 9.0, 60.0f32];
                    let mut args = [fire.as_mut_ptr() as P, circle.as_mut_ptr() as P, &mut sq as *mut f32 as P];
                    let h = m.invoke(search, std::ptr::null_mut(), &mut args).unwrap_or(std::ptr::null_mut());
                    if !h.is_null() {
                        hits += 1;
                        if hits <= 3 {
                            grid += &format!(" ({gx},{gy})={}", text(call(obj, "get_name", h)));
                        }
                    }
                }
            }
            grid = format!("{hits}/144 grid cells hit{grid}");
        }
        // the cut's kind (MONSTER_BATTLE lets the guns shoot) and the main camera's components
        // (CameraEvent answers its clips' events: _ChangeCutType)
        {
            let sm = m.class(acs, "", "StageManager");
            let gps = m.class(acs, "", "GamePlayStage");
            let mut args = [m.type_object(gps)];
            let stages = m.invoke(m.method(obj, "FindObjectsOfType", 1), std::ptr::null_mut(), &mut args).unwrap_or(std::ptr::null_mut());
            let mut sub = -1;
            if !stages.is_null() && unsafe { *stages.cast::<u8>().add(12).cast::<u32>() } > 0 {
                let g = unsafe { *stages.cast::<u8>().add(16).cast::<P>() };
                let off = m.offset(m.field(gps, "m_stageManager"));
                let mgr = if off == 0 { std::ptr::null_mut() } else { unsafe { *g.cast::<u8>().add(off).cast::<P>() } };
                if !mgr.is_null() {
                    sub = int(call(sm, "get_CurrentGameSubStage", mgr));
                }
            }
            log!("monstereye probe: game sub-stage {sub} (MONSTER_BATTLE lets the guns shoot)");
            let mut stage = String::from("?");
            if !main.is_null() {
                let mut args = [m.type_object(comp)];
                let list = m.invoke(m.method(go, "GetComponents", 1), call(comp, "get_gameObject", main), &mut args).unwrap_or(std::ptr::null_mut());
                if !list.is_null() {
                    let k = (unsafe { *list.cast::<u8>().add(12).cast::<u32>() }) as usize;
                    stage = (0..k).map(|i| text(call(obj, "ToString", unsafe { *list.cast::<u8>().add(16).cast::<P>().add(i) }))).collect::<Vec<_>>().join(", ");
                }
            }
            log!("monstereye probe: main camera components: {stage}");
        }
        let (time, clock) = (m.class(ue, "UnityEngine", "Time"), |o: P| if o.is_null() { -1.0 } else { unsafe { *o.cast::<u8>().add(8).cast::<f32>() } });
        let render = m.class(ue, "UnityEngine", "RenderSettings");
        let ambient = call(render, "get_ambientLight", std::ptr::null_mut());
        let ambient = if ambient.is_null() { [0.0; 4] } else { unsafe { *ambient.cast::<u8>().add(8).cast::<[f32; 4]>() } };
        log!(
            "monstereye probe: ambient {ambient:.2?}, fog density {:.3} from {:.2}",
            clock(call(render, "get_fogDensity", std::ptr::null_mut())),
            clock(call(render, "get_fogStartDistance", std::ptr::null_mut()))
        );
        log!(
            "monstereye probe: time {:.2}, scale {:.3}, frame {:.3} s",
            clock(call(time, "get_time", std::ptr::null_mut())),
            clock(call(time, "get_timeScale", std::ptr::null_mut())),
            clock(call(time, "get_deltaTime", std::ptr::null_mut()))
        );
        log!(
            "monstereye probe: Camera.main '{}', {active} active hitframe groups, {grid}",
            if main.is_null() { "none".into() } else { text(call(obj, "get_name", main)) }
        );
        // what the hits reached: hitframes hit (m_lastHitTime set), damage receivers that took
        // damage (m_lastReceiveFrameCount set), by class
        {
            let count_by = |base: &str, field: &str, unset: f32| -> String {
                let class = m.class(acs, "", base);
                let off = m.offset(m.field(class, field));
                let mut args = [m.type_object(class)];
                let all = m.invoke(m.method(obj, "FindObjectsOfType", 1), std::ptr::null_mut(), &mut args).unwrap_or(std::ptr::null_mut());
                if all.is_null() || off == 0 {
                    return format!("{base}: ?");
                }
                let n = (unsafe { *all.cast::<u8>().add(12).cast::<u32>() }) as usize;
                let mut by: std::collections::BTreeMap<String, (u32, u32)> = Default::default();
                for i in 0..n {
                    let o = unsafe { *all.cast::<u8>().add(16).cast::<P>().add(i) };
                    let v = unsafe { *o.cast::<u8>().add(off).cast::<f32>() };
                    let name = text(call(obj, "ToString", o));
                    let class_name = name.rsplit('(').next().unwrap_or("").trim_end_matches(')').to_string();
                    let e = by.entry(class_name).or_default();
                    e.0 += 1;
                    if v != unset {
                        e.1 += 1;
                    }
                }
                format!("{base}: {}", by.iter().map(|(k, (t, h))| format!("{k} {h}/{t}")).collect::<Vec<_>>().join(", "))
            };
            log!("monstereye probe: hit {}", count_by("BaseHitframe", "m_lastHitTime", 0.0));
            log!("monstereye probe: damaged {}", count_by("BaseDamageReceiver", "m_lastReceiveTime", f32::NEG_INFINITY));
        }
        // the weapon manager: the shots' hit search runs in its Update, from the frame its
        // weapons' FireOneShot events marked
        {
            let wm = m.class(acs, "", "WeaponManager");
            let mut args = [m.type_object(wm)];
            let all = m.invoke(m.method(obj, "FindObjectsOfType", 1), std::ptr::null_mut(), &mut args).unwrap_or(std::ptr::null_mut());
            let k = if all.is_null() { 0 } else { (unsafe { *all.cast::<u8>().add(12).cast::<u32>() }) as usize };
            for i in 0..k {
                let w = unsafe { *all.cast::<u8>().add(16).cast::<P>().add(i) };
                let fld = |n: &str| m.offset(m.field(wm, n));
                let ctrls = unsafe { *w.cast::<u8>().add(fld("m_controllers")).cast::<P>() };
                let names = if ctrls.is_null() {
                    "null".to_string()
                } else {
                    (0..2)
                        .map(|j| {
                            let c = unsafe { *ctrls.cast::<u8>().add(16).cast::<P>().add(j) };
                            if c.is_null() { "null".to_string() } else { text(call(obj, "get_name", c)) }
                        })
                        .collect::<Vec<_>>()
                        .join("/")
                };
                log!(
                    "monstereye probe: WeaponManager '{}' enabled {} active {} controllers {names} lastShotFrame {} flags {} frame {}",
                    text(call(obj, "get_name", w)),
                    int(call(m.class(ue, "UnityEngine", "Behaviour"), "get_enabled", w)),
                    int(call(go, "get_activeInHierarchy", call(comp, "get_gameObject", w))),
                    unsafe { *w.cast::<u8>().add(fld("m_lastHitFrameCount")).cast::<i32>() },
                    unsafe { *w.cast::<u8>().add(fld("m_lastHitFrameFlags")).cast::<i32>() },
                    int(call(m.class(ue, "UnityEngine", "Time"), "get_renderedFrameCount", std::ptr::null_mut()))
                );
            }
            if k == 0 {
                log!("monstereye probe: no WeaponManager");
            }
        }
        // the players (PlayerManager's): a hit counts only for a live player
        let pc = m.class(acs, "", "PlayerController");
        let pm = m.class(acs, "", "PlayerManager");
        for i in 0..2i32 {
            let mut idx = [&i as *const i32 as P];
            let p = m.invoke(m.method(pm, "GetPlayer", 1), std::ptr::null_mut(), &mut idx).unwrap_or(std::ptr::null_mut());
            if p.is_null() {
                log!("monstereye probe:   player {i}: none (no PlayerManager?)");
                continue;
            }
            log!(
                "monstereye probe:   player {i}: state {} alive {} inGame {} EP {:.0}",
                int(call(pc, "get_CurrentState", p)),
                int(call(pc, "get_IsAlive", p)) & 0xff,
                int(call(pc, "get_IsInGame", p)) & 0xff,
                float(call(pc, "get_EP", p)),
            );
        }
        for i in 0..n {
            let w = unsafe { *all.cast::<u8>().add(16).cast::<P>().add(i) };
            let pos = call(wc, "get_SightScreenPosition", w);
            let (px, py) = if pos.is_null() { (f32::NAN, f32::NAN) } else { let v = unboxed(pos).cast::<f32>(); unsafe { (*v, *v.add(1)) } };
            let (fx, fy, fz) = vec3(call(wc, "get_FirePosition", w));
            log!(
                "monstereye probe:   weapon {} controller {} enabled {} canShot {} shotting {} state {} sight ({px:.0} {py:.0}) r {:.1} range {:.1} fire ({fx:.1} {fy:.1} {fz:.1})",
                text(call(obj, "get_name", w)),
                int(call(wc, "get_ControllerIndex", w)),
                int(call(beh, "get_enabled", w)) & 0xff,
                int(call(wc, "get_CanShot", w)) & 0xff,
                int(call(wc, "get_IsShotting", w)) & 0xff,
                int(call(wc, "get_CurrentState", w)),
                float(call(wc, "get_SightScreenRadius", w)),
                float(call(wc, "get_ShotRange", w)),
            );
        }
    }
}

// --- motionlib: the cabinet's dual (depth + infrared) camera, read for the body-motion QTEs
// (hands up, head left/right, swim, slap). No camera: both report fine, and a motion is the
// player's action button held (DetectAction(player, mode)); a slap, one a press.

/// `QTEInputType.DUALCAMERA_HAND_SLAP`: the punches of Stage 3's two bats.
const HAND_SLAP: i32 = 0x16;

extern "system" fn detect_action(player: i32, mode: i32) -> Bool {
    static WAS: [AtomicBool; PLAYERS] = [const { AtomicBool::new(false) }; PLAYERS];
    let p = usize::try_from(player).unwrap_or(0).min(PLAYERS - 1);
    let on = held(p, Native::Action);
    let pressed = on && !WAS[p].swap(on, Ordering::Relaxed);
    WAS[p].store(on, Ordering::Relaxed);
    if mode != HAND_SLAP {
        return on as Bool;
    }
    // a punch a press (a tenth of a second held filled the whole meter), shown on the bat
    if pressed {
        punch(p as i32);
    }
    pressed as Bool
}

/// A punch landed: the bat's hurt move, the hit's burst, shake and sound
/// (`PunchController.OnXtionAddCount`). The game only plays them for its older motion sensor's
/// count (`XtionManager`), which never comes with the dual camera; `m_addCount` asks for one.
fn punch(player: i32) {
    let Some(m) = wal_payload_common::mono::mono() else { return };
    let ue = m.image("UnityEngine");
    let class = m.class(m.image("Assembly-CSharp"), "", "PunchController");
    if class.is_null() {
        return;
    }
    let enabled = m.method(m.class(ue, "UnityEngine", "Behaviour"), "get_enabled", 0);
    let at = |name: &str| m.offset(m.field(class, name));
    let (id, add, particles) = (at("m_playerId"), at("m_addCount"), at("m_particleSystem"));
    for o in objects_of(m, class) {
        let on = m.invoke(enabled, o, &mut []).is_some_and(|b| !b.is_null() && unsafe { *b.cast::<u8>().add(wal_payload_common::mono::BOXED) } != 0);
        let o = o.cast::<u8>();
        // (started: its burst found; the models' second, empty PunchController left alone)
        if on && unsafe { *o.add(id).cast::<i32>() == player && !(*o.add(particles).cast::<*const u8>()).is_null() } {
            unsafe { *o.add(add) = 1 };
        }
    }
}

/// A managed string's text (empty for null).
fn managed_text(s: *mut std::ffi::c_void) -> String {
    if s.is_null() {
        return String::new();
    }
    let s = s.cast::<u8>();
    unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(s.add(12).cast::<u16>(), (*s.add(8).cast::<i32>()).max(0) as usize)) }
}

/// Every active object of the component `class`.
fn objects_of(m: &wal_payload_common::mono::Mono, class: *mut std::ffi::c_void) -> Vec<*mut std::ffi::c_void> {
    let object = m.class(m.image("UnityEngine"), "UnityEngine", "Object");
    let mut args = [m.type_object(class)];
    let all = m.invoke(m.method(object, "FindObjectsOfType", 1), std::ptr::null_mut(), &mut args).unwrap_or(std::ptr::null_mut());
    if all.is_null() {
        return Vec::new();
    }
    let n = unsafe { *all.cast::<u8>().add(12).cast::<u32>() } as usize;
    (0..n).map(|i| unsafe { *all.cast::<u8>().add(16).cast::<*mut std::ffi::c_void>().add(i) }).filter(|o| !o.is_null()).collect()
}

/// Stage 3's tunnel (the bats): nearly black on the cabinet, lit by the shots. Its scene has a
/// white ambient light, 78 lamps and no lightmap to darken it. Dimmed for the two bats' punches
/// (Cut03-2); for the flock (Cut04) darker, the lamps too, each burst of shots flashing it warm.
/// Known by its fog (only Scene03's settings have these values) and the camera's clip; back to
/// the scene's own light after them (Cut05 fights outside with the same settings).
fn tunnel_light() {
    const FOG: (f32, f32) = (0.015, 72.67);
    const PUNCHES: [f32; 3] = [0.50, 0.52, 0.58];
    const FLOCK: [f32; 3] = [0.20, 0.22, 0.28];
    const FLASH: [f32; 3] = [1.30, 0.95, 0.52];
    const LAMPS: f32 = 0.3;
    /// The train's headlight in Cut04 (it lights nearly all there): its share between the
    /// shots, and what a shot adds.
    const HEAD: (f32, f32) = (0.40, 0.85);
    /// Between two flashes of a held trigger, and a flash's fading time (s).
    const EVERY: f32 = 0.2;
    const FADE: f32 = 0.055;
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Cut {
        Other,
        Punches,
        Flock,
    }
    struct Light {
        checked: std::time::Instant,
        cut: Cut,
        flash: f32,
        flashed: std::time::Instant,
        frame: std::time::Instant,
        /// The scene's lamps by instance: their own intensity.
        lamps: std::collections::HashMap<i32, f32>,
        /// The headlight (pinned) and its own intensity.
        head: Option<(usize, f32)>,
    }
    static LIGHT: Mutex<Option<Light>> = Mutex::new(None);
    let Some(m) = wal_payload_common::mono::mono() else { return };
    let ue = m.image("UnityEngine");
    let render = m.class(ue, "UnityEngine", "RenderSettings");
    let null = std::ptr::null_mut();
    let float = |method, this| {
        let v = m.invoke(method, this, &mut []).unwrap_or(null);
        if v.is_null() { 0.0 } else { unsafe { *v.cast::<u8>().add(wal_payload_common::mono::BOXED).cast::<f32>() } }
    };
    let ambient = |mut color: [f32; 4]| m.invoke(m.method(render, "set_ambientLight", 1), null, &mut [color.as_mut_ptr().cast()]);
    let now = std::time::Instant::now();
    let mut guard = LIGHT.lock().unwrap();
    let light = guard.get_or_insert_with(|| Light {
        checked: now - Duration::from_secs(1),
        cut: Cut::Other,
        flash: 0.0,
        flashed: now - Duration::from_secs(1),
        frame: now,
        lamps: Default::default(),
        head: None,
    });
    if now - light.checked >= Duration::from_millis(50) {
        light.checked = now;
        let tunnel = (float(m.method(render, "get_fogDensity", 0), null) - FOG.0).abs() < 1e-4
            && (float(m.method(render, "get_fogStartDistance", 0), null) - FOG.1).abs() < 0.05;
        // the clip the camera plays (a cut's objects are there before it starts)
        let camera = m.invoke(m.method(m.class(ue, "UnityEngine", "Camera"), "get_main", 0), null, &mut []).unwrap_or(null);
        let animation = if camera.is_null() || !tunnel {
            null
        } else {
            m.invoke(m.method(m.class(ue, "UnityEngine", "Component"), "get_animation", 0), camera, &mut []).unwrap_or(null)
        };
        let is_playing = m.method(m.class(ue, "UnityEngine", "Animation"), "IsPlaying", 1);
        let plays = |clips: &[&str]| {
            !animation.is_null()
                && clips.iter().any(|clip| {
                    m.invoke(is_playing, animation, &mut [m.string(clip)])
                        .is_some_and(|b| !b.is_null() && unsafe { *b.cast::<u8>().add(wal_payload_common::mono::BOXED) } != 0)
                })
        };
        let cut = if !tunnel || plays(&["cam3_05-0_cutscene", "cam3_05_battle", "cam3_05_battleClone"]) {
            Cut::Other
        } else if plays(&["cam3_04_battle"]) {
            Cut::Flock
        } else if plays(&["cam3_03-1_cutscene", "cam3_03-2_cutscene", "cam3_03-2_qte", "cam3_03-2s_qte", "cam3_03-2f_qte"]) {
            Cut::Punches
        } else {
            light.cut
        };
        if cut != light.cut {
            if let Some((o, own)) = light.head.take() {
                set_light(m, o as *mut _, own);
            }
            log!("monstereye: tunnel light {:?} -> {cut:?}", light.cut);
            let (lamp, component) = (m.class(ue, "UnityEngine", "Light"), m.class(ue, "UnityEngine", "Object"));
            let mut n = 0;
            let transform = m.class(ue, "UnityEngine", "Transform");
            for o in if tunnel { objects_of(m, lamp) } else { Vec::new() } {
                let at = m.invoke(m.method(m.class(ue, "UnityEngine", "Component"), "get_transform", 0), o, &mut []).unwrap_or(null);
                let root = if at.is_null() { null } else { m.invoke(m.method(transform, "get_root", 0), at, &mut []).unwrap_or(null) };
                let name = if root.is_null() { null } else { m.invoke(m.method(component, "get_name", 0), root, &mut []).unwrap_or(null) };
                match managed_text(name).as_str() {
                    "Scene03" => {}
                    "Stage3" if cut == Cut::Flock => {
                        light.head = Some((m.pin(o) as usize, float(m.method(lamp, "get_intensity", 0), o)));
                        continue;
                    }
                    _ => continue,
                }
                let id = m.invoke(m.method(component, "GetInstanceID", 0), o, &mut []).unwrap_or(null);
                if id.is_null() {
                    continue;
                }
                let id = unsafe { *id.cast::<u8>().add(wal_payload_common::mono::BOXED).cast::<i32>() };
                let own = *light.lamps.entry(id).or_insert_with(|| float(m.method(lamp, "get_intensity", 0), o));
                set_light(m, o, if cut == Cut::Flock { own * LAMPS } else { own });
                n += 1;
            }
            log!("monstereye: tunnel light: {n} lamps, headlight {:?}", light.head.map(|h| h.1));
            if tunnel && cut == Cut::Other {
                ambient([1.0; 4]);
            }
            if !tunnel {
                light.lamps.clear();
            }
            light.cut = cut;
        }
        if cut == Cut::Flock && (now - light.flashed).as_secs_f32() >= EVERY {
            let class = m.class(m.image("Assembly-CSharp"), "", "WeaponController");
            let shooting = m.offset(m.field(class, "m_isShotting"));
            if objects_of(m, class).iter().any(|o| unsafe { *o.cast::<u8>().add(shooting) } != 0) {
                (light.flash, light.flashed) = (1.0, now);
            }
        }
    }
    let gone = (now - light.frame).as_secs_f32();
    light.frame = now;
    let dim = match light.cut {
        Cut::Other => return,
        Cut::Punches => PUNCHES,
        Cut::Flock => FLOCK,
    };
    light.flash *= (-gone / FADE).exp();
    let k = light.flash;
    ambient([dim[0] + FLASH[0] * k, dim[1] + FLASH[1] * k, dim[2] + FLASH[2] * k, 1.0]);
    if let Some((o, own)) = light.head {
        set_light(m, o as *mut _, own * (HEAD.0 + HEAD.1 * k));
    }
}

fn set_light(m: &wal_payload_common::mono::Mono, light: *mut std::ffi::c_void, mut intensity: f32) {
    let class = m.class(m.image("UnityEngine"), "UnityEngine", "Light");
    m.invoke(m.method(class, "set_intensity", 1), light, &mut [(&mut intensity as *mut f32).cast()]);
}

extern "system" fn depth_threshold() -> i32 {
    1000
}

extern "system" fn void4(_: i32, _: i32, _: i32, _: i32) {}

fn motion_lib(name: &str) -> Option<usize> {
    let f = |p: *const ()| Some(p as usize);
    match name {
        "Init" | "ReadFrame" | "CheckCameraPosition" | "Calibration" | "DepthFrameQuality" => f(true0 as *const ()),
        "SetAction" | "CalibrationInit" | "CalibrationReadFrame" => f(true1 as *const ()),
        // 0: both cameras found
        "CheckTwoCamera" => f(zero0 as *const ()),
        "DetectAction" => f(detect_action as *const ()),
        "GetDepthThreshold" => f(depth_threshold as *const ()),
        "ResetAction" | "ResetFrame" | "Stop" | "CalibrationStop" | "DisableOpticalFlow" | "EnableOpticalFlow" => f(void0 as *const ()),
        "PrintResult" | "SaveDepthThreshold" | "CalibrationGetFrame" => f(void1 as *const ()),
        // the camera picture (operator test page): left as the game cleared it
        "GetCameraFrame" => f(void4 as *const ()),
        _ => None,
    }
}

// --- debugging: the managed methods Unity invokes (WAL_MONO_INVOKE_TRACE=1), each once
static INVOKE_ORIG: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static INVOKED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static EVENT_TRACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn mono_fn(name: &std::ffi::CStr) -> Option<usize> {
    let mono = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(windows_sys::w!("mono.dll")) };
    (!mono.is_null())
        .then(|| unsafe { windows_sys::Win32::System::LibraryLoader::GetProcAddress(mono, name.as_ptr().cast()) })
        .flatten()
        .map(|f| f as usize)
}

extern "C" fn traced_invoke(method: usize, obj: usize, params: usize, exc: usize) -> usize {
    let first = {
        let mut seen = INVOKED.lock().unwrap();
        !seen.contains(&method) && {
            seen.push(method);
            true
        }
    };
    // WAL_MONO_INVOKE_TRACE=2: also every animation event of the trigger and combat kinds,
    // with its string and the clip time (_TriggerConditionMeet, _ShowWeaknessHitframeGroup...)
    if EVENT_TRACE.load(Ordering::Relaxed) && params != 0 {
        if let Some(f) = mono_fn(c"mono_method_get_name") {
            let get: extern "C" fn(usize) -> *const std::ffi::c_char = unsafe { std::mem::transmute(f) };
            let n = get(method);
            let name = if n.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(n) }.to_string_lossy().into_owned() };
            if ["_Trigger", "_ShowWeakness", "_AttackPlayer", "_FlockAttack", "_ActiveCombatPath"].iter().any(|k| name.starts_with(k)) {
                if let Some(m) = wal_payload_common::mono::mono() {
                    let evt = unsafe { *(params as *const *mut std::ffi::c_void) };
                    let ev = m.class(m.image("UnityEngine"), "UnityEngine", "AnimationEvent");
                    let s = m.invoke(m.method(ev, "get_stringParameter", 0), evt, &mut []).unwrap_or(std::ptr::null_mut());
                    let t = m.invoke(m.method(ev, "get_time", 0), evt, &mut []).unwrap_or(std::ptr::null_mut());
                    let time = if t.is_null() { f32::NAN } else { unsafe { *t.cast::<u8>().add(8).cast::<f32>() } };
                    log!("event {name} '{}' at {time:.2}", if s.is_null() {
                        String::new()
                    } else {
                        unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(s.cast::<u8>().add(12).cast::<u16>(), (*s.cast::<u8>().add(8).cast::<i32>()).max(0) as usize)) }
                    });
                }
            }
        }
    }
    if first {
        if let Some(f) = mono_fn(c"mono_method_full_name") {
            let full: extern "C" fn(usize, i32) -> *const std::ffi::c_char = unsafe { std::mem::transmute(f) };
            let n = full(method, 1);
            if !n.is_null() {
                log!("invoke: {}", unsafe { std::ffi::CStr::from_ptr(n) }.to_string_lossy());
            }
        }
    }
    let orig: extern "C" fn(usize, usize, usize, usize) -> usize = unsafe { std::mem::transmute(INVOKE_ORIG.load(Ordering::Relaxed)) };
    orig(method, obj, params, exc)
}

fn invoke_trace() {
    EVENT_TRACE.store(std::env::var("WAL_MONO_INVOKE_TRACE").is_ok_and(|v| v.trim() == "2"), Ordering::Relaxed);
    let at = loop {
        if let Some(f) = mono_fn(c"mono_runtime_invoke") {
            break f;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    match unsafe { wal_payload_common::patches::detour(at, &[0x55, 0x8b, 0xec, 0x53, 0x56, 0x57], traced_invoke as *const () as usize) } {
        Some(o) => {
            INVOKE_ORIG.store(o, Ordering::Relaxed);
            log!("monstereye: mono_runtime_invoke traced");
        }
        None => log!("monstereye: mono_runtime_invoke not traced (other prologue)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout() {
        // the game's HunterKeyStateBuffer: 2 x (2 ints + 2 x 4 bytes) + 4 x 4 bytes
        assert_eq!(std::mem::size_of::<KeyStates>(), 48);
        // A36Info: 4 ints, 3 bytes (padded), 2 ints, a BOOL
        assert_eq!(std::mem::size_of::<A36Info>(), 32);
    }

    #[test]
    fn edges() {
        let mut k = KeyState::default();
        k.update(true);
        assert_eq!((k.down, k.up, k.pressed, k.released), (1, 0, 1, 0));
        k.update(true);
        assert_eq!((k.down, k.up, k.pressed, k.released), (1, 0, 0, 0));
        k.update(false);
        assert_eq!((k.down, k.up, k.pressed, k.released), (0, 1, 0, 1));
    }

    #[test]
    fn calibration() {
        assert_eq!(vr((0.0, 0.0)), (4000, 100));
        assert_eq!(vr((1.0, 1.0)), (100, 4000));
        assert_eq!(vr((0.5, 0.5)), (2050, 2050));
    }
}
