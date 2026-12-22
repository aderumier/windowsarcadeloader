//! Mario Party Fushigi no Challenge World's roulette balls, drawn over the center's picture.
//!
//! The cabinet's roulette is a physical wheel under the center screen: the game draws only the
//! turning ring of pockets, the real ball rolls over it. The emulated board ([`crate::mprio`])
//! launches the balls and picks their pockets; here they are drawn: each ball rolls on the
//! ring's track against the ring, slows down and drops into its pocket's tile at the moment the
//! board reports it, then turns with the ring until the next ball is launched or the round ends
//! (`KR:9,0`): one ball on the picture at a time.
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
/// The ring's center, the tiles' and the track's radii, the ball's size (pixels of the center's
/// 1024x768 picture).
const CENTER: (f32, f32) = (512.0, 382.0);
const TILE_RADIUS: f32 = 202.0;
const TRACK_RADIUS: f32 = 243.0;
const BALL: f32 = 24.0;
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
    images_d3d11::init(vec![ball_image()], quads);
    log!("mprball: roulette balls drawn");
}

/// A shiny steel ball, lit from the top left.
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
            bgra[i..i + 4].copy_from_slice(&[(v + 8.0).min(255.0) as u8, v as u8, (v - 4.0).max(0.0) as u8, (alpha * 255.0) as u8]);
        }
    }
    Image { w: N as u32, h: N as u32, bgra }
}

fn quads() -> Vec<Quad> {
    let (rolling, fallen) = crate::mprio::ball_state();
    if rolling.is_none() && fallen.is_empty() {
        return Vec::new();
    }
    let Some(ring) = ring_angle() else { return Vec::new() };
    let mut quads = Vec::new();
    let mut place = |angle: f32, radius: f32| {
        let a = angle * PI / 180.0;
        let (x, y) = (CENTER.0 + radius * a.cos(), CENTER.1 - radius * a.sin());
        quads.push(Quad { image: 0, rect: [(x - BALL / 2.0) / SIZE.0, (y - BALL / 2.0) / SIZE.1, BALL / SIZE.0, BALL / SIZE.1] });
    };
    // the fallen balls in their tiles (a second one in a pocket beside the first)
    for (i, &p) in fallen.iter().enumerate() {
        let before = fallen[..i].iter().filter(|&&q| q == p).count();
        let radius = TILE_RADIUS + [0.0, -12.0, 12.0, -20.0, 20.0][before.min(4)];
        place(ring + POCKET0 + 20.0 * p as f32, radius);
    }
    // the rolling ball: against the ring, slowing down to the ring's pace as it reaches its
    // pocket, dropping from the track into the tile over the last quarter
    if let Some((due, p)) = rolling {
        let left = due.saturating_duration_since(Instant::now()).as_secs_f32();
        let u = 1.0 - (left / crate::mprio::ROLL.as_secs_f32()).clamp(0.0, 1.0);
        let behind = ROLLED * (1.0 - u) * (1.0 - u);
        let drop = ((u - 0.75) / 0.25).clamp(0.0, 1.0);
        let drop = drop * drop * (3.0 - 2.0 * drop);
        place(ring + POCKET0 + 20.0 * p as f32 + behind, TRACK_RADIUS + (TILE_RADIUS - TRACK_RADIUS) * drop);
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
            log!("mprball: roulette pocket 0 {}", found.map_or("not found".into(), |o| format!("at {o:#x}")));
            POCKET0_OBJECT.store(found.unwrap_or(0), Ordering::Relaxed);
            if found.is_none() {
                std::thread::sleep(std::time::Duration::from_secs(2));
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
