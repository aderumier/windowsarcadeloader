//! Mario Party Fushigi no Challenge World's roulette balls, drawn over the center's picture.
//!
//! The cabinet's roulette is a physical wheel under the center screen: the game draws only the
//! turning ring of character tiles; the wheel has a hole inside each tile and the real ball
//! rolls over the holes. The emulated board ([`crate::mprio`]) launches the balls and picks
//! their pockets; here the holes and the balls are drawn: the holes turn with the ring, each
//! ball comes in from the outer edge and spirals down over the tiles against the ring, slows
//! down and drops into its pocket's hole at the
//! moment the board reports it, then turns with the ring until the next ball is launched or the
//! round ends (`KR:9,0`): one ball on the picture at a time.
//!
//! The ring: the 18 `uMprRoulettePocket` objects (vtable 0xac30d0, the pocket's number in the
//! z of their world matrix: -1500 - n) turn about z; pocket n's tile is on the screen at the
//! angle of pocket 0's matrix - 92 + 20 n degrees (counterclockwise from the right).

use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use wal_payload_common::images_d3d11::{self, Image, Quad};
use wal_payload_common::log;

/// Pocket 0's vtable, relative to the center executable's base.
const POCKET_VTABLE: usize = 0x6c30d0;
/// The ring's center, the holes' (inside the tiles, 165..225) and the rolling ball's radii, the
/// hole's and the ball's sizes (pixels of the center's 1024x768 picture).
const CENTER: (f32, f32) = (512.0, 382.0);
const HOLE_RADIUS: f32 = 146.0;
/// Where the ball comes in: the outer edge, beyond the tiles.
const TRACK_RADIUS: f32 = 262.0;
const HOLE: f32 = 36.0;
const BALL: f32 = 26.0;
/// The ball in its hole: sunk, seen smaller.
const SUNK: f32 = 0.8;
/// Pocket 0's tile on the screen, relative to its matrix's angle (degrees).
const POCKET0: f32 = -92.0;
/// How far the ball rolls against the ring before it falls (degrees, relative to the ring).
const ROLLED: f32 = 1080.0;
const SIZE: (f32, f32) = (1024.0, 768.0);

/// Pocket 0's object, once found.
static POCKET0_OBJECT: AtomicUsize = AtomicUsize::new(0);
static SCANNING: AtomicBool = AtomicBool::new(false);

pub(crate) fn init() {
    if std::env::var("WAL_TYPEX_MPR_CENTER_IO").is_err() {
        return;
    }
    images_d3d11::init(vec![ball_image(), hole_image()], quads);
    log!("mprball: roulette balls drawn");
}

/// A shiny yellow ball (the cabinet's), lit from the top left.
fn ball_image() -> Image {
    const N: usize = 32;
    let mut bgra = vec![0u8; N * N * 4];
    let light = {
        let (x, y, z) = (-0.45f32, -0.55f32, 0.7f32);
        let l = (x * x + y * y + z * z).sqrt();
        (x / l, y / l, z / l)
    };
    for y in 0..N {
        for x in 0..N {
            let nx = (x as f32 + 0.5) / N as f32 * 2.0 - 1.0;
            let ny = (y as f32 + 0.5) / N as f32 * 2.0 - 1.0;
            let d = (nx * nx + ny * ny).sqrt();
            // antialiased edge
            let alpha = ((1.0 - d) * N as f32 / 2.0).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let nz = (1.0 - (nx * nx + ny * ny).min(1.0)).sqrt();
            let lambert = (nx * light.0 + ny * light.1 + nz * light.2).max(0.0);
            // reflection of the view (0, 0, 1) against the light: the highlight
            let r = 2.0 * nz * (nx * light.0 + ny * light.1 + nz * light.2) - light.2;
            let spec = r.max(0.0).powi(24);
            let v = (60.0 + 150.0 * lambert + 255.0 * spec).min(255.0);
            let i = (y * N + x) * 4;
            // yellow, the highlight white
            let (r, g, b) = (v + 40.0, v * 0.82 + 20.0, v * 0.2 + 200.0 * spec);
            bgra[i..i + 4].copy_from_slice(&[b.min(255.0) as u8, g.min(255.0) as u8, r.min(255.0) as u8, (alpha * 255.0) as u8]);
        }
    }
    Image { w: N as u32, h: N as u32, bgra }
}

/// A hole of the wheel: dark inside, its lit rim.
fn hole_image() -> Image {
    const N: usize = 48;
    let mut bgra = vec![0u8; N * N * 4];
    for y in 0..N {
        for x in 0..N {
            let nx = (x as f32 + 0.5) / N as f32 * 2.0 - 1.0;
            let ny = (y as f32 + 0.5) / N as f32 * 2.0 - 1.0;
            let d = (nx * nx + ny * ny).sqrt();
            let alpha = ((1.0 - d) * N as f32 / 2.0).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            // the rim, lit on the far (bottom) side as the light falls into the hole
            let rim = ((d - 0.82) / 0.18).clamp(0.0, 1.0);
            let lit = 0.5 + 0.5 * ny;
            let inside = 6.0 + 30.0 * d * d;
            let v = inside + rim * (40.0 + 80.0 * lit);
            let i = (y * N + x) * 4;
            bgra[i..i + 4].copy_from_slice(&[(v * 0.8) as u8, v.min(255.0) as u8, (v * 0.85) as u8, (alpha * 255.0) as u8]);
        }
    }
    Image { w: N as u32, h: N as u32, bgra }
}

fn quads() -> Vec<Quad> {
    let Some(ring) = ring_angle() else { return Vec::new() };
    let mut quads = Vec::new();
    let mut place = |image: usize, angle: f32, radius: f32, size: f32| {
        let a = angle * PI / 180.0;
        let (x, y) = (CENTER.0 + radius * a.cos(), CENTER.1 - radius * a.sin());
        quads.push(Quad { image, rect: [(x - size / 2.0) / SIZE.0, (y - size / 2.0) / SIZE.1, size / SIZE.0, size / SIZE.1] });
    };
    // the holes, one inside each tile
    for p in 0..18 {
        place(1, ring + POCKET0 + 20.0 * p as f32, HOLE_RADIUS, HOLE);
    }
    let (rolling, fallen) = crate::mprio::ball_state();
    // the fallen ball in its hole
    if let Some(&p) = fallen.last() {
        place(0, ring + POCKET0 + 20.0 * p as f32, HOLE_RADIUS, BALL * SUNK);
    }
    // the rolling ball: from the outer edge down to the holes against the ring, circling
    // inward as it slows down to the ring's pace, its pocket's hole reached at the end; it
    // sinks into the hole over the last tenth
    if let Some((due, p)) = rolling {
        let left = due.saturating_duration_since(Instant::now()).as_secs_f32();
        let u = 1.0 - (left / crate::mprio::ROLL.as_secs_f32()).clamp(0.0, 1.0);
        let behind = ROLLED * (1.0 - u) * (1.0 - u);
        // down the slope: on the edge while fast, dropping inward as it slows down
        let down = u * u;
        let radius = TRACK_RADIUS + (HOLE_RADIUS - TRACK_RADIUS) * down;
        let sink = ((u - 0.9) / 0.1).clamp(0.0, 1.0);
        place(0, ring + POCKET0 + 20.0 * p as f32 + behind, radius, BALL * (1.0 + (SUNK - 1.0) * sink));
    }
    quads
}

/// The ring's angle (pocket 0's matrix, degrees), its object looked for when not known.
fn ring_angle() -> Option<f32> {
    let object = POCKET0_OBJECT.load(Ordering::Relaxed);
    if object != 0 && is_pocket0(object) {
        let m = unsafe { std::slice::from_raw_parts(object as *const f32, 0x80 / 4) };
        return Some(m[0x74 / 4].atan2(m[0x70 / 4]) * 180.0 / PI);
    }
    if !SCANNING.swap(true, Ordering::AcqRel) {
        std::thread::spawn(|| {
            let found = find_pocket0();
            // the miss once (the roulette appears after the intro, looked for every 5 s)
            static MISSED: AtomicBool = AtomicBool::new(false);
            match found {
                Some(o) => log!("mprball: roulette pocket 0 at {o:#x}"),
                None if !MISSED.swap(true, Ordering::Relaxed) => log!("mprball: roulette pocket 0 not found yet"),
                None => {}
            }
            POCKET0_OBJECT.store(found.unwrap_or(0), Ordering::Relaxed);
            if found.is_none() {
                std::thread::sleep(std::time::Duration::from_secs(5));
            }
            SCANNING.store(false, Ordering::Release);
        });
    }
    None
}

fn base() -> usize {
    unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) as usize }
}

/// Pocket 0's object: its vtable, z -1500 in its world matrix.
fn is_pocket0(object: usize) -> bool {
    wal_payload_common::crash::readable(object, 0x100)
        && unsafe { *(object as *const u32) } as usize == base() + POCKET_VTABLE
        && unsafe { *((object + 0xa8) as *const f32) } == -1500.0
}

/// Looks for pocket 0's object in the process's private read-write memory (16-byte aligned).
fn find_pocket0() -> Option<usize> {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualQuery};
    let vtable = (base() + POCKET_VTABLE) as u32;
    let mut at = 0x10000usize;
    while at < 0x7fff_0000 {
        let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { VirtualQuery(at as _, &mut m, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
            break;
        }
        let (start, size) = (m.BaseAddress as usize, m.RegionSize);
        if m.State == MEM_COMMIT && m.Type == MEM_PRIVATE && m.Protect == PAGE_READWRITE && size >= 0x100 {
            let mut o = start;
            while o + 0x100 <= start + size {
                if unsafe { *(o as *const u32) } == vtable && is_pocket0(o) {
                    return Some(o);
                }
                o += 16;
            }
        }
        at = start + size.max(0x1000);
    }
    None
}
