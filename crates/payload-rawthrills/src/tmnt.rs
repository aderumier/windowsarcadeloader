//! Teenage Mutant Ninja Turtles (2017, 64-bit Unity 2017.4, the cabinet's Linux game on the
//! Windows Unity player): the cabinet's native libraries, which the dump lacks, answered by the
//! payload through the Mono `DllImport`s (`mono_imports.rs`). The game's own assembly runs
//! unmodified.
//!
//! * `hasp_linux_31655` (the HASP dongle, `DongleControl`): logged in, reads and writes accepted.
//! * `RIO2` (the RIO 2 I/O board, `IOManager`): one board, connected. The game reads each input as
//!   a switch transition counter (odd: pressed): GPIO 0..8 for test, service, volume up / down,
//!   the four coin slots and the bill validator; the switch matrix, a bank per player, for up,
//!   down, left, right, attack, jump, turtle power and start. Its PWM pins are the cabinet's
//!   lamps (`IOManager.CabinetLightMappings`), sent as network outputs.
//! * `libc` `system` (`Sys_Linux`: USB stick mount, `sync`): logged, not run.
//! * `UnityNatives`, the cabinet's game-rule library (wave end, enemy attacks, damage, throws,
//!   jumps, the boss's invincibility, the periodic reboot, the dongle's fields through
//!   `DongleControl`'s delegates): rules written from what each caller in the game expects.
//! * The real keyboard and mouse hidden from Unity (its developer keys: W starts a level, I/K/J/L
//!   the test menu's).

use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicI8, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use wal_payload_common::{log, mapping::ButtonMap, mono, mono_imports, outputs};
use wal_protocol::{Axis, MAX_PLAYERS};

/// Native inputs (`native_map`, `WAL_MAP`): 0..7 a player's switch matrix index, then the
/// coin slot and the operator inputs.
const NATIVES: &[(&str, u8)] = &[
    ("up", 0),
    ("down", 1),
    ("left", 2),
    ("right", 3),
    ("attack", 4),
    ("jump", 5),
    ("turtlepower", 6),
    ("start", 7),
    ("coin", 8),
    ("test", 9),
    ("service", 10),
    ("volup", 11),
    ("voldown", 12),
    ("bill", 13),
];
const DEFAULT_MAP: &[(&str, &str)] = &[
    ("up", "up"),
    ("down", "down"),
    ("left", "left"),
    ("right", "right"),
    ("b1", "attack"),
    ("b2", "jump"),
    ("b3", "turtlepower"),
    ("start", "start"),
    ("coin", "coin"),
    ("test", "test"),
    ("service", "service"),
];
const COIN: u8 = 8;
/// GPIO pins 0..8 (`IOManager.GPIO_Mappings`): test, service, volume up, volume down, coin 1..4,
/// bill validator.
const GPIO_PINS: usize = 9;
/// The left stick past a quarter of its travel: a direction.
const STICK_DIRECTION: i16 = 12000;

/// Switch transition counters: GPIO pins, then the switch matrix (bank * 8 + index).
static GPIO: [AtomicU32; GPIO_PINS] = [const { AtomicU32::new(0) }; GPIO_PINS];
static MATRIX: [AtomicU32; MAX_PLAYERS * 8] = [const { AtomicU32::new(0) }; MAX_PLAYERS * 8];
static MAPS: OnceLock<Vec<ButtonMap<u8>>> = OnceLock::new();

pub fn init(game: &str) -> bool {
    if game != "tmnt" {
        return false;
    }
    let unity = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(windows_sys::w!("UnityPlayer.dll")) } as usize;
    if unity != 0 {
        wal_payload_common::input_filter::init(unity, |_| false);
    }
    MAPS.get_or_init(|| (0..MAX_PLAYERS).map(|p| if p == 0 { ButtonMap::new(NATIVES, DEFAULT_MAP) } else { ButtonMap::with_defaults(NATIVES, DEFAULT_MAP) }).collect());
    mono_imports::stand_in(&["hasp_linux_31655.dll", "rio2.dll", "libc.dll", "unitynatives.dll"]);
    mono_imports::hook(resolve);
    std::thread::spawn(poll_inputs);
    log!("tmnt: dongle, RIO 2 board and UnityNatives answered by the payload");
    true
}

/// `Sys_Linux.CreateUSBMountRules` (from `Game.Awake`) writes the USB stick's udev rules to
/// `/etc/udev/rules.d`: `C:\etc\udev\rules.d` here, absent, and the exception ended `Game.Awake`
/// there (the dongle's start, the periodic reboot's settings and the rest of the game's set-up
/// skipped: a reboot after 100 s). Its IL, before its first call: `ret` before the `try` of its
/// rules file (version 1.59: 145 bytes, the `try` at 0x2f), the rest left unreachable. Done at the
/// first import Mono resolves once the game's assembly is loaded (`LogFile.ErrorLog`'s
/// `system("sync")`, earlier in `Game.Awake`), on the game's thread; false before.
fn patch_game() -> bool {
    const IL_SIZE: usize = 145;
    const TRY_START: usize = 0x2f;
    let Some(m) = mono::mono() else { return false };
    let image = m.image("Assembly-CSharp");
    if image.is_null() {
        return false;
    }
    match m.il_code(m.method(m.class(image, "", "Sys_Linux"), "CreateUSBMountRules", 0)) {
        Some(il) if il.len() == IL_SIZE => {
            il[..TRY_START].fill(0x00); // nop
            il[TRY_START - 1] = 0x2a; // ret
            log!("tmnt: Sys_Linux.CreateUSBMountRules patched (no udev rules)");
        }
        Some(il) => log!("tmnt: Sys_Linux.CreateUSBMountRules of {} bytes, not 1.59's: unchanged", il.len()),
        None => log!("tmnt: Sys_Linux.CreateUSBMountRules not found"),
    }
    if hideout_open() {
        // Game.ResetLevelStates (game over, all levels done, test menu): the Hideout back to
        // Normal, not Locked (version 1.59: `ldc.i4.3` at 0x46)
        const AT: usize = 0x46;
        match m.il_code(m.method(m.class(image, "", "Game"), "ResetLevelStates", 0)) {
            Some(il) if il.get(AT) == Some(&0x19) => {
                il[AT] = 0x16; // ldc.i4.0
                log!("tmnt: Game.ResetLevelStates patched (the Hideout never locked)");
            }
            _ => log!("tmnt: Game.ResetLevelStates not 1.59's: the Hideout locked again at a reset"),
        }
    }
    true
}

/// `LevelState`: `Normal` (selectable), `Locked`.
const LEVEL_NORMAL: i32 = 0;
const LEVEL_LOCKED: i32 = 3;

/// The Hideout, the last level, selectable from the start (`WAL_TMNT_HIDEOUT_OPEN`, default
/// on): the cabinet opens it only once NYC, the Sewer and TCRI are done in one session.
fn hideout_open() -> bool {
    std::env::var("WAL_TMNT_HIDEOUT_OPEN").map_or(true, |v| !matches!(v.trim(), "0" | "false" | "off"))
}

/// The level select screen (`LevelSelScript`) and the time of its last `Update` ([`now_ms`]).
static LEVELSEL: AtomicUsize = AtomicUsize::new(0);
static LEVELSEL_SEEN: AtomicU64 = AtomicU64::new(0);
static LEVEL_FIELDS: OnceLock<LevelFields> = OnceLock::new();

/// The level select screen's Hideout parts, and the Unity calls that light a level.
struct LevelFields {
    selected: usize,
    icon: usize,
    cursor: usize,
    material: usize,
    text: usize,
    active_color: usize,
    begin_scale: mono::P,
    set_active: mono::P,
    set_color: mono::P,
    text_color: mono::P,
    color_name: mono::P,
}
unsafe impl Send for LevelFields {}
unsafe impl Sync for LevelFields {}

extern "C" fn levelsel_update(levelsel: mono::P) {
    LEVELSEL.store(levelsel as usize, Ordering::Release);
    LEVELSEL_SEEN.store(now_ms(), Ordering::Release);
}

/// The level select screen's hooks for the open Hideout (`LevelSelScript.Update`'s `this`).
fn hook_level_select(m: &mono::Mono) {
    let image = m.image("Assembly-CSharp");
    let class = m.class(image, "", "LevelSelScript");
    let offset = |n: &str| m.offset(m.field(class, n));
    let core = m.image("UnityEngine.CoreModule");
    let fields = LevelFields {
        selected: offset("m_selectedLevel"),
        icon: offset("m_iconHideout"),
        cursor: offset("m_CursorHideout"),
        material: offset("m_iconHideoutMaterial"),
        text: offset("m_LevelTextHideout_Pro"),
        active_color: offset("m_ActiveIconColor"),
        begin_scale: m.method(m.class(image, "", "ScaleLevelIcon"), "BeginScale", 0),
        set_active: m.method(m.class(core, "UnityEngine", "GameObject"), "SetActive", 1),
        // SetColor(String, Color): the first of its overloads
        set_color: m.method(m.class(core, "UnityEngine", "Material"), "SetColor", 2),
        text_color: m.method(m.class(m.image("UnityEngine.UI"), "UnityEngine.UI", "Graphic"), "set_color", 1),
        color_name: m.pin(m.string("_Color")),
    };
    if fields.selected == 0 || fields.active_color == 0 {
        log!("tmnt: LevelSelScript fields not found: the Hideout unlit");
        return;
    }
    let _ = LEVEL_FIELDS.set(fields);
    let hooked = m.prefix(m.method(class, "Update", 0), levelsel_update);
    log!("tmnt: level select hooked for the Hideout ({hooked})");
}

/// The open Hideout lit like the other levels, each frame of the level select screen. The game
/// colours each level once at the screen's `Start` (the Hideout still locked at the first
/// visit: dark), and its selection of the Hideout (on the cabinet only ever the last level
/// left) neither scales its icon nor shows its cursor.
fn light_hideout(m: &mono::Mono) {
    static COLOURED: AtomicUsize = AtomicUsize::new(0);
    static WAS_SELECTED: AtomicBool = AtomicBool::new(false);
    const HIDEOUT: i32 = 3;
    let (Some(f), levelsel) = (LEVEL_FIELDS.get(), LEVELSEL.load(Ordering::Acquire) as *mut u8) else { return };
    if levelsel.is_null() || now_ms() > LEVELSEL_SEEN.load(Ordering::Acquire) + 200 {
        WAS_SELECTED.store(false, Ordering::Relaxed);
        return;
    }
    let field = |at: usize| if at == 0 { std::ptr::null_mut() } else { unsafe { mono::read::<mono::P>(levelsel, at) } };
    let color = unsafe { levelsel.add(f.active_color) } as mono::P;
    if COLOURED.swap(levelsel as usize, Ordering::Relaxed) != levelsel as usize {
        let material = field(f.material);
        if !material.is_null() {
            m.invoke(f.set_color, material, &mut [f.color_name, color]);
        }
        let text = field(f.text);
        if !text.is_null() {
            m.invoke(f.text_color, text, &mut [color]);
        }
    }
    let selected = unsafe { mono::read::<i32>(levelsel, f.selected) } == HIDEOUT;
    if selected && !WAS_SELECTED.load(Ordering::Relaxed) {
        let icon = field(f.icon);
        if !icon.is_null() {
            m.invoke(f.begin_scale, icon, &mut []);
        }
        let cursor = field(f.cursor);
        if !cursor.is_null() {
            let mut on = 1u8;
            m.invoke(f.set_active, cursor, &mut [(&mut on as *mut u8).cast()]);
        }
    }
    WAS_SELECTED.store(selected, Ordering::Relaxed);
}

/// The Hideout's state at boot (the `Game` object's serialized `Locked`) made `Normal`, once
/// the `Game` is known (its `Update`).
fn open_hideout() -> bool {
    let game = GAME.load(Ordering::Acquire) as *mut u8;
    let Some(m) = mono::mono() else { return true };
    if game.is_null() {
        return false;
    }
    let at = m.offset(m.field(m.class(m.image("Assembly-CSharp"), "", "Game"), "m_LevelState_Hideout"));
    if at == 0 {
        log!("tmnt: Game.m_LevelState_Hideout not found: the Hideout locked");
    } else if unsafe { mono::read::<i32>(game, at) } == LEVEL_LOCKED {
        unsafe { mono::write::<i32>(game, at, LEVEL_NORMAL) };
        log!("tmnt: the Hideout unlocked");
    }
    true
}

/// The switch counters from the virtual sticks, every 2 ms (a press shorter than a frame
/// still counts twice), each player's on the turtle they play ([`turtle_of`]).
fn poll_inputs() {
    let maps = MAPS.get().expect("maps set by init");
    let mut held_matrix = [false; MAX_PLAYERS * 8];
    let mut held_gpio = [false; GPIO_PINS];
    let mut choice = [Choice::default(); MAX_PLAYERS];
    loop {
        let mut matrix = [false; MAX_PLAYERS * 8];
        let mut gpio = [false; GPIO_PINS];
        for (player, map) in maps.iter().enumerate() {
            let stick = wal_payload_common::input(player);
            let mut bank = [false; 8];
            let mut coin = false;
            map.for_each_pressed(&stick, |n| match n {
                0..=7 => bank[n as usize] = true,
                COIN => coin = true,
                // the operator's inputs: player 1's
                9..=12 if player == 0 => gpio[n as usize - 9] = true,
                13 if player == 0 => gpio[8] = true,
                _ => {}
            });
            let (x, y) = (stick.axis(Axis::LeftX), stick.axis(Axis::LeftY));
            bank[0] |= y < -STICK_DIRECTION;
            bank[1] |= y > STICK_DIRECTION;
            bank[2] |= x < -STICK_DIRECTION;
            bank[3] |= x > STICK_DIRECTION;
            let (turtle, coin_slot) = turtle_of(player, &bank, &mut choice[player]);
            if let Some(t) = turtle {
                matrix[t * 8..t * 8 + 8].iter_mut().zip(bank).for_each(|(m, b)| *m |= b);
            }
            if coin {
                gpio[4 + coin_slot] = true;
            }
        }
        for (i, (&d, h)) in matrix.iter().zip(held_matrix.iter_mut()).enumerate() {
            if d != *h {
                MATRIX[i].fetch_add(1, Ordering::Relaxed);
                *h = d;
            }
        }
        for (i, (&d, h)) in gpio.iter().zip(held_gpio.iter_mut()).enumerate() {
            if d != *h {
                GPIO[i].fetch_add(1, Ordering::Relaxed);
                *h = d;
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

// --- the turtles' choice --------------------------------------------------------------------
//
// The cabinet ties each turtle to its panel (`PlayerInfo` i is turtle i: Leonardo, Michelangelo,
// Donatello, Raphael; credits, switch bank and coin slot i). Here a player gets a turtle when
// joining (any of start, attack, jump, turtle power): their own (player 1 Leonardo...) when free,
// else the first free one. On the character select screen, left / right moves a joined player
// to the next free turtle (the game's turtle swapped: the old one's picture faded out, the new
// one's faded in with its voice). The turtle is theirs until it leaves the game (game over, the
// end).

/// `PlayerState`: `NotInGame`, `Menu` (joined, on the front end).
const NOT_IN_GAME: i32 = 0;
const MENU: i32 = 1;
const NO_TURTLE: i8 = -1;
const TURTLES: usize = 4;
/// A turtle given at a press that did not join (no credit): free again after this.
const JOIN_WAIT: Duration = Duration::from_secs(3);

/// Each player's turtle.
static TURTLE: [AtomicI8; MAX_PLAYERS] = [const { AtomicI8::new(NO_TURTLE) }; MAX_PLAYERS];
/// A move asked on the character select screen (the turtle), done on the game's thread.
static MOVE_TO: [AtomicI8; MAX_PLAYERS] = [const { AtomicI8::new(NO_TURTLE) }; MAX_PLAYERS];
/// The `Game` (its `Update`).
static GAME: AtomicUsize = AtomicUsize::new(0);
/// The `CharSelScript` and the time of its last `Update` ([`now_ms`]).
static CHARSEL: AtomicUsize = AtomicUsize::new(0);
static CHARSEL_SEEN: AtomicU64 = AtomicU64::new(0);
/// The character select screen open, its countdown not over.
static CHOOSING: AtomicBool = AtomicBool::new(false);
static FIELDS: OnceLock<Fields> = OnceLock::new();

/// A player's turtle, as the input thread follows it.
#[derive(Clone, Copy, Default)]
struct Choice {
    given: Option<std::time::Instant>,
    in_game: bool,
    /// The left / right held (-1, 0, 1).
    held: i8,
}

/// Field offsets and methods.
struct Fields {
    player_info: usize,
    state: usize,
    active: usize,
    current_time: usize,
    faded_in: usize,
    front_end: usize,
    faders: [usize; 3],
    reset: mono::P,
    to_start_color: mono::P,
    set_cycle_start: mono::P,
    reset_tickets: mono::P,
    voices: [mono::P; TURTLES],
}
unsafe impl Send for Fields {}
unsafe impl Sync for Fields {}

/// The turtles' `PlayerState`s (`None` before the game's start).
fn turtle_states() -> Option<[i32; TURTLES]> {
    let (game, f) = (GAME.load(Ordering::Acquire), FIELDS.get()?);
    if game == 0 {
        return None;
    }
    let infos = unsafe { mono::array_items(mono::read::<*const u8>(game as *const u8, f.player_info)) };
    let mut states = [NOT_IN_GAME; TURTLES];
    for (s, info) in states.iter_mut().zip(&infos) {
        if !info.is_null() {
            *s = unsafe { mono::read::<i32>(*info, f.state) };
        }
    }
    (infos.len() >= TURTLES).then_some(states)
}

/// A turtle nobody plays: `first` when free, else the first.
fn free_turtle(first: usize, states: &[i32; TURTLES]) -> Option<usize> {
    let taken = |t: usize| states[t] != NOT_IN_GAME || TURTLE.iter().any(|x| x.load(Ordering::Acquire) == t as i8);
    std::iter::once(first).chain(0..TURTLES).find(|&t| t < TURTLES && !taken(t))
}

/// `player`'s turtle (`None`: their switches go nowhere) and the coin slot of their coins.
/// Without the game's player states (the hooks missing): turtle i for player i.
fn turtle_of(player: usize, bank: &[bool; 8], c: &mut Choice) -> (Option<usize>, usize) {
    if player >= TURTLES {
        return (None, 0);
    }
    // a move on the game's thread: its turtles are changing
    if MOVE_TO[player].load(Ordering::Acquire) != NO_TURTLE {
        let t = TURTLE[player].load(Ordering::Acquire);
        return ((t >= 0).then_some(t as usize), t.max(0) as usize);
    }
    let Some(states) = turtle_states() else {
        return (Some(player), player);
    };
    let mut turtle = TURTLE[player].load(Ordering::Acquire);
    if turtle >= 0 {
        if states[turtle as usize] != NOT_IN_GAME {
            c.in_game = true;
        } else if c.in_game || c.given.is_some_and(|g| g.elapsed() > JOIN_WAIT) {
            TURTLE[player].store(NO_TURTLE, Ordering::Release);
            turtle = NO_TURTLE;
            *c = Choice::default();
        }
    }
    // start, attack, jump, turtle power: the game's join
    if turtle < 0 && bank[4..8].iter().any(|&b| b) {
        if let Some(t) = free_turtle(player, &states) {
            TURTLE[player].store(t as i8, Ordering::Release);
            turtle = t as i8;
            *c = Choice { given: Some(std::time::Instant::now()), ..Choice::default() };
        }
    }
    let direction = if bank[2] { -1 } else if bank[3] { 1 } else { 0 };
    if turtle >= 0 && direction != 0 && c.held == 0 && states[turtle as usize] == MENU && choosing() {
        let from = turtle as usize;
        let next = (1..TURTLES)
            .map(|i| (from as i32 + direction as i32 * i as i32).rem_euclid(TURTLES as i32) as usize)
            .find(|&t| free_turtle(t, &states) == Some(t));
        if let Some(t) = next {
            MOVE_TO[player].store(t as i8, Ordering::Release);
        }
    }
    c.held = direction;
    match turtle {
        t if t >= 0 => (Some(t as usize), t as usize),
        _ => (None, free_turtle(player, &states).unwrap_or(player)),
    }
}

/// Milliseconds since the payload's start.
fn now_ms() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

/// The character select screen running (its `Update` within the last 0.2 s: the object
/// alive), its countdown not over.
fn choosing() -> bool {
    CHOOSING.load(Ordering::Acquire) && now_ms() <= CHARSEL_SEEN.load(Ordering::Acquire) + 200
}

extern "C" fn game_update(game: mono::P) {
    GAME.store(game as usize, Ordering::Release);
}

extern "C" fn charsel_update(charsel: mono::P) {
    let Some(f) = FIELDS.get() else { return };
    if charsel.is_null() {
        return;
    }
    let c = charsel as *const u8;
    let open = unsafe { mono::read::<u8>(c, f.active) } != 0 && unsafe { mono::read::<f32>(c, f.current_time) } > 0.5;
    CHARSEL.store(charsel as usize, Ordering::Release);
    CHARSEL_SEEN.store(now_ms(), Ordering::Release);
    CHOOSING.store(open, Ordering::Release);
}

/// The test menu's free play (`TestPreferences` pref 10: `Game.CanSubtractCredit` always true)
/// from the common option (`WAL_FREEPLAY`, `WAL_RAWTHRILLS_FREEPLAY`), at the first frame; the
/// game's own setting when neither is set.
fn free_play() {
    const FREE_PLAY: i32 = 10;
    let Some(on) = wal_payload_common::free_play("WAL_RAWTHRILLS_FREEPLAY") else { return };
    let Some(m) = mono::mono() else { return };
    let class = m.class(m.image("Assembly-CSharp"), "", "TestPreferences");
    let Some(prefs) = m.invoke(m.method(class, "get_Instance", 0), std::ptr::null_mut(), &mut []).filter(|p| !p.is_null()) else {
        log!("tmnt: no test preferences: free play left");
        return;
    };
    let (mut pref, mut value) = (FREE_PLAY, on as i32);
    // Prefs_Set(Int32, Int32): the first of its overloads
    m.invoke(m.method(class, "Prefs_Set", 2), prefs, &mut [(&mut pref as *mut i32).cast(), (&mut value as *mut i32).cast()]);
    let now = m
        .invoke(m.method(class, "Prefs_GetI", 1), prefs, &mut [(&mut pref as *mut i32).cast()])
        .filter(|r| !r.is_null())
        .map(|r| unsafe { mono::read::<i32>(r as *const u8, mono::BOXED) });
    log!("tmnt: free play {} (the game's setting now {now:?})", if on { "on" } else { "off" });
}

/// The game's hooks for the turtles' choice, at its first frame.
fn hook_choice() {
    let Some(m) = mono::mono() else { return };
    let image = m.image("Assembly-CSharp");
    let class = |n: &str| m.class(image, "", n);
    let offset = |c: &str, n: &str| m.offset(m.field(class(c), n));
    let fader = class("SpriteColorFade");
    let front_end = class("FrontEndControl");
    let fields = Fields {
        player_info: offset("Game", "m_playerInfo"),
        state: offset("PlayerInfo", "m_playerState"),
        active: offset("CharSelScript", "m_active"),
        current_time: offset("CharSelScript", "m_currentTime"),
        faded_in: offset("CharSelScript", "m_FadedIn"),
        front_end: offset("CharSelScript", "m_frontEndControl"),
        faders: ["m_charSpriteFaders", "m_charSpriteFaders2", "m_charSpriteFaders3"].map(|n| offset("FrontEndControl", n)),
        reset: m.method(fader, "Reset", 0),
        to_start_color: m.method(fader, "SetToStartColor", 0),
        set_cycle_start: m.method(class("PlayerInfo"), "SetCycleStartTime", 0),
        reset_tickets: m.method(class("PlayerInfo"), "ResetTickets", 0),
        voices: ["PlayStartVOLeo", "PlayStartVOMike", "PlayStartVODon", "PlayStartVORaph"].map(|n| m.method(front_end, n, 0)),
    };
    let found = [fields.player_info, fields.state, fields.active, fields.current_time, fields.faded_in, fields.front_end].iter().all(|&o| o != 0)
        && !fields.reset.is_null()
        && !fields.to_start_color.is_null();
    if !found {
        log!("tmnt: the game's player fields not found: turtle i for player i");
        return;
    }
    let _ = FIELDS.set(fields);
    let game = m.prefix(m.method(class("Game"), "Update", 0), game_update);
    let charsel = m.prefix(m.method(class("CharSelScript"), "Update", 0), charsel_update);
    log!("tmnt: turtles chosen by the players (Game.Update {game}, CharSelScript.Update {charsel})");
}

/// A move asked on the character select screen: `player`'s turtle `from` left (its player
/// info out of the game, its picture back to its start colour), `to` joined (the screen fades
/// it in at its next update) with its voice.
fn move_turtle(m: &mono::Mono, f: &Fields, player: usize, to: usize) {
    let from = TURTLE[player].load(Ordering::Acquire);
    let charsel = CHARSEL.load(Ordering::Acquire) as *mut u8;
    let Some(states) = turtle_states() else { return };
    if from < 0 || charsel.is_null() || !choosing() || states[from as usize] != MENU || states[to] != NOT_IN_GAME {
        return;
    }
    let from = from as usize;
    let game = GAME.load(Ordering::Acquire) as *const u8;
    let infos = unsafe { mono::array_items(mono::read::<*const u8>(game, f.player_info)) };
    let (old, new) = (infos[from] as *mut u8, infos[to] as *mut u8);
    unsafe {
        mono::write::<i32>(old, f.state, NOT_IN_GAME);
        mono::write::<i32>(new, f.state, MENU);
    }
    m.invoke(f.set_cycle_start, new.cast(), &mut []);
    m.invoke(f.reset_tickets, new.cast(), &mut []);
    // the old turtle's picture: faded in again at a later join
    let faded_in = unsafe { mono::read::<*mut u8>(charsel, f.faded_in) };
    if !faded_in.is_null() {
        unsafe { mono::write::<u8>(faded_in, mono::ARRAY_DATA + from, 0) };
    }
    let front_end = unsafe { mono::read::<*const u8>(charsel, f.front_end) };
    if !front_end.is_null() {
        for &faders in &f.faders {
            let faders = unsafe { mono::array_items(mono::read::<*const u8>(front_end, faders)) };
            if let Some(&fader) = faders.get(from).filter(|p| !p.is_null()) {
                m.invoke(f.reset, fader as mono::P, &mut []);
                m.invoke(f.to_start_color, fader as mono::P, &mut []);
            }
        }
        m.invoke(f.voices[to], front_end as mono::P, &mut []);
    }
    TURTLE[player].store(to as i8, Ordering::Release);
    log!("tmnt: player {} from turtle {} to {}", player + 1, from, to);
}

/// Each frame, on the game's thread (`IOManager.Update`): free play and the hooks once, the
/// moves asked.
fn frame() {
    static HOOKED: std::sync::Once = std::sync::Once::new();
    HOOKED.call_once(|| {
        free_play();
        hook_choice();
        if let (true, Some(m)) = (hideout_open(), mono::mono()) {
            hook_level_select(m);
        }
    });
    static HIDEOUT: AtomicBool = AtomicBool::new(false);
    if !HIDEOUT.load(Ordering::Relaxed) && (!hideout_open() || open_hideout()) {
        HIDEOUT.store(true, Ordering::Relaxed);
    }
    if let (true, Some(m)) = (hideout_open(), mono::mono()) {
        light_hideout(m);
    }
    let (Some(m), Some(f)) = (mono::mono(), FIELDS.get()) else { return };
    for player in 0..TURTLES {
        let to = MOVE_TO[player].load(Ordering::Acquire);
        if to >= 0 {
            move_turtle(m, f, player, to as usize);
            MOVE_TO[player].store(NO_TURTLE, Ordering::Release);
        }
    }
}

fn resolve(name: &str, module: &str) -> Option<usize> {
    static PATCHED: AtomicBool = AtomicBool::new(false);
    if !PATCHED.load(Ordering::Acquire) && patch_game() {
        PATCHED.store(true, Ordering::Release);
    }
    let found = match module {
        "hasp_linux_31655.dll" => hasp(name),
        "rio2.dll" => rio2(name),
        "libc.dll" => (name == "system").then_some(system as *const () as usize),
        "unitynatives.dll" => natives(name),
        _ => return None,
    };
    if found.is_none() {
        log!("tmnt: {module}!{name} not emulated");
    }
    found
}

// --- the HASP dongle ----------------------------------------------------------------------

const HASP_HANDLE: i32 = 1;

unsafe extern "system" fn hasp_login_scope(_feature: i32, _scope: *const c_char, _vendor: *const c_char, handle: *mut i32) -> i32 {
    if !handle.is_null() {
        unsafe { *handle = HASP_HANDLE };
    }
    0
}

/// `hasp_logout`, `hasp_read`, `hasp_write`: done (`DongleControl.SetupFunctions` probes them
/// once with a dummy buffer address: nothing written).
unsafe extern "system" fn hasp_ok() -> i32 {
    0
}

fn hasp(name: &str) -> Option<usize> {
    Some(match name {
        "hasp_login_scope" => hasp_login_scope as *const () as usize,
        "hasp_logout" | "hasp_read" | "hasp_write" => hasp_ok as *const () as usize,
        _ => return None,
    })
}

// --- the RIO 2 board ----------------------------------------------------------------------

const RIO_HANDLE: i32 = 1;
const RIO_OK: i32 = 0;
const RIO_INVALID_PIN: i32 = 8;
/// The board's serial number (`rio2_serialno`, `rio2_info`).
const SERIAL: &[u8] = b"WAL00001\0";
/// A PWM pin's full scale.
const PWM_MAX: u32 = 4095;

/// The cabinet's lamps by PWM pin (`IOManager.CabinetLightMappings`: `CabinetLight` order).
const LAMPS: [(i32, &str); 30] = [
    (42, "P1_LmpStart"),
    (43, "P1_LmpTurtlePower"),
    (44, "P1_LmpAttackJump"),
    (45, "P2_LmpStart"),
    (46, "P2_LmpTurtlePower"),
    (47, "P2_LmpAttackJump"),
    (48, "P3_LmpStart"),
    (49, "P3_LmpTurtlePower"),
    (50, "P3_LmpAttackJump"),
    (51, "P4_LmpStart"),
    (52, "P4_LmpTurtlePower"),
    (53, "P4_LmpAttackJump"),
    (54, "FrontTMolding_Red"),
    (55, "FrontTMolding_Green"),
    (56, "FrontTMolding_Blue"),
    (57, "MonitorTMolding_Red"),
    (58, "MonitorTMolding_Green"),
    (59, "MonitorTMolding_Blue"),
    (60, "ControlPanelStrip_Red"),
    (61, "ControlPanelStrip_Green"),
    (62, "ControlPanelStrip_Blue"),
    (64, "SpeakerBacklight"),
    (66, "MiniMarqueeBacklight"),
    (72, "MarqueeUplighting"),
    (73, "TurtlesUplighting"),
    (74, "EdgeglowUplighting"),
    (75, "TurtlesTranslite"),
    (67, "CenterTMolding_Red"),
    (68, "CenterTMolding_Green"),
    (69, "CenterTMolding_Blue"),
];

/// Every other board function: done, its out structures left as the game gave them (pin
/// modes, watchdog, ticket and coin meters, secure link, audio, waveforms).
unsafe extern "system" fn rio_ok() -> i32 {
    RIO_OK
}

/// `rio2_update`: each frame (`IOManager.Update`), on the game's thread.
unsafe extern "system" fn rio_update(_handle: i32) -> i32 {
    frame();
    RIO_OK
}

unsafe extern "system" fn rio_enumerate() -> u32 {
    1
}

unsafe extern "system" fn rio_serialno(_index: u32) -> *const u8 {
    SERIAL.as_ptr()
}

unsafe extern "system" fn rio_dev_init(handle: *mut i32, _serial: *const c_void) -> i32 {
    if !handle.is_null() {
        unsafe { *handle = RIO_HANDLE };
    }
    RIO_OK
}

/// `Rio2_Dev_Info_LOWLEVEL`: firmware version, serial number (16 bytes), firmware package
/// name (33 bytes), then nine counters (pin configuration ids, disconnects, reconnects, boot
/// signals, uptime, watchdog count, state, time left).
unsafe extern "system" fn rio_info(_handle: i32, info: *mut u8) -> i32 {
    if info.is_null() {
        return 7;
    }
    unsafe {
        std::ptr::write_bytes(info, 0, 88);
        *(info as *mut u16) = 0x0100;
        std::ptr::copy_nonoverlapping(SERIAL.as_ptr(), info.add(2), SERIAL.len() - 1);
        let package = b"RIO2";
        std::ptr::copy_nonoverlapping(package.as_ptr(), info.add(18), package.len());
    }
    RIO_OK
}

unsafe extern "system" fn rio_pin_get_value(_handle: i32, pin: i32, value: *mut u32) -> i32 {
    if value.is_null() {
        return 7;
    }
    let v = match usize::try_from(pin).ok().and_then(|p| GPIO.get(p)) {
        Some(counter) => counter.load(Ordering::Relaxed),
        None => 0,
    };
    unsafe { *value = v };
    RIO_OK
}

unsafe extern "system" fn rio_switch_matrix_value(_handle: i32, bank: u8, index: u8, value: *mut u32) -> i32 {
    if value.is_null() {
        return 7;
    }
    let Some(counter) = MATRIX.get(bank as usize * 8 + index as usize).filter(|_| index < 8) else {
        return RIO_INVALID_PIN;
    };
    unsafe { *value = counter.load(Ordering::Relaxed) };
    RIO_OK
}

unsafe extern "system" fn rio_pin_set_value(_handle: i32, pin: i32, value: u32) -> i32 {
    if let Some((_, name)) = LAMPS.iter().find(|(p, _)| *p == pin) {
        outputs::set(name, (value.min(PWM_MAX) * 255 / PWM_MAX) as i32);
    }
    RIO_OK
}

fn rio2(name: &str) -> Option<usize> {
    Some(match name {
        "rio2_update" => rio_update as *const () as usize,
        "rio2_enumerate" => rio_enumerate as *const () as usize,
        "rio2_serialno" => rio_serialno as *const () as usize,
        "rio2_dev_init" => rio_dev_init as *const () as usize,
        "rio2_info" => rio_info as *const () as usize,
        "rio2_pin_get_value" => rio_pin_get_value as *const () as usize,
        "rio2_switch_matrix_value" => rio_switch_matrix_value as *const () as usize,
        "rio2_pin_set_value" => rio_pin_set_value as *const () as usize,
        _ if name.starts_with("rio2_") => rio_ok as *const () as usize,
        _ => return None,
    })
}

// --- libc ---------------------------------------------------------------------------------

/// `system`: the cabinet's shell commands (udev rules, USB stick mount, `sync`), not run.
unsafe extern "system" fn system(command: *const c_char) -> i32 {
    if !command.is_null() {
        log!("tmnt: system(\"{}\") not run", unsafe { CStr::from_ptr(command) }.to_string_lossy());
    }
    0
}

// --- UnityNatives -------------------------------------------------------------------------

/// The dongle's lifetime coin count (`HaspWriteLifetimeCoinCount`), for this run.
static LIFETIME_COINS: AtomicI32 = AtomicI32::new(0);

/// `Set*Delegate`, `GetRIOKeys`, `WriteCoinAuditsToFile`: nothing to do.
unsafe extern "system" fn nothing() {}

/// `ReadCoinAuditsFromFile`: no audit file (the game starts its audits afresh).
unsafe extern "system" fn no_file() -> i32 {
    0
}

/// `GetPeriodicRebootInfo`: no periodic reboot (the reboot time out of reach).
unsafe extern "system" fn periodic_reboot_info(time: *mut f32, delay: *mut f32) {
    unsafe {
        if !time.is_null() {
            *time = 1.0e9;
        }
        if !delay.is_null() {
            *delay = 60.0;
        }
    }
}

/// `GetSprintInfo`: sprint by a double tap or by holding a direction 0.75 s.
unsafe extern "system" fn sprint_info(double_tap: *mut i32, hold: *mut i32, hold_time: *mut f32) {
    unsafe {
        if !double_tap.is_null() {
            *double_tap = 1;
        }
        if !hold.is_null() {
            *hold = 1;
        }
        if !hold_time.is_null() {
            *hold_time = 0.75;
        }
    }
}

/// `Wave.Update`, once all of a wave's spawns are out: the wave ends (GO arrow, camera released)
/// when its enemies are dead, or at once for waves that end when all are spawned; enemies
/// dropped in by `Level.DropInEnemies` get a moment to be counted.
unsafe extern "system" fn check_wave_complete(since_drop_in: f32, alive: i32, end_when_all_spawned: i32) -> i32 {
    (since_drop_in >= 0.5 && (end_when_all_spawned != 0 || alive <= 0)) as i32
}

/// `EnemyPawn.CanAttack`, after the game's own cap on enemies attacking one turtle. The
/// player's time ratio is the credit's play time against the operator's target (1 and over:
/// past it). Before that, a player under half health hit in the last 5 seconds gets a
/// breather from enemies that hit within the last 3.
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn allow_attack(
    _boss: i32,
    damage_last5: f32,
    _damage_last8: f32,
    _enemy_damage_last5: f32,
    _health_ratio: f32,
    player_health_ratio: f32,
    player_time_ratio: f32,
    _since_damaged: f32,
    since_damage_dealt: f32,
) -> i32 {
    let allow = if player_time_ratio >= 1.0 {
        true
    } else if damage_last5 > 0.0 && player_health_ratio < 0.5 {
        since_damage_dealt > 3.0
    } else {
        true
    };
    allow as i32
}

/// Damage taken by a player: the operator's modifier, rising up to twice that once the
/// credit's play time goes past the cycle control time.
unsafe extern "system" fn current_damage_mod(cycle_time: f32, cycle_control_time: f32, game_damage_mod: f32) -> f32 {
    let over = if cycle_control_time > 0.0 { (cycle_time - cycle_control_time) / cycle_control_time } else { 0.0 };
    game_damage_mod * (1.0 + over.clamp(0.0, 1.0))
}

/// Hits in a row before a boss turns invincible, fewer as it weakens.
unsafe extern "system" fn boss_invincibility_hits(health: f32, max_health: f32) -> i32 {
    let ratio = if max_health > 0.0 { health / max_health } else { 1.0 };
    if ratio > 0.66 {
        5
    } else if ratio > 0.33 {
        4
    } else {
        3
    }
}

/// Player throws (the target within 3 units): a close Foot soldier in front, to the left or
/// right. The game then checks the room behind the player for the over-the-shoulder throw,
/// else tries the throw into the screen.
unsafe extern "system" fn throw_check(dist: f32, from_forward: f32, from_right: f32) -> i32 {
    (dist <= 1.5 && from_forward <= 45.0 && (from_right <= 45.0 || from_right >= 135.0)) as i32
}

/// Enemy grab from behind (same facing as the turtle), Mouser grab from the front; the game
/// then moves the enemy 0.75 units from the turtle.
unsafe extern "system" fn restrain_check(dist: f32, between_forwards: f32, _vertical: f32) -> i32 {
    (dist <= 1.5 && between_forwards <= 60.0) as i32
}

/// Thrown objects settle on their second bounce: flat on the nearest quarter turn.
unsafe extern "system" fn rot_z_target(euler_z: f32) -> f32 {
    (euler_z / 90.0).round() * 90.0
}

/// A rectangular box lies on its long side.
unsafe extern "system" fn rot_x_target(rect_shape: i32, euler_x: f32) -> f32 {
    if rect_shape != 0 {
        if euler_x >= 180.0 { 360.0 } else { 0.0 }
    } else {
        (euler_x / 90.0).round() * 90.0
    }
}

/// `Game.m_JumpGravity`.
const JUMP_GRAVITY: f32 = 25.0;

/// `Pawn.UpdateJump`: the jump's height and vertical speed one step on; true when the pawn
/// has landed.
unsafe extern "system" fn new_height(base_offset: *mut f32, velocity: *mut f32, delta: f32, gravity_on: i32) -> i32 {
    if base_offset.is_null() || velocity.is_null() || delta <= 0.0 {
        return 0;
    }
    unsafe {
        if gravity_on != 0 {
            *velocity -= JUMP_GRAVITY * delta;
        }
        *base_offset += *velocity * delta;
        if *base_offset > 0.0 || *velocity > 0.0 {
            return 0;
        }
        *base_offset = 0.0;
        *velocity = 0.0;
    }
    1
}

/// The turtle's ground circle stays on the ground during jumps: the pawn's base offset is
/// original + jump height + elevator; `modifier` raises it to nearby ground.
unsafe extern "system" fn circle_y(start_y: f32, offset: f32, original_offset: f32, elevator_offset: f32, modifier: f32) -> f32 {
    let jump = (offset - original_offset - elevator_offset).max(0.0);
    start_y - jump + modifier
}

/// `PlayerPawn` turning to its target: at most its turn speed (degrees per second).
unsafe extern "system" fn angle_delta(max_speed: f32, delta: f32, angle: f32) -> f32 {
    (max_speed * delta).min(angle)
}

unsafe extern "system" fn hasp_login(_feature: i32, handle: *mut i32) -> i32 {
    if !handle.is_null() {
        unsafe { *handle = HASP_HANDLE };
    }
    0
}

/// The dongle's version: 0 (`DongleControl.DongleVersionOkay` wants one no newer than the
/// game's `s_RequiredDongleVersion`, 0; a newer one ends the game at boot).
unsafe extern "system" fn hasp_read_version(_handle: i32, version: *mut i32) -> i32 {
    if !version.is_null() {
        unsafe { *version = 0 };
    }
    0
}

unsafe extern "system" fn hasp_read_coins(_handle: i32, count: *mut i32) -> i32 {
    if !count.is_null() {
        unsafe { *count = LIFETIME_COINS.load(Ordering::Relaxed) };
    }
    0
}

unsafe extern "system" fn hasp_write_coins(_handle: i32, count: *mut i32) -> i32 {
    if !count.is_null() {
        LIFETIME_COINS.store(unsafe { *count }, Ordering::Relaxed);
    }
    0
}

/// Country code and cabinet type: 0 (the standard cabinet).
unsafe extern "system" fn hasp_read_byte_zero(_handle: i32, value: *mut u8) -> i32 {
    if !value.is_null() {
        unsafe { *value = 0 };
    }
    0
}

/// Cabinet template: 1.
unsafe extern "system" fn hasp_read_template(_handle: i32, value: *mut u8) -> i32 {
    if !value.is_null() {
        unsafe { *value = 1 };
    }
    0
}

unsafe extern "system" fn hasp_read_serial(_handle: i32, value: *mut i32) -> i32 {
    if !value.is_null() {
        unsafe { *value = 1 };
    }
    0
}

/// `HaspLogout` and the other writes: done.
unsafe extern "system" fn hasp_native_ok() -> i32 {
    0
}

fn natives(name: &str) -> Option<usize> {
    let f: *const () = match name {
        "GetPeriodicRebootInfo" => periodic_reboot_info as *const (),
        "GetSprintInfo" => sprint_info as *const (),
        "CheckWaveComplete" => check_wave_complete as *const (),
        "AllowAttack" => allow_attack as *const (),
        "CurrentDamageMod" => current_damage_mod as *const (),
        "BossInvincibilityHits" => boss_invincibility_hits as *const (),
        "ThrowCheck" | "ThrowCheckScreen" => throw_check as *const (),
        "RestrainCheck" | "RestrainCheckMouser" => restrain_check as *const (),
        "GetRotZTarget" => rot_z_target as *const (),
        "GetRotXTarget" => rot_x_target as *const (),
        "GetNewHeight" => new_height as *const (),
        "GetCircleY" => circle_y as *const (),
        "GetAngleDelta" => angle_delta as *const (),
        "ReadCoinAuditsFromFile" => no_file as *const (),
        "GetRIOKeys" | "WriteCoinAuditsToFile" => nothing as *const (),
        _ if name.starts_with("SetHasp") && name.ends_with("Delegate") => nothing as *const (),
        "HaspLogin" => hasp_login as *const (),
        "HaspReadDongleVersion" => hasp_read_version as *const (),
        "HaspReadLifetimeCoinCount" => hasp_read_coins as *const (),
        "HaspWriteLifetimeCoinCount" => hasp_write_coins as *const (),
        "HaspReadCountryCode" | "HaspReadCabType" => hasp_read_byte_zero as *const (),
        "HaspReadCabTemplate" => hasp_read_template as *const (),
        "HaspReadCabSerialNum" => hasp_read_serial as *const (),
        "HaspLogout" | "HaspWriteCountryCode" | "HaspWriteCabType" | "HaspWriteCabTemplate" | "HaspWriteCabSerialNum" => {
            hasp_native_ok as *const ()
        }
        _ => return None,
    };
    Some(f as usize)
}
