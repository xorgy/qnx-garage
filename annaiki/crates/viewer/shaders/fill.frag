#version 460
#include "common.glsl"
layout(location = 0) in vec2 map;
layout(location = 0) out vec4 out_color;

void main() {
    if (clipped() && outside_clip(map)) {
        discard;
    }
    out_color = pc.color;
}
