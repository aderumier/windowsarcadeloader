//! Files of a Nullsoft (NSIS) installer compressed as one solid LZMA stream, read without running
//! it: the Visual C++ 2003 runtime of the `vcrun2003` verb comes from BZEdit's installer (the
//! winetricks download; Microsoft published no package of it).
//!
//! The installer's first header (`flags`, `0xDEADBEEF`, `NullsoftInst`, the header's and the
//! data's lengths) is followed by the LZMA stream (5 property bytes, no size). Decoded, it is a
//! sequence of blocks, each a 32-bit length and its bytes: the script's header, then every file
//! in turn. The files are found here by content ([`pe_export_name`]), not through the script.

use std::io::Read;

use anyhow::{Context, Result, bail};

const SIGNATURE: &[u8; 16] = b"\xEF\xBE\xAD\xDENullsoftInst";

/// The blocks of a solid LZMA NSIS installer: its script's header, then its files.
pub fn solid_blocks(installer: &[u8]) -> Result<Vec<Vec<u8>>> {
    let at = installer.windows(SIGNATURE.len()).position(|w| w == SIGNATURE).context("not an NSIS installer")?;
    // flags (4 bytes before the signature), signature, header length, data length
    let data = installer.get(at + SIGNATURE.len() + 8..).context("NSIS installer cut short")?;
    if data.len() < 5 || data[0] != 0x5D {
        bail!("not a solid LZMA NSIS installer");
    }
    // the `.lzma` alone format: the stream's properties, an unknown size
    let mut alone = Vec::with_capacity(data.len() + 8);
    alone.extend_from_slice(&data[..5]);
    alone.extend_from_slice(&[0xFF; 8]);
    alone.extend_from_slice(&data[5..]);
    let stream = liblzma::stream::Stream::new_lzma_decoder(u64::MAX).context("LZMA decoder")?;
    let mut decoded = Vec::new();
    // the stream may end without an end marker: what was decoded before the input ran out is kept
    let _ = liblzma::read::XzDecoder::new_stream(&alone[..], stream).read_to_end(&mut decoded);
    let mut blocks = Vec::new();
    let mut pos = 0;
    while pos + 4 <= decoded.len() {
        let len = u32::from_le_bytes(decoded[pos..pos + 4].try_into().unwrap()) as usize & 0x7FFF_FFFF;
        pos += 4;
        let Some(block) = decoded.get(pos..pos + len) else { break };
        blocks.push(block.to_vec());
        pos += len;
    }
    if blocks.len() < 2 {
        bail!("no files decoded from the NSIS installer");
    }
    Ok(blocks)
}

/// The name in a PE file's export table (`MSVCR71.dll`), when it is a DLL with exports.
pub fn pe_export_name(data: &[u8]) -> Option<String> {
    let u16_at = |at: usize| data.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    if data.get(..2) != Some(b"MZ") {
        return None;
    }
    let pe = u32_at(0x3C)?;
    if data.get(pe..pe + 4) != Some(b"PE\0\0") {
        return None;
    }
    let sections = u16_at(pe + 6)?;
    let opt = pe + 24;
    let dirs = match u16_at(opt)? {
        0x10b => opt + 96,
        0x20b => opt + 112,
        _ => return None,
    };
    let export_rva = u32_at(dirs)?;
    let table = opt + u16_at(pe + 20)?;
    let offset = |rva: usize| {
        (0..sections).find_map(|i| {
            let s = table + i * 40;
            let (vsize, va, rsize, raw) = (u32_at(s + 8)?, u32_at(s + 12)?, u32_at(s + 16)?, u32_at(s + 20)?);
            (rva >= va && rva < va + vsize.max(rsize)).then(|| rva - va + raw)
        })
    };
    let name = offset(u32_at(offset(export_rva)? + 12)?)?;
    let end = name + data.get(name..)?.iter().take(64).position(|b| *b == 0)?;
    Some(String::from_utf8_lossy(&data[name..end]).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real installer, when winetricks' cache has it.
    #[test]
    fn bzedit_runtime() {
        let Some(home) = std::env::var_os("HOME") else { return };
        let path = std::path::Path::new(&home).join(".cache/winetricks/vcrun2003/BZEditW32_1.6.5.exe");
        let Ok(data) = std::fs::read(&path) else { return };
        let names: Vec<String> = solid_blocks(&data).unwrap().iter().filter_map(|b| pe_export_name(b)).collect();
        for want in ["msvcr71.dll", "msvcp71.dll", "mfc71.dll"] {
            assert!(names.iter().any(|n| n.eq_ignore_ascii_case(want)), "{want} not in {names:?}");
        }
    }
}
