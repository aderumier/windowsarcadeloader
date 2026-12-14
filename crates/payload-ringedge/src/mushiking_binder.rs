//! Mushiking Battle - Gacchu Guts' card binder, drawn over the whole window, the cabinet's
//! screens and art (`rotate_d3d9::set_composed_overlay`; without them over the picture:
//! `screenshot::set_overlay`) in the look of the other games' binders (`card_ui`: Dino King's,
//! Injustice's, Gundam Card Builder's), in place of the cabinet's barcode cards.
//!
//! `card` opens it: the game's cards (`mushiking::cards`) in tabs (all, then each family), the
//! card under the frame large at the side. The stick (d-pad, arrows) moves the frame, b8 (the
//! touch: a click, the pad's A) or start scans it (the binder closes; the game reads its
//! barcode where it asks for a card), b1 / b2 the previous / next tab, `card` again or b3
//! closes it. The pointer frames the card under it, a touch on a card scans that one, on a tab
//! opens it. While it is open the game gets neither touches nor player 1's start. The last
//! card scanned is kept in `WindowsLoader\mushiking-card.txt` (its id).
//!
//! The pictures (scans, else faces drawn from the game's data) are made by a thread of their
//! own at start: a card not made yet shows its name in its family's frame. The touch pointer's
//! crosshair (`WAL_CROSSHAIR`, chained: one overlay a payload) is drawn after the binder.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wal_payload_common::card_ui::{Canvas, Picture, look, scaled};
use wal_payload_common::d3d9_quads::{Image, draw_on, draw_over, lost, quad, release, state_block, texture};
use wal_payload_common::{log, rotate_d3d9, screenshot};
use wal_protocol::{Axis, StickState, button};

use crate::mushiking::{CARD_H, CARD_W, Card, FAMILIES};

type P = *mut c_void;

const CARD_ASPECT: f32 = CARD_H as f32 / CARD_W as f32;
const SELECTION: &str = "WindowsLoader\\mushiking-card.txt";
/// The scanned card's badge stays this long.
const BADGE: Duration = Duration::from_secs(3);
const REPEAT_DELAY: Duration = Duration::from_millis(350);
const REPEAT: Duration = Duration::from_millis(80);
/// The families' colours (their textures').
const COLORS: [u32; 6] = [0xFFC8503C, 0xFFA050D8, 0xFF7FA6D8, 0xFFC8A060, 0xFF4FB0C0, 0xFF6CC040];

struct Tab {
    name: &'static str,
    cards: Vec<usize>,
}

struct State {
    cards: Vec<Card>,
    tabs: Vec<Tab>,
    open: bool,
    tab: usize,
    focus: Vec<usize>,
    scroll: Vec<usize>,
    cols: usize,
    held: u32,
    moved: Instant,
    last: Option<usize>,
    badge_until: Option<Instant>,
    /// The pointer on the canvas, as last seen.
    pointer: (f32, f32),
    /// Where the last drawing put the cards (their place in the tab) and the tabs.
    tiles: Vec<(usize, [f32; 4])>,
    tab_boxes: Vec<[f32; 4]>,
    /// The canvas's size: the window's (the screens composed), else the back buffer's.
    size: (u32, u32),
    /// Card pictures at the sizes drawn.
    sized: HashMap<(usize, u32, u32), Arc<Picture>>,
    res: Option<Res>,
}

/// Device resources: the drawn binder, the pointer's ring, the state block.
struct Res {
    device: usize,
    overlay: P,
    ring: P,
    states: P,
}

/// The pointer's ring over the binder (the crosshair is under it, in the game's picture).
fn ring() -> Image {
    const N: i32 = 32;
    let mut bgra = vec![0u8; (N * N * 4) as usize];
    for y in 0..N {
        for x in 0..N {
            let d = (((x - N / 2) as f32 + 0.5).powi(2) + ((y - N / 2) as f32 + 0.5).powi(2)).sqrt();
            let px = if (11.0..14.5).contains(&d) {
                [0xFF, 0xFF, 0xFF, 0xFF]
            } else if (9.5..11.0).contains(&d) || (14.5..16.0).contains(&d) || d < 2.0 {
                [0, 0, 0, 0xFF]
            } else {
                continue;
            };
            bgra[((y * N + x) * 4) as usize..][..4].copy_from_slice(&px);
        }
    }
    Image { w: N as u32, h: N as u32, bgra }
}

unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// The cards' pictures, made by the picture thread.
static PICTURES: Mutex<Vec<Option<Arc<Picture>>>> = Mutex::new(Vec::new());
static DIRTY: AtomicBool = AtomicBool::new(true);
static OPEN: AtomicBool = AtomicBool::new(false);
/// The touch pointer's crosshair (`WAL_CROSSHAIR`) drawn after the binder.
static CROSSHAIR: AtomicBool = AtomicBool::new(false);

fn dirty() {
    DIRTY.store(true, Ordering::Relaxed);
}

/// Whether the binder is open (the game gets no touch nor start).
pub(crate) fn open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// Whether the binder is set up (it has the payload's overlay).
pub(crate) fn active() -> bool {
    STATE.lock().unwrap().is_some()
}

pub(crate) fn init(cards: Vec<Card>) {
    let mut tabs = vec![Tab { name: "All", cards: (0..cards.len()).collect() }];
    for (f, (_, name)) in FAMILIES.iter().enumerate() {
        tabs.push(Tab { name, cards: (0..cards.len()).filter(|&k| cards[k].family == f).collect() });
    }
    let saved = std::fs::read_to_string(SELECTION).ok().and_then(|s| s.trim().parse::<i32>().ok());
    let last = saved.and_then(|id| cards.iter().position(|c| c.id == id));
    let mut focus = vec![0; tabs.len()];
    focus[0] = last.unwrap_or(0);
    *PICTURES.lock().unwrap() = vec![None; cards.len()];
    let made = cards.clone();
    std::thread::spawn(move || {
        for (k, card) in made.iter().enumerate() {
            let p = Arc::new(crate::mushiking::picture(card));
            PICTURES.lock().unwrap()[k] = Some(p);
            dirty();
        }
        log!("mushiking: {} card pictures made", made.len());
    });
    let n = tabs.len();
    *STATE.lock().unwrap() = Some(State {
        cards,
        tabs,
        open: false,
        tab: 0,
        focus,
        scroll: vec![0; n],
        cols: 6,
        held: 0,
        moved: Instant::now(),
        last,
        badge_until: None,
        pointer: (-1.0, -1.0),
        tiles: Vec::new(),
        tab_boxes: Vec::new(),
        size: (1024, 768),
        sized: HashMap::new(),
        res: None,
    });
    wal_payload_common::jvs_board::set_switches_hook(no_start);
    CROSSHAIR.store(wal_payload_common::crosshair::init_chained(), Ordering::Relaxed);
    screenshot::set_overlay(draw, reset);
    rotate_d3d9::set_composed_overlay(composed);
}

/// Player 1's start kept from the game while the binder is open (it scans).
fn no_start(players: &mut [wal_payload_common::jvs_board::Switches]) {
    if open()
        && let Some(p) = players.first_mut()
    {
        p.0 &= !0x80;
    }
}

/// The pointer on the `w` x `h` canvas (the whole window, the screens composed, else the
/// whole picture).
fn pointer(stick: &StickState, w: f32, h: f32) -> Option<(f32, f32)> {
    let (x, y) = (stick.axis_u16(Axis::LeftX) as f32 / 65535.0, stick.axis_u16(Axis::LeftY) as f32 / 65535.0);
    Some((x * w, y * h))
}

fn inside(r: &[f32; 4], (x, y): (f32, f32)) -> bool {
    x >= r[0] && x < r[2] && y >= r[1] && y < r[3]
}

// ── input ───────────────────────────────────────────────────────────────────────────────────

fn update(state: &mut State, w: f32, h: f32) {
    let now = Instant::now();
    if state.badge_until.is_some_and(|t| now >= t) {
        state.badge_until = None;
        dirty();
    }
    let stick = wal_payload_common::input(0);
    let pressed = stick.buttons & !state.held;
    state.held = stick.buttons;
    let at = pointer(&stick, w, h);
    if !state.open
        && let Some(at) = at
    {
        // (a pointer resting on a card frames it only once moved)
        state.pointer = at;
    }
    if pressed & button::CARD != 0 || (state.open && pressed & button::B3 != 0) {
        state.open = !state.open;
        OPEN.store(state.open, Ordering::Relaxed);
        dirty();
        return;
    }
    if !state.open {
        return;
    }
    const DIRECTIONS: [(u32, isize, isize); 4] = [(button::UP, 0, -1), (button::DOWN, 0, 1), (button::LEFT, -1, 0), (button::RIGHT, 1, 0)];
    for (b, dx, dy) in DIRECTIONS {
        let repeat = stick.pressed(b) && now.duration_since(state.moved) >= REPEAT_DELAY;
        if pressed & b != 0 || repeat {
            move_focus(state, dx, dy);
            state.moved = if pressed & b != 0 { now } else { now - REPEAT_DELAY + REPEAT };
            dirty();
        }
    }
    let tabs = state.tabs.len();
    if pressed & button::B1 != 0 {
        state.tab = (state.tab + tabs - 1) % tabs;
        dirty();
    }
    if pressed & button::B2 != 0 {
        state.tab = (state.tab + 1) % tabs;
        dirty();
    }
    // the pointer frames the card under it, a touch takes it or the tab
    let mut scan = pressed & button::START != 0;
    if let Some(at) = at {
        let moved = (at.0 - state.pointer.0).abs() + (at.1 - state.pointer.1).abs() >= 2.0;
        let hit = state.tiles.iter().find(|(_, r)| inside(r, at)).map(|&(k, _)| k);
        if (moved || pressed & button::B8 != 0)
            && let Some(k) = hit
            && state.focus[state.tab] != k
        {
            state.focus[state.tab] = k;
            dirty();
        }
        if pressed & button::B8 != 0 {
            if hit.is_some() {
                scan = true;
            } else if let Some(t) = state.tab_boxes.iter().position(|r| inside(r, at)) {
                state.tab = t;
                dirty();
            }
        }
        state.pointer = at;
    }
    if scan && let Some(&k) = state.tabs[state.tab].cards.get(state.focus[state.tab]) {
        crate::mushiking::scan(&state.cards[k]);
        let _ = std::fs::write(SELECTION, state.cards[k].id.to_string());
        state.last = Some(k);
        state.badge_until = Some(now + BADGE);
        state.open = false;
        OPEN.store(false, Ordering::Relaxed);
        dirty();
    }
}

fn move_focus(state: &mut State, dx: isize, dy: isize) {
    let n = state.tabs[state.tab].cards.len();
    if n == 0 {
        return;
    }
    let cols = state.cols.max(1) as isize;
    let f = state.focus[state.tab] as isize;
    let to = f + dx + dy * cols;
    let to = if dy > 0 && to >= n as isize && f / cols < (n as isize - 1) / cols { n as isize - 1 } else { to };
    if (0..n as isize).contains(&to) {
        state.focus[state.tab] = to as usize;
    }
}

// ── drawing ─────────────────────────────────────────────────────────────────────────────────

unsafe fn reset(dev: P) {
    if CROSSHAIR.load(Ordering::Relaxed) {
        unsafe { wal_payload_common::crosshair::reset_d3d9(dev) };
    }
    if let Some(state) = STATE.lock().unwrap().as_mut()
        && let Some(res) = state.res.take()
    {
        unsafe {
            release(res.overlay);
            release(res.ring);
            release(res.states);
        }
    }
    dirty();
}

unsafe fn draw(dev: P, window: P) -> Option<P> {
    let composed = rotate_d3d9::screens().is_some();
    if let Some(state) = STATE.lock().unwrap().as_mut() {
        let (w, h) = state.size;
        update(state, w as f32, h as f32);
    }
    unsafe {
        // with the screens composed the binder covers the whole window (`composed`)
        if !composed {
            paint(dev, None);
        }
        if CROSSHAIR.load(Ordering::Relaxed) {
            wal_payload_common::crosshair::draw_d3d9(dev, window);
        }
    }
    None
}

/// The binder over the whole composed window.
unsafe fn composed(dev: P, target: P) {
    unsafe { paint(dev, Some(target)) };
}

/// The binder drawn over `target` (else the back buffer), all of it. The canvas is made at the
/// size seen last (a new size: made again at the next frame).
unsafe fn paint(dev: P, target: Option<P>) -> Option<()> {
    let mut guard = STATE.lock().unwrap();
    let state = guard.as_mut()?;
    if !state.open && state.badge_until.is_none() {
        return None;
    }
    unsafe {
        if lost(dev) || state.res.as_ref().is_some_and(|r| r.device != dev as usize) {
            drop(guard);
            reset(dev);
            return None;
        }
        if state.res.is_none() {
            let states = state_block(dev);
            if states.is_null() {
                return None;
            }
            state.res = Some(Res { device: dev as usize, overlay: std::ptr::null_mut(), ring: texture(dev, &ring()), states });
            dirty();
        }
        let (cw, ch) = state.size;
        if DIRTY.swap(false, Ordering::Relaxed) {
            let c = canvas(state, cw as i32, ch as i32);
            let res = state.res.as_mut().unwrap();
            release(res.overlay);
            res.overlay = texture(dev, &Image { w: cw, h: ch, bgra: c.bgra() });
        }
        let res = state.res.as_ref().unwrap();
        let (overlay, ring, states) = (res.overlay, res.ring, res.states);
        let pointer = state.open.then_some(state.pointer).filter(|p| p.0 >= 0.0);
        let mut seen = (cw, ch);
        let draw = |w: u32, h: u32| {
            seen = (w, h);
            if !overlay.is_null() {
                quad(dev, overlay, (0.0, 0.0, w as f32, h as f32));
            }
            if let Some((x, y)) = pointer
                && !ring.is_null()
            {
                let r = (h as f32 * 0.035).max(16.0);
                let (x, y) = (x * w as f32 / cw as f32, y * h as f32 / ch as f32);
                quad(dev, ring, (x - r / 2.0, y - r / 2.0, r, r));
            }
        };
        match target {
            Some(target) => draw_on(dev, states, target, draw),
            None => draw_over(dev, states, draw),
        }
        if seen != (cw, ch) && seen.0 > 0 && seen.1 > 0 {
            state.size = seen;
            dirty();
        }
    }
    None
}

fn px(scale: f32, points: f32) -> f32 {
    (points * scale).round()
}

fn canvas(state: &mut State, w: i32, h: i32) -> Canvas {
    let s = (h as f32 / 512.0).max(1.0);
    let mut c = Canvas::new(w, h, s);
    state.tiles.clear();
    state.tab_boxes.clear();
    if state.open {
        c.fill_rect(0.0, 0.0, w as f32, h as f32, look::SHADE);
        binder(&mut c, state, (0.0, 0.0), (w as f32, h as f32), s);
    } else if state.badge_until.is_some() {
        badge(&mut c, state, w as f32, h as f32, s);
    }
    c
}

/// A card's picture at its box's size, once made.
fn sized(state: &mut State, k: usize, w: u32, h: u32) -> Option<Arc<Picture>> {
    if let Some(p) = state.sized.get(&(k, w, h)) {
        return Some(p.clone());
    }
    let full = PICTURES.lock().unwrap().get(k).cloned().flatten()?;
    let p = Arc::new(scaled(&full, w, h));
    state.sized.insert((k, w, h), p.clone());
    Some(p)
}

/// A card: its picture, else its name in its family's frame.
fn card_face(c: &mut Canvas, state: &mut State, k: usize, a: (f32, f32), b: (f32, f32), s: f32) {
    let (w, h) = ((b.0 - a.0).round().max(1.0) as u32, (b.1 - a.1).round().max(1.0) as u32);
    match sized(state, k, w, h) {
        Some(p) => c.picture(&p, a.0, a.1, w as f32, h as f32, 1.0),
        None => {
            let card = &state.cards[k];
            c.frame(a, b, px(s, 4.0), look::TILE, COLORS[card.family], 2.0 * s);
            let inner = b.0 - a.0 - px(s, 8.0);
            let mut y = a.1 + px(s, 6.0);
            for line in c.wrap(&card.name, inner).into_iter().take(3) {
                if y + c.font > b.1 {
                    break;
                }
                c.write(a.0 + px(s, 4.0), y, look::DIM, &line);
                y += c.font + px(s, 1.0);
            }
        }
    }
}

/// A key cap and what it does; the width taken.
fn key_hint(c: &mut Canvas, x: f32, y: f32, key: &str, what: &str, s: f32) -> f32 {
    let kw = c.measure(key);
    let pad = px(s, 4.0);
    let h = c.font + px(s, 4.0);
    c.frame((x, y), (x + kw + 2.0 * pad, y + h), px(s, 2.0), 0, look::OUTLINE, 1.0);
    c.write(x + pad, y + px(s, 2.0), look::DIM, key);
    let tx = x + kw + 2.0 * pad + px(s, 5.0);
    c.write(tx, y + px(s, 2.0), look::FAINT, what);
    tx + c.measure(what) + px(s, 10.0) - x
}

fn binder(c: &mut Canvas, state: &mut State, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let m = px(s, 8.0).max(((b.0 - a.0).min(b.1 - a.1) * 0.02).floor());
    let (ax, ay, bx, by) = (a.0 + m, a.1 + m, b.0 - m, b.1 - m);
    c.frame((ax, ay), (bx, by), px(s, 6.0), look::FRAME, look::OUTLINE, 1.0);
    let pad = px(s, 10.0);
    let (x0, x1) = (ax + pad, bx - pad);
    let mut y = ay + pad;

    // the head
    let tw = c.spaced(x0, y + px(s, 2.0), look::TITLE, "CARD BINDER", px(s, 1.5));
    c.write(x0 + tw + px(s, 10.0), y + px(s, 2.0), look::FAINT, "Gacchu Guts");
    y += font + px(s, 10.0);

    // the tabs
    let tab_h = font + px(s, 8.0);
    let mut tx = x0;
    for k in 0..state.tabs.len() {
        let (name, count) = (state.tabs[k].name, state.tabs[k].cards.len().to_string());
        let tw = c.measure(name) + c.measure(&count) + px(s, 20.0);
        if tx + tw > x1 {
            break;
        }
        let on = k == state.tab;
        let color = if k == 0 { look::ACTION } else { COLORS[k - 1] };
        c.frame((tx, y), (tx + tw, y + tab_h), px(s, 4.0), if on { look::alpha(color, 0.2) } else { 0 }, if on { color } else { look::LINE }, 1.0);
        c.write(tx + px(s, 7.0), y + (tab_h - font) / 2.0, if on { look::INK } else { look::DIM }, name);
        let cw = c.measure(&count);
        c.write(tx + tw - px(s, 7.0) - cw, y + (tab_h - font) / 2.0, if on { color } else { look::FAINT }, &count);
        state.tab_boxes.push([tx, y, tx + tw, y + tab_h]);
        tx += tw + px(s, 3.0);
    }
    y += tab_h + px(s, 8.0);

    // the foot: the keys
    let foot_h = font + px(s, 4.0);
    let foot_y = by - pad - foot_h;
    c.fill_rect(ax + 1.0, foot_y - px(s, 6.0), bx - 1.0, foot_y - px(s, 5.0), look::LINE);
    let mut kx = x0;
    for (key, what) in [("D-pad / arrows", "move"), ("Touch / A / Start", "scan"), ("L1 / R1", "tab"), ("Card (X, F4)", "close")] {
        if kx + c.measure(key) + c.measure(what) + px(s, 20.0) > x1 {
            break;
        }
        kx += key_hint(c, kx, foot_y, key, what, s);
    }

    // the body: the cards, at the side the one under the frame
    let side_w = ((x1 - x0) * 0.3).clamp(px(s, 100.0), px(s, 300.0)).floor();
    let body_bottom = foot_y - px(s, 12.0);
    grid(c, state, (x0 + px(s, 4.0), y + px(s, 4.0)), (x1 - side_w - px(s, 12.0), body_bottom), s);
    c.fill_rect(x1 - side_w - px(s, 6.0), y, x1 - side_w - px(s, 5.0), body_bottom, look::LINE);
    side_panel(c, state, (x1 - side_w, y + px(s, 4.0)), (x1, body_bottom), s);
}

fn grid(c: &mut Canvas, state: &mut State, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let tab = state.tab;
    let n = state.tabs[tab].cards.len();
    let gap = px(s, 6.0);
    let min_tile = px(s, 64.0);
    let w = b.0 - a.0 - px(s, 8.0);
    let cols = (((w + gap) / (min_tile + gap)) as usize).max(2);
    let tw = ((w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
    let mut th = (tw * CARD_ASPECT).floor();
    let mut row_h = th + font + px(s, 4.0) + gap;
    if b.1 - a.1 + gap < 2.0 * row_h {
        row_h = ((b.1 - a.1 + gap) / 2.0).floor();
        th = row_h - font - px(s, 4.0) - gap;
    }
    let tw = tw.min((th / CARD_ASPECT).floor());
    let rows = (((b.1 - a.1 + gap) / row_h) as usize).max(1);
    state.cols = cols;
    if n == 0 {
        return;
    }
    let f = state.focus[tab].min(n - 1);
    state.focus[tab] = f;
    let row = f / cols;
    if row < state.scroll[tab] {
        state.scroll[tab] = row;
    }
    if row >= state.scroll[tab] + rows {
        state.scroll[tab] = row + 1 - rows;
    }
    let first = state.scroll[tab];
    let col_w = ((w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
    for k in first * cols..((first + rows) * cols).min(n) {
        let (r, col) = (k / cols - first, k % cols);
        let card = state.tabs[tab].cards[k];
        let cx = a.0 + col as f32 * (col_w + gap) + ((col_w - tw) / 2.0).floor();
        let ta = (cx, a.1 + r as f32 * row_h);
        let tb = (ta.0 + tw, ta.1 + th);
        card_face(c, state, card, ta, tb, s);
        state.tiles.push((k, [ta.0, ta.1, tb.0, tb.1]));
        if Some(card) == state.last {
            c.frame((ta.0 + 1.0, ta.1 + 1.0), (tb.0 - 1.0, tb.1 - 1.0), px(s, 4.0), 0, look::ACTION, 1.0);
        }
        if k == f {
            c.frame((ta.0 - px(s, 3.0), ta.1 - px(s, 3.0)), (tb.0 + px(s, 3.0), tb.1 + px(s, 3.0)), px(s, 5.0), 0, look::ACCENT, 2.0 * s);
        }
        let label = c.fitted(&state.cards[card].name, col_w + gap);
        let nw = c.measure(&label);
        c.write(a.0 + col as f32 * (col_w + gap) + (col_w - nw) / 2.0, tb.1 + px(s, 2.0), if k == f { look::INK } else { look::DIM }, &label);
    }
    let total_rows = n.div_ceil(cols);
    if total_rows > rows {
        let x = b.0 - px(s, 2.0);
        let bar_h = b.1 - a.1;
        c.fill_rect(x - px(s, 1.0), a.1, x + px(s, 1.0), b.1, look::LINE);
        let thumb_h = (bar_h * rows as f32 / total_rows as f32).max(px(s, 20.0));
        let ty = a.1 + (bar_h - thumb_h) * (first as f32 / (total_rows - rows) as f32);
        c.frame((x - px(s, 3.0), ty), (x + px(s, 3.0), ty + thumb_h), px(s, 2.0), look::FAINT, 0, 1.0);
    }
}

fn side_panel(c: &mut Canvas, state: &mut State, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let w = b.0 - a.0;
    let mut y = a.1;
    let Some(&k) = state.tabs[state.tab].cards.get(state.focus[state.tab]) else { return };
    let ph = ((b.1 - a.1) * 0.62).min(w * CARD_ASPECT).floor();
    let pw = (ph / CARD_ASPECT).floor();
    let pa = (a.0 + ((w - pw) / 2.0).floor(), y);
    card_face(c, state, k, pa, (pa.0 + pw, pa.1 + ph), s);
    y += ph + px(s, 6.0);
    let card = state.cards[k].clone();
    for line in c.wrap(&card.name, w).into_iter().take(2) {
        c.write(a.0, y, look::INK, &line);
        y += font + px(s, 1.0);
    }
    y += px(s, 2.0);
    let family = FAMILIES[card.family].1;
    let kind = match card.edition_name() {
        "" => format!("{family}  variant {}", card.variant + 1),
        e => format!("{family}  variant {}  {e}", card.variant + 1),
    };
    for (line, color) in [(card.title.clone(), look::DIM), (kind, COLORS[card.family]), (format!("Skill  {}", card.skill), look::FAINT), (card.code.clone(), look::FAINT)] {
        if y + font > b.1 {
            break;
        }
        let line = c.fitted(&line, w);
        c.write(a.0, y, color, &line);
        y += font + px(s, 2.0);
    }
    if Some(k) == state.last && y + font <= b.1 {
        c.write(a.0, y + px(s, 3.0), look::ACTION, "Last scanned");
    }
}

/// The scanned card: a small panel in the corner.
fn badge(c: &mut Canvas, state: &mut State, _w: f32, h: f32, s: f32) {
    let font = c.font;
    let Some(k) = state.last else { return };
    let ch = (h * 0.22).round().max(px(s, 56.0));
    let cw = (ch / CARD_ASPECT).round();
    let pad = px(s, 6.0);
    let text_w = px(s, 160.0);
    let (bw, bh) = (pad + cw + pad + text_w + pad, pad + ch + pad);
    let (x, y) = (px(s, 8.0), h - bh - px(s, 8.0));
    c.frame((x, y), (x + bw, y + bh), px(s, 5.0), look::FRAME, look::ACTION, 1.0);
    card_face(c, state, k, (x + pad, y + pad), (x + pad + cw, y + pad + ch), s);
    let tx = x + pad + cw + pad;
    let mut ty = y + pad;
    let name = state.cards[k].name.clone();
    for line in c.wrap(&name, text_w).into_iter().take(3) {
        c.write(tx, ty, look::INK, &line);
        ty += font + px(s, 1.0);
    }
    c.write(tx, ty + px(s, 3.0), look::ACTION, "Scanned");
}
