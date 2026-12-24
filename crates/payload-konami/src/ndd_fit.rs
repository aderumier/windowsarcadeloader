//! Silent Scope: Bone Eater's portrait layers on a wide main screen (`ndd_screen.rs`). The 3D
//! scene fills any main screen; everything else is made for the cabinet's 768x1366 one and drawn
//! at its top left corner:
//!
//! * the front LCD's picture (menus, texts, the reticle), blended over the scene by `-2Display`'s
//!   sprite: its rectangle set before the game makes the sprite;
//! * the rear layouts (menu backgrounds, the HUD): their root nodes moved and scaled as they load;
//! * the aim: ARK's position given over the whole screen (the 3D scene's rays), out of the missions
//!   as the cabinet's portrait one (the menus' position, the name entry, the passcode's keys and
//!   their picture in the scope).
//!
//! All fitted to the screen's height, centered. Beside them: black in the menus (their
//! backgrounds reach past the portrait screen) and the movies, the scene in the missions, with the front LCD's
//! fades to black. Addresses learned from natemac's Widescreen Edition (GPL-3.0).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use wal_payload_common::images_d3d11::{Image, Quad};
use wal_payload_common::{log, patches};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualProtect};

const FRONT_W: f32 = 768.0;
const FRONT_H: f32 = 1366.0;

/// The front sprite's update (a vtable slot): it makes the sprite from the helper's rectangle.
const FRONT_UPDATE: usize = 0x7a60;
const FRONT_UPDATE_SLOT: usize = 0x10c0808;
/// `LayoutedUI`'s loading, the input's update, ARK's `arkNDDIOGetInput` pointer.
const LOAD: usize = 0x1081c0;
const INPUT_UPDATE: usize = 0x88af0;
const GET_INPUT: usize = 0x13d8d50;
/// The aim getters (x, y) and the name entry's calls to them.
const AIM_CALLS: [(usize, usize); 2] = [(0x159b81, 0x8ada0), (0x159b9c, 0x8ade0)];
/// Singletons: the resident layouts (front fade +0x120, rear fade +0x128), the settings.
const RESIDENT: usize = 0x13dcf48;
const SETTINGS: usize = 0x13dcf58;
/// The missions' interface (its rear part +0xd8, of this class).
const BATTLE: usize = 0x13dcf78;
const BATTLE_REAR: usize = 0x10ca200;
/// The dialogues' manager (their window +0x230, of this class: its rear layout +0x18).
const DIALOGUES: usize = 0x13dcf28;
const DIALOGUE: usize = 0x10ca328;
/// The movies' renderer (`CMovieTextureRenderer`): `SetMediaType` makes its sprite (+0x1f0) for
/// its display (+0x204, 0: rear); its deleting destructor.
const MOVIE_MEDIA: usize = 0x18c720;
const MOVIE_DELETE: usize = 0x18c530;
/// The scene manager (scene number +0x38).
const SCENES: usize = 0x13dd000;
/// The interface's nodes (16-byte entries from +0x30, their count at +0x138c0).
const OBJECTS: usize = 0x13dcfe8;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIG_FRONT: AtomicUsize = AtomicUsize::new(0);
static ORIG_LOAD: AtomicUsize = AtomicUsize::new(0);
static ORIG_INPUT: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET_INPUT: AtomicUsize = AtomicUsize::new(0);
static ORIG_AIM: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
static ORIG_MEDIA: AtomicUsize = AtomicUsize::new(0);
static ORIG_DELETE: AtomicUsize = AtomicUsize::new(0);
/// The rear movie's renderer while there is one.
static MOVIE: AtomicUsize = AtomicUsize::new(0);
static WIDTH: AtomicU32 = AtomicU32::new(0);
static HEIGHT: AtomicU32 = AtomicU32::new(0);

fn get<T: Copy>(at: usize) -> T {
    unsafe { (at as *const T).read_unaligned() }
}

fn set<T>(at: usize, v: T) {
    unsafe { (at as *mut T).write_unaligned(v) }
}

/// The main screen, and the front LCD's picture in it: left, top, scale.
struct Fit {
    w: f32,
    h: f32,
    left: f32,
    top: f32,
    scale: f32,
}

fn fit() -> Fit {
    let (w, h) = (WIDTH.load(Ordering::Relaxed) as f32, HEIGHT.load(Ordering::Relaxed) as f32);
    let scale = (w / FRONT_W).min(h / FRONT_H);
    Fit { w, h, left: (w - FRONT_W * scale) / 2.0, top: (h - FRONT_H * scale) / 2.0, scale }
}

/// Each copy of gamendd.dll (the game runs the second one), its main screen `w` x `h`.
pub(crate) fn install(game: usize, w: u32, h: u32) {
    WIDTH.store(w, Ordering::Relaxed);
    HEIGHT.store(h, Ordering::Relaxed);
    BASE.store(game, Ordering::Relaxed);
    let slot = game + FRONT_UPDATE_SLOT;
    let slot = Some(slot).filter(|&s| get::<usize>(s) == game + FRONT_UPDATE);
    if let Some(slot) = slot {
        let mut old = 0;
        unsafe { VirtualProtect(slot as *const _, 8, PAGE_READWRITE, &mut old) };
        set(slot, front_update as *const () as usize);
        unsafe { VirtualProtect(slot as *const _, 8, old, &mut old) };
        ORIG_FRONT.store(game + FRONT_UPDATE, Ordering::Relaxed);
    }
    let load_head = [0x48, 0x89, 0x5c, 0x24, 0x18, 0x48, 0x89, 0x74, 0x24, 0x20, 0x55, 0x57, 0x41, 0x54];
    let input_head = [0x4c, 0x8b, 0xdc, 0x49, 0x89, 0x5b, 0x18, 0x49, 0x89, 0x73, 0x20, 0x55, 0x57, 0x41, 0x54];
    let layouts = unsafe { patches::detour(game + LOAD, &load_head, load as *const () as usize) };
    let input = unsafe { patches::detour(game + INPUT_UPDATE, &input_head, input_update as *const () as usize) };
    ORIG_LOAD.store(layouts.unwrap_or(0), Ordering::Relaxed);
    ORIG_INPUT.store(input.unwrap_or(0), Ordering::Relaxed);
    let media_head = [0x48, 0x8b, 0xc4, 0x55, 0x48, 0x83, 0xec, 0x70, 0x48, 0x83, 0xb9, 0xe8, 0x01, 0x00, 0x00, 0x00];
    let delete_head = [0x48, 0x89, 0x5c, 0x24, 0x08, 0x57, 0x48, 0x83, 0xec, 0x20, 0x8b, 0xda, 0x48, 0x8b, 0xf9];
    let media = unsafe { patches::detour(game + MOVIE_MEDIA, &media_head, movie_media as *const () as usize) };
    let delete = unsafe { patches::detour(game + MOVIE_DELETE, &delete_head, movie_delete as *const () as usize) };
    ORIG_MEDIA.store(media.unwrap_or(0), Ordering::Relaxed);
    ORIG_DELETE.store(delete.unwrap_or(0), Ordering::Relaxed);
    crate::ndd_card::install(game);
    let names = aim_calls(game);
    log!("ndd: portrait layers fitted to {w}x{h}: front {}, layouts {}, aim {}, movies {}, name entry {names}", slot.is_some(), layouts.is_some(), input.is_some(), media.is_some() && delete.is_some());
}

/// The name entry's two calls of the aim getters, to ours (through a page near the code).
fn aim_calls(game: usize) -> bool {
    let target = |at: usize| (get::<u8>(at) == 0xe8).then(|| (at + 5).wrapping_add_signed(get::<i32>(at + 1) as isize));
    if AIM_CALLS.iter().any(|&(call, getter)| target(game + call) != Some(game + getter)) {
        return false;
    }
    let page = (1..0x60usize).flat_map(|k| [game.wrapping_sub(k << 24), game.wrapping_add(k << 24)]).find_map(|at| {
        let p = unsafe { VirtualAlloc(at as *const _, 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as usize;
        (p != 0).then_some(p)
    });
    let Some(page) = page else { return false };
    let hooks = [aim_x as *const () as usize, aim_y as *const () as usize];
    for (k, &(call, getter)) in AIM_CALLS.iter().enumerate() {
        ORIG_AIM[k].store(game + getter, Ordering::Relaxed);
        // jmp [rip+0]; dq hook
        let stub = page + k * 16;
        set(stub, [0xffu8, 0x25, 0, 0, 0, 0]);
        set(stub + 6, hooks[k]);
        let at = game + call;
        let mut old = 0;
        unsafe { VirtualProtect(at as *const _, 5, PAGE_EXECUTE_READWRITE, &mut old) };
        set(at + 1, (stub as i64 - (at as i64 + 5)) as i32);
        unsafe { VirtualProtect(at as *const _, 5, old, &mut old) };
    }
    true
}

/// The front LCD's sprite: the helper's rectangle (height, width, center) set before the sprite
/// is made (+0x48: 0).
unsafe extern "system" fn front_update(helper: usize) {
    if get::<i32>(helper + 0x48) == 0 && get::<[f32; 4]>(helper + 0x38) == [1367.0, 769.0, 384.0, 683.0] {
        let f = fit();
        set(helper + 0x38, [FRONT_H * f.scale, FRONT_W * f.scale, f.w / 2.0, f.h / 2.0]);
    }
    let original: unsafe extern "system" fn(usize) = unsafe { std::mem::transmute(ORIG_FRONT.load(Ordering::Relaxed)) };
    unsafe { original(helper) };
}

/// A layout's loading: once loaded (+0x18: 2), the root nodes of a rear one (+0x3c90: 0) placed as
/// the cabinet's screen is. The rear fade covers the whole screen.
unsafe extern "system" fn load(layout: usize) {
    let original: unsafe extern "system" fn(usize) = unsafe { std::mem::transmute(ORIG_LOAD.load(Ordering::Relaxed)) };
    let before = get::<i32>(layout + 0x18);
    unsafe { original(layout) };
    if before == 2 || get::<i32>(layout + 0x18) != 2 || get::<i32>(layout + 0x3c90) != 0 {
        return;
    }
    let f = fit();
    let resident = get::<usize>(BASE.load(Ordering::Relaxed) + RESIDENT);
    let fade = resident != 0 && get::<usize>(resident + 0x128) == layout;
    for k in 0..get::<u32>(layout + 0x3c98).min(12) as usize {
        let root = get::<usize>(layout + 0x428 + k * 8);
        if root == 0 {
            continue;
        }
        if fade && k == 0 {
            // its white quad: 1000x1480 at -100, -100
            let (sx, sy) = ((f.w + 8.0) / 1000.0, (f.h + 8.0) / 1480.0);
            set(root + 0x60, [100.0 * sx - 4.0, 100.0 * sy - 4.0]);
            set(root + 0xa0, [sx, sy]);
        } else {
            // the game centers its 800x1280 layouts in 768 x the main screen's height
            set(root + 0x60, [f.left - 16.0 * f.scale, f.top + (FRONT_H - 1280.0) / 2.0 * f.scale]);
            set(root + 0xa0, [f.scale, f.scale]);
        }
    }
}

/// A movie's sprite made (800x1280 at the cabinet's place): a rear one fitted.
unsafe extern "system" fn movie_media(movie: usize, media: usize) -> i32 {
    let original: unsafe extern "system" fn(usize, usize) -> i32 = unsafe { std::mem::transmute(ORIG_MEDIA.load(Ordering::Relaxed)) };
    let made = get::<usize>(movie + 0x1f0);
    let result = unsafe { original(movie, media) };
    let sprite = get::<usize>(movie + 0x1f0);
    if made == 0 && sprite != 0 && get::<i32>(movie + 0x204) == 0 {
        // center, size (one more pixel)
        let f = fit();
        set(sprite + 0x580, [f.w / 2.0, f.h / 2.0, 800.0 * f.scale + 1.0, 1280.0 * f.scale + 1.0]);
        MOVIE.store(movie, Ordering::Relaxed);
    }
    result
}

unsafe extern "system" fn movie_delete(movie: usize, flags: u32) -> usize {
    let _ = MOVIE.compare_exchange(movie, 0, Ordering::Relaxed, Ordering::Relaxed);
    let original: unsafe extern "system" fn(usize, u32) -> usize = unsafe { std::mem::transmute(ORIG_DELETE.load(Ordering::Relaxed)) };
    unsafe { original(movie, flags) }
}

/// The dialogues' rear light (behind the speaker's picture and text): the game puts its root back
/// at the corner; at the front LCD's height, over the whole width.
fn fit_dialogue(base: usize) {
    let manager = get::<usize>(base + DIALOGUES);
    let window = if manager != 0 { get::<usize>(manager + 0x230) } else { 0 };
    // shown (+8: 0x34)
    if window == 0 || get::<usize>(window) != base + DIALOGUE || get::<i32>(window + 8) != 0x34 {
        return;
    }
    let layout = get::<usize>(window + 0x18);
    if layout == 0 || get::<i32>(layout + 0x18) != 2 || get::<i32>(layout + 0x3c90) != 0 {
        return;
    }
    let root = get::<usize>(layout + 0x428);
    if root != 0 {
        let f = fit();
        set(root + 0x60, [0.0, f.top]);
        set(root + 0xa0, [f.w / 800.0, f.scale]);
    }
}

/// The aim given as the cabinet's 800x1280 one (out of the missions), not over the whole screen.
static PORTRAIT: AtomicBool = AtomicBool::new(false);

/// The input's update: ARK's aim over the whole screen, then the menus' position (+0x24) in the
/// front LCD's picture; out of the missions the aim itself (+0xc) there, in the cabinet's
/// 800x1280 (the reticle, the name entry and the scope's keypad scale it from that).
unsafe extern "system" fn input_update(input: usize, delta: f32) {
    let base = BASE.load(Ordering::Relaxed);
    let pointer = base + GET_INPUT;
    let current = get::<usize>(pointer);
    if current != 0 && current != get_input as *const () as usize {
        ORIG_GET_INPUT.store(current, Ordering::Relaxed);
        set(pointer, get_input as *const () as usize);
    }
    let original: unsafe extern "system" fn(usize, f32) = unsafe { std::mem::transmute(ORIG_INPUT.load(Ordering::Relaxed)) };
    unsafe { original(input, delta) };
    crate::ndd_card::frame();
    fit_battle(base);
    fit_dialogue(base);
    let settings = get::<usize>(base + SETTINGS);
    let f = fit();
    let [x, y] = get::<[f32; 2]>(input + 0xc);
    let [x, y] = [(x - f.left) / f.scale, (y - f.top) / f.scale];
    if settings != 0 && get::<u8>(settings + 0x136a) != 0 {
        set(input + 0x24, [x, y]);
    }
    let portrait = scene() != 5;
    PORTRAIT.store(portrait, Ordering::Relaxed);
    // (the update fails before the boards' first answer: the aim kept, already converted)
    if portrait && ANSWERED.swap(false, Ordering::Relaxed) {
        set(input + 0xc, [x * (800.0 / FRONT_W), y * (1280.0 / FRONT_H)]);
    }
}

/// The missions' rear interface (the HUD's lights, the players' board), a layout with a loading
/// of its own: its root fitted too, but its targets' marks (placed on the scene) and the upper
/// light, over the whole width. Each frame: the game makes it at each mission.
fn fit_battle(base: usize) {
    let battle = get::<usize>(base + BATTLE);
    let rear = if battle != 0 { get::<usize>(battle + 0xd8) } else { 0 };
    // loaded (+0x48: 3)
    if rear == 0 || get::<usize>(rear) != base + BATTLE_REAR || get::<i32>(rear + 0x48) != 3 {
        return;
    }
    let root = get::<usize>(rear + 0xa0);
    if root == 0 {
        return;
    }
    let f = fit();
    set(root + 0x60, [f.left, f.top]);
    set(root + 0xa0, [f.scale, f.scale]);
    // first child +0x18, next one +0x28
    let mut node = get::<usize>(root + 0x18);
    for _ in 0..256 {
        if node == 0 {
            break;
        }
        let name = get::<[u8; 12]>(node + 0x40);
        if name == *b"root_marker\0" {
            set(node + 0x60, [-f.left / f.scale, -f.top / f.scale]);
            set(node + 0xa0, [1.0 / f.scale, 1.0 / f.scale]);
        } else if name[..11] == *b"root_Upper\0" {
            set(node + 0x60, FRONT_W / 2.0);
            set(node + 0xa0, f.w / (800.0 * f.scale));
        }
        let next = get::<usize>(node + 0x28);
        node = if next == node { 0 } else { next };
    }
}

/// `arkNDDIOGetInput` gave an aim since the last update.
static ANSWERED: AtomicBool = AtomicBool::new(false);

/// `arkNDDIOGetInput`: the aim at +0x24 (floats), ARK's 800x1280 screen with its margins
/// (32..768, 132..1028), over the main screen.
unsafe extern "system" fn get_input(out: usize) -> i32 {
    let original: unsafe extern "system" fn(usize) -> i32 = unsafe { std::mem::transmute(ORIG_GET_INPUT.load(Ordering::Relaxed)) };
    let result = unsafe { original(out) };
    if result == 0 {
        ANSWERED.store(true, Ordering::Relaxed);
        let f = fit();
        let [x, y] = get::<[f32; 2]>(out + 0x24);
        set(out + 0x24, [((x - 32.0) / 736.0).clamp(0.0, 1.0) * f.w, ((y - 132.0) / 896.0).clamp(0.0, 1.0) * f.h]);
    }
    result
}

/// The name entry's position: it scales the main one (800x1280) to the front LCD's itself (in the
/// missions' scene the aim is the whole screen's).
unsafe extern "system" fn aim_x() -> f32 {
    let original: unsafe extern "system" fn() -> f32 = unsafe { std::mem::transmute(ORIG_AIM[0].load(Ordering::Relaxed)) };
    let at = unsafe { original() };
    if PORTRAIT.load(Ordering::Relaxed) {
        return at;
    }
    let f = fit();
    (at - f.left) / f.scale * (800.0 / FRONT_W)
}

unsafe extern "system" fn aim_y() -> f32 {
    let original: unsafe extern "system" fn() -> f32 = unsafe { std::mem::transmute(ORIG_AIM[1].load(Ordering::Relaxed)) };
    let at = unsafe { original() };
    if PORTRAIT.load(Ordering::Relaxed) {
        return at;
    }
    let f = fit();
    (at - f.top) / f.scale * (1280.0 / FRONT_H)
}

/// The current scene's number (0: none).
pub(crate) fn scene() -> i32 {
    let base = BASE.load(Ordering::Relaxed);
    let manager = if base != 0 { get::<usize>(base + SCENES) } else { 0 };
    if manager != 0 { get::<i32>(manager + 0x38) } else { 0 }
}

/// The 3D scene on the screen: the missions and the shooting range (7: a stage's title), but
/// their portrait movies.
pub(crate) fn playing() -> bool {
    scene() == 5 && MOVIE.load(Ordering::Relaxed) == 0
}

/// The front LCD's fade to black (its level), 0 for a white one (blended: no change).
fn front_fade() -> f32 {
    let base = BASE.load(Ordering::Relaxed);
    let resident = if base != 0 { get::<usize>(base + RESIDENT) } else { 0 };
    let layout = if resident != 0 { get::<usize>(resident + 0x120) } else { 0 };
    if layout == 0 || get::<i32>(layout + 0x18) != 2 {
        return 0.0;
    }
    // its "white" node (the layout's third group), its color at +0xc0
    let (group, objects) = (get::<i32>(layout + 0x400), get::<usize>(base + OBJECTS));
    if objects == 0 {
        return 0.0;
    }
    let black = (0..get::<u32>(objects + 0x138c0).min(4096) as usize).any(|k| {
        let node = get::<usize>(objects + 0x38 + k * 16);
        node != 0 && get::<i32>(node + 0x3c) == group && get::<[u8; 6]>(node + 0x40) == *b"white\0" && get::<u32>(node + 0xc0) & 0xff_ffff == 0
    });
    if black { get::<f32>(layout + 0x58).clamp(0.0, 1.0) } else { 0.0 }
}

/// The rear fade's level: its white lights the front LCD's pictures from behind (a stage's title),
/// over the whole screen: the sides dark as much.
fn rear_fade() -> f32 {
    let base = BASE.load(Ordering::Relaxed);
    let resident = if base != 0 { get::<usize>(base + RESIDENT) } else { 0 };
    let layout = if resident != 0 { get::<usize>(resident + 0x128) } else { 0 };
    if layout == 0 || get::<i32>(layout + 0x18) != 2 { 0.0 } else { get::<f32>(layout + 0x58).clamp(0.0, 1.0) }
}

const LEVELS: usize = 32;

/// The sides' black, drawn over the main window's picture.
pub(crate) fn init() {
    let images = (0..=LEVELS).map(|k| Image { w: 1, h: 1, bgra: vec![0, 0, 0, (k * 255 / LEVELS) as u8] }).collect();
    wal_payload_common::images_d3d11::only_window(crate::ndd_screen::main_window);
    wal_payload_common::images_d3d11::init(images, sides);
}

fn sides() -> Vec<Quad> {
    let f = fit();
    let level = if playing() { front_fade().max(rear_fade()) } else { 1.0 };
    let image = (level * LEVELS as f32).round() as usize;
    if f.w <= 0.0 || image == 0 {
        return Vec::new();
    }
    // two pixels over the layers' own edges
    let (x, y) = (if f.left > 0.5 { (f.left + 2.0) / f.w } else { 0.0 }, if f.top > 0.5 { (f.top + 2.0) / f.h } else { 0.0 });
    [[0.0, 0.0, x, 1.0], [1.0 - x, 0.0, x, 1.0], [0.0, 0.0, 1.0, y], [0.0, 1.0 - y, 1.0, y]]
        .into_iter()
        .filter(|r| r[2] > 0.0005 && r[3] > 0.0005)
        .map(|rect| Quad { image, rect })
        .collect()
}
