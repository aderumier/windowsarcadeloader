//! amdaemon's `netsh` never run.
//!
//! amdaemon sets the cabinet's network adapter up with `netsh` (`amyNetworkExecuteNetsh`:
//! `CreateProcessW(NULL, "netsh ...")`, then its exit code). Wine's netsh is a stub that
//! succeeds. On Windows the PC's own one ran, failed (exit code 1, the adapter is not the
//! cabinet's) and Initial D THE ARCADE stopped on "Error 0032 / Main board Malfunctioning"; had it
//! succeeded, it would have changed the PC's network settings. `cmd.exe /d /c exit 0` runs in its
//! place: amdaemon gets a process that succeeded, the network is left as it is.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::{iat, log};

static CREATE_PROCESS_W: AtomicUsize = AtomicUsize::new(0);

type CreateProcessW = unsafe extern "system" fn(*const u16, *mut u16, *const c_void, *const c_void, i32, u32, *const c_void, *const u16, *const c_void, *mut c_void) -> i32;

/// Whether a command line (the program first, perhaps quoted, perhaps a path) runs netsh.
fn is_netsh(command: &str) -> bool {
    let program = command.trim_start().trim_start_matches('"');
    let program = program.split(['"', ' ']).next().unwrap_or_default();
    let file = program.rsplit(['\\', '/']).next().unwrap_or(program).to_ascii_lowercase();
    matches!(file.as_str(), "netsh" | "netsh.exe")
}

fn wide(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let len = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) })
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn create_process_w(
    application: *const u16,
    command: *mut u16,
    process_attributes: *const c_void,
    thread_attributes: *const c_void,
    inherit: i32,
    flags: u32,
    environment: *const c_void,
    directory: *const u16,
    startup: *const c_void,
    info: *mut c_void,
) -> i32 {
    let real: CreateProcessW = unsafe { std::mem::transmute(CREATE_PROCESS_W.load(Ordering::Relaxed)) };
    let line = if application.is_null() { wide(command) } else { wide(application) };
    if is_netsh(&line) {
        log!("alls: amdaemon's \"{}\" not run (the PC's network left as it is)", wide(command));
        let mut stand_in: Vec<u16> = "cmd.exe /d /c exit 0".encode_utf16().chain(Some(0)).collect();
        return unsafe { real(std::ptr::null(), stand_in.as_mut_ptr(), process_attributes, thread_attributes, 0, flags, environment, directory, startup, info) };
    }
    unsafe { real(application, command, process_attributes, thread_attributes, inherit, flags, environment, directory, startup, info) }
}

/// In amdaemon.
pub(crate) fn init() {
    if let Some(o) = unsafe { iat::hook("kernel32.dll", "CreateProcessW", create_process_w as *const () as usize) } {
        CREATE_PROCESS_W.store(o, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn netsh_command_lines_recognized() {
        assert!(super::is_netsh("netsh interface ip set address \"Ethernet\" static 192.168.158.5"));
        assert!(super::is_netsh("\"C:\\Windows\\System32\\netsh.exe\" interface ipv4 show"));
        assert!(super::is_netsh("NETSH.EXE winsock reset"));
        assert!(!super::is_netsh("cmd.exe /c netsh"));
        assert!(!super::is_netsh("netshare.exe"));
        assert!(!super::is_netsh(""));
    }
}
