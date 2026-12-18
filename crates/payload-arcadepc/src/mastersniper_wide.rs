//! Master Sniper on a landscape screen: `WAL_UNITY_LANDSCAPE=1` (`topgun2_landscape.rs`: the
//! portrait setup undone, the bezel beside the menus, hidden while a stage plays).
//!
//! The game renders at the screen's size: its 3D cameras fill it (their vertical field of view
//! kept), its UI canvases (`CanvasScaler`, scale with the screen's size, 1080x1920, matched to
//! the width) are cut at the top and bottom. Here:
//!
//! - **Canvases.** `CanvasScaler.HandleScaleWithScreenSize` reads its match mode as `Expand`: the
//!   1080x1920 layout whole in the screen's height, its canvases as wide as the screen (3413
//!   units on 16:9). The menus stay the portrait column, the bezel beside them.
//! - **HUD.** Every element is anchored to its canvas's center with pixel offsets: the playing
//!   HUD's groups moved toward the screen's sides ([`LAYOUT`]: the bullets and time frames,
//!   their 3D numbers, the aim tips, the credits, the hit counter in the bottom right corner),
//!   its dark backdrops and top bar stretched to the screen's width. The game moves some of them
//!   itself (the views hidden off screen, the timer tip): a position other than the one last set
//!   is the game's new one, the offset added to it.
//! - **A frame hook.** The mod's `DesktopControls.Tick()` call at `Main.Update`'s start (the
//!   payload's nops otherwise, `mastersniper.rs`) calls `WindowsUtils.SetNoTitle()` (static, no
//!   argument, never called by the game), whose code is replaced by [`tick`]: the layout,
//!   Unity's API on its main thread.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use wal_payload_common::log;
use wal_payload_common::mono::{self, Mono, P, mono};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

/// `WAL_UNITY_LANDSCAPE=1`.
pub fn enabled() -> bool {
    crate::topgun2_landscape::enabled()
}

/// How an element changes.
#[derive(Clone, Copy)]
enum Change {
    /// Moved horizontally by `side` times the canvas's extra half width (the screen's beyond the
    /// portrait column's).
    Shift { side: f32 },
    /// The 3D text canvas's (a perspective camera's): moved on the screen as far as a 2D
    /// element by `side`, turned around the camera (seen at the same angle as in the middle, not
    /// skewed at the screen's side). Through a parent of the payload's put above it (the
    /// element's own Animator sets its transform at each frame; its parent's scale may not be
    /// uniform: a turned child would be sheared).
    Screen { side: f32 },
    /// Stretched horizontally to the canvas's width (`width`: its own width, in canvas units).
    Stretch { width: f32 },
    /// Placed by the game in the screen's pixels (as canvas units: 1 to 1 on the cabinet's 1080
    /// wide screen): in canvas units.
    Pixels,
}

const fn shift(side: f32) -> Change {
    Change::Shift { side }
}

const fn screen(side: f32) -> Change {
    Change::Screen { side }
}

/// The playing HUD's frames toward the screen's sides (a fraction of the extra width: whole in
/// the screen).
const SIDE: f32 = 0.92;

/// The elements (paths from the `GameUI` object) and their changes.
const LAYOUT: &[(&str, Change)] = &[
    // the playing HUD, one player and two
    ("Canvas_03/单人UI/主UI/黑底", Change::Stretch { width: 1100.0 }),
    ("Canvas_03/单人UI/主UI/顶部/UI-左", shift(-SIDE)),
    ("Canvas_03/单人UI/主UI/顶部/UI-右", shift(SIDE)),
    ("Canvas_03/单人UI/主UI/顶部/顶部背景/左-光效2", shift(-SIDE)),
    ("Canvas_03/单人UI/主UI/顶部/顶部背景/右-光效2", shift(SIDE)),
    ("Canvas_03/双人UI/主UI/黑底", Change::Stretch { width: 1100.0 }),
    ("Canvas_03/双人UI/主UI/顶部/UI-左", shift(-SIDE)),
    ("Canvas_03/双人UI/主UI/顶部/UI-右", shift(SIDE)),
    ("Canvas_03/双人UI/主UI/顶部/顶部背景/左-光效2", shift(-SIDE)),
    ("Canvas_03/双人UI/主UI/顶部/顶部背景/右-光效2", shift(SIDE)),
    // the numbers in the frames (the 3D text canvas)
    ("Canvas_3D_Text/单人/player/子弹数", screen(-SIDE)),
    ("Canvas_3D_Text/单人/时间", screen(SIDE)),
    ("Canvas_3D_Text/双人/player01/左子弹数", screen(-SIDE)),
    ("Canvas_3D_Text/双人/player02/右子弹数", screen(SIDE)),
    // the hit counter: the bottom right corner
    ("Canvas_3D_Text/还有多少怪", screen(1.45)),
    // the screens over a stage (continue, game over, a boss defeated, ready, a round, tips):
    // their dark backdrops over the whole screen
    ("Canvas_05/是否续关画面/挂脚本/背景", Change::Stretch { width: 1080.0 }),
    ("Canvas_05/游戏结束画面/背景", Change::Stretch { width: 1080.0 }),
    ("Canvas_05/击败BOSS画面/挂脚本/背景", Change::Stretch { width: 1080.0 }),
    ("Canvas_05/准备开始画面/挂脚本/背景", Change::Stretch { width: 1080.0 }),
    ("Canvas_05/开始前说明画面/挂脚本/背景", Change::Stretch { width: 1080.0 }),
    ("Canvas_05/接受挑战提示画面/背景", Change::Stretch { width: 1080.0 }),
    ("Canvas_05/提示UI-扫射提示/背景", Change::Stretch { width: 1080.0 }),
    ("Canvas_05/小节/背景", Change::Stretch { width: 1080.0 }),
    ("Canvas_05/小节/小节/挂脚本/背景-面", Change::Stretch { width: 1080.0 }),
    // the scopes (at the gun's pixel)
    ("Canvas_02/p1_sight", Change::Pixels),
    ("Canvas_02/p2_sight", Change::Pixels),
    // the "aim at the screen" tips, the credits
    ("Canvas_05/tiper_01", shift(-1.0)),
    ("Canvas_05/tiper_02", shift(1.0)),
    ("Canvas_05/credits", shift(-1.0)),
    ("Canvas_05/credits_2p", shift(1.0)),
];

/// The Unity methods the frame hook calls.
struct Api {
    find_object: P,
    ui_type: P,
    get_transform: P,
    find: P,
    get_position: P,
    set_position: P,
    get_scale: P,
    set_scale: P,
    get_world: P,
    set_world: P,
    get_component: P,
    canvas_type: P,
    world_camera: P,
    to_screen: P,
    to_world: P,
    get_local_rotation: P,
    set_local_rotation: P,
    get_rotation: P,
    set_rotation: P,
    game_object: P,
    add_component: P,
    rect_type: P,
    go_transform: P,
    get_parent: P,
    set_parent: P,
    get_sibling: P,
    set_sibling: P,
    current_view: usize,
}

// Mono's method and object pointers: the same in every thread
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

/// An element found: its transform (pinned; a turned one's parent of the payload's), the value
/// last set and the game's own (its local position or scale).
struct Element {
    transform: usize,
    /// A turned one's own transform (pinned).
    element: usize,
    change: Change,
    set: f32,
    set_y: f32,
    base: [f32; 3],
}

#[derive(Default)]
struct State {
    /// The `MSGameUI` component (pinned), once found.
    ui: usize,
    /// The 3D text canvas's camera and its transform (pinned).
    camera: usize,
    camera_transform: usize,
    elements: Vec<Element>,
}

static API: std::sync::OnceLock<Api> = std::sync::OnceLock::new();
static STATE: Mutex<State> = Mutex::new(State { ui: 0, camera: 0, camera_transform: 0, elements: Vec::new() });
static FRAMES: AtomicUsize = AtomicUsize::new(0);
static IN_LEVEL: AtomicBool = AtomicBool::new(false);

/// Whether a stage plays (its HUD shown): the bezel hidden.
pub fn in_level() -> bool {
    IN_LEVEL.load(Ordering::Relaxed)
}

/// The canvas's extra half width (the screen's beyond the 1080 wide portrait column) and its
/// width, in canvas units (1920 high).
fn canvas() -> (f32, f32) {
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN) as f32, GetSystemMetrics(SM_CYSCREEN) as f32) };
    let width = if h > 0.0 { (w / h * 1920.0).max(1080.0) } else { 1080.0 };
    ((width - 1080.0) / 2.0, width)
}

/// A boxed `Vector3`'s x.
fn x_of(boxed: Option<P>) -> Option<f32> {
    boxed.filter(|b| !b.is_null()).map(|b| unsafe { mono::read::<f32>(b as *const u8, mono::BOXED) })
}

fn vector(m: &Mono, transform: P, get: P) -> Option<[f32; 3]> {
    let b = m.invoke(get, transform, &mut []).filter(|b| !b.is_null())?;
    Some(std::array::from_fn(|i| unsafe { mono::read::<f32>(b as *const u8, mono::BOXED + 4 * i) }))
}

/// Each element's change, again when the game has set its own value.
fn apply(m: &Mono, api: &Api, (camera, camera_transform): (P, P), e: &mut Element) {
    let transform = e.transform as P;
    let (extra, width) = canvas();
    let (get, set) = match e.change {
        Change::Shift { .. } | Change::Screen { .. } | Change::Pixels => (api.get_position, api.set_position),
        Change::Stretch { .. } => (api.get_scale, api.set_scale),
    };
    let Some(mut v) = vector(m, transform, get) else { return };
    if v[0] != e.set || v[1] != e.set_y {
        e.base = v;
    }
    match e.change {
        Change::Shift { side } => v[0] = e.base[0] + side * extra,
        Change::Stretch { width: own } => v[0] = e.base[0] * (width / own).max(1.0),
        Change::Pixels => {
            let h = unsafe { GetSystemMetrics(SM_CYSCREEN) } as f32;
            if h > 0.0 {
                v[0] = e.base[0] * 1920.0 / h;
                v[1] = e.base[1] * 1920.0 / h;
            }
        }
        Change::Screen { side } => {
            if camera.is_null() || camera_transform.is_null() || e.element == 0 {
                return;
            }
            // the parent of the payload's back in its parent's place
            let (mut zero, mut identity, mut one) = ([0.0f32; 3], [0.0f32, 0.0, 0.0, 1.0], [1.0f32; 3]);
            m.invoke(api.set_position, transform, &mut [zero.as_mut_ptr().cast()]);
            m.invoke(api.set_local_rotation, transform, &mut [identity.as_mut_ptr().cast()]);
            m.invoke(api.set_scale, transform, &mut [one.as_mut_ptr().cast()]);
            let (Some(mut world), Some(eye), Some(view), Some(local)) = (
                vector(m, e.element as P, api.get_world),
                vector(m, camera_transform, api.get_world),
                m.invoke(api.get_rotation, camera_transform, &mut []).and_then(boxed4),
                vector(m, e.element as P, api.get_position),
            ) else {
                return;
            };
            // the element on the screen, moved, back in the world at the same depth
            let Some(mut point) = m.invoke(api.to_screen, camera, &mut [world.as_mut_ptr().cast()]).and_then(boxed3) else { return };
            let h = unsafe { GetSystemMetrics(SM_CYSCREEN) } as f32;
            point[0] += side * extra * h / 1920.0;
            let Some(target) = m.invoke(api.to_world, camera, &mut [point.as_mut_ptr().cast()]).and_then(boxed3) else { return };
            // farther from the view's axis, a flat picture is drawn larger (1 / cos² across,
            // 1 / cos up): made smaller by the cosines' ratio^1.5, around the element's place
            let ahead = rotate(view, [0.0, 0.0, 1.0]);
            let (before, after) = (dot(normalized(sub(world, eye)), ahead), dot(normalized(sub(target, eye)), ahead));
            let size = (after / before).clamp(0.3, 1.0).powf(1.5);
            let (mut scale, mut offset) = ([size; 3], local.map(|v| (1.0 - size) * v));
            m.invoke(api.set_scale, transform, &mut [scale.as_mut_ptr().cast()]);
            m.invoke(api.set_position, transform, &mut [offset.as_mut_ptr().cast()]);
            let (Some(origin), Some(rotation)) = (vector(m, transform, api.get_world), m.invoke(api.get_rotation, transform, &mut []).and_then(boxed4)) else { return };
            // the parent turned around the camera: from the element's direction to the target's
            let turn = from_to(sub(world, eye), sub(target, eye));
            let (mut place, mut turned) = (add(eye, rotate(turn, sub(origin, eye))), mul(turn, rotation));
            m.invoke(api.set_rotation, transform, &mut [turned.as_mut_ptr().cast()]);
            m.invoke(api.set_world, transform, &mut [place.as_mut_ptr().cast()]);
            return;
        }
    }
    if v[0] != e.set || v[1] != e.set_y {
        (e.set, e.set_y) = (v[0], v[1]);
        m.invoke(set, transform, &mut [v.as_mut_ptr().cast()]);
    }
}

/// A boxed `Vector3`.
fn boxed3(b: P) -> Option<[f32; 3]> {
    (!b.is_null()).then(|| std::array::from_fn(|i| unsafe { mono::read::<f32>(b as *const u8, mono::BOXED + 4 * i) }))
}

/// A boxed `Quaternion` (x, y, z, w).
fn boxed4(b: P) -> Option<[f32; 4]> {
    (!b.is_null()).then(|| std::array::from_fn(|i| unsafe { mono::read::<f32>(b as *const u8, mono::BOXED + 4 * i) }))
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalized(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt();
    if l > 0.0 { [a[0] / l, a[1] / l, a[2] / l] } else { a }
}

/// The shortest rotation from direction `a` to `b` (x, y, z, w).
fn from_to(a: [f32; 3], b: [f32; 3]) -> [f32; 4] {
    let (a, b) = (normalized(a), normalized(b));
    let c = cross(a, b);
    let q = [c[0], c[1], c[2], 1.0 + dot(a, b)];
    let l = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    if l > 1e-6 { q.map(|v| v / l) } else { [0.0, 0.0, 0.0, 1.0] }
}

/// `a * b` (b's rotation, then a's).
fn mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

/// `v` rotated by `q`.
fn rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let u = [q[0], q[1], q[2]];
    let t = cross(u, v).map(|c| 2.0 * c);
    add(add(v, t.map(|c| q[3] * c)), cross(u, t))
}

/// The elements, from the `GameUI` object.
fn find_elements(m: &Mono, api: &Api, ui: P) -> Vec<Element> {
    let Some(root) = m.invoke(api.get_transform, ui, &mut []).filter(|t| !t.is_null()) else { return Vec::new() };
    let mut found = Vec::new();
    for (path, change) in LAYOUT {
        let t = m.invoke(api.find, root, &mut [m.string(path)]).filter(|t| !t.is_null());
        match t {
            Some(t) => {
                let get = if matches!(change, Change::Stretch { .. }) { api.get_scale } else { api.get_position };
                let base = vector(m, t, get).unwrap_or_default();
                let (transform, element) = if matches!(change, Change::Screen { .. }) {
                    let Some(parent) = wrap(m, api, t) else {
                        log!("mastersniper: landscape: {path}: no parent made: left");
                        continue;
                    };
                    (m.pin(parent) as usize, m.pin(t) as usize)
                } else {
                    (m.pin(t) as usize, 0)
                };
                found.push(Element { transform, element, change: *change, set: f32::NAN, set_y: base[1], base });
            }
            None => log!("mastersniper: landscape: {path} not found"),
        }
    }
    log!("mastersniper: landscape: {} of {} HUD elements found", found.len(), LAYOUT.len());
    found
}

/// A new `RectTransform` put between `t` and its parent (in `t`'s place among its siblings),
/// in its parent's place.
fn wrap(m: &Mono, api: &Api, t: P) -> Option<P> {
    let parent = m.invoke(api.get_parent, t, &mut []).filter(|p| !p.is_null())?;
    let index = m.invoke(api.get_sibling, t, &mut []).filter(|i| !i.is_null()).map(|i| unsafe { mono::read::<i32>(i as *const u8, mono::BOXED) })?;
    let object = m.new_object(api.game_object);
    if object.is_null() {
        return None;
    }
    m.invoke(api.add_component, object, &mut [api.rect_type])?;
    let wrapper = m.invoke(api.go_transform, object, &mut []).filter(|w| !w.is_null())?;
    let mut keep = 0u8;
    m.invoke(api.set_parent, wrapper, &mut [parent, (&raw mut keep).cast()])?;
    let mut index = index;
    m.invoke(api.set_sibling, wrapper, &mut [(&raw mut index).cast()])?;
    m.invoke(api.set_parent, t, &mut [wrapper, (&raw mut keep).cast()])?;
    Some(wrapper)
}

/// The 3D text canvas's camera (`Canvas.worldCamera`), null if none.
fn text_camera(m: &Mono, api: &Api, ui: P) -> P {
    let camera = m
        .invoke(api.get_transform, ui, &mut [])
        .filter(|t| !t.is_null())
        .and_then(|root| m.invoke(api.find, root, &mut [m.string("Canvas_3D_Text")]))
        .filter(|t| !t.is_null())
        .and_then(|t| m.invoke(api.get_component, t, &mut [api.canvas_type]))
        .filter(|c| !c.is_null())
        .and_then(|canvas| m.invoke(api.world_camera, canvas, &mut []))
        .filter(|c| !c.is_null());
    match camera {
        Some(c) => m.pin(c),
        None => {
            log!("mastersniper: landscape: the 3D text canvas's camera not found: its numbers in the middle");
            std::ptr::null_mut()
        }
    }
}

/// `WindowsUtils.SetNoTitle()`'s new code: at each `Main.Update`, on Unity's main thread.
extern "C" fn tick() {
    let (Some(m), Some(api)) = (mono(), API.get()) else { return };
    let Ok(mut state) = STATE.try_lock() else { return };
    let frame = FRAMES.fetch_add(1, Ordering::Relaxed);
    if state.ui == 0 {
        if frame % 30 != 0 {
            return;
        }
        let Some(ui) = m.invoke(api.find_object, std::ptr::null_mut(), &mut [api.ui_type]).filter(|u| !u.is_null()) else { return };
        state.ui = m.pin(ui) as usize;
        state.elements = find_elements(m, api, ui);
        state.camera = text_camera(m, api, ui) as usize;
        if state.camera != 0 {
            state.camera_transform = m.invoke(api.get_transform, state.camera as P, &mut []).filter(|t| !t.is_null()).map_or(0, |t| m.pin(t) as usize);
        }
    }
    let camera = (state.camera as P, state.camera_transform as P);
    for e in state.elements.iter_mut() {
        apply(m, api, camera, e);
    }
    if frame % 300 == 0 && std::env::var("WAL_LOADER_DEBUG").is_ok() {
        for (e, (path, _)) in state.elements.iter().zip(LAYOUT) {
            let p = vector(m, e.transform as P, api.get_position);
            let sc = vector(m, e.transform as P, api.get_scale);
            log!("mastersniper: landscape: {path}: base {:?} set {} now {p:?} scale {sc:?}", e.base, e.set);
        }
    }
    // a stage: the current playing view in place (the game moves hidden views off screen)
    let view = unsafe { mono::read::<usize>(state.ui as *const u8, api.current_view) };
    let shown = view != 0
        && m.invoke(api.get_transform, view as P, &mut [])
            .filter(|t| !t.is_null())
            .and_then(|t| x_of(m.invoke(api.get_position, t, &mut [])))
            .is_some_and(|x| x.abs() < 1.0);
    if IN_LEVEL.swap(shown, Ordering::Relaxed) != shown {
        log!("mastersniper: landscape: {}", if shown { "stage HUD shown: no bezel" } else { "menus: the bezel" });
    }
}

/// The method token of `method` (`mono_method_get_token`).
fn token(method: P) -> Option<u32> {
    let module = unsafe { GetModuleHandleW(windows_sys::w!("mono-2.0-bdwgc.dll")) };
    let f = unsafe { GetProcAddress(module, c"mono_method_get_token".as_ptr().cast()) }?;
    let f: unsafe extern "C" fn(P) -> u32 = unsafe { std::mem::transmute(f) };
    (!method.is_null()).then(|| unsafe { f(method) })
}

/// From the payload's Mono thread, after the mod's calls are nopped and before `Main.Update`
/// is compiled: the frame hook, the Unity methods it calls.
pub fn setup(m: &Mono, image: P) {
    let core = m.image("UnityEngine.CoreModule");
    let class = |ns: &str, name: &str| m.class(core, ns, name);
    let transform = class("UnityEngine", "Transform");
    let ui_class = m.class(image, "", "MSGameUI");
    let api = Api {
        find_object: m.method(class("UnityEngine", "Object"), "FindObjectOfType", 1),
        ui_type: m.pin(m.type_object(ui_class)),
        get_transform: m.method(class("UnityEngine", "Component"), "get_transform", 0),
        find: m.method(transform, "Find", 1),
        get_position: m.method(transform, "get_localPosition", 0),
        set_position: m.method(transform, "set_localPosition", 1),
        get_scale: m.method(transform, "get_localScale", 0),
        set_scale: m.method(transform, "set_localScale", 1),
        get_world: m.method(transform, "get_position", 0),
        set_world: m.method(transform, "set_position", 1),
        get_component: m.method(class("UnityEngine", "Component"), "GetComponent", 1),
        canvas_type: m.pin(m.type_object(m.class(m.image("UnityEngine.UIModule"), "UnityEngine", "Canvas"))),
        world_camera: m.method(m.class(m.image("UnityEngine.UIModule"), "UnityEngine", "Canvas"), "get_worldCamera", 0),
        to_screen: m.method(class("UnityEngine", "Camera"), "WorldToScreenPoint", 1),
        to_world: m.method(class("UnityEngine", "Camera"), "ScreenToWorldPoint", 1),
        get_local_rotation: m.method(transform, "get_localRotation", 0),
        set_local_rotation: m.method(transform, "set_localRotation", 1),
        get_rotation: m.method(transform, "get_rotation", 0),
        set_rotation: m.method(transform, "set_rotation", 1),
        game_object: class("UnityEngine", "GameObject"),
        add_component: m.method(class("UnityEngine", "GameObject"), "AddComponent", 1),
        rect_type: m.pin(m.type_object(class("UnityEngine", "RectTransform"))),
        go_transform: m.method(class("UnityEngine", "GameObject"), "get_transform", 0),
        get_parent: m.method(transform, "get_parent", 0),
        set_parent: m.method(transform, "SetParent", 2),
        get_sibling: m.method(transform, "GetSiblingIndex", 0),
        set_sibling: m.method(transform, "SetSiblingIndex", 1),
        current_view: m.offset(m.field(ui_class, "currentGameUIView")),
    };
    let methods = [
        api.find_object,
        api.ui_type,
        api.get_transform,
        api.find,
        api.get_position,
        api.set_position,
        api.get_scale,
        api.set_scale,
        api.get_world,
        api.set_world,
        api.get_component,
        api.canvas_type,
        api.world_camera,
        api.to_screen,
        api.to_world,
        api.get_local_rotation,
        api.set_local_rotation,
        api.get_rotation,
        api.set_rotation,
        api.game_object,
        api.add_component,
        api.rect_type,
        api.go_transform,
        api.get_parent,
        api.set_parent,
        api.get_sibling,
        api.set_sibling,
    ];
    if methods.iter().any(|p| p.is_null()) || ui_class.is_null() {
        return log!("mastersniper: landscape: Unity's methods not found: the HUD in the middle");
    }
    let _ = API.set(api);
    // the frame hook: Main.Update's first call (nopped) to SetNoTitle
    let no_title = m.method(m.class(image, "GameBase.Utils", "WindowsUtils"), "SetNoTitle", 0);
    let update = m.il_code(m.method(m.class(image, "", "Main`3"), "Update", 0));
    let (Some(token), Some(il)) = (token(no_title), update) else {
        return log!("mastersniper: landscape: Main.Update or WindowsUtils.SetNoTitle not found: the HUD in the middle");
    };
    if il.len() < 5 || il[..5] != [0; 5] {
        return log!("mastersniper: landscape: Main.Update's start {:02x?} not the nopped call: the HUD in the middle", &il[..il.len().min(5)]);
    }
    m.no_inlining(no_title);
    if !m.replace(no_title, tick as *const () as usize) {
        return log!("mastersniper: landscape: SetNoTitle not replaced: the HUD in the middle");
    }
    il[0] = 0x28;
    il[1..5].copy_from_slice(&token.to_le_bytes());
    log!("mastersniper: landscape: HUD spread from Main.Update (WindowsUtils.SetNoTitle {token:#010x})");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_around_the_camera() {
        // a quarter turn from +z to +x: a point ahead goes to the right, distance kept
        let q = from_to([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let p = rotate(q, [0.0, 0.0, 2.0]);
        assert!((p[0] - 2.0).abs() < 1e-5 && p[1].abs() < 1e-5 && p[2].abs() < 1e-5);
        // the identity turn
        assert_eq!(from_to([0.0, 1.0, 0.0], [0.0, 2.0, 0.0]), [0.0, 0.0, 0.0, 1.0]);
        // two quarter turns about y: a half turn
        let h = mul(q, q);
        let p = rotate(h, [0.0, 0.0, 1.0]);
        assert!((p[2] + 1.0).abs() < 1e-5);
    }

    #[test]
    fn canvas_width() {
        // the layout's 1080 units: at least the column
        let (extra, width) = canvas();
        assert!(extra >= 0.0 && width >= 1080.0);
    }
}
