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

/// A technique not written yet: nothing drawn (every vertex outside the clip volume).
const NOTHING: &str = r#"
struct VO { float4 pos : SV_Position; };
VO VS(uint id : SV_VertexID) { VO o; o.pos = float4(0, 0, 2, 1); return o; }
float4 PS(VO i) : SV_Target { return float4(0, 0, 0, 0); }
"#;
