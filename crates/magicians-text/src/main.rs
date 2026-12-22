//! Magician's Dead's texts (`BppGame/Content`, Unreal Engine 4.12 cooked assets) for
//! translation.
//!
//! ```text
//! wal-magicians-text export <content dir> <memory.tsv>
//! wal-magicians-text locres <content dir> <memory.tsv> <Game.locres>
//! ```
//!
//! The game's texts are keyed `FText`s (an empty namespace, a 32-digit hexadecimal key), found
//! two ways in the cooked `.uasset` / `.umap` files: in Blueprint code (`EX_TextConst` of a
//! localized text: `0x29 0x01`, the source as a Unicode or ANSI string constant, then the key
//! and the namespace as ANSI string constants) and in serialized text properties (the widgets'
//! labels: namespace, key and source as `FString`s). The engine looks each one up in the
//! current culture's `Content/Localization/Game/<culture>/*.locres`; the game has none, so no
//! asset is rebuilt.
//!
//! Unreal Engine 4.12 reads the resource's first layout (no magic, no string array): per
//! namespace its keys, each with the CRC of the source it translates (`FCrc::StrCrc32`: a
//! translation of another source is ignored) and the translation.
//!
//! The translation memory is `wal-jojo-text`'s: one line per Japanese source text, its
//! translation (empty until translated), the text it is for (`namespace:key`, empty: every
//! text with that source) and, as a comment, the file where it first appears. Tabs, line
//! feeds, carriage returns and backslashes are escaped (`\t`, `\n`, `\r`, `\\`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

/// A keyed text: namespace, key, source.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Text {
    namespace: String,
    key: String,
    source: String,
}

fn is_japanese(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x9FFF | 0xFF00..=0xFFEF))
}

/// A text key: 32 hexadecimal digits, some with a `_<name>` suffix (`..._EndTestMode14`).
fn is_key(b: &[u8]) -> bool {
    b.len() >= 32
        && b.len() <= 128
        && b[..32].iter().all(|c| c.is_ascii_digit() || (b'A'..=b'F').contains(c))
        && (b.len() == 32 || (b[32] == b'_' && b[33..].iter().all(|c| c.is_ascii_graphic())))
}

/// A NUL-terminated ANSI string at `b[at..]`: it and the position after its NUL.
fn ansi(b: &[u8], at: usize) -> Option<(String, usize)> {
    let len = b.get(at..)?.iter().position(|&c| c == 0)?;
    Some((b[at..at + len].iter().map(|&c| c as char).collect(), at + len + 1))
}

/// A NUL-terminated UTF-16 string at `b[at..]`: it and the position after its NUL.
fn unicode(b: &[u8], at: usize) -> Option<(String, usize)> {
    let mut units = Vec::new();
    let mut i = at;
    loop {
        let u = u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]);
        i += 2;
        if u == 0 {
            break;
        }
        units.push(u);
        if units.len() > 4096 {
            return None;
        }
    }
    Some((String::from_utf16(&units).ok()?, i))
}

/// An `FString` at `b[at..]` (length with its NUL, negative: UTF-16): it and its end.
fn fstring(b: &[u8], at: usize) -> Option<(String, usize)> {
    let len = i32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?);
    let start = at + 4;
    match len {
        0 => Some((String::new(), start)),
        1..=4096 => {
            let s = b.get(start..start + len as usize - 1)?;
            Some((s.iter().map(|&c| c as char).collect(), start + len as usize))
        }
        -4096..=-1 => {
            let n = (-len) as usize;
            let units: Vec<u16> = b.get(start..start + 2 * n)?.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            Some((String::from_utf16(&units[..n - 1]).ok()?, start + 2 * n))
        }
        _ => None,
    }
}

/// The keyed texts of a cooked file.
fn texts(b: &[u8]) -> Vec<Text> {
    let mut out = Vec::new();
    // Blueprint code: EX_TextConst, localized text
    let mut i = 0;
    while i + 3 < b.len() {
        if b[i] == 0x29 && b[i + 1] == 0x01 && matches!(b[i + 2], 0x34 | 0x1F) {
            let source = if b[i + 2] == 0x34 { unicode(b, i + 3) } else { ansi(b, i + 3) };
            if let Some((source, at)) = source
                && b.get(at) == Some(&0x1F)
                && let Some((key, at)) = ansi(b, at + 1)
                && is_key(key.as_bytes())
                && b.get(at) == Some(&0x1F)
                && let Some((namespace, end)) = ansi(b, at + 1)
            {
                out.push(Text { namespace, key, source });
                i = end;
                continue;
            }
        }
        i += 1;
    }
    // text properties: FString namespace (empty), key, source
    for at in 4..b.len().saturating_sub(4 + 33) {
        let len = i32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        if !(33..=129).contains(&len) || b[at - 4..at] != 0i32.to_le_bytes() {
            continue;
        }
        let end = at + 4 + len as usize;
        if end > b.len() || b[end - 1] != 0 || !is_key(&b[at + 4..end - 1]) {
            continue;
        }
        let key = String::from_utf8_lossy(&b[at + 4..end - 1]).into_owned();
        if let Some((source, _)) = fstring(b, end) {
            out.push(Text { namespace: String::new(), key, source });
        }
    }
    out
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(o) => out.push(o),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The cooked files under `dir`.
fn files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for e in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = e?.path();
        if path.is_dir() {
            files(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "uasset" || e == "umap") {
            out.push(path);
        }
    }
    Ok(())
}

/// The keyed texts with a Japanese source under `dir`, once each, with their first file.
fn scan(dir: &Path) -> Result<Vec<(Text, String)>> {
    let mut paths = Vec::new();
    files(dir, &mut paths)?;
    paths.sort();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for path in paths {
        let b = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        let rel = path.strip_prefix(dir).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        for t in texts(&b) {
            if is_japanese(&t.source) && seen.insert(t.clone()) {
                out.push((t, rel.clone()));
            }
        }
    }
    Ok(out)
}

/// The translation memory: (`namespace:key`, source) and source alone -> translation.
#[derive(Default)]
struct Memory {
    lines: Vec<String>,
    sources: HashSet<String>,
    by_text: HashMap<(String, String), String>,
    by_source: HashMap<String, String>,
}

fn context(t: &Text) -> String {
    format!("{}:{}", t.namespace, t.key)
}

impl Memory {
    fn read(tsv: &Path) -> Result<Memory> {
        let mut m = Memory::default();
        if !tsv.exists() {
            return Ok(m);
        }
        for (n, line) in fs::read_to_string(tsv)?.lines().enumerate() {
            m.lines.push(line.to_string());
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            let c: Vec<&str> = line.split('\t').collect();
            ensure!(c.len() >= 2, "{}:{}: {} columns", tsv.display(), n + 1, c.len());
            let (source, tr) = (unescape(c[0]), unescape(c[1]));
            let ctx = c.get(2).copied().unwrap_or_default();
            if ctx.is_empty() {
                m.sources.insert(source.clone());
            }
            if tr.is_empty() {
                continue;
            }
            match ctx {
                "" => m.by_source.insert(source, tr),
                ctx => m.by_text.insert((ctx.to_string(), source), tr),
            };
        }
        Ok(m)
    }

    fn get(&self, t: &Text) -> Option<&String> {
        self.by_text.get(&(context(t), t.source.clone())).or_else(|| self.by_source.get(&t.source))
    }
}

fn export(dir: &Path, tsv: &Path) -> Result<()> {
    let mut memory = Memory::read(tsv)?;
    if memory.lines.is_empty() {
        memory.lines.push("# source\ttranslation\ttext (namespace:key, empty: all)\tfirst place".into());
    }
    let mut added = 0;
    for (t, file) in scan(dir)? {
        if memory.sources.insert(t.source.clone()) {
            memory.lines.push(format!("{}\t\t\t{file}", escape(&t.source)));
            added += 1;
        }
    }
    fs::write(tsv, memory.lines.join("\n") + "\n")?;
    println!("{added} new source texts written to {}", tsv.display());
    Ok(())
}

/// `FCrc::StrCrc32`: the CRC-32 of each UTF-16 unit taken as 4 little-endian bytes.
fn str_crc32(s: &str) -> u32 {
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

fn put_fstring(out: &mut Vec<u8>, s: &str) {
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

/// The first `.locres` layout: namespace count, then per namespace its name, key count and
/// keys (key, source CRC, translation).
fn locres(resource: &BTreeMap<String, BTreeMap<String, (String, String)>>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend((resource.len() as u32).to_le_bytes());
    for (namespace, keys) in resource {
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

fn build(dir: &Path, tsv: &Path, out: &Path) -> Result<()> {
    let memory = Memory::read(tsv)?;
    let mut resource: BTreeMap<String, BTreeMap<String, (String, String)>> = BTreeMap::new();
    let (mut done, mut missing) = (0, 0);
    for (t, file) in scan(dir)? {
        match memory.get(&t) {
            Some(tr) => {
                resource.entry(t.namespace.clone()).or_default().insert(t.key.clone(), (t.source.clone(), tr.clone()));
                done += 1;
            }
            None => {
                if missing < 10 {
                    println!("no translation: {file}: {}: {}", context(&t), escape(&t.source));
                }
                missing += 1;
            }
        }
    }
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(out, locres(&resource))?;
    println!("{done} texts translated, {missing} without a translation: {}", out.display());
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["export", dir, tsv] => export(Path::new(dir), Path::new(tsv)),
        ["locres", dir, tsv, out] => build(Path::new(dir), Path::new(tsv), Path::new(out)),
        _ => bail!("usage: wal-magicians-text export <content dir> <memory.tsv> | locres <content dir> <memory.tsv> <Game.locres>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_code_and_property_texts() {
        let mut b = vec![0x29, 0x01, 0x34];
        for u in "未接続".encode_utf16() {
            b.extend(u.to_le_bytes());
        }
        b.extend([0, 0, 0x1F]);
        b.extend(b"1F678E2B458CD867053E35B70A059B39\0");
        b.extend([0x1F, 0]);
        b.extend(0i32.to_le_bytes());
        b.extend(33i32.to_le_bytes());
        b.extend(b"1459AD9A437C9624F4BDF7B836934FA2\0");
        put_fstring(&mut b, "モニターテスト");
        let t = texts(&b);
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].key.as_str(), t[0].source.as_str()), ("1F678E2B458CD867053E35B70A059B39", "未接続"));
        assert_eq!((t[1].key.as_str(), t[1].source.as_str()), ("1459AD9A437C9624F4BDF7B836934FA2", "モニターテスト"));
    }

    #[test]
    fn keys_with_a_name() {
        assert!(is_key(b"94E3678840FD7938520833BC08FF9F4A_EndTestMode14"));
        assert!(is_key(b"94E3678840FD7938520833BC08FF9F4A"));
        assert!(!is_key(b"94E3678840FD7938520833BC08FF9F4AX"));
        assert!(!is_key(b"94e3678840fd7938520833bc08ff9f4a"));
    }

    #[test]
    fn crc_of_utf16_units() {
        // "A" as the bytes 41 00 00 00
        assert_eq!(str_crc32("A"), 0x02ECE044);
    }
}
