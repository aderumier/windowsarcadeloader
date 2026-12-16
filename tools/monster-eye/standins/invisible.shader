// Reconstructed: the shader of the stand-in for a lost material (its textures and settings are
// lost with it). It draws nothing; without a material Unity draws the renderer in magenta.
Shader "%NAME%" {
SubShader { 
 Tags { "QUEUE"="Transparent" "IGNOREPROJECTOR"="true" "RenderType"="Transparent" }
 Pass {
  ZWrite Off
  ColorMask 0
 }
}
}
