//! Monster Retsuden Oreca Battle's and Otoca D'or's card binder, drawn over the game's picture
//! (`screenshot::set_overlay`) in the look of the other games' binders (`card_ui`), in place of
//! the cards shown to the cabinet's camera.
//!
//! Otoca D'or's tabs: the cards the game printed and the six dolls' cards (a fresh doll in its
//! starting outfit, as the cards sold beside the cabinet: the server knows none, the game plays
//! it from its code).
//!
//! `card` opens it: the tabs are the cards the game printed (their
//! pictures, `printer\card-NNNN.bmp`, and codes, `.qr`) and the monster cards of each series (a
//! fresh card of the monster, made by the game). The stick (d-pad, arrows) moves the frame,
//! start or b8 shows the card to the camera (the binder closes; the game reads it on its scan
//! screens), b1 / b2 the previous / next tab, `card` again or b3 closes it. While it is open
//! the game gets no buttons (`kep_io`).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wal_payload_common::card_ui::{Canvas, Picture, look, scaled};
use wal_payload_common::d3d9_quads::{Image, draw_over, lost, quad, release, state_block, texture};
use wal_payload_common::{log, screenshot};
use wal_protocol::button;

use crate::kep_cards::{self, Monster};

type P = *mut c_void;

/// A printed card, upright (the printer's picture is turned a quarter).
const CARD_W: f32 = 712.0;
const CARD_H: f32 = 1072.0;
const CARD_ASPECT: f32 = CARD_H / CARD_W;
const BADGE: Duration = Duration::from_secs(3);
const REPEAT_DELAY: Duration = Duration::from_millis(350);
const REPEAT: Duration = Duration::from_millis(80);
/// The stars' colours (1-8).
const STAR_COLORS: [u32; 8] = [0xFF8FA0B0, 0xFF6CC040, 0xFF4FB0C0, 0xFF7F86E8, 0xFFA050D8, 0xFFE0A030, 0xFFE06040, 0xFFF0D050];

#[derive(Clone)]
enum Kind {
    /// Its files' path without extension.
    Printed(String),
    Monster(Monster),
    /// Otoca D'or: a fresh card of a doll (dolldata.csv).
    Doll(u32),
    /// Otoca D'or's rival card (rivalcard_basedata.csv's id).
    Rival(u32),
}

#[derive(Clone)]
struct Card {
    kind: Kind,
    name: String,
    info: String,
    color: u32,
}

struct Tab {
    name: String,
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
    badge: Option<(Instant, String)>,
    size: (u32, u32),
    pictures: HashMap<usize, Option<Arc<Picture>>>,
    sized: HashMap<(usize, u32, u32), Arc<Picture>>,
    res: Option<Res>,
}

struct Res {
    device: usize,
    overlay: P,
    states: P,
}

unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static DIRTY: AtomicBool = AtomicBool::new(true);
static OPEN: AtomicBool = AtomicBool::new(false);

fn dirty() {
    DIRTY.store(true, Ordering::Relaxed);
}

/// Whether the binder is open (the game gets no buttons).
pub fn open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// The cards printed so far (`printer\card-NNNN.qr`), the newest first.
fn printed() -> Vec<Card> {
    let mut names: Vec<String> = std::fs::read_dir(kep_cards::DIR)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".qr")).map(|n| format!("{}\\{n}", kep_cards::DIR)))
        .collect();
    names.sort();
    names.reverse();
    names
        .into_iter()
        .map(|n| {
            let short = n.rsplit('\\').next().unwrap_or(&n).to_string();
            Card { kind: Kind::Printed(n), name: short, info: "Printed card".into(), color: look::ACCENT }
        })
        .collect()
}

fn monster_card(m: Monster) -> Card {
    let stars = m.stars.clamp(1, 8);
    Card {
        name: m.number.clone(),
        info: format!("{}  {}", m.number, "*".repeat(stars as usize)),
        color: STAR_COLORS[stars as usize - 1],
        kind: Kind::Monster(m),
    }
}

/// The cards and tabs: printed, then each series' monsters.
fn build(monsters: &[Monster]) -> (Vec<Card>, Vec<Tab>) {
    let mut cards = printed();
    let mut tabs = vec![Tab { name: "Printed".into(), cards: (0..cards.len()).collect() }];
    let mut series: Vec<String> = Vec::new();
    for m in monsters {
        let s = if m.series().starts_with("OB0") { m.series().to_string() } else { "Other".to_string() };
        if !series.contains(&s) {
            series.push(s);
        }
    }
    series.sort_by_key(|s| (s == "Other", s.clone()));
    for s in series {
        let first = cards.len();
        cards.extend(monsters.iter().filter(|m| if s == "Other" { !m.series().starts_with("OB0") } else { m.series() == s }).cloned().map(monster_card));
        let name = s.strip_prefix("OB0").map_or(s.clone(), |n| format!("Series {n}"));
        tabs.push(Tab { name, cards: (first..cards.len()).collect() });
    }
    (cards, tabs)
}

/// Otoca D'or's dolls (dolldata.csv), their names.
const DOLLS: [(u32, &str); 6] = [(1, "Sunny"), (2, "Rose"), (3, "Ai"), (4, "Lyrica"), (5, "Seina"), (6, "Coco")];

/// Otoca D'or's rival cards (rivalcard_basedata.csv, ids 1-37): their names in English, their
/// numbers (series-card).
const RIVALS: [(&str, &str); 37] = [
    ("Little Devil Avarita", "R00-01"),
    ("Angel Prid", "R00-02"),
    ("Apprentice Witch Acidia", "R00-03"),
    ("Little Witch Envy", "R00-04"),
    ("Glico of Candy Land", "R00-05"),
    ("Sexy Djinn Lacria", "R00-06"),
    ("Princess Weste", "R00-07"),
    ("Orihime Chii", "R01-01"),
    ("Spring Spirit Naru", "R01-02"),
    ("Mermaid Tia", "R01-03"),
    ("Pirate Lia", "R01-04"),
    ("Fairy Ficle", "R01-06"),
    ("Automaton Aidi", "R01-07"),
    ("Demon Lord Lucico", "R01-08"),
    ("Summer Little Witch Envy", "R01-05"),
    ("Halloween Little Devil Avarita", "R02-01"),
    ("Vampire Ira", "R02-02"),
    ("Glico of Wagashi Land", "R02-03"),
    ("Fortune Teller Candid", "R02-04"),
    ("Christmas Apprentice Acidia", "R02-05"),
    ("Ice Queen Flores", "R02-06"),
    ("Beloved Demon Lord Lucico", "R02-07"),
    ("Little Demon Lord Lucico", "R00-08"),
    ("Nurse Angel Prid", "R03-01"),
    ("Mysterious Candid", "R03-02"),
    ("Sexy Magician Lacria", "R03-03"),
    ("Automaton Es", "R03-04"),
    ("Archangel Mikako", "R03-05"),
    ("Yomi", "R03-06"),
    ("Ame", "R03-07"),
    ("Ai's Shadow", "R03-08"),
    ("RaV Ira", "R04-01"),
    ("Weaver Star Chii", "R04-02"),
    ("Small White Ficle", "R04-03"),
    ("Easter Queen Weste", "R04-04"),
    ("Phoenix Sole", "R04-05"),
    ("Phoenix Luna", "R04-06"),
];

/// Otoca D'or's cards and tabs: printed, the dolls, the rivals.
fn build_ncg() -> (Vec<Card>, Vec<Tab>) {
    let mut cards = printed();
    let mut tabs = vec![Tab { name: "Printed".into(), cards: (0..cards.len()).collect() }];
    let first = cards.len();
    cards.extend(DOLLS.iter().map(|&(id, name)| Card { kind: Kind::Doll(id), name: name.into(), info: "Doll card".into(), color: STAR_COLORS[id as usize % 8] }));
    tabs.push(Tab { name: "Dolls".into(), cards: (first..cards.len()).collect() });
    let first = cards.len();
    cards.extend(RIVALS.iter().zip(1u32..).map(|(&(name, code), id)| Card { kind: Kind::Rival(id), name: name.into(), info: format!("Rival card {code}"), color: STAR_COLORS[id as usize % 8] }));
    tabs.push(Tab { name: "Rivals".into(), cards: (first..cards.len()).collect() });
    (cards, tabs)
}

pub fn init() {
    let (cards, tabs) = if crate::ncg::active() { build_ncg() } else { build(&kep_cards::monsters()) };
    let n = tabs.len();
    *STATE.lock().unwrap() = Some(State {
        cards,
        tabs,
        open: false,
        tab: 0,
        focus: vec![0; n],
        scroll: vec![0; n],
        cols: 6,
        held: 0,
        moved: Instant::now(),
        last: None,
        badge: None,
        size: (1080, 1920),
        pictures: HashMap::new(),
        sized: HashMap::new(),
        res: None,
    });
    screenshot::set_overlay(draw, reset);
    log!("kep: card binder ready (the card control opens it)");
}

/// The binder opened: the printed cards read again.
fn refresh_printed(state: &mut State) {
    let now = printed();
    let first = state.cards.len();
    let known: Vec<String> = state.cards.iter().filter_map(|c| if let Kind::Printed(n) = &c.kind { Some(n.clone()) } else { None }).collect();
    let fresh: Vec<Card> = now.iter().filter(|c| matches!(&c.kind, Kind::Printed(n) if !known.contains(n))).cloned().collect();
    if fresh.is_empty() {
        return;
    }
    state.cards.extend(fresh);
    let mut order: Vec<usize> = (first..state.cards.len()).collect();
    order.extend(state.tabs[0].cards.iter().copied());
    state.tabs[0].cards = order;
}

// ── input ───────────────────────────────────────────────────────────────────────────────────

fn update(state: &mut State) {
    let now = Instant::now();
    if state.badge.as_ref().is_some_and(|(t, _)| now >= *t) {
        state.badge = None;
        dirty();
    }
    let stick = wal_payload_common::input(0);
    let pressed = stick.buttons & !state.held;
    state.held = stick.buttons;
    if pressed & button::CARD != 0 || (state.open && pressed & button::B3 != 0) {
        state.open = !state.open;
        if state.open {
            refresh_printed(state);
        }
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
    if pressed & (button::START | button::B8) != 0
        && let Some(&k) = state.tabs[state.tab].cards.get(state.focus[state.tab])
    {
        let card = state.cards[k].clone();
        let data = match &card.kind {
            Kind::Printed(name) => std::fs::read_to_string(format!("{name}.qr")).ok().and_then(|s| kep_cards::unhex(&s)),
            Kind::Monster(m) => kep_cards::monster_card(m.code).map(|c| c.to_vec()),
            Kind::Doll(id) => crate::ncg::starter_card(*id),
            Kind::Rival(id) => crate::ncg::rival_card(*id),
        };
        let text = match data {
            Some(data) => {
                log!("kep: card shown: {} ({})", card.name, kep_cards::hex(&data));
                if crate::ncg::active() {
                    crate::ncg::scan(data);
                } else {
                    crate::kep::scan(data);
                }
                state.last = Some(k);
                "Shown to the camera".to_string()
            }
            None => "Not ready (the game is loading)".to_string(),
        };
        state.badge = Some((now + BADGE, text));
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

unsafe fn reset(_dev: P) {
    if let Some(state) = STATE.lock().unwrap().as_mut()
        && let Some(res) = state.res.take()
    {
        unsafe {
            release(res.overlay);
            release(res.states);
        }
    }
    dirty();
}

unsafe fn draw(dev: P, _window: P) -> Option<P> {
    if let Some(state) = STATE.lock().unwrap().as_mut() {
        update(state);
    }
    unsafe { paint(dev) };
    None
}

unsafe fn paint(dev: P) -> Option<()> {
    let mut guard = STATE.lock().unwrap();
    let state = guard.as_mut()?;
    if !state.open && state.badge.is_none() {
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
            state.res = Some(Res { device: dev as usize, overlay: std::ptr::null_mut(), states });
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
        let (overlay, states) = (res.overlay, res.states);
        let mut seen = (cw, ch);
        draw_over(dev, states, |w: u32, h: u32| {
            seen = (w, h);
            if !overlay.is_null() {
                quad(dev, overlay, (0.0, 0.0, w as f32, h as f32));
            }
        });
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
    // (scaled on the short side: the game's picture is portrait)
    let s = (w.min(h) as f32 / 512.0).max(1.0);
    let mut c = Canvas::new(w, h, s);
    if state.open {
        c.fill_rect(0.0, 0.0, w as f32, h as f32, look::SHADE);
        binder(&mut c, state, (0.0, 0.0), (w as f32, h as f32), s);
    } else if state.badge.is_some() {
        badge(&mut c, state, w as f32, h as f32, s);
    }
    c
}

/// A card's picture: a printed card's (turned upright), a monster's art and name.
fn picture(state: &mut State, k: usize) -> Option<Arc<Picture>> {
    if let Some(p) = state.pictures.get(&k) {
        return p.clone();
    }
    let p = match &state.cards[k].kind {
        Kind::Printed(name) => match wal_payload_common::images_d3d11::read_bmp(std::path::Path::new(&format!("{name}.bmp"))) {
            Ok(img) => Some(Arc::new(upright(&img))),
            Err(e) => {
                log!("kep: {e}");
                None
            }
        },
        // (half size; a few kept: 0.76 MB each)
        Kind::Doll(_) | Kind::Rival(_) => None,
        Kind::Monster(m) => {
            let p = crate::kep_art::card(m.code, state.cards[k].color, 0.5).map(Arc::new);
            if state.pictures.len() >= 12
                && let Some(&old) = state.pictures.keys().find(|&&o| matches!(state.cards[o].kind, Kind::Monster(_)))
            {
                state.pictures.remove(&old);
            }
            p
        }
    };
    state.pictures.insert(k, p.clone());
    p
}

/// The printer's picture turned a quarter clockwise (the card upright).
fn upright(img: &wal_payload_common::images_d3d11::Image) -> Picture {
    let (w, h) = (img.w as usize, img.h as usize);
    let mut bgra = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            // (x, y) -> (h - 1 - y, x) in the h x w picture
            let (nx, ny) = (h - 1 - y, x);
            bgra[(ny * h + nx) * 4..][..4].copy_from_slice(&img.bgra[(y * w + x) * 4..][..4]);
        }
    }
    Picture { w: h as u32, h: w as u32, bgra }
}

fn sized(state: &mut State, k: usize, w: u32, h: u32) -> Option<Arc<Picture>> {
    if let Some(p) = state.sized.get(&(k, w, h)) {
        return Some(p.clone());
    }
    let full = picture(state, k)?;
    let p = Arc::new(scaled(&full, w, h));
    state.sized.insert((k, w, h), p.clone());
    Some(p)
}

/// A card: its picture, else its name in its frame.
fn card_face(c: &mut Canvas, state: &mut State, k: usize, a: (f32, f32), b: (f32, f32), s: f32) {
    let (w, h) = ((b.0 - a.0).round().max(1.0) as u32, (b.1 - a.1).round().max(1.0) as u32);
    if let Some(p) = sized(state, k, w, h) {
        c.picture(&p, a.0, a.1, w as f32, h as f32, 1.0);
        return;
    }
    let card = state.cards[k].clone();
    c.frame(a, b, px(s, 4.0), look::TILE, card.color, 2.0 * s);
    let inner = b.0 - a.0 - px(s, 8.0);
    let mut y = a.1 + px(s, 6.0);
    for line in c.wrap(&card.name, inner).into_iter().take(2) {
        if y + c.font > b.1 {
            break;
        }
        c.write(a.0 + px(s, 4.0), y, look::INK, &line);
        y += c.font + px(s, 1.0);
    }
    if let Kind::Monster(m) = &card.kind {
        let stars = "*".repeat(m.stars as usize);
        let line = c.fitted(&stars, inner);
        if y + c.font <= b.1 {
            c.write(a.0 + px(s, 4.0), y, card.color, &line);
        }
    }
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

fn binder(c: &mut Canvas, state: &mut State, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let m = px(s, 8.0).max(((b.0 - a.0).min(b.1 - a.1) * 0.02).floor());
    let (ax, ay, bx, by) = (a.0 + m, a.1 + m, b.0 - m, b.1 - m);
    c.frame((ax, ay), (bx, by), px(s, 6.0), look::FRAME, look::OUTLINE, 1.0);
    let pad = px(s, 10.0);
    let (x0, x1) = (ax + pad, bx - pad);
    let mut y = ay + pad;

    let tw = c.spaced(x0, y + px(s, 2.0), look::TITLE, "CARD BINDER", px(s, 1.5));
    c.write(x0 + tw + px(s, 10.0), y + px(s, 2.0), look::FAINT, if crate::ncg::active() { "Otoca D'or" } else { "Oreca Battle" });
    y += font + px(s, 10.0);

    // the tabs, on as many rows as they need
    let tab_h = font + px(s, 8.0);
    let mut tx = x0;
    for k in 0..state.tabs.len() {
        let (name, count) = (state.tabs[k].name.clone(), state.tabs[k].cards.len().to_string());
        let tw = c.measure(&name) + c.measure(&count) + px(s, 20.0);
        if tx + tw > x1 && tx > x0 {
            tx = x0;
            y += tab_h + px(s, 3.0);
        }
        let on = k == state.tab;
        let color = look::ACTION;
        c.frame((tx, y), (tx + tw, y + tab_h), px(s, 4.0), if on { look::alpha(color, 0.2) } else { 0 }, if on { color } else { look::LINE }, 1.0);
        c.write(tx + px(s, 7.0), y + (tab_h - font) / 2.0, if on { look::INK } else { look::DIM }, &name);
        let cw = c.measure(&count);
        c.write(tx + tw - px(s, 7.0) - cw, y + (tab_h - font) / 2.0, if on { color } else { look::FAINT }, &count);
        tx += tw + px(s, 3.0);
    }
    y += tab_h + px(s, 8.0);

    // the foot: the keys, on as many rows as they need
    let hints = [("D-pad / arrows", "move"), ("Start / A", "show"), ("L1 / R1", "tab"), ("Card (X, F4)", "close")];
    let foot_h = font + px(s, 4.0);
    let mut rows = 1;
    let mut kx = x0;
    for (key, what) in hints {
        let w = c.measure(key) + c.measure(what) + px(s, 28.0);
        if kx + w > x1 && kx > x0 {
            rows += 1;
            kx = x0;
        }
        kx += w;
    }
    let foot_y = by - pad - rows as f32 * (foot_h + px(s, 3.0));
    c.fill_rect(ax + 1.0, foot_y - px(s, 6.0), bx - 1.0, foot_y - px(s, 5.0), look::LINE);
    let (mut kx, mut ky) = (x0, foot_y);
    for (key, what) in hints {
        let w = c.measure(key) + c.measure(what) + px(s, 28.0);
        if kx + w > x1 && kx > x0 {
            kx = x0;
            ky += foot_h + px(s, 3.0);
        }
        kx += key_hint(c, kx, ky, key, what, s);
    }

    // the body: the card under the frame large on top, the cards under it
    let body_bottom = foot_y - px(s, 12.0);
    let top_h = ((body_bottom - y) * 0.32).floor();
    detail(c, state, (x0, y), (x1, y + top_h), s);
    c.fill_rect(x0, y + top_h + px(s, 5.0), x1, y + top_h + px(s, 6.0), look::LINE);
    grid(c, state, (x0 + px(s, 4.0), y + top_h + px(s, 12.0)), (x1, body_bottom), s);
}

fn grid(c: &mut Canvas, state: &mut State, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let tab = state.tab;
    let n = state.tabs[tab].cards.len();
    let gap = px(s, 6.0);
    let min_tile = px(s, 60.0);
    let w = b.0 - a.0 - px(s, 8.0);
    let cols = (((w + gap) / (min_tile + gap)) as usize).max(2);
    let col_w = ((w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
    let th = (col_w * CARD_ASPECT).floor();
    let row_h = th + font + px(s, 4.0) + gap;
    let rows = (((b.1 - a.1 + gap) / row_h) as usize).max(1);
    state.cols = cols;
    if n == 0 {
        c.write(a.0, a.1, look::FAINT, if tab == 0 { "No card printed yet" } else { "No card" });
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
    for k in first * cols..((first + rows) * cols).min(n) {
        let (r, col) = (k / cols - first, k % cols);
        let card = state.tabs[tab].cards[k];
        let ta = (a.0 + col as f32 * (col_w + gap), a.1 + r as f32 * row_h);
        let tb = (ta.0 + col_w, ta.1 + th);
        card_face(c, state, card, ta, tb, s);
        if Some(card) == state.last {
            c.frame((ta.0 + 1.0, ta.1 + 1.0), (tb.0 - 1.0, tb.1 - 1.0), px(s, 4.0), 0, look::ACTION, 1.0);
        }
        if k == f {
            c.frame((ta.0 - px(s, 3.0), ta.1 - px(s, 3.0)), (tb.0 + px(s, 3.0), tb.1 + px(s, 3.0)), px(s, 5.0), 0, look::ACCENT, 2.0 * s);
        }
        let label = c.fitted(&state.cards[card].name, col_w + gap);
        let nw = c.measure(&label);
        c.write(ta.0 + (col_w - nw) / 2.0, tb.1 + px(s, 2.0), if k == f { look::INK } else { look::DIM }, &label);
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

/// The card under the frame: large, its name and kind beside it.
fn detail(c: &mut Canvas, state: &mut State, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let Some(&k) = state.tabs[state.tab].cards.get(state.focus[state.tab]) else { return };
    let ph = (b.1 - a.1).floor();
    let pw = (ph / CARD_ASPECT).floor();
    card_face(c, state, k, a, (a.0 + pw, a.1 + ph), s);
    let card = state.cards[k].clone();
    let (x, w) = (a.0 + pw + px(s, 12.0), b.0 - a.0 - pw - px(s, 12.0));
    let mut y = a.1;
    for line in c.wrap(&card.name, w).into_iter().take(2) {
        c.write(x, y, look::INK, &line);
        y += font + px(s, 2.0);
    }
    for (line, color) in [(card.info.clone(), card.color)] {
        let line = c.fitted(&line, w);
        c.write(x, y, color, &line);
        y += font + px(s, 2.0);
    }
    let note = match card.kind {
        Kind::Printed(_) => "As printed",
        Kind::Monster(_) => "A new card of this monster",
        Kind::Doll(_) => "A new doll in its first outfit",
        Kind::Rival(_) => "Shown after the doll card: this rival to play against",
    };
    for line in c.wrap(note, w).into_iter().take(3) {
        c.write(x, y, look::FAINT, &line);
        y += font + px(s, 2.0);
    }
    if Some(k) == state.last {
        c.write(x, y + px(s, 3.0), look::ACTION, "Last shown");
    }
}

fn badge(c: &mut Canvas, state: &mut State, _w: f32, h: f32, s: f32) {
    let font = c.font;
    let Some((_, text)) = state.badge.clone() else { return };
    let ch = (h * 0.12).round().max(px(s, 56.0));
    let cw = (ch / CARD_ASPECT).round();
    let pad = px(s, 6.0);
    let text_w = px(s, 170.0);
    let (bw, bh) = (pad + cw + pad + text_w + pad, pad + ch + pad);
    let (x, y) = (px(s, 8.0), h - bh - px(s, 8.0));
    c.frame((x, y), (x + bw, y + bh), px(s, 5.0), look::FRAME, look::ACTION, 1.0);
    let tx = x + pad + cw + pad;
    let mut ty = y + pad;
    if let Some(k) = state.last {
        card_face(c, state, k, (x + pad, y + pad), (x + pad + cw, y + pad + ch), s);
        let name = state.cards[k].name.clone();
        for line in c.wrap(&name, text_w).into_iter().take(2) {
            c.write(tx, ty, look::INK, &line);
            ty += font + px(s, 1.0);
        }
    }
    for line in c.wrap(&text, text_w).into_iter().take(2) {
        c.write(tx, ty + px(s, 3.0), look::ACTION, &line);
        ty += font + px(s, 1.0);
    }
}
