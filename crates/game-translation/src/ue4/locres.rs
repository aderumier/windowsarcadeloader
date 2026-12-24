//! A UE4 localization resource (`.locres`), namespace -> key -> (source, translation), in two
//! layouts:
//!
//! - version 1 ("compact", UE 4.20: JoJo): the magic GUID, the version, the offset of the string
//!   array, then per namespace its keys, each with the CRC of the source it translates (a
//!   translation of another source is ignored) and an index in the string array;
//! - the first layout (UE 4.12: Magician's Dead), no magic and no string array: per namespace
//!   its keys, each with the source's CRC and the translation.

use std::collections::BTreeMap;

const MAGIC: [u32; 4] = [0x7574140E, 0xFC034A67, 0x9D90154A, 0x1B7F37C3];

/// `FCrc::StrCrc32`: the CRC-32 of each UTF-16 unit taken as 4 little-endian bytes.
pub fn str_crc32(s: &str) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB88320 ^ (c >> 1) } else { c >> 1 };
        }
        *t = c;
    }
    let mut crc = !0u32;
    for unit in s.encode_utf16() {
        let mut c = unit as u32;
        for _ in 0..4 {
            crc = (crc >> 8) ^ table[((crc ^ c) & 0xFF) as usize];
            c >>= 8;
        }
    }
    !crc
}

/// An `FString` (negative length: UTF-16, with its NUL).
pub fn put_fstring(out: &mut Vec<u8>, s: &str) {
    let w: Vec<u16> = s.encode_utf16().collect();
    if w.is_empty() {
        out.extend(0i32.to_le_bytes());
        return;
    }
    out.extend((-(w.len() as i32 + 1)).to_le_bytes());
    for c in w {
        out.extend(c.to_le_bytes());
    }
    out.extend([0, 0]);
}

/// Namespace -> key -> (source, translation).
#[derive(Default)]
pub struct Resource(pub BTreeMap<String, BTreeMap<String, (String, String)>>);

impl Resource {
    pub fn write(&self) -> Vec<u8> {
        let mut strings: Vec<&str> = Vec::new();
        let mut index = BTreeMap::new();
        let mut out = Vec::new();
        for m in MAGIC {
            out.extend(m.to_le_bytes());
        }
        out.push(1);
        let offset_at = out.len();
        out.extend(0i64.to_le_bytes());
        out.extend((self.0.len() as u32).to_le_bytes());
        for (namespace, keys) in &self.0 {
            put_fstring(&mut out, namespace);
            out.extend((keys.len() as u32).to_le_bytes());
            for (key, (source, translation)) in keys {
                let i = *index.entry(translation.as_str()).or_insert_with(|| {
                    strings.push(translation);
                    strings.len() - 1
                });
                put_fstring(&mut out, key);
                out.extend(str_crc32(source).to_le_bytes());
                out.extend((i as i32).to_le_bytes());
            }
        }
        let offset = out.len() as i64;
        out[offset_at..offset_at + 8].copy_from_slice(&offset.to_le_bytes());
        out.extend((strings.len() as i32).to_le_bytes());
        for s in strings {
            put_fstring(&mut out, s);
        }
        out
    }

    /// The first layout: namespace count, then per namespace its name, key count and keys (key,
    /// source CRC, translation).
    pub fn write_legacy(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend((self.0.len() as u32).to_le_bytes());
        for (namespace, keys) in &self.0 {
            put_fstring(&mut out, namespace);
            out.extend((keys.len() as u32).to_le_bytes());
            for (key, (source, translation)) in keys {
                put_fstring(&mut out, key);
                out.extend(str_crc32(source).to_le_bytes());
                put_fstring(&mut out, translation);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_is_crc32_of_4_byte_units() {
        // the CRC-32 of 61 00 00 00, of "Fail" as 4-byte units
        assert_eq!(str_crc32("a"), 0xA2DE4F7A);
        assert_eq!(str_crc32("Fail"), 0x9CF70707);
        // "A" as the bytes 41 00 00 00
        assert_eq!(str_crc32("A"), 0x02ECE044);
    }

    /// A first-layout `FString`: it and the offset after it.
    fn read_fstring(b: &[u8], i: usize) -> (String, usize) {
        let n = i32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let start = i + 4;
        if n >= 0 {
            let len = n as usize;
            (b[start..start + len.saturating_sub(1)].iter().map(|&c| c as char).collect(), start + len)
        } else {
            let len = -n as usize;
            let w: Vec<u16> = b[start..start + 2 * len].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            (String::from_utf16(&w[..len - 1]).unwrap(), start + 2 * len)
        }
    }

    #[test]
    fn legacy_layout_rebuilds_magicians_dead() {
        // the profile's resource, its sources standing in for the CRCs they hash to
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../systemprofiles/nesica2/files/magicians-dead/Game.locres");
        let b = std::fs::read(path).unwrap();
        let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let mut crcs = BTreeMap::new();
        let mut r = Resource::default();
        let mut i = 4;
        for _ in 0..u32_at(0) {
            let (namespace, j) = read_fstring(&b, i);
            let keys = u32_at(j);
            i = j + 4;
            for _ in 0..keys {
                let (key, j) = read_fstring(&b, i);
                let crc = u32_at(j);
                let (translation, k) = read_fstring(&b, j + 4);
                crcs.insert((namespace.clone(), key.clone()), crc);
                r.0.entry(namespace.clone()).or_default().insert(key, (String::new(), translation));
                i = k;
            }
        }
        assert_eq!(i, b.len());
        let mut out = r.write_legacy();
        // put the CRCs back where the empty sources' went
        let mut at = 4;
        for (namespace, keys) in &r.0 {
            let mut n = Vec::new();
            put_fstring(&mut n, namespace);
            at += n.len() + 4;
            for (key, (_, translation)) in keys {
                let mut k = Vec::new();
                put_fstring(&mut k, key);
                at += k.len();
                out[at..at + 4].copy_from_slice(&crcs[&(namespace.clone(), key.clone())].to_le_bytes());
                let mut t = Vec::new();
                put_fstring(&mut t, translation);
                at += 4 + t.len();
            }
        }
        assert!(out == b, "rebuilt resource differs");
    }
}
