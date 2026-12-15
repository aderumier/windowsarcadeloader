//! `WAL_D3D10_TRACE=1`: the game's Direct3D 10 device creations logged (adapter, driver type,
//! flags, SDK version, result), for the functions it gets from `GetProcAddress` (DXUT loads
//! d3d10.dll itself: Mario Kart Arcade GP DX's "Could not find any compatible Direct3D devices"
//! on native Windows), and what DXUT's enumeration reads (`CreateDXGIFactory`'s adapters, their
//! outputs, the outputs' display modes).
use std::sync::atomic::{AtomicUsize, Ordering};

type P = *mut core::ffi::c_void;

static ORIG_GET_PROC: AtomicUsize = AtomicUsize::new(0);
static CREATE: AtomicUsize = AtomicUsize::new(0);
static CREATE1: AtomicUsize = AtomicUsize::new(0);
static CREATE_FACTORY: AtomicUsize = AtomicUsize::new(0);
static ENUM_ADAPTERS: AtomicUsize = AtomicUsize::new(0);
static ENUM_OUTPUTS: AtomicUsize = AtomicUsize::new(0);
static MODE_LIST: AtomicUsize = AtomicUsize::new(0);

pub fn init() {
    if !std::env::var("WAL_D3D10_TRACE").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    crate::late_hooks::hook("kernel32.dll", "GetProcAddress", get_proc_address as *const () as usize, &ORIG_GET_PROC);
    crate::log!("d3d10 trace: device creations logged");
}

/// Which wrapper serves an exported name (`D3D10CreateDevice`, `D3D10CreateDevice1`,
/// `CreateDXGIFactory`).
fn traced(name: &[u8]) -> Option<u8> {
    match name {
        b"D3D10CreateDevice" => Some(0),
        b"D3D10CreateDevice1" => Some(1),
        b"CreateDXGIFactory" => Some(2),
        _ => None,
    }
}

unsafe extern "system" fn get_proc_address(module: P, name: *const u8) -> P {
    let orig: unsafe extern "system" fn(P, *const u8) -> P = unsafe { std::mem::transmute(ORIG_GET_PROC.load(Ordering::Relaxed)) };
    let f = unsafe { orig(module, name) };
    // an ordinal is no name
    if f.is_null() || (name as usize) >> 16 == 0 {
        return f;
    }
    match traced(unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes()) {
        Some(0) => {
            CREATE.store(f as usize, Ordering::Relaxed);
            create_device as *const () as P
        }
        Some(1) => {
            CREATE1.store(f as usize, Ordering::Relaxed);
            create_device1 as *const () as P
        }
        Some(_) => {
            CREATE_FACTORY.store(f as usize, Ordering::Relaxed);
            create_factory as *const () as P
        }
        None => f,
    }
}

unsafe extern "system" fn create_device(adapter: P, driver: u32, software: P, flags: u32, sdk: u32, out: *mut P) -> i32 {
    let f: unsafe extern "system" fn(P, u32, P, u32, u32, *mut P) -> i32 = unsafe { std::mem::transmute(CREATE.load(Ordering::Relaxed)) };
    let hr = unsafe { f(adapter, driver, software, flags, sdk, out) };
    crate::log!("d3d10 trace: D3D10CreateDevice(adapter {adapter:?}, driver {driver}, software {software:?}, flags {flags:#x}, sdk {sdk}) -> {:#010x}", hr as u32);
    hr
}

unsafe extern "system" fn create_device1(adapter: P, driver: u32, software: P, flags: u32, level: u32, sdk: u32, out: *mut P) -> i32 {
    let f: unsafe extern "system" fn(P, u32, P, u32, u32, u32, *mut P) -> i32 = unsafe { std::mem::transmute(CREATE1.load(Ordering::Relaxed)) };
    let hr = unsafe { f(adapter, driver, software, flags, level, sdk, out) };
    crate::log!("d3d10 trace: D3D10CreateDevice1(adapter {adapter:?}, driver {driver}, software {software:?}, flags {flags:#x}, level {level:#x}, sdk {sdk}) -> {:#010x}", hr as u32);
    hr
}

/// A COM object's vtable slot `index` pointed at `hook` (its original kept in `orig`, once).
fn hook_slot(obj: P, index: usize, hook: usize, orig: &AtomicUsize) {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let slot = unsafe { (*(obj as *const *mut usize)).add(index) };
    if unsafe { *slot } == hook {
        return;
    }
    let mut old = 0;
    unsafe {
        VirtualProtect(slot.cast(), size_of::<usize>(), PAGE_READWRITE, &mut old);
        orig.store(*slot, Ordering::Relaxed);
        *slot = hook;
        VirtualProtect(slot.cast(), size_of::<usize>(), old, &mut old);
    }
}

unsafe extern "system" fn create_factory(iid: P, out: *mut P) -> i32 {
    let f: unsafe extern "system" fn(P, *mut P) -> i32 = unsafe { std::mem::transmute(CREATE_FACTORY.load(Ordering::Relaxed)) };
    let hr = unsafe { f(iid, out) };
    crate::log!("d3d10 trace: CreateDXGIFactory -> {:#010x}", hr as u32);
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        // IDXGIFactory::EnumAdapters
        hook_slot(unsafe { *out }, 7, enum_adapters as *const () as usize, &ENUM_ADAPTERS);
    }
    hr
}

unsafe extern "system" fn enum_adapters(this: P, n: u32, out: *mut P) -> i32 {
    let f: unsafe extern "system" fn(P, u32, *mut P) -> i32 = unsafe { std::mem::transmute(ENUM_ADAPTERS.load(Ordering::Relaxed)) };
    let hr = unsafe { f(this, n, out) };
    crate::log!("d3d10 trace: factory {this:?} EnumAdapters({n}) -> {:#010x} {:?}", hr as u32, if out.is_null() { std::ptr::null_mut() } else { unsafe { *out } });
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        // IDXGIAdapter::EnumOutputs
        hook_slot(unsafe { *out }, 7, enum_outputs as *const () as usize, &ENUM_OUTPUTS);
    }
    hr
}

unsafe extern "system" fn enum_outputs(this: P, n: u32, out: *mut P) -> i32 {
    let f: unsafe extern "system" fn(P, u32, *mut P) -> i32 = unsafe { std::mem::transmute(ENUM_OUTPUTS.load(Ordering::Relaxed)) };
    let hr = unsafe { f(this, n, out) };
    crate::log!("d3d10 trace: adapter {this:?} EnumOutputs({n}) -> {:#010x}", hr as u32);
    if hr < 0 {
        crate::crash::log_caller_frames("d3d10 trace:");
    }
    if hr >= 0 && !out.is_null() && !unsafe { *out }.is_null() {
        // IDXGIOutput::GetDisplayModeList
        hook_slot(unsafe { *out }, 8, mode_list as *const () as usize, &MODE_LIST);
    }
    hr
}

/// DXGI_MODE_DESC: width, height, refresh rate (numerator, denominator), format, scanline
/// ordering, scaling: 7 dwords.
unsafe extern "system" fn mode_list(this: P, format: u32, flags: u32, count: *mut u32, modes: *mut [u32; 7]) -> i32 {
    let f: unsafe extern "system" fn(P, u32, u32, *mut u32, *mut [u32; 7]) -> i32 = unsafe { std::mem::transmute(MODE_LIST.load(Ordering::Relaxed)) };
    let hr = unsafe { f(this, format, flags, count, modes) };
    let n = if count.is_null() { 0 } else { unsafe { *count } };
    let list = if modes.is_null() || hr < 0 {
        String::new()
    } else {
        (0..n as usize).map(|i| unsafe { *modes.add(i) }).map(|m| format!("{}x{}@{}/{}", m[0], m[1], m[2], m[3])).collect::<Vec<_>>().join(" ")
    };
    crate::log!("d3d10 trace: output {this:?} GetDisplayModeList(format {format}, flags {flags:#x}) -> {:#010x}, {n} mode(s) {list}", hr as u32);
    hr
}

#[cfg(test)]
mod tests {
    #[test]
    fn traced_names() {
        assert_eq!(super::traced(b"D3D10CreateDevice"), Some(0));
        assert_eq!(super::traced(b"D3D10CreateDevice1"), Some(1));
        assert_eq!(super::traced(b"CreateDXGIFactory"), Some(2));
        assert_eq!(super::traced(b"D3D10CreateDeviceAndSwapChain"), None);
    }
}
