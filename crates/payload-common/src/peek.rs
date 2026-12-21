//! `WAL_PEEK=<address>[,<address>...]` (debugging, profile `env`): the game's 32-bit values at
//! these absolute addresses logged every `WAL_PEEK_EVERY` seconds (default 2) during the first
//! minute, to follow a game's state (a flag a thread waits on) without a debugger.
//! `@<address>`: an address of the executable at its preferred base (0x400000 for 32-bit), moved
//! to where it was loaded (a `DYNAMIC_BASE` game relocated by ASLR: Dariusburst).

use std::time::Duration;

use crate::log;

pub fn init() {
    let Ok(spec) = std::env::var("WAL_PEEK") else { return };
    // `<address>` or `[<address>]+<offset>` (the value at address + offset, followed)
    let (base, preferred) = image_base();
    log!("peek: executable at {base:#x} (preferred {preferred:#x})");
    let hex = |t: &str| {
        let t = t.trim();
        match t.strip_prefix('@') {
            Some(a) => usize::from_str_radix(a.trim_start_matches("0x"), 16).ok().map(|a| a.wrapping_sub(preferred).wrapping_add(base)),
            None => usize::from_str_radix(t.trim_start_matches("0x"), 16).ok(),
        }
    };
    let addresses: Vec<(String, usize, Option<usize>)> = spec
        .split(',')
        .filter_map(|a| {
            let a = a.trim();
            if let Some(rest) = a.strip_prefix('[') {
                let (ptr, off) = rest.split_once(']')?;
                Some((a.to_string(), hex(ptr)?, Some(off.trim().strip_prefix('+').map_or(Some(0), hex)?)))
            } else {
                Some((a.to_string(), hex(a)?, None))
            }
        })
        .collect();
    if addresses.is_empty() {
        return;
    }
    let every = std::env::var("WAL_PEEK_EVERY").ok().and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(2.0).max(0.1);
    std::thread::spawn(move || {
        let rounds = (60.0 / every) as u32;
        for round in 0..=rounds {
            let values: Vec<String> = addresses
                .iter()
                .map(|(name, a, off)| {
                    let v = match off {
                        None => read(*a),
                        Some(off) => read(*a).and_then(|p| read(p as usize + off)),
                    };
                    format!("{name}={}", v.map_or("?".into(), |v| format!("{v:#x}")))
                })
                .collect();
            log!("peek: {:.1}s {}", round as f64 * every, values.join(" "));
            std::thread::sleep(Duration::from_secs_f64(every));
        }
    });
}

/// The executable's load address and the base `@` addresses are given at: 0x400000 for 32-bit,
/// 0x140000000 for 64-bit (the linkers' defaults; the loader rewrites the header's `ImageBase`
/// to the load address).
fn image_base() -> (usize, usize) {
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    (base, if cfg!(target_pointer_width = "64") { 0x1_4000_0000u64 as usize } else { 0x40_0000 })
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
    // the wide one too (amdaemon's messages)
    if let Some(o) = unsafe { crate::iat::hook("kernel32.dll", "OutputDebugStringW", debug_string_w as *const () as usize) } {
        ORIG_DEBUG_W.store(o, std::sync::atomic::Ordering::Relaxed);
    }
}

static ORIG_DEBUG_W: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A NUL-terminated UTF-16 string's text.
fn wide_text(text: *const u16) -> String {
    let len = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) })
}

unsafe extern "system" fn debug_string_w(text: *const u16) {
    if !text.is_null() {
        log!("debug: {}", wide_text(text).trim_end());
    }
    let orig: unsafe extern "system" fn(*const u16) = unsafe { std::mem::transmute(ORIG_DEBUG_W.load(std::sync::atomic::Ordering::Relaxed)) };
    unsafe { orig(text) };
}

#[cfg(test)]
mod debug_string_tests {
    #[test]
    fn wide_text_read() {
        let w: Vec<u16> = "amdaemon: error\n\0".encode_utf16().collect();
        assert_eq!(super::wide_text(w.as_ptr()), "amdaemon: error\n");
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
        // (waiting threads: the modules' addresses on their stacks, the waits' callers)
        let mut waits: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
        let mut samples = 0;
        for _ in 0..300 {
            for id in threads().into_iter().filter(|t| *t != me) {
                let Some((ip, sp)) = context(id) else { continue };
                let in_game = ip >= base && ip < base + size;
                // a wait's stub (ntdll): not where the game works
                if !in_game && ntdll_range().is_some_and(|(b, s)| ip >= b && ip < b + s) {
                    let mut seen = std::collections::HashSet::new();
                    for i in 0..(if cfg!(target_pointer_width = "64") { 160 } else { 96 }) {
                        if let Some(v) = read_ptr(sp + i * size_of::<usize>())
                            && let Some(name) = module_offset(v)
                            && !name.starts_with("ntdll")
                            && seen.insert(name.clone())
                        {
                            *waits.entry(name).or_default() += 1;
                        }
                    }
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
        // one snapshot of each thread's stack (the process's first thread: its main one)
        for id in threads().into_iter().filter(|t| *t != me) {
            let Some((ip, sp)) = context(id) else { continue };
            let mut chain = vec![module_offset(ip).unwrap_or_else(|| format!("{ip:#x}"))];
            for i in 0..(if cfg!(target_pointer_width = "64") { 400 } else { 200 }) {
                if let Some(v) = read_ptr(sp + i * size_of::<usize>())
                    && let Some(name) = module_offset(v)
                    && chain.last() != Some(&name)
                {
                    chain.push(name);
                    if chain.len() >= 14 {
                        break;
                    }
                }
            }
            log!("sample: thread {id}: {}", chain.join(" < "));
        }
        let mut waits: Vec<(String, u32)> = waits.into_iter().collect();
        waits.sort_by(|a, b| b.1.cmp(&a.1));
        for (a, n) in waits.into_iter().take(60) {
            log!("sample: waiting under {a} x{n}");
        }
    });
}

/// A pointer-sized value at `address`, when readable.
fn read_ptr(address: usize) -> Option<usize> {
    let lo = read(address)? as usize;
    if cfg!(target_pointer_width = "64") {
        let hi = read(address + 4)? as usize;
        Some(((hi as u64) << 32 | lo as u64) as usize)
    } else {
        Some(lo)
    }
}

/// `module+offset` of an address in a loaded module's code (its first page skipped: headers).
fn module_offset(address: usize) -> Option<String> {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW,
    };
    if address < 0x10000 {
        return None;
    }
    let mut module = std::ptr::null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    if unsafe { GetModuleHandleExW(flags, address as *const u16, &mut module) } == 0 || module.is_null() {
        return None;
    }
    let base = module as usize;
    if address < base + 0x1000 {
        return None;
    }
    let mut name = [0u16; 260];
    let n = unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) } as usize;
    let path = String::from_utf16_lossy(&name[..n]);
    let file = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_lowercase();
    Some(format!("{file}+{:#x}", address - base))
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

