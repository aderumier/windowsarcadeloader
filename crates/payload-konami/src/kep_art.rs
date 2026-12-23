//! Monster Retsuden Oreca Battle's monster art, for the card binder: each monster's archive
//! (`data\afp\01monsters\afp_c<code>.ifs`, a Konami IFS) holds its card art (`C<code>_pic_a`, or
//! a boss's `C<code>_pic`, 640x560) and its English name (`C<code>_name`, white on
//! transparent: the names are pictures only).
//!
//! IFS: a big-endian header (signature 6CAD8F89, at 0x10 where the data starts), then a kbin
//! manifest: a `3s32` node is a file (offset from the data's start, size, time), the images in
//! `tex` named by the MD5 hex of their name (`_` before one starting with a digit). A member
//! is `u32 size, u32 packed size` and Konami's LZ77 when its size says so. The images are DXT5
//! (BC3) with every 16-bit word byte swapped.

use wal_easrv::kbin;
use wal_payload_common::card_ui::{Picture, scaled};

/// The card picture's size (a printed card's, upright).
pub const W: u32 = 712;
pub const H: u32 = 1072;

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

struct Ifs {
    data: Vec<u8>,
    start: usize,
    root: kbin::Node,
}

impl Ifs {
    fn open(path: &str) -> Option<Ifs> {
        let data = std::fs::read(path).ok()?;
        if data.get(..4)? != [0x6c, 0xad, 0x8f, 0x89] {
            return None;
        }
        let start = be32(&data, 0x10)? as usize;
        let root = kbin::Node::from_binary(data.get(0x24..start)?)?;
        Some(Ifs { data, start, root })
    }

    /// A member of `tex` by its image name.
    fn image(&self, name: &str) -> Option<Vec<u8>> {
        let hash: String = kbin::md5(name.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        let tex = self.root.children.iter().find(|n| n.name == "tex")?;
        let file = tex.children.iter().find(|n| n.name == hash || n.name.strip_prefix('_') == Some(hash.as_str()))?;
        let (offset, size) = (be32(&file.raw, 0)? as usize, be32(&file.raw, 4)? as usize);
        let bytes = self.data.get(self.start + offset..self.start + offset + size)?;
        if size >= 8 && be32(bytes, 4)? as usize + 8 == size {
            let mut plain = kbin::lz77_decompress(&bytes[8..]);
            plain.truncate(be32(bytes, 0)? as usize);
            Some(plain)
        } else {
            Some(bytes.to_vec())
        }
    }
}

/// DXT5 (words byte swapped) to straight BGRA.
fn bc3(data: &[u8], w: usize, h: usize) -> Option<Picture> {
    let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
    if data.len() < bw * bh * 16 {
        return None;
    }
    let mut bgra = vec![0u8; w * h * 4];
    for by in 0..bh {
        for bx in 0..bw {
            let mut b = [0u8; 16];
            b.copy_from_slice(&data[(by * bw + bx) * 16..][..16]);
            for i in (0..16).step_by(2) {
                b.swap(i, i + 1);
            }
            let (a0, a1) = (b[0] as u32, b[1] as u32);
            let mut alphas = [a0, a1, 0, 0, 0, 0, 0, 0];
            if a0 > a1 {
                for i in 1..7 {
                    alphas[i + 1] = ((7 - i as u32) * a0 + i as u32 * a1) / 7;
                }
            } else {
                for i in 1..5 {
                    alphas[i + 1] = ((5 - i as u32) * a0 + i as u32 * a1) / 5;
                }
                alphas[6] = 0;
                alphas[7] = 255;
            }
            let abits = b[2..8].iter().rev().fold(0u64, |v, &x| (v << 8) | x as u64);
            let c = |v: u16| [((v & 0x1f) as u32 * 255 / 31), (((v >> 5) & 0x3f) as u32 * 255 / 63), ((v >> 11) as u32 * 255 / 31)];
            let (c0, c1) = (c(u16::from_le_bytes([b[8], b[9]])), c(u16::from_le_bytes([b[10], b[11]])));
            let colors = [c0, c1, [0, 1, 2].map(|i| (2 * c0[i] + c1[i]) / 3), [0, 1, 2].map(|i| (c0[i] + 2 * c1[i]) / 3)];
            let cbits = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
            for py in 0..4 {
                for px in 0..4 {
                    let (x, y) = (bx * 4 + px, by * 4 + py);
                    if x >= w || y >= h {
                        continue;
                    }
                    let i = py * 4 + px;
                    let col = colors[((cbits >> (2 * i)) & 3) as usize];
                    let a = alphas[((abits >> (3 * i)) & 7) as usize];
                    bgra[(y * w + x) * 4..][..4].copy_from_slice(&[col[0] as u8, col[1] as u8, col[2] as u8, a as u8]);
                }
            }
        }
    }
    Some(Picture { w: w as u32, h: h as u32, bgra })
}

/// An image whose height is known: its width from its size.
fn image_of_height(ifs: &Ifs, name: &str, h: usize) -> Option<Picture> {
    let data = ifs.image(name)?;
    let w = data.len() / 16 / h.div_ceil(4) * 4;
    bc3(&data, w, h)
}

fn fill(p: &mut Picture, x0: u32, y0: u32, x1: u32, y1: u32, bgra: [u8; 4]) {
    for y in y0..y1.min(p.h) {
        for x in x0..x1.min(p.w) {
            p.bgra[((y * p.w + x) * 4) as usize..][..4].copy_from_slice(&bgra);
        }
    }
}

/// `src` over `dst` at (x, y), blended by its alpha.
fn blit(dst: &mut Picture, src: &Picture, x: u32, y: u32) {
    for sy in 0..src.h {
        for sx in 0..src.w {
            let (dx, dy) = (x + sx, y + sy);
            if dx >= dst.w || dy >= dst.h {
                continue;
            }
            let s = &src.bgra[((sy * src.w + sx) * 4) as usize..][..4];
            let a = s[3] as u32;
            let d = &mut dst.bgra[((dy * dst.w + dx) * 4) as usize..][..4];
            for i in 0..3 {
                d[i] = ((s[i] as u32 * a + d[i] as u32 * (255 - a)) / 255) as u8;
            }
            d[3] = 255;
        }
    }
}

/// Monster `code`'s card: its art, its name under it, on a frame of `color` (0xAARRGGBB),
/// scaled to `scale` of the card's size. `None`: no art in this dump.
pub fn card(code: u32, color: u32, scale: f32) -> Option<Picture> {
    let ifs = Ifs::open(&format!("data\\afp\\01monsters\\afp_c{code:04}.ifs"))?;
    let art = image_of_height(&ifs, &format!("C{code:04}_pic_a"), 560).or_else(|| image_of_height(&ifs, &format!("C{code:04}_pic"), 560))?;
    let name = image_of_height(&ifs, &format!("C{code:04}_name"), 52);
    let mut p = Picture { w: W, h: H, bgra: vec![0; (W * H * 4) as usize] };
    let [b, g, r] = [color as u8, (color >> 8) as u8, (color >> 16) as u8];
    fill(&mut p, 0, 0, W, H, [b, g, r, 255]);
    fill(&mut p, 16, 16, W - 16, H - 16, [0x20, 0x18, 0x18, 255]);
    // the art across the card, its name under it twice its size
    let aw = W - 48;
    let ah = aw * art.h / art.w;
    blit(&mut p, &scaled(&art, aw, ah), 24, 24);
    if let Some(name) = name {
        let nw = (name.w * 2).min(W - 48);
        let nh = nw * name.h / name.w;
        blit(&mut p, &scaled(&name, nw, nh), (W - nw) / 2, 24 + ah + 24);
    }
    if scale < 1.0 {
        let (w, h) = (((W as f32 * scale) as u32).max(1), ((H as f32 * scale) as u32).max(1));
        return Some(scaled(&p, w, h));
    }
    Some(p)
}
