// path id 7: AVPro Windows Media's converter for Hap RGB(A) frames: a plain copy (reconstructed: the original is lost).
Shader "Hidden/AVProWindowsMedia/CompositeCopy" {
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
