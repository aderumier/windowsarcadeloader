//! Drone Racing Genesis: rumble from the game's sound effects.
//!
//! The cabinet's bass shaker and woofer are fed from its sound (their own effects,
//! `SE_TestShaker` / `SE_Shaker88Hz` / `SE_WooferBoom`, only play in the test menu's sound
//! tests); the joystick has no motor. Every effect goes through `SoundManager.playSe(SE, volume,
//! loop)`: the payload's detour (the original called first) turns the race's impacts, boosts,
//! water and explosions into vibration pulses (`FFB_VIBRATION`, rumble on gamepads), each a
//! strength and a length, times `WAL_EUROPAR_FFB` (percent, default 100).

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::{il2cpp, log, patches};
use wal_protocol::output;

type P = *mut c_void;

static PLAY_SE: AtomicUsize = AtomicUsize::new(0);
/// The effects already logged (bit per `SE`).
static LOGGED: AtomicU64 = AtomicU64::new(0);

/// The pulse being played: its strength (0 ..= `FFB_MAX`) and its end.
static PULSE: Mutex<Option<(i32, Instant)>> = Mutex::new(None);

/// The effect's pulse: strength (percent of the full vibration), length (ms).
fn pulse_of(se: i32) -> Option<(i32, u64)> {
    Some(match se {
        // impacts: SE_clash01-03, SE_sa_clash1-4
        14..=16 => (90, 300),
        17..=20 => (60, 200),
        // SE_hard (a hard hit), SE_explosion
        33 => (80, 250),
        35 => (100, 600),
        // SE_intowater, SE_grass_ST, SE_woods
        36 => (60, 300),
        37 | 38 => (35, 150),
        // SE_boost, SE_boost_long, SE_boost_strong
        9 => (50, 300),
        10 => (50, 700),
        11 => (80, 600),
        // SE_speeddown, SE_start (the race's start)
        24 => (40, 250),
        6 => (60, 350),
        // SE_gate, SE_checkpoint, SE_get_item
        21 | 12 | 22 => (25, 100),
        // the cabinet's woofer and shaker effects (test menu's sound test)
        43 | 45 => (70, 400),
        44 | 46 => (100, 800),
        _ => return None,
    })
}

/// `int SoundManager.playSe(SE no, float vol, bool loop)` (instance method, its `MethodInfo*`
/// last).
extern "C" fn play_se(this: P, no: i32, volume: f32, looped: u8, method: P) -> i32 {
    let orig: extern "C" fn(P, i32, f32, u8, P) -> i32 = unsafe { std::mem::transmute(PLAY_SE.load(Ordering::Relaxed)) };
    let id = orig(this, no, volume, looped, method);
    if let Some((percent, ms)) = pulse_of(no) {
        let strength = (output::FFB_MAX as i64 * percent as i64 * gain() as i64 / 10000).clamp(0, output::FFB_MAX as i64) as i32;
        let end = Instant::now() + Duration::from_millis(ms);
        let bit = 1u64 << (no as u32 & 63);
        if LOGGED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
            log!("drone: rumble: effect {no}: {strength} for {ms} ms");
        }
        if let Ok(mut pulse) = PULSE.lock() {
            *pulse = match *pulse {
                // a weaker effect during a stronger one: the stronger one lasts until both end
                Some((s, e)) if e > Instant::now() && s > strength => Some((s, e.max(end))),
                _ => Some((strength, end)),
            };
        }
    }
    id
}

/// `WAL_EUROPAR_FFB`: percent.
fn gain() -> i32 {
    static GAIN: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *GAIN.get_or_init(|| std::env::var("WAL_EUROPAR_FFB").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(100).clamp(0, 200))
}

/// The vibration sent while a pulse lasts, 0 after it.
fn player() {
    let mut sent = 0;
    loop {
        std::thread::sleep(Duration::from_millis(15));
        let now = Instant::now();
        let value = match PULSE.lock().map(|p| *p) {
            Ok(Some((strength, end))) if end > now => strength,
            _ => 0,
        };
        if value != sent {
            wal_payload_common::send_output(0, output::FFB_VIBRATION, value);
            sent = value;
        }
    }
}

/// `SoundManager.playSe` detoured (IL2CPP is up: the first joystick list asked).
pub(crate) fn init() {
    if gain() == 0 {
        log!("drone: rumble off (WAL_EUROPAR_FFB 0)");
        return;
    }
    let Some(i) = il2cpp::il2cpp() else { return };
    let class = i.class(i.image("Assembly-CSharp"), "", "SoundManager");
    let code = i.method(class, "playSe", 3);
    // mov [rsp+0x10],edx; push rbx; push rdi; push r14
    const PROLOGUE: [u8; 8] = [0x89, 0x54, 0x24, 0x10, 0x53, 0x57, 0x41, 0x56];
    // (on the game's main thread, the only one playing sounds: the trampoline is stored
    // before any call reaches the hook)
    let Some(original) = (unsafe { patches::detour(code, &PROLOGUE, play_se as *const () as usize) }) else {
        log!("drone: rumble NOT wired (SoundManager.playSe {code:#x} not this build's)");
        return;
    };
    PLAY_SE.store(original, Ordering::Relaxed);
    std::thread::spawn(player);
    log!("drone: rumble from the sound effects ({}%)", gain());
}
