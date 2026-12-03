//! Mobile Suit Gundam U.C. Card Builder's card pictures, read from the game's own files:
//! `image/cardimage.bnd` and its patches (`cardimage_patchNN.bnd`, the later ones winning), BND4
//! archives of DCX (zlib) compressed TPF textures: `mcci<id, 9 digits>.tpf` the mechanic cards,
//! `chrci<id, 7 digits>.tpf` the character cards, each one a 128x256 BC7 DDS picture, the card in its top 128x179.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use wal_payload_common::images_d3d11::Image;
use wal_payload_common::log;

use crate::gcb_cards::Kind;

/// Where each picture is: the archive, the entry's offset and size.
fn index() -> &'static HashMap<String, (PathBuf, usize, usize)> {
    static INDEX: OnceLock<HashMap<String, (PathBuf, usize, usize)>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut files: Vec<PathBuf> = std::fs::read_dir("image")
            .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("cardimage") && n.ends_with(".bnd"))).collect())
            .unwrap_or_default();
        // the base archive first, then the patches by number
        files.sort_by_key(|p| p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.rsplit("patch").next()).and_then(|n| n.parse::<u32>().ok()).unwrap_or(0));
        let mut index = HashMap::new();
        for file in files {
            match entries(&file) {
                Ok(list) => {
                    for (name, off, size) in list {
                        index.insert(name, (file.clone(), off, size));
                    }
                }
                Err(e) => log!("gcb cards: {}: {e}", file.display()),
            }
        }
        log!("gcb cards: {} card picture(s)", index.len());
        index
    })
}

/// A BND4 archive's entries: name, offset, size (36-byte entries after its 0x40-byte header,
/// names in UTF-8).
fn entries(path: &Path) -> Result<Vec<(String, usize, usize)>, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    if !data.starts_with(b"BND4") {
        return Err("not a BND4 archive".into());
    }
    let u32_at = |o: usize| data.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let u64_at = |o: usize| data.get(o..o + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()) as usize);
    let count = u32_at(0xc).ok_or("short")?;
    let entry = u64_at(0x20).ok_or("short")?;
    let mut out = Vec::new();
    for i in 0..count {
        let o = 0x40 + i * entry;
        let (Some(size), Some(off), Some(name)) = (u64_at(o + 8), u32_at(o + 0x18), u32_at(o + 0x20)) else { break };
        let end = data[name..].iter().position(|&b| b == 0).map_or(data.len(), |n| name + n);
        out.push((String::from_utf8_lossy(&data[name..end]).into_owned(), off, size));
    }
    Ok(out)
}

fn file_name(id: u32, kind: Kind) -> String {
    match kind {
        Kind::Mechanic => format!("mcci{id:09}.tpf"),
        _ => format!("chrci{id:07}.tpf"),
    }
}

/// A card's picture (BGRA), `None`: none in the game's files.
pub(crate) fn picture(id: u32, kind: Kind) -> Option<Image> {
    let (path, off, size) = index().get(&file_name(id, kind))?;
    let mut file = std::fs::File::open(path).ok()?;
    use std::io::{Read, Seek, SeekFrom};
    file.seek(SeekFrom::Start(*off as u64)).ok()?;
    let mut blob = vec![0u8; *size];
    file.read_exact(&mut blob).ok()?;
    // DCX: "DCA\0" then its header size (big endian), the zlib stream after it
    let at = blob.windows(4).position(|w| w == b"DCA\0")?;
    let header = u32::from_be_bytes(blob.get(at + 4..at + 8)?.try_into().ok()?) as usize;
    let tpf = miniz_oxide::inflate::decompress_to_vec_zlib(blob.get(at + header..)?).ok()?;
    // TPF: its first texture's offset at 0x10, a DDS (DX10 header: the data at +148)
    let dds = u32::from_le_bytes(tpf.get(0x10..0x14)?.try_into().ok()?) as usize;
    let h = u32::from_le_bytes(tpf.get(dds + 12..dds + 16)?.try_into().ok()?);
    let w = u32::from_le_bytes(tpf.get(dds + 16..dds + 20)?.try_into().ok()?);
    let format = u32::from_le_bytes(tpf.get(dds + 128..dds + 132)?.try_into().ok()?);
    if format != 98 && format != 99 {
        log!("gcb cards: {}: DXGI format {format}, not BC7", file_name(id, kind));
        return None;
    }
    let data = tpf.get(dds + 148..)?;
    let mut pixels = vec![0u32; (w * h) as usize];
    texture2ddecoder::decode_bc7(data, w as usize, h as usize, &mut pixels).ok()?;
    // the card in the texture's top rows (63 x 88 mm at its width), empty below
    let card_h = ((w as f32 * 88.0 / 63.0).round() as u32).min(h);
    let bgra = pixels[..(w * card_h) as usize].iter().flat_map(|p| p.to_le_bytes()).collect();
    Some(Image { w, h: card_h, bgra })
}
