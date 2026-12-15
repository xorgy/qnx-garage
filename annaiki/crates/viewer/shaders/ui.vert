#version 460
#include "ui.glsl"

layout(location = 0) out vec2 local;        // px from the rect's centre
layout(location = 1) out vec2 uv;           // atlas px, for glyphs
layout(location = 2) flat out uint index;

void main() {
    index = uint(gl_VertexIndex) / 6u;
    UiInstance r = pc.instances.i[index];
    const vec2 corners[6] = vec2[](vec2(0, 0), vec2(1, 0), vec2(0, 1), vec2(0, 1), vec2(1, 0), vec2(1, 1));
    vec2 c = corners[uint(gl_VertexIndex) % 6u];
    // Glyphs cover their rect exactly; shapes reach a pixel past it for
    // their antialiased edge, shadows their blur.
    float grow = r.kind == UI_GLYPH ? 0.0 : r.kind == UI_SHADOW ? 2.0 * r.aux.x + 1.0 : 1.0;
    vec2 lo = r.rect.xy - grow, hi = r.rect.zw + grow;
    vec2 p = mix(lo, hi, c);
    local = p - (r.rect.xy + r.rect.zw) * 0.5;
    uv = mix(r.aux.xy, r.aux.zw, c);
    gl_Position = vec4(p / pc.viewport * 2.0 - 1.0, 0.0, 1.0);
}
