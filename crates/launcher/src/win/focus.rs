//! The game's window to the front (Windows): during the first seconds of the game, when the
//! foreground window is not the game's, the largest visible window of the game's processes (the
//! started process and its descendants: `wal-loader` starts the game itself) is brought to the
//! front, as `focus.rs` does on X11 (a frontend keeping the focus hid the game).
//!
//! An "Open with" dialog shown then is closed (as its Cancel): Windows' game
//! detection opens an `ms-gamingoverlay:` link for the games it knows (Left 4 Dead: Survivors'
//! `left4dead2.exe`), and without the Xbox Game Bar app installed the shell asks which app opens
//! it (`OpenWith.exe -Embedding`, started by svchost); the game, its window behind, stopped
//! drawing. Windows' own settings are left alone.
//!
//! Windows only lets the foreground process give the foreground away: the GUI allows its launcher
//! (`AllowSetForegroundWindow`), which allows any process and attaches to the foreground window's
//! input queue before activating the game's window.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM, RECT};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, EnumWindows, GetForegroundWindow, GetWindow, GetWindowRect,
    GetWindowThreadProcessId, GW_OWNER, IsWindowVisible, PostMessageW, SetForegroundWindow, WM_CLOSE,
};

/// How long the launcher watches the focus after the game starts.
const WATCH: Duration = Duration::from_secs(30);
const PERIOD: Duration = Duration::from_millis(500);

pub struct Focus {
    root: u32,
    start: Instant,
    last: Instant,
    logged: bool,
}

/// The game's processes: `root` and its descendants.
fn process_tree(root: u32) -> HashSet<u32> {
    let mut tree = HashSet::from([root]);
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return tree;
        }
        let mut pairs = Vec::new();
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                pairs.push((entry.th32ProcessID, entry.th32ParentProcessID));
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        // parents listed after their children: until nothing is added
        loop {
            let before = tree.len();
            for (pid, parent) in &pairs {
                if tree.contains(parent) {
                    tree.insert(*pid);
                }
            }
            if tree.len() == before {
                break;
            }
        }
    }
    tree
}

/// The processes named `exe` (case insensitive).
fn processes_named(exe: &str) -> HashSet<u32> {
    let mut found = HashSet::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                if String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(exe) {
                    found.insert(entry.th32ProcessID);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    found
}

unsafe extern "system" fn close_open_with(hwnd: HWND, lparam: LPARAM) -> i32 {
    let pids = unsafe { &*(lparam as *const HashSet<u32>) };
    if unsafe { IsWindowVisible(hwnd) } != 0 && pids.contains(&window_pid(hwnd)) {
        unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
        static CLOSED: std::sync::Once = std::sync::Once::new();
        CLOSED.call_once(|| eprintln!("launcher: Windows' \"Open with\" dialog over the game closed"));
    }
    1
}

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

struct Search {
    pids: HashSet<u32>,
    best: Option<(HWND, i64)>,
}

unsafe extern "system" fn each_window(hwnd: HWND, lparam: LPARAM) -> i32 {
    let search = unsafe { &mut *(lparam as *mut Search) };
    unsafe {
        if IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() || !search.pids.contains(&window_pid(hwnd)) {
            return 1;
        }
        let mut r: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut r);
        let area = (r.right - r.left) as i64 * (r.bottom - r.top) as i64;
        if area > 0 && search.best.is_none_or(|(_, a)| area > a) {
            search.best = Some((hwnd, area));
        }
    }
    1
}

impl Focus {
    pub fn new(pid: u32) -> Option<Focus> {
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        let now = Instant::now();
        Some(Focus { root: pid, start: now, last: now, logged: false })
    }

    /// Called from the launcher's loop.
    pub fn poll(&mut self) {
        if self.start.elapsed() > WATCH || self.last.elapsed() < PERIOD {
            return;
        }
        self.last = Instant::now();
        let open_with = processes_named("OpenWith.exe");
        if !open_with.is_empty() {
            unsafe { EnumWindows(Some(close_open_with), &open_with as *const HashSet<u32> as LPARAM) };
        }
        let pids = process_tree(self.root);
        let foreground = unsafe { GetForegroundWindow() };
        if !foreground.is_null() && pids.contains(&window_pid(foreground)) {
            return;
        }
        let mut search = Search { pids, best: None };
        unsafe { EnumWindows(Some(each_window), &mut search as *mut Search as LPARAM) };
        let Some((window, _)) = search.best else { return };
        unsafe {
            let fg_thread = if foreground.is_null() { 0 } else { GetWindowThreadProcessId(foreground, std::ptr::null_mut()) };
            let me = GetCurrentThreadId();
            let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, 1) != 0;
            BringWindowToTop(window);
            let ok = SetForegroundWindow(window) != 0;
            if attached {
                AttachThreadInput(me, fg_thread, 0);
            }
            if ok && !self.logged {
                eprintln!("launcher: game window {:#x} brought to the front", window as usize);
                self.logged = true;
            } else if !ok {
                static FAILED: std::sync::Once = std::sync::Once::new();
                FAILED.call_once(|| eprintln!("launcher: game window {:#x} not brought to the front (window {:#x} keeps it)", window as usize, foreground as usize));
            }
        }
    }
}
