//! Import Address Table hooks on the game executable.
//!
//! Only calls made by the game module itself are redirected (system DLLs keep the
//! original functions), which is what a game-specific emulation needs and stays safe
//! with Wine builtin DLLs: no code is patched. `hook_module` patches another module the
//! same way (e.g. the C runtime the game does its file I/O through).
//!
//! Imports without a lookup table (no OriginalFirstThunk, e.g. a rebuilt executable such as
//! Haunted Museum II's) have no names once loaded, only the resolved addresses: the slot is
//! found by its address, the function's (`GetProcAddress`) or a previous hook's replacement.
//!
//! `WAL_PACKED_IMPORTS=<dll>,...` (profile `env`): the executable's import table is a
//! packer's, its code calls these DLLs through the packer's stubs (Teratoma). Their hooks patch the
//! functions themselves: Wine's hot patch prologue (kernelbase's function for kernel32's,
//! where kernel32's ends up), every caller redirected; a function without one keeps its
//! callers, the image's pointers to it are replaced (an unpacked import table slot), and again
//! as they appear for 20 s: an unpacker filling the import table after the payload's start
//! (Fantasy Soccer's `user32` imports).
//!
//! A game whose code is a DLL a host program loads (Konami's AVS games: the boot program runs
//! `jgt.dll`) names that DLL the game module ([`set_game_module`]) before the hooks are made.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::log;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetModuleHandleW, GetProcAddress, LoadLibraryA};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_GUARD, PAGE_NOACCESS, PAGE_READWRITE, VirtualProtect, VirtualQuery};

const IMAGE_DIRECTORY_ENTRY_IMPORT: usize = 1;
const IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT: usize = 13;
const ORDINAL_FLAG: usize = 1 << (usize::BITS - 1);

unsafe fn read<T: Copy>(base: usize, offset: usize) -> T {
    unsafe { ((base + offset) as *const T).read_unaligned() }
}

unsafe fn c_str_eq(ptr: usize, name: &str) -> bool {
    let bytes = unsafe { std::ffi::CStr::from_ptr(ptr as *const std::ffi::c_char) }.to_bytes();
    bytes.eq_ignore_ascii_case(name.as_bytes())
}

static GAME_MODULE: AtomicUsize = AtomicUsize::new(0);

/// The game's code is the module at `base` (a DLL run by a host program), not the executable.
pub fn set_game_module(base: usize) {
    GAME_MODULE.store(base, Ordering::Relaxed);
}

/// The game module: the executable, or the DLL of [`set_game_module`].
pub fn game_module() -> usize {
    match GAME_MODULE.load(Ordering::Relaxed) {
        0 => unsafe { GetModuleHandleW(std::ptr::null()) as usize },
        base => base,
    }
}

/// Replaces the import `dll!function` of the game executable by `replacement`.
/// Returns the original function, or `None` when the game does not import it.
///
/// # Safety
/// `replacement` must be a function with the exact signature and calling convention of
/// the replaced import.
pub unsafe fn hook(dll: &str, function: &str, replacement: usize) -> Option<usize> {
    unsafe { hook_module(game_module(), dll, function, replacement) }
}

/// Same as [`hook`], on the module loaded at `base`.
///
/// # Safety
/// See [`hook`]; `base` must be a loaded module.
pub unsafe fn hook_module(base: usize, dll: &str, function: &str, replacement: usize) -> Option<usize> {
    unsafe { hook_import(base, dll, Import::Name(function), replacement) }
}

/// Same as [`hook_module`], for a function imported by ordinal (e.g. `xinput1_3.dll` #2).
///
/// # Safety
/// See [`hook`]; `base` must be a loaded module.
pub unsafe fn hook_ordinal(base: usize, dll: &str, ordinal: u16, replacement: usize) -> Option<usize> {
    unsafe { hook_import(base, dll, Import::Ordinal(ordinal), replacement) }
}

#[derive(Clone, Copy)]
enum Import<'a> {
    Name(&'a str),
    Ordinal(u16),
}

impl std::fmt::Display for Import<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Import::Name(n) => write!(f, "{n}"),
            Import::Ordinal(o) => write!(f, "#{o}"),
        }
    }
}

/// (real function, replacement) of the hooks made: a slot without a name holds one of them.
static HOOKED: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// Address of `dll!function` (the DLL is loaded: the game imports it).
unsafe fn resolve(dll: &str, function: Import) -> usize {
    let Ok(cdll) = std::ffi::CString::new(dll) else { return 0 };
    // loaded already: not through LoadLibraryA, perhaps hooked by now (a packed executable's
    // kernel32 hot patched: the late hooks' LoadLibraryA called while they hold their lock,
    // Teratoma hung at its start)
    let mut module = unsafe { GetModuleHandleA(cdll.as_ptr().cast()) };
    if module.is_null() {
        module = unsafe { LoadLibraryA(cdll.as_ptr().cast()) };
    }
    if module.is_null() {
        return 0;
    }
    let f = match function {
        Import::Name(name) => {
            let Ok(cname) = std::ffi::CString::new(name) else { return 0 };
            unsafe { GetProcAddress(module, cname.as_ptr().cast()) }
        }
        Import::Ordinal(o) => unsafe { GetProcAddress(module, o as usize as *const u8) },
    };
    f.map_or(0, |f| f as usize)
}

/// An import slot made writable: its previous protection, None when Windows refuses (a module
/// whose import table shares a page with code: read-write refused, execute-read-write tried;
/// Half-Life 2 Survivor's Source engine DLLs crashed the hook's write otherwise).
unsafe fn unprotect(slot: usize) -> Option<u32> {
    let mut old = 0;
    for protect in [PAGE_READWRITE, PAGE_EXECUTE_READWRITE] {
        if unsafe { VirtualProtect(slot as *const _, size_of::<usize>(), protect, &mut old) } != 0 {
            return Some(old);
        }
    }
    None
}

unsafe fn hook_import(base: usize, dll: &str, function: Import, replacement: usize) -> Option<usize> {
    unsafe {
        if packed(dll) && base == GetModuleHandleW(std::ptr::null()) as usize {
            return hook_packed(base, dll, function, replacement);
        }
        let (slot, recorded) = find_slot(base, dll, function, replacement)?;
        let ptr_size = size_of::<usize>();
        // one patch at a time: two threads patching slots of one page (the late hooks and the code
        // page's hooks of a DLL just loaded) each restored the protection it found, read-only
        // under the other's write (Half-Life 2 Survivor, Cyber Diver: crash in the payload)
        static PATCHING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _patching = PATCHING.lock().unwrap_or_else(|e| e.into_inner());
        let Some(old) = unprotect(slot as usize) else {
            log!("iat: {dll}!{function} not hooked: its import slot {slot:?} cannot be made writable");
            return None;
        };
        let mut old = old;
        let original = slot.read();
        slot.write(replacement);
        VirtualProtect(slot.cast(), ptr_size, old, &mut old);
        HOOKED.lock().unwrap().push((recorded.unwrap_or(original), replacement));
        // the same DLL imported again under another descriptor (the payload's own: windows-sys'
        // "kernel32.dll" and the standard library's "KERNEL32.dll"; std::fs not redirected,
        // Beach Head 2000's shell state not saved on Windows): every slot patched
        for _ in 0..4 {
            let Some((more, _)) = find_slot(base, dll, function, replacement) else { break };
            let Some(mut prot) = unprotect(more as usize) else { break };
            more.write(replacement);
            VirtualProtect(more.cast(), ptr_size, prot, &mut prot);
        }
        log!("iat: hooked {dll}!{function}");
        Some(original)
    }
}

/// Same as [`hook_module`], for a function the module at `base` delay-loads (its delay-import
/// table, `/DELAYLOAD`: the .NET shim's `mscoreei.dll` reads the registry so, through
/// `ADVAPI32.dll`). The slot gets the replacement whether resolved yet or still the delay-load
/// thunk; the original returned is `dll`'s export (`dll` is loaded for it).
///
/// # Safety
/// See [`hook`]; `base` must be a loaded module.
pub unsafe fn hook_delay_module(base: usize, dll: &str, function: &str, replacement: usize) -> Option<usize> {
    unsafe {
        let slot = find_delay_slot(base, dll, function)?;
        if slot.read() == replacement {
            return None;
        }
        let real = resolve(dll, Import::Name(function));
        if real == 0 {
            return None;
        }
        let mut old = unprotect(slot as usize)?;
        slot.write(replacement);
        VirtualProtect(slot.cast(), size_of::<usize>(), old, &mut old);
        HOOKED.lock().unwrap().push((real, replacement));
        log!("iat: hooked {dll}!{function} (delay-loaded)");
        Some(real)
    }
}

/// The delay-import slot of `dll!function` in the module at `base` (descriptors with RVAs only,
/// `dlattrRva`: every linker since Visual C++ 7).
unsafe fn find_delay_slot(base: usize, dll: &str, function: &str) -> Option<*mut usize> {
    unsafe {
        let nt = base + read::<u32>(base, 0x3C) as usize;
        let optional = nt + 24;
        let data_dirs = match read::<u16>(optional, 0) {
            0x10b => optional + 96,
            0x20b => optional + 112,
            _ => return None,
        };
        let size = read::<u32>(optional, 56) as usize;
        let rva = read::<u32>(data_dirs, IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT * 8) as usize;
        if rva == 0 || rva >= size {
            return None;
        }
        let ptr_size = size_of::<usize>();
        let mut desc = base + rva;
        while desc + 32 <= base + size {
            let attributes = read::<u32>(desc, 0);
            let name_rva = read::<u32>(desc, 4) as usize;
            if name_rva == 0 {
                return None;
            }
            let iat_rva = read::<u32>(desc, 12) as usize;
            let names_rva = read::<u32>(desc, 16) as usize;
            if attributes & 1 != 0 && name_rva < size && iat_rva < size && names_rva < size && c_str_eq(base + name_rva, dll) {
                let mut i = 0;
                loop {
                    let entry = read::<usize>(base + names_rva, i * ptr_size);
                    if entry == 0 {
                        break;
                    }
                    if entry & ORDINAL_FLAG == 0 && entry + 2 < size && c_str_eq(base + entry + 2, function) {
                        return Some((base + iat_rva + i * ptr_size) as *mut usize);
                    }
                    i += 1;
                }
            }
            desc += 32; // ImgDelayDescr
        }
        None
    }
}

/// Address of the game's IAT slot of `dll!function`, without patching it.
///
/// # Safety
/// The game must import `dll!function`.
pub unsafe fn hook_addr(dll: &str, function: &str) -> Option<usize> {
    unsafe {
        find_slot(GetModuleHandleW(std::ptr::null()) as usize, dll, Import::Name(function), 0).map(|(s, _)| s as usize)
    }
}

/// The module loaded at `base` imports `dll!function` through a slot another DLL of the game
/// already patched (neither the real function nor one of ours): Pull The Trigger's community
/// `PttBootTest.dll` hooks the executable's `CreateWindowExA` (it learns the game's window there)
/// and calls the real one through its own imports.
///
/// # Safety
/// `base` must be a loaded module.
pub unsafe fn foreign_hook(base: usize, dll: &str, function: &str) -> bool {
    unsafe {
        let Some((slot, _)) = find_slot(base, dll, Import::Name(function), 0) else { return false };
        let value = slot.read();
        let real = resolve(dll, Import::Name(function));
        real != 0 && value != real && !HOOKED.lock().unwrap().iter().any(|(_, h)| *h == value)
    }
}

/// The IAT slot of `dll!function` in the module loaded at `base`, with what to record in
/// `HOOKED` when patching it: the resolved address for imports without a lookup table (a slot
/// without a name once loaded), the original slot value otherwise. A slot holding `skip` (a
/// hook already made there, not 0) is passed over.
unsafe fn find_slot(base: usize, dll: &str, function: Import, skip: usize) -> Option<(*mut usize, Option<usize>)> {
    unsafe {
        let nt = base + read::<u32>(base, 0x3C) as usize;
        let optional = nt + 24;
        let data_dirs = match read::<u16>(optional, 0) {
            0x10b => optional + 96,  // PE32
            0x20b => optional + 112, // PE32+
            _ => return None,
        };
        let import_rva = read::<u32>(data_dirs, IMAGE_DIRECTORY_ENTRY_IMPORT * 8) as usize;
        // SizeOfImage: the names read only inside the image (a packed DLL's lookup table holds
        // garbage once loaded: Hot Shots Fire Rescue's SuperDog api_dsp_windows.dll, scanned
        // by the late hooks)
        let size = read::<u32>(optional, 56) as usize;
        if import_rva == 0 || import_rva >= size {
            return None;
        }
        let ptr_size = size_of::<usize>();
        let mut desc = base + import_rva;
        loop {
            let name_rva = read::<u32>(desc, 12) as usize;
            if name_rva == 0 || name_rva >= size || desc + 20 > base + size {
                return None;
            }
            if c_str_eq(base + name_rva, dll) {
                let lookup_rva = read::<u32>(desc, 0) as usize;
                let iat = base + read::<u32>(desc, 16) as usize;
                // no lookup table: match the resolved address (or a hook's replacement of it)
                let addresses: Vec<usize> = if lookup_rva == 0 {
                    let real = resolve(dll, function);
                    if real == 0 {
                        desc += 20;
                        continue;
                    }
                    let hooked = HOOKED.lock().unwrap();
                    std::iter::once(real).chain(hooked.iter().filter(|(r, _)| *r == real).map(|(_, h)| *h)).collect()
                } else {
                    Vec::new()
                };
                if lookup_rva >= size || iat - base >= size {
                    desc += 20;
                    continue;
                }
                let mut i = 0;
                loop {
                    let entry = if lookup_rva == 0 { read::<usize>(iat, i * ptr_size) } else { read::<usize>(base + lookup_rva, i * ptr_size) };
                    if entry == 0 {
                        break;
                    }
                    let found = if lookup_rva == 0 {
                        addresses.contains(&entry)
                    } else {
                        match function {
                            // IMAGE_IMPORT_BY_NAME: u16 hint, then the name
                            Import::Name(name) => entry & ORDINAL_FLAG == 0 && entry + 2 < size && c_str_eq(base + entry + 2, name),
                            Import::Ordinal(o) => entry & ORDINAL_FLAG != 0 && entry & 0xFFFF == o as usize,
                        }
                    };
                    if found && skip != 0 && read::<usize>(iat, i * ptr_size) == skip {
                        i += 1;
                        continue;
                    }
                    if found {
                        let recorded = (lookup_rva == 0).then(|| resolve(dll, function)).filter(|r| *r != 0);
                        return Some(((iat + i * ptr_size) as *mut usize, recorded));
                    }
                    i += 1;
                }
            }
            desc += 20; // IMAGE_IMPORT_DESCRIPTOR
        }
    }
}

/// `WAL_PACKED_IMPORTS` lists `dll`: see the module documentation.
fn packed(dll: &str) -> bool {
    static PACKED: OnceLock<Vec<String>> = OnceLock::new();
    let list = PACKED.get_or_init(|| std::env::var("WAL_PACKED_IMPORTS").map(|v| v.split(',').map(|d| d.trim().to_ascii_lowercase()).collect()).unwrap_or_default());
    list.iter().any(|d| dll.eq_ignore_ascii_case(d))
}

/// A hook of a packed executable: `dll!function` patched where every caller reaches it.
unsafe fn hook_packed(base: usize, dll: &str, function: Import, replacement: usize) -> Option<usize> {
    unsafe {
        let real = resolve(dll, function);
        if real == 0 {
            return None;
        }
        // kernel32's functions end in kernelbase's (Wine): the one all callers go through
        let target = match function {
            Import::Name(_) if dll.eq_ignore_ascii_case("kernel32.dll") => Some(resolve("kernelbase.dll", function)).filter(|&f| f != 0 && hot_patchable(f)).unwrap_or(real),
            _ => real,
        };
        if let Some(original) = hot_patch(target, replacement) {
            log!("iat: {dll}!{function} hot patched (packed executable)");
            return Some(original);
        }
        // the pointers the image holds to it (or to a previous hook's replacement of it)
        let previous = HOOKED.lock().unwrap().iter().rev().find(|(r, _)| *r == real).map(|(_, h)| *h).unwrap_or(real);
        let slots = replace_pointers(base, &[(previous, replacement)]);
        HOOKED.lock().unwrap().push((real, replacement));
        // the unpacker may fill the image's import slots after the payload's start (Fantasy
        // Soccer): the image scanned again for a while, the real function's pointers made the
        // latest replacement's
        {
            let mut late = LATE.lock().unwrap();
            match late.iter_mut().find(|(b, r, _)| *b == base && *r == real) {
                Some(entry) => entry.2 = replacement,
                None => late.push((base, real, replacement)),
            }
        }
        start_rescans();
        log!("iat: {dll}!{function}: {slots} pointer(s) in the image replaced (packed executable; rescanned for 20 s)");
        Some(previous)
    }
}

/// The packed executables' hooks kept up: (image base, real function, latest replacement).
static LATE: Mutex<Vec<(usize, usize, usize)>> = Mutex::new(Vec::new());

/// Rescans the packed images for 20 s (often at first): the import slots the unpacker fills
/// late get the replacements.
fn start_rescans() {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(|| {
        let start = std::time::Instant::now();
        while start.elapsed().as_secs() < 20 {
            let delay = if start.elapsed().as_secs() < 3 { 20 } else { 500 };
            std::thread::sleep(std::time::Duration::from_millis(delay));
            let late = LATE.lock().unwrap().clone();
            let mut bases: Vec<usize> = late.iter().map(|(b, _, _)| *b).collect();
            bases.dedup();
            for base in bases {
                let pairs: Vec<(usize, usize)> = late.iter().filter(|(b, _, _)| *b == base).map(|(_, r, h)| (*r, *h)).collect();
                let n = unsafe { replace_pointers(base, &pairs) };
                if n > 0 {
                    log!("iat: {n} late import pointer(s) of the packed image replaced");
                }
            }
        }
    });
}

/// Replaces the pointers in the image at `base` equal to a pair's first value by its second;
/// their count.
unsafe fn replace_pointers(base: usize, pairs: &[(usize, usize)]) -> usize {
    unsafe {
        let nt = base + read::<u32>(base, 0x3C) as usize;
        let size = read::<u32>(nt + 24, 56) as usize; // SizeOfImage
        let mut slots = 0;
        let mut at = base;
        while at < base + size {
            let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            if VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) == 0 {
                break;
            }
            let end = (info.BaseAddress as usize + info.RegionSize).min(base + size);
            if info.State == MEM_COMMIT && info.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0 {
                let mut p = at.next_multiple_of(size_of::<usize>());
                while p + size_of::<usize>() <= end {
                    let v = (p as *const usize).read();
                    if let Some(&(_, replacement)) = pairs.iter().find(|(from, _)| *from == v) {
                        let Some(mut old) = unprotect(p) else {
                            p += size_of::<usize>();
                            continue;
                        };
                        (p as *mut usize).write(replacement);
                        VirtualProtect(p as *const _, size_of::<usize>(), old, &mut old);
                        slots += 1;
                    }
                    p += size_of::<usize>();
                }
            }
            at = end;
        }
        slots
    }
}

/// Wine's hot patch prologue at `f`: 5 padding bytes, then `mov edi,edi` (or a 2 byte nop),
/// or one of our hot patches.
unsafe fn hot_patchable(f: usize) -> bool {
    let code = unsafe { std::slice::from_raw_parts((f - 5) as *const u8, 7) };
    code[..5].iter().all(|&b| b == 0xCC || b == 0x90) && (code[5..] == [0x8B, 0xFF] || code[5..] == [0x66, 0x90]) || code[0] == 0xE9 && code[5..] == [0xEB, 0xF9]
}

/// Hot patch of the function at `f`: a jump to `hook` in its padding, a short jump to it at
/// its entry. Returns the previous function: past its 2 byte prologue, or the hook already
/// installed there (chained, as import hooks are).
unsafe fn hot_patch(f: usize, hook: usize) -> Option<usize> {
    unsafe {
        if !hot_patchable(f) {
            return None;
        }
        let code = (f - 5) as *mut u8;
        let previous = if code.read() == 0xE9 { f.wrapping_add(((f - 4) as *const i32).read_unaligned() as isize as usize) } else { f + 2 };
        let mut old = 0;
        VirtualProtect(code.cast(), 7, PAGE_EXECUTE_READWRITE, &mut old);
        code.write(0xE9);
        ((f - 4) as *mut i32).write_unaligned(hook.wrapping_sub(f) as i32);
        // jmp $-5, written last: one 2 byte store
        (f as *mut u16).write_unaligned(0xF9EB);
        VirtualProtect(code.cast(), 7, old, &mut old);
        Some(previous)
    }
}

/// DLLs of the game's folder loaded once more and never freed: a game library loading and
/// freeing one per file keeps it mapped (Monsterous' SDL_image loads `libpng12.dll` for every
/// picture: on native Windows each reload mapped it again from the mounted image, the loading
/// screen took minutes). Those found: their names.
pub fn pin_dlls(names: &[&str]) -> Vec<String> {
    let mut pinned = Vec::new();
    for name in names {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // the reference this call takes is never released
        if !unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryW(wide.as_ptr()) }.is_null() {
            pinned.push(name.to_string());
        }
    }
    pinned
}

#[cfg(test)]
mod pin_tests {
    #[test]
    fn found_dlls_pinned_missing_skipped() {
        assert_eq!(super::pin_dlls(&["kernel32.dll", "no-such-library-wal.dll"]), vec!["kernel32.dll".to_string()]);
    }
}

#[cfg(test)]
mod delay_tests {
    /// A module image with one delay-loaded DLL (`ADVAPI32.dll`: RegCloseKey, RegOpenKeyExW).
    fn image() -> Vec<usize> {
        let mut words = vec![0usize; 0x1000 / size_of::<usize>()];
        let bytes = unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr() as *mut u8, 0x1000) };
        let put32 = |b: &mut [u8], at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        let p = size_of::<usize>();
        put32(bytes, 0x3c, 0x80);
        let optional = 0x80 + 24;
        bytes[optional..optional + 2].copy_from_slice(&(if p == 8 { 0x20bu16 } else { 0x10b }).to_le_bytes());
        put32(bytes, optional + 56, 0x1000);
        let dirs = optional + if p == 8 { 112 } else { 96 };
        put32(bytes, dirs + 13 * 8, 0x400);
        put32(bytes, 0x400, 1);
        put32(bytes, 0x404, 0x500);
        put32(bytes, 0x40c, 0x600);
        put32(bytes, 0x410, 0x700);
        bytes[0x500..0x50d].copy_from_slice(b"ADVAPI32.dll\0");
        bytes[0x802..0x80e].copy_from_slice(b"RegCloseKey\0");
        bytes[0x822..0x830].copy_from_slice(b"RegOpenKeyExW\0");
        for (i, (name, thunk)) in [(0x800usize, 0x1111usize), (0x820, 0x2222)].into_iter().enumerate() {
            bytes[0x700 + i * p..0x700 + (i + 1) * p].copy_from_slice(&name.to_le_bytes()[..p]);
            bytes[0x600 + i * p..0x600 + (i + 1) * p].copy_from_slice(&thunk.to_le_bytes()[..p]);
        }
        words
    }

    #[test]
    fn delay_loaded_functions_hooked() {
        let mut image = image();
        let base = image.as_mut_ptr() as usize;
        let slot = unsafe { super::find_delay_slot(base, "advapi32.dll", "RegOpenKeyExW") }.unwrap();
        assert_eq!(slot as usize, base + 0x600 + size_of::<usize>());
        assert!(unsafe { super::find_delay_slot(base, "advapi32.dll", "RegQueryValueExW") }.is_none());
        assert!(unsafe { super::find_delay_slot(base, "kernel32.dll", "RegOpenKeyExW") }.is_none());
        let original = unsafe { super::hook_delay_module(base, "advapi32.dll", "RegOpenKeyExW", 0x3333) }.unwrap();
        assert_eq!(unsafe { slot.read() }, 0x3333);
        assert_eq!(original, unsafe { super::resolve("advapi32.dll", super::Import::Name("RegOpenKeyExW")) });
        assert_ne!(original, 0);
        // once: a second hook finds its replacement there
        assert!(unsafe { super::hook_delay_module(base, "advapi32.dll", "RegOpenKeyExW", 0x3333) }.is_none());
    }
}
