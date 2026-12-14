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
//! The card is chosen in a card binder over the top screen (`mushiking_binder`). A card's
//! picture is its scan when one is in the card
//! folder (`WAL_RINGEDGE_MUSHIKING_ART`, default `WindowsLoader\mushiking-cards`: `<barcode
//! digits>.jpg` or `.png`), else a face drawn from the game's data (its family's texture,
//! `fs_root\BANK_game\spr_scan_gc_silhouette_<family>.dds`; the beetles exist only as 3D
//! models).

use std::sync::Mutex;

use wal_payload_common::card_ui::{Canvas, Picture, look};
use wal_payload_common::d3d9_quads::Image;
use wal_payload_common::{log, serial};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

/// The card table (RVA), its entries and their size.
const TABLE: usize = 0x225c28;
const ENTRIES: usize = 0x28;
const ENTRY: usize = 0x84;
/// The barcode's series (the cards sold).
const SERIES: u32 = 2;
/// The families, in the barcode's order.
pub(crate) const FAMILIES: [(&str, &str); 6] = [("org", "Organic"), ("arm", "Armour"), ("mtl", "Metal"), ("cry", "Crystal"), ("mec", "Mechanic"), ("bio", "Bio")];
/// A card picture's size (a trading card).
pub(crate) const CARD_W: u32 = 368;
pub(crate) const CARD_H: u32 = 508;

#[derive(Clone)]
pub(crate) struct Card {
    /// Its `CARD_PARAMS` entry.
    pub id: i32,
    pub name: String,
    pub title: String,
    pub skill: String,
    pub family: usize,
    pub edition: u32,
    /// Its variant of the beetle (0-2: the same beetle's other cards).
    pub variant: u32,
    /// The barcode's digits (the scan: these and CR).
    pub code: String,
}

impl Card {
    /// Its edition's name (none: the plain card).
    pub(crate) fn edition_name(&self) -> &'static str {
        match self.edition {
            1 => "SPECIAL",
            3 => "MARK II",
            _ => "",
        }
    }
}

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
    log!("mushiking: barcode scanner on {port}, {} cards", cards.len());
    crate::mushiking_binder::init(cards);
}

/// Scans a card: its barcode read by the game at its next poll.
pub(crate) fn scan(card: &Card) {
    log!("mushiking: card {} ({}) scanned: {}", card.id, card.name, card.code);
    let mut scan = SCAN.lock().unwrap();
    scan.clear();
    scan.extend_from_slice(card.code.as_bytes());
    scan.push(b'\r');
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
            cards.push(Card { id, name: line(2), title: line(3), skill: line(4), family: family as usize, edition: edition as u32, variant: variant as u32, code });
        }
        i += 5;
    }
    cards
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
pub(crate) fn picture(card: &Card) -> Picture {
    let dir = std::env::var("WAL_RINGEDGE_MUSHIKING_ART").unwrap_or_else(|_| "WindowsLoader\\mushiking-cards".into());
    for ext in ["jpg", "png"] {
        if let Ok(bytes) = std::fs::read(format!("{dir}\\{}.{ext}", card.code))
            && let Some(p) = wal_payload_common::card_ui::load_image(&bytes, CARD_W, CARD_H)
        {
            return p;
        }
    }
    face(card)
}

/// A card face from the game's data: its family's texture, its name, title, skill, family and
/// barcode.
fn face(card: &Card) -> Picture {
    let (w, h) = (CARD_W as i32, CARD_H as i32);
    let mut c = Canvas::new(w, h, 1.0);
    let (key, family) = FAMILIES[card.family];
    if let Some(tex) = dds(&format!("fs_root\\BANK_game\\spr_scan_gc_silhouette_{key}.dds")) {
        c.picture(&Picture { w: tex.w, h: tex.h, bgra: tex.bgra }, 0.0, 0.0, w as f32, h as f32, 1.0);
    } else {
        c.fill_rect(0.0, 0.0, w as f32, h as f32, look::TILE);
    }
    c.frame((6.0, 6.0), (w as f32 - 6.0, h as f32 - 6.0), 14.0, 0x00000000, look::INK, 2.0);
    // the family on top, the name and title below, the skill and barcode at the bottom
    c.fill_rect(16.0, 18.0, w as f32 - 16.0, 50.0, 0xB0000000);
    let head = format!("{}  {}", family.to_uppercase(), card.variant + 1);
    c.write_at(26.0, 22.0, look::INK, &head, 24.0);
    let edition = card.edition_name();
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
    Picture { w: CARD_W, h: CARD_H, bgra: c.bgra() }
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
