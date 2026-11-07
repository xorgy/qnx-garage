// Copyright 2026 Aaron Muir Hamilton
// SPDX-License-Identifier: ISC
//
// Screen's blits (blit.c): a quad over the destination rectangle, sampling
// the source rectangle as rotated, flipped and mirrored (each corner's
// source coordinates are given).
#version 450

layout(push_constant) uniform Blit {
   vec4 dst;    // the quad, in normalized device coordinates: x0, y0, x1, y1
   vec2 uv[4];  // source coordinates (normalized) of its corners:
                // top left, top right, bottom left, bottom right
   vec4 color;  // fills: the color (not premultiplied)
   float alpha; // the global alpha
   uint flags;  // see blit.frag
} p;

layout(location = 0) out vec2 uv;

void
main()
{
   const vec2 corner = vec2(gl_VertexIndex & 1, gl_VertexIndex >> 1);
   gl_Position = vec4(mix(p.dst.xy, p.dst.zw, corner), 0.0, 1.0);
   // (the corners make a parallelogram; constant indices into the push
   // constants, which some drivers index wrongly otherwise)
   uv = p.uv[0] + corner.x * (p.uv[1] - p.uv[0]) + corner.y * (p.uv[2] - p.uv[0]);
}
