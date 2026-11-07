// Copyright 2026 Aaron Muir Hamilton
// SPDX-License-Identifier: ISC
//
// vktriangle's colors, as the vertices give them.
#version 450

layout(location = 0) in vec3 color;
layout(location = 0) out vec4 out_color;

void main()
{
   out_color = vec4(color, 1.0);
}
