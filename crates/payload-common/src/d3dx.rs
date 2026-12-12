//! `#include` in shaders compiled from memory without an include handler.
//!
//! The game's `D3DXCompileShader` calls with a NULL `ID3DXInclude` get one that reads the
//! included file from the current directory, as native d3dx9 does: Wine's compiler fails such
//! a shader instead ("#include" without a handler). SEGA Golden Gun compiles its blur shaders
//! (`#include "../fs/shader/PostEffect.fx"`) this way: the effect stayed NULL, crash at boot.
//! Calls with the game's own handler are left alone.
//!
//! `WAL_D3DX_LARGE_ADDRESS=1` (native Windows): the shader constant tables made large address
//! aware (`D3DXCONSTTABLE_LARGEADDRESSAWARE`, `D3DXGetShaderConstantTableEx`) for a Large
//! Address Aware game: its memory above 2 GB on 64-bit Windows, native d3dx9 otherwise takes
//! such handles for name strings (Transformers: Shadows Rising: crash at boot reading one).
//! Name strings are then no handles: only for a game taking them from `GetConstantByName`.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{iat, log};

static ORIG_COMPILE: AtomicUsize = AtomicUsize::new(0);
/// `D3DXGetShaderConstantTableEx` of the game's d3dx9 (`WAL_D3DX_LARGE_ADDRESS`).
static TABLE_EX: AtomicUsize = AtomicUsize::new(0);
const D3DXCONSTTABLE_LARGEADDRESSAWARE: u32 = 0x20000;
type TableEx = unsafe extern "system" fn(function: *const u32, flags: u32, table: *mut usize) -> i32;

type CompileShader = unsafe extern "system" fn(
    src: *const u8, len: u32, defines: *const u8, include: *const Include, function: *const u8,
    profile: *const u8, flags: u32, shader: *mut usize, errors: *mut usize, constants: *mut usize,
) -> i32;

/// `ID3DXInclude`: a vtable of `Open` and `Close` (no IUnknown).
#[repr(C)]
struct Include {
    vtbl: *const IncludeVtbl,
}

#[repr(C)]
struct IncludeVtbl {
    open: unsafe extern "system" fn(*const Include, u32, *const i8, *const u8, *mut *const u8, *mut u32) -> i32,
    close: unsafe extern "system" fn(*const Include, *const u8) -> i32,
}

unsafe impl Sync for Include {}

static VTBL: IncludeVtbl = IncludeVtbl { open, close };
static FILE_INCLUDE: Include = Include { vtbl: &VTBL };

const E_FAIL: i32 = 0x80004005u32 as i32;

pub fn init() {
    let large = std::env::var("WAL_D3DX_LARGE_ADDRESS").is_ok_and(|v| v.trim() == "1") && !crate::registry::under_wine();
    let f = compile_shader as *const () as usize;
    for v in 24..=43 {
        let dll = format!("d3dx9_{v}.dll");
        if large {
            unsafe { large_address(&dll) };
        }
        if let Some(orig) = unsafe { iat::hook(&dll, "D3DXCompileShader", f) } {
            ORIG_COMPILE.store(orig, Ordering::Relaxed);
            log!("d3dx: {dll}!D3DXCompileShader: includes from the current directory");
            return;
        }
    }
}

/// `WAL_D3DX_LARGE_ADDRESS`: `dll`'s `D3DXGetShaderConstantTableEx` taken (the game imports
/// `dll`), `D3DXGetShaderConstantTable` hooked.
unsafe fn large_address(dll: &str) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    let name = std::ffi::CString::new(dll).unwrap();
    let module = unsafe { GetModuleHandleA(name.as_ptr().cast()) };
    if module.is_null() || TABLE_EX.load(Ordering::Relaxed) != 0 {
        return;
    }
    let Some(ex) = (unsafe { GetProcAddress(module, c"D3DXGetShaderConstantTableEx".as_ptr().cast()) }) else { return };
    TABLE_EX.store(ex as usize, Ordering::Relaxed);
    unsafe { iat::hook(dll, "D3DXGetShaderConstantTable", get_constant_table as *const () as usize) };
    log!("d3dx: {dll}: shader constant tables large address aware");
}

unsafe extern "system" fn get_constant_table(function: *const u32, table: *mut usize) -> i32 {
    let ex: TableEx = unsafe { std::mem::transmute(TABLE_EX.load(Ordering::Relaxed)) };
    unsafe { ex(function, D3DXCONSTTABLE_LARGEADDRESSAWARE, table) }
}

unsafe extern "system" fn compile_shader(
    src: *const u8, len: u32, defines: *const u8, include: *const Include, function: *const u8,
    profile: *const u8, flags: u32, shader: *mut usize, errors: *mut usize, constants: *mut usize,
) -> i32 {
    let orig: CompileShader = unsafe { std::mem::transmute(ORIG_COMPILE.load(Ordering::Relaxed)) };
    let include = if include.is_null() { &FILE_INCLUDE as *const Include } else { include };
    let ex = TABLE_EX.load(Ordering::Relaxed);
    if ex == 0 || constants.is_null() || shader.is_null() {
        return unsafe { orig(src, len, defines, include, function, profile, flags, shader, errors, constants) };
    }
    // the constant table made from the compiled shader (`ID3DXBuffer::GetBufferPointer`)
    unsafe { *constants = 0 };
    let hr = unsafe { orig(src, len, defines, include, function, profile, flags, shader, errors, std::ptr::null_mut()) };
    if hr < 0 || unsafe { *shader } == 0 {
        return hr;
    }
    let buffer = unsafe { *shader };
    let pointer: unsafe extern "system" fn(usize) -> *const u32 = unsafe { std::mem::transmute(*(*(buffer as *const *const usize)).add(3)) };
    let ex: TableEx = unsafe { std::mem::transmute(ex) };
    unsafe { ex(pointer(buffer), D3DXCONSTTABLE_LARGEADDRESSAWARE, constants) }
}

unsafe extern "system" fn open(
    _this: *const Include, _kind: u32, name: *const i8, _parent: *const u8, data: *mut *const u8,
    bytes: *mut u32,
) -> i32 {
    let name = unsafe { std::ffi::CStr::from_ptr(name) }.to_string_lossy().into_owned();
    match std::fs::read(&name) {
        Ok(content) => {
            let len = content.len() as u32;
            // freed in close: a boxed slice, its length stored before the data
            let mut buf = Vec::with_capacity(content.len() + 4);
            buf.extend_from_slice(&len.to_le_bytes());
            buf.extend_from_slice(&content);
            let ptr = Box::into_raw(buf.into_boxed_slice()) as *mut u8;
            unsafe {
                *data = ptr.add(4);
                *bytes = len;
            }
            0
        }
        Err(e) => {
            log!("d3dx: #include {name}: {e}");
            E_FAIL
        }
    }
}

unsafe extern "system" fn close(_this: *const Include, data: *const u8) -> i32 {
    if !data.is_null() {
        unsafe {
            let start = data.sub(4) as *mut u8;
            let len = u32::from_le_bytes(*(start as *const [u8; 4])) as usize;
            drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(start, len + 4)));
        }
    }
    0
}
