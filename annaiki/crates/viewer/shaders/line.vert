#version 460
#include "common.glsl"

// Each segment of a point stream is a quad around the capsule of its stroke:
// four corners of an indexed draw (the renderer's quad index buffer), so a
// corner the quad's two triangles share is shaded once, and the vertices of
// many segments share a SIMD group, which instancing a quad would not do
// (Apple GPUs leave a group of 32 mostly idle on a small instance). Round
// caps on every segment make round joins.
layout(location = 0) out vec2 local;     // along, across the segment, map px
layout(location = 1) flat out float len; // segment length, map px
layout(location = 2) flat out float hw;  // half width, map px; negative: screen px
layout(location = 3) flat out uint butt; // bit 0: the start cut square; bit 1: the end;
                                         // bit 2: a segment before; bit 3: one after;
                                         // bits 4, 5: the start, the end cut sharp
layout(location = 4) flat out vec4 neighbours; // the previous point, and the one after the next, in local
layout(location = 5) out vec2 map;             // map px from the view centre, for a clip

// A map point's clip position, and that as screen px from the centre.
vec4 clip(vec2 p) {
    return pc.frame.view_proj * vec4(p, 0.0, 1.0);
}

vec2 to_screen(vec4 c) {
    return c.xy / c.w * 0.5 * pc.frame.viewport;
}

// How the map plane maps to the screen near `p`: the Jacobian of the
// projection, its columns screen px per map px along map x and along map y.
mat2 jacobian(vec2 p) {
    mat4 m = pc.frame.view_proj;
    vec4 c = m * vec4(p, 0.0, 1.0);
    float iw = 1.0 / max(c.w, 1e-6);
    vec2 s = c.xy * iw;
    vec2 k = 0.5 * pc.frame.viewport * iw;
    return mat2((m[0].xy - s * m[0].w) * k, (m[1].xy - s * m[1].w) * k);
}

// How far out a lead's point is drawn, from its marker's code: on the
// road, a share of the way to its edge; on the ramp, to the edge where its
// distance from the road's middle is less.
float lead_offset(ivec2 marker) {
    uint code = (uint(marker.y) >> 8) & 255u;
    float edge = abs(pc.lead);
    return code >= 128u ? float(code - 128u) / 127.0 * edge : max(edge - float(code) * 0.25 * pc.per_meter, 0.0);
}

void main() {
    uint seg = uint(gl_VertexIndex) / 4u;
    ivec2 i0 = load_point(seg);
    ivec2 i1 = load_point(seg + 1u);
    if (i0.x == BREAK || i1.x == BREAK) {
        gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
        return;
    }
    vec2 a = pc.origin + vec2(i0) * pc.scale;
    vec2 b = pc.origin + vec2(i1) * pc.scale;
    uint i = seg;
    ivec2 prev = i > 0u ? load_point(i - 1u) : ivec2(0);
    ivec2 next = i + 2u < pc.count ? load_point(i + 2u) : ivec2(0);
    // A ramp's lead: each end drawn out toward the road's edge, as the
    // markers either side say.
    if (pc.lead != 0.0) {
        vec2 dir = length(b - a) > 0.0 ? normalize(b - a) : vec2(1.0, 0.0);
        vec2 out_side = vec2(-dir.y, dir.x) * sign(pc.lead);
        a += out_side * lead_offset(prev);
        b += out_side * lead_offset(next);
    }
    vec2 d = b - a;
    float l = length(d);
    vec2 t = l > 0.0 ? d / l : vec2(1.0, 0.0);
    vec2 n = vec2(-t.y, t.x);

    // Four (end, side) corners.
    uint k = uint(gl_VertexIndex) % 4u;
    ivec2 c = ivec2(k & 1u, (k & 2u) != 0u ? 1 : -1);
    // Ends of the polyline, where its caps may be cut square: the break
    // markers either side carry what its ends meet (see the tile format).
    // A fill outline's guard points are only neighbours.
    if (pc.caps == 0u && ((guard_flags(prev) & BREAK_GUARD_AFTER) != 0 || (guard_flags(next) & BREAK_GUARD_BEFORE) != 0)) {
        gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
        return;
    }
    uint start_flags = prev.x == BREAK ? uint(prev.y >> 4) & 15u : 0u;
    uint end_flags = next.x == BREAK ? uint(next.y) & 15u : 0u;
    // Casings end square where the road goes on drawn under them; strokes
    // where that's a tunnel. Both end sharp at the tile's edge.
    uint want = (pc.caps == CAPS_CASING ? END_TRANSITION : pc.caps == CAPS_STROKE ? END_TUNNEL : 0u)
        | (pc.caps != 0u ? END_EDGE : 0u);
    uint square = ((start_flags & want) != 0u ? 1u : 0u) | ((end_flags & want) != 0u ? 2u : 0u);
    uint sharp = (pc.caps != 0u && (start_flags & END_EDGE) != 0u ? 16u : 0u)
        | (pc.caps != 0u && (end_flags & END_EDGE) != 0u ? 32u : 0u);
    // The segments either side, for joins drawn once (see the fragment
    // shader). Fill outlines' streams carry no markers, but their breaks
    // stop the walk all the same.
    bool has_prev = i > 0u && prev.x != BREAK;
    bool has_next = i + 2u < pc.count && next.x != BREAK;
    vec2 pp = pc.origin + vec2(prev) * pc.scale;
    vec2 nn = pc.origin + vec2(next) * pc.scale;
    butt = square | sharp | (has_prev ? 4u : 0u) | (has_next ? 8u : 0u);
    hw = pc.half_width;

    // A line a width in screen px (a fill's edge, the route) is laid out on
    // the screen itself, where its stroke is that wide all along: the quad
    // reaches as far as the fragment shader draws, half a pixel past the
    // stroke, and an eighth more for rounding. Measured on the map instead,
    // a pitched view would stretch the quad to cover its round caps the
    // way the map is foreshortened. The fragment shader finds the same
    // coverage in screen px as in map px, a pixel there being 1. Not for
    // a point at or behind the camera, which has no place on the screen,
    // nor for a draw clipped in map px.
    map = vec2(0.0);
    if (pc.half_width < 0.0 && !clipped()) {
        vec4 ca = clip(a), cb = clip(b), cp = clip(pp), cn = clip(nn);
        float near = 0.01 * pc.frame.centre_w;
        if (min(ca.w, cb.w) > near && (!has_prev || cp.w > near) && (!has_next || cn.w > near)) {
            vec2 sa = to_screen(ca), sb = to_screen(cb);
            vec2 sd = sb - sa;
            float sl = length(sd);
            vec2 st = sl > 0.0 ? sd / sl : vec2(1.0, 0.0);
            vec2 sn = vec2(-st.y, st.x);
            float r = max(-pc.half_width, 0.5) + 0.625;
            vec2 pos = (c.x == 0 ? sa - st * r : sb + st * r) + sn * (float(c.y) * r);
            local = vec2(dot(pos - sa, st), dot(pos - sa, sn));
            len = sl;
            vec2 sp = to_screen(cp) - sa, sq = to_screen(cn) - sa;
            neighbours = vec4(dot(sp, st), dot(sp, sn), dot(sq, st), dot(sq, sn));
            gl_Position = vec4(pos / (0.5 * pc.frame.viewport), pc.depth, 1.0);
            return;
        }
    }

    // Otherwise on the map. Reach as far as the fragment shader draws: half
    // a pixel past the stroke, a pixel being measured, as it does there, by
    // how fast the distance from the stroke grows across the screen. Going
    // in map direction u that is |J⁻ᵀu| map px per screen px. Round caps take
    // every direction, so the quad reaches as far as the largest such pixel
    // goes (the spectral norm of J⁻ᵀ) every way; that's the across
    // direction's own pixel unless the view is pitched. A quarter of a pixel
    // more is slack for the scale changing along a pitched segment, as each
    // corner measures at its own end.
    vec2 end = c.x == 0 ? a : b;
    mat2 g = transpose(inverse(jacobian(end)));
    float f2 = dot(g[0], g[0]) + dot(g[1], g[1]);
    float det = determinant(g);
    float px = sqrt(0.5 * (f2 + sqrt(max(f2 * f2 - 4.0 * det * det, 0.0))));
    float h = pc.half_width >= 0.0 ? pc.half_width : 0.0;
    float sh = pc.half_width >= 0.0 ? 0.0 : -pc.half_width;
    float r = max(h, max(sh, 0.5) * px) + 0.75 * px;
    // A square end reaches only the antialiasing fringe past it.
    bool cut = (square & (c.x == 0 ? 1u : 2u)) != 0u;
    float reach = cut ? 0.75 * length(g * t) : r;
    vec2 pos = end + t * (c.x == 0 ? -reach : reach) + n * (float(c.y) * r);
    local = vec2(dot(pos - a, t), dot(pos - a, n));
    len = l;
    neighbours = vec4(dot(pp - a, t), dot(pp - a, n), dot(nn - a, t), dot(nn - a, n));
    map = pos;
    gl_Position = project(pos);
}
