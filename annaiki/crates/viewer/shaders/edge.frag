#version 460
#include "common.glsl"
layout(location = 0) flat in vec4 seg;
layout(location = 1) flat in vec4 ends;
layout(location = 0) out vec4 out_color;

// Distance from p to the segment a–b.
float segment_distance(vec2 p, vec2 a, vec2 b) {
    vec2 d = b - a;
    float t = clamp(dot(p - a, d) / max(dot(d, d), 1e-12), 0.0, 1.0);
    return length(p - a - d * t);
}

// Coverage of a stroke `-half_width` screen px either side of the edge, as
// the line shader finds it: round joins, the union of the segments' round
// capped strokes, so the nearest of this segment and those either side;
// strokes thinner than a pixel draw a pixel wide and fade instead. Each
// pixel's covered by one segment's quad, so drawn once.
void main() {
    vec2 p = gl_FragCoord.xy - 0.5 * pc.frame.viewport;
    float dist = min(segment_distance(p, seg.xy, seg.zw),
        min(segment_distance(p, ends.xy, seg.xy), segment_distance(p, seg.zw, ends.zw)));
    float half_width = -pc.half_width;
    float drawn = max(half_width, 0.5);
    float coverage = clamp(drawn - dist + 0.5, 0.0, 1.0) * (half_width / drawn);
    if (coverage <= 0.0) discard;
    out_color = pc.color * coverage;
}
