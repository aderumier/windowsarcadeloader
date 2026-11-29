//! A vertical game turned upright on a landscape screen (Direct3D 8): `WAL_ROTATE=90|270`, the
//! angle the picture is turned clockwise (270: a quarter turn counter-clockwise, GigaWing
//! Generations' sideways picture).
//!
//! The device is made windowed (its back buffer the game's size), its window a borderless one
//! over the whole screen. At each `Present` the back buffer is copied into a texture and drawn
//! turned, scaled to fit the screen (aspect kept, centered), in a screen-sized additional swap
//! chain of that window, presented instead of the device: the picture's long side gets the
//! screen's height in pixels, not the back buffer's.
//!
//! `WAL_BEZEL=<image.png>` (a path from the game's directory, or absolute), scaled to fit the
//! screen (aspect kept, centered, black around): an image whose center is transparent (an
//! overlay, the dumps' ReShade bezels) is blended over the picture, any other is drawn behind
//! it (its transparent parts black).
//!
//! The game's state is saved in a state block and restored after drawing, its render target
//! and depth surface too.
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use crate::log;

type P = *mut c_void;

macro_rules! com {
    ($obj:expr,$slot:expr,fn($($t:ty),*)->$ret:ty $(,$arg:expr)*) => {{
        let obj=$obj;
        let f:unsafe extern "system" fn(P $(,$t)*)->$ret=unsafe { std::mem::transmute(*(*(obj as *const *const usize)).add($slot)) };
        unsafe { f(obj $(,$arg)*) }
    }};
}

// IDirect3DDevice8
const DEV_CREATE_ADDITIONAL_SWAP_CHAIN: usize = 13;
const DEV_GET_BACK_BUFFER: usize = 16;
const DEV_CREATE_TEXTURE: usize = 20;
const DEV_COPY_RECTS: usize = 28;
const DEV_SET_RENDER_TARGET: usize = 31;
const DEV_GET_RENDER_TARGET: usize = 32;
const DEV_GET_DEPTH_STENCIL: usize = 33;
const DEV_BEGIN_SCENE: usize = 34;
const DEV_END_SCENE: usize = 35;
const DEV_CLEAR: usize = 36;
const DEV_SET_VIEWPORT: usize = 40;
const DEV_SET_RENDER_STATE: usize = 50;
const DEV_APPLY_STATE_BLOCK: usize = 54;
const DEV_DELETE_STATE_BLOCK: usize = 56;
const DEV_CREATE_STATE_BLOCK: usize = 57;
const DEV_SET_TEXTURE: usize = 61;
const DEV_SET_TEXTURE_STAGE_STATE: usize = 63;
const DEV_DRAW_PRIMITIVE_UP: usize = 72;
const DEV_SET_VERTEX_SHADER: usize = 76;
const DEV_SET_PIXEL_SHADER: usize = 88;
// IDirect3DSwapChain8
const CHAIN_PRESENT: usize = 3;
const CHAIN_GET_BACK_BUFFER: usize = 4;
// IDirect3DSurface8 / IDirect3DTexture8
const SURF_GET_DESC: usize = 8;
const TEX_GET_SURFACE_LEVEL: usize = 15;
const TEX_LOCK_RECT: usize = 16;
const TEX_UNLOCK_RECT: usize = 17;

const D3DFMT_A8R8G8B8: u32 = 21;
const D3DFMT_X8R8G8B8: u32 = 22;
const D3DUSAGE_RENDERTARGET: u32 = 1;
const D3DPOOL_DEFAULT: u32 = 0;
const D3DPOOL_MANAGED: u32 = 1;
const D3DFVF_XYZRHW_TEX1: u32 = 0x104;
const D3DPT_TRIANGLESTRIP: u32 = 5;
const D3DCLEAR_TARGET: u32 = 1;

/// `WAL_ROTATE`: 90 or 270 (clockwise degrees), else none.
pub fn angle() -> Option<u32> {
    static ANGLE: OnceLock<Option<u32>> = OnceLock::new();
    *ANGLE.get_or_init(|| {
        let value = std::env::var("WAL_ROTATE").ok()?;
        match value.trim() {
            "90" => Some(90),
            "270" | "-90" => Some(270),
            "" | "0" => None,
            other => {
                log!("rotate: WAL_ROTATE={other} ignored (90 or 270)");
                None
            }
        }
    })
}

fn release(p: P) {
    if !p.is_null() {
        com!(p, 2, fn() -> u32);
    }
}

#[repr(C)]
#[derive(Default)]
struct SurfaceDesc {
    format: u32,
    kind: u32,
    usage: u32,
    pool: u32,
    size: u32,
    multisample: u32,
    width: u32,
    height: u32,
}

/// The device's resources: the swap chain (its window and size), the copy of the back buffer
/// (its size and format) and the bezel's texture.
struct Screen {
    device: usize,
    window: usize,
    size: (i32, i32),
    chain: usize,
    picture: (u32, u32, u32),
    texture: usize,
    surface: usize,
    bezel: usize,
}

impl Screen {
    fn release(self) {
        release(self.surface as P);
        release(self.texture as P);
        release(self.bezel as P);
        release(self.chain as P);
    }
}

static SCREEN: Mutex<Option<Screen>> = Mutex::new(None);
static FAILED: AtomicBool = AtomicBool::new(false);

/// Everything released (before a device `Reset`).
pub fn reset() {
    if let Some(s) = SCREEN.lock().unwrap().take() {
        s.release();
    }
}

/// The device's present parameters (D3DPRESENT_PARAMETERS, Direct3D 8) made windowed, its
/// window (or the focus window) a borderless window over the screen.
pub unsafe fn prepare(params: P, focus: P) {
    if angle().is_none() || params.is_null() {
        return;
    }
    let p = params as *mut u32;
    unsafe {
        let window = match *(p.add(6).cast::<usize>()) {
            0 => focus,
            hwnd => hwnd as P,
        };
        if *p.add(7) == 0 {
            log!("rotate: fullscreen {}x{} device made windowed", *p, *p.add(1));
        }
        *p.add(7) = 1; // Windowed
        *p.add(11) = 0; // FullScreen_RefreshRateInHz
        *p.add(12) = 0; // FullScreen_PresentationInterval
        if *p.add(2) == 0 {
            *p.add(2) = D3DFMT_X8R8G8B8;
        }
        cover_screen(window);
    }
}

/// `hwnd` as a borderless window covering the primary screen.
unsafe fn cover_screen(hwnd: P) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetSystemMetrics, GetWindowLongW, HWND_TOP, SM_CXSCREEN, SM_CYSCREEN, SWP_FRAMECHANGED, SWP_SHOWWINDOW,
        SetWindowLongW, SetWindowPos, WS_CAPTION, WS_POPUP, WS_THICKFRAME,
    };
    if hwnd.is_null() {
        return;
    }
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(hwnd, GWL_STYLE, ((style & !(WS_CAPTION | WS_THICKFRAME)) | WS_POPUP) as i32);
        SetWindowPos(hwnd, HWND_TOP, 0, 0, w, h, SWP_SHOWWINDOW | SWP_FRAMECHANGED);
    }
}

/// The largest centered `aw`:`ah` rectangle of a `cw`x`ch` area.
fn fit(cw: i32, ch: i32, aw: u32, ah: u32) -> [i32; 4] {
    let (aw, ah) = (aw.max(1) as i64, ah.max(1) as i64);
    let (w, h) = if cw as i64 * ah > ch as i64 * aw { ((ch as i64 * aw / ah) as i32, ch) } else { (cw, (cw as i64 * ah / aw) as i32) };
    let (x, y) = ((cw - w) / 2, (ch - h) / 2);
    [x, y, x + w, y + h]
}

/// `WAL_BEZEL`'s image, whether it is an overlay (its center transparent: blended over the
/// picture; any other's colors are multiplied by its alpha, transparent parts black) and an
/// overlay's opening (the transparent run through its center, across and down; left, top,
/// right, bottom in its pixels): where the picture goes.
struct Bezel {
    image: crate::images_d3d11::Image,
    overlay: bool,
    hole: Option<[u32; 4]>,
}

fn bezel_image() -> Option<&'static Bezel> {
    static IMAGE: OnceLock<Option<Bezel>> = OnceLock::new();
    IMAGE
        .get_or_init(|| {
            let path = std::env::var("WAL_BEZEL").ok()?;
            let path = path.trim();
            if matches!(path, "" | "0" | "black") {
                return None;
            }
            match crate::images_d3d11::read_png(std::path::Path::new(path)) {
                Ok(mut image) => {
                    let (w, h) = (image.w, image.h);
                    let alpha = |x: u32, y: u32| image.bgra[((y * w + x) * 4 + 3) as usize];
                    let overlay = w > 0 && h > 0 && alpha(w / 2, h / 2) < 24;
                    let hole = overlay.then(|| {
                        let (cx, cy) = (w / 2, h / 2);
                        let left = (0..cx).rev().find(|&x| alpha(x, cy) >= 128).map_or(0, |x| x + 1);
                        let right = (cx..w).find(|&x| alpha(x, cy) >= 128).unwrap_or(w);
                        let top = (0..cy).rev().find(|&y| alpha(cx, y) >= 128).map_or(0, |y| y + 1);
                        let bottom = (cy..h).find(|&y| alpha(cx, y) >= 128).unwrap_or(h);
                        [left, top, right, bottom]
                    });
                    if !overlay {
                        for px in image.bgra.chunks_exact_mut(4) {
                            let a = px[3] as u32;
                            for c in &mut px[..3] {
                                *c = (*c as u32 * a / 255) as u8;
                            }
                            px[3] = 255;
                        }
                    }
                    match hole {
                        Some(o) => log!("rotate: bezel {path} ({w}x{h}, over the picture, its opening {}x{} at {},{})", o[2] - o[0], o[3] - o[1], o[0], o[1]),
                        None => log!("rotate: bezel {path} ({w}x{h}, behind the picture)"),
                    }
                    Some(Bezel { image, overlay, hole })
                }
                Err(e) => {
                    log!("rotate: bezel {e}");
                    None
                }
            }
        })
        .as_ref()
}

/// The bezel's and the turned `pw`x`ph` picture's rectangles on the `cw`x`ch` screen, at any
/// resolution and without bands: the bezel scaled to the screen's height (its aspect kept; its
/// sides cut off by a narrower screen, 16:10 or 4:3, black beyond them on a wider one), its
/// opening centered across, and the picture fitted in the opening; scaled down to the screen's
/// width where the opening would be wider (a portrait screen). Without a bezel the picture is
/// fitted to the screen.
fn layout(cw: i32, ch: i32, pw: u32, ph: u32, with_bezel: bool) -> ([i32; 4], [i32; 4]) {
    let screen = [0, 0, cw, ch];
    let Some(bezel) = bezel_image().filter(|_| with_bezel) else { return (screen, fit(cw, ch, ph, pw)) };
    let (bw, bh) = (bezel.image.w.max(1) as f64, bezel.image.h.max(1) as f64);
    let hole = bezel.hole.unwrap_or([0, 0, bezel.image.w, bezel.image.h]).map(|v| v as f64);
    let scale = (ch as f64 / bh).min(cw as f64 / (hole[2] - hole[0]).max(1.0));
    let x = cw as f64 / 2.0 - (hole[0] + hole[2]) / 2.0 * scale;
    let y = (ch as f64 - bh * scale) / 2.0;
    let at = |v: f64, o: f64| (o + v * scale).round() as i32;
    let rect = [at(0.0, x), at(0.0, y), at(bw, x), at(bh, y)];
    let opening = if bezel.hole.is_some() { [at(hole[0], x), at(hole[1], y), at(hole[2], x), at(hole[3], y)] } else { screen };
    let r = fit(opening[2] - opening[0], opening[3] - opening[1], ph, pw);
    (rect, [opening[0] + r[0], opening[1] + r[1], opening[0] + r[2], opening[1] + r[3]])
}

/// A managed texture holding the bezel's image.
fn make_bezel(dev: P) -> (P, (u32, u32)) {
    let Some(Bezel { image, .. }) = bezel_image() else { return (std::ptr::null_mut(), (0, 0)) };
    let mut tex = std::ptr::null_mut();
    if com!(dev, DEV_CREATE_TEXTURE, fn(u32, u32, u32, u32, u32, u32, *mut P) -> i32, image.w, image.h, 1, 0, D3DFMT_A8R8G8B8, D3DPOOL_MANAGED, &mut tex) < 0 {
        log!("rotate: bezel texture {}x{} failed", image.w, image.h);
        return (std::ptr::null_mut(), (0, 0));
    }
    #[repr(C)]
    struct Locked {
        pitch: i32,
        bits: *mut u8,
    }
    let mut locked = Locked { pitch: 0, bits: std::ptr::null_mut() };
    if com!(tex, TEX_LOCK_RECT, fn(u32, *mut Locked, P, u32) -> i32, 0, &mut locked, std::ptr::null_mut(), 0) < 0 {
        release(tex);
        return (std::ptr::null_mut(), (0, 0));
    }
    let row = image.w as usize * 4;
    for y in 0..image.h as usize {
        unsafe { std::ptr::copy_nonoverlapping(image.bgra[y * row..].as_ptr(), locked.bits.offset(y as isize * locked.pitch as isize), row) };
    }
    com!(tex, TEX_UNLOCK_RECT, fn(u32) -> i32, 0);
    (tex, (image.w, image.h))
}

/// A textured quad over `rect`, its corners (top left, top right, bottom left, bottom right)
/// taking the texture's `uv` corners.
fn quad(dev: P, rect: [i32; 4], uv: [[f32; 2]; 4]) -> bool {
    let [l, t, r, b] = rect.map(|v| v as f32 - 0.5);
    let corners = [[l, t], [r, t], [l, b], [r, b]];
    let mut v = [[0f32; 6]; 4];
    for i in 0..4 {
        v[i] = [corners[i][0], corners[i][1], 0.0, 1.0, uv[i][0], uv[i][1]];
    }
    com!(dev, DEV_DRAW_PRIMITIVE_UP, fn(u32, u32, *const f32, u32) -> i32, D3DPT_TRIANGLESTRIP, 2, v.as_ptr().cast(), 24) >= 0
}

/// The texture corners for the screen's corners (top left, top right, bottom left, bottom
/// right) turning the picture `angle` degrees clockwise.
fn turned(angle: u32) -> [[f32; 2]; 4] {
    if angle == 90 {
        // the picture's left edge on top
        [[0.0, 1.0], [0.0, 0.0], [1.0, 1.0], [1.0, 0.0]]
    } else {
        // its right edge on top
        [[1.0, 0.0], [1.0, 1.0], [0.0, 0.0], [0.0, 1.0]]
    }
}

/// Composes the screen and presents it: the `Present` result, `None` when not rotating (or
/// failing: the device's own `Present` then).
pub unsafe fn present(dev: P, window: P, device_window: P) -> Option<i32> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    let angle = angle()?;
    if FAILED.load(Ordering::Relaxed) {
        return None;
    }
    let hwnd = if window.is_null() { device_window } else { window };
    let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if hwnd.is_null() || unsafe { GetClientRect(hwnd, &mut client) } == 0 {
        return None;
    }
    let (cw, ch) = (client.right - client.left, client.bottom - client.top);
    if cw <= 0 || ch <= 0 {
        return None;
    }
    let mut back = std::ptr::null_mut();
    if com!(dev, DEV_GET_BACK_BUFFER, fn(u32, u32, *mut P) -> i32, 0, 0, &mut back) < 0 || back.is_null() {
        return None;
    }
    let mut d = SurfaceDesc::default();
    com!(back, SURF_GET_DESC, fn(*mut SurfaceDesc) -> i32, &mut d);

    let mut state = SCREEN.lock().unwrap();
    if state.as_ref().is_some_and(|s| s.device != dev as usize || s.window != hwnd as usize || s.size != (cw, ch) || s.picture != (d.width, d.height, d.format)) {
        state.take().unwrap().release();
    }
    if state.is_none() {
        // D3DPRESENT_PARAMETERS (8): the client size, discard, the game's window, windowed
        #[repr(C)]
        struct Params {
            width: u32,
            height: u32,
            format: u32,
            count: u32,
            multi: u32,
            swap: u32,
            window: P,
            windowed: i32,
            depth: i32,
            depth_format: u32,
            flags: u32,
            refresh: u32,
            interval: u32,
        }
        let mut params = Params { width: cw as u32, height: ch as u32, format: D3DFMT_X8R8G8B8, count: 1, multi: 0, swap: 1, window: hwnd, windowed: 1, depth: 0, depth_format: 0, flags: 0, refresh: 0, interval: 0 };
        let mut chain = std::ptr::null_mut();
        let hr = com!(dev, DEV_CREATE_ADDITIONAL_SWAP_CHAIN, fn(*mut Params, *mut P) -> i32, &mut params, &mut chain);
        let (mut texture, mut surface) = (std::ptr::null_mut(), std::ptr::null_mut());
        let ok = hr >= 0
            && !chain.is_null()
            && com!(dev, DEV_CREATE_TEXTURE, fn(u32, u32, u32, u32, u32, u32, *mut P) -> i32, d.width, d.height, 1, D3DUSAGE_RENDERTARGET, d.format, D3DPOOL_DEFAULT, &mut texture) >= 0
            && com!(texture, TEX_GET_SURFACE_LEVEL, fn(u32, *mut P) -> i32, 0, &mut surface) >= 0;
        let (bezel, _) = make_bezel(dev);
        let s = Screen { device: dev as usize, window: hwnd as usize, size: (cw, ch), chain: chain as usize, picture: (d.width, d.height, d.format), texture: texture as usize, surface: surface as usize, bezel: bezel as usize };
        let (_, rect) = layout(cw, ch, d.width, d.height, !bezel.is_null());
        log!(
            "rotate: {}x{} picture turned {angle} degrees into a {cw}x{ch} swap chain ({hr:#x}): {}x{} at {},{}",
            d.width, d.height, rect[2] - rect[0], rect[3] - rect[1], rect[0], rect[1]
        );
        if !ok {
            log!("rotate: resources failed, the game's own picture");
            s.release();
            FAILED.store(true, Ordering::Relaxed);
            release(back);
            return None;
        }
        *state = Some(s);
    }
    let s = state.as_ref().unwrap();
    let (chain, texture, surface, bezel, (pw, ph, _)) = (s.chain as P, s.texture as P, s.surface as P, s.bezel as P, s.picture);
    drop(state);

    let copied = com!(dev, DEV_COPY_RECTS, fn(P, P, u32, P, P) -> i32, back, std::ptr::null_mut(), 0, surface, std::ptr::null_mut()) >= 0;
    release(back);
    if !copied {
        return None;
    }
    let mut target = std::ptr::null_mut();
    if com!(chain, CHAIN_GET_BACK_BUFFER, fn(u32, u32, *mut P) -> i32, 0, 0, &mut target) < 0 || target.is_null() {
        return None;
    }
    let mut block = 0u32;
    if com!(dev, DEV_CREATE_STATE_BLOCK, fn(u32, *mut u32) -> i32, 1, &mut block) < 0 {
        release(target);
        return None;
    }
    let (mut old_target, mut old_depth) = (std::ptr::null_mut(), std::ptr::null_mut());
    com!(dev, DEV_GET_RENDER_TARGET, fn(*mut P) -> i32, &mut old_target);
    com!(dev, DEV_GET_DEPTH_STENCIL, fn(*mut P) -> i32, &mut old_depth);
    com!(dev, DEV_SET_RENDER_TARGET, fn(P, P) -> i32, target, std::ptr::null_mut());
    let drawn = if com!(dev, DEV_BEGIN_SCENE, fn() -> i32) >= 0 {
        let viewport = [0, 0, cw as u32, ch as u32, 0f32.to_bits(), 1f32.to_bits()];
        com!(dev, DEV_SET_VIEWPORT, fn(*const u32) -> i32, viewport.as_ptr());
        // Z, alpha test / blend, fog, lighting, stencil off; no culling; all channels written
        for (key, value) in [(7, 0), (14, 0), (15, 0), (27, 0), (28, 0), (52, 0), (137, 0), (22, 1), (168, 15)] {
            com!(dev, DEV_SET_RENDER_STATE, fn(u32, u32) -> i32, key, value);
        }
        com!(dev, DEV_CLEAR, fn(u32, *const i32, u32, u32, f32, u32) -> i32, 0, std::ptr::null(), D3DCLEAR_TARGET, 0xff00_0000, 1.0, 0);
        com!(dev, DEV_SET_VERTEX_SHADER, fn(u32) -> i32, D3DFVF_XYZRHW_TEX1);
        com!(dev, DEV_SET_PIXEL_SHADER, fn(u32) -> i32, 0);
        // stage 0: the texture's color, linear filtering, clamped; stage 1 off
        for (key, value) in [(1, 2), (2, 2), (4, 2), (5, 2), (13, 3), (14, 3), (16, 2), (17, 2), (11, 0)] {
            com!(dev, DEV_SET_TEXTURE_STAGE_STATE, fn(u32, u32, u32) -> i32, 0, key, value);
        }
        com!(dev, DEV_SET_TEXTURE_STAGE_STATE, fn(u32, u32, u32) -> i32, 1, 1, 1);
        com!(dev, DEV_SET_TEXTURE, fn(u32, P) -> i32, 1, std::ptr::null_mut());
        const STRAIGHT: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
        let overlay = bezel_image().is_some_and(|b| b.overlay);
        let (bezel_rect, picture_rect) = layout(cw, ch, pw, ph, !bezel.is_null());
        if !bezel.is_null() && !overlay {
            com!(dev, DEV_SET_TEXTURE, fn(u32, P) -> i32, 0, bezel);
            quad(dev, bezel_rect, STRAIGHT);
        }
        com!(dev, DEV_SET_TEXTURE, fn(u32, P) -> i32, 0, texture);
        let ok = quad(dev, picture_rect, turned(angle));
        if !bezel.is_null() && overlay {
            // alpha blending (source alpha, inverse source alpha), the texture's alpha
            for (key, value) in [(27, 1), (19, 5), (20, 6)] {
                com!(dev, DEV_SET_RENDER_STATE, fn(u32, u32) -> i32, key, value);
            }
            com!(dev, DEV_SET_TEXTURE_STAGE_STATE, fn(u32, u32, u32) -> i32, 0, 4, 2);
            com!(dev, DEV_SET_TEXTURE_STAGE_STATE, fn(u32, u32, u32) -> i32, 0, 5, 2);
            com!(dev, DEV_SET_TEXTURE, fn(u32, P) -> i32, 0, bezel);
            quad(dev, bezel_rect, STRAIGHT);
        }
        com!(dev, DEV_END_SCENE, fn() -> i32);
        ok
    } else {
        false
    };
    com!(dev, DEV_SET_RENDER_TARGET, fn(P, P) -> i32, old_target, old_depth);
    com!(dev, DEV_APPLY_STATE_BLOCK, fn(u32) -> i32, block);
    com!(dev, DEV_DELETE_STATE_BLOCK, fn(u32) -> i32, block);
    release(old_target);
    release(old_depth);
    release(target);
    if !drawn {
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            log!("rotate: drawing failed");
        }
    }
    let null = std::ptr::null_mut::<c_void>();
    Some(com!(chain, CHAIN_PRESENT, fn(P, P, P, P) -> i32, null, null, null, null))
}

