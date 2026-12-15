#version 460
#include "ui.glsl"

layout(set = 0, binding = 0) uniform sampler2D atlas;

layout(location = 0) in vec2 local;
layout(location = 1) in vec2 uv;
layout(location = 2) flat in uint index;
layout(location = 0) out vec4 out_color;

// Distance from a rounded box's edge, negative inside.
float box(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

void main() {
    UiInstance r = pc.instances.i[index];
    vec2 f = gl_FragCoord.xy;
    if (f.x < r.clip.x || f.y < r.clip.y || f.x >= r.clip.z || f.y >= r.clip.w) discard;
    vec4 color = unpackUnorm4x8(r.color);
    vec2 half_size = (r.rect.zw - r.rect.xy) * 0.5;
    float a;
    if (r.kind == UI_GLYPH) {
        a = color.a * texture(atlas, uv / pc.atlas_size).r;
    } else if (r.kind == UI_SHADOW) {
        float d = box(local, half_size, r.radius);
        float blur = max(r.aux.x, 0.5);
        // A gaussian's edge, near enough: smooth from inside to out.
        float t = clamp((d + blur) / (2.0 * blur), 0.0, 1.0);
        a = color.a * (1.0 - t * t * (3.0 - 2.0 * t));
    } else if (r.kind == UI_ARC) {
        float radius = min(half_size.x, half_size.y) - r.border * 0.5;
        float d = abs(length(local) - radius) - r.border * 0.5;
        float ang = atan(local.y, local.x);
        // Within the angles, wrapped, with round-ish soft ends.
        float span = r.aux.y - r.aux.x;
        float rel = mod(ang - r.aux.x, 6.2831853);
        float inside = span >= 6.283 ? 1.0 : step(rel, span);
        a = color.a * clamp(0.5 - d, 0.0, 1.0) * inside;
    } else {
        float d = box(local, half_size, r.radius);
        float outer = clamp(0.5 - d, 0.0, 1.0);
        if (r.border > 0.0) {
            float inner = clamp(0.5 - (d + r.border), 0.0, 1.0);
            vec4 b = unpackUnorm4x8(r.border_color);
            color = mix(b, color, inner);
        }
        a = color.a * outer;
    }
    if (a <= 0.0) discard;
    out_color = vec4(color.rgb * a, a);
}
