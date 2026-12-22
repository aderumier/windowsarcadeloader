//! Crash reporter: logs the first access violations of the game process with registers and
//! a symbolized stack scan (`module+offset` of every stack value pointing into a module).
//! Wine's own traces only give the faulting address; this shows which game code led there.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::Diagnostics::Debug::{AddVectoredExceptionHandler, EXCEPTION_POINTERS};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
    GetModuleHandleExW,
};

use crate::log;

/// `len` bytes at `addr` can be read. The handler must never fault itself: a fault while
/// reporting left Music GunGun! 2 hanging (stack scan past the top of a new thread's stack).
/// `IsBadReadPtr` raises a first-chance access violation on unmapped addresses (a VEH-visible
/// AV under wine 11.18, one per call, exhausting the report quota): a `VirtualQuery` page
/// walk instead.
pub fn readable(addr: usize, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery,
    };
    addr >= 0x10000 && {
        let end = addr.saturating_add(len);
        let mut page = addr & !0xFFF;
        while page < end {
            let mut info = MEMORY_BASIC_INFORMATION::default();
            if unsafe { VirtualQuery(page as *const _, &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
                return false;
            }
            if info.State != MEM_COMMIT || info.Protect & (PAGE_NOACCESS | PAGE_GUARD) != 0 {
                return false;
            }
            page = (info.BaseAddress as usize).wrapping_add(info.RegionSize as usize).max(page + 1);
        }
        true
    }
}

const EXCEPTION_ACCESS_VIOLATION: i32 = 0xC000_0005_u32 as i32;
/// MSVC C++ `throw` (`'msc'`).
const EXCEPTION_MSVC_CPP: i32 = 0xE06D_7363_u32 as i32;
const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
const MAX_REPORTS: u32 = 8;

/// Reports per kind: `WAL_CRASH_REPORTS` (default 8; a game throwing at boot uses them up).
fn max_reports() -> u32 {
    static MAX: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MAX.get_or_init(|| std::env::var("WAL_CRASH_REPORTS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(MAX_REPORTS))
}

// Separate quotas: a burst of C++ exceptions (the game's fatal-error throw path dispatches
// several before the dialog) must not suppress the access-violation dump, which carries the
// real crash stack (the report quota was otherwise exhausted before the fatal AV).
static AV_REPORTS: AtomicU32 = AtomicU32::new(0);
static CPP_REPORTS: AtomicU32 = AtomicU32::new(0);
static ILL_REPORTS: AtomicU32 = AtomicU32::new(0);
const EXCEPTION_ILLEGAL_INSTRUCTION: i32 = 0xC000001Du32 as i32;

/// `WAL_CRASH_DUMP=<file>`: the executable's image (`SizeOfImage` from its base, the unreadable
/// pages zeros) written there at the first illegal instruction or access violation reported.
fn dump_image() {
    let Ok(path) = std::env::var("WAL_CRASH_DUMP") else { return };
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.swap(true, Ordering::Relaxed) {
        return;
    }
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    let size = unsafe { std::ptr::read_volatile((base + std::ptr::read_volatile((base + 0x3C) as *const u32) as usize + 0x50) as *const u32) } as usize;
    let mut image = vec![0u8; size];
    for page in (0..size).step_by(0x1000) {
        if readable(base + page, 0x1000) {
            unsafe { std::ptr::copy_nonoverlapping((base + page) as *const u8, image[page..].as_mut_ptr(), 0x1000.min(size - page)) };
        }
    }
    match std::fs::write(path.trim(), &image) {
        Ok(()) => log!("crash: image {base:#x} ({size:#x} bytes) written to {}", path.trim()),
        Err(e) => log!("crash: {}: {e}", path.trim()),
    }
}

pub fn init() {
    unsafe { AddVectoredExceptionHandler(1, Some(handler)) };
    let wine = crate::registry::under_wine();
    if !wine {
        unsafe { AddVectoredExceptionHandler(1, Some(thread_name_handler)) };
    }
    // (under Wine on request, `WAL_EXIT_TRACE=1`: a game ending silently)
    if !wine || std::env::var("WAL_EXIT_TRACE").is_ok_and(|v| v.trim() == "1") {
        // who ends the game, with which code (an old C runtime's abort() is a silent
        // ExitProcess(3): Arctic Thunder, Ultimate Arctic Thunder on native Windows)
        STARTED.get_or_init(std::time::Instant::now);
        // (a second later: the game module and its folder set by the system payload first)
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(1));
            crate::late_hooks::hook("kernel32.dll", "ExitProcess", exit_process as *const () as usize, &ORIG_EXIT_PROCESS);
        });
    }
}

static ORIG_EXIT_PROCESS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn exit_process(code: u32) {
    if logged_exit(code, STARTED.get().map_or(0, |t| t.elapsed().as_secs())) {
        let mut frames = [std::ptr::null_mut::<std::ffi::c_void>(); 12];
        let n = unsafe { windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(1, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
        let callers: Vec<String> = frames[..n].iter().map(|&f| symbolize(f as usize).unwrap_or_else(|| format!("{f:?}"))).collect();
        log!("exit: ExitProcess({code:#x}) from {}", callers.join(" < "));
    }
    let orig: unsafe extern "system" fn(u32) = unsafe { std::mem::transmute(ORIG_EXIT_PROCESS.load(Ordering::Relaxed)) };
    unsafe { orig(code) }
}

/// The payload unloaded at the process' end (its `DLL_PROCESS_DETACH`, `reserved` set): in the
/// first minute, who ended it (any way but TerminateProcess: the C runtime DLL's exit, which
/// the executable's ExitProcess import hook misses: ReVolt on native Windows).
pub fn at_process_exit() {
    let secs = STARTED.get().map_or(u64::MAX, |t| t.elapsed().as_secs());
    // ExitProcess sets the status before the DLLs are detached (STILL_ACTIVE: not known)
    let mut code = 0u32;
    unsafe { windows_sys::Win32::System::Threading::GetExitCodeProcess(windows_sys::Win32::System::Threading::GetCurrentProcess(), &mut code) };
    let code = if code == 259 { 0 } else { code };
    if !logged_exit(code, secs) {
        return;
    }
    let mut frames = [std::ptr::null_mut::<std::ffi::c_void>(); 24];
    let n = unsafe { windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(0, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
    let callers: Vec<String> = frames[..n].iter().map(|&f| symbolize(f as usize).unwrap_or_else(|| format!("{f:?}"))).collect();
    log!("exit: process ending with code {code:#x} after {secs} s, from {}", callers.join(" < "));
}

/// When the payload started (early clean exits are failures to start: ReVolt's exit 0 after
/// its display mode change, native Windows).
static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// An exit worth its callers in the log: a failure (not 0), or a clean one in the first minute.
fn logged_exit(code: u32, secs: u64) -> bool {
    code != 0 || secs < 60
}

#[cfg(test)]
mod exit_tests {
    #[test]
    fn failures_logged() {
        assert!(super::logged_exit(3, 600));
        assert!(super::logged_exit(0xC000_0005, 600));
        assert!(super::logged_exit(0, 5));
        assert!(!super::logged_exit(0, 600));
    }
}

/// The Visual C++ "set thread name" exception (`RaiseException(0x406D1388)`, for a debugger).
const MS_VC_THREAD_NAME: u32 = 0x406D_1388;

/// Native Windows: the thread name exception continued (its `RaiseException` returns), as
/// Wine does without a debugger. Arctic Thunder raises it with no handler of its own: Windows
/// ended the process at once (exit code 0x406D1388).
unsafe extern "system" fn thread_name_handler(info: *mut EXCEPTION_POINTERS) -> i32 {
    let code = unsafe { (*(*info).ExceptionRecord).ExceptionCode } as u32;
    if continued_exception(code) {
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            log!("crash: thread name exception (0x406D1388) continued");
        }
        return -1; // EXCEPTION_CONTINUE_EXECUTION
    }
    EXCEPTION_CONTINUE_SEARCH
}

static OTHER_REPORTS: AtomicUsize = AtomicUsize::new(0);

/// An exception code worth logging: not a system status of its own report (access violation,
/// ...), not the debugger notifications programs raise routinely (OutputDebugString, thread
/// names, breakpoints, C++ / CLR / Delphi exceptions).
fn unusual_exception(code: u32) -> bool {
    // system codes that end a process (stack buffer overrun, stack overflow, heap corruption)
    if matches!(code, 0xC000_0409 | 0xC000_00FD | 0xC000_0374) {
        return true;
    }
    // `WAL_CRASH_ALL=1`: every code but the thread name's and the debug strings' (logged as
    // text, `debug_string`): an engine's own crash handler catching what the others skip
    // (JoJo's Last Survivor's "Fatal error!" box)
    if all_exceptions() {
        return !matches!(code, MS_VC_THREAD_NAME | 0x4001_0006 | 0x4001_000A) && code != EXCEPTION_ACCESS_VIOLATION as u32 && code != EXCEPTION_MSVC_CPP as u32;
    }
    !matches!(code, 0x4001_0006 | 0x4001_000A | MS_VC_THREAD_NAME | 0x8000_0003 | 0x8000_0004 | 0xE06D_7363 | 0xE043_4352 | 0xE043_4F4D | 0x0EED_FADE | 0x0EED_FACE | 0xC000_0005 | 0xC000_001D)
        && code & 0xF000_0000 != 0xC000_0000
}

#[cfg(test)]
mod unusual_exception_tests {
    #[test]
    fn program_codes_only() {
        assert!(super::unusual_exception(3));
        assert!(super::unusual_exception(0x2000_0001));
        assert!(!super::unusual_exception(0x4001_0006));
        assert!(!super::unusual_exception(0xE06D_7363));
        assert!(!super::unusual_exception(0xC000_0094));
        assert!(!super::unusual_exception(0x406D_1388));
        assert!(super::unusual_exception(0xC000_0409)); // stack buffer overrun
        assert!(super::unusual_exception(0xC000_00FD)); // stack overflow
    }
}

fn all_exceptions() -> bool {
    static ALL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ALL.get_or_init(|| std::env::var("WAL_CRASH_ALL").is_ok_and(|v| v.trim() == "1"))
}

/// `WAL_CRASH_ALL=1`: an OutputDebugStringA exception's text (parameters: length, string).
fn debug_string(record: &windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD) {
    let (len, text) = (record.ExceptionInformation[0], record.ExceptionInformation[1]);
    if len == 0 || len > 4096 || !readable(text, len) {
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(text as *const u8, len) };
    log!("debug: {}", String::from_utf8_lossy(bytes).trim_end_matches(['\0', '\r', '\n']));
}

fn continued_exception(code: u32) -> bool {
    code == MS_VC_THREAD_NAME
}

#[cfg(test)]
mod thread_name_tests {
    #[test]
    fn only_the_thread_name_exception() {
        assert!(super::continued_exception(0x406D_1388));
        assert!(!super::continued_exception(0xC000_0005));
        assert!(!super::continued_exception(0xE06D_7363));
    }
}

/// `module+offset` for an address inside a loaded module.
/// Memory outside every module: its allocation, and whether an image (MZ) is mapped there.
fn region(addr: usize) -> Option<String> {
    use windows_sys::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION};
    let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { VirtualQuery(addr as *const _, &mut mbi, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
        return None;
    }
    let base = mbi.AllocationBase as usize;
    let image = readable(base, 2) && unsafe { std::ptr::read_volatile(base as *const u16) } == 0x5a4d;
    Some(format!("[allocation {base:#x}+{:#x}{}, protect {:#x}]", addr - base, if image { " MZ" } else { "" }, mbi.Protect))
}

/// Code outside every module in a Mono game: the JIT-compiled managed method holding it.
fn mono_symbol(addr: usize) -> Option<String> {
    use std::ffi::{c_char, c_void, CStr};
    let mono = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(windows_sys::w!("mono.dll")) };
    if mono.is_null() {
        return None;
    }
    let export = |name: &CStr| unsafe { windows_sys::Win32::System::LibraryLoader::GetProcAddress(mono, name.as_ptr().cast()) };
    let (root, find, method, start, full) = (
        export(c"mono_domain_get")?,
        export(c"mono_jit_info_table_find")?,
        export(c"mono_jit_info_get_method")?,
        export(c"mono_jit_info_get_code_start")?,
        export(c"mono_method_full_name")?,
    );
    unsafe {
        let root: unsafe extern "C" fn() -> *mut c_void = std::mem::transmute(root);
        let find: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void = std::mem::transmute(find);
        let method: unsafe extern "C" fn(*mut c_void) -> *mut c_void = std::mem::transmute(method);
        let start: unsafe extern "C" fn(*mut c_void) -> usize = std::mem::transmute(start);
        let full: unsafe extern "C" fn(*mut c_void, i32) -> *const c_char = std::mem::transmute(full);
        // the thread's domain (Unity's child domain), then the root domain
        let mut ji = std::ptr::null_mut();
        for domain in [root(), export(c"mono_get_root_domain").map_or(std::ptr::null_mut(), |f| {
            let f: unsafe extern "C" fn() -> *mut c_void = std::mem::transmute(f);
            f()
        })] {
            if !domain.is_null() {
                ji = find(domain, addr as *mut c_void);
                if !ji.is_null() {
                    break;
                }
            }
        }
        if ji.is_null() {
            return None;
        }
        let m = method(ji);
        let name = if m.is_null() { std::ptr::null() } else { full(m, 1) };
        let name = if name.is_null() { "?".into() } else { CStr::from_ptr(name).to_string_lossy().into_owned() };
        Some(format!("[managed] {name}+{:#x}", addr - start(ji)))
    }
}

pub fn symbolize(addr: usize) -> Option<String> {
    let mut module: HMODULE = std::ptr::null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    if unsafe { GetModuleHandleExW(flags, addr as *const u16, &mut module) } == 0 || module.is_null() {
        return mono_symbol(addr);
    }
    let mut name = [0u16; 260];
    let n = unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) } as usize;
    let path = String::from_utf16_lossy(&name[..n]);
    let file = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_string();
    Some(format!("{file}+{:#x}", addr - module as usize))
}

unsafe extern "system" fn handler(info: *mut EXCEPTION_POINTERS) -> i32 {
    let record = unsafe { &*(*info).ExceptionRecord };
    let code = record.ExceptionCode;
    let reports = if code == EXCEPTION_ACCESS_VIOLATION {
        &AV_REPORTS
    } else if code == EXCEPTION_ILLEGAL_INSTRUCTION {
        // a protector's code decrypted wrong (CHUNITHM SUPERSTAR's amdaemon): its bytes, the
        // image (`WAL_CRASH_DUMP`)
        let addr = record.ExceptionAddress as usize;
        if ILL_REPORTS.fetch_add(1, Ordering::Relaxed) < 4 {
            let bytes: String = if readable(addr.saturating_sub(16), 48) {
                (0..48).map(|i| format!("{:02x}", unsafe { std::ptr::read_volatile((addr - 16 + i) as *const u8) })).collect()
            } else {
                String::new()
            };
            log!("crash: illegal instruction at {addr:#x} ({}), bytes from -16: {bytes}", symbolize(addr).unwrap_or_default());
            log_context(info, false);
            dump_image();
        }
        return EXCEPTION_CONTINUE_SEARCH;
    } else if code == EXCEPTION_MSVC_CPP {
        &CPP_REPORTS
    } else if code as u32 == 0x4001_0006 && all_exceptions() {
        debug_string(record);
        return EXCEPTION_CONTINUE_SEARCH;
    } else {
        // a program's own exception code (RaiseException): Arctic Thunder ended by an unhandled
        // exception 0x3 on native Windows, nothing in the log
        if unusual_exception(code as u32) && OTHER_REPORTS.fetch_add(1, Ordering::Relaxed) < 4 {
            let addr = record.ExceptionAddress as usize;
            let params: Vec<String> = record.ExceptionInformation[..(record.NumberParameters as usize).min(4)].iter().map(|p| format!("{p:#x}")).collect();
            log!("crash: [tid {:x}] exception {:#x} at {addr:#x} ({}), flags {:#x}, parameters [{}]", unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }, code as u32, symbolize(addr).unwrap_or_default(), record.ExceptionFlags, params.join(", "));
            log_context(info, false);
        }
        return EXCEPTION_CONTINUE_SEARCH;
    };
    if reports.fetch_add(1, Ordering::Relaxed) >= max_reports() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let addr = record.ExceptionAddress as usize;
    log!(
        "crash: [tid {:x}] {}",
        unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() },
        if code == EXCEPTION_MSVC_CPP { "C++ exception" } else { "access violation" }
    );
    if code == EXCEPTION_MSVC_CPP {
        log_cpp_exception(record);
    } else {
        log_access_violation(record, addr);
        dump_image();
    }
    log_context(info, code == EXCEPTION_ACCESS_VIOLATION);
    EXCEPTION_CONTINUE_SEARCH
}

/// C++ exception thrown by the game (an uncaught one ends in "Runtime Error! ... terminate it in
/// an unusual way"): the thrown type (32-bit ThrowInfo: absolute pointers, 64-bit: module
/// offsets) and, for
/// `std::exception`, its message (`{vfptr, const char* what, ...}`).
fn log_cpp_exception(record: &windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD) {
    let (object, throw_info) = (record.ExceptionInformation[1], record.ExceptionInformation[2]);
    #[allow(unused_mut)]
    let mut name = String::new();
    #[cfg(target_arch = "x86")]
    unsafe {
        let at = |a: usize| if readable(a, 4) { Some(std::ptr::read_volatile(a as *const usize)) } else { None };
        // ThrowInfo +0xC -> CatchableTypeArray {n, types[]}; CatchableType +4 -> TypeDescriptor, name at +8
        if let Some(types) = at(throw_info + 0xC)
            && let Some(first) = at(types + 4)
            && let Some(desc) = at(first + 4)
            && readable(desc + 8, 64)
        {
            name = (0..64).map(|i| std::ptr::read_volatile((desc + 8 + i) as *const u8)).take_while(|b| *b != 0).map(|b| b as char).collect();
        }
        if let Some(what) = at(object + 4)
            && readable(what, 1)
        {
            let text: String = (0..160)
                .map(|i| if readable(what + i, 1) { std::ptr::read_volatile((what + i) as *const u8) } else { 0 })
                .take_while(|b| *b != 0)
                .map(|b| if (0x20..0x7f).contains(&b) { b as char } else { '.' })
                .collect();
            log!("crash: C++ exception what: {text}");
        }
        // other exception classes (Anark's CAKExceptionClass: its message and source file in
        // UTF-16 inside the object): the object's text runs
        let mut runs = Vec::new();
        let mut run = String::new();
        let mut i = 0;
        while i < 0x2000 && readable(object + i, 2) && runs.len() < 6 {
            let c = std::ptr::read_volatile((object + i) as *const u16);
            if (0x20..0x7f).contains(&c) {
                run.push(c as u8 as char);
            } else {
                if run.len() >= 6 {
                    runs.push(std::mem::take(&mut run));
                }
                run.clear();
            }
            i += 2;
        }
        if !runs.is_empty() {
            log!("crash: C++ exception text: {}", runs.join(" | "));
        }
    }
    // 64-bit ThrowInfo: 32-bit offsets from the throwing module (ExceptionInformation[3])
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let module = record.ExceptionInformation[3];
        let rva = |a: usize| if readable(a, 4) { Some(module + std::ptr::read_volatile(a as *const u32) as usize) } else { None };
        if module != 0
            && let Some(types) = rva(throw_info + 0xC)
            && let Some(first) = rva(types + 4)
            && let Some(desc) = rva(first + 4)
            && readable(desc + 16, 64)
        {
            name = (0..64).map(|i| std::ptr::read_volatile((desc + 16 + i) as *const u8)).take_while(|b| *b != 0).map(|b| b as char).collect();
        }
        if readable(object + 8, 8) {
            let what = std::ptr::read_volatile((object + 8) as *const usize);
            if readable(what, 1) {
                let text: String = (0..160)
                    .map(|i| if readable(what + i, 1) { std::ptr::read_volatile((what + i) as *const u8) } else { 0 })
                    .take_while(|b| *b != 0)
                    .map(|b| if (0x20..0x7f).contains(&b) { b as char } else { '.' })
                    .collect();
                log!("crash: C++ exception what: {text}");
            }
        }
    }
    log!("crash: C++ exception {name} (object {object:#x}, throw info {throw_info:#x}) at {:#x}", record.ExceptionAddress as usize);
    // `_com_error` {vtable, HRESULT, ...}: the failed call's result (Mario Kart Arcade GP DX's
    // Direct3D 10 device refused on native Windows)
    if is_com_error(&name) && readable(object + size_of::<usize>(), 4) {
        let hr = unsafe { std::ptr::read_volatile((object + size_of::<usize>()) as *const u32) };
        log!("crash: _com_error HRESULT {hr:#010x}");
    }
}

fn is_com_error(type_name: &str) -> bool {
    type_name.contains("_com_error@@")
}

#[cfg(test)]
mod com_error_tests {
    #[test]
    fn com_error_type() {
        assert!(super::is_com_error(".?AV_com_error@@"));
        assert!(!super::is_com_error(".?AVexception@std@@"));
    }
}

fn log_access_violation(record: &windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD, addr: usize) {
    let (op, target) = (record.ExceptionInformation[0], record.ExceptionInformation[1]);
    log!(
        "crash: access violation ({} {target:#x}) at {addr:#x} {}",
        if op == 1 { "writing" } else { "reading" },
        symbolize(addr).or_else(|| region(addr)).unwrap_or_default()
    );
    // write overrun: show what was being written just below the faulting address
    if op == 1 && target > 0x10000 && readable(target - 160, 160) {
        let start = target - 160;
        let bytes: Vec<u8> = (start..target).map(|a| unsafe { std::ptr::read_volatile(a as *const u8) }).collect();
        let text: String = bytes.iter().map(|b| if (0x20..0x7f).contains(b) { *b as char } else { '.' }).collect();
        log!("crash: bytes before {target:#x}: {text}");
    }
}

fn log_context(info: *mut EXCEPTION_POINTERS, raw_stack: bool) {
    let _ = (info, raw_stack);
    #[cfg(target_arch = "x86")]
    unsafe {
        let c = &*(*info).ContextRecord;
        log!(
            "crash: eip={:08x} eax={:08x} ebx={:08x} ecx={:08x} edx={:08x} esi={:08x} edi={:08x} ebp={:08x} esp={:08x}",
            c.Eip, c.Eax, c.Ebx, c.Ecx, c.Edx, c.Esi, c.Edi, c.Ebp, c.Esp
        );
        // For an access violation the first stack word is the return address of the faulting
        // call: dump the raw stack top even for words that do not resolve to a module.
        if raw_stack {
            let esp = c.Esp as usize;
            if readable(esp, 128) {
                let words: Vec<String> = (0..32)
                    .map(|i| format!("{:08x}", std::ptr::read_volatile((esp + i * 4) as *const usize)))
                    .collect();
                log!("crash:   raw stack: {}", words.join(" "));
            }
        }
        // EBP frame chain: [ebp] = caller ebp, [ebp+4] = return address
        let mut ebp = c.Ebp as usize;
        for depth in 0..16 {
            if ebp < 0x10000 || ebp % 4 != 0 || ebp < c.Esp as usize || ebp > c.Esp as usize + 0x100000 || !readable(ebp, 8) {
                break;
            }
            let frame = ebp as *const usize;
            let ret = std::ptr::read_volatile(frame.add(1));
            log!("crash:   frame {depth}: return {ret:#010x} {}", symbolize(ret).unwrap_or_default());
            ebp = std::ptr::read_volatile(frame);
        }
        // stack scan: return addresses into modules
        let esp = c.Esp as usize as *const usize;
        let mut found = 0;
        for i in 0..4096 {
            if !readable(esp.add(i) as usize, 4) {
                break;
            }
            let v = std::ptr::read_volatile(esp.add(i));
            if v < 0x10000 {
                continue;
            }
            if let Some(sym) = symbolize(v) {
                log!("crash:   [esp+{:#05x}] {v:#010x} {sym}", i * 4);
                found += 1;
                if found >= 48 {
                    break;
                }
            }
        }
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let c = &*(*info).ContextRecord;
        log!(
            "crash: rip={:016x} rax={:016x} rbx={:016x} rcx={:016x} rdx={:016x} rsi={:016x} rdi={:016x} rsp={:016x} r8={:016x} r9={:016x}",
            c.Rip, c.Rax, c.Rbx, c.Rcx, c.Rdx, c.Rsi, c.Rdi, c.Rsp, c.R8, c.R9
        );
        log!("crash: rbp={:016x} r10={:016x} r11={:016x} r12={:016x} r13={:016x} r14={:016x} r15={:016x}", c.Rbp, c.R10, c.R11, c.R12, c.R13, c.R14, c.R15);
        // no frame pointers on x64: scan the stack for return addresses into modules
        let rsp = c.Rsp as usize as *const usize;
        let mut found = 0;
        for i in 0..4096 {
            if !readable(rsp.add(i) as usize, 8) {
                break;
            }
            let v = std::ptr::read_volatile(rsp.add(i));
            if v < 0x10000 {
                continue;
            }
            if let Some(sym) = symbolize(v) {
                log!("crash:   [rsp+{:#05x}] {v:#018x} {sym}", i * 8);
                found += 1;
                if found >= 32 {
                    break;
                }
            }
        }
    }
}

/// Hang reporter: `heartbeat()` is called by the game's main loop (a per-frame API call);
/// when it stops for 5 s, the thread that called it last is suspended and its instruction
/// pointer and the module addresses on its stack are logged (`hang:` lines), once per stall,
/// at most 3 times, then 20 samples of its instruction pointer (a loop that is not a wait).
/// The game window "not responding" without a crash: what it waits on.
pub fn heartbeat() {
    use std::sync::atomic::AtomicU64;
    use std::sync::Once;
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;

    static LAST: AtomicU64 = AtomicU64::new(0);
    static THREAD: AtomicU32 = AtomicU32::new(0);
    static START: Once = Once::new();
    LAST.store(unsafe { GetTickCount64() }, Ordering::Relaxed);
    THREAD.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    START.call_once(|| {
        std::thread::spawn(|| {
            let mut reported = false;
            let mut dumps = 0;
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let idle = unsafe { GetTickCount64() }.saturating_sub(LAST.load(Ordering::Relaxed));
                if idle < 5000 {
                    reported = false;
                } else if !reported && dumps < 3 {
                    reported = true;
                    dumps += 1;
                    log!("hang: main loop stopped for {idle} ms");
                    let main = THREAD.load(Ordering::Relaxed);
                    dump_thread(main, 48, true);
                    // what the main thread may wait on: the game's other threads
                    for id in other_threads(main) {
                        dump_thread(id, 16, true);
                    }
                    // where a busy main thread loops: its instruction pointer sampled
                    let samples: Vec<String> = (0..20)
                        .filter_map(|_| {
                            std::thread::sleep(std::time::Duration::from_millis(50));
                            thread_ip(main)
                        })
                        .map(|ip| format!("{ip:#x}"))
                        .collect();
                    log!("hang: main thread samples {}", samples.join(" "));
                }
            }
        });
    });
}

/// `WAL_DUMP_THREADS_AT=<seconds>[,<seconds>...]` (profile `env`): at these times after the
/// payload start, every thread's instruction pointer and the module addresses on its stack are
/// logged (`hang:` lines). Where a game sits on a screen it never leaves while its loop runs.
/// `WAL_WATCH_WINDOW=1`: the game window's thread pinged every second (`WM_NULL`, 3 s); while
/// it does not answer (what GNOME reports as "not responding") its stack and the other threads'
/// are logged once per stall (`hang:` lines), at most 3 times.
pub fn watch_window(window: fn() -> *mut core::ffi::c_void) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_NULL};
    if std::env::var("WAL_WATCH_WINDOW").map_or(true, |v| v.trim() != "1") {
        return;
    }
    std::thread::spawn(move || {
        let (mut stalled, mut dumps) = (false, 0);
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let hwnd = window();
            if hwnd.is_null() {
                continue;
            }
            let start = std::time::Instant::now();
            let mut result = 0usize;
            let ok = unsafe { SendMessageTimeoutW(hwnd, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 3000, &mut result) } != 0;
            if ok {
                if stalled {
                    log!("hang: window answers again ({} ms)", start.elapsed().as_millis());
                }
                stalled = false;
            } else if !stalled && dumps < 3 {
                stalled = true;
                dumps += 1;
                let thread = unsafe { GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) };
                log!("hang: game window {hwnd:?} not answering for 3 s (thread {thread})");
                dump_thread(thread, 48, true);
                for id in other_threads(thread) {
                    dump_thread(id, 16, true);
                }
            }
        }
    });
}

pub fn dump_threads_at() {
    let Ok(spec) = std::env::var("WAL_DUMP_THREADS_AT") else { return };
    let times: Vec<u64> = spec.split(',').filter_map(|t| t.trim().parse().ok()).collect();
    if times.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        for at in times {
            if let Some(wait) = std::time::Duration::from_secs(at).checked_sub(start.elapsed()) {
                std::thread::sleep(wait);
            }
            log!("hang: thread dump at {at} s");
            log_loader_lock();
            // `WAL_DUMP_MAIN=1`: the process's first thread only (the game's main loop), its
            // waits included, a few stack scans showing what it waits on
            let main_only = std::env::var("WAL_DUMP_MAIN").is_ok_and(|v| v.trim() == "1");
            // `WAL_DUMP_DEPTH=<n>`: code addresses logged per stack (default 24)
            let depth = std::env::var("WAL_DUMP_DEPTH").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(24);
            let mut threads = other_threads(0);
            if main_only {
                threads.truncate(1);
                for _ in 0..5 {
                    dump_thread(threads[0], depth, false);
                    std::thread::sleep(std::time::Duration::from_millis(97));
                }
            } else {
                for &id in &threads {
                    dump_thread(id, depth, false);
                }
            }
            // where the threads run between their waits: 2 s of instruction pointer samples
            let mut seen: Vec<(u32, String, u32)> = Vec::new();
            for _ in 0..200 {
                for &id in &threads {
                    // code outside the modules (a JIT's: Mono, .NET) counted as one place
                    if let Some(sym) = thread_ip(id).map(|ip| symbolize(ip).unwrap_or_else(|| "<jit>".into()))
                        && (main_only || !["ntdll", "win32u", "kernelbase"].iter().any(|p| sym.starts_with(p)))
                    {
                        match seen.iter_mut().find(|(t, s, _)| *t == id && *s == sym) {
                            Some(e) => e.2 += 1,
                            None => seen.push((id, sym, 1)),
                        }
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            for (id, sym, n) in seen {
                log!("hang: thread {id} sampled at {sym} x{n}");
            }
        }
    });
}

/// The process's threads except `main` and the calling one.
fn other_threads(main: u32) -> Vec<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};

    let mut ids = Vec::new();
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return ids;
    }
    let (pid, me) = unsafe { (GetCurrentProcessId(), GetCurrentThreadId()) };
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
    let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == pid && entry.th32ThreadID != main && entry.th32ThreadID != me {
            ids.push(entry.th32ThreadID);
        }
        more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
    }
    unsafe { CloseHandle(snapshot) };
    ids
}

/// A thread's instruction pointer, read while it is suspended.
fn thread_ip(id: u32) -> Option<usize> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, GetThreadContext};
    use windows_sys::Win32::System::Threading::{
        OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_SUSPEND_RESUME,
    };

    let thread = unsafe { OpenThread(THREAD_GET_CONTEXT | THREAD_SUSPEND_RESUME, 0, id) };
    if thread.is_null() {
        return None;
    }
    let mut context: CONTEXT = unsafe { std::mem::zeroed() };
    #[cfg(target_arch = "x86_64")]
    {
        context.ContextFlags = windows_sys::Win32::System::Diagnostics::Debug::CONTEXT_FULL_AMD64;
    }
    #[cfg(target_arch = "x86")]
    {
        context.ContextFlags = windows_sys::Win32::System::Diagnostics::Debug::CONTEXT_FULL_X86;
    }
    unsafe { SuspendThread(thread) };
    let ok = unsafe { GetThreadContext(thread, &mut context) } != 0;
    unsafe {
        ResumeThread(thread);
        CloseHandle(thread);
    }
    #[cfg(target_arch = "x86_64")]
    let ip = context.Rip as usize;
    #[cfg(target_arch = "x86")]
    let ip = context.Eip as usize;
    ok.then_some(ip)
}

fn dump_thread(id: u32, max: usize, unwind_frames: bool) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, GetThreadContext};
    use windows_sys::Win32::System::Threading::{
        OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_SUSPEND_RESUME,
    };

    let thread = unsafe { OpenThread(THREAD_GET_CONTEXT | THREAD_SUSPEND_RESUME, 0, id) };
    if thread.is_null() {
        log!("hang: cannot open thread {id}");
        return;
    }
    let mut context: CONTEXT = unsafe { std::mem::zeroed() };
    #[cfg(target_arch = "x86_64")]
    {
        context.ContextFlags = windows_sys::Win32::System::Diagnostics::Debug::CONTEXT_FULL_AMD64;
    }
    #[cfg(target_arch = "x86")]
    {
        context.ContextFlags = windows_sys::Win32::System::Diagnostics::Debug::CONTEXT_FULL_X86;
    }
    // allocated before the thread stops: it may hold the heap's lock
    let mut words: Vec<usize> = Vec::with_capacity(8192);
    unsafe { SuspendThread(thread) };
    let ok = unsafe { GetThreadContext(thread, &mut context) } != 0;
    #[cfg(target_arch = "x86_64")]
    let (ip, sp) = (context.Rip as usize, context.Rsp as usize);
    #[cfg(target_arch = "x86")]
    let (ip, sp) = (context.Eip as usize, context.Esp as usize);
    // the stack copied while the thread is stopped, its words looked up once it runs again (a
    // module lookup takes the loader lock, which the stopped thread may hold)
    let word = std::mem::size_of::<usize>();
    if ok {
        for i in 0..8192 {
            let at = sp + i * word;
            if !readable(at, word) {
                break;
            }
            words.push(unsafe { std::ptr::read_volatile(at as *const usize) });
        }
    }
    // x64: the exact call stack from the unwind tables (the stack scan above also shows stale
    // return addresses)
    // (the unwind looks the functions up too: the hang reporter's only, its thread stuck anyway)
    #[cfg(target_arch = "x86_64")]
    let frames = if ok && unwind_frames { unwind(context) } else { Vec::new() };
    #[cfg(not(target_arch = "x86_64"))]
    let _ = unwind_frames;
    unsafe {
        ResumeThread(thread);
        CloseHandle(thread);
    }
    let mut found = Vec::new();
    for (i, &v) in words.iter().enumerate() {
        if v >= 0x10000
            && let Some(sym) = symbolize(v)
        {
            found.push((i * word, v, sym));
            if found.len() >= max {
                break;
            }
        }
    }
    #[cfg(target_arch = "x86_64")]
    for (depth, ip) in frames.iter().enumerate() {
        log!("hang:   thread {id} frame {depth}: {ip:#x} {}", symbolize(*ip).unwrap_or_default());
    }
    if !ok {
        log!("hang: no context for thread {id}");
        return;
    }
    log!("hang: thread {id} at {ip:#x} {} (sp {sp:#x})", symbolize(ip).unwrap_or_default());
    for (off, v, sym) in found {
        log!("hang:   [sp+{off:#06x}] {v:#x} {sym}");
    }
    // the locks its stack names (a wait's critical section is among the words near its top),
    // with their owner: who a deadlocked thread waits for
    let mut locks: Vec<usize> = Vec::new();
    for &v in words.iter().take(256) {
        if !locks.contains(&v)
            && let Some((owner, recursion)) = critical_section(v)
        {
            locks.push(v);
            let place = symbolize(v).unwrap_or_else(|| "heap".into());
            log!("hang:   lock {v:#x} ({place}) held by thread {owner} (x{recursion})");
        }
    }
}

/// The process's loader lock's owner thread logged (`hang:`), when one holds it.
fn log_loader_lock() {
    let peb = peb();
    // PEB.LoaderLock: x86 +0xa0, x64 +0x110
    let at = peb + if cfg!(target_pointer_width = "64") { 0x110 } else { 0xa0 };
    if peb == 0 || !readable(at, std::mem::size_of::<usize>()) {
        return;
    }
    let lock = unsafe { std::ptr::read_volatile(at as *const usize) };
    match critical_section(lock) {
        Some((owner, recursion)) => log!("hang: loader lock held by thread {owner} (x{recursion})"),
        None => log!("hang: loader lock free"),
    }
}

fn peb() -> usize {
    let peb: usize;
    #[cfg(target_arch = "x86")]
    unsafe {
        std::arch::asm!("mov {}, fs:[0x30]", out(reg) peb, options(nostack, readonly, preserves_flags));
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::asm!("mov {}, gs:[0x60]", out(reg) peb, options(nostack, readonly, preserves_flags));
    }
    peb
}

/// A held critical section at `at`: (its owner thread, its recursion count). Recognized by its
/// debug record pointing back to it (`RTL_CRITICAL_SECTION_DEBUG.CriticalSection`).
fn critical_section(at: usize) -> Option<(usize, i32)> {
    let word = std::mem::size_of::<usize>();
    if at < 0x10000 || at % 4 != 0 || !readable(at, 4 * word) {
        return None;
    }
    let read = |a: usize| unsafe { std::ptr::read_volatile(a as *const usize) };
    let debug = read(at);
    if debug < 0x10000 || debug == usize::MAX || !readable(debug, 2 * word) || read(debug + word) != at {
        return None;
    }
    // DebugInfo, LockCount (i32), RecursionCount (i32), OwningThread (a pointer-sized id)
    let recursion = unsafe { std::ptr::read_volatile((at + word + 4) as *const i32) };
    let owner = read(at + word + 8);
    (owner != 0).then_some((owner, recursion))
}

/// The calling thread's frames logged (`prefix` and module+offset per frame), from its caller:
/// what led to a call (a message box shown by the game: its engine's fatal error). The system's
/// own walk, which stops at a frame it cannot follow.
pub fn log_caller_frames(prefix: &str) {
    let mut frames = [std::ptr::null_mut::<core::ffi::c_void>(); 32];
    let n = unsafe { windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(1, 32, frames.as_mut_ptr(), std::ptr::null_mut()) };
    for &ip in &frames[..n as usize] {
        log!("{prefix}   {:#x} {}", ip as usize, symbolize(ip as usize).unwrap_or_default());
    }
}

/// Call stack of a suspended thread's context (x64 unwind data, leaf frames popped).
#[cfg(target_arch = "x86_64")]
fn unwind(mut context: windows_sys::Win32::System::Diagnostics::Debug::CONTEXT) -> Vec<usize> {
    use windows_sys::Win32::System::Diagnostics::Debug::{RtlLookupFunctionEntry, RtlVirtualUnwind, UNW_FLAG_NHANDLER};

    let mut frames = Vec::new();
    for _ in 0..32 {
        let ip = context.Rip;
        if ip < 0x10000 {
            break;
        }
        frames.push(ip as usize);
        let mut base = 0u64;
        let entry = unsafe { RtlLookupFunctionEntry(ip, &mut base, std::ptr::null_mut()) };
        if entry.is_null() {
            // leaf function: the return address is on top of the stack
            let sp = context.Rsp as usize;
            if !readable(sp, 8) {
                break;
            }
            context.Rip = unsafe { std::ptr::read_volatile(sp as *const u64) };
            context.Rsp += 8;
        } else {
            let mut handler_data = std::ptr::null_mut();
            let mut establisher = 0u64;
            unsafe {
                RtlVirtualUnwind(UNW_FLAG_NHANDLER, base, ip, entry, &mut context, &mut handler_data, &mut establisher, std::ptr::null_mut());
            }
        }
        if context.Rip == ip as u64 {
            break;
        }
    }
    frames
}

/// `WAL_IGNORE_TERMINATE_FROM=<rva>`: the process ends asked from the executable's code at
/// this return address are ignored (Teratoma's protector watchdog ends the game about a minute
/// into a level).
#[cfg(target_arch = "x86")]
fn ignored_terminate() -> Option<usize> {
    static RVA: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *RVA.get_or_init(|| std::env::var("WAL_IGNORE_TERMINATE_FROM").ok().and_then(|v| usize::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok()))
}

/// The original `NtTerminateProcess` (its first instruction, then a jump past it).
#[cfg(target_arch = "x86")]
static TERMINATE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `WAL_TRACE_EXIT=1`: logs who ends the process (a game quitting without an error: its
/// `NtTerminateProcess` call, with the return addresses on its stack). ntdll's system call
/// stub starts with `mov eax, <number>`: replaced by a jump, replayed by the trampoline.
#[cfg(target_arch = "x86")]
pub fn trace_exit() {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualProtect};
    let ignore = ignored_terminate();
    if !std::env::var("WAL_TRACE_EXIT").is_ok_and(|v| v.trim() == "1") && ignore.is_none() {
        return;
    }
    unsafe {
        let ntdll = windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
        let Some(f) = windows_sys::Win32::System::LibraryLoader::GetProcAddress(ntdll, c"NtTerminateProcess".as_ptr().cast()) else { return };
        let f = f as usize;
        if (f as *const u8).read() != 0xB8 {
            log!("exit: NtTerminateProcess is not a system call stub, not traced");
            return;
        }
        let tramp = VirtualAlloc(std::ptr::null(), 16, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as *mut u8;
        if tramp.is_null() {
            return;
        }
        std::ptr::copy_nonoverlapping(f as *const u8, tramp, 5);
        tramp.add(5).write(0xE9);
        (tramp.add(6) as *mut i32).write_unaligned((f + 5).wrapping_sub(tramp as usize + 10) as i32);
        TERMINATE.store(tramp as usize, Ordering::Relaxed);
        let mut old = 0;
        VirtualProtect(f as *const _, 5, PAGE_EXECUTE_READWRITE, &mut old);
        (f as *mut u8).write(0xE9);
        ((f + 1) as *mut i32).write_unaligned((terminate as *const () as usize).wrapping_sub(f + 5) as i32);
        VirtualProtect(f as *const _, 5, old, &mut old);
        match ignore {
            Some(rva) => log!("exit: process ends from the executable's +{rva:#x} ignored"),
            None => log!("exit: process ends traced"),
        }
    }
}

#[cfg(target_arch = "x86")]
unsafe extern "system" fn terminate(process: *mut core::ffi::c_void, status: i32) -> i32 {
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    // a protector's watchdog ending the game (its return address on the caller's stack): ignored
    if let Some(rva) = ignored_terminate() {
        let at = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize + rva;
        let sp = &process as *const _ as usize;
        if (0..0x40).any(|i| unsafe { ((sp + i * 4) as *const usize).read() } == at) {
            static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, Ordering::Relaxed) {
                log!("exit: NtTerminateProcess({process:?}, {status:#x}) from +{rva:#x} on thread {thread:#x}: ignored");
            }
            return 0;
        }
    }
    if !std::env::var("WAL_TRACE_EXIT").is_ok_and(|v| v.trim() == "1") {
        let f: unsafe extern "system" fn(*mut core::ffi::c_void, i32) -> i32 = unsafe { std::mem::transmute(TERMINATE.load(Ordering::Relaxed)) };
        return unsafe { f(process, status) };
    }
    log!("exit: NtTerminateProcess({process:?}, {status:#x}) on thread {thread:#x}");
    // `WAL_TRACE_EXIT_THREADS=<address>,...`: the threads whose handles are stored there (a
    // protector's watchdog threads): their state when the process ends
    for a in std::env::var("WAL_TRACE_EXIT_THREADS").unwrap_or_default().split(',').filter_map(|a| usize::from_str_radix(a.trim().trim_start_matches("0x"), 16).ok()) {
        let h = unsafe { (a as *const usize).read() } as *mut core::ffi::c_void;
        let mut code = 0u32;
        let ok = unsafe { windows_sys::Win32::System::Threading::GetExitCodeThread(h, &mut code) };
        let id = unsafe { windows_sys::Win32::System::Threading::GetThreadId(h) };
        log!("exit:   thread handle at {a:#x}: {h:?} id {id:#x} exit code {code:#x} (query {ok})");
    }
    // `WAL_TRACE_EXIT_HANDLES=<address>,...`: the object types of the handles stored there
    for a in std::env::var("WAL_TRACE_EXIT_HANDLES").unwrap_or_default().split(',').filter_map(|a| usize::from_str_radix(a.trim().trim_start_matches("0x"), 16).ok()) {
        let h = unsafe { (a as *const usize).read() };
        log!("exit:   handle at {a:#x}: {h:#x} {}", object_type(h));
    }
    // the return addresses on the caller's stack
    let sp = &process as *const _ as usize - 4;
    let mut shown = 0;
    for i in 0..0x200 {
        let v = unsafe { ((sp + i * 4) as *const usize).read() };
        if let Some(sym) = symbolize(v) {
            log!("exit:   [esp+{:#05x}] {v:#010x} {sym}", i * 4);
            shown += 1;
            if shown == 40 {
                break;
            }
        }
    }
    let f: unsafe extern "system" fn(*mut core::ffi::c_void, i32) -> i32 = unsafe { std::mem::transmute(TERMINATE.load(Ordering::Relaxed)) };
    unsafe { f(process, status) }
}

#[cfg(target_arch = "x86")]
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryObject(handle: usize, class: u32, info: *mut u8, len: u32, ret: *mut u32) -> i32;
}

/// The type name of a handle's object (`ObjectTypeInformation`).
#[cfg(target_arch = "x86")]
fn object_type(h: usize) -> String {
    let mut buf = [0u8; 512];
    let mut ret = 0;
    let status = unsafe { NtQueryObject(h, 2, buf.as_mut_ptr(), buf.len() as u32, &mut ret) };
    if status != 0 {
        return format!("(query status {status:#x})");
    }
    // OBJECT_TYPE_INFORMATION starts with UNICODE_STRING { Length, MaximumLength, Buffer }
    let len = u16::from_le_bytes([buf[0], buf[1]]) as usize / 2;
    let ptr = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize as *const u16;
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
}

/// Debugging (x86-64): hardware breakpoints, `WAL_HW_BREAK=<kind>:<address>,...` (at most 4;
/// kind `x` execution, `w1` / `w2` / `w4` / `w8` a write of that size): each hit logged with
/// its thread's registers and stack (the first 8 per breakpoint; a write's instruction pointer
/// is the instruction after it). Set on every thread, again every 2 s for the new ones.
#[cfg(target_arch = "x86_64")]
pub fn hw_breaks() {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, CONTEXT_DEBUG_REGISTERS_AMD64, SetThreadContext};
    use windows_sys::Win32::System::Threading::{OpenThread, THREAD_SET_CONTEXT};

    let Ok(spec) = std::env::var("WAL_HW_BREAK") else { return };
    let mut regs = [0u64; 4];
    let mut dr7 = 0u64;
    for (i, item) in spec.split(',').filter_map(|s| s.trim().split_once(':')).take(4).enumerate() {
        let Ok(address) = u64::from_str_radix(item.1.trim().trim_start_matches("0x"), 16) else { continue };
        let (rw, len) = match item.0.trim() {
            "x" => (0, 0),
            "w1" => (1, 0),
            "w2" => (1, 1),
            "w8" => (1, 2),
            _ => (1, 3),
        };
        regs[i] = address;
        dr7 |= 1 << (2 * i) | (rw | len << 2) << (16 + 4 * i);
    }
    if dr7 == 0 {
        return;
    }
    unsafe { AddVectoredExceptionHandler(1, Some(hw_break_handler)) };
    log!("crash: hardware breakpoints {regs:x?} (dr7 {dr7:#x})");
    *HW_BREAKS.lock().unwrap_or_else(|e| e.into_inner()) = Some((regs, dr7));
    std::thread::spawn(move || loop {
        let me = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        for id in other_threads(0).into_iter().chain(std::iter::once(me)).filter(|&id| id != me) {
            let thread = unsafe { OpenThread(THREAD_SET_CONTEXT, 0, id) };
            if thread.is_null() {
                continue;
            }
            let mut c: CONTEXT = unsafe { std::mem::zeroed() };
            c.ContextFlags = CONTEXT_DEBUG_REGISTERS_AMD64;
            (c.Dr0, c.Dr1, c.Dr2, c.Dr3, c.Dr7) = (regs[0], regs[1], regs[2], regs[3], dr7);
            unsafe {
                SetThreadContext(thread, &c);
                CloseHandle(thread);
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    });
}

#[cfg(target_arch = "x86_64")]
static HW_BREAKS: std::sync::Mutex<Option<([u64; 4], u64)>> = std::sync::Mutex::new(None);

/// [`hw_breaks`] on the calling thread (a new thread, from the payload's `DllMain`: the
/// short-lived ones end before the next round).
#[cfg(target_arch = "x86_64")]
pub fn hw_break_thread() {
    use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, CONTEXT_DEBUG_REGISTERS_AMD64, SetThreadContext};
    let Some((regs, dr7)) = *HW_BREAKS.lock().unwrap_or_else(|e| e.into_inner()) else { return };
    let mut c: CONTEXT = unsafe { std::mem::zeroed() };
    c.ContextFlags = CONTEXT_DEBUG_REGISTERS_AMD64;
    (c.Dr0, c.Dr1, c.Dr2, c.Dr3, c.Dr7) = (regs[0], regs[1], regs[2], regs[3], dr7);
    unsafe { SetThreadContext(windows_sys::Win32::System::Threading::GetCurrentThread(), &c) };
}

#[cfg(target_arch = "x86_64")]
unsafe extern "system" fn hw_break_handler(info: *mut EXCEPTION_POINTERS) -> i32 {
    static HITS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
    unsafe {
        if (*(*info).ExceptionRecord).ExceptionCode != 0x80000004u32 as i32 {
            return 0;
        }
        let c = &mut *(*info).ContextRecord;
        let hit = (c.Dr6 & 0xF) as u32;
        if hit == 0 {
            return 0;
        }
        let n = hit.trailing_zeros() as usize;
        if HITS[n].fetch_add(1, Ordering::Relaxed) < 8 {
            log!(
                "crash: breakpoint {n} hit at {:#x} ({}) rax={:x} rbx={:x} rcx={:x} rdx={:x} rsi={:x} rdi={:x} r8={:x}",
                c.Rip, symbolize(c.Rip as usize).unwrap_or_default(), c.Rax, c.Rbx, c.Rcx, c.Rdx, c.Rsi, c.Rdi, c.R8
            );
            let rsp = c.Rsp as usize as *const usize;
            let mut found = 0;
            for i in 0..2048 {
                if !readable(rsp.add(i) as usize, 8) {
                    break;
                }
                let v = std::ptr::read_volatile(rsp.add(i));
                if v >= 0x10000 && let Some(sym) = symbolize(v) {
                    log!("crash:   [rsp+{:#05x}] {sym}", i * 8);
                    found += 1;
                    if found >= 16 {
                        break;
                    }
                }
            }
        }
        c.Dr6 = 0;
        // an execution breakpoint: resume past it
        c.EFlags |= 0x10000;
        -1
    }
}

#[cfg(test)]
mod lock_tests {
    #[test]
    fn held_critical_section_found() {
        use windows_sys::Win32::System::Threading::{
            CRITICAL_SECTION, EnterCriticalSection, GetCurrentThreadId, InitializeCriticalSectionEx, LeaveCriticalSection,
        };
        let mut cs: Box<CRITICAL_SECTION> = Box::new(unsafe { std::mem::zeroed() });
        // RTL_CRITICAL_SECTION_FLAG_FORCE_DEBUG_INFO: a debug record even on Windows 8+
        unsafe { InitializeCriticalSectionEx(&mut *cs, 0, 0x1000_0000) };
        let at = &*cs as *const CRITICAL_SECTION as usize;
        assert_eq!(super::critical_section(at), None);
        unsafe { EnterCriticalSection(&mut *cs) };
        assert_eq!(super::critical_section(at), Some((unsafe { GetCurrentThreadId() } as usize, 1)));
        unsafe { LeaveCriticalSection(&mut *cs) };
        assert_eq!(super::critical_section(0x1234), None);
    }
}
