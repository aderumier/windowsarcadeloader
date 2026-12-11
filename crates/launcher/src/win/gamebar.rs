//! The Xbox Game Bar off while a game runs, the user's settings restored after it. Windows
//! opens the Game Bar (`ms-gamingoverlay:`) on a game's start (its game capture, Game DVR)
//! or a controller's guide button; on a PC without the Game Bar app it opens "Get an app to
//! open this 'ms-gamingoverlay' link" instead, a window that keeps the foreground: Half-Life 2:
//! Survivor (Source ignores its input without the focus) had no controls.
//!
//! The values found are kept in `%LOCALAPPDATA%\WindowsArcadeLoader\gamebar.txt` until they are
//! restored: a launcher killed during the game restores them at its next start.

use std::path::PathBuf;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE, RegCloseKey, RegCreateKeyExW, RegDeleteValueW,
    RegQueryValueExW, RegSetValueExW,
};

/// HKCU key, DWORD value, its value during the game.
const VALUES: [(&str, &str, u32); 3] = [
    (r"System\GameConfigStore", "GameDVR_Enabled", 0),
    (r"Software\Microsoft\Windows\CurrentVersion\GameDVR", "AppCaptureEnabled", 0),
    // the guide button of a controller: no Game Bar
    (r"Software\Microsoft\GameBar", "UseNexusForGameBarEnabled", 0),
];

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn open(key: &str) -> Option<HKEY> {
    let mut h: HKEY = std::ptr::null_mut();
    let ok = unsafe {
        RegCreateKeyExW(HKEY_CURRENT_USER, wide(key).as_ptr(), 0, std::ptr::null(), REG_OPTION_NON_VOLATILE, KEY_QUERY_VALUE | KEY_SET_VALUE, std::ptr::null(), &mut h, std::ptr::null_mut())
    };
    (ok == ERROR_SUCCESS).then_some(h)
}

fn get(key: &str, name: &str) -> Option<u32> {
    let h = open(key)?;
    let (mut value, mut size, mut kind) = (0u32, 4u32, 0u32);
    let ok = unsafe { RegQueryValueExW(h, wide(name).as_ptr(), std::ptr::null(), &mut kind, (&mut value as *mut u32).cast(), &mut size) };
    unsafe { RegCloseKey(h) };
    (ok == ERROR_SUCCESS && kind == REG_DWORD).then_some(value)
}

/// `None`: the value removed.
fn set(key: &str, name: &str, value: Option<u32>) {
    let Some(h) = open(key) else { return };
    unsafe {
        match value {
            Some(v) => RegSetValueExW(h, wide(name).as_ptr(), 0, REG_DWORD, (&v as *const u32).cast(), 4),
            None => RegDeleteValueW(h, wide(name).as_ptr()),
        };
        RegCloseKey(h);
    }
}

fn saved_file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("WindowsArcadeLoader").join("gamebar.txt"))
}

/// The values a previous launcher kept (one line per value: `name=value` or `name=-`).
fn saved() -> Option<Vec<Option<u32>>> {
    let text = std::fs::read_to_string(saved_file()?).ok()?;
    let found: Vec<Option<u32>> = VALUES
        .iter()
        .map(|(_, name, _)| {
            let line = text.lines().find_map(|l| l.strip_prefix(&format!("{name}=")))?;
            line.trim().parse().ok()
        })
        .collect();
    Some(found)
}

/// The Game Bar off until it is dropped.
pub struct GameBarOff {
    original: Vec<Option<u32>>,
}

impl GameBarOff {
    pub fn new() -> GameBarOff {
        // a launcher killed during its game: its originals, not this launcher's leftovers
        let original = saved().unwrap_or_else(|| VALUES.iter().map(|(key, name, _)| get(key, name)).collect());
        if let Some(file) = saved_file() {
            let _ = std::fs::create_dir_all(file.parent().unwrap());
            let text: String = VALUES.iter().zip(&original).map(|((_, name, _), v)| format!("{name}={}\n", v.map_or("-".to_string(), |v| v.to_string()))).collect();
            let _ = std::fs::write(file, text);
        }
        for (key, name, value) in VALUES {
            set(key, name, Some(value));
        }
        eprintln!("launcher: Xbox Game Bar off during the game");
        GameBarOff { original }
    }
}

impl Drop for GameBarOff {
    fn drop(&mut self) {
        for ((key, name, _), value) in VALUES.iter().zip(&self.original) {
            set(key, name, *value);
        }
        if let Some(file) = saved_file() {
            let _ = std::fs::remove_file(file);
        }
        eprintln!("launcher: Xbox Game Bar settings restored");
    }
}
