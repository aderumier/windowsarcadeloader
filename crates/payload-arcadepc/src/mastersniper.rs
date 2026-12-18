//! Master Sniper (SY's "MasterSniper", Unity 2019.3, Mono, 32-bit, portrait 1080x1920, two
//! guns): `WAL_ARCADEPC_BOARD=mastersniper`.
//!
//! The dump's `Assembly-CSharp.dll` is a PC conversion of the cabinet's game (its SY Fire board
//! code left out: `SYFireAndroidIO` opens no port, `IOManager` checks no dongle) that a community
//! mod hooked: five calls into its own assemblies (`DesktopControls.Tick` in `Main.Update`,
//! `DesktopControls.Configure` in `MSMain.InitGameSettings`, `MasterSniperOutputs.Shot` / `Poll`
//! / `Impact` in `MSGameFunc.SpawnFireEffect`, `MSPlayer.Update`, `MSSpawnCollector.OnBulletHit`).
//! The profile hides the mod's assemblies (`MSMod`, `DesktopControls`, `NativeGunFeed`,
//! `MasterSniperOutputs`, `MasterSniperBridge`); the payload takes those calls out of the IL
//! (nops, before Mono compiles the methods) and is the cabinet's board instead:
//!
//! * **Keys** (`GameBase.IO.KeyController`, thread safe: the cabinet's serial thread called it):
//!   each player's (`id + 100 * player`) trigger `P_FIRE` (116, a press per shot) with `P_DOWN`
//!   (101, held), the scope `P_UP` (100), `P_LEFT` / `P_RIGHT` (102 / 103), `P_START` (105), the
//!   coins `P_COIN` (106, counted), a shot off the screen `P_OUT_RANGE` (119, the "aim at the
//!   screen" tip); the operator's `SETTINGS_CONFIRM` / `UP` / `DOWN` (2 / 3 / 4). Called from a
//!   thread of the payload attached to Mono.
//! * **Guns.** `SYFireAndroidIO.SetGunPosition(player, Vector2)`: the gun's place in Unity's
//!   pixels from the picture's top left (the board's camera coordinates), read by
//!   `MSGameFunc.GetGunScreenPos`.
//! * **Settings** the mod forced: the licence (a coin countdown to an "overdue" error) off
//!   (`useLicence` reads made false: `MSMain.InitGameLicence`, `MSFlowLogin.On`), the language
//!   (`setDefaultLanguage` true, `language` from `WAL_MASTERSNIPER_LANGUAGE`:
//!   `MSMain.InitGameSettingsData`), free play (the common option: the operator setting
//!   `switchModeData[0]`, set once the game has loaded its data).
//!
//! Network outputs: `P1_CtmRecoil` / `P2_CtmRecoil` at each shot on the picture.
//!
//! Natives (each player): `trigger scope offscreen start coin left right`; the operator's
//! (player 1): `settings settings_up settings_down`.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::mono::{P, mono};
use wal_payload_common::{desktop, gun, input, log, outputs};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

const PLAYERS: usize = 2;

/// `GameBase.KeyDefine`'s keys (a player's: `+ 100 * player`).
const SETTINGS_CONFIRM: u32 = 2;
const SETTINGS_UP: u32 = 3;
const SETTINGS_DOWN: u32 = 4;
const P_UP: u32 = 100;
const P_DOWN: u32 = 101;
const P_LEFT: u32 = 102;
const P_RIGHT: u32 = 103;
const P_START: u32 = 105;
const P_COIN: u32 = 106;
const P_FIRE: u32 = 116;
const P_OUT_RANGE: u32 = 119;

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Trigger,
    Scope,
    Offscreen,
    Start,
    Coin,
    Left,
    Right,
    Settings,
    SettingsUp,
    SettingsDown,
}

const NATIVES: &[(&str, Native)] = &[
    ("trigger", Native::Trigger),
    ("scope", Native::Scope),
    ("offscreen", Native::Offscreen),
    ("start", Native::Start),
    ("coin", Native::Coin),
    ("left", Native::Left),
    ("right", Native::Right),
    ("settings", Native::Settings),
    ("settings_up", Native::SettingsUp),
    ("settings_down", Native::SettingsDown),
];

const DEFAULTS: &[(&str, &str)] = &[
    ("b1", "trigger"),
    ("b2", "scope"),
    ("b6", "offscreen"),
    ("start", "start"),
    ("coin", "coin"),
    ("left", "left"),
    ("right", "right"),
    ("test", "settings"),
    ("up", "settings_up"),
    ("down", "settings_down"),
];

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

fn pressed(player: usize) -> Vec<Native> {
    let mut natives = Vec::new();
    map().for_each_pressed(&input(player), |n| natives.push(n));
    natives
}

// The IL

/// A method's IL bytes (`None`: any byte, a token's).
type Pattern = &'static [Option<u8>];

/// The mod's calls: class, method, its argument count, the IL from its start (the call, a
/// `MemberRef` token: table 0x0A, and the instruction after it), the bytes nopped from the start.
const MOD_CALLS: &[(&str, &str, i32, Pattern, usize)] = &[
    // call DesktopControls::Tick(); ldarg.0; ldarg.0; ldfld
    ("Main`3", "Update", 0, &[Some(0x28), None, None, None, Some(0x0A), Some(0x02), Some(0x02), Some(0x7B)], 5),
    // ldarg.1; call MasterSniperOutputs::Shot(int); ldsfld
    ("MSGameFunc", "SpawnFireEffect", 5, &[Some(0x03), Some(0x28), None, None, None, Some(0x0A), Some(0x7E)], 6),
    // ldarg.0; call DesktopControls::Configure(MSMain); ldarg.0
    ("MSMain", "InitGameSettings", 0, &[Some(0x02), Some(0x28), None, None, None, Some(0x0A), Some(0x02)], 6),
    // ldarg.0; call MasterSniperOutputs::Poll(object); ldarg.0
    ("MSPlayer", "Update", 0, &[Some(0x02), Some(0x28), None, None, None, Some(0x0A), Some(0x02)], 6),
    // call MasterSniperOutputs::Impact(); ldarg.1; dup
    ("MSSpawnCollector", "OnBulletHit", 1, &[Some(0x28), None, None, None, Some(0x0A), Some(0x03), Some(0x25)], 5),
];

fn matches(il: &[u8], pattern: Pattern) -> bool {
    il.len() >= pattern.len() && pattern.iter().zip(il).all(|(p, b)| p.is_none_or(|p| p == *b))
}

/// The mod's calls nopped (each method's IL before its first call).
fn remove_mod_calls(m: &wal_payload_common::mono::Mono, image: P) {
    for (class, method, args, pattern, len) in MOD_CALLS {
        let Some(il) = m.il_code(m.method(m.class(image, "", class), method, *args)) else {
            log!("mastersniper: {class}.{method} not found: the mod's call left");
            continue;
        };
        if matches(il, pattern) {
            il[..*len].fill(0x00);
            log!("mastersniper: {class}.{method}: the mod's call removed");
        } else {
            log!("mastersniper: {class}.{method}: IL {:02x?} unexpected: left", &il[..il.len().min(8)]);
        }
    }
}

/// A class name's namespace and name (`UnityEngine.UI.CanvasScaler`; `Outer/Inner` nested).
fn split(name: &str) -> (&str, &str) {
    name.rsplit_once('.').unwrap_or(("", name))
}

/// Each `ldfld <field>` of a method's IL made a constant: `pop; ldc.i4.<value>; nop; nop; nop`.
/// Classes by full name (`UnityEngine.UI.CanvasScaler`).
fn constant_field(m: &wal_payload_common::mono::Mono, image: P, class: &str, method: &str, field_class: &str, field: &str, value: u8) {
    type FieldToken = unsafe extern "C" fn(P) -> u32;
    static TOKEN: OnceLock<Option<FieldToken>> = OnceLock::new();
    let token = TOKEN.get_or_init(|| {
        let module = unsafe { GetModuleHandleW(windows_sys::w!("mono-2.0-bdwgc.dll")) };
        unsafe { GetProcAddress(module, c"mono_class_get_field_token".as_ptr().cast()) }.map(|f| unsafe { std::mem::transmute::<_, FieldToken>(f) })
    });
    let (namespace, name) = split(field_class);
    let f = m.field(m.class(image, namespace, name), field);
    let (Some(token), false) = (token, f.is_null()) else {
        log!("mastersniper: {field_class}.{field} not found: {class}.{method} left");
        return;
    };
    let token = unsafe { token(f) }.to_le_bytes();
    let (namespace, name) = split(class);
    let Some(il) = m.il_code(m.method(m.class(image, namespace, name), method, 0)) else {
        log!("mastersniper: {class}.{method} not found: {field} left");
        return;
    };
    let mut count = 0;
    let mut i = 0;
    while i + 5 <= il.len() {
        if il[i] == 0x7B && il[i + 1..i + 5] == token {
            il[i..i + 5].copy_from_slice(&[0x26, 0x16 + value, 0x00, 0x00, 0x00]);
            count += 1;
            i += 5;
        } else {
            i += 1;
        }
    }
    log!("mastersniper: {class}.{method}: {field} = {value} ({count} reads)");
}

// The game's objects

/// The game's classes, fields and methods the board uses.
struct Game {
    instance: *mut usize,
    io_manager: usize,
    comm: usize,
    controller: usize,
    key: usize,
    data_manager: usize,
    switch_mode: usize,
    data: usize,
    set_key_state: P,
    set_cumulative: P,
    set_key_data: P,
    set_gun_position: P,
    set_data: P,
}

fn read(obj: usize, offset: usize) -> usize {
    if obj == 0 { 0 } else { unsafe { *((obj + offset) as *const usize) } }
}

impl Game {
    fn find(m: &wal_payload_common::mono::Mono, image: P, verbose: bool) -> Option<Game> {
        let singleton = m.class_of_type_name(image, "SingletonComponent`1[[GameBase.Manager.GameManager, Assembly-CSharp]]");
        let instance = m.static_addr(singleton, m.field(singleton, "m_instance")) as *mut usize;
        let manager = m.class(image, "GameBase.Manager", "GameManager");
        let io_manager = m.class(image, "GameBase.IO", "IOManager");
        let controller = m.class(image, "GameBase.IO", "IOController");
        let keys = m.class(image, "GameBase.IO", "KeyController");
        let data_manager = m.class(image, "GameBase.Manager", "DataManager");
        let data = m.class(image, "GameBase.Data", "GameData");
        let fields = [
            m.field(manager, "IOManager"),
            m.field(io_manager, "m_comm"),
            m.field(io_manager, "m_IOController"),
            m.field(controller, "key"),
            m.field(manager, "dataManager"),
            m.field(data_manager, "switchModeData"),
            m.field(data, "<data>k__BackingField"),
        ];
        let methods = [
            m.method(keys, "SetKeyState", 2),
            m.method(keys, "SetKeyCumulativeState", 2),
            m.method(keys, "SetKeyData", 2),
            m.method(m.class(image, "", "SYFireAndroidIO"), "SetGunPosition", 2),
            m.method(data, "Set", 2),
        ];
        if instance.is_null() || fields.iter().chain(&methods).any(|p| p.is_null()) {
            if !verbose {
                return None;
            }
            log!(
                "mastersniper: GameManager singleton {:?}, fields {:?}, methods {:?}",
                instance,
                fields.map(|f| !f.is_null()),
                methods.map(|f| !f.is_null())
            );
            return None;
        }
        let o = |f: P| m.offset(f);
        Some(Game {
            instance,
            io_manager: o(fields[0]),
            comm: o(fields[1]),
            controller: o(fields[2]),
            key: o(fields[3]),
            data_manager: o(fields[4]),
            switch_mode: o(fields[5]),
            data: o(fields[6]),
            set_key_state: methods[0],
            set_cumulative: methods[1],
            set_key_data: methods[2],
            set_gun_position: methods[3],
            set_data: methods[4],
        })
    }

    fn manager(&self) -> usize {
        unsafe { *self.instance }
    }

    /// The `KeyController` and the `SYFireAndroidIO`, once the game made them.
    fn io(&self) -> Option<(usize, usize)> {
        let io_manager = read(self.manager(), self.io_manager);
        let key = read(read(io_manager, self.controller), self.key);
        let comm = read(io_manager, self.comm);
        (key != 0 && comm != 0).then_some((key, comm))
    }

    /// The operator settings' `switchModeData`, once loaded.
    fn switch_mode(&self) -> Option<usize> {
        let data = read(read(self.manager(), self.data_manager), self.switch_mode);
        (read(data, self.data) != 0).then_some(data)
    }
}

/// A `KeyController` method `(uint key, int value)`.
fn key_call(m: &wal_payload_common::mono::Mono, method: P, keys: usize, key: u32, value: i32) {
    let (mut key, mut value) = (key, value);
    let mut args = [&mut key as *mut u32 as P, &mut value as *mut i32 as P];
    let _ = m.invoke(method, keys as P, &mut args);
}

const RECOIL: [&str; PLAYERS] = ["P1_CtmRecoil", "P2_CtmRecoil"];

/// Each player's keys last sent.
#[derive(Default, Clone, Copy)]
struct Held {
    trigger: bool,
    scope: bool,
    start: bool,
    left: bool,
    right: bool,
    coin: bool,
    fire: bool,
}

fn board(m: &wal_payload_common::mono::Mono, game: Game) {
    let free = wal_payload_common::free_play("WAL_ARCADEPC_FREEPLAY");
    let mut data_at: Option<Instant> = None;
    let mut free_done = free.is_none();
    let mut held = [Held::default(); PLAYERS];
    let mut operator = [false; 3];
    let mut aimed = [(f32::NAN, f32::NAN); PLAYERS];
    let mut logged = false;
    loop {
        std::thread::sleep(Duration::from_millis(4));
        let Some((keys, comm)) = game.io() else { continue };
        if !logged {
            logged = true;
            log!("mastersniper: the game's I/O found: guns and keys");
        }
        // free play, two seconds after the settings loaded (as the mod: the game's own load
        // first)
        if !free_done && let Some(data) = game.switch_mode() {
            let at = *data_at.get_or_insert_with(Instant::now);
            if at.elapsed() > Duration::from_secs(2) {
                let (mut index, mut value) = (0i32, free.unwrap_or(true) as i32);
                let mut args = [&mut index as *mut i32 as P, &mut value as *mut i32 as P];
                let ok = m.invoke(game.set_data, data as P, &mut args).is_some();
                log!("mastersniper: free play {} ({})", if value == 1 { "on" } else { "off" }, if ok { "set" } else { "failed" });
                free_done = true;
            }
        }
        // the picture in Unity's pixels: the fake desktop (the game full screen on it), else
        // the game's window
        let size = desktop::size()
            .map(|(w, h)| (w as f32, h as f32))
            .or_else(|| gun::client_area(gun::find_window()).map(|(_, _, w, h)| (w, h)));
        for p in 0..PLAYERS {
            let natives = pressed(p);
            let is = |n| natives.contains(&n);
            let id = |key: u32| key + 100 * p as u32;
            let h = &mut held[p];
            // the shot's press of the previous poll released
            if h.fire {
                key_call(m, game.set_key_state, keys, id(P_FIRE), 0);
                h.fire = false;
            }
            let aim = if is(Native::Offscreen) { None } else { gun::gun_of_player_in_picture(p) }.zip(size);
            if let Some(((x, y), (w, hgt))) = aim {
                let place = (x * w, y * hgt);
                if place != aimed[p] {
                    aimed[p] = place;
                    let (mut player, mut v) = (p as i32, [place.0, place.1]);
                    let mut args = [&mut player as *mut i32 as P, v.as_mut_ptr() as P];
                    let _ = m.invoke(game.set_gun_position, comm as P, &mut args);
                }
            }
            let trigger = is(Native::Trigger);
            if trigger && !h.trigger {
                if aim.is_some() {
                    key_call(m, game.set_key_state, keys, id(P_FIRE), 1);
                    h.fire = true;
                    outputs::pulse(RECOIL[p], 50);
                } else {
                    key_call(m, game.set_key_data, keys, id(P_OUT_RANGE), 1);
                }
            }
            for (now, was, key) in [
                (trigger, &mut h.trigger, P_DOWN),
                (is(Native::Scope), &mut h.scope, P_UP),
                (is(Native::Start), &mut h.start, P_START),
                (is(Native::Left), &mut h.left, P_LEFT),
                (is(Native::Right), &mut h.right, P_RIGHT),
            ] {
                if now != *was {
                    key_call(m, game.set_key_state, keys, id(key), now as i32);
                    *was = now;
                }
            }
            let coin = is(Native::Coin);
            if coin && !h.coin {
                key_call(m, game.set_cumulative, keys, id(P_COIN), 1);
            }
            h.coin = coin;
            if p == 0 {
                for (i, (native, key)) in
                    [(Native::Settings, SETTINGS_CONFIRM), (Native::SettingsUp, SETTINGS_UP), (Native::SettingsDown, SETTINGS_DOWN)].into_iter().enumerate()
                {
                    let now = is(native);
                    if now != operator[i] {
                        key_call(m, game.set_key_state, keys, key, now as i32);
                        operator[i] = now;
                    }
                }
            }
        }
    }
}

/// `WAL_MASTERSNIPER_LANGUAGE`: `SysDefine.Language` (0 Chinese, 1 English, 2 Traditional
/// Chinese).
fn language() -> u8 {
    match std::env::var("WAL_MASTERSNIPER_LANGUAGE").unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "chinese" => 0,
        "traditional_chinese" | "traditional chinese" => 2,
        _ => 1,
    }
}

/// The game's canvases (laid out for 1080x1920, scaled to the screen's width: cut at the top and
/// bottom of a landscape screen) fitted to the screen whole: `CanvasScaler`'s match mode read as
/// `Expand` (the smaller of the two scales), `WAL_UNITY_LANDSCAPE=1` (`mastersniper_wide.rs`).
fn landscape_ui(m: &wal_payload_common::mono::Mono) {
    let start = Instant::now();
    let ui = loop {
        let ui = m.image("UnityEngine.UI");
        if !ui.is_null() {
            break ui;
        }
        if start.elapsed() > Duration::from_secs(60) {
            log!("mastersniper: UnityEngine.UI not loaded: the UI keeps its portrait layout");
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    // ScreenMatchMode.Expand
    constant_field(m, ui, "UnityEngine.UI.CanvasScaler", "HandleScaleWithScreenSize", "UnityEngine.UI.CanvasScaler", "m_ScreenMatchMode", 1);
}

/// Once Mono has loaded the game: its IL patched, then the board.
fn mono_hooks() {
    let start = Instant::now();
    let (m, image) = loop {
        if let Some(m) = mono().filter(|m| !m.domain().is_null()) {
            let image = m.image("Assembly-CSharp");
            if !image.is_null() {
                break (m, image);
            }
        }
        if start.elapsed() > Duration::from_secs(120) {
            log!("mastersniper: Assembly-CSharp not loaded: no board");
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    let image = image as usize;
    // a thread of its own, attached to Mono
    std::thread::spawn(move || {
        let image = image as P;
        if !m.attach() {
            log!("mastersniper: Mono thread attach failed: no board");
            return;
        }
        remove_mod_calls(m, image);
        constant_field(m, image, "MSMain", "InitGameLicence", "AssetGameSettingsData/GameSettingsData", "useLicence", 0);
        constant_field(m, image, "MSFlowLogin", "On", "AssetGameSettingsData/GameSettingsData", "useLicence", 0);
        constant_field(m, image, "MSMain", "InitGameSettingsData", "AssetGameSettingsData/GameSettingsData", "setDefaultLanguage", 1);
        constant_field(m, image, "MSMain", "InitGameSettingsData", "AssetGameSettingsData/GameSettingsData", "language", language());
        if crate::mastersniper_wide::enabled() {
            landscape_ui(m);
            crate::mastersniper_wide::setup(m, image);
        }
        // the generic singleton's statics exist once Unity has started the game's scripts
        let mut tries = 0;
        let game = loop {
            if let Some(game) = Game::find(m, image, tries % 50 == 0) {
                break game;
            }
            tries += 1;
            if tries > 600 {
                log!("mastersniper: the game's I/O classes not found: no board");
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        board(m, game);
    });
}

pub fn init() {
    crate::topgun2_landscape::start(crate::mastersniper_wide::in_level, false);
    std::thread::spawn(mono_hooks);
    log!("mastersniper: two guns into the game's I/O, the mod's calls removed");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mod_call_patterns() {
        // Main`3.Update's start in the dump: call DesktopControls::Tick (MemberRef), ldarg.0 x2, ldfld
        assert!(matches(&[0x28, 0x10, 0x05, 0x00, 0x0A, 0x02, 0x02, 0x7B, 0x01], MOD_CALLS[0].3));
        assert!(!matches(&[0x28, 0x10, 0x05, 0x00, 0x06, 0x02, 0x02, 0x7B], MOD_CALLS[0].3));
        assert!(matches(&[0x03, 0x28, 0x11, 0x05, 0x00, 0x0A, 0x7E], MOD_CALLS[1].3));
    }
}
