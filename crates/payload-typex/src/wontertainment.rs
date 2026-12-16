//! Won!Tertainment Music Channel's cabinet devices (`WAL_TYPEX_WONTERTAINMENT=1`).
//!
//! * COM3: the card scanner, a barcode reader sending each card's code unprompted: 12 hex
//!   digits, CR, LF (9600 baud, 8N1). Without the port: error 600 (card scanner error). The
//!   virtual card and its picker: `wontertainment_cards.rs`.
//! * COM1 (9600 baud, 8E1): the infrared link to the Idol Puppy, the robot dog toy dancing on
//!   the cabinet. Frames `FD 02 ~(code + seq) code seq [data]`; the game's presence query `7E`
//!   wants the toy's `7E` frame back (its two state bytes equal, then 0xAA: ready), without it
//!   error 700 (Idol Puppy communication error); its other frames get the toy's `AA` ack.
//! * The touch screen: on the cabinet a touch panel driver (`Driver\tpdrv.exe`) moves the mouse;
//!   the game reads `WM_MOUSEMOVE` (the cursor's place over its client area) and the left button.
//!   The gun (`lx` / `ly`: the mouse or a lightgun) is posted as the mouse over the picture, the
//!   touch on `b3`; the real mouse and keyboard never reach the game (`input_filter`).
//!
//! The JVS switches and the card dispenser: `WAL_TYPEX_JVS_LAYOUT=wontertainment`.

use std::time::Duration;

use wal_payload_common::input_filter::{own_mouse, post_mouse};
use wal_payload_common::{gun, input, input_filter, log, screenshot, serial};
use wal_protocol::button;
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetWindowThreadProcessId, IsWindowVisible, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
};

/// `wParam`'s left button flag.
const MK_LBUTTON: usize = 0x0001;

pub(crate) fn init() {
    if !std::env::var("WAL_TYPEX_WONTERTAINMENT").is_ok_and(|v| v == "1") {
        return;
    }
    serial::install("COM3", |_| Vec::new());
    serial::install("COM1", toy);
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    input_filter::init(exe, |_| false);
    own_mouse(exe);
    std::thread::spawn(touch_thread);
    crate::wontertainment_cards::init();
    jvs_park::init();
    log!("wontertainment: card scanner on COM3, Idol Puppy on COM1, touch screen from the gun");
}

/// The JVS I/O thread's park without a lost wakeup.
///
/// The game's JVS I/O thread sets its state to 1 (waiting), clears RTS
/// (`EscapeCommFunction(CLRRTS)`) and suspends itself (`SuspendThread`); the thread that queues a
/// request resumes it when its state is 1. A `ResumeThread` between the state and the suspension
/// does nothing (the thread not suspended yet): the I/O thread then stays suspended, the requests
/// go unanswered and the game stops on error 100 (card dispenser), on native Windows (more cores,
/// another scheduling than the cabinet's). Here the thread waits on an event from its RTS clear
/// on, a resume in that time sets it: kept, not lost. A resume while the thread runs does nothing,
/// as before.
///
/// The waker then waits for the I/O thread to start (its state no longer 1): the thread that
/// queues a request takes state 1 for its completion, then queues its next request over the
/// one not sent yet. The input poll (`20 02 02 21 02`), followed by the output packet each 16 ms,
/// was overwritten: the inputs were read once every few seconds, the dispenser's gate sensor seen
/// too late (error 100). On the cabinet's single core the resumed thread ran first.
mod jvs_park {
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

    use wal_payload_common::{iat, log};
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentThreadId, GetThreadId, INFINITE, ResetEvent, SetEvent, WaitForSingleObject};

    const CLRRTS: u32 = 4;
    /// The I/O thread's state (the image at 0x400000): 1 waiting, 2 busy.
    const STATE: usize = 0x426e04;
    /// `0x41c4a0`, the game's resume, starts with `cmp dword [STATE], 1`.
    const RESUME_CHECK: usize = 0x1c4a0;
    static STATE_AT: AtomicUsize = AtomicUsize::new(0);

    static ESCAPE: AtomicUsize = AtomicUsize::new(0);
    static SUSPEND: AtomicUsize = AtomicUsize::new(0);
    static RESUME: AtomicUsize = AtomicUsize::new(0);
    static EVENT: AtomicUsize = AtomicUsize::new(0);
    /// The thread between its RTS clear and its wake (0: none).
    static PARKING: AtomicU32 = AtomicU32::new(0);
    /// The I/O thread (the one that parks itself).
    static IO_THREAD: AtomicU32 = AtomicU32::new(0);

    /// What a resume of thread `target` does: the parking thread's event set, or the real
    /// `ResumeThread`.
    pub(super) fn resume_wakes(target: u32, parking: u32) -> bool {
        target != 0 && target == parking
    }

    unsafe extern "system" fn escape(h: HANDLE, function: u32) -> i32 {
        if function == CLRRTS {
            unsafe { ResetEvent(EVENT.load(Ordering::Relaxed) as HANDLE) };
            PARKING.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
        }
        let f: unsafe extern "system" fn(HANDLE, u32) -> i32 = unsafe { std::mem::transmute(ESCAPE.load(Ordering::Relaxed)) };
        unsafe { f(h, function) }
    }

    unsafe extern "system" fn suspend(h: HANDLE) -> u32 {
        let me = unsafe { GetCurrentThreadId() };
        if unsafe { GetThreadId(h) } == me && PARKING.load(Ordering::SeqCst) == me {
            IO_THREAD.store(me, Ordering::Relaxed);
            unsafe { WaitForSingleObject(EVENT.load(Ordering::Relaxed) as HANDLE, INFINITE) };
            PARKING.store(0, Ordering::SeqCst);
            return 0;
        }
        let f: unsafe extern "system" fn(HANDLE) -> u32 = unsafe { std::mem::transmute(SUSPEND.load(Ordering::Relaxed)) };
        unsafe { f(h) }
    }

    unsafe extern "system" fn resume(h: HANDLE) -> u32 {
        let target = unsafe { GetThreadId(h) };
        let r = if resume_wakes(target, PARKING.load(Ordering::SeqCst)) {
            unsafe { SetEvent(EVENT.load(Ordering::Relaxed) as HANDLE) };
            1
        } else {
            let f: unsafe extern "system" fn(HANDLE) -> u32 = unsafe { std::mem::transmute(RESUME.load(Ordering::Relaxed)) };
            unsafe { f(h) }
        };
        let at = STATE_AT.load(Ordering::Relaxed);
        if at != 0 && target != 0 && target == IO_THREAD.load(Ordering::Relaxed) {
            let start = std::time::Instant::now();
            while !started(unsafe { std::ptr::read_volatile(at as *const i32) }) && start.elapsed() < std::time::Duration::from_millis(20) {
                std::thread::yield_now();
            }
        }
        r
    }

    /// Whether the I/O thread has left its waiting state.
    pub(super) fn started(state: i32) -> bool {
        state != 1
    }

    pub(super) fn init() {
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if event.is_null() {
            return;
        }
        EVENT.store(event as usize, Ordering::Relaxed);
        let base = iat::game_module();
        // `cmp dword ptr [0x826e04], 1`
        if unsafe { std::slice::from_raw_parts((base + RESUME_CHECK) as *const u8, 7) } == [0x83, 0x3D, 0x04, 0x6E, 0x82, 0x00, 0x01] {
            STATE_AT.store(base + STATE, Ordering::Relaxed);
        } else {
            log!("wontertainment: unknown executable, the JVS thread's resume not waited for");
        }
        let hooks: [(&str, usize, &AtomicUsize); 3] = [
            ("EscapeCommFunction", escape as *const () as usize, &ESCAPE),
            ("SuspendThread", suspend as *const () as usize, &SUSPEND),
            ("ResumeThread", resume as *const () as usize, &RESUME),
        ];
        for (name, f, slot) in hooks {
            match unsafe { iat::hook("kernel32.dll", name, f) } {
                Some(o) => slot.store(o, Ordering::Relaxed),
                None => {
                    log!("wontertainment: {name} not imported, the JVS thread's park left as it is");
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod park_tests {
    #[test]
    fn only_the_parking_thread_woken() {
        assert!(super::jvs_park::resume_wakes(42, 42));
        assert!(!super::jvs_park::resume_wakes(42, 0));
        assert!(!super::jvs_park::resume_wakes(42, 7));
        assert!(!super::jvs_park::resume_wakes(0, 0));
    }

    #[test]
    fn io_thread_started_states() {
        assert!(!super::jvs_park::started(1));
        assert!(super::jvs_park::started(2));
        assert!(super::jvs_park::started(-3));
    }
}

/// The Idol Puppy's replies.
fn toy(packet: &[u8]) -> Vec<u8> {
    let frame = |code: u8, seq: u8, data: &[u8]| {
        let mut f = vec![0xFD, 0x02, !code.wrapping_add(seq), code, seq];
        f.extend_from_slice(data);
        f
    };
    if packet.len() < 5 || packet[0] != 0xFD || packet[1] != 0x02 {
        return Vec::new();
    }
    let (code, seq) = (packet[3], packet[4]);
    match code {
        0x7E => frame(0x7E, seq, &[seq, 0xAA]),
        _ => frame(0xAA, seq, &[]),
    }
}

/// The game's window: a visible top-level window of this process.
fn game_window() -> HWND {
    unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> i32 {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == unsafe { GetCurrentProcessId() } && unsafe { IsWindowVisible(hwnd) } != 0 {
            unsafe { *(found as *mut HWND) = hwnd };
            return 0;
        }
        1
    }
    let mut found: HWND = std::ptr::null_mut();
    unsafe { EnumWindows(Some(each), &mut found as *mut HWND as LPARAM) };
    found
}

/// The gun posted as the mouse over the game's picture, `b3` its left button (the touch).
fn touch_thread() {
    let (mut last, mut touched) = ((i32::MIN, i32::MIN), false);
    let mut hwnd: HWND = std::ptr::null_mut();
    loop {
        std::thread::sleep(Duration::from_millis(8));
        if hwnd.is_null() || unsafe { IsWindowVisible(hwnd) } == 0 {
            hwnd = game_window();
            if hwnd.is_null() {
                continue;
            }
        }
        let stick = input(0);
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetClientRect(hwnd, &mut r) };
        let (sw, sh) = gun::screen_size();
        let (sx, sy) = gun::on_screen(&stick, (sw, sh));
        // the picture's place on the screen (letterboxed): the game takes its client area for it
        let (u, v) = screenshot::to_picture(sx / sw, sy / sh);
        let at = ((u * r.right as f32) as i32, (v * r.bottom as f32) as i32);
        let touch = stick.pressed(button::B3);
        let buttons = if touch { MK_LBUTTON } else { 0 };
        if at != last {
            post_mouse(hwnd, WM_MOUSEMOVE, at.0, at.1, buttons);
            last = at;
        }
        if touch != touched {
            post_mouse(hwnd, if touch { WM_LBUTTONDOWN } else { WM_LBUTTONUP }, at.0, at.1, buttons);
            touched = touch;
        }
    }
}
