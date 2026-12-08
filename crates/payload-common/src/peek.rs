//! `WAL_PEEK=<address>[,<address>...]` (debugging, profile `env`): the game's 32-bit values at
//! these absolute addresses logged every `WAL_PEEK_EVERY` seconds (default 2) during the first
//! minute, to follow a game's state (a flag a thread waits on) without a debugger.

use std::time::Duration;

use crate::log;

pub fn init() {
    let Ok(spec) = std::env::var("WAL_PEEK") else { return };
    let addresses: Vec<usize> = spec
        .split(',')
        .filter_map(|a| usize::from_str_radix(a.trim().trim_start_matches("0x"), 16).ok())
        .collect();
    if addresses.is_empty() {
        return;
    }
    let every = std::env::var("WAL_PEEK_EVERY").ok().and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(2.0).max(0.1);
    std::thread::spawn(move || {
        let rounds = (60.0 / every) as u32;
        for round in 0..=rounds {
            let values: Vec<String> = addresses.iter().map(|&a| format!("{a:#x}={}", read(a).map_or("?".into(), |v| format!("{v:#x}")))).collect();
            log!("peek: {:.1}s {}", round as f64 * every, values.join(" "));
            std::thread::sleep(Duration::from_secs_f64(every));
        }
    });
}

/// The 32-bit value at `address`, when readable.
fn read(address: usize) -> Option<u32> {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery};
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    let n = unsafe { VirtualQuery(address as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    if n == 0 || info.State != MEM_COMMIT || info.Protect & (PAGE_NOACCESS | PAGE_GUARD) != 0 {
        return None;
    }
    Some(unsafe { std::ptr::read_volatile(address as *const u32) })
}

static ORIG_DEBUG_A: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `WAL_DEBUG_STRINGS=1`: the game's `OutputDebugStringA` messages in the log (its own boot
/// progress and errors).
pub fn init_debug_strings() {
    if !std::env::var("WAL_DEBUG_STRINGS").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    if let Some(o) = unsafe { crate::iat::hook("kernel32.dll", "OutputDebugStringA", debug_string_a as *const () as usize) } {
        ORIG_DEBUG_A.store(o, std::sync::atomic::Ordering::Relaxed);
    }
}

unsafe extern "system" fn debug_string_a(text: *const u8) {
    if !text.is_null() {
        let s = unsafe { std::ffi::CStr::from_ptr(text.cast()) }.to_string_lossy();
        log!("debug: {}", s.trim_end());
    }
    let orig: unsafe extern "system" fn(*const u8) = unsafe { std::mem::transmute(ORIG_DEBUG_A.load(std::sync::atomic::Ordering::Relaxed)) };
    unsafe { orig(text) };
}

/// `WAL_SAMPLE_GAME=<seconds>`: at that time, 3 s of samples of the game's threads outside the
/// system's waits: the game executable's addresses on their stacks (the instruction pointer and
/// return addresses found in the first stack words), the 40 most seen logged: where a game loops.
pub fn init_sampler() {
    let Some(at) = std::env::var("WAL_SAMPLE_GAME").ok().and_then(|v| v.trim().parse::<f64>().ok()) else { return };
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs_f64(at));
        let (base, size) = game_range();
        let me = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        let mut counts: std::collections::HashMap<usize, u32> = std::collections::HashMap::new();
        let mut samples = 0;
        for _ in 0..300 {
            for id in threads().into_iter().filter(|t| *t != me) {
                let Some((ip, sp)) = context(id) else { continue };
                let in_game = ip >= base && ip < base + size;
                // a wait's stub (ntdll): not where the game works
                if !in_game && ntdll_range().is_some_and(|(b, s)| ip >= b && ip < b + s) {
                    continue;
                }
                samples += 1;
                if in_game {
                    *counts.entry(ip).or_default() += 1;
                }
                for i in 0..48 {
                    if let Some(v) = read(sp + i * 4) {
                        let v = v as usize;
                        if v >= base + 0x1000 && v < base + size {
                            *counts.entry(v).or_default() += 1;
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut top: Vec<(usize, u32)> = counts.into_iter().collect();
        top.sort_by(|a, b| b.1.cmp(&a.1));
        log!("sample: {samples} working samples");
        for (a, n) in top.into_iter().take(40) {
            log!("sample: {a:#x} x{n}");
        }
    });
}

fn game_range() -> (usize, usize) {
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    (base, module_size(base))
}

fn ntdll_range() -> Option<(usize, usize)> {
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(windows_sys::w!("ntdll.dll")) } as usize;
    (base != 0).then(|| (base, module_size(base)))
}

fn module_size(base: usize) -> usize {
    let pe = read(base + 0x3c).unwrap_or(0) as usize;
    read(base + pe + 24 + 56).unwrap_or(0) as usize
}

fn threads() -> Vec<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next};
    let pid = unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessId() };
    let mut out = Vec::new();
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return out;
    }
    let mut e: THREADENTRY32 = unsafe { std::mem::zeroed() };
    e.dwSize = size_of::<THREADENTRY32>() as u32;
    if unsafe { Thread32First(snap, &mut e) } != 0 {
        loop {
            if e.th32OwnerProcessID == pid {
                out.push(e.th32ThreadID);
            }
            if unsafe { Thread32Next(snap, &mut e) } == 0 {
                break;
            }
        }
    }
    unsafe { CloseHandle(snap) };
    out
}

/// A thread's instruction and stack pointers (32-bit game), read while it is suspended.
fn context(id: u32) -> Option<(usize, usize)> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, GetThreadContext};
    use windows_sys::Win32::System::Threading::{OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_SUSPEND_RESUME};
    let thread = unsafe { OpenThread(THREAD_GET_CONTEXT | THREAD_SUSPEND_RESUME, 0, id) };
    if thread.is_null() {
        return None;
    }
    let mut c: CONTEXT = unsafe { std::mem::zeroed() };
    #[cfg(target_arch = "x86")]
    {
        c.ContextFlags = windows_sys::Win32::System::Diagnostics::Debug::CONTEXT_FULL_X86;
    }
    #[cfg(target_arch = "x86_64")]
    {
        c.ContextFlags = windows_sys::Win32::System::Diagnostics::Debug::CONTEXT_FULL_AMD64;
    }
    unsafe { SuspendThread(thread) };
    let ok = unsafe { GetThreadContext(thread, &mut c) } != 0;
    unsafe {
        ResumeThread(thread);
        CloseHandle(thread);
    }
    #[cfg(target_arch = "x86")]
    let r = (c.Eip as usize, c.Esp as usize);
    #[cfg(target_arch = "x86_64")]
    let r = (c.Rip as usize, c.Rsp as usize);
    ok.then_some(r)
}
