//! `WAL_DS3D_HEAD_RELATIVE=1`: the game's DirectSound 3D sounds placed around the listener it
//! last set (head-relative), whatever DirectSound has committed.
//!
//! Chase H.Q. 2 moves the DirectSound 3D listener each frame with deferred settings and commits
//! them, but gives its sounds' places at once, in the world's coordinates (a race: hundreds of
//! units from the origin, the sounds' distances 5 to 50). Its commits are skipped once one has
//! been slow: the listener stays at the origin and every sound is past its largest distance, far
//! quieter than the plain (2D) ones, the effects barely heard and the voices lost (the volume
//! changing from one sample to the next, on Linux too). Each 3D buffer is made head-relative and
//! each place the game gives (position, velocity) is turned into the listener's frame with the
//! listener the game set last (position, velocity, orientation). The game's own head-relative
//! sounds and disabled ones are left as they are. `WAL_DS3D_TRACE=1` logs the listener's calls,
//! its commits and how long they took.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::core::GUID;

use crate::log;

type P = *mut core::ffi::c_void;

/// DirectSound's coordinates: x right, y up, z ahead.
type V = [f32; 3];

/// The listener the game set last.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Listener {
    position: V,
    velocity: V,
    front: V,
    top: V,
}

impl Listener {
    const fn origin() -> Listener {
        Listener { position: [0.0; 3], velocity: [0.0; 3], front: [0.0, 0.0, 1.0], top: [0.0, 1.0, 0.0] }
    }
}

static LISTENER: Mutex<Listener> = Mutex::new(Listener::origin());

/// Each 3D buffer's mode as the game set it (`DS3DMODE_NORMAL` unless it said otherwise).
static MODES: Mutex<Option<HashMap<usize, u32>>> = Mutex::new(None);

const DS3DMODE_NORMAL: u32 = 0;
const DS3DMODE_HEADRELATIVE: u32 = 1;
const DS3D_IMMEDIATE: u32 = 0;
const DSBCAPS_PRIMARYBUFFER: u32 = 0x1;
const DSBCAPS_CTRL3D: u32 = 0x10;

const IID_IDIRECTSOUND3DLISTENER: GUID = GUID::from_u128(0x279afa84_4981_11ce_a521_0020af0be560);
const IID_IDIRECTSOUND3DBUFFER: GUID = GUID::from_u128(0x279afa86_4981_11ce_a521_0020af0be560);

/// A world point (or velocity: `origin` the listener's velocity) in the listener's frame.
fn to_listener(v: V, origin: V, front: V, top: V) -> V {
    let norm = |a: V| (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    let fl = norm(front);
    let f = if fl < 1e-6 { [0.0, 0.0, 1.0] } else { [front[0] / fl, front[1] / fl, front[2] / fl] };
    // the top made square to the front
    let dot = top[0] * f[0] + top[1] * f[1] + top[2] * f[2];
    let t = [top[0] - dot * f[0], top[1] - dot * f[1], top[2] - dot * f[2]];
    let tl = norm(t);
    let t = if tl < 1e-6 { [0.0, 1.0, 0.0] } else { [t[0] / tl, t[1] / tl, t[2] / tl] };
    // right = top x front (left-handed: x right, y up, z ahead)
    let r = [t[1] * f[2] - t[2] * f[1], t[2] * f[0] - t[0] * f[2], t[0] * f[1] - t[1] * f[0]];
    let d = [v[0] - origin[0], v[1] - origin[1], v[2] - origin[2]];
    let dot3 = |a: V| a[0] * d[0] + a[1] * d[1] + a[2] * d[2];
    [dot3(r), dot3(t), dot3(f)]
}

fn relative_position(v: V) -> V {
    let l = *LISTENER.lock().unwrap();
    to_listener(v, l.position, l.front, l.top)
}

fn relative_velocity(v: V) -> V {
    let l = *LISTENER.lock().unwrap();
    to_listener(v, l.velocity, l.front, l.top)
}

/// The game's mode for that buffer: its places turned (normal) or passed (its own head-relative,
/// disabled).
fn turned(buffer: P) -> bool {
    MODES.lock().unwrap().as_ref().and_then(|m| m.get(&(buffer as usize)).copied()).unwrap_or(DS3DMODE_NORMAL) == DS3DMODE_NORMAL
}

fn trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("WAL_DS3D_TRACE").is_ok_and(|v| v.trim() == "1"))
}

fn traced(what: std::fmt::Arguments) {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    if !trace() {
        return;
    }
    // the first ones, then one in 50 (a race's every frame)
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    if n < 100 || n % 50 == 0 {
        log!("ds3d: {what}");
    }
}

unsafe fn swap(vtable: *mut usize, index: usize, f: usize, orig: &AtomicUsize) {
    unsafe {
        let slot = vtable.add(index);
        if *slot == f {
            return;
        }
        let mut old = 0;
        if VirtualProtect(slot.cast(), size_of::<usize>(), PAGE_EXECUTE_READWRITE, &mut old) != 0 {
            let _ = orig.compare_exchange(0, *slot, Ordering::Relaxed, Ordering::Relaxed);
            *slot = f;
            VirtualProtect(slot.cast(), size_of::<usize>(), old, &mut old);
        }
    }
}

unsafe fn method(this: P, index: usize) -> usize {
    unsafe { *(*(this as *const *const usize)).add(index) }
}

unsafe fn query(this: P, iid: &GUID) -> Option<P> {
    let qi: unsafe extern "system" fn(P, *const GUID, *mut P) -> i32 = unsafe { std::mem::transmute(method(this, 0)) };
    let mut out: P = std::ptr::null_mut();
    (unsafe { qi(this, iid, &mut out) } >= 0 && !out.is_null()).then_some(out)
}

unsafe fn release(this: P) {
    let f: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(method(this, 2)) };
    unsafe { f(this) };
}

static ORIG_CREATE: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE8: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_BUFFER: AtomicUsize = AtomicUsize::new(0);
static ORIG_DUPLICATE: AtomicUsize = AtomicUsize::new(0);
static ORIG_L_SET_ALL: AtomicUsize = AtomicUsize::new(0);
static ORIG_L_SET_ORIENTATION: AtomicUsize = AtomicUsize::new(0);
static ORIG_L_SET_POSITION: AtomicUsize = AtomicUsize::new(0);
static ORIG_L_SET_VELOCITY: AtomicUsize = AtomicUsize::new(0);
static ORIG_L_COMMIT: AtomicUsize = AtomicUsize::new(0);
static ORIG_B_SET_ALL: AtomicUsize = AtomicUsize::new(0);
static ORIG_B_SET_MODE: AtomicUsize = AtomicUsize::new(0);
static ORIG_B_SET_POSITION: AtomicUsize = AtomicUsize::new(0);
static ORIG_B_SET_VELOCITY: AtomicUsize = AtomicUsize::new(0);

pub fn init() {
    if !std::env::var("WAL_DS3D_HEAD_RELATIVE").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    let base = crate::iat::game_module();
    let mut hooked = false;
    for (name, ordinal, f, orig) in [
        ("DirectSoundCreate8", 11u16, create8 as *const () as usize, &ORIG_CREATE8),
        ("DirectSoundCreate", 1u16, create as *const () as usize, &ORIG_CREATE),
    ] {
        let o = unsafe { crate::iat::hook_module(base, "dsound.dll", name, f) }.or_else(|| unsafe { crate::iat::hook_ordinal(base, "dsound.dll", ordinal, f) });
        if let Some(o) = o {
            orig.store(o, Ordering::Relaxed);
            hooked = true;
        }
    }
    *MODES.lock().unwrap() = Some(HashMap::new());
    if trace() {
        for (name, f, orig) in [
            ("waveOutSetVolume", wave_out_set_volume as *const () as usize, &ORIG_WAVE_VOLUME),
            ("mixerSetControlDetails", mixer_set_details as *const () as usize, &ORIG_MIXER_DETAILS),
        ] {
            if let Some(o) = unsafe { crate::iat::hook_module(base, "winmm.dll", name, f) } {
                orig.store(o, Ordering::Relaxed);
            }
        }
    }
    log!("ds3d: 3D sounds to be placed around the listener the game sets (head-relative){}", if hooked { "" } else { ": no DirectSoundCreate import" });
}

static ORIG_WAVE_VOLUME: AtomicUsize = AtomicUsize::new(0);
static ORIG_MIXER_DETAILS: AtomicUsize = AtomicUsize::new(0);
static ORIG_SET_VOLUME: AtomicUsize = AtomicUsize::new(0);

/// `WAL_DS3D_TRACE`: the game's own winmm volume (applied to its whole audio session on Windows).
unsafe extern "system" fn wave_out_set_volume(device: P, volume: u32) -> u32 {
    let orig: unsafe extern "system" fn(P, u32) -> u32 = unsafe { std::mem::transmute(ORIG_WAVE_VOLUME.load(Ordering::Relaxed)) };
    let r = unsafe { orig(device, volume) };
    log!("ds3d: waveOutSetVolume({device:?}, left {:#06x} right {:#06x}) -> {r}", volume & 0xffff, volume >> 16);
    r
}

unsafe extern "system" fn mixer_set_details(mixer: P, details: *const u32, flags: u32) -> u32 {
    let orig: unsafe extern "system" fn(P, *const u32, u32) -> u32 = unsafe { std::mem::transmute(ORIG_MIXER_DETAILS.load(Ordering::Relaxed)) };
    // MIXERCONTROLDETAILS: cbStruct, dwControlID, cChannels, hwndOwner/cMultipleItems,
    // cbDetails, paDetails
    let (control, channels, values) = if details.is_null() {
        (0, 0, Vec::new())
    } else {
        let data = unsafe { *details.add(5) } as *const u32;
        let n = (unsafe { *details.add(2) }).clamp(0, 8) as usize;
        (unsafe { *details.add(1) }, n, if data.is_null() { Vec::new() } else { (0..n).map(|i| unsafe { *data.add(i) }).collect() })
    };
    let r = unsafe { orig(mixer, details, flags) };
    log!("ds3d: mixerSetControlDetails(control {control}, {channels} channel(s) {values:?}, flags {flags:#x}) -> {r}");
    r
}

/// `IDirectSoundBuffer::SetVolume` (hundredths of a decibel), traced.
unsafe extern "system" fn set_volume(this: P, volume: i32) -> i32 {
    let orig: unsafe extern "system" fn(P, i32) -> i32 = unsafe { std::mem::transmute(ORIG_SET_VOLUME.load(Ordering::Relaxed)) };
    traced(format_args!("buffer {this:?} volume {volume}"));
    unsafe { orig(this, volume) }
}

type CreateFn = unsafe extern "system" fn(*const GUID, *mut P, P) -> i32;

unsafe extern "system" fn create8(device: *const GUID, out: *mut P, outer: P) -> i32 {
    let orig: CreateFn = unsafe { std::mem::transmute(ORIG_CREATE8.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(device, out, outer) };
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        unsafe { patch_device(*out) };
    }
    hr
}

unsafe extern "system" fn create(device: *const GUID, out: *mut P, outer: P) -> i32 {
    let orig: CreateFn = unsafe { std::mem::transmute(ORIG_CREATE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(device, out, outer) };
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        unsafe { patch_device(*out) };
    }
    hr
}

/// `IDirectSound`: CreateSoundBuffer 3, DuplicateSoundBuffer 5.
unsafe fn patch_device(ds: P) {
    unsafe {
        let vtable = *(ds as *const *mut usize);
        swap(vtable, 3, create_buffer as *const () as usize, &ORIG_CREATE_BUFFER);
        swap(vtable, 5, duplicate as *const () as usize, &ORIG_DUPLICATE);
    }
}

unsafe extern "system" fn create_buffer(this: P, desc: *const u32, out: *mut P, outer: P) -> i32 {
    let orig: unsafe extern "system" fn(P, *const u32, *mut P, P) -> i32 = unsafe { std::mem::transmute(ORIG_CREATE_BUFFER.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(this, desc, out, outer) };
    if hr < 0 || desc.is_null() || out.is_null() || unsafe { *out }.is_null() {
        return hr;
    }
    // DSBUFFERDESC: dwSize, dwFlags
    let flags = unsafe { *desc.add(1) };
    if trace() {
        // IDirectSoundBuffer::SetVolume 15
        unsafe { swap(*(*out as *const *mut usize), 15, set_volume as *const () as usize, &ORIG_SET_VOLUME) };
        traced(format_args!("buffer {:?} created, flags {flags:#x}", unsafe { *out }));
    }
    if flags & DSBCAPS_CTRL3D == 0 {
        return hr;
    }
    if flags & DSBCAPS_PRIMARYBUFFER != 0 {
        unsafe { patch_listener(*out) };
    } else {
        unsafe { head_relative(*out) };
    }
    hr
}

unsafe extern "system" fn duplicate(this: P, buffer: P, out: *mut P) -> i32 {
    let orig: unsafe extern "system" fn(P, P, *mut P) -> i32 = unsafe { std::mem::transmute(ORIG_DUPLICATE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(this, buffer, out) };
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        unsafe { head_relative(*out) };
    }
    hr
}

/// The primary buffer's listener: `IDirectSound3DListener` SetAllParameters 10, SetOrientation
/// 13, SetPosition 14, SetVelocity 16, CommitDeferredSettings 17.
unsafe fn patch_listener(primary: P) {
    let Some(listener) = (unsafe { query(primary, &IID_IDIRECTSOUND3DLISTENER) }) else { return };
    unsafe {
        let vtable = *(listener as *const *mut usize);
        swap(vtable, 10, l_set_all as *const () as usize, &ORIG_L_SET_ALL);
        swap(vtable, 13, l_set_orientation as *const () as usize, &ORIG_L_SET_ORIENTATION);
        swap(vtable, 14, l_set_position as *const () as usize, &ORIG_L_SET_POSITION);
        swap(vtable, 16, l_set_velocity as *const () as usize, &ORIG_L_SET_VELOCITY);
        swap(vtable, 17, l_commit as *const () as usize, &ORIG_L_COMMIT);
        release(listener);
    }
    log!("ds3d: the listener's calls followed");
}

/// A secondary 3D buffer made head-relative: `IDirectSound3DBuffer` SetAllParameters 12,
/// SetMode 18, SetPosition 19, SetVelocity 20.
unsafe fn head_relative(buffer: P) {
    let Some(b3) = (unsafe { query(buffer, &IID_IDIRECTSOUND3DBUFFER) }) else { return };
    unsafe {
        let vtable = *(b3 as *const *mut usize);
        swap(vtable, 12, b_set_all as *const () as usize, &ORIG_B_SET_ALL);
        swap(vtable, 18, b_set_mode as *const () as usize, &ORIG_B_SET_MODE);
        swap(vtable, 19, b_set_position as *const () as usize, &ORIG_B_SET_POSITION);
        swap(vtable, 20, b_set_velocity as *const () as usize, &ORIG_B_SET_VELOCITY);
        if let Some(m) = MODES.lock().unwrap().as_mut() {
            m.insert(b3 as usize, DS3DMODE_NORMAL);
        }
        let set_mode: unsafe extern "system" fn(P, u32, u32) -> i32 = std::mem::transmute(ORIG_B_SET_MODE.load(Ordering::Relaxed));
        let hr = set_mode(b3, DS3DMODE_HEADRELATIVE, DS3D_IMMEDIATE);
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| log!("ds3d: 3D buffers made head-relative (first -> {hr:#x})"));
        // the interface the game asks for later is the same object: its pointer kept as the key
        release(b3);
    }
}

unsafe extern "system" fn l_set_all(this: P, params: *const u32, apply: u32) -> i32 {
    let orig: unsafe extern "system" fn(P, *const u32, u32) -> i32 = unsafe { std::mem::transmute(ORIG_L_SET_ALL.load(Ordering::Relaxed)) };
    if !params.is_null() {
        // DS3DLISTENER: dwSize, vPosition, vVelocity, vOrientFront, vOrientTop, ...
        let f = params.cast::<f32>();
        let v = |i: usize| unsafe { [*f.add(i), *f.add(i + 1), *f.add(i + 2)] };
        let mut l = LISTENER.lock().unwrap();
        *l = Listener { position: v(1), velocity: v(4), front: v(7), top: v(10) };
        traced(format_args!("listener all {:?} (apply {apply})", *l));
    }
    unsafe { orig(this, params, apply) }
}

unsafe extern "system" fn l_set_orientation(this: P, fx: f32, fy: f32, fz: f32, tx: f32, ty: f32, tz: f32, apply: u32) -> i32 {
    let orig: unsafe extern "system" fn(P, f32, f32, f32, f32, f32, f32, u32) -> i32 = unsafe { std::mem::transmute(ORIG_L_SET_ORIENTATION.load(Ordering::Relaxed)) };
    {
        let mut l = LISTENER.lock().unwrap();
        l.front = [fx, fy, fz];
        l.top = [tx, ty, tz];
    }
    traced(format_args!("listener orientation front {fx},{fy},{fz} top {tx},{ty},{tz} (apply {apply})"));
    unsafe { orig(this, fx, fy, fz, tx, ty, tz, apply) }
}

unsafe extern "system" fn l_set_position(this: P, x: f32, y: f32, z: f32, apply: u32) -> i32 {
    let orig: unsafe extern "system" fn(P, f32, f32, f32, u32) -> i32 = unsafe { std::mem::transmute(ORIG_L_SET_POSITION.load(Ordering::Relaxed)) };
    LISTENER.lock().unwrap().position = [x, y, z];
    traced(format_args!("listener position {x},{y},{z} (apply {apply})"));
    unsafe { orig(this, x, y, z, apply) }
}

unsafe extern "system" fn l_set_velocity(this: P, x: f32, y: f32, z: f32, apply: u32) -> i32 {
    let orig: unsafe extern "system" fn(P, f32, f32, f32, u32) -> i32 = unsafe { std::mem::transmute(ORIG_L_SET_VELOCITY.load(Ordering::Relaxed)) };
    LISTENER.lock().unwrap().velocity = [x, y, z];
    unsafe { orig(this, x, y, z, apply) }
}

unsafe extern "system" fn l_commit(this: P) -> i32 {
    let orig: unsafe extern "system" fn(P) -> i32 = unsafe { std::mem::transmute(ORIG_L_COMMIT.load(Ordering::Relaxed)) };
    let start = std::time::Instant::now();
    let hr = unsafe { orig(this) };
    traced(format_args!("commit -> {hr:#x} in {} ms", start.elapsed().as_millis()));
    hr
}

unsafe extern "system" fn b_set_all(this: P, params: *const u32, apply: u32) -> i32 {
    let orig: unsafe extern "system" fn(P, *const u32, u32) -> i32 = unsafe { std::mem::transmute(ORIG_B_SET_ALL.load(Ordering::Relaxed)) };
    if params.is_null() {
        return unsafe { orig(this, params, apply) };
    }
    // DS3DBUFFER (16 dwords): dwSize, vPosition 1, vVelocity 4, cone angles 7 8, cone
    // orientation 9, cone outside volume 12, min 13 and max distance 14, dwMode 15
    let mut p = [0u32; 16];
    unsafe { std::ptr::copy_nonoverlapping(params, p.as_mut_ptr(), 16) };
    let mode = p[15];
    if let Some(m) = MODES.lock().unwrap().as_mut() {
        m.insert(this as usize, mode);
    }
    traced(format_args!("sound {this:?} all: at {},{},{} mode {mode} (apply {apply})", f32::from_bits(p[1]), f32::from_bits(p[2]), f32::from_bits(p[3])));
    if mode == DS3DMODE_NORMAL {
        let v = |i: usize| [f32::from_bits(p[i]), f32::from_bits(p[i + 1]), f32::from_bits(p[i + 2])];
        let (pos, vel) = (relative_position(v(1)), relative_velocity(v(4)));
        for (i, x) in pos.iter().chain(vel.iter()).enumerate() {
            p[1 + i] = x.to_bits();
        }
        p[15] = DS3DMODE_HEADRELATIVE;
    }
    unsafe { orig(this, p.as_ptr(), apply) }
}

unsafe extern "system" fn b_set_mode(this: P, mode: u32, apply: u32) -> i32 {
    let orig: unsafe extern "system" fn(P, u32, u32) -> i32 = unsafe { std::mem::transmute(ORIG_B_SET_MODE.load(Ordering::Relaxed)) };
    if let Some(m) = MODES.lock().unwrap().as_mut() {
        m.insert(this as usize, mode);
    }
    unsafe { orig(this, if mode == DS3DMODE_NORMAL { DS3DMODE_HEADRELATIVE } else { mode }, apply) }
}

unsafe extern "system" fn b_set_position(this: P, x: f32, y: f32, z: f32, apply: u32) -> i32 {
    let orig: unsafe extern "system" fn(P, f32, f32, f32, u32) -> i32 = unsafe { std::mem::transmute(ORIG_B_SET_POSITION.load(Ordering::Relaxed)) };
    if !turned(this) {
        return unsafe { orig(this, x, y, z, apply) };
    }
    let [rx, ry, rz] = relative_position([x, y, z]);
    traced(format_args!("sound {this:?} at {x},{y},{z} -> {rx:.1},{ry:.1},{rz:.1} (apply {apply})"));
    unsafe { orig(this, rx, ry, rz, apply) }
}

unsafe extern "system" fn b_set_velocity(this: P, x: f32, y: f32, z: f32, apply: u32) -> i32 {
    let orig: unsafe extern "system" fn(P, f32, f32, f32, u32) -> i32 = unsafe { std::mem::transmute(ORIG_B_SET_VELOCITY.load(Ordering::Relaxed)) };
    if !turned(this) {
        return unsafe { orig(this, x, y, z, apply) };
    }
    let [rx, ry, rz] = relative_velocity([x, y, z]);
    unsafe { orig(this, rx, ry, rz, apply) }
}

#[cfg(test)]
mod tests {
    use super::to_listener;

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b.iter()).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    #[test]
    fn default_listener_keeps_places() {
        assert!(close(to_listener([1.0, 2.0, 3.0], [0.0; 3], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]), [1.0, 2.0, 3.0]));
    }

    #[test]
    fn listener_moved_and_turned() {
        // the listener at (100, 0, -700), facing -z (turned around): a sound 14 units ahead of it
        // (world z -714) is 14 ahead, one to its world +x is on its left
        let origin = [100.0, 0.0, -700.0];
        let front = [0.0, 0.0, -1.0];
        let top = [0.0, 1.0, 0.0];
        assert!(close(to_listener([100.0, 0.0, -714.0], origin, front, top), [0.0, 0.0, 14.0]));
        assert!(close(to_listener([101.0, 0.0, -700.0], origin, front, top), [-1.0, 0.0, 0.0]));
        // facing +x: world +z is on the listener's left
        assert!(close(to_listener([0.0, 0.0, 5.0], [0.0; 3], [1.0, 0.0, 0.0], top), [-5.0, 0.0, 0.0]));
    }

    #[test]
    fn crooked_orientation_squared() {
        // an unnormalized front and a top not square to it: same frame as the clean one
        let a = to_listener([3.0, 4.0, 5.0], [0.0; 3], [0.0, 0.0, 10.0], [0.0, 2.0, 1.0]);
        assert!(close(a, [3.0, 4.0, 5.0]));
        // degenerate vectors fall back to the default frame
        assert!(close(to_listener([1.0, 1.0, 1.0], [0.0; 3], [0.0; 3], [0.0; 3]), [1.0, 1.0, 1.0]));
    }
}
