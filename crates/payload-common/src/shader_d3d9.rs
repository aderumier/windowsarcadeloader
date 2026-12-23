//! The `shader` chain in Direct3D 9: the letterbox (`screenshot.rs`) draws the game's back
//! buffer into its window-sized swap chain through these passes instead of `StretchRect`.
//!
//! The back buffer (its source rectangle) is copied to a render target texture of its size, each
//! pass draws a quad (vs_3_0 / ps_3_0, compiled once by `d3dcompiler_47.dll`) into a texture of
//! the picture's size, the last one into the letterbox's back buffer at the picture's place. The
//! game's states are saved in a state block and restored, its render target and depth buffer
//! too. Any failure (no compiler, ps_3_0 refused) falls back to the letterbox's `StretchRect`.
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::OnceLock;

use crate::log;

type P = *mut c_void;
type HRESULT = i32;

const DEV_CREATE_TEXTURE: usize = 23;
const DEV_STRETCH_RECT: usize = 34;
const DEV_SET_RENDER_TARGET: usize = 37;
const DEV_GET_RENDER_TARGET: usize = 38;
const DEV_SET_DEPTH_STENCIL: usize = 39;
const DEV_GET_DEPTH_STENCIL: usize = 40;
const DEV_BEGIN_SCENE: usize = 41;
const DEV_END_SCENE: usize = 42;
const DEV_SET_VIEWPORT: usize = 47;
const DEV_SET_RENDER_STATE: usize = 57;
const DEV_SET_TEXTURE: usize = 65;
const DEV_SET_SAMPLER_STATE: usize = 69;
const DEV_DRAW_PRIMITIVE_UP: usize = 83;
const DEV_SET_FVF: usize = 89;
const DEV_CREATE_VERTEX_SHADER: usize = 91;
const DEV_SET_VERTEX_SHADER: usize = 92;
const DEV_CREATE_PIXEL_SHADER: usize = 106;
const DEV_SET_PIXEL_SHADER: usize = 107;
const DEV_SET_PIXEL_SHADER_CONSTANT_F: usize = 109;
const SURF_GET_DESC: usize = 12;
const TEX_GET_SURFACE_LEVEL: usize = 18;
const SB_CAPTURE: usize = 4;
const SB_APPLY: usize = 5;
const D3DFMT_A8R8G8B8: u32 = 21;
const D3DUSAGE_RENDERTARGET: u32 = 1;
const D3DPOOL_DEFAULT: u32 = 0;
const D3DTEXF_NONE: u32 = 0;
const D3DTEXF_POINT: u32 = 1;
const D3DTEXF_LINEAR: u32 = 2;
const D3DFVF_XYZW_TEX1: u32 = 0x4002 | 0x100;
const D3DPT_TRIANGLESTRIP: u32 = 5;

unsafe fn method(obj: P, slot: usize) -> usize {
    unsafe { *(*(obj as *const *const usize)).add(slot) }
}

unsafe fn release(obj: P) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(method(obj, 2)) };
        unsafe { f(obj) };
    }
}

/// The bytecode once compiled, `None` until then: compiled on a thread of its own (Wine's
/// compiler took 4 s, the game's frames held), the picture stretched meanwhile.
fn compiled() -> Option<&'static (Vec<u8>, Vec<Vec<u8>>)> {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            let _ = bytecode();
        });
    });
    CODE.get()?.as_ref()
}

static CODE: OnceLock<Option<(Vec<u8>, Vec<Vec<u8>>)>> = OnceLock::new();

/// The bytecode of the chain: one vertex shader, a pixel shader per pass (`None`: not compiled).
fn bytecode() -> Option<&'static (Vec<u8>, Vec<Vec<u8>>)> {
    CODE.get_or_init(|| {
        let passes = crate::shader::passes();
        let first = passes.first()?;
        let vs = crate::shader::compile(&crate::shader::hlsl(first, crate::shader::Api::D3D9), c"vs_main", c"vs_3_0")
            .map_err(|e| log!("shader: d3d9 vertex shader: {e}"))
            .ok()?;
        let mut ps = Vec::new();
        for pass in passes {
            match crate::shader::compile(&crate::shader::hlsl(pass, crate::shader::Api::D3D9), c"ps_main", c"ps_3_0") {
                Ok(code) => ps.push(code),
                Err(e) => {
                    log!("shader: d3d9 {}: {e}", pass.name);
                    return None;
                }
            }
        }
        log!("shader: d3d9 {} passes compiled", ps.len());
        Some((vs, ps))
    })
    .as_ref()
}

/// A render target texture and its surface.
struct Target {
    texture: usize,
    surface: usize,
    size: (u32, u32),
}

impl Target {
    unsafe fn new(dev: P, (w, h): (u32, u32)) -> Option<Target> {
        let create: unsafe extern "system" fn(P, u32, u32, u32, u32, u32, u32, *mut P, P) -> HRESULT = unsafe { std::mem::transmute(method(dev, DEV_CREATE_TEXTURE)) };
        let mut texture: P = std::ptr::null_mut();
        if unsafe { create(dev, w, h, 1, D3DUSAGE_RENDERTARGET, D3DFMT_A8R8G8B8, D3DPOOL_DEFAULT, &mut texture, std::ptr::null_mut()) } < 0 || texture.is_null() {
            return None;
        }
        let level: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = unsafe { std::mem::transmute(method(texture, TEX_GET_SURFACE_LEVEL)) };
        let mut surface: P = std::ptr::null_mut();
        if unsafe { level(texture, 0, &mut surface) } < 0 || surface.is_null() {
            unsafe { release(texture) };
            return None;
        }
        Some(Target { texture: texture as usize, surface: surface as usize, size: (w, h) })
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        unsafe {
            release(self.surface as P);
            release(self.texture as P);
        }
    }
}

/// The chain's objects on one device.
struct Resources {
    device: usize,
    vs: usize,
    ps: Vec<usize>,
    states: usize,
    source: Option<Target>,
    ping: Vec<Target>,
    frame: u32,
    logged: (u32, u32, u32, u32),
}

impl Drop for Resources {
    fn drop(&mut self) {
        self.source = None;
        self.ping.clear();
        unsafe {
            release(self.states as P);
            release(self.vs as P);
            for ps in &self.ps {
                release(*ps as P);
            }
        }
    }
}

unsafe impl Send for Resources {}

static RESOURCES: Mutex<Option<Resources>> = Mutex::new(None);
static FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Resources {
    unsafe fn new(dev: P) -> Option<Resources> {
        let (vs_code, ps_code) = bytecode()?;
        let create_vs: unsafe extern "system" fn(P, *const u8, *mut P) -> HRESULT = unsafe { std::mem::transmute(method(dev, DEV_CREATE_VERTEX_SHADER)) };
        let create_ps: unsafe extern "system" fn(P, *const u8, *mut P) -> HRESULT = unsafe { std::mem::transmute(method(dev, DEV_CREATE_PIXEL_SHADER)) };
        let mut r = Resources { device: dev as usize, vs: 0, ps: Vec::new(), states: 0, source: None, ping: Vec::new(), frame: 0, logged: (0, 0, 0, 0) };
        let mut vs: P = std::ptr::null_mut();
        let hr = unsafe { create_vs(dev, vs_code.as_ptr(), &mut vs) };
        if hr < 0 || vs.is_null() {
            log!("shader: d3d9 CreateVertexShader: {hr:#x}");
            return None;
        }
        r.vs = vs as usize;
        for code in ps_code {
            let mut ps: P = std::ptr::null_mut();
            let hr = unsafe { create_ps(dev, code.as_ptr(), &mut ps) };
            if hr < 0 || ps.is_null() {
                log!("shader: d3d9 CreatePixelShader: {hr:#x}");
                return None;
            }
            r.ps.push(ps as usize);
        }
        r.states = unsafe { crate::d3d9_quads::state_block(dev) } as usize;
        if r.states == 0 {
            log!("shader: d3d9 no state block");
            return None;
        }
        Some(r)
    }
}

/// The device's objects released (before its `Reset`: default pool textures).
pub fn reset() {
    *RESOURCES.lock().unwrap() = None;
}

/// Draws `back` (its `src` rectangle, null: all of it) into `target` at `rect` (left, top,
/// right, bottom) through the chain. False: nothing drawn (the caller stretches it itself).
pub unsafe fn draw(dev: P, back: P, src: *const i32, target: P, rect: [i32; 4]) -> bool {
    use std::sync::atomic::Ordering;
    if !crate::shader::active() || FAILED.load(Ordering::Relaxed) || unsafe { crate::d3d9_quads::lost(dev) } {
        return false;
    }
    let (rw, rh) = (rect[2] - rect[0], rect[3] - rect[1]);
    if rw <= 0 || rh <= 0 {
        return false;
    }
    let (rw, rh) = (rw as u32, rh as u32);
    let mut desc = [0u32; 8];
    let get_desc: unsafe extern "system" fn(P, *mut u32) -> HRESULT = unsafe { std::mem::transmute(method(back, SURF_GET_DESC)) };
    if unsafe { get_desc(back, desc.as_mut_ptr()) } < 0 {
        return false;
    }
    let (sw, sh) = if src.is_null() {
        (desc[6], desc[7])
    } else {
        let [l, t, r, b] = unsafe { std::ptr::read(src as *const [i32; 4]) };
        ((r - l).max(1) as u32, (b - t).max(1) as u32)
    };
    // still compiling: stretched meanwhile (a failed compile: FAILED below)
    if compiled().is_none() && CODE.get().is_none() {
        return false;
    }
    let mut guard = RESOURCES.lock().unwrap();
    if guard.as_ref().is_some_and(|r| r.device != dev as usize) {
        *guard = None;
    }
    if guard.is_none() {
        *guard = unsafe { Resources::new(dev) };
        if guard.is_none() {
            FAILED.store(true, Ordering::Relaxed);
            log!("shader: d3d9 chain off, the picture stretched");
            return false;
        }
    }
    let r = guard.as_mut().unwrap();
    let passes = r.ps.len();
    if r.source.as_ref().is_none_or(|t| t.size != (sw, sh)) {
        r.source = None;
        r.source = unsafe { Target::new(dev, (sw, sh)) };
    }
    let pings = if passes > 2 { 2 } else { passes - 1 };
    if r.ping.len() != pings || r.ping.first().is_some_and(|t| t.size != (rw, rh)) {
        r.ping.clear();
        for _ in 0..pings {
            match unsafe { Target::new(dev, (rw, rh)) } {
                Some(t) => r.ping.push(t),
                None => break,
            }
        }
    }
    if r.source.is_none() || r.ping.len() != pings {
        return false;
    }
    if r.logged != (sw, sh, rw, rh) {
        r.logged = (sw, sh, rw, rh);
        log!("shader: d3d9 {sw}x{sh} -> {rw}x{rh} at {},{}", rect[0], rect[1]);
    }
    r.frame = r.frame.wrapping_add(1);
    let r = &*r;
    let source = r.source.as_ref().unwrap();
    unsafe {
        let stretch: unsafe extern "system" fn(P, P, *const i32, P, *const i32, u32) -> HRESULT = std::mem::transmute(method(dev, DEV_STRETCH_RECT));
        if stretch(dev, back, src, source.surface as P, std::ptr::null(), D3DTEXF_NONE) < 0 {
            return false;
        }
        let states = r.states as P;
        let capture: unsafe extern "system" fn(P) -> HRESULT = std::mem::transmute(method(states, SB_CAPTURE));
        let apply: unsafe extern "system" fn(P) -> HRESULT = std::mem::transmute(method(states, SB_APPLY));
        let get_rt: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = std::mem::transmute(method(dev, DEV_GET_RENDER_TARGET));
        let set_rt: unsafe extern "system" fn(P, u32, P) -> HRESULT = std::mem::transmute(method(dev, DEV_SET_RENDER_TARGET));
        let get_ds: unsafe extern "system" fn(P, *mut P) -> HRESULT = std::mem::transmute(method(dev, DEV_GET_DEPTH_STENCIL));
        let set_ds: unsafe extern "system" fn(P, P) -> HRESULT = std::mem::transmute(method(dev, DEV_SET_DEPTH_STENCIL));
        let begin: unsafe extern "system" fn(P) -> HRESULT = std::mem::transmute(method(dev, DEV_BEGIN_SCENE));
        let end: unsafe extern "system" fn(P) -> HRESULT = std::mem::transmute(method(dev, DEV_END_SCENE));
        let rs: unsafe extern "system" fn(P, u32, u32) -> HRESULT = std::mem::transmute(method(dev, DEV_SET_RENDER_STATE));
        let ss: unsafe extern "system" fn(P, u32, u32, u32) -> HRESULT = std::mem::transmute(method(dev, DEV_SET_SAMPLER_STATE));
        let set_texture: unsafe extern "system" fn(P, u32, P) -> HRESULT = std::mem::transmute(method(dev, DEV_SET_TEXTURE));
        let set_viewport: unsafe extern "system" fn(P, *const u32) -> HRESULT = std::mem::transmute(method(dev, DEV_SET_VIEWPORT));
        let set_fvf: unsafe extern "system" fn(P, u32) -> HRESULT = std::mem::transmute(method(dev, DEV_SET_FVF));
        let set_vs: unsafe extern "system" fn(P, P) -> HRESULT = std::mem::transmute(method(dev, DEV_SET_VERTEX_SHADER));
        let set_ps: unsafe extern "system" fn(P, P) -> HRESULT = std::mem::transmute(method(dev, DEV_SET_PIXEL_SHADER));
        let set_constants: unsafe extern "system" fn(P, u32, *const f32, u32) -> HRESULT = std::mem::transmute(method(dev, DEV_SET_PIXEL_SHADER_CONSTANT_F));
        let draw_up: unsafe extern "system" fn(P, u32, u32, *const f32, u32) -> HRESULT = std::mem::transmute(method(dev, DEV_DRAW_PRIMITIVE_UP));

        capture(states);
        let (mut old_rt, mut old_ds): (P, P) = (std::ptr::null_mut(), std::ptr::null_mut());
        get_rt(dev, 0, &mut old_rt);
        get_ds(dev, &mut old_ds);
        set_ds(dev, std::ptr::null_mut());
        // ZENABLE, FILLMODE solid, ZWRITEENABLE, ALPHATESTENABLE, CULLMODE none,
        // ALPHABLENDENABLE, FOGENABLE, STENCILENABLE, CLIPPING, COLORWRITEENABLE,
        // SCISSORTESTENABLE, SRGBWRITEENABLE, COLORWRITEENABLE1..3
        for (state, value) in [(7, 0), (8, 3), (14, 0), (15, 0), (22, 1), (27, 0), (28, 0), (52, 0), (136, 1), (168, 0xF), (174, 0), (194, 0)] {
            rs(dev, state, value);
        }
        // s0 linear, s1 point: clamped, no mipmaps, no sRGB decoding
        for (sampler, filter) in [(0, D3DTEXF_LINEAR), (1, D3DTEXF_POINT)] {
            for (state, value) in [(1, 3), (2, 3), (5, filter), (6, filter), (7, 0), (11, 0)] {
                ss(dev, sampler, state, value);
            }
        }
        set_fvf(dev, D3DFVF_XYZW_TEX1);
        set_vs(dev, r.vs as P);
        begin(dev);
        let mut input = source;
        for (i, ps) in r.ps.iter().enumerate() {
            let last = i + 1 == passes;
            let out = if last { target } else { r.ping[i % 2].surface as P };
            set_rt(dev, 0, out);
            let viewport: [u32; 6] = if last { [rect[0] as u32, rect[1] as u32, rw, rh, 0, 1.0f32.to_bits()] } else { [0, 0, rw, rh, 0, 1.0f32.to_bits()] };
            set_viewport(dev, viewport.as_ptr());
            set_ps(dev, *ps as P);
            let c = crate::shader::constants(input.size, (sw, sh), (rw, rh), r.frame);
            set_constants(dev, 0, c.as_ptr(), 4);
            set_texture(dev, 0, input.texture as P);
            set_texture(dev, 1, input.texture as P);
            // the viewport's quad, Direct3D 9's half pixel offset: pixel centers on texel centers
            let (dx, dy) = (1.0 / rw as f32, 1.0 / rh as f32);
            let quad: [f32; 24] = [
                -1.0 - dx, 1.0 + dy, 0.0, 1.0, 0.0, 0.0, //
                1.0 - dx, 1.0 + dy, 0.0, 1.0, 1.0, 0.0, //
                -1.0 - dx, -1.0 + dy, 0.0, 1.0, 0.0, 1.0, //
                1.0 - dx, -1.0 + dy, 0.0, 1.0, 1.0, 1.0,
            ];
            draw_up(dev, D3DPT_TRIANGLESTRIP, 2, quad.as_ptr(), 24);
            set_texture(dev, 0, std::ptr::null_mut());
            set_texture(dev, 1, std::ptr::null_mut());
            if !last {
                input = &r.ping[i % 2];
            }
        }
        end(dev);
        set_rt(dev, 0, old_rt);
        set_ds(dev, old_ds);
        release(old_rt);
        release(old_ds);
        apply(states);
    }
    true
}
