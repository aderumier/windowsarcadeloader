//! MT Framework shader package (`rShader2`, `system\shader\ShaderPackage.mfx`) writer: the
//! objects only (input layouts, constant buffers, samplers, render states, techniques, functions
//! without code). Shader code comes from the payload's HLSL (`hlsl.rs`), compiled when the game
//! asks for a shader. Format: docs/MARIO-PARTY-SHADER-REBUILD.md.
//!
//! No Windows API here: `tools/mfxgen` includes this file to write a package on Linux.

use std::collections::HashMap;

/// `crc32` without the final xor, as MT Framework hashes names; object ids keep 20 bits.
pub fn crc20(name: &str) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in name.as_bytes() {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    c & 0xF_FFFF
}

/// A name starting with `prefix` whose id is `id` (an object the game knows only by handle).
pub fn forge_name(prefix: &str, id: u32) -> String {
    for n in 0u32.. {
        let name = format!("{prefix}{n:x}");
        if crc20(&name) == id {
            return name;
        }
    }
    unreachable!()
}

/// `nDraw::INPUT_ELEMENT_FORMAT`.
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub enum Fmt {
    F32 = 1,
    F16 = 2,
    S16 = 3,
    U16 = 4,
    S16N = 5,
    U16N = 6,
    S8 = 7,
    U8 = 8,
    S8N = 9,
    U8N = 10,
    Scmp3N = 11,
    Ucmp3N = 12,
    U8NL = 13,
    Color4N = 14,
}

#[derive(Clone)]
pub struct Elem {
    pub name: &'static str,
    pub sindex: u32,
    pub fmt: Fmt,
    pub count: u32,
    pub start: u32,
    pub offset: u32,
    pub instance: bool,
}

/// One pass of a technique: function handles and state object indices.
#[derive(Clone, Default)]
pub struct Pass {
    pub vs: u32,
    pub ps: u32,
    pub gs: u32,
    pub blend: u32,
    pub rasterizer: u32,
    pub depth: u32,
    pub name: String,
}

#[derive(Clone)]
pub enum Kind {
    /// Constant buffer of `dwords` 32-bit values (zero initial values).
    CBuffer { dwords: u32 },
    Texture,
    /// `objects`: indices of the objects its HLSL uses (cbuffers, textures, samplers).
    Function { objects: Vec<u16> },
    /// `nDraw::SAMPLER_DESC` first word (filter index, address indices...).
    Sampler { bits: u32 },
    /// `nDraw::BLEND_DESC` first two words, write mask of each render target.
    Blend { bits0: u32, bits1: u32, masks: [u8; 8] },
    DepthStencil { bits0: u32, bits1: u32 },
    Rasterizer { bits: u32 },
    Technique { passes: Vec<Pass> },
    Struct,
    InputLayout { stride: u32, elems: Vec<Elem> },
}

impl Kind {
    fn type_id(&self) -> u32 {
        match self {
            Kind::CBuffer { .. } => 0,
            Kind::Texture => 1,
            Kind::Function { .. } => 2,
            Kind::Sampler { .. } => 3,
            Kind::Blend { .. } => 4,
            Kind::DepthStencil { .. } => 5,
            Kind::Rasterizer { .. } => 6,
            Kind::Technique { .. } => 7,
            Kind::Struct => 8,
            Kind::InputLayout { .. } => 9,
        }
    }
}

pub struct Object {
    pub name: String,
    pub kind: Kind,
}

impl Object {
    #[allow(dead_code)]
    pub fn handle(&self, index: usize) -> u32 {
        crc20(&self.name) << 12 | index as u32
    }
}

struct Out {
    buf: Vec<u8>,
    pool: Vec<u8>,
    pooled: HashMap<String, u32>,
}

impl Out {
    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn at(&self) -> u32 {
        self.buf.len() as u32
    }
    fn put(&mut self, at: usize, v: u32) {
        self.buf[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn align(&mut self, n: usize) {
        while !self.buf.len().is_multiple_of(n) {
            self.buf.push(0);
        }
    }
    /// String pool offset of `s`.
    fn s(&mut self, s: &str) -> u32 {
        if let Some(&o) = self.pooled.get(s) {
            return o;
        }
        let o = self.pool.len() as u32;
        self.pool.extend_from_slice(s.as_bytes());
        self.pool.push(0);
        self.pooled.insert(s.to_string(), o);
        o
    }
}

/// The package of `objects` (index = slot; slot 0 is not written).
pub fn build(objects: &[Object]) -> Vec<u8> {
    // pool offset 0 reads as no string: an empty string first
    let mut o = Out { buf: Vec::new(), pool: vec![0], pooled: HashMap::new() };
    o.buf.extend_from_slice(b"MFX\0");
    o.u32(0x35 | 0x21 << 16);
    // shader_version: materials (.mrl) and models (.mod) are refused unless they carry the same
    // (header +0x10); every material of the game has this one
    o.u32(0x4160_38c8);
    o.u32(objects.len() as u32);
    o.u32(0); // string pool, patched
    let table = o.buf.len();
    o.buf.resize(table + objects.len() * 4, 0);
    // slot 0 stays null: the engine never relocates it and skips null objects
    for (i, obj) in objects.iter().enumerate().skip(1) {
        o.align(16);
        let at = o.at();
        o.put(table + i * 4, at);
        // nDraw::OBJECT
        let name = o.s(&obj.name);
        o.u32(name);
        // semantic name: textures only (the engine lists the textures that have one, at most 127)
        let sname = if matches!(obj.kind, Kind::Texture) { name } else { 0 };
        o.u32(sname);
        o.u32(obj.kind.type_id());
        o.u32((i as u32) << 16); // sindex 0 | index
        o.u32(crc20(&obj.name)); // hash
        o.u32(0); // annotations
        match &obj.kind {
            Kind::CBuffer { dwords } => {
                o.u32(*dwords); // size | variable_num 0
                o.u32(0); // crc
                o.u32(0); // variables
                let init = o.buf.len();
                o.u32(0);
                o.align(16);
                let at = o.at();
                o.put(init, at);
                o.buf.resize(o.buf.len() + *dwords as usize * 4, 0);
            }
            Kind::Texture | Kind::Struct => {
                o.buf.resize(o.buf.len() + 32, 0);
            }
            Kind::Function { objects } => {
                o.u32(0); // argument/local/immediate counts
                o.u32(objects.len() as u32); // object_num:10, depend_num 0
                o.u32(0); // domain bits
                o.u32(0); // locals
                o.u32(0); // immediates
                o.u32(0); // statements
                let list = o.buf.len();
                o.u32(0); // objects
                o.u32(0); // depends
                o.buf.resize(o.buf.len() + 28, 0); // ret VARIABLE
                if !objects.is_empty() {
                    let at = o.at();
                    o.put(list, at);
                    for &x in objects {
                        o.buf.extend_from_slice(&x.to_le_bytes());
                    }
                }
            }
            Kind::Sampler { bits } => {
                o.u32(*bits);
                o.f32(0.0); // lod bias
                o.f32(0.0); // lod min
                o.f32(f32::MAX); // lod max
                o.buf.resize(o.buf.len() + 16, 0); // border color
            }
            Kind::Blend { bits0, bits1, masks } => {
                o.u32(*bits0);
                o.u32(*bits1);
                o.buf.extend_from_slice(masks);
            }
            Kind::DepthStencil { bits0, bits1 } => {
                o.u32(*bits0);
                o.u32(*bits1);
            }
            Kind::Rasterizer { bits } => {
                o.u32(*bits);
                o.u32(0);
                o.f32(0.0);
                o.f32(0.0);
            }
            Kind::Technique { passes } => {
                o.u32(passes.len() as u32);
                for p in passes {
                    for h in [p.vs, p.ps, p.gs, 0, 0, 0] {
                        o.u32(h);
                    }
                    o.u32(p.blend | p.rasterizer << 10 | p.depth << 20);
                    o.u32(i as u32 & 0xFFFF);
                    let n = o.s(&p.name);
                    o.u32(n);
                    o.u32(0);
                }
            }
            Kind::InputLayout { stride, elems } => {
                o.u32(elems.len() as u32 | stride << 16);
                o.u32(0); // default values
                for e in elems {
                    let n = o.s(e.name);
                    o.u32(n);
                    o.u32(
                        e.sindex
                            | (e.fmt as u32) << 6
                            | e.count << 11
                            | e.start << 18
                            | e.offset << 22
                            | (e.instance as u32) << 31,
                    );
                }
            }
        }
    }
    o.align(16);
    let pool = o.at();
    o.put(0x10, pool);
    let p = std::mem::take(&mut o.pool);
    o.buf.extend_from_slice(&p);
    o.buf
}
