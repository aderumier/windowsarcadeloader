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
    GetWindowLongW, GetWindowThreadProcessId, GW_OWNER, GWL_EXSTYLE, IsWindowVisible, PostMessageW, SetForegroundWindow, SwitchToThisWindow, WM_CLOSE,
    WS_EX_NOACTIVATE,
};

/// How long the launcher watches the focus after the game starts: the game's window brought to
/// the front whenever it is not during the first `INSIST`, then only a window not brought before
/// (a game that opens its real window late: CHUNITHM, after amdaemon's first start, its window
/// behind the desktop's; the user's own alt-tab away from the game kept).
const WATCH: Duration = Duration::from_secs(300);
const INSIST: Duration = Duration::from_secs(30);
const PERIOD: Duration = Duration::from_millis(500);

pub struct Focus {
    root: u32,
    start: Instant,
    last: Instant,
    /// The windows brought to the front so far.
    brought: HashSet<usize>,
}

/// Whether the game's window is brought to the front: not during the first seconds when one
/// of its own visible windows is the foreground, after them only a window never brought before.
fn should_bring(game_in_front: bool, elapsed: Duration, already_brought: bool) -> bool {
    !game_in_front && (elapsed < INSIST || !already_brought)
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

/// A visible window that takes the focus: not the payload's bezel strips (`WS_EX_NOACTIVATE`,
/// wider than Mario & Sonic's 9:16 picture: the strip was brought to the front, the game's own
/// window left behind the desktop's).
fn activatable(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd) != 0 && takes_focus(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32) }
}

fn takes_focus(ex_style: u32) -> bool {
    ex_style & WS_EX_NOACTIVATE == 0
}

/// A window counted for the focus: unowned, or owned by a hidden window (a VCL application's
/// main form under its hidden `TApplication` window); a dialog of a visible window is left out.
fn candidate_owner(owned: bool, owner_visible: bool) -> bool {
    !owned || !owner_visible
}

#[cfg(test)]
mod owner_tests {
    #[test]
    fn hidden_owner_counts() {
        assert!(super::candidate_owner(false, false));
        assert!(super::candidate_owner(true, false));
        assert!(!super::candidate_owner(true, true));
    }
}

struct Search {
    pids: HashSet<u32>,
    best: Option<(HWND, i64)>,
}

unsafe extern "system" fn each_window(hwnd: HWND, lparam: LPARAM) -> i32 {
    let search = unsafe { &mut *(lparam as *mut Search) };
    unsafe {
        let owner = GetWindow(hwnd, GW_OWNER);
        if !activatable(hwnd) || !candidate_owner(!owner.is_null(), !owner.is_null() && IsWindowVisible(owner) != 0) || !search.pids.contains(&window_pid(hwnd)) {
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
        Some(Focus { root: pid, start: now, last: now, brought: HashSet::new() })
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
        // a visible window of the game (its own dialog among them); not a hidden one of its
        // processes (CHUNITHM's first window)
        let game_in_front = !foreground.is_null() && pids.contains(&window_pid(foreground)) && activatable(foreground);
        if game_in_front {
            // the game's foreground window under another one all the same (Master Sniper behind
            // the desktop's file manager): raised, once
            if self.brought.insert(foreground as usize) {
                unsafe { BringWindowToTop(foreground) };
            }
            return;
        }
        let mut search = Search { pids, best: None };
        unsafe { EnumWindows(Some(each_window), &mut search as *mut Search as LPARAM) };
        let Some((window, _)) = search.best else { return };
        if !should_bring(game_in_front, self.start.elapsed(), self.brought.contains(&(window as usize))) {
            return;
        }
        unsafe {
            let fg_thread = if foreground.is_null() { 0 } else { GetWindowThreadProcessId(foreground, std::ptr::null_mut()) };
            let me = GetCurrentThreadId();
            let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, 1) != 0;
            BringWindowToTop(window);
            let mut ok = SetForegroundWindow(window) != 0;
            if attached {
                AttachThreadInput(me, fg_thread, 0);
            }
            // last, the way Alt+Tab switches: the launcher started from afar (a scheduled
            // task) had the two above refused while another program's window kept the front
            if !ok {
                SwitchToThisWindow(window, 1);
                ok = GetForegroundWindow() == window;
            }
            // each window logged once
            if ok && self.brought.insert(window as usize) {
                eprintln!("launcher: game window {:#x} brought to the front", window as usize);
            } else if !ok {
                static FAILED: std::sync::Once = std::sync::Once::new();
                FAILED.call_once(|| eprintln!("launcher: game window {:#x} not brought to the front (window {:#x} keeps it)", window as usize, foreground as usize));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{INSIST, should_bring, takes_focus};
    use std::time::Duration;

    #[test]
    fn bezel_strips_never_brought() {
        assert!(takes_focus(0x40000));
        assert!(!takes_focus(windows_sys::Win32::UI::WindowsAndMessaging::WS_EX_NOACTIVATE | 0x80));
    }

    #[test]
    fn late_windows_brought_once() {
        // the game in front: left alone
        assert!(!should_bring(true, Duration::from_secs(1), false));
        // first seconds: brought back each time
        assert!(should_bring(false, Duration::from_secs(5), true));
        // later: a new window brought, one already brought left (the user's alt-tab)
        assert!(should_bring(false, INSIST + Duration::from_secs(60), false));
        assert!(!should_bring(false, INSIST + Duration::from_secs(60), true));
    }
}
