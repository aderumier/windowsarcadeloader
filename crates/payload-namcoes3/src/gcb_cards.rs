//! Mobile Suit Gundam U.C. Card Builder's card table: the play card reader (`Y3CodeReaderNE.dll`,
//! a camera under the flat touch screen) reports the cards on it, each a code, a place and an
//! angle (`API_GetCardInfo`, 0x34-byte records). The payload's table holds virtual cards.
//!
//! A real card's code is 7 bytes, 6 encrypted (the game decrypts them, hashes them and looks the
//! hash up in `param/cardidhash.bnd`: `m<id>` mechanic, `c<id>` character, `s<id>` special
//! cards). A virtual card's code is the payload's own, `A5 <type> <id, u32 LE> 00`: the game's
//! code check (+0x2651e0: card id out, its type 1 mechanic / 2 character / 3 special, 0 unknown)
//! answers those itself, the others go to the game's own check.
//!
//! The places: the reader's raw coordinates, which the game maps to the touch screen's pixels
//! with its calibration (the reader object's limits and scale): the payload places a card at a
//! touch screen pixel by the inverse of that mapping.
//!
//! The cards are drawn over the touch screen (their pictures from the game's files,
//! `gcb_card_images`) and moved like real ones: a press of player 1's pointer (the mouse, a gun,
//! the touch screen) that starts on a card drags it (that finger never reaches the game), the
//! other presses are the touch screen's. A card dropped at the touch screen's left edge leaves the
//! table. The card binder (`gcb_binder`) puts more cards on it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::log;

/// A card's kind, the game's code check's answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Mechanic = 1,
    Character = 2,
    Special = 3,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Card {
    pub(crate) id: u32,
    pub(crate) kind: Kind,
    /// Its centre on the touch screen (pixels of its 1920x1080 picture).
    pub(crate) x: f32,
    pub(crate) y: f32,
    /// Degrees.
    pub(crate) angle: f32,
    /// The card's own number (the fingers dragging it hold it by that).
    pub(crate) serial: u32,
}

static SERIAL: AtomicUsize = AtomicUsize::new(1);

impl Card {
    pub(crate) fn new(id: u32, kind: Kind, x: f32, y: f32) -> Card {
        Card { id, kind, x, y, angle: 0.0, serial: SERIAL.fetch_add(1, Ordering::Relaxed) as u32 }
    }
}

/// The cards on the table.
pub(crate) static TABLE: Mutex<Vec<Card>> = Mutex::new(Vec::new());

/// The code mark of the payload's cards.
const MARK: u8 = 0xA5;

/// The deck slots' card places on the touch screen (deck building: the mechanic card on the left,
/// the character card on the right of each of the three units).
const SLOTS: [((f32, f32), (f32, f32)); 3] = [((340.0, 945.0), (550.0, 945.0)), ((760.0, 945.0), (970.0, 945.0)), ((1175.0, 945.0), (1385.0, 945.0))];

/// A card name of `cardidhash.bnd` (`m11010010`, `c110000`, `s110000`).
fn parse(name: &str) -> Option<(u32, Kind)> {
    let kind = match name.chars().next()? {
        'm' => Kind::Mechanic,
        'c' => Kind::Character,
        's' => Kind::Special,
        _ => return None,
    };
    Some((name[1..].parse().ok()?, kind))
}

/// `WAL_NAMCOES3_GCB_DECK`: the units on the table at start (none by default: the binder's
/// cards), `m<id>+c<id>` each, `,` between (at most three, on the deck slots).
fn initial_deck() {
    place_deck(&std::env::var("WAL_NAMCOES3_GCB_DECK").unwrap_or_default());
}

/// The binder's starter deck: three units (Ball + Amuro Ray, Gundam + Char Aznable, Core Fighter
/// + Amuro Ray), the game's first mission played with them.
pub(crate) const STARTER: &str = "m11010010+c110000,m12010010+c120000,m11020010+c110100";

/// The units `deck` (`m<id>+c<id>`, `,` between) on the deck slots, in place of the cards there.
pub(crate) fn place_deck(deck: &str) {
    let mut table = TABLE.lock().unwrap();
    if !deck.trim().is_empty() {
        table.clear();
    }
    for (unit, slot) in deck.split(',').zip(SLOTS) {
        let mut parts = unit.split('+');
        for (name, (x, y)) in [(parts.next(), slot.0), (parts.next(), slot.1)] {
            if let Some((id, kind)) = name.and_then(|n| parse(n.trim())) {
                table.push(Card::new(id, kind, x, y));
            }
        }
    }
    log!("gcb cards: {} card(s) on the table", table.len());
}

/// The reader object's calibration (`*(*(base + 0x1311c50))`): raw x/y limits (i16 +0x3a/+0x3c,
/// +0x38/+0x3e), scale (u32 +0x48/+0x4c) and offset (u32 +0x50/+0x54): screen = (raw - min) /
/// (max - min) * scale + offset.
fn raw_of(x: f32, y: f32) -> (f32, f32) {
    let base = crate::GAME_BASE.load(Ordering::Relaxed);
    let holder = unsafe { *((base + 0x1311c50) as *const usize) };
    let reader = if holder == 0 { 0 } else { unsafe { *(holder as *const usize) } };
    if reader == 0 {
        return (x, y);
    }
    let i16_at = |o: usize| unsafe { *((reader + o) as *const i16) } as f32;
    let u32_at = |o: usize| unsafe { *((reader + o) as *const u32) } as f32;
    let (xmin, xmax, ymin, ymax) = (i16_at(0x3a), i16_at(0x3c), i16_at(0x38), i16_at(0x3e));
    let (sx, sy, ox, oy) = (u32_at(0x48), u32_at(0x4c), u32_at(0x50), u32_at(0x54));
    if sx == 0.0 || sy == 0.0 {
        return (x, y);
    }
    ((x - ox) / sx * (xmax - xmin) + xmin, (y - oy) / sy * (ymax - ymin) + ymin)
}

/// `API_GetCardInfo(h, max, out)`: the cards on the table, 0x34-byte records (f32 x, y, angle;
/// i32 x3; i32 code length; the code, 24 bytes).
pub(crate) unsafe extern "system" fn get_card_info(_h: usize, max: i32, out: *mut u8) -> i32 {
    if out.is_null() || max <= 0 {
        return 0;
    }
    let table = TABLE.lock().unwrap();
    let n = table.len().min(max as usize);
    for (i, card) in table.iter().take(n).enumerate() {
        let (rx, ry) = raw_of(card.x, card.y);
        let mut record = [0u8; 0x34];
        record[0..4].copy_from_slice(&rx.to_le_bytes());
        record[4..8].copy_from_slice(&ry.to_le_bytes());
        record[8..12].copy_from_slice(&card.angle.to_le_bytes());
        record[0x18..0x1c].copy_from_slice(&7i32.to_le_bytes());
        record[0x1c] = MARK;
        record[0x1d] = card.kind as u8;
        record[0x1e..0x22].copy_from_slice(&card.id.to_le_bytes());
        unsafe { std::ptr::copy_nonoverlapping(record.as_ptr(), out.add(i * 0x34), 0x34) };
    }
    n as i32
}

static CHECK: AtomicUsize = AtomicUsize::new(0);

/// The game's card code check (+0x2651e0, `(id out, card)`: the card's code at +4, its length at
/// +0): the payload's cards answered.
unsafe extern "system" fn check(id: *mut u32, card: *const u8) -> u8 {
    let code = unsafe { std::slice::from_raw_parts(card.add(4), 7) };
    let len = unsafe { *(card as *const i32) };
    if len == 7 && code[0] == MARK && (1..=3).contains(&code[1]) {
        unsafe { *id = u32::from_le_bytes([code[2], code[3], code[4], code[5]]) };
        return code[1];
    }
    let real: unsafe extern "system" fn(*mut u32, *const u8) -> u8 = unsafe { std::mem::transmute(CHECK.load(Ordering::Relaxed)) };
    unsafe { real(id, card) }
}

/// A card's size on the touch screen: portrait, a real card's shape (63 x 88 mm), a little
/// smaller than life on the 24" screen.
const CARD_W: f32 = 180.0;
const CARD_H: f32 = 251.0;

/// The pictures drawn: one per card kind and id, their index in the overlay's images.
static PICTURES: Mutex<Vec<(u32, Kind)>> = Mutex::new(Vec::new());

/// The touch screen's place in the player's picture (fractions), `None` when it has its own
/// monitor.
fn touch_rect() -> Option<[f32; 4]> {
    crate::gcb_screens::screen_rect(true)
}

/// Dropped left of this, a card leaves the table (back to the binder).
const REMOVE_X: f32 = 40.0;

/// The first deck slot of that kind of card with no card on it (deck building's places: the
/// mechanic cards left, the character cards right).
pub(crate) fn free_slot(table: &[Card], kind: Kind) -> Option<(f32, f32)> {
    SLOTS
        .iter()
        .map(|&(mechanic, character)| if kind == Kind::Mechanic { mechanic } else { character })
        .find(|&(x, y)| !table.iter().any(|c| (c.x - x).abs() < CARD_W / 2.0 && (c.y - y).abs() < CARD_H / 2.0))
}

/// Each unit's deck slots (mechanic, character): a card of that kind on it.
pub(crate) fn slots_filled(table: &[Card]) -> [[bool; 2]; 3] {
    let on = |(x, y): (f32, f32), kind: Kind| table.iter().any(|c| c.kind == kind && (c.x - x).abs() < CARD_W / 2.0 && (c.y - y).abs() < CARD_H / 2.0);
    SLOTS.map(|(m, ch)| [on(m, Kind::Mechanic), on(ch, Kind::Character)])
}

/// A card's quad at a touch screen pixel.
fn card_quad(image: usize, x: f32, y: f32, [l, t, w, h]: [f32; 4]) -> wal_payload_common::images_d3d11::Quad {
    let (fx, fy) = ((x - CARD_W / 2.0) / 1920.0, (y - CARD_H / 2.0) / 1080.0);
    wal_payload_common::images_d3d11::Quad { image, rect: [l + fx * w, t + fy * h, CARD_W / 1920.0 * w, CARD_H / 1080.0 * h] }
}

/// The overlay's quads: the table's cards over the touch screen's part of the picture.
fn quads() -> Vec<wal_payload_common::images_d3d11::Quad> {
    let Some(rect) = touch_rect().filter(|r| r[2] > 0.0) else { return Vec::new() };
    let pictures = PICTURES.lock().unwrap();
    let table = TABLE.lock().unwrap();
    table
        .iter()
        .filter_map(|c| {
            let i = pictures.iter().position(|&(id, kind)| id == c.id && kind == c.kind)?;
            Some(card_quad(i, c.x, c.y, rect))
        })
        .collect()
}

fn hit(x: f32, y: f32, cx: f32, cy: f32) -> bool {
    (x - cx).abs() <= CARD_W / 2.0 && (y - cy).abs() <= CARD_H / 2.0
}

/// The card under the touch screen pixel, the topmost (the last drawn).
fn card_at(x: f32, y: f32) -> Option<usize> {
    TABLE.lock().unwrap().iter().rposition(|c| hit(x, y, c.x, c.y))
}

/// A place on the touch screen (fractions) in the main window's picture (fractions).
fn in_window((u, v): (f32, f32)) -> (f32, f32) {
    let [l, t, w, h] = touch_rect().unwrap_or([0.0, 0.0, 1.0, 1.0]);
    (l + u * w, t + v * h)
}

/// The touch overlay's finger filter: a new finger on a card is the payload's (a drag), and
/// every finger while the binder is open.
fn on_card(_id: u32, (u, v): (f32, f32)) -> bool {
    crate::gcb_binder::open() || card_at(u * 1920.0, v * 1080.0).is_some()
}

/// Every 8 ms: the binder's step (`gcb_binder`: its card on the table), and the fingers (the
/// mouse's, a touchpad's or touchscreen's, several at once) drag the cards they pressed on, a
/// finger on a card of the open binder takes it out; a card dropped at the left edge leaves
/// the table.
fn drag_loop() {
    // the drags: the finger, the card's serial, the finger's offset from the card's centre
    let mut drags: Vec<(u32, u32, f32, f32)> = Vec::new();
    let mut known: Vec<u32> = Vec::new();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(8));
        let stick = wal_payload_common::input(0);
        let gun = wal_payload_common::gun::gun_of_player_in_picture(0);
        if crate::gcb_binder::STARTER_ASKED.swap(false, Ordering::Relaxed) {
            place_deck(STARTER);
            drags.clear();
        }
        if let Some(k) = crate::gcb_binder::step(&stick, gun, std::time::Instant::now())
            && let Some((id, kind)) = crate::gcb_binder::card(k)
        {
            let mut table = TABLE.lock().unwrap();
            let (x, y) = free_slot(&table, kind).unwrap_or((960.0, 540.0));
            table.push(Card::new(id, kind, x, y));
            log!("gcb cards: {kind:?} card {id} on the table");
        }
        let fingers: Vec<(u32, (f32, f32))> = wal_payload_common::wm_touch_screen::fingers_down().into_iter().map(|(id, (u, v))| (id, (u * 1920.0, v * 1080.0))).collect();
        // the fingers lifted: their cards dropped
        drags.retain(|&(finger, serial, _, _)| {
            if fingers.iter().any(|(f, _)| *f == finger) {
                return true;
            }
            let mut table = TABLE.lock().unwrap();
            if let Some(i) = table.iter().position(|c| c.serial == serial && c.x < REMOVE_X) {
                let card = table.remove(i);
                log!("gcb cards: {:?} card {} off the table", card.kind, card.id);
            }
            false
        });
        // the new fingers: a card of the open binder taken out, a card of the table taken
        for &(finger, (x, y)) in &fingers {
            if known.contains(&finger) {
                continue;
            }
            if crate::gcb_binder::open() {
                if let Some((id, kind)) = crate::gcb_binder::take_at(in_window((x / 1920.0, y / 1080.0))) {
                    let card = Card::new(id, kind, x, y);
                    drags.push((finger, card.serial, 0.0, 0.0));
                    TABLE.lock().unwrap().push(card);
                    log!("gcb cards: {kind:?} card {id} on the table");
                }
                continue;
            }
            if let Some(i) = card_at(x, y) {
                let mut table = TABLE.lock().unwrap();
                // on top of the others
                let card = table.remove(i);
                drags.push((finger, card.serial, card.x - x, card.y - y));
                table.push(card);
            }
        }
        known = fingers.iter().map(|f| f.0).collect();
        // the drags: the cards follow their fingers
        let mut table = TABLE.lock().unwrap();
        for &(finger, serial, dx, dy) in &drags {
            if let (Some((_, (x, y))), Some(card)) = (fingers.iter().find(|f| f.0 == finger), table.iter_mut().find(|c| c.serial == serial)) {
                card.x = (x + dx).clamp(0.0, 1920.0);
                card.y = (y + dy).clamp(0.0, 1080.0);
            }
        }
    }
}

/// Every card of the game's card list (`param/cardidhash.bnd`'s names), the mechanic cards
/// first.
fn card_list() -> Vec<(u32, Kind)> {
    let data = std::fs::read("param/cardidhash.bnd").unwrap_or_default();
    let text = String::from_utf8_lossy(&data);
    let mut list: Vec<(u32, Kind)> = text.split('\0').filter_map(|s| s.strip_suffix(".bin")).filter_map(parse).filter(|(_, k)| *k != Kind::Special).collect();
    list.sort_by_key(|&(id, kind)| (kind as u8, id));
    list.dedup();
    list
}

/// The overlay's pictures (read once, on this thread): every card's, for the table's quads and
/// the binder; then the red dot over them (`gcb_screens::pointer`).
fn overlay() {
    let mut images = Vec::new();
    let mut found = Vec::new();
    let mut binder = Vec::new();
    for (id, kind) in card_list() {
        match crate::gcb_card_images::picture(id, kind) {
            Some(image) => {
                let picture = wal_payload_common::card_ui::Picture { w: image.w, h: image.h, bgra: image.bgra.clone() };
                binder.push((id, kind, std::sync::Arc::new(picture)));
                images.push(image);
                found.push((id, kind));
            }
            None => log!("gcb cards: no picture of {kind:?} card {id}"),
        }
    }
    log!("gcb cards: binder of {} cards", found.len());
    *PICTURES.lock().unwrap() = found;
    wal_payload_common::images_d3d11::init(images, quads);
    crate::gcb_binder::init(binder);
    crate::gcb_screens::pointer();
}

pub(crate) fn init(base: usize) {
    match unsafe { wal_payload_common::patches::detour(base + 0x2651e0, &[0x41, 0x56, 0x48, 0x83, 0xec, 0x50, 0x4c, 0x8b, 0xf1, 0x48, 0x8d, 0x4a, 0x04, 0x48, 0x8d, 0x54, 0x24, 0x68], check as *const () as usize) } {
        Some(t) => CHECK.store(t, Ordering::Relaxed),
        None => log!("gcb cards: the card code check not hooked (another build?)"),
    }
    initial_deck();
    wal_payload_common::wm_touch_screen::set_intercept_at(on_card);
    std::thread::spawn(overlay);
    std::thread::spawn(drag_loop);
}
