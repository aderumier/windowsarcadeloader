//! The objects of Mario Party Fushigi no Challenge World's shader package: slot (index) and name
//! of every object the game's code or its materials (`.mrl`) refer to by handle
//! (`crc20(name) << 12 | index`). Names come from the handles: the names of the engine's shader
//! library whose crc matched (strings of the game's executables). Other slots get placeholders.

use crate::mtshader::mfx::{Elem, Fmt, Kind, Object, Pass, crc20, forge_name};

/// Slots of the original package (the last named technique is 2755).
pub const SLOTS: usize = 3100;

/// Slot and name of the objects the game refers to.
const NAMES: &[(u16, &str)] = &[
    (1, "IASystemCopy"),
    (2, "IASystemClear"),
    (6, "IAFilter"),
    (7, "IAFilter0"),
    (9, "IAFilter2"),
    (10, "IASwing"),
    (12, "IASwingHighPrecision"),
    (18, "IATetraDeform2"),
    // the models' vertex formats (the handles of their meshes, `.mod` +0x14)
    (19, "IASkinBridge1wt"),
    (20, "IASkinBridge2wt"),
    (21, "IASkinBridge4wt"),
    (22, "IASkinBridge8wt"),
    (24, "IASkinTB1wt"),
    (26, "IASkinTBC1wt"),
    (28, "IASkinTB2wt"),
    (30, "IASkinTBC2wt"),
    (32, "IASkinTB4wt"),
    (36, "IASkinTB8wt"),
    (54, "IANonSkinB"),
    (55, "IANonSkinBC"),
    (61, "IASkinOTB_4WT_4M"),
    (64, "IADualParaboloid"),
    (67, "IAPrimitiveCloud"),
    (68, "IAPrimitiveSprite"),
    (69, "IAPrimitiveNT"),
    (71, "IAPrimitivePolygon"),
    (73, "IAGSDOFFilter"),
    (75, "IAWater"),
    (76, "IAWaterRipple"),
    (77, "IAGUI"),
    (78, "IATextureBlend"),
    (80, "IAGPULineParticle"),
    (81, "IAGPUPolylineParticle"),
    (82, "IALightShaftInput"),
    (83, "IAGrass"),
    (84, "IAGrassHicomp"),
    (85, "IAGrassHicomp2"),
    (91, "IAMirage"),
    (93, "IASoftBodyQuad"),
    (94, "TYPE_TOUTCH_5"),
    (101, "IASky"),
    (102, "IAAstralBody"),
    (103, "IASkyStar"),
    (106, "IAVertexIndexF16"),
    (108, "IATriangleF16"),
    (127, "FShadowReceiveAttn1"),
    (361, "SSLinear"),
    (368, "SSLinearMipPoint"),
    (372, "BSSolid"),
    // the 2D blend modes (table 0xbd5d08: primitives, GUI), names found by their crc
    (371, "BSDefault"),
    (374, "BSBlendAlpha"),
    (377, "BSBlendInvAlpha"),
    (378, "BSAdd"),
    (379, "BSMul"),
    (380, "BSAddAlpha"),
    (381, "BSAddInvAlpha"),
    (382, "BSBlendFactor"),
    (383, "BSBlendFactorAlpha"),
    (384, "BSMax"),
    (390, "BSRGBWrite"),
    (395, "BSAddColor"),
    (396, "BSBlendColor"),
    (397, "BSRevSubAlpha"),
    (398, "BSRevSubInvAlpha"),
    (399, "BSRevSubBlendAlpha"),
    (400, "BSRevSubColor"),
    (401, "BSRevSubBlendColor"),
    (402, "BSRevSub"),
    (422, "DSDefault"),
    (423, "DSZTestWrite"),
    (425, "DSZTest"),
    (426, "DSZWrite"),
    (432, "RSMesh"),
    (446, "RSMeshCN"),
    (459, "BSMRTWrite0010"),
    (460, "BSMRTWrite0011"),
    (462, "BSMRTWrite0101"),
    (463, "BSMRTWrite0110"),
    (464, "BSMRTWrite0111"),
    (465, "BSMRTWrite1000"),
    (466, "BSMRTWrite1001"),
    (467, "BSMRTWrite1010"),
    (469, "BSMRTWrite1100"),
    (470, "BSMRTWrite1101"),
    (471, "BSMRTWrite1110"),
    (475, "BSBlendAddAlpha"),
    (476, "BSBlendBlendAlpha"),
    (477, "BSBlendAddColor"),
    (479, "BSBlendAdd"),
    (480, "BSBlendRevSubAlpha"),
    (481, "BSBlendRevSubBlendAlpha"),
    (482, "BSBlendRevSubColor"),
    (483, "BSBlendRevSubBlendColor"),
    (484, "BSBlendRevSub"),
    (485, "BSBlendMinAlpha"),
    (486, "BSBlendMaxAlpha"),
    (487, "BSBlendNoBlend"),
    (489, "BSBlendBlendAlphaRGB"),
    (490, "BSBlendAddColorRGB"),
    (492, "BSBlendAddRGB"),
    (493, "BSBlendRevSubAlphaRGB"),
    (494, "BSBlendRevSubBlendAlphaRGB"),
    (496, "BSBlendRevSubBlendColorRGB"),
    (497, "BSBlendRevSubRGB"),
    (498, "BSBlendMinAlphaRGB"),
    (499, "BSBlendMaxAlphaRGB"),
    (500, "BSBlendAddDestColor"),
    (501, "BSBlendBlendAddDestColor"),
    (502, "BSBlendBlendAddDestAlpha"),
    (503, "BSBlendAddDestColorRGB"),
    (504, "BSBlendBlendAddDestColorRGB"),
    (505, "BSBlendBlendAddDestAlphaRGB"),
    (526, "SSAlbedoMap"),
    (529, "SSNormalMap"),
    (538, "SSEnvMap"),
    (545, "SSSpecularMap"),
    (567, "CBVertexDisplacementWave"),
    (620, "BSAmbientMaskGroup0"),
    (621, "BSAmbientMaskGroup1"),
    (623, "BSAmbientMaskGroup3"),
    (629, "CBMaterialSSS"),
    (793, "tVolumeMap"),
    (794, "tTestMap"),
    (795, "tBlendMap"),
    (796, "tReductionBlendMap"),
    (799, "tVertexPositionMap"),
    (801, "tVertexNormalMap"),
    (802, "tVertexTangentMap"),
    (811, "tFilterTempMap1"),
    (813, "tFogTable"),
    (815, "tFogVolumeMap"),
    (818, "tFogFrontDepthSmall"),
    (819, "tFogBackDepthSmall"),
    (820, "tMatrixMap"),
    (821, "tMatrixPFMap"),
    (838, "tLightAccumulationTexture0"),
    (840, "tSpheremapLutTexture"),
    (841, "tDSFBuffer"),
    (843, "tAlbedoMap"),
    (844, "tAlbedoBlendMap"),
    (845, "tOcclusionMap"),
    (846, "tNormalMap"),
    (853, "tLightMaskMap"),
    (860, "tSphereMap"),
    (861, "tGlobalEnvMap"),
    (863, "tSpecularMap"),
    (867, "tDistortionMap"),
    (870, "tWcVtfPos"),
    (872, "tWcVtfPrevPos"),
    (874, "tShaderAttributes"),
    (877, "tShadowMapCombine"),
    (882, "tVirtualCubeShadowFaceSelection"),
    (883, "tVirtualCubeShadowFaceOffset"),
    (884, "tVirtualCubeShadowIndirection"),
    (886, "tBackParaboloidMap"),
    (887, "tGBuffer"),
    (888, "tComparisonTexture"),
    (891, "tReflectiveShadowMap1"),
    (892, "tIndirectLighting"),
    (894, "tSSSDiffuseMap1"),
    (895, "tSSSDiffuseMap2"),
    (896, "tSSSDiffuseMap3"),
    (897, "TOUCH_L_PRI"),
    (898, "tSSSDiffuseMap5"),
    (900, "tDepthBiasMap"),
    (901, "tDispersionMap"),
    (903, "tPrimNormalMap"),
    (904, "tPrimMaskMap"),
    (905, "tPrimSceneMap"),
    (907, "tTVNoiseMap"),
    (908, "tTVNoiseMaskMap"),
    (909, "tColorCorrectTableMap"),
    (912, "tSSAONarrowMap"),
    (913, "tSSAOWideMap"),
    (915, "tSSAOReductionNormalMap"),
    (916, "tSSAOBackFaceDepthMap"),
    (917, "tTangentMap"),
    (918, "tWaterRefraction"),
    (919, "tWaterReflection"),
    (920, "tWaterEnvironment"),
    (921, "tWaterDetail"),
    (924, "tWaterBubble"),
    (925, "tWaterBubble2"),
    (926, "tWaterBubbleMask"),
    (927, "tWaterShadow"),
    (928, "tWaterRipple"),
    (929, "tWaterDepthMap"),
    (930, "tWaterSurfaceMap"),
    (932, "tGUIBaseMap"),
    (933, "tGUIBlendMap"),
    (935, "tYUVDecoderY"),
    (936, "tYUVDecoderU"),
    (937, "tYUVDecoderV"),
    (942, "tGrassAlbedoMap"),
    (947, "tMirageRefractionMap"),
    (950, "tSoftBodySrcTex1"),
    (951, "tSoftBodySrcTex2"),
    (952, "tSoftBodySrcTex3"),
    (953, "tSoftBodySrcTex4"),
    (958, "tSoftBodyTexTriangle"),
    (959, "tSoftBodyTexBox"),
    (960, "tSoftBodyTexEllipsoid"),
    (962, "tSoftBodyTexTerrain"),
    (963, "tSoftBodyTexDepthNorm1"),
    (964, "tSoftBodyTexDepthNorm2"),
    (971, "tBuilderBaseMap"),
    (972, "tRayleighDepthMap"),
    (975, "tMieScatterMap"),
    (977, "tStarrySkyMap"),
    (999, "FPCLDIBJ"),
    (1004, "FSystemMakeMipLevel"),
    (1139, "FLocalWindLoopDirection"),
    (1140, "FLocalWindLoopPoint"),
    (1141, "FLocalWindLoopLine"),
    (1142, "FLocalWindLoopSlot0"),
    (1143, "FLocalWindLoopSlot1"),
    (1202, "FBlendFog"),
    (1206, "FHeightFogVTF"),
    (1207, "FHeightFogWorldY"),
    (1208, "FHeightFogDistance"),
    (1209, "FHeightFogVolume"),
    (1210, "FHeightFogModelSimple"),
    (1212, "FHeightFogModel"),
    (1214, "FDistanceFog"),
    (1215, "FDistanceFogLinear"),
    (1216, "FDistanceFogExp"),
    (1217, "FDistanceFogExp2"),
    (1218, "FDistanceFogReverseExp"),
    (1219, "FDistanceFogReverseExp2"),
    (1223, "FFogDistance"),
    (1225, "FFogDistanceColorTable"),
    (1226, "FFogDistanceColorTableEst"),
    (1227, "FFogDistanceTable"),
    (1229, "FFogVTF"),
    (1232, "FFogVTFDistanceEst"),
    (1233, "FFogVTFDistanceColorTable"),
    (1234, "FFogVTFDistanceColorTableEst"),
    (1235, "FFogVTFDistanceTable"),
    (1236, "FFogVTFDistanceTableEst"),
    (1304, "FPointLight"),
    (1305, "FPointLightB"),
    (1306, "FPointLightD"),
    (1307, "FPointLightS"),
    (1308, "FPointLightR"),
    (1309, "FPointLightBR"),
    (1312, "FSpotLight"),
    (1316, "FSpotLightR"),
    (1317, "FSpotLightBR"),
    (1318, "FSpotLightDR"),
    (1319, "FSpotLightSR"),
    (1321, "FCuboidLight"),
    (1322, "FCuboidLightB"),
    (1323, "FCuboidLightD"),
    (1324, "FCuboidLightS"),
    (1325, "FBRDF"),
    (1327, "FLighting"),
    (1333, "FLightingDeferredLighting"),
    (1334, "FLightingDeferredLightingApproximateSpecular"),
    (1336, "FTransparency"),
    (1345, "FUVAlbedoMap"),
    (1346, "FUVAlbedoBlendMap"),
    (1347, "FAlbedo"),
    (1357, "FOcclusion"),
    (1361, "FUVNormalMap"),
    (1365, "FBump"),
    (1375, "FLightMask"),
    (1383, "FAmbient"),
    (1388, "FDiffuse"),
    (1398, "FDiffuseVertexColorOcclusion"),
    (1400, "FUVPrimary"),
    (1417, "FFresnel"),
    (1421, "FReflect"),
    (1425, "FUVSpecularMap"),
    (1427, "FChannelSpecularMap"),
    (1434, "FShininess"),
    (1438, "FEmission"),
    (1441, "FUVTransformOffset"),
    (1444, "FUVTransformPrimary"),
    (1445, "FUVTransformSecondary"),
    (1446, "FUVTransformUnique"),
    (1447, "FUVTransformExtend"),
    (1448, "FDistortion"),
    (1476, "FSwingAdjustPosition"),
    (1477, "FSwingAdjustPositionDisable"),
    (1485, "FSwingOriginDefault"),
    (1556, "FVertexDisplacement"),
    (1566, "FVertexDisplacementWave"),
    (1567, "FVertexDisplacementWaveRandom"),
    (1569, "FVertexDisplacementDirExplosion"),
    (1666, "FShadowReceiveAttn"),
    (1667, "FShadowReceiveAttnFade"),
    (1668, "FShadowReceiveAttnViewDistance"),
    (1669, "FShadowReceiveAttnDistance"),
    (1670, "FShadowReceiveAttnDistanceFade"),
    (1671, "FShadowReceiveAttnSpot"),
    (1672, "FShadowReceiveAttnSpotFade"),
    (1674, "FShadowIsOutOfRangeEnable"),
    (1679, "FShadowFilter"),
    (1681, "FShadowFilterPCF2x2"),
    (1682, "FShadowFilterPCF2x2Comp"),
    (1684, "FShadowFilterPCF3x3"),
    (1688, "FShadowFilterPCF4x4Comp"),
    (1691, "FShadowFilterVLSM"),
    (1695, "FShadowFilterPoint"),
    (1696, "FShadowFilterPointPCF2x2"),
    (1697, "FShadowFilterPointPCF3x3"),
    (1699, "FShadowFilterPointVSM"),
    (1700, "FShadowLightFace"),
    (1701, "FShadowLightFacePoint"),
    (1703, "FShadowReceive"),
    (1704, "FShadowReceiveRT"),
    (1706, "FShadowReceiveCascadeSSMRT"),
    (1707, "SSCCDVC"),
    (1709, "FShadowReceiveSmoothCascadeSSM"),
    (1711, "FShadowReceiveSmoothCascadeSSMLite"),
    (1712, "FShadowReceiveSmoothCascadeSSMRTLite"),
    (1714, "TD321"),
    (1715, "FShadowReceiveCascadeLSM"),
    (1716, "FShadowReceiveCascadeLSMRT"),
    (1717, "FShadowReceiveSmoothCascadeLSM"),
    (1719, "FShadowReceiveCascadeVSSM"),
    (1721, "FShadowReceiveCascadeVLSM"),
    (1723, "FShadowReceiveSpotVSM"),
    (1724, "FShadowReceiveSpotVSMRT"),
    (1725, "FShadowReceivePoint"),
    (1764, "FReconstructWorldPosition"),
    (1780, "TVWWMK"),
    (1842, "FShadowDepthBias"),
    (1843, "FShadowBiasDisable"),
    (1846, "FShadowCastDepth"),
    (1847, "FShadowCastDistance"),
    (1860, "FShadowReceiveFaceAttn0"),
    (1883, "FShadowMultiReceiveCascadeSSMRT"),
    (1884, "FShadowMultiReceiveSmoothCascadeSSMRT"),
    (1886, "FShadowMultiReceiveCascadeLSMRT"),
    (1887, "FShadowMultiReceiveSmoothCascadeLSMRT"),
    (1888, "FShadowMultiReceiveSpotVSMRT"),
    (1889, "FShadowMultiReceivePoint"),
    (1918, "TUUUK"),
    (1995, "FRadialBlurAlpha"),
    (2006, "FFilterColorCorrectVolumeInterpolateHQ"),
    (2007, "FFilterColorCorrectVolumeInterpolate"),
    (2043, "FImageBlend"),
    (2108, "FBokehBleeding"),
    (2109, "FBokehAntiBleeding"),
    (2115, "FBokehMaskValue"),
    (2117, "FBokehAntiBleedingMaskValue"),
    (2120, "FBokehDefaultFarZ"),
    (2130, "FFilterGodRaysAlpha"),
    (2132, "FFilterGodRaysScale"),
    (2150, "FBlurDistanceMask"),
    (2151, "FBlurDistanceMaskEnable"),
    (2153, "FBlurAlphaMaskEnable"),
    (2156, "FCAFishEye"),
    (2157, "FCANormalMap"),
    (2254, "FWaterWPosProt"),
    (2256, "FWaterUnitProt"),
    (2262, "FWaterDetailWorldCoodinate"),
    (2263, "FWaterDetailTextureCoodinate"),
    (2321, "FGUICalcUV"),
    (2322, "FGUICalcUVWrap"),
    (2323, "FGUICalcUVClamp"),
    (2345, "FDegamma"),
    (2389, "FD443"),
    (2402, "FMarkLoopLine"),
    (2403, "FMarkDisable"),
    (2423, "FGrassXZRotate"),
    (2424, "FGrassXZRotateEnable"),
    (2637, "FRAME_THICK"),
    (2653, "FTriangleVertexSelector"),
    (2654, "FTriangleVertex1"),
    (2694, "TSystem"),
    (2696, "TAntialiasing"),
    (2699, "TFilter"),
    (2701, "TMaterialDummy"),
    (2706, "TMaterialVelocity"),
    (2708, "TMaterialOutline"),
    (2709, "TShadowReceive"),
    (2710, "TDualParaboloid"),
    (2711, "TDeferredLighting"),
    (2712, "TReflectiveShadowMap"),
    (2713, "TMaterialStd"),
    (2715, "TMaterialSSS"),
    (2716, "TMaterialStdEst"),
    (2717, "TModelFog"),
    (2719, "TMaterialStdPN"),
    (2721, "TMaterialStdDM"),
    (2723, "TShadowCast"),
    (2724, "TRadialBlurFilter"),
    (2725, "TTVNoiseFilter"),
    (2726, "TVarianceFilter"),
    (2727, "TBloomFilter"),
    (2728, "TImagePlaneFilter"),
    (2729, "TLogAverage"),
    (2730, "TCubeMapFilter"),
    (2731, "TGSDOFFilter"),
    (2732, "TSSAO"),
    (2733, "TTangentFilter"),
    (2734, "TPrimitive"),
    (2735, "TPrimitive2D"),
    (2736, "TWater"),
    (2737, "TGUI"),
    (2738, "TTextureBlend"),
    (2739, "TGPUParticle"),
    (2740, "TLightShaft"),
    (2741, "TGrass"),
    (2743, "TGrassDummy"),
    (2744, "TGrassShadowDummy"),
    (2745, "TMirage"),
    (2747, "TSoftBody"),
    (2749, "TBuilder"),
    (2751, "TAmbientShadow"),
    (2752, "TOcclusionQuery"),
    (2753, "TReCalcNormal"),
    (2754, "TMirror"),
    (2755, "TInfParticle"),
    // names unknown, forged with the id (crc20) the materials give them: a material whose
    // handle has no object is refused (0x8ffad0) and its whole archive with it. A cbuffer, a
    // sampler, a texture and the material functions
    (508, "CBWalMaterial37a74"),
    (527, "SSWal12f572"),
    (859, "tWal761aa"),
    (1337, "FWala734c"),
    (1348, "FWal7aa3a"),
    (1349, "FWal3a7fd9"),
    (1366, "FWald7ba6"),
    (1384, "FWal9467a"),
    (1401, "FWal1e2e6"),
    (1418, "FWald52bf"),
    (1422, "FWal33ae8"),
    (1423, "FWal2ec96a"),
    (1424, "FWal620a4"),
    (1428, "FWal292c8"),
    (1429, "FWal1a0cc0"),
    (1431, "FWal39551"),
    (1442, "FWalf8b71"),
];

/// Objects the materials refer to whose name is unknown: slot, id (crc20), name prefix.
const UNNAMED: &[(u16, u32, &str)] = &[
    (348, 0x7b2c2, "CBMaterial_"),
    // the texture most draws set (copies, primitives, GUI): its handle's id (0x6b6a.. writers)
    (790, 0xaf340, "tWal_"),
    // a stage's vertex format (Kinkyu's toujyou_kaimen, result_kaimen): no name known
    (46, 0x926fd, "IAWalStage_"),
];

/// Objects the game's code reaches by slot only (no handle, name unknown): slot, name given here.
const BY_SLOT: &[(u16, &str)] = &[
    // the debug sphere mesh (sShader2 + 0x18c, 0x719cf0)
    (42, "IAWalSlot42"),
    // the GUI's constant buffers (0x894c60): the screen transform (2 / width, -2 / height, -1, 1)
    // and the sprite's world matrix (0x600710); their handles carry no id
    (705, "CBWalGUIScreen"),
    (706, "CBWalGUIWorld"),
    // the instanced draws' block: the object pointer table's + 0x82c, read at 0x633b84 for its
    // size (+ 0x18) and default values (+ 0x24): a cbuffer's layout. Eight 0xc0-byte blocks of
    // instance matrices (field descriptors at 0xaf5c64). Without it the draw has no block
    // (0x633d09 copied into address 0)
    (523, "CBWalInstance"),
    // its second block (+ 0x830, the same layout: field descriptors at 0xaf5c84), copied when
    // the draw keeps its previous matrices (0x633bee)
    (524, "CBWalInstancePrev"),
    // the depth copies' source (TSystem pass 5): its handle's id is crc("tDepthMap")
    (792, "tDepthMap"),
];

/// The engine's own cbuffers, reached by slot (`mov reg,[objects + slot * 4]`, then a block of
/// the object's size, `+ 0x18`, allocated in the draw's buffer and filled with fixed records):
/// a zero-sized placeholder let those records overrun the draw's buffer. Names unknown: each a
/// cbuffer `CBWalSlot<slot>` of [`ENGINE_CBUFFER_DWORDS`].
const ENGINE_CBUFFERS: &[u16] = &[
    349, 350, 351, 352, 353, 354, 356, 357, 358, 451, 452, 453, 454, 455, 456, 507,
    510, 512, 513, 514, 516, 520, 521, 522, 533, 552, 554, 555, 556, 557, 560, 561,
    562, 570, 574, 575, 579, 580, 583, 584, 585, 586, 587, 588, 589, 590, 591, 609,
    618, 619, 627, 630, 638, 640, 641, 642, 643, 644, 645, 646, 647, 648, 649, 650,
    651, 652, 653, 654, 655, 667, 669, 670, 671, 673, 674, 676, 677, 678, 679, 680,
    681, 682, 683, 685, 686, 687, 688, 691, 693, 694, 695, 696, 697, 698, 699, 700,
    701, 702, 703, 704, 707, 708, 709, 710, 711, 712, 734, 735, 736, 737, 738, 739,
    740, 742, 743, 744, 745, 746, 747, 748, 749, 759, 760, 761, 762, 766, 767, 768,
    769, 770, 771, 773, 774, 775, 779, 780, 781, 782, 785, 786, 787,
];

/// Size given to the engine's cbuffers whose record size is unknown (1 KB).
const ENGINE_CBUFFER_DWORDS: u32 = 256;

/// Vertex formats of the input layouts the payload's shaders draw: element name (the HLSL
/// semantic), format, count, offset; stride. From the game's vertex writers.
fn layout(name: &str) -> Option<Kind> {
    let e = |name, fmt, count, offset| Elem { name, sindex: 0, fmt, count, start: 0, offset, instance: false };
    let e1 = |name, fmt, count, offset| Elem { name, sindex: 1, fmt, count, start: 0, offset, instance: false };
    let (stride, elems) = match name {
        // clear (0x6b8790): clip space position, color
        "IASystemClear" => (28, vec![e("Position", Fmt::F32, 3, 0), e("Color", Fmt::F32, 4, 12)]),
        // copies (0x62ebd0): clip space position, texture coordinate
        "IASystemCopy" => (16, vec![e("Position", Fmt::F32, 2, 0), e("TexCoord", Fmt::F32, 2, 8)]),
        // GUI (0x894f..): pixel position, color, texture coordinate
        "IAGUI" => (24, vec![e("Position", Fmt::F32, 3, 0), e("Color", Fmt::U8N, 4, 12), e("TexCoord", Fmt::F32, 2, 16)]),
        // the models' meshes (`.mod` version 0xd2), read from their vertices: skinned positions
        // 16-bit (w: the joint of a one-joint vertex, else the first joint's weight), normals 10:10:10 (the Bridge outlines, the static meshes) or signed bytes,
        // texture coordinates half floats
        "IASkinBridge1wt" => (12, vec![e("Position", Fmt::S16N, 4, 0), e("Normal", Fmt::Ucmp3N, 3, 8)]),
        "IASkinBridge2wt" => (16, vec![e("Position", Fmt::S16N, 4, 0), e("Normal", Fmt::Ucmp3N, 3, 8), e("Joint", Fmt::U8, 4, 12)]),
        "IASkinBridge4wt" => (20, vec![e("Position", Fmt::S16N, 4, 0), e("Joint", Fmt::U8, 4, 8), e("Weight", Fmt::U8N, 4, 12), e("Normal", Fmt::Ucmp3N, 3, 16)]),
        "IASkinBridge8wt" => (28, vec![
            e("Position", Fmt::S16N, 4, 0), e("Joint", Fmt::U8, 4, 8), e1("Joint", Fmt::U8, 4, 12), e("Weight", Fmt::U8N, 4, 16), e1("Weight", Fmt::U8N, 4, 20),
            e("Normal", Fmt::Ucmp3N, 3, 24),
        ]),
        "IASkinTB1wt" => (20, vec![e("Position", Fmt::S16N, 4, 0), e("Normal", Fmt::S8N, 4, 8), e("Tangent", Fmt::S8N, 4, 12), e("TexCoord", Fmt::F16, 2, 16)]),
        "IASkinTBC1wt" => (24, vec![
            e("Position", Fmt::S16N, 4, 0), e("Normal", Fmt::S8N, 4, 8), e("Tangent", Fmt::S8N, 4, 12), e("TexCoord", Fmt::F16, 2, 16),
            e("Color", Fmt::U8N, 4, 20),
        ]),
        "IASkinTB2wt" => (24, vec![e("Position", Fmt::S16N, 4, 0), e("Normal", Fmt::S8N, 4, 8), e("Tangent", Fmt::S8N, 4, 12), e("TexCoord", Fmt::F16, 2, 16), e("Joint", Fmt::F16, 2, 20)]),
        "IASkinTBC2wt" => (28, vec![
            e("Position", Fmt::S16N, 4, 0), e("Normal", Fmt::S8N, 4, 8), e("Tangent", Fmt::S8N, 4, 12), e("TexCoord", Fmt::F16, 2, 16), e("Joint", Fmt::F16, 2, 20),
            e("Color", Fmt::U8N, 4, 24),
        ]),
        "IASkinTB4wt" => (28, vec![
            e("Position", Fmt::S16N, 4, 0), e("Normal", Fmt::S8N, 4, 8), e("Tangent", Fmt::S8N, 4, 12), e("Joint", Fmt::U8, 4, 16), e("TexCoord", Fmt::F16, 2, 20),
            e("Weight", Fmt::F16, 2, 24),
        ]),
        "IASkinTB8wt" => (36, vec![
            e("Position", Fmt::S16N, 4, 0), e("Normal", Fmt::S8N, 4, 8), e("Weight", Fmt::U8N, 4, 12), e("Joint", Fmt::U8, 4, 16), e1("Joint", Fmt::U8, 4, 20),
            e("TexCoord", Fmt::F16, 2, 24), e1("Weight", Fmt::U8N, 4, 28), e("Tangent", Fmt::S8N, 4, 32),
        ]),
        "IANonSkinB" => (20, vec![e("Position", Fmt::F32, 3, 0), e("Normal", Fmt::Ucmp3N, 3, 12), e("TexCoord", Fmt::F16, 2, 16)]),
        "IANonSkinBC" => (24, vec![e("Position", Fmt::F32, 3, 0), e("Normal", Fmt::Ucmp3N, 3, 12), e("TexCoord", Fmt::F16, 2, 16), e("Color", Fmt::U8N, 4, 20)]),
        // the primitives (TPrimitive, TPrimitive2D), read from their vertices: position, color,
        // texture coordinate in 1/4096 (16-bit), then 12 bytes the shaders don't read
        "IAPrimitivePolygon" => (32, vec![e("Position", Fmt::F32, 3, 0), e("Color", Fmt::U8N, 4, 12), e("TexCoord", Fmt::S16N, 2, 16)]),
        n if n.starts_with("IAWalStage_") => (32, vec![
            e("Position", Fmt::F32, 3, 0), e("Normal", Fmt::S8N, 4, 12), e("Tangent", Fmt::S8N, 4, 16), e("TexCoord", Fmt::F16, 2, 20), e1("TexCoord", Fmt::F16, 2, 24),
            e("Color", Fmt::U8N, 4, 28),
        ]),
        _ => return None,
    };
    Some(Kind::InputLayout { stride, elems })
}

/// Linear filter (`nDraw::SAMPLER_DESC` filter index 7: D3D11 MIN_MAG_MIP_LINEAR), wrap.
const SAMPLER_LINEAR: u32 = 7;

fn blend(name: &str) -> Kind {
    // nDraw::BLEND_DESC (BlendState::BlendState 0xa52960): bits0 alpha to coverage 1, enables
    // << 1 (8), source factor << 9 (8), destination << 17 (8), op << 25; bits1 alpha source
    // factor, destination << 8, op << 16. Factors index D3D11_BLEND from ZERO (0 zero, 1 one,
    // 2 src color, 3 inv src color, 4 src alpha, 5 inv src alpha, 6 dest alpha, 7 inv dest alpha,
    // 8 dest color, 9 inv dest color), ops D3D11_BLEND_OP from ADD (0 add, 1 subtract, 2 reverse
    // subtract, 3 min, 4 max).
    // BSMRTWrite<RT0..RT3>: no blending, the render targets whose digit is 1 written
    if let Some(bits) = name.strip_prefix("BSMRTWrite") {
        let mut masks = [0u8; 8];
        for (i, c) in bits.bytes().enumerate().take(8) {
            masks[i] = if c == b'1' { 0x0F } else { 0 };
        }
        return Kind::Blend { bits0: 0, bits1: 0, masks };
    }
    if name.contains("NoBlend") || name == "BSSolid" || name == "BSDefault" {
        return Kind::Blend { bits0: 0, bits1: 0, masks: [0x0F; 8] };
    }
    if name == "BSRGBWrite" {
        return Kind::Blend { bits0: 0, bits1: 0, masks: [0x07; 8] };
    }
    let (src, dest, op) = match name {
        // the 2D modes outside the BSBlend<op> family
        "BSBlendInvAlpha" => (5, 4, 0),
        "BSMul" => (8, 0, 0),
        "BSAddInvAlpha" => (5, 1, 0),
        "BSBlendFactor" => (11, 12, 0),
        "BSBlendFactorAlpha" => (4, 12, 0),
        "BSBlendColor" => (2, 3, 0),
        "BSRevSubInvAlpha" => (5, 1, 2),
        _ => blend_factors(name),
    };
    // "RGB" states leave the target's alpha
    let mask = if name.ends_with("RGB") { 0x07 } else { 0x0F };
    Kind::Blend { bits0: 0xFF << 1 | src << 9 | dest << 17 | op << 25, bits1: 1 | 5 << 8, masks: [mask; 8] }
}

/// Source factor, destination factor and op of a blend state named by the MT Framework
/// convention `BSBlend<op>[Blend]<source>[RGB]`: op Add, RevSub, Min, Max (none: blending);
/// source Alpha (times its alpha), Color (as is), DestColor / DestAlpha (times the target);
/// a second "Blend" also fades the target by the source's alpha.
fn blend_factors(name: &str) -> (u32, u32, u32) {
    const ONE: u32 = 1;
    const SRC_ALPHA: u32 = 4;
    const INV_SRC_ALPHA: u32 = 5;
    const DEST_ALPHA: u32 = 6;
    const DEST_COLOR: u32 = 8;
    let n = name.strip_prefix("BS").unwrap_or(name);
    let n = n.strip_prefix("Blend").unwrap_or(n).trim_end_matches("RGB");
    let Some((op, rest)) = [("RevSub", 2), ("Add", 0), ("Min", 3), ("Max", 4)].iter().find_map(|&(p, op)| n.strip_prefix(p).map(|r| (op, r))) else {
        // BlendAlpha, BlendBlendAlpha, others: blending
        return (SRC_ALPHA, INV_SRC_ALPHA, 0);
    };
    if op == 3 || op == 4 {
        return (ONE, ONE, op);
    }
    let (fade, source) = match rest.strip_prefix("Blend") {
        Some(s) => (true, s),
        None => (false, rest),
    };
    let src = match source {
        "Color" | "" => ONE,
        "DestColor" => DEST_COLOR,
        "DestAlpha" => DEST_ALPHA,
        _ => SRC_ALPHA,
    };
    (src, if fade { INV_SRC_ALPHA } else { ONE }, op)
}

fn depth(name: &str) -> Kind {
    // depth enable | write << 1 | func << 2 (index 3: less equal)
    let bits0 = match name {
        "DSDefault" | "DSZTestWrite" | "DSZWrite" => 1 | 1 << 1 | 3 << 2,
        n if n.starts_with("DSZTest") => 1 | 3 << 2,
        _ => 0,
    };
    Kind::DepthStencil { bits0, bits1: 0 }
}

fn rasterizer(name: &str) -> Kind {
    // fill index 1 solid, cull index 0 none / 2 back, depth clip
    let cull = if name.starts_with("RSMesh") && !name.contains("CN") { 2 } else { 0 };
    Kind::Rasterizer { bits: 1 | cull << 3 | 1 << 7 }
}

fn placeholder_layout() -> Kind {
    let e = Elem { name: "Position", sindex: 0, fmt: Fmt::F32, count: 3, start: 0, offset: 0, instance: false };
    Kind::InputLayout { stride: 12, elems: vec![e] }
}

/// The kind of a named object, from its name prefix.
fn kind(name: &str, dummy_pass: &Pass) -> Kind {
    let b = name.as_bytes();
    let upper = |i: usize| b.get(i).is_some_and(|c| c.is_ascii_uppercase());
    match () {
        _ if name.starts_with("IA") => layout(name).unwrap_or_else(placeholder_layout),
        _ if name.starts_with("CBWalInstance") => Kind::CBuffer { dwords: 8 * 0xc0 / 4 },
        // the materials' two cbuffers (slots 348, 508): a material's command copies the
        // cbuffer's size from its data (288 and 128 bytes in every material): a larger one
        // overran the draw's buffer
        _ if name.starts_with("CBMaterial_") => Kind::CBuffer { dwords: 288 / 4 },
        _ if name.starts_with("CBWalMaterial") => Kind::CBuffer { dwords: 128 / 4 },
        _ if name.starts_with("CB") => Kind::CBuffer { dwords: 64 },
        _ if name.starts_with("SS") => Kind::Sampler { bits: SAMPLER_LINEAR },
        _ if name.starts_with("BS") => blend(name),
        _ if name.starts_with("DS") => depth(name),
        _ if name.starts_with("RS") => rasterizer(name),
        _ if b[0] == b't' && upper(1) => Kind::Texture,
        _ if b[0] == b'F' && upper(1) => Kind::Function { objects: Vec::new() },
        _ if b[0] == b'T' && upper(1) => Kind::Technique { passes: vec![dummy_pass.clone(); 128] },
        _ => Kind::Struct,
    }
}

/// Slots of the payload's depth (off) and rasterizer (no culling) states.
const DS_NONE: u32 = 751;
const RS_NONE: u32 = 752;
/// Slot of the payload's "under" blend: source + destination * source alpha.
const BS_UNDER: u32 = 753;
/// TSystem pass 1 (the clear quad, at depth 1): depth always written. The engine clears the
/// shadow atlas's tiles with it: without depth the atlas kept its old depths and every receiver
/// was in shadow.
const DS_CLEAR: u32 = 754;

/// Every slot of the package, then the payload's own functions.
pub fn objects() -> Vec<Object> {
    let mut v: Vec<Object> =
        (0..SLOTS).map(|i| Object { name: format!("_wal{i}"), kind: Kind::Struct }).collect();
    // the payload's functions after the original slots
    let vs = SLOTS;
    v.push(Object { name: "VSWal".into(), kind: Kind::Function { objects: Vec::new() } });
    v.push(Object { name: "PSWal".into(), kind: Kind::Function { objects: Vec::new() } });
    let dummy = Pass {
        vs: crc20("VSWal") << 12 | vs as u32,
        ps: crc20("PSWal") << 12 | (vs + 1) as u32,
        blend: 372,
        rasterizer: 432,
        depth: 423,
        ..Default::default()
    };
    for &(i, name) in NAMES {
        v[i as usize] = Object { name: name.to_string(), kind: kind(name, &dummy) };
    }
    for &(i, name) in BY_SLOT {
        v[i as usize] = Object { name: name.to_string(), kind: kind(name, &dummy) };
    }
    for &i in ENGINE_CBUFFERS {
        v[i as usize] = Object { name: format!("CBWalSlot{i}"), kind: Kind::CBuffer { dwords: ENGINE_CBUFFER_DWORDS } };
    }
    for &(i, id, prefix) in UNNAMED {
        let name = forge_name(prefix, id);
        let kind = kind(&name, &dummy);
        v[i as usize] = Object { name, kind };
    }
    // the payload's states, in slots no code reaches (a pass holds 10-bit state slots)
    v[DS_NONE as usize] = Object { name: "DSWalNone".into(), kind: Kind::DepthStencil { bits0: 0, bits1: 0 } };
    v[RS_NONE as usize] = Object { name: "RSWalNone".into(), kind: Kind::Rasterizer { bits: 1 | 1 << 7 } };
    // depth enable | write << 1 | func << 2 (index 7: always)
    v[DS_CLEAR as usize] = Object { name: "DSWalClear".into(), kind: Kind::DepthStencil { bits0: 1 | 1 << 1 | 7 << 2, bits1: 0 } };
    v[BS_UNDER as usize] = Object { name: "BSWalUnder".into(), kind: Kind::Blend { bits0: 0xFF << 1 | 1 << 9 | 4 << 17, bits1: 1 | 5 << 8, masks: [0x0F; 8] } };
    // 2D techniques: no culling, no depth. The GUI passes name no blend state: a pass's blend
    // replaces the draw's (0x7ded40), and each sprite sets its own from the 2D blend-mode table
    // (0x551470: alpha, additive glows, ...)
    for o in v.iter_mut() {
        let blend = match o.name.as_str() {
            "TSystem" => 372,
            "TGUI" => 0,
            _ => continue,
        };
        let system = o.name == "TSystem";
        if let Kind::Technique { passes } = &mut o.kind {
            for (i, p) in passes.iter_mut().enumerate() {
                // TSystem pass 0 lays a picture over its target by its alpha: the half-size
                // effects (cleared to alpha 1, after pass 5) over the scene's copy, and the
                // final picture over the back buffer (cleared black). Copied as is, the
                // empty effects replaced the scene
                p.blend = if system && i == 0 { BS_UNDER } else { blend };
                p.rasterizer = RS_NONE;
                p.depth = if system && i == 1 { DS_CLEAR } else { DS_NONE };
            }
        }
    }
    // placeholders: names whose id no other object has ("Shader object id conflict")
    let mut used: std::collections::HashSet<u32> =
        v.iter().filter(|o| !o.name.starts_with("_wal")).map(|o| crc20(&o.name)).collect();
    let mut n = 0;
    for o in v.iter_mut().filter(|o| o.name.starts_with("_wal")) {
        loop {
            let name = format!("_wal{n}");
            n += 1;
            if used.insert(crc20(&name)) {
                o.name = name;
                break;
            }
        }
    }
    v
}
