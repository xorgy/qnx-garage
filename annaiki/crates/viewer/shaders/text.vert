#version 460
#include "text.glsl"

layout(location = 0) out vec2 uv;
layout(location = 1) flat out vec4 fill;
layout(location = 2) flat out vec4 halo;
layout(location = 3) flat out float px_per_unit;
layout(location = 4) flat out float halo_width;

void main() {
    GlyphInstance g = pc.instances.g[uint(gl_InstanceIndex)];
    GlyphRect r = pc.rects.r[g.glyph & 0xffffu];
    vec2 xy = vec2(r.xy & 0xffffu, r.xy >> 16);
    vec2 wh = vec2(r.wh & 0xffffu, r.wh >> 16);
    vec2 offset = vec2(bitfieldExtract(int(r.offset), 0, 16), bitfieldExtract(int(r.offset), 16, 16));
    vec2 c = vec2(float(gl_VertexIndex & 1), float(gl_VertexIndex >> 1));
    vec2 local = (offset + c * wh) * g.scale;
    vec2 screen = g.pos + vec2(local.x * g.dir.x - local.y * g.dir.y, local.x * g.dir.y + local.y * g.dir.x);
    gl_Position = vec4(screen / pc.viewport * 2.0 - 1.0, 0.0, 1.0);
    uv = (xy + c * wh) / pc.atlas_size;
    fill = unpackUnorm4x8(g.fill);
    halo = unpackUnorm4x8(g.halo);
    px_per_unit = 2.0 * ((g.glyph >> 31) != 0u ? pc.shield_spread : pc.spread) * g.scale;
    halo_width = float((g.glyph >> 16) & 0x7fffu) / 16.0;
}
