//! Windows Defender's real-time scan of the games' files: an exclusion for the images' network
//! drives (`\\mount\`, every image whatever its letter: mount.exe mounts them as `\\mount\<letter>`;
//! a local WinFsp disk's letter exists only in the user's session, the exclusions of Defender's
//! service never match it). Adding one needs an administrator: the launcher asks once (UAC), when
//! `MpCmdRun -CheckExclusion` reports the mounted image not excluded, or (that check needs an
//! administrator too) once, remembered in `defender-exclusion-added.txt`. A refusal
//! is remembered (`defender-exclusion-declined.txt` next to the launcher, deleted to be asked
//! again).

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The exclusion asked for: every image's network drive.
const EXCLUSION: &str = r"\\mount\";
const DECLINED: &str = "defender-exclusion-declined.txt";
/// Written once the exclusion was added (the check needs an administrator).
const ADDED: &str = "defender-exclusion-added.txt";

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

/// The image mounted at `root` (`\\mount\<letter>`): Defender asked (UAC) to exclude `\\mount\`
/// when it scans it.
pub fn ensure_excluded(root: &str) {
    let Some(tool) = mpcmdrun() else { return };
    let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let declined = dir.as_ref().map(|d| d.join(DECLINED));
    let added = dir.as_ref().map(|d| d.join(ADDED));
    // `-CheckExclusion` answers an administrator only: without one, the exclusion asked once
    match excluded(&tool, root) {
        Some(true) => return,
        Some(false) => {}
        None if added.as_ref().is_some_and(|a| a.is_file()) => return,
        None => {}
    }
    if declined.as_ref().is_some_and(|d| d.is_file()) {
        eprintln!("defender: {root} may be scanned by Windows Defender (exclusion declined before: delete {} to be asked again)", declined.as_ref().map_or(String::new(), |d| d.display().to_string()));
        return;
    }
    eprintln!("defender: asking to exclude {EXCLUSION} from Windows Defender's scans (administrator)");
    match run_elevated(&format!("-NoProfile -NonInteractive -WindowStyle Hidden -Command Add-MpPreference -ExclusionPath '{EXCLUSION}'")) {
        Ok(()) => {
            if let Some(a) = &added {
                let _ = std::fs::write(a, "Windows Defender exclusion of \\\\mount\\ added: delete this file to add it again.\r\n");
            }
            eprintln!("defender: {EXCLUSION} excluded");
        }
        Err(cancelled) => {
            if cancelled {
                if let Some(d) = &declined {
                    let _ = std::fs::write(d, "Windows Defender exclusion of \\\\mount\\ declined: delete this file to be asked again.\r\n");
                }
                eprintln!("defender: exclusion declined");
            } else {
                eprintln!("defender: elevated PowerShell not started");
            }
        }
    }
}

/// PowerShell with `args` as administrator (the UAC prompt), waited for (2 min at most).
/// `Err(true)`: the user refused.
fn run_elevated(args: &str) -> Result<(), bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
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
    if !info.hProcess.is_null() {
        unsafe {
            WaitForSingleObject(info.hProcess, Duration::from_secs(120).as_millis() as u32);
            CloseHandle(info.hProcess);
        }
    }
    Ok(())
}
