//! Injustice Arcade's card binders: one per player, drawn over the game (`injustice_overlay`).
//!
//! The `card` toggle opens the player's binder (the game gets none of that player's buttons
//! while it is open): the printed cards of the card pack in tabs (one card of each of the game's
//! 130 barcodes, each series' cards, the foils), the card under the frame large at the side.
//! A (b5) scans it (the binder closes, the card is held up to the camera for a few seconds),
//! X (b1) turns every card over (front, back), Y (b2) the next tab, B (b6) or `card` closes.
//! Both players' binders can be open together (each takes half the screen).
//!
//! The card pack, optional, sits next to the game (`Binaries\Win32\Cards`): `cards.tsv` (one
//! printed card a line: game card number 1-130, series, `Foil` or empty, rarity, variant,
//! picture name or empty), `front\<picture>.jpg` and `back\<picture>.jpg`. Without it (or for
//! a card without a picture) the card is drawn: its name on the front, its barcode on the
//! back. Each player's last card is kept in `WindowsLoader\cards.txt` (barcode and printing).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use wal_payload_common::card_ui::pictures::{self, Art};
use wal_payload_common::card_ui::{Canvas, look};
use wal_payload_common::log;
use wal_protocol::{StickState, button};

use crate::injustice_cards::{CARDS, code128};

/// A trading card's height over its width (2.5 x 3.5 inches).
pub(crate) const CARD_ASPECT: f32 = 1.4;
/// How long a scanned card stays in front of the camera.
const SCAN: Duration = Duration::from_secs(3);
/// The scanned card's badge stays a little longer.
const BADGE: Duration = Duration::from_secs(4);
const REPEAT_DELAY: Duration = Duration::from_millis(350);
const REPEAT: Duration = Duration::from_millis(80);

/// A printed card.
pub(crate) struct Print {
    /// Its game card (index in `CARDS`).
    pub card: usize,
    /// "Series 1".. (empty: not in the card pack).
    pub series: String,
    pub foil: bool,
    pub rarity: String,
    pub variant: String,
    /// Its pictures' name in the pack.
    pub picture: Option<String>,
}

impl Print {
    pub fn name(&self) -> &'static str {
        CARDS[self.card].0
    }
    /// The printing, as saved: "4", "4F", "" (a drawn card).
    fn key(&self) -> String {
        let n = self.series.trim_start_matches("Series ").trim();
        format!("{n}{}", if self.foil { "F" } else { "" })
    }
    /// "Series 4 Foil - GOLD", "" for a drawn card.
    pub fn edition(&self) -> String {
        let mut parts = vec![self.series.clone()];
        if self.foil {
            parts.push("Foil".into());
        }
        let mut s = parts.join(" ");
        if !self.rarity.is_empty() {
            s = format!("{s} - {}", self.rarity);
        }
        s.trim().trim_start_matches("- ").to_string()
    }
}

struct Tab {
    name: String,
    prints: Vec<usize>,
}

struct Player {
    open: bool,
    tab: usize,
    focus: Vec<usize>,
    scroll: Vec<usize>,
    cols: usize,
    rows: usize,
    /// The `card` toggle's state: each change opens or closes the binder.
    toggle: bool,
    held: u32,
    moved: Instant,
    /// The last card scanned (or chosen at the last session).
    last: usize,
    scan_until: Option<Instant>,
    badge_until: Option<Instant>,
}

pub(crate) struct State {
    players: [Player; 2],
    tabs: Vec<Tab>,
    /// The cards shown turned over (backs).
    back: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static DIRTY: AtomicBool = AtomicBool::new(true);

fn dirty() {
    DIRTY.store(true, Ordering::Relaxed);
}

/// Something changed since the last call (the overlay draws its canvas again).
pub(crate) fn take_dirty() -> bool {
    DIRTY.swap(false, Ordering::Relaxed)
}

fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)).unwrap_or_default()
}

fn pack_dir() -> PathBuf {
    exe_dir().join("Cards")
}

fn selections_path() -> PathBuf {
    exe_dir().join("WindowsLoader").join("cards.txt")
}

/// The printed cards: the card pack's, then a drawn card for each game card it lacks.
pub(crate) fn prints() -> &'static [Print] {
    static PRINTS: OnceLock<Vec<Print>> = OnceLock::new();
    PRINTS.get_or_init(|| {
        let path = pack_dir().join("cards.tsv");
        let mut prints: Vec<Print> = match std::fs::read_to_string(&path) {
            Ok(text) => text
                .lines()
                .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
                .filter_map(|l| {
                    let f: Vec<&str> = l.split('\t').map(str::trim).collect();
                    let number: usize = f.first()?.parse().ok()?;
                    let card = number.checked_sub(1).filter(|&c| c < CARDS.len())?;
                    let field = |i: usize| f.get(i).copied().unwrap_or("").to_string();
                    let picture = Some(field(5)).filter(|p| !p.is_empty());
                    Some(Print { card, series: field(1), foil: field(2) == "Foil", rarity: field(3), variant: field(4), picture })
                })
                .collect(),
            Err(_) => {
                log!("injustice: no card pack ({} not found): the cards are drawn", path.display());
                Vec::new()
            }
        };
        let pictures = prints.iter().filter(|p| p.picture.is_some()).count();
        if !prints.is_empty() {
            log!("injustice: card pack of {} printed cards ({pictures} with pictures)", prints.len());
        }
        for card in 0..CARDS.len() {
            if !prints.iter().any(|p| p.card == card) {
                prints.push(Print { card, series: String::new(), foil: false, rarity: String::new(), variant: String::new(), picture: None });
            }
        }
        prints
    })
}

/// The printing shown for a game card in the first tab: one with pictures (the latest series,
/// not foil, first), else the first.
fn best_print(card: usize) -> usize {
    let all = prints();
    let mut best: Option<usize> = None;
    let rank = |p: &Print| (p.picture.is_some(), !p.foil, p.series.clone());
    for (i, p) in all.iter().enumerate().filter(|(_, p)| p.card == card) {
        if best.is_none_or(|b| rank(p) > rank(&all[b])) {
            best = Some(i);
        }
    }
    best.unwrap_or(0)
}

fn make_tabs() -> Vec<Tab> {
    let all = prints();
    let mut tabs = vec![Tab { name: "Game cards".into(), prints: (0..CARDS.len()).map(best_print).collect() }];
    let mut series: Vec<&str> = all.iter().map(|p| p.series.as_str()).filter(|s| !s.is_empty()).collect();
    series.sort();
    series.dedup();
    for s in series {
        let prints: Vec<usize> = (0..all.len()).filter(|&i| all[i].series == s && !all[i].foil).collect();
        if !prints.is_empty() {
            tabs.push(Tab { name: s.to_string(), prints });
        }
    }
    let foils: Vec<usize> = (0..all.len()).filter(|&i| all[i].foil).collect();
    if !foils.is_empty() {
        tabs.push(Tab { name: "Foils".into(), prints: foils });
    }
    let pictured: Vec<usize> = (0..all.len()).filter(|&i| all[i].picture.is_some()).collect();
    if !pictured.is_empty() && pictured.len() < all.len() {
        tabs.push(Tab { name: "With pictures".into(), prints: pictured });
    }
    tabs
}

fn load_selections() -> [usize; 2] {
    let text = std::fs::read_to_string(selections_path()).unwrap_or_default();
    let mut last = [best_print(0), best_print(0)];
    for (line, l) in text.lines().zip(last.iter_mut()) {
        let mut f = line.split_whitespace();
        let Some(code) = f.next() else { continue };
        let key = f.next().unwrap_or("");
        if let Some(card) = CARDS.iter().position(|(_, c)| *c == code) {
            *l = prints().iter().position(|p| p.card == card && p.key() == key).unwrap_or_else(|| best_print(card));
        }
    }
    last
}

fn save_selections(players: &[Player; 2]) {
    let text: String = players
        .iter()
        .map(|p| {
            let print = &prints()[p.last];
            format!("{} {}\n", CARDS[print.card].1, print.key())
        })
        .collect();
    let path = selections_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, text);
}

pub(crate) fn init() {
    let tabs = make_tabs();
    let n = tabs.len();
    let last = load_selections();
    let player = |last: usize| {
        let focus = (0..n).map(|t| tabs[t].prints.iter().position(|&p| p == last).unwrap_or(0)).collect();
        Player {
            open: false,
            tab: 0,
            focus,
            scroll: vec![0; n],
            cols: 6,
            rows: 2,
            toggle: false,
            held: 0,
            moved: Instant::now(),
            last,
            scan_until: None,
            badge_until: None,
        }
    };
    let players = [player(last[0]), player(last[1])];
    *STATE.lock().unwrap() = Some(State { players, tabs, back: false });
    pictures::on_ready(dirty);
    std::thread::spawn(run_inputs);
}

/// The game card on player `i`'s reader.
pub(crate) fn on_reader(i: usize) -> Option<usize> {
    let guard = STATE.lock().unwrap();
    let p = guard.as_ref()?.players.get(i)?;
    p.scan_until.is_some_and(|t| Instant::now() < t).then(|| prints()[p.last].card)
}

// ── input ───────────────────────────────────────────────────────────────────────────────────

fn run_inputs() {
    loop {
        let now = Instant::now();
        if let Some(state) = STATE.lock().unwrap().as_mut() {
            for i in 0..2 {
                step(state, i, &wal_payload_common::input(i), now);
            }
            for p in &mut state.players {
                if p.scan_until.is_some_and(|t| now >= t) {
                    p.scan_until = None;
                    dirty();
                }
                if p.badge_until.is_some_and(|t| now >= t) {
                    p.badge_until = None;
                    dirty();
                }
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

fn set_open(state: &mut State, i: usize, open: bool) {
    state.players[i].open = open;
    crate::rio::BLOCKED[i].store(open, Ordering::Relaxed);
    dirty();
}

fn step(state: &mut State, i: usize, stick: &StickState, now: Instant) {
    let toggle = stick.pressed(button::CARD);
    let pressed = stick.buttons & !state.players[i].held;
    state.players[i].held = stick.buttons;
    if toggle != state.players[i].toggle {
        state.players[i].toggle = toggle;
        let open = !state.players[i].open;
        set_open(state, i, open);
        return;
    }
    if !state.players[i].open {
        return;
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
    if pressed & button::B1 != 0 {
        state.back = !state.back;
        dirty();
    }
    if pressed & button::B2 != 0 {
        let p = &mut state.players[i];
        p.tab = (p.tab + 1) % state.tabs.len();
        dirty();
    }
    if pressed & button::B6 != 0 {
        set_open(state, i, false);
    }
    if pressed & button::B5 != 0 {
        let p = &mut state.players[i];
        if let Some(&print) = state.tabs[p.tab].prints.get(p.focus[p.tab]) {
            p.last = print;
            p.scan_until = Some(now + SCAN);
            p.badge_until = Some(now + BADGE);
            log!("injustice: P{} card scanned ({}, {})", i + 1, prints()[print].name(), prints()[print].edition());
            save_selections(&state.players);
            set_open(state, i, false);
        }
    }
}

fn move_focus(state: &mut State, i: usize, dx: isize, dy: isize) {
    let p = &mut state.players[i];
    let n = state.tabs[p.tab].prints.len();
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

/// Whether anything is shown (a binder open, a scanned card's badge).
pub(crate) fn visible() -> bool {
    STATE.lock().unwrap().as_ref().is_some_and(|s| s.players.iter().any(|p| p.open || p.badge_until.is_some()))
}

fn px(scale: f32, points: f32) -> f32 {
    (points * scale).round()
}

/// The overlay over the whole `w` x `h` screen: the open binders, the scanned cards' badges.
pub(crate) fn canvas(w: i32, h: i32) -> Canvas {
    let s = ((h as f32 / 600.0).round()).max(1.0);
    let mut c = Canvas::new(w, h, s);
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return c };
    // the scanned cards' badges first: an open binder covers them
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

/// A key cap and what it does; the width taken.
fn key_hint(c: &mut Canvas, x: f32, y: f32, key: &str, what: &str, s: f32) -> f32 {
    let kw = c.measure(key);
    let pad = px(s, 4.0);
    let h = c.font + px(s, 4.0);
    c.frame((x, y), (x + kw + 2.0 * pad, y + h), px(s, 2.0), 0, look::OUTLINE, 1.0);
    c.write(x + pad, y + px(s, 2.0), look::DIM, key);
    let tx = x + kw + 2.0 * pad + px(s, 5.0);
    c.write(tx, y + px(s, 2.0), look::FAINT, what);
    tx + c.measure(what) + px(s, 12.0) - x
}

/// A card, front or back: its picture, or drawn (no picture, or while it loads).
fn card_face(c: &mut Canvas, print: &Print, back: bool, a: (f32, f32), b: (f32, f32), s: f32) {
    let (w, h) = ((b.0 - a.0).round() as u32, (b.1 - a.1).round() as u32);
    let art = print.picture.as_ref().map(|name| pictures::get(&pack_dir().join(if back { "back" } else { "front" }).join(format!("{name}.jpg")), w, h));
    if let Some(Art::Ready(p)) = &art {
        c.picture(p, a.0, a.1, w as f32, h as f32, 1.0);
        return;
    }
    let loading = matches!(art, Some(Art::Loading));
    if back {
        drawn_back(c, print, a, b, s);
    } else {
        drawn_front(c, print, a, b, s);
    }
    if loading {
        let dw = c.measure("...");
        c.write((a.0 + b.0 - dw) / 2.0, b.1 - c.font - px(s, 4.0), look::FAINT, "...");
    }
}

fn drawn_front(c: &mut Canvas, print: &Print, a: (f32, f32), b: (f32, f32), s: f32) {
    c.frame(a, b, px(s, 4.0), look::TILE, look::LINE, 1.0);
    let number = format!("#{}", print.card + 1);
    let nw = c.measure(&number);
    c.write((a.0 + b.0 - nw) / 2.0, a.1 + (b.1 - a.1) * 0.2, look::alpha(look::TITLE, 0.6), &number);
    let wrap = b.0 - a.0 - px(s, 8.0);
    let mut y = a.1 + (b.1 - a.1) * 0.42;
    for line in c.wrap(print.name(), wrap).iter().take(((b.1 - y) / c.font).max(0.0) as usize) {
        let line = c.fitted(line, wrap);
        let lw = c.measure(&line);
        c.write((a.0 + b.0 - lw) / 2.0, y, look::DIM, &line);
        y += c.font;
    }
}

fn drawn_back(c: &mut Canvas, print: &Print, a: (f32, f32), b: (f32, f32), s: f32) {
    c.frame(a, b, px(s, 4.0), 0xFFE8E6E0, look::LINE, 1.0);
    let code = CARDS[print.card].1;
    let bars = code128(code);
    let (w, h) = (b.0 - a.0, b.1 - a.1);
    let module = ((w * 0.8) / bars.len() as f32).max(0.5);
    let left = a.0 + (w - module * bars.len() as f32) / 2.0;
    let (top, bottom) = (a.1 + h * 0.38, a.1 + h * 0.58);
    for (m, black) in bars.iter().enumerate() {
        if *black {
            c.fill_rect(left + m as f32 * module, top, left + (m + 1) as f32 * module, bottom, 0xFF101010);
        }
    }
    let cw = c.measure(code);
    if cw < w {
        c.write(a.0 + (w - cw) / 2.0, bottom + px(s, 3.0), 0xFF303030, code);
    }
}

fn binder(c: &mut Canvas, state: &mut State, i: usize, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let m = px(s, 12.0).max(((b.0 - a.0).min(b.1 - a.1) * 0.03).floor());
    let (mut ax, ay, mut bx, by) = (a.0 + m, a.1 + m, b.0 - m, b.1 - m);
    if bx - ax > px(s, 1500.0) {
        let cut = ((bx - ax) - px(s, 1500.0)) / 2.0;
        ax += cut;
        bx -= cut;
    }
    c.frame((ax, ay), (bx, by), px(s, 6.0), look::FRAME, look::OUTLINE, 1.0);
    let pad = px(s, 12.0);
    let (x0, x1) = (ax + pad, bx - pad);
    let mut y = ay + pad;

    // the head: the title, the player, the side shown
    let tw = c.spaced(x0, y + px(s, 2.0), look::TITLE, "CARD BINDER", px(s, 1.5));
    c.write(x0 + tw + px(s, 10.0), y + px(s, 2.0), look::FAINT, &format!("Player {}", i + 1));
    let side = if state.back { "Backs" } else { "Fronts" };
    let sw = c.measure(side);
    c.write(x1 - sw, y + px(s, 2.0), look::DIM, side);
    y += font + px(s, 14.0);

    // the tabs (Y: the next one)
    let tab_h = font + px(s, 10.0);
    let mut tx = x0;
    let p = &state.players[i];
    for (k, tab) in state.tabs.iter().enumerate() {
        let count = tab.prints.len().to_string();
        let tw = c.measure(&tab.name) + c.measure(&count) + px(s, 26.0);
        if tx + tw > x1 {
            break;
        }
        let on = k == p.tab;
        c.frame((tx, y), (tx + tw, y + tab_h), px(s, 4.0), if on { look::alpha(look::ACTION, 0.16) } else { 0 }, if on { look::ACTION } else { look::LINE }, 1.0);
        c.write(tx + px(s, 9.0), y + (tab_h - font) / 2.0, if on { look::INK } else { look::DIM }, &tab.name);
        let cw = c.measure(&count);
        c.write(tx + tw - px(s, 9.0) - cw, y + (tab_h - font) / 2.0, if on { look::ACTION } else { look::FAINT }, &count);
        tx += tw + px(s, 4.0);
    }
    y += tab_h + px(s, 10.0);

    // the foot: the keys
    let foot_h = font + px(s, 4.0);
    let foot_y = by - pad - foot_h;
    c.fill_rect(ax + 1.0, foot_y - px(s, 8.0), bx - 1.0, foot_y - px(s, 7.0), look::LINE);
    let mut kx = x0;
    for (key, what) in [("D-pad", "move"), ("A", "scan"), ("X", "turn over"), ("Y", "tab"), ("B", "close")] {
        if kx + c.measure(key) + c.measure(what) + px(s, 24.0) > x1 {
            break;
        }
        kx += key_hint(c, kx, foot_y, key, what, s);
    }

    // the body: the cards, at the side the one under the frame
    let side_w = ((x1 - x0) * 0.28).clamp(px(s, 150.0), px(s, 360.0)).floor();
    let body_bottom = foot_y - px(s, 16.0);
    grid(c, state, i, (x0 + px(s, 4.0), y + px(s, 4.0)), (x1 - side_w - px(s, 14.0), body_bottom), s);
    c.fill_rect(x1 - side_w - px(s, 7.0), y, x1 - side_w - px(s, 6.0), body_bottom, look::LINE);
    side_panel(c, state, i, (x1 - side_w, y + px(s, 4.0)), (x1, body_bottom), s);
}

fn grid(c: &mut Canvas, state: &mut State, i: usize, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let back = state.back;
    let p = &mut state.players[i];
    let tab = p.tab;
    let list = &state.tabs[tab].prints;
    let n = list.len();
    let gap = px(s, 8.0);
    let min_tile = px(s, 80.0);
    let w = b.0 - a.0 - px(s, 10.0);
    let cols = (((w + gap) / (min_tile + gap)) as usize).max(2);
    let tw = ((w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
    let mut th = (tw * CARD_ASPECT).floor();
    let mut row_h = th + font + px(s, 6.0) + gap;
    // at least two rows: smaller cards in a low window
    if b.1 - a.1 + gap < 2.0 * row_h {
        row_h = ((b.1 - a.1 + gap) / 2.0).floor();
        th = row_h - font - px(s, 6.0) - gap;
    }
    let tw = tw.min((th / CARD_ASPECT).floor());
    let rows = (((b.1 - a.1 + gap) / row_h) as usize).max(1);
    p.cols = cols;
    p.rows = rows;
    if n == 0 {
        c.write(a.0, a.1, look::FAINT, "No card here");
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
        let print = &prints()[list[k]];
        let cx = a.0 + col as f32 * (col_w + gap) + ((col_w - tw) / 2.0).floor();
        let ta = (cx, a.1 + r as f32 * row_h);
        let tb = (ta.0 + tw, ta.1 + th);
        card_face(c, print, back, ta, tb, s);
        if print.foil {
            let fw = c.measure("FOIL") + px(s, 6.0);
            c.frame((ta.0 + px(s, 3.0), ta.1 + px(s, 3.0)), (ta.0 + px(s, 3.0) + fw, ta.1 + px(s, 3.0) + font + px(s, 2.0)), px(s, 2.0), look::alpha(look::TILE, 0.85), look::OUTLINE, 1.0);
            c.write(ta.0 + px(s, 6.0), ta.1 + px(s, 4.0), look::TITLE, "FOIL");
        }
        if list[k] == p.last {
            c.frame(ta, tb, px(s, 4.0), 0, look::ACTION, 2.0 * s);
        }
        if k == f {
            c.frame((ta.0 - px(s, 3.0), ta.1 - px(s, 3.0)), (tb.0 + px(s, 3.0), tb.1 + px(s, 3.0)), px(s, 5.0), 0, look::ACCENT, 2.0 * s);
        }
        let name = c.fitted(print.name(), col_w);
        let nw = c.measure(&name);
        c.write(a.0 + col as f32 * (col_w + gap) + (col_w - nw) / 2.0, tb.1 + px(s, 3.0), if k == f { look::INK } else { look::DIM }, &name);
    }
    let total_rows = n.div_ceil(cols);
    if total_rows > rows {
        let x = b.0 - px(s, 3.0);
        let bar_h = b.1 - a.1;
        c.fill_rect(x - px(s, 1.0), a.1, x + px(s, 1.0), b.1, look::LINE);
        let thumb_h = (bar_h * rows as f32 / total_rows as f32).max(px(s, 24.0));
        let ty = a.1 + (bar_h - thumb_h) * (first as f32 / (total_rows - rows) as f32);
        c.frame((x - px(s, 3.0), ty), (x + px(s, 3.0), ty + thumb_h), px(s, 2.0), look::FAINT, 0, 1.0);
    }
}

fn side_panel(c: &mut Canvas, state: &State, i: usize, a: (f32, f32), b: (f32, f32), s: f32) {
    let font = c.font;
    let w = b.0 - a.0;
    let mut y = a.1;
    let p = &state.players[i];
    let Some(&pi) = state.tabs[p.tab].prints.get(p.focus[p.tab]) else { return };
    let print = &prints()[pi];
    let ph = ((b.1 - a.1) * 0.62).min(w * CARD_ASPECT).floor();
    let pw = (ph / CARD_ASPECT).floor();
    let pa = (a.0 + ((w - pw) / 2.0).floor(), y);
    card_face(c, print, state.back, pa, (pa.0 + pw, pa.1 + ph), s);
    y += ph + px(s, 8.0);
    for line in c.wrap(print.name(), w).into_iter().take(2) {
        c.write(a.0, y, look::INK, &line);
        y += font + px(s, 1.0);
    }
    y += px(s, 2.0);
    let mut lines = vec![format!("Card #{}  {}", print.card + 1, CARDS[print.card].1)];
    let edition = print.edition();
    lines.push(if edition.is_empty() { "Not in the card pack".into() } else { edition });
    if !print.variant.is_empty() {
        lines.push(print.variant.clone());
    }
    if print.series.is_empty() || print.picture.is_none() {
        lines.push("No picture: drawn card".into());
    }
    for line in lines {
        if y + font > b.1 {
            break;
        }
        let line = c.fitted(&line, w);
        c.write(a.0, y, look::FAINT, &line);
        y += font + px(s, 3.0);
    }
    if pi == p.last && y + font <= b.1 {
        c.write(a.0, y + px(s, 4.0), look::ACTION, "Last scanned");
    }
}

/// The scanned card held up to the camera: a small panel at the player's side.
fn badge(c: &mut Canvas, state: &State, i: usize, w: f32, h: f32, s: f32) {
    let font = c.font;
    let p = &state.players[i];
    let print = &prints()[p.last];
    let scanning = p.scan_until.is_some_and(|t| Instant::now() < t);
    let ch = (h * 0.22).round().max(px(s, 60.0));
    let cw = (ch / CARD_ASPECT).round();
    let pad = px(s, 8.0);
    let text_w = px(s, 190.0);
    let (bw, bh) = (pad + cw + pad + text_w + pad, pad + ch + pad);
    let x = if i == 0 { px(s, 12.0) } else { w - bw - px(s, 12.0) };
    let y = h - bh - px(s, 12.0);
    c.frame((x, y), (x + bw, y + bh), px(s, 5.0), look::FRAME, if scanning { look::ACTION } else { look::OUTLINE }, 1.0);
    card_face(c, print, false, (x + pad, y + pad), (x + pad + cw, y + pad + ch), s);
    let tx = x + pad + cw + pad;
    let mut ty = y + pad;
    c.spaced(tx, ty, look::TITLE, &format!("P{}", i + 1), px(s, 1.5));
    ty += font + px(s, 4.0);
    for line in c.wrap(print.name(), text_w).into_iter().take(3) {
        c.write(tx, ty, look::INK, &line);
        ty += font + px(s, 1.0);
    }
    ty += px(s, 4.0);
    c.write(tx, ty, if scanning { look::ACTION } else { look::FAINT }, if scanning { "Scanning..." } else { "Scanned" });
}
