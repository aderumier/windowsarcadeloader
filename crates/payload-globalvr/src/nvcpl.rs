//! The cabinet frontends' NVIDIA control panel calls (`rundll32.exe NvCpl.dll,dtcfg setgamma ...`
//! from UltraPin's, `rundll32 nvcpl.dll,dtcfg setmode 1 800 600 32 60` from Need for Speed
//! Carbon's and NASCAR's shell): the old control panel no PC has, Windows showed "There was a
//! problem starting nvcpl.dll" over the frontend (Wine's rundll32 fails silently). Not started:
//! answered as a program that ended at once. Carbon's `GammaSet.exe` (its gamma through the same
//! control panel: `rundll32.exe NvCpl.dll,dtcfg setgamma all all %1.2f`) neither.
//!
//! PGA TOUR Golf's `LEDInit.exe -a` (the cabinet's LED marquee sign: `LedManager` opens COM1 and
//! sends `LEDData.xml`'s text) neither: no sign to drive. On Windows without COM1 its unhandled
//! .NET exception left a "Common Language Runtime Debugging Services" box over every game after
//! it; under Wine it wrote to the PC's real serial port.

use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::{late_hooks, log};

static ORIG_CREATE_PROCESS_A: AtomicUsize = AtomicUsize::new(0);

/// Whether a command line runs the NVIDIA control panel (itself or through `GammaSet.exe`).
pub(crate) fn is_nvcpl(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    line.contains("nvcpl.dll") || line.contains("gammaset.exe")
}

/// Whether a command line runs PGA TOUR Golf's LED sign program.
pub(crate) fn is_led_sign(line: &str) -> bool {
    line.to_ascii_lowercase().contains("ledinit.exe")
}

/// `CreateProcessA` of the frontend and of the DLLs of its folder (its plug-ins) hooked.
pub(crate) fn hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| late_hooks::hook("kernel32.dll", "CreateProcessA", create_process_a as *const () as usize, &ORIG_CREATE_PROCESS_A));
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn create_process_a(
    app: *const u8,
    cmd: *mut u8,
    pa: usize,
    ta: usize,
    inherit: i32,
    flags: u32,
    env: usize,
    dir: *const u8,
    si: usize,
    pi: usize,
) -> i32 {
    type CreateProcessA = unsafe extern "system" fn(*const u8, *mut u8, usize, usize, i32, u32, usize, *const u8, usize, usize) -> i32;
    let orig: CreateProcessA = unsafe { std::mem::transmute(ORIG_CREATE_PROCESS_A.load(Ordering::Relaxed)) };
    if !cmd.is_null() {
        let line = unsafe { std::ffi::CStr::from_ptr(cmd.cast()) }.to_string_lossy();
        let led_sign = is_led_sign(&line);
        if is_nvcpl(&line) || led_sign {
            if led_sign {
                log!("nvcpl: the frontend's LED sign program not run ({line})");
            } else {
                log!("nvcpl: the frontend's NVIDIA control panel call not run ({line})");
            }
            // "started and already ended": the frontend waits for the process (its handle in a
            // MsgWaitForMultipleObjects loop, endless on a failure's null handle) and closes
            // nothing; a signalled event stands for the process and its thread
            if pi != 0 {
                use windows_sys::Win32::System::Threading::CreateEventW;
                let done = || unsafe { CreateEventW(std::ptr::null(), 1, 1, std::ptr::null()) } as usize;
                unsafe {
                    let info = pi as *mut usize;
                    *info = done();
                    *info.add(1) = done();
                    *(info.add(2) as *mut [u32; 2]) = [0, 0];
                }
            }
            return 1;
        }
    }
    unsafe { orig(app, cmd, pa, ta, inherit, flags, env, dir, si, pi) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn control_panel_calls_recognized() {
        assert!(super::is_nvcpl("rundll32 nvcpl.dll,dtcfg setmode 1 800 600 32 60"));
        assert!(super::is_nvcpl("rundll32.exe NvCpl.dll,dtcfg setgamma 1 all 1.0"));
        assert!(super::is_nvcpl("\"C:\\Shell\\GammaSet.exe\" 1.0"));
        assert!(!super::is_nvcpl("C:\\Game\\NFSC.exe -cabinet"));
    }

    #[test]
    fn led_sign_program_recognized() {
        assert!(super::is_led_sign("\"\\\\mount\\z\\PGA_TOUR_GOLF_2006\\Shell\\LEDInit.exe\" -a"));
        assert!(super::is_led_sign("LEDInit.exe -i"));
        assert!(!super::is_led_sign("\"Z:\\hercules\\GVRCoinMonitor.exe\""));
    }
}
