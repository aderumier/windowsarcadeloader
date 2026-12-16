//! Videos of a window made screen-sized for its picture (`WAL_D3D_BORDERLESS`, native Windows).
//!
//! A game playing its movies through a windowless Video Mixing Renderer (7 or 9) places them in
//! its window in the client units it reads, the picture's (`screenshot::covered_client`): Half-Life
//! 2 Survivor's attract movies at 1280x640 at 40,64 of its 1360x768 window, made 1920x1080, in
//! its top left corner. `IVMRWindowlessControl[9]::SetVideoPosition`'s destination scaled to the
//! real client area. The control's vtable is patched when the renderer is set windowless
//! (`IVMRFilterConfig[9]::SetRenderingMode`), the renderer made through `CoCreateInstance`.
//! A graph's video window (`IVideoWindow::SetWindowPosition`, its owner from `put_Owner`) too:
//! Half-Life 2 Survivor's attract movies, the default renderer its `RenderFile` adds.
//!
//! `WAL_DSHOW_TRACE=1`: a renderless VMR-9's surface allocations and the game's allocator and
//! presenter calls logged.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};

use crate::log;

type P = *mut c_void;
type HRESULT = i32;

const CLSID_VMR7: GUID = GUID::from_u128(0xb87beb7b_8d29_423f_ae4d_6582c10175ac);
const CLSID_VMR9: GUID = GUID::from_u128(0x51b4abf3_748f_4e3b_a276_c828330e926a);
const IID_FILTER_CONFIG7: GUID = GUID::from_u128(0x9e5530c5_7034_48b4_bb46_0b8a6efc8e36);
const IID_FILTER_CONFIG9: GUID = GUID::from_u128(0x5a804648_4f66_4867_9c43_4f5c822cf1b8);
const IID_WINDOWLESS7: GUID = GUID::from_u128(0x0eb1088c_4dcd_46f0_878f_39dae86a51b7);
const IID_WINDOWLESS9: GUID = GUID::from_u128(0x8f537d09_f85e_4414_b23b_502e54c79927);
const CLSID_FILTER_GRAPH: GUID = GUID::from_u128(0xe436ebb3_524f_11ce_9f53_0020af0ba770);
const CLSID_FILTER_GRAPH_NO_THREAD: GUID = GUID::from_u128(0xe436ebb8_524f_11ce_9f53_0020af0ba770);
const IID_VIDEO_WINDOW: GUID = GUID::from_u128(0x56a868b4_0ad4_11ce_b03a_0020af0ba770);

/// `IVideoWindow::put_Owner`
const PUT_OWNER: usize = 29;
/// `IVideoWindow::SetWindowPosition`
const SET_WINDOW_POSITION: usize = 39;

/// `IVMRFilterConfig[9]::SetRenderingMode`
const SET_RENDERING_MODE: usize = 8;

/// `IVMRWindowlessControl[9]::SetVideoPosition`
const SET_VIDEO_POSITION: usize = 6;
/// `IVMRWindowlessControl[9]::SetVideoClippingWindow`
const SET_CLIPPING_WINDOW: usize = 10;
/// VMRMode_Windowless / VMR9Mode_Windowless
const WINDOWLESS: u32 = 2;
/// VMR9Mode_Renderless
const RENDERLESS: u32 = 4;
const IID_ALLOCATOR_NOTIFY9: GUID = GUID::from_u128(0xdca3f5df_bb3a_4d03_bd81_84614bfbfa0c);
const IID_IMAGE_PRESENTER9: GUID = GUID::from_u128(0x69188c61_12a3_40f0_8ffc_342e7b433fd7);

static ORIG_CO_CREATE: AtomicUsize = AtomicUsize::new(0);
/// [VMR-7, VMR-9]
static ORIG_MODE: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
static ORIG_POSITION: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
static ORIG_CLIPPING: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
/// The clipping window of the last control (the game plays one movie at a time).
static WINDOW: AtomicUsize = AtomicUsize::new(0);
static ORIG_PUT_OWNER: AtomicUsize = AtomicUsize::new(0);
static ORIG_WINDOW_POSITION: AtomicUsize = AtomicUsize::new(0);
/// The video window's owner.
static OWNER: AtomicUsize = AtomicUsize::new(0);

/// Native Windows with `WAL_D3D_BORDERLESS=1`: the renderers' creation hooked.
pub fn init() {
    if crate::registry::under_wine() || !crate::screenshot::borderless() {
        return;
    }
    crate::late_hooks::hook("ole32.dll", "CoCreateInstance", co_create_instance as *const () as usize, &ORIG_CO_CREATE);
}

/// `rect`, in the `game` client units of a window whose client is `real`: in the real ones.
fn scaled(rect: RECT, game: (u32, u32), real: (i32, i32)) -> RECT {
    let x = |v: i32| (v as i64 * real.0 as i64 / game.0.max(1) as i64) as i32;
    let y = |v: i32| (v as i64 * real.1 as i64 / game.1.max(1) as i64) as i32;
    RECT { left: x(rect.left), top: y(rect.top), right: x(rect.right), bottom: y(rect.bottom) }
}

unsafe fn method(obj: P, slot: usize) -> usize {
    unsafe { *(*(obj as *const *const usize)).add(slot) }
}

unsafe fn query(obj: P, iid: &GUID) -> Option<P> {
    let f: unsafe extern "system" fn(P, *const GUID, *mut P) -> HRESULT = unsafe { std::mem::transmute(method(obj, 0)) };
    let mut out: P = std::ptr::null_mut();
    (unsafe { f(obj, iid, &mut out) } >= 0 && !out.is_null()).then_some(out)
}

unsafe fn release(obj: P) {
    let f: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(method(obj, 2)) };
    unsafe { f(obj) };
}

fn same(a: *const GUID, b: &GUID) -> bool {
    !a.is_null() && {
        let a = unsafe { &*a };
        a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
    }
}

/// Slot `index` of `obj`'s vtable replaced (once: the vtable is the class's).
unsafe fn patch(obj: P, index: usize, replacement: usize, orig: &AtomicUsize) {
    let slot = unsafe { (*(obj as *const *mut usize)).add(index) };
    if unsafe { *slot } == replacement {
        return;
    }
    let mut old = 0;
    unsafe {
        VirtualProtect(slot.cast(), size_of::<usize>(), PAGE_READWRITE, &mut old);
        orig.store(*slot, Ordering::Relaxed);
        *slot = replacement;
        VirtualProtect(slot.cast(), size_of::<usize>(), old, &mut old);
    }
}

unsafe extern "system" fn co_create_instance(clsid: *const GUID, outer: P, ctx: u32, iid: *const GUID, out: *mut P) -> HRESULT {
    let orig: unsafe extern "system" fn(*const GUID, P, u32, *const GUID, *mut P) -> HRESULT =
        unsafe { std::mem::transmute(ORIG_CO_CREATE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(clsid, outer, ctx, iid, out) };
    if hr < 0 || out.is_null() || unsafe { *out }.is_null() {
        return hr;
    }
    if (same(clsid, &CLSID_FILTER_GRAPH) || same(clsid, &CLSID_FILTER_GRAPH_NO_THREAD))
        && let Some(video) = unsafe { query(*out, &IID_VIDEO_WINDOW) }
    {
        unsafe {
            patch(video, PUT_OWNER, put_owner as *const () as usize, &ORIG_PUT_OWNER);
            patch(video, SET_WINDOW_POSITION, set_window_position as *const () as usize, &ORIG_WINDOW_POSITION);
            release(video);
        }
        return hr;
    }
    let (kind, config_iid) = if same(clsid, &CLSID_VMR7) {
        (0, &IID_FILTER_CONFIG7)
    } else if same(clsid, &CLSID_VMR9) {
        (1, &IID_FILTER_CONFIG9)
    } else {
        return hr;
    };
    if let Some(config) = unsafe { query(*out, config_iid) } {
        let f = [set_rendering_mode7 as *const () as usize, set_rendering_mode9 as *const () as usize][kind];
        unsafe { patch(config, SET_RENDERING_MODE, f, &ORIG_MODE[kind]) };

        unsafe { release(config) };
        log!("vmr: VMR-{} made: its windowless video placed in the screen-sized window", [7, 9][kind]);
    }
    hr
}

unsafe extern "system" fn set_rendering_mode7(config: P, mode: u32) -> HRESULT {
    unsafe { set_rendering_mode(0, config, mode) }
}

unsafe extern "system" fn set_rendering_mode9(config: P, mode: u32) -> HRESULT {
    unsafe { set_rendering_mode(1, config, mode) }
}

unsafe fn set_rendering_mode(kind: usize, config: P, mode: u32) -> HRESULT {
    let orig: unsafe extern "system" fn(P, u32) -> HRESULT = unsafe { std::mem::transmute(ORIG_MODE[kind].load(Ordering::Relaxed)) };
    let hr = unsafe { orig(config, mode) };
    log!("vmr: VMR-{} rendering mode {mode} -> {hr:#x}", [7, 9][kind]);
    if kind == 1 && mode == RENDERLESS && hr >= 0 {
        unsafe { renderless(config) };
    }
    if hr >= 0
        && mode == WINDOWLESS
        && let Some(control) = unsafe { query(config, [&IID_WINDOWLESS7, &IID_WINDOWLESS9][kind]) }
    {
        let (position, clipping) = [
            (set_video_position7 as *const () as usize, set_clipping_window7 as *const () as usize),
            (set_video_position9 as *const () as usize, set_clipping_window9 as *const () as usize),
        ][kind];
        unsafe {
            patch(control, SET_VIDEO_POSITION, position, &ORIG_POSITION[kind]);
            patch(control, SET_CLIPPING_WINDOW, clipping, &ORIG_CLIPPING[kind]);
            release(control);
        }
    }
    hr
}

unsafe extern "system" fn set_clipping_window7(control: P, hwnd: P) -> HRESULT {
    unsafe { set_clipping_window(0, control, hwnd) }
}

unsafe extern "system" fn set_clipping_window9(control: P, hwnd: P) -> HRESULT {
    unsafe { set_clipping_window(1, control, hwnd) }
}

unsafe fn set_clipping_window(kind: usize, control: P, hwnd: P) -> HRESULT {
    WINDOW.store(hwnd as usize, Ordering::Relaxed);
    let orig: unsafe extern "system" fn(P, P) -> HRESULT = unsafe { std::mem::transmute(ORIG_CLIPPING[kind].load(Ordering::Relaxed)) };
    unsafe { orig(control, hwnd) }
}

unsafe extern "system" fn put_owner(video: P, owner: isize) -> HRESULT {
    OWNER.store(owner as usize, Ordering::Relaxed);
    let orig: unsafe extern "system" fn(P, isize) -> HRESULT = unsafe { std::mem::transmute(ORIG_PUT_OWNER.load(Ordering::Relaxed)) };
    unsafe { orig(video, owner) }
}

/// `IVideoWindow::SetWindowPosition`: in the owner's client, scaled.
unsafe extern "system" fn set_window_position(video: P, left: i32, top: i32, width: i32, height: i32) -> HRESULT {
    let orig: unsafe extern "system" fn(P, i32, i32, i32, i32) -> HRESULT =
        unsafe { std::mem::transmute(ORIG_WINDOW_POSITION.load(Ordering::Relaxed)) };
    let rect = RECT { left, top, right: left + width, bottom: top + height };
    match unsafe { real_rect(OWNER.load(Ordering::Relaxed) as P, rect) } {
        Some(r) => unsafe { orig(video, r.left, r.top, r.right - r.left, r.bottom - r.top) },
        None => unsafe { orig(video, left, top, width, height) },
    }
}

/// `rect` of `hwnd`'s client in the units the game reads, in the real ones (logged once):
/// `None` when the window is not one made screen-sized for its picture.
unsafe fn real_rect(hwnd: P, rect: RECT) -> Option<RECT> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if hwnd.is_null() || unsafe { GetClientRect(hwnd as _, &mut client) } == 0 || client.right <= 0 || client.bottom <= 0 {
        return None;
    }
    let game = crate::screenshot::covered_client(hwnd)?;
    let real = scaled(rect, game, (client.right, client.bottom));
    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log!(
            "vmr: video at {},{} {}x{} of the {}x{} client -> {},{} {}x{}",
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            game.0,
            game.1,
            real.left,
            real.top,
            real.right - real.left,
            real.bottom - real.top
        );
    }
    Some(real)
}

unsafe extern "system" fn set_video_position7(control: P, src: *const RECT, dst: *const RECT) -> HRESULT {
    unsafe { set_video_position(0, control, src, dst) }
}

unsafe extern "system" fn set_video_position9(control: P, src: *const RECT, dst: *const RECT) -> HRESULT {
    unsafe { set_video_position(1, control, src, dst) }
}

unsafe fn set_video_position(kind: usize, control: P, src: *const RECT, dst: *const RECT) -> HRESULT {
    let orig: unsafe extern "system" fn(P, *const RECT, *const RECT) -> HRESULT =
        unsafe { std::mem::transmute(ORIG_POSITION[kind].load(Ordering::Relaxed)) };
    match (!dst.is_null()).then(|| unsafe { real_rect(WINDOW.load(Ordering::Relaxed) as P, *dst) }).flatten() {
        Some(rect) => unsafe { orig(control, src, &rect) },
        None => unsafe { orig(control, src, dst) },
    }
}

/// `WAL_DSHOW_TRACE`: a renderless VMR-9's calls to the game's allocator and presenter logged
/// (its surfaces made, its frames presented).
static ORIG_ADVISE: AtomicUsize = AtomicUsize::new(0);
static ORIG_ALLOC_HELPER: AtomicUsize = AtomicUsize::new(0);
static ORIG_INIT_DEVICE: AtomicUsize = AtomicUsize::new(0);
static ORIG_PRESENT_IMAGE: AtomicUsize = AtomicUsize::new(0);
static ORIG_START: AtomicUsize = AtomicUsize::new(0);
static IMAGES: AtomicUsize = AtomicUsize::new(0);

fn tracing() -> bool {
    std::env::var("WAL_DSHOW_TRACE").is_ok_and(|v| v.trim() == "1")
}

/// `WAL_DSHOW_TRACE`: a renderless VMR-9's allocations, the game's allocator and presenter
/// traced.
unsafe fn renderless(config: P) {
    if !tracing() {
        return;
    }
    if let Some(notify) = unsafe { query(config, &IID_ALLOCATOR_NOTIFY9) } {
        unsafe {
            patch(notify, 3, advise as *const () as usize, &ORIG_ADVISE);
            patch(notify, 6, allocate_helper as *const () as usize, &ORIG_ALLOC_HELPER);
            release(notify);
        }
    }
}

unsafe extern "system" fn advise(notify: P, id: usize, allocator: P) -> HRESULT {
    let orig: unsafe extern "system" fn(P, usize, P) -> HRESULT = unsafe { std::mem::transmute(ORIG_ADVISE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(notify, id, allocator) };
    log!("vmr: AdviseSurfaceAllocator -> {hr:#x}");
    if !allocator.is_null() {
        unsafe { patch(allocator, 3, init_device as *const () as usize, &ORIG_INIT_DEVICE) };
        if let Some(presenter) = unsafe { query(allocator, &IID_IMAGE_PRESENTER9) } {
            unsafe {
                patch(presenter, 3, start_presenting as *const () as usize, &ORIG_START);
                patch(presenter, 5, present_image as *const () as usize, &ORIG_PRESENT_IMAGE);
                release(presenter);
            }
        }
    }
    hr
}

unsafe extern "system" fn allocate_helper(notify: P, info: *const u32, count: *mut u32, surfaces: P) -> HRESULT {
    let orig: unsafe extern "system" fn(P, *const u32, *mut u32, P) -> HRESULT = unsafe { std::mem::transmute(ORIG_ALLOC_HELPER.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(notify, info, count, surfaces) };
    // VMR9AllocationInfo: flags, width, height, format, pool, min buffers
    if !info.is_null() {
        let i = unsafe { std::slice::from_raw_parts(info, 6) };
        log!("vmr: AllocateSurfaceHelper flags {:#x} {}x{} format {:#x} pool {} buffers {} -> {hr:#x}", i[0], i[1], i[2], i[3], i[4], i[5]);
    }
    hr
}

unsafe extern "system" fn init_device(allocator: P, id: usize, info: *const u32, count: *mut u32) -> HRESULT {
    let orig: unsafe extern "system" fn(P, usize, *const u32, *mut u32) -> HRESULT = unsafe { std::mem::transmute(ORIG_INIT_DEVICE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(allocator, id, info, count) };
    if !info.is_null() {
        let i = unsafe { std::slice::from_raw_parts(info, 6) };
        log!("vmr: game's InitializeDevice flags {:#x} {}x{} format {:#x} pool {} -> {hr:#x}", i[0], i[1], i[2], i[3], i[4]);
    }
    hr
}

unsafe extern "system" fn start_presenting(presenter: P, id: usize) -> HRESULT {
    let orig: unsafe extern "system" fn(P, usize) -> HRESULT = unsafe { std::mem::transmute(ORIG_START.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(presenter, id) };
    log!("vmr: game's StartPresenting -> {hr:#x}");
    hr
}

unsafe extern "system" fn present_image(presenter: P, id: usize, info: P) -> HRESULT {
    let orig: unsafe extern "system" fn(P, usize, P) -> HRESULT = unsafe { std::mem::transmute(ORIG_PRESENT_IMAGE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(presenter, id, info) };
    let n = IMAGES.fetch_add(1, Ordering::Relaxed);
    if n.is_power_of_two() || n == 0 {
        log!("vmr: game's PresentImage #{n} -> {hr:#x}");
    }
    hr
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_rect_scaled_to_the_real_client() {
        let r = scaled(RECT { left: 40, top: 64, right: 1320, bottom: 704 }, (1360, 768), (1920, 1080));
        assert_eq!((r.left, r.top, r.right, r.bottom), (56, 90, 1863, 990));
        let same = scaled(RECT { left: 0, top: 0, right: 640, bottom: 480 }, (640, 480), (640, 480));
        assert_eq!((same.left, same.top, same.right, same.bottom), (0, 0, 640, 480));
    }
}
