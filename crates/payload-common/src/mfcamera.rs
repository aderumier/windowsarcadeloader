//! A Media Foundation camera for games that take their webcam from `MFEnumDeviceSources`
//! (Mario Kart Arcade GP DX's NamCam).
//!
//! Wine has no Media Foundation video capture: `MFEnumDeviceSources` answers no camera for
//! `MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID` ("Not implemented for video capture
//! devices"), even with a webcam plugged in. A cabinet game expecting its camera then stops on a
//! camera error. [`init`] hooks the game's imports:
//!
//! * `MF.dll!MFEnumDeviceSources` (video capture): one device, this module's `IMFActivate`. Its
//!   attributes (friendly name, symbolic link, source type) are a real `IMFAttributes` store
//!   its methods forward to (asm thunks); `ActivateObject` gives a stub `IMFMediaSource`.
//! * `MFReadWrite.dll!MFCreateSourceReaderFromMediaSource` on that source: this module's
//!   `IMFSourceReader`, one native type (RGB32, [`WIDTH`] x [`HEIGHT`], top-down), its samples
//!   real Media Foundation samples (`MFCreateSample` + a memory buffer) of the current
//!   picture, at 30 frames a second. Asynchronous mode (`MF_SOURCE_READER_ASYNC_CALLBACK`):
//!   each `ReadSample` is answered by a worker thread's `OnReadSample`, never from inside the
//!   call (the game re-arms its read from its callback, under its lock).
//!
//! The picture: the machine's webcam ([`crate::mfcamera_dshow`], Wine's DirectShow capture,
//! Sinden lightgun cameras skipped) when one gives frames, else a placeholder: the game always
//! has a camera with pictures, never a camera error or a wait for frames.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::core::GUID;

use crate::{iat, log};

type P = *mut c_void;
type HRESULT = i32;

/// The camera's picture size.
pub const WIDTH: u32 = 640;
pub const HEIGHT: u32 = 480;
const FRAME_INTERVAL: Duration = Duration::from_millis(33);

const S_OK: HRESULT = 0;
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
const E_NOTIMPL: HRESULT = 0x8000_4001_u32 as i32;
const E_POINTER: HRESULT = 0x8000_4003_u32 as i32;
const E_INVALIDARG: HRESULT = 0x8007_0057_u32 as i32;
const MF_E_NO_MORE_TYPES: HRESULT = 0xc00d_36b9_u32 as i32;
const MF_E_INVALIDSTREAMNUMBER: HRESULT = 0xc00d_36b3_u32 as i32;

const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const IID_IMF_ATTRIBUTES: GUID = GUID::from_u128(0x2cd2d921_c447_44a7_a13c_4adabfc247e3);
const IID_IMF_ACTIVATE: GUID = GUID::from_u128(0x7fee9e9a_4a89_47a6_899c_b6a53a70fb67);
const IID_IMF_MEDIA_EVENT_GENERATOR: GUID = GUID::from_u128(0x2cd0bd52_bcd5_4b89_b62c_eadc0c031e7d);
const IID_IMF_MEDIA_SOURCE: GUID = GUID::from_u128(0x279a808d_aec7_40c8_9c6b_a6b492c78a66);
const IID_IMF_SOURCE_READER: GUID = GUID::from_u128(0x70ae66f2_c809_4e4f_8915_bdcb406b7993);
const IID_IMF_SOURCE_READER_CALLBACK: GUID = GUID::from_u128(0xdeec8d99_fa1d_4d82_84c2_2c8969944867);

const MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE: GUID = GUID::from_u128(0xc60ac5fe_252a_478f_a0ef_bc8fa5f7cad3);
const MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID: GUID = GUID::from_u128(0x8ac3587a_4ae7_42d8_99e0_0a6013eef90f);
const MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME: GUID = GUID::from_u128(0x60d0e559_52f8_4fa2_bbce_acdb34a8ec01);
const MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK: GUID =
    GUID::from_u128(0x58f0aad8_22bf_4f8a_bb3d_d2c4978c6e2f);
const MF_SOURCE_READER_ASYNC_CALLBACK: GUID = GUID::from_u128(0x1e3dbeac_bb43_4c35_b507_cd644464c965);

const MF_MT_MAJOR_TYPE: GUID = GUID::from_u128(0x48eba18e_f8c9_4687_bf11_0a74c9f96a8f);
const MF_MT_SUBTYPE: GUID = GUID::from_u128(0xf7e34c9a_42e8_4714_b74b_cb29d72c35e5);
const MF_MT_FRAME_SIZE: GUID = GUID::from_u128(0x1652c33d_d6b2_4012_b834_72030849a37d);
const MF_MT_FRAME_RATE: GUID = GUID::from_u128(0xc459a2e8_3d2c_4e44_b132_fee5156c7bb0);
const MF_MT_DEFAULT_STRIDE: GUID = GUID::from_u128(0x644b4e48_1e02_4516_b0eb_c01ca9d49ac6);
const MF_MT_INTERLACE_MODE: GUID = GUID::from_u128(0xe2724bb8_e676_4806_b4b2_a8d6efb44ccd);
const MF_MT_ALL_SAMPLES_INDEPENDENT: GUID = GUID::from_u128(0xc9173739_5e56_461c_b713_46fb995cb95f);
const MF_MEDIA_TYPE_VIDEO: GUID = GUID::from_u128(0x73646976_0000_0010_8000_00aa00389b71);
const MF_VIDEO_FORMAT_RGB32: GUID = GUID::from_u128(0x00000016_0000_0010_8000_00aa00389b71);
const MF_VIDEO_INTERLACE_PROGRESSIVE: u32 = 2;

/// `MF_SOURCE_READER_FIRST_VIDEO_STREAM`, `MF_SOURCE_READER_ANY_STREAM`, ... and stream 0.
fn video_stream(stream: u32) -> bool {
    matches!(stream, 0 | 0xffff_fffc | 0xffff_fffe)
}

// IMFAttributes slots
const ATTR_GET_GUID: usize = 10;
const ATTR_GET_UNKNOWN: usize = 17;
const ATTR_SET_UINT32: usize = 21;
const ATTR_SET_UINT64: usize = 22;
const ATTR_SET_GUID: usize = 24;
const ATTR_SET_STRING: usize = 25;
// IMFSample slots (after IMFAttributes' 33)
const SAMPLE_SET_TIME: usize = 36;
const SAMPLE_SET_DURATION: usize = 38;
const SAMPLE_ADD_BUFFER: usize = 42;
// IMFMediaBuffer slots
const BUFFER_LOCK: usize = 3;
const BUFFER_UNLOCK: usize = 4;
const BUFFER_SET_CURRENT_LENGTH: usize = 6;
// IMFSourceReaderCallback slots
const CALLBACK_ON_READ_SAMPLE: usize = 3;
const CALLBACK_ON_FLUSH: usize = 4;

const RELEASE: usize = 2;

/// The function at `slot` of the COM object `obj`'s vtable.
unsafe fn method<F: Copy>(obj: P, slot: usize) -> F {
    unsafe {
        let vtable = *(obj as *const *const usize);
        std::mem::transmute_copy(&*vtable.add(slot))
    }
}

unsafe fn release(obj: P) {
    if !obj.is_null() {
        unsafe { method::<unsafe extern "system" fn(P) -> u32>(obj, RELEASE)(obj) };
    }
}

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---------------------------------------------------------------------------------------------
// Media Foundation functions, resolved from mfplat.dll at run time.

struct MfPlat {
    create_attributes: unsafe extern "system" fn(*mut P, u32) -> HRESULT,
    create_media_type: unsafe extern "system" fn(*mut P) -> HRESULT,
    create_sample: unsafe extern "system" fn(*mut P) -> HRESULT,
    create_memory_buffer: unsafe extern "system" fn(u32, *mut P) -> HRESULT,
}

fn mfplat() -> Option<&'static MfPlat> {
    static MFPLAT: OnceLock<Option<MfPlat>> = OnceLock::new();
    MFPLAT
        .get_or_init(|| unsafe {
            use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
            let module = LoadLibraryA(c"mfplat.dll".as_ptr().cast());
            if module.is_null() {
                return None;
            }
            let get = |name: &std::ffi::CStr| GetProcAddress(module, name.as_ptr().cast());
            Some(MfPlat {
                create_attributes: std::mem::transmute(get(c"MFCreateAttributes")?),
                create_media_type: std::mem::transmute(get(c"MFCreateMediaType")?),
                create_sample: std::mem::transmute(get(c"MFCreateSample")?),
                create_memory_buffer: std::mem::transmute(get(c"MFCreateMemoryBuffer")?),
            })
        })
        .as_ref()
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemAlloc(size: usize) -> P;
}

// ---------------------------------------------------------------------------------------------
// The picture.

/// The current picture: [`WIDTH`] x [`HEIGHT`] BGRA, top-down.
fn picture() -> &'static Mutex<Vec<u8>> {
    static PICTURE: OnceLock<Mutex<Vec<u8>>> = OnceLock::new();
    PICTURE.get_or_init(|| Mutex::new(placeholder()))
}

/// When the webcam last gave a picture.
static LAST_WEBCAM_FRAME: Mutex<Option<Instant>> = Mutex::new(None);

/// A webcam picture (`width` x `height` BGRA, top-down, `stride` bytes a row), scaled to the
/// camera's picture.
pub fn webcam_frame(data: &[u8], width: usize, height: usize, stride: usize, bottom_up: bool) {
    if width == 0 || height == 0 || data.len() < stride * (height - 1) + width * 4 {
        return;
    }
    let (w, h) = (WIDTH as usize, HEIGHT as usize);
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        let mut sy = y * height / h;
        if bottom_up {
            sy = height - 1 - sy;
        }
        let row = &data[sy * stride..];
        for x in 0..w {
            let sx = x * width / w;
            out[(y * w + x) * 4..(y * w + x) * 4 + 3].copy_from_slice(&row[sx * 4..sx * 4 + 3]);
            out[(y * w + x) * 4 + 3] = 0xff;
        }
    }
    *picture().lock().unwrap() = out;
    *LAST_WEBCAM_FRAME.lock().unwrap() = Some(Instant::now());
}

/// The picture without a webcam: a soft blue-grey gradient.
fn placeholder() -> Vec<u8> {
    let (w, h) = (WIDTH as usize, HEIGHT as usize);
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let v = (60 + 60 * y / h + 20 * x / w) as u8;
            out[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&[v.saturating_add(30), v, v, 0xff]);
        }
    }
    out
}

/// The current picture; the placeholder again when the webcam stopped giving pictures.
fn current_picture() -> Vec<u8> {
    let stale = LAST_WEBCAM_FRAME.lock().unwrap().is_some_and(|t| t.elapsed() > Duration::from_secs(2));
    if stale {
        *LAST_WEBCAM_FRAME.lock().unwrap() = None;
        *picture().lock().unwrap() = placeholder();
        log!("mfcamera: no picture from the webcam for 2 s: placeholder picture");
    }
    picture().lock().unwrap().clone()
}

/// A Media Foundation sample of the current picture.
unsafe fn new_sample(time: i64) -> Option<P> {
    let mf = mfplat()?;
    let data = current_picture();
    unsafe {
        let mut buffer: P = std::ptr::null_mut();
        if (mf.create_memory_buffer)(data.len() as u32, &mut buffer) < 0 {
            return None;
        }
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let lock: unsafe extern "system" fn(P, *mut *mut u8, *mut u32, *mut u32) -> HRESULT = method(buffer, BUFFER_LOCK);
        if lock(buffer, &mut ptr, std::ptr::null_mut(), std::ptr::null_mut()) >= 0 {
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
            method::<unsafe extern "system" fn(P) -> HRESULT>(buffer, BUFFER_UNLOCK)(buffer);
        }
        method::<unsafe extern "system" fn(P, u32) -> HRESULT>(buffer, BUFFER_SET_CURRENT_LENGTH)(buffer, data.len() as u32);
        let mut sample: P = std::ptr::null_mut();
        if (mf.create_sample)(&mut sample) < 0 {
            release(buffer);
            return None;
        }
        method::<unsafe extern "system" fn(P, P) -> HRESULT>(sample, SAMPLE_ADD_BUFFER)(sample, buffer);
        release(buffer);
        method::<unsafe extern "system" fn(P, i64) -> HRESULT>(sample, SAMPLE_SET_TIME)(sample, time);
        method::<unsafe extern "system" fn(P, i64) -> HRESULT>(sample, SAMPLE_SET_DURATION)(sample, 333_333);
        Some(sample)
    }
}

/// The camera's one media type: RGB32, top-down.
unsafe fn new_media_type() -> Option<P> {
    let mf = mfplat()?;
    unsafe {
        let mut mt: P = std::ptr::null_mut();
        if (mf.create_media_type)(&mut mt) < 0 {
            return None;
        }
        let set_guid: unsafe extern "system" fn(P, *const GUID, *const GUID) -> HRESULT = method(mt, ATTR_SET_GUID);
        let set_u32: unsafe extern "system" fn(P, *const GUID, u32) -> HRESULT = method(mt, ATTR_SET_UINT32);
        let set_u64: unsafe extern "system" fn(P, *const GUID, u64) -> HRESULT = method(mt, ATTR_SET_UINT64);
        set_guid(mt, &MF_MT_MAJOR_TYPE, &MF_MEDIA_TYPE_VIDEO);
        set_guid(mt, &MF_MT_SUBTYPE, &MF_VIDEO_FORMAT_RGB32);
        set_u64(mt, &MF_MT_FRAME_SIZE, ((WIDTH as u64) << 32) | HEIGHT as u64);
        set_u64(mt, &MF_MT_FRAME_RATE, (30 << 32) | 1);
        set_u32(mt, &MF_MT_DEFAULT_STRIDE, WIDTH * 4);
        set_u32(mt, &MF_MT_INTERLACE_MODE, MF_VIDEO_INTERLACE_PROGRESSIVE);
        set_u32(mt, &MF_MT_ALL_SAMPLES_INDEPENDENT, 1);
        Some(mt)
    }
}

// ---------------------------------------------------------------------------------------------
// IMFActivate: IUnknown + IMFAttributes (forwarded to `attributes`) + 3 methods.

#[repr(C)]
struct Activate {
    vtable: *const usize,
    /// The real attributes store the IMFAttributes methods forward to (the thunks' `this + 1`).
    attributes: P,
}

// The forwarding thunks of IMFAttributes' slots 3 to 32: `this` replaced by the store's.
macro_rules! forward_thunks {
    ($($slot:literal => $name:ident),* $(,)?) => {
        $(
            #[cfg(target_arch = "x86")]
            core::arch::global_asm!(
                ".globl {f}",
                "{f}:",
                "mov eax, dword ptr [esp + 4]",
                "mov eax, dword ptr [eax + 4]",
                "mov dword ptr [esp + 4], eax",
                "mov ecx, dword ptr [eax]",
                concat!("jmp dword ptr [ecx + ", $slot, " * 4]"),
                f = sym $name,
            );
            #[cfg(target_arch = "x86_64")]
            core::arch::global_asm!(
                ".globl {f}",
                "{f}:",
                "mov rcx, qword ptr [rcx + 8]",
                "mov rax, qword ptr [rcx]",
                concat!("jmp qword ptr [rax + ", $slot, " * 8]"),
                f = sym $name,
            );
            unsafe extern "C" {
                fn $name();
            }
        )*
        const FORWARDS: [unsafe extern "C" fn(); 30] = [$($name),*];
    };
}

forward_thunks! {
    3 => wal_mf_fwd_3, 4 => wal_mf_fwd_4, 5 => wal_mf_fwd_5, 6 => wal_mf_fwd_6, 7 => wal_mf_fwd_7,
    8 => wal_mf_fwd_8, 9 => wal_mf_fwd_9, 10 => wal_mf_fwd_10, 11 => wal_mf_fwd_11, 12 => wal_mf_fwd_12,
    13 => wal_mf_fwd_13, 14 => wal_mf_fwd_14, 15 => wal_mf_fwd_15, 16 => wal_mf_fwd_16, 17 => wal_mf_fwd_17,
    18 => wal_mf_fwd_18, 19 => wal_mf_fwd_19, 20 => wal_mf_fwd_20, 21 => wal_mf_fwd_21, 22 => wal_mf_fwd_22,
    23 => wal_mf_fwd_23, 24 => wal_mf_fwd_24, 25 => wal_mf_fwd_25, 26 => wal_mf_fwd_26, 27 => wal_mf_fwd_27,
    28 => wal_mf_fwd_28, 29 => wal_mf_fwd_29, 30 => wal_mf_fwd_30, 31 => wal_mf_fwd_31, 32 => wal_mf_fwd_32,
}

unsafe extern "system" fn activate_qi(this: P, riid: *const GUID, out: *mut P) -> HRESULT {
    if out.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let riid = unsafe { &*riid };
    if [IID_IUNKNOWN, IID_IMF_ATTRIBUTES, IID_IMF_ACTIVATE].iter().any(|g| guid_eq(g, riid)) {
        unsafe { *out = this };
        return S_OK;
    }
    unsafe { *out = std::ptr::null_mut() };
    E_NOINTERFACE
}

// The device and its source live as long as the process: references are not counted.
unsafe extern "system" fn add_ref(_this: P) -> u32 {
    2
}
unsafe extern "system" fn release_static(_this: P) -> u32 {
    1
}

unsafe extern "system" fn activate_object(_this: P, riid: *const GUID, out: *mut P) -> HRESULT {
    if out.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let riid = unsafe { &*riid };
    if [IID_IUNKNOWN, IID_IMF_MEDIA_EVENT_GENERATOR, IID_IMF_MEDIA_SOURCE].iter().any(|g| guid_eq(g, riid)) {
        unsafe { *out = media_source() };
        log!("mfcamera: camera activated");
        return S_OK;
    }
    unsafe { *out = std::ptr::null_mut() };
    E_NOINTERFACE
}

unsafe extern "system" fn ok0(_this: P) -> HRESULT {
    S_OK
}

fn activate() -> P {
    static ACTIVATE: OnceLock<usize> = OnceLock::new();
    *ACTIVATE.get_or_init(|| {
        let mut vtable: Vec<usize> = vec![activate_qi as *const () as usize, add_ref as *const () as usize, release_static as *const () as usize];
        vtable.extend(FORWARDS.iter().map(|&f| f as *const () as usize));
        vtable.extend([activate_object as *const () as usize, ok0 as *const () as usize, ok0 as *const () as usize]);
        let vtable = Box::leak(vtable.into_boxed_slice()).as_ptr();
        let mut attributes: P = std::ptr::null_mut();
        if let Some(mf) = mfplat() {
            unsafe {
                (mf.create_attributes)(&mut attributes, 4);
                if !attributes.is_null() {
                    let set_guid: unsafe extern "system" fn(P, *const GUID, *const GUID) -> HRESULT =
                        method(attributes, ATTR_SET_GUID);
                    let set_string: unsafe extern "system" fn(P, *const GUID, *const u16) -> HRESULT =
                        method(attributes, ATTR_SET_STRING);
                    set_guid(attributes, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID);
                    set_string(attributes, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, wide("WAL Camera").as_ptr());
                    set_string(
                        attributes,
                        &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
                        wide(r"\\?\usb#vid_0000&pid_0000&mi_00#wal#{e5323777-f976-4f5b-9b55-b94699c46e44}\global").as_ptr(),
                    );
                }
            }
        }
        Box::leak(Box::new(Activate { vtable, attributes })) as *mut Activate as usize
    }) as P
}

// ---------------------------------------------------------------------------------------------
// IMFMediaSource: a stub, the reader below does the work.

unsafe extern "system" fn source_qi(this: P, riid: *const GUID, out: *mut P) -> HRESULT {
    if out.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let riid = unsafe { &*riid };
    if [IID_IUNKNOWN, IID_IMF_MEDIA_EVENT_GENERATOR, IID_IMF_MEDIA_SOURCE].iter().any(|g| guid_eq(g, riid)) {
        unsafe { *out = this };
        return S_OK;
    }
    unsafe { *out = std::ptr::null_mut() };
    E_NOINTERFACE
}
unsafe extern "system" fn notimpl1(_this: P, _a: usize) -> HRESULT {
    E_NOTIMPL
}
unsafe extern "system" fn notimpl2(_this: P, _a: usize, _b: usize) -> HRESULT {
    E_NOTIMPL
}
unsafe extern "system" fn notimpl3(_this: P, _a: usize, _b: usize, _c: usize) -> HRESULT {
    E_NOTIMPL
}
unsafe extern "system" fn queue_event(_this: P, _a: u32, _b: *const GUID, _c: HRESULT, _d: *const c_void) -> HRESULT {
    E_NOTIMPL
}
unsafe extern "system" fn source_characteristics(_this: P, out: *mut u32) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    unsafe { *out = 1 }; // MFMEDIASOURCE_IS_LIVE
    S_OK
}
unsafe extern "system" fn source_start(_this: P, _pd: P, _format: *const GUID, _position: *const c_void) -> HRESULT {
    S_OK
}

#[repr(C)]
struct Source {
    vtable: *const usize,
}

fn media_source() -> P {
    static SOURCE: OnceLock<usize> = OnceLock::new();
    *SOURCE.get_or_init(|| {
        let vtable: Vec<usize> = vec![
            source_qi as *const () as usize,
            add_ref as *const () as usize,
            release_static as *const () as usize,
            notimpl2 as *const () as usize,           // GetEvent
            notimpl2 as *const () as usize,           // BeginGetEvent
            notimpl2 as *const () as usize,           // EndGetEvent
            queue_event as *const () as usize,        // QueueEvent
            source_characteristics as *const () as usize,
            notimpl1 as *const () as usize,           // CreatePresentationDescriptor
            source_start as *const () as usize,       // Start
            ok0 as *const () as usize,                // Stop
            ok0 as *const () as usize,                // Pause
            ok0 as *const () as usize,                // Shutdown
        ];
        let vtable = Box::leak(vtable.into_boxed_slice()).as_ptr();
        Box::leak(Box::new(Source { vtable })) as *mut Source as usize
    }) as P
}

// ---------------------------------------------------------------------------------------------
// IMFSourceReader.

struct Shared {
    /// The asynchronous mode's callback (AddRef'ed), 0 in synchronous mode.
    callback: usize,
    /// Pending ReadSample requests, and flushes.
    pending: Mutex<(u32, u32)>,
    wake: Condvar,
    stop: AtomicBool,
}

#[repr(C)]
struct Reader {
    vtable: *const usize,
    refs: AtomicU32,
    shared: Arc<Shared>,
    started: Instant,
}

unsafe extern "system" fn reader_qi(this: P, riid: *const GUID, out: *mut P) -> HRESULT {
    if out.is_null() || riid.is_null() {
        return E_POINTER;
    }
    let riid = unsafe { &*riid };
    if [IID_IUNKNOWN, IID_IMF_SOURCE_READER].iter().any(|g| guid_eq(g, riid)) {
        unsafe { reader_add_ref(this) };
        unsafe { *out = this };
        return S_OK;
    }
    unsafe { *out = std::ptr::null_mut() };
    E_NOINTERFACE
}
unsafe extern "system" fn reader_add_ref(this: P) -> u32 {
    unsafe { (*(this as *const Reader)).refs.fetch_add(1, Ordering::AcqRel) + 1 }
}
unsafe extern "system" fn reader_release(this: P) -> u32 {
    let reader = this as *mut Reader;
    let left = unsafe { (*reader).refs.fetch_sub(1, Ordering::AcqRel) - 1 };
    if left == 0 {
        let reader = unsafe { Box::from_raw(reader) };
        reader.shared.stop.store(true, Ordering::Release);
        reader.shared.wake.notify_all();
        log!("mfcamera: reader released");
    }
    left
}
unsafe extern "system" fn get_stream_selection(_this: P, stream: u32, selected: *mut i32) -> HRESULT {
    if !video_stream(stream) && stream != 0xffff_fffe {
        return MF_E_INVALIDSTREAMNUMBER;
    }
    if !selected.is_null() {
        unsafe { *selected = 1 };
    }
    S_OK
}
unsafe extern "system" fn set_stream_selection(_this: P, _stream: u32, _selected: i32) -> HRESULT {
    S_OK
}
unsafe extern "system" fn get_media_type(_this: P, stream: u32, index: u32, out: *mut P) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    if !video_stream(stream) {
        return MF_E_INVALIDSTREAMNUMBER;
    }
    if index != 0 && index != 0xffff_ffff {
        return MF_E_NO_MORE_TYPES;
    }
    match unsafe { new_media_type() } {
        Some(mt) => {
            unsafe { *out = mt };
            S_OK
        }
        None => E_INVALIDARG,
    }
}
unsafe extern "system" fn get_current_media_type(this: P, stream: u32, out: *mut P) -> HRESULT {
    unsafe { get_media_type(this, stream, 0, out) }
}
unsafe extern "system" fn set_current_media_type(_this: P, _stream: u32, _reserved: *mut u32, _mt: P) -> HRESULT {
    S_OK
}
unsafe extern "system" fn set_current_position(_this: P, _format: *const GUID, _position: *const c_void) -> HRESULT {
    S_OK
}
unsafe extern "system" fn read_sample(
    this: P,
    stream: u32,
    _flags: u32,
    actual_stream: *mut u32,
    stream_flags: *mut u32,
    timestamp: *mut i64,
    sample: *mut P,
) -> HRESULT {
    let reader = unsafe { &*(this as *const Reader) };
    if !video_stream(stream) {
        return MF_E_INVALIDSTREAMNUMBER;
    }
    if reader.shared.callback != 0 {
        reader.shared.pending.lock().unwrap().0 += 1;
        reader.shared.wake.notify_all();
        return S_OK;
    }
    // synchronous: a picture now
    let time = reader.started.elapsed().as_nanos() as i64 / 100;
    unsafe {
        if !actual_stream.is_null() {
            *actual_stream = 0;
        }
        if !stream_flags.is_null() {
            *stream_flags = 0;
        }
        if !timestamp.is_null() {
            *timestamp = time;
        }
        if !sample.is_null() {
            *sample = new_sample(time).unwrap_or(std::ptr::null_mut());
        }
    }
    S_OK
}
unsafe extern "system" fn flush(this: P, _stream: u32) -> HRESULT {
    let reader = unsafe { &*(this as *const Reader) };
    if reader.shared.callback != 0 {
        let mut pending = reader.shared.pending.lock().unwrap();
        pending.0 = 0;
        pending.1 += 1;
        reader.shared.wake.notify_all();
    }
    S_OK
}
unsafe extern "system" fn get_service_for_stream(_this: P, _stream: u32, _service: *const GUID, _riid: *const GUID, out: *mut P) -> HRESULT {
    if !out.is_null() {
        unsafe { *out = std::ptr::null_mut() };
    }
    E_NOTIMPL
}

/// The asynchronous mode's worker: one OnReadSample per ReadSample, a frame interval apart.
fn reader_worker(shared: Arc<Shared>, started: Instant) {
    let callback = shared.callback as P;
    let on_read: unsafe extern "system" fn(P, HRESULT, u32, u32, i64, P) -> HRESULT =
        unsafe { method(callback, CALLBACK_ON_READ_SAMPLE) };
    let on_flush: unsafe extern "system" fn(P, u32) -> HRESULT = unsafe { method(callback, CALLBACK_ON_FLUSH) };
    let mut next = Instant::now();
    let mut delivered = 0u64;
    loop {
        let (reads, flushes) = {
            let mut pending = shared.pending.lock().unwrap();
            while pending.0 == 0 && pending.1 == 0 && !shared.stop.load(Ordering::Acquire) {
                pending = shared.wake.wait(pending).unwrap();
            }
            if shared.stop.load(Ordering::Acquire) {
                break;
            }
            let taken = *pending;
            pending.1 = 0;
            if taken.0 > 0 {
                pending.0 -= 1;
            }
            taken
        };
        for _ in 0..flushes {
            unsafe { on_flush(callback, 0) };
        }
        if reads == 0 {
            continue;
        }
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        }
        next = Instant::now().max(next) + FRAME_INTERVAL;
        let time = started.elapsed().as_nanos() as i64 / 100;
        let sample = unsafe { new_sample(time) };
        unsafe { on_read(callback, S_OK, 0, 0, time, sample.unwrap_or(std::ptr::null_mut())) };
        if let Some(sample) = sample {
            unsafe { release(sample) };
        }
        delivered += 1;
        if delivered == 1 {
            log!("mfcamera: first picture delivered");
        }
    }
    unsafe { release(callback) };
}

fn new_reader(callback: P) -> P {
    static VTABLE: OnceLock<usize> = OnceLock::new();
    let vtable = *VTABLE.get_or_init(|| {
        let vtable: Vec<usize> = vec![
            reader_qi as *const () as usize,
            reader_add_ref as *const () as usize,
            reader_release as *const () as usize,
            get_stream_selection as *const () as usize,
            set_stream_selection as *const () as usize,
            get_media_type as *const () as usize,
            get_current_media_type as *const () as usize,
            set_current_media_type as *const () as usize,
            set_current_position as *const () as usize,
            read_sample as *const () as usize,
            flush as *const () as usize,
            get_service_for_stream as *const () as usize,
            notimpl3 as *const () as usize, // GetPresentationAttribute
        ];
        Box::leak(vtable.into_boxed_slice()).as_ptr() as usize
    }) as *const usize;
    let shared = Arc::new(Shared {
        callback: callback as usize,
        pending: Mutex::new((0, 0)),
        wake: Condvar::new(),
        stop: AtomicBool::new(false),
    });
    let started = Instant::now();
    if !callback.is_null() {
        let shared = shared.clone();
        std::thread::spawn(move || reader_worker(shared, started));
    }
    Box::into_raw(Box::new(Reader { vtable, refs: AtomicU32::new(1), shared, started })) as P
}

// ---------------------------------------------------------------------------------------------
// The hooks.

static ORIG_ENUM: AtomicUsize = AtomicUsize::new(0);
static ORIG_CREATE_READER: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn enum_device_sources(attributes: P, sources: *mut *mut P, count: *mut u32) -> HRESULT {
    if !attributes.is_null() && !sources.is_null() && !count.is_null() {
        let mut kind = GUID::from_u128(0);
        let get_guid: unsafe extern "system" fn(P, *const GUID, *mut GUID) -> HRESULT =
            unsafe { method(attributes, ATTR_GET_GUID) };
        if unsafe { get_guid(attributes, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &mut kind) } >= 0
            && guid_eq(&kind, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)
        {
            let list = unsafe { CoTaskMemAlloc(std::mem::size_of::<P>()) } as *mut P;
            if list.is_null() {
                return 0x8007_000e_u32 as i32; // E_OUTOFMEMORY
            }
            unsafe {
                *list = activate();
                *sources = list;
                *count = 1;
            }
            static LOGGED: AtomicBool = AtomicBool::new(false);
            if !LOGGED.swap(true, Ordering::Relaxed) {
                log!("mfcamera: video capture devices asked: the camera");
            }
            return S_OK;
        }
    }
    let original = ORIG_ENUM.load(Ordering::Relaxed);
    if original == 0 {
        return E_NOTIMPL;
    }
    let original: unsafe extern "system" fn(P, *mut *mut P, *mut u32) -> HRESULT = unsafe { std::mem::transmute(original) };
    unsafe { original(attributes, sources, count) }
}

unsafe extern "system" fn create_source_reader(source: P, attributes: P, out: *mut P) -> HRESULT {
    if source == media_source() {
        if out.is_null() {
            return E_POINTER;
        }
        let mut callback: P = std::ptr::null_mut();
        if !attributes.is_null() {
            let get_unknown: unsafe extern "system" fn(P, *const GUID, *const GUID, *mut P) -> HRESULT =
                unsafe { method(attributes, ATTR_GET_UNKNOWN) };
            if unsafe { get_unknown(attributes, &MF_SOURCE_READER_ASYNC_CALLBACK, &IID_IMF_SOURCE_READER_CALLBACK, &mut callback) } < 0 {
                callback = std::ptr::null_mut();
            }
        }
        unsafe { *out = new_reader(callback) };
        log!("mfcamera: source reader ({})", if callback.is_null() { "synchronous" } else { "asynchronous" });
        return S_OK;
    }
    let original = ORIG_CREATE_READER.load(Ordering::Relaxed);
    if original == 0 {
        return E_NOTIMPL;
    }
    let original: unsafe extern "system" fn(P, P, *mut P) -> HRESULT = unsafe { std::mem::transmute(original) };
    unsafe { original(source, attributes, out) }
}

/// Installs the camera in the game executable's imports, and starts the webcam's capture.
pub fn init() {
    unsafe {
        let enumerate = iat::hook("MF.dll", "MFEnumDeviceSources", enum_device_sources as *const () as usize);
        if let Some(original) = enumerate {
            ORIG_ENUM.store(original, Ordering::Relaxed);
        }
        let reader = iat::hook("MFReadWrite.dll", "MFCreateSourceReaderFromMediaSource", create_source_reader as *const () as usize);
        if let Some(original) = reader {
            ORIG_CREATE_READER.store(original, Ordering::Relaxed);
        }
        log!(
            "mfcamera: {}",
            if enumerate.is_some() && reader.is_some() { "Media Foundation camera installed" } else { "MFEnumDeviceSources / MFCreateSourceReaderFromMediaSource not imported" }
        );
    }
    crate::mfcamera_dshow::start();
}
