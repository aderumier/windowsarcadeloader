// path id 5: AVPro Windows Media's converter for BGRA32 frames: Direct3D 9 textures hold BGRA, so a plain copy (reconstructed: the original is lost).
Shader "Hidden/AVProWindowsMedia/CompositeBGRA_2_RGBA" {
Properties {
 _MainTex ("Base (RGB)", 2D) = "white" {}
}
SubShader { 
 Pass {
  ZTest Always
  ZWrite Off
  Cull Off
  Fog { Mode Off }
  SetTexture [_MainTex] { combine texture }
 }
}
}
