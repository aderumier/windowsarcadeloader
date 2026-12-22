//! The YCbCr textures: formats 0x2a and 0x2b (every "_HQ" texture, GUI, effects and models)
//! are BC3 blocks holding luminance in alpha, Cr in red, opacity in green, Cb in blue (BT.601),
//! which the original shaders decoded. The payload's shaders sample plain colors: the texture
//! constructor (`FUN_007f0cd0` in the center build: width, height, mips, faces, format, ..., data)
//! now rewrites such data as plain BC3 (color, opacity in alpha) before the engine uploads it.

use std::sync::atomic::{AtomicUsize, Ordering};

use wal_payload_common::log;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The constructor's first bytes (`push esi; push [esp+0x1c]; mov esi,ecx; call ...;
/// mov ecx,[esp+0x20]; mov edx,[esp+0x14]; mov dword [esi],<vtable>`), `None` for any byte.
const CTOR: [Option<u8>; 22] = {
    let b = [
        0x56, 0xFF, 0x74, 0x24, 0x1C, 0x8B, 0xF1, 0xE8, 0, 0, 0, 0, 0x8B, 0x4C, 0x24, 0x20, 0x8B, 0x54, 0x24, 0x14, 0xC7, 0x06,
    ];
    let mut p = [None; 22];
    let mut i = 0;
    while i < 22 {
        p[i] = if i >= 8 && i < 12 { None } else { Some(b[i]) };
        i += 1;
    }
    p
};

pub fn install(img: &[u8]) {
    let found: Vec<usize> = img
        .windows(CTOR.len())
        .enumerate()
        .filter(|(_, w)| w.iter().zip(CTOR.iter()).all(|(b, p)| p.is_none_or(|p| p == *b)))
        .map(|(i, _)| i)
        .collect();
    let [f] = found[..] else {
        log!("mtshader: texture constructor not found ({} matches)", found.len());
        return;
    };
    let at = img.as_ptr() as usize + f;
    let prologue: Vec<u8> = CTOR[..7].iter().map(|b| b.unwrap()).collect();
    match unsafe { wal_payload_common::patches::detour(at, &prologue, texture as *const () as usize) } {
        Some(t) => {
            ORIGINAL.store(t, Ordering::Relaxed);
            log!("mtshader: YCbCr textures converted at {at:#x}");
        }
        None => log!("mtshader: texture constructor at {at:#x} not hooked"),
    }
}

type Ctor = unsafe extern "thiscall" fn(*mut u8, u32, u32, u32, u32, u32, u32, u32, u32, u32, *mut u8, u32) -> *mut u8;

#[allow(clippy::too_many_arguments)]
unsafe extern "thiscall" fn texture(
    this: *mut u8,
    width: u32,
    height: u32,
    mips: u32,
    faces: u32,
    format: u32,
    a5: u32,
    flags: u32,
    a7: u32,
    a8: u32,
    data: *mut u8,
    a10: u32,
) -> *mut u8 {
    if matches!(format & 0xFF, 0x2A | 0x2B) && !data.is_null() && (1..=8192).contains(&width) && (1..=8192).contains(&height) && mips <= 16 && (1..=6).contains(&faces) {
        let mips = mips.max(1);
        let mut at = data;
        for _ in 0..faces {
            for m in 0..mips {
                let (w, h) = ((width >> m).max(1), (height >> m).max(1));
                let blocks = w.div_ceil(4) as usize * h.div_ceil(4) as usize;
                for b in 0..blocks {
                    convert(unsafe { &mut *(at.add(b * 16) as *mut [u8; 16]) });
                }
                at = unsafe { at.add(blocks * 16) };
            }
        }
    }
    let f: Ctor = unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Relaxed)) };
    unsafe { f(this, width, height, mips, faces, format, a5, flags, a7, a8, data, a10) }
}

/// One BC3 block from YCbCr to plain color.
pub fn convert(block: &mut [u8; 16]) {
    let ys = alpha_values(&block[..8]);
    let colors = color_values(&block[8..]);
    let mut rgb = [[0f32; 3]; 16];
    let mut opacity = [0u8; 16];
    for i in 0..16 {
        let y = ys[i] as f32 / 255.0;
        let [r, g, b] = colors[i];
        let (cr, cb) = (r - 0.5, b - 0.5);
        rgb[i] = [
            (y + 1.402 * cr).clamp(0.0, 1.0),
            (y - 0.344 * cb - 0.714 * cr).clamp(0.0, 1.0),
            (y + 1.772 * cb).clamp(0.0, 1.0),
        ];
        opacity[i] = (g * 255.0).round() as u8;
    }
    block[..8].copy_from_slice(&encode_alpha(&opacity));
    block[8..].copy_from_slice(&encode_color(&rgb));
}

fn alpha_palette(a0: u8, a1: u8) -> [u8; 8] {
    let (a, b) = (a0 as usize, a1 as usize);
    let mut p = [a0, a1, 0, 0, 0, 0, 0, 255];
    if a > b {
        for i in 1..7 {
            p[i + 1] = (((7 - i) * a + i * b) / 7) as u8;
        }
    } else {
        for i in 1..5 {
            p[i + 1] = (((5 - i) * a + i * b) / 5) as u8;
        }
    }
    p
}

fn alpha_values(b: &[u8]) -> [u8; 16] {
    let p = alpha_palette(b[0], b[1]);
    let bits = b[2..8].iter().rev().fold(0u64, |v, &x| v << 8 | x as u64);
    std::array::from_fn(|i| p[(bits >> (3 * i) & 7) as usize])
}

fn rgb565(c: u16) -> [f32; 3] {
    [((c >> 11) & 31) as f32 / 31.0, ((c >> 5) & 63) as f32 / 63.0, (c & 31) as f32 / 31.0]
}

fn color_palette(c0: u16, c1: u16) -> [[f32; 3]; 4] {
    let (a, b) = (rgb565(c0), rgb565(c1));
    let mix = |t: f32| std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t);
    [a, b, mix(1.0 / 3.0), mix(2.0 / 3.0)]
}

fn color_values(b: &[u8]) -> [[f32; 3]; 16] {
    // BC3's color block always interpolates four colors
    let p = color_palette(u16::from_le_bytes([b[0], b[1]]), u16::from_le_bytes([b[2], b[3]]));
    let bits = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    std::array::from_fn(|i| p[(bits >> (2 * i) & 3) as usize])
}

fn encode_alpha(v: &[u8; 16]) -> [u8; 8] {
    let (lo, hi) = (*v.iter().min().unwrap(), *v.iter().max().unwrap());
    let mut out = [0u8; 8];
    if lo == hi {
        out[0] = hi;
        out[1] = lo;
        return out;
    }
    // a0 > a1: eight interpolated values
    let p = alpha_palette(hi, lo);
    let mut bits = 0u64;
    for (i, &x) in v.iter().enumerate() {
        let k = (0..8).min_by_key(|&k| (p[k] as i32 - x as i32).abs()).unwrap();
        bits |= (k as u64) << (3 * i);
    }
    out[0] = hi;
    out[1] = lo;
    out[2..8].copy_from_slice(&bits.to_le_bytes()[..6]);
    out
}

fn to565(c: [f32; 3]) -> u16 {
    let q = |v: f32, m: f32| (v.clamp(0.0, 1.0) * m).round() as u16;
    q(c[0], 31.0) << 11 | q(c[1], 63.0) << 5 | q(c[2], 31.0)
}

fn encode_color(px: &[[f32; 3]; 16]) -> [u8; 8] {
    // endpoints: the bounding box's diagonal that follows the colors' main direction
    let mean: [f32; 3] = std::array::from_fn(|k| px.iter().map(|p| p[k]).sum::<f32>() / 16.0);
    let mut lo: [f32; 3] = std::array::from_fn(|k| px.iter().map(|p| p[k]).fold(1.0, f32::min));
    let mut hi: [f32; 3] = std::array::from_fn(|k| px.iter().map(|p| p[k]).fold(0.0, f32::max));
    // the widest channel leads; the others swap when they fall as it rises
    let lead = (0..3).max_by(|&a, &b| (hi[a] - lo[a]).total_cmp(&(hi[b] - lo[b]))).unwrap();
    for k in 0..3 {
        if k == lead {
            continue;
        }
        let cov: f32 = px.iter().map(|p| (p[lead] - mean[lead]) * (p[k] - mean[k])).sum();
        if cov < 0.0 {
            std::mem::swap(&mut lo[k], &mut hi[k]);
        }
    }
    let (mut c0, mut c1) = (to565(hi), to565(lo));
    if c0 < c1 {
        std::mem::swap(&mut c0, &mut c1);
    }
    let mut out = [0u8; 8];
    out[..2].copy_from_slice(&c0.to_le_bytes());
    out[2..4].copy_from_slice(&c1.to_le_bytes());
    if c0 == c1 {
        return out;
    }
    let p = color_palette(c0, c1);
    let mut bits = 0u32;
    for (i, c) in px.iter().enumerate() {
        let d = |q: &[f32; 3]| (0..3).map(|k| (q[k] - c[k]).powi(2)).sum::<f32>();
        let k = (0..4).min_by(|&a, &b| d(&p[a]).total_cmp(&d(&p[b]))).unwrap();
        bits |= (k as u32) << (2 * i);
    }
    out[4..].copy_from_slice(&bits.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gray_opaque_block() {
        // luminance 128 everywhere, Cr = Cb = 0.5 (565: 16/31, 15/31 ~ 0.5), opacity 1 (green 63)
        let c: u16 = 16 << 11 | 63 << 5 | 16;
        let mut b = [128, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        b[8..10].copy_from_slice(&c.to_le_bytes());
        b[10..12].copy_from_slice(&c.to_le_bytes());
        convert(&mut b);
        assert_eq!(&b[..2], &[255, 255]);
        let v = color_values(&b[8..]);
        for p in v {
            for k in 0..3 {
                assert!((p[k] - 0.53).abs() < 0.06, "{p:?}");
            }
        }
    }
}
