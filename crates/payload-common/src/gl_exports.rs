//! Native Windows: OpenGL functions past 1.1 found as `opengl32.dll` exports. Windows'
//! `opengl32.dll` exports OpenGL 1.1 only (the rest through `wglGetProcAddress`, with a current
//! context); Wine's exports them all. A .NET program's `DllImport("opengl32.dll")` of a later
//! function then fails on Windows alone: Cut The Rope's MonoGame (its Linux build's OpenTK)
//! calls `glActiveTexture` that way, `EntryPointNotFoundException` at its first sprite batch.
//! The .NET runtime's `GetProcAddress` (`clr.dll`'s import, hooked as it loads): a `gl*` name
//! `opengl32.dll` lacks answered by `wglGetProcAddress` (the runtime binds a P/Invoke at its
//! first call, on the drawing thread, its context current).

use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

use crate::{iat, log};

static ORIG_GET_PROC: AtomicUsize = AtomicUsize::new(0);
static HOOKED: AtomicUsize = AtomicUsize::new(0);

pub fn init() {
    if crate::registry::under_wine() {
        return;
    }
    // the runtime already loaded (a payload loaded late), else when it loads
    let clr = unsafe { GetModuleHandleA(c"clr.dll".as_ptr().cast()) } as usize;
    if clr != 0 {
        hook_clr(clr);
        return;
    }
    watch_loads();
}

fn hook_clr(base: usize) {
    if HOOKED.swap(base, Ordering::Relaxed) == base {
        return;
    }
    if let Some(o) = unsafe { iat::hook_module(base, "kernel32.dll", "GetProcAddress", get_proc_address as *const () as usize) } {
        let _ = ORIG_GET_PROC.compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed);
        log!("gl exports: the .NET runtime's OpenGL entry points past 1.1 from wglGetProcAddress");
    }
}

fn watch_loads() {
    #[repr(C)]
    struct Loaded {
        flags: u32,
        full_name: *const u16,
        base_name: *const u16,
        base: usize,
    }
    type Callback = unsafe extern "system" fn(u32, *const Loaded, *mut core::ffi::c_void);
    type Register = unsafe extern "system" fn(u32, Callback, *mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> i32;

    unsafe extern "system" fn notified(reason: u32, data: *const Loaded, _context: *mut core::ffi::c_void) {
        let Some(data) = (unsafe { data.as_ref() }).filter(|_| reason == 1) else { return };
        // base_name: a UNICODE_STRING
        let s = unsafe { &*(data.base_name as *const UnicodeString) };
        if s.buffer.is_null() {
            return;
        }
        let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(s.buffer, (s.length / 2) as usize) });
        if text.eq_ignore_ascii_case("clr.dll") {
            hook_clr(data.base);
        }
    }

    let ntdll = unsafe { GetModuleHandleA(c"ntdll.dll".as_ptr().cast()) };
    let Some(register) = (unsafe { GetProcAddress(ntdll, c"LdrRegisterDllNotification".as_ptr().cast()) }) else { return };
    let register: Register = unsafe { std::mem::transmute(register) };
    let mut cookie = std::ptr::null_mut();
    unsafe { register(0, notified, std::ptr::null_mut(), &mut cookie) };
}

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum: u16,
    buffer: *const u16,
}

/// A name `wglGetProcAddress` may answer: an OpenGL function (`gl...`, not `wgl...`).
fn gl_function(name: &[u8]) -> bool {
    name.len() > 2 && name.starts_with(b"gl") && name[2].is_ascii_uppercase()
}

/// `wglGetProcAddress`'s failure values (some drivers answer 1, 2, 3 or -1 for none).
fn real_pointer(p: usize) -> bool {
    !matches!(p, 0 | 1 | 2 | 3 | usize::MAX)
}

unsafe extern "system" fn get_proc_address(module: usize, name: *const u8) -> usize {
    let orig: unsafe extern "system" fn(usize, *const u8) -> usize = unsafe { std::mem::transmute(ORIG_GET_PROC.load(Ordering::Relaxed)) };
    let found = unsafe { orig(module, name) };
    // an ordinal (the high word 0) is never a name
    if (name as usize) >> 16 == 0 {
        return found;
    }
    if found != 0 {
        if unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes() == b"SetPixelFormat" {
            ORIG_SET_PIXEL_FORMAT.store(found, Ordering::Relaxed);
            return set_pixel_format as *const () as usize;
        }
        return found;
    }
    let opengl = unsafe { GetModuleHandleA(c"opengl32.dll".as_ptr().cast()) } as usize;
    let text = unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes();
    if !gl_function(text) {
        return found;
    }
    static MISSED: AtomicUsize = AtomicUsize::new(0);
    if opengl == 0 || module != opengl {
        if MISSED.fetch_add(1, Ordering::Relaxed) < 8 {
            log!("gl exports: {} not found in module {module:#x} (opengl32.dll at {opengl:#x})", String::from_utf8_lossy(text));
        }
        return found;
    }
    let Some(wgl) = (unsafe { GetProcAddress(opengl as _, c"wglGetProcAddress".as_ptr().cast()) }) else { return found };
    let wgl: unsafe extern "system" fn(*const u8) -> usize = unsafe { std::mem::transmute(wgl) };
    let p = unsafe { wgl(name) };
    if !real_pointer(p) {
        if MISSED.fetch_add(1, Ordering::Relaxed) < 8 {
            log!("gl exports: {} not answered by wglGetProcAddress ({p:#x}, context {:?}, renderer {})", String::from_utf8_lossy(text), current_context(), renderer());
        }
        return found;
    }
    static LOGGED: AtomicUsize = AtomicUsize::new(0);
    if LOGGED.fetch_add(1, Ordering::Relaxed) < 8 {
        log!("gl exports: {} from wglGetProcAddress", String::from_utf8_lossy(text));
    }
    p
}

static ORIG_SET_PIXEL_FORMAT: AtomicUsize = AtomicUsize::new(0);

const PFD_GENERIC_FORMAT: u32 = 0x40;
const PFD_GENERIC_ACCELERATED: u32 = 0x1000;

/// Windows' software renderer's format (OpenGL 1.1 only), not a driver's.
fn software_format(flags: u32) -> bool {
    flags & PFD_GENERIC_FORMAT != 0 && flags & PFD_GENERIC_ACCELERATED == 0
}

/// The request for a driver's format like a software one: its buffers without the
/// accumulation buffer (which the driver's formats often lack: OpenTK's mode list scoring picked
/// the GDI Generic format of Cut The Rope).
fn accelerated_request(
    found: &windows_sys::Win32::Graphics::OpenGL::PIXELFORMATDESCRIPTOR,
) -> windows_sys::Win32::Graphics::OpenGL::PIXELFORMATDESCRIPTOR {
    let mut want = *found;
    want.dwFlags &= !(PFD_GENERIC_FORMAT | PFD_GENERIC_ACCELERATED);
    want.cAccumBits = 0;
    want.cAccumRedBits = 0;
    want.cAccumGreenBits = 0;
    want.cAccumBlueBits = 0;
    want.cAccumAlphaBits = 0;
    want
}

/// The .NET program's `SetPixelFormat`: a software format replaced with the driver's closest.
unsafe extern "system" fn set_pixel_format(
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    format: i32,
    pfd: *const windows_sys::Win32::Graphics::OpenGL::PIXELFORMATDESCRIPTOR,
) -> i32 {
    use windows_sys::Win32::Graphics::OpenGL::{ChoosePixelFormat, DescribePixelFormat, PIXELFORMATDESCRIPTOR};
    let orig: unsafe extern "system" fn(windows_sys::Win32::Graphics::Gdi::HDC, i32, *const PIXELFORMATDESCRIPTOR) -> i32 =
        unsafe { std::mem::transmute(ORIG_SET_PIXEL_FORMAT.load(Ordering::Relaxed)) };
    let size = std::mem::size_of::<PIXELFORMATDESCRIPTOR>() as u32;
    let mut found: PIXELFORMATDESCRIPTOR = unsafe { std::mem::zeroed() };
    let mut format = format;
    if unsafe { DescribePixelFormat(dc, format, size, &mut found) } != 0 && software_format(found.dwFlags) {
        let want = accelerated_request(&found);
        let other = unsafe { ChoosePixelFormat(dc, &want) };
        let mut chosen: PIXELFORMATDESCRIPTOR = unsafe { std::mem::zeroed() };
        if other != 0 && unsafe { DescribePixelFormat(dc, other, size, &mut chosen) } != 0 && !software_format(chosen.dwFlags) {
            log!(
                "gl exports: pixel format {format} is Windows' software renderer: {other} instead (color {} depth {} stencil {})",
                chosen.cColorBits, chosen.cDepthBits, chosen.cStencilBits
            );
            format = other;
            return unsafe { orig(dc, format, &chosen) };
        }
        log!("gl exports: pixel format {format} is Windows' software renderer, no driver format like it");
    }
    unsafe { orig(dc, format, pfd) }
}

/// The current context's vendor and renderer (`glGetString`): "Microsoft GDI Generic" is Windows'
/// OpenGL 1.1 software renderer, which has no entry point past 1.1.
fn renderer() -> String {
    let opengl = unsafe { GetModuleHandleA(c"opengl32.dll".as_ptr().cast()) };
    let Some(f) = (unsafe { GetProcAddress(opengl, c"glGetString".as_ptr().cast()) }) else { return "?".into() };
    let f: unsafe extern "system" fn(u32) -> *const u8 = unsafe { std::mem::transmute(f) };
    let text = |name: u32| {
        let p = unsafe { f(name) };
        if p.is_null() { "?".to_string() } else { unsafe { std::ffi::CStr::from_ptr(p.cast()) }.to_string_lossy().into_owned() }
    };
    // GL_VENDOR, GL_RENDERER, GL_VERSION
    format!("{} / {} / {}", text(0x1F00), text(0x1F01), text(0x1F02))
}

/// The calling thread's current OpenGL context (`wglGetCurrentContext`), null without one.
fn current_context() -> usize {
    let opengl = unsafe { GetModuleHandleA(c"opengl32.dll".as_ptr().cast()) };
    let Some(f) = (unsafe { GetProcAddress(opengl, c"wglGetCurrentContext".as_ptr().cast()) }) else { return 0 };
    let f: unsafe extern "system" fn() -> usize = unsafe { std::mem::transmute(f) };
    unsafe { f() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn software_formats() {
        assert!(super::software_format(0x40 | 0x25));
        assert!(!super::software_format(0x40 | 0x1000 | 0x25));
        assert!(!super::software_format(0x25));
        let mut pfd: windows_sys::Win32::Graphics::OpenGL::PIXELFORMATDESCRIPTOR = unsafe { std::mem::zeroed() };
        pfd.dwFlags = 0x40 | 0x25;
        pfd.cAccumBits = 64;
        pfd.cDepthBits = 24;
        let want = super::accelerated_request(&pfd);
        assert_eq!((want.dwFlags, want.cAccumBits, want.cDepthBits), (0x25, 0, 24));
    }

    #[test]
    fn gl_functions_only() {
        assert!(super::gl_function(b"glActiveTexture"));
        assert!(super::gl_function(b"glGenBuffersARB"));
        assert!(!super::gl_function(b"wglCreateContext"));
        assert!(!super::gl_function(b"glu"));
        assert!(!super::gl_function(b"global"));
    }

    #[test]
    fn driver_failure_values() {
        assert!(!super::real_pointer(0));
        assert!(!super::real_pointer(3));
        assert!(!super::real_pointer(usize::MAX));
        assert!(super::real_pointer(0x6000_1000));
    }
}
