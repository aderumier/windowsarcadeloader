//! Pictures drawn over a Direct3D 11 game's picture: textured quads (PNG images, alpha
//! blended) at places the payload gives each frame. Elevator Action Invasion's elevator doors
//! (payload-unis `eai_doors.rs`): the cabinet's physical doors in front of its screen, drawn
//! over the game's picture where they are.
//!
//! As `pointer_d3d11.rs`: `IDXGISwapChain::Present` / `Present1` replaced in the swap chains'
//! vtable (found on a swap chain of the payload's own), the quads drawn in the back buffer
//! before each frame in a device context state of their own (the game's pipeline state left
//! untouched), the shaders compiled at the first frame (`d3dcompiler_47.dll`), the images'
//! textures made on the game's device.

use std::ffi::c_void;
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



/// An image: its size and BGRA pixels.
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

/// Reads a PNG file.
pub fn read_png(path: &std::path::Path) -> Result<Image, String> {
    let mut decoder = png::Decoder::new(std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let data = &buf[..info.buffer_size()];
    let bgra: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => data.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect(),
        png::ColorType::Rgb => data.chunks_exact(3).flat_map(|p| [p[2], p[1], p[0], 0xFF]).collect(),
        png::ColorType::GrayscaleAlpha => data.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 0xFF]).collect(),
        other => return Err(format!("color type {other:?}")),
    };
    Ok(Image { w: info.width, h: info.height, bgra })
}

/// Reads an uncompressed 24- or 32-bit BMP file (bottom-up or top-down rows).
pub fn read_bmp(path: &std::path::Path) -> Result<Image, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_bmp(&data).map_err(|e| format!("{}: {e}", path.display()))
}

fn parse_bmp(data: &[u8]) -> Result<Image, String> {
    let u16_at = |o: usize| data.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |o: usize| data.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if data.get(..2) != Some(b"BM") {
        return Err("not a BMP".into());
    }
    let (Some(offset), Some(w), Some(h), Some(bits), Some(compression)) = (u32_at(10), u32_at(18), u32_at(22), u16_at(28), u32_at(30)) else {
        return Err("truncated header".into());
    };
    let (h, top_down) = (h as i32, (h as i32) < 0);
    let (w, h) = (w as usize, h.unsigned_abs() as usize);
    // BI_RGB; BI_BITFIELDS for a 32-bit BGRA one
    if !(bits == 24 && compression == 0 || bits == 32 && (compression == 0 || compression == 3)) {
        return Err(format!("{bits}-bit, compression {compression}: unsupported"));
    }
    let bytes = bits as usize / 8;
    let stride = (w * bytes).div_ceil(4) * 4;
    let pixels = data.get(offset as usize..offset as usize + stride * h).ok_or("truncated pixels")?;
    let mut bgra = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = &pixels[if top_down { y } else { h - 1 - y } * stride..][..w * bytes];
        for p in row.chunks_exact(bytes) {
            // a 32-bit BI_RGB's fourth byte is unused: opaque
            bgra.extend_from_slice(&[p[0], p[1], p[2], if bytes == 4 && compression == 3 { p[3] } else { 0xFF }]);
        }
    }
    Ok(Image { w: w as u32, h: h as u32, bgra })
}

/// Reads a PNG or BMP file (by its content).
pub fn read_image(path: &std::path::Path) -> Result<Image, String> {
    let mut magic = [0u8; 2];
    use std::io::Read;
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut magic)).map_err(|e| format!("{}: {e}", path.display()))?;
    if &magic == b"BM" { read_bmp(path) } else { read_png(path) }
}

/// One quad: an image (its index) over `rect` (left, top, width, height: fractions of the back
/// buffer, parts outside it clipped).
pub struct Quad {
    pub image: usize,
    pub rect: [f32; 4],
}

struct Setup {
    images: Vec<Image>,
    quads: fn() -> Vec<Quad>,
}

static SETUP: OnceLock<Setup> = OnceLock::new();

/// The window whose picture gets the quads (`None`: every swap chain's).
static WINDOW: OnceLock<fn() -> Option<usize>> = OnceLock::new();

/// Draws the quads in one window's picture only (a game with a second window).
pub fn only_window(window: fn() -> Option<usize>) {
    let _ = WINDOW.set(window);
}

/// Draws `quads()` (the images' quads, in drawing order) over the game's picture each frame.
pub fn init(images: Vec<Image>, quads: fn() -> Vec<Quad>) {
    if SETUP.set(Setup { images, quads }).is_ok() {
        crate::border_d3d11::register(presentation);
    }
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

/// Waits for the game's Direct3D 11, then replaces `Present` in the swap chains' vtable.
fn presentation(swap: P) { overlay(swap); }

/// The drawing's objects, for one device: the images' shader resource views.
struct Resources {
    device: P,
    context1: P,
    state: P,
    vs: P,
    ps: P,
    blend: P,
    sampler: P,
    textures: Vec<(P, P)>,
}

unsafe impl Send for Resources {}

static RESOURCES: Mutex<Option<Resources>> = Mutex::new(None);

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
            log!("images: shader {entry:?}: {}", String::from_utf8_lossy(&blob(errors)));
            release(errors);
        }
        return None;
    }
    let bytes = blob(code);
    release(code);
    release(errors);
    Some(bytes)
}

impl Resources {
    fn new(device: P, context: P, images: &[Image]) -> Option<Resources> {
        let mut r = Resources {
            device,
            context1: std::ptr::null_mut(),
            state: std::ptr::null_mut(),
            vs: std::ptr::null_mut(),
            ps: std::ptr::null_mut(),
            blend: std::ptr::null_mut(),
            sampler: std::ptr::null_mut(),
            textures: Vec::new(),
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
        // D3D11_SAMPLER_DESC: linear, clamped, comparison never, LOD 0..max
        let max = f32::MAX.to_bits();
        let sampler: [u32; 13] = [0x15, 3, 3, 3, 0, 1, 1, 0, 0, 0, 0, 0, max];
        if com!(device, 12, fn(*const u8, usize, P, *mut P) -> HRESULT, vs.as_ptr(), vs.len(), std::ptr::null_mut(), &mut r.vs) < 0
            || com!(device, 15, fn(*const u8, usize, P, *mut P) -> HRESULT, ps.as_ptr(), ps.len(), std::ptr::null_mut(), &mut r.ps) < 0
            || com!(device, 20, fn(*const u32, *mut P) -> HRESULT, blend.as_ptr(), &mut r.blend) < 0
            || com!(device, 23, fn(*const u32, *mut P) -> HRESULT, sampler.as_ptr(), &mut r.sampler) < 0
        {
            return None;
        }
        for image in images {
            // B8G8R8A8_UNORM, one level, default usage, shader resource
            let desc = Texture2DDesc { width: image.w, height: image.h, mip_levels: 1, array_size: 1, format: 87, sample_count: 1, bind_flags: 8, ..Default::default() };
            // D3D11_SUBRESOURCE_DATA: pixels, row pitch, slice pitch
            #[repr(C)]
            struct Data {
                ptr: *const u8,
                pitch: u32,
                slice: u32,
            }
            let data = Data { ptr: image.bgra.as_ptr(), pitch: image.w * 4, slice: 0 };
            let (mut tex, mut srv): (P, P) = (std::ptr::null_mut(), std::ptr::null_mut());
            if com!(device, 5, fn(*const Texture2DDesc, *const Data, *mut P) -> HRESULT, &desc, &data, &mut tex) < 0
                || com!(device, 7, fn(P, P, *mut P) -> HRESULT, tex, std::ptr::null_mut(), &mut srv) < 0
            {
                release(tex);
                return None;
            }
            r.textures.push((tex, srv));
        }
        Some(r)
    }
}

impl Drop for Resources {
    fn drop(&mut self) {
        for p in [self.context1, self.state, self.vs, self.ps, self.blend, self.sampler] {
            release(p);
        }
        for (tex, srv) in &self.textures {
            release(*srv);
            release(*tex);
        }
    }
}

fn overlay(swap: P) {
    let Some(setup) = SETUP.get() else { return };
    if let Some(window) = WINDOW.get() {
        // IDXGISwapChain::GetDesc: DXGI_SWAP_CHAIN_DESC, its OutputWindow at 48
        let mut desc = [0u64; 9];
        if com!(swap, 12, fn(*mut u64) -> HRESULT, desc.as_mut_ptr()) < 0 || window() != Some(desc[6] as usize) {
            return;
        }
    }
    let quads = (setup.quads)();
    if quads.is_empty() {
        return;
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
    if guard.as_ref().is_none_or(|r| r.device != device) {
        *guard = None;
        *guard = Resources::new(device, context, &setup.images);
        if guard.is_none() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| log!("images: the images cannot be drawn"));
        }
    }
    if let Some(r) = guard.as_ref() {
        draw(r, context, back, (desc.width as f32, desc.height as f32), &quads);
    }
    release(context);
    release(device);
    release(back);
}

fn draw(r: &Resources, context: P, back: P, (w, h): (f32, f32), quads: &[Quad]) {
    let mut rtv: P = std::ptr::null_mut();
    if com!(r.device, 9, fn(P, P, *mut P) -> HRESULT, back, std::ptr::null_mut(), &mut rtv) < 0 {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| log!("images: no render target view of the back buffer"));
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
    for q in quads {
        let Some((_, srv)) = r.textures.get(q.image) else { continue };
        // the quad's place: the viewport (the triangle's texture coordinates 0..1 there)
        let viewport = [q.rect[0] * w, q.rect[1] * h, q.rect[2] * w, q.rect[3] * h, 0.0, 1.0];
        if viewport[2] <= 0.0 || viewport[3] <= 0.0 {
            continue;
        }
        com!(context, 44, fn(u32, *const f32) -> (), 1, viewport.as_ptr());
        com!(context, 8, fn(u32, u32, *const P) -> (), 0, 1, srv);
        com!(context, 13, fn(u32, u32) -> (), 3, 0);
    }
    let none: P = std::ptr::null_mut();
    com!(context, 8, fn(u32, u32, *const P) -> (), 0, 1, &none);
    com!(context, 33, fn(u32, *const P, P) -> (), 0, std::ptr::null(), std::ptr::null_mut());
    com!(r.context1, 131, fn(P, *mut P) -> (), previous, std::ptr::null_mut());
    release(previous);
    release(rtv);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bmp_24_bottom_up() {
        // 2x2, 24-bit: rows padded to 8 bytes, the bottom row first
        let mut bmp = b"BM".to_vec();
        bmp.extend_from_slice(&[0; 8]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&2u32.to_le_bytes());
        bmp.extend_from_slice(&2u32.to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&24u16.to_le_bytes());
        bmp.extend_from_slice(&[0; 24]);
        bmp.extend_from_slice(&[1, 2, 3, 4, 5, 6, 0, 0]);
        bmp.extend_from_slice(&[7, 8, 9, 10, 11, 12, 0, 0]);
        let image = parse_bmp(&bmp).unwrap();
        assert_eq!((image.w, image.h), (2, 2));
        assert_eq!(&image.bgra[..8], &[7, 8, 9, 255, 10, 11, 12, 255]);
        assert_eq!(&image.bgra[8..], &[1, 2, 3, 255, 4, 5, 6, 255]);
    }
}
