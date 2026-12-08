//! `WAL_RUNTIMES=<folder>` (native Windows, set by the launcher): COM classes of the runtime DLLs
//! in the loader's folder (`runtimes/<arch>`), never registered in Windows. XACT engines and
//! XAudio2 2.0-2.7 are COM objects: a game's `CoCreateInstance` of one finds no class (Arcana
//! Heart 2's XACT 3.5 engine stayed null, the game crashed at its first sound category). A
//! `CoCreateInstance` answering "class not registered" asks those DLLs' `DllGetClassObject` for
//! the class and makes the object from its factory (Wine: the prefix's `xact` verb registers
//! them; nothing to do).

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::core::GUID;

use crate::{iat, log};

type P = *mut c_void;
type HRESULT = i32;
type CoCreateFn = unsafe extern "system" fn(*const GUID, P, u32, *const GUID, *mut P) -> HRESULT;
type GetClassObjectFn = unsafe extern "system" fn(*const GUID, *const GUID, *mut P) -> HRESULT;

const REGDB_E_CLASSNOTREG: HRESULT = 0x8004_0154_u32 as i32;
const IID_ICLASS_FACTORY: GUID = GUID::from_u128(0x00000001_0000_0000_c000_000000000046);
/// The COM servers among the runtime DLLs.
const SERVERS: [&str; 2] = ["xactengine", "xaudio2_"];

static ORIG_CO_CREATE: AtomicUsize = AtomicUsize::new(0);

pub fn init() {
    let Ok(dir) = std::env::var("WAL_RUNTIMES") else { return };
    if dir.trim().is_empty() || crate::registry::under_wine() {
        return;
    }
    if let Some(orig) = unsafe { iat::hook("ole32.dll", "CoCreateInstance", co_create_instance as *const () as usize) } {
        ORIG_CO_CREATE.store(orig, Ordering::Relaxed);
        log!("com: classes of the runtime DLLs in {dir} served to the game (XACT, XAudio2)");
    }
}

/// The `DllGetClassObject` of each COM server DLL of the folder (loaded on first need).
fn servers() -> &'static Mutex<Option<Vec<(String, usize)>>> {
    static SERVERS_LOADED: Mutex<Option<Vec<(String, usize)>>> = Mutex::new(None);
    &SERVERS_LOADED
}

fn load_servers() -> Vec<(String, usize)> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
    let dir = std::env::var("WAL_RUNTIMES").unwrap_or_default();
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else { return out };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            let l = n.to_ascii_lowercase();
            l.ends_with(".dll") && SERVERS.iter().any(|s| l.starts_with(s))
        })
        .collect();
    // newest first: a class of several versions comes from the last one
    names.sort();
    names.reverse();
    for name in names {
        let path: Vec<u16> = format!("{}\\{name}", dir.trim_end_matches(['\\', '/'])).encode_utf16().chain([0]).collect();
        let module = unsafe { LoadLibraryExW(path.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module.is_null() {
            continue;
        }
        // an XACT engine creates its XAudio2 object through its own CoCreateInstance
        unsafe { iat::hook_module(module as usize, "ole32.dll", "CoCreateInstance", co_create_instance as *const () as usize) };
        if let Some(get) = unsafe { GetProcAddress(module, c"DllGetClassObject".as_ptr().cast()) } {
            out.push((name, get as usize));
        }
    }
    out
}

/// The object of class `clsid` from the runtime DLLs, when one of them serves it.
unsafe fn create_local(clsid: *const GUID, outer: P, iid: *const GUID, out: *mut P) -> Option<HRESULT> {
    // copied, the lock released: a factory's object may create another class itself (an XACT
    // engine its XAudio2), through this function again
    let list = {
        let mut guard = servers().lock().unwrap_or_else(|e| e.into_inner());
        guard.get_or_insert_with(load_servers).clone()
    };
    for (name, get) in list.iter() {
        let get: GetClassObjectFn = unsafe { std::mem::transmute(*get) };
        let mut factory: P = std::ptr::null_mut();
        if unsafe { get(clsid, &IID_ICLASS_FACTORY, &mut factory) } < 0 || factory.is_null() {
            continue;
        }
        // IClassFactory::CreateInstance, Release
        let vtable = unsafe { *(factory as *const *const usize) };
        let create: unsafe extern "system" fn(P, P, *const GUID, *mut P) -> HRESULT = unsafe { std::mem::transmute(*vtable.add(3)) };
        let release: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(*vtable.add(2)) };
        let hr = unsafe { create(factory, outer, iid, out) };
        unsafe { release(factory) };
        let c = unsafe { &*clsid };
        log!("com: class {:08x}-{:04x}-{:04x} from {name} -> {hr:#x}", c.data1, c.data2, c.data3);
        return Some(hr);
    }
    None
}

unsafe extern "system" fn co_create_instance(clsid: *const GUID, outer: P, ctx: u32, iid: *const GUID, out: *mut P) -> HRESULT {
    let orig: CoCreateFn = unsafe { std::mem::transmute(ORIG_CO_CREATE.load(Ordering::Relaxed)) };
    let hr = unsafe { orig(clsid, outer, ctx, iid, out) };
    if hr == REGDB_E_CLASSNOTREG && !clsid.is_null() && !out.is_null() {
        if let Some(local) = unsafe { create_local(clsid, outer, iid, out) } {
            return local;
        }
    }
    hr
}
