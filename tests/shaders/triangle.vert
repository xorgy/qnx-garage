// Copyright 2026 Aaron Muir Hamilton
// SPDX-License-Identifier: ISC
//
// vktriangle's triangle, with red, green, and blue corners, from the
// vertex index alone.
#version 450

layout(location = 0) out vec3 color;

const vec2 positions[3] = vec2[](vec2(0.0, -0.8), vec2(0.8, 0.8), vec2(-0.8, 0.8));
const vec3 colors[3] = vec3[](vec3(1, 0, 0), vec3(0, 1, 0), vec3(0, 0, 1));

void main()
{
   gl_Position = vec4(positions[gl_VertexIndex], 0.0, 1.0);
   color = colors[gl_VertexIndex];
}
