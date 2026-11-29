//! Injustice Arcade's card binders: one per player, drawn over the game (`injustice_overlay`).
//!
//! The `card` button opens the player's binder (the game gets none of that player's buttons
//! while it is open): the game's 130 cards in tabs (all, characters, teams, bosses, gear), the
//! card under the frame large at the side. A (b5) scans it (the binder closes, the card is held
//! up to the camera for a few seconds), X (b1) turns every card over (front, back), Y (b2) the
//! next tab, B (b6) or `card` again closes it. Both players' binders can be open together (each
//! takes half the screen).
//!
//! The fronts are the game's own card pictures: each character's card front
//! (`UDKGame\Content\UI\Characters\<package>.upk`, its source PNG; a team card shows its three
//! characters). The backs are drawn, with the card's barcode. Each player's last card is kept
//! in `WindowsLoader\cards.txt` (its barcode).

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Each card's characters, by their card picture's package (`UDKGame\Content\UI\Characters`).
/// From the game's script package (`InjusticeIOSGame.u`): cards 1-100 are `RawBarcodes`, whose
/// character is `RawCharacters` (an `ECharacterSelection`); 101-130 are `RawTeamBarcodes` 0-29,
/// `RTTeamDesc[i].TeamCharacter` (teams: three characters, bosses and gear cards: one). A
/// character's picture package is its `TexturePackageStr`.
const PORTRAITS: [&[&str]; 130] = [
    &["CatwomanVPackage"],
    &["CyborgPackage"],
    &["DeathstrokeVPackage"],
    &["GreenArrowVPackage"],
    &["GreenLanternPackage"],
    &["GreenLantern52Package"],
    &["HarleyPackage"],
    &["LexLuthorPackage"],
    &["NightwingPackage"],
    &["SinestroPackage"],
    &["SolomonGrundyVPackage"],
    &["FlashPackage"],
    &["Flash52Package"],
    &["BaneKnightfallPackage"],
    &["BaneVPackage"],
    &["BlackAdamPackage"],
    &["CatwomanPackage"],
    &["CyborgVPackage"],
    &["DeathstrokePackage"],
    &["DoomsdayVPackage"],
    &["GreenArrowPackage"],
    &["GreenLanternVPackage"],
    &["HarleyVPackage"],
    &["LexLuthorVPackage"],
    &["NightwingVPackage"],
    &["SinestroVPackage"],
    &["SolomonGrundyPackage"],
    &["FlashVPackage"],
    &["JokerPackage"],
    &["WonderWomanPackage"],
    &["BanePackage"],
    &["BatmanPackage"],
    &["BatmanOzPackage"],
    &["BatmanVPackage"],
    &["BlackAdamVPackage"],
    &["CatwomanGoldPackage"],
    &["CyborgTTPackage"],
    &["DoomsdayPackage"],
    &["GreenArrowTVPackage"],
    &["HarleyClassicPackage"],
    &["LexLuthorKryptoPackage"],
    &["LoboPackage"],
    &["Nightwing52Package"],
    &["ShazamPackage"],
    &["SinestroGLPackage"],
    &["SupermanPackage"],
    &["SupermanVPackage"],
    &["JokerVPackage"],
    &["WonderWomanVPackage"],
    &["AquamanPackage"],
    &["AquamanVPackage"],
    &["AresPackage"],
    &["BaneOzPackage"],
    &["BaneLuchadorPackage"],
    &["BatgirlPackage"],
    &["BatgirlVPackage"],
    &["BatmanAKPkg"],
    &["BatmanBeyondPackage"],
    &["BatmanBeyondAnimatedPkage"],
    &["BatmanDPackage"],
    &["BatmanBPackage"],
    &["DarkseidPkg"],
    &["DeathstrokeAOPackage"],
    &["DeathstrokeCPackage"],
    &["DoomsdayContPkg"],
    &["ZodMOSPackage"],
    &["GreenLanternJSPackage"],
    &["GreenLanternBPackage"],
    &["GreenLanternRLPackage"],
    &["HarleyArkhamPackage"],
    &["HarleyQuinnAKPkg"],
    &["HawkgirlPackage"],
    &["HawkgirlVPackage"],
    &["KillerFrostPackage"],
    &["KillerFrostVPackage"],
    &["LoboVPackage"],
    &["MartianPackage"],
    &["MartianBNPackage"],
    &["RavenPackage"],
    &["RavenVPackage"],
    &["ReverseFlashPackage"],
    &["ScorpionPackage"],
    &["ScorpionMKXPackage"],
    &["SolomonGrundyGangPkg"],
    &["SolomonGrundyBPackage"],
    &["StaticPackage"],
    &["SupermanGodfallPackage"],
    &["SupermanMOSPackage"],
    &["SupermanPrisonPackage"],
    &["SupermanBPackage"],
    &["ArkhamKnightAKPkg"],
    &["FlashEWPackage"],
    &["FlashWBTVPackage"],
    &["JokerOzPackage"],
    &["JokerDPackage"],
    &["WonderWoman600Pkg"],
    &["WonderWomanJLPackage"],
    &["WonderWomanBPackage"],
    &["ZatannaPackage"],
    &["ZodPackage"],
    &["BatmanPackage", "BatgirlPackage", "Nightwing52Package"],
    &["FlashWBTVPackage", "FlashEWPackage", "ReverseFlashPackage"],
    &["MartianPackage", "GreenArrowTVPackage", "GreenLanternJSPackage"],
    &["DeathstrokeAOPackage", "BaneOzPackage", "BatgirlVPackage"],
    &["KillerFrostPackage", "HawkgirlVPackage", "WonderWoman600Pkg"],
    &["BatmanOzPackage", "WonderWomanJLPackage", "SupermanMOSPackage"],
    &["CyborgTTPackage", "StaticPackage", "RavenPackage"],
    &["JokerDPackage", "HarleyQuinnAKPkg", "BaneLuchadorPackage"],
    &["LexLuthorKryptoPackage", "DoomsdayContPkg", "DoomsdayPackage"],
    &["GreenLanternRLPackage", "MartianBNPackage", "BatmanDPackage"],
    &["DarkseidPkg"],
    &["DoomsdayPackage"],
    &["AresPackage"],
    &["LexLuthorKryptoPackage"],
    &["LoboPackage"],
    &["ScorpionPackage"],
    &["BatmanAKPkg"],
    &["SupermanGodfallPackage"],
    &["HarleyClassicPackage"],
    &["CatwomanGoldPackage"],
    &["ZatannaPackage"],
    &["ArkhamKnightAKPkg"],
    &["ShazamPackage"],
    &["Nightwing52Package"],
    &["StaticPackage"],
    &["RavenPackage"],
    &["SupermanMOSPackage"],
    &["BatmanOzPackage"],
    &["HarleyArkhamPackage"],
    &["JokerOzPackage"],
];

/// A card's kind, by its number (0-based).
fn kind(card: usize) -> &'static str {
    match card {
        0..100 => "Character",
        100..110 => "Team",
        110..120 => "Boss",
        _ => "Gear",
    }
}

struct Tab {
    name: &'static str,
    cards: Vec<usize>,
}

struct Player {
    open: bool,
    tab: usize,
    focus: Vec<usize>,
    scroll: Vec<usize>,
    cols: usize,
    rows: usize,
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

/// A character's card picture package.
fn portrait_path(package: &str) -> PathBuf {
    exe_dir().join("..").join("..").join("UDKGame").join("Content").join("UI").join("Characters").join(format!("{package}.upk"))
}

/// The card front in a character picture package: its largest source PNG, not a boss one
/// (a few packages also hold the character's boss card, `boss_<name>.png`). The source art is
/// a PNG of the texture's BGRA pixels: red and blue swapped (the cooked texture the game draws
/// has them right).
fn card_front(upk: &[u8]) -> Option<(&[u8], bool)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    let mut best: Option<(u32, bool, &[u8])> = None;
    let mut at = 0;
    while let Some(start) = find(&upk[at..], SIGNATURE).map(|i| at + i) {
        let end = find(&upk[start..], b"IEND").map(|i| start + i + 8).unwrap_or(upk.len()).min(upk.len());
        let width = upk.get(start + 16..start + 20).map_or(0, |w| u32::from_be_bytes(w.try_into().unwrap()));
        // the texture's source file path, stored in its properties before the picture
        let before = &upk[start.saturating_sub(3000)..start];
        let boss = rfind_path(before).is_some_and(|p| p.to_ascii_lowercase().windows(5).any(|w| w == b"boss_"));
        if best.is_none_or(|(bw, bboss, _)| (!boss, width) > (!bboss, bw)) {
            best = Some((width, boss, &upk[start..end]));
        }
        at = end.max(start + 8);
    }
    best.map(|b| (b.2, true))
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The last picture file path (`...png` / `...tga`) in `bytes`: its 64 bytes up to the extension.
fn rfind_path(bytes: &[u8]) -> Option<&[u8]> {
    let ends = |w: &[u8]| w.eq_ignore_ascii_case(b".png") || w.eq_ignore_ascii_case(b".tga");
    let end = bytes.windows(4).rposition(ends)?;
    Some(&bytes[end.saturating_sub(64)..end])
}

fn make_tabs() -> Vec<Tab> {
    vec![
        Tab { name: "All", cards: (0..130).collect() },
        Tab { name: "Characters", cards: (0..100).collect() },
        Tab { name: "Teams", cards: (100..110).collect() },
        Tab { name: "Bosses", cards: (110..120).collect() },
        Tab { name: "Gear", cards: (120..130).collect() },
    ]
}

fn selections_path() -> PathBuf {
    exe_dir().join("WindowsLoader").join("cards.txt")
}

fn load_selections() -> [usize; 2] {
    let text = std::fs::read_to_string(selections_path()).unwrap_or_default();
    let mut last = [0, 0];
    for (line, l) in text.lines().zip(last.iter_mut()) {
        let code = line.split_whitespace().next().unwrap_or("");
        if let Some(card) = CARDS.iter().position(|(_, c)| *c == code) {
            *l = card;
        }
    }
    last
}

fn save_selections(players: &[Player; 2]) {
    let text: String = players.iter().map(|p| format!("{}\n", CARDS[p.last].1)).collect();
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
        let focus = (0..n).map(|t| tabs[t].cards.iter().position(|&c| c == last).unwrap_or(0)).collect();
        Player {
            open: false,
            tab: 0,
            focus,
            scroll: vec![0; n],
            cols: 6,
            rows: 2,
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
    p.scan_until.is_some_and(|t| Instant::now() < t).then_some(p.last)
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
    let pressed = stick.buttons & !state.players[i].held;
    state.players[i].held = stick.buttons;
    if pressed & button::CARD != 0 {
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
        if let Some(&card) = state.tabs[p.tab].cards.get(p.focus[p.tab]) {
            p.last = card;
            p.scan_until = Some(now + SCAN);
            p.badge_until = Some(now + BADGE);
            log!("injustice: P{} card scanned (#{} {})", i + 1, card + 1, CARDS[card].0);
            save_selections(&state.players);
            set_open(state, i, false);
        }
    }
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

/// A card, front or back: the front the game's card pictures (drawn while they load or
/// without them), the back drawn with its barcode.
fn card_face(c: &mut Canvas, card: usize, back: bool, a: (f32, f32), b: (f32, f32), s: f32) {
    if back {
        return drawn_back(c, card, a, b, s);
    }
    let (w, h) = (b.0 - a.0, b.1 - a.1);
    let packages = PORTRAITS[card];
    if packages.len() == 1 {
        portrait(c, card, packages[0], a, b, s);
        return;
    }
    // a team card: its characters' cards fanned out
    c.frame(a, b, px(s, 4.0), look::TILE, look::LINE, 1.0);
    let n = packages.len() as f32;
    let cw = (w * 0.6).floor();
    let ch = (cw * CARD_ASPECT).min(h * 0.86).floor();
    let step = ((w - cw) / (n - 1.0)).floor();
    for (k, package) in packages.iter().enumerate() {
        let x = a.0 + k as f32 * step;
        let y = a.1 + (h - ch) / 2.0 + if k % 2 == 1 { -h * 0.04 } else { h * 0.04 };
        portrait(c, card, package, (x, y), (x + cw, y + ch), s);
    }
}

/// A character's card picture stretched over the box (the card's own proportions: its texture
/// is square), drawn while it loads or when it is missing.
fn portrait(c: &mut Canvas, card: usize, package: &str, a: (f32, f32), b: (f32, f32), s: f32) {
    let (w, h) = ((b.0 - a.0).round() as u32, (b.1 - a.1).round() as u32);
    match pictures::get_in(&portrait_path(package), w, h, card_front) {
        Art::Ready(p) => c.picture(&p, a.0, a.1, w as f32, h as f32, 1.0),
        art => {
            drawn_front(c, card, a, b, s);
            if matches!(art, Art::Loading) {
                let dw = c.measure("...");
                c.write((a.0 + b.0 - dw) / 2.0, b.1 - c.font - px(s, 4.0), look::FAINT, "...");
            }
        }
    }
}

fn drawn_front(c: &mut Canvas, card: usize, a: (f32, f32), b: (f32, f32), s: f32) {
    c.frame(a, b, px(s, 4.0), look::TILE, look::LINE, 1.0);
    let number = format!("#{}", card + 1);
    let nw = c.measure(&number);
    c.write((a.0 + b.0 - nw) / 2.0, a.1 + (b.1 - a.1) * 0.2, look::alpha(look::TITLE, 0.6), &number);
    let wrap = b.0 - a.0 - px(s, 8.0);
    let mut y = a.1 + (b.1 - a.1) * 0.42;
    for line in c.wrap(CARDS[card].0, wrap).iter().take(((b.1 - y) / c.font).max(0.0) as usize) {
        let line = c.fitted(line, wrap);
        let lw = c.measure(&line);
        c.write((a.0 + b.0 - lw) / 2.0, y, look::DIM, &line);
        y += c.font;
    }
}

fn drawn_back(c: &mut Canvas, card: usize, a: (f32, f32), b: (f32, f32), s: f32) {
    c.frame(a, b, px(s, 4.0), 0xFFE8E6E0, look::LINE, 1.0);
    let code = CARDS[card].1;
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
        let count = tab.cards.len().to_string();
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
    let list = &state.tabs[tab].cards;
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
        let card = list[k];
        let cx = a.0 + col as f32 * (col_w + gap) + ((col_w - tw) / 2.0).floor();
        let ta = (cx, a.1 + r as f32 * row_h);
        let tb = (ta.0 + tw, ta.1 + th);
        card_face(c, card, back, ta, tb, s);
        if card >= 100 {
            let label = kind(card).to_uppercase();
            let fw = c.measure(&label) + px(s, 6.0);
            c.frame((ta.0 + px(s, 3.0), ta.1 + px(s, 3.0)), (ta.0 + px(s, 3.0) + fw, ta.1 + px(s, 3.0) + font + px(s, 2.0)), px(s, 2.0), look::alpha(look::TILE, 0.85), look::OUTLINE, 1.0);
            c.write(ta.0 + px(s, 6.0), ta.1 + px(s, 4.0), look::TITLE, &label);
        }
        if card == p.last {
            c.frame(ta, tb, px(s, 4.0), 0, look::ACTION, 2.0 * s);
        }
        if k == f {
            c.frame((ta.0 - px(s, 3.0), ta.1 - px(s, 3.0)), (tb.0 + px(s, 3.0), tb.1 + px(s, 3.0)), px(s, 5.0), 0, look::ACCENT, 2.0 * s);
        }
        let name = c.fitted(CARDS[card].0, col_w);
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
    let Some(&card) = state.tabs[p.tab].cards.get(p.focus[p.tab]) else { return };
    let ph = ((b.1 - a.1) * 0.62).min(w * CARD_ASPECT).floor();
    let pw = (ph / CARD_ASPECT).floor();
    let pa = (a.0 + ((w - pw) / 2.0).floor(), y);
    card_face(c, card, state.back, pa, (pa.0 + pw, pa.1 + ph), s);
    y += ph + px(s, 8.0);
    for line in c.wrap(CARDS[card].0, w).into_iter().take(2) {
        c.write(a.0, y, look::INK, &line);
        y += font + px(s, 1.0);
    }
    y += px(s, 2.0);
    for line in [format!("Card #{}  {}", card + 1, CARDS[card].1), format!("{} card", kind(card))] {
        if y + font > b.1 {
            break;
        }
        let line = c.fitted(&line, w);
        c.write(a.0, y, look::FAINT, &line);
        y += font + px(s, 3.0);
    }
    if card == p.last && y + font <= b.1 {
        c.write(a.0, y + px(s, 4.0), look::ACTION, "Last scanned");
    }
}

/// The scanned card held up to the camera: a small panel at the player's side.
fn badge(c: &mut Canvas, state: &State, i: usize, w: f32, h: f32, s: f32) {
    let font = c.font;
    let p = &state.players[i];
    let card = p.last;
    let scanning = p.scan_until.is_some_and(|t| Instant::now() < t);
    let ch = (h * 0.22).round().max(px(s, 60.0));
    let cw = (ch / CARD_ASPECT).round();
    let pad = px(s, 8.0);
    let text_w = px(s, 190.0);
    let (bw, bh) = (pad + cw + pad + text_w + pad, pad + ch + pad);
    let x = if i == 0 { px(s, 12.0) } else { w - bw - px(s, 12.0) };
    let y = h - bh - px(s, 12.0);
    c.frame((x, y), (x + bw, y + bh), px(s, 5.0), look::FRAME, if scanning { look::ACTION } else { look::OUTLINE }, 1.0);
    card_face(c, card, false, (x + pad, y + pad), (x + pad + cw, y + pad + ch), s);
    let tx = x + pad + cw + pad;
    let mut ty = y + pad;
    c.spaced(tx, ty, look::TITLE, &format!("P{}", i + 1), px(s, 1.5));
    ty += font + px(s, 4.0);
    for line in c.wrap(CARDS[card].0, text_w).into_iter().take(3) {
        c.write(tx, ty, look::INK, &line);
        ty += font + px(s, 1.0);
    }
    ty += px(s, 4.0);
    c.write(tx, ty, if scanning { look::ACTION } else { look::FAINT }, if scanning { "Scanning..." } else { "Scanned" });
}
