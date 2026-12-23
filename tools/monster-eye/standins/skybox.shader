// Reconstructed stand-in for the lost RenderFX/Skybox: Unity's six-sided fixed-function skybox.
Shader "%NAME%" {
Properties {
 _Tint ("Tint Color", Color) = (0.5,0.5,0.5,0.5)
 _FrontTex ("Front (+Z)", 2D) = "white" {}
 _BackTex ("Back (-Z)", 2D) = "white" {}
 _LeftTex ("Left (+X)", 2D) = "white" {}
 _RightTex ("Right (-X)", 2D) = "white" {}
 _UpTex ("Up (+Y)", 2D) = "white" {}
 _DownTex ("Down (-Y)", 2D) = "white" {}
}
SubShader { 
 Tags { "QUEUE"="Background" "RenderType"="Background" }
 Cull Off
 ZWrite Off
 Fog { Mode Off }
 Color [_Tint]
 Pass { SetTexture [_FrontTex] { combine texture * primary double, texture * primary } }
 Pass { SetTexture [_BackTex] { combine texture * primary double, texture * primary } }
 Pass { SetTexture [_LeftTex] { combine texture * primary double, texture * primary } }
 Pass { SetTexture [_RightTex] { combine texture * primary double, texture * primary } }
 Pass { SetTexture [_UpTex] { combine texture * primary double, texture * primary } }
 Pass { SetTexture [_DownTex] { combine texture * primary double, texture * primary } }
}
}
