//! Dino King Battle's card binders: one per player, drawn over the game (`overlay_d3d8`), in
//! place of the cabinet's camera card reader.
//!
//! The `card` button opens the player's binder (the game gets none of that player's buttons
//! while it is open): the game's 39 cards (18 dinosaurs, 21 skills) in tabs (all, dinosaurs,
//! skills, scissors, rock, paper), the card under the frame large at the side. Blue scans it
//! (the binder closes; the game takes it during its card scan, each player's in turn), yellow
//! the next tab, red or `card` again closes it. Both players' binders can be open together
//! (each takes half the screen).
//!
//! The cards are the game's databases (`Data\DB\DinoDB.txt`, `SkillDB.txt`, in their order:
//! the developer scan keys' numbers), their English names the game's name textures
//! (`Data\interface\Sprite\dino_name01.tga`). The dinosaurs' pictures are the game's
//! (`Sprite\dino_NN.jpg`), the skills' its emblems of the three hands
//! (`3d\scan\mark_y/b/r.tga`: yellow scissors, blue rock, red paper).

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use wal_payload_common::card_ui::pictures::{self, Art};
use wal_payload_common::card_ui::{Canvas, look};
use wal_payload_common::overlay_d3d8::{self, Frame};
use wal_protocol::{StickState, button};

/// A trading card's height over its width.
const CARD_ASPECT: f32 = 1.4;
/// The scanned card's badge stays this long.
const BADGE: Duration = Duration::from_secs(3);
const REPEAT_DELAY: Duration = Duration::from_millis(350);
const REPEAT: Duration = Duration::from_millis(80);

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Hand {
    Scissors,
    Rock,
    Paper,
}

impl Hand {
    fn name(self) -> &'static str {
        match self {
            Hand::Scissors => "Scissors",
            Hand::Rock => "Rock",
            Hand::Paper => "Paper",
        }
    }

    /// The game's colour of the hand (its buttons, its emblems).
    fn color(self) -> u32 {
        match self {
            Hand::Scissors => 0xFFE8C02A,
            Hand::Rock => 0xFF3E8EE8,
            Hand::Paper => 0xFFE0483A,
        }
    }

    fn emblem(self) -> &'static str {
        match self {
            Hand::Scissors => "mark_y.tga",
            Hand::Rock => "mark_b.tga",
            Hand::Paper => "mark_r.tga",
        }
    }
}

use Hand::{Paper, Rock, Scissors};

/// The dinosaur cards (`DinoDB.txt`): name, hand, power.
const DINOS: [(&str, Hand, u32); 18] = [
    ("Tyrannosaurus", Scissors, 1000),
    ("Dilophosaurus", Scissors, 600),
    ("Centrosaurus", Paper, 600),
    ("Stegosaurus", Rock, 800),
    ("Styracosaurus", Paper, 600),
    ("Utahraptor", Scissors, 600),
    ("Spinosaurus", Scissors, 800),
    ("Ankylosaurus", Rock, 900),
    ("Albertosaurus", Scissors, 700),
    ("Saichania", Rock, 500),
    ("Euoplocephalus", Rock, 700),
    ("Ceratosaurus", Scissors, 500),
    ("Chasmosaurus", Paper, 500),
    ("Kentrosaurus", Rock, 600),
    ("Huayangosaurus", Rock, 500),
    ("Triceratops", Paper, 1000),
    ("Pachyrhinosaurus", Paper, 500),
    ("Pentaceratops", Paper, 900),
];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// An attack of this power.
    Attack(u32),
    /// A helper card (`T`).
    Support,
    /// A super skill (`S`).
    Super,
}

/// The skill cards (`SkillDB.txt`): name, hand, kind.
const SKILLS: [(&str, Hand, Kind); 21] = [
    ("Shake Big Suplex", Scissors, Kind::Attack(100)),
    ("Running Power Slam", Scissors, Kind::Attack(250)),
    ("Giant Choke Slam", Scissors, Kind::Attack(400)),
    ("Dino Rush", Scissors, Kind::Attack(400)),
    ("Defense Helper", Scissors, Kind::Support),
    ("Hurry Up", Scissors, Kind::Support),
    ("Big Tail Smash", Rock, Kind::Attack(100)),
    ("Double Spear", Rock, Kind::Attack(250)),
    ("Moonsault Splash", Rock, Kind::Attack(400)),
    ("Power Spear", Rock, Kind::Attack(400)),
    ("Break The Finish", Rock, Kind::Support),
    ("Counter Blow", Rock, Kind::Support),
    ("Air Slam", Paper, Kind::Attack(100)),
    ("Flying Piledriver", Paper, Kind::Attack(250)),
    ("Piston Hitting Throw", Paper, Kind::Attack(400)),
    ("Dino Throw", Paper, Kind::Attack(400)),
    ("Power Down", Paper, Kind::Support),
    ("Healing", Paper, Kind::Support),
    ("Super Dino Rush", Scissors, Kind::Super),
    ("Super Power Spear", Rock, Kind::Super),
    ("Super Dino Throw", Paper, Kind::Super),
];

const CARDS: usize = DINOS.len() + SKILLS.len();

/// A card of the binder: dinosaurs first (0..18), then skills.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Card {
    Dino(u32),
    Skill(u32),
}

fn card(k: usize) -> Card {
    if k < DINOS.len() { Card::Dino(k as u32) } else { Card::Skill((k - DINOS.len()) as u32) }
}

fn name(k: usize) -> &'static str {
    match card(k) {
        Card::Dino(d) => DINOS[d as usize].0,
        Card::Skill(s) => SKILLS[s as usize].0,
    }
}

fn hand(k: usize) -> Hand {
    match card(k) {
        Card::Dino(d) => DINOS[d as usize].1,
        Card::Skill(s) => SKILLS[s as usize].1,
    }
}

/// The card's line under its name: its kind and strength.
fn detail(k: usize) -> String {
    match card(k) {
        Card::Dino(d) => format!("Dinosaur  Power {}", DINOS[d as usize].2),
        Card::Skill(s) => match SKILLS[s as usize].2 {
            Kind::Attack(p) => format!("Skill  Attack {p}"),
            Kind::Support => "Skill  Support".to_string(),
            Kind::Super => "Skill  Super".to_string(),
        },
    }
}

struct Tab {
    name: &'static str,
    cards: Vec<usize>,
}

fn make_tabs() -> Vec<Tab> {
    let of = |h: Hand| (0..CARDS).filter(|&k| hand(k) == h).collect();
    vec![
        Tab { name: "All", cards: (0..CARDS).collect() },
        Tab { name: "Dinosaurs", cards: (0..DINOS.len()).collect() },
        Tab { name: "Skills", cards: (DINOS.len()..CARDS).collect() },
        Tab { name: "Scissors", cards: of(Scissors) },
        Tab { name: "Rock", cards: of(Rock) },
        Tab { name: "Paper", cards: of(Paper) },
    ]
}

struct Player {
    open: bool,
    tab: usize,
    focus: Vec<usize>,
    scroll: Vec<usize>,
    cols: usize,
    held: u32,
    /// The binder actions' buttons held (scan, tab, close).
    actions: [bool; 3],
    moved: Instant,
    /// The last card scanned.
    last: Option<usize>,
    badge_until: Option<Instant>,
}

struct State {
    players: [Player; 2],
    tabs: Vec<Tab>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static DIRTY: AtomicBool = AtomicBool::new(true);

fn dirty() {
    DIRTY.store(true, Ordering::Relaxed);
}

fn data_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)).unwrap_or_default().join("Data").join("interface")
}

pub(crate) fn init() {
    let tabs = make_tabs();
    let n = tabs.len();
    let player = || Player {
        open: false,
        tab: 0,
        focus: vec![0; n],
        scroll: vec![0; n],
        cols: 6,
        held: 0,
        actions: [false; 3],
        moved: Instant::now(),
        last: None,
        badge_until: None,
    };
    *STATE.lock().unwrap() = Some(State { players: [player(), player()], tabs });
    pictures::on_ready(dirty);
    overlay_d3d8::set(frame);
}

// ── input ───────────────────────────────────────────────────────────────────────────────────

/// One step of player `i`'s binder: `stick` its virtual stick, `actions` its scan / tab / close
/// buttons (blue, yellow, red). Returns whether the binder is open (the game gets none of the
/// player's buttons), and the card to scan.
pub(crate) fn step(i: usize, stick: &StickState, actions: [bool; 3], now: Instant) -> (bool, Option<Card>) {
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return (false, None) };
    if state.players[i].badge_until.is_some_and(|t| now >= t) {
        state.players[i].badge_until = None;
        dirty();
    }
    let p = &mut state.players[i];
    let pressed = stick.buttons & !p.held;
    p.held = stick.buttons;
    let hit: Vec<bool> = (0..3).map(|k| actions[k] && !p.actions[k]).collect();
    p.actions = actions;
    if pressed & button::CARD != 0 {
        p.open = !p.open;
        dirty();
        return (true, None);
    }
    if !p.open {
        return (false, None);
    }
    const DIRECTIONS: [(u32, isize, isize); 4] = [(button::UP, 0, -1), (button::DOWN, 0, 1), (button::LEFT, -1, 0), (button::RIGHT, 1, 0)];
    for (b, dx, dy) in DIRECTIONS {
        let p = &mut state.players[i];
        let repeat = stick.pressed(b) && now.duration_since(p.moved) >= REPEAT_DELAY;
        if pressed & b != 0 || repeat {
            move_focus(state, i, dx, dy);
            let p = &mut state.players[i];
            p.moved = if pressed & b != 0 { now } else { now - REPEAT_DELAY + REPEAT };
            dirty();
        }
    }
    let p = &mut state.players[i];
    if hit[1] {
        p.tab = (p.tab + 1) % state.tabs.len();
        dirty();
    }
    if hit[2] {
        p.open = false;
        dirty();
    }
    if hit[0]
        && let Some(&k) = state.tabs[p.tab].cards.get(p.focus[p.tab])
    {
        p.last = Some(k);
        p.badge_until = Some(now + BADGE);
        p.open = false;
        dirty();
        return (true, Some(card(k)));
    }
    (true, None)
}

fn move_focus(state: &mut State, i: usize, dx: isize, dy: isize) {
    let p = &mut state.players[i];
    let n = state.tabs[p.tab].cards.len();
    if n == 0 {
        return;
    }
    let cols = p.cols.max(1) as isize;
    let f = p.focus[p.tab] as isize;
    let to = f + dx + dy * cols;
    let to = if dy > 0 && to >= n as isize && f / cols < (n as isize - 1) / cols { n as isize - 1 } else { to };
    if (0..n as isize).contains(&to) {
        p.focus[p.tab] = to as usize;
    }
}

// ── drawing ─────────────────────────────────────────────────────────────────────────────────

/// The overlay's frame for a `w` x `h` back buffer.
fn frame(w: i32, h: i32, fresh: bool) -> Frame {
    let visible = STATE.lock().unwrap().as_ref().is_some_and(|s| s.players.iter().any(|p| p.open || p.badge_until.is_some()));
    if !visible {
        return Frame::Hidden;
    }
    if !DIRTY.swap(false, Ordering::Relaxed) && !fresh {
        return Frame::Unchanged;
    }
    Frame::Pixels(canvas(w, h).bgra())
}

fn px(scale: f32, points: f32) -> f32 {
    (points * scale).round()
}

fn canvas(w: i32, h: i32) -> Canvas {
    let s = ((h as f32 / 600.0).round()).max(1.0);
    let mut c = Canvas::new(w, h, s);
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return c };
    for i in 0..2 {
        if !state.players[i].open && state.players[i].badge_until.is_some() {
            badge(&mut c, state, i, w as f32, h as f32, s);
        }
    }
    let open: Vec<usize> = (0..2).filter(|&i| state.players[i].open).collect();
    if !open.is_empty() {
        c.fill_rect(0.0, 0.0, w as f32, h as f32, look::SHADE);
    }
    let halves = open.len() == 2;
    for &i in &open {
        let (x0, x1) = match (halves, i) {
            (false, _) => (0.0, w as f32),
            (true, 0) => (0.0, (w / 2) as f32),
            (true, _) => ((w / 2) as f32, w as f32),
        };
        binder(&mut c, state, i, (x0, 0.0), (x1, h as f32), s);
    }
    c
}

/// A picture of the game's data stretched over the box; `missing` drawn while it loads.
fn picture(c: &mut Canvas, path: PathBuf, a: (f32, f32), b: (f32, f32)) -> bool {
    let (w, h) = ((b.0 - a.0).round().max(1.0) as u32, (b.1 - a.1).round().max(1.0) as u32);
    match pictures::get(&path, w, h) {
        Art::Ready(p) => {
            c.picture(&p, a.0, a.1, w as f32, h as f32, 1.0);
            true
        }
        _ => false,
    }
}

/// A card: its hand's colour around; a dinosaur's picture over its hand's emblem, a skill's
/// emblem, with its kind.
fn card_face(c: &mut Canvas, k: usize, a: (f32, f32), b: (f32, f32), s: f32) {
    let h = hand(k);
    let (w, ht) = (b.0 - a.0, b.1 - a.1);
    c.frame(a, b, px(s, 4.0), look::TILE, h.color(), 2.0 * s);
    let inset = px(s, 3.0).max((w * 0.05).floor());
    let side = (w - 2.0 * inset).floor();
    let pa = (a.0 + inset, a.1 + inset);
    let pb = (pa.0 + side, pa.1 + side);
    let emblem = data_dir().join("3d").join("scan").join(h.emblem());
    match card(k) {
        Card::Dino(d) => {
            let path = data_dir().join("Sprite").join(format!("dino_{d:02}.jpg"));
            if !picture(c, path, pa, pb) {
                c.fill_rect(pa.0, pa.1, pb.0, pb.1, 0xFF000000);
            }
            // the hand's emblem in the strip below
            let e = (ht - side - 2.0 * inset).min(side * 0.4).floor();
            if e > 4.0 {
                let ex = a.0 + (w - e) / 2.0;
                picture(c, emblem, (ex, pb.1 + (b.1 - pb.1 - e) / 2.0), (ex + e, pb.1 + (b.1 - pb.1 + e) / 2.0));
            }
        }
        Card::Skill(sk) => {
            if !picture(c, emblem, pa, pb) {
                c.frame(pa, pb, side / 2.0, 0, h.color(), 2.0 * s);
            }
            let label = match SKILLS[sk as usize].2 {
                Kind::Attack(p) => p.to_string(),
                Kind::Support => "SUPPORT".to_string(),
                Kind::Super => "SUPER".to_string(),
            };
            let label = c.fitted(&label, w - 2.0 * inset);
            let lw = c.measure(&label);
            let y = pb.1 + ((b.1 - pb.1 - c.font) / 2.0).max(0.0);
            if y + c.font <= b.1 {
                c.write(a.0 + (w - lw) / 2.0, y, h.color(), &label);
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

fn binder(c: &mut Canvas, state: &mut State, i: usize, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let m = px(s, 8.0).max(((b.0 - a.0).min(b.1 - a.1) * 0.02).floor());
    let (ax, ay, bx, by) = (a.0 + m, a.1 + m, b.0 - m, b.1 - m);
    c.frame((ax, ay), (bx, by), px(s, 6.0), look::FRAME, look::OUTLINE, 1.0);
    let pad = px(s, 10.0);
    let (x0, x1) = (ax + pad, bx - pad);
    let mut y = ay + pad;

    // the head: the title, the player
    let tw = c.spaced(x0, y + px(s, 2.0), look::TITLE, "CARD BINDER", px(s, 1.5));
    c.write(x0 + tw + px(s, 10.0), y + px(s, 2.0), look::FAINT, &format!("Player {}", i + 1));
    y += font + px(s, 10.0);

    // the tabs (yellow: the next one)
    let tab_h = font + px(s, 8.0);
    let mut tx = x0;
    let p = &state.players[i];
    for (k, tab) in state.tabs.iter().enumerate() {
        let count = tab.cards.len().to_string();
        let tw = c.measure(tab.name) + c.measure(&count) + px(s, 20.0);
        if tx + tw > x1 {
            break;
        }
        let on = k == p.tab;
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
    for (key, what) in [("Stick", "move"), ("Blue", "scan"), ("Yellow", "tab"), ("Red", "close")] {
        if kx + c.measure(key) + c.measure(what) + px(s, 20.0) > x1 {
            break;
        }
        kx += key_hint(c, kx, foot_y, key, what, s);
    }

    // the body: the cards, at the side the one under the frame
    let side_w = ((x1 - x0) * 0.3).clamp(px(s, 100.0), px(s, 360.0)).floor();
    let body_bottom = foot_y - px(s, 12.0);
    grid(c, state, i, (x0 + px(s, 4.0), y + px(s, 4.0)), (x1 - side_w - px(s, 12.0), body_bottom), s);
    c.fill_rect(x1 - side_w - px(s, 6.0), y, x1 - side_w - px(s, 5.0), body_bottom, look::LINE);
    side_panel(c, state, i, (x1 - side_w, y + px(s, 4.0)), (x1, body_bottom), s);
}

fn grid(c: &mut Canvas, state: &mut State, i: usize, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let p = &mut state.players[i];
    let tab = p.tab;
    let list = &state.tabs[tab].cards;
    let n = list.len();
    let gap = px(s, 6.0);
    let min_tile = px(s, 58.0);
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
    p.cols = cols;
    if n == 0 {
        return;
    }
    let f = p.focus[tab].min(n - 1);
    p.focus[tab] = f;
    let row = f / cols;
    let scroll = &mut p.scroll[tab];
    if row < *scroll {
        *scroll = row;
    }
    if row >= *scroll + rows {
        *scroll = row + 1 - rows;
    }
    let first = *scroll;
    let col_w = ((w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
    for k in first * cols..((first + rows) * cols).min(n) {
        let (r, col) = (k / cols - first, k % cols);
        let card = list[k];
        let cx = a.0 + col as f32 * (col_w + gap) + ((col_w - tw) / 2.0).floor();
        let ta = (cx, a.1 + r as f32 * row_h);
        let tb = (ta.0 + tw, ta.1 + th);
        card_face(c, card, ta, tb, s);
        if Some(card) == p.last {
            c.frame((ta.0 + 1.0, ta.1 + 1.0), (tb.0 - 1.0, tb.1 - 1.0), px(s, 4.0), 0, look::ACTION, 1.0);
        }
        if k == f {
            c.frame((ta.0 - px(s, 3.0), ta.1 - px(s, 3.0)), (tb.0 + px(s, 3.0), tb.1 + px(s, 3.0)), px(s, 5.0), 0, look::ACCENT, 2.0 * s);
        }
        let label = c.fitted(name(card), col_w + gap);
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

fn side_panel(c: &mut Canvas, state: &State, i: usize, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let w = b.0 - a.0;
    let mut y = a.1;
    let p = &state.players[i];
    let Some(&k) = state.tabs[p.tab].cards.get(p.focus[p.tab]) else { return };
    let ph = ((b.1 - a.1) * 0.58).min(w * CARD_ASPECT).floor();
    let pw = (ph / CARD_ASPECT).floor();
    let pa = (a.0 + ((w - pw) / 2.0).floor(), y);
    card_face(c, k, pa, (pa.0 + pw, pa.1 + ph), s);
    y += ph + px(s, 6.0);
    for line in c.wrap(name(k), w).into_iter().take(2) {
        c.write(a.0, y, look::INK, &line);
        y += font + px(s, 1.0);
    }
    y += px(s, 2.0);
    let h = hand(k);
    for (line, color) in [(detail(k), look::FAINT), (format!("{} ({})", h.name(), ["yellow", "blue", "red"][h as usize]), h.color())] {
        if y + font > b.1 {
            break;
        }
        let line = c.fitted(&line, w);
        c.write(a.0, y, color, &line);
        y += font + px(s, 2.0);
    }
    if Some(k) == p.last && y + font <= b.1 {
        c.write(a.0, y + px(s, 3.0), look::ACTION, "Last scanned");
    }
}

/// The scanned card: a small panel at the player's side.
fn badge(c: &mut Canvas, state: &State, i: usize, w: f32, h: f32, s: f32) {
    let font = c.font;
    let Some(k) = state.players[i].last else { return };
    let ch = (h * 0.2).round().max(px(s, 56.0));
    let cw = (ch / CARD_ASPECT).round();
    let pad = px(s, 6.0);
    let text_w = px(s, 140.0);
    let (bw, bh) = (pad + cw + pad + text_w + pad, pad + ch + pad);
    let x = if i == 0 { px(s, 8.0) } else { w - bw - px(s, 8.0) };
    let y = h - bh - px(s, 8.0);
    c.frame((x, y), (x + bw, y + bh), px(s, 5.0), look::FRAME, look::ACTION, 1.0);
    card_face(c, k, (x + pad, y + pad), (x + pad + cw, y + pad + ch), s);
    let tx = x + pad + cw + pad;
    let mut ty = y + pad;
    c.spaced(tx, ty, look::TITLE, &format!("P{}", i + 1), px(s, 1.5));
    ty += font + px(s, 3.0);
    for line in c.wrap(name(k), text_w).into_iter().take(2) {
        c.write(tx, ty, look::INK, &line);
        ty += font + px(s, 1.0);
    }
    c.write(tx, ty + px(s, 3.0), look::ACTION, "Scanned");
}
