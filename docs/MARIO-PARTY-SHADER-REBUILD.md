# Mario Party Fushigi no Challenge World: rebuilding the shader package

Work in progress. The dump (`games/typex/Mario Party`) has `MPR/nativeDX11/system/shader/ShaderPackage.mfx`
zero-filled, as well as the shader caches (`sc/DX11/*.spkg`, `*.sch`) and `sa/DX11/*.arc`. Without the
package the satellite stops at boot: "Shader compile failed. system\shader\ShaderPackage".
`tools/mfxgen` writes a replacement package.

## Sources

* `MPRSatellite.exe` (master build, 2017-10-06, PDB `MPRSatelliteMasterReleaseDX11.pdb`, not shipped).
* `MPRSatellite.pdb` / `MPRCenter.pdb` in the dump: a *development* build (other GUID), so names and
  type layouts only, no addresses. They are MSF files with 1024-byte blocks and a two-block directory
  map (block indices from superblock offset 0x34): llvm-pdbutil refuses them ("Too many directory
  blocks"). Re-emitted with 4096-byte blocks, `llvm-pdbutil dump -types` gives every `nDraw::` layout below.

## Shader layers (sShader2)

* `system\shader\ShaderPackage.mfx`: `rShader2`, a compiled shader *IR*: objects (cbuffers, textures,
  samplers, render states, structs, input layouts, functions as statement/expression trees, techniques).
  The engine generates HLSL from it and compiles it with `D3DCompiler_43.dll` (strings
  `mTraceHLSLCode`, `mDynamicShaderLoading`).
* `sc\DX11\root.spkg`, `sc\DX11\MprSatellite.spkg`: `rShaderPackage` (`SPK\0`, data version 0x24),
  compiled DXBC per shader key. Loader 0xa53a70 (vtable 0xbdf08c): 36-byte HEADER (magic,
  shader_version == renderer value, version, shader/vs/ps/gs/ia counts, table_num, resource_num,
  body_size, body_offset), CORE (params, resources, ia/vs/ps/gs lists, 4096-bucket id table,
  `nDraw::SHADER` records), body of bytecode.
* `sc\DX11\<app>\<16 hex>.sch`: `rShaderCache`, single cached shaders.

## MFX file (master exe loader 0x715e60, rShader2 vtable 0xbcae94, DTI 0xc9e1c4)

HEADER (`rShader2::HEADER`): `u32 magic 'MFX\0'`, `u16 major 0x35`, `u16 minor 0x21` (both checked),
`u32 shader_version`, `u32 object_num`, `u32 string_pool` (file offset), `u32 pobjects[object_num]`
(file offsets). Every pointer in the file is a file offset; names (`name`, `sname`, input element
`sname`, pass `name`) are offsets in the string pool. The loader dereferences every object from index
1 on: no null slots (index 0 is skipped).

`nDraw::OBJECT` (24 bytes, common header): `name`, `sname`, `type:6 | attr:16 | annotation_num:10`,
`sindex:16 | index:16`, `hash`, `annotations` (VARIABLE[annotation_num]). Types (`OBJECT_TYPE`): 0 CBUFFER,
1 TEXTURE, 2 FUNCTION, 3 SAMPLER, 4 BLEND, 5 DEPTHSTENCIL, 6 RASTERIZER, 7 TECHNIQUE, 8 STRUCT,
9 INPUTLAYOUT, 10 SAMPLERCMP, 11-15 streams/patches.

* CBUFFER (40): `+0x18 size:16 (dwords) | variable_num:16`, `+0x1c crc`, `+0x20 variables`,
  `+0x24 pinitvalues` (size*4 bytes, copied into the D3D11 buffer).
* FUNCTION (84): `+0x18 argument_num:8 | local_num:12 | immediate_num:12`, `+0x1c object_num:10 |
  depend_num:9 | direct_call:1 | attrtype:4 | attrcount:8`, `+0x20` tessellation bits, `+0x24 locals`,
  `+0x28 immediates`, `+0x2c pstatement`, `+0x30 objects`, `+0x34 depends` (u16 object indices),
  `+0x38 ret` (VARIABLE).
* TECHNIQUE (68): `+0x18 pass_num:16 | segmentation:1`, `+0x1c passes[]` (`nDraw::PASS`, 40 bytes:
  vs/ps/gs/hs/ds/cs handles, `blend:10 | rasterizer:10 | depthstencil:12`, `technique:16 |
  annotation_num:16`, `name`, `annotations`).
* STRUCT: `+0x18 (member count at bits 10..21)`, `+0x1c variables`.
* INPUTLAYOUT (40): `+0x18 element_num:16 | stride:16`, `+0x1c pdefaultvalues`, `+0x20 elements[]`
  (8 bytes: `sname`, `sindex:6 | format:5 | count:7 | start:4 | offset:9 | instance:1`; formats
  `INPUT_ELEMENT_FORMAT`: 1 F32, 2 F16, 3 S16, 4 U16, 5 S16N, 6 U16N, 7 S8, 8 U8, 9 S8N, 10 U8N,
  11/12 cmp3, 13 U8NL, 14 COLOR4N). Engine meshes match element names Position, Normal, Color,
  Tangent, TexCoord / UV_*.
* SAMPLER / BLEND / DEPTHSTENCIL / RASTERIZER: OBJECT + the D3D-like desc (`nDraw::*_DESC`).
* `nDraw::VARIABLE` (28): `name`, `attr:19 | ctype:3 | size:10`, `dtype:4 | col:4 | row:4 | :8 |
  element_num:12` (or struct/object handles), `sname`, `sindex:8 | offset:10 | svalue:6 |
  annotation_num:8`, `annotations`, `pinitvalues`.
* Statements `nDraw::ST_*` (type:4 first: 1 BLOCK, 2 DECLARATION, 3 EXPRESSION, 4 IF, 5 WHILE, 6 FOR,
  7 DO, 8 SWITCH, 9 CASE, 10 BREAK, 11 RETURN, 12 CONTINUE, 13 DISCARD); expressions are sequences
  of `nDraw::SQ_*` words (operators `OPERATOR_TYPE`, intrinsics `FUNCTION_TYPE`, variables
  `cbuffer:16 | variable:12`, immediates, casts, constructs, members, subscripts/swizzles).

## Runtime (sShader2, instance at [0xc9e50c])

* After load, 0x73dd60 fills a slot table at `sShader2+0x3c + index*8` (cbuffer: its init values and
  a D3D11 constant buffer; function/technique/struct: the object; states, samplers, input layouts:
  runtime objects) and looks up functions `FOutputEncodeNone`, `...RCRGB`, `...RRRGBI`, `...RRRGB`,
  `...RGBI`, `...SRGB`, `...SRGBRCRGB`, `...SRGBRRRGBI`, `...SRGBRRRGB`, `...SRGBRGBI`,
  `...Depth24`, `...Normal`, `...Variance`, `...Zero` by name, and `ReferenceTarget` annotations.
* 0x73d9b0: object id = `crc32(name) & 0xfffff` (0x597b70); duplicate ids are fatal ("Shader object
  id conflict"). A handle is `id << 12 | index`.
* The master exe hardcodes object *indices* (slots): #42 is an input layout (debug sphere, 0x719cf0),
  #349 a cbuffer of at least 16 dwords (view/projection, 0x720701), #2 a function/technique
  (0x6be1ae, draw command state). Global cbuffers (`GLOBAL_CBUFFER`): VIEWPROJECTION, VIEWFRUSTUM,
  SCREEN (`CBScreen`), WORLD, HDRFACTOR (`CBHDRFactor`), ROPTEST (`CBROPTest`).

## Materials (`.mrl`, rMaterial 0x2749c8a8, in the intact `.arc` archives)

Command triples `u32 info, u32 value, u32 handle`: `info & 0xf` command type, `info >> 20` object
index, handle = `crc20 << 12 | index` (consistent across all 192 materials). They reference 36 objects
(indices 348-1556) and technique handles up to index 3523: the original package had more than 3500
objects. Material headers also carry blend / depth-stencil / rasterizer handles.

## Names

Object ids are `crc32(name)` *without* the final xor, low 20 bits. Handles used as immediates in the
exe and in materials match names of MT Framework's shader library found as strings in the exe/PDB
(`IASystemCopy` 1, `IASystemClear` 2, `IAGUI` 77, `SSLinear` 361, `BSSolid` 372, `BSBlendAlpha`
374, `DSZTestWrite` 423, `RSMesh` 432, `BSMRTWrite0000..1111` 371/385/458-471, `tAlbedoMap` 843,
`F*` functions 1000-2653, techniques `TSystem` 2694 ... `TGUI` 2737 ... `TInfParticle` 2755).
Objects are in source declaration order, not grouped by type. A name the game needs but nobody
knows is forged (suffix brute force on the crc). The table is `crates/payload-typex/src/mtshader/objects.rs`.

Loader/initialisation constraints: slot 0 must be null; no other null slot; string offset 0 reads as
null (pool starts with an empty string); ids must be unique (placeholders skip used ids); at most 127
texture objects may carry a semantic name (`sname`); placeholders are empty structs.
Engine state enums are indices into D3D tables (sampler filter 7 = linear, address 0 = wrap, compare
and depth funcs index+1, blend factors 0 zero 1 one 4 src alpha 5 inv src alpha, raster fill 1 solid
(0 = wireframe), cull 0 none 2 back; blend write masks 0 = nothing written).

## Shaders (master build)

The master exe has no HLSL compiler (no D3DCompile import): shaders come compiled from
`sc\DX11\root.spkg` / `sc\DX11\<app>.spkg` (`rShaderPackage`) or, with dynamic loading, one
`rShaderCache` (`.sch`) per shader key. `sShader2::getShader` 0x73ed60 (thiscall: technique handle,
pass, key0, key1, key2, fallback technique) hashes a key (0x73b900), looks in the packages
(0x73d8f0), else (dynamic loading) loads the `.sch` and builds the shader with 0x73d080 (thiscall:
id_lo, id_hi, &vs, &gs, &ps, &SHADER_INPUT, &hs, &ds, &cs, flag; `nDraw::SHADER_CODE` = `codesize<<10
| regcount<<2 | compiled<<1`, crc, pcode). 0x73d080 reflects each stage (D3DReflect) and binds
cbuffers/textures/samplers *by name* (the HLSL resource name is the package object name) to their
bind points; `SV_TARGET`/`SV_DEPTH` outputs and `discard` set the shader desc.
key1 points to the draw: `[0]` input layout handle of the draw, `[4]` technique.

A complete dump (real `ShaderPackage.mfx`, `sc\DX11\*.spkg`/`*.sch`, `sa\DX11\*.arc`) renders
with the game's own shaders. Its package keeps every object name (string pool), its caches only the
shaders the dump's machine compiled: the payload then wraps the getter only to fill a shader the
caches lack (satellite: `TMaterialStd` pass 0 `IASkinTB1wt`) from its HLSL, its `CBWal…`/`tWal…`
placeholder names renamed to the package's names of the same slots (`CBViewProjection` 349,
`CBScreen` 350, `CBWorld` 353, `CBShadowReceive` 591, `CBGUIMatrix` 706).

Payload (`mtshader/mod.rs`, `WAL_TYPEX_MTSHADER=1`): writes the package beside the exe and redirects
the game's path to it, wraps the getter (detour found by its code bytes). First requests at boot:
TSystem passes 0 2 4 5 23 (IASystemCopy) and 1 (IASystemClear), TGUI passes 0 1 (IAGUI).

## State of tools/mfxgen (superseded: it now includes the payload's mtshader modules)

Writes header, string pool, dummy texture objects in every slot, an input layout (#42) and a cbuffer
(#349). With it the satellite passes the package load and the sphere setup, then crashes in the draw
command code on slot #2. Next: inventory every hardcoded slot (exe) and material handle (type, crc20),
forge names with the right crc20 (identifier suffix brute force), then write the system techniques
(clear, sprite/primitive, font) as IR and the material techniques.

## Payload shaders (what the engine expects of them)

The payload compiles HLSL (`mtshader/hlsl.rs`) with the dump's `D3DCompiler_43.dll` when the
engine's shader getter (0x73ed60) has nothing for a technique pass, and hands VS + PS
(`nDraw::SHADER_CODE`, `nDraw::SHADER_INPUT` with the draw's input layouts) to the engine's
constructor (0x73d080), which reflects them.

* **Vertex input.** `sShader2::createInputLayout` (0x73c6a0) rewrites each D3D element's
  semantic by position: POSITION, NORMAL, TANGENT, BINORMAL, then TEXCOORD0.. The element list
  comes from the input layout object (0xa27640): its bytes mapped by format, runs of at most 4
  components of one format make one element. `hlsl::vertex_input` declares those registers and
  unpacks the layout's named elements.
* **Resources are bound by name.** A shader's cbuffer/texture/sampler name is a package object;
  its index is the draw's parameter slot (draw context + 0x25c + 8 * slot: value, handle). A
  texture parameter's handle is `crc20(name) << 12 | texture id`: the writers' constant
  (`or reg,0xXXXXX000`) names 90 texture slots (793..977: tGUIBaseMap 932, tDepthMap 792, ...).
  Slot 790 (crc 0xaf340) has no known name: a forged one with the same id (`tWal_92964`).
* **A null texture crashes the bind loop** (0x635757 reads `[tex+0x50]`): guarded by a code cave
  (null leaves the stage's binding).
* **States.** A pass packs blend | rasterizer << 10 | depth << 20 slots (10 bits): the payload's
  depth-off and no-culling states are slots 751/752 (no code uses them).
* **TSystem** (input layout IASystemClear 28 bytes: clip position F32x3, color F32x4; IASystemCopy
  16 bytes: clip position F32x2, uv F32x2): pass 1 clear, copies 0/2/4/23 sample slot 790, pass 5
  samples tDepthMap.
* **TGUI** (IAGUI 24 bytes: position F32x3, color RGBA8, uv F32x2 in texels): cbuffer slot 705
  = (2 / width, -2 / height, -1, 1) (0x894c60), slot 706 = the sprite's row-major world matrix
  (0x600710). Pass 0 untextured screen-space shapes, pass 1 sprites with tGUIBaseMap.
* **YCbCr textures.** Formats 0x2a and 0x2b (every "_HQ" texture: GUI, effects, models; BC3,
  DXGI BC3_UNORM where the plain albedo formats 0x14/0x18 are sRGB) hold luminance in alpha,
  Cr in red, Cb in blue (BT.601), opacity in green. The original shaders decoded them; the
  payload rewrites their blocks as plain BC3 in the 2D texture constructor (0x7f0cd0 center,
  0x89a950 satellite: width, height, mips, faces, format, ..., data), `ycbcr.rs`.
  The TGUI passes name no blend state: a pass's blend slot, when not 0, replaces the draw's
  (0x7ded40 center), and each sprite picks its own from the 2D blend-mode table (0x551470 center,
  0x5ffc80 satellite, slots 371..402 BSDefault, BSBlendAlpha, BSAdd, ...): the effect glows are
  additive textures on an opaque black ground (black squares and stars when alpha blended).

Research switches (payload log): `WAL_TYPEX_MTSHADER_TRACE` (draw parameters per technique),
`WAL_TYPEX_MTSHADER_SHOT=<s>` (back buffer BMP beside the exe), `WAL_TYPEX_MTSHADER_D3DLOG=<frame>`
(one frame's D3D11 calls with the vertices read back from the GPU and each view's resource;
`auto`: 100 frames after the first model; it also logs the input layouts the device creates),
`WAL_TYPEX_MTSHADER_DBG` (models: 1 magenta, 2 without the camera, 3 raw positions, 4 one color
per vertex format, 5 the light mask in red, 6 the receivers writing 0.5, 7 the atlas's depth, 8
the receiver's depth in the light).

## What the center's scene needs from the package

* **`shader_version`** (header +8) = 0x416038c8: materials (`.mrl` +0x10) and shader packages
  are refused otherwise, and a refused material takes its whole archive down (models, motions:
  "resource could not be loaded" fatal error).
* **Every handle a material names must exist** (material creation 0x8ffad0 resolves them by
  crc20, 0x65fdc0): 17 objects of unknown name (a cbuffer, a sampler, a texture, 14 material
  functions) are forged with their crc (`objects.rs`).
* **The material cbuffers' sizes**: a material command copies its cbuffer's size from the
  material's data: slot 348 (`CBMaterial_…`) 288 bytes, slot 508 128 bytes in every material.
* **The engine's own cbuffers are reached by slot** (`objects + slot * 4`, the package's object
  table) and sized by the object (`+0x18` dwords, `+0x24` default values): 141 slots (349-787)
  are cbuffers `CBWalSlot<n>` of 1 KB. Zero-sized placeholders made their fixed records overrun
  the draw's buffer (render thread crashes on garbage pointers). Slots 523/524 are the instanced
  draws' matrix blocks (8 x 0xc0 bytes).
* **A null instance block** (0x633d09 copied into address 0): the copy now skips a null
  destination (`instance_copy_guard`); the code after the loop handles a null block.
* **Models (TMaterialStd pass 0, `hlsl.rs` `material`)**: albedo map times the vertex color
  (stored at half scale, 0x7f = 1). The parameters, read from the draw parameters at the
  shader getter:
  * slot 349: the camera, view projection in rows 0-3 (`mul(p, m)`; the center's camera is
    orthographic, 220 x 165 seen from z 100), view rows 7-10, its inverse 11-14;
  * slot 353: a static mesh's world matrix, three rows with the translation in w;
  * `tMatrixMap` (820, 768 x 64): the joints' matrices, three texels each, 256 a row; slot 516
    (written at 0x6334a7): 1/256, the draw's first joint / 256, its row / 64. A draw with at most
    9 joints also has them in slots 517-519 (a pointer and float4 count).
* **Model vertex formats** (`.mod` 0xd2, mesh +0x14 handle, `objects.rs`): skinned positions
  16-bit normalized; one joint: in position w (the engine merges it into one 4-component
  element); two joints: half floats, the first weight in position w; four: bytes, weights
  position w then two half floats. Slot 46 (no name known, Kinkyu's stage) is forged with its id.
* **TSystem pass 0 is an "under" blend** (source + destination × source alpha): it lays the
  half-size effects buffer (cleared to alpha 1) over the scene's copy, and the final picture
  over the cleared back buffer. Drawn as an opaque copy it replaced the 3D scene with black.
* **The getter is serialized**: two render threads asked for the same shader together and two
  builds of one shader crashed both (eip 5 from 0x64b372).
* **Primitives** (`IAPrimitivePolygon`, 32 bytes: position, color, texture coordinate in 1/4096
  16-bit, 12 bytes unread): TPrimitive2D in the target's pixels (slot 350 row 1: its size and
  inverse), TPrimitive in the world (camera slot 349); both the draw's texture (slot 790). The
  satellite's 3D views reach its screen through TPrimitive2D (the scene's 768 x 512 copy).
* **Alpha test**: models discard texels under alpha 0.25 (cut-out leaves, flowers, the center's
  rim scenery), primitives their transparent texels.
* **Shadows** (the satellite's views): TShadowCast draws the casters' depth into a 1024 x 3072
  atlas, one cascade a tile, seen from the light (the camera slot 349 holds the light's camera
  then); each tile is first cleared by TSystem pass 1's quad at depth 1, so that pass writes
  depth (always): without it the atlas kept old depths and everything was in shadow.
  TShadowReceive draws the receivers into a screen-size buffer cleared to 0: the shadow amount,
  the world position in the three cascades (slot 591 rows 3-6, 7-10, 11-14: already the atlas's
  texture coordinates) tested against `tShadowMapCombine` (877), 3 x 3 texels. The models read
  that buffer as `tLightMaskMap` (853) and lose 45 % of their light in shadow (declared
  `Texture2D<float4>`: optional, the center has no shadow pass).
* Still without HLSL (a stand-in draws nothing, `hlsl.rs` `NOTHING`): TPrimitive's other
  layouts (IAPrimitiveSprite), the other material techniques.
