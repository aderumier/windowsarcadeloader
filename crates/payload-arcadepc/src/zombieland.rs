//! Zombie Land (ICE, `CrazyZombie.exe`, `0425679653_Normal_ShootZombie`, Unity 5.2, Mono,
//! 32-bit) in its community PC package: `WAL_ARCADEPC_BOARD=zombieland`.
//!
//! The package's `Assembly-CSharp.dll` is patched to call `DesktopControls.dll`, which replaces
//! the cabinet's USB I/O board (`TOPUSB.dll`, a UART over HID; absent, the game runs without
//! it): a TCP server on `127.0.0.1:33610` (`ZombieInputBridge`) takes 64-byte frames, the input
//! of four guns, and the game starts the package's `Controls/ZombieLandInput.exe` (raw input
//! mice) to send them. The profile hides `Controls`: this payload sends the frames instead,
//! from the virtual sticks (every 8 ms; the game drops a state older than 250 ms):
//!
//! * `0..4` the magic `0x32494C5A` (`ZLI2`, little endian), `4 + i` player `i` connected (1);
//! * `8 + 4i` / `24 + 4i` player `i`'s aim, floats 0..1 in the game window from its left /
//!   bottom (the mod maps it onto its internal picture, letterboxed in the window);
//! * `40 + i` start, `44 + i` trigger, `48 + i` coin (a credit on the press);
//! * `52..57` the operator's keys: `KeyM` (the operator menu), up, down, left, right.
//!
//! `ZombieLand.settings.xml` (beside the executable, the run directory's own: the profile
//! hides the dump's) is the mod's display settings: its internal picture (the screen's largest
//! 16:9 size, the window is the whole screen: Unity windowed borderless on the monitor), the
//! anti-aliasing (the game's), `hideCrosshairs` (the common crosshair option: on, the game's
//! own gun marks). The game's free play (`Root.GameMode.Free Play` of
//! `StreamingAssets/SetUp/TOP_htGameSetting.ini`, the operator menu's) follows the common free
//! play option.
//!
//! Natives: `trigger start coin` (each player), `menu up down left right` (the operator's).
//!
//! Outputs (`WAL_OUTPUTS`): the game still writes the cabinet board's outputs, each as
//! `<Name>value</Name>` added to `Framework_UART_Manager.UART_strHardWareOutput` (the names of
//! `TOP_UART_Write.ini`), and `Framework_UART_Manager.Update` parses them each frame
//! (`SetMCUData`, into `UART_Write_ControlData`, which only the package's removed board polling
//! read). `SetMCUData` is replaced: the same string to the network outputs. `nPSureButtonLight`
//! `Pn_LmpStart`, `nPGunLight` `Pn_LmpGun`, `nPShakeMotor` (the gun's motor, its power while
//! the gun fires, 0 after) `Pn_GunMotor`, `Pn_GunRecoil` (on while it runs) and `Pn_CtmRecoil`
//! (pulses while it runs), `nPBlowerControl` `Pn_AirFront`; the others (`GameStates0..3`,
//! `MachineSideLight1..3`, `MachineRGB..`, `SeatLight`, `BoxLight`, `Ticket..`) by their own
//! names.
//!
//! Stages (`WAL_ZOMBIELAND_UNLOCK`, on by default): the stage select keeps a stage locked until
//! the stages it depends on are played in the game (`SelectStageData.IsLock`): patched to
//! `false`, every stage open from the first choice.

use std::io::Write;
use std::net::TcpStream;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::mono::{self, P, mono};
use wal_payload_common::{gun, input, log, outputs};

const PLAYERS: usize = 4;
const PORT: u16 = 33610;
const MAGIC: u32 = 843_664_474;

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Trigger,
    Start,
    Coin,
    /// An operator key: its byte after 52.
    Cabinet(usize),
}

const NATIVES: &[(&str, Native)] = &[
    ("trigger", Native::Trigger),
    ("start", Native::Start),
    ("coin", Native::Coin),
    ("menu", Native::Cabinet(0)),
    ("up", Native::Cabinet(1)),
    ("down", Native::Cabinet(2)),
    ("left", Native::Cabinet(3)),
    ("right", Native::Cabinet(4)),
];

const DEFAULTS: &[(&str, &str)] = &[
    ("b1", "trigger"),
    ("start", "start"),
    ("coin", "coin"),
    ("test", "menu"),
    ("service", "menu"),
    ("up", "up"),
    ("down", "down"),
    ("left", "left"),
    ("right", "right"),
];

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(NATIVES, DEFAULTS))
}

/// The bridge's frame of the virtual sticks now.
fn frame() -> [u8; 64] {
    let mut f = [0u8; 64];
    f[0..4].copy_from_slice(&MAGIC.to_le_bytes());
    for player in 0..PLAYERS {
        let stick = input(player);
        f[4 + player] = 1;
        let (x, y) = gun::gun_of_player_in_picture(player).unwrap_or((0.5, 0.5));
        f[8 + 4 * player..12 + 4 * player].copy_from_slice(&x.clamp(0.0, 1.0).to_le_bytes());
        f[24 + 4 * player..28 + 4 * player].copy_from_slice(&(1.0 - y.clamp(0.0, 1.0)).to_le_bytes());
        map().for_each_pressed(&stick, |n| match n {
            Native::Start => f[40 + player] = 1,
            Native::Trigger => f[44 + player] = 1,
            Native::Coin => f[48 + player] = 1,
            Native::Cabinet(k) if player == 0 => f[52 + k] = 1,
            Native::Cabinet(_) => {}
        });
    }
    f
}

/// Feeds the game's bridge, connecting again whenever it drops.
fn bridge() {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], PORT));
    let mut logged = false;
    loop {
        let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_millis(100)) else {
            std::thread::sleep(Duration::from_millis(250));
            continue;
        };
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        if !logged {
            log!("zombieland: connected to the game's input bridge (port {PORT})");
            logged = true;
        }
        while stream.write_all(&frame()).is_ok() {
            std::thread::sleep(Duration::from_millis(8));
        }
        log!("zombieland: input bridge closed, reconnecting");
    }
}

/// The internal picture: the screen's largest 16:9 size (the mod's limits 640x360..7680x4320).
fn picture_size() -> (u32, u32) {
    let (w, h) = gun::screen_size();
    let (w, h) = (w.max(1.0) as u32, h.max(1.0) as u32);
    let (w, h) = if w * 9 >= h * 16 { (h * 16 / 9, h) } else { (w, w * 9 / 16) };
    (w.clamp(640, 7680), h.clamp(360, 4320))
}

/// `ZombieLand.settings.xml` in the run directory (the player entries the mod's input program
/// read: none, the profile hides it).
fn settings() {
    const NAME: &str = "ZombieLand.settings.xml";
    let (w, h) = picture_size();
    let hide = !wal_payload_common::crosshairs(true);
    let text = format!(
        "<zombieland version=\"2\" width=\"{w}\" height=\"{h}\" music=\"True\" motion=\"True\" volume=\"0.3\" antiAliasing=\"0\" hideCrosshairs=\"{}\" />\r\n",
        if hide { "True" } else { "False" }
    );
    // the dump's is hidden: never write through a link into it
    if std::fs::symlink_metadata(NAME).is_ok_and(|m| m.file_type().is_symlink()) {
        log!("zombieland: {NAME} is a link into the dump, left alone");
        return;
    }
    match std::fs::write(NAME, text) {
        Ok(()) => log!("zombieland: {NAME}: picture {w}x{h}, crosshairs {}", if hide { "hidden" } else { "shown" }),
        Err(e) => log!("zombieland: {NAME}: {e}"),
    }
}

/// The operator menu's free play in `TOP_htGameSetting.ini` (rewritten when it differs).
fn free_play() {
    const PATH: &str = "CrazyZombie_Data/StreamingAssets/SetUp/TOP_htGameSetting.ini";
    const KEY: &str = "Root.GameMode.Free Play";
    let Some(free) = wal_payload_common::free_play("WAL_ZOMBIELAND_FREEPLAY") else { return };
    let Ok(text) = std::fs::read_to_string(PATH) else {
        log!("zombieland: {PATH} not found, free play left to the game");
        return;
    };
    let value = if free { "1" } else { "0" };
    let mut changed = false;
    let mut found = false;
    let lines: Vec<String> = text
        .lines()
        .map(|l| match l.split_once('=') {
            Some((k, v)) if k.trim() == KEY => {
                found = true;
                changed |= v.trim() != value;
                format!("{KEY}={value}")
            }
            _ => l.to_string(),
        })
        .collect();
    if !found {
        log!("zombieland: no {KEY} in {PATH}, free play left to the game");
        return;
    }
    if changed {
        let mut out = lines.join("\r\n");
        out.push_str("\r\n");
        if let Err(e) = std::fs::write(PATH, out) {
            log!("zombieland: {PATH}: {e}");
            return;
        }
    }
    log!("zombieland: free play {}", if free { "on" } else { "off" });
}

/// The address of `Framework_UART_Manager.UART_strHardWareOutput` (a string reference).
static HARDWARE_OUTPUT: AtomicUsize = AtomicUsize::new(0);

/// A managed string's characters (at most `max`).
fn managed_string(s: *const u8, max: usize) -> String {
    if s.is_null() {
        return String::new();
    }
    // its length (i32) after the object header, then its UTF-16 characters
    let len = unsafe { mono::read::<i32>(s, 2 * size_of::<usize>()) }.clamp(0, max as i32) as usize;
    let chars: Vec<u16> = (0..len).map(|i| unsafe { mono::read::<u16>(s, 2 * size_of::<usize>() + 4 + 2 * i) }).collect();
    String::from_utf16_lossy(&chars)
}

/// One output the game wrote, by the board's name, to the network outputs.
fn output(name: &str, value: i32) {
    let player = |suffix: &str| {
        name.strip_suffix(suffix)
            .and_then(|n| n.strip_suffix('P'))
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|n| (1..=PLAYERS).contains(n))
    };
    if let Some(n) = player("SureButtonLight") {
        outputs::set(&format!("P{n}_LmpStart"), value);
    } else if let Some(n) = player("GunLight") {
        outputs::set(&format!("P{n}_LmpGun"), value);
    } else if let Some(n) = player("ShakeMotor") {
        outputs::set(&format!("P{n}_GunMotor"), value);
        outputs::set(&format!("P{n}_GunRecoil"), (value > 0) as i32);
        if value > 0 {
            outputs::set(&format!("P{n}_CtmRecoil"), 1);
        }
    } else if let Some(n) = player("BlowerControl") {
        outputs::set(&format!("P{n}_AirFront"), value);
    } else {
        outputs::set(name, value);
    }
}

/// `Framework_UART_Manager.SetMCUData` (each frame, from its `Update`, which then empties the
/// string): the outputs written since the last frame, `<Name>value</Name>` each.
extern "C" fn set_mcu_data(_this: P) {
    let slot = HARDWARE_OUTPUT.load(Ordering::Relaxed);
    if slot == 0 {
        return;
    }
    let text = managed_string(unsafe { *(slot as *const *const u8) }, 1 << 16);
    let mut rest = text.as_str();
    while let Some(open) = rest.find('<') {
        rest = &rest[open + 1..];
        let Some(close) = rest.find('>') else { break };
        let name = &rest[..close];
        rest = &rest[close + 1..];
        if name.starts_with('/') {
            continue;
        }
        let Some(end) = rest.find('<') else { break };
        if let Ok(value) = rest[..end].trim().parse::<i32>() {
            output(name, value);
        }
    }
}

/// Once Mono has loaded the game: `SetMCUData` replaced (the outputs).
/// All stages open (`WAL_ZOMBIELAND_UNLOCK`, on by default).
fn unlock() -> bool {
    std::env::var("WAL_ZOMBIELAND_UNLOCK").map_or(true, |v| !matches!(v.trim(), "0" | "false" | "off"))
}

/// Once Mono has loaded the game: the stage locks and the outputs.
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
            log!("zombieland: Assembly-CSharp not loaded: stages and outputs unchanged");
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    // attached from a thread started now: this mono.dll (Unity 5.2) crashes attaching a thread
    // created before its garbage collector started (unknown to it)
    let image = image as usize;
    let _ = std::thread::spawn(move || {
        let image = image as P;
        if !m.attach() {
            log!("zombieland: Mono thread attach failed: stages and outputs unchanged");
            return;
        }
        if unlock() {
            unlock_stages(m, image);
        }
        if outputs::enabled() {
            hook_set_mcu_data(m, image);
        }
    })
    .join();
}

/// `SelectStageData.IsLock(StageList)`: a stage stays locked while a stage it depends on is in
/// the list not yet played (`DependStageID`, the key's `-` list); patched to `false` before its
/// first compilation (the stage select): every stage open.
fn unlock_stages(m: &'static mono::Mono, image: P) {
    let class = m.class(image, "", "SelectStageData");
    match m.il_code(m.method(class, "IsLock", 1)) {
        // no exception clauses: any body, nops then `ldc.i4.0; ret`
        Some(il) if il.len() >= 2 => {
            il.fill(0x00);
            let n = il.len();
            il[n - 2..].copy_from_slice(&[0x16, 0x2A]);
            log!("zombieland: SelectStageData.IsLock = false: every stage open");
        }
        _ => log!("zombieland: SelectStageData.IsLock not found: stages unchanged"),
    }
}

fn hook_set_mcu_data(m: &'static mono::Mono, image: P) {
    let class = m.class(image, "", "Framework_UART_Manager");
    let slot = m.static_addr(class, m.field(class, "UART_strHardWareOutput"));
    if slot.is_null() {
        log!("zombieland: Framework_UART_Manager.UART_strHardWareOutput not found: no outputs");
        return;
    }
    HARDWARE_OUTPUT.store(slot as usize, Ordering::Relaxed);
    let replaced = m.replace(m.method(class, "SetMCUData", 0), set_mcu_data as *const () as usize);
    log!("zombieland: Framework_UART_Manager.SetMCUData {}", if replaced { "replaced: the outputs" } else { "not replaced: no outputs" });
}

pub(crate) fn init(player: usize) {
    settings();
    free_play();
    wal_payload_common::input_filter::init(player, |_| false);
    std::thread::spawn(bridge);
    if unlock() || outputs::enabled() {
        std::thread::spawn(mono_hooks);
    }
    log!("zombieland: four guns, start / coin keys and the operator's keys over the game's bridge");
}
