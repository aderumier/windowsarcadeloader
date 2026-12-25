//! The screens in the game's log (reports: a game too large, too small or in a corner): each
//! one's resolution, refresh rate and Windows' display scaling.

/// Native Windows: a line per monitor, its real resolution and its scaling (150%: a program not
/// DPI aware sees 1920x1080 as 1280x720). From a thread of its own made DPI aware: the
/// launcher's own view of the screen stays as it is.
#[cfg(windows)]
pub fn log() {
    let lines = std::thread::spawn(monitors).join().unwrap_or_default();
    if lines.is_empty() {
        eprintln!("launcher: screen not found");
    }
    for line in lines {
        eprintln!("launcher: {line}");
    }
}

/// The X screen's size (Wine games and Linux games see it unscaled).
#[cfg(unix)]
pub fn log() {
    match crate::screen_size() {
        Some((w, h)) => eprintln!("launcher: screen {w}x{h}"),
        None => eprintln!("launcher: screen not found"),
    }
}

#[cfg(windows)]
fn monitors() -> Vec<String> {
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress, LoadLibraryA};

    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> i32 {
        unsafe { (*(list as *mut Vec<HMONITOR>)).push(monitor) };
        1
    }

    unsafe {
        // Windows 10 1607; without it the scaling of a program not DPI aware is always 100%
        let aware = GetProcAddress(GetModuleHandleA(c"user32.dll".as_ptr().cast()), c"SetThreadDpiAwarenessContext".as_ptr().cast())
            .is_some_and(|f| {
                let f: unsafe extern "system" fn(isize) -> isize = std::mem::transmute(f);
                // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE
                f(-3) != 0
            });
        let dpi_for_monitor = Some(LoadLibraryA(c"shcore.dll".as_ptr().cast()))
            .filter(|m| aware && !m.is_null())
            .and_then(|m| GetProcAddress(m, c"GetDpiForMonitor".as_ptr().cast()))
            .map(|f| std::mem::transmute::<_, unsafe extern "system" fn(HMONITOR, i32, *mut u32, *mut u32) -> i32>(f));

        let mut list: Vec<HMONITOR> = Vec::new();
        EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(add), &mut list as *mut _ as LPARAM);
        list.into_iter()
            .enumerate()
            .filter_map(|(i, monitor)| {
                let mut info: MONITORINFOEXW = std::mem::zeroed();
                info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
                if GetMonitorInfoW(monitor, &mut info as *mut _ as *mut _) == 0 {
                    return None;
                }
                let mut mode: DEVMODEW = std::mem::zeroed();
                mode.dmSize = size_of::<DEVMODEW>() as u16;
                let r = info.monitorInfo.rcMonitor;
                let (w, h, hz) = if EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) != 0 {
                    (mode.dmPelsWidth, mode.dmPelsHeight, mode.dmDisplayFrequency)
                } else {
                    ((r.right - r.left) as u32, (r.bottom - r.top) as u32, 0)
                };
                let (mut dpi, mut dpi_y) = (0, 0);
                // MDT_EFFECTIVE_DPI
                let known = dpi_for_monitor.is_some_and(|f| f(monitor, 0, &mut dpi, &mut dpi_y) >= 0);
                // MONITORINFOF_PRIMARY
                let primary = info.monitorInfo.dwFlags & 1 != 0;
                Some(line(i + 1, primary, (w, h, hz), (r.left, r.top), known.then_some(dpi)))
            })
            .collect()
    }
}

/// `screen 1 (primary): 3840x2160 60 Hz at 0,0, scaling 250% (240 DPI)`.
#[cfg(any(windows, test))]
fn line(number: usize, primary: bool, (w, h, hz): (u32, u32, u32), (x, y): (i32, i32), dpi: Option<u32>) -> String {
    let primary = if primary { " (primary)" } else { "" };
    // 0 and 1: the hardware's default rate
    let hz = if hz > 1 { format!(" {hz} Hz") } else { String::new() };
    let scaling = match dpi {
        Some(dpi) => format!("scaling {}% ({dpi} DPI)", (dpi * 100 + 48) / 96),
        None => "scaling unknown".to_string(),
    };
    format!("screen {number}{primary}: {w}x{h}{hz} at {x},{y}, {scaling}")
}

#[cfg(test)]
mod tests {
    use super::line;

    #[test]
    fn monitor_line() {
        assert_eq!(
            line(1, true, (3840, 2160, 60), (0, 0), Some(240)),
            "screen 1 (primary): 3840x2160 60 Hz at 0,0, scaling 250% (240 DPI)"
        );
        assert_eq!(line(2, false, (1920, 1080, 0), (-1920, 0), None), "screen 2: 1920x1080 at -1920,0, scaling unknown");
    }
}
