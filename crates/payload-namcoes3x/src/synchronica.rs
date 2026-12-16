//! Synchronica (Bandai Namco, 2015, `app\sync_release.exe` REV3.67.08, Direct3D 11, 32-bit): a
//! touch screen rhythm game. The payload is the game's `bngrw.dll` (the Banapassport reader).
//!
//! * USB dongle: the Namco key enumeration (0x863890, `(index, out) -> count`, the 0x628-byte
//!   device record: id at +0x22, 12-wchar serial at +0x428) answers one key 0x0c10 whose
//!   serial the dongle checker (0x4e5a50) accepts: 12 digits, "2731" (0xaab), then "1".
//! * I/O board: NA-JV on COM3 (`jvs.rs`): the operator switches and the coin.

use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::log;
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::{game_base, safe_read};

/// PE timestamp and image size of `sync_release.exe` (REV3.67.08).
const BUILD: (u32, u32) = (0x5d7a_046a, 0xec_3000);

/// The executable's preferred base: the addresses below are virtual addresses at it.
const IMAGE_BASE: usize = 0x40_0000;

/// The USB key enumeration.
const USB_KEY_ENUM: usize = 0x86_3890;

/// The dongle's serial: "2731" (the title), "1", then the key's own digits.
const SERIAL: &[u8; 12] = b"273110000001";

pub(crate) fn is_synchronica() -> bool {
    let base = game_base();
    let Some(pe) = safe_read::<u32>(base + 0x3c).map(|p| p as usize) else { return false };
    if pe > 0x1000 || safe_read::<u32>(base + pe) != Some(0x4550) {
        return false;
    }
    (safe_read::<u32>(base + pe + 8), safe_read::<u32>(base + pe + 24 + 56)) == (Some(BUILD.0), Some(BUILD.1))
}

/// The address of virtual address `va` of the executable, where it is loaded.
fn at(va: usize) -> usize {
    game_base() + va - IMAGE_BASE
}

pub(crate) fn init() {
    wal_payload_common::start("namcoes3-synchronica");
    log!("synchronica: Synchronica REV3.67.08");
    // mov eax, usb_key_enum; jmp eax
    let mut jump = [0xB8, 0, 0, 0, 0, 0xFF, 0xE0];
    jump[1..5].copy_from_slice(&(usb_key_enum as *const () as usize as u32).to_le_bytes());
    unsafe { patch(USB_KEY_ENUM, &[0x55, 0x8b, 0xec, 0x81, 0xec, 0x6c, 0x06, 0x00, 0x00], &jump, "usb key enumeration") };
    // The self check pings the shop's content router (192.168.132.49) with ICMP, which a Wine
    // process cannot send (error 25-3): its failures (the thread's result -1) are a success (0).
    for va in [0x75_f729, 0x75_f7b4, 0x75_f7ff, 0x75_f8e0] {
        unsafe { patch(va, &[0xc7, 0x40, 0x20, 0xff, 0xff, 0xff, 0xff], &[0xc7, 0x40, 0x20, 0, 0, 0, 0], "content router ping") };
    }
    // The shop's hours, in the ALL.Net answer's time zone (Japan): its closing (0x550dc0, the
    // test mode's close schedule, minutes before it: the announce and the close) and ALL.Net's
    // maintenance (0x550d90, 2:00-7:00) turn the network and the cards off; never.
    // The last auth's check (0x457cf0, the PC's local clock between 2:00 and 7:00) is another
    // one: at those hours the boot's last auth went offline, "first auth failed", and the game
    // stopped on 5-1 NETWORK ERROR before any request to its server.
    unsafe {
        patch(0x55_0dc0, &[0x55, 0x8b, 0xec, 0x83, 0xe4], &[0x32, 0xc0, 0xc2, 0x04, 0x00], "shop closing time");
        patch(0x55_0d90, &[0x51, 0x83, 0x3d], &[0x32, 0xc0, 0xc3], "ALL.Net maintenance time");
        patch(LOCAL_MAINTENANCE, &LOCAL_MAINTENANCE_CODE, &NEVER, "last auth's maintenance time");
    }
    wal_payload_common::input_filter::init(game_base(), |_| false);
    wal_payload_common::input_filter::own_mouse(game_base());
    touch_screen();
    // the I/O library opens the board's port itself
    let wajvio = unsafe { GetModuleHandleA(c"wajvio.dll".as_ptr().cast()) } as usize;
    crate::jvs::init(&[game_base(), wajvio]);
    fragment_pictures();
    if let Some(free) = wal_payload_common::free_play("WAL_NAMCOES3_FREEPLAY") {
        free_play(free);
    }
    // the ALL.Net auth daemon in-process (IAuth): the cabinet authenticated, online
    crate::amcus::set_identity(crate::amcus::Identity { game_id: "SDBB", game_ver: "1.00", game_cd: "SYN1", cacfg_ver: (67, 8), server: GAME_SERVER, serial: "273110000001" });
    unsafe {
        if let Some(original) = wal_payload_common::iat::hook_module(game_base(), "ole32.dll", "CoCreateInstance", crate::co_create_instance as *const () as usize) {
            crate::CO_CREATE_INSTANCE.store(original, std::sync::atomic::Ordering::Relaxed);
        }
    }
    game_server();
}

/// The game server's address, in the ALL.Net answer (its own port: the other Namco ES3 servers
/// listen on 9002).
const GAME_SERVER: &str = "127.0.0.1:9030";
/// The game server's players.
const SERVER_DIR: &str = "F:\\syncsrv";

/// The game server (`wal_namcoes3srv::synchronica`): the players of the Banapassport cards.
fn game_server() {
    let flag = |name: &str, default: bool| std::env::var(name).map_or(default, |v| v.trim() != "0");
    let name = std::env::var("WAL_NAMCOES3_PROFILE_NAME").ok().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "PLAYER".into());
    let verbose = flag("WAL_NAMCOES3_SERVER_LOG", false);
    wal_namcoes3srv::synchronica::start(GAME_SERVER, SERVER_DIR, &name, flag("WAL_SYNCHRONICA_UNLOCK_ALL", true), |line| log!("{line}"), verbose);
}

/// The game settings (test mode, `F:\save\game_setting.xml`): a pointer to the pointer to
/// them; their free play byte.
const GAME_SETTING: usize = 0x11f_0b64;
const FREE_PLAY: usize = 4;

/// Free play on or off whatever the test mode says: the I/O manager's copy of the setting
/// (0x7a0db5, `movzx edx, byte [ecx+4]`, its credits) is the option, and the setting itself is
/// kept at it (the test mode and the attract's credit line show it).
fn free_play(free: bool) {
    unsafe { patch(0x7a_0db5, &[0x0f, 0xb6, 0x51, 0x04], &[0x31, 0xd2, 0xb2, free as u8], "free play") };
    log!("synchronica: free play {}", if free { "on" } else { "off" });
    std::thread::spawn(move || loop {
        let setting = safe_read::<u32>(at(GAME_SETTING)).and_then(|p| safe_read::<u32>(p as usize)).unwrap_or(0) as usize;
        if setting != 0 && safe_read::<u8>(setting + FREE_PLAY).is_some_and(|v| v != free as u8) {
            unsafe { *((setting + FREE_PLAY) as *mut u8) = free as u8 };
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    });
}

/// The touch screen: a ready 10-finger digitizer (`GetSystemMetrics`), the game's imports of
/// the touch functions answered, the fingers posted as `WM_TOUCH` (`wm_touch_screen`).
fn touch_screen() {
    use wal_payload_common::iat::hook_module;
    use wal_payload_common::wm_touch_screen as touch;
    let base = game_base();
    unsafe {
        if let Some(real) = hook_module(base, "user32.dll", "GetSystemMetrics", touch::get_system_metrics as *const () as usize) {
            touch::GET_SYSTEM_METRICS.store(real, std::sync::atomic::Ordering::Relaxed);
        }
        hook_module(base, "user32.dll", "RegisterTouchWindow", touch::register_touch_window as *const () as usize);
        hook_module(base, "user32.dll", "GetTouchInputInfo", touch::get_touch_input_info as *const () as usize);
        hook_module(base, "user32.dll", "CloseTouchInputHandle", touch::close_touch_input_handle as *const () as usize);
    }
    touch::start("synchronica", "WAL_SYNCHRONICA_TOUCH");
    if std::env::var("WAL_NAMCOES3_AUTO_CARD").is_ok_and(|v| v.trim() == "1") {
        touch::set_intercept(card_touch);
        log!("synchronica: the first touch on the title puts the card on the reader");
    }
    std::thread::spawn(window_size);
    // a dot where player 1's gun (the mouse) touches: the game shows no cursor
    if wal_payload_common::crosshairs(true) {
        let size = std::env::var("WAL_CROSSHAIR_SIZE").ok().and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(1.5);
        wal_payload_common::pointer_d3d11::init(wal_payload_common::pointer_d3d11::Dot {
            color: [1.0, 0.125, 0.125],
            size: (size / 100.0).clamp(0.005, 0.2),
            position: wal_payload_common::gun::gun_in_picture,
            crosshair: false,
        });
    }
}

/// The window's size for the touches: the game scales them by the client size its window
/// procedure (0x469b40, its object in `GWLP_USERDATA`) takes from `WM_SIZE` (0x469ba8). The
/// window reaches its screen size while it is created (the payload's window hooks), before the
/// object is attached: without a `WM_SIZE` after it, every touch is at infinity. One is sent
/// once the object is there.
fn window_size() {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowLongA, SendMessageW, WM_SIZE};
    const GWLP_USERDATA: i32 = -21;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let hwnd = wal_payload_common::gun::find_window();
        if hwnd.is_null() || unsafe { GetWindowLongA(hwnd, GWLP_USERDATA) } == 0 {
            continue;
        }
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetClientRect(hwnd, &mut r) };
        if r.right <= 0 || r.bottom <= 0 {
            continue;
        }
        let size = (r.right as u32 & 0xffff) | (r.bottom as u32 & 0xffff) << 16;
        unsafe { SendMessageW(hwnd, WM_SIZE, 0, size as isize) };
        log!("synchronica: window size {}x{} given to the game (its touches)", r.right, r.bottom);
        return;
    }
}

// --- the atelier's fragments 12 and 13 ---

/// The real file functions under the hooks of [`fragment_pictures`].
static CREATE_FILE_A: AtomicUsize = AtomicUsize::new(0);
static CREATE_FILE_W: AtomicUsize = AtomicUsize::new(0);
static ATTRIBUTES_A: AtomicUsize = AtomicUsize::new(0);
static ATTRIBUTES_W: AtomicUsize = AtomicUsize::new(0);

/// The atelier (after a card player's credit, before the play is saved) loads the pictures of
/// every fragment of its list (`atelier.xtal`: `load_fragment_info_tex`), owned or not; the
/// dump has none for fragments 12 and 13 (Anemone, I am not Alice.): the load throws at every
/// frame, the credit never ends. Their `texture/txt_bottle` pictures (name, completed name,
/// song title, traits) are opened as fragment 14's (copies in the run directory hang the boot).
fn fragment_pictures() {
    use wal_payload_common::iat::hook_module;
    let base = game_base();
    unsafe {
        for (name, hook, real) in [
            ("CreateFileA", create_file_a as *const () as usize, &CREATE_FILE_A),
            ("CreateFileW", create_file_w as *const () as usize, &CREATE_FILE_W),
            ("GetFileAttributesA", attributes_a as *const () as usize, &ATTRIBUTES_A),
            ("GetFileAttributesW", attributes_w as *const () as usize, &ATTRIBUTES_W),
        ] {
            if let Some(original) = hook_module(base, "kernel32.dll", name, hook) {
                real.store(original, Ordering::Relaxed);
            }
        }
    }
}

/// `path` with fragment 12's or 13's `txt_bottle` picture named as fragment 14's, if it is one.
fn fragment_path(path: &str) -> Option<String> {
    let lower = path.to_ascii_lowercase().replace('/', "\\");
    let (dir, file) = lower.rsplit_once('\\')?;
    if !dir.ends_with("txt_bottle") || file.starts_with("next_") {
        return None;
    }
    let new = file.replace("_12.", "_14.").replace("_13.", "_14.").replace("traits_f12_", "traits_f14_").replace("traits_f13_", "traits_f14_");
    if new == file {
        return None;
    }
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| log!("synchronica: the atelier's fragments 12 and 13 shown with fragment 14's pictures"));
    Some(format!("{}{new}", &path[..path.len() - file.len()]))
}

fn wide(path: *const u16) -> Option<String> {
    if path.is_null() {
        return None;
    }
    let len = (0..).take_while(|&i| unsafe { *path.add(i) } != 0).count();
    Some(String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(path, len) }))
}

fn narrow(path: *const u8) -> Option<String> {
    if path.is_null() {
        return None;
    }
    Some(unsafe { std::ffi::CStr::from_ptr(path.cast()) }.to_string_lossy().into_owned())
}

type P = *mut core::ffi::c_void;

unsafe extern "system" fn create_file_a(path: *const u8, access: u32, share: u32, security: P, disposition: u32, flags: u32, template: P) -> P {
    let real: unsafe extern "system" fn(*const u8, u32, u32, P, u32, u32, P) -> P = unsafe { std::mem::transmute(CREATE_FILE_A.load(Ordering::Relaxed)) };
    match narrow(path).and_then(|p| fragment_path(&p)) {
        Some(p) => {
            let c = std::ffi::CString::new(p).unwrap_or_default();
            unsafe { real(c.as_ptr().cast(), access, share, security, disposition, flags, template) }
        }
        None => unsafe { real(path, access, share, security, disposition, flags, template) },
    }
}

unsafe extern "system" fn create_file_w(path: *const u16, access: u32, share: u32, security: P, disposition: u32, flags: u32, template: P) -> P {
    let real: unsafe extern "system" fn(*const u16, u32, u32, P, u32, u32, P) -> P = unsafe { std::mem::transmute(CREATE_FILE_W.load(Ordering::Relaxed)) };
    match wide(path).and_then(|p| fragment_path(&p)) {
        Some(p) => {
            let w: Vec<u16> = p.encode_utf16().chain(Some(0)).collect();
            unsafe { real(w.as_ptr(), access, share, security, disposition, flags, template) }
        }
        None => unsafe { real(path, access, share, security, disposition, flags, template) },
    }
}

unsafe extern "system" fn attributes_a(path: *const u8) -> u32 {
    let real: unsafe extern "system" fn(*const u8) -> u32 = unsafe { std::mem::transmute(ATTRIBUTES_A.load(Ordering::Relaxed)) };
    match narrow(path).and_then(|p| fragment_path(&p)) {
        Some(p) => {
            let c = std::ffi::CString::new(p).unwrap_or_default();
            unsafe { real(c.as_ptr().cast()) }
        }
        None => unsafe { real(path) },
    }
}

unsafe extern "system" fn attributes_w(path: *const u16) -> u32 {
    let real: unsafe extern "system" fn(*const u16) -> u32 = unsafe { std::mem::transmute(ATTRIBUTES_W.load(Ordering::Relaxed)) };
    match wide(path).and_then(|p| fragment_path(&p)) {
        Some(p) => {
            let w: Vec<u16> = p.encode_utf16().chain(Some(0)).collect();
            unsafe { real(w.as_ptr()) }
        }
        None => unsafe { real(path) },
    }
}

/// `WAL_NAMCOES3_AUTO_CARD=1`: a touch while the game waits for a card (the title) puts the
/// card on the reader instead of starting a guest game; the touch never reaches the game. The
/// game waits for a card again once the player is logged in (another card on the title): for
/// 30 s after an insertion (the login's "Touch to Play" lasts 20 s) the touches are the game's.
fn card_touch() -> bool {
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if last.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(30)) {
        return false;
    }
    let inserted = crate::touch_card();
    if inserted {
        *last = Some(std::time::Instant::now());
        log!("synchronica: card inserted by the title touch");
    }
    inserted
}

/// The USB key enumeration: one key, record `index` written to `out`.
unsafe extern "C" fn usb_key_enum(_index: i32, out: *mut u8) -> i32 {
    if !out.is_null() {
        unsafe {
            std::ptr::write_bytes(out, 0, 0x628);
            *(out.add(0x22) as *mut u16) = 0x0c10;
            let wide = out.add(0x428) as *mut u16;
            for (i, b) in SERIAL.iter().enumerate() {
                *wide.add(i) = *b as u16;
            }
        }
    }
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| log!("synchronica: usb key: 1 device, serial {}", String::from_utf8_lossy(SERIAL)));
    1
}

/// The last auth's maintenance hours (`now` between 2:00 and 7:00 on the local clock, its
/// `[last_auth] (check_start) maintenace time`): `push ebp; mov ebp, esp; and esp, -8`.
const LOCAL_MAINTENANCE: usize = 0x45_7cf0;
const LOCAL_MAINTENANCE_CODE: [u8; 6] = [0x55, 0x8b, 0xec, 0x83, 0xe4, 0xf8];
/// `xor al, al; ret`: never.
const NEVER: [u8; 3] = [0x32, 0xc0, 0xc3];

/// Writes `replacement` at virtual address `va` when the code there is `expected`.
unsafe fn patch(va: usize, expected: &[u8], replacement: &[u8], name: &str) {
    let address = at(va) as *mut u8;
    if unsafe { std::slice::from_raw_parts(address, expected.len()) } != expected {
        log!("synchronica: {name}: unexpected code at {va:#x}, not patched");
        return;
    }
    let mut old = 0;
    unsafe {
        VirtualProtect(address.cast(), replacement.len(), PAGE_EXECUTE_READWRITE, &mut old);
        std::ptr::copy_nonoverlapping(replacement.as_ptr(), address, replacement.len());
        VirtualProtect(address.cast(), replacement.len(), old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), address.cast(), replacement.len());
    }
    log!("synchronica: {name} patched");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_auth_maintenance_never() {
        // the replacement fits in the checked prologue and answers false (al = 0) at once
        assert!(NEVER.len() <= LOCAL_MAINTENANCE_CODE.len());
        assert_eq!(NEVER, [0x32, 0xc0, 0xc3]);
        assert_eq!(LOCAL_MAINTENANCE_CODE[..3], [0x55, 0x8b, 0xec]);
    }
}
