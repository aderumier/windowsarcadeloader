//! `WAL_LOADER_DEBUG=1`: the game started as the loader's debuggee, its life logged on the
//! loader's standard error (the launcher's log): the DLLs it loads, the strings it passes to
//! `OutputDebugString`, its exceptions (code, address and module offset, first or second chance)
//! and its exit code. For games dying before their payload logs anything (Need for Speed Carbon's
//! frontend on native Windows: 0xc000041d, an exception in a window callback, no payload line).
//!
//! The exceptions are passed on to the game (`DBG_EXCEPTION_NOT_HANDLED`): its own handlers and
//! the payload's run as without a debugger. Only the loader's first breakpoint (the debuggee's
//! start) is continued. At most [`MAX_EXCEPTIONS`] exceptions are logged (a game probing memory
//! with `IsBadReadPtr` raises many).

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
use windows_sys::Win32::System::Diagnostics::Debug::{
    ContinueDebugEvent, CREATE_PROCESS_DEBUG_EVENT, DEBUG_EVENT, EXCEPTION_DEBUG_EVENT, EXIT_PROCESS_DEBUG_EVENT,
    LOAD_DLL_DEBUG_EVENT, OUTPUT_DEBUG_STRING_EVENT, ReadProcessMemory, UNLOAD_DLL_DEBUG_EVENT, WaitForDebugEvent,
};
use windows_sys::Win32::System::Threading::INFINITE;

pub const DBG_CONTINUE: i32 = 0x0001_0002;
pub const DBG_EXCEPTION_NOT_HANDLED: i32 = 0x8001_0001u32 as i32;
const BREAKPOINT: u32 = 0x8000_0003;
const WOW64_BREAKPOINT: u32 = 0x4000_001F;
const MAX_EXCEPTIONS: usize = 200;

/// Whether `WAL_LOADER_DEBUG=1`.
pub fn wanted() -> bool {
    std::env::var("WAL_LOADER_DEBUG").is_ok_and(|v| v.trim() == "1")
}

/// A loaded module: base, file name.
struct Module {
    base: usize,
    name: String,
}

/// `address` as `module+offset` among `modules` (the one with the highest base at or below it,
/// within 64 MB), else the bare address.
fn locate(address: usize, modules: &[(usize, &str)]) -> String {
    modules
        .iter()
        .filter(|(base, _)| *base <= address && address - *base < 0x400_0000)
        .max_by_key(|(base, _)| *base)
        .map_or(format!("{address:#x}"), |(base, name)| format!("{address:#x} {name}+{:#x}", address - base))
}

/// How an exception is continued: the debuggee's first breakpoint (its start, the debugger's)
/// continued, every other exception passed to the game.
fn continue_status(code: u32, first_breakpoint_seen: bool) -> i32 {
    if !first_breakpoint_seen && (code == BREAKPOINT || code == WOW64_BREAKPOINT) { DBG_CONTINUE } else { DBG_EXCEPTION_NOT_HANDLED }
}

/// The full path of a module's file handle (`\\\\?\\` dropped), closed.
fn file_path(file: HANDLE) -> String {
    if file.is_null() {
        return "?".into();
    }
    let mut buf = [0u16; 520];
    let n = unsafe { GetFinalPathNameByHandleW(file, buf.as_mut_ptr(), buf.len() as u32, 0) } as usize;
    let path = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
    unsafe { CloseHandle(file) };
    path.strip_prefix("\\\\?\\").unwrap_or(&path).to_string()
}

/// The file name of a path.
fn base_name(path: &str) -> String {
    path.rsplit('\\').next().unwrap_or(path).to_string()
}

fn read_string(process: HANDLE, address: usize, len: usize, unicode: bool) -> String {
    let len = len.min(4096);
    let mut buf = vec![0u8; if unicode { len * 2 } else { len }];
    let mut read = 0;
    if unsafe { ReadProcessMemory(process, address as *const _, buf.as_mut_ptr().cast(), buf.len(), &mut read) } == 0 {
        return String::new();
    }
    buf.truncate(read);
    let s = if unicode {
        String::from_utf16_lossy(&buf.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
    } else {
        String::from_utf8_lossy(&buf).into_owned()
    };
    s.trim_end_matches(['\0', '\r', '\n']).to_string()
}

/// The debug loop until the game exits: its exit code.
pub fn run(process: HANDLE) -> u32 {
    let mut modules: Vec<Module> = Vec::new();
    let mut first_breakpoint = false;
    let mut exceptions = 0usize;
    loop {
        let mut event: DEBUG_EVENT = unsafe { std::mem::zeroed() };
        if unsafe { WaitForDebugEvent(&mut event, INFINITE) } == 0 {
            eprintln!("wal-loader: debug: WaitForDebugEvent failed");
            return 1;
        }
        let mut status = DBG_CONTINUE;
        match event.dwDebugEventCode {
            CREATE_PROCESS_DEBUG_EVENT => {
                let info = unsafe { event.u.CreateProcessInfo };
                let path = file_path(info.hFile);
                eprintln!("wal-loader: debug: process {path} at {:#x}", info.lpBaseOfImage as usize);
                modules.push(Module { base: info.lpBaseOfImage as usize, name: base_name(&path) });
            }
            LOAD_DLL_DEBUG_EVENT => {
                let info = unsafe { event.u.LoadDll };
                let path = file_path(info.hFile);
                eprintln!("wal-loader: debug: dll {path} at {:#x}", info.lpBaseOfDll as usize);
                modules.push(Module { base: info.lpBaseOfDll as usize, name: base_name(&path) });
            }
            UNLOAD_DLL_DEBUG_EVENT => {
                let base = unsafe { event.u.UnloadDll }.lpBaseOfDll as usize;
                modules.retain(|m| m.base != base);
            }
            OUTPUT_DEBUG_STRING_EVENT => {
                let info = unsafe { event.u.DebugString };
                let s = read_string(process, info.lpDebugStringData as usize, info.nDebugStringLength as usize, info.fUnicode != 0);
                if !s.is_empty() {
                    eprintln!("wal-loader: debug: output: {s}");
                }
            }
            EXCEPTION_DEBUG_EVENT => {
                let info = unsafe { event.u.Exception };
                let code = info.ExceptionRecord.ExceptionCode as u32;
                status = continue_status(code, first_breakpoint);
                if status == DBG_CONTINUE {
                    first_breakpoint = true;
                } else if exceptions < MAX_EXCEPTIONS {
                    exceptions += 1;
                    let list: Vec<(usize, &str)> = modules.iter().map(|m| (m.base, m.name.as_str())).collect();
                    let at = locate(info.ExceptionRecord.ExceptionAddress as usize, &list);
                    let params: Vec<String> = info.ExceptionRecord.ExceptionInformation[..(info.ExceptionRecord.NumberParameters as usize).min(4)]
                        .iter()
                        .map(|p| format!("{p:#x}"))
                        .collect();
                    eprintln!(
                        "wal-loader: debug: exception {code:#010x} ({} chance) at {at}, thread {}, parameters [{}]",
                        if info.dwFirstChance != 0 { "first" } else { "second" },
                        event.dwThreadId,
                        params.join(", ")
                    );
                    if exceptions == MAX_EXCEPTIONS {
                        eprintln!("wal-loader: debug: {MAX_EXCEPTIONS} exceptions logged, no more");
                    }
                }
            }
            EXIT_PROCESS_DEBUG_EVENT => {
                let code = unsafe { event.u.ExitProcess }.dwExitCode;
                eprintln!("wal-loader: debug: process exited ({code:#x})");
                unsafe { ContinueDebugEvent(event.dwProcessId, event.dwThreadId, DBG_CONTINUE) };
                return code;
            }
            _ => {}
        }
        unsafe { ContinueDebugEvent(event.dwProcessId, event.dwThreadId, status) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_in_their_module() {
        let modules = [(0x40_0000, "AMPlayer.exe"), (0x7000_0000, "clr.dll"), (0x7100_0000, "GvrIO.dll")];
        assert_eq!(locate(0x7000_1234, &modules), "0x70001234 clr.dll+0x1234");
        assert_eq!(locate(0x7100_0010, &modules), "0x71000010 GvrIO.dll+0x10");
        assert_eq!(locate(0x10, &modules), "0x10");
        // past 64 MB of the closest module: a bare address (heap, JIT code)
        assert_eq!(locate(0x6000_0000, &modules), "0x60000000");
    }

    #[test]
    fn module_names_from_their_paths() {
        assert_eq!(base_name("Z:\\_Cabinet\\Shell\\bin\\GvrIO.dll"), "GvrIO.dll");
        assert_eq!(base_name("GvrIO.dll"), "GvrIO.dll");
    }

    #[test]
    fn only_the_start_breakpoint_continued() {
        assert_eq!(continue_status(BREAKPOINT, false), DBG_CONTINUE);
        assert_eq!(continue_status(WOW64_BREAKPOINT, false), DBG_CONTINUE);
        assert_eq!(continue_status(BREAKPOINT, true), DBG_EXCEPTION_NOT_HANDLED);
        assert_eq!(continue_status(0xc000_0005, false), DBG_EXCEPTION_NOT_HANDLED);
    }
}
