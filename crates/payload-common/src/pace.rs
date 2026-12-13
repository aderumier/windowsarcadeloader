//! Native Windows: the process keeps its pace when it is not the one in front.
//!
//! Windows 11 slows down a process whose windows are not in front, or that has none (power
//! throttling: its threads' speed, and its timer resolution request ignored, `Sleep(1)` back to
//! 15.6 ms). An emulated board answering from a daemon without a window (amdaemon's IO4), or a
//! game whose window lost the focus, then answers too late and the game finds the board gone
//! (Initial D THE ARCADE: "Error 6401, I/O board is not connected" seconds after the focus was
//! lost). Both slowdowns are turned off for the payload's process (`SetProcessInformation`,
//! `ProcessPowerThrottling`). Nothing under Wine.

use crate::log;

/// `PROCESS_POWER_THROTTLING_STATE`: version 1, the slowdowns controlled, all off.
#[repr(C)]
struct Throttling {
    version: u32,
    control_mask: u32,
    state_mask: u32,
}

/// `PROCESS_POWER_THROTTLING_EXECUTION_SPEED`.
const EXECUTION_SPEED: u32 = 0x1;
/// `PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION`.
const IGNORE_TIMER_RESOLUTION: u32 = 0x4;
/// `PROCESS_INFORMATION_CLASS::ProcessPowerThrottling`.
const PROCESS_POWER_THROTTLING: i32 = 4;

fn never_throttled() -> Throttling {
    Throttling { version: 1, control_mask: EXECUTION_SPEED | IGNORE_TIMER_RESOLUTION, state_mask: 0 }
}

pub fn init() {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if crate::registry::under_wine() {
        return;
    }
    let kernel32 = unsafe { GetModuleHandleA(c"kernel32.dll".as_ptr().cast()) };
    // Windows 8 and later
    let Some(set) = (unsafe { GetProcAddress(kernel32, c"SetProcessInformation".as_ptr().cast()) }) else { return };
    let set: unsafe extern "system" fn(*mut core::ffi::c_void, i32, *const core::ffi::c_void, u32) -> i32 = unsafe { std::mem::transmute(set) };
    let state = never_throttled();
    let ok = unsafe { set(GetCurrentProcess(), PROCESS_POWER_THROTTLING, (&state as *const Throttling).cast(), std::mem::size_of::<Throttling>() as u32) } != 0;
    log!("pace: the process kept at full speed in the background (power throttling off: {})", if ok { "yes" } else { "no" });
}

#[cfg(test)]
mod tests {
    #[test]
    fn both_slowdowns_off() {
        let t = super::never_throttled();
        assert_eq!((t.version, t.control_mask, t.state_mask), (1, 0x5, 0));
        assert_eq!(std::mem::size_of::<super::Throttling>(), 12);
    }
}
