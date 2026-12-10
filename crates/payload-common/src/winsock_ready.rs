//! Winsock set up before the game loads its DLLs, for DLLs opening sockets while they load.
//!
//! Half-Life 2: Survivor's `nesys.dll` (a static import of `bin\launcher.dll`, which `hl2.exe`
//! loads with `LoadLibrary*`) creates its socket in a global constructor, under the loader
//! lock. Windows' first `socket()` of a process loads and starts its providers and may wait on
//! another thread that needs the loader lock: the game hung there forever on some starts (main
//! thread in `socket` -> `WSASocketW`, another thread loading `CRYPT32.dll`). Wine's never
//! waits. The game executable's first `LoadLibrary*` call starts Winsock and opens (and
//! closes) a TCP and a UDP socket first, on the game's thread and outside the loader lock: the
//! DLL's later socket finds everything loaded. Winsock is never cleaned up (the game's
//! `WSAStartup` / `WSACleanup` pairs keep it running).

use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Networking::WinSock::{
    AF_INET, INVALID_SOCKET, IPPROTO_TCP, IPPROTO_UDP, SOCK_DGRAM, SOCK_STREAM, WSADATA, WSAStartup, closesocket, socket,
};

use crate::{iat, log};

static ORIG_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_EX_A: AtomicUsize = AtomicUsize::new(0);
static ORIG_W: AtomicUsize = AtomicUsize::new(0);
static ORIG_EX_W: AtomicUsize = AtomicUsize::new(0);

/// Hooks the game executable's `LoadLibrary*` imports: Winsock is ready before the first DLL
/// it loads itself.
pub fn init() {
    let hooks: [(&str, usize, &AtomicUsize); 4] = [
        ("LoadLibraryA", load_library_a as *const () as usize, &ORIG_A),
        ("LoadLibraryExA", load_library_ex_a as *const () as usize, &ORIG_EX_A),
        ("LoadLibraryW", load_library_w as *const () as usize, &ORIG_W),
        ("LoadLibraryExW", load_library_ex_w as *const () as usize, &ORIG_EX_W),
    ];
    let mut n = 0;
    for (name, f, orig) in hooks {
        if let Some(o) = unsafe { iat::hook("kernel32.dll", name, f) } {
            orig.store(o, Ordering::Relaxed);
            n += 1;
        }
    }
    log!("winsock: started before the game's first DLL load ({n} LoadLibrary import(s))");
}

fn ready() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let mut data: WSADATA = std::mem::zeroed();
        let err = WSAStartup(0x202, &mut data);
        let mut opened = 0;
        for (kind, proto) in [(SOCK_STREAM, IPPROTO_TCP), (SOCK_DGRAM, IPPROTO_UDP)] {
            let s = socket(AF_INET as i32, kind, proto);
            if s != INVALID_SOCKET {
                closesocket(s);
                opened += 1;
            }
        }
        log!("winsock: started (WSAStartup {err}, {opened} of 2 sockets opened)");
    });
}

unsafe extern "system" fn load_library_a(name: *const u8) -> usize {
    ready();
    let f: unsafe extern "system" fn(*const u8) -> usize = unsafe { std::mem::transmute(ORIG_A.load(Ordering::Relaxed)) };
    unsafe { f(name) }
}

unsafe extern "system" fn load_library_ex_a(name: *const u8, file: usize, flags: u32) -> usize {
    ready();
    let f: unsafe extern "system" fn(*const u8, usize, u32) -> usize = unsafe { std::mem::transmute(ORIG_EX_A.load(Ordering::Relaxed)) };
    unsafe { f(name, file, flags) }
}

unsafe extern "system" fn load_library_w(name: *const u16) -> usize {
    ready();
    let f: unsafe extern "system" fn(*const u16) -> usize = unsafe { std::mem::transmute(ORIG_W.load(Ordering::Relaxed)) };
    unsafe { f(name) }
}

unsafe extern "system" fn load_library_ex_w(name: *const u16, file: usize, flags: u32) -> usize {
    ready();
    let f: unsafe extern "system" fn(*const u16, usize, u32) -> usize = unsafe { std::mem::transmute(ORIG_EX_W.load(Ordering::Relaxed)) };
    unsafe { f(name, file, flags) }
}
