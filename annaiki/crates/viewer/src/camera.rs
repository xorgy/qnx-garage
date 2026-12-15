//! The map camera: a perspective view of the Web Mercator plane.
//!
//! Map pixels at zoom `z` span `512 · 2^z` across the world. The camera sits
//! above the view centre at the distance where one map pixel there covers one
//! screen pixel, tilted by `pitch` and turned by `bearing`. Everything handed
//! to the GPU is relative to the centre, so f32 never sees a world-sized
//! coordinate.

use annaiki_format::tile::{TILE_PIXELS, TileId};

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    /// Web Mercator, `0..1`, y down.
    pub center: [f64; 2],
    pub zoom: f64,
    /// Radians clockwise from north-up.
    pub bearing: f64,
    /// Radians from looking straight down.
    pub pitch: f64,
    /// Vertical field of view, radians.
    pub fov: f64,
    /// Viewport in physical pixels.
    pub viewport: [f64; 2],
    /// Physical pixels per logical pixel. Zoom is in logical pixels, so the
    /// map shows the same area on any display density.
    pub pixel_ratio: f64,
}

pub const MAX_PITCH: f64 = 1.05;
/// Farthest a pitched view reaches, in multiples of the camera distance;
/// beyond it the plane is cut off (and fogged by the renderer).
const FAR: f64 = 6.0;

impl Camera {
    pub fn from_lon_lat(lon: f64, lat: f64, zoom: f64, viewport: [f64; 2]) -> Self {
        let lat = lat.to_radians();
        let center = [(lon + 180.0) / 360.0, 0.5 - (lat.tan() + 1.0 / lat.cos()).ln() / (2.0 * std::f64::consts::PI)];
        Camera { center, zoom, bearing: 0.0, pitch: 0.0, fov: 0.6435, viewport, pixel_ratio: 1.0 }
    }

    /// The centre as longitude and latitude, degrees.
    pub fn lon_lat(&self) -> [f64; 2] {
        let lon = self.center[0] * 360.0 - 180.0;
        let lat = (std::f64::consts::PI * (1.0 - 2.0 * self.center[1])).sinh().atan().to_degrees();
        [lon, lat]
    }

    /// Centre on a longitude and latitude, degrees.
    pub fn set_lon_lat(&mut self, ll: [f64; 2]) {
        let lat = ll[1].to_radians();
        self.center = [(ll[0] + 180.0) / 360.0, 0.5 - (lat.tan() + 1.0 / lat.cos()).ln() / (2.0 * std::f64::consts::PI)];
    }

    /// Point the view along a heading (radians clockwise from north), the
    /// way ahead at the top.
    pub fn set_heading(&mut self, heading: f64) {
        self.bearing = -heading;
    }

    pub fn heading(&self) -> f64 {
        -self.bearing
    }

    /// Centre the view ahead of `ll` (degrees) so that, the way ahead at
    /// the top, `ll` shows `below` px under the screen's middle.
    pub fn place(&mut self, ll: [f64; 2], below: f64) {
        self.set_lon_lat(ll);
        // A point `d` map px straight ahead of the centre's ground point
        // shows at y = d·cos p·D / (D − d·sin p) under the middle.
        let (sp, cp) = self.pitch.sin_cos();
        let dist = self.distance();
        let d = below * dist / (dist * cp + below * sp);
        let h = self.heading();
        let world = self.world_px();
        self.center = [self.center[0] + h.sin() * d / world, self.center[1] - h.cos() * d / world];
    }

    pub fn world_px(&self) -> f64 {
        TILE_PIXELS * self.zoom.exp2() * self.pixel_ratio
    }

    /// Camera distance in pixels.
    pub fn distance(&self) -> f64 {
        0.5 * self.viewport[1] / (0.5 * self.fov).tan()
    }

    /// Column-major matrix from map px (relative to the centre) to clip.
    pub fn view_proj(&self) -> [f32; 16] {
        let d = self.distance();
        let (s, c) = self.bearing.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let (w, h) = (self.viewport[0], self.viewport[1]);
        // rx = c·x − s·y, ry = s·x + c·y; then x_c = rx, y_c = ry·cp,
        // z_c = d − ry·sp; clip = (x_c·2d/w, y_c·2d/h, ·, z_c).
        let kx = 2.0 * d / w;
        let ky = 2.0 * d / h;
        let m = [
            [c * kx, s * cp * ky, 0.0, -s * sp],
            [-s * kx, c * cp * ky, 0.0, -c * sp],
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, d],
        ];
        let mut out = [0f32; 16];
        for (col, v) in m.iter().enumerate() {
            for (row, x) in v.iter().enumerate() {
                out[col * 4 + row] = *x as f32;
            }
        }
        out
    }

    /// Clip w of a map point (relative to the centre); `distance()` at the centre.
    pub fn w_at(&self, p: [f64; 2]) -> f64 {
        let (s, c) = self.bearing.sin_cos();
        self.distance() - (s * p[0] + c * p[1]) * self.pitch.sin()
    }

    /// Screen pixel → map px relative to the centre, or None above the
    /// horizon (or beyond the far cut).
    pub fn unproject(&self, sx: f64, sy: f64) -> Option<[f64; 2]> {
        let d = self.distance();
        let (u, v) = (sx - 0.5 * self.viewport[0], sy - 0.5 * self.viewport[1]);
        let (sp, cp) = self.pitch.sin_cos();
        let den = d * cp + v * sp;
        if den <= 1e-6 {
            return None;
        }
        let ry = v * d / den;
        let rx = u * (d - ry * sp) / d;
        if d - ry * sp > FAR * d {
            return None;
        }
        let (s, c) = self.bearing.sin_cos();
        Some([c * rx + s * ry, -s * rx + c * ry])
    }

    /// Map px relative to the centre → screen pixel.
    pub fn project(&self, p: [f64; 2]) -> [f64; 2] {
        let d = self.distance();
        let (s, c) = self.bearing.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let rx = c * p[0] - s * p[1];
        let ry = s * p[0] + c * p[1];
        let z = d - ry * sp;
        [rx * d / z + 0.5 * self.viewport[0], ry * cp * d / z + 0.5 * self.viewport[1]]
    }

    /// `project` and `w_at` for the points of one tile, given in its units
    /// (map px `origin + p * scale`), with the trigonometry done once: up to
    /// the perspective divide, both are linear in the point.
    pub fn tile_projection(&self, origin: [f64; 2], scale: f64) -> TileProjection {
        let d = self.distance();
        let (s, c) = self.bearing.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        TileProjection {
            rx: [c * origin[0] - s * origin[1], c * scale, -s * scale],
            ry: [s * origin[0] + c * origin[1], s * scale, c * scale],
            d,
            sp,
            cp,
            half: [0.5 * self.viewport[0], 0.5 * self.viewport[1]],
        }
    }

    /// The visible part of the map plane, as a convex polygon in map px
    /// relative to the centre.
    pub fn visible_polygon(&self) -> Vec<[f64; 2]> {
        let (w, h) = (self.viewport[0], self.viewport[1]);
        let d = self.distance();
        let (sp, cp) = self.pitch.sin_cos();
        // The highest screen row that still hits the plane within FAR.
        let top = if sp > 0.0 {
            // z_c = d − ry·sp = FAR·d → ry = d(1−FAR)/sp; v = ry·cp·d/z_c.
            let ry = d * (1.0 - FAR) / sp;
            (ry * cp * d / (FAR * d) + 0.5 * h).max(0.0)
        } else {
            0.0
        };
        let corners = [(0.0, top), (w, top), (w, h), (0.0, h)];
        corners.iter().filter_map(|&(x, y)| self.unproject(x, y.min(h))).collect()
    }

    /// Tiles to draw: a descent through the data zooms that refines a tile
    /// while the next data zoom is still at or below the zoom wanted where it
    /// sits, which falls with distance in a pitched view.
    pub fn cover(&self, zooms: &[u8]) -> Vec<TileId> {
        let min_zoom = zooms[0];
        let poly = self.visible_polygon();
        if poly.len() < 3 {
            return Vec::new();
        }
        let world = self.world_px();
        let d = self.distance();
        let near_w = poly.iter().map(|&p| self.w_at(p)).fold(f64::MAX, f64::min).max(1.0);
        let mut out = Vec::new();
        let mut stack = Vec::new();
        let n0 = 1u32 << min_zoom;
        // Start from the min-zoom tiles overlapping the polygon's bounds.
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in &poly {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k] / world + self.center[k]);
                hi[k] = hi[k].max(p[k] / world + self.center[k]);
            }
        }
        let t = |v: f64| ((v * n0 as f64).floor().max(0.0) as u32).min(n0 - 1);
        for y in t(lo[1])..=t(hi[1]) {
            for x in t(lo[0])..=t(hi[0]) {
                stack.push(TileId::new(min_zoom, x, y));
            }
        }
        while let Some(tile) = stack.pop() {
            let n = (1u32 << tile.z) as f64;
            let size = world / n;
            let x0 = (tile.x as f64 / n - self.center[0]) * world;
            let y0 = (tile.y as f64 / n - self.center[1]) * world;
            let rect = [[x0, y0], [x0 + size, y0], [x0 + size, y0 + size], [x0, y0 + size]];
            if !convex_overlap(&rect, &poly) {
                continue;
            }
            // Zoom wanted at the tile's nearest point: the view's zoom less
            // how much farther than the centre that point is.
            // w is linear on the plane, so a rectangle's least is at a
            // corner; nothing nearer than the bottom of the screen shows.
            let w = rect.iter().map(|&p| self.w_at(p)).fold(f64::MAX, f64::min).max(near_w);
            let wanted = self.zoom - (w / d).log2();
            let next = zooms.iter().copied().find(|&z| z > tile.z);
            if let Some(next) = next.filter(|&n| n as f64 <= wanted.floor()) {
                let d = next - tile.z;
                for dy in 0..1 << d {
                    for dx in 0..1 << d {
                        stack.push(TileId::new(next, (tile.x << d) + dx, (tile.y << d) + dy));
                    }
                }
            } else {
                out.push(tile);
            }
        }
        out
    }
}

/// Separating-axis test between two convex polygons.
fn convex_overlap(a: &[[f64; 2]], b: &[[f64; 2]]) -> bool {
    for poly in [a, b] {
        for i in 0..poly.len() {
            let (p, q) = (poly[i], poly[(i + 1) % poly.len()]);
            let axis = [q[1] - p[1], p[0] - q[0]];
            let proj = |v: &[f64; 2]| v[0] * axis[0] + v[1] * axis[1];
            let (amin, amax) = a.iter().map(proj).fold((f64::MAX, f64::MIN), |m, v| (m.0.min(v), m.1.max(v)));
            let (bmin, bmax) = b.iter().map(proj).fold((f64::MAX, f64::MIN), |m, v| (m.0.min(v), m.1.max(v)));
            if amax < bmin || bmax < amin {
                return false;
            }
        }
    }
    true
}

/// See [`Camera::tile_projection`].
#[derive(Clone, Copy)]
pub struct TileProjection {
    rx: [f64; 3],
    ry: [f64; 3],
    d: f64,
    sp: f64,
    cp: f64,
    half: [f64; 2],
}

impl TileProjection {
    /// A tile point's clip w.
    pub fn w(&self, p: [f64; 2]) -> f64 {
        self.d - (self.ry[0] + self.ry[1] * p[0] + self.ry[2] * p[1]) * self.sp
    }

    /// The most screen px a tile unit spans anywhere in the box `b` (min
    /// x, min y, max x, max y) at least `near` from the camera (in clip w),
    /// in any direction.
    pub fn max_scale(&self, b: [f64; 4], near: f64) -> f64 {
        // On the map, rotated to the view (rx across, ry away), the
        // projection's Jacobian is [[d/z, rx·d·sp/z²], [0, cp·d²/z²]] with
        // z = d − ry·sp; each entry is largest where z is least and |rx|
        // most, which an affine function over a box is at a corner, and the
        // norm of a triangular matrix grows with its entries.
        let (mut z, mut rx) = (f64::MAX, 0.0f64);
        for p in [[b[0], b[1]], [b[2], b[1]], [b[0], b[3]], [b[2], b[3]]] {
            z = z.min(self.d - (self.ry[0] + self.ry[1] * p[0] + self.ry[2] * p[1]) * self.sp);
            rx = rx.max((self.rx[0] + self.rx[1] * p[0] + self.rx[2] * p[1]).abs());
        }
        let z = z.max(near);
        let (a, b, c) = (self.d / z, rx * self.d * self.sp / (z * z), self.cp * self.d * self.d / (z * z));
        let f2 = a * a + b * b + c * c;
        let det = a * c;
        let norm = (0.5 * (f2 + (f2 * f2 - 4.0 * det * det).max(0.0).sqrt())).sqrt();
        // Map px per tile unit.
        norm * self.rx[1].hypot(self.rx[2])
    }

    /// A tile point's screen pixel, and its clip w (see [`Camera::w_at`]).
    pub fn project_w(&self, p: [f64; 2]) -> ([f64; 2], f64) {
        let rx = self.rx[0] + self.rx[1] * p[0] + self.rx[2] * p[1];
        let ry = self.ry[0] + self.ry[1] * p[0] + self.ry[2] * p[1];
        let z = self.d - ry * self.sp;
        let k = self.d / z;
        ([rx * k + self.half[0], ry * self.cp * k + self.half[1]], z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_unproject_roundtrip() {
        let mut c = Camera::from_lon_lat(-84.56, 43.0, 14.0, [1280.0, 720.0]);
        c.bearing = 0.4;
        c.pitch = 0.8;
        for &(x, y) in &[(640.0, 360.0), (100.0, 700.0), (1200.0, 300.0)] {
            let p = c.unproject(x, y).unwrap();
            let s = c.project(p);
            assert!((s[0] - x).abs() < 1e-6 && (s[1] - y).abs() < 1e-6, "{s:?} vs {x},{y}");
        }
    }

    #[test]
    fn matrix_matches_project() {
        let mut c = Camera::from_lon_lat(-84.56, 43.0, 14.0, [1280.0, 720.0]);
        c.bearing = -0.7;
        c.pitch = 0.6;
        let m = c.view_proj();
        let p = [123.0, -456.0];
        let clip: Vec<f64> = (0..4).map(|r| m[r] as f64 * p[0] + m[4 + r] as f64 * p[1] + m[12 + r] as f64).collect();
        let s = c.project(p);
        let sx = (clip[0] / clip[3] * 0.5 + 0.5) * 1280.0;
        let sy = (clip[1] / clip[3] * 0.5 + 0.5) * 720.0;
        assert!((sx - s[0]).abs() < 1e-2 && (sy - s[1]).abs() < 1e-2, "{sx},{sy} vs {s:?}");
    }

    #[test]
    fn tile_projection_matches_project() {
        let mut c = Camera::from_lon_lat(-84.56, 43.0, 11.3, [1920.0, 1200.0]);
        c.bearing = 0.9;
        c.pitch = 0.95;
        let (origin, scale) = ([-3000.0, 1500.0], 0.37);
        let tp = c.tile_projection(origin, scale);
        for p in [[0.0, 0.0], [4000.0, 8000.0], [8191.0, 17.0]] {
            let m = [origin[0] + p[0] * scale, origin[1] + p[1] * scale];
            let (s, w) = tp.project_w(p);
            let t = c.project(m);
            assert!((s[0] - t[0]).abs() < 1e-6 && (s[1] - t[1]).abs() < 1e-6, "{s:?} vs {t:?}");
            assert!((w - c.w_at(m)).abs() < 1e-6 && (tp.w(p) - w).abs() < 1e-9);
        }
    }

    /// The bound on a box holds wherever in it, in any direction, measured
    /// by finite differences.
    #[test]
    fn max_scale_bounds_the_projection() {
        for (bearing, pitch) in [(0.0, 0.0), (0.3, 0.5), (-2.0, 1.0), (1.2, 1.05)] {
            let mut c = Camera::from_lon_lat(-84.56, 43.0, 12.0, [1920.0, 1200.0]);
            c.bearing = bearing;
            c.pitch = pitch;
            let tp = c.tile_projection([-2000.0, -6000.0], 0.5);
            let near = 0.2 * c.distance();
            let b = [1000.0, 2000.0, 6000.0, 9000.0];
            let bound = tp.max_scale(b, near);
            for i in 0..=8 {
                for j in 0..=8 {
                    let p = [b[0] + (b[2] - b[0]) * i as f64 / 8.0, b[1] + (b[3] - b[1]) * j as f64 / 8.0];
                    if tp.w(p) < near {
                        continue;
                    }
                    for k in 0..16 {
                        let a = k as f64 * std::f64::consts::PI / 8.0;
                        let e = 1e-3;
                        let (s0, _) = tp.project_w(p);
                        let (s1, _) = tp.project_w([p[0] + e * a.cos(), p[1] + e * a.sin()]);
                        let scale = ((s1[0] - s0[0]).powi(2) + (s1[1] - s0[1]).powi(2)).sqrt() / e;
                        assert!(scale <= bound * (1.0 + 1e-6), "{scale} > {bound} at {p:?} ({bearing}, {pitch})");
                    }
                }
            }
        }
    }
}
