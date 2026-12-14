//! `WAL_TRACE_IOCP=1`: the game executable's I/O completion ports traced (their creation, the
//! first failed waits and their errors, a port closed and by whom).
//!
//! Crazy Speed Arcade on native Windows: its 3-per-processor network workers loop on
//! `GetQueuedCompletionStatus(port, ..., INFINITE)`, retrying at once on any error but
//! `ERROR_NETNAME_DELETED`: they spun on every core, the main thread (below normal priority)
//! starved, its loading screen never left.
//!
//! Always on: the file handles bound to a completion port are known ([`bound`]). Their
//! overlapped reads stay pending, their completion comes through the port: the mount's read
//! completed in `ReadFile` (see `serial::read_file`) raced the port's worker, which already
//! took the completion and rewrote the OVERLAPPED (boost.asio's own result fields): WMMT 5DX+,
//! 6 and 6R's file pack reader failed every read of a run, "Unknown error", its shaders
//! missing and the game crashed.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{GetLastError, HANDLE, SetLastError};

use crate::{iat, log};

static ORIG_CREATE: AtomicUsize = AtomicUsize::new(0);
static ORIG_GET: AtomicUsize = AtomicUsize::new(0);
static ORIG_CLOSE: AtomicUsize = AtomicUsize::new(0);
static FAILURES: AtomicU32 = AtomicU32::new(0);

/// The file handles bound to a completion port (closed: removed).
static BOUND: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// `h` is a file bound to a completion port: its overlapped reads complete through the port.
pub fn bound(h: usize) -> bool {
    BOUND.lock().unwrap_or_else(|e| e.into_inner()).contains(&h)
}

fn bind(file: usize) {
    let mut b = BOUND.lock().unwrap_or_else(|e| e.into_inner());
    if !b.contains(&file) {
        b.push(file);
    }
}

fn unbind(h: usize) {
    let mut b = BOUND.lock().unwrap_or_else(|e| e.into_inner());
    if !b.is_empty() {
        b.retain(|&f| f != h);
    }
}

/// The ports the game created.
static PORTS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

fn is_port(h: usize) -> bool {
    PORTS.lock().unwrap_or_else(|e| e.into_inner()).contains(&h)
}

/// Failed waits logged at most (a spinning worker repeats the same one).
const MAX_FAILURES: u32 = 12;

static TRACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn tracing() -> bool {
    TRACE.load(Ordering::Relaxed)
}

pub fn init() {
    let trace = std::env::var("WAL_TRACE_IOCP").is_ok_and(|v| v.trim() == "1");
    TRACE.store(trace, Ordering::Relaxed);
    let base = iat::game_module();
    let mut hooked = 0;
    for (name, f, orig) in [
        ("CreateIoCompletionPort", create as *const () as usize, &ORIG_CREATE),
        ("GetQueuedCompletionStatus", get as *const () as usize, &ORIG_GET),
        ("CloseHandle", close as *const () as usize, &ORIG_CLOSE),
    ] {
        if !trace && name == "GetQueuedCompletionStatus" {
            continue;
        }
        if let Some(o) = unsafe { iat::hook_module(base, "kernel32.dll", name, f) }.filter(|&o| o != f) {
            orig.store(o, Ordering::Relaxed);
            hooked += 1;
        }
    }
    if trace {
        log!("iocp: {hooked} kernel32 imports traced");
    }
}

fn thread() -> u32 {
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

unsafe extern "system" fn create(file: HANDLE, existing: HANDLE, key: usize, threads: u32) -> HANDLE {
    let orig: unsafe extern "system" fn(HANDLE, HANDLE, usize, u32) -> HANDLE = unsafe { std::mem::transmute(ORIG_CREATE.load(Ordering::Relaxed)) };
    let r = unsafe { orig(file, existing, key, threads) };
    let error = unsafe { GetLastError() };
    // a file bound (INVALID_HANDLE_VALUE: a port alone)
    if !r.is_null() && file as isize != -1 && !file.is_null() {
        bind(file as usize);
    }
    if tracing() {
        if existing.is_null() && !r.is_null() {
            PORTS.lock().unwrap_or_else(|e| e.into_inner()).push(r as usize);
            log!("iocp: port {r:?} created (file {file:?}), thread {}", thread());
        } else if r.is_null() {
            log!("iocp: CreateIoCompletionPort({file:?}, {existing:?}) failed, error {error}");
        }
    }
    unsafe { SetLastError(error) };
    r
}

unsafe extern "system" fn get(port: HANDLE, bytes: *mut u32, key: *mut usize, overlapped: *mut usize, timeout: u32) -> i32 {
    let orig: unsafe extern "system" fn(HANDLE, *mut u32, *mut usize, *mut usize, u32) -> i32 = unsafe { std::mem::transmute(ORIG_GET.load(Ordering::Relaxed)) };
    let r = unsafe { orig(port, bytes, key, overlapped, timeout) };
    if r == 0 {
        let error = unsafe { GetLastError() };
        if FAILURES.fetch_add(1, Ordering::Relaxed) < MAX_FAILURES {
            let ov = if overlapped.is_null() { 0 } else { unsafe { *overlapped } };
            let k = if key.is_null() { 0 } else { unsafe { *key } };
            log!(
                "iocp: GetQueuedCompletionStatus({port:?}, timeout {timeout:#x}) failed, error {error}, key {k:#x}, overlapped {ov:#x}, known port {}, thread {}",
                is_port(port as usize),
                thread()
            );
        }
        unsafe { SetLastError(error) };
    }
    r
}

unsafe extern "system" fn close(h: HANDLE) -> i32 {
    unbind(h as usize);
    if tracing() && is_port(h as usize) {
        log!("iocp: port {h:?} closed, thread {}", thread());
        PORTS.lock().unwrap_or_else(|e| e.into_inner()).retain(|&p| p != h as usize);
    }
    let orig: unsafe extern "system" fn(HANDLE) -> i32 = unsafe { std::mem::transmute(ORIG_CLOSE.load(Ordering::Relaxed)) };
    unsafe { orig(h) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ports_tracked() {
        super::PORTS.lock().unwrap().push(0x1234);
        assert!(super::is_port(0x1234));
        assert!(!super::is_port(0x5678));
    }

    #[test]
    fn bound_files_until_closed() {
        super::bind(0x40);
        super::bind(0x40);
        super::bind(0x44);
        assert!(super::bound(0x40) && super::bound(0x44));
        assert!(!super::bound(0x48));
        super::unbind(0x40);
        assert!(!super::bound(0x40));
        assert!(super::bound(0x44));
        super::unbind(0x44);
    }
}
