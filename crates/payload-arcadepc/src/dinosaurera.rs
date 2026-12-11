//! Dinosaur Era (Coastal Amusements / Boys, `DinosaurEra.exe`, Unity 5.6, Mono, 32-bit): the
//! "Boys" water gun cabinet, `WAL_ARCADEPC_BOARD=dinosaurera`, x86 build.
//!
//! The dump came with a community PC mod, removed from it: `DinosaurPC.dll` (keyboard and mouse
//! controls, a DemulShooter bridge), `DinosaurOutputs.dll`, DemulShooter and an AutoHotkey
//! launcher. Its `Assembly-CSharp.dll` (the mod's copy without the outputs calls) still calls
//! `DinosaurPC` in place of the game's own code, which it deleted. Mono compiles a method at its
//! first call: the payload rewrites those methods' IL before the first scene (a thread attached
//! to Mono once `Assembly-CSharp` is loaded), each checked against the expected bytes:
//!
//! - `BootLoaderBuilder.OnEnable`: `DinosaurPC.Initialize` gone (the scene `RootGame` loaded
//!   at once, as the mod did: no wait for the board's HID ids, the board layout the dump's
//!   `Uart/*.ini`, `UartSetting_2`'s).
//! - `UartToolsCreator.CreateTools(GameObject)`: the game's own `UsbUartCommunication` added to
//!   the object and started (`InitCommunication`), replaced by the payload's ([`Mono::replace`],
//!   `NoInlining`). It polls `TOPUSB.dll`'s `USB_Routine`, the payload's: 32-byte frames, `AA`
//!   first, the complement of the 31 bytes' sum last, the inputs at their
//!   `Uart_ReadSetting.ini` places (byte, bit 8..1 from the high bit, length): the operator's
//!   keys (`EnterMenuButton`, `MenuUp/Down/Left/RightButton`, `InsetCoinButton`), each player's
//!   `Coin<n>` and `StartButton<n>`, the water levels `LowWater` / `NormalWater` set (as the
//!   mod's board did: no water warning). The PC's frames (`Uart_WriteSetting.ini`) go to the
//!   network outputs (`WAL_OUTPUTS`): `StartButtonLight<n>` `Pn_LmpStart`, `GunLight<n>`
//!   `Pn_LmpGun`, `ShakeMotor<n>` `Pn_GunMotor` (and `Pn_GunRecoil`, `Pn_CtmRecoil` while it
//!   runs), the others by their own names.
//! - The guns' triggers: the board layout has no trigger (`ShootButton<n>`, absent: never
//!   pressed); every button's input also asks its debug key (`HandleKeyboardInput.ReceiveInput`,
//!   `SoftDebugKey`: start A S D F, trigger Z X C V), replaced by the payload's: that player's
//!   start or trigger.
//! - The aim: `ADMapTools.UpdateAD` (each frame, each player) replaced by the payload's: the
//!   player's gun on the picture as `Percent` (-1..1, y up). `GetCameraPosi(Camera)` (a
//!   `Vector2`, the gun's place in screen pixels) calls `GetUartData()` (only the operator's
//!   calibration menu shows it otherwise), its IL rewritten to `((Percent + 1) / 2) * Screen`
//!   size.
//! - The HASP retool page (`BoysFrameworkTools`' `RetoolHandle`): `HaspRetoolBuilder.Handle`
//!   not started, `IsFinish` taken as true. `DinosaurPC.CoinDown` (coins from the keyboard) and
//!   `NeverMouse` (the debug auto fire) answer false.
//! - Free play (`WAL_FREEPLAY`): `GameSetting.IsFreePlay` (the operator menu's
//!   `Value_FreeGame`) answers the option.
//!
//! - Crosshairs (`WAL_CROSSHAIR`, on by default: the game draws no sight): the common
//!   crosshairs' pictures (`WAL_CROSSHAIR_STYLE`, `_SIZE`, `_P1`..`_P4` PNG images, `_TINT`)
//!   over the Direct3D 11 picture (`crosshair::init_d3d11`), four players.
//!
//! Natives: `trigger start coin` (each player), `menu service up down left right` (the
//! operator's).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::mono::{self, Mono, P, mono};
use wal_payload_common::{gun, input, log, mono_imports, outputs};

const PLAYERS: usize = 4;
const FRAME: usize = 32;
const UART_DIR: &str = "DinosaurEra_Data/StreamingAssets/BackstageSetting/Uart";

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Trigger,
    Start,
    Coin,
    /// An operator's key: its `Uart_ReadSetting.ini` command.
    Key(&'static str),
}

const NATIVES: &[(&str, Native)] = &[
    ("trigger", Native::Trigger),
    ("start", Native::Start),
    ("coin", Native::Coin),
    ("menu", Native::Key("EnterMenuButton")),
    ("service", Native::Key("InsetCoinButton")),
    ("up", Native::Key("MenuUpButton")),
    ("down", Native::Key("MenuDownButton")),
    ("left", Native::Key("MenuLeftButton")),
    ("right", Native::Key("MenuRightButton")),
];

const DEFAULTS: &[(&str, &str)] = &[
    ("b1", "trigger"),
    ("start", "start"),
    ("coin", "coin"),
    ("test", "menu"),
    ("service", "service"),
    ("up", "up"),
    ("down", "down"),
    ("left", "left"),
    ("right", "right"),
];

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

// The board's layout

/// A command's place in a frame: byte, first bit (8 the high bit), length in bits.
#[derive(Clone, Copy)]
struct Place {
    byte: usize,
    bit: u32,
    len: u32,
}

/// The commands of a `Uart_*Setting.ini` (tab separated, a header line).
fn layout(file: &str) -> Vec<(String, Place)> {
    let path = format!("{UART_DIR}/{file}");
    let Ok(bytes) = std::fs::read(&path) else {
        log!("dinosaurera: {path} not found");
        return Vec::new();
    };
    String::from_utf8_lossy(&bytes)
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut f = line.split('\t');
            let name = f.next()?.trim().trim_start_matches('\u{feff}').to_string();
            let mut n = || f.next()?.trim().parse::<u32>().ok();
            let (byte, bit, len) = (n()?, n()?, n()?);
            ((1..FRAME as u32).contains(&byte) && (1..=8).contains(&bit) && len > 0).then_some((name, Place { byte: byte as usize, bit, len }))
        })
        .collect()
}

fn read_layout() -> &'static [(String, Place)] {
    static L: OnceLock<Vec<(String, Place)>> = OnceLock::new();
    L.get_or_init(|| layout("Uart_ReadSetting.ini"))
}

fn write_layout() -> &'static [(String, Place)] {
    static L: OnceLock<Vec<(String, Place)>> = OnceLock::new();
    L.get_or_init(|| layout("Uart_WriteSetting.ini"))
}

/// `value` written at `place` (the game's `UartReadBitData.GetData` the other way: high bits
/// first, from `bit` down, then the next byte's bit 8).
fn put(frame: &mut [u8; FRAME], place: Place, value: u32) {
    let (mut byte, mut bit) = (place.byte, place.bit);
    for k in (0..place.len).rev() {
        if byte >= FRAME - 1 {
            return;
        }
        let mask = 1u8 << (bit - 1);
        if (value >> k) & 1 != 0 {
            frame[byte] |= mask;
        } else {
            frame[byte] &= !mask;
        }
        bit -= 1;
        if bit == 0 {
            byte += 1;
            bit = 8;
        }
    }
}

/// The value at `place` of the PC's frame.
fn get(frame: &[u8], place: Place) -> u32 {
    let (mut byte, mut bit, mut v) = (place.byte, place.bit, 0u32);
    for _ in 0..place.len.min(32) {
        let b = frame.get(byte).copied().unwrap_or(0);
        v = (v << 1) | ((b >> (bit - 1)) & 1) as u32;
        bit -= 1;
        if bit == 0 {
            byte += 1;
            bit = 8;
        }
    }
    v
}

fn set_command(frame: &mut [u8; FRAME], name: &str, value: u32) {
    if let Some((_, place)) = read_layout().iter().find(|(n, _)| n == name) {
        put(frame, *place, value);
    }
}

// The board

static FRAMES: AtomicU8 = AtomicU8::new(0);

/// The board's frame: the inputs now.
fn frame() -> [u8; FRAME] {
    let mut f = [0u8; FRAME];
    f[0] = 0xAA;
    set_command(&mut f, "LowWater", 1);
    set_command(&mut f, "NormalWater", 1);
    for player in 0..PLAYERS {
        map().for_each_pressed(&input(player), |n| match n {
            Native::Start => set_command(&mut f, &format!("StartButton{player}"), 1),
            Native::Coin => set_command(&mut f, &format!("Coin{player}"), 1),
            Native::Key(key) if player == 0 => set_command(&mut f, key, 1),
            _ => {}
        });
    }
    f[30] = FRAMES.fetch_add(1, Ordering::Relaxed);
    f[31] = !f[..31].iter().fold(0u8, |a, b| a.wrapping_add(*b));
    f
}

/// The PC's frame to the network outputs.
fn outputs_of(w: &[u8]) {
    for (name, place) in write_layout() {
        let value = get(w, *place) as i32;
        let player = |prefix: &str| name.strip_prefix(prefix).and_then(|n| n.parse::<usize>().ok()).filter(|n| *n < PLAYERS).map(|n| n + 1);
        if let Some(n) = player("StartButtonLight") {
            outputs::set(&format!("P{n}_LmpStart"), value);
        } else if let Some(n) = player("GunLight") {
            outputs::set(&format!("P{n}_LmpGun"), value);
        } else if let Some(n) = player("ShakeMotor") {
            outputs::set(&format!("P{n}_GunMotor"), value);
            outputs::set(&format!("P{n}_GunRecoil"), (value > 0) as i32);
            outputs::set(&format!("P{n}_CtmRecoil"), (value > 0) as i32);
        } else if !name.starts_with("MCU") {
            outputs::set(name, value);
        }
    }
}

/// `TOPUSB.USB_Routine(write, read, vendor, product, length, handle)` (stdcall): one exchange,
/// 1 when the board answered.
unsafe extern "system" fn usb_routine(write: *const u8, read: *mut u8, _vendor: i32, _product: i32, length: i32, handle: *mut i32) -> i32 {
    let n = (length.max(0) as usize).min(FRAME);
    if !handle.is_null() {
        unsafe { *handle = 1 };
    }
    if !write.is_null() && n == FRAME && outputs::enabled() {
        outputs_of(unsafe { std::slice::from_raw_parts(write, n) });
    }
    if !read.is_null() {
        let f = frame();
        unsafe { std::ptr::copy_nonoverlapping(f.as_ptr(), read, n) };
    }
    1
}

unsafe extern "system" fn close_usb(_handle: i32) {}

fn resolve(name: &str, module: &str) -> Option<usize> {
    match (module, name) {
        ("topusb.dll", "USB_Routine") => Some(usb_routine as *const () as usize),
        ("topusb.dll", "CloseUSB") => Some(close_usb as *const () as usize),
        _ => None,
    }
}

// The replaced methods (Mono's x86 managed calls: arguments on the stack, the caller pops)

/// `ADMapTools`' `PlayerID` and `Percent` offsets; `HandleKeyboardInput.SoftKey`'s.
static PLAYER_ID: AtomicUsize = AtomicUsize::new(0);
static PERCENT: AtomicUsize = AtomicUsize::new(0);
static SOFT_KEY: AtomicUsize = AtomicUsize::new(0);
/// `UsbUartCommunication`'s class, `GameObject.AddComponent(Type)`, `InitCommunication`.
static USB_CLASS: AtomicUsize = AtomicUsize::new(0);
static ADD_COMPONENT: AtomicUsize = AtomicUsize::new(0);
static INIT_COMMUNICATION: AtomicUsize = AtomicUsize::new(0);

/// `ADMapTools.UpdateAD()`: the player's gun as `Percent` (-1..1 from the picture's center, y
/// up).
extern "C" fn update_ad(this: *mut u8) {
    if this.is_null() {
        return;
    }
    let player = unsafe { mono::read::<i32>(this, PLAYER_ID.load(Ordering::Relaxed)) };
    if !(0..PLAYERS as i32).contains(&player) {
        return;
    }
    if let Some((x, y)) = gun::gun_of_player_in_picture(player as usize) {
        let at = PERCENT.load(Ordering::Relaxed);
        unsafe {
            mono::write::<f32>(this, at, x.clamp(0.0, 1.0) * 2.0 - 1.0);
            mono::write::<f32>(this, at + 4, 1.0 - y.clamp(0.0, 1.0) * 2.0);
        }
    }
}

/// `HandleKeyboardInput.ReceiveInput()`: its debug key (`SoftDebugKey`'s Unity `KeyCode`s:
/// start A S D F, trigger Z X C V) as that player's start or trigger.
extern "C" fn receive_input(this: *mut u8) -> i32 {
    const STARTS: [i32; PLAYERS] = [97, 115, 100, 102];
    const TRIGGERS: [i32; PLAYERS] = [122, 120, 99, 118];
    if this.is_null() {
        return 0;
    }
    let key = unsafe { mono::read::<i32>(this, SOFT_KEY.load(Ordering::Relaxed)) };
    let (wanted, player) = if let Some(p) = STARTS.iter().position(|k| *k == key) {
        (Native::Start, p)
    } else if let Some(p) = TRIGGERS.iter().position(|k| *k == key) {
        (Native::Trigger, p)
    } else {
        return 0;
    };
    let mut pressed = false;
    map().for_each_pressed(&input(player), |n| pressed |= n == wanted);
    pressed as i32
}

/// `UartToolsCreator.CreateTools(GameObject)`: the game's USB board component, started.
extern "C" fn create_tools(object: P) -> P {
    let Some(m) = mono() else { return std::ptr::null_mut() };
    let class = USB_CLASS.load(Ordering::Relaxed) as P;
    let mut args = [m.type_object(class)];
    let Some(tools) = m.invoke(ADD_COMPONENT.load(Ordering::Relaxed) as P, object, &mut args).filter(|t| !t.is_null()) else {
        log!("dinosaurera: AddComponent(UsbUartCommunication) failed");
        return std::ptr::null_mut();
    };
    if m.invoke(INIT_COMMUNICATION.load(Ordering::Relaxed) as P, tools, &mut []).is_none() {
        log!("dinosaurera: UsbUartCommunication.InitCommunication failed");
    }
    log!("dinosaurera: the board (UsbUartCommunication, TOPUSB) started");
    tools
}

// The IL

/// `from` (found once) replaced by `to` (as long) in `il`.
fn patch_bytes(il: &mut [u8], from: &[u8], to: &[u8]) -> bool {
    debug_assert_eq!(from.len(), to.len());
    let mut found = il.windows(from.len()).enumerate().filter(|(_, w)| *w == from).map(|(i, _)| i);
    match (found.next(), found.next()) {
        (Some(at), None) => {
            il[at..at + to.len()].copy_from_slice(to);
            true
        }
        _ => false,
    }
}

/// A body without exception clauses rewritten whole: `nop`s, then `tail`.
fn rewrite(il: &mut [u8], tail: &[u8]) -> bool {
    if il.len() < tail.len() {
        return false;
    }
    il.fill(0x00);
    let n = il.len();
    il[n - tail.len()..].copy_from_slice(tail);
    true
}

/// `method`'s IL (namespace, class, name, arguments) given to `f`, logged.
fn il(m: &Mono, image: P, (namespace, class, name, args): (&str, &str, &str, i32), what: &str, f: impl FnOnce(&mut [u8]) -> bool) -> bool {
    let ok = m.il_code(m.method(m.class(image, namespace, class), name, args)).is_some_and(f);
    log!("dinosaurera: {class}.{name}: {}", if ok { what } else { "not the expected code, unchanged" });
    ok
}

/// `DinosaurPC`'s member references (`call` and its token).
const INITIALIZE: [u8; 5] = [0x28, 0x93, 0x08, 0x00, 0x0A];
const NEVER_MOUSE: [u8; 6] = [0x17, 0x28, 0xC0, 0x08, 0x00, 0x0A];
const AIM: [u8; 5] = [0x28, 0x06, 0x09, 0x00, 0x0A];
const AIM_PIXEL: [u8; 5] = [0x28, 0x07, 0x09, 0x00, 0x0A];
const HELD: [u8; 5] = [0x28, 0x0B, 0x09, 0x00, 0x0A];
const LICENSE_READY: [u8; 5] = [0x28, 0x2C, 0x0B, 0x00, 0x0A];
const COIN_DOWN: [u8; 5] = [0x28, 0x34, 0x0B, 0x00, 0x0A];
const CREATE_TRANSPORT: [u8; 5] = [0x28, 0xD0, 0x0B, 0x00, 0x0A];

/// `ADMapTools.GetUartData()`'s new body (78 bytes, its local 0 a `Vector2`): the gun's place
/// in screen pixels, `((Percent + 1) * 0.5) * Screen.width / height`.
const SCREEN_POSITION: [u8; 78] = [
    0x00, 0x00, // nop nop
    0x12, 0x00, // ldloca.s 0
    0x02, 0x7C, 0xE0, 0x0D, 0x00, 0x04, // ldarg.0, ldflda Percent
    0x7B, 0x89, 0x01, 0x00, 0x0A, // ldfld Vector2::x
    0x22, 0x00, 0x00, 0x80, 0x3F, 0x58, // ldc.r4 1, add
    0x22, 0x00, 0x00, 0x00, 0x3F, 0x5A, // ldc.r4 0.5, mul
    0x28, 0x81, 0x07, 0x00, 0x0A, 0x6B, 0x5A, // Screen.get_width, conv.r4, mul
    0x7D, 0x89, 0x01, 0x00, 0x0A, // stfld Vector2::x
    0x12, 0x00, // ldloca.s 0
    0x02, 0x7C, 0xE0, 0x0D, 0x00, 0x04, // ldarg.0, ldflda Percent
    0x7B, 0x8A, 0x01, 0x00, 0x0A, // ldfld Vector2::y
    0x22, 0x00, 0x00, 0x80, 0x3F, 0x58, // ldc.r4 1, add
    0x22, 0x00, 0x00, 0x00, 0x3F, 0x5A, // ldc.r4 0.5, mul
    0x28, 0xF7, 0x02, 0x00, 0x0A, 0x6B, 0x5A, // Screen.get_height, conv.r4, mul
    0x7D, 0x8A, 0x01, 0x00, 0x0A, // stfld Vector2::y
    0x06, 0x2A, // ldloc.0, ret
];

/// `GetUartData`'s body as the dump has it (its first bytes: `ldloca.s 0; initobj Vector2;
/// ldloca.s 0; ldstr "ADX{0}"`).
const UART_DATA_START: [u8; 13] = [0x12, 0x00, 0xFE, 0x15, 0x61, 0x00, 0x00, 0x01, 0x12, 0x00, 0x72, 0x0C, 0x03];

/// Rewrites the mod's calls; the methods the payload takes over replaced.
fn setup(m: &'static Mono, image: P) {
    let nops5 = [0u8; 5];
    il(m, image, ("", "BootLoaderBuilder", "OnEnable", 0), "DinosaurPC.Initialize removed", |il| patch_bytes(il, &INITIALIZE, &nops5));
    il(m, image, ("BackstageFramework.Boys", "UsedCoinsCounter", "Update", 0), "keyboard coins removed", |il| {
        patch_bytes(il, &COIN_DOWN, &[0x26, 0x16, 0x00, 0x00, 0x00])
    });
    il(m, image, ("", "PlayerButtonDebug/<SureButtonDebug>c__Iterator0", "MoveNext", 0), "debug mouse fire removed", |il| {
        patch_bytes(il, &NEVER_MOUSE, &[0x16, 0x00, 0x00, 0x00, 0x00, 0x00])
    });
    il(m, image, ("", "HaspRetoolBuilder", "Handle", 0), "DinosaurPC.LicenseReady removed", |il| {
        patch_bytes(il, &LICENSE_READY, &[0x14, 0x00, 0x00, 0x00, 0x00])
    });
    // `TOPAPI.Root.StartCoroutine(HaspRetoolBuilder.Handle())` -> `pop; ldnull` (no coroutine);
    // `HaspRetoolBuilder.IsFinish` -> true (no retool page)
    il(m, image, ("", "BoysFrameworkTools/<RetoolHandle>c__Iterator3", "MoveNext", 0), "HASP retool skipped", |il| {
        let start = [0x28, 0xD3, 0x32, 0x00, 0x06, 0x6F, 0x2F, 0x00, 0x00, 0x0A];
        let finish = [0x28, 0xD1, 0x32, 0x00, 0x06];
        il.windows(start.len()).filter(|w| *w == start).count() == 1
            && il.windows(finish.len()).filter(|w| *w == finish).count() == 1
            && patch_bytes(il, &start, &[0x26, 0x14, 0, 0, 0, 0, 0, 0, 0, 0])
            && patch_bytes(il, &finish, &[0x17, 0, 0, 0, 0])
    });
    if let Some(free) = wal_payload_common::free_play("WAL_DINOSAURERA_FREEPLAY") {
        il(m, image, ("", "GameSetting", "IsFreePlay", 0), if free { "free play on" } else { "free play off" }, |il| {
            il.len() == 15 && rewrite(il, &[0x16 + free as u8, 0x2A])
        });
    }

    // the aim
    let ad = m.class(image, "", "ADMapTools");
    PLAYER_ID.store(m.offset(m.field(ad, "PlayerID")), Ordering::Relaxed);
    PERCENT.store(m.offset(m.field(ad, "Percent")), Ordering::Relaxed);
    let screen = il(m, image, ("", "ADMapTools", "GetUartData", 0), "the gun in screen pixels", |il| {
        il.len() == SCREEN_POSITION.len() && il.starts_with(&UART_DATA_START) && {
            il.copy_from_slice(&SCREEN_POSITION);
            true
        }
    });
    if screen {
        // `ldarg.0; call GetUartData; ret` (its token 0x060014D2)
        il(m, image, ("", "ADMapTools", "GetCameraPosi", 1), "GetUartData's pixels", |il| {
            il.len() == 13 && il.windows(5).any(|w| w == AIM_PIXEL) && rewrite(il, &[0x02, 0x28, 0xD2, 0x14, 0x00, 0x06, 0x2A])
        });
    }
    let update_ad_method = m.method(ad, "UpdateAD", 0);
    if il(m, image, ("", "ADMapTools", "UpdateAD", 0), "the payload's", |il| il.windows(5).any(|w| w == AIM) && rewrite(il, &[0x2A])) {
        let inline = m.no_inlining(update_ad_method);
        let ok = m.replace(update_ad_method, update_ad as *const () as usize);
        log!("dinosaurera: ADMapTools.UpdateAD replaced ({ok}, no inlining {inline})");
    }

    // the triggers and starts
    let keyboard = m.class(image, "", "HandleKeyboardInput");
    SOFT_KEY.store(m.offset(m.field(keyboard, "SoftKey")), Ordering::Relaxed);
    let receive = m.method(keyboard, "ReceiveInput", 0);
    if il(m, image, ("", "HandleKeyboardInput", "ReceiveInput", 0), "the payload's", |il| il.windows(5).any(|w| w == HELD) && rewrite(il, &[0x16, 0x2A])) {
        let inline = m.no_inlining(receive);
        let ok = m.replace(receive, receive_input as *const () as usize);
        log!("dinosaurera: HandleKeyboardInput.ReceiveInput replaced ({ok}, no inlining {inline})");
    }

    // the board
    let uart = "BackstageFramework.Tools.Uart";
    USB_CLASS.store(m.class(image, uart, "UsbUartCommunication") as usize, Ordering::Relaxed);
    INIT_COMMUNICATION.store(m.method(m.class(image, uart, "UartCommunication"), "InitCommunication", 0) as usize, Ordering::Relaxed);
    let game_object = m.class(m.image("UnityEngine"), "UnityEngine", "GameObject");
    ADD_COMPONENT.store(m.method(game_object, "AddComponent", 1) as usize, Ordering::Relaxed);
    let create = m.method(m.class(image, uart, "UartToolsCreator"), "CreateTools", 1);
    if il(m, image, (uart, "UartToolsCreator", "CreateTools", 1), "the payload's", |il| il.windows(5).any(|w| w == CREATE_TRANSPORT) && rewrite(il, &[0x14, 0x2A])) {
        let inline = m.no_inlining(create);
        let ok = m.replace(create, create_tools as *const () as usize);
        log!("dinosaurera: UartToolsCreator.CreateTools replaced ({ok}, no inlining {inline})");
    }
}

fn mono_hooks() {
    let start = Instant::now();
    let (m, image) = loop {
        // mono.dll is loaded before Unity starts it: its images only after the root domain
        if let Some(m) = mono().filter(|m| !m.domain().is_null()) {
            let image = m.image("Assembly-CSharp");
            if !image.is_null() {
                break (m, image);
            }
        }
        if start.elapsed() > Duration::from_secs(120) {
            log!("dinosaurera: Assembly-CSharp not loaded: the game left as is");
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    // attached from a thread started now (this mono.dll crashes attaching a thread created
    // before its garbage collector started)
    let image = image as usize;
    let _ = std::thread::spawn(move || {
        if !m.attach() {
            log!("dinosaurera: Mono thread attach failed: the game left as is");
            return;
        }
        setup(m, image as P);
    })
    .join();
}

pub(crate) fn init() {
    // the developer's switch: no dongle, no licence time (`HASP.EvnConfig.IsBoys`)
    if std::fs::metadata("C:\\Boys").is_err() {
        match std::fs::write("C:\\Boys", b"") {
            Ok(()) => log!("dinosaurera: C:\\Boys created"),
            Err(e) => log!("dinosaurera: C:\\Boys: {e}"),
        }
    }
    log!("dinosaurera: board layout {} inputs, {} outputs", read_layout().len(), write_layout().len());
    // the common crosshairs (`WAL_CROSSHAIR`): each gun's, over the whole picture
    if wal_payload_common::crosshair::init_d3d11(|x, y| Some((x, y)), PLAYERS) {
        log!("dinosaurera: crosshairs drawn (Direct3D 11)");
    }
    mono_imports::hook(resolve);
    std::thread::spawn(mono_hooks);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_round_trip() {
        let mut f = [0u8; FRAME];
        let ad = Place { byte: 4, bit: 8, len: 16 };
        put(&mut f, ad, 0x1234);
        assert_eq!((f[4], f[5]), (0x12, 0x34));
        assert_eq!(get(&f, ad), 0x1234);
        let coin = Place { byte: 3, bit: 7, len: 1 };
        put(&mut f, coin, 1);
        assert_eq!(f[3], 0x40);
        assert_eq!(get(&f, coin), 1);
    }

    #[test]
    fn screen_position_fits() {
        assert_eq!(SCREEN_POSITION.len(), 78);
    }
}
