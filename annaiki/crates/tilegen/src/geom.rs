//! Projection, simplification, clipping and ring assembly.

use std::collections::HashMap;

pub type P = [f64; 2];

/// WGS84 in 1e-7 degrees → Web Mercator in `0..1`, y down.
pub fn project(c: [i32; 2]) -> P {
    let lon = c[0] as f64 * 1e-7;
    let lat = (c[1] as f64 * 1e-7).clamp(-85.051_128_78, 85.051_128_78).to_radians();
    let x = (lon + 180.0) / 360.0;
    let y = 0.5 - (lat.tan() + 1.0 / lat.cos()).ln() / (2.0 * std::f64::consts::PI);
    [x, y]
}

/// Signed; summed about the first point, as a small ring's cross products
/// far from the origin cancel to noise.
pub fn ring_area(ring: &[P]) -> f64 {
    let Some(&o) = ring.first() else { return 0.0 };
    let mut a = 0.0;
    for i in 0..ring.len() {
        let (p, q) = (ring[i], ring[(i + 1) % ring.len()]);
        a += (p[0] - o[0]) * (q[1] - o[1]) - (q[0] - o[0]) * (p[1] - o[1]);
    }
    a * 0.5
}

pub fn point_in_ring(p: P, ring: &[P]) -> bool {
    let mut inside = false;
    let mut j = ring.len() - 1;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Douglas–Peucker, keeping both endpoints. Iterative, so long rivers don't
/// recurse deeply.
pub fn simplify(points: &[P], tolerance: f64) -> Vec<P> {
    let keep = simplify_mask(points, tolerance);
    points.iter().zip(&keep).filter(|(_, k)| **k).map(|(p, _)| *p).collect()
}

/// Which points [`simplify`] keeps.
pub fn simplify_mask(points: &[P], tolerance: f64) -> Vec<bool> {
    if points.len() <= 2 {
        return vec![true; points.len()];
    }
    let t2 = tolerance * tolerance;
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let (pa, pb) = (points[a], points[b]);
        let (mut best, mut best_d) = (0, t2);
        for (i, &p) in points.iter().enumerate().take(b).skip(a + 1) {
            let d = segment_distance2(p, pa, pb);
            if d > best_d {
                best = i;
                best_d = d;
            }
        }
        if best != 0 {
            keep[best] = true;
            stack.push((a, best));
            stack.push((best, b));
        }
    }
    keep
}

/// Simplify a closed ring (no repeated closing point). None if it collapses.
pub fn simplify_ring(ring: &[P], tolerance: f64) -> Option<Vec<P>> {
    if ring.len() < 3 {
        return None;
    }
    // Split at the vertex farthest from the first so both halves are open
    // polylines with stable ends.
    let far = (1..ring.len())
        .max_by(|&i, &j| dist2(ring[0], ring[i]).total_cmp(&dist2(ring[0], ring[j])))
        .unwrap();
    let mut first = simplify(&ring[..=far], tolerance);
    let mut second: Vec<P> = ring[far..].to_vec();
    second.push(ring[0]);
    let second = simplify(&second, tolerance);
    first.pop();
    first.extend_from_slice(&second[..second.len() - 1]);
    (first.len() >= 3).then_some(first)
}

fn dist2(a: P, b: P) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

fn segment_distance2(p: P, a: P, b: P) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    if len2 == 0.0 {
        return dist2(p, a);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
    dist2(p, [a[0] + t * dx, a[1] + t * dy])
}

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub min: P,
    pub max: P,
}

impl Rect {
    pub fn of(points: &[P]) -> Self {
        let mut r = Rect { min: [f64::MAX; 2], max: [f64::MIN; 2] };
        for p in points {
            for k in 0..2 {
                r.min[k] = r.min[k].min(p[k]);
                r.max[k] = r.max[k].max(p[k]);
            }
        }
        r
    }

    pub fn union(self, o: Rect) -> Rect {
        Rect {
            min: [self.min[0].min(o.min[0]), self.min[1].min(o.min[1])],
            max: [self.max[0].max(o.max[0]), self.max[1].max(o.max[1])],
        }
    }
}

/// Clip a polyline to a rectangle, returning the pieces inside.
pub fn clip_line(points: &[P], r: Rect) -> Vec<Vec<P>> {
    let mut out = Vec::new();
    let mut cur: Vec<P> = Vec::new();
    for w in points.windows(2) {
        match clip_segment(w[0], w[1], r) {
            Some((a, b, a_clipped, b_clipped)) => {
                if cur.is_empty() || a_clipped {
                    if cur.len() >= 2 {
                        out.push(std::mem::take(&mut cur));
                    }
                    cur.clear();
                    cur.push(a);
                }
                cur.push(b);
                if b_clipped {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => {
                if cur.len() >= 2 {
                    out.push(std::mem::take(&mut cur));
                }
                cur.clear();
            }
        }
    }
    if cur.len() >= 2 {
        out.push(cur);
    }
    out
}

/// [`clip_line`] for points carrying a value (a distance along some longer
/// line) that is interpolated where the line is cut.
pub fn clip_line_refs(points: &[(P, f64)], r: Rect) -> Vec<Vec<(P, f64)>> {
    let mut out = Vec::new();
    let mut cur: Vec<(P, f64)> = Vec::new();
    let at = |a: (P, f64), b: (P, f64), p: P| {
        let len = dist2(a.0, b.0).sqrt();
        if len > 0.0 { a.1 + (b.1 - a.1) * dist2(a.0, p).sqrt() / len } else { a.1 }
    };
    for w in points.windows(2) {
        if let Some((a, b, a_clipped, b_clipped)) = clip_segment(w[0].0, w[1].0, r) {
            if cur.is_empty() || a_clipped {
                if cur.len() >= 2 {
                    out.push(std::mem::take(&mut cur));
                }
                cur.clear();
                cur.push((a, at(w[0], w[1], a)));
            }
            cur.push((b, at(w[0], w[1], b)));
            if b_clipped {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            if cur.len() >= 2 {
                out.push(std::mem::take(&mut cur));
            }
            cur.clear();
        }
    }
    if cur.len() >= 2 {
        out.push(cur);
    }
    out
}

/// Liang–Barsky. Returns the clipped segment and whether each end moved.
fn clip_segment(a: P, b: P, r: Rect) -> Option<(P, P, bool, bool)> {
    let d = [b[0] - a[0], b[1] - a[1]];
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for k in 0..2 {
        for (p, q) in [(-d[k], a[k] - r.min[k]), (d[k], r.max[k] - a[k])] {
            if p == 0.0 {
                if q < 0.0 {
                    return None;
                }
            } else {
                let t = q / p;
                if p < 0.0 {
                    if t > t1 {
                        return None;
                    }
                    t0 = t0.max(t);
                } else {
                    if t < t0 {
                        return None;
                    }
                    t1 = t1.min(t);
                }
            }
        }
    }
    let at = |t: f64| [a[0] + t * d[0], a[1] + t * d[1]];
    Some((if t0 > 0.0 { at(t0) } else { a }, if t1 < 1.0 { at(t1) } else { b }, t0 > 0.0, t1 < 1.0))
}

/// Sutherland–Hodgman against a rectangle. Concave rings may gain
/// zero-width spans along the edge, which triangulate to nothing.
pub fn clip_ring(ring: &[P], r: Rect) -> Vec<P> {
    let mut poly = ring.to_vec();
    for (axis, bound, keep_greater) in
        [(0, r.min[0], true), (0, r.max[0], false), (1, r.min[1], true), (1, r.max[1], false)]
    {
        if poly.is_empty() {
            break;
        }
        let inside = |p: &P| if keep_greater { p[axis] >= bound } else { p[axis] <= bound };
        let mut out = Vec::with_capacity(poly.len() + 4);
        for i in 0..poly.len() {
            let (cur, prev) = (poly[i], poly[(i + poly.len() - 1) % poly.len()]);
            let (ci, pi) = (inside(&cur), inside(&prev));
            if ci != pi {
                let t = (bound - prev[axis]) / (cur[axis] - prev[axis]);
                let mut x = [prev[0] + t * (cur[0] - prev[0]), prev[1] + t * (cur[1] - prev[1])];
                x[axis] = bound;
                out.push(x);
            }
            if ci {
                out.push(cur);
            }
        }
        poly = out;
    }
    poly
}

/// Join ways into closed rings by matching endpoints. Returns rings without a
/// repeated closing point; open chains left over are dropped.
pub fn assemble_rings(ways: &[&[[i32; 2]]]) -> Vec<Vec<[i32; 2]>> {
    assemble(ways).0
}

/// Join ways by matching endpoints: closed rings (without a repeated closing
/// point) and the chains that didn't close.
pub fn assemble(ways: &[&[[i32; 2]]]) -> (Vec<Vec<[i32; 2]>>, Vec<Vec<[i32; 2]>>) {
    let mut rings = Vec::new();
    let mut open: Vec<Vec<[i32; 2]>> = Vec::new();
    for w in ways {
        if w.len() < 2 {
            continue;
        }
        if w.first() == w.last() {
            if w.len() >= 4 {
                rings.push(w[..w.len() - 1].to_vec());
            }
        } else {
            open.push(w.to_vec());
        }
    }
    // Endpoint → chains ending there.
    let mut by_end: HashMap<[i32; 2], Vec<usize>> = HashMap::new();
    for (i, c) in open.iter().enumerate() {
        by_end.entry(c[0]).or_default().push(i);
        by_end.entry(*c.last().unwrap()).or_default().push(i);
    }
    let mut used = vec![false; open.len()];
    let mut chains = Vec::new();
    for start in 0..open.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let mut chain = open[start].clone();
        loop {
            let end = *chain.last().unwrap();
            if end == chain[0] {
                chain.pop();
                if chain.len() >= 3 {
                    rings.push(chain);
                }
                break;
            }
            let Some(&next) = by_end.get(&end).and_then(|v| v.iter().find(|&&i| !used[i])) else {
                chains.push(chain);
                break;
            };
            used[next] = true;
            let n = &open[next];
            if n[0] == end {
                chain.extend_from_slice(&n[1..]);
            } else {
                chain.extend(n.iter().rev().skip(1));
            }
        }
    }
    (rings, chains)
}


pub fn length(line: &[P]) -> f64 {
    line.windows(2).map(|w| dist2(w[0], w[1]).sqrt()).sum()
}


/// A point inside a polygon (outer ring then holes) for its label: the
/// centroid if that's inside, else the middle of the widest span across the
/// polygon at the centroid's height.
pub fn representative_point(rings: &[Vec<P>]) -> P {
    let outer = &rings[0];
    // About the first point, for precision (see `ring_area`).
    let o = outer[0];
    let (mut cx, mut cy, mut a2) = (0.0, 0.0, 0.0);
    for i in 0..outer.len() {
        let (p, q) = (outer[i], outer[(i + 1) % outer.len()]);
        let (p, q) = ([p[0] - o[0], p[1] - o[1]], [q[0] - o[0], q[1] - o[1]]);
        let c = p[0] * q[1] - q[0] * p[1];
        a2 += c;
        cx += (p[0] + q[0]) * c;
        cy += (p[1] + q[1]) * c;
    }
    let centroid = if a2.abs() > 0.0 { [o[0] + cx / (3.0 * a2), o[1] + cy / (3.0 * a2)] } else { o };
    let inside = |p: P| point_in_ring(p, outer) && !rings[1..].iter().any(|h| point_in_ring(p, h));
    if inside(centroid) {
        return centroid;
    }
    let y = centroid[1];
    let mut xs: Vec<f64> = Vec::new();
    for ring in rings {
        for i in 0..ring.len() {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            if (a[1] > y) != (b[1] > y) {
                xs.push(a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
            }
        }
    }
    xs.sort_by(f64::total_cmp);
    xs.chunks_exact(2)
        .max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0])))
        .map_or(outer[0], |s| [(s[0] + s[1]) * 0.5, y])
}
