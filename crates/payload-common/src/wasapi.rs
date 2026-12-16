//! `WAL_WASAPI_SHARED=1`: a game's exclusive-mode WASAPI stream played in shared mode.
//! winepulse.drv has no exclusive mode (`IAudioClient::Initialize` fails, the game is silent:
//! Bishi Bashi Channel). As spice2x's `-wasapishared` (the open-source reference):
//!
//! * `IsFormatSupported` in exclusive mode: yes for PCM / float (the shared engine converts).
//! * `Initialize` exclusive: shared, periodicity 0, `AUTOCONVERTPCM | SRC_DEFAULT_QUALITY`.
//! * `GetBufferSize`: one device period (what an exclusive event-driven game fills per event).
//! * The game's `GetBuffer` / `ReleaseBuffer` write into a FIFO, given to the device as its
//!   shared buffer has room (a full-buffer write would fail with AUDCLNT_E_BUFFER_TOO_LARGE),
//!   also at each `GetCurrentPadding` (a game polling the padding without an event, CHUNITHM's
//!   CRI ADX2, writes only when it is below the buffer: else the FIFO stayed full, silence).
//!
//! * 24 valid bits in 32-bit words: opened as 32-bit PCM (winepulse plays them as s24-32le, the
//!   low bits: loud and distorted; Windows' samples are in the high bits).
//!
//! `WAL_WASAPI_STEREO=1`: the device's mix format given to the game as stereo (`GetMixFormat`),
//! its shared streams converted by Windows' engine (`AUTOCONVERTPCM`). Pokkén Tournament plays a
//! movie's sound only on a device with the movie's channels (2): on a Windows PC with a 5.1 /
//! 7.1 output it never started the sound, the movie's decoder waited for room in its full
//! sound queue, the attract movies stayed black. winepulse's mix format is stereo already.
//!
//! `WAL_WASAPI_DEBUG=1`: the stream's calls (buffer size, render client, start, event) and each
//! second's released frames in the payload log.
//!
//! Wine's IAudioClient and IAudioRenderClient vtables are shared by all its streams: patched
//! once, on the game's first device (`CoCreateInstance(MMDeviceEnumerator)` ->
//! `GetDefaultAudioEndpoint` -> `Activate(IAudioClient)` -> `GetService(IAudioRenderClient)`);
//! only the redirected streams are handled differently.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};

use crate::{iat, log};

type P = *mut c_void;
type Guid = windows_sys::core::GUID;

const CLSID_MM_DEVICE_ENUMERATOR: Guid = Guid::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const IID_IAUDIO_CLIENT: Guid = Guid::from_u128(0x1cb9ad4c_dbfa_4c32_b178_c2f568a703b2);
const IID_IAUDIO_RENDER_CLIENT: Guid = Guid::from_u128(0xf294acfc_3146_4483_a7bf_addca7c260e2);

const SHAREMODE_SHARED: i32 = 0;
const SHAREMODE_EXCLUSIVE: i32 = 1;
const STREAMFLAGS_AUTOCONVERTPCM: u32 = 0x8000_0000;
const STREAMFLAGS_SRC_DEFAULT_QUALITY: u32 = 0x0800_0000;
const BUFFERFLAGS_SILENT: u32 = 0x2;
const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xfffe;

/// `WAL_WASAPI_DEBUG` (read once: the stream's calls run many times a second).
fn debug() -> bool {
    static DEBUG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DEBUG.get_or_init(|| std::env::var("WAL_WASAPI_DEBUG").is_ok())
}

/// `WAL_WASAPI_SHARED`: exclusive streams redirected (set by [`init`]).
static SHARED: AtomicBool = AtomicBool::new(false);
/// `WAL_WASAPI_STEREO`: a stereo mix format (set by [`init`]).
static STEREO: AtomicBool = AtomicBool::new(false);

fn same(a: &Guid, b: &Guid) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

#[repr(C)]
struct WaveFormat {
    tag: u16,
    channels: u16,
    rate: u32,
    bytes_per_sec: u32,
    block_align: u16,
    bits: u16,
    extra: u16,
}

/// PCM or float (the shared engine's converter takes those, not a bitstream).
unsafe fn pcm_or_float(fmt: *const WaveFormat) -> bool {
    let Some(f) = (unsafe { fmt.as_ref() }) else { return false };
    match f.tag {
        WAVE_FORMAT_PCM | WAVE_FORMAT_IEEE_FLOAT => true,
        // WAVEFORMATEXTENSIBLE: the sub-format's first u32 (PCM 1, float 3) after 22 bytes
        WAVE_FORMAT_EXTENSIBLE if f.extra >= 22 => {
            let sub = unsafe { std::ptr::read_unaligned((fmt as *const u8).add(18 + 6) as *const u32) };
            sub == 1 || sub == 3
        }
        _ => false,
    }
}

/// A stream moved from exclusive to shared mode.
struct Stream {
    frame_bytes: usize,
    rate: u32,
    /// The buffer size reported to the game (one device period), 0 until asked.
    reported: u32,
    /// The device's real buffer size.
    device_frames: u32,
    fifo: Vec<u8>,
    /// Where the game's current `GetBuffer` writes in the FIFO.
    pending: usize,
}

/// Redirected streams by IAudioClient.
static STREAMS: Mutex<Option<HashMap<usize, Stream>>> = Mutex::new(None);
/// The IAudioClient of each IAudioRenderClient handed out for a redirected stream.
static RENDERS: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);

fn with_stream<R>(client: usize, f: impl FnOnce(&mut Stream) -> R) -> Option<R> {
    STREAMS.lock().unwrap().as_mut()?.get_mut(&client).map(f)
}

fn client_of(render: usize) -> Option<usize> {
    RENDERS.lock().unwrap().as_ref()?.get(&render).copied()
}

/// The render client of a redirected stream.
fn render_of(client: usize) -> Option<usize> {
    RENDERS.lock().unwrap().as_ref()?.iter().find(|&(_, &c)| c == client).map(|(&r, _)| r)
}

/// Original functions: CoCreateInstance, GetDefaultAudioEndpoint, Activate, then the
/// IAudioClient methods at 16 + their vtable index (3..=14), the render client's GetBuffer and
/// ReleaseBuffer.
static ORIG: [AtomicUsize; 40] = [const { AtomicUsize::new(0) }; 40];
const CO_CREATE: usize = 0;
const GET_ENDPOINT: usize = 1;
const ACTIVATE: usize = 2;
const CLIENT: usize = 16;
const GET_BUFFER: usize = 32;
const RELEASE_BUFFER: usize = 33;

fn orig(i: usize) -> usize {
    ORIG[i].load(Ordering::Relaxed)
}

/// Points vtable entry `index` of `object` at `f`, the original kept in `ORIG[slot]` (once).
unsafe fn patch(object: P, index: usize, f: usize, slot: usize) {
    if object.is_null() || orig(slot) != 0 {
        return;
    }
    let vtable = unsafe { *(object as *const *mut usize) };
    let entry = unsafe { vtable.add(index) };
    let mut old = 0;
    unsafe {
        if VirtualProtect(entry.cast(), size_of::<usize>(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return;
        }
        ORIG[slot].store(*entry, Ordering::Relaxed);
        *entry = f;
        VirtualProtect(entry.cast(), size_of::<usize>(), old, &mut old);
    }
}

pub fn init() {
    let on = |name| std::env::var(name).is_ok_and(|v| v.trim() == "1");
    let (shared, stereo) = (on("WAL_WASAPI_SHARED"), on("WAL_WASAPI_STEREO"));
    if !shared && !stereo {
        return;
    }
    SHARED.store(shared, Ordering::Relaxed);
    STEREO.store(stereo, Ordering::Relaxed);
    *STREAMS.lock().unwrap() = Some(HashMap::new());
    *RENDERS.lock().unwrap() = Some(HashMap::new());
    // combase.dll's: executables with rebuilt imports (SEGAguide's unpacked CHUNITHM CRYSTAL PLUS)
    let hooked = unsafe { iat::hook("ole32.dll", "CoCreateInstance", co_create_instance as *const () as usize) }
        .or_else(|| unsafe { iat::hook("combase.dll", "CoCreateInstance", co_create_instance as *const () as usize) });
    match hooked {
        Some(o) => {
            ORIG[CO_CREATE].store(o, Ordering::Relaxed);
            if shared {
                log!("wasapi: exclusive mode streams played in shared mode");
            }
            if stereo {
                log!("wasapi: stereo mix format");
            }
        }
        None => log!("wasapi: CoCreateInstance import not found, streams kept"),
    }
}

unsafe extern "system" fn co_create_instance(clsid: *const Guid, outer: P, ctx: u32, iid: *const Guid, out: *mut P) -> i32 {
    let original: unsafe extern "system" fn(*const Guid, P, u32, *const Guid, *mut P) -> i32 = unsafe { std::mem::transmute(orig(CO_CREATE)) };
    let hr = unsafe { original(clsid, outer, ctx, iid, out) };
    if hr >= 0 && !clsid.is_null() && same(unsafe { &*clsid }, &CLSID_MM_DEVICE_ENUMERATOR) && !out.is_null() {
        // IMMDeviceEnumerator::GetDefaultAudioEndpoint
        unsafe { patch(*out, 4, get_default_audio_endpoint as *const () as usize, GET_ENDPOINT) };
    }
    hr
}

unsafe extern "system" fn get_default_audio_endpoint(this: P, flow: i32, role: i32, out: *mut P) -> i32 {
    let original: unsafe extern "system" fn(P, i32, i32, *mut P) -> i32 = unsafe { std::mem::transmute(orig(GET_ENDPOINT)) };
    let hr = unsafe { original(this, flow, role, out) };
    if hr >= 0 && !out.is_null() {
        // IMMDevice::Activate
        unsafe { patch(*out, 3, activate as *const () as usize, ACTIVATE) };
    }
    hr
}

unsafe extern "system" fn activate(this: P, iid: *const Guid, ctx: u32, params: P, out: *mut P) -> i32 {
    let original: unsafe extern "system" fn(P, *const Guid, u32, P, *mut P) -> i32 = unsafe { std::mem::transmute(orig(ACTIVATE)) };
    let hr = unsafe { original(this, iid, ctx, params, out) };
    if hr >= 0 && !iid.is_null() && same(unsafe { &*iid }, &IID_IAUDIO_CLIENT) && !out.is_null() {
        let client = unsafe { *out };
        unsafe {
            patch(client, 3, initialize as *const () as usize, CLIENT + 3);
            patch(client, 4, get_buffer_size as *const () as usize, CLIENT + 4);
            patch(client, 6, get_current_padding as *const () as usize, CLIENT + 6);
            patch(client, 7, is_format_supported as *const () as usize, CLIENT + 7);
            patch(client, 14, get_service as *const () as usize, CLIENT + 14);
            if STEREO.load(Ordering::Relaxed) {
                patch(client, 8, get_mix_format as *const () as usize, CLIENT + 8);
            }
            if debug() {
                patch(client, 10, debug_start as *const () as usize, CLIENT + 10);
                patch(client, 13, debug_set_event as *const () as usize, CLIENT + 13);
            }
        }
    }
    hr
}

unsafe extern "system" fn is_format_supported(this: P, mode: i32, fmt: *const WaveFormat, closest: *mut P) -> i32 {
    let redirected = mode == SHAREMODE_EXCLUSIVE && SHARED.load(Ordering::Relaxed);
    let converted = mode == SHAREMODE_SHARED && STEREO.load(Ordering::Relaxed);
    if (redirected || converted) && unsafe { pcm_or_float(fmt) } {
        if !closest.is_null() {
            unsafe { *closest = std::ptr::null_mut() };
        }
        return 0;
    }
    let original: unsafe extern "system" fn(P, i32, *const WaveFormat, *mut P) -> i32 = unsafe { std::mem::transmute(orig(CLIENT + 7)) };
    unsafe { original(this, mode, fmt, closest) }
}

unsafe extern "system" fn initialize(this: P, mode: i32, flags: u32, duration: i64, period: i64, fmt: *const WaveFormat, session: *const Guid) -> i32 {
    let original: unsafe extern "system" fn(P, i32, u32, i64, i64, *const WaveFormat, *const Guid) -> i32 =
        unsafe { std::mem::transmute(orig(CLIENT + 3)) };
    if mode == SHAREMODE_SHARED && STEREO.load(Ordering::Relaxed) && unsafe { pcm_or_float(fmt) } {
        // the stereo mix format (or any other PCM / float one) converted to the device's
        let flags = flags | STREAMFLAGS_AUTOCONVERTPCM | STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let hr = unsafe { original(this, mode, flags, duration, period, fmt, session) };
        let f = unsafe { &*fmt };
        log!("wasapi: shared stream ({} Hz, {} channels, {} bits) converted: {hr:#x}", f.rate, f.channels, f.bits);
        return hr;
    }
    if mode != SHAREMODE_EXCLUSIVE || !SHARED.load(Ordering::Relaxed) || !unsafe { pcm_or_float(fmt) } {
        return unsafe { original(this, mode, flags, duration, period, fmt, session) };
    }
    let flags = flags | STREAMFLAGS_AUTOCONVERTPCM | STREAMFLAGS_SRC_DEFAULT_QUALITY;
    // 24 valid bits in 32-bit words (CHUNITHM's CRI ADX2): Windows puts them in the words' high
    // bits, winepulse plays the format as PulseAudio's s24-32le (the low bits: each sample 256
    // times too loud, wrapped, distorted). The same words as 32-bit PCM.
    let mut whole = [0u8; 40];
    let mut fmt = fmt;
    let f = unsafe { &*fmt };
    if f.tag == WAVE_FORMAT_EXTENSIBLE && f.bits == 32 && f.extra >= 22 {
        let p = fmt as *const u8;
        let (valid, sub) = unsafe { ((p.add(18) as *const u16).read_unaligned(), (p.add(24) as *const u32).read_unaligned()) };
        if valid < 32 && sub == WAVE_FORMAT_PCM as u32 {
            unsafe { std::ptr::copy_nonoverlapping(p, whole.as_mut_ptr(), 40) };
            whole[18..20].copy_from_slice(&32u16.to_le_bytes());
            fmt = whole.as_ptr().cast();
            log!("wasapi: {valid} valid bits in 32-bit words played as 32-bit PCM");
        }
    }
    let hr = unsafe { original(this, SHAREMODE_SHARED, flags, duration, 0, fmt, session) };
    let f = unsafe { &*fmt };
    if debug() {
        // WAVEFORMATEXTENSIBLE: valid bits, channel mask, sub format (its first 4 bytes: 1 PCM, 3 float)
        let ext = if f.tag == WAVE_FORMAT_EXTENSIBLE && f.extra >= 22 {
            let p = fmt as *const u8;
            unsafe { format!(" valid bits {}, mask {:#x}, sub format {}", (p.add(18) as *const u16).read_unaligned(), (p.add(20) as *const u32).read_unaligned(), (p.add(24) as *const u32).read_unaligned()) }
        } else {
            String::new()
        };
        log!("wasapi: format tag {:#x}, block {}{ext}", f.tag, f.block_align);
    }
    log!(
        "wasapi: exclusive stream ({} Hz, {} channels, {} bits, {} ms) opened shared: {hr:#x}",
        f.rate,
        f.channels,
        f.bits,
        duration / 10_000
    );
    if hr >= 0
        && let Some(streams) = STREAMS.lock().unwrap().as_mut()
    {
        streams.insert(
            this as usize,
            Stream { frame_bytes: f.block_align.max(1) as usize, rate: f.rate, reported: 0, device_frames: 0, fifo: Vec::new(), pending: 0 },
        );
    }
    hr
}

/// `WAL_WASAPI_STEREO`: the device's mix format with 2 channels (front left / right).
unsafe extern "system" fn get_mix_format(this: P, out: *mut *mut WaveFormat) -> i32 {
    let original: unsafe extern "system" fn(P, *mut *mut WaveFormat) -> i32 = unsafe { std::mem::transmute(orig(CLIENT + 8)) };
    let hr = unsafe { original(this, out) };
    if hr >= 0 && !out.is_null() && unsafe { pcm_or_float(*out) } {
        let fmt = unsafe { *out };
        let channels = unsafe { (*fmt).channels };
        unsafe { stereo(fmt) };
        if channels != 2 {
            log!("wasapi: mix format {channels} channels given as 2");
        }
    }
    hr
}

/// A PCM / float format (the game's mix format copy) made 2-channel in place.
unsafe fn stereo(fmt: *mut WaveFormat) {
    let f = unsafe { &mut *fmt };
    if f.channels == 2 {
        return;
    }
    f.channels = 2;
    f.block_align = f.bits / 8 * 2;
    f.bytes_per_sec = f.rate * f.block_align as u32;
    if f.tag == WAVE_FORMAT_EXTENSIBLE && f.extra >= 22 {
        // dwChannelMask: SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT
        unsafe { ((fmt as *mut u8).add(20) as *mut u32).write_unaligned(3) };
    }
}

/// One device period, in the stream's frames.
unsafe fn period_frames(client: P, rate: u32) -> u32 {
    let get_period: unsafe extern "system" fn(P, *mut i64, *mut i64) -> i32 = unsafe { std::mem::transmute(*(*(client as *const *const usize)).add(9)) };
    let mut period = 0i64;
    if unsafe { get_period(client, &mut period, std::ptr::null_mut()) } < 0 || period <= 0 {
        return 0;
    }
    (period as u64 * rate as u64 / 10_000_000) as u32
}

unsafe extern "system" fn get_buffer_size(this: P, frames: *mut u32) -> i32 {
    let original: unsafe extern "system" fn(P, *mut u32) -> i32 = unsafe { std::mem::transmute(orig(CLIENT + 4)) };
    let hr = unsafe { original(this, frames) };
    if hr < 0 || frames.is_null() || in_drain() {
        return hr;
    }
    let device = unsafe { *frames };
    let rate = with_stream(this as usize, |s| s.rate);
    if debug() {
        log!("wasapi: GetBufferSize: device {device} frames, period {:?}", rate.map(|r| unsafe { period_frames(this, r) }));
    }
    if let Some(rate) = rate {
        let period = unsafe { period_frames(this, rate) };
        let reported = if period > 0 && period < device { period } else { device };
        with_stream(this as usize, |s| {
            s.reported = reported;
            s.device_frames = device;
        });
        unsafe { *frames = reported };
    }
    hr
}

/// `WAL_WASAPI_DEBUG`: a call count logged at its 1st, 10th, 100th... call.
fn debug_count(name: &str, counter: &AtomicUsize, detail: impl FnOnce() -> String) {
    if !debug() {
        return;
    }
    let n = counter.fetch_add(1, Ordering::Relaxed) + 1;
    if [1, 10, 100, 1000, 10000].contains(&n) {
        log!("wasapi: {name} call {n}: {}", detail());
    }
}

unsafe extern "system" fn get_current_padding(this: P, padding: *mut u32) -> i32 {
    if in_drain() {
        let original: unsafe extern "system" fn(P, *mut u32) -> i32 = unsafe { std::mem::transmute(orig(CLIENT + 6)) };
        return unsafe { original(this, padding) };
    }
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    debug_count("GetCurrentPadding", &CALLS, || format!("{:?}", with_stream(this as usize, |s| (s.fifo.len() / s.frame_bytes, s.reported))));
    // a game polling the padding (CHUNITHM's CRI ADX2, no event) writes only when it is below
    // the buffer: the FIFO goes to the device here too, else it stays full
    if let Some(render) = render_of(this as usize) {
        unsafe { drain(render as P, this as usize) };
    }
    let virtual_padding = with_stream(this as usize, |s| {
        let pending = (s.fifo.len() / s.frame_bytes) as u32;
        if s.reported > 0 { pending.min(s.reported) } else { pending }
    });
    if let Some(p) = virtual_padding
        && !padding.is_null()
    {
        unsafe { *padding = p };
        return 0;
    }
    let original: unsafe extern "system" fn(P, *mut u32) -> i32 = unsafe { std::mem::transmute(orig(CLIENT + 6)) };
    unsafe { original(this, padding) }
}

unsafe extern "system" fn get_service(this: P, iid: *const Guid, out: *mut P) -> i32 {
    let original: unsafe extern "system" fn(P, *const Guid, *mut P) -> i32 = unsafe { std::mem::transmute(orig(CLIENT + 14)) };
    let hr = unsafe { original(this, iid, out) };
    if hr >= 0 && !iid.is_null() && same(unsafe { &*iid }, &IID_IAUDIO_RENDER_CLIENT) && !out.is_null() {
        let render = unsafe { *out };
        unsafe {
            patch(render, 3, get_buffer as *const () as usize, GET_BUFFER);
            patch(render, 4, release_buffer as *const () as usize, RELEASE_BUFFER);
        }
        if debug() {
            log!("wasapi: GetService(IAudioRenderClient): {hr:#x}");
        }
        if with_stream(this as usize, |_| ()).is_some()
            && let Some(renders) = RENDERS.lock().unwrap().as_mut()
        {
            renders.insert(render as usize, this as usize);
        }
    }
    hr
}

thread_local! {
    /// In `drain`, which holds the streams' lock: Windows' AudioSes calls back through the
    /// (patched) vtables from its own `GetBuffer` / `ReleaseBuffer` (its `GetCurrentPadding`):
    /// those calls go to the originals, else the lock is taken again on the same thread and the
    /// game's audio thread waits forever (Project DIVA Arcade Future Tone, nothing drawn).
    static IN_DRAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn in_drain() -> bool {
    IN_DRAIN.with(|d| d.get())
}

/// Gives the device what its shared buffer has room for, from the FIFO.
unsafe fn drain(render: P, client: usize) {
    drain_once(|| unsafe { drain_locked(render, client) });
}

/// Runs `f` unless this thread is already in it (a callback from the device): false then.
fn drain_once(f: impl FnOnce()) -> bool {
    if in_drain() {
        return false;
    }
    IN_DRAIN.with(|d| d.set(true));
    f();
    IN_DRAIN.with(|d| d.set(false));
    true
}

unsafe fn drain_locked(render: P, client: usize) {
    let padding_fn: unsafe extern "system" fn(P, *mut u32) -> i32 = unsafe { std::mem::transmute(orig(CLIENT + 6)) };
    let get: unsafe extern "system" fn(P, u32, *mut *mut u8) -> i32 = unsafe { std::mem::transmute(orig(GET_BUFFER)) };
    let release: unsafe extern "system" fn(P, u32, u32) -> i32 = unsafe { std::mem::transmute(orig(RELEASE_BUFFER)) };
    let mut guard = STREAMS.lock().unwrap();
    let Some(s) = guard.as_mut().and_then(|m| m.get_mut(&client)) else { return };
    if s.device_frames == 0 {
        let size_fn: unsafe extern "system" fn(P, *mut u32) -> i32 = unsafe { std::mem::transmute(orig(CLIENT + 4)) };
        let mut n = 0;
        if unsafe { size_fn(client as P, &mut n) } < 0 || n == 0 {
            return;
        }
        s.device_frames = n;
    }
    let pending = (s.fifo.len() / s.frame_bytes) as u32;
    let mut padding = 0;
    if pending == 0 || unsafe { padding_fn(client as P, &mut padding) } < 0 {
        return;
    }
    let free = s.device_frames.saturating_sub(padding);
    let n = pending.min(free);
    if n == 0 {
        // the game is ahead of the device: keep at most a few periods queued
        let keep = s.reported.max(1) as usize * 8 * s.frame_bytes;
        if s.fifo.len() > keep {
            let drop = s.fifo.len() - keep;
            s.fifo.drain(..drop - drop % s.frame_bytes);
        }
        return;
    }
    let mut dev = std::ptr::null_mut();
    if unsafe { get(render, n, &mut dev) } < 0 || dev.is_null() {
        return;
    }
    let bytes = n as usize * s.frame_bytes;
    unsafe { std::ptr::copy_nonoverlapping(s.fifo.as_ptr(), dev, bytes) };
    unsafe { release(render, n, 0) };
    s.fifo.drain(..bytes);
}

unsafe extern "system" fn get_buffer(this: P, frames: u32, data: *mut *mut u8) -> i32 {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    debug_count("GetBuffer", &CALLS, || format!("{frames} frames, ours {}", client_of(this as usize).is_some()));
    let Some(client) = client_of(this as usize).filter(|_| !in_drain()) else {
        let original: unsafe extern "system" fn(P, u32, *mut *mut u8) -> i32 = unsafe { std::mem::transmute(orig(GET_BUFFER)) };
        return unsafe { original(this, frames, data) };
    };
    unsafe { drain(this, client) };
    let ptr = with_stream(client, |s| {
        s.pending = s.fifo.len();
        s.fifo.resize(s.pending + frames as usize * s.frame_bytes, 0);
        // the FIFO does not move until ReleaseBuffer (no other write in between)
        unsafe { s.fifo.as_mut_ptr().add(s.pending) }
    });
    match ptr {
        Some(p) if !data.is_null() => {
            unsafe { *data = p };
            0
        }
        _ => 0x8000_4003u32 as i32, // E_POINTER
    }
}

unsafe extern "system" fn debug_start(this: P) -> i32 {
    let original: unsafe extern "system" fn(P) -> i32 = unsafe { std::mem::transmute(orig(CLIENT + 10)) };
    let hr = unsafe { original(this) };
    log!("wasapi: Start: {hr:#x}");
    hr
}

unsafe extern "system" fn debug_set_event(this: P, event: P) -> i32 {
    let original: unsafe extern "system" fn(P, P) -> i32 = unsafe { std::mem::transmute(orig(CLIENT + 13)) };
    let hr = unsafe { original(this, event) };
    log!("wasapi: SetEventHandle: {hr:#x}");
    hr
}

/// `WAL_WASAPI_DEBUG`: the frames the game released each second, its non-zero bytes, its
/// silent-flagged releases.
static PEAK_I: AtomicUsize = AtomicUsize::new(0);
static PEAK_F: AtomicUsize = AtomicUsize::new(0);

fn debug_release(frames: u32, flags: u32, data: &[u8]) {
    static STATS: Mutex<(Option<std::time::Instant>, u64, u64, u64)> = Mutex::new((None, 0, 0, 0));
    let mut st = STATS.lock().unwrap();
    let start = *st.0.get_or_insert_with(std::time::Instant::now);
    st.1 += frames as u64;
    st.2 += data.iter().filter(|&&b| b != 0).count() as u64;
    st.3 += (flags & BUFFERFLAGS_SILENT != 0) as u64;
    // the loudest sample, read as 32-bit integers and as floats
    for c in data.chunks_exact(4) {
        let v = i32::from_le_bytes(c.try_into().unwrap());
        PEAK_I.fetch_max(v.unsigned_abs() as usize, Ordering::Relaxed);
        let f = f32::from_le_bytes(c.try_into().unwrap()).abs();
        if f.is_finite() {
            PEAK_F.fetch_max((f * 1000.0) as usize, Ordering::Relaxed);
        }
    }
    if start.elapsed().as_secs() >= 1 {
        log!("wasapi: peak as int32 {:#x}, as float {}", PEAK_I.swap(0, Ordering::Relaxed), PEAK_F.swap(0, Ordering::Relaxed) as f32 / 1000.0);
        log!("wasapi: released {} frames, {} non-zero bytes, {} silent releases", st.1, st.2, st.3);
        *st = (Some(std::time::Instant::now()), 0, 0, 0);
    }
}

unsafe extern "system" fn release_buffer(this: P, frames: u32, flags: u32) -> i32 {
    let Some(client) = client_of(this as usize).filter(|_| !in_drain()) else {
        let original: unsafe extern "system" fn(P, u32, u32) -> i32 = unsafe { std::mem::transmute(orig(RELEASE_BUFFER)) };
        return unsafe { original(this, frames, flags) };
    };
    with_stream(client, |s| {
        let end = (s.pending + frames as usize * s.frame_bytes).min(s.fifo.len());
        if flags & BUFFERFLAGS_SILENT != 0 {
            s.fifo[s.pending..end].fill(0);
        }
        if debug() {
            debug_release(frames, flags, &s.fifo[s.pending..end]);
        }
        s.fifo.truncate(end);
    });
    unsafe { drain(this, client) };
    0
}

#[cfg(test)]
mod tests {
    use super::{WAVE_FORMAT_EXTENSIBLE, WaveFormat, drain_once, in_drain, stereo};

    #[test]
    fn mix_format_made_stereo() {
        // a 7.1 float WAVEFORMATEXTENSIBLE at 48 kHz (Windows' HDMI output)
        let mut raw = [0u8; 40];
        let f = WaveFormat { tag: WAVE_FORMAT_EXTENSIBLE, channels: 8, rate: 48000, bytes_per_sec: 48000 * 32, block_align: 32, bits: 32, extra: 22 };
        unsafe { std::ptr::write_unaligned(raw.as_mut_ptr().cast(), f) };
        raw[18..20].copy_from_slice(&32u16.to_le_bytes());
        raw[20..24].copy_from_slice(&0x63fu32.to_le_bytes());
        raw[24..28].copy_from_slice(&3u32.to_le_bytes());
        unsafe { stereo(raw.as_mut_ptr().cast()) };
        let f: WaveFormat = unsafe { std::ptr::read_unaligned(raw.as_ptr().cast()) };
        assert_eq!((f.channels, f.rate, f.block_align, f.bytes_per_sec, f.bits), (2, 48000, 8, 384000, 32));
        assert_eq!(u32::from_le_bytes(raw[20..24].try_into().unwrap()), 3);
        assert_eq!(u32::from_le_bytes(raw[24..28].try_into().unwrap()), 3);
    }

    #[test]
    fn drain_not_entered_again_from_its_callbacks() {
        assert!(!in_drain());
        let mut inner = None;
        assert!(drain_once(|| {
            assert!(in_drain());
            inner = Some(drain_once(|| panic!("entered twice")));
        }));
        assert_eq!(inner, Some(false));
        assert!(!in_drain());
        // another thread is not in it
        assert!(drain_once(|| assert!(std::thread::spawn(in_drain).join().unwrap() == false)));
    }
}
