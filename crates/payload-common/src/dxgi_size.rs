//! DXGI swap chains on a game desktop other than the real screen (`WAL_DESKTOP_SIZE`): always
//! windowed, their back buffer stretched to the window when presented. A full screen swap chain
//! asks for the desktop's mode, which the real screen lacks: Luigi's Mansion Arcade's 1920x1080
//! one showed its picture unscaled on a 1600x1200 screen (cut on the right). One sized by its
//! window (width / height 0: `CreateSwapChain`, `ResizeBuffers`) gets the desktop's size: DXGI
//! measures the real window, not the game's desktop units.
//!
//! [`fixed_size`]: the back buffer kept at the size the game created its swap chain with, for a
//! game drawing at a fixed size whatever its window's (Mario Kart Arcade GP DX: 1360x768 render
//! targets and viewports). Its window procedure resized the buffers to the window's client size
//! (`ResizeBuffers(0, 0)`) when the focus changed (Alt+Tab, another window over it): the picture
//! drawn in the back buffer's corner, the rest white, smeared (its depth buffer no longer the
//! render target's size). Kept, the back buffer is stretched to the window when presented.
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use crate::log;
use windows_sys::Win32::System::LibraryLoader::{GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW, GetProcAddress};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
use windows_sys::core::GUID;

type P = *mut c_void;
type HRESULT = i32;

/// IID_IDXGIFactory1
const IID_FACTORY1: GUID = GUID::from_u128(0x770aae78_f26f_4dba_a829_253c83d1b387);

static CREATE_SWAP_CHAIN: AtomicUsize = AtomicUsize::new(0);
static CREATE_SWAP_CHAIN_HWND: AtomicUsize = AtomicUsize::new(0);
static RESIZE_BUFFERS: AtomicUsize = AtomicUsize::new(0);
static SET_FULLSCREEN_STATE: AtomicUsize = AtomicUsize::new(0);
static GET_FULLSCREEN_STATE: AtomicUsize = AtomicUsize::new(0);
/// The swap chains whose game asked for full screen (kept windowed by [`set_fullscreen_state`]).
static WANTS_FULLSCREEN: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

/// The factory hooked (by [`init`] or [`fixed_size`]).
static HOOKED: AtomicBool = AtomicBool::new(false);
/// [`fixed_size`]: on, and the swap chain's creation size (width << 32 | height).
static FIXED: AtomicBool = AtomicBool::new(false);
static FIXED_SIZE: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static OWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with the payload's own swap chain calls (`shader_d3d11`'s chain: created,
/// presented) passed straight to DXGI by every hook (`dxgi_size`, `border_d3d11`).
pub fn own<R>(f: impl FnOnce() -> R) -> R {
    let before = OWN.with(|o| o.replace(true));
    let result = f();
    OWN.with(|o| o.set(before));
    result
}

/// Whether the call comes from [`own`].
pub fn is_own() -> bool {
    OWN.with(|o| o.get())
}

pub fn init() {
    // a split screen instance on native Windows: its swap chains windowed (its window hidden
    // off the screen: native DXGI fails their full screen state, Mario Party Challenge World's
    // satellite stopped at "resresetDevice() fullscreen SetFullscreenState"; Wine accepts it)
    let split = native_split();
    if (desktop_override().is_some() || max_modes().is_some() || crate::screenshot::borderless() || frame_period().is_some() || trace() || split) && !HOOKED.swap(true, Ordering::AcqRel) {
        std::thread::spawn(hook_factory);
    } else if added_mode().is_some() {
        // the modes' list alone, the swap chains left as they are
        std::thread::spawn(|| {
            if let Some(factory) = new_factory() {
                hook_mode_list(factory);
                let release: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(*(*(factory as *const *const usize)).add(2)) };
                unsafe { release(factory) };
            }
        });
    }
}

/// `WAL_DXGI_ADD_MODE` (`<width>x<height>`): a display mode the outputs list to the game when
/// they lack it, at its rank by size, progressive at 60 Hz. Batman takes the first mode wider
/// than its 1360x768 met before the exact one (a screen without 1360x768: CRT Emudriver), made
/// its buffers that large (1600x900) and drew its picture in their top left corner.
fn added_mode() -> Option<(u32, u32)> {
    static MODE: std::sync::OnceLock<Option<(u32, u32)>> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let v = std::env::var("WAL_DXGI_ADD_MODE").ok()?;
        let (w, h) = v.trim().split_once(['x', 'X'])?;
        Some((w.trim().parse().ok()?, h.trim().parse().ok()?)).filter(|&(w, h)| w > 0 && h > 0)
    })
}

/// `modes` with `(w, h)` progressive at 60 Hz at its rank by size, when only other rates or
/// interlaced ones of it are there (a copy of the list's first mode, its format kept).
fn with_mode(modes: &[ModeDesc], (w, h): (u32, u32)) -> Vec<ModeDesc> {
    // DXGI_MODE_SCANLINE_ORDER_INTERLACED_UPPER / LOWER_FIELD_FIRST
    let interlaced = |m: &ModeDesc| m[5] == 2 || m[5] == 3;
    if modes.is_empty() || modes.iter().any(|m| m[0] == w && m[1] == h && !interlaced(m)) {
        return modes.to_vec();
    }
    let mut mode = modes[0];
    mode[0] = w;
    mode[1] = h;
    mode[2] = 60;
    mode[3] = 1;
    // progressive, no scaling named
    mode[5] = 1;
    mode[6] = 0;
    let at = modes.iter().position(|m| (m[0], m[1]) > (w, h)).unwrap_or(modes.len());
    let mut out = modes.to_vec();
    out.insert(at, mode);
    out
}

/// A split screen instance on native Windows: the outputs' gamma calls answered (their
/// `IDXGIOutput` vtable, through the first adapter's first output). Native DXGI refuses them to
/// a windowed swap chain's output (DXGI_ERROR_INVALID_CALL: Mario Party Challenge World's
/// satellite stopped at "applyGammaCurve() GetGammaControlCapabilities", ERR09), Wine answers
/// them; a gamma ramp would not reach the pictures the launcher shows either.
fn hook_gamma(factory: P) {
    let vt = |o: P, i: usize| unsafe { *(*(o as *const *const usize)).add(i) };
    let mut adapter: P = std::ptr::null_mut();
    let enum_adapters: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = unsafe { std::mem::transmute(vt(factory, 7)) };
    if unsafe { enum_adapters(factory, 0, &mut adapter) } < 0 || adapter.is_null() {
        log!("dxgi size: no adapter for the gamma calls");
        return;
    }
    let mut output: P = std::ptr::null_mut();
    let enum_outputs: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = unsafe { std::mem::transmute(vt(adapter, 7)) };
    if unsafe { enum_outputs(adapter, 0, &mut output) } >= 0 && !output.is_null() {
        // IDXGIOutput: GetGammaControlCapabilities 13, SetGammaControl 14, GetGammaControl 15
        hook_slot(output, 13, gamma_capabilities as *const () as usize, &UNUSED_GAMMA);
        hook_slot(output, 14, set_gamma as *const () as usize, &UNUSED_GAMMA);
        hook_slot(output, 15, get_gamma as *const () as usize, &UNUSED_GAMMA);
        log!("dxgi size: the outputs' gamma calls answered (split screen)");
        let release: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(vt(output, 2)) };
        unsafe { release(output) };
    }
    let release: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(vt(adapter, 2)) };
    unsafe { release(adapter) };
}

/// `WAL_DXGI_MAX_MODES`: the most display modes an output lists to the game.
fn max_modes() -> Option<usize> {
    static MAX: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *MAX.get_or_init(|| std::env::var("WAL_DXGI_MAX_MODES").ok().and_then(|v| v.trim().parse().ok()).filter(|&n| n > 0))
}

static MODE_LIST: AtomicUsize = AtomicUsize::new(0);

/// `IDXGIOutput::GetDisplayModeList` (one vtable for every output, through the first adapter's
/// first output) answering at most [`max_modes`] modes. Mario Party Challenge World copies its
/// output's modes into a table of 256 with no bound (0x62f5b8 in the satellite, 0x580b58 in the
/// center): a Windows 11 PC's monitor listing more (one per refresh rate) wrote past the table,
/// over its count, the satellite crashed at start (access violation at 0x62f5e3).
fn hook_mode_list(factory: P) {
    let vt = |o: P, i: usize| unsafe { *(*(o as *const *const usize)).add(i) };
    let mut adapter: P = std::ptr::null_mut();
    let enum_adapters: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = unsafe { std::mem::transmute(vt(factory, 7)) };
    if unsafe { enum_adapters(factory, 0, &mut adapter) } < 0 || adapter.is_null() {
        log!("dxgi size: no adapter for the display modes");
        return;
    }
    let mut output: P = std::ptr::null_mut();
    let enum_outputs: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = unsafe { std::mem::transmute(vt(adapter, 7)) };
    if unsafe { enum_outputs(adapter, 0, &mut output) } >= 0 && !output.is_null() {
        hook_slot(output, 8, mode_list as *const () as usize, &MODE_LIST);
        if let Some(max) = max_modes() {
            log!("dxgi size: display modes listed {max} at most");
        }
        if let Some((w, h)) = added_mode() {
            log!("dxgi size: {w}x{h} listed among the display modes");
        }
        let release: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(vt(output, 2)) };
        unsafe { release(output) };
    } else {
        log!("dxgi size: no output for the display modes");
    }
    let release: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(vt(adapter, 2)) };
    unsafe { release(adapter) };
}

/// `DXGI_MODE_DESC`: width, height, refresh rate (numerator, denominator), format, scanline
/// ordering, scaling.
type ModeDesc = [u32; 7];

/// At most `max` modes: over it, one per size (its refresh rate nearest 60 Hz), then the
/// largest sizes (DXGI lists them from the smallest).
fn capped_modes(modes: &[ModeDesc], max: usize) -> Vec<ModeDesc> {
    if modes.len() <= max {
        return modes.to_vec();
    }
    let distance = |m: &ModeDesc| if m[3] == 0 { f64::MAX } else { (m[2] as f64 / m[3] as f64 - 60.0).abs() };
    let mut kept: Vec<ModeDesc> = Vec::new();
    for m in modes {
        match kept.iter_mut().find(|k| k[0] == m[0] && k[1] == m[1]) {
            Some(k) if distance(m) < distance(k) => *k = *m,
            Some(_) => {}
            None => kept.push(*m),
        }
    }
    let skip = kept.len().saturating_sub(max);
    kept.split_off(skip)
}

unsafe extern "system" fn mode_list(output: P, format: u32, flags: u32, count: *mut u32, desc: *mut ModeDesc) -> HRESULT {
    let orig: unsafe extern "system" fn(P, u32, u32, *mut u32, *mut ModeDesc) -> HRESULT = unsafe { std::mem::transmute(MODE_LIST.load(Ordering::Relaxed)) };
    if count.is_null() {
        return unsafe { orig(output, format, flags, count, desc) };
    }
    // the whole list, then the part the game is given
    let mut n = 0u32;
    let hr = unsafe { orig(output, format, flags, &mut n, std::ptr::null_mut()) };
    if hr < 0 {
        return hr;
    }
    let mut all = vec![[0u32; 7]; n as usize];
    let hr = if n == 0 { hr } else { unsafe { orig(output, format, flags, &mut n, all.as_mut_ptr()) } };
    if hr < 0 {
        return hr;
    }
    all.truncate(n as usize);
    let mut modes = match max_modes() {
        Some(max) => capped_modes(&all, max),
        None => all.clone(),
    };
    if modes.len() < all.len() {
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            log!("dxgi size: {} display modes (format {format}) -> {} given to the game", all.len(), modes.len());
        }
    }
    if let Some(size) = added_mode() {
        let before = modes.len();
        modes = with_mode(&modes, size);
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            log!("dxgi size: {}x{} {} (format {format}, {before} modes)", size.0, size.1, if modes.len() > before { "added to the display modes" } else { "already among the display modes" });
        }
    }
    if desc.is_null() {
        unsafe { *count = modes.len() as u32 };
        return 0;
    }
    let room = unsafe { *count } as usize;
    let given = room.min(modes.len());
    unsafe {
        std::ptr::copy_nonoverlapping(modes.as_ptr(), desc, given);
        *count = given as u32;
    }
    // DXGI_ERROR_MORE_DATA
    if given < modes.len() { 0x887a0003u32 as i32 } else { 0 }
}

#[cfg(test)]
mod mode_cap_tests {
    use super::{capped_modes, with_mode};

    #[test]
    fn added_mode_at_its_rank() {
        let modes = vec![mode(1280, 720, 60), mode(1600, 900, 60), mode(1920, 1080, 60)];
        let added = with_mode(&modes, (1360, 768));
        assert_eq!(added.len(), 4);
        assert_eq!(added[1][..4], [1360, 768, 60, 1]);
        assert_eq!(added[1][5], 1);
        // present progressive: kept; interlaced only: added
        assert_eq!(with_mode(&added, (1360, 768)), added);
        let mut interlaced = mode(1360, 768, 60);
        interlaced[5] = 2;
        assert_eq!(with_mode(&[interlaced], (1360, 768)).len(), 2);
    }

    fn mode(w: u32, h: u32, hz: u32) -> [u32; 7] {
        [w, h, hz * 1000, 1000, 28, 0, 0]
    }

    #[test]
    fn short_lists_kept() {
        let modes = vec![mode(640, 480, 60), mode(640, 480, 144)];
        assert_eq!(capped_modes(&modes, 256), modes);
    }

    #[test]
    fn one_per_size_nearest_60_then_largest() {
        let mut modes = Vec::new();
        for (w, h) in [(640, 480), (1280, 720), (1920, 1080)] {
            for hz in [50, 59, 120, 240] {
                modes.push(mode(w, h, hz));
            }
        }
        assert_eq!(capped_modes(&modes, 3), vec![mode(640, 480, 59), mode(1280, 720, 59), mode(1920, 1080, 59)]);
        assert_eq!(capped_modes(&modes, 2), vec![mode(1280, 720, 59), mode(1920, 1080, 59)]);
    }
}

static UNUSED_GAMMA: AtomicUsize = AtomicUsize::new(0);

/// `DXGI_GAMMA_CONTROL_CAPABILITIES`: no scale and offset, 0..1, 1025 points evenly spread.
unsafe extern "system" fn gamma_capabilities(_output: P, caps: *mut u32) -> HRESULT {
    if caps.is_null() {
        return windows_sys::Win32::Foundation::E_INVALIDARG;
    }
    unsafe {
        *caps = 0;
        *(caps.add(1) as *mut f32) = 1.0;
        *(caps.add(2) as *mut f32) = 0.0;
        *caps.add(3) = 1025;
        for i in 0..1025 {
            *(caps.add(4 + i) as *mut f32) = i as f32 / 1024.0;
        }
    }
    0
}

unsafe extern "system" fn set_gamma(_output: P, _gamma: *const u8) -> HRESULT {
    0
}

/// `DXGI_GAMMA_CONTROL`: scale 1, offset 0, an identity curve (1025 RGB points).
unsafe extern "system" fn get_gamma(_output: P, gamma: *mut f32) -> HRESULT {
    if gamma.is_null() {
        return windows_sys::Win32::Foundation::E_INVALIDARG;
    }
    unsafe {
        for c in 0..3 {
            *gamma.add(c) = 1.0;
            *gamma.add(3 + c) = 0.0;
        }
        for i in 0..1025 {
            for c in 0..3 {
                *gamma.add(6 + i * 3 + c) = i as f32 / 1024.0;
            }
        }
    }
    0
}

/// A split screen instance on native Windows.
fn native_split() -> bool {
    crate::split_capture::active() && !crate::registry::under_wine()
}

/// The swap chains' back buffers kept at their creation size (see the module's doc).
pub fn fixed_size() {
    FIXED.store(true, Ordering::Relaxed);
    if !HOOKED.swap(true, Ordering::AcqRel) {
        std::thread::spawn(hook_factory);
    }
}

/// The game desktop's size when it is not the real screen's ([`init`]'s case).
fn desktop_override() -> Option<(i32, i32)> {
    crate::desktop::size().filter(|&size| size != crate::desktop::screen_size())
}

/// [`fixed_size`]: a swap chain's creation size kept.
fn remember_size(width: u32, height: u32) {
    if FIXED.load(Ordering::Relaxed) && width != 0 && height != 0 {
        FIXED_SIZE.store((width as u64) << 32 | height as u64, Ordering::Relaxed);
        log!("dxgi size: back buffer kept at {width}x{height}");
    }
}

/// A vtable slot replaced, its previous function kept in `orig` (once).
/// The vtable slots hooked so far (vtable, slot).
static HOOKED_SLOTS: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());

/// A slot hooked once is never hooked again: another hook placed over this one since (the
/// crosshairs' `Present`, `border_d3d11`) has it as its original, hooking it again would keep
/// that other hook as this one's original, each calling the other (JoJo's Last Survivor's
/// stack overflow on native Windows, its first swap chain).
fn first_hook(hooked: &mut Vec<(usize, usize)>, vtable: usize, index: usize) -> bool {
    if hooked.contains(&(vtable, index)) {
        return false;
    }
    hooked.push((vtable, index));
    true
}

fn hook_slot(obj: P, index: usize, hook: usize, orig: &AtomicUsize) {
    let vtable = unsafe { *(obj as *const usize) };
    let slot = unsafe { (vtable as *mut usize).add(index) };
    if unsafe { *slot } == hook || !first_hook(&mut HOOKED_SLOTS.lock().unwrap(), vtable, index) {
        return;
    }
    let mut old = 0;
    unsafe {
        VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old);
        orig.store(*slot, Ordering::Relaxed);
        *slot = hook;
        VirtualProtect(slot.cast(), 8, old, &mut old);
    }
}

#[cfg(test)]
mod hook_once_tests {
    #[test]
    fn a_slot_hooked_once() {
        let mut hooked = Vec::new();
        assert!(super::first_hook(&mut hooked, 0x1000, 8));
        assert!(super::first_hook(&mut hooked, 0x1000, 10)); // another slot
        assert!(super::first_hook(&mut hooked, 0x2000, 8)); // another vtable
        assert!(!super::first_hook(&mut hooked, 0x1000, 8)); // hooked over since: left so
    }
}

/// A DXGI factory, once the game loaded dxgi.dll.
fn new_factory() -> Option<P> {
    // pinned once loaded: a game loading it only to look at the adapters (ReRave's Unity 3.5,
    // a Direct3D 9 game) unloaded it under the factory's creation here (a crash in its freed code)
    let dxgi = loop {
        let mut m = std::ptr::null_mut();
        if unsafe { GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN, windows_sys::w!("dxgi.dll"), &mut m) } != 0 && !m.is_null() {
            break m;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let Some(create) = (unsafe { GetProcAddress(dxgi, c"CreateDXGIFactory1".as_ptr().cast()) }) else {
        log!("dxgi size: CreateDXGIFactory1 not found");
        return None;
    };
    let create: unsafe extern "system" fn(*const GUID, *mut P) -> HRESULT = unsafe { std::mem::transmute(create) };
    let mut factory: P = std::ptr::null_mut();
    if unsafe { create(&IID_FACTORY1, &mut factory) } < 0 || factory.is_null() {
        log!("dxgi size: no factory");
        return None;
    }
    Some(factory)
}

fn hook_factory() {
    let Some(factory) = new_factory() else { return };
    // IDXGIFactory::CreateSwapChain (D3D11CreateDeviceAndSwapChain's too), IDXGIFactory2::
    // CreateSwapChainForHwnd (the same vtable in DXVK's factory)
    hook_slot(factory, 10, create_swap_chain as *const () as usize, &CREATE_SWAP_CHAIN);
    hook_slot(factory, 15, create_swap_chain_hwnd as *const () as usize, &CREATE_SWAP_CHAIN_HWND);
    if native_split() {
        hook_gamma(factory);
    }
    if max_modes().is_some() || added_mode().is_some() {
        hook_mode_list(factory);
    }
    let release: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(*(*(factory as *const *const usize)).add(2)) };
    unsafe { release(factory) };
    match desktop_override() {
        Some(size) => log!("dxgi size: swap chains windowed, the desktop's size {size:?} for their window's"),
        None => log!("dxgi size: swap chains windowed, their back buffer's size kept"),
    }
}

/// A width / height of 0 (the window's real client size) -> the desktop's (`WAL_DESKTOP_SIZE`).
fn desktop_size(what: &str, width: &mut u32, height: &mut u32) {
    let Some((w, h)) = desktop_override() else { return };
    if *width == 0 || *height == 0 {
        log!("dxgi size: {what} {}x{} -> {w}x{h}", *width, *height);
        *width = w as u32;
        *height = h as u32;
    } else {
        log!("dxgi size: {what} {}x{}", *width, *height);
    }
}

/// `IDXGIFactory::CreateSwapChain`: DXGI_SWAP_CHAIN_DESC (BufferDesc's Width, Height first).
unsafe extern "system" fn create_swap_chain(factory: P, device: P, desc: *mut u32, out: *mut P) -> HRESULT {
    let orig: unsafe extern "system" fn(P, P, *mut u32, *mut P) -> HRESULT = unsafe { std::mem::transmute(CREATE_SWAP_CHAIN.load(Ordering::Relaxed)) };
    if is_own() {
        return unsafe { orig(factory, device, desc, out) };
    }
    // the window of a full screen swap chain made windowed (`WAL_D3D_BORDERLESS`: covers the screen)
    let mut cover: P = std::ptr::null_mut();
    if !desc.is_null() {
        unsafe { desktop_size("swap chain", &mut *desc, &mut *desc.add(1)) };
        remember_size(unsafe { *desc }, unsafe { *desc.add(1) });
        // HWND OutputWindow, BOOL Windowed after BufferDesc (7), SampleDesc (2), BufferUsage
        // and BufferCount: dwords 11 and 12 in 32-bit, 12 (aligned) and 14 in 64-bit
        let (window, windowed) = if cfg!(target_pointer_width = "64") { (12, 14) } else { (11, 12) };
        if unsafe { *desc.add(windowed) } == 0 {
            log!("dxgi size: the full screen swap chain made windowed");
            unsafe { *desc.add(windowed) = 1 };
            cover = unsafe { *(desc.add(window) as *const usize) } as P;
        }
    }
    let size = if desc.is_null() { (0, 0) } else { unsafe { (*desc, *desc.add(1)) } };
    // a windowed one too: its top-level window is screen-sized (`WAL_WINDOW_SIZE=screen`)
    if cover.is_null() && !desc.is_null() {
        let window = if cfg!(target_pointer_width = "64") { 12 } else { 11 };
        cover = unsafe { *(desc.add(window) as *const usize) } as P;
    }
    let hr = unsafe { orig(factory, device, desc, out) };
    if trace() {
        log!("dxgi: CreateSwapChain {}x{} window {cover:?} -> {hr:#x}", size.0, size.1);
    }
    if hr >= 0 && crate::screenshot::borderless() {
        borderless_window(cover, size);
    }
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        hook_swap_chain(unsafe { *out });
    }
    hr
}

/// `IDXGIFactory2::CreateSwapChainForHwnd`: DXGI_SWAP_CHAIN_DESC1 (Width, Height first).
unsafe extern "system" fn create_swap_chain_hwnd(factory: P, device: P, hwnd: P, desc: *mut u32, fullscreen: P, output: P, out: *mut P) -> HRESULT {
    let orig: unsafe extern "system" fn(P, P, P, *mut u32, P, P, *mut P) -> HRESULT = unsafe { std::mem::transmute(CREATE_SWAP_CHAIN_HWND.load(Ordering::Relaxed)) };
    if is_own() {
        return unsafe { orig(factory, device, hwnd, desc, fullscreen, output, out) };
    }
    if !desc.is_null() {
        unsafe { desktop_size("swap chain", &mut *desc, &mut *desc.add(1)) };
        remember_size(unsafe { *desc }, unsafe { *desc.add(1) });
    }
    // DXGI_SWAP_CHAIN_FULLSCREEN_DESC: windowed
    let hr = unsafe { orig(factory, device, hwnd, desc, std::ptr::null_mut(), output, out) };
    // DXGI_SWAP_CHAIN_FULLSCREEN_DESC's Windowed (dword 4) false: made windowed (null above)
    if hr >= 0 && crate::screenshot::borderless() {
        if !fullscreen.is_null() && unsafe { *(fullscreen as *const u32).add(4) } == 0 {
            log!("dxgi size: the full screen swap chain made windowed");
        }
        let size = if desc.is_null() { (0, 0) } else { unsafe { (*desc, *desc.add(1)) } };
        borderless_window(hwnd, size);
    }
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        hook_swap_chain(unsafe { *out });
    }
    hr
}

/// `WAL_D3D_BORDERLESS`: a swap chain's top-level window placed over its picture's aspect
/// rectangle of the screen (child windows and tiny pictures left alone: Unreal Engine 4 first
/// makes a 64x64 swap chain, Starwing Paradox's window was then made square).
fn borderless_window(hwnd: P, size: (u32, u32)) {
    if hwnd.is_null() || !unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetParent(hwnd as _) }.is_null() {
        return;
    }
    let (w, h) = picture_size(hwnd, size);
    if w >= 128 && h >= 128 {
        if crate::registry::under_wine() {
            unsafe { crate::screenshot::cover_aspect(hwnd, w, h) };
        } else {
            set_pending(hwnd as usize, w, h);
        }
    }
}

/// Native Windows: the window [`borderless_window`] places at the swap chain's next `Present`,
/// not in `CreateSwapChain`: the game's window procedure gets the size message at once,
/// before the game has its device (Mobile Suit Gundam Extreme Vs. 2: a null read in its
/// `WM_SIZE`, its graphics system not made yet; Direct3D 9 alike, `screenshot::cover_borderless`).
static PENDING_COVER: std::sync::Mutex<Option<(usize, u32, u32)>> = std::sync::Mutex::new(None);

fn set_pending(hwnd: usize, w: u32, h: u32) {
    *PENDING_COVER.lock().unwrap_or_else(|e| e.into_inner()) = Some((hwnd, w, h));
}

fn take_pending() -> Option<(usize, u32, u32)> {
    PENDING_COVER.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn cover_pending() {
    if let Some((hwnd, w, h)) = take_pending() {
        unsafe { crate::screenshot::cover_aspect(hwnd as P, w, h) };
    }
}

/// A swap chain's picture size: its back buffer's, else (0x0: the window's) the size the game
/// gave its window.
fn picture_size(hwnd: P, (w, h): (u32, u32)) -> (u32, u32) {
    if w > 0 && h > 0 {
        return (w, h);
    }
    crate::window::requested(hwnd as _).unwrap_or((0, 0))
}

fn hook_swap_chain(swap: P) {
    hook_slot(swap, 10, set_fullscreen_state as *const () as usize, &SET_FULLSCREEN_STATE);
    hook_slot(swap, 11, get_fullscreen_state as *const () as usize, &GET_FULLSCREEN_STATE);
    hook_slot(swap, 13, resize_buffers as *const () as usize, &RESIZE_BUFFERS);
    // (a split screen instance on native Windows too: its windows are the payload's, hidden off
    // the screen; Mario Party Challenge World's satellite resized its second screen's, a child
    // window: "ERR09 : Unsupported function")
    if crate::screenshot::borderless() || native_split() {
        hook_slot(swap, 14, resize_target as *const () as usize, &RESIZE_TARGET);
    }
    // native Windows' borderless window placed at the first present ([`PENDING_COVER`])
    let cover = crate::screenshot::borderless() && !crate::registry::under_wine();
    if frame_period().is_some() || trace() || cover {
        // IDXGISwapChain::Present
        hook_slot(swap, 8, present as *const () as usize, &PRESENT);
        hook_present1(swap);
    }
}

/// `WAL_DXGI_TRACE=1`: the swap chains' presents counted in the log (the first, then every
/// 10 s), and the swap chains' creation.
fn trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("WAL_DXGI_TRACE").is_ok_and(|v| v.trim() == "1"))
}

fn count_present(swap: P, interval: u32, flags: u32, hr: HRESULT) {
    use std::sync::Mutex;
    use std::time::Instant;
    static STATE: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let (since, n) = state.get_or_insert_with(|| {
        log!("dxgi: first present on {swap:?} (interval {interval}, flags {flags:#x}) -> {hr:#x}");
        (Instant::now(), 0)
    });
    *n += 1;
    if since.elapsed() >= Duration::from_secs(10) {
        log!("dxgi: {n} present(s) in {:.0} s, last -> {hr:#x}", since.elapsed().as_secs_f64());
        *since = Instant::now();
        *n = 0;
    }
}

static PRESENT: AtomicUsize = AtomicUsize::new(0);

static PRESENT1: AtomicUsize = AtomicUsize::new(0);

/// `WAL_DXGI_MAX_FPS=<n>` (60 in the launcher's defaults, "0": no limit): the swap chains'
/// presents paced to `n` per second on native Windows (a game timed by its frames presenting
/// without vsync: Batman ran too fast on a high refresh rate screen with vsync off in the
/// driver; d3d8/d3d9: `WAL_D3D9_MAX_FPS`). Nothing under Wine: DXVK and vsync pace the games
/// there.
fn frame_period() -> Option<Duration> {
    static PERIOD: std::sync::OnceLock<Option<Duration>> = std::sync::OnceLock::new();
    *PERIOD.get_or_init(|| {
        if crate::registry::under_wine() {
            return None;
        }
        std::env::var("WAL_DXGI_MAX_FPS").ok().and_then(|v| v.trim().parse::<f64>().ok()).filter(|f| *f > 0.0).map(|f| Duration::from_secs_f64(1.0 / f))
    })
}

/// `DXGI_PRESENT_TEST`: a present that shows nothing (the occlusion check), never waited for.
const PRESENT_TEST: u32 = 0x1;

thread_local! {
    /// In a paced present: a `Present` calling `Present1` through the vtable (DXVK) paced once.
    static PACING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Clears [`PACING`] when the outer present returns.
struct Pacing(bool);

impl Drop for Pacing {
    fn drop(&mut self) {
        if self.0 {
            PACING.with(|p| p.set(false));
        }
    }
}

/// `IDXGISwapChain1::Present1` (the swap chains of `CreateSwapChainForHwnd`, flip model games),
/// paced as `Present`.
unsafe extern "system" fn present1(swap: P, interval: u32, flags: u32, params: P) -> HRESULT {
    let orig: unsafe extern "system" fn(P, u32, u32, P) -> HRESULT = unsafe { std::mem::transmute(PRESENT1.load(Ordering::Relaxed)) };
    if is_own() {
        return unsafe { orig(swap, interval, flags, params) };
    }
    cover_pending();
    let _pacing = pace(flags);
    let hr = unsafe { orig(swap, interval, flags, params) };
    if trace() {
        count_present(swap, interval, flags, hr);
    }
    hr
}

/// IID_IDXGISwapChain1
const IID_SWAP_CHAIN1: GUID = GUID::from_u128(0x790a45f7_0d42_4876_983a_0a55cfe6f4aa);

/// The swap chain's `IDXGISwapChain1::Present1` hooked, when it has that interface.
fn hook_present1(swap: P) {
    let vt = |o: P, i: usize| unsafe { *(*(o as *const *const usize)).add(i) };
    let query: unsafe extern "system" fn(P, *const GUID, *mut P) -> HRESULT = unsafe { std::mem::transmute(vt(swap, 0)) };
    let mut swap1: P = std::ptr::null_mut();
    if unsafe { query(swap, &IID_SWAP_CHAIN1, &mut swap1) } < 0 || swap1.is_null() {
        return;
    }
    // IDXGISwapChain1::Present1
    hook_slot(swap1, 22, present1 as *const () as usize, &PRESENT1);
    let release: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(vt(swap1, 2)) };
    unsafe { release(swap1) };
}

/// `IDXGISwapChain::Present`, paced ([`pace`]).
unsafe extern "system" fn present(swap: P, interval: u32, flags: u32) -> HRESULT {
    if is_own() {
        let orig: unsafe extern "system" fn(P, u32, u32) -> HRESULT = unsafe { std::mem::transmute(PRESENT.load(Ordering::Relaxed)) };
        return unsafe { orig(swap, interval, flags) };
    }
    cover_pending();
    let _pacing = pace(flags);
    let orig: unsafe extern "system" fn(P, u32, u32) -> HRESULT = unsafe { std::mem::transmute(PRESENT.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(swap, interval, flags) };
    if trace() {
        count_present(swap, interval, flags, hr);
    }
    hr
}

/// Waits until one frame period after the previous present (sleep, then spin the last 2 ms;
/// late frames do not pile up); a nested present (`Present` -> `Present1`) and a test present
/// not waited for. The guard is held across the original present.
#[must_use]
fn pace(flags: u32) -> Pacing {
    use std::sync::Mutex;
    use std::time::Instant;
    if PACING.with(|p| p.replace(true)) {
        return Pacing(false);
    }
    static NEXT: Mutex<Option<Instant>> = Mutex::new(None);
    if let Some(period) = frame_period().filter(|_| flags & PRESENT_TEST == 0) {
        let mut next = NEXT.lock().unwrap_or_else(|e| e.into_inner());
        let target = next.unwrap_or_else(Instant::now);
        let now = Instant::now();
        if target > now {
            let left = target - now;
            if left > Duration::from_millis(2) {
                std::thread::sleep(left - Duration::from_millis(2));
            }
            while Instant::now() < target {
                std::hint::spin_loop();
            }
        }
        // late: from now on, no catching up
        let after = Instant::now();
        *next = Some(if target + period > after { target + period } else { after + period });
    }
    Pacing(true)
}

/// `IDXGISwapChain::SetFullscreenState`: always windowed (the state asked for kept for
/// [`get_fullscreen_state`]).
unsafe extern "system" fn set_fullscreen_state(swap: P, fullscreen: i32, output: P) -> HRESULT {
    let orig: unsafe extern "system" fn(P, i32, P) -> HRESULT = unsafe { std::mem::transmute(SET_FULLSCREEN_STATE.load(Ordering::Relaxed)) };
    {
        let mut wants = WANTS_FULLSCREEN.lock().unwrap_or_else(|e| e.into_inner());
        wants.retain(|&s| s != swap as usize);
        if fullscreen != 0 {
            wants.push(swap as usize);
        }
    }
    if fullscreen != 0 {
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if LOGGED.swap(true, Ordering::Relaxed) {
            return 0;
        }
        log!("dxgi size: full screen state ignored");
        return 0;
    }
    unsafe { orig(swap, 0, output) }
}

/// `IDXGISwapChain::GetFullscreenState`: full screen when the game asked for it. Unreal Engine
/// compares it with the state it set on every frame: windowed, it took its full screen as lost
/// and minimized its window (Magician's Dead, Fighting EX Layer: the desktop, the game running
/// behind it).
unsafe extern "system" fn get_fullscreen_state(swap: P, fullscreen: *mut i32, output: *mut P) -> HRESULT {
    let orig: unsafe extern "system" fn(P, *mut i32, *mut P) -> HRESULT = unsafe { std::mem::transmute(GET_FULLSCREEN_STATE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(swap, fullscreen, output) };
    if hr >= 0 && !fullscreen.is_null() && WANTS_FULLSCREEN.lock().unwrap_or_else(|e| e.into_inner()).contains(&(swap as usize)) {
        unsafe { *fullscreen = 1 };
    }
    hr
}

static RESIZE_TARGET: AtomicUsize = AtomicUsize::new(0);

/// `IDXGISwapChain::ResizeTarget` (`WAL_D3D_BORDERLESS`): ignored, the window stays on the
/// picture's rectangle of the screen (Batman sized it to its 1360x768 mode, in a corner).
unsafe extern "system" fn resize_target(_swap: P, mode: *const u32) -> HRESULT {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        // DXGI_MODE_DESC: Width, Height first
        let (w, h) = if mode.is_null() { (0, 0) } else { unsafe { (*mode, *mode.add(1)) } };
        log!("dxgi size: window resize to {w}x{h} ignored");
    }
    0
}

/// `IDXGISwapChain::ResizeBuffers`.
unsafe extern "system" fn resize_buffers(swap: P, count: u32, mut width: u32, mut height: u32, format: u32, flags: u32) -> HRESULT {
    let orig: unsafe extern "system" fn(P, u32, u32, u32, u32, u32) -> HRESULT = unsafe { std::mem::transmute(RESIZE_BUFFERS.load(Ordering::Relaxed)) };
    desktop_size("resize buffers", &mut width, &mut height);
    let fixed = FIXED_SIZE.load(Ordering::Relaxed);
    if FIXED.load(Ordering::Relaxed) && fixed != 0 {
        let (w, h) = ((fixed >> 32) as u32, fixed as u32);
        if (width, height) != (w, h) {
            log!("dxgi size: resize buffers {width}x{height} -> {w}x{h} (kept)");
            width = w;
            height = h;
        }
    }
    unsafe { orig(swap, count, width, height, format, flags) }
}

#[cfg(test)]
mod pending_cover_tests {
    #[test]
    fn placed_once_the_last_window_wins() {
        super::set_pending(0x10, 640, 480);
        super::set_pending(0x20, 1920, 1080);
        assert_eq!(super::take_pending(), Some((0x20, 1920, 1080)));
        assert_eq!(super::take_pending(), None);
    }
}
