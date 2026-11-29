//! Microsoft cabinets (MSCF), with no host tool (cabextract, 7z): plain `.cab` files and the
//! cabinets inside self-extracting installers (DirectX redistributables, IExpress packages,
//! Burn bundles), every valid cabinet header of the file in turn as cabextract does.

use std::io::{Cursor, Read};

use anyhow::{Context, Result};

/// Header fields checked before a cabinet is opened: signature, reserved 0, size, reserved 0.
const SIGNATURE: &[u8; 8] = b"MSCF\0\0\0\0";

/// The cabinets in `data`: (offset, bytes) of each one whose header holds.
pub fn cabinets(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(pos) = find(&data[at..], SIGNATURE) {
        let start = at + pos;
        let header = &data[start..];
        let ok = header.len() >= 36 && {
            let size = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
            let reserved = u32::from_le_bytes(header[12..16].try_into().unwrap());
            let (minor, major) = (header[24], header[25]);
            let fits = size >= 36 && size <= header.len();
            if fits && reserved == 0 && major == 1 && minor == 3 && cab::Cabinet::new(Cursor::new(&header[..size])).is_ok() {
                out.push(&header[..size]);
                at = start + size;
                true
            } else {
                false
            }
        };
        if !ok {
            at = start + 1;
        }
    }
    out
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// `*` / `?` glob, case insensitive (cabextract's `-F`).
pub fn glob(pattern: &str, name: &str) -> bool {
    fn rec(p: &[u8], n: &[u8]) -> bool {
        match (p.first(), n.first()) {
            (None, None) => true,
            (Some(b'*'), _) => rec(&p[1..], n) || (!n.is_empty() && rec(p, &n[1..])),
            (Some(b'?'), Some(_)) => rec(&p[1..], &n[1..]),
            (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => rec(&p[1..], &n[1..]),
            _ => false,
        }
    }
    rec(pattern.as_bytes(), name.as_bytes())
}

/// Files of every cabinet of `data` whose name (its last path part) matches `pattern`:
/// (lowercase path inside the cabinet, `/` separated, as cabextract `-L` writes it; contents).
pub fn extract(data: &[u8], pattern: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    for cab_data in cabinets(data) {
        let mut cabinet = cab::Cabinet::new(Cursor::new(cab_data))?;
        let names: Vec<String> = cabinet
            .folder_entries()
            .flat_map(|f| f.file_entries().map(|e| e.name().to_string()).collect::<Vec<_>>())
            .collect();
        for name in names {
            // no way out of the destination directory
            let parts: Vec<String> =
                name.split(['\\', '/']).filter(|p| !p.is_empty() && *p != "." && *p != "..").map(|p| p.to_ascii_lowercase()).collect();
            let Some(base) = parts.last() else { continue };
            if !glob(pattern, base) {
                continue;
            }
            let path = parts.join("/");
            let mut contents = Vec::new();
            cabinet
                .read_file(&name)
                .and_then(|mut r| r.read_to_end(&mut contents))
                .with_context(|| format!("extracting {name} from a cabinet"))?;
            out.push((path, contents));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matches_like_cabextract() {
        assert!(glob("*d3dx9_43*x86*", "jun2010_d3dx9_43_x86.cab"));
        assert!(!glob("*d3dx9_43*x86*", "jun2010_d3dx9_43_x64.cab"));
        assert!(glob("mfc42*.dll", "MFC42u.DLL"));
        assert!(glob("a10", "a10"));
        assert!(!glob("a10", "a100"));
    }

    #[test]
    fn finds_embedded_cabinets() {
        let mut builder = cab::CabinetBuilder::new();
        builder.add_folder(cab::CompressionType::MsZip).add_file("Dir\\Hello.DLL");
        let mut writer = builder.build(Cursor::new(Vec::new())).unwrap();
        while let Some(mut w) = writer.next_file().unwrap() {
            std::io::Write::write_all(&mut w, b"hello").unwrap();
        }
        let cab = writer.finish().unwrap().into_inner();
        // a self-extractor: code, a false signature, the cabinet, trailing data
        let mut exe = b"MZ....MSCF\0\0\0\0garbage".to_vec();
        exe.extend_from_slice(&cab);
        exe.extend_from_slice(b"tail");
        let files = extract(&exe, "*.dll").unwrap();
        assert_eq!(files, vec![("dir/hello.dll".to_string(), b"hello".to_vec())]);
    }
}
