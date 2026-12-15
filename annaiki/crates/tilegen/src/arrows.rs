//! Lane-use arrows for the atlas, as signed distance fields.
//!
//! Each arrow is a shaft of constant width up from the bottom middle of its
//! box, bending through its turn on a circular arc, then a head: the shapes
//! of the MUTCD's lane-use control arrows (R3-8). The field is computed
//! from the shapes exactly (distance to the shaft's centre line less its
//! half width, cut flat at the box's bottom, and to the head's triangle), so
//! where the head meets the shaft there's no seam, and arrows drawn over one
//! another for a lane with two (through and right, say) join cleanly too.

use crate::text::{Field, SPREAD};
use annaiki_format::signs::*;

/// Proportions of the box's side.
const HALF_WIDTH: f32 = 0.075;
const HEAD_HALF_WIDTH: f32 = 0.20;
const HEAD_LENGTH: f32 = 0.30;

type P = [f32; 2];

fn rot(d: P, degrees: f32) -> P {
    // Clockwise on screen, y down.
    let (s, c) = degrees.to_radians().sin_cos();
    [d[0] * c - d[1] * s, d[0] * s + d[1] * c]
}

/// An arrow's centre line and its head's base and direction.
fn shape(kind: u8) -> (Vec<P>, P, P) {
    let turn = arrow_angle(kind);
    // How far up the shaft runs before bending, the bend's radius, and the
    // straight after it, by how sharp the turn is.
    let (start_x, bend_at, radius, after) = match turn.abs() as u32 {
        0 => (0.5, HEAD_LENGTH, 0.0, 0.0),
        45 => (0.5, 0.62, 0.25, 0.04),
        90 => (0.5, 0.66, 0.20, 0.0),
        135 => (0.5, 0.60, 0.15, 0.02),
        _ => (if turn < 0.0 { 0.62 } else { 0.38 }, 0.45, 0.17, 0.05),
    };
    let mut line = vec![[start_x, 1.0], [start_x, bend_at]];
    let mut dir: P = [0.0, -1.0];
    if turn != 0.0 {
        let side = if turn > 0.0 { 90.0 } else { -90.0 };
        let to_center = rot(dir, side);
        let center = [start_x + to_center[0] * radius, bend_at + to_center[1] * radius];
        let from = [-to_center[0], -to_center[1]];
        let steps = (turn.abs() / 5.0).ceil() as usize;
        for k in 1..=steps {
            let a = turn * k as f32 / steps as f32;
            let r = rot(from, a);
            line.push([center[0] + r[0] * radius, center[1] + r[1] * radius]);
        }
        dir = rot(dir, turn);
        let end = *line.last().unwrap();
        line.push([end[0] + dir[0] * after, end[1] + dir[1] * after]);
    }
    let base = *line.last().unwrap();
    (line, base, dir)
}

fn segment_distance(p: P, a: P, b: P) -> f32 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let len2 = d[0] * d[0] + d[1] * d[1];
    let t = if len2 > 0.0 { (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
    ((p[0] - a[0] - d[0] * t).powi(2) + (p[1] - a[1] - d[1] * t).powi(2)).sqrt()
}

/// Signed distance to a triangle, negative inside.
fn triangle(p: P, t: [P; 3]) -> f32 {
    let d = (0..3).map(|i| segment_distance(p, t[i], t[(i + 1) % 3])).fold(f32::MAX, f32::min);
    let cross = |a: P, b: P, c: P| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let s = [cross(t[0], t[1], p), cross(t[1], t[2], p), cross(t[2], t[0], p)];
    let inside = s.iter().all(|&v| v >= 0.0) || s.iter().all(|&v| v <= 0.0);
    if inside { -d } else { d }
}

pub fn field(kind: u8) -> Field {
    let (line, base, dir) = shape(kind);
    let px = SHIELD_PX;
    let side = rot(dir, 90.0);
    let tip = [base[0] + dir[0] * HEAD_LENGTH, base[1] + dir[1] * HEAD_LENGTH];
    let head = [
        tip,
        [base[0] + side[0] * HEAD_HALF_WIDTH, base[1] + side[1] * HEAD_HALF_WIDTH],
        [base[0] - side[0] * HEAD_HALF_WIDTH, base[1] - side[1] * HEAD_HALF_WIDTH],
    ];
    let mut lo = [f32::MAX; 2];
    let mut hi = [f32::MIN; 2];
    for p in line.iter().chain(head.iter()) {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k] * px);
            hi[k] = hi[k].max(p[k] * px);
        }
    }
    let margin = HALF_WIDTH * px + SPREAD;
    let x0 = (lo[0] - margin).floor();
    let y0 = (lo[1] - margin).floor();
    let w = ((hi[0] + margin).ceil() - x0) as u32;
    let h = ((hi[1] + margin).ceil() - y0) as u32;
    let mut out = vec![0u8; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let p = [(x0 + x as f32 + 0.5) / px, (y0 + y as f32 + 0.5) / px];
            let shaft = line.windows(2).map(|s| segment_distance(p, s[0], s[1])).fold(f32::MAX, f32::min) - HALF_WIDTH;
            // Cut flat where it starts, at the box's bottom.
            let shaft = shaft.max(p[1] - 1.0);
            let d = shaft.min(triangle(p, head)) * px;
            out[(y * w + x) as usize] = ((0.5 - d / (2.0 * SPREAD)).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    (w, h, [x0 as i16, y0 as i16], out)
}

/// Every arrow's field, by atlas glyph.
pub fn fields() -> Vec<(u16, Field)> {
    (0..ARROW_COUNT).map(|k| (arrow_glyph_id(k), field(k))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every arrow stays about inside its box, and its head points its way.
    #[test]
    fn shapes() {
        for k in 0..ARROW_COUNT {
            let (line, base, dir) = shape(k);
            for p in line.iter().chain(std::iter::once(&base)) {
                assert!((-0.05..=1.05).contains(&p[0]) && (-0.05..=1.0001).contains(&p[1]), "arrow {k}: {p:?}");
            }
            let heading = dir[0].atan2(-dir[1]).to_degrees();
            let want = arrow_angle(k);
            let diff = ((heading - want + 540.0) % 360.0 - 180.0).abs();
            assert!(diff < 1.0 || (want.abs() == 180.0 && diff > 179.0), "arrow {k} heads {heading}");
        }
    }
}

#[cfg(test)]
mod dump {
    /// `ANNAIKI_ARROWS=dir cargo test dump_arrows`: each field as a PGM.
    #[test]
    fn dump_arrows() {
        let Some(dir) = std::env::var_os("ANNAIKI_ARROWS") else { return };
        for k in 0..super::ARROW_COUNT {
            let (w, h, off, px) = super::field(k);
            let mut out = format!("P5\n# offset {} {}\n{w} {h}\n255\n", off[0], off[1]).into_bytes();
            out.extend(px);
            std::fs::write(std::path::Path::new(&dir).join(format!("arrow{k}.pgm")), out).unwrap();
        }
    }
}
