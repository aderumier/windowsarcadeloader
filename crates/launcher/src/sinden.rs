//! Native Sinden border selection. Detection reads sysfs (Windows: the Raw Input devices), so
//! input-device permissions do not prevent activation. The Sinden driver still supplies the gun's coordinates.
use crate::config::Profile;
use anyhow::{Result, bail};
use wal_protocol::border::Border;

/// A Sinden light gun plugged in (its mouse: USB VID 16C0, PID 0F01/0F02 or 0F38/0F39), from
/// Windows' Raw Input devices.
#[cfg(windows)]
pub fn detected() -> bool {
    use windows_sys::Win32::UI::Input::{GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RIDI_DEVICENAME};
    const IDS: [&str; 4] = ["VID_16C0&PID_0F01", "VID_16C0&PID_0F02", "VID_16C0&PID_0F38", "VID_16C0&PID_0F39"];
    let size = std::mem::size_of::<RAWINPUTDEVICELIST>() as u32;
    let mut count = 0u32;
    if unsafe { GetRawInputDeviceList(std::ptr::null_mut(), &mut count, size) } != 0 || count == 0 {
        return false;
    }
    let mut list: Vec<RAWINPUTDEVICELIST> = Vec::with_capacity(count as usize);
    let got = unsafe { GetRawInputDeviceList(list.as_mut_ptr(), &mut count, size) };
    if got == u32::MAX {
        return false;
    }
    unsafe { list.set_len(got as usize) };
    list.iter().any(|d| {
        let mut len = 0u32;
        unsafe { GetRawInputDeviceInfoW(d.hDevice, RIDI_DEVICENAME, std::ptr::null_mut(), &mut len) };
        let mut name = vec![0u16; len as usize + 1];
        if unsafe { GetRawInputDeviceInfoW(d.hDevice, RIDI_DEVICENAME, name.as_mut_ptr().cast(), &mut len) } == u32::MAX {
            return false;
        }
        let name = String::from_utf16_lossy(&name).to_ascii_uppercase();
        IDS.iter().any(|id| name.contains(id))
    })
}

/// A Sinden light gun plugged in, from sysfs.
#[cfg(not(windows))]
pub fn detected() -> bool {
    ["/sys/class/input", "/sys/bus/usb/devices"]
        .iter()
        .any(|root| {
            std::fs::read_dir(root)
                .into_iter()
                .flatten()
                .flatten()
                .any(|entry| {
                    ["device/name", "product", "manufacturer"]
                        .iter()
                        .any(|name| {
                            std::fs::read_to_string(entry.path().join(name))
                                .is_ok_and(|v| v.to_ascii_lowercase().contains("sinden"))
                        })
                })
        })
}

pub fn select(profile: &Profile) -> Result<Option<Border>> {
    let value = |key: &str, default: &str| {
        profile
            .env
            .get(key)
            .cloned()
            .unwrap_or_else(|| default.into())
    };
    let enabled = match value("WAL_SINDEN_BORDER", "auto").trim() {
        "auto" => {
            profile.input.guns_enabled
                && !profile.input.mouse_wrap
                && (detected() || value("WAL_SINDEN_DETECTED", "0") == "1")
        }
        "1" | "on" | "true" => true,
        "0" | "off" | "false" => false,
        _ => bail!("WAL_SINDEN_BORDER: expected auto, 1, or 0"),
    };
    if !enabled {
        return Ok(None);
    }
    Ok(Some(
        Border::parse(
            &value("WAL_SINDEN_BORDER_SIZE", "medium"),
            &value("WAL_SINDEN_BORDER_COLOR", "white"),
        )
        .map_err(anyhow::Error::msg)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auto_manual_and_batocera_detection() {
        let mut profile =
            Profile::without_game(std::path::Path::new("/tmp/wal-sinden-no-config")).unwrap();
        profile.env.insert("WAL_SINDEN_DETECTED".into(), "1".into());
        assert!(select(&profile).unwrap().is_none()); // non-gun game
        profile.input.guns_enabled = true;
        assert!(select(&profile).unwrap().is_some());
        profile.env.insert("WAL_SINDEN_BORDER".into(), "0".into());
        assert!(select(&profile).unwrap().is_none());
        profile.input.guns_enabled = false;
        profile.env.insert("WAL_SINDEN_BORDER".into(), "1".into());
        assert!(select(&profile).unwrap().is_some());
        profile
            .env
            .insert("WAL_SINDEN_BORDER_SIZE".into(), "0".into());
        assert!(select(&profile).is_err());
    }
}
