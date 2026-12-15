//! Loads a payload DLL into a suspended process before any of its own code runs: the entry
//! point is patched with a jump to a small stub (allocated in the process) that calls
//! `LoadLibraryW(payload)`, restores the entry point bytes and jumps back to it. No remote
//! thread is used (unreliable under Wine before the process is initialized).
//!
//! An IL-only .NET executable's entry point never runs under Wine: its loader starts
//! `mscoree._CorExeMain` instead (`fixup_imports_ilonly`). Its payload is a user APC
//! (`LoadLibraryW(payload)`) queued on the suspended main thread: Wine's initial thread delivers
//! it once the process's DLLs are attached (`NtContinue(context, TRUE)`), before
//! `_CorExeMain`.
//!
//! On native Windows every executable with a CLR header starts that way, a mixed-mode one too
//! (Managed C++, not IL-only: Need for Speed Underground's UniverShell2.exe, whose patched entry
//! point never ran, the payload never loaded): its payload is that APC too (delivered by the
//! loader's initialization, before the entry point). Under Wine a mixed-mode executable's entry
//! point runs: patched as a native one's.
//!
//! Shared by `wal-loader` (the game) and the payloads (the game's own child programs, payload-common
//! `helper.rs`). The process must have the caller's bitness.

#![cfg(windows)]

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;

use windows_sys::Win32::Foundation::{GetLastError, HANDLE, PAPCFUNC};
use windows_sys::Win32::System::Diagnostics::Debug::{FlushInstructionCache, ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAllocEx, VirtualProtectEx};
use windows_sys::Win32::System::Threading::QueueUserAPC;

#[repr(C)]
pub struct ProcessBasicInformation {
    pub exit_status: i32,
    pub peb: usize,
    pub affinity: usize,
    pub base_priority: i32,
    pub pid: usize,
    pub parent_pid: usize,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    pub fn NtQueryInformationProcess(process: HANDLE, class: u32, info: *mut c_void, len: u32, ret: *mut u32) -> i32;
}

pub fn wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s).encode_wide().chain([0]).collect()
}


pub unsafe fn read<T: Copy + Default>(process: HANDLE, addr: usize) -> Result<T, String> {
    let mut value = T::default();
    let ok = unsafe { ReadProcessMemory(process, addr as *const c_void, (&mut value as *mut T).cast(), size_of::<T>(), std::ptr::null_mut()) };
    if ok == 0 { Err(format!("ReadProcessMemory({addr:#x}) failed: {}", unsafe { GetLastError() })) } else { Ok(value) }
}

pub unsafe fn write(process: HANDLE, addr: usize, data: &[u8]) -> Result<(), String> {
    let ok = unsafe { WriteProcessMemory(process, addr as *const c_void, data.as_ptr().cast(), data.len(), std::ptr::null_mut()) };
    if ok == 0 { Err(format!("WriteProcessMemory({addr:#x}) failed: {}", unsafe { GetLastError() })) } else { Ok(()) }
}

/// The stub's size in the game's memory.
const STUB: usize = 128;

/// The stub (`LoadLibraryW(path)`, the entry point's bytes restored from `saved`, a jump to it;
/// the registers kept) and the entry point's jump to it (at `mem`). i686: a 5-byte relative jump.
#[cfg(target_pointer_width = "32")]
fn stub(load_library: usize, path_at: usize, saved_at: usize, entry: usize, mem: usize) -> (Vec<u8>, Vec<u8>) {
    let mut stub: Vec<u8> = Vec::with_capacity(STUB);
    stub.extend_from_slice(&[0x60, 0x9C]); // pushad; pushfd
    stub.push(0x68); // push path
    stub.extend_from_slice(&(path_at as u32).to_le_bytes());
    stub.push(0xB8); // mov eax, LoadLibraryW
    stub.extend_from_slice(&(load_library as u32).to_le_bytes());
    stub.extend_from_slice(&[0xFF, 0xD0]); // call eax
    stub.push(0xBE); // mov esi, saved
    stub.extend_from_slice(&(saved_at as u32).to_le_bytes());
    stub.push(0xBF); // mov edi, entry
    stub.extend_from_slice(&(entry as u32).to_le_bytes());
    stub.extend_from_slice(&[0xB9, 5, 0, 0, 0]); // mov ecx, 5
    stub.extend_from_slice(&[0xFC, 0xF3, 0xA4]); // cld; rep movsb
    stub.extend_from_slice(&[0x9D, 0x61]); // popfd; popad
    stub.push(0x68); // push entry
    stub.extend_from_slice(&(entry as u32).to_le_bytes());
    stub.push(0xC3); // ret
    stub.resize(STUB, 0xCC);
    let mut jmp = vec![0xE9];
    jmp.extend_from_slice(&((mem as i64 - (entry as i64 + 5)) as i32).to_le_bytes());
    (stub, jmp)
}

/// x86-64 (Disney Crossy Road): the volatile registers and rsi / rdi kept, the stack aligned
/// for the call (rsp 8 mod 16 at the entry point: 11 pushes and 32 bytes of shadow space), a
/// 14-byte absolute jump (the stub may be more than 2 GB away).
#[cfg(target_pointer_width = "64")]
fn stub(load_library: usize, path_at: usize, saved_at: usize, entry: usize, mem: usize) -> (Vec<u8>, Vec<u8>) {
    let jmp_abs = |to: usize| {
        let mut j = vec![0xFF, 0x25, 0, 0, 0, 0]; // jmp [rip+0]
        j.extend_from_slice(&(to as u64).to_le_bytes());
        j
    };
    let mut stub: Vec<u8> = Vec::with_capacity(STUB);
    // pushfq; push rax, rcx, rdx, rbx, rsi, rdi, r8, r9, r10, r11
    stub.extend_from_slice(&[0x9C, 0x50, 0x51, 0x52, 0x53, 0x56, 0x57, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53]);
    stub.extend_from_slice(&[0x48, 0x83, 0xEC, 0x20]); // sub rsp, 32
    stub.extend_from_slice(&[0x48, 0xB9]); // mov rcx, path
    stub.extend_from_slice(&(path_at as u64).to_le_bytes());
    stub.extend_from_slice(&[0x48, 0xB8]); // mov rax, LoadLibraryW
    stub.extend_from_slice(&(load_library as u64).to_le_bytes());
    stub.extend_from_slice(&[0xFF, 0xD0]); // call rax
    stub.extend_from_slice(&[0x48, 0x83, 0xC4, 0x20]); // add rsp, 32
    stub.extend_from_slice(&[0x48, 0xBE]); // mov rsi, saved
    stub.extend_from_slice(&(saved_at as u64).to_le_bytes());
    stub.extend_from_slice(&[0x48, 0xBF]); // mov rdi, entry
    stub.extend_from_slice(&(entry as u64).to_le_bytes());
    stub.extend_from_slice(&[0xB9, 14, 0, 0, 0]); // mov ecx, 14
    stub.extend_from_slice(&[0xFC, 0xF3, 0xA4]); // cld; rep movsb
    // pop r11, r10, r9, r8, rdi, rsi, rbx, rdx, rcx, rax; popfq
    stub.extend_from_slice(&[0x41, 0x5B, 0x41, 0x5A, 0x41, 0x59, 0x41, 0x58, 0x5F, 0x5E, 0x5B, 0x5A, 0x59, 0x58, 0x9D]);
    stub.extend(jmp_abs(entry));
    assert!(stub.len() <= STUB);
    stub.resize(STUB, 0xCC);
    (stub, jmp_abs(mem))
}

/// The image at `image` (PE header at `e_lfanew`): whether it has a CLR header (.NET), and
/// whether it is IL-only (its CLR header's `COMIMAGE_FLAGS_ILONLY`).
unsafe fn clr_image(process: HANDLE, image: usize, e_lfanew: usize) -> Result<(bool, bool), String> {
    // data directory 14 (the CLR header): PE32 optional header +96, PE32+ +112
    let optional = image + e_lfanew + 0x18;
    let magic: u16 = unsafe { read(process, optional)? };
    let directories = optional + if magic == 0x20B { 112 } else { 96 };
    let clr: u32 = unsafe { read(process, directories + 14 * 8)? };
    if clr == 0 {
        return Ok((false, false));
    }
    // IMAGE_COR20_HEADER: cb, versions, metadata (8), flags
    let flags: u32 = unsafe { read(process, image + clr as usize + 16)? };
    Ok((true, flags & 1 != 0))
}

/// Whether the payload is an APC rather than the patched entry point: an executable whose entry
/// point never runs (an IL-only .NET one; on native Windows any .NET one).
fn payload_as_apc(clr: bool, il_only: bool, wine: bool) -> bool {
    clr && (il_only || !wine)
}

/// Whether this process runs under Wine (its ntdll's `wine_get_version`).
fn under_wine() -> bool {
    unsafe { GetProcAddress(GetModuleHandleA(c"ntdll.dll".as_ptr().cast()), c"wine_get_version".as_ptr().cast()).is_some() }
}

#[cfg(test)]
mod apc_tests {
    #[test]
    fn apc_for_entry_points_that_never_run() {
        // native executable: the entry point, everywhere
        assert!(!super::payload_as_apc(false, false, true));
        assert!(!super::payload_as_apc(false, false, false));
        // IL-only .NET: the APC, everywhere
        assert!(super::payload_as_apc(true, true, true));
        assert!(super::payload_as_apc(true, true, false));
        // mixed-mode .NET: the APC on Windows, the entry point under Wine
        assert!(super::payload_as_apc(true, false, false));
        assert!(!super::payload_as_apc(true, false, true));
    }
}

/// Patches the entry point of the suspended `process` (main thread `thread`) to load `payload`
/// first.
/// Returns what was done (for the caller's log).
pub unsafe fn inject(process: HANDLE, thread: HANDLE, payload: &str) -> Result<String, String> {
    unsafe {
        let mut info: ProcessBasicInformation = std::mem::zeroed();
        let status = NtQueryInformationProcess(process, 0, (&mut info as *mut ProcessBasicInformation).cast(), size_of::<ProcessBasicInformation>() as u32, std::ptr::null_mut());
        if status != 0 {
            return Err(format!("NtQueryInformationProcess failed: {status:#x}"));
        }
        // PEB.ImageBaseAddress (32-bit PEB: +0x08, 64-bit: +0x10)
        let image = if cfg!(target_pointer_width = "64") {
            read::<u64>(process, info.peb + 0x10)? as usize
        } else {
            read::<u32>(process, info.peb + 0x08)? as usize
        };
        let e_lfanew: u32 = read(process, image + 0x3C)?;
        let entry_rva: u32 = read(process, image + e_lfanew as usize + 0x28)?;
        let entry = image + entry_rva as usize;

        let load_library = GetProcAddress(GetModuleHandleA(c"kernel32.dll".as_ptr().cast()), c"LoadLibraryW".as_ptr().cast())
            .ok_or("LoadLibraryW not found")? as usize;

        let (clr, il_only) = clr_image(process, image, e_lfanew as usize)?;
        if payload_as_apc(clr, il_only, under_wine()) {
            let path = wide(payload);
            let mem = VirtualAllocEx(process, std::ptr::null(), path.len() * 2, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as usize;
            if mem == 0 {
                return Err(format!("VirtualAllocEx failed: {}", GetLastError()));
            }
            write(process, mem, &path.iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<_>>())?;
            let routine: PAPCFUNC = Some(std::mem::transmute::<usize, unsafe extern "system" fn(usize)>(load_library));
            if QueueUserAPC(routine, thread, mem) == 0 {
                return Err(format!("QueueUserAPC failed: {}", GetLastError()));
            }
            let kind = if il_only { "IL-only" } else { "mixed-mode" };
            return Ok(format!("payload {payload} queued as an APC ({kind} .NET executable)"));
        }

        // memory: [stub STUB bytes][saved entry bytes 16][payload path]
        let path = wide(payload);
        let size = STUB + 16 + path.len() * 2;
        let mem = VirtualAllocEx(process, std::ptr::null(), size, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as usize;
        if mem == 0 {
            return Err(format!("VirtualAllocEx failed: {}", GetLastError()));
        }
        let saved_at = mem + STUB;
        let path_at = mem + STUB + 16;
        let saved: [u8; 16] = read(process, entry)?;
        let (stub, jmp) = stub(load_library, path_at, saved_at, entry, mem);

        let mut block = stub;
        block.extend_from_slice(&saved);
        block.extend(path.iter().flat_map(|c| c.to_le_bytes()));
        write(process, mem, &block)?;

        // entry point: jmp stub (the page stays writable for the stub's restore)
        let mut old = 0;
        if VirtualProtectEx(process, entry as *const c_void, jmp.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err(format!("VirtualProtectEx failed: {}", GetLastError()));
        }
        write(process, entry, &jmp)?;
        FlushInstructionCache(process, entry as *const c_void, jmp.len());
        Ok(format!("payload {payload} queued at entry point {entry:#x}"))
    }
}
