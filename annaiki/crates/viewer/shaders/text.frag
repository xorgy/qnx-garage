#version 460
#include "text.glsl"

layout(location = 0) in vec2 uv;
layout(location = 1) flat in vec4 fill;
layout(location = 2) flat in vec4 halo;
layout(location = 3) flat in float px_per_unit;
layout(location = 4) flat in float halo_width;
layout(location = 0) out vec4 out_color;

layout(constant_id = 0) const uint RENDER_PASS = PASS_FILLS;

void main() {
    // Signed distance to the glyph edge in screen px, positive inside.
    float d = (texture(atlas, uv).r - 0.5) * px_per_unit;
    // Halos all go down before any fill, so a letter's halo never covers
    // its neighbour's letter. Premultiplied.
    if (RENDER_PASS == PASS_HALOS) {
        float ha = halo.a * clamp(d + halo_width + 0.5, 0.0, 1.0);
        if (halo_width <= 0.0 || ha <= 0.0) discard;
        out_color = vec4(halo.rgb * ha, ha);
    } else {
        float fa = fill.a * clamp(d + 0.5, 0.0, 1.0);
        if (fa <= 0.0) discard;
        out_color = vec4(fill.rgb * fa, fa);
    }
}
