//! Mobile Suit Gundam U.C. Card Builder's card binder, drawn over the touch screen
//! (`canvas_d3d11`) in the look of the other games' binders (`card_ui`: Dinosaur King's,
//! Injustice's, Super Dragon Ball Heroes').
//!
//! `b5` opens it (the game gets none of player 1's buttons nor touches while it is open): every
//! card of the game's list (`param/cardidhash.bnd`; their pictures the game's own,
//! `gcb_card_images`) in tabs (all, mechanics, characters), the card under the frame large at
//! the side. The stick moves the frame, `b1` puts that card on the table (the next free deck
//! slot of its kind, else the touch screen's centre), `b7` / `b8` the previous / next tab, `b2` or `b5` again closes it. The mouse frames
//! the card under it; a finger (the mouse's, a touchpad's or touchscreen's) on a card takes it
//! out under the finger, dragged until lifted (`gcb_cards`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use wal_payload_common::canvas_d3d11::{self, Frame};
use wal_payload_common::card_ui::{Canvas, Picture, look};
use wal_protocol::{StickState, button};

use crate::gcb_cards::Kind;

/// A trading card's height over its width (63 x 88 mm).
const CARD_ASPECT: f32 = 1.4;
const REPEAT_DELAY: Duration = Duration::from_millis(350);
const REPEAT: Duration = Duration::from_millis(80);

/// The binder's cards: id, kind, picture (the game's, 128x179).
static CARDS: OnceLock<Vec<(u32, Kind, Arc<Picture>)>> = OnceLock::new();

struct Tab {
    name: &'static str,
    cards: Vec<usize>,
}

struct State {
    open: bool,
    tab: usize,
    focus: Vec<usize>,
    scroll: Vec<usize>,
    cols: usize,
    held: u32,
    moved: Instant,
    tabs: Vec<Tab>,
    /// The tiles drawn last: the card and its box (canvas pixels), the canvas's size.
    tiles: Vec<(usize, [f32; 4])>,
    size: (f32, f32),
    /// The pointer's last place (canvas fractions): a move frames the card under it.
    pointer: Option<(f32, f32)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static DIRTY: AtomicBool = AtomicBool::new(true);
static OPEN: AtomicBool = AtomicBool::new(false);
/// `b3` in the binder: the starter deck on the table (`gcb_cards`).
pub(crate) static STARTER_ASKED: AtomicBool = AtomicBool::new(false);

fn dirty() {
    DIRTY.store(true, Ordering::Relaxed);
}

/// The binder is open: the game gets none of player 1's buttons.
pub(crate) fn open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// The binder's cards (`cards`: in the binder's order) and its drawing.
pub(crate) fn init(cards: Vec<(u32, Kind, Arc<Picture>)>) {
    let n = cards.len();
    let of = |k: Kind| (0..n).filter(|&i| cards[i].1 == k).collect();
    let tabs = vec![
        Tab { name: "All", cards: (0..n).collect() },
        Tab { name: "Mechanics", cards: of(Kind::Mechanic) },
        Tab { name: "Characters", cards: of(Kind::Character) },
    ];
    let t = tabs.len();
    *STATE.lock().unwrap() = Some(State {
        open: false,
        tab: 0,
        focus: vec![0; t],
        scroll: vec![0; t],
        cols: 6,
        held: 0,
        moved: Instant::now(),
        tabs,
        tiles: Vec::new(),
        size: (1.0, 1.0),
        pointer: None,
    });
    let _ = CARDS.set(cards);
    if crate::gcb_screens::screen_rect(true).is_some() {
        canvas_d3d11::only_window(|| crate::gcb_screens::window(false));
    } else {
        canvas_d3d11::only_window(|| crate::gcb_screens::window(true));
    }
    canvas_d3d11::set(frame);
}

pub(crate) fn card(k: usize) -> Option<(u32, Kind)> {
    CARDS.get()?.get(k).map(|c| (c.0, c.1))
}

/// The open binder's card at that place of the main window's picture (fractions), taken out (the
/// binder closes).
pub(crate) fn take_at((u, v): (f32, f32)) -> Option<(u32, Kind)> {
    let mut guard = STATE.lock().unwrap();
    let state = guard.as_mut()?;
    if !state.open {
        return None;
    }
    let (x, y) = (u * state.size.0, v * state.size.1);
    let k = state.tiles.iter().find(|(_, r)| (r[0]..r[2]).contains(&x) && (r[1]..r[3]).contains(&y))?.0;
    state.open = false;
    OPEN.store(false, Ordering::Relaxed);
    dirty();
    card(k)
}

/// One step of the binder (every few milliseconds): player 1's stick, the pointer (fractions of
/// the main window's picture: it frames the card under it). Returns the card (`CARDS`' index) to
/// put on the table's centre (`b1` off the cards: the framed one).
pub(crate) fn step(stick: &StickState, pointer: Option<(f32, f32)>, now: Instant) -> Option<usize> {
    let mut guard = STATE.lock().unwrap();
    let state = guard.as_mut()?;
    let pressed = stick.buttons & !state.held;
    state.held = stick.buttons;
    if pressed & button::B5 != 0 {
        state.open = !state.open;
        OPEN.store(state.open, Ordering::Relaxed);
        dirty();
        return None;
    }
    if !state.open {
        return None;
    }
    // the pointer frames the card under it when it moves
    let under = pointer.and_then(|(u, v)| {
        let (x, y) = (u * state.size.0, v * state.size.1);
        state.tiles.iter().find(|(_, r)| (r[0]..r[2]).contains(&x) && (r[1]..r[3]).contains(&y)).map(|t| t.0)
    });
    if pointer != state.pointer {
        state.pointer = pointer;
        if let Some(k) = under
            && let Some(f) = state.tabs[state.tab].cards.iter().position(|&c| c == k)
            && state.focus[state.tab] != f
        {
            state.focus[state.tab] = f;
            dirty();
        }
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
    if pressed & button::B7 != 0 {
        state.tab = (state.tab + tabs - 1) % tabs;
        dirty();
    }
    if pressed & button::B8 != 0 {
        state.tab = (state.tab + 1) % tabs;
        dirty();
    }
    if pressed & button::B2 != 0 {
        state.open = false;
    }
    if pressed & button::B3 != 0 {
        STARTER_ASKED.store(true, Ordering::Relaxed);
        state.open = false;
    }
    // `b1` on a card: the finger's (`take_at`)
    let take = if pressed & button::B1 != 0 && under.is_none() { state.tabs[state.tab].cards.get(state.focus[state.tab]).copied() } else { None };
    if take.is_some() {
        state.open = false;
    }
    if !state.open {
        OPEN.store(false, Ordering::Relaxed);
        dirty();
    }
    take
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

/// The canvas for a `w` x `h` back buffer (the main window's: the binder over the touch
/// screen's part of it).
fn frame(w: i32, h: i32, fresh: bool) -> Frame {
    if !open() {
        return Frame::Hidden;
    }
    if !DIRTY.swap(false, Ordering::Relaxed) && !fresh {
        return Frame::Unchanged;
    }
    let [l, t, rw, rh] = crate::gcb_screens::screen_rect(true).unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let (a, b) = ((l * w as f32, t * h as f32), ((l + rw) * w as f32, (t + rh) * h as f32));
    if b.0 - a.0 < 1.0 {
        return Frame::Hidden;
    }
    let s = (((b.1 - a.1) / 600.0).round()).max(1.0);
    let mut c = Canvas::new(w, h, s);
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return Frame::Hidden };
    state.size = (w as f32, h as f32);
    c.fill_rect(a.0, a.1, b.0, b.1, look::SHADE);
    binder(&mut c, state, a, b, s);
    Frame::Pixels(c.bgra())
}

fn px(scale: f32, points: f32) -> f32 {
    (points * scale).round()
}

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

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Mechanic => "Mechanic",
        Kind::Character => "Character",
        Kind::Special => "Special",
    }
}

/// A card: its picture, a thin frame around.
fn card_face(c: &mut Canvas, k: usize, a: (f32, f32), b: (f32, f32), s: f32) {
    let Some((_, kind, picture)) = CARDS.get().and_then(|l| l.get(k)) else { return };
    c.frame(a, b, px(s, 3.0), look::TILE, if *kind == Kind::Mechanic { look::SUPPORT } else { look::ATTACK }, s);
    let inset = px(s, 2.0);
    c.picture(picture, a.0 + inset, a.1 + inset, b.0 - a.0 - 2.0 * inset, b.1 - a.1 - 2.0 * inset, 1.0);
}

fn binder(c: &mut Canvas, state: &mut State, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let m = px(s, 8.0).max(((b.0 - a.0).min(b.1 - a.1) * 0.02).floor());
    let (ax, ay, bx, by) = (a.0 + m, a.1 + m, b.0 - m, b.1 - m);
    c.frame((ax, ay), (bx, by), px(s, 6.0), look::FRAME, look::OUTLINE, 1.0);
    let pad = px(s, 10.0);
    let (x0, x1) = (ax + pad, bx - pad);
    let mut y = ay + pad;

    // the head: the title
    let tw = c.spaced(x0, y + px(s, 2.0), look::TITLE, "CARD BINDER", px(s, 1.5));
    let mut hx = x0 + tw + px(s, 14.0);
    hx += c.write(hx, y + px(s, 2.0), look::FAINT, "A unit: a mechanic card (left) + a character card (right)") + px(s, 14.0);
    // each unit's deck slots: filled or not
    let table = crate::gcb_cards::TABLE.lock().unwrap().clone();
    for (unit, kinds) in crate::gcb_cards::slots_filled(&table).into_iter().enumerate() {
        let label = format!("Unit {}", unit + 1);
        if hx + c.measure(&label) + px(s, 40.0) > x1 {
            break;
        }
        hx += c.write(hx, y + px(s, 2.0), look::DIM, &label) + px(s, 5.0);
        for (filled, color) in kinds.into_iter().zip([look::SUPPORT, look::ATTACK]) {
            let d = font * 0.7;
            let (cx, cy) = (hx, y + px(s, 2.0) + (font - d) / 2.0);
            if filled {
                c.fill_rect(cx, cy, cx + d * 0.72, cy + d, color);
            } else {
                c.frame((cx, cy), (cx + d * 0.72, cy + d), 0.0, 0, look::FAINT, 1.0);
            }
            hx += d * 0.72 + px(s, 3.0);
        }
        hx += px(s, 10.0);
    }
    y += font + px(s, 10.0);

    // the tabs
    let tab_h = font + px(s, 8.0);
    let mut tx = x0;
    for (k, tab) in state.tabs.iter().enumerate() {
        let count = tab.cards.len().to_string();
        let tw = c.measure(tab.name) + c.measure(&count) + px(s, 20.0);
        if tx + tw > x1 {
            break;
        }
        let on = k == state.tab;
        c.frame((tx, y), (tx + tw, y + tab_h), px(s, 4.0), if on { look::alpha(look::ACTION, 0.16) } else { 0 }, if on { look::ACTION } else { look::LINE }, 1.0);
        c.write(tx + px(s, 7.0), y + (tab_h - font) / 2.0, if on { look::INK } else { look::DIM }, tab.name);
        let cw = c.measure(&count);
        c.write(tx + tw - px(s, 7.0) - cw, y + (tab_h - font) / 2.0, if on { look::ACTION } else { look::FAINT }, &count);
        tx += tw + px(s, 3.0);
    }
    y += tab_h + px(s, 8.0);

    // the foot: the keys
    let foot_h = font + px(s, 4.0);
    let foot_y = by - pad - foot_h;
    c.fill_rect(ax + 1.0, foot_y - px(s, 6.0), bx - 1.0, foot_y - px(s, 5.0), look::LINE);
    let mut kx = x0;
    // the gamepad's buttons / the keyboard's keys
    for (key, what) in [
        ("Stick / Arrows", "move"),
        ("A / Shift / click", "on the table"),
        ("X / Ctrl", "starter deck"),
        ("L1 R1 / PgUp PgDn", "tab"),
        ("B / Z / R2 / B key", "close"),
    ] {
        if kx + c.measure(key) + c.measure(what) + px(s, 20.0) > x1 {
            break;
        }
        kx += key_hint(c, kx, foot_y, key, what, s);
    }

    // the body: the cards, at the side the one under the frame
    let side_w = ((x1 - x0) * 0.24).clamp(px(s, 100.0), px(s, 300.0)).floor();
    let body_bottom = foot_y - px(s, 12.0);
    grid(c, state, (x0 + px(s, 4.0), y + px(s, 4.0)), (x1 - side_w - px(s, 12.0), body_bottom), s);
    c.fill_rect(x1 - side_w - px(s, 6.0), y, x1 - side_w - px(s, 5.0), body_bottom, look::LINE);
    side_panel(c, state, (x1 - side_w, y + px(s, 4.0)), (x1, body_bottom), s);
}

fn grid(c: &mut Canvas, state: &mut State, a: (f32, f32), b: (f32, f32), s: f32) {
    state.tiles.clear();
    let tab = state.tab;
    let n = state.tabs[tab].cards.len();
    let gap = px(s, 6.0);
    let min_tile = px(s, 64.0);
    let w = b.0 - a.0 - px(s, 8.0);
    let cols = (((w + gap) / (min_tile + gap)) as usize).max(2);
    let col_w = ((w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
    let mut th = (col_w * CARD_ASPECT).floor();
    let mut row_h = th + gap;
    if b.1 - a.1 + gap < 2.0 * row_h {
        row_h = ((b.1 - a.1 + gap) / 2.0).floor();
        th = row_h - gap;
    }
    let tw = col_w.min((th / CARD_ASPECT).floor());
    let rows = (((b.1 - a.1 + gap) / row_h) as usize).max(1);
    state.cols = cols;
    if n == 0 {
        return;
    }
    let f = state.focus[tab].min(n - 1);
    state.focus[tab] = f;
    let row = f / cols;
    let scroll = &mut state.scroll[tab];
    if row < *scroll {
        *scroll = row;
    }
    if row >= *scroll + rows {
        *scroll = row + 1 - rows;
    }
    let first = *scroll;
    for k in first * cols..((first + rows) * cols).min(n) {
        let (r, col) = (k / cols - first, k % cols);
        let card = state.tabs[tab].cards[k];
        let cx = a.0 + col as f32 * (col_w + gap) + ((col_w - tw) / 2.0).floor();
        let ta = (cx, a.1 + r as f32 * row_h);
        let tb = (ta.0 + tw, ta.1 + th);
        card_face(c, card, ta, tb, s);
        if k == f {
            c.frame((ta.0 - px(s, 3.0), ta.1 - px(s, 3.0)), (tb.0 + px(s, 3.0), tb.1 + px(s, 3.0)), px(s, 5.0), 0, look::ACCENT, 2.0 * s);
        }
        state.tiles.push((card, [ta.0, ta.1, tb.0, tb.1]));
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

fn side_panel(c: &mut Canvas, state: &State, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let w = b.0 - a.0;
    let Some(&k) = state.tabs[state.tab].cards.get(state.focus[state.tab]) else { return };
    let Some((id, kind)) = card(k) else { return };
    let ph = ((b.1 - a.1) * 0.8).min(w * CARD_ASPECT).floor();
    let pw = (ph / CARD_ASPECT).floor();
    let pa = (a.0 + ((w - pw) / 2.0).floor(), a.1);
    card_face(c, k, pa, (pa.0 + pw, pa.1 + ph), s);
    let mut y = a.1 + ph + px(s, 6.0);
    for (line, color) in [(kind_name(kind).to_string(), if kind == Kind::Mechanic { look::SUPPORT } else { look::ATTACK }), (format!("No. {id}"), look::FAINT)] {
        if y + font > b.1 {
            break;
        }
        let line = c.fitted(&line, w);
        c.write(a.0, y, color, &line);
        y += font + px(s, 2.0);
    }
}
