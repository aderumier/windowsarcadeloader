// path id 4 (its own): Unity's built-in Unlit/Texture, fixed function. UIMovieLogic's movie plane.
Shader "Unlit/Texture" {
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
