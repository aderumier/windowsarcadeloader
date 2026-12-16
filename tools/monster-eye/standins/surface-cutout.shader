// Reconstructed stand-in for the game's lost alpha-tested surface shaders (TMDShader * AC,
// Transparent/Cutout/Hair, Hunter Special/Tree Bumped Shader): the base texture, unlit, cut
// where its alpha is under _Cutoff.
Shader "%NAME%" {
Properties {
 _MainTex ("Base (RGB) Alpha (A)", 2D) = "white" {}
 _Cutoff ("Alpha cutoff", Range(0,1)) = 0.5
}
SubShader { 
 LOD 100
 Tags { "QUEUE"="AlphaTest" "IGNOREPROJECTOR"="true" "RenderType"="TransparentCutout" }
 Pass {
  Tags { "QUEUE"="AlphaTest" "IGNOREPROJECTOR"="true" "RenderType"="TransparentCutout" }
  Lighting Off
  Cull Off
  AlphaTest Greater [_Cutoff]
  SetTexture [_MainTex] { combine texture }
 }
}
}
