#extension GL_EXT_buffer_reference : require
#extension GL_EXT_scalar_block_layout : require

// A point stream: [i16; 2] per point, BREAK (-32768) x between polylines.
layout(buffer_reference, scalar, buffer_reference_align = 4) readonly buffer Points { uint p[]; };

layout(buffer_reference, scalar, buffer_reference_align = 16) readonly buffer Frame {
    // Map-plane pixels relative to the view centre → clip space.
    mat4 view_proj;
    vec2 viewport;
    // Clip w at the view centre: map px per screen px is w / centre_w.
    float centre_w;
    float _pad;
};

layout(push_constant, scalar) uniform Push {
    Points points;
    Frame frame;
    // Tile origin in map px relative to the view centre, and map px per tile unit.
    vec2 origin;
    float scale;
    float depth;
    vec4 color;
    // Line half width in map px; negative means screen px.
    float half_width;
    // Points in the stream, and whether this draws a road's casing or its
    // stroke (CAPS_*), which decides where its ends are cut square.
    uint count;
    uint caps;
    // For a ramp's lead (see the tile format), the road's half width, map
    // px, negative where the ramp is on its left; else 0. And map px per
    // metre.
    float lead;
    float per_meter;
    // Map px from the view centre (min x, min y, max x, max y) outside
    // which nothing is drawn: a tile standing in for another loading.
    vec4 clip;
} pc;

// Whether a draw is clipped (see `clip`).
bool clipped() {
    return pc.clip.x > -1e29;
}

// Whether a map point is outside the draw's clip.
bool outside_clip(vec2 map_px) {
    return any(lessThan(map_px, pc.clip.xy)) || any(greaterThanEqual(map_px, pc.clip.zw));
}

const uint CAPS_CASING = 1u;
const uint CAPS_STROKE = 2u;
// A polyline end's flags, from its break marker (see the tile format).
const uint END_TRANSITION = 1u;
const uint END_TUNNEL = 2u;
const uint END_EDGE = 4u;

const int BREAK = -32768;
// A fill outline break's y: the point before it, or after it, is a guard,
// there to give a closed ring's ends their neighbours, not to be drawn.
const int BREAK_GUARD_BEFORE = 1;
const int BREAK_GUARD_AFTER = 2;

// Guard flags of stream point i if it's a break (0 for older archives,
// whose breaks carry BREAK there).
int guard_flags(ivec2 p) {
    return p.x == BREAK && p.y >= 0 ? p.y & 3 : 0;
}

ivec2 load_point(uint i) {
    uint v = pc.points.p[i];
    return ivec2(bitfieldExtract(int(v), 0, 16), bitfieldExtract(int(v), 16, 16));
}

vec4 project(vec2 map_px) {
    vec4 c = pc.frame.view_proj * vec4(map_px, 0.0, 1.0);
    // Layers order by depth, not by geometry: the map is a plane.
    c.z = pc.depth * c.w;
    return c;
}
