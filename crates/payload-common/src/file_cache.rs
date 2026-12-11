//! `WAL_READ_CACHE=<ext>[,<ext>...]` (e.g. `.vsa`): the game's data files with these
//! extensions, opened for reading, read whole into memory when opened; their `ReadFile`s are
//! served from that copy, the handle's own file pointer kept (moved as the real read would).
//!
//! Games reading their archives in small chunks on a time budget per frame (Gouketsuji
//! Ichizoku's Type X2 build: 3000-byte reads, a few per frame) load for minutes from a
//! SquashFS image or a network share, where every read is a round trip of 0.1-4 ms instead of
//! a few microseconds on a cached NTFS disk: the game stayed on a black screen.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

type P = *mut core::ffi::c_void;

/// Files larger than this are left alone.
const MAX: u64 = 512 << 20;

fn extensions() -> &'static [String] {
    static EXT: OnceLock<Vec<String>> = OnceLock::new();
    EXT.get_or_init(|| {
        std::env::var("WAL_READ_CACHE")
            .unwrap_or_default()
            .split(',')
            .map(|e| e.trim().to_ascii_lowercase())
            .filter(|e| !e.is_empty())
            .map(|e| if e.starts_with('.') { e } else { format!(".{e}") })
            .collect()
    })
}

/// The extensions read now (by the file hooks' installation, not inside a hook).
pub fn warm() {
    extensions();
}

fn cached() -> &'static Mutex<HashMap<usize, Arc<Vec<u8>>>> {
    static MAP: OnceLock<Mutex<HashMap<usize, Arc<Vec<u8>>>>> = OnceLock::new();
    MAP.get_or_init(Default::default)
}

const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_WRITE_DATA: u32 = 0x2;
const FILE_APPEND_DATA: u32 = 0x4;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;

/// `CreateFile` returned `h` for `path` (`access`, `flags`): its content read when it is one of
/// the cached extensions.
pub fn opened(h: P, path: &str, access: u32, flags: u32) {
    let exts = extensions();
    if exts.is_empty() || h.is_null() || h as isize == -1 {
        return;
    }
    if access & (GENERIC_WRITE | FILE_WRITE_DATA | FILE_APPEND_DATA) != 0 || flags & FILE_FLAG_OVERLAPPED != 0 {
        return;
    }
    let lower = path.to_ascii_lowercase();
    if !exts.iter().any(|e| lower.ends_with(e.as_str())) {
        return;
    }
    // through the game's handle (it opens its files unshared), rewound after
    match unsafe { read_whole(h) } {
        Some(data) => {
            static LOGGED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            if LOGGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 20 {
                crate::log!("file cache: {path} read in memory ({} bytes)", data.len());
            }
            cached().lock().unwrap().insert(h as usize, Arc::new(data));
        }
        None => crate::log!("file cache: {path} not read"),
    }
}

/// The whole file of `h` (Windows' own ReadFile, in large reads), its pointer back at the start.
unsafe fn read_whole(h: P) -> Option<Vec<u8>> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_BEGIN, GetFileSizeEx, ReadFile, SetFilePointerEx};
    let mut size: i64 = 0;
    if unsafe { GetFileSizeEx(h, &mut size) } == 0 || size < 0 || size as u64 > MAX {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    let mut done = 0usize;
    let mut ok = true;
    while done < data.len() {
        let chunk = (data.len() - done).min(8 << 20) as u32;
        let mut got = 0u32;
        if unsafe { ReadFile(h, data.as_mut_ptr().add(done).cast(), chunk, &mut got, std::ptr::null_mut()) } == 0 || got == 0 {
            ok = false;
            break;
        }
        done += got as usize;
    }
    unsafe { SetFilePointerEx(h, 0, std::ptr::null_mut(), FILE_BEGIN) };
    ok.then_some(data)
}

/// `ReadFile` on a cached handle (synchronous): served from memory. `None`: not cached.
pub fn read(h: P, buf: *mut u8, n: u32, read: *mut u32) -> Option<i32> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_CURRENT, SetFilePointerEx};
    let data = cached().lock().unwrap().get(&(h as usize)).cloned()?;
    let mut pos: i64 = 0;
    // the handle's file pointer (the I/O manager's, no file system round trip)
    if unsafe { SetFilePointerEx(h, 0, &mut pos, FILE_CURRENT) } == 0 {
        return None;
    }
    let start = (pos.max(0) as usize).min(data.len());
    let count = (n as usize).min(data.len() - start);
    if count > 0 {
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr().add(start), buf, count) };
        unsafe { SetFilePointerEx(h, count as i64, std::ptr::null_mut(), FILE_CURRENT) };
    }
    if !read.is_null() {
        unsafe { *read = count as u32 };
    }
    Some(1)
}

/// `CloseHandle(h)`: its copy dropped.
pub fn closed(h: P) {
    if !extensions().is_empty() {
        cached().lock().unwrap().remove(&(h as usize));
    }
}
