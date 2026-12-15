#version 460
#include "rect.glsl"

layout(location = 0) in vec2 local;
layout(location = 1) flat in vec2 half_size;
layout(location = 2) flat in vec4 color;
layout(location = 3) flat in float radius;
layout(location = 0) out vec4 out_color;

void main() {
    // Rounded box: distance outside, negative inside.
    vec2 q = abs(local) - half_size + radius;
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
    float a = color.a * clamp(0.5 - d, 0.0, 1.0);
    if (a <= 0.0) discard;
    out_color = vec4(color.rgb * a, a);
}
