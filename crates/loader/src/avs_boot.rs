//! `wal-avs-boot <game.dll> [args...]`
//!
//! The boot program of Konami's AVS games, whose code is a DLL (Road Fighters 3D: `jgt.dll`,
//! exports `dll_entry_init` / `dll_entry_main`) that the cabinet's launcher runs. Same steps
//! as the launcher (and as spice2x's, the open-source reference):
//!
//! 0. `kbt.dll` and `kld.dll` loaded when the game has them (boot checks: Road Fighters 3D
//!    calls kbt's `bt_get_ikey_status` through `GetModuleHandleA`).
//! 1. AVS (`libavs-win32.dll`) booted with `prop/avs-config.xml`: file systems (`/dev/nvram`,
//!    `/dev/raw`), threads, the log.
//! 2. `libavs-win32-ea3.dll` and the game DLL loaded (its `libacio.dll` import: the payload;
//!    Dance Dance Revolution's `mdxja_*.dll` has none: loaded after it).
//! 3. The e-Amusement identity of `prop/eamuse-config.xml` (`ea3-config.xml` when there is one)
//!    set in the AVS environment (`/env/profile/...`: security code, PCB id, soft id code).
//! 4. `dll_entry_init(<model><dest><spec><rev><ext>, prop/app-config.xml's /param)`.
//! 5. `ea3_boot` (e-Amusement: offline without Konami's servers, the game boots on).
//! 6. `dll_entry_main()`: the game, until it exits; then `ea3_shutdown`, `avs_shutdown`.
//!
//! Run from the game directory. A game whose DLLs are in `modules/` (Winning Eleven 2012:
//! `contents/modules/`, the cabinet's layout) runs from the directory above, which holds
//! `prop/`, `data/` and `dev/`: the boot is started in `modules/` (beside the DLLs, which load
//! from the program's directory) and moves up. `WAL_KONAMI_AVS_LOG=1`: the AVS log in
//! `avs.log` there (the game DLL's `log_change_output` / `log_change_level` calls, which send it
//! elsewhere, ignored). `WAL_KONAMI_AVS_HEAP_MB`: the size of each AVS heap (16 MB by default;
//! Winning Eleven 2012 needs 30). `WAL_KONAMI_DEST`: the destination (region letter) in place of
//! the dump's `/ea3/soft/dest` (Winning Eleven 2012: `J` Japan, `A` Asia, `C` China).
//! `WAL_KONAMI_EASRV=1`: the e-Amusement services at the fake server (crate `wal-easrv`, run
//! here before `ea3_boot`)
//! (`http://127.0.0.1:33701/service/`, `/ea3/network/services`); `WAL_KONAMI_SERVICES=<url>`:
//! at that server instead (an external e-Amusement server).
//!
//! AVS 2.15.8 (Dance Dance Revolution 2013), AVS2 2.16.7 (32-bit, Steel Chronicle Victroopers) and 2.17 (64-bit, Bishi Bashi Channel: `avs2-core.dll`, `avs2-ea3.dll`, built as
//! `wal-avs-boot64.exe`): its own export names, one heap, and a log writer `(chars, n, ctx)`.

#![cfg_attr(not(windows), allow(dead_code))]

use std::ffi::{CString, c_void};
use std::io::Write;
use std::sync::Mutex;

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};

const NODE_TYPE_S32: u32 = 6;
const NODE_TYPE_STR: u32 = 11;
const NODE_TYPE_BOOL: u32 = 52;
const HEAP_SIZE_MB: usize = 16;

type Reader = unsafe extern "C" fn(u32, *mut u8, usize) -> i32;
/// AVS 2.16 and later: `(chars, n, ctx)`.
type LogWriter2 = unsafe extern "C" fn(*const u8, u32, *mut c_void) -> i32;

/// The AVS functions the boot uses (cdecl).
struct Avs {
    /// `avs_boot` (`boot2` for AVS 2.16+: one heap)
    boot: usize,
    shutdown: unsafe extern "C" fn(),
    read_query_memsize: unsafe extern "C" fn(Reader, u32, *mut c_void, *mut c_void) -> i32,
    create: unsafe extern "C" fn(u32, *mut c_void, u32) -> *mut c_void,
    insert_read: unsafe extern "C" fn(*mut c_void, *mut c_void, Reader, u32) -> i32,
    search: unsafe extern "C" fn(*mut c_void, *mut c_void, *const u8) -> *mut c_void,
    node_refer: unsafe extern "C" fn(*mut c_void, *mut c_void, *const u8, u32, *mut u8, u32) -> i32,
    node_remove: unsafe extern "C" fn(*mut c_void) -> i32,
    // varargs: (property, node, type, path, value); the value is a string pointer or an integer
    node_create: unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *const u8, usize) -> *mut c_void,
    setenv: unsafe extern "C" fn(*const u8, *const u8) -> i32,
}

fn proc(module: HMODULE, dll: &str, name: &str) -> usize {
    let c = CString::new(name).unwrap();
    match unsafe { GetProcAddress(module, c.as_ptr().cast()) } {
        Some(f) => f as usize,
        None => fail(&format!("{dll}: {name} missing")),
    }
}

fn load(dll: &str) -> HMODULE {
    let c = CString::new(dll).unwrap();
    let module = unsafe { LoadLibraryA(c.as_ptr().cast()) };
    if module.is_null() {
        fail(&format!("{dll}: cannot load (error {})", unsafe { windows_sys::Win32::Foundation::GetLastError() }));
    }
    module
}

fn fail(msg: &str) -> ! {
    eprintln!("wal-avs-boot: {msg}");
    std::process::exit(1);
}

fn c(s: &str) -> CString {
    CString::new(s).unwrap()
}

/// The XML file being read by the AVS property reader.
static READING: Mutex<(Vec<u8>, usize)> = Mutex::new((Vec::new(), 0));

unsafe extern "C" fn reader(_ctx: u32, buf: *mut u8, count: usize) -> i32 {
    let mut guard = READING.lock().unwrap();
    let (data, pos) = &mut *guard;
    let n = count.min(data.len() - *pos);
    unsafe { std::ptr::copy_nonoverlapping(data[*pos..].as_ptr(), buf, n) };
    *pos += n;
    n as i32
}

static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

unsafe extern "C" fn log_writer2(chars: *const u8, n: u32, ctx: *mut c_void) -> i32 {
    unsafe { log_writer(ctx, chars, n) };
    1
}

unsafe extern "C" fn log_writer(_ctx: *mut c_void, chars: *const u8, n: u32) -> u32 {
    if let Some(file) = LOG.lock().unwrap().as_mut()
        && !chars.is_null()
    {
        let bytes = unsafe { std::slice::from_raw_parts(chars, n as usize) };
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        let _ = file.write_all(&bytes[..end]);
        if !bytes[..end].ends_with(b"\n") {
            let _ = file.write_all(b"\n");
        }
    }
    n
}

/// The AVS functions' export names: plain in the older AVS 2 builds; AVS 2.13 (Winning Eleven
/// 2012) exports them as numbered `XC058ba5...` names (spice2x's table for that version).
struct AvsNames {
    /// The core and e-Amusement DLLs.
    core: &'static str,
    ea3: &'static str,
    /// `avs_boot` takes one heap (AVS 2.16+).
    one_heap: bool,
    /// Its log writer is `(chars, n, ctx)` (AVS 2.14+; older: `(ctx, chars, n)`).
    writer2: bool,
    boot: &'static str,
    shutdown: &'static str,
    read_query_memsize: &'static str,
    create: &'static str,
    insert_read: &'static str,
    search: &'static str,
    node_refer: &'static str,
    node_remove: &'static str,
    node_create: &'static str,
    setenv: &'static str,
    ea3_boot: &'static str,
    ea3_shutdown: &'static str,
    /// `avs_fs_open`, `avs_fs_close`, `avs_fs_copy` (bootstrap.xml's default files)
    fs_open: &'static str,
    fs_close: &'static str,
    fs_copy: &'static str,
}

const AVS_LEGACY: AvsNames = AvsNames {
    core: "libavs-win32.dll",
    ea3: "libavs-win32-ea3.dll",
    one_heap: false,
    writer2: false,
    boot: "avs_boot",
    shutdown: "avs_shutdown",
    read_query_memsize: "property_read_query_memsize",
    create: "property_create",
    insert_read: "property_insert_read",
    search: "property_search",
    node_refer: "property_node_refer",
    node_remove: "property_node_remove",
    node_create: "property_node_create",
    setenv: "std_setenv",
    ea3_boot: "ea3_boot",
    ea3_shutdown: "ea3_shutdown",
    fs_open: "avs_fs_open",
    fs_close: "avs_fs_close",
    fs_copy: "avs_fs_copy",
};

const AVS_2_13: AvsNames = AvsNames {
    core: "libavs-win32.dll",
    ea3: "libavs-win32-ea3.dll",
    one_heap: false,
    writer2: false,
    boot: "XC058ba50000f4",
    shutdown: "XC058ba5000154",
    read_query_memsize: "XC058ba5000066",
    create: "XC058ba5000107",
    insert_read: "XC058ba5000016",
    search: "XC058ba50000fb",
    node_refer: "XC058ba5000113",
    node_remove: "XC058ba5000085",
    node_create: "XC058ba5000143",
    setenv: "XC058ba5000075",
    ea3_boot: "XEb552d500005d",
    ea3_shutdown: "XEb552d5000060",
    fs_open: "XC058ba50000b6",
    fs_close: "XC058ba500011b",
    fs_copy: "XC058ba5000122",
};

/// AVS 2.15.8 (Dance Dance Revolution 2013; spice2x's table for 2.15.8.0).
const AVS_2_15_8: AvsNames = AvsNames {
    core: "libavs-win32.dll",
    ea3: "libavs-win32-ea3.dll",
    one_heap: false,
    writer2: true,
    boot: "XCd229cc0000aa",
    shutdown: "XCd229cc00001d",
    read_query_memsize: "XCd229cc0000ff",
    create: "XCd229cc000126",
    insert_read: "XCd229cc00009a",
    search: "XCd229cc00012e",
    node_refer: "XCd229cc000009",
    node_remove: "XCd229cc000028",
    node_create: "XCd229cc00002c",
    setenv: "XCd229cc000094",
    ea3_boot: "XE592acd00008c",
    ea3_shutdown: "XE592acd00005a",
    fs_open: "XCd229cc000090",
    fs_close: "XCd229cc00011f",
    fs_copy: "XCd229cc0000eb",
};

/// AVS2 2.17 (Bishi Bashi Channel, 64-bit; spice2x's table for 2.17.0 / 2.17.3).
const AVS_2_17: AvsNames = AvsNames {
    core: "avs2-core.dll",
    ea3: "avs2-ea3.dll",
    one_heap: true,
    writer2: true,
    boot: "XCgsqzn0000129",
    shutdown: "XCgsqzn000012a",
    read_query_memsize: "XCgsqzn00000b0",
    create: "XCgsqzn0000090",
    insert_read: "XCgsqzn0000094",
    search: "XCgsqzn00000a1",
    node_refer: "XCgsqzn00000af",
    node_remove: "XCgsqzn00000a3",
    node_create: "XCgsqzn00000a2",
    setenv: "XCgsqzn00000d4",
    ea3_boot: "XEmdwapa000024",
    ea3_shutdown: "XEmdwapa000025",
    fs_open: "XCgsqzn000004e",
    fs_close: "XCgsqzn0000055",
    fs_copy: "XCgsqzn0000065",
};

/// AVS2 2.16.7 (Steel Chronicle Victroopers, 32-bit `libavs-win32.dll`; spice2x's table for
/// 2.16.7.1: 2.17's numbers, its own prefixes). The other 2.16 builds number them differently.
const AVS_2_16_7: AvsNames = AvsNames {
    core: "libavs-win32.dll",
    ea3: "libavs-win32-ea3.dll",
    one_heap: true,
    writer2: true,
    boot: "XCnbrep7000129",
    shutdown: "XCnbrep700012a",
    read_query_memsize: "XCnbrep70000b0",
    create: "XCnbrep7000090",
    insert_read: "XCnbrep7000094",
    search: "XCnbrep70000a1",
    node_refer: "XCnbrep70000af",
    node_remove: "XCnbrep70000a3",
    node_create: "XCnbrep70000a2",
    setenv: "XCnbrep70000d4",
    ea3_boot: "XEyy2igh000007",
    ea3_shutdown: "XEyy2igh000008",
    fs_open: "XCnbrep700004e",
    fs_close: "XCnbrep7000055",
    fs_copy: "XCnbrep7000065",
};

/// AVS2 2.16.3 (Silent Scope: Bone Eater, 64-bit `libavs-win64.dll`; spice2x's table for
/// 2.16.3.0: 2.16.7's numbers).
const AVS_2_16_3_64: AvsNames = AvsNames { core: "libavs-win64.dll", ea3: "libavs-win64-ea3.dll", ..AVS_2_16_7 };

impl AvsNames {
    /// The game's AVS build and its core DLL, loaded: AVS2's `avs2-core.dll` when the game
    /// has it, else `libavs-win32.dll` (its export names tell the build), or 64-bit
    /// `libavs-win64.dll`.
    fn load() -> (&'static AvsNames, HMODULE) {
        let avs2 = unsafe { LoadLibraryA(c"avs2-core.dll".as_ptr().cast()) };
        if !avs2.is_null() {
            return (&AVS_2_17, avs2);
        }
        if cfg!(target_arch = "x86_64") {
            let win64 = unsafe { LoadLibraryA(c"libavs-win64.dll".as_ptr().cast()) };
            if !win64.is_null() {
                return (&AVS_2_16_3_64, win64);
            }
        }
        let m = load("libavs-win32.dll");
        let names = if unsafe { GetProcAddress(m, c"avs_boot".as_ptr().cast()) }.is_some() {
            &AVS_LEGACY
        } else if unsafe { GetProcAddress(m, c"XCnbrep7000129".as_ptr().cast()) }.is_some() {
            &AVS_2_16_7
        } else if unsafe { GetProcAddress(m, c"XCd229cc0000aa".as_ptr().cast()) }.is_some() {
            &AVS_2_15_8
        } else {
            &AVS_2_13
        };
        (names, m)
    }
}

impl Avs {
    fn new(m: HMODULE, n: &AvsNames) -> Avs {
        let d = n.core;
        unsafe {
            Avs {
                boot: proc(m, d, n.boot),
                shutdown: std::mem::transmute(proc(m, d, n.shutdown)),
                read_query_memsize: std::mem::transmute(proc(m, d, n.read_query_memsize)),
                create: std::mem::transmute(proc(m, d, n.create)),
                insert_read: std::mem::transmute(proc(m, d, n.insert_read)),
                search: std::mem::transmute(proc(m, d, n.search)),
                node_refer: std::mem::transmute(proc(m, d, n.node_refer)),
                node_remove: std::mem::transmute(proc(m, d, n.node_remove)),
                node_create: std::mem::transmute(proc(m, d, n.node_create)),
                setenv: std::mem::transmute(proc(m, d, n.setenv)),
            }
        }
    }

    /// An XML file as a property (with `extra` bytes free for new nodes).
    fn read(&self, path: &str, extra: usize) -> *mut c_void {
        let data = std::fs::read(path).unwrap_or_else(|e| fail(&format!("{path}: {e}")));
        *READING.lock().unwrap() = (data, 0);
        let size = unsafe { (self.read_query_memsize)(reader, 0, std::ptr::null_mut(), std::ptr::null_mut()) };
        if size <= 0 {
            fail(&format!("{path}: not a property file ({size:#x})"));
        }
        let size = size as usize + extra;
        let buf = Box::leak(vec![0u8; size].into_boxed_slice());
        let prop = unsafe { (self.create)(23, buf.as_mut_ptr().cast(), size as u32) };
        if prop.is_null() {
            fail(&format!("{path}: property_create failed"));
        }
        READING.lock().unwrap().1 = 0;
        if unsafe { (self.insert_read)(prop, std::ptr::null_mut(), reader, 0) } == 0 {
            fail(&format!("{path}: property_insert_read failed"));
        }
        prop
    }

    fn node(&self, prop: *mut c_void, path: &str) -> *mut c_void {
        unsafe { (self.search)(prop, std::ptr::null_mut(), c(path).as_ptr().cast()) }
    }

    fn str(&self, prop: *mut c_void, path: &str) -> String {
        let mut buf = [0u8; 64];
        let n = unsafe {
            (self.node_refer)(prop, std::ptr::null_mut(), c(path).as_ptr().cast(), NODE_TYPE_STR, buf.as_mut_ptr(), buf.len() as u32)
        };
        if n <= 0 {
            return String::new();
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..end]).into_owned()
    }

    /// Sets `path` (removed first when there).
    fn set(&self, prop: *mut c_void, path: &str, kind: u32, value: usize) {
        let node = self.node(prop, path);
        if !node.is_null() {
            unsafe { (self.node_remove)(node) };
        }
        unsafe { (self.node_create)(prop, std::ptr::null_mut(), kind, c(path).as_ptr().cast(), value) };
    }

    fn set_str(&self, prop: *mut c_void, path: &str, value: &str) {
        let v = c(value);
        self.set(prop, path, NODE_TYPE_STR, v.as_ptr() as usize);
    }

    fn setenv(&self, name: &str, value: &str) {
        unsafe { (self.setenv)(c(name).as_ptr().cast(), c(value).as_ptr().cast()) };
    }
}

/// Points `module`'s import of `name` (from any DLL) at `replacement` (a 32/64-bit PE walk of
/// its import directory).
fn hook_import(module: HMODULE, name: &str, replacement: usize) -> bool {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let base = module as usize;
    let read32 = |off: usize| unsafe { std::ptr::read_unaligned((base + off) as *const u32) } as usize;
    let pe = read32(0x3c);
    let pe64 = unsafe { *((base + pe + 0x18) as *const u16) } == 0x20b;
    let import_dir = read32(pe + if pe64 { 0x90 } else { 0x80 });
    if import_dir == 0 {
        return false;
    }
    let ptr_size = if pe64 { 8 } else { 4 };
    let mut desc = base + import_dir;
    loop {
        let names = read32(desc - base);
        let thunks = read32(desc - base + 16);
        if thunks == 0 {
            return false;
        }
        let lookup = if names != 0 { names } else { thunks };
        for i in 0.. {
            let entry = unsafe { std::ptr::read_unaligned((base + lookup + i * ptr_size) as *const usize) };
            let entry = if pe64 { entry } else { entry & 0xffff_ffff };
            if entry == 0 {
                break;
            }
            let by_ordinal = entry & (1usize << (ptr_size * 8 - 1)) != 0;
            if by_ordinal {
                continue;
            }
            let import = unsafe { std::ffi::CStr::from_ptr((base + entry + 2) as *const std::ffi::c_char) };
            if import.to_bytes() == name.as_bytes() {
                let slot = (base + thunks + i * ptr_size) as *mut usize;
                let mut old = 0;
                unsafe {
                    VirtualProtect(slot.cast(), ptr_size, PAGE_READWRITE, &mut old);
                    *slot = replacement;
                    VirtualProtect(slot.cast(), ptr_size, old, &mut old);
                }
                return true;
            }
        }
        desc += 20;
    }
}

unsafe extern "C" fn log_change_ignored(_a: usize, _b: usize) -> usize {
    0
}

fn exists(path: &str) -> bool {
    std::path::Path::new(path).is_file()
}

/// The soft id (model, dest, spec, rev, ext) of `prop/bootstrap.xml` (the cabinet's bootstrap.exe
/// config): its first `<security_code>` (`G?MKDJAA`: the model's 3 letters, dest, spec, rev) and
/// `<release_code>` (the ext).
fn bootstrap_soft_id() -> Option<[String; 5]> {
    let xml = String::from_utf8_lossy(&std::fs::read("prop/bootstrap.xml").ok()?).into_owned();
    let tag = |name: &str| {
        let start = xml.find(&format!("<{name}>"))? + name.len() + 2;
        let end = start + xml[start..].find('<')?;
        Some(xml[start..end].trim().to_string())
    };
    let code = tag("security_code")?;
    let ext = tag("release_code")?;
    if code.len() != 8 || !code.is_ascii() {
        return None;
    }
    Some([code[2..5].to_string(), code[5..6].to_string(), code[6..7].to_string(), code[7..8].to_string(), ext])
}

/// `prop/bootstrap.xml`'s default files (`<file dst="/dev/nvram/coin.xml" src="/prop/coin.xml"/>`,
/// Monster Retsuden Oreca Battle), copied with AVS's file functions (the nvram is AVS's block
/// file system) when missing, as the cabinet's bootstrap.exe does at each boot. An ARK engine game
/// without one (`ark`: Otoca D'or, plain nvram files) gets only coin.xml's free play.
fn bootstrap_default_files(core: HMODULE, names: &AvsNames, ark: bool) {
    let xml = match std::fs::read("prop/bootstrap.xml") {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) if ark => String::new(),
        Err(_) => return,
    };
    let bootstrap = !xml.is_empty();
    let defaults = match xml.find("<default>").and_then(|a| xml[a..].find("</default>").map(|b| &xml[a..a + b])) {
        Some(d) => d,
        None if !bootstrap => "",
        None => return,
    };
    // the last boot's temporary file (Windows: still open by AVS when it was to be removed)
    let _ = std::fs::remove_file("wal-nvram.tmp");
    type Open = unsafe extern "C" fn(*const u8, u16, i32) -> i32;
    type Close = unsafe extern "C" fn(i32);
    type Copy = unsafe extern "C" fn(*const u8, *const u8) -> i32;
    let (open, close, copy): (Open, Close, Copy) = unsafe {
        (
            std::mem::transmute(proc(core, names.core, names.fs_open)),
            std::mem::transmute(proc(core, names.core, names.fs_close)),
            std::mem::transmute(proc(core, names.core, names.fs_copy)),
        )
    };
    let attr = |s: &str, name: &str| {
        let start = s.find(&format!("{name}=\""))? + name.len() + 2;
        Some(s[start..start + s[start..].find('"')?].to_string())
    };
    for entry in defaults.split("<file ").skip(1) {
        let entry = &entry[..entry.find('>').unwrap_or(entry.len())];
        let (Some(dst), Some(src)) = (attr(entry, "dst"), attr(entry, "src")) else { continue };
        let (dst_c, src_c) = (c(&dst), c(&src));
        // read mode (1): an existing file is kept
        let fd = unsafe { open(dst_c.as_ptr().cast(), 1, 420) };
        if fd >= 0 {
            unsafe { close(fd) };
            continue;
        }
        let r = unsafe { copy(src_c.as_ptr().cast(), dst_c.as_ptr().cast()) };
        eprintln!("wal-avs-boot: {src} copied to {dst} ({r})");
    }
    // free play (`WAL_KONAMI_FREEPLAY`, else the common `WAL_FREEPLAY`): coin.xml's
    // `<freeplay>` (the e-Amusement credit system's) and the ARK engine's test menu setting
    // (testmode-v.xml's coinOptions, its CRC-32 in testmode-v.crc), which it copies to coin.xml
    let read = |name: &str| std::env::var(name).ok().map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty());
    let Some(on) = read("WAL_KONAMI_FREEPLAY").or_else(|| read("WAL_FREEPLAY")).map(|v| matches!(v.as_str(), "1" | "true" | "on")) else { return };
    let value = if on { "1" } else { "0" };
    let nvram = |name: &str, edit: &dyn Fn(&mut String) -> bool, crc: Option<&str>| {
        let (file, plain) = (c(&format!("/dev/nvram/{name}")), c("/wal-nvram.tmp"));
        if bootstrap && !defaults.contains(&format!("/dev/nvram/{name}")) {
            return;
        }
        let r = unsafe { copy(file.as_ptr().cast(), plain.as_ptr().cast()) };
        if r < 0 {
            eprintln!("wal-avs-boot: /dev/nvram/{name}: cannot read ({r:#x})");
            return;
        }
        let Ok(text) = std::fs::read("wal-nvram.tmp") else { return };
        let mut xml: String = text.iter().map(|&b| b as char).collect();
        if edit(&mut xml) {
            let bytes: Vec<u8> = xml.chars().map(|ch| ch as u8).collect();
            if std::fs::write("wal-nvram.tmp", &bytes).is_ok() {
                let r = unsafe { copy(plain.as_ptr().cast(), file.as_ptr().cast()) };
                eprintln!("wal-avs-boot: /dev/nvram/{name}: free play {} ({r})", if on { "on" } else { "off" });
                if let Some(crc_name) = crc
                    && std::fs::write("wal-nvram.tmp", crc32(&bytes).to_le_bytes()).is_ok()
                {
                    let crc_file = c(&format!("/dev/nvram/{crc_name}"));
                    unsafe { copy(plain.as_ptr().cast(), crc_file.as_ptr().cast()) };
                }
            }
        }
        // (on Windows AVS keeps it open until its process ends, os error 32: removed at the next
        // boot, at the start)
        let _ = std::fs::remove_file("wal-nvram.tmp");
    };
    // `<tag ...>` (the first after `after`): its text set to `value`; true when it changed
    let set = |xml: &mut String, after: &str, tag: &str| -> bool {
        let Some(from) = xml.find(after) else { return false };
        let Some(at) = xml[from..].find(tag).map(|a| from + a + tag.len()) else { return false };
        let Some(end) = xml[at..].find('<').map(|e| at + e) else { return false };
        if xml[at..end].trim() == value {
            return false;
        }
        xml.replace_range(at..end, value);
        true
    };
    nvram("coin.xml", &|xml| set(xml, "<coin>", "<freeplay __type=\"u8\">"), None);
    if !bootstrap {
        return;
    }
    // the ARK games whose free play is a play fee (Monster Retsuden Oreca Battle: coin_value 32-38,
    // free play with 0-6 cards printed): `WAL_KONAMI_FREEPLAY_FEE` the fee with free play on (off:
    // 1 coin 1 credit, when it was a free play one)
    let fee = std::env::var("WAL_KONAMI_FREEPLAY_FEE").ok().and_then(|v| v.trim().parse::<u32>().ok());
    let fee_value = |xml: &mut String| -> bool {
        let Some(fee) = fee else { return false };
        let tag = "<current __type=\"s32\">";
        let Some(from) = xml.find("<coin_value>") else { return false };
        let Some(at) = xml[from..].find(tag).map(|a| from + a + tag.len()) else { return false };
        let Some(end) = xml[at..].find('<').map(|e| at + e) else { return false };
        let current: u32 = xml[at..end].trim().parse().unwrap_or(0);
        let wanted = if on { fee } else if current >= fee.min(32) { 0 } else { current };
        if current == wanted {
            return false;
        }
        xml.replace_range(at..end, &wanted.to_string());
        true
    };
    nvram(
        "testmode-v.xml",
        &|xml| {
            let a = set(xml, "<coinOptions>", "<current __type=\"s32\">");
            let b = fee_value(xml);
            a || b
        },
        Some("testmode-v.crc"),
    );
}

/// CRC-32 (IEEE), the ARK engine's testmode-v.crc.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn main() {
    let game = std::env::args().nth(1).unwrap_or_else(|| fail("usage: wal-avs-boot <game.dll> [args...]"));
    // the game's DLLs in modules/, its files in the directory above
    if !exists("prop/avs-config.xml") && exists("../prop/avs-config.xml") {
        std::env::set_current_dir("..").unwrap_or_else(|e| fail(&format!("..: {e}")));
    }
    let heap_size = std::env::var("WAL_KONAMI_AVS_HEAP_MB").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(HEAP_SIZE_MB) * 1024 * 1024;
    if std::env::var("WAL_KONAMI_AVS_LOG").is_ok_and(|v| v.trim() == "1") {
        *LOG.lock().unwrap() = std::fs::File::create("avs.log").ok();
    }

    // the cabinet's boot check libraries, which the game finds loaded (`GetModuleHandleA`)
    for dll in ["kbt.dll", "kld.dll"] {
        if exists(dll) {
            load(dll);
        }
    }

    // 1. AVS
    let (names, avs_dll) = AvsNames::load();
    let avs = Avs::new(avs_dll, names);
    let config = avs.read("prop/avs-config.xml", 0x1000);
    let config_node = avs.node(config, "/config");
    if config_node.is_null() {
        fail("prop/avs-config.xml: no /config");
    }
    // the e-Amusement time server off (no network: the boot would wait for it)
    avs.set(config, "/config/sntp/ea_on", NODE_TYPE_BOOL, 0);
    // the PC's time zone (the cabinet's is Tokyo's), daylight saving time included (the clock
    // was an hour off in summer)
    let offset = unsafe {
        let mut tz: windows_sys::Win32::System::Time::TIME_ZONE_INFORMATION = std::mem::zeroed();
        let bias = match windows_sys::Win32::System::Time::GetTimeZoneInformation(&mut tz) {
            1 => tz.Bias + tz.StandardBias,
            2 => tz.Bias + tz.DaylightBias,
            _ => tz.Bias,
        };
        -bias * 60
    };
    avs.set(config, "/config/time/gmt_offset", NODE_TYPE_S32, offset as usize);
    let heap1 = Box::leak(vec![0u8; heap_size].into_boxed_slice());
    if names.one_heap {
        let boot: unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *mut c_void, LogWriter2, *mut c_void) -> i32 =
            unsafe { std::mem::transmute(avs.boot) };
        unsafe { boot(config_node, heap1.as_mut_ptr().cast(), heap_size, std::ptr::null_mut(), log_writer2, std::ptr::null_mut()) };
    } else {
        let heap2 = Box::leak(vec![0u8; heap_size].into_boxed_slice());
        let boot: unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *mut c_void, usize, usize, *mut c_void) =
            unsafe { std::mem::transmute(avs.boot) };
        let writer = if names.writer2 { log_writer2 as *const () as usize } else { log_writer as *const () as usize };
        unsafe { boot(config_node, heap1.as_mut_ptr().cast(), heap_size, heap2.as_mut_ptr().cast(), heap_size, writer, std::ptr::null_mut()) };
    }

    // (the ARK engine's KEP build, arkkep.dll; Steel Chronicle's arkkgg.dll has its own free play)
    let ark = std::path::Path::new(&game).file_name().is_some_and(|f| f.to_string_lossy().to_ascii_lowercase().starts_with("arkkep"));
    bootstrap_default_files(avs_dll, names, ark);

    // 2. e-Amusement library, the game
    let ea3_dll = load(names.ea3);
    let ea3_boot: unsafe extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(proc(ea3_dll, names.ea3, names.ea3_boot)) };
    let ea3_shutdown: unsafe extern "C" fn() = unsafe { std::mem::transmute(proc(ea3_dll, names.ea3, names.ea3_shutdown)) };
    let game_dll = load(&game);
    // the payload (`libacio.dll` beside the game) loaded after Dance Dance Revolution's
    // `mdxja_945.dll`, which does not import it (its I/O board is a USB device). Only there: other
    // games' DLLs load the one importing it later (Metal Gear Arcade's launch.dll, system.dll),
    // and the payload, loaded before it, would not know the game
    let ddr = std::path::Path::new(&game)
        .file_name()
        .is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with("mdxja_"));
    let payload = {
        let mut buf = [0u8; 520];
        let n = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleFileNameA(game_dll, buf.as_mut_ptr(), buf.len() as u32) } as usize;
        let path = String::from_utf8_lossy(&buf[..n]).into_owned();
        match path.rfind(['\\', '/']) {
            Some(i) => format!("{}\\libacio.dll", &path[..i]),
            None => "libacio.dll".to_string(),
        }
    };
    if ddr
        && unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(c"libacio.dll".as_ptr().cast()) }.is_null()
        && exists(&payload)
    {
        let _ = load(&payload);
        eprintln!("wal-avs-boot: {payload} (the payload) loaded after {game}");
    }
    // the AVS log kept (Metal Gear Arcade's launch.dll sends it elsewhere; spice2x's fix)
    if LOG.lock().unwrap().is_some() {
        for f in ["log_change_output", "log_change_level"] {
            if hook_import(game_dll, f, log_change_ignored as *const () as usize) {
                eprintln!("wal-avs-boot: {game}: {f} ignored (AVS log kept)");
            }
        }
    }
    let entry_init: unsafe extern "C" fn(*mut u8, *mut c_void) -> bool = unsafe { std::mem::transmute(proc(game_dll, &game, "dll_entry_init")) };
    let entry_main: unsafe extern "C" fn() -> bool = unsafe { std::mem::transmute(proc(game_dll, &game, "dll_entry_main")) };

    // 3. identity
    let ea3_path = ["prop/ea3-config.xml", "prop/ea3-cfg.xml", "prop/eamuse-config.xml"]
        .into_iter()
        .find(|p| exists(p))
        .unwrap_or_else(|| fail("no prop/ea3-config.xml or prop/eamuse-config.xml"));
    let ea3 = avs.read(ea3_path, 0x40000);
    let mut soft: Vec<String> = ["model", "dest", "spec", "rev", "ext"].iter().map(|k| avs.str(ea3, &format!("/ea3/soft/{k}"))).collect();
    // no soft id in the e-Amusement config (Monster Retsuden Oreca Battle): the cabinet's
    // bootstrap.exe makes it from prop/bootstrap.xml, its security code (`G?<model><dest><spec>
    // <rev>`, GQMKDJAA) and release code (the ext)
    if soft[0].is_empty()
        && let Some(ids) = bootstrap_soft_id()
    {
        for (i, (k, v)) in ["model", "dest", "spec", "rev", "ext"].iter().zip(ids).enumerate() {
            avs.set_str(ea3, &format!("/ea3/soft/{k}"), &v);
            soft[i] = v;
        }
    }
    if let Some(dest) = std::env::var("WAL_KONAMI_DEST").ok().map(|d| d.trim().to_string()).filter(|d| !d.is_empty()) {
        avs.set_str(ea3, "/ea3/soft/dest", &dest);
        soft[1] = dest;
    }
    // the e-Amusement services: an external server (WAL_KONAMI_SERVICES), else the payload's
    // fake one (WAL_KONAMI_EASRV=1), else the dump's
    let external = std::env::var("WAL_KONAMI_SERVICES").map(|v| v.trim().to_string()).unwrap_or_default();
    if !external.is_empty() {
        avs.set_str(ea3, "/ea3/network/services", &external);
    } else if std::env::var("WAL_KONAMI_EASRV").is_ok_and(|v| v.trim() == "1") {
        avs.set_str(ea3, "/ea3/network/services", "http://127.0.0.1:33701/service/");
    }
    let [model, dest, spec, rev, ext] = [&soft[0], &soft[1], &soft[2], &soft[3], &soft[4]];
    if model.is_empty() {
        fail(&format!("{ea3_path}: no /ea3/soft/model"));
    }
    // the PCB and hardware ids: the profile's (`WAL_KONAMI_PCBID`, `WAL_KONAMI_HARDID`), else the
    // dump's, else defaults
    let env_id = |var: &str| std::env::var(var).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let mut pcbid = env_id("WAL_KONAMI_PCBID").unwrap_or_else(|| avs.str(ea3, "/ea3/id/pcbid"));
    if pcbid.is_empty() {
        pcbid = "01201000000000010101".into();
    }
    avs.set_str(ea3, "/ea3/id/pcbid", &pcbid);
    let mut hardid = env_id("WAL_KONAMI_HARDID").unwrap_or_else(|| avs.str(ea3, "/ea3/id/hardid"));
    if hardid.is_empty() {
        hardid = "0100DEADBEEF".into();
    }
    avs.set_str(ea3, "/ea3/id/hardid", &hardid);
    let mut softid = avs.str(ea3, "/ea3/id/softid");
    if softid.is_empty() {
        softid = "012199999999".into();
        avs.set_str(ea3, "/ea3/id/softid", &softid);
    }
    let mut accountid = avs.str(ea3, "/ea3/id/accountid");
    if accountid.is_empty() {
        accountid = "012018008135".into();
        avs.set_str(ea3, "/ea3/id/accountid", &accountid);
    }
    let security_code = format!("G*{model}{dest}{spec}{rev}");
    let soft_id_code = format!("{model}:{dest}:{spec}:{rev}:{ext}");
    for (name, value) in [
        ("/env/boot/build", "windows-arcade-loader"),
        ("/env/boot/version", "windows-arcade-loader"),
        ("/env/boot/tag", "windows-arcade-loader"),
        ("/env/profile/security_code", &security_code),
        ("/env/profile/secplug_b_security_code", &security_code),
        ("/env/profile/system_id", &pcbid),
        ("/env/profile/hardware_id", &hardid),
        ("/env/profile/license_id", &softid),
        ("/env/profile/software_id", &softid),
        ("/env/profile/account_id", &accountid),
        ("/env/profile/soft_id_code", &soft_id_code),
    ] {
        avs.setenv(name, value);
    }

    // 4. the game's init
    let app = if exists("prop/app-config.xml") { avs.read("prop/app-config.xml", 0x1000) } else { std::ptr::null_mut() };
    let param = if app.is_null() { std::ptr::null_mut() } else { avs.node(app, "/param") };
    let mut init_code = format!("{model}{dest}{spec}{rev}{ext}\0").into_bytes();
    if !unsafe { entry_init(init_code.as_mut_ptr(), param) } {
        eprintln!("wal-avs-boot: dll_entry_init failed");
    }

    // 5. e-Amusement (the fake server first, WAL_KONAMI_EASRV=1: the boot asks for the services
    // at once)
    wal_easrv::init();
    unsafe { ea3_boot(avs.node(ea3, "/ea3")) };

    // 6. the game
    let ok = unsafe { entry_main() };
    unsafe {
        ea3_shutdown();
        (avs.shutdown)();
    }
    std::process::exit(if ok { 0 } else { 1 });
}
