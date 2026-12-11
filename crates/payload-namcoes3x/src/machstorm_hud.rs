//! Mach Storm's HUD on a flat screen. The HUD groups are built for the dome: their quads and
//! their text grids sit on a sphere around the camera, so on the flat picture
//! (`machstorm::flatten_dome`) they look bent and spread out. The named groups below are put
//! back on planes facing the camera, keeping their textures, colors and depth order:
//!
//! * group names: the HUD group lookup (0x3aac20, its object's id at +0x10) and the name to id
//!   function (0x386080, used directly by a few menu groups) give each id its name;
//! * the group draw (0x389f50) says which group the quads and grids being built belong to;
//! * quads: at the vertex buffer unlock after a quad is built (call at 0x3869b5, 4 vertices of
//!   20 bytes in esi) the quad becomes a camera facing rectangle around its center;
//! * text grids: once a text grid is built (0x386e45, the draw's frame in ebp) its points are
//!   spread evenly over the grid's projected rectangle at its mean depth.
//!
//! Some groups are also moved or scaled for the flat screen: the speed / altitude meters
//! pushed a little to the sides, the compass labels and ruler on one straight line near the
//! top, the health / weapon cluster grown and lowered, the caution card and the boot text
//! enlarged (the boot text with a dark outline). The credit counter is not drawn.
//! The camera transform is the game's camera manager (0xad7420): its view matrix at +0xc60
//! (rows 0..2 the camera axes, row 3 its position), the billboard up axis at +0xca0.

use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::log;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};

use crate::game_base;

/// The camera manager.
const CAMERA: usize = 0xad_7420;

/// What is done to a group's quads and grids.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// Speed / altitude meters and their frames: flattened, pushed to their side.
    Meter,
    /// Texts (scores, credits, messages, menus): quads and text grids flattened.
    Text,
    /// A compass heading label: on the compass's straight line.
    CompassLabel,
    /// The compass ruler (a text grid): its vertical profile straightened.
    CompassRuler,
    /// Health and weapons at the bottom: grown 30% and lowered as one group.
    Cluster,
    /// The caution card: 2.5 times larger.
    Caution,
    /// The boot text: 60% larger with an outline.
    Boot,
    /// Not drawn: the credit counter (its dome layout comes out huge and cut at the bottom
    /// right; the attract's own messages say what to insert or press).
    Hidden,
}

impl Kind {
    fn text_grid(self) -> bool {
        matches!(self, Kind::Text | Kind::CompassRuler)
    }
}

/// Message and menu groups (quads and text grids).
fn overlay(name: &str) -> bool {
    ["Menu MissionSelect", "Menu ModeSelect", "HUD MessageLayer", "HUD SystemMessage", "TutorialPopup", "TutorialTitle"]
        .iter()
        .any(|p| name.starts_with(p))
        || name == "HUD TipsButton"
}

fn kind(name: &str) -> Option<Kind> {
    Some(match name {
        "HUD SpeedMeter" | "HUD FrameLeft" | "HUD AltMeter" | "HUD FrameRight" => Kind::Meter,
        "HUD DirecMeterLine" => Kind::CompassRuler,
        _ if name.starts_with("HUD DirecMeter") => Kind::CompassLabel,
        "HUD PlayerHP" => Kind::Cluster,
        _ if name.starts_with("HUD Aircraft Weapon") => Kind::Cluster,
        "Menu Caution" => Kind::Caution,
        "Menu BootWindow" => Kind::Boot,
        "CoinOperate Credits" => Kind::Hidden,
        "CoinOperate PressStart" | "HUD TotalScore" | "Console Copyright" => Kind::Text,
        _ if name.starts_with("HUD BonusScore") || name.starts_with("HUD PopupScore") || overlay(name) => Kind::Text,
        _ => return None,
    })
}

struct Group {
    id: u32,
    name: String,
    kind: Option<Kind>,
    logged: bool,
}

/// Every named group seen, by id.
static GROUPS: Mutex<Vec<Group>> = Mutex::new(Vec::new());

fn register(id: u32, name: &str) {
    let mut groups = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
    if groups.len() < 1024 && !groups.iter().any(|g| g.id == id) {
        groups.push(Group { id, name: name.to_owned(), kind: kind(name), logged: false });
    }
}

/// The group being drawn on this thread (its index in `GROUPS` and kind), with the compass
/// label's elevation ratio and distance, and the boot text's pass.
#[derive(Clone, Copy, Default)]
struct Drawing {
    group: Option<(usize, Kind)>,
    compass_ratio: f32,
    compass_distance: f32,
    boot_pass: u32,
}

thread_local!(static DRAWING: Cell<Drawing> = const { Cell::new(Drawing { group: None, compass_ratio: 0.0, compass_distance: 0.0, boot_pass: 0 }) });

/// Lifts the compass about 17.5% of the screen height (110 degree vertical field of view).
const COMPASS_LIFT: f32 = 0.50;
/// The ruler a little above the labels.
const COMPASS_RULER_LIFT: f32 = 0.05;
/// The meters' push to the sides: about 3% of the screen width.
const METER_SPREAD: f32 = 0.15;

static SELECT: AtomicUsize = AtomicUsize::new(0);
static NAME_ID: AtomicUsize = AtomicUsize::new(0);
static DRAW: AtomicUsize = AtomicUsize::new(0);

unsafe fn c_name(name: *const u8) -> Option<String> {
    if name.is_null() {
        return None;
    }
    let s = unsafe { std::ffi::CStr::from_ptr(name.cast()) };
    Some(s.to_string_lossy().into_owned())
}

/// The HUD group lookup by name: its object's id at +0x10.
unsafe extern "thiscall" fn select(this: *mut u8, name: *const u8) -> *mut u8 {
    let original: unsafe extern "thiscall" fn(*mut u8, *const u8) -> *mut u8 = unsafe { std::mem::transmute(SELECT.load(Ordering::Relaxed)) };
    let object = unsafe { original(this, name) };
    if !object.is_null()
        && let Some(name) = unsafe { c_name(name) }
    {
        register(unsafe { *(object.add(0x10) as *const u32) }, &name);
    }
    object
}

/// The name to id function: the menu groups drawn without the lookup.
unsafe extern "thiscall" fn name_id(this: *mut u8, name: *const u8) -> u32 {
    let original: unsafe extern "thiscall" fn(*mut u8, *const u8) -> u32 = unsafe { std::mem::transmute(NAME_ID.load(Ordering::Relaxed)) };
    let id = unsafe { original(this, name) };
    if let Some(name) = unsafe { c_name(name) }
        && matches!(kind(&name), Some(Kind::Caution | Kind::Boot | Kind::Text))
    {
        register(id, &name);
    }
    id
}

/// A group's draw: the quads and grids it builds are its own.
unsafe extern "thiscall" fn draw(this: *mut u8, batch: *mut u8) {
    let original: unsafe extern "thiscall" fn(*mut u8, *mut u8) = unsafe { std::mem::transmute(DRAW.load(Ordering::Relaxed)) };
    let saved = DRAWING.get();
    let id = unsafe { *(this.add(0x10) as *const u32) };
    let mut now = Drawing::default();
    {
        let mut groups = GROUPS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((index, group)) = groups.iter_mut().enumerate().find(|(_, g)| g.id == id)
            && let Some(kind) = group.kind
        {
            now.group = Some((index, kind));
            if !group.logged {
                group.logged = true;
                log!("machstorm: HUD group '{}' flattened ({kind:?})", group.name);
            }
        }
    }
    if let Some((_, Kind::CompassLabel)) = now.group {
        let pos = unsafe { std::slice::from_raw_parts(this.add(0x80) as *const f32, 3) };
        let radial = (pos[0] * pos[0] + pos[2] * pos[2]).sqrt();
        if radial > 1.0 {
            now.compass_ratio = pos[1] / radial;
            now.compass_distance = unsafe { *(this.add(0x90) as *const f32) };
        }
    }
    match now.group {
        Some((_, Kind::Hidden)) => {}
        Some((_, Kind::Boot)) => {
            // 4 dark passes around the text (the outline), then 2 close passes of the text
            for pass in 1..=6 {
                now.boot_pass = pass;
                DRAWING.set(now);
                unsafe { original(this, batch) };
            }
        }
        _ => {
            DRAWING.set(now);
            unsafe { original(this, batch) };
        }
    }
    DRAWING.set(saved);
}

fn length(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// The view matrix (16 floats).
unsafe fn view_matrix(at: usize) -> &'static [f32; 16] {
    unsafe { &*((at + 0xc60) as *const [f32; 16]) }
}

/// A world point in camera coordinates.
fn to_view(m: &[f32; 16], p: [f32; 3]) -> [f32; 3] {
    let mut view = [0.0; 3];
    for (a, out) in view.iter_mut().enumerate() {
        for j in 0..3 {
            *out += (p[j] - m[12 + j]) * m[a * 4 + j];
        }
    }
    view
}

/// Camera coordinates back to a world point.
fn to_world(m: &[f32; 16], view: [f32; 3]) -> [f32; 3] {
    let mut p = [m[12], m[13], m[14]];
    for (j, out) in p.iter_mut().enumerate() {
        for (a, v) in view.iter().enumerate() {
            *out += v * m[a * 4 + j];
        }
    }
    p
}

/// A quad built (4 vertices of 20 bytes: position, color, texture coordinates): a camera
/// facing rectangle.
unsafe extern "C" fn quad(vertices: *mut u8) {
    let drawing = DRAWING.get();
    let Some((_, kind)) = drawing.group else { return };
    let camera = game_base() + CAMERA;
    let m = unsafe { view_matrix(camera) };
    let up_axis = unsafe { &*((camera + 0xca0) as *const [f32; 3]) };
    let vertex = |i: usize| unsafe { vertices.add(20 * i) as *mut [f32; 3] };
    let v: [[f32; 3]; 4] = std::array::from_fn(|i| unsafe { *vertex(i) });
    let mut right = [m[0], m[1], m[2]];
    let mut up = *up_axis;
    let mut center = [0.0f32; 3];
    let mut dx = [0.0f32; 3];
    let mut dy = [0.0f32; 3];
    for j in 0..3 {
        dx[j] = v[2][j] - v[0][j];
        dy[j] = v[0][j] - v[1][j];
        center[j] = v.iter().map(|p| p[j]).sum::<f32>() * 0.25;
    }
    let (r, u) = (length(right), length(up));
    let (mut w, mut h) = (length(dx) * 0.5, length(dy) * 0.5);
    if ![r, u, w, h].iter().all(|x| x.is_finite()) || r < 0.5 || u < 0.5 || w > 2000.0 || h > 2000.0 {
        return;
    }
    for j in 0..3 {
        right[j] /= r;
        up[j] /= u;
    }
    let depth_of = |c: [f32; 3]| (0..3).map(|j| (c[j] - m[12 + j]) * m[8 + j]).sum::<f32>();
    match kind {
        Kind::Caution => {
            w *= 2.5;
            h *= 2.5;
        }
        Kind::Boot if drawing.boot_pass != 0 => {
            w *= 1.6;
            h *= 1.6;
            let z = depth_of(center);
            let pass = drawing.boot_pass;
            if z.is_finite() {
                // outline passes 1..4 at the corners (~1.5 pixel at 720p), text passes 5..6 a
                // quarter of that apart
                let x = if pass <= 4 { if pass & 1 == 1 { -0.006 } else { 0.006 } } else if pass == 5 { -0.0015 } else { 0.0015 };
                let y = if pass <= 4 { if pass <= 2 { -0.006 } else { 0.006 } } else { 0.0 };
                for j in 0..3 {
                    center[j] += z.abs() * (right[j] * x + up[j] * y);
                }
            }
            if pass <= 4 {
                // black, its alpha kept
                for i in 0..4 {
                    unsafe { *(vertices.add(20 * i + 12) as *mut u32) &= 0xff00_0000 };
                }
            }
        }
        Kind::CompassLabel => {
            let (ratio, distance) = (drawing.compass_ratio, drawing.compass_distance);
            if distance > 1.0 && ratio.is_finite() && ratio.abs() < 5.0 {
                // the labels lie on a horizontal circle: on one depth and baseline instead,
                // each at its own projected horizontal position
                let mut view = to_view(m, center);
                if view[2] < -0.1 {
                    let depth = -distance / (1.0 + ratio * ratio).sqrt();
                    view = [view[0] / view[2] * depth, -depth * (ratio + COMPASS_LIFT), depth];
                    center = to_world(m, view);
                }
            }
        }
        Kind::Meter => {
            let x = (0..3).map(|j| (center[j] - m[12 + j]) * m[j]).sum::<f32>();
            let z = depth_of(center);
            if x.is_finite() && z.is_finite() {
                let shift = if x < 0.0 { -1.0 } else { 1.0 } * z.abs() * METER_SPREAD;
                for j in 0..3 {
                    center[j] += right[j] * shift;
                }
            }
        }
        Kind::Cluster => {
            // grown around a common screen anchor, then lowered: the icons and bars keep
            // their spacing
            let mut view = to_view(m, center);
            let depth = view[2].abs();
            if depth.is_finite() && depth > 0.01 {
                view[0] *= 1.30;
                view[1] = (-0.55 + (view[1] / depth + 0.55) * 1.30 - 0.16) * depth;
                center = to_world(m, view);
                w *= 1.30;
                h *= 1.30;
            }
        }
        _ => {}
    }
    for i in 0..4 {
        let sx = if i >= 2 { w } else { -w };
        let sy = if i & 1 == 1 { -h } else { h };
        let p = std::array::from_fn(|j| center[j] + right[j] * sx + up[j] * sy);
        unsafe { *vertex(i) = p };
    }
}

/// A text grid built (the draw's frame: columns - 1 at -0x10, rows - 1 at -0x28, the grid at
/// -0x38, the camera manager at -0x6c; 32-byte points: position, then 16-bit u / v at +16 /
/// +18): spread evenly over its projected rectangle.
unsafe extern "C" fn text_grid(frame: *mut u8, _descriptor: *mut u8) {
    let drawing = DRAWING.get();
    let Some((_, kind)) = drawing.group else { return };
    if !kind.text_grid() {
        return;
    }
    let read = |offset: usize| unsafe { *(frame.sub(offset) as *const usize) };
    let cols = read(0x10) as i32 + 1;
    let rows = read(0x28) as i32 + 1;
    let grid = read(0x38) as *mut u8;
    let manager = read(0x6c);
    if grid.is_null() || manager == 0 || !(2..=512).contains(&cols) || !(2..=512).contains(&rows) || cols * rows > 65536 {
        return;
    }
    let m = unsafe { view_matrix(manager) };
    let (cols, rows) = (cols as usize, rows as usize);
    let point = |i: usize| unsafe { grid.add(32 * i) };
    let pos = |i: usize| unsafe { *(point(i) as *const [f32; 3]) };
    let set = |i: usize, p: [f32; 3]| unsafe { *(point(i) as *mut [f32; 3]) = p };
    let uv = |i: usize, k: usize| unsafe { *(point(i).add(16 + 2 * k) as *const i16) } as i32;
    if kind == Kind::CompassRuler {
        // the ruler goes behind the camera: keep x / depth and the clipping, straighten its
        // vertical profile from the middle column
        let edges = [cols / 2, (rows - 1) * cols + cols / 2];
        let mut edge_y = [0.0f32; 2];
        let mut edge_v = [0i32; 2];
        for k in 0..2 {
            let view = to_view(m, pos(edges[k]));
            if !view[2].is_finite() || view[2].abs() < 0.01 {
                return;
            }
            edge_y[k] = view[1] / view[2] - COMPASS_LIFT - COMPASS_RULER_LIFT;
            edge_v[k] = uv(edges[k], 1);
        }
        if edge_v[0] == edge_v[1] || !edge_y.iter().all(|y| y.is_finite()) {
            return;
        }
        for i in 0..cols * rows {
            let mut view = to_view(m, pos(i));
            let t = (uv(i, 1) - edge_v[0]) as f32 / (edge_v[1] - edge_v[0]) as f32;
            view[1] = (edge_y[0] + (edge_y[1] - edge_y[0]) * t) * view[2];
            set(i, to_world(m, view));
        }
        return;
    }
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    let (mut zsum, mut sign) = (0.0f32, 0i32);
    let (mut u0, mut u1, mut t0, mut t1) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
    for i in 0..cols * rows {
        let view = to_view(m, pos(i));
        if !view[2].is_finite() || view[2].abs() < 0.01 {
            return;
        }
        let s = if view[2] > 0.0 { 1 } else { -1 };
        if sign != 0 && sign != s {
            return;
        }
        sign = s;
        zsum += view[2];
        for a in 0..2 {
            let q = view[a] / view[2];
            if !q.is_finite() || q.abs() > 100.0 {
                return;
            }
            lo[a] = lo[a].min(q);
            hi[a] = hi[a].max(q);
        }
        let (u, t) = (uv(i, 0), uv(i, 1));
        (u0, u1, t0, t1) = (u0.min(u), u1.max(u), t0.min(t), t1.max(t));
    }
    if u1 <= u0 || t1 <= t0 {
        return;
    }
    // the texture directions from the corners: no assumption on the pass's handedness
    let mut uv_dir = [0.0f32; 2];
    for (a, dir) in uv_dir.iter_mut().enumerate() {
        let end = if a == 1 { (rows - 1) * cols } else { cols - 1 };
        let (first, last) = (to_view(m, pos(0)), to_view(m, pos(end)));
        *dir = last[a] / last[2] - first[a] / first[2];
    }
    let depth = zsum / (cols * rows) as f32;
    for i in 0..cols * rows {
        let mut f = [(uv(i, 0) - u0) as f32 / (u1 - u0) as f32, (uv(i, 1) - t0) as f32 / (t1 - t0) as f32];
        for a in 0..2 {
            if uv_dir[a] < 0.0 {
                f[a] = 1.0 - f[a];
            }
        }
        let view = [(lo[0] + (hi[0] - lo[0]) * f[0]) * depth, (lo[1] + (hi[1] - lo[1]) * f[1]) * depth, depth];
        set(i, to_world(m, view));
    }
}

/// Executable memory holding `code`.
fn stub(code: &[u8]) -> Option<*mut u8> {
    let at = unsafe { VirtualAlloc(std::ptr::null(), 64, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as *mut u8;
    if at.is_null() {
        return None;
    }
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), at, code.len()) };
    Some(at)
}

fn rel(from_end: usize, to: usize) -> [u8; 4] {
    (to.wrapping_sub(from_end) as u32).to_le_bytes()
}

pub(crate) fn init() {
    let base = game_base();
    let detour = |rva: usize, prologue: &[u8], hook: usize, slot: &AtomicUsize, name: &str| -> bool {
        match unsafe { wal_payload_common::patches::detour(base + rva, prologue, hook) } {
            Some(original) => {
                slot.store(original, Ordering::Relaxed);
                true
            }
            None => {
                log!("machstorm: HUD: {name}: unexpected code at +{rva:#x}, HUD left as it is");
                false
            }
        }
    };
    // the two code sites, checked before anything is changed
    let vertex_site = base + 0x3869b5;
    let grid_site = base + 0x386e45;
    let expected_call = [0xe8, 0xe6, 0xdb, 0x03, 0x00];
    let expected_mov = [0xc7, 0x45, 0x0c, 0x00, 0x00, 0x00, 0x00];
    let here = |at: usize, bytes: &[u8]| unsafe { std::slice::from_raw_parts(at as *const u8, bytes.len()) } == bytes;
    if !here(vertex_site, &expected_call) || !here(grid_site, &expected_mov) {
        log!("machstorm: HUD: unexpected code at +0x3869b5 / +0x386e45, HUD left as it is");
        return;
    }
    // push ebp; mov ebp, esp; mov eax, [ebp+8] / push ebx; mov ebx, esp; sub esp, 8
    if !detour(0x3aac20, &[0x55, 0x8b, 0xec, 0x8b, 0x45, 0x08], select as *const () as usize, &SELECT, "group lookup")
        || !detour(0x386080, &[0x55, 0x8b, 0xec, 0x8b, 0x45, 0x08], name_id as *const () as usize, &NAME_ID, "group name")
        || !detour(0x389f50, &[0x53, 0x8b, 0xdc, 0x83, 0xec, 0x08], draw as *const () as usize, &DRAW, "group draw")
    {
        return;
    }
    // quads: pushfd; pushad; push esi; call quad; add esp, 4; popad; popfd; jmp <unlock>
    let unlock = base + 0x3c45a0;
    let mut code = vec![0x9c, 0x60, 0x56, 0xe8, 0, 0, 0, 0, 0x83, 0xc4, 0x04, 0x61, 0x9d, 0xe9, 0, 0, 0, 0];
    let Some(quads) = stub(&code) else { return };
    code[4..8].copy_from_slice(&rel(quads as usize + 8, quad as *const () as usize));
    code[14..18].copy_from_slice(&rel(quads as usize + 18, unlock));
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), quads, code.len()) };
    // grids: pushfd; pushad; push ebx; push ebp; call text_grid; add esp, 8; popad; popfd;
    // mov dword [ebp+0xc], 0; jmp back
    let mut code = vec![0x9c, 0x60, 0x53, 0x55, 0xe8, 0, 0, 0, 0, 0x83, 0xc4, 0x08, 0x61, 0x9d, 0xc7, 0x45, 0x0c, 0, 0, 0, 0, 0xe9, 0, 0, 0, 0];
    let Some(grids) = stub(&code) else { return };
    code[5..9].copy_from_slice(&rel(grids as usize + 9, text_grid as *const () as usize));
    code[22..26].copy_from_slice(&rel(grids as usize + 26, grid_site + 7));
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), grids, code.len()) };
    let mut call = [0xe8, 0, 0, 0, 0];
    call[1..].copy_from_slice(&rel(vertex_site + 5, quads as usize));
    let mut jump = [0xe9, 0, 0, 0, 0, 0x90, 0x90];
    jump[1..5].copy_from_slice(&rel(grid_site + 5, grids as usize));
    unsafe {
        crate::machstorm::patch(0x3869b5, &expected_call, &call, "HUD quads");
        crate::machstorm::patch(0x386e45, &expected_mov, &jump, "HUD text grids");
    }
}
