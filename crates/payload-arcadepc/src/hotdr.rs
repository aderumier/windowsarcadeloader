//! The House of the Dead: Remake (`WAL_ARCADEPC_BOARD=hotdr`, Unity 2020.3, Mono, 64-bit): the
//! unmodified PC game made an arcade one by our arcade mode (`tools/hotdr-arcade`, a C#
//! assembly installed beside the game as `WAL.HotdArcade.dll`): arcade title and attract,
//! coins and credits, free play, joins and continues, start skips, the arcade leaderboard.
//!
//! The payload loads it into the game's Mono once Assembly-CSharp is (before the first scene)
//! and calls `WAL.HotdArcade.Arcade.Init` with its helpers (`mono::hook_at`'s prefixes and
//! postfixes around the game's compiled methods, NoInlining, the log) and its block: per player
//! the aim `x`, `y` (`f32` at 0 / 4, player 2 at 8 / 12: Unity's screen pixels, `y` from the
//! bottom), then the triggers (16, 17) and the reloads (18, 19), a byte each, written by the
//! payload from the virtual sticks as `demul.rs` maps them (a shot off the window, or with the
//! gun off the screen, reloads); the outputs from 32 on, written by the arcade mode each frame
//! (start lamps, lives, ammo, credits; the recoil and damage pulses set by it, cleared here).
//!
//! Start (`1`, `2`) and coin (`5`) are Unity's keys: natives `key_<name>` posted to the game
//! window (`demul.rs`), player 2's start its own key (`WAL_DEMUL_KEYS_P2`).
//!
//! Its settings are environment variables: the resolution (the screen's, so the guns' pixels
//! are Unity's, or `WAL_HOTDR_RESOLUTION`), free play (`WAL_FREEPLAY`), the crosshairs
//! (`WAL_CROSSHAIR`) set here as `WAL_HOTDR_WIDTH` / `_HEIGHT` / `_FREEPLAY` / `_CROSSHAIRS`, and
//! the profile's `WAL_HOTDR_*` (difficulty, lives, credits, language, blood).

use std::time::Duration;

use wal_payload_common::log;
use wal_payload_common::outputs;

use crate::demul::{client_area, find_window, player_state, screen_size, update_keys};

/// The block shared with the arcade mode: the inputs (20 bytes), the outputs from 32.
static BLOCK: Block = Block(std::cell::UnsafeCell::new([0; 64]));
const OUTPUTS: usize = 32;

struct Block(std::cell::UnsafeCell<[u8; 64]>);
// written by both sides byte by byte (the aim's floats whole, by the payload only)
unsafe impl Sync for Block {}

impl Block {
    fn ptr(&self) -> *mut u8 {
        self.0.get().cast()
    }
}

/// The settings, then the guns' writer and the arcade mode.
pub fn init() {
    settings();
    std::thread::spawn(guns);
    std::thread::spawn(arcade_mode);
}

/// Our arcade mode (`tools/hotdr-arcade`, installed beside the game as `WAL.HotdArcade.dll`):
/// loaded into the game's Mono once Assembly-CSharp is, `WAL.HotdArcade.Arcade.Init` given the
/// payload's helpers (prefix / postfix hooks, NoInlining, the log) and the block.
fn arcade_mode() {
    use wal_payload_common::mono::{self, P, mono};
    let start = std::time::Instant::now();
    let m = loop {
        if let Some(m) = mono()
            && !m.image("Assembly-CSharp").is_null()
        {
            break m;
        }
        if start.elapsed() > Duration::from_secs(60) {
            log!("hotdr: Assembly-CSharp not loaded: no arcade mode");
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    while m.domain().is_null() || !m.attach() {
        std::thread::sleep(Duration::from_millis(1));
    }
    let Some(path) = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join(ARCADE_DLL))) else { return };
    let image = m.load_assembly(&path.to_string_lossy());
    let init = m.method(m.class(image, "WAL.HotdArcade", "Arcade"), "Init", 4);
    if image.is_null() || init.is_null() {
        log!("hotdr: {ARCADE_DLL} not loaded: no arcade mode");
        return;
    }
    let mut helpers = [hook as *const () as usize, no_inlining as *const () as usize, arcade_log as *const () as usize, BLOCK.ptr() as usize];
    let mut args: Vec<P> = helpers.iter_mut().map(|h| (h as *mut usize).cast()).collect();
    match m.invoke(init, std::ptr::null_mut(), &mut args) {
        Some(hooks) if !hooks.is_null() => log!("hotdr: arcade mode, {} hooks", unsafe { mono::read::<i32>(hooks.cast(), mono::BOXED) }),
        _ => log!("hotdr: the arcade mode's Init failed"),
    }
}

const ARCADE_DLL: &str = "WAL.HotdArcade.dll";

extern "C" fn hook(code: usize, prefix: usize, postfix: usize, args: usize, stack_args: usize) -> i32 {
    wal_payload_common::mono::hook_at(code as *mut u8, prefix, postfix, args, stack_args) as i32
}

extern "C" fn no_inlining(method: wal_payload_common::mono::P) -> i32 {
    wal_payload_common::mono::mono().is_some_and(|m| m.no_inlining(method)) as i32
}

extern "C" fn arcade_log(text: *const u16) {
    if text.is_null() {
        return;
    }
    let len = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
    log!("{}", String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) }));
}

/// The arcade mode's settings the payload computes, as `WAL_HOTDR_*` (read by its `Config`).
fn settings() {
    // `WAL_HOTDR_RESOLUTION=<w>x<h>`: a smaller picture than the screen's, scaled up by Unity
    // (the guns then aim in its pixels, `demul.rs`'s `WAL_DEMUL_RESOLUTION`)
    let chosen = std::env::var("WAL_HOTDR_RESOLUTION").ok().and_then(|v| {
        let (w, h) = v.trim().split_once('x')?;
        Some((w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?))
    });
    if let Some((w, h)) = chosen {
        unsafe { std::env::set_var("WAL_DEMUL_RESOLUTION", format!("{w}x{h}")) };
    }
    let (w, h) = chosen.unwrap_or_else(screen_size);
    let mut values: Vec<(&str, String)> = Vec::new();
    if w > 0.0 && h > 0.0 {
        values.push(("WAL_HOTDR_WIDTH", (w as u32).to_string()));
        values.push(("WAL_HOTDR_HEIGHT", (h as u32).to_string()));
    }
    if let Some(free) = wal_payload_common::free_play("WAL_ARCADEPC_FREEPLAY") {
        values.push(("WAL_HOTDR_FREEPLAY", (free as u8).to_string()));
    }
    values.push(("WAL_HOTDR_CROSSHAIRS", (wal_payload_common::crosshairs(true) as u8).to_string()));
    for (key, value) in values {
        log!("hotdr: {key}={value}");
        unsafe { std::env::set_var(key, value) };
    }
}

/// The guns into the block, the keys posted; the arcade mode's outputs out of it.
fn guns() {
    log!("hotdr: guns into the arcade mode's block");
    let block = BLOCK.ptr();
    let mut keys = [0u64; 4];
    let mut last_area = None;
    let mut last = [0u8; 11];
    let names = ["P1_LmpStart", "P2_LmpStart", "P1_Life", "P2_Life", "P1_Ammo", "P2_Ammo"];
    loop {
        std::thread::sleep(Duration::from_millis(4));
        let hwnd = find_window();
        update_keys(hwnd, &mut keys);
        let area = client_area(hwnd);
        if area != last_area {
            log!("hotdr: game window area {area:?}");
            last_area = area;
        }
        if area.is_some() {
            for player in 0..2 {
                let s = player_state(player, area);
                unsafe {
                    block.add(8 * player).cast::<f32>().write_volatile(s.x);
                    block.add(8 * player + 4).cast::<f32>().write_volatile(s.y);
                    // a shot off the screen only reloads
                    block.add(16 + player).write_volatile((s.trigger && !s.reload) as u8);
                    block.add(18 + player).write_volatile(s.reload as u8);
                }
            }
        }
        if !outputs::enabled() {
            continue;
        }
        let out: [u8; 11] = std::array::from_fn(|i| unsafe { block.add(OUTPUTS + i).read_volatile() });
        for (i, name) in names.iter().enumerate() {
            if out[i] != last[i] {
                outputs::set(name, out[i] as i32);
            }
        }
        // the recoil and damage pulses: taken
        for (i, name) in [(6, "P1_CtmRecoil"), (7, "P2_CtmRecoil"), (8, "P1_Damaged"), (9, "P2_Damaged")] {
            if out[i] != 0 {
                unsafe { block.add(OUTPUTS + i).write_volatile(0) };
                outputs::pulse(name, 50);
            }
        }
        if out[10] != last[10] {
            outputs::set("Credits", out[10] as i32);
        }
        last = out;
    }
}

