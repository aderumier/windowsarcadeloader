//! Mushiking Battle - Gacchu Guts' card barcode scanner (`WAL_RINGEDGE_MUSHIKING_SCANNER=COM1`):
//! a virtual beetle card.
//!
//! The scanner is a serial barcode reader. The game sends it commands framed STX `Z4` / `C2` /
//! `C1` / `L3` ETX (its class at 0x47ff10: send, 0x480080: the state machine) and takes a reply
//! starting with CR as done (none within 166 ms: sent again, a communication error after 3).
//! Then it waits for scans: `310444` + 8 digits + CR (decoded at 0x47fcc0). The 8 digits are
//! a number whose low 6 nibbles, reversed, hold the card: series (bits 21+: 2 on the cards
//! sold), edition (16-20), beetle (11-15, + 1), family (7-10, + 1), variant (4-6, + 1) and a
//! check nibble (the sum of the four fields before it); checked against real cards' barcodes.
//! The card table (0x625c28, 40 entries of 0x84 bytes: family +4, beetle +8, each variant's
//! model +0x54 + 8 v, -1: none) says which cards exist (its lookup at 0x440600 takes beetles
//! 0-8, families 0-5, variants 0-2). The cards are `carddata.dat`'s `CARD_PARAMS` (beetle,
//! -, -, family, edition, variant, -; their English name, title and skill).
//!
//! The card is chosen on a picker drawn over the top screen (`screenshot::set_overlay`):
//! player 1's b1 / b2 browse the cards, b3 / b4 by 10, `card` scans the selected one. The
//! picker shows while browsing and after a scan. The selected card is kept in
//! `WindowsLoader\mushiking-card.txt`. A card's picture is its scan when one is in the card
//! folder (`WAL_RINGEDGE_MUSHIKING_ART`, default `WindowsLoader\mushiking-cards`: `<barcode
//! digits>.jpg` or `.png`), else a face drawn from the game's data (its family's texture,
//! `fs_root\BANK_game\spr_scan_gc_silhouette_<family>.dds`; the beetles exist only as 3D
//! models).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use wal_payload_common::card_ui::{Canvas, look};
use wal_payload_common::d3d9_quads::{Image, draw_over, lost, quad, release, state_block, texture};
use wal_payload_common::{log, screenshot, serial};
use wal_protocol::button;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

type P = *mut c_void;

/// The card table (RVA), its entries and their size.
const TABLE: usize = 0x225c28;
const ENTRIES: usize = 0x28;
const ENTRY: usize = 0x84;
const SELECTION: &str = "WindowsLoader\\mushiking-card.txt";
/// The barcode's series (the cards sold).
const SERIES: u32 = 2;
/// The families, in the barcode's order.
const FAMILIES: [(&str, &str); 6] = [("org", "Organic"), ("arm", "Armour"), ("mtl", "Metal"), ("cry", "Crystal"), ("mec", "Mechanic"), ("bio", "Bio")];
/// A card picture's size (a trading card).
const CARD_W: u32 = 368;
const CARD_H: u32 = 508;
const SHOWN: Duration = Duration::from_secs(4);
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT: Duration = Duration::from_millis(80);

struct Card {
    /// Its `CARD_PARAMS` entry.
    id: i32,
    name: String,
    title: String,
    skill: String,
    family: usize,
    edition: u32,
    /// The barcode's digits (the scan: these and CR).
    code: String,
}

struct State {
    cards: Vec<Card>,
    selected: usize,
    held: u32,
    moved: Instant,
    shown_until: Option<Instant>,
    res: Option<Res>,
}

/// Device resources: the card pictures made so far (by card), the label of the selected card
/// (its index), a dark backdrop, the state block.
struct Res {
    device: usize,
    pictures: HashMap<usize, P>,
    label: (usize, P),
    backdrop: P,
    states: P,
}

unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// A scan waiting to be read by the game.
static SCAN: Mutex<Vec<u8>> = Mutex::new(Vec::new());

pub(crate) fn init() {
    let Ok(port) = std::env::var("WAL_RINGEDGE_MUSHIKING_SCANNER") else { return };
    let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    let cards = unsafe { cards(exe) };
    serial::install_streaming(port.trim(), reply, idle);
    if cards.is_empty() {
        log!("mushiking: no card table at {TABLE:#x}, barcode scanner without cards");
        return;
    }
    let saved = std::fs::read_to_string(SELECTION).ok().and_then(|s| s.trim().parse::<i32>().ok());
    let selected = saved.and_then(|id| cards.iter().position(|c| c.id == id)).unwrap_or(0);
    log!("mushiking: barcode scanner on {port}, {} cards, card {} selected", cards.len(), cards[selected].id);
    *STATE.lock().unwrap() = Some(State { cards, selected, held: 0, moved: Instant::now(), shown_until: None, res: None });
    screenshot::set_overlay(draw, reset);
}

/// The scanner's commands (STX .. ETX): each done (CR).
fn reply(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for cmd in data.split(|&b| b == 0x02).filter_map(|c| c.split(|&b| b == 0x03).next()).filter(|c| !c.is_empty()) {
        log!("mushiking: scanner command {}", String::from_utf8_lossy(cmd));
        out.push(b'\r');
    }
    out
}

/// The scan, once.
fn idle() -> Vec<u8> {
    std::mem::take(&mut *SCAN.lock().unwrap())
}

/// The barcode digits of a card.
fn barcode(family: u32, beetle: u32, variant: u32, edition: u32) -> String {
    let (b, c, d) = (beetle + 1, family + 1, variant + 1);
    let fields = (SERIES << 21) | (edition << 16) | (b << 11) | (c << 7) | (d << 4) | ((edition + b + c + d) & 0xF);
    let reversed = (0..6).fold(0u32, |v, i| (v << 4) | ((fields >> (i * 4)) & 0xF));
    format!("310444{reversed:08}")
}

/// The cards the game knows (`CARD_PARAMS`) that its card table has.
unsafe fn cards(exe: usize) -> Vec<Card> {
    let mut exists = std::collections::HashSet::new();
    for e in 0..ENTRIES {
        let field = |off: usize| unsafe { ((exe + TABLE + e * ENTRY + off) as *const i32).read_unaligned() };
        for v in 0..3 {
            if field(0x54 + v * 8) >= 0 {
                exists.insert((field(4), field(8), v as i32));
            }
        }
    }
    let mut cards = Vec::new();
    let Ok(text) = std::fs::read("carddata.dat") else { return cards };
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let Some(start) = lines.iter().position(|l| *l == "CARD_PARAMS") else { return cards };
    let mut i = start + 1;
    while let Some(id) = lines.get(i).and_then(|l| l.strip_prefix("[[")).and_then(|l| l.strip_suffix("]]")).and_then(|n| n.trim().parse::<i32>().ok()) {
        let line = |k: usize| lines.get(i + k).map_or(String::new(), |s| s.to_string());
        let p: Vec<i32> = line(1).split(',').filter_map(|n| n.trim().parse().ok()).collect();
        if let [beetle, _, _, family, edition, variant, ..] = p[..]
            && (0..9).contains(&beetle)
            && (0..6).contains(&family)
            && edition >= 0
            && exists.contains(&(family, beetle, variant))
        {
            let code = barcode(family as u32, beetle as u32, variant as u32, edition as u32);
            cards.push(Card { id, name: line(2), title: line(3), skill: line(4), family: family as usize, edition: edition as u32, code });
        }
        i += 5;
    }
    cards
}

fn update(state: &mut State) {
    const BROWSE: [(u32, isize); 4] = [(button::B1, -1), (button::B2, 1), (button::B3, -10), (button::B4, 10)];
    let stick = wal_payload_common::input(0);
    let now = Instant::now();
    let mut held = 0;
    for (b, _) in BROWSE {
        if stick.pressed(b) {
            held |= b;
        }
    }
    if stick.pressed(button::CARD) {
        held |= button::CARD;
    }
    let pressed = held & !state.held;
    let mut step = 0;
    for (b, n) in BROWSE {
        if pressed & b != 0 {
            step += n;
            state.moved = now + REPEAT_DELAY - REPEAT;
        } else if held & b != 0 && now.duration_since(state.moved) >= REPEAT {
            step += n;
            state.moved = now;
        }
    }
    if step != 0 {
        let len = state.cards.len() as isize;
        state.selected = (state.selected as isize + step).rem_euclid(len) as usize;
        state.shown_until = Some(now + SHOWN);
        let _ = std::fs::write(SELECTION, state.cards[state.selected].id.to_string());
    }
    if pressed & button::CARD != 0 {
        let card = &state.cards[state.selected];
        log!("mushiking: card {} ({}) scanned: {}", card.id, card.name, card.code);
        let mut scan = SCAN.lock().unwrap();
        scan.clear();
        scan.extend_from_slice(card.code.as_bytes());
        scan.push(b'\r');
        state.shown_until = Some(now + SHOWN);
    }
    state.held = held;
}

/// A DDS texture (DXT1 / DXT5) of the game, BGRA.
fn dds(path: &str) -> Option<Image> {
    let data = std::fs::read(path).ok()?;
    if data.get(..4)? != b"DDS " {
        return None;
    }
    let word = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
    let (h, w) = (word(12) as usize, word(16) as usize);
    let alpha = match data.get(84..88)? {
        b"DXT5" => true,
        b"DXT1" => false,
        _ => return None,
    };
    Some(Image { w: w as u32, h: h as u32, bgra: dxt(data.get(128..)?, w, h, alpha)? })
}

/// The card's picture: its scan in the card folder, else a face drawn from the game's data.
fn picture(card: &Card) -> Image {
    let dir = std::env::var("WAL_RINGEDGE_MUSHIKING_ART").unwrap_or_else(|_| "WindowsLoader\\mushiking-cards".into());
    for ext in ["jpg", "png"] {
        if let Ok(bytes) = std::fs::read(format!("{dir}\\{}.{ext}", card.code))
            && let Some(p) = wal_payload_common::card_ui::load_image(&bytes, CARD_W, CARD_H)
        {
            return Image { w: p.w, h: p.h, bgra: p.bgra };
        }
    }
    face(card)
}

/// A card face from the game's data: its family's texture, its name, title, skill, family and
/// barcode.
fn face(card: &Card) -> Image {
    let (w, h) = (CARD_W as i32, CARD_H as i32);
    let mut c = Canvas::new(w, h, 1.0);
    let (key, family) = FAMILIES[card.family];
    if let Some(tex) = dds(&format!("fs_root\\BANK_game\\spr_scan_gc_silhouette_{key}.dds")) {
        let p = wal_payload_common::card_ui::Picture { w: tex.w, h: tex.h, bgra: tex.bgra };
        c.picture(&p, 0.0, 0.0, w as f32, h as f32, 1.0);
    } else {
        c.fill_rect(0.0, 0.0, w as f32, h as f32, look::TILE);
    }
    c.frame((6.0, 6.0), (w as f32 - 6.0, h as f32 - 6.0), 14.0, 0x00000000, look::INK, 2.0);
    // the family on top, the name and title below, the skill and barcode at the bottom
    c.fill_rect(16.0, 18.0, w as f32 - 16.0, 50.0, 0xB0000000);
    c.write_at(26.0, 22.0, look::INK, &family.to_uppercase(), 24.0);
    let edition = match card.edition {
        1 => "SPECIAL",
        3 => "MARK II",
        _ => "",
    };
    if !edition.is_empty() {
        let x = w as f32 - 26.0 - c.measure_at(edition, 24.0);
        c.write_at(x, 22.0, look::ACCENT, edition, 24.0);
    }
    c.fill_rect(16.0, h as f32 - 200.0, w as f32 - 16.0, h as f32 - 16.0, 0xC0000000);
    c.font = 16.0;
    let mut y = h as f32 - 192.0;
    for line in c.wrap(&card.title, w as f32 - 48.0).into_iter().take(2) {
        c.write_at(26.0, y, look::DIM, &line, 16.0);
        y += 20.0;
    }
    c.font = 32.0;
    for line in c.wrap(&card.name, w as f32 - 48.0).into_iter().take(2) {
        let line = c.fitted(&line, w as f32 - 48.0);
        c.write_at(26.0, y, look::INK, &line, 32.0);
        y += 36.0;
    }
    c.write_at(26.0, h as f32 - 74.0, look::ACTION, "SKILL", 16.0);
    c.font = 16.0;
    let skill = c.fitted(&card.skill, w as f32 - 100.0);
    c.write_at(80.0, h as f32 - 74.0, look::INK, &skill, 16.0);
    c.write_at(26.0, h as f32 - 46.0, look::FAINT, &card.code, 16.0);
    Image { w: CARD_W, h: CARD_H, bgra: c.bgra() }
}

/// A DXT1 (BC1) or DXT5 (BC3) picture decoded, BGRA.
fn dxt(data: &[u8], w: usize, h: usize, alpha: bool) -> Option<Vec<u8>> {
    let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
    let size = if alpha { 16 } else { 8 };
    let blocks = data.get(..bw * bh * size)?;
    let mut out = vec![0u8; w * h * 4];
    let rgb = |c: u16| [((c & 0x1F) as u32 * 255 / 31) as u8, (((c >> 5) & 0x3F) as u32 * 255 / 63) as u8, ((c >> 11) as u32 * 255 / 31) as u8];
    for (n, block) in blocks.chunks_exact(size).enumerate() {
        let (bx, by) = (n % bw * 4, n / bw * 4);
        // DXT1: the color block alone, opaque
        let mut opaque = [0xFFu8; 16];
        let block: &[u8] = if alpha {
            block
        } else {
            opaque[2..8].fill(0);
            opaque[8..].copy_from_slice(block);
            &opaque
        };
        let (a0, a1) = (block[0] as u32, block[1] as u32);
        let mut alphas = [a0, a1, 0, 0, 0, 0, 0, 0];
        for i in 2..8 {
            alphas[i] = if a0 > a1 { (a0 * (8 - i as u32) + a1 * (i as u32 - 1)) / 7 } else if i < 6 { (a0 * (6 - i as u32) + a1 * (i as u32 - 1)) / 5 } else if i == 6 { 0 } else { 255 };
        }
        let abits = block[2..8].iter().rev().fold(0u64, |v, &b| (v << 8) | b as u64);
        let (c0, c1) = (u16::from_le_bytes([block[8], block[9]]), u16::from_le_bytes([block[10], block[11]]));
        let (p0, p1) = (rgb(c0), rgb(c1));
        let mix = |a: u8, b: u8, wa: u32, wb: u32| ((a as u32 * wa + b as u32 * wb) / (wa + wb)) as u8;
        // (DXT1's three-color blocks: the middle color, then black)
        let colors = if !alpha && c0 <= c1 {
            [p0, p1, [0, 1, 2].map(|k| mix(p0[k], p1[k], 1, 1)), [0, 0, 0]]
        } else {
            [p0, p1, [0, 1, 2].map(|k| mix(p0[k], p1[k], 2, 1)), [0, 1, 2].map(|k| mix(p0[k], p1[k], 1, 2))]
        };
        let cbits = u32::from_le_bytes([block[12], block[13], block[14], block[15]]);
        for p in 0..16 {
            let (x, y) = (bx + p % 4, by + p / 4);
            if x >= w || y >= h {
                continue;
            }
            let c = colors[((cbits >> (p * 2)) & 3) as usize];
            let a = alphas[((abits >> (p * 3)) & 7) as usize] as u8;
            out[(y * w + x) * 4..][..4].copy_from_slice(&[c[0], c[1], c[2], a]);
        }
    }
    Some(out)
}

/// The selected card's name, title and place in the list.
fn label(card: &Card, n: usize, total: usize) -> Image {
    let (w, h) = (512, 72);
    let mut canvas = Canvas::new(w, h, 2.0);
    let name = canvas.fitted(&card.name, w as f32 - 16.0);
    let x = (w as f32 - canvas.measure(&name)) / 2.0;
    canvas.write(x, 4.0, look::INK, &name);
    let mut small = Canvas::new(w, 30, 1.0);
    let sub = format!("{}  ({}/{})", card.title, n + 1, total);
    let sub = small.fitted(&sub, w as f32 - 16.0);
    let x = (w as f32 - small.measure(&sub)) / 2.0;
    small.write(x, 2.0, look::DIM, &sub);
    let mut bgra = canvas.bgra();
    let row = w as usize * 4;
    for (y, line) in small.bgra().chunks_exact(row).enumerate() {
        bgra[(40 + y) * row..][..row].copy_from_slice(line);
    }
    Image { w: w as u32, h: h as u32, bgra }
}

unsafe fn reset(_dev: P) {
    if let Some(state) = STATE.lock().unwrap().as_mut()
        && let Some(res) = state.res.take()
    {
        unsafe {
            for t in res.pictures.into_values() {
                release(t);
            }
            release(res.label.1);
            release(res.backdrop);
            release(res.states);
        }
    }
}

unsafe fn draw(dev: P, _window: P) -> Option<P> {
    let mut guard = STATE.lock().unwrap();
    let state = guard.as_mut()?;
    update(state);
    if state.shown_until.is_none_or(|t| Instant::now() >= t) {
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
            let backdrop = texture(dev, &Image { w: 1, h: 1, bgra: vec![0, 0, 0, 0xC0] });
            state.res = Some(Res { device: dev as usize, pictures: HashMap::new(), label: (usize::MAX, std::ptr::null_mut()), backdrop, states });
        }
        let len = state.cards.len();
        let shown = [(len - 1, 0.5f32, -1.0f32), (1, 0.5, 1.0), (0, 0.8, 0.0)].map(|(offset, size, side)| ((state.selected + offset) % len, size, side));
        let res = state.res.as_mut().unwrap();
        for (i, _, _) in shown {
            res.pictures.entry(i).or_insert_with(|| texture(dev, &picture(&state.cards[i])));
        }
        if res.label.0 != state.selected {
            release(res.label.1);
            res.label = (state.selected, texture(dev, &label(&state.cards[state.selected], state.selected, len)));
        }
        let res = state.res.as_ref().unwrap();
        // the top screen of a cabinet's screens, else the whole picture
        let top = wal_payload_common::rotate_d3d9::screens().and_then(|s| s.views.first().map(|v| v.0));
        draw_over(dev, res.states, |w, h| {
            let [x0, y0, sw, sh] = top.map_or([0.0, 0.0, w as f32, h as f32], |r| r.map(|v| v as f32));
            let big = 0.5 * sh;
            let panel_w = (big * 2.6).min(sw);
            let panel = (x0 + (sw - panel_w) / 2.0, y0 + sh * 0.5 - big * 0.62, panel_w, big * 1.5);
            quad(dev, res.backdrop, panel);
            let aspect = CARD_W as f32 / CARD_H as f32;
            for (i, size, side) in shown {
                let tex = res.pictures[&i];
                if tex.is_null() {
                    continue;
                }
                let (ch, cw) = (size * big, size * big * aspect);
                let x = x0 + sw / 2.0 + side * (big * 0.8 * aspect / 2.0 + cw / 2.0 + 0.02 * sh) - cw / 2.0;
                quad(dev, tex, (x, y0 + sh * 0.45 - ch / 2.0, cw, ch));
            }
            if !res.label.1.is_null() {
                let lw = (panel_w * 0.9).min(512.0 * sh / 768.0);
                quad(dev, res.label.1, (x0 + (sw - lw) / 2.0, y0 + sh * 0.45 + big * 0.42, lw, lw * 72.0 / 512.0));
            }
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn barcodes_of_real_cards() {
        // version 1 cards' backs: G04 Iron Knight Actaeon, G22 Water Actaeon, G36 Golden Tiger W
        assert_eq!(barcode(1, 0, 0, 0), "31044404296708");
        assert_eq!(barcode(4, 0, 0, 0), "31044407970820");
        assert_eq!(barcode(5, 8, 0, 0), "31044400111620");
    }
}
