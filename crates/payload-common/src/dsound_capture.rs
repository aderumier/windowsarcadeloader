//! A silent DirectSound capture device when the machine has no recording device.
//!
//! `DirectSoundCaptureCreate(8)` fails (`DSERR_NODRIVER`) on a PC without a microphone; a game
//! that needs one for an optional feature stops there. Metal Gear Arcade's sound library
//! (libad.dll, its headset voice chat) showed 「キャプチャオブジェクトの作成に失敗しました」
//! ("creating the capture object failed") and the game never started on the Windows box (Linux has
//! a capture device through PipeWire). A real device is always used when there is one: only the
//! failure is replaced by a capture object of our own, whose buffers record silence at the
//! format's rate (`GetCurrentPosition` moves with time from `Start`, `Lock` gives zeros).

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::Instant;

use windows_sys::core::GUID;

use crate::{iat, log};

type P = *mut c_void;

const S_OK: i32 = 0;
const E_NOINTERFACE: i32 = 0x8000_4002_u32 as i32;
const E_POINTER: i32 = 0x8000_4003_u32 as i32;
const DSERR_INVALIDPARAM: i32 = 0x8007_0057_u32 as i32;
const DSERR_OBJECTNOTFOUND: i32 = 0x8878_1161_u32 as i32;
/// `DSCBLOCK_ENTIREBUFFER`.
const LOCK_ENTIRE: u32 = 1;
/// `DSCBSTATUS_CAPTURING | DSCBSTATUS_LOOPING`.
const CAPTURING_LOOPING: u32 = 3;

const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
/// `IID_IDirectSoundCapture` (= `IDirectSoundCapture8`).
const IID_CAPTURE: GUID = GUID::from_u128(0xb0210781_89cd_11d0_af08_00a0c925cd16);
const IID_CAPTURE_BUFFER: GUID = GUID::from_u128(0xb0210782_89cd_11d0_af08_00a0c925cd16);
const IID_CAPTURE_BUFFER8: GUID = GUID::from_u128(0x00990df4_0dbb_4872_833e_6d303e80aeb6);

fn same(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

static ORIG_CREATE: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE8: AtomicUsize = AtomicUsize::new(0);

/// `DirectSoundCaptureCreate` (ordinal 6) and `DirectSoundCaptureCreate8` (ordinal 12) of the
/// module `base` (by name or by ordinal) given the silent device when they fail.
pub fn install(base: usize) {
    let mut hooked = false;
    for (name, ordinal, f, orig) in [
        ("DirectSoundCaptureCreate", 6u16, create as *const () as usize, &ORIG_CREATE),
        ("DirectSoundCaptureCreate8", 12, create8 as *const () as usize, &ORIG_CREATE8),
    ] {
        let o = unsafe { iat::hook_module(base, "dsound.dll", name, f).or_else(|| iat::hook_ordinal(base, "dsound.dll", ordinal, f)) };
        if let Some(o) = o
            && o != f
        {
            orig.store(o, Ordering::Relaxed);
            hooked = true;
        }
    }
    if hooked {
        log!("dsound capture: a silent device if there is no recording device");
    }
}

type Create = unsafe extern "system" fn(*const GUID, *mut P, P) -> i32;

unsafe extern "system" fn create(device: *const GUID, out: *mut P, outer: P) -> i32 {
    unsafe { created(&ORIG_CREATE, device, out, outer) }
}

unsafe extern "system" fn create8(device: *const GUID, out: *mut P, outer: P) -> i32 {
    unsafe { created(&ORIG_CREATE8, device, out, outer) }
}

unsafe fn created(orig: &AtomicUsize, device: *const GUID, out: *mut P, outer: P) -> i32 {
    let o = orig.load(Ordering::Relaxed);
    let hr = if o != 0 { unsafe { std::mem::transmute::<usize, Create>(o)(device, out, outer) } } else { -1 };
    if hr >= 0 || out.is_null() {
        return hr;
    }
    log!("dsound capture: no recording device (0x{:08x}): a silent one", hr as u32);
    unsafe { *out = Box::into_raw(Box::new(Capture { vtable: &CAPTURE_VTBL, refs: AtomicU32::new(1) })) as P };
    S_OK
}

#[repr(C)]
struct CaptureVtbl {
    query_interface: unsafe extern "system" fn(P, *const GUID, *mut P) -> i32,
    add_ref: unsafe extern "system" fn(P) -> u32,
    release: unsafe extern "system" fn(P) -> u32,
    create_capture_buffer: unsafe extern "system" fn(P, *const BufferDesc, *mut P, P) -> i32,
    get_caps: unsafe extern "system" fn(P, *mut [u32; 4]) -> i32,
    initialize: unsafe extern "system" fn(P, *const GUID) -> i32,
}

#[repr(C)]
struct Capture {
    vtable: &'static CaptureVtbl,
    refs: AtomicU32,
}

static CAPTURE_VTBL: CaptureVtbl = CaptureVtbl {
    query_interface: capture_qi,
    add_ref: capture_add_ref,
    release: capture_release,
    create_capture_buffer,
    get_caps: capture_caps,
    initialize: capture_initialize,
};

unsafe extern "system" fn capture_qi(this: P, iid: *const GUID, out: *mut P) -> i32 {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if same(iid, &IID_IUNKNOWN) || same(iid, &IID_CAPTURE) {
        unsafe { capture_add_ref(this) };
        unsafe { *out = this };
        return S_OK;
    }
    unsafe { *out = std::ptr::null_mut() };
    E_NOINTERFACE
}

unsafe extern "system" fn capture_add_ref(this: P) -> u32 {
    unsafe { (*(this as *const Capture)).refs.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn capture_release(this: P) -> u32 {
    let left = unsafe { (*(this as *const Capture)).refs.fetch_sub(1, Ordering::AcqRel) - 1 };
    if left == 0 {
        drop(unsafe { Box::from_raw(this as *mut Capture) });
    }
    left
}

/// `DSCCAPS`: no flags, every standard format, 2 channels.
unsafe extern "system" fn capture_caps(_this: P, caps: *mut [u32; 4]) -> i32 {
    if caps.is_null() {
        return DSERR_INVALIDPARAM;
    }
    unsafe { (&mut *caps)[1..].copy_from_slice(&[0, 0xfffff, 2]) };
    S_OK
}

unsafe extern "system" fn capture_initialize(_this: P, _device: *const GUID) -> i32 {
    S_OK
}

/// `DSCBUFFERDESC` (its first fields).
#[repr(C)]
struct BufferDesc {
    size: u32,
    flags: u32,
    buffer_bytes: u32,
    reserved: u32,
    format: *const u8,
}

unsafe extern "system" fn create_capture_buffer(_this: P, desc: *const BufferDesc, out: *mut P, _outer: P) -> i32 {
    if desc.is_null() || out.is_null() {
        return DSERR_INVALIDPARAM;
    }
    let desc = unsafe { &*desc };
    if desc.format.is_null() || desc.buffer_bytes == 0 {
        return DSERR_INVALIDPARAM;
    }
    // WAVEFORMATEX: 18 bytes and cbSize more
    let extra = unsafe { u16::from_le_bytes([*desc.format.add(16), *desc.format.add(17)]) } as usize;
    let format = unsafe { std::slice::from_raw_parts(desc.format, 18 + extra.min(256)) }.to_vec();
    let avg = u32::from_le_bytes(format[8..12].try_into().unwrap());
    let align = u16::from_le_bytes(format[12..14].try_into().unwrap()).max(1) as u32;
    log!("dsound capture: silent buffer of {} bytes, {avg} bytes/s", desc.buffer_bytes);
    let buffer = Buffer {
        vtable: &BUFFER_VTBL,
        refs: AtomicU32::new(1),
        data: Mutex::new(vec![0; desc.buffer_bytes as usize]),
        format,
        avg,
        align,
        flags: desc.flags,
        started: Mutex::new(None),
    };
    unsafe { *out = Box::into_raw(Box::new(buffer)) as P };
    S_OK
}

#[repr(C)]
struct BufferVtbl {
    query_interface: unsafe extern "system" fn(P, *const GUID, *mut P) -> i32,
    add_ref: unsafe extern "system" fn(P) -> u32,
    release: unsafe extern "system" fn(P) -> u32,
    get_caps: unsafe extern "system" fn(P, *mut [u32; 4]) -> i32,
    get_current_position: unsafe extern "system" fn(P, *mut u32, *mut u32) -> i32,
    get_format: unsafe extern "system" fn(P, *mut u8, u32, *mut u32) -> i32,
    get_status: unsafe extern "system" fn(P, *mut u32) -> i32,
    initialize: unsafe extern "system" fn(P, P, *const BufferDesc) -> i32,
    lock: unsafe extern "system" fn(P, u32, u32, *mut P, *mut u32, *mut P, *mut u32, u32) -> i32,
    start: unsafe extern "system" fn(P, u32) -> i32,
    stop: unsafe extern "system" fn(P) -> i32,
    unlock: unsafe extern "system" fn(P, P, u32, P, u32) -> i32,
    get_object_in_path: unsafe extern "system" fn(P, *const GUID, u32, *const GUID, *mut P) -> i32,
    get_fx_status: unsafe extern "system" fn(P, u32, *mut u32) -> i32,
}

#[repr(C)]
struct Buffer {
    vtable: &'static BufferVtbl,
    refs: AtomicU32,
    data: Mutex<Vec<u8>>,
    format: Vec<u8>,
    avg: u32,
    align: u32,
    flags: u32,
    /// When `Start` was called (and the position then).
    started: Mutex<Option<(Instant, u32)>>,
}

static BUFFER_VTBL: BufferVtbl = BufferVtbl {
    query_interface: buffer_qi,
    add_ref: buffer_add_ref,
    release: buffer_release,
    get_caps: buffer_caps,
    get_current_position: buffer_position,
    get_format: buffer_format,
    get_status: buffer_status,
    initialize: buffer_initialize,
    lock: buffer_lock,
    start: buffer_start,
    stop: buffer_stop,
    unlock: buffer_unlock,
    get_object_in_path: buffer_object_in_path,
    get_fx_status: buffer_fx_status,
};

fn buffer<'a>(this: P) -> &'a Buffer {
    unsafe { &*(this as *const Buffer) }
}

unsafe extern "system" fn buffer_qi(this: P, iid: *const GUID, out: *mut P) -> i32 {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let iid = unsafe { &*iid };
    if same(iid, &IID_IUNKNOWN) || same(iid, &IID_CAPTURE_BUFFER) || same(iid, &IID_CAPTURE_BUFFER8) {
        unsafe { buffer_add_ref(this) };
        unsafe { *out = this };
        return S_OK;
    }
    unsafe { *out = std::ptr::null_mut() };
    E_NOINTERFACE
}

unsafe extern "system" fn buffer_add_ref(this: P) -> u32 {
    buffer(this).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn buffer_release(this: P) -> u32 {
    let left = buffer(this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        drop(unsafe { Box::from_raw(this as *mut Buffer) });
    }
    left
}

/// `DSCBCAPS`.
unsafe extern "system" fn buffer_caps(this: P, caps: *mut [u32; 4]) -> i32 {
    if caps.is_null() {
        return DSERR_INVALIDPARAM;
    }
    let b = buffer(this);
    unsafe { (&mut *caps)[1..].copy_from_slice(&[b.flags, b.data.lock().unwrap().len() as u32, 0]) };
    S_OK
}

/// The capture position: the bytes recorded since `Start`, block-aligned, in the buffer.
fn position(started: Option<(Instant, u32)>, now: Instant, avg: u32, align: u32, size: u32) -> u32 {
    let Some((at, from)) = started else { return 0 };
    let bytes = (now.duration_since(at).as_micros() * avg as u128 / 1_000_000) as u64 + from as u64;
    let bytes = bytes - bytes % align as u64;
    (bytes % size.max(1) as u64) as u32
}

unsafe extern "system" fn buffer_position(this: P, capture: *mut u32, read: *mut u32) -> i32 {
    let b = buffer(this);
    let size = b.data.lock().unwrap().len() as u32;
    let pos = position(*b.started.lock().unwrap(), Instant::now(), b.avg, b.align, size);
    if !capture.is_null() {
        unsafe { *capture = pos };
    }
    if !read.is_null() {
        unsafe { *read = pos };
    }
    S_OK
}

unsafe extern "system" fn buffer_format(this: P, format: *mut u8, size: u32, written: *mut u32) -> i32 {
    let b = buffer(this);
    if format.is_null() {
        if written.is_null() {
            return DSERR_INVALIDPARAM;
        }
        unsafe { *written = b.format.len() as u32 };
        return S_OK;
    }
    let n = b.format.len().min(size as usize);
    unsafe { std::ptr::copy_nonoverlapping(b.format.as_ptr(), format, n) };
    if !written.is_null() {
        unsafe { *written = n as u32 };
    }
    S_OK
}

unsafe extern "system" fn buffer_status(this: P, status: *mut u32) -> i32 {
    if status.is_null() {
        return DSERR_INVALIDPARAM;
    }
    unsafe { *status = if buffer(this).started.lock().unwrap().is_some() { CAPTURING_LOOPING } else { 0 } };
    S_OK
}

unsafe extern "system" fn buffer_initialize(_this: P, _capture: P, _desc: *const BufferDesc) -> i32 {
    S_OK
}

/// The `bytes` at `offset` of a buffer of `size`: the part to its end, the rest from its start.
fn lock_parts(offset: u32, bytes: u32, size: u32) -> ((u32, u32), u32) {
    let offset = offset % size.max(1);
    let bytes = bytes.min(size);
    let first = bytes.min(size - offset);
    ((offset, first), bytes - first)
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn buffer_lock(this: P, offset: u32, bytes: u32, p1: *mut P, n1: *mut u32, p2: *mut P, n2: *mut u32, flags: u32) -> i32 {
    if p1.is_null() || n1.is_null() {
        return DSERR_INVALIDPARAM;
    }
    let b = buffer(this);
    let mut data = b.data.lock().unwrap();
    let size = data.len() as u32;
    let bytes = if flags & LOCK_ENTIRE != 0 { size } else { bytes };
    let ((start, first), second) = lock_parts(offset, bytes, size);
    // silence again (the game may have written into what it read)
    data.fill(0);
    let base = data.as_mut_ptr();
    unsafe {
        *p1 = base.add(start as usize).cast();
        *n1 = first;
        if !p2.is_null() {
            *p2 = if second > 0 { base.cast() } else { std::ptr::null_mut() };
        }
        if !n2.is_null() {
            *n2 = second;
        }
    }
    S_OK
}

unsafe extern "system" fn buffer_start(this: P, _flags: u32) -> i32 {
    let b = buffer(this);
    let size = b.data.lock().unwrap().len() as u32;
    let mut started = b.started.lock().unwrap();
    if started.is_none() {
        *started = Some((Instant::now(), position(None, Instant::now(), b.avg, b.align, size)));
    }
    S_OK
}

unsafe extern "system" fn buffer_stop(this: P) -> i32 {
    *buffer(this).started.lock().unwrap() = None;
    S_OK
}

unsafe extern "system" fn buffer_unlock(_this: P, _p1: P, _n1: u32, _p2: P, _n2: u32) -> i32 {
    S_OK
}

unsafe extern "system" fn buffer_object_in_path(_this: P, _class: *const GUID, _index: u32, _iid: *const GUID, out: *mut P) -> i32 {
    if !out.is_null() {
        unsafe { *out = std::ptr::null_mut() };
    }
    DSERR_OBJECTNOTFOUND
}

unsafe extern "system" fn buffer_fx_status(_this: P, count: u32, results: *mut u32) -> i32 {
    if !results.is_null() {
        for i in 0..count as usize {
            unsafe { *results.add(i) = 0 };
        }
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{lock_parts, position};

    #[test]
    fn position_moves_with_time_block_aligned() {
        let at = Instant::now();
        assert_eq!(position(None, at, 12000, 2, 0x8000), 0);
        // 6 kHz 16-bit mono: 12000 bytes/s, half a second = 6000 bytes
        assert_eq!(position(Some((at, 0)), at + Duration::from_millis(500), 12000, 2, 0x8000), 6000);
        // wraps in the buffer
        assert_eq!(position(Some((at, 0)), at + Duration::from_secs(3), 12000, 2, 0x8000), 36000 % 0x8000);
        // odd byte counts rounded down to a block
        assert_eq!(position(Some((at, 0)), at + Duration::from_micros(83), 12000, 2, 0x8000), 0);
    }

    #[test]
    fn lock_wraps_at_the_end() {
        assert_eq!(lock_parts(0, 100, 1000), ((0, 100), 0));
        assert_eq!(lock_parts(950, 100, 1000), ((950, 50), 50));
        assert_eq!(lock_parts(0, 5000, 1000), ((0, 1000), 0));
    }
}
