//! `WAL_ROTATE` / `WAL_BEZEL`'s common part: the angle, the bezel image and the layout of the
//! turned picture and its bezel on the screen (rotate_d3d8.rs, rotate_d3d9.rs).
//!
//! `WAL_ROTATE=90|270`: the angle the picture is turned clockwise (270: a quarter turn
//! counter-clockwise, the vertical games' sideways pictures of GigaWing Generations and
//! Raiden III / IV). `WAL_BEZEL=<image.png>` (a path from the game's directory, or absolute): an
//! image whose center is transparent (an overlay, the dumps' ReShade bezels) is blended over the
//! picture, any other is drawn behind it (its transparent parts black).
use std::ffi::c_void;
use std::sync::OnceLock;

use crate::log;

type P = *mut c_void;

/// `WAL_ROTATE`: 90 or 270 (clockwise degrees), else none (and on a portrait screen).
pub fn angle() -> Option<u32> {
    static ANGLE: OnceLock<Option<u32>> = OnceLock::new();
    *ANGLE.get_or_init(|| {
        let value = std::env::var("WAL_ROTATE").ok()?;
        let angle = match value.trim() {
            "90" => 90,
            "270" | "-90" => 270,
            "" | "0" => return None,
            other => {
                log!("rotate: WAL_ROTATE={other} ignored (90 or 270)");
                return None;
            }
        };
        // a screen turned on its side (taller than wide) shows the vertical game as it is drawn
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
        let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        if h > w {
            log!("rotate: portrait {w}x{h} screen, the picture not turned");
            return None;
        }
        Some(angle)
    })
}

/// `hwnd` as a borderless window covering the primary screen.
pub(crate) unsafe fn cover_screen(hwnd: P) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetSystemMetrics, GetWindowLongW, HWND_TOP, SM_CXSCREEN, SM_CYSCREEN, SWP_FRAMECHANGED, SWP_SHOWWINDOW,
        SetWindowLongW, SetWindowPos, WS_CAPTION, WS_POPUP, WS_THICKFRAME,
    };
    if hwnd.is_null() {
        return;
    }
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(hwnd, GWL_STYLE, ((style & !(WS_CAPTION | WS_THICKFRAME)) | WS_POPUP) as i32);
        SetWindowPos(hwnd, HWND_TOP, 0, 0, w, h, SWP_SHOWWINDOW | SWP_FRAMECHANGED);
    }
}

/// The largest centered `aw`:`ah` rectangle of a `cw`x`ch` area.
pub(crate) fn fit(cw: i32, ch: i32, aw: u32, ah: u32) -> [i32; 4] {
    let (aw, ah) = (aw.max(1) as i64, ah.max(1) as i64);
    let (w, h) = if cw as i64 * ah > ch as i64 * aw { ((ch as i64 * aw / ah) as i32, ch) } else { (cw, (cw as i64 * ah / aw) as i32) };
    let (x, y) = ((cw - w) / 2, (ch - h) / 2);
    [x, y, x + w, y + h]
}

/// `WAL_BEZEL`'s image, whether it is an overlay (its center transparent: blended over the
/// picture; any other's colors are multiplied by its alpha, transparent parts black) and an
/// overlay's opening (the transparent run through its center, across and down; left, top,
/// right, bottom in its pixels): where the picture goes.
pub(crate) struct Bezel {
    pub image: crate::images_d3d11::Image,
    pub overlay: bool,
    pub hole: Option<[u32; 4]>,
}

pub(crate) fn bezel_image() -> Option<&'static Bezel> {
    static IMAGE: OnceLock<Option<Bezel>> = OnceLock::new();
    IMAGE
        .get_or_init(|| {
            let path = std::env::var("WAL_BEZEL").ok()?;
            let path = path.trim();
            if matches!(path, "" | "0" | "black") {
                return None;
            }
            match crate::images_d3d11::read_png(std::path::Path::new(path)) {
                Ok(mut image) => {
                    let (w, h) = (image.w, image.h);
                    let alpha = |x: u32, y: u32| image.bgra[((y * w + x) * 4 + 3) as usize];
                    let overlay = w > 0 && h > 0 && alpha(w / 2, h / 2) < 24;
                    let hole = overlay.then(|| {
                        let (cx, cy) = (w / 2, h / 2);
                        let left = (0..cx).rev().find(|&x| alpha(x, cy) >= 128).map_or(0, |x| x + 1);
                        let right = (cx..w).find(|&x| alpha(x, cy) >= 128).unwrap_or(w);
                        let top = (0..cy).rev().find(|&y| alpha(cx, y) >= 128).map_or(0, |y| y + 1);
                        let bottom = (cy..h).find(|&y| alpha(cx, y) >= 128).unwrap_or(h);
                        [left, top, right, bottom]
                    });
                    if !overlay {
                        for px in image.bgra.chunks_exact_mut(4) {
                            let a = px[3] as u32;
                            for c in &mut px[..3] {
                                *c = (*c as u32 * a / 255) as u8;
                            }
                            px[3] = 255;
                        }
                    }
                    match hole {
                        Some(o) => log!("rotate: bezel {path} ({w}x{h}, over the picture, its opening {}x{} at {},{})", o[2] - o[0], o[3] - o[1], o[0], o[1]),
                        None => log!("rotate: bezel {path} ({w}x{h}, behind the picture)"),
                    }
                    Some(Bezel { image, overlay, hole })
                }
                Err(e) => {
                    log!("rotate: bezel {e}");
                    None
                }
            }
        })
        .as_ref()
}

/// The bezel's and the turned `pw`x`ph` picture's rectangles on the `cw`x`ch` screen, at any
/// resolution and without bands: the bezel scaled to the screen's height (its aspect kept; its
/// sides cut off by a narrower screen, 16:10 or 4:3, black beyond them on a wider one), its
/// opening centered across, and the picture fitted in the opening; scaled down to the screen's
/// width where the opening would be wider (a portrait screen). Without a bezel the picture is
/// fitted to the screen.
pub(crate) fn layout(cw: i32, ch: i32, pw: u32, ph: u32, with_bezel: bool) -> ([i32; 4], [i32; 4]) {
    let screen = [0, 0, cw, ch];
    let Some(bezel) = bezel_image().filter(|_| with_bezel) else { return (screen, fit(cw, ch, ph, pw)) };
    let (bw, bh) = (bezel.image.w.max(1) as f64, bezel.image.h.max(1) as f64);
    let hole = bezel.hole.unwrap_or([0, 0, bezel.image.w, bezel.image.h]).map(|v| v as f64);
    let scale = (ch as f64 / bh).min(cw as f64 / (hole[2] - hole[0]).max(1.0));
    let x = cw as f64 / 2.0 - (hole[0] + hole[2]) / 2.0 * scale;
    let y = (ch as f64 - bh * scale) / 2.0;
    let at = |v: f64, o: f64| (o + v * scale).round() as i32;
    let rect = [at(0.0, x), at(0.0, y), at(bw, x), at(bh, y)];
    let opening = if bezel.hole.is_some() { [at(hole[0], x), at(hole[1], y), at(hole[2], x), at(hole[3], y)] } else { screen };
    let r = fit(opening[2] - opening[0], opening[3] - opening[1], ph, pw);
    (rect, [opening[0] + r[0], opening[1] + r[1], opening[0] + r[2], opening[1] + r[3]])
}

/// The texture corners for the screen's corners (top left, top right, bottom left, bottom
/// right) turning the picture `angle` degrees clockwise.
pub(crate) fn turned(angle: u32) -> [[f32; 2]; 4] {
    if angle == 90 {
        // the picture's left edge on top
        [[0.0, 1.0], [0.0, 0.0], [1.0, 1.0], [1.0, 0.0]]
    } else {
        // its right edge on top
        [[1.0, 0.0], [1.0, 1.0], [0.0, 0.0], [0.0, 1.0]]
    }
}

