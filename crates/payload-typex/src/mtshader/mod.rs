//! Mario Party Fushigi no Challenge World (Capcom MT Framework, D3D11): the shader package and
//! shaders its dump lacks (zero-filled files), rebuilt by the payload
//! (docs/MARIO-PARTY-SHADER-REBUILD.md).
//!
//! * `system\shader\ShaderPackage.mfx`: written by [`mfx::build`] from [`objects::objects`] and
//!   opened instead of the dump's file.
//! * Shaders: the master build only loads compiled shaders (`sc\DX11\*.spkg`, `*.sch`, all
//!   zero-filled). Its shader getter (`sShader2`, found by its code) is wrapped: a shader it
//!   cannot find is compiled from the payload's HLSL and built by the engine's own shader
//!   constructor.

pub mod hlsl;
pub mod mfx;
pub mod objects;
mod ycbcr;

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::log;

/// The objects of the generated package (names for the log, handles for the shaders).
static OBJECTS: OnceLock<Vec<mfx::Object>> = OnceLock::new();

/// The engine's shader getter (`sShader2`, thiscall: technique handle, pass, three key words,
/// fallback technique): its trampoline.
static GET_SHADER: AtomicUsize = AtomicUsize::new(0);
/// The game's own package and shaders: the payload's only for the shaders its caches lack.
static FILL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The game's package's object names, by slot.
static REAL_NAMES: OnceLock<Vec<String>> = OnceLock::new();

/// The object names of a package (`MFX\0`, object count +12, string pool +16, the objects'
/// offsets from +20, each object's name first: an offset in the pool), by slot.
fn package_names(d: &[u8]) -> Option<Vec<String>> {
    let u32_at = |o: usize| d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    if d.get(..4)? != b"MFX\0" {
        return None;
    }
    let (count, pool) = (u32_at(12)?, u32_at(16)?);
    (0..count)
        .map(|i| {
            let at = u32_at(20 + i * 4)?;
            if at == 0 {
                return Some(String::new());
            }
            let start = pool + u32_at(at)?;
            let end = start + d.get(start..)?.iter().position(|&b| b == 0)?;
            Some(String::from_utf8_lossy(&d[start..end]).into_owned())
        })
        .collect()
}

/// The payload's own object names (`CBWal…`, `tWal…`) in `src` renamed to the game's package's
/// names of their slots.
fn real_names(src: &str, objects: &[mfx::Object]) -> String {
    let Some(real) = REAL_NAMES.get() else { return src.to_string() };
    let mut out = String::with_capacity(src.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        let renamed = (word.starts_with("CBWal") || word.starts_with("tWal"))
            .then(|| objects.iter().position(|o| o.name == *word))
            .flatten()
            .and_then(|slot| real.get(slot))
            .filter(|n| !n.is_empty());
        out.push_str(renamed.map_or(word.as_str(), |n| n.as_str()));
        word.clear();
    };
    for c in src.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// `sShader2::getShader` start: `sub esp,0x90; mov edx,[esp+0x94]; push ebx; mov ebx,ecx;
/// and edx,0xfff`.
const GET_SHADER_CODE: &[u8] = &[
    0x81, 0xEC, 0x90, 0x00, 0x00, 0x00, 0x8B, 0x94, 0x24, 0x94, 0x00, 0x00, 0x00, 0x53, 0x8B, 0xD9,
    0x81, 0xE2, 0xFF, 0x0F, 0x00, 0x00,
];

/// The engine's shader constructor (`sShader2`, thiscall: id low, id high, &vs, &gs, &ps,
/// &SHADER_INPUT, &hs, &ds, &cs, flag).
static CREATE_SHADER: AtomicUsize = AtomicUsize::new(0);

/// Its start: `sub esp,0x48; push ebx; push ebp; push esi; push edi; push 0x44;
/// lea eax,[esp+0x18]; mov esi,ecx`.
const CREATE_SHADER_CODE: &[u8] =
    &[0x83, 0xEC, 0x48, 0x53, 0x55, 0x56, 0x57, 0x6A, 0x44, 0x8D, 0x44, 0x24, 0x18, 0x8B, 0xF1];

/// The game's package is zero-filled (the dump lost it).
fn package_missing(path: &str) -> bool {
    use std::io::Read;
    let mut head = [0u8; 4];
    match std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)) {
        Ok(()) => head == [0; 4],
        Err(_) => true,
    }
}

/// `WAL_TYPEX_MTSHADER=1`: the package and shaders of a game whose dump lost them.
pub fn init() {
    if std::env::var("WAL_TYPEX_MTSHADER").map_or(true, |v| v.trim() != "1") {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(dir) = exe.parent() else { return };
    let package = dir.join("nativeDX11\\system\\shader\\ShaderPackage.mfx");
    let package = package.to_string_lossy().to_string();
    if !package_missing(&package) {
        log!("mtshader: {package} present: kept");
        // the game's own package and shaders; a shader its caches lack (a dump's caches hold
        // the shaders its machine compiled) is the payload's, under the package's names
        match std::fs::read(&package).ok().and_then(|d| package_names(&d)) {
            Some(names) => {
                let _ = REAL_NAMES.set(names);
                OBJECTS.get_or_init(objects::objects);
                FILL.store(true, Ordering::Relaxed);
                hook_getter();
            }
            None => log!("mtshader: {package} unreadable: shaders not filled"),
        }
        return;
    }
    let objects = OBJECTS.get_or_init(objects::objects);
    let data = mfx::build(objects);
    let out = dir.join("wal-ShaderPackage.mfx").to_string_lossy().to_string();
    if let Err(e) = std::fs::write(&out, &data) {
        log!("mtshader: cannot write {out}: {e}");
        return;
    }
    wal_payload_common::drive::redirect_file(&package, &out);
    log!("mtshader: package of {} objects ({} bytes) for {package}", objects.len(), data.len());
    hook_getter();
    if std::env::var("WAL_TYPEX_MTSHADER_TRACE").is_ok() {
        trace_vertices();
    }
    shots();
}

static VB_ALLOC: AtomicUsize = AtomicUsize::new(0);
static VB_SUBMIT: AtomicUsize = AtomicUsize::new(0);
thread_local!(static PENDING: std::cell::Cell<(usize, u32, u32, u32)> = const { std::cell::Cell::new((0, 0, 0, 0)) });

/// Research (`WAL_TYPEX_MTSHADER_TRACE`): the first vertex of each input layout and stride the
/// game's draws write (vertex allocation 0x7da420 (count, stride), draw submission 0x7db1d0).
/// The allocation's start up to its `ret 8`: 0x7da190 begins the same, with five arguments.
fn trace_vertices() {
    const ALLOC: &[u8] = &[0x55, 0x8B, 0xE9, 0xF6, 0x45, 0x4C, 0x50, 0x74, 0x06, 0x33, 0xC0, 0x5D, 0xC2, 0x08, 0x00];
    const SUBMIT: &[u8] = &[0x81, 0xEC, 0xEC, 0x00, 0x00, 0x00, 0x53, 0x8B, 0xD9, 0x8B, 0x43, 0x4C, 0xA8, 0x40];
    let img = image();
    let find = |code: &[u8]| img.windows(code.len()).position(|w| w == code).map(|f| img.as_ptr() as usize + f);
    unsafe {
        if let Some(at) = find(ALLOC)
            && let Some(t) = wal_payload_common::patches::detour(at, &ALLOC[..7], vb_alloc as *const () as usize)
        {
            VB_ALLOC.store(t, Ordering::Relaxed);
        }
        if let Some(at) = find(SUBMIT)
            && let Some(t) = wal_payload_common::patches::detour(at, &SUBMIT[..6], vb_submit as *const () as usize)
        {
            VB_SUBMIT.store(t, Ordering::Relaxed);
        }
    }
    log!("mtshader: vertex trace {:#x} {:#x}", VB_ALLOC.load(Ordering::Relaxed), VB_SUBMIT.load(Ordering::Relaxed));
}

unsafe extern "thiscall" fn vb_alloc(this: *mut u8, count: u32, stride: u32) -> *mut u8 {
    let orig: unsafe extern "thiscall" fn(*mut u8, u32, u32) -> *mut u8 =
        unsafe { std::mem::transmute(VB_ALLOC.load(Ordering::Relaxed)) };
    let p = unsafe { orig(this, count, stride) };
    let ia = unsafe { *(this.add(0x220) as *const u32) };
    PENDING.with(|c| c.set((p as usize, count, stride, ia)));
    p
}

unsafe extern "thiscall" fn vb_submit(this: *mut u8) {
    let (p, count, stride, ia) = PENDING.with(|c| c.replace((0, 0, 0, 0)));
    if p != 0 && stride > 0 && stride <= 256 {
        static SEEN: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());
        let mut seen = SEEN.lock().unwrap();
        if !seen.contains(&(ia, stride)) && seen.len() < 200 {
            seen.push((ia, stride));
            let n = (stride as usize / 4).min(24) * (count.min(2) as usize);
            let w = unsafe { std::slice::from_raw_parts(p as *const u32, n) };
            let text: Vec<String> = w.iter().map(|&x| format!("{x:08x}/{:.3}", f32::from_bits(x))).collect();
            log!("mtshader: vertices {} ({ia:#x}) x{count} stride {stride}: {}", name(ia), text.join(" "));
        }
    }
    let orig: unsafe extern "thiscall" fn(*mut u8) = unsafe { std::mem::transmute(VB_SUBMIT.load(Ordering::Relaxed)) };
    unsafe { orig(this) }
}

/// The main module's image.
fn image() -> &'static [u8] {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    unsafe {
        let base = GetModuleHandleW(std::ptr::null()) as *const u8;
        let pe = base.add(*(base.add(0x3C) as *const u32) as usize);
        let size = *(pe.add(0x50) as *const u32) as usize;
        std::slice::from_raw_parts(base, size)
    }
}

/// Wraps the shader getter ([`get_shader`]).
fn hook_getter() {
    let img = image();
    let Some(f) = img.windows(GET_SHADER_CODE.len()).position(|w| w == GET_SHADER_CODE) else {
        log!("mtshader: shader getter not found");
        return;
    };
    let at = img.as_ptr() as usize + f;
    null_texture_guard(img);
    instance_copy_guard(img);
    // the original shaders decode the YCbCr textures themselves
    if !FILL.load(Ordering::Relaxed) {
        ycbcr::install(img);
    }
    match img.windows(CREATE_SHADER_CODE.len()).position(|w| w == CREATE_SHADER_CODE) {
        Some(c) => CREATE_SHADER.store(img.as_ptr() as usize + c, Ordering::Relaxed),
        None => log!("mtshader: shader constructor not found"),
    }
    // its first instruction (sub esp,0x90) moves to the trampoline
    match unsafe { wal_payload_common::patches::detour(at, &GET_SHADER_CODE[..6], get_shader as *const () as usize) } {
        Some(orig) => {
            GET_SHADER.store(orig, Ordering::Relaxed);
            log!("mtshader: shader getter at {at:#x} wrapped");
        }
        None => log!("mtshader: shader getter at {at:#x} not wrapped"),
    }
}

/// The technique of handle `h` (log).
fn name(h: u32) -> &'static str {
    OBJECTS.get().and_then(|o| o.get(h as usize & 0xFFF)).map_or("?", |o| o.name.as_str())
}

type GetShader = unsafe extern "thiscall" fn(*mut c_void, u32, u32, u32, u32, u32, u32) -> *mut c_void;

/// The engine's getter; a shader it lacks is logged once.
unsafe extern "thiscall" fn get_shader(
    this: *mut c_void,
    technique: u32,
    pass: u32,
    k0: u32,
    k1: u32,
    k2: u32,
    fallback: u32,
) -> *mut c_void {
    let orig: GetShader = unsafe { std::mem::transmute(GET_SHADER.load(Ordering::Relaxed)) };
    let shader = unsafe { orig(this, technique, pass, k0, k1, k2, fallback) };
    if name(technique) == "TMaterialStd" {
        d3dlog::models_seen();
    }
    if d3dlog::on() {
        let layout = if wal_payload_common::crash::readable(k1 as usize, 4) { unsafe { *(k1 as *const u32) } } else { 0 };
        log!("d3d 0x0 getter {} pass {pass} layout {}", name(technique), name(layout));
    }
    // research: the parameter slots set in the draw context (slot value at k1 + 0x3c + 8 * slot,
    // its handle after it)
    if std::env::var("WAL_TYPEX_MTSHADER_TRACE").is_ok() {
        static N: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());
        let mut seen = N.lock().unwrap();
        if seen.iter().filter(|k| **k == (technique, pass)).count() < 12 {
            seen.push((technique, pass));
            let base = (k1 as usize).wrapping_add(0x3c);
            let prim = name(technique).starts_with("TPrimitive") || name(technique).starts_with("TShadow");
            // research: one shadow draw's cbuffers in full (beside the exe)
            if name(technique) == "TShadowReceive" || name(technique) == "TShadowCast" {
                static DUMPED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
                let mut d = DUMPED.lock().unwrap();
                if !d.contains(&technique) {
                    d.push(technique);
                    let mut out = String::new();
                    for cb in 0usize..1000 {
                        let p = unsafe { *((base + cb * 8) as *const usize) };
                        if p != 0 && wal_payload_common::crash::readable(p, 1024) {
                            let w = unsafe { std::slice::from_raw_parts(p as *const f32, 256) };
                            out += &format!("{cb} {:?}\n", w);
                        }
                    }
                    let path = std::env::current_exe().unwrap_or_default().with_file_name(format!("wal-cb-{}.txt", name(technique)));
                    let r = std::fs::write(&path, out);
                    log!("mtshader: cbuffers {} -> {} {r:?}", name(technique), path.display());
                }
            }
            if prim {
                for cb in 349usize..788 {
                    let p = unsafe { *((base + cb * 8) as *const usize) };
                    if p != 0 && wal_payload_common::crash::readable(p, 64) {
                        let w = unsafe { std::slice::from_raw_parts(p as *const f32, 16) };
                        log!("mtshader:   {} cb {cb}: {:?}", name(technique), w);
                    }
                }
            }
            let set: Vec<String> = (if prim { 0usize } else { 690 }..1000)
                .filter_map(|s| {
                    let (v, h) = unsafe { (*((base + s * 8) as *const u32), *((base + s * 8 + 4) as *const u32)) };
                    (v != 0).then(|| format!("{s}={v:#x}/{h:#x}"))
                })
                .collect();
            log!("mtshader: params {} pass {pass}: {}", name(technique), set.join(" "));
            for cb in [705usize, 706] {
                let p = unsafe { *((base + cb * 8) as *const usize) };
                if p != 0 && wal_payload_common::crash::readable(p, 128) {
                    let w = unsafe { std::slice::from_raw_parts(p as *const f32, 32) };
                    log!("mtshader:   cb {cb}: {:?}", w);
                }
            }
        }
    }
    if !shader.is_null() {
        // a payload shader: drawn only with its textures set (the engine binds a null one)
        let made = MADE.lock().unwrap();
        if let Some((_, _, textures)) = made.iter().find(|(_, s, _)| *s == shader as usize) {
            let base = (k1 as usize).wrapping_add(0x3c);
            if let Some(&t) = textures.iter().find(|&&t| unsafe { *((base + t * 8) as *const u32) } == 0) {
                static MISSING: std::sync::Mutex<Vec<(u32, usize)>> = std::sync::Mutex::new(Vec::new());
                let mut missing = MISSING.lock().unwrap();
                if !missing.contains(&(technique, t)) && missing.len() < 32 {
                    missing.push((technique, t));
                    log!("mtshader: {} pass {pass} not drawn: texture slot {t} unset", name(technique));
                }
                return std::ptr::null_mut();
            }
        }
        return shader;
    }
    // key1: the draw (input layouts, technique)
    let layouts: [u32; 4] = if wal_payload_common::crash::readable(k1 as usize, 16) {
        unsafe { *(k1 as *const [u32; 4]) }
    } else {
        [0; 4]
    };
    let key = (technique, pass, layouts[0]);
    // one build at a time: the render threads ask for the same shader together (two builds of
    // one shader crashed both, eip 5 from 0x64b372). Reentrant: a build may ask for another.
    static BUILD: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static OWNER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let me = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    let _build = (OWNER.load(Ordering::Acquire) != me).then(|| {
        let g = BUILD.lock().unwrap_or_else(|e| e.into_inner());
        OWNER.store(me, Ordering::Release);
        g
    });
    struct Release(bool);
    impl Drop for Release {
        fn drop(&mut self) {
            if self.0 {
                OWNER.store(0, Ordering::Release);
            }
        }
    }
    let _release = Release(_build.is_some());
    if let Some((_, s, _)) = MADE.lock().unwrap().iter().find(|(k, _, _)| *k == key) {
        return *s as *mut c_void;
    }
    // research: the engine's D3D11 elements of the draw's input layout
    unsafe {
        let shader2 = this as *const u8;
        let ia = *(shader2.add(0x3c + (layouts[0] as usize & 0xFFF) * 8) as *const *const u32);
        if !ia.is_null() {
            let (descs, n) = (*ia.add(4) as *const u32, *ia.add(5) as usize);
            for k in 0..n.min(8) {
                let d = std::slice::from_raw_parts(descs.add(k * 7), 7);
                log!("mtshader:   {} element {k}: index {} format {} slot {} offset {} class {} step {}", name(layouts[0]), d[1], d[2], d[3], d[4], d[5], d[6]);
            }
        }
    }
    let (made, textures) = unsafe { make_shader(this, technique, pass, layouts) };
    if made.is_null() {
        log!("mtshader: no shader for {} pass {pass} layout {} {:#x} (keys {k0:#x} {k1:#x} {k2:#x})", name(technique), name(layouts[0]), layouts[0]);
    } else {
        log!("mtshader: shader for {} pass {pass} layout {}", name(technique), name(layouts[0]));
    }
    MADE.lock().unwrap().push((key, made as usize, textures));
    made
}

/// The payload's shaders: (technique, pass, input layout), shader, the slots of its textures.
static MADE: std::sync::Mutex<Vec<((u32, u32, u32), usize, Vec<usize>)>> = std::sync::Mutex::new(Vec::new());

/// The pixel shader resources' binding (0x635757: `mov [ebx+ecx*4+0x1c8],eax; mov eax,[eax+0x50]`)
/// reads a null texture object: a texture its shader samples that the draw leaves unset (the
/// original shaders, matched to their materials, had none). A null one now leaves the stage's
/// binding as it is (the loop's next resource, 0x44 bytes on).
fn null_texture_guard(img: &[u8]) {
    const BIND: [u8; 10] = [0x89, 0x84, 0x8B, 0xC8, 0x01, 0x00, 0x00, 0x8B, 0x40, 0x50];
    let Some(f) = img.windows(BIND.len()).position(|w| w == BIND) else {
        log!("mtshader: texture binding not found");
        return;
    };
    let at = img.as_ptr() as usize + f;
    unsafe {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
        let cave = VirtualAlloc(std::ptr::null(), 64, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as *mut u8;
        if cave.is_null() {
            return;
        }
        let mut code = vec![0x85, 0xC0, 0x74, 15]; // test eax,eax; jz skip
        code.extend_from_slice(&BIND);
        let jmp = |code: &mut Vec<u8>, to: usize| {
            let from = cave as usize + code.len() + 5;
            code.push(0xE9);
            code.extend_from_slice(&(to.wrapping_sub(from) as u32).to_le_bytes());
        };
        jmp(&mut code, at + BIND.len());
        jmp(&mut code, at + 0x44); // skip
        std::ptr::copy_nonoverlapping(code.as_ptr(), cave, code.len());
        if wal_payload_common::patches::detour(at, &BIND, cave as usize).is_some() {
            log!("mtshader: null texture guard at {at:#x}");
        }
    }
}

static MEMCPY: AtomicUsize = AtomicUsize::new(0);

/// The instanced draws (0x633b84 in the center build) copy each instance's matrices into a block
/// of the draw's buffer: without one (null, which the code after the loop handles) the copy
/// wrote to address 0. The copy's `memcpy` call now skips a null destination.
fn instance_copy_guard(img: &[u8]) {
    // shr ecx,0xc; and ecx,0x3ff; lea eax,[eax+ecx*4]; push eax; call memcpy
    const COPY: [u8; 11] = [0x81, 0xE1, 0xFF, 0x03, 0x00, 0x00, 0x8D, 0x04, 0x88, 0x50, 0xE8];
    let Some(f) = img.windows(COPY.len()).position(|w| w == COPY) else {
        log!("mtshader: instance copy not found");
        return;
    };
    let call = img.as_ptr() as usize + f + COPY.len() - 1;
    unsafe extern "C" fn copy(dest: *mut u8, src: *const u8, n: usize) -> *mut u8 {
        if (dest as usize) < 0x10000 {
            return dest;
        }
        let f: unsafe extern "C" fn(*mut u8, *const u8, usize) -> *mut u8 = unsafe { std::mem::transmute(MEMCPY.load(Ordering::Relaxed)) };
        unsafe { f(dest, src, n) }
    }
    unsafe {
        use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
        let rel = (call + 1) as *mut i32;
        MEMCPY.store((call + 5).wrapping_add(rel.read_unaligned() as usize), Ordering::Relaxed);
        let mut old = 0;
        VirtualProtect(rel as _, 4, PAGE_EXECUTE_READWRITE, &mut old);
        rel.write_unaligned((copy as *const () as usize).wrapping_sub(call + 5) as i32);
        VirtualProtect(rel as _, 4, old, &mut old);
    }
    log!("mtshader: instance copy guard at {call:#x}");
}

/// `nDraw::SHADER_CODE`.
#[repr(C)]
struct ShaderCode {
    bits: u32,
    crc: u32,
    code: *const u8,
}

/// `nDraw::SHADER_INPUT`.
#[repr(C)]
struct ShaderInput {
    layouts: [u32; 4],
    crc: u32,
    layout: *mut c_void,
}

/// The payload's shader of `technique` pass `pass` (vertex + pixel shader), built by the engine,
/// and the slots of the textures it samples.
unsafe fn make_shader(this: *mut c_void, technique: u32, pass: u32, layouts: [u32; 4]) -> (*mut c_void, Vec<usize>) {
    let none = (std::ptr::null_mut(), Vec::new());
    let create = CREATE_SHADER.load(Ordering::Relaxed);
    let Some(objects) = OBJECTS.get() else { return none };
    let Some(layout) = objects.get(layouts[0] as usize & 0xFFF) else { return none };
    let Some(src) = hlsl::source(name(technique), pass, &layout.name, &layout.kind) else {
        return none;
    };
    if create == 0 {
        return none;
    }
    // `Texture2D <name>;` declarations: their package slots
    let textures: Vec<usize> = src
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Texture2D "))
        .filter_map(|l| {
            let n = l.split([' ', ';', ':']).next()?;
            objects.iter().position(|o| o.name == n)
        })
        .collect();
    let src = real_names(&src, objects);
    let (Some(vs), Some(ps)) = (compile(&src, "VS", "vs_5_0"), compile(&src, "PS", "ps_5_0")) else {
        return none;
    };
    // the code stays alive: the engine keeps pointers to it
    let code = |c: Vec<u8>| {
        let c = c.leak();
        Box::leak(Box::new(ShaderCode { bits: (c.len() as u32) << 10 | 2, crc: crc32(c), code: c.as_ptr() }))
            as *const ShaderCode
    };
    let (vs, ps) = (code(vs), code(ps));
    let input = Box::leak(Box::new(ShaderInput {
        layouts,
        crc: crc32(&layouts.iter().flat_map(|l| l.to_le_bytes()).collect::<Vec<_>>()),
        layout: std::ptr::null_mut(),
    })) as *mut ShaderInput;
    static ID: AtomicUsize = AtomicUsize::new(0x5741_4C00);
    let id = ID.fetch_add(1, Ordering::Relaxed) as u32;
    type Create = unsafe extern "thiscall" fn(
        *mut c_void, u32, u32, *const ShaderCode, *const ShaderCode, *const ShaderCode,
        *mut ShaderInput, *const ShaderCode, *const ShaderCode, *const ShaderCode, u32,
    ) -> *mut c_void;
    let create: Create = unsafe { std::mem::transmute(create) };
    let null = std::ptr::null();
    (unsafe { create(this, id, 0, vs, null, ps, input, null, null, null, 0) }, textures)
}

/// MT Framework's crc32 (no final xor) of `data`.
fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    c
}

/// `src`'s `entry` compiled for `target` by the game's D3DCompiler_43.dll.
fn compile(src: &str, entry: &str, target: &str) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
    type Compile = unsafe extern "system" fn(
        *const u8, usize, *const u8, *const [*const u8; 2], *mut c_void, *const u8, *const u8, u32, u32,
        *mut *mut *const BlobVtbl, *mut *mut *const BlobVtbl,
    ) -> i32;
    static COMPILE: OnceLock<usize> = OnceLock::new();
    let f = *COMPILE.get_or_init(|| unsafe {
        let m = LoadLibraryA(c"D3DCompiler_43.dll".as_ptr() as *const u8);
        GetProcAddress(m, c"D3DCompile".as_ptr() as *const u8).map_or(0, |p| p as usize)
    });
    if f == 0 {
        log!("mtshader: D3DCompile not found");
        return None;
    }
    let compile: Compile = unsafe { std::mem::transmute(f) };
    let (w, h) = screen_size();
    let (w, h) = (format!("{w}.0\0"), format!("{h}.0\0"));
    let defines: [[*const u8; 2]; 3] = [
        [c"SCREEN_W".as_ptr() as *const u8, w.as_ptr()],
        [c"SCREEN_H".as_ptr() as *const u8, h.as_ptr()],
        [std::ptr::null(), std::ptr::null()],
    ];
    let entry = format!("{entry}\0");
    let target = format!("{target}\0");
    let (mut code, mut errors) = (std::ptr::null_mut(), std::ptr::null_mut());
    let hr = unsafe {
        compile(src.as_ptr(), src.len(), std::ptr::null(), defines.as_ptr(), std::ptr::null_mut(), entry.as_ptr(), target.as_ptr(), 0, 0, &mut code, &mut errors)
    };
    let take = |b: *mut *const BlobVtbl| -> Vec<u8> {
        if b.is_null() {
            return Vec::new();
        }
        unsafe {
            let v = &**b;
            let data = std::slice::from_raw_parts((v.pointer)(b) as *const u8, (v.size)(b)).to_vec();
            (v.release)(b);
            data
        }
    };
    let (code, errors) = (take(code), take(errors));
    if hr < 0 || code.is_empty() {
        log!("mtshader: compile {entry} failed: {}", String::from_utf8_lossy(&errors));
        return None;
    }
    Some(code)
}

/// `ID3DBlob`'s methods.
#[repr(C)]
struct BlobVtbl {
    _query: usize,
    _add_ref: usize,
    release: unsafe extern "system" fn(*mut *const BlobVtbl) -> u32,
    pointer: unsafe extern "system" fn(*mut *const BlobVtbl) -> *mut c_void,
    size: unsafe extern "system" fn(*mut *const BlobVtbl) -> usize,
}

/// The game's rendering size (`config.ini` `Resolution=WxH`, default 1280x720).
fn screen_size() -> (u32, u32) {
    static SIZE: OnceLock<(u32, u32)> = OnceLock::new();
    *SIZE.get_or_init(|| {
        let exe = std::env::current_exe().unwrap_or_default();
        let ini = exe.with_file_name("config.ini");
        let text = std::fs::read_to_string(ini).unwrap_or_default();
        text.lines()
            .find_map(|l| l.trim().strip_prefix("Resolution="))
            .and_then(|r| r.trim().split_once('x'))
            .and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?)))
            .unwrap_or((1280, 720))
    })
}


/// Research (`WAL_TYPEX_MTSHADER_SHOT=<seconds>`): the back buffer written as
/// `wal-shot-N.bmp` beside the executable every `<seconds>`.
fn shots() {
    if std::env::var("WAL_TYPEX_MTSHADER_SHOT").is_ok() || std::env::var("WAL_TYPEX_MTSHADER_D3DLOG").is_ok() {
        wal_payload_common::border_d3d11::register(shot);
    }
}

fn shot(swap: *mut c_void) {
    use windows_sys::core::GUID;
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    static N: AtomicUsize = AtomicUsize::new(0);
    // the d3d log: device context of the swap chain's device
    {
        let mut device: *mut c_void = std::ptr::null_mut();
        const IID_DEVICE: windows_sys::core::GUID = windows_sys::core::GUID::from_u128(0xdb6f6ddb_ac77_4e88_8253_819df9bbf140);
        let f: unsafe extern "system" fn(*mut c_void, *const windows_sys::core::GUID, *mut *mut c_void) -> i32 =
            unsafe { std::mem::transmute(*(*(swap as *const *const usize)).add(7)) };
        if unsafe { f(swap, &IID_DEVICE, &mut device) } >= 0 {
            let mut ctx: *mut c_void = std::ptr::null_mut();
            let g: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = unsafe { std::mem::transmute(*(*(device as *const *const usize)).add(40)) };
            unsafe { g(device, &mut ctx) };
            d3dlog::frame(ctx);
            let r: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { std::mem::transmute(*(*(ctx as *const *const usize)).add(2)) };
            unsafe { r(ctx) };
            let r: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { std::mem::transmute(*(*(device as *const *const usize)).add(2)) };
            unsafe { r(device) };
        }
    }
    if std::env::var("WAL_TYPEX_MTSHADER_SHOT").is_err() {
        return;
    }
    let every: f32 = std::env::var("WAL_TYPEX_MTSHADER_SHOT").ok().and_then(|v| v.parse().ok()).unwrap_or(5.0);
    {
        let mut last = LAST.lock().unwrap();
        if last.is_some_and(|t| t.elapsed().as_secs_f32() < every) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    macro_rules! com {
        ($obj:expr, $i:expr, fn($($t:ty),*) -> $r:ty $(, $a:expr)*) => {{
            let obj = $obj;
            let f: unsafe extern "system" fn(*mut c_void $(, $t)*) -> $r = unsafe { std::mem::transmute(*(*(obj as *const *const usize)).add($i)) };
            unsafe { f(obj $(, $a)*) }
        }};
    }
    const IID_TEXTURE2D: GUID = GUID::from_u128(0x6f15aaf2_d208_4e89_9ab4_489535d34f9c);
    let mut tex: *mut c_void = std::ptr::null_mut();
    if com!(swap, 9, fn(u32, *const GUID, *mut *mut c_void) -> i32, 0, &IID_TEXTURE2D, &mut tex) < 0 {
        return;
    }
    let mut device: *mut c_void = std::ptr::null_mut();
    com!(tex, 3, fn(*mut *mut c_void) -> (), &mut device);
    let mut desc = [0u32; 11];
    com!(tex, 10, fn(*mut u32) -> (), desc.as_mut_ptr());
    let (w, h, format) = (desc[0], desc[1], desc[4]);
    let mut staging = desc;
    staging[2] = 1; // mips
    staging[3] = 1; // array
    staging[5] = 1; // samples
    staging[6] = 0;
    staging[7] = 3; // staging
    staging[8] = 0; // bind
    staging[9] = 0x20000; // cpu read
    staging[10] = 0;
    let mut copy: *mut c_void = std::ptr::null_mut();
    let ok = com!(device, 5, fn(*const u32, *const c_void, *mut *mut c_void) -> i32, staging.as_ptr(), std::ptr::null(), &mut copy) >= 0;
    if ok {
        let mut ctx: *mut c_void = std::ptr::null_mut();
        com!(device, 40, fn(*mut *mut c_void) -> (), &mut ctx);
        com!(ctx, 47, fn(*mut c_void, *mut c_void) -> (), copy, tex);
        let mut mapped = [0usize; 2];
        if com!(ctx, 14, fn(*mut c_void, u32, u32, u32, *mut usize) -> i32, copy, 0, 1, 0, mapped.as_mut_ptr()) >= 0 {
            let (data, pitch) = (mapped[0] as *const u8, mapped[1] & 0xFFFF_FFFF);
            let mut bgrx = Vec::with_capacity((w * h * 4) as usize);
            // top-down rows; RGBA formats (28, 29) swapped to BGRA
            for y in 0..h as usize {
                let row = unsafe { std::slice::from_raw_parts(data.add(y * pitch), w as usize * 4) };
                for px in row.chunks(4) {
                    if format == 28 || format == 29 {
                        bgrx.extend_from_slice(&[px[2], px[1], px[0], 255]);
                    } else {
                        bgrx.extend_from_slice(&[px[0], px[1], px[2], 255]);
                    }
                }
            }
            com!(ctx, 15, fn(*mut c_void, u32) -> (), copy, 0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let path = std::env::current_exe().unwrap_or_default().with_file_name(format!("wal-shot-{n}.bmp"));
            let _ = wal_payload_common::screenshot::write_bmp(&path.to_string_lossy(), w, h, &bgrx);
            log!("mtshader: {} ({w}x{h} format {format}, frame {})", path.display(), d3dlog::FRAME.load(Ordering::Relaxed));
        }
        com!(ctx, 2, fn() -> u32);
        com!(copy, 2, fn() -> u32);
    }
    com!(device, 2, fn() -> u32);
    com!(tex, 2, fn() -> u32);
}

/// Research (`WAL_TYPEX_MTSHADER_D3DLOG=<frame>`): the immediate context's state changes and
/// draws of that frame logged, with their caller.
mod d3dlog {
    use super::*;
    use std::sync::atomic::AtomicBool;

    pub static FRAME: AtomicUsize = AtomicUsize::new(0);
    static ON: AtomicBool = AtomicBool::new(false);
    pub fn on() -> bool {
        ON.load(Ordering::Relaxed)
    }
    /// (vtable index, name, original)
    static ORIG: [AtomicUsize; 64] = [const { AtomicUsize::new(0) }; 64];

    pub fn caller() -> usize {
        // the game's return address: first frame inside the main image
        let img = image();
        let (lo, hi) = (img.as_ptr() as usize, img.as_ptr() as usize + img.len());
        let mut frames = [std::ptr::null_mut(); 12];
        let n = unsafe {
            windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(1, 12, frames.as_mut_ptr(), std::ptr::null_mut())
        };
        frames[..n as usize].iter().map(|&f| f as usize).find(|&f| f >= lo && f < hi).unwrap_or(0)
    }

    macro_rules! hook {
        ($name:ident, $i:expr, ($($a:ident: $t:ty),*), $fmt:expr) => {
            unsafe extern "system" fn $name(ctx: *mut c_void $(, $a: $t)*) {
                if ON.load(Ordering::Relaxed) {
                    log!("d3d {:#x} {} {}", caller(), stringify!($name), $fmt);
                }
                let f: unsafe extern "system" fn(*mut c_void $(, $t)*) = unsafe { std::mem::transmute(ORIG[$i].load(Ordering::Relaxed)) };
                unsafe { f(ctx $(, $a)*) }
            }
        };
    }
    fn ptrs(n: u32, p: *const *mut c_void) -> String {
        if p.is_null() {
            return "null".into();
        }
        (0..n.min(8) as usize)
            .map(|k| {
                let v = unsafe { *p.add(k) };
                if v.is_null() {
                    return "0x0".to_string();
                }
                // the view's resource (ID3D11View::GetResource)
                let mut r: *mut c_void = std::ptr::null_mut();
                let get: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = unsafe { std::mem::transmute(*(*(v as *const *const usize)).add(7)) };
                unsafe { get(v, &mut r) };
                if !r.is_null() {
                    let rel: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { std::mem::transmute(*(*(r as *const *const usize)).add(2)) };
                    unsafe { rel(r) };
                }
                format!("{v:p}={r:p}")
            })
            .collect::<Vec<_>>()
            .join(",")
    }
    hook!(ps_srv, 8, (s: u32, n: u32, v: *const *mut c_void), format!("{s} [{}] format {}", ptrs(n, v), srv_format(n, v)));
    fn srv_format(n: u32, v: *const *mut c_void) -> String {
        if v.is_null() || n == 0 {
            return String::new();
        }
        let srv = unsafe { *v };
        if srv.is_null() {
            return String::new();
        }
        // D3D11_SHADER_RESOURCE_VIEW_DESC: format, dimension, ...
        let mut d = [0u32; 6];
        let f: unsafe extern "system" fn(*mut c_void, *mut u32) = unsafe { std::mem::transmute(*(*(srv as *const *const usize)).add(8)) };
        unsafe { f(srv, d.as_mut_ptr()) };
        format!("{} dim {}", d[0], d[1])
    }
    hook!(ps_shader, 9, (sh: *mut c_void, c: *const c_void, n: u32), format!("{sh:p} {c:p} {n}"));
    hook!(vs_shader, 11, (sh: *mut c_void, c: *const c_void, n: u32), format!("{sh:p} {c:p} {n}"));
    unsafe extern "system" fn draw_indexed(ctx: *mut c_void, n: u32, s: u32, b: i32) {
        if ON.load(Ordering::Relaxed) {
            // the first vertices of the buffer from the base vertex (not the indexed ones)
            log!("d3d {:#x} draw_indexed {n} {s} {b} {}", caller(), read_vertices(ctx, b.max(0) as u32, 3));
        }
        let f: unsafe extern "system" fn(*mut c_void, u32, u32, i32) = unsafe { std::mem::transmute(ORIG[12].load(Ordering::Relaxed)) };
        unsafe { f(ctx, n, s, b) }
    }
    hook!(draw_indexed_instanced, 20, (n: u32, k: u32, s: u32, b: i32, si: u32), format!("{n} x{k} {s} {b} {si}"));
    hook!(draw_instanced, 21, (n: u32, k: u32, s: u32, si: u32), format!("{n} x{k} {s} {si}"));
    unsafe extern "system" fn draw(ctx: *mut c_void, n: u32, s: u32) {
        if ON.load(Ordering::Relaxed) {
            log!("d3d {:#x} draw {n} {s} {}", caller(), read_vertices(ctx, s, n));
        }
        let f: unsafe extern "system" fn(*mut c_void, u32, u32) = unsafe { std::mem::transmute(ORIG[13].load(Ordering::Relaxed)) };
        unsafe { f(ctx, n, s) }
    }
    /// The draw's vertices read back from the GPU (vertex buffer 0, a staging copy).
    fn read_vertices(ctx: *mut c_void, start: u32, n: u32) -> String {
        macro_rules! com {
            ($obj:expr, $i:expr, fn($($t:ty),*) -> $r:ty $(, $a:expr)*) => {{
                let obj = $obj;
                let f: unsafe extern "system" fn(*mut c_void $(, $t)*) -> $r = unsafe { std::mem::transmute(*(*(obj as *const *const usize)).add($i)) };
                unsafe { f(obj $(, $a)*) }
            }};
        }
        let (vb, stride, off) = *VB.lock().unwrap();
        if vb == 0 || stride == 0 {
            return String::new();
        }
        let n = n.min(4);
        let (from, len) = (off + start * stride, n * stride);
        let mut device: *mut c_void = std::ptr::null_mut();
        com!(ctx, 3, fn(*mut *mut c_void) -> (), &mut device);
        // D3D11_BUFFER_DESC: size, usage staging, bind 0, cpu read, misc, stride
        let desc = [len, 3, 0, 0x20000, 0, 0];
        let mut staging: *mut c_void = std::ptr::null_mut();
        let mut out = format!("stride {stride}:");
        if com!(device, 3, fn(*const u32, *const c_void, *mut *mut c_void) -> i32, desc.as_ptr(), std::ptr::null(), &mut staging) >= 0 {
            let bx = [from, 0, 0, from + len, 1, 1];
            let f: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32, u32, *mut c_void, u32, *const [u32; 6]) =
                unsafe { std::mem::transmute(ORIG[46].load(Ordering::Relaxed)) };
            unsafe { f(ctx, staging, 0, 0, 0, 0, vb as *mut c_void, 0, &bx) };
            let mut mapped = [0usize; 3];
            // Map (not hooked)
            let m: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32, *mut [usize; 3]) -> i32 =
                unsafe { std::mem::transmute(*(*(ctx as *const *const usize)).add(14)) };
            if unsafe { m(ctx, staging, 0, 1, 0, &mut mapped) } >= 0 {
                let w = unsafe { std::slice::from_raw_parts(mapped[0] as *const u32, len as usize / 4) };
                for v in w.chunks(stride as usize / 4) {
                    out += " [";
                    out += &v.iter().map(|&x| format!("{x:08x}({:.2})", f32::from_bits(x))).collect::<Vec<_>>().join(" ");
                    out += "]";
                }
                com!(ctx, 15, fn(*mut c_void, u32) -> (), staging, 0);
            }
            com!(staging, 2, fn() -> u32);
        }
        com!(device, 2, fn() -> u32);
        out
    }
    /// Vertex buffer 0: resource, stride, offset.
    static VB: std::sync::Mutex<(usize, u32, u32)> = std::sync::Mutex::new((0, 0, 0));
    unsafe extern "system" fn ia_vb(ctx: *mut c_void, slot: u32, n: u32, b: *const *mut c_void, st: *const u32, off: *const u32) {
        if slot == 0 && n > 0 && !b.is_null() {
            *VB.lock().unwrap() = unsafe { (*b as usize, *st, *off) };
        }
        let f0: unsafe extern "system" fn(*mut c_void, u32, u32, *const *mut c_void, *const u32, *const u32) =
            unsafe { std::mem::transmute(ORIG[18].load(Ordering::Relaxed)) };
        unsafe { f0(ctx, slot, n, b, st, off) }
    }
    hook!(input_layout, 17, (l: *mut c_void), format!("{l:p}"));
    hook!(rt, 33, (n: u32, v: *const *mut c_void, d: *mut c_void), format!("[{}] depth {d:p}", ptrs(n, v)));
    hook!(blend, 35, (b: *mut c_void, f: *const f32, m: u32), format!("{b:p} {m:#x} {}", blend_desc(b)));
    fn blend_desc(b: *mut c_void) -> String {
        if b.is_null() {
            return String::new();
        }
        // D3D11_BLEND_DESC: alpha to coverage, independent, 8 x (enable, src, dest, op, src a, dest a, op a, mask u8)
        let mut d = [0u32; 2 + 8 * 8];
        let f: unsafe extern "system" fn(*mut c_void, *mut u32) = unsafe { std::mem::transmute(*(*(b as *const *const usize)).add(7)) };
        unsafe { f(b, d.as_mut_ptr()) };
        format!("indep {} rt0 enable {} {}/{} mask {:#x} rt1 mask {:#x}", d[1], d[2], d[3], d[4], d[9] & 0xFF, d[17] & 0xFF)
    }
    hook!(depth, 36, (d: *mut c_void, r: u32), format!("{d:p} {r}"));
    hook!(viewport, 44, (n: u32, v: *const [f32; 6]), format!("{n} {:?}", if v.is_null() { None } else { Some(unsafe { *v }) }));
    hook!(copy_region, 46, (dst: *mut c_void, ds: u32, x: u32, y: u32, z: u32, src: *mut c_void, ss: u32, b: *const [u32; 6]), format!("{dst:p} at {x} <- {src:p} {:?}", if b.is_null() { None } else { Some(unsafe { *b }) }));
    hook!(clear_rt, 50, (v: *mut c_void, c: *const [f32; 4]), format!("{v:p} {:?}", unsafe { *c }));

    static DEV_ORIG: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
    unsafe extern "system" fn create_input_layout(dev: *mut c_void, d: *const [usize; 7], n: u32, code: *const c_void, len: usize, out: *mut *mut c_void) -> i32 {
        let f: unsafe extern "system" fn(*mut c_void, *const [usize; 7], u32, *const c_void, usize, *mut *mut c_void) -> i32 =
            unsafe { std::mem::transmute(DEV_ORIG[0].load(Ordering::Relaxed)) };
        let r = unsafe { f(dev, d, n, code, len, out) };
        static N: AtomicUsize = AtomicUsize::new(0);
        if r < 0 || N.fetch_add(1, Ordering::Relaxed) < 400 {
            let els: Vec<String> = (0..n as usize).map(|k| unsafe {
                let e = &*d.add(k);
                let name = std::ffi::CStr::from_ptr(e[0] as *const std::ffi::c_char).to_string_lossy();
                format!("{name}{} fmt {} @{}", e[1], e[2], e[4])
            }).collect();
            log!("mtshader: CreateInputLayout {r:#x} {:p}: {}", if r < 0 { std::ptr::null_mut() } else { unsafe { *out } }, els.join(", "));
        }
        r
    }
    unsafe extern "system" fn create_deferred(dev: *mut c_void, flags: u32, out: *mut *mut c_void) -> i32 {
        let f: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = unsafe { std::mem::transmute(DEV_ORIG[1].load(Ordering::Relaxed)) };
        let r = unsafe { f(dev, flags, out) };
        log!("mtshader: deferred context {r:#x} {:p}", unsafe { *out });
        r
    }
    pub fn install(ctx: *mut c_void) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| unsafe {
            use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
            let vt = *(ctx as *const *mut usize);
            let hooks: [(usize, usize); 15] = [
                (20, draw_indexed_instanced as *const () as usize), (21, draw_instanced as *const () as usize),
                (46, copy_region as *const () as usize), (18, ia_vb as *const () as usize),
                (8, ps_srv as *const () as usize), (9, ps_shader as *const () as usize), (11, vs_shader as *const () as usize),
                (12, draw_indexed as *const () as usize), (13, draw as *const () as usize), (17, input_layout as *const () as usize),
                (33, rt as *const () as usize), (35, blend as *const () as usize), (36, depth as *const () as usize),
                (44, viewport as *const () as usize), (50, clear_rt as *const () as usize),
            ];
            let mut old = 0;
            VirtualProtect(vt as *const c_void, 64 * 4, PAGE_EXECUTE_READWRITE, &mut old);
            for (i, f) in hooks {
                ORIG[i].store(*vt.add(i), Ordering::Relaxed);
                *vt.add(i) = f;
            }
            VirtualProtect(vt as *const c_void, 64 * 4, old, &mut old);
            // the device's input layouts (CreateInputLayout, 11) and deferred contexts (27)
            let mut device: *mut c_void = std::ptr::null_mut();
            let get: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) = std::mem::transmute(*vt.add(3));
            get(ctx, &mut device);
            if !device.is_null() {
                let dvt = *(device as *const *mut usize);
                VirtualProtect(dvt as *const c_void, 64 * 4, PAGE_EXECUTE_READWRITE, &mut old);
                DEV_ORIG[0].store(*dvt.add(11), Ordering::Relaxed);
                *dvt.add(11) = create_input_layout as *const () as usize;
                DEV_ORIG[1].store(*dvt.add(27), Ordering::Relaxed);
                *dvt.add(27) = create_deferred as *const () as usize;
                VirtualProtect(dvt as *const c_void, 64 * 4, old, &mut old);
            }
            log!("mtshader: d3d log installed");
        });
    }

    /// Called at each present: logs frame `WAL_TYPEX_MTSHADER_D3DLOG`.
    /// `auto`: the frame 100 frames after the first model's shader request.
    pub static AUTO_AT: AtomicUsize = AtomicUsize::new(usize::MAX);
    pub fn models_seen() {
        let _ = AUTO_AT.compare_exchange(usize::MAX, FRAME.load(Ordering::Relaxed) + 100, Ordering::Relaxed, Ordering::Relaxed);
    }
    pub fn frame(ctx: *mut c_void) {
        static AT: OnceLock<usize> = OnceLock::new();
        let at = *AT.get_or_init(|| match std::env::var("WAL_TYPEX_MTSHADER_D3DLOG").ok().as_deref() {
            Some("auto") => usize::MAX,
            v => v.and_then(|v| v.parse().ok()).unwrap_or(0),
        });
        if at == 0 {
            return;
        }
        let at = if at == usize::MAX { AUTO_AT.load(Ordering::Relaxed) } else { at };
        install(ctx);
        let n = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
        if n == at {
            log!("d3d frame {n} begins");
        }
        ON.store(n == at, Ordering::Relaxed);
    }
}
