//! A vertical game turned upright on a landscape screen (Direct3D 9): `WAL_ROTATE`, `WAL_BEZEL`
//! (rotate.rs), as rotate_d3d8.rs.
//!
//! The device is made windowed (its back buffer the game's size), its window a borderless one
//! over the whole screen. At each `Present` the back buffer is copied (`StretchRect`, which also
//! resolves a multisampled one) into a texture and drawn turned (and the bezel) in a
//! screen-sized additional swap chain of that window, presented instead of the device.
//!
//! The game's state is saved in a state block and restored after drawing, its render target
//! and depth surface too.
//!
//! The same composition shows a cabinet's several screens drawn in one picture
//! (`WAL_D3D9_SCREENS`, see [`Screens`]): the back buffer made the cabinet's size, its screens'
//! rectangles drawn side by side or stacked (`WAL_D3D9_SCREENS_LAYOUT`), each upright, and the
//! bezel around them.
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::log;
use crate::rotate::{Bezel, angle, bezel_image, cover_screen, layout, turned};

type P = *mut c_void;

macro_rules! com {
    ($obj:expr,$slot:expr,fn($($t:ty),*)->$ret:ty $(,$arg:expr)*) => {{
        let obj=$obj;
        let f:unsafe extern "system" fn(P $(,$t)*)->$ret=unsafe { std::mem::transmute(*(*(obj as *const *const usize)).add($slot)) };
        unsafe { f(obj $(,$arg)*) }
    }};
}

// IDirect3DDevice9
const DEV_CREATE_ADDITIONAL_SWAP_CHAIN: usize = 13;
const DEV_GET_BACK_BUFFER: usize = 18;
const DEV_CREATE_TEXTURE: usize = 23;
const DEV_STRETCH_RECT: usize = 34;
const DEV_SET_RENDER_TARGET: usize = 37;
const DEV_GET_RENDER_TARGET: usize = 38;
const DEV_SET_DEPTH_STENCIL: usize = 39;
const DEV_GET_DEPTH_STENCIL: usize = 40;
const DEV_BEGIN_SCENE: usize = 41;
const DEV_END_SCENE: usize = 42;
const DEV_CLEAR: usize = 43;
const DEV_SET_VIEWPORT: usize = 47;
const DEV_SET_RENDER_STATE: usize = 57;
const DEV_CREATE_STATE_BLOCK: usize = 59;
const DEV_SET_TEXTURE: usize = 65;
const DEV_SET_TEXTURE_STAGE_STATE: usize = 67;
const DEV_SET_SAMPLER_STATE: usize = 69;
const DEV_DRAW_PRIMITIVE_UP: usize = 83;
const DEV_SET_FVF: usize = 89;
const DEV_SET_VERTEX_SHADER: usize = 92;
const DEV_SET_PIXEL_SHADER: usize = 107;
// IDirect3DStateBlock9
const BLOCK_APPLY: usize = 5;
// IDirect3DSwapChain9
const CHAIN_GET_BACK_BUFFER: usize = 5;
// IDirect3DSurface9 / IDirect3DTexture9
const SURF_GET_DESC: usize = 12;
const TEX_GET_SURFACE_LEVEL: usize = 18;
const TEX_LOCK_RECT: usize = 19;
const TEX_UNLOCK_RECT: usize = 20;

const D3DFMT_A8R8G8B8: u32 = 21;
const D3DFMT_X8R8G8B8: u32 = 22;
const D3DUSAGE_RENDERTARGET: u32 = 1;
const D3DPOOL_DEFAULT: u32 = 0;
const D3DPOOL_MANAGED: u32 = 1;
const D3DFVF_XYZRHW_TEX1: u32 = 0x104;
const D3DPT_TRIANGLESTRIP: u32 = 5;
const D3DCLEAR_TARGET: u32 = 1;
const D3DTEXF_LINEAR: u32 = 2;
const D3DSBT_ALL: u32 = 1;

fn release(p: P) {
    if !p.is_null() {
        com!(p, 2, fn() -> u32);
    }
}

/// D3DSURFACE_DESC (9).
#[repr(C)]
#[derive(Default)]
struct SurfaceDesc {
    format: u32,
    kind: u32,
    usage: u32,
    pool: u32,
    multisample: u32,
    quality: u32,
    width: u32,
    height: u32,
}

/// The device's resources: the swap chain (its window and size), the copy of the back buffer
/// (its size) and the bezel's texture.
struct Screen {
    device: usize,
    window: usize,
    size: (i32, i32),
    chain: usize,
    picture: (u32, u32),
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

/// `WAL_D3D9_SCREENS=<w>x<h>;<x>,<y>,<w>,<h>[,180];...`: a cabinet's screens drawn in one
/// `<w>`x`<h>` picture (Mushiking Battle's 1024x1536 desktop: the top monitor's 1024x768 above
/// the bottom one's, drawn upside down as its monitor is mounted: `1024x1536;0,0,1024,768;
/// 0,768,1024,768,180`). Each screen is a rectangle of the picture, `180` turning it upright.
/// `WAL_D3D9_SCREENS_LAYOUT`: `side` (default: side by side, the first on the left), `stacked`
/// (the first on top: with `WAL_BEZEL`, as the cabinet), or `1` / `2` .. (that screen alone).
pub struct Screens {
    pub size: (u32, u32),
    pub views: Vec<([u32; 4], bool)>,
    pub layout: ScreensLayout,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScreensLayout {
    Side,
    Stacked,
    Single(usize),
}

pub fn screens() -> Option<&'static Screens> {
    static SCREENS: std::sync::OnceLock<Option<Screens>> = std::sync::OnceLock::new();
    SCREENS
        .get_or_init(|| {
            let spec = std::env::var("WAL_D3D9_SCREENS").ok()?;
            let mut parts = spec.split(';').map(str::trim).filter(|p| !p.is_empty());
            let (w, h) = parts.next()?.split_once('x')?;
            let size = (w.trim().parse().ok()?, h.trim().parse().ok()?);
            let views: Vec<([u32; 4], bool)> = parts
                .filter_map(|v| {
                    let n: Vec<u32> = v.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                    (n.len() >= 4).then(|| ([n[0], n[1], n[2], n[3]], n.get(4) == Some(&180)))
                })
                .collect();
            if views.is_empty() {
                return None;
            }
            let layout = match std::env::var("WAL_D3D9_SCREENS_LAYOUT").unwrap_or_default().trim() {
                "stacked" => ScreensLayout::Stacked,
                n if n.parse::<usize>().is_ok_and(|n| (1..=views.len()).contains(&n)) => ScreensLayout::Single(n.parse::<usize>().unwrap() - 1),
                _ => ScreensLayout::Side,
            };
            log!("screens: {}x{} picture, {} screens, {layout:?}", size.0, size.1, views.len());
            Some(Screens { size, views, layout })
        })
        .as_ref()
}

impl Screens {
    /// The composed picture's size and each shown screen's index and place in it.
    fn arrangement(&self) -> ((u32, u32), Vec<(usize, [u32; 4])>) {
        let mut placed = Vec::new();
        let (mut w, mut h) = (0, 0);
        for (i, (r, _)) in self.views.iter().enumerate() {
            match self.layout {
                ScreensLayout::Side => {
                    placed.push((i, [w, 0, r[2], r[3]]));
                    w += r[2];
                    h = h.max(r[3]);
                }
                ScreensLayout::Stacked => {
                    placed.push((i, [0, h, r[2], r[3]]));
                    h += r[3];
                    w = w.max(r[2]);
                }
                ScreensLayout::Single(n) if n == i => {
                    placed.push((i, [0, 0, r[2], r[3]]));
                    (w, h) = (r[2], r[3]);
                }
                ScreensLayout::Single(_) => {}
            }
        }
        ((w.max(1), h.max(1)), placed)
    }
}

static COMPOSED_OVERLAY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A payload's drawing over the whole composed window (the screens and the bezel: Mushiking
/// Battle's card binder), called with the device and the window's swap chain back buffer once
/// the picture is composed (`d3d9_quads::draw_on`).
pub fn set_composed_overlay(draw: unsafe fn(P, P)) {
    COMPOSED_OVERLAY.store(draw as usize, Ordering::Relaxed);
}

/// Where the screens were drawn last: the window's client size and each shown screen's index
/// and rectangle (left, top, right, bottom) in it.
static PLACED: Mutex<((i32, i32), Vec<(usize, [i32; 4])>)> = Mutex::new(((0, 0), Vec::new()));

/// The screen under a point of the window (`x`, `y` from 0 to 1 across its client area): its
/// index and the point on it (0 to 1, as the player sees it: upright).
pub fn screen_at(x: f32, y: f32) -> Option<(usize, f32, f32)> {
    let placed = PLACED.lock().unwrap();
    let ((cw, ch), rects) = &*placed;
    let (px, py) = (x * *cw as f32, y * *ch as f32);
    rects.iter().find_map(|&(i, r)| {
        let (w, h) = ((r[2] - r[0]).max(1) as f32, (r[3] - r[1]).max(1) as f32);
        let (u, v) = ((px - r[0] as f32) / w, (py - r[1] as f32) / h);
        ((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)).then_some((i, u, v))
    })
}
static FAILED: AtomicBool = AtomicBool::new(false);

/// Everything released (before a device `Reset`: the swap chain and texture are default-pool).
pub fn reset() {
    if let Some(s) = SCREEN.lock().unwrap().take() {
        s.release();
    }
}

/// The device's present parameters (D3DPRESENT_PARAMETERS, Direct3D 9) made windowed, its
/// window (or the focus window) a borderless window over the screen.
pub unsafe fn prepare(params: P, focus: P) {
    if (angle().is_none() && screens().is_none()) || params.is_null() {
        return;
    }
    let p = params as *mut u32;
    unsafe {
        if let Some(s) = screens() {
            if (*p, *p.add(1)) != s.size {
                log!("screens: {}x{} back buffer made {}x{}", *p, *p.add(1), s.size.0, s.size.1);
            }
            (*p, *p.add(1)) = s.size;
        }
        let window = match *(p.add(7).cast::<usize>()) {
            0 => focus,
            hwnd => hwnd as P,
        };
        if *p.add(8) == 0 {
            log!("rotate: fullscreen {}x{} device made windowed", *p, *p.add(1));
        }
        *p.add(8) = 1; // Windowed
        *p.add(12) = 0; // FullScreen_RefreshRateInHz
        if *p.add(2) == 0 {
            *p.add(2) = D3DFMT_X8R8G8B8;
        }
        cover_screen(window);
    }
}

/// A managed texture holding the bezel's image.
fn make_bezel(dev: P) -> P {
    // (a cabinet's screens: around the stacked ones only, as on the cabinet)
    if screens().is_some_and(|s| s.layout != ScreensLayout::Stacked) {
        return std::ptr::null_mut();
    }
    let Some(Bezel { image, .. }) = bezel_image() else { return std::ptr::null_mut() };
    let mut tex = std::ptr::null_mut();
    if com!(dev, DEV_CREATE_TEXTURE, fn(u32, u32, u32, u32, u32, u32, *mut P, P) -> i32, image.w, image.h, 1, 0, D3DFMT_A8R8G8B8, D3DPOOL_MANAGED, &mut tex, std::ptr::null_mut()) < 0 {
        log!("rotate: bezel texture {}x{} failed", image.w, image.h);
        return std::ptr::null_mut();
    }
    #[repr(C)]
    struct Locked {
        pitch: i32,
        bits: *mut u8,
    }
    let mut locked = Locked { pitch: 0, bits: std::ptr::null_mut() };
    if com!(tex, TEX_LOCK_RECT, fn(u32, *mut Locked, P, u32) -> i32, 0, &mut locked, std::ptr::null_mut(), 0) < 0 {
        release(tex);
        return std::ptr::null_mut();
    }
    let row = image.w as usize * 4;
    for y in 0..image.h as usize {
        unsafe { std::ptr::copy_nonoverlapping(image.bgra[y * row..].as_ptr(), locked.bits.offset(y as isize * locked.pitch as isize), row) };
    }
    com!(tex, TEX_UNLOCK_RECT, fn(u32) -> i32, 0);
    tex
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

/// Composes the screen: the swap chain to present (screenshot.rs `present_overlay`), `None`
/// when not rotating (or failing: the device's own `Present` then).
pub unsafe fn compose(dev: P, window: P, device_window: P) -> Option<P> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    let screens = screens();
    let angle = if screens.is_some() { 0 } else { angle()? };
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
    if com!(dev, DEV_GET_BACK_BUFFER, fn(u32, u32, u32, *mut P) -> i32, 0, 0, 0, &mut back) < 0 || back.is_null() {
        return None;
    }
    let mut d = SurfaceDesc::default();
    com!(back, SURF_GET_DESC, fn(*mut SurfaceDesc) -> i32, &mut d);

    let mut state = SCREEN.lock().unwrap();
    if state.as_ref().is_some_and(|s| s.device != dev as usize || s.window != hwnd as usize || s.size != (cw, ch) || s.picture != (d.width, d.height)) {
        state.take().unwrap().release();
    }
    if state.is_none() {
        // D3DPRESENT_PARAMETERS (9): the client size, discard, the game's window, windowed
        #[repr(C)]
        struct Params {
            width: u32,
            height: u32,
            format: u32,
            count: u32,
            multi: u32,
            quality: u32,
            swap: u32,
            window: P,
            windowed: i32,
            depth: i32,
            depth_format: u32,
            flags: u32,
            refresh: u32,
            interval: u32,
        }
        let mut params = Params { width: cw as u32, height: ch as u32, format: D3DFMT_X8R8G8B8, count: 1, multi: 0, quality: 0, swap: 1, window: hwnd, windowed: 1, depth: 0, depth_format: 0, flags: 0, refresh: 0, interval: 0 };
        let mut chain = std::ptr::null_mut();
        let hr = com!(dev, DEV_CREATE_ADDITIONAL_SWAP_CHAIN, fn(*mut Params, *mut P) -> i32, &mut params, &mut chain);
        let (mut texture, mut surface) = (std::ptr::null_mut(), std::ptr::null_mut());
        let ok = hr >= 0
            && !chain.is_null()
            && com!(dev, DEV_CREATE_TEXTURE, fn(u32, u32, u32, u32, u32, u32, *mut P, P) -> i32, d.width, d.height, 1, D3DUSAGE_RENDERTARGET, D3DFMT_X8R8G8B8, D3DPOOL_DEFAULT, &mut texture, std::ptr::null_mut()) >= 0
            && com!(texture, TEX_GET_SURFACE_LEVEL, fn(u32, *mut P) -> i32, 0, &mut surface) >= 0;
        let bezel = make_bezel(dev);
        let s = Screen { device: dev as usize, window: hwnd as usize, size: (cw, ch), chain: chain as usize, picture: (d.width, d.height), texture: texture as usize, surface: surface as usize, bezel: bezel as usize };
        if let Some(screens) = screens {
            let ((aw, ah), _) = screens.arrangement();
            let (_, rect) = layout(cw, ch, ah, aw, !bezel.is_null());
            log!(
                "screens: {}x{} picture's screens into a {cw}x{ch} swap chain ({hr:#x}): {}x{} at {},{}",
                d.width, d.height, rect[2] - rect[0], rect[3] - rect[1], rect[0], rect[1]
            );
        } else {
            let (_, rect) = layout(cw, ch, d.width, d.height, !bezel.is_null());
            log!(
                "rotate: {}x{} picture turned {angle} degrees into a {cw}x{ch} swap chain ({hr:#x}): {}x{} at {},{}",
                d.width, d.height, rect[2] - rect[0], rect[3] - rect[1], rect[0], rect[1]
            );
        }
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
    let (chain, texture, surface, bezel, (pw, ph)) = (s.chain as P, s.texture as P, s.surface as P, s.bezel as P, s.picture);
    drop(state);

    let null = std::ptr::null_mut::<c_void>();
    let copied = com!(dev, DEV_STRETCH_RECT, fn(P, P, P, P, u32) -> i32, back, null, surface, null, D3DTEXF_LINEAR) >= 0;
    release(back);
    if !copied {
        return None;
    }
    let mut target = std::ptr::null_mut();
    if com!(chain, CHAIN_GET_BACK_BUFFER, fn(u32, u32, *mut P) -> i32, 0, 0, &mut target) < 0 || target.is_null() {
        return None;
    }
    let mut block = std::ptr::null_mut();
    if com!(dev, DEV_CREATE_STATE_BLOCK, fn(u32, *mut P) -> i32, D3DSBT_ALL, &mut block) < 0 || block.is_null() {
        release(target);
        return None;
    }
    let (mut old_target, mut old_depth) = (std::ptr::null_mut(), std::ptr::null_mut());
    com!(dev, DEV_GET_RENDER_TARGET, fn(u32, *mut P) -> i32, 0, &mut old_target);
    com!(dev, DEV_GET_DEPTH_STENCIL, fn(*mut P) -> i32, &mut old_depth);
    com!(dev, DEV_SET_RENDER_TARGET, fn(u32, P) -> i32, 0, target);
    com!(dev, DEV_SET_DEPTH_STENCIL, fn(P) -> i32, null);
    let drawn = if com!(dev, DEV_BEGIN_SCENE, fn() -> i32) >= 0 {
        let viewport = [0, 0, cw as u32, ch as u32, 0f32.to_bits(), 1f32.to_bits()];
        com!(dev, DEV_SET_VIEWPORT, fn(*const u32) -> i32, viewport.as_ptr());
        // Z, alpha test / blend (separate alpha too), fog, lighting, stencil, scissor, sRGB writes
        // off; no culling;
        // all channels written
        for (key, value) in [(7, 0), (14, 0), (15, 0), (27, 0), (28, 0), (52, 0), (137, 0), (171, 0), (174, 0), (194, 0), (22, 1), (168, 15)] {
            com!(dev, DEV_SET_RENDER_STATE, fn(u32, u32) -> i32, key, value);
        }
        com!(dev, DEV_CLEAR, fn(u32, *const i32, u32, u32, f32, u32) -> i32, 0, std::ptr::null(), D3DCLEAR_TARGET, 0xff00_0000, 1.0, 0);
        com!(dev, DEV_SET_VERTEX_SHADER, fn(P) -> i32, null);
        com!(dev, DEV_SET_PIXEL_SHADER, fn(P) -> i32, null);
        com!(dev, DEV_SET_FVF, fn(u32) -> i32, D3DFVF_XYZRHW_TEX1);
        // stage 0: the texture's color and alpha, its coordinates; stage 1 off
        for (key, value) in [(1, 2), (2, 2), (4, 2), (5, 2), (11, 0), (24, 0)] {
            com!(dev, DEV_SET_TEXTURE_STAGE_STATE, fn(u32, u32, u32) -> i32, 0, key, value);
        }
        com!(dev, DEV_SET_TEXTURE_STAGE_STATE, fn(u32, u32, u32) -> i32, 1, 1, 1);
        com!(dev, DEV_SET_TEXTURE, fn(u32, P) -> i32, 1, null);
        // sampler 0: clamped, linear filtering, no mipmaps, no sRGB
        for (key, value) in [(1, 3), (2, 3), (5, 2), (6, 2), (7, 0), (11, 0)] {
            com!(dev, DEV_SET_SAMPLER_STATE, fn(u32, u32, u32) -> i32, 0, key, value);
        }
        const STRAIGHT: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
        let overlay = bezel_image().is_some_and(|b| b.overlay);
        let arrangement = screens.map(|s| s.arrangement());
        let (bezel_rect, picture_rect) = match &arrangement {
            Some(((aw, ah), _)) => layout(cw, ch, *ah, *aw, !bezel.is_null()),
            None => layout(cw, ch, pw, ph, !bezel.is_null()),
        };
        if !bezel.is_null() && !overlay {
            com!(dev, DEV_SET_TEXTURE, fn(u32, P) -> i32, 0, bezel);
            quad(dev, bezel_rect, STRAIGHT);
        }
        com!(dev, DEV_SET_TEXTURE, fn(u32, P) -> i32, 0, texture);
        let ok = match (&arrangement, screens) {
            (Some(((aw, ah), placed)), Some(screens)) => {
                // each screen's part of the composed picture's rectangle
                let (rw, rh) = ((picture_rect[2] - picture_rect[0]) as f32, (picture_rect[3] - picture_rect[1]) as f32);
                let mut drawn = Vec::new();
                let mut ok = true;
                for &(i, at) in placed {
                    let rect = [
                        picture_rect[0] + (at[0] as f32 * rw / *aw as f32).round() as i32,
                        picture_rect[1] + (at[1] as f32 * rh / *ah as f32).round() as i32,
                        picture_rect[0] + ((at[0] + at[2]) as f32 * rw / *aw as f32).round() as i32,
                        picture_rect[1] + ((at[1] + at[3]) as f32 * rh / *ah as f32).round() as i32,
                    ];
                    let ([x, y, w, h], upside_down) = screens.views[i];
                    let (u0, v0, u1, v1) = (x as f32 / pw as f32, y as f32 / ph as f32, (x + w) as f32 / pw as f32, (y + h) as f32 / ph as f32);
                    let uv = if upside_down { [[u1, v1], [u0, v1], [u1, v0], [u0, v0]] } else { [[u0, v0], [u1, v0], [u0, v1], [u1, v1]] };
                    ok &= quad(dev, rect, uv);
                    drawn.push((i, rect));
                }
                *PLACED.lock().unwrap() = ((cw, ch), drawn);
                ok
            }
            _ => quad(dev, picture_rect, turned(angle)),
        };
        if !bezel.is_null() && overlay {
            // alpha blending (source alpha, inverse source alpha)
            for (key, value) in [(27, 1), (19, 5), (20, 6)] {
                com!(dev, DEV_SET_RENDER_STATE, fn(u32, u32) -> i32, key, value);
            }
            com!(dev, DEV_SET_TEXTURE, fn(u32, P) -> i32, 0, bezel);
            quad(dev, bezel_rect, STRAIGHT);
        }
        com!(dev, DEV_END_SCENE, fn() -> i32);
        ok
    } else {
        false
    };
    com!(dev, DEV_SET_RENDER_TARGET, fn(u32, P) -> i32, 0, old_target);
    com!(dev, DEV_SET_DEPTH_STENCIL, fn(P) -> i32, old_depth);
    com!(block, BLOCK_APPLY, fn() -> i32);
    release(block);
    release(old_target);
    release(old_depth);
    // a payload's picture over the whole composed window (`set_composed_overlay`)
    let overlay = COMPOSED_OVERLAY.load(Ordering::Relaxed);
    if drawn && overlay != 0 {
        unsafe {
            let overlay: unsafe fn(P, P) = std::mem::transmute(overlay);
            overlay(dev, target);
        }
    }
    release(target);
    if !drawn {
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            log!("rotate: drawing failed");
        }
    }
    Some(chain)
}
