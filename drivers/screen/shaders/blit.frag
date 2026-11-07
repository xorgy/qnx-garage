// Copyright 2026 Aaron Muir Hamilton
// SPDX-License-Identifier: ISC
//
// Screen's blits and fills (blit.c), in each of its transparency modes:
// what's drawn, then how (blending is the pipeline's: premultiplied source
// over, where BLEND is set).
#version 450

const uint FILL = 1u;        // the color, not the source
const uint OPAQUE = 2u;      // the source's alpha is 1 (SCREEN_TRANSPARENCY_NONE)
const uint PREMULT = 4u;     // the source is premultiplied
const uint BLEND = 8u;       // blended over: premultiply, with the global alpha
const uint TEST = 16u;       // drawn where the source's alpha is >= 1/2
const uint TEST_REVERSED = 32u; // ... where it is < 1/2
const uint COLOR_KEY = 64u;  // not drawn where the source is 0xff00ff

layout(push_constant) uniform Blit {
   vec4 dst;
   vec2 uv[4];
   vec4 color;
   float alpha;
   uint flags;
} p;

layout(set = 0, binding = 0) uniform sampler2D source;

layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 result;

void
main()
{
   vec4 c = (p.flags & FILL) != 0u ? p.color : texture(source, uv);
   if ((p.flags & COLOR_KEY) != 0u &&
       all(lessThan(abs(c.rgb - vec3(1.0, 0.0, 1.0)), vec3(0.5 / 255.0))))
      discard;
   if ((p.flags & TEST) != 0u && c.a < 0.5)
      discard;
   if ((p.flags & TEST_REVERSED) != 0u && c.a >= 0.5)
      discard;
   if ((p.flags & OPAQUE) != 0u)
      c.a = 1.0;
   if ((p.flags & BLEND) != 0u) {
      if ((p.flags & PREMULT) == 0u)
         c.rgb *= c.a;
      c *= p.alpha;
   }
   result = c;
}
