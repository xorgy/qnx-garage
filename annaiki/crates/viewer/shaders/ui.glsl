#extension GL_EXT_buffer_reference : require
#extension GL_EXT_scalar_block_layout : require

// What an interface instance draws.
const uint UI_BOX = 0u;     // a rounded box: fill, and a border inside its edge
const uint UI_GLYPH = 1u;   // atlas coverage, tinted
const uint UI_SHADOW = 2u;  // a rounded box's soft shadow, `aux.x` px of blur
const uint UI_ARC = 3u;     // a circle's arc, `border` wide, from `aux.x` to `aux.y` radians

struct UiInstance {
    vec4 rect;      // x0, y0, x1, y1, screen px
    vec4 aux;       // glyph: atlas px rect; shadow: blur; arc: angles
    vec4 clip;      // x0, y0, x1, y1: nothing drawn outside
    uint color;     // RGBA, red in the low byte, not premultiplied
    uint border_color;
    float radius;
    float border;
    uint kind;
    uint _pad0;
    uint _pad1;
    uint _pad2;
};

layout(buffer_reference, scalar, buffer_reference_align = 4) readonly buffer UiInstances { UiInstance i[]; };

layout(push_constant, scalar) uniform Push {
    UiInstances instances;
    vec2 viewport;
    vec2 atlas_size;
} pc;
