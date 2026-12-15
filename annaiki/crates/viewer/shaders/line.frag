#version 460
#include "common.glsl"
layout(location = 0) in vec2 local;
layout(location = 1) flat in float len;
layout(location = 2) flat in float hw;
layout(location = 3) flat in uint butt;
layout(location = 4) flat in vec4 neighbours;
layout(location = 5) in vec2 map;
layout(location = 0) out vec4 out_color;

// Distance from p to the segment a–b.
float segment_distance(vec2 p, vec2 a, vec2 b) {
    vec2 d = b - a;
    float t = clamp(dot(p - a, d) / max(dot(d, d), 1e-12), 0.0, 1.0);
    return length(p - a - d * t);
}

void main() {
    // Screen derivatives of the map coordinates, taken before anything is
    // discarded, while the whole quad is still running.
    vec2 ddx = dFdx(local), ddy = dFdy(local);
    if (clipped() && outside_clip(map)) {
        discard;
    }

    // Distance to the segment's spine, and the map direction it grows in.
    // Past a square end the stroke doesn't round off; it's cut there.
    bool cut_start = (butt & 1u) != 0u, cut_end = (butt & 2u) != 0u;
    float along = max(max(cut_start ? 0.0 : -local.x, cut_end ? 0.0 : local.x - len), 0.0);
    vec2 v = vec2(along * sign(local.x), local.y);
    float dist = length(v);
    vec2 grad = dist > 1e-4 ? v / dist : vec2(0.0, 1.0);

    // Map px per screen px across the edge here: the derivatives in the
    // direction the distance grows. A pitched plane is foreshortened looking
    // away, so this varies with direction, not just with depth.
    float px = max(length(vec2(dot(ddx, grad), dot(ddy, grad))), 1e-4);

    // A join is drawn once, as the union of the segments' round-capped
    // strokes: a fragment a neighbouring segment is nearer to is theirs.
    // Overlapping caps would otherwise blend twice, and the doubled fringes
    // show as a seam at every vertex. Each segment measures in its own frame,
    // so ownership overlaps by a sliver of a pixel rather than leaving holes
    // where rounding gives a fragment to neither.
    float sliver = 0.02 * px;
    if ((butt & 4u) != 0u && segment_distance(local, neighbours.xy, vec2(0.0)) < dist - sliver) discard;
    if ((butt & 8u) != 0u && segment_distance(local, vec2(len, 0.0), neighbours.zw) < dist - sliver) discard;
    // A width in screen px is as many of those here.
    float half_width = hw >= 0.0 ? hw : -hw * px;
    // Strokes thinner than a pixel draw a pixel wide and fade instead.
    float drawn = max(half_width, 0.5 * px);
    float coverage = clamp((drawn - dist) / px + 0.5, 0.0, 1.0) * (half_width / drawn);
    if (cut_start || cut_end) {
        // Map px per screen px along the segment, for the cut's own edge. At
        // the tile's edge the cut is sharp instead: the next tile's piece
        // starts on the same line, and between them each pixel's drawn once.
        float pt = max(length(vec2(ddx.x, ddy.x)), 1e-4);
        // The sharp cuts overlap by a quarter pixel, so a pixel on the line
        // that rounding would give to neither tile is drawn by both.
        if (cut_start) coverage *= (butt & 16u) != 0u ? step(-0.25 * pt, local.x) : clamp(local.x / pt + 0.5, 0.0, 1.0);
        if (cut_end) coverage *= (butt & 32u) != 0u ? step(local.x, len + 0.25 * pt) : clamp((len - local.x) / pt + 0.5, 0.0, 1.0);
    }
    if (coverage <= 0.0) discard;
    out_color = pc.color * coverage;
}
