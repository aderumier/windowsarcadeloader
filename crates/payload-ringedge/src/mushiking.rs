//! Mushiking Battle - Gacchu Guts' card barcode scanner (`WAL_RINGEDGE_MUSHIKING_SCANNER=COM1`):
//! a virtual beetle card.
//!
//! The scanner is a serial barcode reader. The game sends it commands framed STX `Z4` / `C2` /
//! `C1` / `L3` ETX (its class at 0x47ff10: send, 0x480080: the state machine) and takes a reply
//! starting with CR as done (none within 166 ms: sent again, a communication error after 3).
//! Then it waits for scans: `310444` + 8 digits + CR (decoded at 0x47fcc0). The 8 digits are
//! a number whose low 6 nibbles, reversed, hold the card: series (bits 21+), edition (16-20),
//! beetle (11-15, the card table's index + 1), group (7-10, + 1), variant (4-6, + 1) and a
//! check nibble (the sum of the four fields before it). The card table (0x625c28, 40 entries
//! of 0x84 bytes: group +4, beetle +8, each variant's card id +0x54 + 8 v, -1: none) gives the
//! card (its lookup at 0x440600 takes beetles 0-8, groups 0-5, variants 0-2).
//!
//! The card is chosen on a picker drawn over the top screen (`screenshot::set_overlay`) with
//! the game's own picture of the card when it has one (`fs_root\BANK_scan\spr_mushiking_<id>
//! .dds`) and its English name (`carddata.dat`, `CARD_PARAMS`): player 1's b1 / b2 browse the
//! cards, b3 / b4 by 10, `card` scans the selected one. The picker shows while browsing and
//! after a scan. The selected card is kept in `WindowsLoader\mushiking-card.txt`.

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
/// The barcode's series: the first.
const SERIES: u32 = 1;
const SHOWN: Duration = Duration::from_secs(4);
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT: Duration = Duration::from_millis(80);

struct Card {
    /// The game's card id (its picture, its `CARD_PARAMS` entry).
    id: i32,
    name: String,
    title: String,
    /// The scan the reader sends.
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

/// Device resources: the card pictures made so far, the label of the selected card (its
/// index), a dark backdrop, the state block.
struct Res {
    device: usize,
    pictures: HashMap<i32, P>,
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
    let names = names();
    let cards = unsafe { table(exe, &names) };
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

/// The barcode of the card in table entry (group, beetle), that variant.
fn barcode(group: u32, beetle: u32, variant: u32) -> String {
    let (edition, b, c, d) = (0u32, beetle + 1, group + 1, variant + 1);
    let fields = (SERIES << 21) | (edition << 16) | (b << 11) | (c << 7) | (d << 4) | ((edition + b + c + d) & 0xF);
    let reversed = (0..6).fold(0u32, |v, i| (v << 4) | ((fields >> (i * 4)) & 0xF));
    format!("310444{reversed:08}")
}

/// `CARD_PARAMS`' names and titles by card id.
fn names() -> HashMap<i32, (String, String)> {
    let mut names = HashMap::new();
    let Ok(text) = std::fs::read("carddata.dat") else { return names };
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let Some(start) = lines.iter().position(|l| *l == "CARD_PARAMS") else { return names };
    let mut i = start + 1;
    while let Some(id) = lines.get(i).and_then(|l| l.strip_prefix("[[")).and_then(|l| l.strip_suffix("]]")).and_then(|n| n.trim().parse().ok()) {
        let line = |k: usize| lines.get(i + k).map_or(String::new(), |s| s.to_string());
        names.insert(id, (line(2), line(3)));
        i += 5;
    }
    names
}

/// The cards the scanner can give: each table entry's variants the game's lookup accepts.
unsafe fn table(exe: usize, names: &HashMap<i32, (String, String)>) -> Vec<Card> {
    let mut cards = Vec::new();
    for e in 0..ENTRIES {
        let field = |off: usize| unsafe { ((exe + TABLE + e * ENTRY + off) as *const i32).read_unaligned() };
        let (group, beetle) = (field(4), field(8));
        if !(0..6).contains(&group) || !(0..9).contains(&beetle) {
            continue;
        }
        for v in 0..3 {
            let id = field(0x54 + v * 8);
            if id < 0 {
                continue;
            }
            let (name, title) = names.get(&id).cloned().unwrap_or_else(|| (format!("Card {id}"), String::new()));
            cards.push(Card { id, name, title, code: barcode(group as u32, beetle as u32, v as u32) });
        }
    }
    cards.sort_by_key(|c| c.id);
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

/// The game's picture of card `id` (DXT5 DDS), BGRA.
fn picture(id: i32) -> Option<Image> {
    let data = std::fs::read(format!("fs_root\\BANK_scan\\spr_mushiking_{id:03}.dds")).ok()?;
    if data.get(..4)? != b"DDS " || data.get(84..88)? != b"DXT5" {
        return None;
    }
    let word = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
    let (h, w) = (word(12) as usize, word(16) as usize);
    Some(Image { w: w as u32, h: h as u32, bgra: dxt5(data.get(128..)?, w, h)? })
}

/// A DXT5 (BC3) picture decoded, BGRA.
fn dxt5(data: &[u8], w: usize, h: usize) -> Option<Vec<u8>> {
    let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
    let blocks = data.get(..bw * bh * 16)?;
    let mut out = vec![0u8; w * h * 4];
    let rgb = |c: u16| [((c & 0x1F) as u32 * 255 / 31) as u8, (((c >> 5) & 0x3F) as u32 * 255 / 63) as u8, ((c >> 11) as u32 * 255 / 31) as u8];
    for (n, block) in blocks.chunks_exact(16).enumerate() {
        let (bx, by) = (n % bw * 4, n / bw * 4);
        let (a0, a1) = (block[0] as u32, block[1] as u32);
        let mut alphas = [a0, a1, 0, 0, 0, 0, 0, 0];
        for i in 2..8 {
            alphas[i] = if a0 > a1 { (a0 * (8 - i as u32) + a1 * (i as u32 - 1)) / 7 } else if i < 6 { (a0 * (6 - i as u32) + a1 * (i as u32 - 1)) / 5 } else if i == 6 { 0 } else { 255 };
        }
        let abits = block[2..8].iter().rev().fold(0u64, |v, &b| (v << 8) | b as u64);
        let (c0, c1) = (u16::from_le_bytes([block[8], block[9]]), u16::from_le_bytes([block[10], block[11]]));
        let (p0, p1) = (rgb(c0), rgb(c1));
        let mix = |a: u8, b: u8, wa: u32, wb: u32| ((a as u32 * wa + b as u32 * wb) / (wa + wb)) as u8;
        let colors = [p0, p1, [0, 1, 2].map(|k| mix(p0[k], p1[k], 2, 1)), [0, 1, 2].map(|k| mix(p0[k], p1[k], 1, 2))];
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
            let id = state.cards[i].id;
            res.pictures.entry(id).or_insert_with(|| picture(id).map_or(std::ptr::null_mut(), |image| texture(dev, &image)));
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
            for (i, size, side) in shown {
                let tex = res.pictures[&state.cards[i].id];
                if tex.is_null() {
                    continue;
                }
                let s = size * big;
                let x = x0 + sw / 2.0 + side * (big * 0.4 + s / 2.0 + 0.02 * sh) - s / 2.0;
                quad(dev, tex, (x, y0 + sh * 0.45 - s / 2.0, s, s));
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
    fn barcode_decodes_as_the_game_does() {
        // the game's decoding (0x47fcc0)
        let code = barcode(3, 5, 2);
        assert!(code.starts_with("310444") && code.len() == 14);
        let n: u32 = code[6..].parse().unwrap();
        let u = (((n & 0xF) << 20) | ((n & 0xF0) << 12) | ((n & 0xF00) << 4) | ((n >> 4) & 0xF00) | ((n >> 12) & 0xF0) | ((n >> 20) & 0xF)) as i32;
        let (a, b, c, d) = ((u >> 16) & 0x1F, (u >> 11) & 0x1F, (u >> 7) & 0xF, (u >> 4) & 7);
        assert_eq!((a, b, c, d, u >> 21), (0, 6, 4, 3, 1));
        assert_eq!((a + b + c + d ^ u) & 0xF, 0);
    }
}
