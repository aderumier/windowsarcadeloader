//! An OpenGL game drawn at its own size, scaled to the screen: `WAL_RINGEDGE_GL_SCALE=<w>x<h>`
//! (with `WAL_WINDOW_POPUP=1`: full screen without a display mode change).
//!
//! Initial D 8 only works with a 1360x768 window (another size, or its full screen mode,
//! crashes it at start, a screen-sized window too). Its window keeps its size during the
//! start and is enlarged to the screen 5 seconds after its first frame. The game's window
//! procedures get `WM_SIZE` with `<w>x<h>` (its classes' procedures wrapped) and its
//! `GetClientRect` reports that size: it draws that much, in the lower left corner of its
//! window's back buffer; before each `wglSwapBuffers` that
//! corner is copied (a framebuffer of its own) and drawn back over the whole back buffer,
//! scaled, aspect kept (black bars). `WAL_RINGEDGE_GL_SCALE_GLUT=1`: the same for a window GLUT
//! (glut32.dll) creates.

use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use crate::{iat, log};
use windows_sys::Win32::Foundation::RECT;

static WIDTH: AtomicU32 = AtomicU32::new(0);
static HEIGHT: AtomicU32 = AtomicU32::new(0);
static ORIG_CLIENT_RECT: AtomicUsize = AtomicUsize::new(0);

/// `WAL_RINGEDGE_GL_SCALE` set: the game's `GetClientRect` hooked. Returns whether the swaps
/// must go through [`present`].
pub(crate) fn init() -> bool {
    let Some((w, h)) = std::env::var("WAL_RINGEDGE_GL_SCALE").ok().and_then(|v| {
        let (w, h) = v.trim().split_once('x')?;
        Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?))
    }) else {
        return false;
    };
    WIDTH.store(w, Ordering::Relaxed);
    HEIGHT.store(h, Ordering::Relaxed);
    // the game's module, and with `WAL_RINGEDGE_GL_SCALE_GLUT=1` GLUT's (Border Break Air
    // Burst: glut32.dll registers the window's class, handles its size and asks its client area)
    let glut = if std::env::var("WAL_RINGEDGE_GL_SCALE_GLUT").is_ok_and(|v| v.trim() == "1") {
        unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(c"glut32.dll".as_ptr().cast()) as usize }
    } else {
        0
    };
    let modules = [Some(iat::game_module()), Some(glut).filter(|&m| m != 0)];
    for module in modules.into_iter().flatten() {
        if let Some(o) = unsafe { iat::hook_module(module, "user32.dll", "GetClientRect", get_client_rect as *const () as usize) } {
            ORIG_CLIENT_RECT.store(o, Ordering::Relaxed);
        }
        for (name, hook, orig) in [
            ("RegisterClassA", register_class_a as *const () as usize, &ORIG_REGISTER_A),
            ("RegisterClassExA", register_class_ex_a as *const () as usize, &ORIG_REGISTER_EX_A),
            ("RegisterClassExW", register_class_ex_w as *const () as usize, &ORIG_REGISTER_EX_W),
        ] {
            if let Some(o) = unsafe { iat::hook_module(module, "user32.dll", name, hook) } {
                orig.store(o, Ordering::Relaxed);
            }
        }
    }
    if glut != 0 {
        log!("glscale: GLUT's window too");
    }
    log!("glscale: drawn at {w}x{h}, scaled to the window");
    true
}

static ORIG_REGISTER_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_REGISTER_EX_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_REGISTER_EX_W: AtomicUsize = AtomicUsize::new(0);
/// The wrapped window procedures, by [`window_proc`] slot.
static PROCS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
type WindowProc = unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize;
const WRAPPERS: [WindowProc; 4] = [window_proc::<0>, window_proc::<1>, window_proc::<2>, window_proc::<3>];

/// `proc` wrapped by a free [`window_proc`] slot (itself when none is free).
fn wrap(proc: usize) -> usize {
    if proc == 0 {
        return proc;
    }
    for (slot, wrapper) in PROCS.iter().zip(WRAPPERS) {
        if slot.compare_exchange(0, proc, Ordering::Relaxed, Ordering::Relaxed).is_ok() || slot.load(Ordering::Relaxed) == proc {
            return wrapper as usize;
        }
    }
    log!("glscale: no free window procedure slot");
    proc
}

unsafe extern "system" fn window_proc<const N: usize>(window: *mut c_void, message: u32, wparam: usize, lparam: isize) -> isize {
    let proc: unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize = unsafe { std::mem::transmute(PROCS[N].load(Ordering::Relaxed)) };
    // WM_SIZE (not minimized) of a top-level window: the game's size
    let lparam = if message == 0x0005 && wparam != 1 && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetParent(window as _) }.is_null() {
        ((HEIGHT.load(Ordering::Relaxed) << 16) | (WIDTH.load(Ordering::Relaxed) & 0xFFFF)) as isize
    } else {
        lparam
    };
    unsafe { proc(window, message, wparam, lparam) }
}

unsafe extern "system" fn register_class_a(class: *mut windows_sys::Win32::UI::WindowsAndMessaging::WNDCLASSA) -> u16 {
    let orig: unsafe extern "system" fn(*mut windows_sys::Win32::UI::WindowsAndMessaging::WNDCLASSA) -> u16 = unsafe { std::mem::transmute(ORIG_REGISTER_A.load(Ordering::Relaxed)) };
    if !class.is_null() {
        let mut copy = unsafe { std::ptr::read(class) };
        copy.lpfnWndProc = unsafe { std::mem::transmute(wrap(copy.lpfnWndProc.map_or(0, |f| f as usize))) };
        return unsafe { orig(&mut copy) };
    }
    unsafe { orig(class) }
}

unsafe extern "system" fn register_class_ex_a(class: *mut windows_sys::Win32::UI::WindowsAndMessaging::WNDCLASSEXA) -> u16 {
    let orig: unsafe extern "system" fn(*mut windows_sys::Win32::UI::WindowsAndMessaging::WNDCLASSEXA) -> u16 = unsafe { std::mem::transmute(ORIG_REGISTER_EX_A.load(Ordering::Relaxed)) };
    if !class.is_null() {
        let mut copy = unsafe { std::ptr::read(class) };
        copy.lpfnWndProc = unsafe { std::mem::transmute(wrap(copy.lpfnWndProc.map_or(0, |f| f as usize))) };
        return unsafe { orig(&mut copy) };
    }
    unsafe { orig(class) }
}

unsafe extern "system" fn register_class_ex_w(class: *mut windows_sys::Win32::UI::WindowsAndMessaging::WNDCLASSEXW) -> u16 {
    let orig: unsafe extern "system" fn(*mut windows_sys::Win32::UI::WindowsAndMessaging::WNDCLASSEXW) -> u16 = unsafe { std::mem::transmute(ORIG_REGISTER_EX_W.load(Ordering::Relaxed)) };
    if !class.is_null() {
        let mut copy = unsafe { std::ptr::read(class) };
        copy.lpfnWndProc = unsafe { std::mem::transmute(wrap(copy.lpfnWndProc.map_or(0, |f| f as usize))) };
        return unsafe { orig(&mut copy) };
    }
    unsafe { orig(class) }
}

unsafe extern "system" fn get_client_rect(window: *mut c_void, rect: *mut RECT) -> i32 {
    let orig: unsafe extern "system" fn(*mut c_void, *mut RECT) -> i32 = unsafe { std::mem::transmute(ORIG_CLIENT_RECT.load(Ordering::Relaxed)) };
    let ok = unsafe { orig(window, rect) };
    if ok != 0 && !rect.is_null() && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetParent(window as _) }.is_null() {
        unsafe {
            (*rect).left = 0;
            (*rect).top = 0;
            (*rect).right = WIDTH.load(Ordering::Relaxed) as i32;
            (*rect).bottom = HEIGHT.load(Ordering::Relaxed) as i32;
        }
    }
    ok
}

/// The GL 3 functions used, from the current context.
struct Gl {
    gen_framebuffers: unsafe extern "system" fn(i32, *mut u32),
    gen_renderbuffers: unsafe extern "system" fn(i32, *mut u32),
    bind_framebuffer: unsafe extern "system" fn(u32, u32),
    bind_renderbuffer: unsafe extern "system" fn(u32, u32),
    renderbuffer_storage: unsafe extern "system" fn(u32, u32, i32, i32),
    framebuffer_renderbuffer: unsafe extern "system" fn(u32, u32, u32, u32),
    blit_framebuffer: unsafe extern "system" fn(i32, i32, i32, i32, i32, i32, i32, i32, u32, u32),
    get_integerv: unsafe extern "system" fn(u32, *mut i32),
    is_enabled: unsafe extern "system" fn(u32) -> u8,
    enable: unsafe extern "system" fn(u32),
    disable: unsafe extern "system" fn(u32),
    clear_color: unsafe extern "system" fn(f32, f32, f32, f32),
    get_floatv: unsafe extern "system" fn(u32, *mut f32),
    clear: unsafe extern "system" fn(u32),
    color_mask: unsafe extern "system" fn(u8, u8, u8, u8),
    get_booleanv: unsafe extern "system" fn(u32, *mut u8),
    read_buffer: unsafe extern "system" fn(u32),
    draw_buffer: unsafe extern "system" fn(u32),
}

fn gl() -> Option<&'static Gl> {
    static GL: std::sync::OnceLock<Option<Gl>> = std::sync::OnceLock::new();
    GL.get_or_init(|| unsafe {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        let module = GetModuleHandleA(c"opengl32.dll".as_ptr().cast());
        let wgl: unsafe extern "system" fn(*const c_char) -> usize = std::mem::transmute(GetProcAddress(module, c"wglGetProcAddress".as_ptr().cast())?);
        let ext = |name: &CStr| -> Option<usize> { Some(wgl(name.as_ptr())).filter(|&f| f > 3) };
        let core = |name: &CStr| -> Option<usize> { GetProcAddress(module, name.as_ptr().cast()).map(|f| f as usize) };
        Some(Gl {
            gen_framebuffers: std::mem::transmute(ext(c"glGenFramebuffers")?),
            gen_renderbuffers: std::mem::transmute(ext(c"glGenRenderbuffers")?),
            bind_framebuffer: std::mem::transmute(ext(c"glBindFramebuffer")?),
            bind_renderbuffer: std::mem::transmute(ext(c"glBindRenderbuffer")?),
            renderbuffer_storage: std::mem::transmute(ext(c"glRenderbufferStorage")?),
            framebuffer_renderbuffer: std::mem::transmute(ext(c"glFramebufferRenderbuffer")?),
            blit_framebuffer: std::mem::transmute(ext(c"glBlitFramebuffer")?),
            get_integerv: std::mem::transmute(core(c"glGetIntegerv")?),
            is_enabled: std::mem::transmute(core(c"glIsEnabled")?),
            enable: std::mem::transmute(core(c"glEnable")?),
            disable: std::mem::transmute(core(c"glDisable")?),
            clear_color: std::mem::transmute(core(c"glClearColor")?),
            get_floatv: std::mem::transmute(core(c"glGetFloatv")?),
            clear: std::mem::transmute(core(c"glClear")?),
            color_mask: std::mem::transmute(core(c"glColorMask")?),
            get_booleanv: std::mem::transmute(core(c"glGetBooleanv")?),
            read_buffer: std::mem::transmute(core(c"glReadBuffer")?),
            draw_buffer: std::mem::transmute(core(c"glDrawBuffer")?),
        })
    })
    .as_ref()
}

const READ_FRAMEBUFFER: u32 = 0x8CA8;
const DRAW_FRAMEBUFFER: u32 = 0x8CA9;
const RENDERBUFFER: u32 = 0x8D41;
const COLOR_ATTACHMENT0: u32 = 0x8CE0;
const COLOR_BUFFER_BIT: u32 = 0x4000;
const SCISSOR_TEST: u32 = 0x0C11;
const LINEAR: u32 = 0x2601;
const NEAREST: u32 = 0x2600;
/// GL_BACK: the window's back buffer.
const BACK: u32 = 0x0405;

/// Before a swap: the game's `<w>x<h>` corner scaled over the window's back buffer.
pub(crate) unsafe fn present(hdc: *mut c_void) {
    let (w, h) = (WIDTH.load(Ordering::Relaxed) as i32, HEIGHT.load(Ordering::Relaxed) as i32);
    if w == 0 {
        return;
    }
    let Some(gl) = gl() else {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| log!("glscale: no framebuffer objects (GL 3): not scaled"));
        return;
    };
    let window = unsafe { windows_sys::Win32::Graphics::Gdi::WindowFromDC(hdc as _) };
    let mut rect = unsafe { std::mem::zeroed::<RECT>() };
    // the real size (not the game's GetClientRect)
    let orig = |window, rect: &mut RECT| unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(window, rect) };
    if window.is_null() || orig(window, &mut rect) == 0 {
        return;
    }
    let (mut ww, mut wh) = (rect.right - rect.left, rect.bottom - rect.top);
    // the window enlarged to the screen once the game has started
    static FIRST: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    static ENLARGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let first = *FIRST.get_or_init(std::time::Instant::now);
    if !ENLARGED.load(Ordering::Relaxed) && first.elapsed().as_secs() >= 5 {
        ENLARGED.store(true, Ordering::Relaxed);
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GA_ROOT, GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, SetWindowPos, SWP_ASYNCWINDOWPOS, SWP_NOZORDER, SWP_NOACTIVATE};
        let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        // native Windows: one line taller than the screen. An OpenGL window of exactly the
        // screen's size goes full screen (its own presentation): nothing of it was shown, the
        // desktop seen through it (Initial D 6/7/8, Shining Force, Border Break); the extra line
        // is off the screen
        let sh = if crate::registry::under_wine() { sh } else { sh + 1 };
        let top = unsafe { GetAncestor(window, GA_ROOT) };
        // asynchronous: a game drawing from its own render thread (Border Break Scramble) has its
        // window thread waiting for that frame, a synchronous resize never returned
        unsafe { SetWindowPos(top, std::ptr::null_mut(), 0, 0, sw, sh, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS) };
        log!("glscale: window enlarged to {sw}x{sh}");
        if orig(window, &mut rect) != 0 {
            (ww, wh) = (rect.right - rect.left, rect.bottom - rect.top);
        }
    }
    unsafe { off_full_screen(hdc) };
    if ww > 0 && wh > 0 && (ww != w || wh != h) {
        unsafe { blit_scaled(gl, w, h, ww, wh, false) };
    }
    // `WAL_SCREENSHOT` here too (RingEdge games' `WAL_RINGEDGE_GL_SCALE`): the screen's own
    // capture of their full screen window is black on Windows
    unsafe { capture(hdc) };
}

/// The copy's framebuffer (the game's last picture, unscaled), made again for another size.
static FBO: AtomicU32 = AtomicU32::new(0);
static FBO_SIZE: AtomicU32 = AtomicU32::new(0);
/// The OpenGL context [`FBO`] belongs to (another context: made again; P's Attack's MAME made its
/// window and context again on its hard reset, the old name scaled a black picture).
static FBO_CONTEXT: AtomicUsize = AtomicUsize::new(0);

/// The calling thread's current OpenGL context, 0 without one.
fn current_context() -> usize {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    unsafe {
        let module = GetModuleHandleA(c"opengl32.dll".as_ptr().cast());
        if module.is_null() {
            return 0;
        }
        let Some(f) = GetProcAddress(module, c"wglGetCurrentContext".as_ptr().cast()) else { return 0 };
        let current: unsafe extern "system" fn() -> usize = std::mem::transmute(f);
        current()
    }
}

/// Whether the framebuffer `fbo` made in `fbo_context` at `fbo_size` serves `size` in `context`.
fn fbo_reusable(fbo: u32, fbo_context: usize, fbo_size: u32, context: usize, size: u32) -> bool {
    fbo != 0 && fbo_context == context && fbo_size == size
}

#[cfg(test)]
mod fbo_tests {
    #[test]
    fn made_again_for_another_context_or_size() {
        assert!(super::fbo_reusable(3, 0x10, 0x0400_0300, 0x10, 0x0400_0300));
        assert!(!super::fbo_reusable(3, 0x10, 0x0400_0300, 0x20, 0x0400_0300)); // a new context
        assert!(!super::fbo_reusable(3, 0x10, 0x0400_0300, 0x10, 0x0500_0300));
        assert!(!super::fbo_reusable(0, 0x10, 0x0400_0300, 0x10, 0x0400_0300));
    }
}
/// The game's pictures scaled ([`blit_scaled`] ran): its copies of the shown picture read from
/// [`FBO`].
static SCALED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The `w`x`h` lower left corner of the bound window's back buffer drawn over all of it
/// (`ww`x`wh`), centered, aspect kept (black bars) unless `stretch`; the game's GL state kept.
unsafe fn blit_scaled(gl: &Gl, w: i32, h: i32, ww: i32, wh: i32, stretch: bool) {
    unsafe {
        // the game's state, restored after
        let (mut read, mut draw) = (0, 0);
        (gl.get_integerv)(0x8CAA, &mut read); // GL_READ_FRAMEBUFFER_BINDING
        (gl.get_integerv)(0x8CA6, &mut draw); // GL_DRAW_FRAMEBUFFER_BINDING
        let scissor = (gl.is_enabled)(SCISSOR_TEST);
        let mut color = [0f32; 4];
        (gl.get_floatv)(0x0C22, color.as_mut_ptr()); // GL_COLOR_CLEAR_VALUE
        let mut mask = [0u8; 4];
        (gl.get_booleanv)(0x0C23, mask.as_mut_ptr()); // GL_COLOR_WRITEMASK

        let size = (w as u32) << 16 | h as u32;
        let mut fbo = FBO.load(Ordering::Relaxed);
        let context = current_context();
        if !fbo_reusable(fbo, FBO_CONTEXT.load(Ordering::Relaxed), FBO_SIZE.load(Ordering::Relaxed), context, size) {
            let mut rb = 0;
            // another context's: its names are not this one's (that context gone with them)
            if fbo == 0 || FBO_CONTEXT.load(Ordering::Relaxed) != context {
                (gl.gen_framebuffers)(1, &mut fbo);
                FBO_CONTEXT.store(context, Ordering::Relaxed);
            }
            (gl.gen_renderbuffers)(1, &mut rb);
            (gl.bind_renderbuffer)(RENDERBUFFER, rb);
            (gl.renderbuffer_storage)(RENDERBUFFER, 0x8058, w, h); // GL_RGBA8
            (gl.bind_framebuffer)(DRAW_FRAMEBUFFER, fbo);
            (gl.framebuffer_renderbuffer)(DRAW_FRAMEBUFFER, COLOR_ATTACHMENT0, RENDERBUFFER, rb);
            FBO.store(fbo, Ordering::Relaxed);
            FBO_SIZE.store(size, Ordering::Relaxed);
            log!("glscale: {w}x{h} scaled to {ww}x{wh}{}", if stretch { " (stretched)" } else { "" });
        }
        (gl.disable)(SCISSOR_TEST);
        // the corner into the framebuffer, read from the back buffer about to be shown (the
        // window's read buffer may be the front one: Exception's screen copies, the last shown
        // picture copied, black)
        (gl.bind_framebuffer)(READ_FRAMEBUFFER, 0);
        (gl.bind_framebuffer)(DRAW_FRAMEBUFFER, 0);
        let (mut read_buffer, mut draw_buffer) = (0, 0);
        (gl.get_integerv)(0x0C02, &mut read_buffer); // GL_READ_BUFFER (the window's)
        (gl.get_integerv)(0x0C01, &mut draw_buffer); // GL_DRAW_BUFFER
        (gl.read_buffer)(BACK);
        (gl.bind_framebuffer)(DRAW_FRAMEBUFFER, fbo);
        (gl.blit_framebuffer)(0, 0, w, h, 0, 0, w, h, COLOR_BUFFER_BIT, NEAREST);
        SCALED.store(true, Ordering::Relaxed);
        // the back buffer black, the picture over it, aspect kept, centered
        (gl.bind_framebuffer)(DRAW_FRAMEBUFFER, 0);
        (gl.draw_buffer)(BACK);
        (gl.color_mask)(1, 1, 1, 1);
        (gl.clear_color)(0.0, 0.0, 0.0, 1.0);
        (gl.clear)(COLOR_BUFFER_BIT);
        let (sw, sh) = if stretch {
            (ww, wh)
        } else if ww as i64 * h as i64 > wh as i64 * w as i64 {
            (wh * w / h, wh)
        } else {
            (ww, ww * h / w)
        };
        let (x, y) = ((ww - sw) / 2, (wh - sh) / 2);
        (gl.bind_framebuffer)(READ_FRAMEBUFFER, fbo);
        (gl.blit_framebuffer)(0, 0, w, h, x, y, x + sw, y + sh, COLOR_BUFFER_BIT, LINEAR);

        // the window's buffers as the game left them, then its framebuffers
        (gl.bind_framebuffer)(READ_FRAMEBUFFER, 0);
        (gl.read_buffer)(read_buffer as u32);
        (gl.draw_buffer)(draw_buffer as u32);
        (gl.bind_framebuffer)(READ_FRAMEBUFFER, read as u32);
        (gl.bind_framebuffer)(DRAW_FRAMEBUFFER, draw as u32);
        if scissor != 0 {
            (gl.enable)(SCISSOR_TEST);
        }
        (gl.clear_color)(color[0], color[1], color[2], color[3]);
        (gl.color_mask)(mask[0], mask[1], mask[2], mask[3]);
    }
}

/// `WAL_GL_SCALE`: any OpenGL game drawn at a size of its own, scaled to its window (the
/// Windows launcher's default `auto`; `WAL_RINGEDGE_GL_SCALE` is the RingEdge games' own).
///
/// With the display mode kept (`WAL_NO_MODE_CHANGE`) and the window made screen-sized
/// (`WAL_WINDOW_SIZE=screen`), a game setting its viewport to its mode's size draws in the lower
/// left corner of the window. Before each swap (`gdi32!SwapBuffers`, `opengl32!wglSwapBuffers` of
/// the game and its directory's DLLs: SDL, GLFW), when the viewport is that size and the window
/// is larger, the corner is scaled over the window ([`blit_scaled`]): aspect kept, unless
/// `WAL_KEEP_ASPECT_RATIO=0` and the game is not 4:3. `auto`: that size is the one the game gave
/// its window (`window::requested`); `<w>x<h>`: that size. A game setting its viewport from its
/// window's real size draws at the screen's resolution itself: left alone.
static AUTO_SIZE: AtomicU32 = AtomicU32::new(0);
static AUTO_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// [`scale_off`]: screenshots only.
static SCALE_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A game laying its picture out in its window itself (UltraPin's frontend, turned upright):
/// `WAL_GL_SCALE` leaves its swaps alone (the screenshots still taken).
pub fn scale_off() {
    SCALE_OFF.store(true, Ordering::Relaxed);
}
static ORIG_GDI_SWAP: AtomicUsize = AtomicUsize::new(0);
static ORIG_WGL_SWAP: AtomicUsize = AtomicUsize::new(0);

/// `WAL_GL_SCALE=auto`: the windows' requested sizes are needed (`window::requested`).
pub fn auto() -> bool {
    std::env::var("WAL_GL_SCALE").is_ok_and(|v| v.trim() == "auto")
}

pub fn init_generic() {
    let Ok(value) = std::env::var("WAL_GL_SCALE") else { return };
    let value = value.trim().to_string();
    // the RingEdge games' own scaling (`cg.rs`) swaps through it already
    if WIDTH.load(Ordering::Relaxed) != 0 || std::env::var("WAL_RINGEDGE_GL_SCALE").is_ok() {
        return;
    }
    if value != "auto" {
        let Some((w, h)) = value.split_once('x').and_then(|(w, h)| Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?))) else {
            return;
        };
        AUTO_SIZE.store(w << 16 | h, Ordering::Relaxed);
    }
    AUTO_ON.store(true, Ordering::Relaxed);
    // the game's copies of the shown picture (its front buffer) from its last unscaled picture
    crate::late_hooks::hook("opengl32.dll", "glCopyTexImage2D", copy_tex_image as *const () as usize, &ORIG_COPY_TEX_IMAGE);
    crate::late_hooks::hook("opengl32.dll", "glCopyTexSubImage2D", copy_tex_sub_image as *const () as usize, &ORIG_COPY_TEX_SUB_IMAGE);
    crate::late_hooks::hook("opengl32.dll", "glReadPixels", read_pixels as *const () as usize, &ORIG_READ_PIXELS);
    crate::late_hooks::hook("gdi32.dll", "SwapBuffers", gdi_swap as *const () as usize, &ORIG_GDI_SWAP);
    crate::late_hooks::hook("opengl32.dll", "wglSwapBuffers", wgl_swap as *const () as usize, &ORIG_WGL_SWAP);
    // a renderer taking wglSwapBuffers from GetProcAddress (Wine's wined3d.dll a dump ships:
    // KOF Maximum Impact Regulation A drew its 640x480 picture in the window's corner)
    crate::late_hooks::hook("kernel32.dll", "GetProcAddress", get_proc_address as *const () as usize, &ORIG_GET_PROC);
    log!("glscale: OpenGL pictures of the game's own size scaled to the window ({value})");
}

static ORIG_GET_PROC: AtomicUsize = AtomicUsize::new(0);
/// The real `wglSwapBuffers` handed out by `GetProcAddress`.
static ORIG_PROC_SWAP: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn get_proc_address(module: *mut c_void, name: *const u8) -> usize {
    let orig: unsafe extern "system" fn(*mut c_void, *const u8) -> usize = unsafe { std::mem::transmute(ORIG_GET_PROC.load(Ordering::Relaxed)) };
    let f = unsafe { orig(module, name) };
    // by name (not an ordinal); our own hook never handed back as the original
    if f != 0 && f != proc_swap as *const () as usize && name as usize > 0xffff && unsafe { CStr::from_ptr(name.cast()) }.to_bytes() == b"wglSwapBuffers" {
        ORIG_PROC_SWAP.store(f, Ordering::Relaxed);
        return proc_swap as *const () as usize;
    }
    f
}

unsafe extern "system" fn proc_swap(hdc: *mut c_void) -> i32 {
    unsafe { generic_present(hdc) };
    let orig: unsafe extern "system" fn(*mut c_void) -> i32 = unsafe { std::mem::transmute(ORIG_PROC_SWAP.load(Ordering::Relaxed)) };
    unsafe { orig(hdc) }
}

unsafe extern "system" fn gdi_swap(hdc: *mut c_void) -> i32 {
    unsafe { generic_present(hdc) };
    let orig: unsafe extern "system" fn(*mut c_void) -> i32 = unsafe { std::mem::transmute(ORIG_GDI_SWAP.load(Ordering::Relaxed)) };
    unsafe { orig(hdc) }
}

unsafe extern "system" fn wgl_swap(hdc: *mut c_void) -> i32 {
    unsafe { generic_present(hdc) };
    let orig: unsafe extern "system" fn(*mut c_void) -> i32 = unsafe { std::mem::transmute(ORIG_WGL_SWAP.load(Ordering::Relaxed)) };
    unsafe { orig(hdc) }
}

/// The current context's OpenGL (a swap of a DC without one: nothing).
pub(crate) fn has_context() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    unsafe {
        let module = GetModuleHandleA(c"opengl32.dll".as_ptr().cast());
        if module.is_null() {
            return false;
        }
        let Some(f) = GetProcAddress(module, c"wglGetCurrentContext".as_ptr().cast()) else { return false };
        let current: unsafe extern "system" fn() -> usize = std::mem::transmute(f);
        current() != 0
    }
}

unsafe fn generic_present(hdc: *mut c_void) {
    if !AUTO_ON.load(Ordering::Relaxed) || !has_context() {
        return;
    }
    unsafe { keep_window_size(hdc) };
    unsafe { off_full_screen(hdc) };
    if !SCALE_OFF.load(Ordering::Relaxed) {
        unsafe { generic_scale(hdc) };
    }
    unsafe { capture(hdc) };
}

/// Native Windows: the swapped window, a top-level window of this thread, put back at the
/// forced size (`WAL_WINDOW_SIZE`) when the game sized it by a way the window hooks miss
/// (Powerboat GT's 1024x768 window, its picture in a corner of the screen, the desktop around).
unsafe fn keep_window_size(hdc: *mut c_void) {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetWindowThreadProcessId};
    static UNDER_WINE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *UNDER_WINE.get_or_init(crate::registry::under_wine) {
        return;
    }
    let window = unsafe { windows_sys::Win32::Graphics::Gdi::WindowFromDC(hdc as _) };
    if window.is_null() {
        return;
    }
    let top = unsafe { GetAncestor(window, GA_ROOT) };
    let (window_thread, current) = (unsafe { GetWindowThreadProcessId(top, std::ptr::null_mut()) }, unsafe { GetCurrentThreadId() });
    static TRACED: std::sync::Once = std::sync::Once::new();
    TRACED.call_once(|| {
        let mut r = unsafe { std::mem::zeroed::<RECT>() };
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(top, &mut r) };
        log!(
            "glscale: swapped window {window:?}, top-level {top:?} at {},{} {}x{}, its thread {window_thread}, swapping thread {current}",
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top
        );
    });
    // another thread's window: a synchronous move would wait for its messages
    if !own_thread(window_thread, current) {
        return;
    }
    if crate::window::keep_forced_size(top as _) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| log!("glscale: the OpenGL window put back at the forced size"));
    }
}

fn own_thread(window_thread: u32, current: u32) -> bool {
    window_thread != 0 && window_thread == current
}

#[cfg(test)]
mod keep_size_tests {
    #[test]
    fn only_this_threads_windows() {
        assert!(super::own_thread(12, 12));
        assert!(!super::own_thread(12, 13));
        assert!(!super::own_thread(0, 0));
    }
}

static ORIG_COPY_TEX_IMAGE: AtomicUsize = AtomicUsize::new(0);
static ORIG_COPY_TEX_SUB_IMAGE: AtomicUsize = AtomicUsize::new(0);
static ORIG_READ_PIXELS: AtomicUsize = AtomicUsize::new(0);

/// A read of the window's front buffer (the picture shown) to take from the game's last picture:
/// scaled pictures, the window's framebuffer read (`read_binding` 0), its front buffer
/// (`GL_FRONT`, `GL_FRONT_LEFT`). Exception copies the shown picture for its blur: the scaled
/// one, a second smaller picture over its own.
fn reads_last_picture(scaled: bool, fbo: u32, read_binding: i32, read_buffer: i32) -> bool {
    scaled && fbo != 0 && read_binding == 0 && matches!(read_buffer, 0x0404 | 0x0400)
}

/// `call` reading from the game's last unscaled picture when it reads the shown one.
unsafe fn from_last_picture<R>(call: impl FnOnce() -> R) -> R {
    let Some(gl) = gl() else { return call() };
    let fbo = FBO.load(Ordering::Relaxed);
    let (mut binding, mut buffer) = (0, 0);
    unsafe {
        (gl.get_integerv)(0x8CAA, &mut binding); // GL_READ_FRAMEBUFFER_BINDING
        (gl.get_integerv)(0x0C02, &mut buffer); // GL_READ_BUFFER
    }
    if !reads_last_picture(SCALED.load(Ordering::Relaxed), fbo, binding, buffer) || FBO_CONTEXT.load(Ordering::Relaxed) != current_context() {
        return call();
    }
    unsafe { (gl.bind_framebuffer)(READ_FRAMEBUFFER, fbo) };
    let r = call();
    unsafe { (gl.bind_framebuffer)(READ_FRAMEBUFFER, 0) };
    r
}

unsafe extern "system" fn copy_tex_image(target: u32, level: i32, format: u32, x: i32, y: i32, w: i32, h: i32, border: i32) {
    let orig: unsafe extern "system" fn(u32, i32, u32, i32, i32, i32, i32, i32) = unsafe { std::mem::transmute(ORIG_COPY_TEX_IMAGE.load(Ordering::Relaxed)) };
    unsafe { from_last_picture(|| orig(target, level, format, x, y, w, h, border)) }
}

unsafe extern "system" fn copy_tex_sub_image(target: u32, level: i32, xoff: i32, yoff: i32, x: i32, y: i32, w: i32, h: i32) {
    let orig: unsafe extern "system" fn(u32, i32, i32, i32, i32, i32, i32, i32) = unsafe { std::mem::transmute(ORIG_COPY_TEX_SUB_IMAGE.load(Ordering::Relaxed)) };
    unsafe { from_last_picture(|| orig(target, level, xoff, yoff, x, y, w, h)) }
}

unsafe extern "system" fn read_pixels(x: i32, y: i32, w: i32, h: i32, format: u32, kind: u32, data: *mut c_void) {
    let orig: unsafe extern "system" fn(i32, i32, i32, i32, u32, u32, *mut c_void) = unsafe { std::mem::transmute(ORIG_READ_PIXELS.load(Ordering::Relaxed)) };
    unsafe { from_last_picture(|| orig(x, y, w, h, format, kind, data)) }
}

#[cfg(test)]
mod last_picture_tests {
    #[test]
    fn front_buffer_reads_only() {
        // Exception's copy of the shown picture once scaled
        assert!(super::reads_last_picture(true, 3, 0, 0x0404));
        assert!(super::reads_last_picture(true, 3, 0, 0x0400));
        // its own framebuffer, the back buffer, nothing scaled yet
        assert!(!super::reads_last_picture(true, 3, 5, 0x0404));
        assert!(!super::reads_last_picture(true, 3, 0, 0x0405));
        assert!(!super::reads_last_picture(false, 3, 0, 0x0404));
        assert!(!super::reads_last_picture(true, 0, 0, 0x0404));
    }
}

/// Native Windows: an OpenGL window covering exactly the screen goes full screen (its own
/// presentation) and nothing of it is shown, the desktop seen through it: made one line taller
/// (off the screen), checked at the swaps (the game may size its window itself: Project DIVA
/// Arcade Future Tone, KanColle Arcade).
/// A window rectangle (left, top, right, bottom) exactly the screen's.
fn covers_screen(r: (i32, i32, i32, i32), sw: i32, sh: i32) -> bool {
    r == (0, 0, sw, sh)
}

unsafe fn off_full_screen(hdc: *mut c_void) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetSystemMetrics, GetWindowRect, SM_CXSCREEN, SM_CYSCREEN, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos,
    };
    static UNDER_WINE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *UNDER_WINE.get_or_init(crate::registry::under_wine) {
        return;
    }
    let window = unsafe { windows_sys::Win32::Graphics::Gdi::WindowFromDC(hdc as _) };
    if window.is_null() {
        return;
    }
    let top = unsafe { GetAncestor(window, GA_ROOT) };
    let mut r = unsafe { std::mem::zeroed::<RECT>() };
    let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    if unsafe { GetWindowRect(top, &mut r) } == 0 || !covers_screen((r.left, r.top, r.right, r.bottom), sw, sh) {
        return;
    }
    unsafe { SetWindowPos(top, std::ptr::null_mut(), 0, 0, sw, sh + 1, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS) };
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| log!("glscale: the screen-sized OpenGL window one line taller (shown, not full screen)"));
}

/// `WAL_SCREENSHOT`: the back buffer about to be shown saved (the screen's own capture is black
/// for a full screen OpenGL window on Windows: shown without the desktop compositor).
unsafe fn capture(hdc: *mut c_void) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    let Some(path) = crate::screenshot::screenshot_due() else { return };
    let window = unsafe { windows_sys::Win32::Graphics::Gdi::WindowFromDC(hdc as _) };
    let mut rect = unsafe { std::mem::zeroed::<RECT>() };
    if window.is_null() || unsafe { GetClientRect(window, &mut rect) } == 0 {
        return;
    }
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    if w <= 0 || h <= 0 {
        return;
    }
    unsafe {
        let module = GetModuleHandleA(c"opengl32.dll".as_ptr().cast());
        let (Some(read_buffer), Some(read_pixels), Some(get)) = (
            GetProcAddress(module, c"glReadBuffer".as_ptr().cast()),
            GetProcAddress(module, c"glReadPixels".as_ptr().cast()),
            GetProcAddress(module, c"glGetIntegerv".as_ptr().cast()),
        ) else {
            return;
        };
        let read_buffer: unsafe extern "system" fn(u32) = std::mem::transmute(read_buffer);
        let read_pixels: unsafe extern "system" fn(i32, i32, i32, i32, u32, u32, *mut c_void) = std::mem::transmute(read_pixels);
        let get: unsafe extern "system" fn(u32, *mut i32) = std::mem::transmute(get);
        // the read framebuffer and buffer restored after
        let (mut fbo, mut buffer) = (0i32, 0i32);
        get(0x8CAA, &mut fbo); // GL_READ_FRAMEBUFFER_BINDING
        get(0x0C02, &mut buffer); // GL_READ_BUFFER
        let bind = gl().map(|g| g.bind_framebuffer);
        if let Some(bind) = bind {
            bind(0x8CA8, 0); // GL_READ_FRAMEBUFFER
        }
        read_buffer(0x0405); // GL_BACK
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        read_pixels(0, 0, w, h, 0x80E1, 0x1401, pixels.as_mut_ptr().cast()); // BGRA, bytes
        read_buffer(buffer as u32);
        if let Some(bind) = bind {
            bind(0x8CA8, fbo as u32);
        }
        let row = (w * 4) as usize;
        let flipped: Vec<u8> = pixels.chunks(row).rev().flatten().copied().collect();
        if let Err(e) = crate::screenshot::write_bmp(&path, w as u32, h as u32, &flipped) {
            log!("screenshot: {path}: {e}");
        }
    }
}

unsafe fn generic_scale(hdc: *mut c_void) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetClientRect};
    let window = unsafe { windows_sys::Win32::Graphics::Gdi::WindowFromDC(hdc as _) };
    let mut rect = unsafe { std::mem::zeroed::<RECT>() };
    if window.is_null() || unsafe { GetClientRect(window, &mut rect) } == 0 {
        return;
    }
    let (ww, wh) = (rect.right - rect.left, rect.bottom - rect.top);
    let fixed = AUTO_SIZE.load(Ordering::Relaxed);
    static TRACED: std::sync::Once = std::sync::Once::new();
    TRACED.call_once(|| {
        let top = unsafe { GetAncestor(window, GA_ROOT) };
        let mut viewport = [0i32; 4];
        if let Some(gl) = gl() {
            unsafe { (gl.get_integerv)(0x0BA2, viewport.as_mut_ptr()) };
        }
        log!("glscale: first swap: window {ww}x{wh}, requested {:?}, viewport {viewport:?}", crate::window::requested(top as _));
    });
    let (w, h) = if fixed != 0 {
        ((fixed >> 16) as i32, (fixed & 0xFFFF) as i32)
    } else {
        let top = unsafe { GetAncestor(window, GA_ROOT) };
        match crate::window::requested_or_mode(top as _) {
            Some((w, h)) => (w as i32, h as i32),
            None => return,
        }
    };
    if w <= 0 || h <= 0 || ww <= 0 || wh <= 0 || (w, h) == (ww, wh) || w > ww || h > wh {
        return;
    }
    let Some(gl) = gl() else {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| log!("glscale: no framebuffer objects (GL 3): not scaled"));
        return;
    };
    // only a picture drawn at that size (a viewport of the window's size: drawn at full size)
    let mut viewport = [0i32; 4];
    unsafe { (gl.get_integerv)(0x0BA2, viewport.as_mut_ptr()) }; // GL_VIEWPORT
    // (or inside it: Exception's 4:3 viewport [160, 0, 960, 720] in its 1280x720 picture; a
    // pixel or two off: Wine's wined3d presents through a [1, 1, 640, 480] viewport)
    let inside = viewport[0] >= 0 && viewport[1] >= 0 && viewport[2] > 0 && viewport[3] > 0
        && viewport[0] + viewport[2] <= w + 2 && viewport[1] + viewport[3] <= h + 2;
    if fixed == 0 && !inside {
        return;
    }
    let stretch = std::env::var("WAL_KEEP_ASPECT_RATIO").is_ok_and(|v| v.trim() == "0") && w * 3 != h * 4;
    unsafe { blit_scaled(gl, w, h, ww, wh, stretch) };
}

#[cfg(test)]
mod tests {
    use super::covers_screen;

    #[test]
    fn only_a_window_exactly_the_screen() {
        assert!(covers_screen((0, 0, 1920, 1080), 1920, 1080));
        // already one line taller: left alone
        assert!(!covers_screen((0, 0, 1920, 1081), 1920, 1080));
        assert!(!covers_screen((0, 0, 1280, 720), 1920, 1080));
        assert!(!covers_screen((1, 0, 1921, 1080), 1920, 1080));
    }
}
