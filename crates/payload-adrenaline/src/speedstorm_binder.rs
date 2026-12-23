//! Disney Speedstorm Arcade's card binder, drawn over the game (`canvas_d3d11`) in the look of
//! the other games' binders (`card_ui`: Dinosaur King's, Injustice's, Gundam's).
//!
//! The cabinet reads paper racer cards (a suit's id in a QR code) with a webcam on the racer
//! selection screen. Here the `card` button opens the binder (the game gets none of player 1's
//! inputs while it is open): the game's card suits (`speedstorm::cards`), in tabs (all, then
//! one per racer), each a card drawn from its data (the game has no card pictures: a suit is
//! 3D models): racer, suit id, rarity (the frame's colour), stars, scanned already or not. The
//! wheel, the stick or Left / Right move the frame (Up / Down a row), takedown (`b3`) the next
//! tab, dash (`b1`) or start scans the framed card (the binder closes), drift (`b2`) or `card`
//! again closes it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::canvas_d3d11::{self, Frame};
use wal_payload_common::card_ui::{Canvas, look};
use wal_protocol::{Axis, StickState, button};

/// A trading card's height over its width.
const CARD_ASPECT: f32 = 1.4;
const REPEAT_DELAY: Duration = Duration::from_millis(350);
const REPEAT: Duration = Duration::from_millis(120);
/// How long a message (not on the racer selection screen) stays at the binder's foot.
const MESSAGE: Duration = Duration::from_secs(3);

/// A card: a racer suit the game unlocks when its card is scanned.
#[derive(Clone)]
pub(crate) struct Card {
    /// The suit's id (`RacerSkin.id`: the QR code's `pid`), e.g. `MKS001K003S01`.
    pub id: String,
    /// The racer's name, from its id (`KartMickey`: Mickey Mouse).
    pub racer: String,
    /// `RacerSkin.CardType`: N, R, SR, SRR, HR, SER.
    pub rarity: u8,
    pub stars: u8,
    /// In the game's list of scanned suits (`RacerSelectionFlowState.s_RacerSkinScanned`).
    pub scanned: bool,
}

struct State {
    open: bool,
    cards: Vec<Card>,
    /// The tabs: name, the cards' indices.
    tabs: Vec<(String, Vec<usize>)>,
    tab: usize,
    focus: Vec<usize>,
    scroll: Vec<usize>,
    cols: usize,
    /// The directions and buttons held at the last step (edges).
    held: u32,
    moved: Instant,
    /// Scanning works now (the racer selection screen).
    ready: bool,
    message: Option<(String, Instant)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static DIRTY: AtomicBool = AtomicBool::new(true);
static OPEN: AtomicBool = AtomicBool::new(false);
/// The binder closed, its buttons still held: the game gets none until they are released (the
/// start that scanned a card does not also confirm the racer).
static RELEASE: AtomicBool = AtomicBool::new(false);

fn dirty() {
    DIRTY.store(true, Ordering::Relaxed);
}

/// The game gets none of player 1's inputs: the binder is open (or its buttons still held).
pub(crate) fn blocking() -> bool {
    OPEN.load(Ordering::Relaxed) || RELEASE.load(Ordering::Relaxed)
}

/// Draws the binder over the game's picture (from the payload's start).
pub(crate) fn init() {
    canvas_d3d11::set(frame);
}

/// The racer's name from its id: `KartMickey` -> Mickey Mouse (the game's names are localised
/// strings: the known ones here, else the id without `Kart`, its words spaced).
pub(crate) fn racer_name(id: &str) -> String {
    let short = id.strip_prefix("Kart").unwrap_or(id);
    let known = [
        ("Mickey", "Mickey Mouse"),
        ("Minnie", "Minnie Mouse"),
        ("Donald", "Donald Duck"),
        ("Goofy", "Goofy"),
        ("Vanellope", "Vanellope"),
        ("Ralph", "Ralph"),
        ("Stitch", "Stitch"),
    ];
    if let Some((_, name)) = known.iter().find(|(k, _)| *k == short) {
        return name.to_string();
    }
    let mut name = String::new();
    for (i, ch) in short.chars().enumerate() {
        if i > 0 && ch.is_uppercase() {
            name.push(' ');
        }
        name.push(ch);
    }
    name
}

const RARITIES: [(&str, u32); 6] = [
    ("N", 0xFFB0ABA0),
    ("R", 0xFF6A8FD0),
    ("SR", 0xFFA77BD6),
    ("SRR", 0xFFE0B04A),
    ("HR", 0xFFE0664A),
    ("SER", 0xFF6AD0B8),
];

/// A suit id's own part: `MKS001K003S01` -> `K003` (the racer's prefix and `S01` dropped), else
/// the whole id.
fn suit_code(id: &str) -> &str {
    let bytes = id.as_bytes();
    (1..bytes.len().saturating_sub(3))
        .find(|&k| bytes[k] == b'K' && bytes[k - 1].is_ascii_digit() && bytes[k + 1..k + 4].iter().all(u8::is_ascii_digit))
        .map_or(id, |k| &id[k..k + 4])
}

fn rarity(r: u8) -> (&'static str, u32) {
    RARITIES.get(usize::from(r)).copied().unwrap_or(("?", look::DIM))
}

/// One step of the binder, once a game frame (the game's main thread): player 1's stick,
/// `card` (the card input, as the profile maps it), whether scanning works now, the cards when
/// the binder opens (`load`: read again at each opening, their scanned marks with them).
/// Returns the card to scan.
pub(crate) fn step(stick: &StickState, card: bool, ready: bool, load: impl FnOnce() -> Vec<Card>, now: Instant) -> Option<String> {
    let mut guard = STATE.lock().unwrap();
    // the directions, from the d-pad and the wheel / stick, and the buttons used
    let lx = f32::from(stick.axis(Axis::LeftX)) / 32767.0;
    let mut held = stick.buttons & (button::UP | button::DOWN | button::LEFT | button::RIGHT | button::B1 | button::B2 | button::B3 | button::START);
    if lx < -0.5 {
        held |= button::LEFT;
    }
    if lx > 0.5 {
        held |= button::RIGHT;
    }
    if card {
        held |= button::CARD;
    }
    if RELEASE.load(Ordering::Relaxed) && held == 0 {
        RELEASE.store(false, Ordering::Relaxed);
    }
    let state = guard.get_or_insert_with(|| State {
        open: false,
        cards: Vec::new(),
        tabs: Vec::new(),
        tab: 0,
        focus: Vec::new(),
        scroll: Vec::new(),
        cols: 6,
        held,
        moved: now,
        ready,
        message: None,
    });
    let pressed = held & !state.held;
    state.held = held;
    if state.ready != ready {
        state.ready = ready;
        dirty();
    }
    if state.message.as_ref().is_some_and(|(_, t)| now.duration_since(*t) > MESSAGE) {
        state.message = None;
        dirty();
    }
    if pressed & button::CARD != 0 {
        if state.open {
            close(state);
        } else {
            open(state, load());
        }
        return None;
    }
    if !state.open {
        return None;
    }
    for (b, dx, dy) in [(button::UP, 0, -1), (button::DOWN, 0, 1), (button::LEFT, -1, 0), (button::RIGHT, 1, 0)] {
        let repeat = held & b != 0 && now.duration_since(state.moved) >= REPEAT_DELAY;
        if pressed & b != 0 || repeat {
            move_focus(state, dx, dy);
            state.moved = if pressed & b != 0 { now } else { now - REPEAT_DELAY + REPEAT };
            dirty();
        }
    }
    if pressed & button::B3 != 0 && !state.tabs.is_empty() {
        state.tab = (state.tab + 1) % state.tabs.len();
        dirty();
    }
    if pressed & button::B2 != 0 {
        close(state);
        return None;
    }
    if pressed & (button::B1 | button::START) != 0 {
        let Some(&k) = state.tabs.get(state.tab).and_then(|(_, cards)| cards.get(state.focus[state.tab])) else { return None };
        if !ready {
            state.message = Some(("Cards scan on the racer selection screen (SCAN YOUR CARD)".into(), now));
            dirty();
            return None;
        }
        let id = state.cards[k].id.clone();
        close(state);
        return Some(id);
    }
    None
}

fn open(state: &mut State, cards: Vec<Card>) {
    // the tabs: all, then each racer's cards (in the game's order)
    let mut tabs: Vec<(String, Vec<usize>)> = vec![("All".into(), (0..cards.len()).collect())];
    for (k, c) in cards.iter().enumerate() {
        match tabs.iter_mut().skip(1).find(|(name, _)| *name == c.racer) {
            Some((_, list)) => list.push(k),
            None => tabs.push((c.racer.clone(), vec![k])),
        }
    }
    // the same tab and card framed as when it closed, when the cards are the same
    let same = state.cards.len() == cards.len() && state.cards.iter().zip(&cards).all(|(a, b)| a.id == b.id);
    if !same {
        state.tab = 0;
        state.focus = vec![0; tabs.len()];
        state.scroll = vec![0; tabs.len()];
    }
    state.cards = cards;
    state.tabs = tabs;
    state.open = true;
    state.message = None;
    OPEN.store(true, Ordering::Relaxed);
    dirty();
}

fn close(state: &mut State) {
    state.open = false;
    OPEN.store(false, Ordering::Relaxed);
    RELEASE.store(true, Ordering::Relaxed);
    dirty();
}

fn move_focus(state: &mut State, dx: isize, dy: isize) {
    let Some((_, cards)) = state.tabs.get(state.tab) else { return };
    let n = cards.len();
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

fn frame(w: i32, h: i32, fresh: bool) -> Frame {
    if !OPEN.load(Ordering::Relaxed) {
        return Frame::Hidden;
    }
    if !DIRTY.swap(false, Ordering::Relaxed) && !fresh {
        return Frame::Unchanged;
    }
    let s = ((h as f32 / 600.0).round()).max(1.0);
    let mut c = Canvas::new(w, h, s);
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return Frame::Hidden };
    c.fill_rect(0.0, 0.0, w as f32, h as f32, look::SHADE);
    binder(&mut c, state, (0.0, 0.0), (w as f32, h as f32), s);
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

/// A card drawn from its data: the rarity's frame, the racer, the rarity large, the stars, the
/// suit's id, scanned or not.
fn card_face(c: &mut Canvas, card: &Card, a: (f32, f32), b: (f32, f32), s: f32) {
    let (_, color) = rarity(card.rarity);
    let w = b.0 - a.0;
    let font = c.font;
    c.frame(a, b, px(s, 4.0), look::TILE, color, s);
    // the band at the top: the racer
    let band = (font * 1.6).min((b.1 - a.1) * 0.22);
    c.fill_rect(a.0 + px(s, 2.0), a.1 + px(s, 2.0), b.0 - px(s, 2.0), a.1 + band, look::alpha(color, 0.25));
    let racer = c.fitted(&card.racer, w - px(s, 8.0));
    let rw = c.measure(&racer);
    c.write(a.0 + ((w - rw) / 2.0).floor(), a.1 + ((band - font) / 2.0).floor() + px(s, 1.0), look::INK, &racer);
    // the suit's own code, large, in the middle (the cards of one racer differ by it; their
    // rarity is the game's, N for every suit of this build: in the frame's colour and the side)
    let code = suit_code(&card.id);
    let mut big = (font * 2.0).max(font);
    while big > font && c.measure_at(code, big) > w - px(s, 10.0) {
        big -= font;
    }
    let nw = c.measure_at(code, big);
    let mid = a.1 + (b.1 - a.1) * 0.45;
    c.write_at(a.0 + ((w - nw) / 2.0).floor(), (mid - big / 2.0).floor(), color, code, big);
    // the stars: small diamonds under it
    let stars = usize::from(card.stars.min(6));
    if stars > 0 {
        let d = (font * 0.55).floor().max(2.0);
        let gap = (d * 0.6).floor();
        let total = stars as f32 * d + (stars as f32 - 1.0) * gap;
        let y = (mid + big / 2.0 + px(s, 3.0)).floor();
        for k in 0..stars {
            let x = a.0 + ((w - total) / 2.0).floor() + k as f32 * (d + gap);
            c.frame((x, y), (x + d, y + d), (d / 2.0).floor(), look::alpha(look::INK, 0.85), 0, 1.0);
        }
    }
    // the suit's id at the bottom, scanned or not
    let id = c.fitted(&card.id, w - px(s, 8.0));
    let iw = c.measure(&id);
    let iy = b.1 - font - px(s, 5.0);
    c.write(a.0 + ((w - iw) / 2.0).floor(), iy, look::FAINT, &id);
    if card.scanned {
        let label = "SCANNED";
        let lw = c.measure(label) + px(s, 8.0);
        let (lx, ly) = (a.0 + ((w - lw) / 2.0).floor(), iy - font - px(s, 8.0));
        c.frame((lx, ly), (lx + lw, ly + font + px(s, 4.0)), px(s, 2.0), look::ACTION, 0, 1.0);
        c.write(lx + px(s, 4.0), ly + px(s, 2.0), look::ON_ACTION, label);
    }
}

fn binder(c: &mut Canvas, state: &mut State, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let m = px(s, 8.0).max(((b.0 - a.0).min(b.1 - a.1) * 0.03).floor());
    let (ax, ay, bx, by) = (a.0 + m, a.1 + m, b.0 - m, b.1 - m);
    c.frame((ax, ay), (bx, by), px(s, 6.0), look::FRAME, look::OUTLINE, 1.0);
    let pad = px(s, 10.0);
    let (x0, x1) = (ax + pad, bx - pad);
    let mut y = ay + pad;

    // the head: the title, how many are scanned
    let tw = c.spaced(x0, y + px(s, 2.0), look::TITLE, "RACER CARDS", px(s, 1.5));
    let scanned = state.cards.iter().filter(|c| c.scanned).count();
    let note = format!("{} of {} scanned: a scanned card's suit is chosen and unlocked", scanned, state.cards.len());
    let note = c.fitted(&note, x1 - x0 - tw - px(s, 14.0));
    c.write(x0 + tw + px(s, 14.0), y + px(s, 2.0), look::FAINT, &note);
    y += font + px(s, 10.0);

    // the tabs
    let tab_h = font + px(s, 8.0);
    let mut tx = x0;
    for (k, (name, cards)) in state.tabs.iter().enumerate() {
        let count = cards.len().to_string();
        let tw = c.measure(name) + c.measure(&count) + px(s, 20.0);
        if tx + tw > x1 {
            break;
        }
        let on = k == state.tab;
        c.frame((tx, y), (tx + tw, y + tab_h), px(s, 4.0), if on { look::alpha(look::ACTION, 0.16) } else { 0 }, if on { look::ACTION } else { look::LINE }, 1.0);
        c.write(tx + px(s, 7.0), y + (tab_h - font) / 2.0, if on { look::INK } else { look::DIM }, name);
        let cw = c.measure(&count);
        c.write(tx + tw - px(s, 7.0) - cw, y + (tab_h - font) / 2.0, if on { look::ACTION } else { look::FAINT }, &count);
        tx += tw + px(s, 3.0);
    }
    y += tab_h + px(s, 8.0);

    // the foot: a message, else the keys
    let foot_h = font + px(s, 4.0);
    let foot_y = by - pad - foot_h;
    c.fill_rect(ax + 1.0, foot_y - px(s, 6.0), bx - 1.0, foot_y - px(s, 5.0), look::LINE);
    if let Some((text, _)) = &state.message {
        let text = c.fitted(text, x1 - x0);
        c.write(x0, foot_y + px(s, 2.0), look::ACCENT, &text);
    } else {
        let mut kx = x0;
        let scan = if state.ready { "scan" } else { "scan (racer selection screen)" };
        for (key, what) in [
            ("Wheel / Stick / Arrows", "move"),
            ("A / Space / Start", scan),
            ("X", "next racer"),
            ("B / Shift / F4", "close"),
        ] {
            if kx + c.measure(key) + c.measure(what) + px(s, 20.0) > x1 {
                break;
            }
            kx += key_hint(c, kx, foot_y, key, what, s);
        }
    }

    // the body: the cards, at the side the one under the frame
    let side_w = ((x1 - x0) * 0.24).clamp(px(s, 100.0), px(s, 300.0)).floor();
    let body_bottom = foot_y - px(s, 12.0);
    grid(c, state, (x0 + px(s, 4.0), y + px(s, 4.0)), (x1 - side_w - px(s, 12.0), body_bottom), s);
    c.fill_rect(x1 - side_w - px(s, 6.0), y, x1 - side_w - px(s, 5.0), body_bottom, look::LINE);
    side_panel(c, state, (x1 - side_w, y + px(s, 4.0)), (x1, body_bottom), s);
}

fn grid(c: &mut Canvas, state: &mut State, a: (f32, f32), b: (f32, f32), s: f32) {
    let tab = state.tab;
    let Some((_, cards)) = state.tabs.get(tab) else { return };
    let n = cards.len();
    let gap = px(s, 8.0);
    let min_tile = px(s, 96.0);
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
        c.write(a.0, a.1, look::DIM, "No cards: the game's racer list is not loaded yet");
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
        let card = &state.cards[state.tabs[tab].1[k]];
        let cx = a.0 + col as f32 * (col_w + gap) + ((col_w - tw) / 2.0).floor();
        let ta = (cx, a.1 + r as f32 * row_h);
        let tb = (ta.0 + tw, ta.1 + th);
        card_face(c, card, ta, tb, s);
        if k == f {
            c.frame((ta.0 - px(s, 3.0), ta.1 - px(s, 3.0)), (tb.0 + px(s, 3.0), tb.1 + px(s, 3.0)), px(s, 6.0), 0, look::ACCENT, 2.0 * s);
        }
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
    let Some(&k) = state.tabs.get(state.tab).and_then(|(_, cards)| cards.get(state.focus[state.tab])) else { return };
    let card = &state.cards[k];
    let ph = ((b.1 - a.1) * 0.7).min(w * CARD_ASPECT).floor();
    let pw = (ph / CARD_ASPECT).floor();
    let pa = (a.0 + ((w - pw) / 2.0).floor(), a.1);
    card_face(c, card, pa, (pa.0 + pw, pa.1 + ph), s);
    let mut y = a.1 + ph + px(s, 8.0);
    let (name, color) = rarity(card.rarity);
    let lines = [
        (card.racer.clone(), look::INK),
        (format!("{name} card, {} star{}", card.stars, if card.stars == 1 { "" } else { "s" }), color),
        (format!("Suit {}", card.id), look::DIM),
        (if card.scanned { "Scanned: its suit is unlocked".to_string() } else { "Not scanned yet".to_string() }, if card.scanned { look::ACTION } else { look::FAINT }),
    ];
    for (line, color) in lines {
        if y + font > b.1 {
            break;
        }
        let line = c.fitted(&line, w);
        c.write(a.0, y, color, &line);
        y += font + px(s, 3.0);
    }
}
