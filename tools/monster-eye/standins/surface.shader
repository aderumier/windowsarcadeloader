// Reconstructed stand-in for the game's lost lit surface shaders (HunterGeneral/TMDShader *,
// Hunter Basic/*, Hunter Self-Illumin/*, Hunter Special/Human Shader): the base texture only,
// unlit (their lighting, normal, specular and reflection maps are not reproduced).
Shader "%NAME%" {
Properties {
 _MainTex ("Base (RGB)", 2D) = "white" {}
}
SubShader { 
 LOD 100
 Tags { "RenderType"="Opaque" }
 Pass {
  Tags { "RenderType"="Opaque" }
  Lighting Off
  SetTexture [_MainTex] { combine texture }
 }
}
}
