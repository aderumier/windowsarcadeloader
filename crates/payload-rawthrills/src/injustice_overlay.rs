//! Injustice Arcade's card binders, drawn over the game before each `SwapBuffers` (the mobile
//! simulation renders with OpenGL): the binders' canvas (`injustice_binder`, drawn again when
//! something changed) in a texture, one quad over the screen. Fixed-function GL with the
//! game's state saved around it.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use wal_payload_common::{iat, log};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{HDC, WindowFromDC};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::injustice_binder;

static SWAP_BUFFERS: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn init() {
    match unsafe { iat::hook("gdi32.dll", "SwapBuffers", swap_buffers as *const () as usize) } {
        Some(o) => SWAP_BUFFERS.store(o, Ordering::Relaxed),
        None => log!("injustice: SwapBuffers not imported, no card binder"),
    }
}

unsafe extern "system" fn swap_buffers(hdc: HDC) -> i32 {
    if injustice_binder::visible()
        && let Some(gl) = Gl::get()
    {
        unsafe { draw(gl, hdc) };
    }
    let f: unsafe extern "system" fn(HDC) -> i32 = unsafe { std::mem::transmute(SWAP_BUFFERS.load(Ordering::Relaxed)) };
    unsafe { f(hdc) }
}

// ── GL entry points ─────────────────────────────────────────────────────────────────────────

const GL_ALL_ATTRIB_BITS: u32 = 0x000f_ffff;
const GL_CLIENT_PIXEL_STORE_BIT: u32 = 1;
const GL_MODELVIEW: u32 = 0x1700;
const GL_PROJECTION: u32 = 0x1701;
const GL_TEXTURE: u32 = 0x1702;
const GL_QUADS: u32 = 7;
const GL_BLEND: u32 = 0x0be2;
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_SRC_ALPHA: u32 = 0x0302;
const GL_ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_RGBA8: i32 = 0x8058;
const GL_BGRA: u32 = 0x80e1;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_NEAREST: i32 = 0x2600;
const GL_TEXTURE_ENV: u32 = 0x2300;
const GL_TEXTURE_ENV_MODE: u32 = 0x2200;
const GL_REPLACE: i32 = 0x1e01;
const GL_UNPACK_ALIGNMENT: u32 = 0x0cf5;
const GL_UNPACK_ROW_LENGTH: u32 = 0x0cf2;
const GL_UNPACK_SKIP_ROWS: u32 = 0x0cf3;
const GL_UNPACK_SKIP_PIXELS: u32 = 0x0cf4;
const GL_CURRENT_PROGRAM: u32 = 0x8b8d;
const GL_DRAW_FRAMEBUFFER_BINDING: u32 = 0x8ca6;
const GL_FRAMEBUFFER: u32 = 0x8d40;
const GL_VERTEX_ARRAY_BINDING: u32 = 0x85b5;
const GL_ACTIVE_TEXTURE: u32 = 0x84e0;
const GL_TEXTURE0: u32 = 0x84c0;
const GL_PIXEL_UNPACK_BUFFER: u32 = 0x88ec;
const GL_PIXEL_UNPACK_BUFFER_BINDING: u32 = 0x88ef;
const GL_SAMPLER_BINDING: u32 = 0x8919;
/// Disabled for the overlay (blending and texturing are set up explicitly).
const GL_DISABLED: [u32; 11] = [
    0x0b71, // depth test
    0x0b90, // stencil test
    0x0c11, // scissor test
    0x0b44, // cull face
    0x0de1, // texture 2d
    0x0b50, // lighting
    0x0bc0, // alpha test
    0x0b60, // fog
    0x8db9, // framebuffer sRGB
    0x0bf2, // color logic op
    0x8513, // texture cube map
];

#[allow(non_snake_case)]
struct Gl {
    glPushAttrib: unsafe extern "system" fn(u32),
    glPopAttrib: unsafe extern "system" fn(),
    glPushClientAttrib: unsafe extern "system" fn(u32),
    glPopClientAttrib: unsafe extern "system" fn(),
    glMatrixMode: unsafe extern "system" fn(u32),
    glPushMatrix: unsafe extern "system" fn(),
    glPopMatrix: unsafe extern "system" fn(),
    glLoadIdentity: unsafe extern "system" fn(),
    glOrtho: unsafe extern "system" fn(f64, f64, f64, f64, f64, f64),
    glViewport: unsafe extern "system" fn(i32, i32, i32, i32),
    glDisable: unsafe extern "system" fn(u32),
    glEnable: unsafe extern "system" fn(u32),
    glBlendFunc: unsafe extern "system" fn(u32, u32),
    glColor4f: unsafe extern "system" fn(f32, f32, f32, f32),
    glBegin: unsafe extern "system" fn(u32),
    glEnd: unsafe extern "system" fn(),
    glVertex2f: unsafe extern "system" fn(f32, f32),
    glTexCoord2f: unsafe extern "system" fn(f32, f32),
    glGenTextures: unsafe extern "system" fn(i32, *mut u32),
    glBindTexture: unsafe extern "system" fn(u32, u32),
    glTexImage2D: unsafe extern "system" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
    glTexParameteri: unsafe extern "system" fn(u32, u32, i32),
    glTexEnvi: unsafe extern "system" fn(u32, u32, i32),
    glPixelStorei: unsafe extern "system" fn(u32, i32),
    glGetIntegerv: unsafe extern "system" fn(u32, *mut i32),
    wglGetProcAddress: unsafe extern "system" fn(*const u8) -> usize,
    wglGetCurrentContext: unsafe extern "system" fn() -> usize,
}

impl Gl {
    fn get() -> Option<&'static Gl> {
        static GL: OnceLock<Option<Gl>> = OnceLock::new();
        GL.get_or_init(|| unsafe {
            let name: Vec<u16> = "opengl32.dll\0".encode_utf16().collect();
            let mut m = GetModuleHandleW(name.as_ptr());
            if m.is_null() {
                m = LoadLibraryW(name.as_ptr());
            }
            if m.is_null() {
                return None;
            }
            macro_rules! f {
                ($n:literal) => {
                    std::mem::transmute(GetProcAddress(m, concat!($n, "\0").as_ptr())?)
                };
            }
            Some(Gl {
                glPushAttrib: f!("glPushAttrib"),
                glPopAttrib: f!("glPopAttrib"),
                glPushClientAttrib: f!("glPushClientAttrib"),
                glPopClientAttrib: f!("glPopClientAttrib"),
                glMatrixMode: f!("glMatrixMode"),
                glPushMatrix: f!("glPushMatrix"),
                glPopMatrix: f!("glPopMatrix"),
                glLoadIdentity: f!("glLoadIdentity"),
                glOrtho: f!("glOrtho"),
                glViewport: f!("glViewport"),
                glDisable: f!("glDisable"),
                glEnable: f!("glEnable"),
                glBlendFunc: f!("glBlendFunc"),
                glColor4f: f!("glColor4f"),
                glBegin: f!("glBegin"),
                glEnd: f!("glEnd"),
                glVertex2f: f!("glVertex2f"),
                glTexCoord2f: f!("glTexCoord2f"),
                glGenTextures: f!("glGenTextures"),
                glBindTexture: f!("glBindTexture"),
                glTexImage2D: f!("glTexImage2D"),
                glTexParameteri: f!("glTexParameteri"),
                glTexEnvi: f!("glTexEnvi"),
                glPixelStorei: f!("glPixelStorei"),
                glGetIntegerv: f!("glGetIntegerv"),
                wglGetProcAddress: f!("wglGetProcAddress"),
                wglGetCurrentContext: f!("wglGetCurrentContext"),
            })
        })
        .as_ref()
    }

    /// An extension entry point of the current context (0 when missing).
    unsafe fn ext(&self, name: &str) -> usize {
        let n: Vec<u8> = name.bytes().chain([0]).collect();
        unsafe { (self.wglGetProcAddress)(n.as_ptr()) }
    }
}

// ── drawing ──────────────────────────────────────────────────────────────────────────────────

/// The overlay's texture: (GL context, texture, width, height).
static TEXTURE: Mutex<Option<(usize, u32, i32, i32)>> = Mutex::new(None);

/// The overlay's texture, its canvas drawn again and uploaded when something changed (or the
/// size or the context did). Called with the overlay's GL state set up.
unsafe fn texture(gl: &Gl, w: i32, h: i32) -> Option<u32> {
    let context = unsafe { (gl.wglGetCurrentContext)() };
    let mut tex = TEXTURE.lock().unwrap();
    let redraw = injustice_binder::take_dirty();
    let current = tex.filter(|t| t.0 == context);
    let id = match current {
        Some((_, id, tw, th)) if tw == w && th == h && !redraw => return Some(id),
        Some((_, id, ..)) => id,
        None => {
            let mut id = 0;
            unsafe { (gl.glGenTextures)(1, &mut id) };
            if id == 0 {
                return None;
            }
            id
        }
    };
    let canvas = injustice_binder::canvas(w, h);
    let bgra = canvas.bgra();
    unsafe {
        (gl.glBindTexture)(GL_TEXTURE_2D, id);
        (gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
        (gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
        (gl.glTexImage2D)(GL_TEXTURE_2D, 0, GL_RGBA8, w, h, 0, GL_BGRA, GL_UNSIGNED_BYTE, bgra.as_ptr().cast());
    }
    *tex = Some((context, id, w, h));
    Some(id)
}

unsafe fn draw(gl: &Gl, hdc: HDC) {
    let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(WindowFromDC(hdc), &mut client) };
    let (w, h) = (client.right - client.left, client.bottom - client.top);
    if w <= 0 || h <= 0 {
        return;
    }
    let use_program = unsafe { gl.ext("glUseProgram") };
    let bind_framebuffer = unsafe { gl.ext("glBindFramebuffer") };
    let bind_vertex_array = unsafe { gl.ext("glBindVertexArray") };
    let active_texture = unsafe { gl.ext("glActiveTexture") };
    let bind_buffer = unsafe { gl.ext("glBindBuffer") };
    let bind_sampler = unsafe { gl.ext("glBindSampler") };
    let mut saved = [0i32; 6];
    unsafe {
        (gl.glGetIntegerv)(GL_CURRENT_PROGRAM, &mut saved[0]);
        (gl.glGetIntegerv)(GL_DRAW_FRAMEBUFFER_BINDING, &mut saved[1]);
        (gl.glGetIntegerv)(GL_VERTEX_ARRAY_BINDING, &mut saved[2]);
        (gl.glGetIntegerv)(GL_ACTIVE_TEXTURE, &mut saved[3]);
        (gl.glGetIntegerv)(GL_PIXEL_UNPACK_BUFFER_BINDING, &mut saved[4]);
        if use_program != 0 {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32)>(use_program)(0);
        }
        if bind_framebuffer != 0 {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32, u32)>(bind_framebuffer)(GL_FRAMEBUFFER, 0);
        }
        if bind_vertex_array != 0 {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32)>(bind_vertex_array)(0);
        }
        if active_texture != 0 {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32)>(active_texture)(GL_TEXTURE0);
        }
        // texture unit 0's sampler object, read once the unit is active
        (gl.glGetIntegerv)(GL_SAMPLER_BINDING, &mut saved[5]);
        if bind_sampler != 0 {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32, u32)>(bind_sampler)(0, 0);
        }
        if bind_buffer != 0 {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32, u32)>(bind_buffer)(GL_PIXEL_UNPACK_BUFFER, 0);
        }
        (gl.glPushAttrib)(GL_ALL_ATTRIB_BITS);
        (gl.glPushClientAttrib)(GL_CLIENT_PIXEL_STORE_BIT);
        (gl.glPixelStorei)(GL_UNPACK_ALIGNMENT, 4);
        (gl.glPixelStorei)(GL_UNPACK_ROW_LENGTH, 0);
        (gl.glPixelStorei)(GL_UNPACK_SKIP_ROWS, 0);
        (gl.glPixelStorei)(GL_UNPACK_SKIP_PIXELS, 0);
        for m in [GL_TEXTURE, GL_PROJECTION, GL_MODELVIEW] {
            (gl.glMatrixMode)(m);
            (gl.glPushMatrix)();
            (gl.glLoadIdentity)();
        }
        (gl.glMatrixMode)(GL_PROJECTION);
        (gl.glOrtho)(0.0, w as f64, h as f64, 0.0, -1.0, 1.0);
        (gl.glMatrixMode)(GL_MODELVIEW);
        (gl.glViewport)(0, 0, w, h);
        for cap in GL_DISABLED {
            (gl.glDisable)(cap);
        }

        if let Some(tex) = texture(gl, w, h) {
            (gl.glEnable)(GL_TEXTURE_2D);
            (gl.glBindTexture)(GL_TEXTURE_2D, tex);
            (gl.glTexEnvi)(GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_REPLACE);
            (gl.glEnable)(GL_BLEND);
            // the canvas has straight alpha
            (gl.glBlendFunc)(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
            (gl.glColor4f)(1.0, 1.0, 1.0, 1.0);
            (gl.glBegin)(GL_QUADS);
            (gl.glTexCoord2f)(0.0, 0.0);
            (gl.glVertex2f)(0.0, 0.0);
            (gl.glTexCoord2f)(1.0, 0.0);
            (gl.glVertex2f)(w as f32, 0.0);
            (gl.glTexCoord2f)(1.0, 1.0);
            (gl.glVertex2f)(w as f32, h as f32);
            (gl.glTexCoord2f)(0.0, 1.0);
            (gl.glVertex2f)(0.0, h as f32);
            (gl.glEnd)();
        }

        for m in [GL_MODELVIEW, GL_PROJECTION, GL_TEXTURE] {
            (gl.glMatrixMode)(m);
            (gl.glPopMatrix)();
        }
        (gl.glPopClientAttrib)();
        (gl.glPopAttrib)();
        if bind_buffer != 0 {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32, u32)>(bind_buffer)(GL_PIXEL_UNPACK_BUFFER, saved[4] as u32);
        }
        if bind_sampler != 0 {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32, u32)>(bind_sampler)(0, saved[5] as u32);
        }
        if active_texture != 0 {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32)>(active_texture)(saved[3] as u32);
        }
        if bind_vertex_array != 0 {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32)>(bind_vertex_array)(saved[2] as u32);
        }
        if bind_framebuffer != 0 {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32, u32)>(bind_framebuffer)(GL_FRAMEBUFFER, saved[1] as u32);
        }
        if use_program != 0 {
            std::mem::transmute::<usize, unsafe extern "system" fn(u32)>(use_program)(saved[0] as u32);
        }
    }
}
