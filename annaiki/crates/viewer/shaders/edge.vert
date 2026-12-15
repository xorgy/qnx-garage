#version 460
#include "common.glsl"

// A fill's antialiased edge, a screen px wide: its outline stream drawn as
// a strip on the screen, two vertices a point, either side of it at the
// miter between the segments it joins, so the quads of consecutive
// segments meet without overlapping and each point is shaded twice rather
// than four times (once at each end of the segments either side). The
// renderer's strip index buffer pairs consecutive points' vertices into
// quads. A polyline's ends are cut square there, except a closed ring's,
// which its guard points join (see the tile format).
//
// Only for tiles wholly in front of the camera, whose every point has a
// place on the screen; the line pipeline draws the rest.
// The segment from this vertex's point to the next, and the segments either
// side (or the segment itself where there's none), screen px from the
// centre: what the fragment shader measures coverage against, from the
// triangles' provoking vertices, which are the segment's first point's.
layout(location = 0) flat out vec4 seg;  // this point, the next
layout(location = 1) flat out vec4 ends; // the previous point, the one after the next

// Screen px from the centre of stream point i.
vec2 screen_at(uint i) {
    vec4 c = pc.frame.view_proj * vec4(pc.origin + vec2(load_point(i)) * pc.scale, 0.0, 1.0);
    return c.xy / c.w * 0.5 * pc.frame.viewport;
}

bool is_break(uint i) {
    return i >= pc.count || load_point(i).x == BREAK;
}

// Whether point i (not a break) is a guard (see the tile format): before
// its ring, or after it.
bool guard_before_ring(uint i) {
    return i > 0u && (guard_flags(load_point(i - 1u)) & BREAK_GUARD_AFTER) != 0;
}

bool guard_after_ring(uint i) {
    return i + 1u < pc.count && (guard_flags(load_point(i + 1u)) & BREAK_GUARD_BEFORE) != 0;
}

// The vertex on `side` of point i, which isn't a break: on the miter
// between the segments it joins, as far out as puts both of their edges r
// away, up to twice r at a sharp turn. On the inside of a turn no farther
// along either segment than half its length, so the quads of short
// segments don't fold over.
vec2 corner(uint i, float side, float r) {
    vec2 p = screen_at(i);
    bool has_prev = i > 0u && !is_break(i - 1u);
    bool has_next = !is_break(i + 1u);
    vec2 d0 = has_prev ? p - screen_at(i - 1u) : vec2(0.0);
    vec2 d1 = has_next ? screen_at(i + 1u) - p : vec2(0.0);
    float l0 = length(d0), l1 = length(d1);
    vec2 t0 = l0 > 1e-6 ? d0 / l0 : vec2(0.0);
    vec2 t1 = l1 > 1e-6 ? d1 / l1 : vec2(0.0);
    vec2 n0 = vec2(-t0.y, t0.x), n1 = vec2(-t1.y, t1.x);
    if (l0 <= 1e-6) n0 = n1;
    if (l1 <= 1e-6) n1 = n0;
    vec2 m = n0 + n1;
    float ml = length(m);
    if (ml < 1e-6) return p + n0 * side * r;
    m /= ml;
    float k = max(dot(m, n1), 0.5);
    float out_ = side * r / k;
    // The inside: the side the segments turn towards.
    bool inside = side * dot(n1, t0) < 0.0;
    if (inside && has_prev && has_next) {
        // How far along the segments the corner sits, per unit out.
        float slide = abs(dot(m, t1));
        float most = 0.5 * min(l0, l1);
        if (slide * abs(out_) > most) out_ = sign(out_) * most / max(slide, 1e-6);
    }
    return p + m * out_;
}

void main() {
    uint i = uint(gl_VertexIndex) / 2u;
    float side = (gl_VertexIndex & 1) != 0 ? 1.0 : -1.0;
    // Reach as far as the fragment shader draws, half a pixel past the
    // stroke, and an eighth more for rounding.
    float r = max(-pc.half_width, 0.5) + 0.625;
    // The segment this vertex begins, for when it's a provoking vertex: a
    // stroke past a break, or one ending at a guard, is never drawn, as its
    // quad has no area.
    if (!is_break(i) && !is_break(i + 1u)) {
        vec2 p = screen_at(i), q = screen_at(i + 1u);
        bool has_prev = i > 0u && !is_break(i - 1u);
        bool has_next = !is_break(i + 2u);
        seg = vec4(p, q);
        ends = vec4(has_prev ? screen_at(i - 1u) : p, has_next ? screen_at(i + 2u) : q);
    } else {
        seg = vec4(0.0);
        ends = vec4(0.0);
    }
    // A break's vertices: the last point's far corner and the next one's
    // near corner; a guard's, the corners of the ring's end beside it. All
    // found by the same call as those points' own, so they coincide
    // exactly, and the quads reaching a break or a guard have no area.
    uint at = i;
    if (is_break(i)) {
        bool before = side < 0.0;
        at = before ? i - 1u : i + 1u;
        if ((before && i == 0u) || is_break(at)) {
            gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
            return;
        }
        side = -side;
    }
    if (guard_before_ring(at)) {
        at += 1u;
    } else if (guard_after_ring(at)) {
        at -= 1u;
    }
    gl_Position = vec4(corner(at, side, r) / (0.5 * pc.frame.viewport), pc.depth, 1.0);
}
