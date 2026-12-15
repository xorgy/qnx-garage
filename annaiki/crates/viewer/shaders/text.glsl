#extension GL_EXT_buffer_reference : require
#extension GL_EXT_scalar_block_layout : require

struct GlyphInstance {
    // Pen position on the baseline, screen px; the baseline's direction.
    vec2 pos;
    vec2 dir;
    // Screen px per atlas px.
    float scale;
    // Low 16 bits: glyph table slot. Next 15: halo width in 1/16 px. Top
    // bit: a shield layer, its field's spread the shield spread.
    uint glyph;
    uint fill;
    uint halo;
};

// x, y, w, h of the atlas rect; offset of its top-left from the pen.
struct GlyphRect {
    uint xy;
    uint wh;
    uint offset;
};

layout(buffer_reference, scalar, buffer_reference_align = 4) readonly buffer Instances { GlyphInstance g[]; };
layout(buffer_reference, scalar, buffer_reference_align = 4) readonly buffer Rects { GlyphRect r[]; };

layout(push_constant, scalar) uniform Push {
    Instances instances;
    Rects rects;
    vec2 viewport;
    vec2 atlas_size;
    float spread;
    float shield_spread;
} pc;

const uint PASS_HALOS = 1u;
const uint PASS_FILLS = 2u;

layout(set = 0, binding = 0) uniform sampler2D atlas;
