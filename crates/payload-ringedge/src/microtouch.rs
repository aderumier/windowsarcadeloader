//! 3M MicroTouch EX II (7720SC) serial touch controllers (`WAL_RINGEDGE_MICROTOUCH=<ports>`,
//! `COM1`, comma separated for several: Mushiking Battle's top and bottom panels on `COM2,COM3`,
//! an empty entry for a screen without one: Pleasant Goat's bottom panel alone, `,COM3`),
//! driven by the game's amptw library (`ampt_exii7720sc`, Lady Luck) or its own touch library
//! (Mushiking Battle: format 0, the same reports).
//!
//! Commands are `SOH <letters> CR`; the controller answers `SOH 0 CR` (ok), except `NM` (its
//! name, holding `Rev <version>`), `OI` and `UV` (identity strings) and `DX` (diagnostics,
//! `SOH 0 CR`: no error). The library sets the format tablet mode (`FT`) and stream mode
//! (`MS`): while touched the controller sends 5-byte reports, `C0` (`80` at the release), X
//! low 7 bits, high 7 bits, then Y, 14-bit coordinates.
//!
//! The touch: player 1's pointer (a mouse acting as a gun, or the left stick) with b8 (the
//! profile maps the mouse button to it). Y grows upwards on the controller. With a cabinet's
//! screens composed in the window (`WAL_D3D9_SCREENS`), the controllers are the screens' in
//! their order: each is touched only where the pointer is on its screen, at that point of it
//! (a screen drawn upside down, its monitor mounted so: the point turned, in its panel's frame).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use wal_payload_common::{input, log, serial};
use wal_protocol::{Axis, button};

/// Each controller's touch at its last report, and the time of that report (ms).
static TOUCHED: [AtomicBool; MAX] = [const { AtomicBool::new(false) }; MAX];
static LAST_MS: [AtomicU64; MAX] = [const { AtomicU64::new(0) }; MAX];

/// Controllers at most.
const MAX: usize = 4;

/// Reports while touched: every 10 ms (the controller streams about 100 per second).
const PERIOD_MS: u64 = 10;

pub(crate) fn init() {
    let Ok(ports) = std::env::var("WAL_RINGEDGE_MICROTOUCH") else { return };
    let streams: [serial::Idle; MAX] = [stream::<0>, stream::<1>, stream::<2>, stream::<3>];
    // an empty entry: a screen without a touch panel (Pleasant Goat's top screen, `,COM3`)
    for (port, stream) in ports.split(',').map(str::trim).zip(streams).filter(|(p, _)| !p.is_empty()) {
        serial::install_streaming(port, reply, stream);
        log!("microtouch: EX II touch controller on {port}");
    }
}

fn reply(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for cmd in data.split(|&b| b == 0x01).filter_map(|c| c.strip_suffix(b"\r")) {
        let answer: &[u8] = match cmd {
            b"NM" => b"MicroTouch EX II 7720SC Rev 01.21",
            b"OI" => b"Q10121",
            b"UV" => b"01210012",
            _ => b"0",
        };
        // not the null command, the library's keep-alive
        if cmd != b"Z" {
            log!("microtouch: {} -> {}", String::from_utf8_lossy(cmd), String::from_utf8_lossy(answer));
        }
        out.push(0x01);
        out.extend_from_slice(answer);
        out.push(b'\r');
    }
    out
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Controller `N`'s touch reports since the last poll: one per period while touched, one at the
/// release.
fn stream<const N: usize>() -> Vec<u8> {
    let p1 = input(0);
    let (mut x, mut y) = (p1.axis_u16(Axis::LeftX) as f32 / 65535.0, p1.axis_u16(Axis::LeftY) as f32 / 65535.0);
    let mut on = true;
    if let Some(screens) = wal_payload_common::rotate_d3d9::screens() {
        match wal_payload_common::rotate_d3d9::screen_at(x, y) {
            // a screen drawn upside down (its monitor mounted so): its panel too, the point in
            // the panel's own frame (the game turns it back: Mushiking Battle's bottom panel)
            Some((screen, u, v)) if screen == N => (x, y) = if screens.views[N].1 { (1.0 - u, 1.0 - v) } else { (u, v) },
            _ => on = false,
        }
    }
    // (none while the Gacchu Guts card binder is open)
    let down = on && p1.pressed(button::B8) && !crate::mushiking_binder::open();
    let was = TOUCHED[N].load(Ordering::Relaxed);
    if !down && !was {
        return Vec::new();
    }
    let now = now_ms();
    if down && was && now.saturating_sub(LAST_MS[N].load(Ordering::Relaxed)) < PERIOD_MS {
        return Vec::new();
    }
    TOUCHED[N].store(down, Ordering::Relaxed);
    LAST_MS[N].store(now, Ordering::Relaxed);
    let x = (x.clamp(0.0, 1.0) * 16383.0) as u16;
    let y = 0x3FFF - (y.clamp(0.0, 1.0) * 16383.0) as u16;
    vec![if down { 0xC0 } else { 0x80 }, (x & 0x7F) as u8, (x >> 7) as u8, (y & 0x7F) as u8, (y >> 7) as u8]
}
