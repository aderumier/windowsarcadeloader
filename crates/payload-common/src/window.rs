//! Game window size override: `WAL_WINDOW_SIZE=<w>x<h>` (`screen`: the primary monitor's size).
//!
//! The game's `user32!CreateWindowExA/W` (top-level windows with a size), `SetWindowPos` and
//! `MoveWindow` calls that size a top-level window are replaced by `<w>x<h>` at (0,0). In window mode Direct3D stretches the back buffer to the
//! client area, so this also rescales a game drawing a fixed-size back buffer. Crimzon Clover
//! (DxLib) computes a window height of ~5 million pixels, which X refuses (BadAlloc); Haunted
//! Museum creates its window 1286x5434821 at CW_USEDEFAULT (empty frame, desktop behind).
//!
//! `WAL_WINDOW_SIZE=picture`: the largest centered rectangle of `WAL_D3D9_ASPECT` on the screen,
//! at its place (the whole screen with `WAL_KEEP_ASPECT_RATIO=0`); `aspect`: that rectangle
//! whatever `WAL_KEEP_ASPECT_RATIO`. For a player drawing at its window's size (PGA TOUR Team
//! Challenge's Anark frontend: 4:3 in any window, its sides unpainted), a bezel (`WAL_BEZEL`)
//! around it.
//!
//! Split screen (`WAL_SPLITSCREEN`, `WAL_SPLIT_INSTANCE`: the launcher's split screen mode, an
//! instance of the game per player): the instance's top-level windows are popups placed in its
//! part of the screen ([`split_part`]: side by side, one above the other, or its own monitor),
//! the game's aspect (`WAL_SPLITSCREEN_ASPECT`) kept unless `WAL_KEEP_ASPECT_RATIO=0`. Over
//! `WAL_WINDOW_SIZE`. For games drawing in a window (a full screen device takes the monitor).
//! Composed by the launcher (`WAL_SPLIT_SHM`, [`crate::split_capture`]): the window keeps its
//! part's size, off the screen.
//!
//! `WAL_WINDOW_POPUP=1`: the game's top-level windows are created as borderless popups
//! (`WS_POPUP`, no caption, frame or system menu). Shikigami no Shiro III creates a plain
//! overlapped window (style 0: Windows adds a caption and border) and makes its Direct3D 8
//! device fullscreen on it: the window manager showed an empty frame, desktop behind.
//! Their menu bars are removed too (the window class's or `CreateWindowEx`'s, and the game's
//! later `SetMenu`): Thrill Drive 4's DirectX sample framework window showed its File menu
//! (Go/stop, Single step, Change device, Exit) above the picture. Their later style changes
//! (`SetWindowLong(Ptr)A/W`) keep them popups: Time Crisis 5 (UE3) sets its captioned window
//! style back on its window, a frame around a smaller picture; Hog Wild's `ftu_GameWin.dll`
//! sets style 8 on its shown window (its DLL's calls hooked too, `WS_VISIBLE` kept).
//!
//! `WAL_NO_MODE_CHANGE=1`: the game's (and its directory's DLLs', and wined3d's: DirectDraw)
//! display mode changes (`ChangeDisplaySettings(Ex)A/W`) do
//! nothing and succeed. For games made windowed (`WAL_D3D9_WINDOWED_SIZE`) that also set their
//! mode themselves: Wine emulates the mode by scaling it into the screen, the screen-sized
//! window scaled with it (Blazing Angels: 1280x720 on a 1600x1200 screen, the window's picture
//! 2000x1500 from y=150, cut at the bottom).
//!
//! `WAL_HIDE_CURSOR=1`: no mouse cursor over the game (a cabinet has none; Battle Gear 4 shows
//! the arrow of its window class): `LoadCursorA/W` return a transparent one and `SetCursor` sets none.
//!
//! Always: Direct3D (DXVK's d3d9, also behind its d3d8, and wined3d) minimizes a fullscreen
//! window when it is deactivated. A game started while another fullscreen window keeps the
//! focus (a terminal) was minimized at once, out of the taskbar, and stopped presenting. Their
//! `ShowWindow` minimize requests are dropped: the game keeps running behind, switch to it.
//!
//! d7vk (`graphics: d7vk`: a native `ddraw.dll`, DXVK's d3d9 built in, no `d3d9.dll`) and the
//! wined3d it loads later (Wine's ddraw, which d7vk hands the cooperative level and the display
//! mode) get the same: their minimizes dropped, their mode changes not done
//! (`WAL_NO_MODE_CHANGE`), their window sizing too (`WAL_WINDOW_SIZE`). Burning Striker's
//! exclusive full screen window was minimized by wined3d when another window took the focus
//! (a click outside, the bezel's window), and put back over the whole screen.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use crate::{iat, log};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetDesktopWindow, GetMenu, GetParent, GetWindowLongW, GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, SWP_NOMOVE, SWP_NOSIZE, SetMenu,
};

type HWND = *mut c_void;

static WIDTH: AtomicU32 = AtomicU32::new(0);
/// `WAL_WINDOW_SIZE=picture`: the window's place (0, 0 otherwise).
static LEFT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static TOP: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static HEIGHT: AtomicU32 = AtomicU32::new(0);
/// With the Sinden frame: the size each top-level window asked for before it was forced to
/// the screen (a 0x0 back buffer is the window's size: the game's, not the screen's).
static REQUESTED: std::sync::Mutex<Vec<(usize, i32, i32)>> = std::sync::Mutex::new(Vec::new());
static ORIG_SET_WINDOW_POS: AtomicUsize = AtomicUsize::new(0);
static ORIG_MOVE_WINDOW: AtomicUsize = AtomicUsize::new(0);
static ORIG_SHOW_WINDOW: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_WINDOW_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_WINDOW_W: AtomicUsize = AtomicUsize::new(0);
static POPUP: AtomicBool = AtomicBool::new(false);

/// `WAL_WINDOW_POPUP`: top-level windows made borderless popups.
pub(crate) fn popup() -> bool {
    POPUP.load(Ordering::Relaxed)
}
static ORIG_SET_MENU: AtomicUsize = AtomicUsize::new(0);
/// `SetWindowLongA`, `SetWindowLongW`, `SetWindowLongPtrA`, `SetWindowLongPtrW`.
static ORIG_SET_WINDOW_LONG: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

pub fn init() {
    init_options();
    if let Some(base) = d7vk() {
        d7vk_hooks(base);
    }
}

fn init_options() {
    keep_unminimized();
    native_desktop();
    if std::env::var("WAL_HIDE_CURSOR").is_ok_and(|v| v.trim() == "1") {
        hide_cursor();
    }
    if crate::border::config().is_some() || std::env::var("WAL_NO_MODE_CHANGE").is_ok_and(|v| v.trim() == "1") {
        no_mode_change();
    }
    if crate::border::config().is_some() || std::env::var("WAL_WINDOW_POPUP").is_ok_and(|v| v.trim() == "1") {
        POPUP.store(true, Ordering::Relaxed);
        hook_create();
        unsafe {
            if let Some(o) = iat::hook("user32.dll", "SetMenu", set_menu as *const () as usize) {
                ORIG_SET_MENU.store(o, Ordering::Relaxed);
            }
            let hooks: [(&str, usize); 4] = [
                ("SetWindowLongA", set_window_long::<0> as *const () as usize),
                ("SetWindowLongW", set_window_long::<1> as *const () as usize),
                ("SetWindowLongPtrA", set_window_long_ptr::<2> as *const () as usize),
                ("SetWindowLongPtrW", set_window_long_ptr::<3> as *const () as usize),
            ];
            // the game's and its directory's DLLs' (Hog Wild's ftu_GameWin.dll)
            for (i, (name, f)) in hooks.into_iter().enumerate() {
                hook_game(name, f, &ORIG_SET_WINDOW_LONG[i]);
            }
        }
        log!("window: top-level windows created as popups");
    }
    // split screen (an instance of the game per player): this instance's part of the screen
    if let Some((l, t, w, h)) = split_rect() {
        LEFT.store(l, Ordering::Relaxed);
        TOP.store(t, Ordering::Relaxed);
        WIDTH.store(w as u32, Ordering::Relaxed);
        HEIGHT.store(h as u32, Ordering::Relaxed);
        POPUP.store(true, Ordering::Relaxed);
        hook_create();
        hook_game("SetWindowPos", set_window_pos as *const () as usize, &ORIG_SET_WINDOW_POS);
        hook_game("MoveWindow", move_window as *const () as usize, &ORIG_MOVE_WINDOW);
        SIZED.store(true, Ordering::Relaxed);
        log!("window: split screen: top-level windows {w}x{h} at {l},{t}");
        return;
    }
    let Some((w, h)) = std::env::var("WAL_WINDOW_SIZE").ok().or_else(|| crate::border::config().map(|_| "screen".into())).and_then(|v| {
        if v.trim() == "screen" {
            // primary monitor size (no display mode change in window mode)
            let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
            return Some((w as u32, h as u32));
        }
        if matches!(v.trim(), "picture" | "aspect") {
            // the WAL_D3D9_ASPECT rectangle centered on the screen (`picture`: the whole screen
            // with WAL_KEEP_ASPECT_RATIO=0)
            let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
            let aspect = if v.trim() == "aspect" { crate::screenshot::aspect_setting() } else { crate::screenshot::d3d9_aspect() };
            let (l, t, w, h) = match aspect {
                Some((aw, ah)) if sw as u64 * ah as u64 > sh as u64 * aw as u64 => {
                    let w = (sh as u64 * aw as u64 / ah as u64) as i32;
                    ((sw - w) / 2, 0, w, sh)
                }
                Some((aw, ah)) => {
                    let h = (sw as u64 * ah as u64 / aw as u64) as i32;
                    (0, (sh - h) / 2, sw, h)
                }
                None => (0, 0, sw, sh),
            };
            LEFT.store(l, Ordering::Relaxed);
            TOP.store(t, Ordering::Relaxed);
            // native Windows: the screen beside that rectangle black, not the desktop (Cut The
            // Rope's portrait window, the launcher's stand-in for its gamescope screen)
            if (w, h) != (sw, sh) && !crate::registry::under_wine() {
                crate::bezel::black_strips();
            }
            return Some((w as u32, h as u32));
        }
        let (w, h) = v.split_once('x')?;
        Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
    }) else {
        return;
    };
    let (w,h) = if crate::border::config().is_some() {
        LEFT.store(0, Ordering::Relaxed);
        TOP.store(0, Ordering::Relaxed);
        let (w,h) = crate::desktop::screen_size();
        (w as u32,h as u32)
    } else { (w,h) };
    // native Windows: an OpenGL window of exactly the screen's size goes full screen (its own
    // presentation, without the compositor): KanColle Arcade's window showed its first frame
    // only, its game running behind. One line taller (off the screen), from its creation: the
    // window's thread never takes the later resize of `glscale` (it handles no messages)
    let screen = unsafe { (GetSystemMetrics(SM_CXSCREEN) as u32, GetSystemMetrics(SM_CYSCREEN) as u32) };
    let opengl = !unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(c"opengl32.dll".as_ptr().cast()) }.is_null();
    let h = gl_window_height((w, h), screen, !crate::registry::under_wine() && opengl);
    WIDTH.store(w, Ordering::Relaxed);
    HEIGHT.store(h, Ordering::Relaxed);
    hook_create();
    hook_game("SetWindowPos", set_window_pos as *const () as usize, &ORIG_SET_WINDOW_POS);
    hook_game("MoveWindow", move_window as *const () as usize, &ORIG_MOVE_WINDOW);
    SIZED.store(true, Ordering::Relaxed);
    log!("window: top-level windows sized {w}x{h}");
}

/// The forced height of a window of size `size` on a `screen`: one line taller for an OpenGL
/// game on native Windows (`native_gl`) when it is the screen's size.
fn gl_window_height(size: (u32, u32), screen: (u32, u32), native_gl: bool) -> u32 {
    if native_gl && size == screen {
        log!("window: one line taller than the screen (an OpenGL window of its size goes full screen, not shown)");
        size.1 + 1
    } else {
        size.1
    }
}

#[cfg(test)]
mod gl_height_tests {
    #[test]
    fn taller_only_for_a_screen_sized_native_opengl_window() {
        assert_eq!(super::gl_window_height((1920, 1080), (1920, 1080), true), 1081);
        assert_eq!(super::gl_window_height((1920, 1080), (1920, 1080), false), 1080);
        assert_eq!(super::gl_window_height((1280, 720), (1920, 1080), true), 720);
    }
}

/// This process's windows keep the sizes it gives them (`WAL_WINDOW_SIZE` off here): a program
/// beside the game, not the game (Namco ES3's cabinet launcher RSLauncher.exe: its 256x60 status
/// window made screen-sized again on every move, Star Wars Battle Pod's game lost the focus and
/// its full screen window stayed minimized, a black screen).
pub fn keep_own_sizes() {
    if WIDTH.swap(0, Ordering::Relaxed) != 0 {
        HEIGHT.store(0, Ordering::Relaxed);
        log!("window: this program's windows keep their own sizes");
    }
}

#[cfg(test)]
mod own_sizes_tests {
    #[test]
    fn no_forced_size_after() {
        super::WIDTH.store(1920, super::Ordering::Relaxed);
        super::HEIGHT.store(1080, super::Ordering::Relaxed);
        super::keep_own_sizes();
        assert_eq!(super::forced_top_level(std::ptr::null_mut(), 0, 0, 256, 60), None);
    }
}

/// The game's top-level windows sized and placed to (`l`, `t`, `w`x`h`) from now on, when
/// `WAL_WINDOW_SIZE` sizes them (a borderless DXGI picture's aspect rectangle, `dxgi_size.rs`).
pub(crate) fn retarget(l: i32, t: i32, w: i32, h: i32) {
    if SIZED.load(Ordering::Relaxed) {
        LEFT.store(l, Ordering::Relaxed);
        TOP.store(t, Ordering::Relaxed);
        WIDTH.store(w as u32, Ordering::Relaxed);
        HEIGHT.store(h as u32, Ordering::Relaxed);
    }
}

/// The split screen's modes (`WAL_SPLITSCREEN`, set by the launcher's split screen mode): its
/// instances side by side (`vertical`), one above the other (`horizontal`) on the primary
/// monitor, or each on a monitor of its own (`monitors`: the primary first, then the others from
/// left to right; one monitor alone: side by side).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitMode {
    Vertical,
    Horizontal,
    Monitors,
    /// The launcher's corners layout (Mario Party: the center in the middle, the satellites'
    /// screens in the corners): each instance renders at the whole screen's size, its aspect kept.
    Corners,
}

pub fn split_mode(value: &str) -> Option<SplitMode> {
    match value.trim().to_ascii_lowercase().as_str() {
        "vertical" => Some(SplitMode::Vertical),
        "horizontal" => Some(SplitMode::Horizontal),
        "monitors" => Some(SplitMode::Monitors),
        "corners" => Some(SplitMode::Corners),
        _ => None,
    }
}

/// The part (x, y, w, h) of `area` (x, y, w, h) instance `n` (1, 2) of `mode` gets, the
/// largest centered rectangle of `aspect` in it when set.
pub fn split_part(mode: SplitMode, n: usize, players: usize, area: (i32, i32, i32, i32), aspect: Option<(u32, u32)>) -> (i32, i32, i32, i32) {
    let (x, y, w, h) = area;
    let i = n.clamp(1, 4) as i32 - 1;
    let (x, y, w, h) = match mode {
        // three or four players: a 2x2 grid
        SplitMode::Corners => (x, y, w, h),
        _ if players > 2 && mode != SplitMode::Monitors => (x + (i % 2) * (w / 2), y + (i / 2) * (h / 2), w / 2, h / 2),
        SplitMode::Vertical => (x + i.min(1) * (w / 2), y, w / 2, h),
        SplitMode::Horizontal => (x, y + i.min(1) * (h / 2), w, h / 2),
        SplitMode::Monitors => (x, y, w, h),
    };
    match aspect.filter(|&(aw, ah)| aw > 0 && ah > 0) {
        Some((aw, ah)) if w as i64 * ah as i64 > h as i64 * aw as i64 => {
            let fw = (h as i64 * aw as i64 / ah as i64) as i32;
            (x + (w - fw) / 2, y, fw, h)
        }
        Some((aw, ah)) => {
            let fh = (w as i64 * ah as i64 / aw as i64) as i32;
            (x, y + (h - fh) / 2, w, fh)
        }
        None => (x, y, w, h),
    }
}

/// The monitors (x, y, w, h), the primary first, then from left to right and top to bottom.
fn monitors() -> Vec<(i32, i32, i32, i32)> {
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
    unsafe extern "system" fn each(monitor: HMONITOR, _dc: HDC, _rect: *mut RECT, data: LPARAM) -> i32 {
        let out = unsafe { &mut *(data as *mut Vec<(bool, (i32, i32, i32, i32))>) };
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
            let r = info.rcMonitor;
            out.push((info.dwFlags & 1 != 0, (r.left, r.top, r.right - r.left, r.bottom - r.top)));
        }
        1
    }
    let mut found: Vec<(bool, (i32, i32, i32, i32))> = Vec::new();
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(each), &mut found as *mut _ as LPARAM) };
    found.sort_by_key(|&(primary, (x, y, _, _))| (!primary, x, y));
    found.into_iter().map(|(_, r)| r).collect()
}

/// Split screen (`WAL_SPLITSCREEN`, `WAL_SPLIT_INSTANCE`): this instance's window place and
/// size, the game's aspect kept (`WAL_SPLITSCREEN_ASPECT`, unless `WAL_KEEP_ASPECT_RATIO=0`).
fn split_rect() -> Option<(i32, i32, i32, i32)> {
    let mode = split_mode(&std::env::var("WAL_SPLITSCREEN").ok()?)?;
    let n: usize = std::env::var("WAL_SPLIT_INSTANCE").ok()?.trim().parse().ok()?;
    let players: usize = std::env::var("WAL_SPLIT_PLAYERS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(2);
    let keep = !std::env::var("WAL_KEEP_ASPECT_RATIO").is_ok_and(|v| v.trim() == "0");
    let aspect = std::env::var("WAL_SPLITSCREEN_ASPECT").ok().filter(|_| keep).and_then(|v| {
        let (w, h) = v.split_once(':')?;
        Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
    });
    let primary = unsafe { (0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let (mode, area) = match mode {
        SplitMode::Monitors => {
            let all = monitors();
            log!("window: split screen: monitors {all:?}");
            match all.get(n.saturating_sub(1)) {
                Some(&m) if all.len() >= 2 => (mode, m),
                _ => {
                    log!("window: split screen: one monitor: side by side");
                    (SplitMode::Vertical, all.first().copied().unwrap_or(primary))
                }
            }
        }
        _ => (mode, primary),
    };
    let (l, t, w, h) = split_part(mode, n, players, area, aspect);
    // composed by the launcher (`split_capture`): the window off the screen (unmanaged, its
    // place kept), its size its part's (a swap chain sized by its window)
    if crate::split_capture::active() {
        return Some((-16000, t.max(0), w, h));
    }
    Some((l, t, w, h))
}

static ORIG_SET_CURSOR: AtomicUsize = AtomicUsize::new(0);

/// A transparent cursor, never NULL: MFC asserts its standard cursors load (Beach Head 2000 and
/// PGA TOUR's UniverShell: "auxdata.cpp" line 83 on `LoadCursor(IDC_WAIT)`).
unsafe extern "system" fn load_cursor(_instance: *mut c_void, _name: *const c_void) -> *mut c_void {
    static BLANK: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *BLANK.get_or_init(|| {
        use windows_sys::Win32::UI::WindowsAndMessaging::CreateCursor;
        let and = [0xFFu8; 32 * 32 / 8];
        let xor = [0u8; 32 * 32 / 8];
        let module = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) };
        unsafe { CreateCursor(module, 0, 0, 32, 32, and.as_ptr().cast(), xor.as_ptr().cast()) as usize }
    }) as *mut c_void
}

unsafe extern "system" fn set_cursor(_cursor: *mut c_void) -> *mut c_void {
    let orig: unsafe extern "system" fn(*mut c_void) -> *mut c_void =
        unsafe { std::mem::transmute(ORIG_SET_CURSOR.load(Ordering::Relaxed)) };
    unsafe { orig(std::ptr::null_mut()) }
}

/// `WAL_HIDE_CURSOR=1`, for the payload's own windows (the bezel's strips): a transparent cursor.
pub(crate) fn cursor_hidden() -> bool {
    HIDE_CURSOR.load(Ordering::Relaxed)
}

/// The transparent cursor of [`load_cursor`].
pub(crate) fn blank_cursor() -> *mut c_void {
    unsafe { load_cursor(std::ptr::null_mut(), std::ptr::null()) }
}

static HIDE_CURSOR: AtomicBool = AtomicBool::new(false);
static ORIG_LOAD_CURSOR_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_LOAD_CURSOR_W: AtomicUsize = AtomicUsize::new(0);

/// The game's modules and the DLLs of its directory it loads later (Unity's `UnityPlayer.dll`
/// sets its window's arrow: shown on native Windows, the executable alone hooked).
fn hide_cursor() {
    HIDE_CURSOR.store(true, Ordering::Relaxed);
    crate::late_hooks::hook("user32.dll", "LoadCursorA", load_cursor as *const () as usize, &ORIG_LOAD_CURSOR_A);
    crate::late_hooks::hook("user32.dll", "LoadCursorW", load_cursor as *const () as usize, &ORIG_LOAD_CURSOR_W);
    crate::late_hooks::hook("user32.dll", "SetCursor", set_cursor as *const () as usize, &ORIG_SET_CURSOR);
    log!("window: mouse cursor hidden");
}

unsafe extern "system" fn change_display_settings(mode: *const c_void, flags: u32) -> i32 {
    unsafe { change_display_settings_ex(std::ptr::null(), mode, std::ptr::null_mut(), flags, std::ptr::null_mut()) }
}

unsafe extern "system" fn change_display_settings_ex(_name: *const c_void, mode: *const c_void, _hwnd: HWND, flags: u32, _param: P) -> i32 {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        // DEVMODEW (dmSize at 68): dmBitsPerPel at 168, dmPelsWidth at 172, dmPelsHeight at 176;
        // DEVMODEA (dmSize at 36, the A function's mode passed on): 104, 108, 112
        let size = if mode.is_null() { String::new() } else {
            let m = mode as *const u8;
            let at = |o: usize| unsafe { (m.add(o) as *const u32).read_unaligned() };
            let ansi = matches!(unsafe { (m.add(36) as *const u16).read_unaligned() }, 124 | 148 | 156);
            let wide = !ansi;
            let o = if wide { 168 } else { 104 };
            format!(" {}x{} {} bits", at(o + 4), at(o + 8), at(o))
        };
        log!("window: display mode change{size} (flags {flags:#x}) not done");
    }
    if !mode.is_null() && flags & 2 == 0 {
        // CDS_TEST left out: the size the game believes the screen has
        let m = mode as *const u8;
        let at = |o: usize| unsafe { (m.add(o) as *const u32).read_unaligned() };
        let ansi = matches!(unsafe { (m.add(36) as *const u16).read_unaligned() }, 124 | 148 | 156);
        let o = if ansi { 108 } else { 172 };
        let (w, h) = (at(o), at(o + 4));
        if (1..=0x7fff).contains(&w) && (1..=0x7fff).contains(&h) {
            REFUSED_MODE.store(w << 16 | h, Ordering::Relaxed);
        }
    }
    0 // DISP_CHANGE_SUCCESSFUL
}

fn no_mode_change() {
    let hooks: [(&str, usize); 4] = [
        ("ChangeDisplaySettingsA", change_display_settings as *const () as usize),
        ("ChangeDisplaySettingsW", change_display_settings as *const () as usize),
        ("ChangeDisplaySettingsExA", change_display_settings_ex as *const () as usize),
        ("ChangeDisplaySettingsExW", change_display_settings_ex as *const () as usize),
    ];
    // DirectDraw's mode changes (Wine's ddraw.dll through wined3d.dll: PGA TOUR Team Challenge's
    // Anark frontend, its 800x600 mode emulated, its OpenGL picture not scaled with it)
    let wined3d = unsafe { GetModuleHandleW(windows_sys::w!("wined3d.dll")) } as usize;
    // (their replacements never call the original functions)
    static UNUSED: AtomicUsize = AtomicUsize::new(0);
    for (name, f) in hooks {
        hook_game(name, f, &UNUSED);
        if wined3d != 0 {
            unsafe { iat::hook_module(wined3d, "user32.dll", name, f) };
        }
    }
    NO_MODE.store(true, Ordering::Relaxed);
    log!("window: display mode changes not done{}", if wined3d != 0 { " (wined3d's too)" } else { "" });
    // native Windows lists only 32-bit modes, Wine also 16-bit ones: a game looking for its
    // 16-bit mode finds one (the change itself is not done anyway). `WAL_DISPLAY_MODES_16BIT=1`
    // only: the list twice as long overflows the mode tables of other games (Arctic Thunder,
    // Ultimate Arctic Thunder: gone without an exit call after their device was made)
    if sixteen_bit_modes(crate::registry::under_wine(), std::env::var("WAL_DESKTOP_SIZE").is_ok(), std::env::var("WAL_DISPLAY_MODES_16BIT").ok().as_deref()) {
        hook_game("EnumDisplaySettingsA", enum_display_settings_a as *const () as usize, &ORIG_ENUM_A);
        hook_game("EnumDisplaySettingsW", enum_display_settings_w as *const () as usize, &ORIG_ENUM_W);
        log!("window: 16-bit copies of the display modes listed");
    }
}

/// The 16-bit copies of the display modes: native Windows, no desktop size, the profile's
/// `WAL_DISPLAY_MODES_16BIT=1`.
fn sixteen_bit_modes(wine: bool, desktop_size: bool, setting: Option<&str>) -> bool {
    !wine && !desktop_size && setting.is_some_and(|v| v.trim() == "1")
}

#[cfg(test)]
mod sixteen_bit_mode_tests {
    #[test]
    fn opt_in_on_native_windows_only() {
        assert!(super::sixteen_bit_modes(false, false, Some("1")));
        assert!(!super::sixteen_bit_modes(false, false, None));
        assert!(!super::sixteen_bit_modes(true, false, Some("1")));
        assert!(!super::sixteen_bit_modes(false, true, Some("1")));
    }
}

static ORIG_ENUM_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_ENUM_W: AtomicUsize = AtomicUsize::new(0);
/// The system's mode count (its last index + 1), counted at the first listing past it.
static REAL_MODES: AtomicU32 = AtomicU32::new(0);

/// Mode `index` of the list the game sees: the system's modes, then a 16-bit copy of each (Burning
/// Striker: "800x600x16 not supported" on native Windows). `(system index, as 16-bit)`.
fn listed_mode(index: u32, real: u32) -> (u32, bool) {
    if real == 0 || index < real { (index, false) } else { (index - real, true) }
}

#[cfg(test)]
mod listed_mode_tests {
    #[test]
    fn copies_after_the_real_modes() {
        assert_eq!(super::listed_mode(3, 10), (3, false));
        assert_eq!(super::listed_mode(10, 10), (0, true));
        assert_eq!(super::listed_mode(14, 10), (4, true));
        assert_eq!(super::listed_mode(5, 0), (5, false));
    }
}

/// `EnumDisplaySettings*` through `real` (the original: device, index, DEVMODE, its
/// `dmBitsPerPel` at `bpp_offset`) with the 16-bit copies.
unsafe fn enum_listed(index: u32, dm: *mut u8, bpp_offset: usize, real: &dyn Fn(u32) -> i32) -> i32 {
    // ENUM_CURRENT_SETTINGS, ENUM_REGISTRY_SETTINGS
    if index >= 0xFFFF_FFFE || dm.is_null() {
        return real(index);
    }
    let mut count = REAL_MODES.load(Ordering::Relaxed);
    if count == 0 {
        let r = real(index);
        if r != 0 {
            return r;
        }
        // past the system's list: its length
        count = (0..index).rev().find(|&i| real(i) != 0).map_or(0, |i| i + 1);
        REAL_MODES.store(count, Ordering::Relaxed);
    }
    let (at, sixteen) = listed_mode(index, count);
    let r = real(at);
    if r != 0 && sixteen {
        let bpp = unsafe { dm.add(bpp_offset) } as *mut u32;
        if unsafe { bpp.read_unaligned() } != 32 {
            // only the 32-bit modes copied: the others listed again as themselves (harmless)
            return r;
        }
        unsafe { bpp.write_unaligned(16) };
    }
    r
}

unsafe extern "system" fn enum_display_settings_a(device: *const u8, index: u32, dm: *mut u8) -> i32 {
    let orig: unsafe extern "system" fn(*const u8, u32, *mut u8) -> i32 = unsafe { std::mem::transmute(ORIG_ENUM_A.load(Ordering::Relaxed)) };
    // DEVMODEA: dmBitsPerPel after dmDeviceName (32) .. dmLogPixels: offset 104
    unsafe { enum_listed(index, dm, 104, &|i| orig(device, i, dm)) }
}

unsafe extern "system" fn enum_display_settings_w(device: *const u16, index: u32, dm: *mut u8) -> i32 {
    let orig: unsafe extern "system" fn(*const u16, u32, *mut u8) -> i32 = unsafe { std::mem::transmute(ORIG_ENUM_W.load(Ordering::Relaxed)) };
    // DEVMODEW: the device name is 64 bytes: offset 168
    unsafe { enum_listed(index, dm, 168, &|i| orig(device, i, dm)) }
}

/// `user32!name` of the game module and the DLLs of its directory (also those it loads later)
/// replaced by `f`, the original function in `orig`.
/// A real Windows desktop (not under Wine, where gamescope or the X server contain the game):
/// no "Not Responding" ghost window replacing the game's while it loads without reading its
/// messages (`DisableProcessWindowsGhosting`), and unless `WAL_FREE_CURSOR=0` the game's
/// `ClipCursor` and `SetCursorPos` (and its directory's DLLs') do nothing: the user's mouse is
/// neither trapped in nor moved by a game whose input is the launcher's.
fn native_desktop() {
    if crate::registry::under_wine() {
        return;
    }
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DisableProcessWindowsGhosting() };
    // the game in front for itself, as a cabinet's (and Wine's) always is: Battle Gear 4's sound
    // starts only when GetForegroundWindow is its window, else no sound banks, no attract mode
    hook_game("GetForegroundWindow", get_foreground_window as *const () as usize, &ORIG_FOREGROUND);
    // and bringing one of its windows to the front succeeds: Windows refuses it while another
    // process's window holds the foreground (Harikiri Professional Baseball exited at boot)
    hook_game("SetForegroundWindow", set_foreground_window as *const () as usize, &ORIG_SET_FOREGROUND);
    // the screen-sized borderless window keeps its picture's client size for the game
    hook_game("GetClientRect", get_client_rect as *const () as usize, &ORIG_CLIENT_RECT);
    log!("window: the game's window is the foreground for the game");
    if std::env::var("WAL_FREE_CURSOR").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    // (their replacements never call the original functions)
    static UNUSED_CLIP: AtomicUsize = AtomicUsize::new(0);
    static UNUSED_POS: AtomicUsize = AtomicUsize::new(0);
    hook_game("ClipCursor", clip_cursor as *const () as usize, &UNUSED_CLIP);
    hook_game("SetCursorPos", set_cursor_pos as *const () as usize, &UNUSED_POS);
    log!("window: the game's cursor clipping and moves ignored (WAL_FREE_CURSOR=0 keeps them)");
}

static ORIG_FOREGROUND: AtomicUsize = AtomicUsize::new(0);
static ORIG_SET_FOREGROUND: AtomicUsize = AtomicUsize::new(0);
static ORIG_CLIENT_RECT: AtomicUsize = AtomicUsize::new(0);

/// `GetClientRect`: the window borderless mode made screen-sized answers its picture's size.
unsafe extern "system" fn get_client_rect(hwnd: HWND, rect: *mut windows_sys::Win32::Foundation::RECT) -> i32 {
    let ok = match ORIG_CLIENT_RECT.load(Ordering::Relaxed) {
        0 => unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd as _, rect) },
        f => unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(HWND, *mut windows_sys::Win32::Foundation::RECT) -> i32>(f)(hwnd, rect) },
    };
    // (and a window made screen-sized whose OpenGL picture is scaled: the size the game asked
    // for, Tetris The Grand Master 3 placed its 640x480 viewport from the client's height, at the
    // window's top, not scaled)
    let kept = crate::screenshot::covered_client(hwnd).or_else(|| {
        (crate::glscale::auto() && crate::glscale::has_context() && unsafe { GetParent(hwnd) }.is_null()).then(|| requested(hwnd)).flatten()
    });
    if ok != 0
        && !rect.is_null()
        && let Some((w, h)) = kept
    {
        unsafe { *rect = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 } };
    }
    ok
}

/// `GetForegroundWindow`: Windows' answer when it is one of the game's windows, else the game's
/// window (another program in front: the launcher's GUI, a frontend, the test's console).
unsafe extern "system" fn get_foreground_window() -> HWND {
    let real = match ORIG_FOREGROUND.load(Ordering::Relaxed) {
        0 => unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() },
        f => unsafe { std::mem::transmute::<usize, unsafe extern "system" fn() -> HWND>(f)() },
    };
    let mut pid = 0;
    if !real.is_null() {
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(real, &mut pid) };
    }
    if !real.is_null() && pid == unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessId() } {
        return real;
    }
    let game = crate::bezel::game_window();
    if game.is_null() { real } else { game }
}

/// `SetForegroundWindow`: Windows' answer, or success for a window of the game's own when
/// Windows refused it (the foreground lock: another program in front).
unsafe extern "system" fn set_foreground_window(hwnd: HWND) -> i32 {
    let ok = match ORIG_SET_FOREGROUND.load(Ordering::Relaxed) {
        0 => unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd as _) },
        f => unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(HWND) -> i32>(f)(hwnd) },
    };
    if ok != 0 || hwnd.is_null() {
        return ok;
    }
    let mut pid = 0;
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd as _, &mut pid) };
    if pid != unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessId() } {
        return ok;
    }
    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log!("window: SetForegroundWindow refused by Windows (another program in front): success for the game");
    }
    1
}

unsafe extern "system" fn clip_cursor(_rect: *const windows_sys::Win32::Foundation::RECT) -> i32 {
    1
}

unsafe extern "system" fn set_cursor_pos(_x: i32, _y: i32) -> i32 {
    1
}

fn hook_game(name: &'static str, f: usize, orig: &'static AtomicUsize) {
    crate::late_hooks::hook("user32.dll", name, f, orig);
}

fn hook_create() {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        hook_game("CreateWindowExA", create_window_a as *const () as usize, &ORIG_CREATE_WINDOW_A);
        hook_game("CreateWindowExW", create_window_w as *const () as usize, &ORIG_CREATE_WINDOW_W);
    });
}

/// The forced place and size (x, y, w, h) when `hwnd` is a top-level window, logging the
/// replaced geometry.
/// A top-level window put back at the forced size (`WAL_WINDOW_SIZE`) when it is not: for an
/// engine whose window functions the IAT hooks miss (Go Go Drummer Babe's packed hge.dll
/// resolves user32 itself: its 640x480 window in the corner on native Windows). True when moved.
pub fn keep_forced_size(hwnd: HWND) -> bool {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor};
    // an owned popup is top-level too, its owner GetParent's answer (Powerboat GT's window)
    if !is_root(hwnd, unsafe { GetAncestor(hwnd, GA_ROOT) }) {
        return false;
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { GetWindowRect(hwnd, &mut r) } == 0 {
        return false;
    }
    let now = (r.left, r.top, r.right - r.left, r.bottom - r.top);
    let Some(want) = forced_top_level(hwnd, now.0, now.1, now.2, now.3) else { return false };
    if !needs_move(now, want) {
        return false;
    }
    log!("window: {hwnd:?} at {},{} {}x{}: put back at {},{} {}x{}", now.0, now.1, now.2, now.3, want.0, want.1, want.2, want.3);
    unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), want.0, want.1, want.2, want.3, SWP_NOZORDER | SWP_NOACTIVATE) != 0 }
}

/// A size the game asked for, remembered as its picture's (`requested`): not the forced size
/// itself, which [`keep_forced_size`] passes at every OpenGL swap (Tetris The Grand Master 3's
/// 640x480 request replaced by the window's 1920x1081: its picture left unscaled in a corner).
fn asks_own_size(asked: (i32, i32), forced: (i32, i32)) -> bool {
    asked.0 > 0 && asked.1 > 0 && asked != forced
}

#[cfg(test)]
mod asks_own_size_tests {
    #[test]
    fn the_forced_size_is_no_request() {
        assert!(super::asks_own_size((640, 480), (1920, 1081)));
        assert!(!super::asks_own_size((1920, 1081), (1920, 1081)));
        assert!(!super::asks_own_size((0, 0), (1920, 1081)));
        assert!(!super::asks_own_size((-8719114, -1765417), (1920, 1081)));
    }
}

fn is_root(hwnd: HWND, root: HWND) -> bool {
    !hwnd.is_null() && hwnd == root
}

fn needs_move(now: (i32, i32, i32, i32), want: (i32, i32, i32, i32)) -> bool {
    now != want && now.2 > 0 && now.3 > 0
}

#[cfg(test)]
mod keep_size_tests {
    #[test]
    fn moved_only_when_different() {
        assert!(super::needs_move((0, 0, 640, 480), (240, 0, 1440, 1080)));
        assert!(!super::needs_move((240, 0, 1440, 1080), (240, 0, 1440, 1080)));
        assert!(!super::needs_move((0, 0, 0, 0), (240, 0, 1440, 1080))); // collapsed on purpose
    }

    #[test]
    fn only_root_windows_put_back() {
        let (a, b) = (0x10 as super::HWND, 0x20 as super::HWND);
        assert!(super::is_root(a, a)); // top-level, owned or not
        assert!(!super::is_root(a, b)); // a child
        assert!(!super::is_root(std::ptr::null_mut(), std::ptr::null_mut()));
    }
}

pub(crate) fn forced(hwnd: HWND, x: i32, y: i32, cx: i32, cy: i32) -> Option<(i32, i32, i32, i32)> {
    if !own_window(hwnd) {
        return None;
    }
    let parent = unsafe { GetParent(hwnd) };
    // native Windows: a child sized to fill its enlarged parent's original client area fills
    // the parent's client area (as at its creation, `created`)
    if !parent.is_null() && !crate::registry::under_wine() && (x, y) == (0, 0) {
        let mut client = unsafe { std::mem::zeroed::<windows_sys::Win32::Foundation::RECT>() };
        if let Some((rw, rh)) = requested(parent)
            && (cx, cy) == (rw as i32, rh as i32)
            && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(parent as _, &mut client) } != 0
            && (client.right, client.bottom) != (cx, cy)
        {
            return Some((0, 0, client.right, client.bottom));
        }
    }
    if !parent.is_null() {
        return None;
    }
    forced_top_level(hwnd, x, y, cx, cy)
}

/// Whether `hwnd` is a window of this process. Twisted's and Need for Speed Carbon's frontends
/// (AMPlayer) call `SetWindowPos(0x8c, 0, 0, 100, 100)` from a window procedure: no window of
/// theirs (Windows still takes a 16-bit handle as the window of that index, any process's).
/// Neither forced to the screen nor waited for (`foreign_async`): on Windows the frontend's call
/// waited on that window's owner for good (frontend hidden, no plug-in loaded, about one start in
/// two).
fn own_window(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd as _, &mut pid) };
    pid != 0 && pid == unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessId() }
}

/// `forced` for a window known to be top-level (owned popups included).
fn forced_top_level(hwnd: HWND, x: i32, y: i32, cx: i32, cy: i32) -> Option<(i32, i32, i32, i32)> {
    let (w, h) = (WIDTH.load(Ordering::Relaxed) as i32, HEIGHT.load(Ordering::Relaxed) as i32);
    if w == 0 || h == 0 {
        return None; // no WAL_WINDOW_SIZE
    }
    if cx == 0 && cy == 0 {
        // collapsed on purpose (Time Crisis 5 entering its operator menu): left so. A window
        // not shown yet is sized: Mach Storm sizes its new window from the work area less the
        // screen, 0x0 on the Batocera box (Wine's work area 18 pixels taller than the screen)
        if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd) } != 0 {
            log!("window: {hwnd:?} collapsed to 0x0 at {x},{y}: left so");
            return None;
        }
    }
    let (l, t) = (LEFT.load(Ordering::Relaxed), TOP.load(Ordering::Relaxed));
    if asks_own_size((cx, cy), (w, h)) {
        remember(hwnd, cx, cy);
    }
    if (x, y, cx, cy) != (l, t, w, h) {
        log!("window: {hwnd:?} {cx}x{cy} at {x},{y} -> {w}x{h} at {l},{t}");
    }
    Some((l, t, w, h))
}

/// Whether the top-level window `hwnd` has the forced size (`WAL_WINDOW_SIZE`, or the
/// picture's rectangle it was retargeted to).
fn has_forced_size(hwnd: HWND) -> bool {
    let (w, h) = (WIDTH.load(Ordering::Relaxed) as i32, HEIGHT.load(Ordering::Relaxed) as i32);
    let mut r = unsafe { std::mem::zeroed::<windows_sys::Win32::Foundation::RECT>() };
    w > 0 && h > 0 && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd as _, &mut r) } != 0 && (r.right - r.left, r.bottom - r.top) == (w, h)
}

/// Native Windows: another process's window (a game's stray 16-bit handle, see `own_window`)
/// moved without waiting for it: a suspended or hung program's window never answers.
fn foreign_async(hwnd: HWND) -> u32 {
    const SWP_ASYNCWINDOWPOS: u32 = 0x4000;
    if crate::registry::under_wine() || hwnd.is_null() || own_window(hwnd) {
        return 0;
    }
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        let mut pid = 0u32;
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd as _, &mut pid) };
        let mut class = [0u16; 128];
        let n = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW(hwnd as _, class.as_mut_ptr(), 128) };
        log!("window: the game moves {hwnd:?}, not its window (process {pid}, class {}): without waiting", String::from_utf16_lossy(&class[..n.max(0) as usize]));
    }
    SWP_ASYNCWINDOWPOS
}

unsafe extern "system" fn set_window_pos(hwnd: HWND, after: HWND, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32 {
    let orig: unsafe extern "system" fn(HWND, HWND, i32, i32, i32, i32, u32) -> i32 =
        unsafe { std::mem::transmute(ORIG_SET_WINDOW_POS.load(Ordering::Relaxed)) };
    let flags = flags | foreign_async(hwnd);
    if flags & SWP_NOSIZE == 0 {
        if let Some((l, t, w, h)) = forced(hwnd, x, y, cx, cy) {
            return unsafe { orig(hwnd, after, l, t, w, h, flags & !SWP_NOMOVE) };
        }
    } else if flags & SWP_NOMOVE == 0 && unsafe { GetParent(hwnd) }.is_null() && own_window(hwnd) && has_forced_size(hwnd) {
        // a move alone of a window at the forced size: kept in place (Magician's Dead's Unreal
        // Engine centred its window, the size it set, in the work area: the screen-sized window at
        // 280,132; the game's other windows, its dialogs, move freely)
        let (l, t) = (LEFT.load(Ordering::Relaxed), TOP.load(Ordering::Relaxed));
        if (x, y) != (l, t) {
            static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, Ordering::Relaxed) {
                log!("window: {hwnd:?} moved to {x},{y}: kept at {l},{t}");
            }
        }
        return unsafe { orig(hwnd, after, l, t, cx, cy, flags) };
    }
    unsafe { orig(hwnd, after, x, y, cx, cy, flags) }
}

unsafe extern "system" fn move_window(hwnd: HWND, x: i32, y: i32, cx: i32, cy: i32, repaint: i32) -> i32 {
    let orig: unsafe extern "system" fn(HWND, i32, i32, i32, i32, i32) -> i32 =
        unsafe { std::mem::transmute(ORIG_MOVE_WINDOW.load(Ordering::Relaxed)) };
    match forced(hwnd, x, y, cx, cy) {
        Some((l, t, w, h)) => unsafe { orig(hwnd, l, t, w, h, repaint) },
        None => unsafe { orig(hwnd, x, y, cx, cy, repaint) },
    }
}

const SW_SHOWMINIMIZED: i32 = 2;
const SW_MINIMIZE: i32 = 6;
const SW_SHOWMINNOACTIVE: i32 = 7;
const SW_FORCEMINIMIZE: i32 = 11;

/// d7vk's `ddraw.dll` when loaded (statically imported by the game): a native DLL, not Wine's
/// builtin one (whose DOS stub says "Wine builtin DLL"; its window work is wined3d's).
fn d7vk() -> Option<usize> {
    // native Windows: never d7vk (Windows' own ddraw.dll has no Wine marker either)
    if !crate::registry::under_wine() {
        return None;
    }
    let base = unsafe { GetModuleHandleW(windows_sys::w!("ddraw.dll")) } as usize;
    if base == 0 {
        return None;
    }
    let stub = unsafe { std::slice::from_raw_parts((base + 0x40) as *const u8, 16) };
    (stub != b"Wine builtin DLL").then_some(base)
}

/// `WAL_NO_MODE_CHANGE` / `WAL_WINDOW_SIZE` in effect (for the renderer modules hooked later).
static NO_MODE: AtomicBool = AtomicBool::new(false);
static SIZED: AtomicBool = AtomicBool::new(false);
static WINED3D_HOOKED: AtomicBool = AtomicBool::new(false);
static ORIG_LOAD_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_LOAD_W: AtomicUsize = AtomicUsize::new(0);

/// A Direct3D module's window work made the game's: its minimizes dropped, its mode changes not
/// done and its window sizing forced (with the options).
fn hook_renderer(base: usize) {
    hook_show_window(base);
    if NO_MODE.load(Ordering::Relaxed) {
        for (name, f) in [
            ("ChangeDisplaySettingsA", change_display_settings as *const () as usize),
            ("ChangeDisplaySettingsW", change_display_settings as *const () as usize),
            ("ChangeDisplaySettingsExA", change_display_settings_ex as *const () as usize),
            ("ChangeDisplaySettingsExW", change_display_settings_ex as *const () as usize),
        ] {
            unsafe { iat::hook_module(base, "user32.dll", name, f) };
        }
    }
    if SIZED.load(Ordering::Relaxed) {
        for (name, f, orig) in [
            ("SetWindowPos", set_window_pos as *const () as usize, &ORIG_SET_WINDOW_POS),
            ("MoveWindow", move_window as *const () as usize, &ORIG_MOVE_WINDOW),
        ] {
            if let Some(o) = unsafe { iat::hook_module(base, "user32.dll", name, f) }.filter(|&o| o != f) {
                let _ = orig.compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed);
            }
        }
    }
}

/// d7vk's window work, and that of the wined3d it loads later (Wine's ddraw, which d7vk hands
/// what it does not implement: the cooperative level, the display mode; wined3d minimized the
/// full screen window when it lost the focus).
fn d7vk_hooks(base: usize) {
    hook_renderer(base);
    for (name, f, orig) in [
        ("LoadLibraryA", d7vk_load_a as *const () as usize, &ORIG_LOAD_A),
        ("LoadLibraryW", d7vk_load_w as *const () as usize, &ORIG_LOAD_W),
    ] {
        if let Some(o) = unsafe { iat::hook_module(base, "kernel32.dll", name, f) }.filter(|&o| o != f) {
            orig.store(o, Ordering::Relaxed);
        }
    }
    log!("window: d7vk's window work hooked");
    wined3d_loaded();
}

fn wined3d_loaded() {
    let base = unsafe { GetModuleHandleW(windows_sys::w!("wined3d.dll")) } as usize;
    if base != 0 && !WINED3D_HOOKED.swap(true, Ordering::Relaxed) {
        hook_renderer(base);
        log!("window: wined3d's window work hooked (loaded by d7vk)");
    }
}

unsafe extern "system" fn d7vk_load_a(name: *const u8) -> *mut c_void {
    let orig: unsafe extern "system" fn(*const u8) -> *mut c_void = unsafe { std::mem::transmute(ORIG_LOAD_A.load(Ordering::Relaxed)) };
    let module = unsafe { orig(name) };
    wined3d_loaded();
    module
}

unsafe extern "system" fn d7vk_load_w(name: *const u16) -> *mut c_void {
    let orig: unsafe extern "system" fn(*const u16) -> *mut c_void = unsafe { std::mem::transmute(ORIG_LOAD_W.load(Ordering::Relaxed)) };
    let module = unsafe { orig(name) };
    wined3d_loaded();
    module
}

fn hook_show_window(base: usize) {
    if let Some(o) = unsafe { iat::hook_module(base, "user32.dll", "ShowWindow", show_window as *const () as usize) }.filter(|&o| o != show_window as *const () as usize) {
        ORIG_SHOW_WINDOW.store(o, Ordering::Relaxed);
    }
}

/// Hooks `ShowWindow` in the Direct3D modules already loaded (statically imported by the game).
fn keep_unminimized() {
    let modules = [windows_sys::w!("d3d9.dll"), windows_sys::w!("wined3d.dll")].map(|dll| unsafe { GetModuleHandleW(dll) } as usize);
    for base in modules.into_iter().filter(|&b| b != 0) {
        hook_show_window(base);
    }
}

unsafe extern "system" fn show_window(hwnd: HWND, cmd: i32) -> i32 {
    if matches!(cmd, SW_SHOWMINIMIZED | SW_MINIMIZE | SW_SHOWMINNOACTIVE | SW_FORCEMINIMIZE) {
        log!("window: Direct3D minimize of {hwnd:?} ignored (focus lost)");
        return 1;
    }
    let orig: unsafe extern "system" fn(HWND, i32) -> i32 = unsafe { std::mem::transmute(ORIG_SHOW_WINDOW.load(Ordering::Relaxed)) };
    unsafe { orig(hwnd, cmd) }
}

const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_MAXIMIZE: u32 = 0x0100_0000;
const WS_MINIMIZE: u32 = 0x2000_0000;
/// Caption, frame, system menu, minimize/maximize boxes.
const WS_DECORATIONS: u32 = 0x00C0_0000 | 0x0004_0000 | 0x0008_0000 | 0x0002_0000 | 0x0001_0000;
/// Extended styles adding a border.
const WS_EX_DECORATIONS: u32 = 0x0000_0001 | 0x0000_0100 | 0x0000_0200 | 0x0002_0000;

/// A window created with this parent is top-level: none, or the desktop window (Need for
/// Speed GT's frontend creates its window as a child of `GetDesktopWindow()`).
fn top_level(parent: HWND) -> bool {
    parent.is_null() || parent == unsafe { GetDesktopWindow() }
}

/// Style and geometry of a window being created: popup style (`WAL_WINDOW_POPUP`) and forced
/// size at 0,0 (`WAL_WINDOW_SIZE`) for top-level windows ([`top_level`]) with a size.
pub(crate) fn created(ex: u32, style: u32, x: i32, y: i32, w: i32, h: i32, parent: HWND) -> (u32, u32, i32, i32, i32, i32) {
    // child windows, and hidden helper windows created without a size (CRI's
    // CriDSoundOutput, its DirectSound window: as a popup the game was silent)
    if !top_level(parent) || style & WS_CHILD != 0 {
        // native Windows: a child filling its enlarged parent's original client area grows with
        // it (Tetris The Grand Master 3 draws in a 640x480 child of its window: the corner)
        if style & WS_CHILD != 0 && !parent.is_null() && !crate::registry::under_wine() && (x, y) == (0, 0) {
            let mut client = unsafe { std::mem::zeroed::<windows_sys::Win32::Foundation::RECT>() };
            if let Some((rw, rh)) = requested(parent)
                && (w, h) == (rw as i32, rh as i32)
                && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(parent as _, &mut client) } != 0
                && (client.right, client.bottom) != (w, h)
            {
                log!("window: child {w}x{h} filling its parent -> {}x{}", client.right, client.bottom);
                return (ex, style, 0, 0, client.right, client.bottom);
            }
        }
        return (ex, style, x, y, w, h);
    }
    if w == 0 && h == 0 {
        // already a popup, sized later: its border removed, nothing else (Dariusburst Another
        // Chronicle's 0x0 WS_POPUP | WS_BORDER | WS_SYSMENU window, then set to the screen: a
        // white line around the picture on Batocera)
        if POPUP.load(Ordering::Relaxed) && style & WS_POPUP != 0 && (style & WS_DECORATIONS != 0 || ex & WS_EX_DECORATIONS != 0) {
            let (ex2, style2) = (ex & !WS_EX_DECORATIONS, style & !WS_DECORATIONS);
            log!("window: created style {style:#x} ex {ex:#x} 0x0 -> style {style2:#x} ex {ex2:#x}");
            return (ex2, style2, x, y, w, h);
        }
        return (ex, style, x, y, w, h);
    }
    let (mut ex2, mut style2, mut geometry) = (ex, style, (x, y, w, h));
    if POPUP.load(Ordering::Relaxed) {
        ex2 = ex & !WS_EX_DECORATIONS;
        style2 = (style & !WS_DECORATIONS) | WS_POPUP;
    }
    let (fw, fh) = (WIDTH.load(Ordering::Relaxed) as i32, HEIGHT.load(Ordering::Relaxed) as i32);
    if fw > 0 && (w != 0 || h != 0) {
        geometry = (LEFT.load(Ordering::Relaxed), TOP.load(Ordering::Relaxed), fw, fh);
    }
    if (ex2, style2, geometry) != (ex, style, (x, y, w, h)) {
        log!("window: created style {style:#x} ex {ex:#x} {w}x{h} at {x},{y} -> style {style2:#x} ex {ex2:#x} {}x{} at {},{}", geometry.2, geometry.3, geometry.0, geometry.1);
    }
    (ex2, style2, geometry.0, geometry.1, geometry.2, geometry.3)
}

/// `SetMenu` on a top-level popup: its menu bar stays removed.
unsafe extern "system" fn set_menu(hwnd: HWND, menu: P) -> i32 {
    let orig: unsafe extern "system" fn(HWND, P) -> i32 = unsafe { std::mem::transmute(ORIG_SET_MENU.load(Ordering::Relaxed)) };
    if !menu.is_null() && unsafe { GetParent(hwnd) }.is_null() {
        return 1;
    }
    unsafe { orig(hwnd, menu) }
}

const GWL_STYLE: i32 = -16;
const GWL_EXSTYLE: i32 = -20;

/// A style or extended style set on a top-level popup, its decorations removed (the windows
/// [`created`] left as they were stay so).
fn kept_popup(hwnd: HWND, index: i32, value: isize) -> isize {
    if !matches!(index, GWL_STYLE | GWL_EXSTYLE) || !unsafe { GetParent(hwnd) }.is_null() {
        return value;
    }
    // a popup, or a window the game makes one (Pengo! Online's framed window set to WS_POPUP |
    // WS_BORDER: a white line on Batocera)
    let made_popup = index == GWL_STYLE && value as u32 & WS_POPUP != 0;
    if unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32 & WS_POPUP == 0 && !made_popup {
        return value;
    }
    let v = value as u32;
    let kept = if index == GWL_STYLE {
        if v & WS_CHILD != 0 {
            return value;
        }
        // a shown window stays shown (Hog Wild's style 8: no longer visible to Wine, the strips
        // of a bezel never found it)
        let current = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
        (v & !WS_DECORATIONS) | WS_POPUP | (current & WS_VISIBLE)
    } else {
        v & !WS_EX_DECORATIONS
    };
    if kept != v {
        log!("window: {hwnd:?} {} {v:#x} -> {kept:#x}", if index == GWL_STYLE { "style" } else { "ex style" });
    }
    kept as i32 as isize
}

unsafe extern "system" fn set_window_long<const I: usize>(hwnd: HWND, index: i32, value: i32) -> i32 {
    let orig: unsafe extern "system" fn(HWND, i32, i32) -> i32 = unsafe { std::mem::transmute(ORIG_SET_WINDOW_LONG[I].load(Ordering::Relaxed)) };
    unsafe { orig(hwnd, index, kept_popup(hwnd, index, value as isize) as i32) }
}

unsafe extern "system" fn set_window_long_ptr<const I: usize>(hwnd: HWND, index: i32, value: isize) -> isize {
    let orig: unsafe extern "system" fn(HWND, i32, isize) -> isize = unsafe { std::mem::transmute(ORIG_SET_WINDOW_LONG[I].load(Ordering::Relaxed)) };
    unsafe { orig(hwnd, index, kept_popup(hwnd, index, value)) }
}

/// A new top-level popup's menu bar (its class's or the one passed) removed.
fn drop_menu(hwnd: HWND, parent: HWND) -> HWND {
    if POPUP.load(Ordering::Relaxed) && !hwnd.is_null() && top_level(parent) && !unsafe { GetMenu(hwnd) }.is_null() {
        unsafe { SetMenu(hwnd, std::ptr::null_mut()) };
        log!("window: {hwnd:?} menu bar removed");
    }
    hwnd
}

fn remember(hwnd: HWND, w: i32, h: i32) {
    // (the Sinden frame's and the borderless devices' back buffer of the window's size)
    if hwnd.is_null() || (crate::border::config().is_none() && !crate::screenshot::borderless() && !crate::glscale::auto()) {
        return;
    }
    let (w, h) = screen_is_desktop((w, h), crate::desktop::screen_size(), crate::desktop::size());
    let mut requested = REQUESTED.lock().unwrap();
    requested.retain(|r| r.0 != hwnd as usize);
    requested.push((hwnd as usize, w, h));
}

/// A window asking for the whole real screen with a game desktop of another size
/// (`WAL_DESKTOP_SIZE`): the whole desktop is what it asks for. Cut The Rope's OpenTK maximized
/// its full screen window to the 1920x1080 monitor and drew its 1080x1920 picture in that much
/// (its bottom cut off, in a portrait window).
fn screen_is_desktop(asked: (i32, i32), screen: (i32, i32), desktop: Option<(i32, i32)>) -> (i32, i32) {
    match desktop {
        Some(d) if asked == screen && d != screen => d,
        _ => asked,
    }
}

#[cfg(test)]
mod screen_is_desktop_tests {
    #[test]
    fn a_screen_sized_window_is_the_desktop() {
        let screen = (1920, 1080);
        assert_eq!(super::screen_is_desktop((1920, 1080), screen, Some((1080, 1920))), (1080, 1920));
        assert_eq!(super::screen_is_desktop((800, 480), screen, Some((1080, 1920))), (800, 480));
        assert_eq!(super::screen_is_desktop((1920, 1080), screen, None), (1920, 1080));
    }
}

/// The size the top-level window `hwnd` asked for (Sinden frame, `WAL_D3D_BORDERLESS`: its real
/// one is the screen's).
/// The profile's `WAL_WINDOW_SIZE` (`WxH`) first: the size the game draws at (Gundam Spirits of
/// Zeon asks for a screen-sized window, its 640x480 picture then in a corner of the back buffer).
/// The last display mode the game asked for (not done), `w << 16 | h`.
static REFUSED_MODE: AtomicU32 = AtomicU32::new(0);

/// [`requested`], or on native Windows the display mode the game asked for when its window was
/// not resized by the payload (Frenzy Express: a screen-sized window after a 640x480 mode change,
/// its OpenGL picture in the corner).
pub fn requested_or_mode(hwnd: HWND) -> Option<(u32, u32)> {
    requested(hwnd).or_else(|| mode_fallback(REFUSED_MODE.load(Ordering::Relaxed), crate::registry::under_wine()))
}

fn mode_fallback(mode: u32, wine: bool) -> Option<(u32, u32)> {
    (!wine && mode != 0).then_some((mode >> 16, mode & 0xFFFF))
}

#[cfg(test)]
mod mode_fallback_tests {
    #[test]
    fn native_windows_only() {
        assert_eq!(super::mode_fallback(640 << 16 | 480, false), Some((640, 480)));
        assert_eq!(super::mode_fallback(640 << 16 | 480, true), None);
        assert_eq!(super::mode_fallback(0, false), None);
    }
}

pub fn requested(hwnd: HWND) -> Option<(u32, u32)> {
    let profile = std::env::var("WAL_WINDOW_SIZE").ok().and_then(|v| {
        let (w, h) = v.trim().split_once('x')?;
        Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?))
    });
    if profile.is_some_and(|(w, h)| w > 0 && h > 0) {
        return profile;
    }
    let requested = REQUESTED.lock().unwrap();
    requested.iter().find(|r| r.0 == hwnd as usize).map(|r| (r.1 as u32, r.2 as u32))
}

/// The client size the first top-level window forced to another size asked for (the game's
/// picture: Mario Party's satellite, in the split screen, takes its touches' points as its
/// 1280x720 pixels in its 960x540 windows).
static ASKED_FIRST: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();

pub fn asked_first() -> Option<(u32, u32)> {
    ASKED_FIRST.get().copied()
}

/// A new top-level window forced to another size: the client size it asked for remembered
/// (its frame of the style it asked for taken off: KOF Maximum Impact's 656x519 captioned
/// window draws 640x480, scaled as 656x519 its picture was shifted, the top of the buffer shown).
pub(crate) fn remember_created(hwnd: HWND, parent: HWND, style: u32, w: i32, h: i32, forced: (i32, i32)) {
    if top_level(parent) && style & WS_CHILD == 0 && w > 0 && h > 0 && (w, h) != forced {
        let mut frame = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let (cw, ch) = if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AdjustWindowRectEx(&mut frame, style, 0, 0) } != 0 {
            (w - (frame.right - frame.left), h - (frame.bottom - frame.top))
        } else {
            (w, h)
        };
        if cw > 0 && ch > 0 {
            let _ = ASKED_FIRST.set((cw as u32, ch as u32));
            remember(hwnd, cw, ch);
        }
    }
}

fn created_window(hwnd: HWND, parent: HWND, style: u32, w: i32, h: i32, forced: (i32, i32)) -> HWND {
    // owned windows too (Mario Party's satellite: its second window, "SubDisplay", owned by the
    // first, its empty picture a white rectangle over the launcher's window; the center's, its
    // picture read from its back buffer, [`crate::subwindow_d3d11`])
    if !hwnd.is_null() && style & WS_CHILD == 0 && crate::split_capture::active() {
        keep_off_screen(hwnd);
    }
    remember_created(hwnd, parent, style, w, h, forced);
    drop_menu(hwnd, parent)
}

/// Split screen composed by the launcher: the window procedures replaced by [`off_screen_proc`]
/// (window, the game's procedure).
static OFF_SCREEN: std::sync::Mutex<Vec<(usize, isize)>> = std::sync::Mutex::new(Vec::new());

/// A game window kept hidden and off the screen whoever moves, sizes or shows it (Mario Kart
/// Arcade GP DX's windows were put back over the whole screen, not by the game's own calls:
/// a black full screen window over the launcher's).
fn keep_off_screen(hwnd: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWLP_WNDPROC, SetWindowLongPtrW, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos};
    let old = unsafe { SetWindowLongPtrW(hwnd as _, GWLP_WNDPROC, off_screen_proc as *const () as usize as _) } as isize;
    if old == 0 {
        return;
    }
    OFF_SCREEN.lock().unwrap().push((hwnd as usize, old));
    let (l, t, w, h) = (LEFT.load(Ordering::Relaxed), TOP.load(Ordering::Relaxed), WIDTH.load(Ordering::Relaxed) as i32, HEIGHT.load(Ordering::Relaxed) as i32);
    unsafe { SetWindowPos(hwnd as _, std::ptr::null_mut(), l, t, w, h, SWP_HIDEWINDOW | SWP_NOACTIVATE | SWP_NOZORDER) };
    log!("window: {hwnd:?} kept hidden off the screen (split screen)");
    watch_off_screen();
}

/// The windows kept off the screen hidden again whenever shown (Mario Party: maximized, `WS_VISIBLE |
/// WS_MAXIMIZE` past its window procedure, Wine then mapped it over the whole monitor, black over
/// the launcher's window).
fn watch_off_screen() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindow, IsWindowVisible, SW_HIDE, ShowWindowAsync};
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            let mut times = 0;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(250));
                let windows: Vec<usize> = OFF_SCREEN.lock().unwrap().iter().map(|(w, _)| *w).collect();
                for w in windows {
                    if unsafe { IsWindow(w as _) } != 0 && unsafe { IsWindowVisible(w as _) } != 0 {
                        if times < 8 {
                            times += 1;
                            log!("window: {:#x} shown, hidden again (split screen)", w);
                        }
                        unsafe { ShowWindowAsync(w as _, SW_HIDE) };
                    }
                }
            }
        });
    });
}

unsafe extern "system" fn off_screen_proc(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CallWindowProcW, DefWindowProcW, SWP_SHOWWINDOW, WINDOWPOS};
    const WM_WINDOWPOSCHANGING: u32 = 0x0046;
    const WM_STYLECHANGING: u32 = 0x007C;
    // never shown nor maximized by its style (Mario Party: WS_VISIBLE | WS_MAXIMIZE set, Wine then
    // mapped the window over the whole monitor, black over the launcher's)
    if msg == WM_STYLECHANGING && wparam as i32 == GWL_STYLE && lparam != 0 {
        let s = unsafe { &mut *(lparam as *mut windows_sys::Win32::UI::WindowsAndMessaging::STYLESTRUCT) };
        if s.styleNew & (WS_VISIBLE | WS_MAXIMIZE | WS_MINIMIZE) != 0 {
            s.styleNew &= !(WS_VISIBLE | WS_MAXIMIZE | WS_MINIMIZE);
            log!("window: {hwnd:?} kept hidden (style {:#x})", s.styleNew);
        }
    }
    if msg == WM_WINDOWPOSCHANGING && lparam != 0 {
        let pos = unsafe { &mut *(lparam as *mut WINDOWPOS) };
        pos.x = LEFT.load(Ordering::Relaxed);
        pos.y = TOP.load(Ordering::Relaxed);
        pos.cx = WIDTH.load(Ordering::Relaxed) as i32;
        pos.cy = HEIGHT.load(Ordering::Relaxed) as i32;
        pos.flags &= !(SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
    }
    let orig = OFF_SCREEN.lock().unwrap().iter().find(|(w, _)| *w == hwnd as usize).map(|(_, p)| *p);
    match orig {
        Some(p) => unsafe { CallWindowProcW(std::mem::transmute::<isize, windows_sys::Win32::UI::WindowsAndMessaging::WNDPROC>(p), hwnd as _, msg, wparam, lparam) },
        None => unsafe { DefWindowProcW(hwnd as _, msg, wparam, lparam) },
    }
}

type CreateWindow<T> = unsafe extern "system" fn(u32, *const T, *const T, u32, i32, i32, i32, i32, HWND, P, P, P) -> HWND;
type P = *mut c_void;

unsafe extern "system" fn create_window_a(
    ex: u32, class: *const u8, title: *const u8, style: u32, x: i32, y: i32, w: i32, h: i32, parent: HWND, menu: P, inst: P, param: P,
) -> HWND {
    let orig: CreateWindow<u8> = unsafe { std::mem::transmute(ORIG_CREATE_WINDOW_A.load(Ordering::Relaxed)) };
    let (ex2, style2, x2, y2, w2, h2) = created(ex, style, x, y, w, h, parent);
    let name = if class as usize >> 16 != 0 { Some(unsafe { std::ffi::CStr::from_ptr(class.cast()) }.to_string_lossy().into_owned()) } else { atom_class_name(class as usize) };
    let (ex2, style2, x2, y2, w2, h2) = if name.is_some_and(|n| unity_placeholder(&n, w, h)) { (ex, style, x, y, w, h) } else { (ex2, style2, x2, y2, w2, h2) };
    let hwnd = unsafe { orig(ex2, class, title, style2, x2, y2, w2, h2, parent, menu, inst, param) };
    created_window(hwnd, parent, style, w, h, (w2, h2))
}

unsafe extern "system" fn create_window_w(
    ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: HWND, menu: P, inst: P, param: P,
) -> HWND {
    let orig: CreateWindow<u16> = unsafe { std::mem::transmute(ORIG_CREATE_WINDOW_W.load(Ordering::Relaxed)) };
    let (ex2, style2, x2, y2, w2, h2) = created(ex, style, x, y, w, h, parent);
    let name = if class as usize >> 16 != 0 { Some(String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(class, (0..).take_while(|&i| *class.add(i) != 0).count()) })) } else { atom_class_name(class as usize) };
    let (ex2, style2, x2, y2, w2, h2) = if name.is_some_and(|n| unity_placeholder(&n, w, h)) { (ex, style, x, y, w, h) } else { (ex2, style2, x2, y2, w2, h2) };
    let hwnd = unsafe { orig(ex2, class, title, style2, x2, y2, w2, h2, parent, menu, inst, param) };
    created_window(hwnd, parent, style, w, h, (w2, h2))
}

/// Unity's first window (`UnityWndClass`, 320x240) in a player without `UnityPlayer.dll`
/// (Unity 5.3 and older, the game's executable): left as created, its size and its style (made
/// a popup, Skylanders still crashed at its 320x240 `WM_SIZE` on native Windows), until Unity
/// sizes it (its `SetWindowPos`, sized then). Its window procedure handles a `WM_SIZE` of another size before
/// its screen manager exists: Crossy Road and Skylanders Cloud Patrol crashed (reading 0x1850 /
/// 0x1520) at their screen-sized window.
fn unity_placeholder(class: &str, w: i32, h: i32) -> bool {
    let monolithic = || unsafe { GetModuleHandleW(windows_sys::w!("UnityPlayer.dll")) }.is_null();
    let keep = placeholder_window(class, w, h) && monolithic();
    if keep {
        log!("window: Unity's first {w}x{h} window left as created");
    }
    keep
}

/// A window class's name from its atom (`RegisterClass`'s answer, passed to `CreateWindowEx`
/// in place of the name: Unity 5's player). Class atoms share the user atom table that
/// `GetClipboardFormatNameW` reads.
pub(crate) fn atom_class_name(atom: usize) -> Option<String> {
    use windows_sys::Win32::System::DataExchange::GetClipboardFormatNameW;
    if atom == 0 || atom >> 16 != 0 {
        return None;
    }
    let mut buf = [0u16; 256];
    let n = unsafe { GetClipboardFormatNameW(atom as u32, buf.as_mut_ptr(), buf.len() as i32) };
    (n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
}

/// Tests: a window class registered, its atom.
#[cfg(test)]
pub(crate) fn register_test_class(name: &str) -> u16 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{DefWindowProcW, RegisterClassW, WNDCLASSW};
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let class = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(DefWindowProcW),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: unsafe { GetModuleHandleW(std::ptr::null()) },
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: wide.as_ptr(),
    };
    unsafe { RegisterClassW(&class) }
}

/// Unity's first window in a monolithic player (no logging): [`unity_placeholder`]'s test.
pub(crate) fn unity_first_window(class: &str, w: i32, h: i32) -> bool {
    placeholder_window(class, w, h) && unsafe { GetModuleHandleW(windows_sys::w!("UnityPlayer.dll")) }.is_null()
}

fn placeholder_window(class: &str, w: i32, h: i32) -> bool {
    class == "UnityWndClass" && (w, h) == (320, 240)
}

#[cfg(test)]
mod placeholder_tests {
    use super::placeholder_window;

    #[test]
    fn unity_first_window_only() {
        assert!(placeholder_window("UnityWndClass", 320, 240));
        assert!(!placeholder_window("UnityWndClass", 1920, 1080));
        assert!(!placeholder_window("OtherClass", 320, 240));
    }
}

/// Natively, the taskbar told `hwnd` is a full-screen window (`ITaskbarList2::MarkFullscreenWindow`):
/// Windows only puts it behind an active window covering the whole screen, not the picture's
/// window between the black strips. Once per window, off the game's thread (COM).
pub(crate) fn mark_fullscreen(hwnd: P) {
    type Guid = windows_sys::core::GUID;
    const CLSID_TASKBAR_LIST: Guid = Guid::from_u128(0x56fdf344_fd6d_11d0_958a_006097c9a090);
    const IID_ITASKBAR_LIST2: Guid = Guid::from_u128(0x602d4995_b13a_429b_a66e_1935e44f4317);
    static MARKED: AtomicUsize = AtomicUsize::new(0);
    if hwnd.is_null() || crate::registry::under_wine() || MARKED.swap(hwnd as usize, Ordering::Relaxed) == hwnd as usize {
        return;
    }
    let hwnd = hwnd as usize;
    std::thread::spawn(move || unsafe {
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
        let ole32 = LoadLibraryW(windows_sys::w!("ole32.dll"));
        let (Some(co_init), Some(co_create)) =
            (GetProcAddress(ole32, c"CoInitializeEx".as_ptr().cast()), GetProcAddress(ole32, c"CoCreateInstance".as_ptr().cast()))
        else {
            return;
        };
        let co_init: unsafe extern "system" fn(P, u32) -> i32 = std::mem::transmute(co_init);
        let co_create: unsafe extern "system" fn(*const Guid, P, u32, *const Guid, *mut P) -> i32 = std::mem::transmute(co_create);
        // apartment threaded, as the shell's object
        co_init(std::ptr::null_mut(), 2);
        let mut list: P = std::ptr::null_mut();
        // CLSCTX_INPROC_SERVER
        let hr = co_create(&CLSID_TASKBAR_LIST, std::ptr::null_mut(), 1, &IID_ITASKBAR_LIST2, &mut list);
        if hr < 0 || list.is_null() {
            log!("window: taskbar not reached ({:#x})", hr as u32);
            return;
        }
        let method = |i: usize| *(*(list as *const *const usize)).add(i);
        // ITaskbarList::HrInit, ITaskbarList2::MarkFullscreenWindow
        let init: unsafe extern "system" fn(P) -> i32 = std::mem::transmute(method(3));
        let mark: unsafe extern "system" fn(P, P, i32) -> i32 = std::mem::transmute(method(8));
        let hr = init(list);
        let hr = if hr < 0 { hr } else { mark(list, hwnd as P, 1) };
        if hr < 0 {
            log!("window: {hwnd:#x} not marked full screen for the taskbar ({:#x})", hr as u32);
        } else {
            log!("window: {hwnd:#x} marked full screen for the taskbar");
        }
        // kept: the mark lasts while the list lives
        std::thread::park();
    });
}

#[cfg(test)]
mod blank_cursor_tests {
    #[test]
    fn one_transparent_cursor_for_the_strips() {
        let a = super::blank_cursor();
        assert!(!a.is_null());
        assert_eq!(a, super::blank_cursor());
        // the game's LoadCursor answered with the same one
        assert_eq!(a, unsafe { super::load_cursor(std::ptr::null_mut(), 32512 as *const _) });
    }
}
