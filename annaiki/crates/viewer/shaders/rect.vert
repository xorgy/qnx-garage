#version 460
#include "rect.glsl"

layout(location = 0) out vec2 local;       // px from the rect's centre
layout(location = 1) flat out vec2 half_size;
layout(location = 2) flat out vec4 color;
layout(location = 3) flat out float radius;

void main() {
    // Six vertices a rect in one plain draw, not an instance each.
    RectInstance r = pc.rects.r[uint(gl_VertexIndex) / 6u];
    const vec2 corners[6] = vec2[](vec2(0, 0), vec2(1, 0), vec2(0, 1), vec2(0, 1), vec2(1, 0), vec2(1, 1));
    // A pixel's margin for the antialiased edge.
    vec2 lo = r.rect.xy - 1.0, hi = r.rect.zw + 1.0;
    vec2 p = mix(lo, hi, corners[uint(gl_VertexIndex) % 6u]);
    vec2 centre = (r.rect.xy + r.rect.zw) * 0.5;
    local = p - centre;
    half_size = (r.rect.zw - r.rect.xy) * 0.5;
    color = unpackUnorm4x8(r.color);
    radius = r.radius;
    gl_Position = vec4(p / pc.viewport * 2.0 - 1.0, 0.0, 1.0);
}
