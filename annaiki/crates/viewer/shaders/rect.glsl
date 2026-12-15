#extension GL_EXT_buffer_reference : require
#extension GL_EXT_scalar_block_layout : require

struct RectInstance {
    vec4 rect;      // x0, y0, x1, y1 in screen px
    uint color;     // RGBA, red in the low byte
    float radius;
    vec2 _pad;
};

layout(buffer_reference, scalar, buffer_reference_align = 4) readonly buffer Rects { RectInstance r[]; };

layout(push_constant, scalar) uniform Push {
    Rects rects;
    vec2 viewport;
} pc;
