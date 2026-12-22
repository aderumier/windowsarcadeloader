//! Mario Party Fushigi no Challenge World's satellite touch screen (`MPRSatellite.exe`): Windows
//! touches (`RegisterTouchWindow`, `WM_TOUCH`, `GetTouchInputInfo`), none under Wine. The game's
//! touch functions are `wm_touch_screen`'s: each seat's
//! mouse or gun touches while its `b8` is held (`b1` is the seat's jump button), the touchpad's
//! or touchscreen's fingers touch too (`input.touch`, `WAL_TYPEX_MPR_TOUCH`: `pad` the whole pad
//! is the picture, `screen` the fingers where it shows). With `WAL_CROSSHAIR`, a dot where the
//! mice point (Direct3D 11, over the picture).

use wal_payload_common::wm_touch_screen as touch;
use wal_payload_common::{iat, log};
use wal_protocol::button;

/// The satellite's seats.
const SEATS: usize = 2;

pub(crate) fn init() {
    let satellite = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case("MPRSatellite.exe"))).unwrap_or(false);
    if !satellite {
        return;
    }
    let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
    for (name, f) in [
        ("RegisterTouchWindow", touch::register_touch_window as *const () as usize),
        ("GetTouchInputInfo", touch::get_touch_input_info as *const () as usize),
        ("CloseTouchInputHandle", touch::close_touch_input_handle as *const () as usize),
    ] {
        if unsafe { iat::hook_module(base, "user32.dll", name, f) }.is_none() {
            log!("mprtouch: {name} not hooked");
        }
    }
    // research: the touch system's gesture set (`mGestureSet`, 0x891e40 stores it at 0xc38360):
    // the touch handlers (0xac3f80 down, 0xac4000 move, 0xac4080 up) pass touches on at 3 only
    std::thread::spawn(move || {
        let at = (base + 0x838360) as *const u32;
        let mut last = u32::MAX;
        loop {
            let v = unsafe { std::ptr::read_volatile(at) };
            if v != last {
                log!("mprtouch: gesture set {v}");
                last = v;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    });
    // its touches belong to its main window (the app's + 0x12c, its window procedure 0x6ee820;
    // + 0x130 its sub display's, registered first: touches there reach no button)
    touch::set_touch_window(|| {
        let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
        let app = unsafe { *((base + 0x89dd18) as *const usize) };
        (app != 0).then(|| unsafe { *((app + 0x12c) as *const usize) }).filter(|&h| h != 0)
    });
    // with both its screens (`/multidisplay`): the right seat's (player 2's) touches to its
    // sub display's window
    let multi = std::env::args().skip(1).any(|a| a.eq_ignore_ascii_case("/multidisplay") || a.eq_ignore_ascii_case("-multidisplay"));
    if multi {
        touch::set_player_window(|player| {
            let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize;
            let app = unsafe { *((base + 0x89dd18) as *const usize) };
            (player == 1 && app != 0).then(|| unsafe { *((app + 0x130) as *const usize) }).filter(|&h| h != 0)
        });
        log!("mprtouch: the right seat's touches to the sub display");
    }
    touch::set_button(button::B8);
    touch::start("mprtouch", "WAL_TYPEX_MPR_TOUCH");
    // the pointers over the main screen's picture: the right seat's not drawn with both screens
    if wal_payload_common::crosshair::init_d3d11(|x, y| Some((x, y)), if multi { 1 } else { SEATS }) {
        log!("mprtouch: touch pointers drawn (Direct3D 11)");
    }
}
