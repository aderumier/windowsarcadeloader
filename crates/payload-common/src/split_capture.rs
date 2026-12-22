//! Split screen composition (`WAL_SPLIT_SHM`, set by the launcher's split screen): the game's
//! pictures go to the launcher, which shows every instance in one window of its own.
//!
//! Each presented frame is copied into a shared file (the launcher's, `/dev/shm`, mapped by both
//! sides: [`Shared`]) instead of being shown: its window stays off the screen
//! (`window.rs`), the game is paced at `WAL_SPLIT_FPS` presents per second (60) in place of the
//! display's vertical sync.
//!
//! Direct3D 10/11 (DXGI swap chains, through `border_d3d11`'s presentation hook): the back
//! buffer copied into one of three staging textures, the one of two frames before read back
//! (no wait for the GPU). Other renderers are not captured yet (their instance stays black).
//!
//! Layout (little endian u32 words): `[0]` magic `WALS`, `[1]` the last complete buffer + 1 (0:
//! none yet), `[2]` frames written, `[3]` 1 while the game asks to be shown ([`set_attention`]:
//! Mario Party's roulette while a ball rolls); buffer b's words at `[8 + 8b]`: sequence (odd while it is
//! written), width, height, row pitch (bytes), format (0: RGBA bytes, 1: BGRA bytes), display
//! aspect width and height (0: the picture's own, [`set_aspect`]). The
//! pixels of buffer b at `HEADER + b * MAX_BYTES`.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering, fence};
use std::time::Duration;

use windows_sys::core::GUID;

use crate::log;

type P = *mut c_void;
type HRESULT = i32;

use wal_protocol::split::{HEADER, MAGIC, MAX_BYTES, SIZE};

const IID_TEXTURE2D: GUID = GUID::from_u128(0x6f15aaf2_d208_4e89_9ab4_489535d34f9c);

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

static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The pictures' display aspect (`w:h`, buffer words 5 and 6; 0: their own): a picture squeezed
/// into the back buffer, two screens side by side (Mario Party's center: 8:3 in 4:3).
static ASPECT_W: AtomicU32 = AtomicU32::new(0);
static ASPECT_H: AtomicU32 = AtomicU32::new(0);

static ATTENTION: AtomicU32 = AtomicU32::new(0);

/// The game asks to be shown (the launcher's `overlay` split screen: Mario Party's center while
/// a ball rolls), or no more.
pub fn set_attention(on: bool) {
    ATTENTION.store(on as u32, Ordering::Relaxed);
}

/// The pictures are shown at aspect `w:h` (their own: 0, 0).
pub fn set_aspect(w: u32, h: u32) {
    ASPECT_W.store(w, Ordering::Relaxed);
    ASPECT_H.store(h, Ordering::Relaxed);
}

/// The shared file's view.
struct Shared(*mut u8);
unsafe impl Send for Shared {}

impl Shared {
    fn word(&self, i: usize) -> &AtomicU32 {
        unsafe { &*(self.0 as *const AtomicU32).add(i) }
    }

    /// Writes one picture (`rows` rows of `row` bytes, `pitch` apart from `src`).
    fn write(&self, width: u32, height: u32, format: u32, src: *const u8, pitch: usize) {
        let row = width as usize * 4;
        if row * height as usize > MAX_BYTES {
            return;
        }
        self.word(0).store(MAGIC, Ordering::Relaxed);
        let last = self.word(1).load(Ordering::Acquire);
        let b = if last == 1 { 1 } else { 0 };
        let w = 8 + 8 * b;
        let seq = self.word(w).load(Ordering::Relaxed);
        self.word(w).store(seq.wrapping_add(1) | 1, Ordering::Relaxed);
        fence(Ordering::Release);
        let dst = unsafe { self.0.add(HEADER + b * MAX_BYTES) };
        for y in 0..height as usize {
            unsafe { std::ptr::copy_nonoverlapping(src.add(y * pitch), dst.add(y * row), row) };
        }
        self.word(w + 1).store(width, Ordering::Relaxed);
        self.word(w + 2).store(height, Ordering::Relaxed);
        self.word(w + 3).store(row as u32, Ordering::Relaxed);
        self.word(w + 4).store(format, Ordering::Relaxed);
        self.word(w + 5).store(ASPECT_W.load(Ordering::Relaxed), Ordering::Relaxed);
        self.word(w + 6).store(ASPECT_H.load(Ordering::Relaxed), Ordering::Relaxed);
        fence(Ordering::Release);
        self.word(w).store((seq.wrapping_add(1) | 1).wrapping_add(1), Ordering::Release);
        self.word(1).store(b as u32 + 1, Ordering::Release);
        self.word(2).fetch_add(1, Ordering::Relaxed);
        self.word(3).store(ATTENTION.load(Ordering::Relaxed), Ordering::Relaxed);
    }
}

/// The capture's state: the shared file, the staging textures and the pacing.
struct State {
    shared: Shared,
    device: P,
    /// (texture, width, height, format) of each staging texture, and frames copied.
    staging: [(P, u32, u32, u32); 3],
    frames: u64,
    period: Duration,
}
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Composition on (`WAL_SPLIT_SHM`): the shared file mapped and the presentation hooked.
pub fn init() {
    let Ok(path) = std::env::var("WAL_SPLIT_SHM") else { return };
    let Some(shared) = map(path.trim()) else {
        return log!("split: cannot map {path}: the game shows its own window");
    };
    let fps: u32 = std::env::var("WAL_SPLIT_FPS").ok().and_then(|v| v.trim().parse().ok()).filter(|&f| f > 0).unwrap_or(60);
    *STATE.lock().unwrap() = Some(State {
        shared,
        device: std::ptr::null_mut(),
        staging: [(std::ptr::null_mut(), 0, 0, 0); 3],
        frames: 0,
        period: Duration::from_secs_f64(1.0 / fps as f64),
    });
    ACTIVE.store(true, Ordering::Release);
    crate::border_d3d11::init();
    log!("split: pictures to the launcher ({path}), {fps} frames per second");
}

/// The pictures go to the launcher (the game's window off the screen).
pub fn active() -> bool {
    std::env::var("WAL_SPLIT_SHM").is_ok()
}

fn map(path: &str) -> Option<Shared> {
    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE};
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let file = unsafe {
        CreateFileW(wide.as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut())
    };
    if file == INVALID_HANDLE_VALUE {
        return None;
    }
    let mapping = unsafe { CreateFileMappingW(file, std::ptr::null(), PAGE_READWRITE, 0, SIZE as u32, std::ptr::null()) };
    if mapping.is_null() {
        return None;
    }
    let view = unsafe { MapViewOfFile(mapping, FILE_MAP_WRITE, 0, 0, SIZE) };
    (!view.Value.is_null()).then(|| Shared(view.Value as *mut u8))
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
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
struct Mapped {
    data: *const u8,
    row_pitch: u32,
    depth_pitch: u32,
}

/// DXGI formats as the shared file's: RGBA or BGRA bytes.
fn format_of(dxgi: u32) -> Option<u32> {
    match dxgi {
        27 | 28 | 29 => Some(0),
        87 | 88 | 90 | 91 | 92 | 93 => Some(1),
        _ => None,
    }
}

/// A DXGI swap chain presents (`border_d3d11`): its picture captured; `true`: the present is
/// not done (the game paced here instead).
pub(crate) fn present(swap: P) -> bool {
    if !ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return false };
    capture(state, swap);
    let period = state.period;
    drop(guard);
    vsync(period);
    true
}

/// The display's vertical sync, without a display: the next tick of a `period` grid of the
/// system's monotonic clock (QueryPerformanceCounter, CLOCK_MONOTONIC under Wine), the same for
/// every instance. Linked games run in lockstep (Mario Kart Arcade GP DX waits for the other
/// cabinet's datagram of each frame): paced each on its own (the next frame a period after a
/// late one), the two instances dragged each other down to 18 frames per second; on one grid
/// they tick together, as on one screen's vertical sync.
fn vsync(period: Duration) {
    use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let (mut freq, mut now) = (0i64, 0i64);
    unsafe { QueryPerformanceFrequency(&mut freq) };
    unsafe { QueryPerformanceCounter(&mut now) };
    if freq <= 0 {
        return std::thread::sleep(period);
    }
    let ticks = ((period.as_secs_f64() * freq as f64) as i64).max(1);
    let next = (now / ticks + 1) * ticks;
    let wait = Duration::from_secs_f64((next - now) as f64 / freq as f64);
    if wait > Duration::from_millis(2) {
        std::thread::sleep(wait - Duration::from_millis(1));
    }
    loop {
        unsafe { QueryPerformanceCounter(&mut now) };
        if now >= next {
            break;
        }
        std::hint::spin_loop();
    }
}

fn capture(state: &mut State, swap: P) {
    let mut back: P = std::ptr::null_mut();
    if com!(swap, 9, fn(u32, *const GUID, *mut P) -> HRESULT, 0, &IID_TEXTURE2D, &mut back) < 0 || back.is_null() {
        return;
    }
    let mut desc = Texture2DDesc::default();
    com!(back, 10, fn(*mut Texture2DDesc) -> (), &mut desc);
    let mut device: P = std::ptr::null_mut();
    com!(back, 3, fn(*mut P) -> (), &mut device);
    let format = format_of(desc.format);
    if device.is_null() || format.is_none() || desc.sample_count > 1 {
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            log!("split: back buffer format {} ({} samples) not captured", desc.format, desc.sample_count);
        }
        release(device);
        release(back);
        return;
    }
    if state.device != device {
        for s in &mut state.staging {
            release(s.0);
            *s = (std::ptr::null_mut(), 0, 0, 0);
        }
        state.device = device;
        state.frames = 0;
    }
    let mut context: P = std::ptr::null_mut();
    com!(device, 40, fn(*mut P) -> (), &mut context);
    if !context.is_null() {
        let slot = (state.frames % 3) as usize;
        let (tex, w, h, f) = state.staging[slot];
        if tex.is_null() || (w, h, f) != (desc.width, desc.height, desc.format) {
            release(tex);
            let staging = Texture2DDesc {
                mip_levels: 1,
                array_size: 1,
                sample_count: 1,
                sample_quality: 0,
                usage: 3,          // D3D11_USAGE_STAGING
                bind_flags: 0,
                cpu_access: 0x20000, // D3D11_CPU_ACCESS_READ
                misc: 0,
                ..desc
            };
            let mut created: P = std::ptr::null_mut();
            com!(device, 5, fn(*const Texture2DDesc, *const c_void, *mut P) -> HRESULT, &staging, std::ptr::null(), &mut created);
            state.staging[slot] = (created, desc.width, desc.height, desc.format);
        }
        let tex = state.staging[slot].0;
        if !tex.is_null() {
            // CopyResource
            com!(context, 47, fn(P, P) -> (), tex, back);
            state.frames += 1;
            // the copy of two frames before: done by now
            if state.frames >= 3 {
                let old = state.staging[(state.frames % 3) as usize];
                if !old.0.is_null() {
                    let mut mapped = Mapped { data: std::ptr::null(), row_pitch: 0, depth_pitch: 0 };
                    // Map(READ)
                    if com!(context, 14, fn(P, u32, u32, u32, *mut Mapped) -> HRESULT, old.0, 0, 1, 0, &mut mapped) >= 0 && !mapped.data.is_null() {
                        let _ = mapped.depth_pitch;
                        state.shared.write(old.1, old.2, format_of(old.3).unwrap_or(0), mapped.data, mapped.row_pitch as usize);
                        com!(context, 15, fn(P, u32) -> (), old.0, 0);
                    }
                }
            }
            // Flush: the copy starts now
            com!(context, 111, fn() -> ());
        }
        release(context);
    }
    release(device);
    release(back);
}
