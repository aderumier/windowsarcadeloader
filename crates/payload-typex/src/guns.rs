//! Type X / X2 lightgun games (`WAL_TYPEX_GUNS=<game>`): per-game gun inputs.
//!
//! These games read their guns from a gun board on a serial port (`WAL_TYPEX_GUN_PORT`, comma
//! separated, default `COM1`). Nothing answers on that port: the guns are written straight into the game's memory instead, every 16 ms:
//! `COM1` is a silent port, and a thread writes each player's trigger, offscreen flag and
//! position (0..=16384) at the game's addresses (RVAs of the game executable, from
//! build of each game).
//!
//! Gun of a player = its virtual stick: position `lx`/`ly`, trigger `b1`; offscreen when the
//! position is at an edge of the screen (lightguns report the edge off screen) or the game's
//! reload button is held (`b2` but in Elevator Action Death Parade, whose right button is the
//! gun's: reload with a mouse or a gun's second button).
//!
//! The guns aim over the whole screen; a game shown in part of it (Elevator Action Death
//! Parade's portrait picture between its bezel) reports that area (`set_picture`): positions
//! are taken relative to it, outside it the gun is off screen.
//!
//! `WAL_TYPEX_GUN_PLAYERS=2,1`: the virtual player driving each gun (default 1,2...), e.g. to
//! calibrate gun 2 with a single mouse.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use wal_payload_common::{log, serial};
use wal_protocol::{Axis, StickState, button};

/// Addresses of one player's gun.
struct Gun {
    /// Trigger and offscreen bytes written (copies, like the positions).
    trigger: &'static [u32],
    offscreen: &'static [u32],
    /// Position words written (raw and processed copies).
    x: &'static [u32],
    y: &'static [u32],
    /// Byte set to 1 only on the first frame of a trigger press.
    trigger_edge: Option<u32>,
    /// Auto-fire byte, follows the trigger.
    auto_fire: Option<u32>,
    /// Subtracted from the x position (a player's half of a 2-screen picture).
    x_offset: i32,
    /// Bits of shared bytes: (RVA, mask, virtual button), set while the button is held.
    bits: &'static [(u32, u8, u32)],
}

struct Game {
    name: &'static str,
    /// Bytes written every frame (e.g. "gun board connected").
    constants: &'static [(u32, u8)],
    guns: &'static [Gun],
    /// Position range: 0..=range (16384 for the Taito gun boards), y: 0..=range_y.
    range: u32,
    range_y: u32,
    /// The guns share one touch input: a gun writes its position only when it fires (its
    /// trigger edge), so the players do not overwrite each other's aim.
    shared_touch: bool,
    /// Credit bytes incremented by each coin press (any player).
    coin_counters: &'static [u32],
    /// Code/data patches the gun mode needs, applied at startup: (RVA, bytes).
    patches: &'static [(u32, &'static [u8])],
    /// Virtual button holding the gun off screen (reload), 0: none (aiming at the edge only).
    reload: u32,
}

const GAIA_ATTACK_4: Game = Game {
    name: "gaia-attack-4",
    // gun board connected (state 2), 4 players
    constants: &[(0x32F068, 0x02), (0x32F069, 0x00), (0x32F06A, 0x00), (0x32F06B, 0x00), (0xB3B820, 0x04)],
    // As the Haunted Museum games (same engine): the 40-byte gun board record (10 bytes a gun:
    // offscreen +2/+3, x +4, y +6, trigger +8), received at +0x32F030, copied to +0x32EFF8,
    // which the game reads while the port is open (COM1 silent) and the state is 1-4.
    guns: &[
        Gun { trigger: &[0x32F038, 0x32F000], offscreen: &[0x32F032, 0x32F033, 0x32EFFA, 0x32EFFB], x: &[0x32F034, 0x32EFFC], y: &[0x32F036, 0x32EFFE], trigger_edge: None, auto_fire: None, x_offset: 0, bits: &[] },
        Gun { trigger: &[0x32F042, 0x32F00A], offscreen: &[0x32F03C, 0x32F03D, 0x32F004, 0x32F005], x: &[0x32F03E, 0x32F006], y: &[0x32F040, 0x32F008], trigger_edge: None, auto_fire: None, x_offset: 0, bits: &[] },
        Gun { trigger: &[0x32F04C, 0x32F014], offscreen: &[0x32F046, 0x32F047, 0x32F00E, 0x32F00F], x: &[0x32F048, 0x32F010], y: &[0x32F04A, 0x32F012], trigger_edge: None, auto_fire: None, x_offset: 0, bits: &[] },
        Gun { trigger: &[0x32F056, 0x32F01E], offscreen: &[0x32F050, 0x32F051, 0x32F018, 0x32F019], x: &[0x32F052, 0x32F01A], y: &[0x32F054, 0x32F01C], trigger_edge: None, auto_fire: None, x_offset: 0, bits: &[] },
    ],
    range: 16384,
    range_y: 16384,
    shared_touch: false,
    coin_counters: &[],
    patches: &[],
    reload: button::B2,
};

const MUSIC_GUNGUN_2: Game = Game {
    name: "music-gungun-2",
    // gun board connected, JVS type
    constants: &[(0x2B8128, 0x02), (0x2B3708, 0x03)],
    // The gun board's 20-byte record (10 bytes a gun: offscreen +2/+3, x +4, y +6, trigger
    // +8), received at +0x2B8100 and copied to +0x2B80E4 (the game's state) when a board packet
    // is parsed: the port is silent, so both records are written (the received one alone never
    // reached the game: aim not moving). Axes 0..0x3FF0.
    guns: &[
        Gun { trigger: &[0x2B8108, 0x2B80EC], offscreen: &[0x2B8102, 0x2B8103, 0x2B80E6, 0x2B80E7], x: &[0x2B8104, 0x2B80E8], y: &[0x2B8106, 0x2B80EA], trigger_edge: None, auto_fire: None, x_offset: 0, bits: &[] },
        Gun { trigger: &[0x2B8112, 0x2B80F6], offscreen: &[0x2B810C, 0x2B810D, 0x2B80F0, 0x2B80F1], x: &[0x2B810E, 0x2B80F2], y: &[0x2B8110, 0x2B80F4], trigger_edge: None, auto_fire: None, x_offset: 0, bits: &[] },
    ],
    range: 16368,
    range_y: 16368,
    shared_touch: false,
    coin_counters: &[],
    patches: &[],
    reload: button::B2,
};

const HAUNTED_MUSEUM: Game = Game {
    name: "haunted-museum",
    // gun board connected (state 2), gun library initialized
    constants: &[(0x32797C, 0x02), (0x32796C, 0xEE), (0x32796D, 0xEE), (0x32796E, 0xEE), (0x32796F, 0xEE)],
    // The gun board's 20-byte record (10 bytes a player: offscreen +2, x +4, y +6, trigger
    // +8): received at +0x327958, copied to +0x327944 while connected, copied every frame to
    // the game's gun state (+0x98B414..), which derives the edge and auto-fire bytes. Written
    // at the source: the game's state itself is overwritten by that copy every frame.
    guns: &[
        Gun { trigger: &[0x32794C, 0x327960], offscreen: &[0x327946, 0x32795A], x: &[0x327948, 0x32795C], y: &[0x32794A, 0x32795E], trigger_edge: None, auto_fire: None, x_offset: 0, bits: &[] },
        Gun { trigger: &[0x327956, 0x32796A], offscreen: &[0x327950, 0x327964], x: &[0x327952, 0x327966], y: &[0x327954, 0x327968], trigger_edge: None, auto_fire: None, x_offset: 0, bits: &[] },
    ],
    range: 16384,
    range_y: 16384,
    shared_touch: false,
    coin_counters: &[],
    patches: &[],
    reload: button::B2,
};

const HAUNTED_MUSEUM_2: Game = Game {
    name: "haunted-museum-2",
    // gun board connected (state 2)
    constants: &[(0x3BB448, 0x02), (0x3BB449, 0x00), (0x3BB44A, 0x00), (0x3BB44B, 0x00)],
    // As Haunted Museum: the board record (10 bytes a player: offscreen +2/+3, x +4, y +6,
    // trigger +8), received at +0x3BB410, copied to +0x3BB3D8, which the game reads while the
    // port is open (COM1 silent) and the state is 1-4.
    guns: &[
        Gun { trigger: &[0x3BB418, 0x3BB3E0], offscreen: &[0x3BB412, 0x3BB413, 0x3BB3DA, 0x3BB3DB], x: &[0x3BB414, 0x3BB3DC], y: &[0x3BB416, 0x3BB3DE], trigger_edge: None, auto_fire: None, x_offset: 0, bits: &[] },
        Gun { trigger: &[0x3BB422, 0x3BB3EA], offscreen: &[0x3BB41C, 0x3BB41D, 0x3BB3E4, 0x3BB3E5], x: &[0x3BB41E, 0x3BB3E6], y: &[0x3BB420, 0x3BB3E8], trigger_edge: None, auto_fire: None, x_offset: 0, bits: &[] },
    ],
    range: 16384,
    range_y: 16384,
    shared_touch: false,
    coin_counters: &[],
    patches: &[],
    reload: button::B2,
};

const BLOCK_KING_BALL_SHOOTER: Game = Game {
    name: "block-king-ball-shooter",
    constants: &[],
    // Its touch sensor (lsdrv.dll tablet): position words 0..=65535 at +0x5473D0/+0x5473D4
    // (the game's own writes there patched out in the profile); a touch is a one-frame flag
    // at +0x546A19 that the game takes and clears.
    // Up to 4 players in co-op, all on the same touch screen: each gun touches where it fires.
    guns: &[
        Gun { trigger: &[], offscreen: &[], x: &[0x5473D0], y: &[0x5473D4], trigger_edge: Some(0x546A19), auto_fire: None, x_offset: 0, bits: &[] },
        Gun { trigger: &[], offscreen: &[], x: &[0x5473D0], y: &[0x5473D4], trigger_edge: Some(0x546A19), auto_fire: None, x_offset: 0, bits: &[] },
        Gun { trigger: &[], offscreen: &[], x: &[0x5473D0], y: &[0x5473D4], trigger_edge: Some(0x546A19), auto_fire: None, x_offset: 0, bits: &[] },
        Gun { trigger: &[], offscreen: &[], x: &[0x5473D0], y: &[0x5473D4], trigger_edge: Some(0x546A19), auto_fire: None, x_offset: 0, bits: &[] },
    ],
    range: 65535,
    range_y: 65535,
    shared_touch: true,
    coin_counters: &[],
    patches: &[],
    reload: button::B2,
};

/// Mobile Suit Gundam Spirits of Zeon ("patched I/O" builds, `ioemulation = TRUE`): the gun
/// positions (0..640 x 0..480 words) and the trigger / action bits of its JVS data, which the
/// profile's patches make the game use (its PC mouse and key functions return at once).
/// Trigger = b1, action (bazooka, mines) = b2; aiming off the screen hides.
const GUNDAM_SOZ_P1: Gun = Gun {
    trigger: &[], offscreen: &[], x: &[0x26F990], y: &[0x26F992], trigger_edge: None, auto_fire: None, x_offset: 0,
    // trigger, action; start, service, test (the cabinet switches, also in its JVS data)
    bits: &[
        (0x26FB0A, 0x20, button::B1),
        (0x26FA2A, 0x08, button::B2),
        (0x26FA2A, 0x20, button::START),
        (0x26FA2A, 0x40, button::SERVICE),
        (0x26FA2B, 0x80, button::TEST),
    ],
};
const GUNDAM_SOZ_P2: Gun = Gun {
    trigger: &[], offscreen: &[], x: &[0x26F9A0], y: &[0x26F9A2], trigger_edge: None, auto_fire: None, x_offset: 0,
    bits: &[(0x26FB0A, 0x10, button::B1), (0x26FA2A, 0x04, button::B2), (0x26FA2A, 0x10, button::START)],
};

const GUNDAM_SOZ: Game = Game {
    name: "gundam-spirits-of-zeon",
    constants: &[],
    guns: &[GUNDAM_SOZ_P1, GUNDAM_SOZ_P2],
    range: 640,
    range_y: 480,
    shared_touch: false,
    // credits, bookkeeping
    coin_counters: &[0x26FB88, 0x26FBC8],
    patches: &[],
    reload: button::B2,
};

/// Its 2-screen mode (`num_display = 2`, a 1280x480 picture): each player aims at their own
/// half, P1 left, P2 right (x - 640).
const GUNDAM_SOZ_2P: Game = Game {
    name: "gundam-spirits-of-zeon-2p",
    constants: &[],
    guns: &[GUNDAM_SOZ_P1, Gun { x_offset: 640, ..GUNDAM_SOZ_P2 }],
    range: 1280,
    range_y: 480,
    shared_touch: false,
    // credits, bookkeeping
    coin_counters: &[0x26FB88, 0x26FBC8],
    // its embedded config: num_display = 1 -> 2
    patches: &[(0x175868, b"2")],
    reload: button::B2,
};

const ELEVATOR_ACTION_DEATH_PARADE: Game = Game {
    name: "elevator-action-death-parade",
    // gun board connected (state 2); each gun's sensor error bytes cleared
    constants: &[(0x201C10, 0x02), (0x201BE8, 0x00), (0x201BE9, 0x00), (0x201BF2, 0x00), (0x201BF3, 0x00)],
    // The gun board record the game reads (10 bytes a gun: sensor errors +0/+1, offscreen
    // +2/+3, x +4, y +6, trigger +8), written by its packet parser only, which never runs on
    // the silent port. Axes 0..0x3FF0. The gun button (also its JVS bit) is a byte of the game's
    // player state.
    guns: &[
        Gun { trigger: &[0x201BF0], offscreen: &[0x201BEA, 0x201BEB], x: &[0x201BEC], y: &[0x201BEE], trigger_edge: None, auto_fire: None, x_offset: 0, bits: &[(0x212235, 0x01, button::B2)] },
        Gun { trigger: &[0x201BFA], offscreen: &[0x201BF4, 0x201BF5], x: &[0x201BF6], y: &[0x201BF8], trigger_edge: None, auto_fire: None, x_offset: 0, bits: &[(0x21228D, 0x01, button::B2)] },
    ],
    range: 16368,
    range_y: 16368,
    shared_touch: false,
    coin_counters: &[],
    patches: &[],
    // right click is the gun's button: off screen only aiming outside the picture
    reload: 0,
};

const GAMES: &[Game] = &[GUNDAM_SOZ, GUNDAM_SOZ_2P, BLOCK_KING_BALL_SHOOTER, GAIA_ATTACK_4, MUSIC_GUNGUN_2, HAUNTED_MUSEUM, HAUNTED_MUSEUM_2, ELEVATOR_ACTION_DEATH_PARADE];

/// Edge band of the -32768..=32767 position in which the gun counts as off screen
/// (<= 1 or >= 254 on 0..=255).
const EDGE: i32 = 32768 - 256;

/// Area of the screen showing the game's picture: left, right, top, bottom as fractions of the
/// screen (f32 bits), the whole screen by default.
static PICTURE: [AtomicU32; 4] = [AtomicU32::new(0), AtomicU32::new(0x3F80_0000), AtomicU32::new(0), AtomicU32::new(0x3F80_0000)];

/// The game's picture covers this part of the screen (fractions).
pub(crate) fn set_picture(left: f32, right: f32, top: f32, bottom: f32) {
    for (a, v) in PICTURE.iter().zip([left, right, top, bottom]) {
        a.store(v.to_bits(), Ordering::Relaxed);
    }
}

/// -32768..=32767 over the screen -> -32768..=32767 over the picture (`lo`..`hi` fractions),
/// and whether it is outside.
fn in_picture(v: i16, lo_index: usize, hi_index: usize) -> (i16, bool) {
    let (mut lo, mut hi) = (f32::from_bits(PICTURE[lo_index].load(Ordering::Relaxed)), f32::from_bits(PICTURE[hi_index].load(Ordering::Relaxed)));
    // the picture the Sinden frame's letterbox centered (Block King Ball Shooter's 4:3)
    if lo <= 0.0
        && hi >= 1.0
        && let Some(framed) = wal_payload_common::screenshot::framed_picture()
    {
        (lo, hi) = (framed[lo_index], framed[hi_index]);
    }
    if lo <= 0.0 && hi >= 1.0 {
        return (v, false);
    }
    let f = (v as f32 + 32768.0) / 65535.0;
    let g = (f - lo) / (hi - lo).max(1e-6);
    ((g.clamp(0.0, 1.0) * 65535.0 - 32768.0).round() as i16, !(0.0..=1.0).contains(&g))
}

fn offscreen(stick: &StickState, reload: u32) -> bool {
    let at_edge = |a: Axis| {
        let v = stick.axis(a) as i32;
        v <= -EDGE || v >= EDGE - 1
    };
    (reload != 0 && stick.pressed(reload)) || at_edge(Axis::LeftX) || at_edge(Axis::LeftY)
}

/// -32768..=32767 -> 0..=range.
fn position(v: i16, range: u32) -> i32 {
    ((v as i32 + 32768) as u32 * range / 65535) as i32
}

pub(crate) fn init() {
    let Ok(name) = std::env::var("WAL_TYPEX_GUNS") else { return };
    let Some(game) = GAMES.iter().find(|g| g.name == name) else {
        log!("guns: unknown game {name:?}");
        return;
    };
    serial::install_sink(&std::env::var("WAL_TYPEX_GUN_PORT").unwrap_or_else(|_| "COM1".into()));
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    for &(rva, bytes) in game.patches {
        let at = (base + rva as usize) as *mut u8;
        let mut old = 0;
        unsafe {
            windows_sys::Win32::System::Memory::VirtualProtect(at.cast(), bytes.len(), windows_sys::Win32::System::Memory::PAGE_EXECUTE_READWRITE, &mut old);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, bytes.len());
            windows_sys::Win32::System::Memory::VirtualProtect(at.cast(), bytes.len(), old, &mut old);
        }
        log!("guns: {} bytes patched at +{rva:#x}", bytes.len());
    }
    log!("guns: {} ({} players)", game.name, game.guns.len());
    crate::gun_outputs::init(game.name);
    std::thread::spawn(move || run(game));
}

fn run(game: &'static Game) {
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    let byte = |rva: u32, v: u8| unsafe { std::ptr::write_volatile((base + rva as usize) as *mut u8, v) };
    let word = |rva: u32, v: u16| unsafe { std::ptr::write_volatile((base + rva as usize) as *mut u16, v) };
    let mut held = [false; 4];
    let mut coin_held = [false; 4];
    // virtual player of each gun
    let players: Vec<usize> = std::env::var("WAL_TYPEX_GUN_PLAYERS")
        .map(|v| v.split(',').filter_map(|p| p.trim().parse::<usize>().ok()).filter(|p| (1..=4).contains(p)).map(|p| p - 1).collect())
        .unwrap_or_default();
    if !players.is_empty() {
        log!("guns: players {players:?} drive the guns 1..");
    }
    loop {
        for &(rva, v) in game.constants {
            byte(rva, v);
        }
        if !game.coin_counters.is_empty() {
            for (player, held) in coin_held.iter_mut().enumerate() {
                let coin = wal_payload_common::input(player).pressed(button::COIN);
                if coin && !*held {
                    for &rva in game.coin_counters {
                        let at = (base + rva as usize) as *mut u8;
                        unsafe { std::ptr::write_volatile(at, std::ptr::read_volatile(at).wrapping_add(1)) };
                    }
                }
                *held = coin;
            }
        }
        for (player, gun) in game.guns.iter().enumerate() {
            let stick = wal_payload_common::input(players.get(player).copied().unwrap_or(player));
            let trigger = stick.pressed(button::B1);
            for &rva in gun.trigger {
                byte(rva, trigger as u8);
            }
            if let Some(rva) = gun.auto_fire {
                byte(rva, trigger as u8);
            }
            let edge = trigger && !held[player];
            held[player] = trigger;
            let (sx, out_x) = in_picture(stick.axis(Axis::LeftX), 0, 1);
            let (sy, out_y) = in_picture(stick.axis(Axis::LeftY), 2, 3);
            let off = (offscreen(&stick, game.reload) || out_x || out_y) as u8;
            for &rva in gun.offscreen {
                byte(rva, off);
            }
            let x = (position(sx, game.range) - gun.x_offset) as u16;
            let y = position(sy, game.range_y) as u16;
            for &(rva, mask, b) in gun.bits {
                let at = (base + rva as usize) as *mut u8;
                let v = unsafe { std::ptr::read_volatile(at) };
                let v = if stick.pressed(b) { v | mask } else { v & !mask };
                unsafe { std::ptr::write_volatile(at, v) };
            }
            if game.shared_touch {
                // one touch input: position then flag, only when this gun fires; the game
                // clears the flag (another player's frame must not)
                if edge {
                    for &rva in gun.x {
                        word(rva, x);
                    }
                    for &rva in gun.y {
                        word(rva, y);
                    }
                    if let Some(rva) = gun.trigger_edge {
                        byte(rva, 1);
                    }
                }
                continue;
            }
            if let Some(rva) = gun.trigger_edge {
                byte(rva, edge as u8);
            }
            for &rva in gun.x {
                word(rva, x);
            }
            for &rva in gun.y {
                word(rva, y);
            }
        }
        std::thread::sleep(Duration::from_millis(16));
    }
}
