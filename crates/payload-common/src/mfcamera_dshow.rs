//! The webcam behind [`crate::mfcamera`]'s camera, through Wine's DirectShow capture (qcap's
//! v4l2 source, which Wine has, unlike Media Foundation capture).
//!
//! A thread builds the graph: the first video input device not a Sinden lightgun's camera
//! (held by the Sinden software: no frames), a Sample Grabber asking RGB32 (DirectShow inserts
//! a converter), a Null Renderer (`ICaptureGraphBuilder2::RenderStream`, capture pin), then
//! runs it. Each frame (`ISampleGrabberCB::BufferCB`) becomes the camera's picture
//! ([`crate::mfcamera::webcam_frame`]). No webcam, or no frames: the placeholder picture stays.
//! `WAL_MFCAMERA_WEBCAM=0`: the webcam is never opened.

use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

use windows_sys::core::GUID;

use crate::log;

type P = *mut c_void;
type HRESULT = i32;

const S_OK: HRESULT = 0;
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
const CLSCTX_INPROC_SERVER: u32 = 1;
const COINIT_MULTITHREADED: u32 = 0;

const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const CLSID_SYSTEM_DEVICE_ENUM: GUID = GUID::from_u128(0x62be5d10_60eb_11d0_bd3b_00a0c911ce86);
const IID_ICREATE_DEV_ENUM: GUID = GUID::from_u128(0x29840822_5b84_11d0_bd3b_00a0c911ce86);
const CLSID_VIDEO_INPUT_DEVICE_CATEGORY: GUID = GUID::from_u128(0x860bb310_5d01_11d0_bd3b_00a0c911ce86);
const IID_IPROPERTY_BAG: GUID = GUID::from_u128(0x55272a00_42cb_11ce_8135_00aa004bb851);
const IID_IBASE_FILTER: GUID = GUID::from_u128(0x56a86895_0ad4_11ce_b03a_0020af0ba770);
const CLSID_FILTER_GRAPH: GUID = GUID::from_u128(0xe436ebb3_524f_11ce_9f53_0020af0ba770);
const IID_IGRAPH_BUILDER: GUID = GUID::from_u128(0x56a868a9_0ad4_11ce_b03a_0020af0ba770);
const CLSID_CAPTURE_GRAPH_BUILDER2: GUID = GUID::from_u128(0xbf87b6e1_8c27_11d0_b3f0_00aa003761c5);
const IID_ICAPTURE_GRAPH_BUILDER2: GUID = GUID::from_u128(0x93e5a4e0_2d50_11d2_abfa_00a0c9c6e38d);
const CLSID_SAMPLE_GRABBER: GUID = GUID::from_u128(0xc1f400a0_3f08_11d3_9f0b_006008039e37);
const IID_ISAMPLE_GRABBER: GUID = GUID::from_u128(0x6b652fff_11fe_4fce_92ad_0266b5d7c78f);
const IID_ISAMPLE_GRABBER_CB: GUID = GUID::from_u128(0x0579154a_2b53_4994_b0d0_e773148eff85);
const CLSID_NULL_RENDERER: GUID = GUID::from_u128(0xc1f400a4_3f08_11d3_9f0b_006008039e37);
const IID_IMEDIA_CONTROL: GUID = GUID::from_u128(0x56a868b1_0ad4_11ce_b03a_0020af0ba770);
const PIN_CATEGORY_CAPTURE: GUID = GUID::from_u128(0xfb6c4281_0353_11d1_905f_0000c0cc16ba);
const MEDIATYPE_VIDEO: GUID = GUID::from_u128(0x73646976_0000_0010_8000_00aa00389b71);
const MEDIASUBTYPE_RGB32: GUID = GUID::from_u128(0xe436eb7e_524f_11ce_9f53_0020af0ba770);
const FORMAT_VIDEO_INFO: GUID = GUID::from_u128(0x05589f80_c356_11ce_bf01_00aa0055595a);

// vtable slots
const QUERY_INTERFACE: usize = 0;
const RELEASE: usize = 2;
const CREATE_CLASS_ENUMERATOR: usize = 3;
const ENUM_NEXT: usize = 3;
const MONIKER_BIND_TO_OBJECT: usize = 8;
const MONIKER_BIND_TO_STORAGE: usize = 9;
const BAG_READ: usize = 3;
const GRAPH_ADD_FILTER: usize = 3;
const CAPTURE_SET_FILTERGRAPH: usize = 3;
const CAPTURE_RENDER_STREAM: usize = 7;
const GRABBER_SET_ONE_SHOT: usize = 3;
const GRABBER_SET_MEDIA_TYPE: usize = 4;
const GRABBER_GET_CONNECTED_MEDIA_TYPE: usize = 5;
const GRABBER_SET_BUFFER_SAMPLES: usize = 6;
const GRABBER_SET_CALLBACK: usize = 9;
const CONTROL_RUN: usize = 7;

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: P, flags: u32) -> HRESULT;
    fn CoCreateInstance(clsid: *const GUID, outer: P, context: u32, iid: *const GUID, out: *mut P) -> HRESULT;
    fn CoTaskMemFree(p: P);
}

#[link(name = "oleaut32")]
unsafe extern "system" {
    fn VariantClear(var: *mut Variant) -> HRESULT;
}

#[repr(C)]
struct Variant {
    vt: u16,
    reserved: [u16; 3],
    value: *const u16,
    extra: usize,
}

#[repr(C)]
struct AmMediaType {
    majortype: GUID,
    subtype: GUID,
    fixed_size_samples: i32,
    temporal_compression: i32,
    sample_size: u32,
    formattype: GUID,
    unk: P,
    format_size: u32,
    format: *mut u8,
}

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

unsafe fn query(obj: P, iid: &GUID) -> P {
    let mut out: P = std::ptr::null_mut();
    unsafe { method::<unsafe extern "system" fn(P, *const GUID, *mut P) -> HRESULT>(obj, QUERY_INTERFACE)(obj, iid, &mut out) };
    out
}

unsafe fn create(clsid: &GUID, iid: &GUID) -> P {
    let mut out: P = std::ptr::null_mut();
    if unsafe { CoCreateInstance(clsid, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, iid, &mut out) } < 0 {
        return std::ptr::null_mut();
    }
    out
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A moniker's `FriendlyName`.
unsafe fn friendly_name(moniker: P) -> String {
    unsafe {
        let mut bag: P = std::ptr::null_mut();
        let bind: unsafe extern "system" fn(P, P, P, *const GUID, *mut P) -> HRESULT = method(moniker, MONIKER_BIND_TO_STORAGE);
        if bind(moniker, std::ptr::null_mut(), std::ptr::null_mut(), &IID_IPROPERTY_BAG, &mut bag) < 0 || bag.is_null() {
            return String::new();
        }
        let mut var = Variant { vt: 0, reserved: [0; 3], value: std::ptr::null(), extra: 0 };
        let read: unsafe extern "system" fn(P, *const u16, *mut Variant, P) -> HRESULT = method(bag, BAG_READ);
        let mut name = String::new();
        if read(bag, wide("FriendlyName").as_ptr(), &mut var, std::ptr::null_mut()) >= 0 && var.vt == 8 && !var.value.is_null() {
            let mut len = 0;
            while *var.value.add(len) != 0 {
                len += 1;
            }
            name = String::from_utf16_lossy(std::slice::from_raw_parts(var.value, len));
        }
        VariantClear(&mut var);
        release(bag);
        name
    }
}

/// The first webcam's capture filter and name, Sinden cameras skipped.
unsafe fn webcam_filter() -> Option<(P, String)> {
    unsafe {
        let dev_enum = create(&CLSID_SYSTEM_DEVICE_ENUM, &IID_ICREATE_DEV_ENUM);
        if dev_enum.is_null() {
            return None;
        }
        let mut monikers: P = std::ptr::null_mut();
        let create_enum: unsafe extern "system" fn(P, *const GUID, *mut P, u32) -> HRESULT = method(dev_enum, CREATE_CLASS_ENUMERATOR);
        let hr = create_enum(dev_enum, &CLSID_VIDEO_INPUT_DEVICE_CATEGORY, &mut monikers, 0);
        release(dev_enum);
        if hr != S_OK || monikers.is_null() {
            return None;
        }
        let next: unsafe extern "system" fn(P, u32, *mut P, *mut u32) -> HRESULT = method(monikers, ENUM_NEXT);
        let mut found = None;
        loop {
            let mut moniker: P = std::ptr::null_mut();
            let mut fetched = 0;
            if next(monikers, 1, &mut moniker, &mut fetched) != S_OK || moniker.is_null() {
                break;
            }
            let name = friendly_name(moniker);
            if name.to_ascii_lowercase().contains("sinden") {
                log!("mfcamera: webcam {name:?} skipped (a Sinden lightgun's)");
                release(moniker);
                continue;
            }
            let mut filter: P = std::ptr::null_mut();
            let bind: unsafe extern "system" fn(P, P, P, *const GUID, *mut P) -> HRESULT = method(moniker, MONIKER_BIND_TO_OBJECT);
            let hr = bind(moniker, std::ptr::null_mut(), std::ptr::null_mut(), &IID_IBASE_FILTER, &mut filter);
            release(moniker);
            if hr >= 0 && !filter.is_null() {
                found = Some((filter, name));
                break;
            }
            log!("mfcamera: webcam {name:?} not opened ({hr:#x})");
        }
        release(monikers);
        found
    }
}

// The Sample Grabber's callback: a static object.
static FRAME_WIDTH: AtomicI32 = AtomicI32::new(0);
static FRAME_HEIGHT: AtomicI32 = AtomicI32::new(0);
static FRAMES: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn cb_qi(this: P, riid: *const GUID, out: *mut P) -> HRESULT {
    let riid = unsafe { &*riid };
    let eq = |g: &GUID| g.data1 == riid.data1 && g.data2 == riid.data2 && g.data3 == riid.data3 && g.data4 == riid.data4;
    if eq(&IID_IUNKNOWN) || eq(&IID_ISAMPLE_GRABBER_CB) {
        unsafe { *out = this };
        return S_OK;
    }
    unsafe { *out = std::ptr::null_mut() };
    E_NOINTERFACE
}
unsafe extern "system" fn cb_ref(_this: P) -> u32 {
    1
}
unsafe extern "system" fn cb_sample(_this: P, _time: f64, _sample: P) -> HRESULT {
    S_OK
}
unsafe extern "system" fn cb_buffer(_this: P, _time: f64, buffer: *const u8, len: i32) -> HRESULT {
    let (w, h) = (FRAME_WIDTH.load(Ordering::Relaxed), FRAME_HEIGHT.load(Ordering::Relaxed));
    if buffer.is_null() || w <= 0 || h == 0 || len <= 0 {
        return S_OK;
    }
    let (width, height) = (w as usize, h.unsigned_abs() as usize);
    let stride = width * 4;
    if (len as usize) < stride * height {
        return S_OK;
    }
    let data = unsafe { std::slice::from_raw_parts(buffer, stride * height) };
    // RGB32 DIBs are bottom-up unless their height is negative
    crate::mfcamera::webcam_frame(data, width, height, stride, h > 0);
    if FRAMES.fetch_add(1, Ordering::Relaxed) == 0 {
        log!("mfcamera: first webcam picture ({width}x{height})");
    }
    S_OK
}

#[repr(C)]
struct Callback {
    vtable: *const usize,
}
unsafe impl Sync for Callback {}
struct VTable([usize; 5]);
unsafe impl Sync for VTable {}

static CALLBACK_VTABLE: std::sync::OnceLock<VTable> = std::sync::OnceLock::new();

/// Builds and runs the capture graph; `None` when a step fails (logged).
unsafe fn run_graph() -> Option<()> {
    unsafe {
        let (source, name) = match webcam_filter() {
            Some(found) => found,
            None => {
                log!("mfcamera: no webcam: placeholder picture");
                return None;
            }
        };
        let graph = create(&CLSID_FILTER_GRAPH, &IID_IGRAPH_BUILDER);
        let builder = create(&CLSID_CAPTURE_GRAPH_BUILDER2, &IID_ICAPTURE_GRAPH_BUILDER2);
        let grabber_filter = create(&CLSID_SAMPLE_GRABBER, &IID_IBASE_FILTER);
        let renderer = create(&CLSID_NULL_RENDERER, &IID_IBASE_FILTER);
        if graph.is_null() || builder.is_null() || grabber_filter.is_null() || renderer.is_null() {
            log!("mfcamera: DirectShow capture objects missing: placeholder picture");
            return None;
        }
        let grabber = query(grabber_filter, &IID_ISAMPLE_GRABBER);
        if grabber.is_null() {
            log!("mfcamera: no ISampleGrabber: placeholder picture");
            return None;
        }
        method::<unsafe extern "system" fn(P, P) -> HRESULT>(builder, CAPTURE_SET_FILTERGRAPH)(builder, graph);
        let add: unsafe extern "system" fn(P, P, *const u16) -> HRESULT = method(graph, GRAPH_ADD_FILTER);
        add(graph, source, wide("Webcam").as_ptr());
        add(graph, grabber_filter, wide("Grabber").as_ptr());
        add(graph, renderer, wide("Null").as_ptr());

        let mut wanted: AmMediaType = std::mem::zeroed();
        wanted.majortype = MEDIATYPE_VIDEO;
        wanted.subtype = MEDIASUBTYPE_RGB32;
        wanted.formattype = FORMAT_VIDEO_INFO;
        method::<unsafe extern "system" fn(P, *const AmMediaType) -> HRESULT>(grabber, GRABBER_SET_MEDIA_TYPE)(grabber, &wanted);
        method::<unsafe extern "system" fn(P, i32) -> HRESULT>(grabber, GRABBER_SET_ONE_SHOT)(grabber, 0);
        method::<unsafe extern "system" fn(P, i32) -> HRESULT>(grabber, GRABBER_SET_BUFFER_SAMPLES)(grabber, 0);

        let render: unsafe extern "system" fn(P, *const GUID, *const GUID, P, P, P) -> HRESULT = method(builder, CAPTURE_RENDER_STREAM);
        let hr = render(builder, &PIN_CATEGORY_CAPTURE, &MEDIATYPE_VIDEO, source, grabber_filter, renderer);
        if hr < 0 {
            log!("mfcamera: webcam {name:?}: capture graph not built ({hr:#x}): placeholder picture");
            return None;
        }
        let mut connected: AmMediaType = std::mem::zeroed();
        if method::<unsafe extern "system" fn(P, *mut AmMediaType) -> HRESULT>(grabber, GRABBER_GET_CONNECTED_MEDIA_TYPE)(grabber, &mut connected) >= 0 {
            if connected.format_size >= 88 && !connected.format.is_null() {
                // VIDEOINFOHEADER: bmiHeader at 48, biWidth at 52, biHeight at 56
                FRAME_WIDTH.store(std::ptr::read_unaligned(connected.format.add(52) as *const i32), Ordering::Relaxed);
                FRAME_HEIGHT.store(std::ptr::read_unaligned(connected.format.add(56) as *const i32), Ordering::Relaxed);
                CoTaskMemFree(connected.format.cast());
            }
            release(connected.unk);
        }
        let vtable = CALLBACK_VTABLE.get_or_init(|| {
            VTable([cb_qi as *const () as usize, cb_ref as *const () as usize, cb_ref as *const () as usize, cb_sample as *const () as usize, cb_buffer as *const () as usize])
        });
        let callback: &'static Callback = Box::leak(Box::new(Callback { vtable: vtable.0.as_ptr() }));
        method::<unsafe extern "system" fn(P, *const Callback, i32) -> HRESULT>(grabber, GRABBER_SET_CALLBACK)(grabber, callback, 1);

        let control = query(graph, &IID_IMEDIA_CONTROL);
        if control.is_null() {
            log!("mfcamera: no IMediaControl: placeholder picture");
            return None;
        }
        let hr = method::<unsafe extern "system" fn(P) -> HRESULT>(control, CONTROL_RUN)(control);
        log!(
            "mfcamera: webcam {name:?} ({}x{}) {}",
            FRAME_WIDTH.load(Ordering::Relaxed),
            FRAME_HEIGHT.load(Ordering::Relaxed).abs(),
            if hr >= 0 { "capturing".to_string() } else { format!("not started ({hr:#x})") }
        );
        // the graph runs as long as the game: its objects are kept
        Some(())
    }
}

/// Starts the webcam's capture in the background.
pub fn start() {
    if std::env::var("WAL_MFCAMERA_WEBCAM").is_ok_and(|v| v.trim() == "0") {
        return log!("mfcamera: webcam off (WAL_MFCAMERA_WEBCAM=0): placeholder picture");
    }
    std::thread::spawn(|| unsafe {
        CoInitializeEx(std::ptr::null_mut(), COINIT_MULTITHREADED);
        if run_graph().is_some() {
            // keep the apartment (and the graph's threads) alive
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
    });
}
