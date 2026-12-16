// path id 13: AVPro Windows Media's packed 4:2:2 HDYC (UYVY, U Y0 V Y1) to RGB converter (reconstructed: the original
// is lost). The raw texture is half the video width, one texel per 2 pixels, its bytes in
// Direct3D 9's BGRA order (b g r a = bytes 0 1 2 3); _TextureWidth is the video width.
// Video-range BT.709 YCbCr: Y' = 1.164 (Y - 16/255), R = Y' + 1.79300000 Cr, G = Y' + -0.21300000 Cb + -0.53300000 Cr, B = Y' + 2.11200000 Cb.
Shader "Hidden/AVProWindowsMedia/CompositeHDYC_2_RGBA" {
Properties {
 _MainTex ("Base (RGB)", 2D) = "white" {}
 _TextureWidth ("Texture Width", Float) = 256
}
SubShader { 
 Pass {
  ZTest Always
  ZWrite Off
  Cull Off
  Fog { Mode Off }
Program "vp" {
SubProgram "d3d9 " {
Bind "vertex" Vertex
Bind "texcoord" TexCoord0
Matrix 0 [glstate_matrix_mvp]
"vs_2_0
dcl_position0 v0
dcl_texcoord0 v1
dp4 oPos.w, v0, c3
dp4 oPos.z, v0, c2
dp4 oPos.y, v0, c1
dp4 oPos.x, v0, c0
mov oT0.xy, v1
"
}
}
Program "fp" {
SubProgram "d3d9 " {
Float 0 [_TextureWidth]
SetTexture 0 [_MainTex] 2D 0
"ps_2_0
dcl_2d s0
def c1, 0.50000000, -0.06274510, 1.16400003, 1.00000000
def c2, 1.79300000, -0.21300000, -0.53300000, 2.11200000
dcl t0.xy
texld r0, t0, s0
mul r1.x, t0.x, c0.x
mul r1.x, r1.x, c1.x
frc r1.x, r1.x
add r1.x, r1.x, -c1.x
cmp r2.x, r1.x, r0.w, r0.y
add r2.x, r2.x, c1.y
mul r2.x, r2.x, c1.z
mov r3.x, r0.z
mov r3.y, r0.x
add r3.xy, r3, -c1.x
mad r4.x, r3.y, c2.x, r2.x
mad r4.y, r3.x, c2.y, r2.x
mad r4.y, r3.y, c2.z, r4.y
mad r4.z, r3.x, c2.w, r2.x
mov r4.w, c1.w
mov oC0, r4
"
}
}
 }
}
}
