//! `WAL_MF_TRACE=1`: a game's Media Foundation source readers traced in the payload log
//! (movies decoded by the game itself: `MFCreateSourceReaderFromByteStream` /
//! `MFCreateSourceReaderFromURL` imported by the executable). Their creation, each
//! `SetCurrentMediaType` (stream, subtype FOURCC, result) and `ReadSample`'s results: the first
//! calls, then one in [`EVERY`] (stream, flags, time stamp, sample size), every failure.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::core::GUID;

use crate::{iat, log};

type P = *mut c_void;

/// The `IMFSourceReader` methods replaced: `SetCurrentMediaType`, `ReadSample`.
const SET_TYPE: usize = 7;
const READ_SAMPLE: usize = 9;

static CREATE_STREAM: AtomicUsize = AtomicUsize::new(0);
static CREATE_URL: AtomicUsize = AtomicUsize::new(0);
static SET_TYPE_ORIG: AtomicUsize = AtomicUsize::new(0);
static READ_ORIG: AtomicUsize = AtomicUsize::new(0);
static READS: AtomicU64 = AtomicU64::new(0);

/// Calls logged before sampling: then one in `EVERY`.
const FIRST: u64 = 40;
const EVERY: u64 = 300;

/// `MF_MT_SUBTYPE`.
const MF_MT_SUBTYPE: GUID = GUID::from_u128(0xf7e34c9a_42e8_4714_b74b_cb29d72c35e5);

/// Whether a `ReadSample` call is logged: the first [`FIRST`], then one in [`EVERY`], and every
/// failure or stream event (end of stream, error, new type).
pub(crate) fn logged(call: u64, hr: i32, flags: u32) -> bool {
    call < FIRST || call % EVERY == 0 || hr < 0 || flags & !0x100 != 0
}

/// A subtype GUID as its FOURCC when it is one (`NV12`, `RGB32` = 0x16), else the whole GUID.
pub(crate) fn subtype_name(g: &GUID) -> String {
    let fourcc_base = g.data2 == 0 && g.data3 == 0x10 && g.data4 == [0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];
    if !fourcc_base {
        return format!("{:08x}-{:04x}-{:04x}-{:02x?}", g.data1, g.data2, g.data3, g.data4);
    }
    let bytes = g.data1.to_le_bytes();
    if bytes.iter().all(|b| b.is_ascii_graphic()) { String::from_utf8_lossy(&bytes).into_owned() } else { format!("{:#x}", g.data1) }
}

unsafe fn method(object: P, index: usize) -> usize {
    unsafe { *(*(object as *const *const usize)).add(index) }
}

/// The reader's shared vtable entry `index` replaced by `f` once, the original kept in `orig`.
unsafe fn patch(object: P, index: usize, f: usize, orig: &AtomicUsize) {
    if object.is_null() || orig.load(Ordering::Relaxed) != 0 {
        return;
    }
    unsafe {
        let entry = (*(object as *const *mut usize)).add(index);
        let mut old = 0;
        if VirtualProtect(entry.cast(), size_of::<usize>(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return;
        }
        orig.store(*entry, Ordering::Relaxed);
        *entry = f;
        VirtualProtect(entry.cast(), size_of::<usize>(), old, &mut old);
    }
}

unsafe fn hook_reader(reader: P) {
    unsafe {
        patch(reader, SET_TYPE, set_current_media_type as *const () as usize, &SET_TYPE_ORIG);
        patch(reader, READ_SAMPLE, read_sample as *const () as usize, &READ_ORIG);
    }
}

unsafe extern "system" fn create_from_byte_stream(stream: P, attributes: P, reader: *mut P) -> i32 {
    let original: unsafe extern "system" fn(P, P, *mut P) -> i32 = unsafe { std::mem::transmute(CREATE_STREAM.load(Ordering::Relaxed)) };
    let hr = unsafe { original(stream, attributes, reader) };
    log!("mf: MFCreateSourceReaderFromByteStream -> {:#x}", hr as u32);
    if hr >= 0 && !reader.is_null() {
        unsafe { hook_reader(*reader) };
    }
    hr
}

unsafe extern "system" fn create_from_url(url: *const u16, attributes: P, reader: *mut P) -> i32 {
    let original: unsafe extern "system" fn(*const u16, P, *mut P) -> i32 = unsafe { std::mem::transmute(CREATE_URL.load(Ordering::Relaxed)) };
    let hr = unsafe { original(url, attributes, reader) };
    let name = if url.is_null() { String::new() } else { unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(url, (0..).take_while(|&i| *url.add(i) != 0).count())) } };
    log!("mf: MFCreateSourceReaderFromURL({name}) -> {:#x}", hr as u32);
    if hr >= 0 && !reader.is_null() {
        unsafe { hook_reader(*reader) };
    }
    hr
}

unsafe extern "system" fn set_current_media_type(this: P, stream: u32, reserved: *mut u32, media_type: P) -> i32 {
    let original: unsafe extern "system" fn(P, u32, *mut u32, P) -> i32 = unsafe { std::mem::transmute(SET_TYPE_ORIG.load(Ordering::Relaxed)) };
    let hr = unsafe { original(this, stream, reserved, media_type) };
    let mut subtype = GUID::from_u128(0);
    if !media_type.is_null() {
        // IMFAttributes::GetGUID
        let get_guid: unsafe extern "system" fn(P, *const GUID, *mut GUID) -> i32 = unsafe { std::mem::transmute(method(media_type, 10)) };
        unsafe { get_guid(media_type, &MF_MT_SUBTYPE, &mut subtype) };
    }
    log!("mf: SetCurrentMediaType(stream {stream:#x}, {}) -> {:#x}", subtype_name(&subtype), hr as u32);
    hr
}

unsafe extern "system" fn read_sample(this: P, stream: u32, control: u32, actual: *mut u32, flags: *mut u32, time: *mut i64, sample: *mut P) -> i32 {
    type F = unsafe extern "system" fn(P, u32, u32, *mut u32, *mut u32, *mut i64, *mut P) -> i32;
    let original: F = unsafe { std::mem::transmute(READ_ORIG.load(Ordering::Relaxed)) };
    let hr = unsafe { original(this, stream, control, actual, flags, time, sample) };
    let call = READS.fetch_add(1, Ordering::Relaxed);
    let read = |p: *mut u32| if p.is_null() { 0 } else { unsafe { *p } };
    let got_flags = read(flags);
    if logged(call, hr, got_flags) {
        let mut ts = if time.is_null() { 0 } else { unsafe { *time } };
        let s = if sample.is_null() { std::ptr::null_mut() } else { unsafe { *sample } };
        let mut size = 0u32;
        if !s.is_null() {
            // IMFSample::GetTotalLength
            let total: unsafe extern "system" fn(P, *mut u32) -> i32 = unsafe { std::mem::transmute(method(s, 45)) };
            unsafe { total(s, &mut size) };
            if time.is_null() {
                // IMFSample::GetSampleTime (the game asked for no time stamp: the sample's)
                let sample_time: unsafe extern "system" fn(P, *mut i64) -> i32 = unsafe { std::mem::transmute(method(s, 35)) };
                unsafe { sample_time(s, &mut ts) };
            }
        }
        let mode = if control == 0 && sample.is_null() { " (asynchronous)" } else { "" };
        log!(
            "mf: ReadSample #{call} stream {stream:#x}{mode} -> {:#x}, stream {} flags {got_flags:#x} time {:.3} s, sample {} bytes",
            hr as u32,
            read(actual),
            ts as f64 / 1e7,
            size
        );
    }
    hr
}

pub fn init() {
    if !std::env::var("WAL_MF_TRACE").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    let stream = unsafe { iat::hook("mfreadwrite.dll", "MFCreateSourceReaderFromByteStream", create_from_byte_stream as *const () as usize) };
    let url = unsafe { iat::hook("mfreadwrite.dll", "MFCreateSourceReaderFromURL", create_from_url as *const () as usize) };
    if let Some(o) = stream {
        CREATE_STREAM.store(o, Ordering::Relaxed);
    }
    if let Some(o) = url {
        CREATE_URL.store(o, Ordering::Relaxed);
    }
    log!("mf: source readers traced (byte stream: {}, URL: {})", stream.is_some(), url.is_some());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtypes_named_by_fourcc() {
        assert_eq!(subtype_name(&GUID::from_u128(0x3231564e_0000_0010_8000_00aa00389b71)), "NV12");
        assert_eq!(subtype_name(&GUID::from_u128(0x00000016_0000_0010_8000_00aa00389b71)), "0x16");
        assert_eq!(subtype_name(&GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71)), "0x1");
        assert!(subtype_name(&MF_MT_SUBTYPE).starts_with("f7e34c9a-42e8-4714"));
    }

    #[test]
    fn reads_sampled_after_the_first() {
        assert!(logged(0, 0, 0));
        assert!(logged(FIRST - 1, 0, 0));
        assert!(!logged(FIRST, 0, 0) || FIRST % EVERY == 0);
        assert!(logged(EVERY * 3, 0, 0));
        assert!(logged(FIRST + 1, -1, 0));
        // end of stream
        assert!(logged(FIRST + 1, 0, 2));
        // a stream tick alone (0x100) is not an event
        assert!(!logged(FIRST + 1, 0, 0x100));
    }
}
