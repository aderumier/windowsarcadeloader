//! Windows Defender's real-time scan of the games' files: an exclusion for the mounted images.
//! - a network drive (the default, `\\mount\<letter>`): `\\mount\`
//! - a local WinFsp disk (`WAL_MOUNT_NETWORK=0`): Defender names its files `\Device\Volume{<GUID>}\...`,
//!   never by the drive letter or a folder it is mounted on (exclusions of those did not match:
//!   tested with the EICAR file), the GUID made anew by WinFsp at every mount: the exclusion is
//!   `\Device\Volume{*}\*` (the volumes Defender knows by no drive letter; files of C: still
//!   scanned with it)
//!
//! Adding one needs an administrator: the launcher asks once (UAC), when `MpCmdRun
//! -CheckExclusion` reports a path of the mounts not excluded, or (that check needs an
//! administrator too) once, remembered in a file next to the launcher
//! (`defender-volume-exclusion-added.txt`, `defender-exclusion-added.txt` for the network
//! drive's). A refusal is remembered (`defender-volume-exclusion-declined.txt`,
//! `defender-exclusion-declined.txt`; deleted to be asked again).

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The exclusion asked for, a path it covers (checked), and its files (added, declined).
struct Exclusion {
    path: &'static str,
    probe: &'static str,
    added: &'static str,
    declined: &'static str,
}

const VOLUMES: Exclusion = Exclusion {
    path: r"\Device\Volume{*}\*",
    probe: r"\Device\Volume{00000000-0000-0000-0000-000000000000}\wal.exe",
    added: "defender-volume-exclusion-added.txt",
    declined: "defender-volume-exclusion-declined.txt",
};

const NETWORK: Exclusion = Exclusion {
    path: r"\\mount\",
    probe: r"\\mount\z\wal.exe",
    added: "defender-exclusion-added.txt",
    declined: "defender-exclusion-declined.txt",
};

/// Defender's command line tool: the newest platform's, else the one in Program Files.
fn mpcmdrun() -> Option<PathBuf> {
    let platform = Path::new(r"C:\ProgramData\Microsoft\Windows Defender\Platform");
    let newest = std::fs::read_dir(platform)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("MpCmdRun.exe"))
        .filter(|p| p.is_file())
        .max();
    newest.or_else(|| {
        let program_files = std::env::var_os("ProgramFiles").map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from);
        Some(program_files.join(r"Windows Defender\MpCmdRun.exe")).filter(|p| p.is_file())
    })
}

/// `Some(true)` excluded, `Some(false)` scanned, `None` unknown (Defender absent or off).
fn excluded(tool: &Path, path: &str) -> Option<bool> {
    let status = Command::new(tool)
        .args(["-CheckExclusion", "-path", path])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(crate::wine::CREATE_NO_WINDOW)
        .status()
        .ok()?;
    match status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// An image mounted (`network`: as a network drive, else a local disk): Defender asked (UAC) to
/// exclude the mounts when it scans them.
pub fn ensure_excluded(network: bool) {
    let x = if network { &NETWORK } else { &VOLUMES };
    let Some(tool) = mpcmdrun() else { return };
    let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let declined = dir.as_ref().map(|d| d.join(x.declined));
    let added = dir.as_ref().map(|d| d.join(x.added));
    // `-CheckExclusion` answers an administrator only: without one, the exclusion asked once
    match excluded(&tool, x.probe) {
        Some(true) => return,
        Some(false) => {}
        None if added.as_ref().is_some_and(|a| a.is_file()) => return,
        None => {}
    }
    if declined.as_ref().is_some_and(|d| d.is_file()) {
        eprintln!("defender: the images may be scanned by Windows Defender (exclusion declined before: delete {} to be asked again)", declined.as_ref().map_or(String::new(), |d| d.display().to_string()));
        return;
    }
    eprintln!("defender: asking to exclude {} from Windows Defender's scans (administrator)", x.path);
    match run_elevated(&format!("-NoProfile -NonInteractive -WindowStyle Hidden -Command Add-MpPreference -ExclusionPath '{}'", x.path)) {
        Ok(()) => {
            if let Some(a) = &added {
                let _ = std::fs::write(a, format!("Windows Defender exclusion of {} added: delete this file to add it again.\r\n", x.path));
            }
            eprintln!("defender: {} excluded", x.path);
        }
        Err(cancelled) => {
            if cancelled {
                if let Some(d) = &declined {
                    let _ = std::fs::write(d, format!("Windows Defender exclusion of {} declined: delete this file to be asked again.\r\n", x.path));
                }
                eprintln!("defender: exclusion declined");
            } else {
                eprintln!("defender: the exclusion was not added (no answer within 2 minutes, or PowerShell failed)");
            }
        }
    }
}

/// PowerShell with `args` as administrator (the UAC prompt), waited for (2 min at most).
/// `Ok`: it ended with exit code 0; `Err(true)`: the user refused.
fn run_elevated(args: &str) -> Result<(), bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let verb = wide("runas");
    let file = wide("powershell.exe");
    let params = wide(args);
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    info.nShow = SW_HIDE;
    // SAFETY: the strings outlive the call; the process handle is closed below
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(unsafe { GetLastError() } == ERROR_CANCELLED);
    }
    if info.hProcess.is_null() {
        return Err(false);
    }
    // added only when PowerShell ended with success within the wait: a prompt nobody answered
    // (or a failed Add-MpPreference) is asked again at the next launch
    let mut code = 1u32;
    unsafe {
        if WaitForSingleObject(info.hProcess, Duration::from_secs(120).as_millis() as u32) == WAIT_OBJECT_0 {
            GetExitCodeProcess(info.hProcess, &mut code);
        }
        CloseHandle(info.hProcess);
    }
    if code == 0 { Ok(()) } else { Err(false) }
}
