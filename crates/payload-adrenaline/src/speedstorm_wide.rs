//! Disney Speedstorm Arcade's picture: `WAL_SPEEDSTORM_WIDESCREEN` (1: the whole screen, else the
//! cabinet's format).
//!
//! The cabinet's screen is portrait, 1080x1920. On a landscape one the game's window becomes 1080
//! wide by the screen's height, about square. The game is given:
//!
//! - **Off:** the cabinet's 9:16 at the screen's height.
//! - **On:** the whole screen. The races' cameras keep their vertical field of view (more of the
//!   track on both sides, nothing stretched), the canvases their height (the texts and buttons in
//!   proportion, the HUD at the screen's sides, the backgrounds wider). Two things are not made
//!   for it:
//!   - The menus' racers and flag, drawn in a portrait texture shown over the canvas's width
//!     ([`PICTURES`]): kept 9:16, in the middle.
//!   - The arrows of a race's title, which sweep the screen from left to right, then stay just
//!     beyond the cabinet's picture, in sight until the start: hidden once still.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use wal_payload_common::il2cpp::{Il2Cpp, P, il2cpp};
use wal_payload_common::log;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

/// `WAL_SPEEDSTORM_WIDESCREEN=1`.
pub fn enabled() -> bool {
    std::env::var("WAL_SPEEDSTORM_WIDESCREEN").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// The size is set from the game's own thread ([`frame`]).
static ON: AtomicBool = AtomicBool::new(false);
/// `Screen`'s functions missing: nothing done.
static FAILED: AtomicBool = AtomicBool::new(false);
/// The last size asked for: asked once (a refused one is not asked again at each frame).
static ASKED: [AtomicI32; 2] = [AtomicI32::new(0), AtomicI32::new(0)];

pub fn start() {
    ON.store(enabled(), Ordering::Relaxed);
}

/// A map loads: a race's track (its title's arrows to come) or a menu's scene.
pub fn map_loading(id: &str, race: bool) {
    *ARROWS.lock().unwrap_or_else(|e| e.into_inner()) = race.then_some((0.0, 0));
    log!("speedstorm: {} {id} loads", if race { "track" } else { "scene" });
}

/// The Unity methods used here: compiled managed code, called on the game's thread with a last
/// hidden `MethodInfo` (unused); a `Vector3` is returned or passed through a pointer.
struct Api {
    find: usize,
    get_transform: usize,
    get_position: usize,
    get_scale: usize,
    set_scale: usize,
    set_active: usize,
}

fn api(i: &Il2Cpp) -> Option<&'static Api> {
    static API: std::sync::OnceLock<Option<Api>> = std::sync::OnceLock::new();
    API.get_or_init(|| {
        let core = i.image("UnityEngine.CoreModule");
        let (object, transform) = (i.class(core, "UnityEngine", "GameObject"), i.class(core, "UnityEngine", "Transform"));
        let api = Api {
            find: i.method(object, "Find", 1),
            get_transform: i.method(object, "get_transform", 0),
            get_position: i.method(transform, "get_position", 0),
            get_scale: i.method(transform, "get_localScale", 0),
            set_scale: i.method(transform, "set_localScale", 1),
            set_active: i.method(object, "SetActive", 1),
        };
        let all = [api.find, api.get_transform, api.get_position, api.get_scale, api.set_scale, api.set_active];
        if all.contains(&0) {
            log!("speedstorm: widescreen: Unity's methods not found, the menus' pictures stretched: {all:x?}");
            return None;
        }
        Some(api)
    })
    .as_ref()
}

impl Api {
    /// The shown object at `path` (from its scene's root) and its transform.
    fn find(&self, i: &Il2Cpp, path: &str) -> Option<(P, P)> {
        let none: P = std::ptr::null_mut();
        unsafe {
            let object = std::mem::transmute::<usize, unsafe extern "C" fn(P, P) -> P>(self.find)(i.string(path), none);
            if object.is_null() {
                return None;
            }
            let transform = std::mem::transmute::<usize, unsafe extern "C" fn(P, P) -> P>(self.get_transform)(object, none);
            (!transform.is_null()).then_some((object, transform))
        }
    }

    fn vector(&self, get: usize, transform: P) -> [f32; 3] {
        let mut v = [0f32; 3];
        unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(*mut f32, P, P) -> P>(get)(v.as_mut_ptr(), transform, std::ptr::null_mut()) };
        v
    }
}

/// The portrait textures (720x1280) shown over the canvas's whole width.
const PICTURES: [&str; 2] = ["MainCanvas/safezone/RenderTextureWindow/PNL_Animation/MenuRenderTexture", "MainCanvas/safezone/FlagWindow/PNL_Animation/RenderTexture"];

/// Those shown now, at 9:16: narrower by their canvas's width over the cabinet's.
fn pictures(i: &Il2Cpp, screen: [i32; 2]) {
    let Some(api) = api(i) else { return };
    let part = cabinet(screen)[0] as f32 / screen[0] as f32;
    for path in PICTURES {
        let Some((_, transform)) = api.find(i, path) else { continue };
        let scale = api.vector(api.get_scale, transform);
        let wanted = [scale[1] * part, scale[1], scale[2]];
        if (scale[0] - wanted[0]).abs() > 0.001 {
            unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(P, *const f32, P)>(api.set_scale)(transform, wanted.as_ptr(), std::ptr::null_mut()) };
        }
    }
}

/// The title's arrows: looked for until hidden (their last x, the frames they stayed there).
static ARROWS: Mutex<Option<(f32, u32)>> = Mutex::new(None);

/// Hides the title's arrows once they have stopped beyond the screen's middle.
fn arrows(i: &Il2Cpp, screen_width: i32) {
    const PATH: &str = "GameplayCanvas/safezone/RacePreviewChallenges_Window/PNL_Animation/PNL_RaceTitle/FX_Intro";
    const STILL: u32 = 20;
    let mut state = ARROWS.lock().unwrap_or_else(|e| e.into_inner());
    let Some((last, still)) = state.as_mut() else { return };
    let Some(api) = api(i) else { return };
    let none: P = std::ptr::null_mut();
    unsafe {
        let Some((object, transform)) = api.find(i, PATH) else { return };
        let at = api.vector(api.get_position, transform);
        if at[0] != *last || at[0] < screen_width as f32 {
            (*last, *still) = (at[0], 0);
            return;
        }
        *still += 1;
        if *still < STILL {
            return;
        }
        std::mem::transmute::<usize, unsafe extern "C" fn(P, bool, P)>(api.set_active)(object, false, none);
    }
    *state = None;
    log!("speedstorm: the title's arrows hidden");
}

/// The cabinet's 9:16 at the screen's height (a screen narrower than that: the whole of it).
fn cabinet([w, h]: [i32; 2]) -> [i32; 2] {
    // even: the video decoders' and the textures' sizes
    [((h * 9 + 8) / 16 + 1 & !1).min(w), h]
}

/// Each frame, on the game's thread: the size of what is shown.
pub fn frame() {
    if FAILED.load(Ordering::Relaxed) {
        return;
    }
    let wide = ON.load(Ordering::Relaxed);
    let Some(i) = il2cpp() else { return };
    let icalls = [
        "UnityEngine.Screen::get_width()",
        "UnityEngine.Screen::get_height()",
        "UnityEngine.Screen::SetResolution_Injected(System.Int32,System.Int32,UnityEngine.FullScreenMode,UnityEngine.RefreshRate&)",
    ];
    static CODE: std::sync::OnceLock<[usize; 3]> = std::sync::OnceLock::new();
    let [width, height, set] = *CODE.get_or_init(|| icalls.map(|n| i.icall(n)));
    if width == 0 || height == 0 || set == 0 {
        FAILED.store(true, Ordering::Relaxed);
        return log!("speedstorm: picture: Screen's functions not found");
    }
    let get = |f: usize| unsafe { std::mem::transmute::<usize, unsafe extern "C" fn() -> i32>(f)() };
    let now = [get(width), get(height)];
    let screen = unsafe { [GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)] };
    let wanted = if wide { screen } else { cabinet(screen) };
    if wide {
        arrows(i, screen[0]);
        pictures(i, screen);
    }
    let asked = [ASKED[0].load(Ordering::Relaxed), ASKED[1].load(Ordering::Relaxed)];
    if now == wanted || asked == wanted {
        return;
    }
    ASKED[0].store(wanted[0], Ordering::Relaxed);
    ASKED[1].store(wanted[1], Ordering::Relaxed);
    log!("speedstorm: {}x{} -> {}x{}", now[0], now[1], wanted[0], wanted[1]);
    // FullScreenWindow, the display's own refresh rate
    const FULL_SCREEN_WINDOW: i32 = 1;
    let rate = [0u32, 1];
    unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(i32, i32, i32, *const u32)>(set)(wanted[0], wanted[1], FULL_SCREEN_WINDOW, rate.as_ptr()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cabinet_format() {
        assert_eq!(cabinet([1920, 1080]), [608, 1080]);
        assert_eq!(cabinet([1920, 1200]), [676, 1200]);
        assert_eq!(cabinet([1080, 1920]), [1080, 1920]);
        assert_eq!(cabinet([3840, 2160]), [1216, 2160]);
    }
}
