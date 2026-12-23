//! Post-processing of the game's picture when it is scaled to its window: a chain of pixel
//! shader passes (`WAL_SCALING`, `WAL_SHADER`, `WAL_SHADER_FILE`) run where the payload scales the back buffer
//! into the screen-sized picture (`shader_d3d9`: the Direct3D 9 letterbox; `shader_d3d11`: a
//! window-sized swap chain over a DXGI game's window; `shader_d3d8`: a Direct3D 8 game's back
//! buffer read back and drawn through the Direct3D 11 chain). The Sinden frame is drawn around
//! the result, never through it.
//!
//! Built-in passes: `fsr` (AMD FidelityFX Super Resolution 1: EASU edge-adaptive upscaling,
//! then RCAS sharpening, `WAL_FSR_SHARPNESS`), `crt` (a CRT picture after Timothy Lottes'
//! public domain CRT shader: Gaussian scanlines, bloom, aperture grille), `crt-curved` (the same
//! with a curved tube: guns then aim beside the picture's edges), `scanlines` (dark lines between
//! the game's lines), `sharp` (sharp bilinear for pixel art: each game pixel a crisp square, only
//! its edges blended over about one screen pixel, even at a fractional scale; FSR rounds
//! sprites off: Chaos Breaker). A chain is comma-separated (`fsr,scanlines`).
//!
//! `WAL_SHADER_FILE`: a pass of the user's own, an HLSL file appended to the chain. It defines
//! `float4 effect(float2 uv)` (uv 0..1 over the pass's picture) and may use the prelude's
//! `Source(uv)` (bilinear) and `SourcePoint(uv)` samples of the pass input, `SourceSize`,
//! `OriginalSize` (the game's picture), `OutputSize` (each `float4(w, h, 1/w, 1/h)`) and `Params`
//! (x: RCAS sharpness, y: frame count, z: the CRT's lines). The same source compiles for Direct3D 9 (ps_3_0, `D3D9`
//! defined) and Direct3D 11 (ps_4_0, `D3D11` defined).
//!
//! FSR 1 is MIT licensed (Copyright (c) 2021 Advanced Micro Devices, Inc.); its EASU and RCAS
//! are written here again in plain float HLSL, which the Direct3D 9 shader model 3 also runs.
use std::sync::OnceLock;

use crate::log;

/// The API a pass is compiled for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Api {
    D3D9,
    D3D11,
}

/// One pass of the chain: its name (logs) and its `effect` function's source.
pub struct Pass {
    pub name: String,
    pub source: String,
}

/// The chain (empty: off): the scaling (`WAL_SCALING`: fsr, sharp), then the shader
/// (`WAL_SHADER`: crt, crt-curved, scanlines, or a chain of any passes and .hlsl files), then
/// `WAL_SHADER_FILE`. Two options, so FSR then a CRT.
pub fn passes() -> &'static [Pass] {
    static PASSES: OnceLock<Vec<Pass>> = OnceLock::new();
    PASSES.get_or_init(|| {
        let var = |key| std::env::var(key).unwrap_or_default();
        let chain = chain(&var("WAL_SCALING"), &var("WAL_SHADER"));
        let file = std::env::var("WAL_SHADER_FILE").unwrap_or_default();
        let passes = parse(&chain, &file, |path| std::fs::read_to_string(path).map_err(|e| e.to_string()));
        if !passes.is_empty() {
            log!("shader: {}", passes.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(" -> "));
        }
        passes
    })
}

/// Whether a chain runs.
/// The scaling, then the shader: one comma-separated chain (off entries are skipped by `parse`).
fn chain(scaling: &str, shader: &str) -> String {
    [scaling, shader].join(",")
}

pub fn active() -> bool {
    !passes().is_empty()
}

fn parse(chain: &str, file: &str, read: impl Fn(&str) -> Result<String, String>) -> Vec<Pass> {
    let mut passes = Vec::new();
    let pass = |name: &str, source: &str| Pass { name: name.into(), source: source.into() };
    for name in chain.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        match name.to_ascii_lowercase().as_str() {
            "0" | "none" | "off" => {}
            "fsr" => {
                passes.push(pass("fsr-easu", EASU));
                passes.push(pass("fsr-rcas", RCAS));
            }
            "crt" => passes.push(Pass { name: "crt".into(), source: format!("#define CRT_WARP float2(0.0, 0.0)\n{CRT}") }),
            "crt-curved" => passes.push(Pass { name: "crt-curved".into(), source: format!("#define CRT_WARP float2(1.0 / 32.0, 1.0 / 24.0)\n{CRT}") }),
            "scanlines" => passes.push(pass("scanlines", SCANLINES)),
            "sharp" => passes.push(pass("sharp", SHARP)),
            other if other.ends_with(".hlsl") || other.ends_with(".fx") => match read(name) {
                Ok(source) => passes.push(Pass { name: name.into(), source }),
                Err(e) => log!("shader: {name}: {e}"),
            },
            other => log!("shader: unknown pass {other:?} (fsr, sharp, crt, crt-curved, scanlines or an .hlsl file)"),
        }
    }
    let file = file.trim();
    if !file.is_empty() && file != "0" {
        match read(file) {
            Ok(source) => passes.push(Pass { name: file.into(), source }),
            Err(e) => log!("shader: {file}: {e}"),
        }
    }
    passes
}

/// `WAL_FSR_SHARPNESS` (0..100, 100 the sharpest): RCAS's `exp2(-stops)`, 2 stops at 0.
pub fn sharpness() -> f32 {
    let percent = std::env::var("WAL_FSR_SHARPNESS").ok().and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(80.0).clamp(0.0, 100.0);
    (-(100.0 - percent) / 50.0).exp2()
}

/// The pass constants: SourceSize, OriginalSize, OutputSize, Params (c0..c3, cbuffer b0).
pub fn constants(source: (u32, u32), original: (u32, u32), output: (u32, u32), frame: u32) -> [f32; 16] {
    let size = |(w, h): (u32, u32)| {
        let (w, h) = (w.max(1) as f32, h.max(1) as f32);
        [w, h, 1.0 / w, 1.0 / h]
    };
    let mut c = [0f32; 16];
    c[0..4].copy_from_slice(&size(source));
    c[4..8].copy_from_slice(&size(original));
    c[8..12].copy_from_slice(&size(output));
    c[12] = sharpness();
    c[13] = frame as f32;
    c[14] = crt_lines(original.1);
    c
}

/// The lines a CRT pass draws (`Params.z`): `WAL_CRT_LINES`, else (`auto`) the game's lines
/// divided by ceil(lines / 480): a full HD picture as 360 lines, 1360x768 as 384, 640x480 as
/// itself. One scanline per game line of a full HD game was invisible (Contra: Evolution).
pub fn crt_lines(height: u32) -> f32 {
    static SET: OnceLock<Option<u32>> = OnceLock::new();
    let set = *SET.get_or_init(|| std::env::var("WAL_CRT_LINES").ok().and_then(|v| v.trim().parse().ok()).filter(|&n: &u32| n >= 120));
    let height = height.max(1);
    set.unwrap_or_else(|| height / height.div_ceil(480)).min(height) as f32
}

/// The whole HLSL of a pass: the prelude of `api`, the pass, its entry points.
pub fn hlsl(pass: &Pass, api: Api) -> String {
    let (prelude, entries) = match api {
        Api::D3D9 => (PRELUDE_D3D9, ENTRIES_D3D9),
        Api::D3D11 => (PRELUDE_D3D11, ENTRIES_D3D11),
    };
    format!("{prelude}{COMMON}\n#line 1 \"{}\"\n{}\n{entries}", pass.name.replace(['\\', '"'], "/"), pass.source)
}

#[cfg(windows)]
/// `D3DCompile` (d3dcompiler_47.dll): the bytecode, or the compiler's messages.
pub fn compile(source: &str, entry: &std::ffi::CStr, target: &std::ffi::CStr) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    type P = *mut std::ffi::c_void;
    type Compile = unsafe extern "system" fn(*const u8, usize, *const i8, P, P, *const i8, *const i8, u32, u32, *mut P, *mut P) -> i32;
    let module = unsafe { LoadLibraryW(windows_sys::w!("d3dcompiler_47.dll")) };
    if module.is_null() {
        return Err("d3dcompiler_47.dll not found".into());
    }
    let f = unsafe { GetProcAddress(module, c"D3DCompile".as_ptr() as *const u8) }.ok_or("no D3DCompile")?;
    let compile: Compile = unsafe { std::mem::transmute(f) };
    let method = |b: P, i: usize| unsafe { *(*(b as *const *const usize)).add(i) };
    let blob = |b: P| -> Vec<u8> {
        let ptr: unsafe extern "system" fn(P) -> *const u8 = unsafe { std::mem::transmute(method(b, 3)) };
        let len: unsafe extern "system" fn(P) -> usize = unsafe { std::mem::transmute(method(b, 4)) };
        unsafe { std::slice::from_raw_parts(ptr(b), len(b)) }.to_vec()
    };
    let release = |b: P| {
        if !b.is_null() {
            let f: unsafe extern "system" fn(P) -> u32 = unsafe { std::mem::transmute(method(b, 2)) };
            unsafe { f(b) };
        }
    };
    let (mut code, mut errors): (P, P) = (std::ptr::null_mut(), std::ptr::null_mut());
    // D3DCOMPILE_OPTIMIZATION_LEVEL3
    let hr = unsafe { compile(source.as_ptr(), source.len(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), entry.as_ptr(), target.as_ptr(), 1 << 15, 0, &mut code, &mut errors) };
    let messages = if errors.is_null() { String::new() } else { String::from_utf8_lossy(&blob(errors)).trim_end_matches('\0').trim().to_string() };
    release(errors);
    if hr < 0 || code.is_null() {
        release(code);
        return Err(format!("{hr:#x} {messages}"));
    }
    let bytes = blob(code);
    release(code);
    Ok(bytes)
}

const PRELUDE_D3D9: &str = r#"#define D3D9 1
float4 SourceSize : register(c0);
float4 OriginalSize : register(c1);
float4 OutputSize : register(c2);
float4 Params : register(c3);
sampler2D SourceLinearSampler : register(s0);
sampler2D SourcePointSampler : register(s1);
float4 Source(float2 uv) { return tex2Dlod(SourceLinearSampler, float4(uv, 0, 0)); }
float4 SourcePoint(float2 uv) { return tex2Dlod(SourcePointSampler, float4(uv, 0, 0)); }
"#;

const ENTRIES_D3D9: &str = r#"
struct WalVertex { float4 pos : POSITION; float2 uv : TEXCOORD0; };
WalVertex vs_main(float4 pos : POSITION, float2 uv : TEXCOORD0) { WalVertex v; v.pos = pos; v.uv = uv; return v; }
float4 ps_main(float2 uv : TEXCOORD0) : COLOR { return float4(effect(uv).rgb, 1.0); }
"#;

const PRELUDE_D3D11: &str = r#"#define D3D11 1
cbuffer WalConstants : register(b0) { float4 SourceSize; float4 OriginalSize; float4 OutputSize; float4 Params; };
Texture2D SourceTexture : register(t0);
SamplerState SourceLinearSampler : register(s0);
SamplerState SourcePointSampler : register(s1);
float4 Source(float2 uv) { return SourceTexture.SampleLevel(SourceLinearSampler, uv, 0); }
float4 SourcePoint(float2 uv) { return SourceTexture.SampleLevel(SourcePointSampler, uv, 0); }
"#;

const ENTRIES_D3D11: &str = r#"
struct WalVertex { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
// a triangle covering the viewport, its texture coordinates 0..1 there
WalVertex vs_main(uint id : SV_VertexID) {
    WalVertex v;
    float2 p = float2((id << 1) & 2, id & 2);
    v.pos = float4(p.x * 2 - 1, 1 - p.y * 2, 0, 1);
    v.uv = p;
    return v;
}
float4 ps_main(WalVertex v) : SV_Target { return float4(effect(v.uv).rgb, 1.0); }
"#;

const COMMON: &str = r#"
float3 WalMin3(float3 a, float3 b, float3 c) { return min(a, min(b, c)); }
float3 WalMax3(float3 a, float3 b, float3 c) { return max(a, max(b, c)); }
float WalMin3f(float a, float b, float c) { return min(a, min(b, c)); }
float WalMax3f(float a, float b, float c) { return max(a, max(b, c)); }
// the texel (x, y) of the pass input (integer coordinates), unfiltered
float3 Texel(float2 t) { return SourcePoint((t + 0.5) * SourceSize.zw).rgb; }
"#;

/// FSR 1 EASU: the input upscaled to the output size, a 12-tap Lanczos-2 approximation shaped
/// along the local edge (FsrEasuF of ffx_fsr1.h, float).
const EASU: &str = r#"
float EasuLuma(float3 c) { return c.b * 0.5 + (c.r * 0.5 + c.g); }

void EasuSet(inout float2 dir, inout float len, float w, float lA, float lB, float lC, float lD, float lE) {
    //    a
    //  b c d
    //    e
    float dc = lD - lC;
    float cb = lC - lB;
    float lenX = max(abs(dc), abs(cb));
    lenX = lenX > 0.0 ? 1.0 / lenX : 0.0;
    float dirX = lD - lB;
    dir.x += dirX * w;
    lenX = saturate(abs(dirX) * lenX);
    lenX *= lenX;
    len += lenX * w;
    float ec = lE - lC;
    float ca = lC - lA;
    float lenY = max(abs(ec), abs(ca));
    lenY = lenY > 0.0 ? 1.0 / lenY : 0.0;
    float dirY = lE - lA;
    dir.y += dirY * w;
    lenY = saturate(abs(dirY) * lenY);
    lenY *= lenY;
    len += lenY * w;
}

void EasuTap(inout float3 aC, inout float aW, float2 off, float2 dir, float2 len, float lob, float clp, float3 c) {
    float2 v;
    v.x = off.x * dir.x + off.y * dir.y;
    v.y = off.x * -dir.y + off.y * dir.x;
    v *= len;
    float d2 = min(v.x * v.x + v.y * v.y, clp);
    float wB = 2.0 / 5.0 * d2 - 1.0;
    float wA = lob * d2 - 1.0;
    wB *= wB;
    wA *= wA;
    wB = 25.0 / 16.0 * wB - (25.0 / 16.0 - 1.0);
    float w = wB * wA;
    aC += c * w;
    aW += w;
}

float4 effect(float2 uv) {
    float2 pp = uv * SourceSize.xy - 0.5;
    float2 fp = floor(pp);
    pp -= fp;
    //    b c
    //  e f g h
    //  i j k l
    //    n o
    float3 b = Texel(fp + float2(0, -1));
    float3 c = Texel(fp + float2(1, -1));
    float3 e = Texel(fp + float2(-1, 0));
    float3 f = Texel(fp + float2(0, 0));
    float3 g = Texel(fp + float2(1, 0));
    float3 h = Texel(fp + float2(2, 0));
    float3 i = Texel(fp + float2(-1, 1));
    float3 j = Texel(fp + float2(0, 1));
    float3 k = Texel(fp + float2(1, 1));
    float3 l = Texel(fp + float2(2, 1));
    float3 n = Texel(fp + float2(0, 2));
    float3 o = Texel(fp + float2(1, 2));
    float bL = EasuLuma(b), cL = EasuLuma(c), eL = EasuLuma(e), fL = EasuLuma(f);
    float gL = EasuLuma(g), hL = EasuLuma(h), iL = EasuLuma(i), jL = EasuLuma(j);
    float kL = EasuLuma(k), lL = EasuLuma(l), nL = EasuLuma(n), oL = EasuLuma(o);
    float2 dir = 0;
    float len = 0;
    EasuSet(dir, len, (1.0 - pp.x) * (1.0 - pp.y), bL, eL, fL, gL, jL);
    EasuSet(dir, len, pp.x * (1.0 - pp.y), cL, fL, gL, hL, kL);
    EasuSet(dir, len, (1.0 - pp.x) * pp.y, fL, iL, jL, kL, nL);
    EasuSet(dir, len, pp.x * pp.y, gL, jL, kL, lL, oL);
    float2 dir2 = dir * dir;
    float dirR = dir2.x + dir2.y;
    bool zro = dirR < 1.0 / 32768.0;
    dirR = zro ? 1.0 : rsqrt(dirR);
    dir.x = zro ? 1.0 : dir.x;
    dir *= dirR;
    len = len * 0.5;
    len *= len;
    float stretch = (dir.x * dir.x + dir.y * dir.y) / max(abs(dir.x), abs(dir.y));
    float2 len2 = float2(1.0 + (stretch - 1.0) * len, 1.0 - 0.5 * len);
    float lob = 0.5 + (1.0 / 4.0 - 0.04 - 0.5) * len;
    float clp = 1.0 / lob;
    float3 aC = 0;
    float aW = 0;
    EasuTap(aC, aW, float2(0, -1) - pp, dir, len2, lob, clp, b);
    EasuTap(aC, aW, float2(1, -1) - pp, dir, len2, lob, clp, c);
    EasuTap(aC, aW, float2(-1, 1) - pp, dir, len2, lob, clp, i);
    EasuTap(aC, aW, float2(0, 1) - pp, dir, len2, lob, clp, j);
    EasuTap(aC, aW, float2(0, 0) - pp, dir, len2, lob, clp, f);
    EasuTap(aC, aW, float2(-1, 0) - pp, dir, len2, lob, clp, e);
    EasuTap(aC, aW, float2(1, 1) - pp, dir, len2, lob, clp, k);
    EasuTap(aC, aW, float2(2, 1) - pp, dir, len2, lob, clp, l);
    EasuTap(aC, aW, float2(2, 0) - pp, dir, len2, lob, clp, h);
    EasuTap(aC, aW, float2(1, 0) - pp, dir, len2, lob, clp, g);
    EasuTap(aC, aW, float2(1, 2) - pp, dir, len2, lob, clp, o);
    EasuTap(aC, aW, float2(0, 2) - pp, dir, len2, lob, clp, n);
    float3 mn = min(WalMin3(f, g, j), k);
    float3 mx = max(WalMax3(f, g, j), k);
    return float4(min(mx, max(mn, aC / aW)), 1.0);
}
"#;

/// FSR 1 RCAS: robust contrast-adaptive sharpening at the output size (FsrRcasF, float, with
/// its noise attenuation), its strength `Params.x`.
const RCAS: &str = r#"
float RcasLuma(float3 c) { return c.b * 0.5 + (c.r * 0.5 + c.g); }

float4 effect(float2 uv) {
    float2 t = floor(uv * SourceSize.xy);
    //    b
    //  d e f
    //    h
    float3 b = Texel(t + float2(0, -1));
    float3 d = Texel(t + float2(-1, 0));
    float3 e = Texel(t);
    float3 f = Texel(t + float2(1, 0));
    float3 h = Texel(t + float2(0, 1));
    float bL = RcasLuma(b), dL = RcasLuma(d), eL = RcasLuma(e), fL = RcasLuma(f), hL = RcasLuma(h);
    float nz = 0.25 * (bL + dL + fL + hL) - eL;
    float range = max(WalMax3f(bL, dL, eL), max(fL, hL)) - min(WalMin3f(bL, dL, eL), min(fL, hL));
    nz = saturate(abs(nz) / max(range, 1.0 / 1024.0));
    nz = -0.5 * nz + 1.0;
    float3 mn4 = min(WalMin3(b, d, f), h);
    float3 mx4 = max(WalMax3(b, d, f), h);
    float3 hitMin = mn4 / max(4.0 * mx4, 1.0 / 1024.0);
    float3 hitMax = (1.0 - mx4) / min(4.0 * mn4 - 4.0, -1.0 / 1024.0);
    float3 lobeRGB = max(-hitMin, hitMax);
    float lobe = max(-(0.25 - 1.0 / 16.0), min(max(lobeRGB.r, max(lobeRGB.g, lobeRGB.b)), 0.0)) * Params.x;
    lobe *= nz;
    float3 pix = (lobe * (b + d + f + h) + e) / (4.0 * lobe + 1.0);
    return float4(pix, 1.0);
}
"#;

/// A CRT tube after Timothy Lottes' CRT shader (public domain): each output pixel from the
/// game's 3x3 nearest lines (Gaussian scanlines and pixels, linear light), a wider bloom, an
/// aperture grille mask at the output's pixels. `CRT_WARP` curves the tube.
const CRT: &str = r#"
#define CRT_HARD_SCAN -8.0
#define CRT_HARD_PIX -3.0
#define CRT_HARD_BLOOM_SCAN -2.0
#define CRT_HARD_BLOOM_PIX -1.5
#define CRT_BLOOM 0.15
#define CRT_MASK_DARK 0.5
#define CRT_MASK_LIGHT 1.5
#define CRT_BRIGHT 1.0

// the tube's pixels: Params.z lines (fewer than the game's for a high resolution game), the
// game's aspect
float4 CrtRes() {
    float2 r = float2(floor(OriginalSize.x * Params.z * OriginalSize.w + 0.5), Params.z);
    return float4(r, 1.0 / r);
}

float3 CrtLinear(float3 c) { return pow(saturate(c), 2.2); }
float3 CrtGamma(float3 c) { return pow(saturate(c), 1.0 / 2.2); }

// the game's pixel nearest to pos, offset by off pixels
float3 CrtFetch(float2 pos, float2 off) {
    float4 res = CrtRes();
    pos = (floor(pos * res.xy + off) + 0.5) * res.zw;
    return CrtLinear(CRT_BRIGHT * Source(pos).rgb);
}
float2 CrtDist(float2 pos) {
    pos = pos * CrtRes().xy;
    return -((pos - floor(pos)) - 0.5);
}
float CrtGaus(float pos, float scale) { return exp2(scale * pos * pos); }

float3 CrtHorz3(float2 pos, float off) {
    float3 b = CrtFetch(pos, float2(-1, off));
    float3 c = CrtFetch(pos, float2(0, off));
    float3 d = CrtFetch(pos, float2(1, off));
    float dst = CrtDist(pos).x;
    float wb = CrtGaus(dst - 1.0, CRT_HARD_PIX);
    float wc = CrtGaus(dst, CRT_HARD_PIX);
    float wd = CrtGaus(dst + 1.0, CRT_HARD_PIX);
    return (b * wb + c * wc + d * wd) / (wb + wc + wd);
}
float3 CrtHorz5(float2 pos, float off) {
    float3 a = CrtFetch(pos, float2(-2, off));
    float3 b = CrtFetch(pos, float2(-1, off));
    float3 c = CrtFetch(pos, float2(0, off));
    float3 d = CrtFetch(pos, float2(1, off));
    float3 e = CrtFetch(pos, float2(2, off));
    float dst = CrtDist(pos).x;
    float wa = CrtGaus(dst - 2.0, CRT_HARD_BLOOM_PIX);
    float wb = CrtGaus(dst - 1.0, CRT_HARD_BLOOM_PIX);
    float wc = CrtGaus(dst, CRT_HARD_BLOOM_PIX);
    float wd = CrtGaus(dst + 1.0, CRT_HARD_BLOOM_PIX);
    float we = CrtGaus(dst + 2.0, CRT_HARD_BLOOM_PIX);
    return (a * wa + b * wb + c * wc + d * wd + e * we) / (wa + wb + wc + wd + we);
}
float CrtScan(float2 pos, float off) { return CrtGaus(CrtDist(pos).y + off, CRT_HARD_SCAN); }
float CrtBloomScan(float2 pos, float off) { return CrtGaus(CrtDist(pos).y + off, CRT_HARD_BLOOM_SCAN); }

float3 CrtTri(float2 pos) {
    return CrtHorz3(pos, -1.0) * CrtScan(pos, -1.0) + CrtHorz3(pos, 0.0) * CrtScan(pos, 0.0) + CrtHorz3(pos, 1.0) * CrtScan(pos, 1.0);
}
float3 CrtBloom(float2 pos) {
    return CrtHorz5(pos, -1.0) * CrtBloomScan(pos, -1.0) + CrtHorz5(pos, 0.0) * CrtBloomScan(pos, 0.0) + CrtHorz5(pos, 1.0) * CrtBloomScan(pos, 1.0);
}
float2 CrtWarp(float2 pos) {
    pos = pos * 2.0 - 1.0;
    pos *= float2(1.0 + pos.y * pos.y * CRT_WARP.x, 1.0 + pos.x * pos.x * CRT_WARP.y);
    return pos * 0.5 + 0.5;
}
// aperture grille: RGB stripes, one output pixel each
float3 CrtMask(float2 pixel) {
    float x = frac(pixel.x / 3.0);
    float3 mask = CRT_MASK_DARK;
    if (x < 1.0 / 3.0) mask.r = CRT_MASK_LIGHT;
    else if (x < 2.0 / 3.0) mask.g = CRT_MASK_LIGHT;
    else mask.b = CRT_MASK_LIGHT;
    return mask;
}

float4 effect(float2 uv) {
    float2 pos = CrtWarp(uv);
    if (pos.x < 0.0 || pos.y < 0.0 || pos.x > 1.0 || pos.y > 1.0) return float4(0, 0, 0, 1);
    float3 c = CrtTri(pos) + CrtBloom(pos) * CRT_BLOOM;
    // the mask only where the output has room for it (3 pixels per game pixel and more)
    if (OutputSize.x >= CrtRes().x * 3.0) c *= CrtMask(floor(uv * OutputSize.xy));
    return float4(CrtGamma(c), 1.0);
}
"#;

/// Sharp bilinear: the picture scaled by the whole factor with the nearest pixels, then the
/// rest bilinear, i.e. each game pixel flat but for a band of about one output pixel at its edges.
const SHARP: &str = r#"
float4 effect(float2 uv) {
    float2 texel = uv * SourceSize.xy;
    float2 scale = max(floor(OutputSize.xy * SourceSize.zw), 1.0);
    float2 center = frac(texel) - 0.5;
    float2 range = 0.5 - 0.5 / scale;
    float2 f = (center - clamp(center, -range, range)) * scale + 0.5;
    return Source((floor(texel) + f) * SourceSize.zw);
}
"#;

/// Dark lines between the CRT's lines (`crt_lines`: the game's, fewer for a high resolution
/// game), the picture otherwise kept.
const SCANLINES: &str = r#"
float4 effect(float2 uv) {
    float3 c = Source(uv).rgb;
    float y = frac(uv.y * Params.z) - 0.5;
    float w = exp2(-10.0 * y * y);
    return float4(c * lerp(0.55, 1.15, w), 1.0);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chains_parsed() {
        let read = |p: &str| if p == "my.hlsl" { Ok("float4 effect(float2 uv) { return Source(uv); }".into()) } else { Err("missing".into()) };
        let names = |c: &str, f: &str| parse(c, f, read).into_iter().map(|p| p.name).collect::<Vec<_>>();
        assert!(names("", "").is_empty());
        assert!(names("0", "0").is_empty());
        assert_eq!(names("fsr", ""), ["fsr-easu", "fsr-rcas"]);
        assert_eq!(names("FSR, scanlines", "my.hlsl"), ["fsr-easu", "fsr-rcas", "scanlines", "my.hlsl"]);
        assert_eq!(names("crt,bogus,gone.hlsl", ""), ["crt"]);
        assert_eq!(names("sharp", ""), ["sharp"]);
        assert_eq!(names(&chain("fsr", "crt"), ""), ["fsr-easu", "fsr-rcas", "crt"]);
        assert_eq!(names(&chain("sharp", "scanlines"), ""), ["sharp", "scanlines"]);
        assert_eq!(names(&chain("0", "crt-curved,my.hlsl"), ""), ["crt-curved", "my.hlsl"]);
        assert!(names(&chain("0", "0"), "").is_empty());
    }

    #[test]
    fn sources_assembled() {
        let pass = Pass { name: "C:\\x.hlsl".into(), source: "float4 effect(float2 uv) { return 1; }".into() };
        let d3d9 = hlsl(&pass, Api::D3D9);
        assert!(d3d9.contains("register(c0)") && d3d9.contains("#line 1 \"C:/x.hlsl\"") && d3d9.contains("ps_main"));
        assert!(hlsl(&pass, Api::D3D11).contains("SV_Target"));
    }

    /// Every built-in pass compiles for both APIs (where `d3dcompiler_47.dll` loads: Windows,
    /// Wine's vkd3d-shader or the native DLL).
    #[cfg(windows)]
    #[test]
    fn builtins_compile() {
        if compile("float4 effect(float2 uv) { return 1; }", c"x", c"ps_4_0").is_err_and(|e| e.contains("not found")) {
            return;
        }
        for pass in parse("fsr,crt,crt-curved,scanlines,sharp", "", |_| Err(String::new())) {
            for (api, vs, ps) in [(Api::D3D9, c"vs_3_0", c"ps_3_0"), (Api::D3D11, c"vs_4_0", c"ps_4_0")] {
                let source = hlsl(&pass, api);
                for (entry, target) in [(c"vs_main", vs), (c"ps_main", ps)] {
                    if let Err(e) = compile(&source, entry, target) {
                        panic!("{} {target:?}: {e}", pass.name);
                    }
                }
            }
        }
    }

    #[test]
    fn constants_laid_out() {
        let c = constants((320, 240), (320, 240), (1280, 960), 7);
        assert_eq!(&c[0..2], &[320.0, 240.0]);
        assert_eq!(c[8], 1280.0);
        assert!((c[11] - 1.0 / 960.0).abs() < 1e-9);
        assert_eq!(c[13], 7.0);
        assert_eq!(c[14], 240.0);
        assert_eq!((crt_lines(1080), crt_lines(768), crt_lines(480), crt_lines(224)), (360.0, 384.0, 480.0, 224.0));
    }
}
