//! The cabinet network setup: gs-system gives the cabinet its fixed address (192.168.1.x, from
//! its settings) through iphlpapi's undocumented `SetAdapterIpAddress`, looked up with
//! `GetProcAddress`. Wine only has a stub that aborts the process: answered as done, the
//! host's network left as it is.
//!
//! Winning Eleven 2008 reads the adapters into a fixed buffer: `GetAdaptersInfo` gives it those
//! that fit. Bishi Bashi Channel's AVS2 (`avs2-core.dll`) gets 4 at most ([`adapters_cap`]).

// the cabinet address setup and the adapter fit: 32-bit games only
#![cfg_attr(not(target_arch = "x86"), allow(dead_code))]

use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::{iat, log};
use windows_sys::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows_sys::Win32::NetworkManagement::IpHelper::{IP_ADAPTER_INFO, IP_ADDR_STRING};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

static ORIG_GET_PROC_ADDRESS: AtomicUsize = AtomicUsize::new(0);

type GetProcAddress = unsafe extern "system" fn(usize, *const u8) -> usize;

/// `SetAdapterIpAddress(adapter, dhcp, address, mask, gateway)`: NO_ERROR.
unsafe extern "system" fn set_adapter_ip_address(_adapter: *const u8, dhcp: u32, address: u32, _mask: u32, _gateway: u32) -> u32 {
    let a = address.to_le_bytes();
    log!("net: cabinet address {}.{}.{}.{} (dhcp {dhcp}) not applied", a[0], a[1], a[2], a[3]);
    0
}

unsafe extern "system" fn get_proc_address(module: usize, name: *const u8) -> usize {
    // names, not ordinals (a pointer above the 64 KB ordinal range)
    if name as usize > 0xffff
        && unsafe { std::ffi::CStr::from_ptr(name.cast()) }.to_bytes() == b"SetAdapterIpAddress"
    {
        return set_adapter_ip_address as *const () as usize;
    }
    let original: GetProcAddress = unsafe { std::mem::transmute(ORIG_GET_PROC_ADDRESS.load(Ordering::Relaxed)) };
    unsafe { original(module, name) }
}

/// Hooks gs-system's own `GetProcAddress` import (the module that looks the function up).
pub fn init() {
    let name: Vec<u16> = "gs-system.dll".encode_utf16().chain(std::iter::once(0)).collect();
    let module = unsafe { GetModuleHandleW(name.as_ptr()) } as usize;
    if module == 0 {
        log!("net: gs-system.dll not loaded, cabinet address setup not answered");
        return;
    }
    no_address_change(module);
}

/// `module`'s `SetAdapterIpAddress` (looked up with its `GetProcAddress`) answered as done: the
/// PC's address left as it is. Wine's stub aborts; native Windows would give the PC the
/// cabinet's fixed address (Metal Gear Arcade's system.dll looks it up too).
pub fn no_address_change(module: usize) {
    let ours = get_proc_address as *const () as usize;
    match unsafe { iat::hook_module(module, "kernel32.dll", "GetProcAddress", ours) } {
        Some(o) if o != ours => {
            // (one original for all: kernel32's, whichever module was hooked first)
            let _ = ORIG_GET_PROC_ADDRESS.compare_exchange(0, o, Ordering::Relaxed, Ordering::Relaxed);
        }
        Some(_) => {}
        None => log!("net: GetProcAddress import not found, cabinet address setup not answered"),
    }
}

static ORIG_GET_ADAPTERS_INFO: AtomicUsize = AtomicUsize::new(0);
/// The most adapters reported (0: as many as fit).
static CAP: AtomicUsize = AtomicUsize::new(0);
/// The fewest adapters reported (0: the PC's): the last one repeated ([`adapters_min`]).
static MIN: AtomicUsize = AtomicUsize::new(0);
/// Home network addresses (192.168.x.y) reported as 10.168.x.y ([`no_home_network`]).
static NO_HOME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

type GetAdaptersInfo = unsafe extern "system" fn(*mut IP_ADAPTER_INFO, *mut u32) -> u32;

/// `GetAdaptersInfo` into the caller's buffer, as many adapters as fit, those with an address
/// first. Winning Eleven 2008 passes a fixed 2 KB buffer (3 adapters) and fails its network
/// setup on ERROR_BUFFER_OVERFLOW: a PC has more (bridges, VPNs, containers), a cabinet one.
unsafe extern "system" fn get_adapters_info(out: *mut IP_ADAPTER_INFO, size: *mut u32) -> u32 {
    let original: GetAdaptersInfo = unsafe { std::mem::transmute(ORIG_GET_ADAPTERS_INFO.load(Ordering::Relaxed)) };
    let min = MIN.load(Ordering::Relaxed);
    if size.is_null() || (out.is_null() && min == 0) {
        return unsafe { original(out, size) };
    }
    let mut all_size = 0u32;
    unsafe { original(std::ptr::null_mut(), &mut all_size) };
    let count = (all_size as usize).div_ceil(size_of::<IP_ADAPTER_INFO>()).max(1);
    let mut all: Vec<IP_ADAPTER_INFO> = vec![unsafe { std::mem::zeroed() }; count];
    all_size = (count * size_of::<IP_ADAPTER_INFO>()) as u32;
    let ret = unsafe { original(all.as_mut_ptr(), &mut all_size) };
    if ret != 0 {
        return ret;
    }
    let mut list = Vec::new();
    let mut at: *const IP_ADAPTER_INFO = all.as_ptr();
    while let Some(a) = unsafe { at.as_ref() } {
        // (with its address: the pointers inside an entry point into this buffer, freed on return)
        list.push((at, *a));
        at = a.Next;
    }
    // adapters without an address (0.0.0.0) last
    list.sort_by_key(|(_, a)| a.IpAddressList.IpAddress.String[0] == b'0' as _);
    let wanted = repeated_count(list.len(), min);
    if wanted > list.len() {
        let last = *list.last().unwrap();
        list.resize(wanted, last);
        let needed = (wanted * size_of::<IP_ADAPTER_INFO>()) as u32;
        if out.is_null() || unsafe { *size } < needed {
            unsafe { *size = needed };
            return ERROR_BUFFER_OVERFLOW;
        }
    }
    let cap = match CAP.load(Ordering::Relaxed) {
        0 => usize::MAX,
        n => n,
    };
    if let Some(needed) = overflow_size(out.is_null(), unsafe { *size }, list.len().min(cap), size_of::<IP_ADAPTER_INFO>()) {
        unsafe { *size = needed };
        return ERROR_BUFFER_OVERFLOW;
    }
    let fit = (unsafe { *size } as usize / size_of::<IP_ADAPTER_INFO>()).min(list.len()).min(cap);
    for (i, &(from, a)) in list.iter().take(fit).enumerate() {
        let mut a = a;
        // the pointers inside an entry are its own lists: rebased to the copy
        let rebase = |p: *mut IP_ADDR_STRING, from: *const IP_ADAPTER_INFO, to: *mut IP_ADAPTER_INFO| -> *mut IP_ADDR_STRING {
            let (f, t) = (from as usize, to as usize);
            if (p as usize) >= f && (p as usize) < f + size_of::<IP_ADAPTER_INFO>() {
                (p as usize - f + t) as *mut IP_ADDR_STRING
            } else {
                p
            }
        };
        let to = unsafe { out.add(i) };
        a.Next = if i + 1 < fit { unsafe { out.add(i + 1) } } else { std::ptr::null_mut() };
        a.IpAddressList.Next = rebase(a.IpAddressList.Next, from, to);
        a.GatewayList.Next = rebase(a.GatewayList.Next, from, to);
        a.DhcpServer.Next = rebase(a.DhcpServer.Next, from, to);
        a.CurrentIpAddress = rebase(a.CurrentIpAddress, from, to);
        if NO_HOME.load(Ordering::Relaxed) {
            let field = &mut a.IpAddressList.IpAddress.String;
            let text: Vec<u8> = field.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
            if let Some(new) = cabinet_address(&String::from_utf8_lossy(&text)) {
                field.iter_mut().for_each(|c| *c = 0);
                for (c, b) in field.iter_mut().zip(new.bytes()) {
                    *c = b as _;
                }
            }
        }
        unsafe { to.write(a) };
    }
    if fit < list.len() {
        log!("net: {} of {} network adapters reported", fit, list.len());
    }
    0
}

/// The size `GetAdaptersInfo` asks for (`ERROR_BUFFER_OVERFLOW`) when the caller's buffer is
/// missing (a size query: Metal Gear Arcade's `GetAdaptersInfo(NULL, &size)` with a size already
/// set, its entries were written at address 0) or holds no entry: every reported entry's.
fn overflow_size(out_null: bool, given: u32, reported: usize, entry: usize) -> Option<u32> {
    (out_null || (given as usize) < entry).then(|| (reported.max(1) * entry) as u32)
}

#[cfg(test)]
mod overflow_size_tests {
    #[test]
    fn size_query_and_small_buffer() {
        // a size query with one entry's size given: no writing, the size of all
        assert_eq!(super::overflow_size(true, 648, 4, 648), Some(4 * 648));
        assert_eq!(super::overflow_size(true, 0, 0, 648), Some(648));
        assert_eq!(super::overflow_size(false, 100, 4, 648), Some(4 * 648));
        // a buffer holding entries: filled
        assert_eq!(super::overflow_size(false, 648, 4, 648), None);
        assert_eq!(super::overflow_size(false, 2048, 4, 648), None);
    }
}

/// A home network address (192.168.x.y) as a cabinet's LAN would not have it: 10.168.x.y.
fn cabinet_address(address: &str) -> Option<String> {
    address.strip_prefix("192.168.").map(|rest| format!("10.168.{rest}"))
}

/// Hello! Pop'n Music refuses a 192.168.x.y address (popn.dll rva 0x75db0: 5-2000-0001 "unable
/// to connect to the router"; 0.0.0.0 is 0002): the PC's home network one, read through AVS
/// (`libavs-win32.dll`'s `GetAdaptersInfo`), reported as 10.168.x.y.
pub fn no_home_network() {
    NO_HOME.store(true, Ordering::Relaxed);
    let name: Vec<u16> = "libavs-win32.dll".encode_utf16().chain(std::iter::once(0)).collect();
    let module = unsafe { GetModuleHandleW(name.as_ptr()) } as usize;
    let ours = get_adapters_info as *const () as usize;
    match (module != 0).then(|| unsafe { iat::hook_module(module, "iphlpapi.dll", "GetAdaptersInfo", ours) }).flatten() {
        Some(o) if o != ours => {
            ORIG_GET_ADAPTERS_INFO.store(o, Ordering::Relaxed);
            log!("net: AVS's 192.168.x.y addresses reported as 10.168.x.y");
        }
        Some(_) => {}
        None => log!("net: libavs-win32.dll's GetAdaptersInfo not found"),
    }
}

#[cfg(test)]
mod cabinet_address_tests {
    #[test]
    fn home_network_moved() {
        assert_eq!(super::cabinet_address("192.168.178.30").as_deref(), Some("10.168.178.30"));
        assert_eq!(super::cabinet_address("10.0.0.5"), None);
        assert_eq!(super::cabinet_address("0.0.0.0"), None);
    }
}

/// The adapters reported with at least `min` entries (0: the PC's), none when the PC has none.
fn repeated_count(found: usize, min: usize) -> usize {
    if found == 0 { 0 } else { found.max(min) }
}

#[cfg(test)]
mod repeated_count_tests {
    #[test]
    fn at_least_min() {
        assert_eq!(super::repeated_count(1, 2), 2);
        assert_eq!(super::repeated_count(3, 2), 3);
        assert_eq!(super::repeated_count(0, 2), 0);
        assert_eq!(super::repeated_count(1, 0), 1);
    }
}

/// The game module's `GetAdaptersInfo` ([`adapters_fit`]) reports `min` adapters at least, the
/// PC's last one repeated. Metal Gear Arcade's network setup uses the cabinet's second network
/// card (Ihl's adapter list longer than its configured index, else PCB error 5-1520-0400 at
/// boot): a PC with one adapter, as Windows lists them (Wine lists more), has it twice.
pub fn adapters_min(min: usize) {
    MIN.store(min, Ordering::Relaxed);
    log!("net: {min} network adapters at least");
    adapters_fit();
}

/// Fits `GetAdaptersInfo` into the executable's buffer (Winning Eleven 2008).
pub fn adapters_fit() {
    let ours = get_adapters_info as *const () as usize;
    match unsafe { iat::hook("iphlpapi.dll", "GetAdaptersInfo", ours) } {
        Some(o) => ORIG_GET_ADAPTERS_INFO.store(o, Ordering::Relaxed),
        None => log!("net: GetAdaptersInfo import not found"),
    }
}

/// Reports `max` adapters at most to `module`'s `GetAdaptersInfo` import (those with an address
/// first). Bishi Bashi Channel: AVS2's network interface list (28 bytes each) goes into ess.dll's
/// 112-byte buffer; a PC with 5 adapters (Wi-Fi, VPN, containers) made each query fail ("ctrl:
/// sz_buf(112) < 140"), ess.dll retried in a new thread until its pool was full and AVS aborted.
#[cfg_attr(target_arch = "x86", allow(dead_code))]
pub fn adapters_cap(module: usize, max: usize) {
    CAP.store(max, Ordering::Relaxed);
    let ours = get_adapters_info as *const () as usize;
    match unsafe { iat::hook_module(module, "iphlpapi.dll", "GetAdaptersInfo", ours) } {
        Some(o) if o != ours => ORIG_GET_ADAPTERS_INFO.store(o, Ordering::Relaxed),
        Some(_) => {}
        None => log!("net: GetAdaptersInfo import not found"),
    }
}
