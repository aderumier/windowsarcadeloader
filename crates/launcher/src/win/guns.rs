//! Lightguns and mice aiming like lightguns on Windows: Raw Input, each mouse device on its own
//! (`RIDEV_INPUTSINK` on a message-only window: read while the game has the focus). The sources
//! are the Linux backend's (`guns.rs`): `x`/`y` (-32768 left/top..32767), the buttons as Linux
//! codes (`BTN_LEFT`, `BTN_RIGHT`, `BTN_MIDDLE`, `BTN_SIDE`, `BTN_EXTRA`), `offscreen` and the
//! wheel's `wheel_up` / `wheel_down` notches.
//!
//! * Guns: Windows has no udev tags: the known lightguns' USB ids (Sinden, Gun4IR, Ultimarc
//!   AimTrak), else a product name naming a gun. Players 1, 2... in Windows' device order.
//! * Mice fill the remaining players: relative motion moves a position over a virtual screen of
//!   `input.mouse_screen` pixels. A device reporting absolute positions (a gun in mouse mode)
//!   is read as a gun whatever its kind.
//! * `input.mouse_wrap`: every mouse rolls one wrapping position of player 1 (trackball games).
//!
//! The game itself never reads these devices: the payload filters the mouse. `input.guns_grab`
//! has no Windows equivalent (Windows cannot hide one mouse from the desktop): a fullscreen game
//! window takes the clicks.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wal_protocol::MAX_PLAYERS;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, GetRawInputDeviceList, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTDEVICELIST,
    RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDI_DEVICENAME, RIM_TYPEMOUSE, RegisterRawInputDevices,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG, RegisterClassW, WM_INPUT,
    WNDCLASSW,
};

use crate::mapping::RawKey;

/// A device update: (pointer index, input, value).
pub type PointerEvent = (usize, RawKey, i32);

pub struct Pointer {
    pub path: PathBuf,
    pub name: String,
    pub is_gun: bool,
    pub player: usize,
}

/// Consecutive reports at the edge before a gun counts as off-screen (a Sinden's isolated edge
/// samples when it briefly loses the border).
const OFFSCREEN_DEBOUNCE: u32 = 3;

/// How long a wheel notch holds its source (the hub samples the sources).
const WHEEL_NOTCH: Duration = Duration::from_millis(64);

/// Known lightguns (USB vendor, product; product 0: any of the vendor's).
const GUN_IDS: &[(u16, u16)] = &[
    // Sinden Lightgun
    (0x16C0, 0x0F01),
    (0x16C0, 0x0F02),
    (0x16C0, 0x0F38),
    (0x16C0, 0x0F39),
    // Gun4IR (Arduino Leonardo ids)
    (0x2341, 0x8042),
    (0x2341, 0x8043),
    (0x2341, 0x8044),
    (0x2341, 0x8045),
    // Ultimarc AimTrak
    (0xD209, 0x1601),
    (0xD209, 0x1602),
    (0xD209, 0x1603),
    (0xD209, 0x1604),
    (0xD209, 0x1605),
    (0xD209, 0x1606),
    (0xD209, 0x1607),
    (0xD209, 0x1608),
];

const BTN_LEFT: u16 = 0x110;

/// A mouse device of Raw Input.
struct Device {
    handle: HANDLE,
    /// Its interface path (`\\?\HID#VID_16C0&PID_0F38...`).
    path: String,
    name: String,
    gun: bool,
}

/// `VID_xxxx&PID_yyyy` of an interface path.
fn usb_ids(path: &str) -> Option<(u16, u16)> {
    let upper = path.to_ascii_uppercase();
    let hex = |key: &str| {
        let at = upper.find(key)? + key.len();
        u16::from_str_radix(upper.get(at..at + 4)?, 16).ok()
    };
    Some((hex("VID_")?, hex("PID_")?))
}

fn is_gun(path: &str, name: &str) -> bool {
    let known = usb_ids(path).is_some_and(|(v, p)| GUN_IDS.iter().any(|&(gv, gp)| gv == v && (gp == 0 || gp == p)));
    let lower = name.to_ascii_lowercase();
    known || ["gun", "sinden", "aimtrak", "gun4ir", "blamcon"].iter().any(|w| lower.contains(w))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// The HID product string of an interface path, if it has one.
fn product_name(path: &str) -> Option<String> {
    #[link(name = "hid")]
    unsafe extern "system" {
        fn HidD_GetProductString(device: HANDLE, buffer: *mut u16, length: u32) -> u8;
    }
    unsafe {
        let h = CreateFileW(wide(path).as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut buf = [0u16; 128];
        let ok = HidD_GetProductString(h, buf.as_mut_ptr(), (buf.len() * 2) as u32);
        CloseHandle(h);
        if ok == 0 {
            return None;
        }
        let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]).trim().to_string()).filter(|s| !s.is_empty())
    }
}

/// The mouse devices, in Windows' order, without the remote desktop's.
fn devices() -> Vec<Device> {
    let mut out = Vec::new();
    unsafe {
        let mut n = 0u32;
        let size = std::mem::size_of::<RAWINPUTDEVICELIST>() as u32;
        if GetRawInputDeviceList(std::ptr::null_mut(), &mut n, size) != 0 || n == 0 {
            return out;
        }
        let mut list: Vec<RAWINPUTDEVICELIST> = vec![std::mem::zeroed(); n as usize];
        let got = GetRawInputDeviceList(list.as_mut_ptr(), &mut n, size);
        if got == u32::MAX {
            return out;
        }
        list.truncate(got as usize);
        for d in list.iter().filter(|d| d.dwType == RIM_TYPEMOUSE) {
            let mut len = 0u32;
            GetRawInputDeviceInfoW(d.hDevice, RIDI_DEVICENAME, std::ptr::null_mut(), &mut len);
            let mut buf = vec![0u16; len as usize + 1];
            if GetRawInputDeviceInfoW(d.hDevice, RIDI_DEVICENAME, buf.as_mut_ptr() as *mut _, &mut len) == u32::MAX {
                continue;
            }
            let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
            let path = String::from_utf16_lossy(&buf[..end]);
            // the remote desktop's virtual mouse
            if path.to_ascii_uppercase().contains("RDP_MOU") {
                continue;
            }
            let name = product_name(&path).unwrap_or_else(|| "mouse".into());
            let gun = is_gun(&path, &name);
            out.push(Device { handle: d.hDevice, path, name, gun });
        }
    }
    out
}

/// The lightguns plugged (`WAL_GUN_COUNT`).
pub fn count() -> usize {
    devices().iter().filter(|d| d.gun).count().min(MAX_PLAYERS)
}

/// `v` in `min..=max` -> -32768..=32767, and whether it is on an edge.
fn normalize(v: i32, min: i32, max: i32) -> (i32, bool) {
    if max <= min {
        return (0, false);
    }
    let n = (v - min) as f64 / (max - min) as f64;
    let edge = n <= 0.0 || n >= 1.0;
    ((n.clamp(0.0, 1.0) * 65535.0).round() as i32 - 32768, edge)
}

/// `v` in `0..size` -> -32768..=32767.
fn wrapped(v: i32, size: i32) -> i32 {
    (v as i64 * 65536 / size as i64) as i32 - 32768
}

/// A pointer's reading state.
struct State {
    index: usize,
    gun: bool,
    /// Relative motion's position over the virtual screen.
    pos: [i32; 2],
    edge_streak: u32,
    offscreen: bool,
    /// Wheel direction held until (none: released).
    wheel: [Arc<Mutex<Option<Instant>>>; 2],
}

/// Finds the guns, then the mice for the remaining players, and reads them on a thread of its
/// own, sending their updates to `tx`.
pub fn start(use_mice: bool, max_mice: usize, mouse_screen: [u32; 2], wrap: bool, _grab: bool, tx: Sender<PointerEvent>) -> Vec<Pointer> {
    let all = devices();
    let size = mouse_screen.map(|s| s.max(1) as i32);
    let mut pointers = Vec::new();
    // device handle -> pointer index (wrap: every mouse is pointer 0)
    let mut by_handle: HashMap<usize, usize> = HashMap::new();
    if wrap {
        let names: Vec<&str> = all.iter().map(|d| d.name.as_str()).collect();
        if let Some(first) = all.first() {
            pointers.push(Pointer { path: first.path.clone().into(), name: names.join(", "), is_gun: false, player: 0 });
        }
        for d in &all {
            by_handle.insert(d.handle as usize, 0);
        }
    } else {
        let (guns, mice): (Vec<&Device>, Vec<&Device>) = all.iter().partition(|d| d.gun);
        let gun_count = guns.len();
        let mice = mice.into_iter().filter(|_| use_mice).take(if max_mice == 0 { usize::MAX } else { max_mice });
        for d in guns.into_iter().chain(mice).take(MAX_PLAYERS) {
            let index = pointers.len();
            by_handle.insert(d.handle as usize, index);
            pointers.push(Pointer { path: d.path.clone().into(), name: d.name.clone(), is_gun: index < gun_count, player: index });
        }
    }
    if pointers.is_empty() {
        return pointers;
    }
    let states: Vec<State> = pointers
        .iter()
        .enumerate()
        .map(|(index, p)| State { index, gun: p.is_gun, pos: size.map(|s| s / 2), edge_streak: 0, offscreen: false, wheel: Default::default() })
        .collect();
    std::thread::spawn(move || {
        if let Err(e) = read(by_handle, states, size, wrap, tx) {
            eprintln!("input: guns and mice: {e}");
        }
    });
    pointers
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// One wheel notch of direction `dir`: pressed now (released [`WHEEL_NOTCH`] later), or held one
/// notch longer.
fn wheel_notch(index: usize, dir: u8, hold: &Arc<Mutex<Option<Instant>>>, tx: &Sender<PointerEvent>) {
    let mut until = hold.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = until.as_mut() {
        *t = (*t).max(Instant::now()) + WHEEL_NOTCH;
        return;
    }
    *until = Some(Instant::now() + WHEEL_NOTCH);
    let _ = tx.send((index, RawKey::GunWheel(dir), 1));
    let (hold, tx) = (hold.clone(), tx.clone());
    std::thread::spawn(move || {
        loop {
            let left = {
                let mut until = hold.lock().unwrap_or_else(|e| e.into_inner());
                match until.map(|t| t.saturating_duration_since(Instant::now())) {
                    Some(left) if !left.is_zero() => left,
                    _ => {
                        *until = None;
                        break;
                    }
                }
            };
            std::thread::sleep(left);
        }
        let _ = tx.send((index, RawKey::GunWheel(dir), 0));
    });
}

/// The buttons of a report's `usButtonFlags`: (Linux code, pressed), down/up flag pairs.
fn buttons(flags: u16) -> impl Iterator<Item = (u16, bool)> {
    (0..5u16).flat_map(move |i| {
        let code = BTN_LEFT + i;
        let down = flags & (1 << (2 * i)) != 0;
        let up = flags & (1 << (2 * i + 1)) != 0;
        [(down, (code, true)), (up, (code, false))].into_iter().filter(|(f, _)| *f).map(|(_, e)| e)
    })
}

fn read(by_handle: HashMap<usize, usize>, mut states: Vec<State>, size: [i32; 2], wrap: bool, tx: Sender<PointerEvent>) -> Result<(), String> {
    let class: Vec<u16> = wide("wal-pointers");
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
        let rid = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
        if RegisterRawInputDevices(&rid, 1, std::mem::size_of::<RAWINPUTDEVICE>() as u32) == 0 {
            return Err(format!("RegisterRawInputDevices: {}", std::io::Error::last_os_error()));
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.message == WM_INPUT {
                let mut raw: RAWINPUT = std::mem::zeroed();
                let mut len = std::mem::size_of::<RAWINPUT>() as u32;
                let got = GetRawInputData(msg.lParam as HRAWINPUT, RID_INPUT, &mut raw as *mut _ as *mut _, &mut len, std::mem::size_of::<RAWINPUTHEADER>() as u32);
                if got != u32::MAX && raw.header.dwType == RIM_TYPEMOUSE {
                    if let Some(&index) = by_handle.get(&(raw.header.hDevice as usize)) {
                        let m = raw.data.mouse;
                        let flags = m.Anonymous.Anonymous.usButtonFlags;
                        let data = m.Anonymous.Anonymous.usButtonData as i16;
                        if report(&mut states[index], m.usFlags, m.lLastX, m.lLastY, flags, data, size, wrap, &tx).is_err() {
                            return Ok(());
                        }
                    }
                }
            }
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

/// One Raw Input mouse report of a pointer.
#[allow(clippy::too_many_arguments)]
fn report(s: &mut State, mouse_flags: u16, dx: i32, dy: i32, flags: u16, wheel: i16, size: [i32; 2], wrap: bool, tx: &Sender<PointerEvent>) -> Result<(), ()> {
    let send = |e: PointerEvent| tx.send(e).map_err(|_| ());
    let index = s.index;
    // MOUSE_MOVE_ABSOLUTE
    if mouse_flags & 0x0001 != 0 {
        // 0..65535 over the screen (or the virtual desktop): a gun's aim
        let at = [dx, dy];
        for (axis, v) in at.iter().enumerate() {
            send((index, RawKey::GunAxis(axis as u8), normalize(*v, 0, 65535).0))?;
        }
        let at_edge = at.iter().any(|v| normalize(*v, 0, 65535).1);
        s.edge_streak = if at_edge { s.edge_streak + 1 } else { 0 };
        let now = s.edge_streak >= OFFSCREEN_DEBOUNCE;
        if now != s.offscreen {
            s.offscreen = now;
            send((index, RawKey::GunOffscreen, now as i32))?;
        }
    } else if dx != 0 || dy != 0 {
        for (axis, d) in [dx, dy].into_iter().enumerate() {
            if d == 0 {
                continue;
            }
            let v = if wrap {
                s.pos[axis] = (s.pos[axis] + d).rem_euclid(size[axis]);
                wrapped(s.pos[axis], size[axis])
            } else {
                s.pos[axis] = (s.pos[axis] + d).clamp(0, size[axis]);
                normalize(s.pos[axis], 0, size[axis]).0
            };
            send((index, RawKey::GunAxis(axis as u8), v))?;
        }
    }
    for (code, down) in buttons(flags) {
        send((index, RawKey::Key(code), down as i32))?;
    }
    // RI_MOUSE_WHEEL: notches of 120
    if flags & 0x0400 != 0 && wheel != 0 && !s.gun {
        let dir = (wheel < 0) as u8;
        for _ in 0..(wheel.unsigned_abs() / 120).max(1) {
            wheel_notch(index, dir, &s.wheel[dir as usize], tx);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_guns() {
        assert_eq!(usb_ids(r"\\?\HID#VID_16C0&PID_0F38&MI_00#7&1&0&0000#{378de44c}"), Some((0x16C0, 0x0F38)));
        assert!(is_gun(r"\\?\HID#VID_16C0&PID_0F38#x", "mouse"));
        assert!(is_gun(r"\\?\HID#VID_1234&PID_0001#x", "GUN4IR Pro"));
        assert!(!is_gun(r"\\?\HID#VID_046D&PID_C077#x", "USB Optical Mouse"));
    }

    #[test]
    fn button_flags() {
        // left down, right up
        let b: Vec<_> = buttons(0x0001 | 0x0008).collect();
        assert_eq!(b, vec![(0x110, true), (0x111, false)]);
    }
}
