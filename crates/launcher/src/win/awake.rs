//! The display and the PC kept awake while a game runs (`SetThreadExecutionState`, as video
//! players do; the power settings untouched): the display's idle timeout (an hour on the test
//! box) blanked attract modes, whose pictures nobody's input keeps on, and with the display off
//! Windows composes nothing (the batch tests' screenshots black). A display already off is
//! woken at the start by a mouse move of a pixel and back.

use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput};
use windows_sys::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SC_MONITORPOWER, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SYSCOMMAND};

/// `SC_MONITORPOWER`'s argument for the monitor on.
const MONITOR_ON: isize = -1;

/// The execution state held during the game.
fn during_game() -> u32 {
    ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
}

/// The relative mouse moves waking a display already off (the cursor back where it was).
fn wake_moves() -> [i32; 2] {
    [1, -1]
}

/// Awake until dropped (the thread that made it must live as long: the launcher's main thread).
pub struct Awake;

impl Awake {
    pub fn new() -> Awake {
        unsafe { SetThreadExecutionState(during_game()) };
        // a move of no distance is no input to the display's idle timer: a pixel and back
        let moves = wake_moves().map(|dx| INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy: 0, mouseData: 0, dwFlags: MOUSEEVENTF_MOVE, time: 0, dwExtraInfo: 0 } } });
        let sent = unsafe { SendInput(moves.len() as u32, moves.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
        let error = if sent == 0 { unsafe { windows_sys::Win32::Foundation::GetLastError() } } else { 0 };
        // the monitor's power on asked too (SC_MONITORPOWER -1: on), not waiting for the answers
        let mut result = 0usize;
        unsafe { SendMessageTimeoutW(HWND_BROADCAST, WM_SYSCOMMAND, SC_MONITORPOWER as usize, MONITOR_ON, SMTO_ABORTIFHUNG, 200, &mut result) };
        eprintln!("launcher: display kept on during the game (wake input {sent}/2, error {error})");
        Awake
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn display_and_system_held() {
        let s = super::during_game();
        assert_ne!(s & super::ES_DISPLAY_REQUIRED, 0);
        assert_ne!(s & super::ES_SYSTEM_REQUIRED, 0);
        assert_ne!(s & super::ES_CONTINUOUS, 0);
        assert_eq!(super::wake_moves().iter().sum::<i32>(), 0);
        assert!(super::wake_moves().iter().all(|m| *m != 0));
        assert_eq!(super::MONITOR_ON, -1);
    }
}
