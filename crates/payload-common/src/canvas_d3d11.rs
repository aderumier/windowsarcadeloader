//! A canvas drawn over a Direct3D 11 game's picture before each `Present`: the Direct3D 11
//! counterpart of `overlay_d3d8` (same [`Frame`] API, e.g. a `card_ui` canvas). The canvas is the
//! back buffer's size (BGRA, straight alpha), uploaded to a texture of its own when the payload
//! gives a new one, blended over the frame in a device context state of its own (the game's
//! pipeline state left untouched). Optionally one window's swap chain only ([`only_window`]).

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::log;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::core::GUID;

type P = *mut c_void;
type HRESULT = i32;

const IID_TEXTURE2D: GUID = GUID::from_u128(0x6f15aaf2_d208_4e89_9ab4_489535d34f9c);
const IID_DEVICE: GUID = GUID::from_u128(0xdb6f6ddb_ac77_4e88_8253_819df9bbf140);
const IID_DEVICE1: GUID = GUID::from_u128(0xa04bfb29_08ef_43d6_a49c_a9bdbdcbe686);
const IID_CONTEXT1: GUID = GUID::from_u128(0xbb2c6faa_b5fb_4082_8e6b_388b8cfa90e1);



pub use crate::overlay_d3d8::{Draw, Frame};

static DRAW: AtomicUsize = AtomicUsize::new(0);
static WINDOW: OnceLock<fn() -> Option<usize>> = OnceLock::new();

/// Draws `draw`'s canvas over the game's picture each frame.
pub fn set(draw: Draw) {
    if DRAW.swap(draw as usize, Ordering::Relaxed) == 0 {
        crate::border_d3d11::register(presentation);
    }
}

/// The canvas over one window's picture only (the others' swap chains untouched).
pub fn only_window(window: fn() -> Option<usize>) {
    let _ = WINDOW.set(window);
}

macro_rules! com {
    ($obj:expr, $index:expr, fn($($t:ty),*) -> $r:ty $(, $a:expr)*) => {{
        let obj = $obj;
        let f: unsafe extern "system" fn(P $(, $t)*) -> $r = unsafe { std::mem::transmute(*(*(obj as *const *const usize)).add($index)) };
        unsafe { f(obj $(, $a)*) }
    }};
}

fn release(obj: P) {
    if !obj.is_null() {
        com!(obj, 2, fn() -> u32);
    }
}

#[repr(C)]
#[derive(Default)]
struct Texture2DDesc {
    width: u32,
    height: u32,
    mip_levels: u32,
    array_size: u32,
    format: u32,
    sample_count: u32,
    sample_quality: u32,
    usage: u32,
    bind_flags: u32,
    cpu_access: u32,
    misc: u32,
}

const SHADER: &str = r#"
Texture2D image : register(t0);
SamplerState linear_clamp : register(s0);
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
// a triangle covering the viewport (the quad's place), its texture coordinates 0..1 there
V vs_main(uint id : SV_VertexID) {
    V v;
    float2 p = float2((id << 1) & 2, id & 2);
    v.pos = float4(p.x * 2 - 1, 1 - p.y * 2, 0, 1);
    v.uv = p;
    return v;
}
float4 ps_main(V v) : SV_Target {
    return image.Sample(linear_clamp, v.uv);
}
"#;

fn compile(entry: &std::ffi::CStr, target: &std::ffi::CStr) -> Option<Vec<u8>> {
    type Compile = unsafe extern "system" fn(*const u8, usize, *const i8, P, P, *const i8, *const i8, u32, u32, *mut P, *mut P) -> HRESULT;
    let module = unsafe { LoadLibraryW(windows_sys::w!("d3dcompiler_47.dll")) };
    let f = unsafe { GetProcAddress(module, c"D3DCompile".as_ptr() as *const u8) }?;
    let compile: Compile = unsafe { std::mem::transmute(f) };
    let (mut code, mut errors): (P, P) = (std::ptr::null_mut(), std::ptr::null_mut());
    let hr = unsafe { compile(SHADER.as_ptr(), SHADER.len(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), entry.as_ptr(), target.as_ptr(), 0, 0, &mut code, &mut errors) };
    let blob = |b: P| -> Vec<u8> {
        let ptr = com!(b, 3, fn() -> *const u8);
        let len = com!(b, 4, fn() -> usize);
        unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec()
    };
    if hr < 0 || code.is_null() {
        if !errors.is_null() {
            log!("canvas: shader {entry:?}: {}", String::from_utf8_lossy(&blob(errors)));
            release(errors);
        }
        return None;
    }
    let bytes = blob(code);
    release(code);
    release(errors);
    Some(bytes)
}

/// The drawing's objects, for one device and one canvas size.
struct Resources {
    device: P,
    context1: P,
    state: P,
    vs: P,
    ps: P,
    blend: P,
    sampler: P,
    size: (u32, u32),
    texture: P,
    srv: P,
}

unsafe impl Send for Resources {}

static RESOURCES: Mutex<Option<Resources>> = Mutex::new(None);

impl Resources {
    fn new(device: P, context: P, (w, h): (u32, u32)) -> Option<Resources> {
        let mut r = Resources {
            device,
            context1: std::ptr::null_mut(),
            state: std::ptr::null_mut(),
            vs: std::ptr::null_mut(),
            ps: std::ptr::null_mut(),
            blend: std::ptr::null_mut(),
            sampler: std::ptr::null_mut(),
            size: (w, h),
            texture: std::ptr::null_mut(),
            srv: std::ptr::null_mut(),
        };
        let mut device1: P = std::ptr::null_mut();
        if com!(device, 0, fn(*const GUID, *mut P) -> HRESULT, &IID_DEVICE1, &mut device1) < 0 {
            return None;
        }
        let level = com!(device, 37, fn() -> u32);
        let hr = com!(device1, 47, fn(u32, *const u32, u32, u32, *const GUID, *mut u32, *mut P) -> HRESULT, crate::d3d11_state::device_context_state_flags(device), &level, 1, 7, &IID_DEVICE, std::ptr::null_mut(), &mut r.state);
        release(device1);
        if hr < 0 || com!(context, 0, fn(*const GUID, *mut P) -> HRESULT, &IID_CONTEXT1, &mut r.context1) < 0 {
            return None;
        }
        let vs = compile(c"vs_main", c"vs_4_0")?;
        let ps = compile(c"ps_main", c"ps_4_0")?;
        // D3D11_BLEND_DESC: render target 0 blended (src alpha, inverse src alpha), all written
        let mut blend = [0u32; 2 + 8 * 8];
        blend[2..10].copy_from_slice(&[1, 5, 6, 1, 2, 6, 1, 0xF]);
        // D3D11_SAMPLER_DESC: point (the canvas is the back buffer's size), clamped
        let max = f32::MAX.to_bits();
        let sampler: [u32; 13] = [0, 3, 3, 3, 0, 1, 1, 0, 0, 0, 0, 0, max];
        // B8G8R8A8_UNORM, one level, default usage, shader resource
        let desc = Texture2DDesc { width: w, height: h, mip_levels: 1, array_size: 1, format: 87, sample_count: 1, bind_flags: 8, ..Default::default() };
        if com!(device, 12, fn(*const u8, usize, P, *mut P) -> HRESULT, vs.as_ptr(), vs.len(), std::ptr::null_mut(), &mut r.vs) < 0
            || com!(device, 15, fn(*const u8, usize, P, *mut P) -> HRESULT, ps.as_ptr(), ps.len(), std::ptr::null_mut(), &mut r.ps) < 0
            || com!(device, 20, fn(*const u32, *mut P) -> HRESULT, blend.as_ptr(), &mut r.blend) < 0
            || com!(device, 23, fn(*const u32, *mut P) -> HRESULT, sampler.as_ptr(), &mut r.sampler) < 0
            || com!(device, 5, fn(*const Texture2DDesc, P, *mut P) -> HRESULT, &desc, std::ptr::null_mut(), &mut r.texture) < 0
            || com!(device, 7, fn(P, P, *mut P) -> HRESULT, r.texture, std::ptr::null_mut(), &mut r.srv) < 0
        {
            return None;
        }
        Some(r)
    }
}

impl Drop for Resources {
    fn drop(&mut self) {
        for p in [self.srv, self.texture, self.context1, self.state, self.vs, self.ps, self.blend, self.sampler] {
            release(p);
        }
    }
}

fn presentation(swap: P) {
    let draw = DRAW.load(Ordering::Relaxed);
    if draw == 0 {
        return;
    }
    let draw: Draw = unsafe { std::mem::transmute(draw) };
    if let Some(window) = WINDOW.get() {
        // IDXGISwapChain::GetDesc: DXGI_SWAP_CHAIN_DESC, its OutputWindow at 48
        let mut desc = [0u64; 9];
        if com!(swap, 12, fn(*mut u64) -> HRESULT, desc.as_mut_ptr()) < 0 || window() != Some(desc[6] as usize) {
            return;
        }
    }
    let mut back: P = std::ptr::null_mut();
    if com!(swap, 9, fn(u32, *const GUID, *mut P) -> HRESULT, 0, &IID_TEXTURE2D, &mut back) < 0 || back.is_null() {
        return;
    }
    let mut desc = Texture2DDesc::default();
    com!(back, 10, fn(*mut Texture2DDesc) -> (), &mut desc);
    let mut device: P = std::ptr::null_mut();
    com!(back, 3, fn(*mut P) -> (), &mut device);
    let mut context: P = std::ptr::null_mut();
    com!(device, 40, fn(*mut P) -> (), &mut context);
    let mut guard = RESOURCES.lock().unwrap();
    let mut fresh = false;
    if guard.as_ref().is_none_or(|r| r.device != device || r.size != (desc.width, desc.height)) {
        *guard = None;
        *guard = Resources::new(device, context, (desc.width, desc.height));
        fresh = true;
        if guard.is_none() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| log!("canvas: the canvas cannot be drawn"));
        }
    }
    if let Some(r) = guard.as_ref() {
        match draw(desc.width as i32, desc.height as i32, fresh) {
            Frame::Hidden => {}
            frame => {
                if let Frame::Pixels(px) = &frame
                    && px.len() >= (desc.width * desc.height * 4) as usize
                {
                    // UpdateSubresource: the whole texture
                    com!(context, 48, fn(P, u32, *const u8, *const u8, u32, u32) -> (), r.texture, 0, std::ptr::null(), px.as_ptr(), desc.width * 4, 0);
                }
                paint(r, context, back, (desc.width as f32, desc.height as f32));
            }
        }
    }
    release(context);
    release(device);
    release(back);
}

fn paint(r: &Resources, context: P, back: P, (w, h): (f32, f32)) {
    let mut rtv: P = std::ptr::null_mut();
    if com!(r.device, 9, fn(P, P, *mut P) -> HRESULT, back, std::ptr::null_mut(), &mut rtv) < 0 {
        return;
    }
    let mut previous: P = std::ptr::null_mut();
    com!(r.context1, 131, fn(P, *mut P) -> (), r.state, &mut previous);
    com!(context, 33, fn(u32, *const P, P) -> (), 1, &rtv, std::ptr::null_mut());
    com!(context, 35, fn(P, *const f32, u32) -> (), r.blend, std::ptr::null(), 0xFFFF_FFFF);
    com!(context, 24, fn(u32) -> (), 4); // TRIANGLELIST
    com!(context, 11, fn(P, P, u32) -> (), r.vs, std::ptr::null_mut(), 0);
    com!(context, 9, fn(P, P, u32) -> (), r.ps, std::ptr::null_mut(), 0);
    com!(context, 10, fn(u32, u32, *const P) -> (), 0, 1, &r.sampler);
    let viewport = [0.0f32, 0.0, w, h, 0.0, 1.0];
    com!(context, 44, fn(u32, *const f32) -> (), 1, viewport.as_ptr());
    com!(context, 8, fn(u32, u32, *const P) -> (), 0, 1, &r.srv);
    com!(context, 13, fn(u32, u32) -> (), 3, 0);
    let none: P = std::ptr::null_mut();
    com!(context, 8, fn(u32, u32, *const P) -> (), 0, 1, &none);
    com!(context, 33, fn(u32, *const P, P) -> (), 0, std::ptr::null(), std::ptr::null_mut());
    com!(r.context1, 131, fn(P, *mut P) -> (), previous, std::ptr::null_mut());
    release(previous);
    release(rtv);
}
