//! The `shader` chain in Direct3D 11 (and DXGI games on DXVK). DXGI stretches a back buffer
//! to its window itself, nowhere to run a pass at the window's size: the payload shows the
//! picture in a swap chain of its own, the size of the game window's client area, on a disabled
//! child window covering it (`screenshot::child_window`, as the Direct3D 9 letterbox).
//!
//! At each `Present` of the game (`border_d3d11`'s dispatcher, after the overlays): the back
//! buffer is copied to a texture, each pass draws a triangle (vs_4_0 / ps_4_0) into a texture
//! of the picture's size, the last one into the payload's swap chain at the picture's place,
//! the Sinden frame's strips around it (`ClearView`), and that swap chain presented (every hook
//! passed by, `dxgi_size::own`). The game's own `Present` still runs (its pacing, its frame
//! latency waits) under the child window. The game's pipeline is kept in a device context
//! state of its own.
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::log;
use windows_sys::core::GUID;

type P = *mut c_void;
type HRESULT = i32;

const IID_TEXTURE2D: GUID = GUID::from_u128(0x6f15aaf2_d208_4e89_9ab4_489535d34f9c);
const IID_DEVICE: GUID = GUID::from_u128(0xdb6f6ddb_ac77_4e88_8253_819df9bbf140);
const IID_DEVICE1: GUID = GUID::from_u128(0xa04bfb29_08ef_43d6_a49c_a9bdbdcbe686);
const IID_CONTEXT1: GUID = GUID::from_u128(0xbb2c6faa_b5fb_4082_8e6b_388b8cfa90e1);
const IID_DXGI_DEVICE: GUID = GUID::from_u128(0x54ec77fa_1377_44e6_8c32_88fd5f44c84c);
const IID_FACTORY: GUID = GUID::from_u128(0x7b7166ec_21c7_44ae_b21a_c9ae321ae369);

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

#[repr(C)]
struct SwapChainDesc {
    width: u32,
    height: u32,
    refresh: [u32; 2],
    format: u32,
    scanline: u32,
    scaling: u32,
    sample_count: u32,
    sample_quality: u32,
    usage: u32,
    buffer_count: u32,
    window: P,
    windowed: i32,
    swap_effect: u32,
    flags: u32,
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

/// The bytecode: one vertex shader, a pixel shader per pass (`None`: the chain cannot run).
fn bytecode() -> Option<&'static (Vec<u8>, Vec<Vec<u8>>)> {
    CODE.get_or_init(|| {
        let passes = crate::shader::passes();
        let first = passes.first()?;
        let vs = crate::shader::compile(&crate::shader::hlsl(first, crate::shader::Api::D3D11), c"vs_main", c"vs_4_0")
            .map_err(|e| log!("shader: d3d11 vertex shader: {e}"))
            .ok()?;
        let mut ps = Vec::new();
        for pass in passes {
            match crate::shader::compile(&crate::shader::hlsl(pass, crate::shader::Api::D3D11), c"ps_main", c"ps_4_0") {
                Ok(code) => ps.push(code),
                Err(e) => {
                    log!("shader: d3d11 {}: {e}", pass.name);
                    return None;
                }
            }
        }
        log!("shader: d3d11 {} passes compiled", ps.len());
        Some((vs, ps))
    })
    .as_ref()
}

/// A texture with its shader resource view (and render target view).
struct View {
    texture: P,
    srv: P,
    rtv: P,
    size: (u32, u32),
    format: u32,
}

impl Drop for View {
    fn drop(&mut self) {
        for p in [self.rtv, self.srv, self.texture] {
            release(p);
        }
    }
}

/// The texture format a copy of a back buffer of `format` is made in, and its views' format:
/// sRGB buffers copied typeless, read as UNORM (their bytes passed through unchanged).
fn copy_formats(format: u32) -> (u32, u32) {
    match format {
        // R8G8B8A8 UNORM_SRGB / TYPELESS
        29 | 27 => (27, 28),
        // B8G8R8A8 UNORM_SRGB / TYPELESS
        91 | 90 => (90, 87),
        // B8G8R8X8 UNORM_SRGB / TYPELESS
        93 | 92 => (92, 88),
        // R10G10B10A2 TYPELESS
        23 => (23, 24),
        f => (f, f),
    }
}

impl View {
    fn new(device: P, (w, h): (u32, u32), format: u32, target: bool) -> Option<View> {
        let (texture_format, view_format) = copy_formats(format);
        // SHADER_RESOURCE (8), RENDER_TARGET (32)
        let desc = Texture2DDesc {
            width: w,
            height: h,
            mip_levels: 1,
            array_size: 1,
            format: texture_format,
            sample_count: 1,
            bind_flags: if target { 8 | 32 } else { 8 },
            ..Default::default()
        };
        let mut v = View { texture: std::ptr::null_mut(), srv: std::ptr::null_mut(), rtv: std::ptr::null_mut(), size: (w, h), format };
        // D3D11_SHADER_RESOURCE_VIEW_DESC: the format, TEXTURE2D, mip 0, 1 level
        let srv_desc: [u32; 6] = [view_format, 4, 0, 1, 0, 0];
        if com!(device, 5, fn(*const Texture2DDesc, P, *mut P) -> HRESULT, &desc, std::ptr::null_mut(), &mut v.texture) < 0
            || com!(device, 7, fn(P, *const u32, *mut P) -> HRESULT, v.texture, srv_desc.as_ptr(), &mut v.srv) < 0
            || (target && com!(device, 9, fn(P, P, *mut P) -> HRESULT, v.texture, std::ptr::null_mut(), &mut v.rtv) < 0)
        {
            return None;
        }
        Some(v)
    }
}

/// The chain's objects on one device.
struct Resources {
    device: P,
    context1: P,
    state: P,
    vs: P,
    ps: Vec<P>,
    samplers: [P; 2],
    constants: P,
    source: Option<View>,
    ping: Vec<View>,
    frame: u32,
}

unsafe impl Send for Resources {}

impl Drop for Resources {
    fn drop(&mut self) {
        self.source = None;
        self.ping.clear();
        for p in [self.constants, self.samplers[0], self.samplers[1], self.vs, self.state, self.context1] {
            release(p);
        }
        for p in &self.ps {
            release(*p);
        }
    }
}

impl Resources {
    fn new(device: P, context: P) -> Option<Resources> {
        let (vs, ps) = bytecode()?;
        let mut r = Resources {
            device,
            context1: std::ptr::null_mut(),
            state: std::ptr::null_mut(),
            vs: std::ptr::null_mut(),
            ps: Vec::new(),
            samplers: [std::ptr::null_mut(); 2],
            constants: std::ptr::null_mut(),
            source: None,
            ping: Vec::new(),
            frame: 0,
        };
        let mut device1: P = std::ptr::null_mut();
        if com!(device, 0, fn(*const GUID, *mut P) -> HRESULT, &IID_DEVICE1, &mut device1) < 0 {
            log!("shader: d3d11 no ID3D11Device1");
            return None;
        }
        let level = com!(device, 37, fn() -> u32);
        let hr = com!(device1, 47, fn(u32, *const u32, u32, u32, *const GUID, *mut u32, *mut P) -> HRESULT, crate::d3d11_state::device_context_state_flags(device), &level, 1, 7, &IID_DEVICE, std::ptr::null_mut(), &mut r.state);
        release(device1);
        if hr < 0 || com!(context, 0, fn(*const GUID, *mut P) -> HRESULT, &IID_CONTEXT1, &mut r.context1) < 0 {
            log!("shader: d3d11 no device context state ({hr:#x})");
            return None;
        }
        if com!(device, 12, fn(*const u8, usize, P, *mut P) -> HRESULT, vs.as_ptr(), vs.len(), std::ptr::null_mut(), &mut r.vs) < 0 {
            log!("shader: d3d11 CreateVertexShader failed");
            return None;
        }
        for code in ps {
            let mut shader: P = std::ptr::null_mut();
            if com!(device, 15, fn(*const u8, usize, P, *mut P) -> HRESULT, code.as_ptr(), code.len(), std::ptr::null_mut(), &mut shader) < 0 {
                log!("shader: d3d11 CreatePixelShader failed");
                return None;
            }
            r.ps.push(shader);
        }
        // D3D11_SAMPLER_DESC: linear / point, clamped, comparison never, LOD 0..max
        let max = f32::MAX.to_bits();
        for (i, filter) in [0x15u32, 0].into_iter().enumerate() {
            let desc: [u32; 13] = [filter, 3, 3, 3, 0, 1, 1, 0, 0, 0, 0, 0, max];
            if com!(device, 23, fn(*const u32, *mut P) -> HRESULT, desc.as_ptr(), &mut r.samplers[i]) < 0 {
                return None;
            }
        }
        // D3D11_BUFFER_DESC: 64 bytes, default usage, constant buffer
        let desc: [u32; 6] = [64, 0, 4, 0, 0, 0];
        if com!(device, 3, fn(*const u32, P, *mut P) -> HRESULT, desc.as_ptr(), std::ptr::null_mut(), &mut r.constants) < 0 {
            return None;
        }
        Some(r)
    }
}

/// The payload's swap chain over one game window.
struct Chain {
    window: usize,
    child: AtomicUsize,
    device: usize,
    swap: usize,
    size: (i32, i32),
}

impl Drop for Chain {
    fn drop(&mut self) {
        release(self.swap as P);
    }
}

static RESOURCES: Mutex<Option<Resources>> = Mutex::new(None);
static CHAINS: Mutex<Vec<Chain>> = Mutex::new(Vec::new());
static FAILED: AtomicBool = AtomicBool::new(false);

/// A swap chain of `device` on `child`, `w`x`h` (flip model, else the blt model).
fn create_swap_chain(device: P, child: P, (w, h): (i32, i32)) -> Option<P> {
    let mut dxgi: P = std::ptr::null_mut();
    if com!(device, 0, fn(*const GUID, *mut P) -> HRESULT, &IID_DXGI_DEVICE, &mut dxgi) < 0 {
        return None;
    }
    let mut adapter: P = std::ptr::null_mut();
    let hr = com!(dxgi, 7, fn(*mut P) -> HRESULT, &mut adapter);
    release(dxgi);
    if hr < 0 {
        return None;
    }
    let mut factory: P = std::ptr::null_mut();
    let hr = com!(adapter, 6, fn(*const GUID, *mut P) -> HRESULT, &IID_FACTORY, &mut factory);
    release(adapter);
    if hr < 0 {
        return None;
    }
    let mut swap: P = std::ptr::null_mut();
    // FLIP_DISCARD with 2 buffers (Windows 10), DISCARD with 1
    for (effect, count) in [(4, 2), (0, 1)] {
        // B8G8R8A8_UNORM, render target output
        let desc = SwapChainDesc {
            width: w as u32,
            height: h as u32,
            refresh: [0, 0],
            format: 87,
            scanline: 0,
            scaling: 0,
            sample_count: 1,
            sample_quality: 0,
            usage: 0x20,
            buffer_count: count,
            window: child,
            windowed: 1,
            swap_effect: effect,
            flags: 0,
        };
        let hr = crate::dxgi_size::own(|| com!(factory, 10, fn(P, *const SwapChainDesc, *mut P) -> HRESULT, device, &desc, &mut swap));
        log!("shader: d3d11 {w}x{h} swap chain (swap effect {effect}): {hr:#x}");
        if hr >= 0 && !swap.is_null() {
            break;
        }
        swap = std::ptr::null_mut();
    }
    if !swap.is_null() {
        // DXGI_MWA_NO_WINDOW_CHANGES | DXGI_MWA_NO_ALT_ENTER: the game's window is the game's
        com!(factory, 8, fn(P, u32) -> HRESULT, child, 3);
    }
    release(factory);
    (!swap.is_null()).then_some(swap)
}

/// The game's `Present` of `swap`: its picture drawn through the chain into the payload's swap
/// chain and presented. False: not done (no chain, a picture not shown, a failure): the game's
/// swap chain shows its picture as before.
pub fn present(swap: P) -> bool {
    if !crate::shader::active() || FAILED.load(Ordering::Relaxed) || crate::split_capture::active() || crate::subwindow_d3d11::skip_present(swap) {
        return false;
    }
    let mut desc: SwapChainDesc = unsafe { std::mem::zeroed() };
    if com!(swap, 12, fn(*mut SwapChainDesc) -> HRESULT, &mut desc) < 0 || desc.window.is_null() {
        return false;
    }
    let window = desc.window;
    let Some((cw, ch)) = client(window) else { return false };
    let mut back: P = std::ptr::null_mut();
    if com!(swap, 9, fn(u32, *const GUID, *mut P) -> HRESULT, 0, &IID_TEXTURE2D, &mut back) < 0 || back.is_null() {
        return false;
    }
    let mut bdesc = Texture2DDesc::default();
    com!(back, 10, fn(*mut Texture2DDesc) -> (), &mut bdesc);
    let mut device: P = std::ptr::null_mut();
    com!(back, 3, fn(*mut P) -> (), &mut device);
    let mut context: P = std::ptr::null_mut();
    com!(device, 40, fn(*mut P) -> (), &mut context);
    let done = draw(window, device, context, Source::Back(back, &bdesc), (cw, ch));
    release(context);
    release(device);
    release(back);
    done
}

/// The client area of `window` the chain draws into (visible, at least 128x128), `None` else.
fn client(window: P) -> Option<(i32, i32)> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, IsWindowVisible};
    let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if window.is_null() || unsafe { IsWindowVisible(window) } == 0 || unsafe { GetClientRect(window, &mut client) } == 0 {
        return None;
    }
    let size = (client.right - client.left, client.bottom - client.top);
    // a probe's tiny swap chain (Unreal Engine's 64x64 first one) left alone
    (size.0 >= 128 && size.1 >= 128).then_some(size)
}

/// The payload's own Direct3D 11 device and its immediate context (`present_pixels`).
static OWN_DEVICE: Mutex<Option<(usize, usize)>> = Mutex::new(None);

fn own_device() -> Option<(P, P)> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let mut own = OWN_DEVICE.lock().unwrap();
    if own.is_none() {
        type Create = unsafe extern "system" fn(P, u32, P, u32, *const u32, u32, u32, *mut P, *mut u32, *mut P) -> HRESULT;
        let module = unsafe { LoadLibraryW(windows_sys::w!("d3d11.dll")) };
        let f = unsafe { GetProcAddress(module, c"D3D11CreateDevice".as_ptr() as *const u8) }?;
        let create: Create = unsafe { std::mem::transmute(f) };
        let (mut device, mut context): (P, P) = (std::ptr::null_mut(), std::ptr::null_mut());
        // hardware, BGRA support, feature level 11.0 then 10.0
        let levels = [0xb000u32, 0xa000];
        let hr = unsafe { create(std::ptr::null_mut(), 1, std::ptr::null_mut(), 0x20, levels.as_ptr(), 2, 7, &mut device, std::ptr::null_mut(), &mut context) };
        log!("shader: d3d11 device of the payload's: {hr:#x}");
        if hr < 0 || device.is_null() {
            return None;
        }
        *own = Some((device as usize, context as usize));
    }
    own.map(|(d, c)| (d as P, c as P))
}

/// A picture of the payload's (BGRA, `w`x`h`: a Direct3D 8 game's back buffer, `shader_d3d8`)
/// drawn through the chain over `window`, in a device of the payload's own. False: not done.
pub fn present_pixels(window: P, pixels: &[u8], w: u32, h: u32) -> bool {
    if !crate::shader::active() || FAILED.load(Ordering::Relaxed) || pixels.len() < (w * h * 4) as usize {
        return false;
    }
    let Some(size) = client(window) else { return false };
    let Some((device, context)) = own_device() else {
        FAILED.store(true, Ordering::Relaxed);
        return false;
    };
    draw(window, device, context, Source::Pixels(pixels, w, h), size)
}

/// The picture the chain draws: the game's back buffer (its texture, its description), or
/// pixels of the payload's (BGRA, `width` x `height`: a Direct3D 8 game's picture, `shader_d3d8`).
enum Source<'a> {
    Back(P, &'a Texture2DDesc),
    Pixels(&'a [u8], u32, u32),
}

fn draw(window: P, device: P, context: P, picture: Source, (cw, ch): (i32, i32)) -> bool {
    // the source's size, format (B8G8R8A8_UNORM for pixels) and samples
    let (sw, sh, format, samples) = match picture {
        Source::Back(_, d) => (d.width, d.height, d.format, d.sample_count),
        Source::Pixels(_, w, h) => (w, h, 87, 1),
    };
    // still compiling: the game's own picture meanwhile
    if compiled().is_none() && CODE.get().is_none() {
        return false;
    }
    let mut guard = RESOURCES.lock().unwrap();
    if guard.as_ref().is_some_and(|r| r.device != device) {
        *guard = None;
        CHAINS.lock().unwrap().clear();
    }
    if guard.is_none() {
        *guard = Resources::new(device, context);
        if guard.is_none() {
            FAILED.store(true, Ordering::Relaxed);
            log!("shader: d3d11 chain off, the game's picture shown as before");
            return false;
        }
    }
    let r = guard.as_mut().unwrap();

    // the payload's swap chain over that window, its client area's size
    let mut chains = CHAINS.lock().unwrap();
    let index = match chains.iter().position(|c| c.window == window as usize) {
        Some(i) => i,
        None => {
            chains.push(Chain { window: window as usize, child: AtomicUsize::new(0), device: device as usize, swap: 0, size: (0, 0) });
            chains.len() - 1
        }
    };
    let chain = &mut chains[index];
    let child = crate::screenshot::child_window(&chain.child, window, "WalShader");
    if child.is_null() {
        FAILED.store(true, Ordering::Relaxed);
        return false;
    }
    if chain.swap == 0 || chain.size != (cw, ch) || chain.device != device as usize {
        release(std::mem::replace(&mut chain.swap, 0) as P);
        let Some(swap) = create_swap_chain(device, child, (cw, ch)) else {
            FAILED.store(true, Ordering::Relaxed);
            log!("shader: d3d11 chain off: no swap chain of its own");
            return false;
        };
        chain.swap = swap as usize;
        chain.size = (cw, ch);
        chain.device = device as usize;
    }
    let own = chain.swap as P;

    // the picture's place: the whole client area, or inside the Sinden frame
    let border = crate::border::geometry(cw as u32, ch as u32);
    let rect = border.map_or([0, 0, cw, ch], |(rect, ..)| rect);
    let (rw, rh) = ((rect[2] - rect[0]).max(1) as u32, (rect[3] - rect[1]).max(1) as u32);
    if border.is_some() && crate::border::backdrop().is_some() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| log!("shader: d3d11 the Sinden bezel is not drawn with the shader chain"));
    }

    // the back buffer copied (resolved when multisampled)
    if r.source.as_ref().is_none_or(|v| v.size != (sw, sh) || v.format != format) {
        r.source = None;
        r.source = View::new(device, (sw, sh), format, false);
        log!("shader: d3d11 {sw}x{sh} (format {format}) -> {rw}x{rh} at {},{} in {cw}x{ch}", rect[0], rect[1]);
    }
    let passes = r.ps.len();
    let pings = if passes > 2 { 2 } else { passes - 1 };
    if r.ping.len() != pings || r.ping.first().is_some_and(|v| v.size != (rw, rh)) {
        r.ping.clear();
        for _ in 0..pings {
            match View::new(device, (rw, rh), 28, true) {
                Some(v) => r.ping.push(v),
                None => break,
            }
        }
    }
    if r.source.is_none() || r.ping.len() != pings {
        return false;
    }
    r.frame = r.frame.wrapping_add(1);
    let r = &*r;
    let source = r.source.as_ref().unwrap();
    match picture {
        Source::Back(back, _) if samples > 1 => com!(context, 57, fn(P, u32, P, u32, u32) -> (), source.texture, 0, back, 0, copy_formats(format).1),
        Source::Back(back, _) => com!(context, 47, fn(P, P) -> (), source.texture, back),
        // UpdateSubresource: the whole texture
        Source::Pixels(px, w, _) => com!(context, 48, fn(P, u32, *const u8, *const u8, u32, u32) -> (), source.texture, 0, std::ptr::null(), px.as_ptr(), w * 4, 0),
    }

    let mut target: P = std::ptr::null_mut();
    if com!(own, 9, fn(u32, *const GUID, *mut P) -> HRESULT, 0, &IID_TEXTURE2D, &mut target) < 0 || target.is_null() {
        return false;
    }
    let mut rtv: P = std::ptr::null_mut();
    let hr = com!(device, 9, fn(P, P, *mut P) -> HRESULT, target, std::ptr::null_mut(), &mut rtv);
    release(target);
    if hr < 0 {
        return false;
    }

    let mut previous: P = std::ptr::null_mut();
    com!(r.context1, 131, fn(P, *mut P) -> (), r.state, &mut previous);
    // black around the picture, the Sinden frame's colored strips
    let black = [0f32, 0.0, 0.0, 1.0];
    com!(context, 50, fn(P, *const f32) -> (), rtv, black.as_ptr());
    if let Some((_, bx, by, rgb)) = border {
        let (ox, oy) = crate::border::outline(cw as u32, ch as u32);
        let strips = crate::border::strips(cw, ch, bx, by, ox, oy);
        let color = [((rgb >> 16) & 255) as f32 / 255.0, ((rgb >> 8) & 255) as f32 / 255.0, (rgb & 255) as f32 / 255.0, 1.0];
        com!(r.context1, 132, fn(P, *const f32, *const [i32; 4], u32) -> (), rtv, color.as_ptr(), strips.as_ptr(), strips.len() as u32);
    }
    com!(context, 24, fn(u32) -> (), 4); // TRIANGLELIST
    com!(context, 11, fn(P, P, u32) -> (), r.vs, std::ptr::null_mut(), 0);
    com!(context, 10, fn(u32, u32, *const P) -> (), 0, 2, r.samplers.as_ptr());
    com!(context, 16, fn(u32, u32, *const P) -> (), 0, 1, &r.constants);
    let none: P = std::ptr::null_mut();
    let mut input = source;
    for (i, ps) in r.ps.iter().enumerate() {
        let last = i + 1 == passes;
        let out = if last { rtv } else { r.ping[i % 2].rtv };
        com!(context, 33, fn(u32, *const P, P) -> (), 1, &out, std::ptr::null_mut());
        let viewport = if last { [rect[0] as f32, rect[1] as f32, rw as f32, rh as f32, 0.0, 1.0] } else { [0.0, 0.0, rw as f32, rh as f32, 0.0, 1.0] };
        com!(context, 44, fn(u32, *const f32) -> (), 1, viewport.as_ptr());
        let c = crate::shader::constants(input.size, (sw, sh), (rw, rh), r.frame);
        com!(context, 48, fn(P, u32, *const u8, *const f32, u32, u32) -> (), r.constants, 0, std::ptr::null(), c.as_ptr(), 0, 0);
        com!(context, 9, fn(P, P, u32) -> (), *ps, std::ptr::null_mut(), 0);
        com!(context, 8, fn(u32, u32, *const P) -> (), 0, 1, &input.srv);
        com!(context, 13, fn(u32, u32) -> (), 3, 0);
        com!(context, 8, fn(u32, u32, *const P) -> (), 0, 1, &none);
        com!(context, 33, fn(u32, *const P, P) -> (), 0, std::ptr::null(), std::ptr::null_mut());
        if !last {
            input = &r.ping[i % 2];
        }
    }
    com!(r.context1, 131, fn(P, *mut P) -> (), previous, std::ptr::null_mut());
    release(previous);
    release(rtv);

    let hr = crate::dxgi_size::own(|| com!(own, 8, fn(u32, u32) -> HRESULT, 0, 0));
    if hr < 0 {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| log!("shader: d3d11 Present of its swap chain: {hr:#x}"));
    }
    crate::screenshot::letterbox_place(child, cw, ch);
    true
}
