// Reconstructed stand-in for the game's lost lit surface shaders (HunterGeneral/TMDShader *,
// Hunter Basic/*, Hunter Self-Illumin/*, Hunter Special/Human Shader): the base texture lit by
// the scene's lights and ambient per vertex, or by its lightmap (Unity's fixed-function
// VertexLit passes: the shader is compiled at load, no program needed). Unlit, the scenery and
// the characters were far brighter than the cabinet's picture. Their normal, specular and
// reflection maps are not reproduced.
Shader "%NAME%" {
Properties {
 _Color ("Main Color", Color) = (1,1,1,1)
 _MainTex ("Base (RGB)", 2D) = "white" {}
}
SubShader { 
 LOD 100
 Tags { "RenderType"="Opaque" }
 Pass {
  Tags { "LightMode"="Vertex" }
  Material { Diffuse [_Color] Ambient [_Color] }
  Lighting On
  SetTexture [_MainTex] { constantColor [_Color] combine texture * primary DOUBLE, texture * constant }
 }
 Pass {
  Tags { "LightMode"="VertexLM" }
  BindChannels { Bind "Vertex", vertex Bind "normal", normal Bind "texcoord1", texcoord0 Bind "texcoord", texcoord1 }
  SetTexture [unity_Lightmap] { matrix [unity_LightmapMatrix] constantColor [_Color] combine texture * constant }
  SetTexture [_MainTex] { combine texture * previous DOUBLE, texture * primary }
 }
 Pass {
  Tags { "LightMode"="VertexLMRGBM" }
  BindChannels { Bind "Vertex", vertex Bind "normal", normal Bind "texcoord1", texcoord0 Bind "texcoord1", texcoord1 Bind "texcoord", texcoord2 }
  SetTexture [unity_Lightmap] { matrix [unity_LightmapMatrix] combine texture * texture alpha DOUBLE }
  SetTexture [unity_Lightmap] { constantColor [_Color] combine previous * constant }
  SetTexture [_MainTex] { combine texture * previous QUAD, texture * primary }
 }
}
}
