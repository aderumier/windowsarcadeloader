// surface-cutout.shader for the characters, with a fill of their unlit side (Emission): the cabinet
// video's heroes stay softly lit with the sun behind them, where the scenes' ambient (0.2)
// left black silhouettes; their own shaders are lost.
Shader "%NAME%" {
Properties {
 _Color ("Main Color", Color) = (1,1,1,1)
 _MainTex ("Base (RGB) Alpha (A)", 2D) = "white" {}
 _Cutoff ("Alpha cutoff", Range(0,1)) = 0.5
}
SubShader { 
 LOD 100
 Tags { "QUEUE"="AlphaTest" "IGNOREPROJECTOR"="true" "RenderType"="TransparentCutout" }
 Pass {
  Tags { "LightMode"="Vertex" }
  Cull Off
  AlphaTest Greater [_Cutoff]
  Material { Diffuse [_Color] Ambient [_Color] Emission (0.1,0.1,0.1,1) }
  Lighting On
  SetTexture [_MainTex] { constantColor [_Color] combine texture * primary DOUBLE, texture * constant }
 }
 Pass {
  Tags { "LightMode"="VertexLM" }
  Cull Off
  AlphaTest Greater [_Cutoff]
  BindChannels { Bind "Vertex", vertex Bind "normal", normal Bind "texcoord1", texcoord0 Bind "texcoord", texcoord1 }
  SetTexture [unity_Lightmap] { matrix [unity_LightmapMatrix] constantColor [_Color] combine texture * constant }
  SetTexture [_MainTex] { combine texture * previous DOUBLE, texture * primary }
 }
 Pass {
  Tags { "LightMode"="VertexLMRGBM" }
  Cull Off
  AlphaTest Greater [_Cutoff]
  BindChannels { Bind "Vertex", vertex Bind "normal", normal Bind "texcoord1", texcoord0 Bind "texcoord1", texcoord1 Bind "texcoord", texcoord2 }
  SetTexture [unity_Lightmap] { matrix [unity_LightmapMatrix] combine texture * texture alpha DOUBLE }
  SetTexture [unity_Lightmap] { constantColor [_Color] combine previous * constant }
  SetTexture [_MainTex] { combine texture * previous QUAD, texture * primary }
 }
}
}
