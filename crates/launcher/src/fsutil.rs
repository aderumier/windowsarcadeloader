//! Links of the run directory to the game's files, on each platform.
//!
//! Linux: symlinks. Windows: a folder is a junction (no privilege needed, any local volume); a
//! file is a symlink when Windows allows it (Developer Mode or an administrator), else a hard
//! link (same volume only), else a copy (DLLs and programs, which Windows' loader must find, and
//! files up to 64 MB), else nothing: [`Linked::Skipped`], the payload opens it in the dump
//! instead (`WAL_RUN_FALLBACK`: a dump on another drive, a SquashFS image's mount, without
//! Developer Mode). A hard link cannot be told from the game's own files by its type:
//! [`is_link`] takes a file with several names for a link (a file the game creates has one).

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

/// What [`link`] made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Linked {
    /// A link (or a copy): the file is in the run directory.
    Yes,
    /// Nothing: the payload reaches the file in the dump (Windows, another volume).
    Skipped,
}

/// Links `dst` to `src` (a file or a folder).
#[cfg(unix)]
pub fn link(src: &Path, dst: &Path) -> Result<Linked> {
    std::os::unix::fs::symlink(src, dst).with_context(|| format!("linking {}", dst.display()))?;
    Ok(Linked::Yes)
}

/// The entry is one of the links [`link`] makes.
#[cfg(unix)]
pub fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Removes a link, never what it points to.
#[cfg(unix)]
pub fn remove_link(path: &Path) -> Result<()> {
    fs::remove_file(path).with_context(|| format!("removing {}", path.display()))
}

/// Files larger than this are never copied when no link can be made: the dump's GB archives.
#[cfg(windows)]
const MAX_COPY: u64 = 64 << 20;

#[cfg(windows)]
pub fn link(src: &Path, dst: &Path) -> Result<Linked> {
    if src.is_dir() {
        win::junction(src, dst).with_context(|| format!("linking folder {}", dst.display()))?;
        return Ok(Linked::Yes);
    }
    if win::symlink_file(src, dst).is_ok() || fs::hard_link(src, dst).is_ok() {
        return Ok(Linked::Yes);
    }
    // the loader opens DLLs and programs itself (no payload redirect there): copied
    let code = src.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll") || e.eq_ignore_ascii_case("exe"));
    let size = fs::metadata(src).map(|m| m.len()).unwrap_or(u64::MAX);
    if code || size <= MAX_COPY {
        fs::copy(src, dst).with_context(|| format!("copying {}", dst.display()))?;
        return Ok(Linked::Yes);
    }
    Ok(Linked::Skipped)
}

#[cfg(windows)]
pub fn is_link(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else { return false };
    // symlinks and junctions (name surrogate reparse points)
    meta.file_type().is_symlink() || (meta.is_file() && win::link_count(path) > 1)
}

#[cfg(windows)]
pub fn remove_link(path: &Path) -> Result<()> {
    // a junction is a folder: removed as one (its target untouched)
    let junction = fs::symlink_metadata(path).is_ok_and(|m| {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x10 != 0
    });
    if junction { fs::remove_dir(path) } else { fs::remove_file(path) }.with_context(|| format!("removing {}", path.display()))
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CreateFileW, CreateSymbolicLinkW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle, OPEN_EXISTING, SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain([0]).collect()
    }

    /// `path` without the `\\?\` prefix of a canonical path.
    fn plain(path: &Path) -> String {
        let s = path.display().to_string();
        // `\\?\UNC\server\share\...` (a network drive's folder): `\\server\share\...`
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s)
    }

    pub fn symlink_file(src: &Path, dst: &Path) -> std::io::Result<()> {
        let ok = unsafe { CreateSymbolicLinkW(wide(dst).as_ptr(), wide(src).as_ptr(), SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE) };
        if !ok { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    }

    /// Number of names of the file (hard links).
    pub fn link_count(path: &Path) -> u32 {
        unsafe {
            let h = CreateFileW(wide(path).as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE | 4, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, std::ptr::null_mut());
            if h == INVALID_HANDLE_VALUE {
                return 0;
            }
            let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
            let ok = GetFileInformationByHandle(h, &mut info);
            CloseHandle(h);
            if ok == 0 { 0 } else { info.nNumberOfLinks }
        }
    }

    /// A junction `dst` (made here, an empty folder) to the folder `src`
    /// (`FSCTL_SET_REPARSE_POINT`, `IO_REPARSE_TAG_MOUNT_POINT`).
    pub fn junction(src: &Path, dst: &Path) -> std::io::Result<()> {
        let target = std::fs::canonicalize(src)?;
        let target = plain(&target);
        let substitute: Vec<u16> = format!(r"\??\{target}").encode_utf16().collect();
        let print: Vec<u16> = target.encode_utf16().collect();
        // MountPointReparseBuffer: SubstituteNameOffset/Length, PrintNameOffset/Length, PathBuffer
        let mut path_buffer: Vec<u16> = substitute.clone();
        path_buffer.push(0);
        path_buffer.extend(&print);
        path_buffer.push(0);
        let data_len = 8 + path_buffer.len() * 2;
        let mut buf: Vec<u8> = Vec::with_capacity(8 + data_len);
        buf.extend(0xA000_0003u32.to_le_bytes()); // IO_REPARSE_TAG_MOUNT_POINT
        buf.extend((data_len as u16).to_le_bytes());
        buf.extend(0u16.to_le_bytes());
        buf.extend(0u16.to_le_bytes());
        buf.extend(((substitute.len() * 2) as u16).to_le_bytes());
        buf.extend((((substitute.len() + 1) * 2) as u16).to_le_bytes());
        buf.extend(((print.len() * 2) as u16).to_le_bytes());
        for c in path_buffer {
            buf.extend(c.to_le_bytes());
        }
        std::fs::create_dir(dst)?;
        let result = unsafe {
            let h = CreateFileW(
                wide(dst).as_ptr(),
                GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            );
            if h == INVALID_HANDLE_VALUE {
                Err(std::io::Error::last_os_error())
            } else {
                let mut out = 0u32;
                let ok = DeviceIoControl(h, FSCTL_SET_REPARSE_POINT, buf.as_ptr() as *const c_void, buf.len() as u32, std::ptr::null_mut(), 0, &mut out, std::ptr::null_mut());
                let r = if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) };
                CloseHandle(h);
                r
            }
        };
        if result.is_err() {
            let _ = std::fs::remove_dir(dst);
        }
        result
    }
}
