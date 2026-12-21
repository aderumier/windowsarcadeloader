//! The payload's shaders for the techniques of the rebuilt package. The engine binds a shader's
//! resources by name (reflection): cbuffer, texture and sampler names are package objects.
//! Vertex input: the engine maps the input layout's bytes by format and makes one D3D element of
//! each run of at most 4 components of one format (adjacent elements merge), with positional
//! semantics POSITION, NORMAL, TANGENT, BINORMAL, then TEXCOORD0, TEXCOORD1... ([`vertex_input`]
//! declares those registers and unpacks the layout's elements, `V unpack(VI)`).

use super::mfx::{Elem, Fmt, Kind};

/// HLSL of `technique` pass `pass` drawn with input layout `layout` (object name, its kind), or
/// `None`.
pub fn source(technique: &str, pass: u32, layout: &str, kind: &Kind) -> Option<String> {
    let body = match (technique, layout, pass) {
        ("TSystem", "IASystemClear", _) => CLEAR,
        ("TSystem", "IASystemCopy", 5) => COPY_DEPTH,
        ("TSystem", "IASystemCopy", _) => COPY,
        ("TGUI", "IAGUI", 0) => GUI_FLAT,
        ("TGUI", "IAGUI", _) => GUI,
        ("TMaterialStd", _, 0) => return material(layout, kind, Mode::Color),
        ("TShadowCast", _, _) => return material(layout, kind, Mode::Cast),
        ("TShadowReceive", _, _) => return material(layout, kind, Mode::Receive),
        ("TPrimitive2D", "IAPrimitivePolygon", 0) => PRIM_2D,
        ("TPrimitive", "IAPrimitivePolygon", 0) => PRIM_3D,
        // 3D techniques (models, effects): not written yet, drawn as nothing (no vertex input:
        // their draws may not give their input layout)
        (t, _, _) if t.starts_with('T') => return Some(format!("{COMMON}\n{NOTHING}")),
        _ => return None,
    };
    Some(format!("{COMMON}\n{}\n{body}", vertex_input(kind)?))
}

/// Components of a format in one D3D element and their HLSL type.
fn components(fmt: Fmt) -> (usize, &'static str) {
    match fmt {
        Fmt::F32 => (4, "float"),
        Fmt::S16 | Fmt::S8 => (1, "int"),
        Fmt::U16 | Fmt::U8 => (1, "uint"),
        _ => (1, "float"),
    }
}

/// Bytes of one component.
fn size(fmt: Fmt) -> u32 {
    match fmt {
        Fmt::F32 => 4,
        Fmt::F16 | Fmt::S16 | Fmt::U16 | Fmt::S16N | Fmt::U16N => 2,
        Fmt::Scmp3N | Fmt::Ucmp3N | Fmt::Color4N => 4,
        _ => 1,
    }
}

const SEMANTICS: [&str; 4] = ["POSITION", "NORMAL", "TANGENT", "BINORMAL"];

/// `struct VI` (the engine's D3D elements), `struct V` (the layout's elements, named) and
/// `V unpack(VI i)`.
pub fn vertex_input(kind: &Kind) -> Option<String> {
    let Kind::InputLayout { elems, .. } = kind else { return None };
    let mut elems: Vec<&Elem> = elems.iter().collect();
    elems.sort_by_key(|e| e.offset);
    // the components in byte order: (format, element, component)
    let mut comps = Vec::new();
    for (k, e) in elems.iter().enumerate() {
        let n = match e.fmt {
            Fmt::Scmp3N | Fmt::Ucmp3N | Fmt::Color4N => 1,
            _ => e.count,
        };
        for c in 0..n {
            comps.push((e.fmt as u32, k, c, e.offset + c * size(e.fmt)));
        }
    }
    // the engine's elements: runs of one format, contiguous, at most 4 components
    let mut regs: Vec<Vec<usize>> = Vec::new();
    for (i, c) in comps.iter().enumerate() {
        let joins = regs.last().is_some_and(|r| {
            let p = comps[*r.last().unwrap()];
            r.len() < 4 && p.0 == c.0 && p.3 + size(elems[p.1].fmt) == c.3
        });
        if joins {
            regs.last_mut().unwrap().push(i);
        } else {
            regs.push(vec![i]);
        }
    }
    let mut vi = String::from("struct VI {\n");
    let mut place = vec![(0usize, 0usize); comps.len()];
    for (r, reg) in regs.iter().enumerate() {
        let fmt = elems[comps[reg[0]].1].fmt;
        let ty = components(fmt).1;
        let semantic = if r < 4 { SEMANTICS[r].to_string() } else { format!("TEXCOORD{}", r - 4) };
        vi += &format!("    {ty}{} r{r} : {semantic};\n", reg.len());
        for (k, &c) in reg.iter().enumerate() {
            place[c] = (r, k);
        }
    }
    vi += "};\n";
    let mut v = String::from("struct V {\n");
    let mut unpack = String::from("V unpack(VI i) {\n    V v;\n");
    for (k, e) in elems.iter().enumerate() {
        let fields: Vec<String> = comps
            .iter()
            .enumerate()
            .filter(|(_, c)| c.1 == k)
            .map(|(i, _)| format!("i.r{}.{}", place[i].0, ["x", "y", "z", "w"][place[i].1]))
            .collect();
        let n = fields.len();
        let name = format!("{}{}", e.name, if e.sindex > 0 { e.sindex.to_string() } else { String::new() });
        v += &format!("    float{n} {name};\n");
        unpack += &format!("    v.{name} = float{n}({});\n", fields.join(", "));
    }
    v += "};\n";
    unpack += "    return v;\n}\n";
    Some(format!("{vi}{v}{unpack}"))
}

const COMMON: &str = r#"
SamplerState SSLinear : register(s0);
"#;

/// Clear: clip space position and color.
const CLEAR: &str = r#"
struct VO { float4 pos : SV_Position; float4 color : COLOR0; };
VO VS(VI i) { V v = unpack(i); VO o; o.pos = float4(v.Position, 1); o.color = v.Color; return o; }
float4 PS(VO i) : SV_Target { return i.color; }
"#;

/// Copy: clip space position, texture coordinate. The source: slot 790 (name unknown, its id).
const COPY: &str = r#"
Texture2D tWal_92964;
struct VO { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
VO VS(VI i) { V v = unpack(i); VO o; o.pos = float4(v.Position, 0, 1); o.uv = v.TexCoord; return o; }
float4 PS(VO i) : SV_Target { return tWal_92964.Sample(SSLinear, i.uv); }
"#;

/// 2D primitives (the satellite's 3D views shown on its screen, frames): pixel positions (slot
/// 350: the target's size and its inverse in row 1), color, the draw's texture (slot 790),
/// texture coordinates in 1/4096 (16-bit normalized: * 32767 / 4096).
const PRIM_2D: &str = r#"
Texture2D tWal_92964;
cbuffer CBWalSlot350 { float4 gScreenSign; float4 gScreen; };
struct VO { float4 pos : SV_Position; float4 color : COLOR0; float2 uv : TEXCOORD0; };
VO VS(VI i) {
    V v = unpack(i);
    VO o;
    o.pos = float4(v.Position.xy * gScreen.zw * float2(2, -2) + float2(-1, 1), 0, 1);
    o.color = v.Color; o.uv = v.TexCoord * (32767.0 / 4096.0); return o;
}
float4 PS(VO i) : SV_Target { float4 c = tWal_92964.Sample(SSLinear, i.uv) * i.color; clip(c.a - 1.0 / 255); return c; }
"#;

/// 3D primitives (effects, the board's shapes): world positions seen by the camera (slot 349).
const PRIM_3D: &str = r#"
Texture2D tWal_92964;
cbuffer CBWalSlot349 { row_major float4x4 gViewProj; };
struct VO { float4 pos : SV_Position; float4 color : COLOR0; float2 uv : TEXCOORD0; };
VO VS(VI i) {
    V v = unpack(i);
    VO o;
    o.pos = mul(float4(v.Position, 1), gViewProj);
    o.color = v.Color; o.uv = v.TexCoord * (32767.0 / 4096.0); return o;
}
float4 PS(VO i) : SV_Target { float4 c = tWal_92964.Sample(SSLinear, i.uv) * i.color; clip(c.a - 1.0 / 255); return c; }
"#;

/// Depth copy (pass 5).
const COPY_DEPTH: &str = r#"
Texture2D tDepthMap;
struct VO { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
VO VS(VI i) { V v = unpack(i); VO o; o.pos = float4(v.Position, 0, 1); o.uv = v.TexCoord; return o; }
float4 PS(VO i) : SV_Target { return tDepthMap.Sample(SSLinear, i.uv); }
"#;

/// GUI sprites (pass 1): sprite position (its world matrix to screen pixels, then the screen
/// transform), vertex color, texture coordinate in texels. The GUI's "_ID" textures (BC3) hold
/// luminance in alpha, Cr in red, Cb in blue (BT.601), opacity in green.
const GUI: &str = r#"
Texture2D tGUIBaseMap;
cbuffer CBWalGUIScreen { float4 gScreen; };
cbuffer CBWalGUIWorld { row_major float4x4 gWorld; };
struct VO { float4 pos : SV_Position; float4 color : COLOR0; float2 uv : TEXCOORD0; };
VO VS(VI i) {
    V v = unpack(i);
    VO o;
    float4 p = mul(float4(v.Position, 1), gWorld);
    o.pos = float4(p.xy * gScreen.xy + gScreen.zw, 0, 1);
    float w, h;
    tGUIBaseMap.GetDimensions(w, h);
    o.color = v.Color; o.uv = v.TexCoord / float2(w, h); return o;
}
float4 PS(VO i) : SV_Target {
    float4 t = tGUIBaseMap.Sample(SSLinear, i.uv);
    float y = t.a, cr = t.r - 0.5, cb = t.b - 0.5;
    float3 c = float3(y + 1.402 * cr, y - 0.344 * cb - 0.714 * cr, y + 1.772 * cb);
    return float4(saturate(c), t.g) * i.color;
}
"#;

/// GUI shapes (pass 0, no world matrix): screen pixel position, vertex color.
const GUI_FLAT: &str = r#"
cbuffer CBWalGUIScreen { float4 gScreen; };
struct VO { float4 pos : SV_Position; float4 color : COLOR0; };
VO VS(VI i) {
    V v = unpack(i);
    VO o;
    o.pos = float4(v.Position.xy * gScreen.xy + gScreen.zw, 0, 1);
    o.color = v.Color; return o;
}
float4 PS(VO i) : SV_Target { return i.color; }
"#;

/// Models (TMaterialStd pass 0): the albedo map times the vertex color. Static meshes placed by
/// their world matrix (slot 353: three rows, translation in w), skinned ones by their joint's
/// matrix in `tMatrixMap` (three texels per joint, 256 joints a row; slot 516: 1/256, the draw's
/// first joint / 256, its row / 64, written at 0x6334a7), then the camera (slot 349: view
/// projection, `mul(p, m)`).
#[derive(PartialEq)]
enum Mode {
    /// TMaterialStd: the albedo map times the vertex color, darkened where the light mask
    /// (`tLightMaskMap`, the shadows the receivers wrote, screen sized) says shadow.
    Color,
    /// TShadowCast: depth only, seen from the light (the camera slot holds the light's camera,
    /// one cascade of the 1024 x 3072 shadow atlas a draw); transparent texels cut out.
    Cast,
    /// TShadowReceive: the shadow amount (1 shadowed) into the light mask (cleared to 0): the
    /// world position in the light's three cascades (slot 591 rows 3-6, 7-10, 11-14, already
    /// mapped into the atlas's texture coordinates), tested against `tShadowMapCombine`.
    Receive,
}

/// How dark a shadow makes a model (the light's share it takes).
const SHADOW: &str = "0.45";

fn material(layout: &str, kind: &Kind, mode: Mode) -> Option<String> {
    let Kind::InputLayout { elems, .. } = kind else { return None };
    let has = |n: &str| elems.iter().any(|e| e.name == n && e.sindex == 0);
    if !has("Position") || !has("TexCoord") {
        return Some(format!("{COMMON}\n{NOTHING}"));
    }
    let mut src = format!("{COMMON}\n{}\n", vertex_input(kind)?);
    src += "Texture2D tAlbedoMap;\n";
    src += "cbuffer CBWalSlot349 { row_major float4x4 gViewProj; };\n";
    if layout.starts_with("IASkin") {
        // the joints and their weights: one joint in position w (16-bit), two in half floats
        // (the first one's weight in position w), four in bytes (weights: position w, then
        // half floats or bytes)
        let (joints, weights) = if !has("Joint") {
            ("uint4(round(v.Position.w * 32767), 0, 0, 0)", "float4(1, 0, 0, 0)")
        } else if layout.contains("2wt") && layout.contains("TB") {
            ("uint4(v.Joint.xy, 0, 0)", "float4(v.Position.w, 1 - v.Position.w, 0, 0)")
        } else if has("Weight") && layout.contains("TB4") {
            ("uint4(v.Joint)", "float4(v.Position.w, v.Weight.xy, 1 - v.Position.w - v.Weight.x - v.Weight.y)")
        } else if layout.contains("TB8") {
            // eight joints in bytes, the first weight in position w, the next ones in bytes
            // (four, then three: Luigi's and Yoshi's meshes, read as four byte weights their
            // vertices flew off in spikes)
            ("uint4(v.Joint)", "float4(v.Position.w, v.Weight.xyz)")
        } else if has("Weight") {
            ("uint4(v.Joint)", "v.Weight / max(dot(v.Weight, 1), 0.0001)")
        } else {
            ("uint4(v.Joint.xy, 0, 0)", "float4(v.Position.w, 1 - v.Position.w, 0, 0)")
        };
        let more = if layout.contains("TB8") {
            "uint4 j1 = uint4(v.Joint1); float4 w1 = float4(v.Weight.w, v.Weight1.xyz);
    if (w1.x > 0) r += mul(joint(j1.x), p) * w1.x;
    if (w1.y > 0) r += mul(joint(j1.y), p) * w1.y;
    if (w1.z > 0) r += mul(joint(j1.z), p) * w1.z;
    if (w1.w > 0) r += mul(joint(j1.w), p) * w1.w;"
        } else {
            ""
        };
        src += &format!(
            r#"
Texture2D tMatrixMap;
cbuffer CBWalSlot516 {{ float4 gMatrixAt; }};
float3x4 joint(uint j) {{
    int x = ((int)(gMatrixAt.y * 256 + 0.5) + (int)j) * 3;
    int y = (int)(gMatrixAt.z * 64 + 0.5);
    return float3x4(tMatrixMap.Load(int3(x, y, 0)), tMatrixMap.Load(int3(x + 1, y, 0)), tMatrixMap.Load(int3(x + 2, y, 0)));
}}
float3 place(V v) {{
    float4 p = float4(v.Position.xyz, 1);
    uint4 j = {joints};
    float4 w = {weights};
    float3 r = mul(joint(j.x), p) * w.x;
    if (w.y > 0) r += mul(joint(j.y), p) * w.y;
    if (w.z > 0) r += mul(joint(j.z), p) * w.z;
    if (w.w > 0) r += mul(joint(j.w), p) * w.w;
    {more}
    return r;
}}
"#
        );
    } else {
        src += r#"
cbuffer CBWalSlot353 { float4 gWorld[3]; };
float3 place(V v) { float4 p = float4(v.Position.xyz, 1); return float3(dot(gWorld[0], p), dot(gWorld[1], p), dot(gWorld[2], p)); }
"#;
    }
    // vertex colors at half scale (0x7f: 1)
    let color = if has("Color") { "float4(v.Color.rgb * 2, v.Color.a)" } else { "float4(1, 1, 1, 1)" };
    // research (`WAL_TYPEX_MTSHADER_DBG`): 1 magenta models, 2 also without the camera
    let dbg: u32 = std::env::var("WAL_TYPEX_MTSHADER_DBG").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let pos = if (4..=8).contains(&dbg) {
        "mul(float4(place(v), 1), gViewProj)"
    } else if dbg >= 3 {
        "float4(v.Position.xy * (abs(v.Position.x) > 2 ? 0.004 : 0.9), 0.5, 1)"
    } else if dbg >= 2 { "float4(place(v).xy * 0.004, 0.5, 1)" } else { "mul(float4(place(v), 1), gViewProj)" };
    let tint = match layout {
        "IASkinTB1wt" => "float4(1, 0, 0, 1)",
        "IASkinTB2wt" => "float4(0, 1, 0, 1)",
        "IASkinTB4wt" => "float4(0, 0, 1, 1)",
        "IASkinTBC1wt" => "float4(1, 1, 0, 1)",
        "IASkinTBC2wt" => "float4(0, 1, 1, 1)",
        "IASkinTB8wt" => "float4(1, 0.5, 0, 1)",
        _ => "float4(1, 1, 1, 1)",
    };
    let tinted = format!("{tint} * (0.5 + 0.5 * tAlbedoMap.Sample(SSLinear, i.uv).g)");
    let ps = if dbg == 4 {
        tinted.as_str()
    } else if (1..4).contains(&dbg) { "float4(1, 0, 1, 1) + tAlbedoMap.Sample(SSLinear, i.uv) * 0.001" } else { "tAlbedoMap.Sample(SSLinear, i.uv) * i.color" };
    // `Texture2D<float4>`: a texture the draw may leave unset (the getter draws it anyway; an
    // unset one reads 0): the light mask, on screens without shadows
    let ps = match mode {
        Mode::Color => {
            src += "Texture2D<float4> tLightMaskMap;\n";
            // research (`WAL_TYPEX_MTSHADER_DBG=5`): the light mask in red over the models
            let mask = if (5..=8).contains(&dbg) { "c.rgb = c.rgb * 0.3 + float3(tLightMaskMap.Load(int3(i.pos.xy, 0)).r, 0, 0);" } else { "" };
            format!("float4 c = {ps}; clip(c.a - 0.25); c.rgb *= 1 - {SHADOW} * tLightMaskMap.Load(int3(i.pos.xy, 0)).r; {mask} return c;")
        }
        Mode::Cast => "clip(tAlbedoMap.Sample(SSLinear, i.uv).a - 0.25); return 0;".to_string(),
        Mode::Receive => {
            src += r#"
Texture2D tShadowMapCombine;
cbuffer CBWalSlot591 { float4 gShadowHead[3]; row_major float4x4 gShadowCascade[3]; };
float shadowed(float3 w) {
    float sw, sh;
    tShadowMapCombine.GetDimensions(sw, sh);
    [unroll] for (int k = 0; k < 3; k++) {
        float4 s = mul(float4(w, 1), gShadowCascade[k]);
        s.xyz /= s.w;
        if (s.x > 0 && s.x < 1 && s.y > k / 3.0 && s.y < (k + 1) / 3.0 && s.z > 0 && s.z < 1) {
            int2 t = int2(s.xy * float2(sw, sh));
            float n = 0;
            [unroll] for (int y = -1; y <= 1; y++)
                [unroll] for (int x = -1; x <= 1; x++)
                    n += s.z - 0.002 > tShadowMapCombine.Load(int3(t + int2(x, y), 0)).r ? 1 : 0;
            return n / 9;
        }
    }
    return 0;
}
"#;
            // research (`WAL_TYPEX_MTSHADER_DBG=6`): a constant 0.5
            if dbg == 6 { "return float4(0.5, 0.5, 0.5, 0.5);".to_string() }
            // 7: the shadow map's depth under the point (0.1 outside the cascades), 8: the point's
            else if dbg == 7 || dbg == 8 { format!("float a = 0.1; float sw, sh; tShadowMapCombine.GetDimensions(sw, sh); [unroll] for (int k = 2; k >= 0; k--) {{ float4 s = mul(float4(i.world, 1), gShadowCascade[k]); s.xyz /= s.w; if (s.x > 0 && s.x < 1 && s.y > k / 3.0 && s.y < (k + 1) / 3.0) a = {}; }} return float4(a, a, a, a);", if dbg == 7 { "tShadowMapCombine.Load(int3(s.xy * float2(sw, sh), 0)).r" } else { "s.z" }) } else { "float a = shadowed(i.world); return float4(a, a, a, a);".to_string() }
        }
    };
    src += &format!(
        r#"
struct VO {{ float4 pos : SV_Position; float4 color : COLOR0; float2 uv : TEXCOORD0; float3 world : TEXCOORD1; }};
VO VS(VI i) {{
    V v = unpack(i);
    VO o;
    o.pos = {pos};
    o.color = {color}; o.uv = v.TexCoord.xy; o.world = place(v); return o;
}}
float4 PS(VO i) : SV_Target {{ {ps} }}
"#
    );
    Some(src)
}

/// A technique not written yet: nothing drawn (every vertex outside the clip volume).
const NOTHING: &str = r#"
struct VO { float4 pos : SV_Position; };
VO VS(uint id : SV_VertexID) { VO o; o.pos = float4(0, 0, 2, 1); return o; }
float4 PS(VO i) : SV_Target { return float4(0, 0, 0, 0); }
"#;
