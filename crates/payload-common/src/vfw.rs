//! Video for Windows codecs shipped with a game (`WAL_VFW_CODECS`).
//!
//! `WAL_VFW_CODECS=vidc.wmv3=WMV9VCM.dll[,...]` registers each driver in
//! `HKLM\Software\Microsoft\Windows NT\CurrentVersion\Drivers32` (what a codec installer does),
//! where Wine's `ICOpen` looks it up; the DLL is loaded by name, from the game directory.
//! Gaia Attack 4 plays WMV9 (`WMV3`) AVIs through AVIFile and ships Microsoft's WMV9 VCM
//! codec installer: its `WMV9VCM.dll` is self-contained.
//!
//! `WAL_VFW_READ_FIX=1`: `AVIStreamRead(stream, pos, AVISTREAMREAD_CONVENIENT, NULL, 0, &bytes,
//! ..)` (the size of the next "convenient" read) answers a chunk's size. Wine's avifile computes
//! the samples from the buffer size there (0 / sample size = 0) and answers 0 bytes for a
//! fixed sample size stream (PCM audio); Windows answers the rest of the current chunk. Storm
//! Racer G sizes its movies' audio reads that way (0: an assert at each frame). The hook asks
//! for the stream's suggested buffer size worth of samples instead. The read itself (buffer,
//! `AVISTREAMREAD_CONVENIENT`, no `bytes` / `samples` outputs) is refused by Wine
//! (`AVIERR_BADPARAM`): the hook passes an output of its own. Both are Wine avifil32 bugs
//! (`IAVIStream_fnRead`), not GE-Proton's.

use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegSetValueExW,
};

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{iat, log};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Registers the codecs of `WAL_VFW_CODECS`, if any, and hooks `AVIStreamRead` with
/// `WAL_VFW_READ_FIX=1`.
pub fn init() {
    if std::env::var("WAL_VFW_READ_FIX").is_ok_and(|v| v.trim() == "1") {
        read_fix();
    }
    register_codecs();
}

type StreamRead = unsafe extern "system" fn(usize, i32, i32, *mut u8, i32, *mut i32, *mut i32) -> i32;
type StreamInfo = unsafe extern "system" fn(usize, *mut u8, i32) -> i32;

static READ: std::sync::OnceLock<(StreamRead, StreamInfo)> = std::sync::OnceLock::new();

fn read_fix() {
    // the game's import slot holds the function
    let info = unsafe { iat::hook_addr("avifil32.dll", "AVIStreamInfoW") }.map(|slot| unsafe { *(slot as *const usize) });
    let orig = unsafe { iat::hook("avifil32.dll", "AVIStreamRead", stream_read as *const () as usize) };
    match (orig, info) {
        (Some(read), Some(info)) => {
            let _ = READ.set(unsafe { (std::mem::transmute::<usize, StreamRead>(read), std::mem::transmute::<usize, StreamInfo>(info)) });
            log!("vfw: AVIStreamRead size queries fixed");
        }
        _ => log!("vfw: AVIStreamRead not imported, no read fix"),
    }
}

/// `AVISTREAMREAD_CONVENIENT`
const CONVENIENT: i32 = -1;

unsafe extern "system" fn stream_read(
    stream: usize,
    start: i32,
    mut samples: i32,
    buffer: *mut u8,
    size: i32,
    bytes: *mut i32,
    samples_read: *mut i32,
) -> i32 {
    let &(read, info) = READ.get().unwrap();
    if samples == CONVENIENT && buffer.is_null() && size <= 0 {
        // AVISTREAMINFOW: dwRate +24, dwScale +20, dwSuggestedBufferSize +40, dwSampleSize +48
        let mut si = [0u8; 204];
        if unsafe { info(stream, si.as_mut_ptr(), si.len() as i32) } == 0 {
            let field = |o: usize| u32::from_le_bytes(si[o..o + 4].try_into().unwrap());
            let (scale, rate, suggested, sample_size) = (field(20), field(24), field(40), field(48));
            if sample_size != 0 {
                let per_frame = if scale != 0 { rate / scale / 30 } else { 0 };
                samples = (suggested / sample_size).max(per_frame).max(1) as i32;
            }
        }
    }
    // Wine refuses a convenient read with neither output (AVIERR_BADPARAM), Windows reads
    let mut local = 0;
    let bytes = if samples == CONVENIENT && bytes.is_null() && samples_read.is_null() { &mut local } else { bytes };
    unsafe { read(stream, start, samples, buffer, size, bytes, samples_read) }
}

/// Codec DLLs games ship next to their executable, and the codec they decode: installed for the
/// process on Windows even when the profile lists none (Haunted Museum II's Indeo 5).
const SHIPPED: [(&str, &str); 5] = [
    ("ir50_32.dll", "iv50"),
    ("ir41_32.dll", "iv41"),
    ("ir32_32.dll", "iv32"),
    ("ir32_32.dll", "iv31"),
    ("WMV9VCM.dll", "wmv3"),
];

fn register_codecs() {
    if !crate::registry::under_wine() {
        return install_codecs();
    }
    let Ok(spec) = std::env::var("WAL_VFW_CODECS") else { return };
    let path = wide("Software\\Microsoft\\Windows NT\\CurrentVersion\\Drivers32");
    let mut key: HKEY = std::ptr::null_mut();
    let r = unsafe {
        RegCreateKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, std::ptr::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, std::ptr::null(), &mut key, std::ptr::null_mut())
    };
    if r != 0 {
        log!("vfw: cannot open Drivers32: error {r}");
        return;
    }
    for entry in spec.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let Some((name, dll)) = entry.split_once('=') else {
            log!("vfw: bad entry {entry:?}");
            continue;
        };
        let (name, dll) = (wide(name.trim()), wide(dll.trim()));
        let r = unsafe { RegSetValueExW(key, name.as_ptr(), 0, REG_SZ, dll.as_ptr().cast(), (dll.len() * 2) as u32) };
        log!("vfw: {entry} {}", if r == 0 { "registered".to_string() } else { format!("error {r}") });
    }
    unsafe { RegCloseKey(key) };
}

/// Native Windows: codecs installed for this process only (`ICInstall` with `ICINSTALL_FUNCTION`:
/// the DLL's `DriverProc`), nothing written to the registry (Drivers32 is the machine's, and
/// Windows 10/11 have no Indeo codec of their own): the profile's `WAL_VFW_CODECS` and the codec
/// DLLs shipped next to the game executable.
fn install_codecs() {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let mut wanted: Vec<(String, String)> = Vec::new();
    if let Ok(spec) = std::env::var("WAL_VFW_CODECS") {
        for entry in spec.split(',').map(str::trim).filter(|e| !e.is_empty()) {
            // vidc.wmv3=WMV9VCM.dll
            if let Some((name, dll)) = entry.split_once('=') {
                let fourcc = name.trim().rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
                wanted.push((fourcc, dll.trim().to_string()));
            }
        }
    }
    let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf()));
    for (dll, fourcc) in SHIPPED {
        if dir.as_ref().is_some_and(|d| d.join(dll).is_file()) && !wanted.iter().any(|(f, _)| f == fourcc) {
            wanted.push((fourcc.to_string(), dll.to_string()));
        }
    }
    if wanted.is_empty() {
        return;
    }
    let msvfw = unsafe { LoadLibraryW(windows_sys::w!("msvfw32.dll")) };
    let Some(ic_install) = (unsafe { GetProcAddress(msvfw, c"ICInstall".as_ptr().cast()) }) else { return };
    let ic_install: unsafe extern "system" fn(u32, u32, isize, *const u8, u32) -> i32 = unsafe { std::mem::transmute(ic_install) };
    let fourcc = |s: &str| {
        let b = s.as_bytes();
        (0..4).fold(0u32, |v, i| v | (u32::from(*b.get(i).unwrap_or(&b' ')) << (8 * i)))
    };
    for (code, dll) in wanted {
        // the game directory's DLL, else the DLL search (the loader's runtimes on the PATH)
        let path = dir.as_ref().map(|d| d.join(&dll)).filter(|p| p.is_file()).map_or(dll.clone(), |p| p.display().to_string());
        let module = unsafe { LoadLibraryW(wide(&path).as_ptr()) };
        let proc_ = if module.is_null() { None } else { unsafe { GetProcAddress(module, c"DriverProc".as_ptr().cast()) } };
        let Some(proc_) = proc_ else {
            log!("vfw: {code}: {dll} not loaded (no DriverProc)");
            continue;
        };
        let Some(slot) = REAL_PROCS.iter().position(|p| p.compare_exchange(0, proc_ as usize, Ordering::Relaxed, Ordering::Relaxed).is_ok()) else {
            log!("vfw: {code}: {dll} not installed (too many codecs)");
            continue;
        };
        // the driver's start (DRV_LOAD, DRV_ENABLE), as Wine's msvfw32 and a driver opened from
        // the registry get it: Windows' msvfw32 never sends them to a function installed codec,
        // Indeo 5 then decoded nothing (ICERR_ERROR: a green movie)
        let real: DriverProc = unsafe { std::mem::transmute(proc_) };
        let (load, enable) = unsafe { (real(0, 0, 1, 0, 0), real(0, 0, 2, 0, 0)) };
        log!("vfw: {code}: {dll} started (DRV_LOAD {load}, DRV_ENABLE {enable})");
        // ICTYPE_VIDEO, ICINSTALL_FUNCTION
        let ok = unsafe { ic_install(fourcc("vidc"), fourcc(&code), WRAPPERS[slot] as isize, std::ptr::null(), 1) };
        log!("vfw: {code} = {dll} {}", if ok != 0 { "installed for the game" } else { "not installed" });
    }
}

type DriverProc = unsafe extern "system" fn(usize, isize, u32, isize, isize) -> isize;

/// The installed codecs' `DriverProc`s, called by [`WRAPPERS`].
static REAL_PROCS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
const WRAPPERS: [DriverProc; 4] = [driver_proc::<0>, driver_proc::<1>, driver_proc::<2>, driver_proc::<3>];

/// A codec's `DriverProc` as Windows' msvfw32 calls a function installed one: its codec
/// messages (`ICM_*`, from `DRV_USER`) to driver instance 0 answered "unsupported" without the
/// codec. msvfw32 asks such a codec without opening it (no `DRV_OPEN`, instance 0) and Indeo
/// 5's `ir50_32.dll` reads its instance at every message: Haunted Museum II's attract movie,
/// an access violation reading 0x8 (AVIFile choosing the decoder).
unsafe extern "system" fn driver_proc<const N: usize>(id: usize, driver: isize, msg: u32, p1: isize, p2: isize) -> isize {
    const DRV_USER: u32 = 0x4000;
    const ICERR_UNSUPPORTED: isize = -1;
    if id == 0 && msg >= DRV_USER {
        static LOGGED: std::sync::Once = std::sync::Once::new();
        LOGGED.call_once(|| log!("vfw: codec message {msg:#x} without an open instance answered unsupported"));
        return ICERR_UNSUPPORTED;
    }
    let real: DriverProc = unsafe { std::mem::transmute(REAL_PROCS[N].load(Ordering::Relaxed)) };
    unsafe { real(id, driver, msg, p1, p2) }
}
