//! DCOP (Klockworks, Unity 2020.3, Mono, 64-bit): `WAL_ARCADEPC_BOARD=dcop`.
//!
//! The game plays with the mouse: `GunScript` shoots at `Input.mousePosition` on `Fire1` (the
//! left button; the machine gun while it is held), reloads on `Fire2` (the right button), and
//! any key or button starts a game in the attract mode (`AttractMode`: `Input.anyKeyDown`) or
//! continues one (`Continue`: `Input.anyKey`): there are no coins. `Escape` opens the pause menu
//! (`PauseGame`, the operator's menu: volume, exit). The cabinet's Arduino (Uduino: the lamps,
//! the recoil, the gun's light) only takes outputs.
//!
//! The payload plays the mouse with the virtual sticks: the gun is the mouse (its place on the
//! game window's picture, Unity's `GetCursorPos` answered with it), the trigger its left button,
//! the reload its right one (also a shot off the picture, or with the gun off the screen), the
//! keys posted (`payload-common`'s `input_filter`: the real keyboard and mouse never reach the
//! game, moves included).
//!
//! The unmodified game, patched through Mono ([`patch_game`], what the dump's former BepInEx
//! plugin did): Uduino's serial port discovery opens no port, its pin writes and the gun's ammo
//! and the player's lives are the network outputs, `Application.persistentDataPath` is the game
//! folder's `NVRAM` (the high scores), the game's crosshair (the system cursor, drawn where the
//! real pointer is: `SetMouseCursor`) stays hidden, the common crosshair option (`WAL_CROSSHAIR`,
//! `pointer_d3d11`) drawing the gun's, and the 1920x1080 picture is set at the first frame.
//!
//! Unity takes the cursor's client coordinates as its 1920x1080 pixels whatever its window's
//! size: the mouse is posted in those units (the gun's fraction of the window's picture).
//!
//! A screen of another size than 1920x1080: Unity's 1920x1080 window, sized to the screen's 16:9
//! rectangle (or the whole screen with KEEP ASPECT RATIO off), letterboxes its picture inside
//! (not even the window's own 16:9: the gun and the crosshair were off what it showed). The game
//! sees a 1920x1080 desktop instead (`payload-common`'s `desktop.rs`, set by [`prepare`]), fitted
//! on the screen (aspect kept, centered), stretched over it with `WAL_KEEP_ASPECT_RATIO=0`
//! (`WAL_DESKTOP_STRETCH`: a wide game filling a 4:3 cabinet), and the game's 1920x1080 is made
//! full screen on it: a 1920x1080 swap chain DXVK scales into the window.
//!
//! Natives: `trigger reload offscreen` (player 1), `key_<name>` keys (as `demul.rs`: `key_escape`
//! the pause menu, `key_up` / `key_down` / `key_return` its navigation, `key_5` a start key).
// the 64-bit game: its Unity hooks are not built for the 32-bit payload
#![cfg_attr(target_arch = "x86", allow(dead_code))]

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::input_filter::{own_mouse, post_key, post_mouse};
use wal_payload_common::mapping::ButtonMap;
use wal_payload_common::mono::{self, P, mono};
use wal_payload_common::{desktop, gun, input, log, outputs};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

/// The game's resolution (the plugin's `.ini`: `FORCE_RESOLUTION`, 1920x1080).
const GAME_SIZE: (i32, i32) = (1920, 1080);

/// A screen of another size than 1920x1080 (before `payload-common` starts): a 1920x1080
/// desktop fitted on it, stretched with KEEP ASPECT RATIO off (`WAL_DESKTOP_SIZE`,
/// `WAL_DESKTOP_STRETCH`), instead of the profile's 16:9 window rectangle; `init` makes the
/// game's resolution full screen on it (`set_resolution`).
pub fn prepare() {
    let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    if (sw, sh) == GAME_SIZE {
        return;
    }
    unsafe {
        std::env::set_var("WAL_DESKTOP_SIZE", format!("{}x{}", GAME_SIZE.0, GAME_SIZE.1));
        std::env::set_var("WAL_DESKTOP_STRETCH", "1");
        std::env::remove_var("WAL_WINDOW_SIZE");
    }
}

/// `wParam`'s button flags.
const MK_LBUTTON: usize = 0x0001;
const MK_RBUTTON: usize = 0x0002;

#[derive(Clone, Copy, PartialEq)]
enum Native {
    Trigger,
    Reload,
    Offscreen,
    /// A keyboard key: its virtual key.
    Key(u16),
}

const DEFAULTS: &[(&str, &str)] = &[
    ("b1", "trigger"),
    ("b2", "reload"),
    ("b6", "offscreen"),
    ("start", "key_return"),
    ("coin", "key_5"),
    ("test", "key_escape"),
    ("up", "key_up"),
    ("down", "key_down"),
];

fn natives() -> &'static [(&'static str, Native)] {
    static NATIVES: OnceLock<Vec<(&'static str, Native)>> = OnceLock::new();
    NATIVES.get_or_init(|| {
        let mut n = vec![("trigger", Native::Trigger), ("reload", Native::Reload), ("offscreen", Native::Offscreen)];
        let named = [("return", 0x0D), ("enter", 0x0D), ("escape", 0x1B), ("space", 0x20), ("up", 0x26), ("down", 0x28), ("left", 0x25), ("right", 0x27)];
        let named = named.into_iter().map(|(name, vk)| (name.to_string(), vk));
        let chars = (b'0'..=b'9').chain(b'a'..=b'z').map(|c| ((c as char).to_string(), c.to_ascii_uppercase() as u16));
        for (name, vk) in named.chain(chars) {
            n.push((Box::leak(format!("key_{name}").into_boxed_str()), Native::Key(vk)));
        }
        n
    })
}

fn map() -> &'static ButtonMap<Native> {
    static MAP: OnceLock<ButtonMap<Native>> = OnceLock::new();
    MAP.get_or_init(|| ButtonMap::new(natives(), DEFAULTS))
}

/// The keys held (bit n: virtual key n), for the game's key state polls.
static HELD: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn key_held(vk: i32) -> bool {
    (0..256).contains(&vk) && HELD[vk as usize / 64].load(Ordering::Relaxed) & 1 << (vk % 64) != 0
}

fn input_thread() {
    let (mut keys_was, mut buttons_was, mut last) = ([0u64; 4], 0usize, (i32::MIN, i32::MIN));
    loop {
        std::thread::sleep(Duration::from_millis(8));
        let hwnd = gun::find_window();
        if hwnd.is_null() {
            continue;
        }
        let mut keys = [0u64; 4];
        let (mut trigger, mut reload, mut offscreen) = (false, false, false);
        map().for_each_pressed(&input(0), |n| match n {
            Native::Trigger => trigger = true,
            Native::Reload => reload = true,
            Native::Offscreen => offscreen = true,
            Native::Key(vk) => keys[vk as usize / 64] |= 1 << (vk % 64),
        });
        for vk in 0..256u16 {
            let (now, was) = (keys[vk as usize / 64] >> (vk % 64) & 1 != 0, keys_was[vk as usize / 64] >> (vk % 64) & 1 != 0);
            if now != was {
                // held first, so the game's key state polling agrees with the message
                if now {
                    HELD[vk as usize / 64].fetch_or(1 << (vk % 64), Ordering::Relaxed);
                }
                post_key(hwnd, vk, now);
                if !now {
                    HELD[vk as usize / 64].fetch_and(!(1 << (vk % 64)), Ordering::Relaxed);
                }
            }
        }
        keys_was = keys;
        // the gun: the mouse on the window's picture, in the game's own 1920x1080 pixels, whatever
        // the window's size (Unity takes the cursor's client coordinates as its pixels)
        let (gw, gh) = desktop::size().unwrap_or(GAME_SIZE);
        let picture = gun::gun_of_player_in_picture(0);
        let at = match picture {
            Some((x, y)) => ((x * gw as f32) as i32, (y * gh as f32) as i32),
            None => last,
        };
        // off the picture (or the screen): the trigger reloads
        let away = picture.is_none() || offscreen;
        let buttons = if trigger && !away { MK_LBUTTON } else { 0 } | if reload || (trigger && away) { MK_RBUTTON } else { 0 };
        if at != last && at.0 != i32::MIN {
            post_mouse(hwnd, WM_MOUSEMOVE, at.0, at.1, buttons);
            last = at;
        }
        let (x, y) = if last.0 == i32::MIN { (0, 0) } else { last };
        for (flag, down, up) in [(MK_LBUTTON, WM_LBUTTONDOWN, WM_LBUTTONUP), (MK_RBUTTON, WM_RBUTTONDOWN, WM_RBUTTONUP)] {
            if buttons & flag != buttons_was & flag {
                post_mouse(hwnd, if buttons & flag != 0 { down } else { up }, x, y, buttons);
            }
        }
        buttons_was = buttons;
    }
}

/// `UnityEngine.Application.persistentDataPath`: the game folder's `NVRAM` (the high scores, in
/// the dump since its plugin put them there), a string kept alive.
static DATA_PATH: AtomicUsize = AtomicUsize::new(0);

extern "C" fn persistent_data_path() -> P {
    DATA_PATH.load(Ordering::Relaxed) as P
}

/// `GunScript`'s `gunEnabled` / `ammoCount`, `LifeTracker`'s `lifes`.
static OFFSETS: OnceLock<[usize; 3]> = OnceLock::new();

/// `GunScript.Update`'s prefix: the gun's ammo (0 while the gun is off).
extern "C" fn gun_update(gun: P) {
    let Some(&[enabled, ammo, _]) = OFFSETS.get() else { return };
    let (enabled, ammo) = unsafe { (mono::read::<u8>(gun.cast(), enabled), mono::read::<i32>(gun.cast(), ammo)) };
    outputs::set("P1_Ammo", if enabled != 0 { ammo } else { 0 });
}

/// `LifeTracker.Update`'s prefix: the player's lives.
extern "C" fn life_update(tracker: P) {
    let Some(&[_, _, lifes]) = OFFSETS.get() else { return };
    outputs::set("P1_Life", unsafe { mono::read::<i32>(tracker.cast(), lifes) });
}

/// `UduinoManager.arduinoWrite(target, pin, value, typeOfPin, bundle)`'s prefix (its pins: the
/// cabinet's Arduino sketch, `uduino_script_paste_to_arduino.rar`; the plugin's names).
extern "C" fn arduino_write(_manager: P, _target: P, pin: i32, value: i32) {
    let on = (value != 0) as i32;
    match pin {
        2 => {
            outputs::set("P1_GunRecoil", on);
            outputs::set("P1_CtmRecoil", on);
        }
        3 => outputs::set("Lmp_DirectHit", on),
        8 => outputs::set("Lmp_PoliceBar", on),
        13 => outputs::set("Lmp_GreenTestLight", on),
        16 => outputs::set("Lmp_RedLight", on),
        18 => outputs::set("Lmp_WhiteStrobe", on),
        19 => outputs::set("P1_LmpGun", on),
        _ => {}
    }
}

/// `Screen.SetResolution(int, int, bool)`, called once on the game's thread.
static SET_RESOLUTION: AtomicUsize = AtomicUsize::new(0);

/// The first `PauseGame.Update` (every scene has one): the game's 1920x1080, a window on a
/// 1920x1080 screen (a borderless one: the profile), full screen on another screen's 1920x1080
/// desktop ([`prepare`]).
extern "C" fn pause_update(_pause: P) {
    let method = SET_RESOLUTION.swap(0, Ordering::Relaxed) as P;
    let Some(m) = mono().filter(|_| !method.is_null()) else { return };
    let (mut w, mut h, mut full) = (GAME_SIZE.0, GAME_SIZE.1, desktop::size().is_some() as u8);
    m.invoke(method, std::ptr::null_mut(), &mut [(&mut w as *mut i32).cast(), (&mut h as *mut i32).cast(), (&mut full as *mut u8).cast()]);
    log!("dcop: Screen.SetResolution({w}, {h}, {})", full != 0);
}

/// `class`'s method of a signature (`:Name(int,bool)`: an overload among others of its argument
/// count), with Mono's method descriptions.
fn method_by_signature(class: P, signature: &std::ffi::CStr) -> P {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let module = unsafe { GetModuleHandleW(windows_sys::w!("mono-2.0-bdwgc.dll")) };
    let get = |name: &std::ffi::CStr| unsafe { GetProcAddress(module, name.as_ptr().cast()) };
    let (Some(new), Some(search)) = (get(c"mono_method_desc_new"), get(c"mono_method_desc_search_in_class")) else {
        return std::ptr::null_mut();
    };
    if class.is_null() {
        return std::ptr::null_mut();
    }
    unsafe {
        let new: extern "C" fn(*const i8, i32) -> P = std::mem::transmute(new);
        let search: extern "C" fn(P, P) -> P = std::mem::transmute(search);
        search(new(signature.as_ptr(), 0), class)
    }
}

/// The unmodified game patched through Mono, once Assembly-CSharp is loaded (before its first
/// scene).
fn patch_game() {
    let start = Instant::now();
    let (m, image) = loop {
        if let Some(m) = mono() {
            let image = m.image("Assembly-CSharp");
            if !image.is_null() {
                break (m, image);
            }
        }
        if start.elapsed() > Duration::from_secs(60) {
            log!("dcop: Assembly-CSharp not loaded: the game unpatched");
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    while m.domain().is_null() || !m.attach() {
        std::thread::sleep(Duration::from_millis(1));
    }
    // IL byte patches, before the methods are compiled: (namespace, class, method, its arguments,
    // the IL offset, the byte expected, the byte written)
    let il_patches: &[(&str, &str, &str, i32, usize, &[u8], &[u8])] = &[
        // Uduino's discovery: the port loop's `blt.s` popped (each port would be opened and sent
        // the Arduino's handshake)
        ("Uduino", "UduinoConnection_DesktopSerial", "Discover", 1, 0x7a, &[0x32, 0x9f], &[0x26, 0x26]),
        // the game's crosshair (the system cursor at the real pointer): ShowCursor and
        // SetCursor's Cursor.visible = true made false
        ("", "SetMouseCursor", "ShowCursor", 0, 0, &[0x17], &[0x16]),
        ("", "SetMouseCursor", "SetCursor", 1, 0x0b, &[0x17], &[0x16]),
    ];
    for &(namespace, class, name, args, at, was, new) in il_patches {
        match m.il_code(m.method(m.class(image, namespace, class), name, args)) {
            Some(il) if il.get(at..at + was.len()) == Some(was) => {
                il[at..at + new.len()].copy_from_slice(new);
                log!("dcop: {class}.{name} patched");
            }
            _ => log!("dcop: {class}.{name} not as expected: unpatched"),
        }
    }
    // the high scores in the game folder's NVRAM
    let core = m.image("UnityEngine.CoreModule");
    let nvram = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join("NVRAM")));
    if let Some(nvram) = nvram {
        let _ = std::fs::create_dir_all(&nvram);
        let path = nvram.to_string_lossy().replace('\\', "/");
        DATA_PATH.store(m.pin(m.string(&path)) as usize, Ordering::Relaxed);
        let getter = m.method(m.class(core, "UnityEngine", "Application"), "get_persistentDataPath", 0);
        let replaced = m.replace(getter, persistent_data_path as *const () as usize);
        log!("dcop: persistentDataPath {path} ({replaced})");
    }
    // the Mono prefixes: x86-64 only (the game is 64-bit)
    #[cfg(target_arch = "x86_64")]
    {
        let field = |class: &str, name: &str| m.offset(m.field(m.class(image, "", class), name));
        let _ = OFFSETS.set([field("GunScript", "gunEnabled"), field("GunScript", "ammoCount"), field("LifeTracker", "lifes")]);
        let arduino: extern "C" fn(P, P, i32, i32) = arduino_write;
        let hooks = [
            m.prefix(m.method(m.class(image, "", "GunScript"), "Update", 0), gun_update),
            m.prefix(m.method(m.class(image, "", "LifeTracker"), "Update", 0), life_update),
            m.prefix(m.method(m.class(image, "Uduino", "UduinoManager"), "arduinoWrite", 5), unsafe {
                std::mem::transmute::<extern "C" fn(P, P, i32, i32), extern "C" fn(P)>(arduino)
            }),
        ];
        log!("dcop: outputs hooked (gun, lives, Arduino: {hooks:?})");
        let screen = m.class(core, "UnityEngine", "Screen");
        let set_resolution = method_by_signature(screen, c":SetResolution(int,int,bool)");
        SET_RESOLUTION.store(set_resolution as usize, Ordering::Relaxed);
        let hooked = m.prefix(m.method(m.class(image, "", "PauseGame"), "Update", 0), pause_update);
        log!("dcop: the 1920x1080 picture at the first frame ({hooked})");
    }
}

pub fn init(unity: usize) {
    wal_payload_common::input_filter::init(unity, key_held);
    own_mouse(unity);
    std::thread::spawn(patch_game);
    std::thread::spawn(input_thread);
    log!("dcop: the mouse played by the gun");
}
