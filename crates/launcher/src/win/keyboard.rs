//! Keyboards on Windows: Raw Input (`RIDEV_INPUTSINK` on a message-only window), read while the
//! game window has the focus, as evdev reads them on Linux. Scancodes are translated to the Linux
//! key codes the profiles name (`KEY_Z`): set 1 scancodes are the Linux codes for the base keys,
//! the `E0` ones are listed. The game never sees the keyboard itself: the payload filters it.

use std::collections::HashSet;
use std::sync::mpsc::{Receiver, Sender, channel};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceList, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTDEVICELIST, RAWINPUTHEADER, RID_INPUT,
    RIDEV_INPUTSINK, RIM_TYPEKEYBOARD, RegisterRawInputDevices,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG, RI_KEY_BREAK, RI_KEY_E0, RI_KEY_E1,
    RegisterClassW, WM_INPUT, WNDCLASSW,
};

/// Linux key code of an `E0` scancode.
fn extended(make: u16) -> Option<u16> {
    Some(match make {
        0x1C => 96,  // KEY_KPENTER
        0x1D => 97,  // KEY_RIGHTCTRL
        0x35 => 98,  // KEY_KPSLASH
        0x37 => 99,  // KEY_SYSRQ
        0x38 => 100, // KEY_RIGHTALT
        0x47 => 102, // KEY_HOME
        0x48 => 103, // KEY_UP
        0x49 => 104, // KEY_PAGEUP
        0x4B => 105, // KEY_LEFT
        0x4D => 106, // KEY_RIGHT
        0x4F => 107, // KEY_END
        0x50 => 108, // KEY_DOWN
        0x51 => 109, // KEY_PAGEDOWN
        0x52 => 110, // KEY_INSERT
        0x53 => 111, // KEY_DELETE
        0x5B => 125, // KEY_LEFTMETA
        0x5C => 126, // KEY_RIGHTMETA
        0x5D => 127, // KEY_COMPOSE
        _ => return None,
    })
}

/// Linux key code of a Raw Input keyboard report.
fn linux_code(make: u16, flags: u16) -> Option<u16> {
    if flags & RI_KEY_E1 as u16 != 0 {
        // Pause
        return Some(119);
    }
    if flags & RI_KEY_E0 as u16 != 0 {
        return extended(make);
    }
    match make {
        // the base keys up to F12: same codes (KEY_ESC 1 .. KEY_F12 88)
        1..=0x58 => Some(make),
        _ => None,
    }
}

/// Number of keyboards Windows lists.
fn keyboard_count() -> usize {
    unsafe {
        let mut n = 0u32;
        let size = std::mem::size_of::<RAWINPUTDEVICELIST>() as u32;
        if GetRawInputDeviceList(std::ptr::null_mut(), &mut n, size) != 0 || n == 0 {
            return 0;
        }
        let mut list: Vec<RAWINPUTDEVICELIST> = vec![std::mem::zeroed(); n as usize];
        let got = GetRawInputDeviceList(list.as_mut_ptr(), &mut n, size);
        if got == u32::MAX {
            return 0;
        }
        list.truncate(got as usize);
        list.iter().filter(|d| d.dwType == RIM_TYPEKEYBOARD).count()
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Reads every keyboard (no exclusive access: the game window still gets its keys): (key code,
/// value) events, and the number of keyboards.
pub fn start_keyboards() -> (Receiver<(u16, i32)>, usize) {
    let (tx, rx) = channel();
    let count = keyboard_count();
    eprintln!("input: {count} keyboard(s) (Raw Input)");
    std::thread::spawn(move || {
        if let Err(e) = read_keyboards(tx) {
            eprintln!("input: keyboards: {e}");
        }
    });
    (rx, count.max(1))
}

fn read_keyboards(tx: Sender<(u16, i32)>) -> Result<(), String> {
    let class: Vec<u16> = "wal-keyboards\0".encode_utf16().collect();
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = instance;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), instance, std::ptr::null());
        if hwnd.is_null() {
            return Err(format!("CreateWindowEx: {}", std::io::Error::last_os_error()));
        }
        let rid = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
        if RegisterRawInputDevices(&rid, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32) == 0 {
            return Err(format!("RegisterRawInputDevices: {}", std::io::Error::last_os_error()));
        }
        // keys held, for autorepeat (sent again by Windows) to be dropped as evdev's value 2
        let mut held: HashSet<u16> = HashSet::new();
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.message == WM_INPUT {
                let mut raw: RAWINPUT = std::mem::zeroed();
                let mut size = std::mem::size_of::<RAWINPUT>() as u32;
                let got = GetRawInputData(msg.lParam as HRAWINPUT, RID_INPUT, &mut raw as *mut _ as *mut _, &mut size, std::mem::size_of::<RAWINPUTHEADER>() as u32);
                // (no device: a program's synthesized keys, not the player's)
                if got != u32::MAX && raw.header.dwType == RIM_TYPEKEYBOARD && !raw.header.hDevice.is_null() {
                    let kb = raw.data.keyboard;
                    // fake shifts Windows adds around some extended keys
                    if kb.MakeCode != 0 && kb.MakeCode != 0xFF && !(kb.Flags & RI_KEY_E0 as u16 != 0 && kb.MakeCode == 0x2A) {
                        if let Some(code) = linux_code(kb.MakeCode, kb.Flags) {
                            let down = kb.Flags & RI_KEY_BREAK as u16 == 0;
                            let changed = if down { held.insert(code) } else { held.remove(&code) };
                            if changed && tx.send((code, down as i32)).is_err() {
                                return Ok(());
                            }
                        }
                    }
                }
            }
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        assert_eq!(linux_code(0x2C, 0), Some(44)); // KEY_Z
        assert_eq!(linux_code(0x1D, 0), Some(29)); // KEY_LEFTCTRL
        assert_eq!(linux_code(0x1D, RI_KEY_E0 as u16), Some(97));
        assert_eq!(linux_code(0x48, RI_KEY_E0 as u16), Some(103));
        assert_eq!(linux_code(0x3B, 0), Some(59)); // KEY_F1
    }
}
