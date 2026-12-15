//! Where an ingest keeps data: a box, or a polygon as Osmosis and Geofabrik
//! write them (`.poly`), and a margin about it.
//!
//! Nodes are tested by the cell of a grid over the region they fall in:
//! one wholly inside, or wholly outside and beyond the margin, answers at
//! once; only cells near an edge test the polygon itself.

use crate::ingest::Bbox;

/// Degrees a side of a grid cell.
const CELL: f64 = 0.1;

const OUT: u8 = 0;
const IN: u8 = 1;
const EDGE: u8 = 2;

pub struct Region {
    /// Rings, degrees, filled even-odd (so a hole is any ring inside
    /// another).
    rings: Vec<Vec<[f64; 2]>>,
    margin: f64,
    origin: [f64; 2],
    cols: usize,
    rows: usize,
    cells: Vec<u8>,
    /// For a box, the box: a subset's, recorded as the ROSM's; and the
    /// box grown by the margin, square-cornered.
    pub bbox: Option<Bbox>,
    grown: Option<[f64; 4]>,
}

/// Distance in degrees from `p` to the segment `a`–`b`.
fn to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - a[0] - dx * t).hypot(p[1] - a[1] - dy * t)
}

impl Region {
    /// A box, `margin` degrees about it.
    pub fn rect(b: Bbox, margin: f64) -> Self {
        let d = |v: i32| v as f64 * 1e-7;
        let (x0, y0, x1, y1) = (d(b.min[0]), d(b.min[1]), d(b.max[0]), d(b.max[1]));
        let mut r = Self::new(vec![vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]], margin);
        r.bbox = Some(b);
        r.grown = Some([x0 - margin, y0 - margin, x1 + margin, y1 + margin]);
        r
    }

    /// A polygon file's region, `margin` degrees about it: a name line,
    /// then sections of "lon lat" lines, each ended by END ('!' before a
    /// section's name makes it a hole), and a last END.
    pub fn poly(text: &str, margin: f64) -> Option<Self> {
        let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty()).skip(1);
        let mut rings = Vec::new();
        while let Some(head) = lines.next() {
            if head == "END" {
                break;
            }
            let mut ring = Vec::new();
            for l in lines.by_ref() {
                if l == "END" {
                    break;
                }
                let mut v = l.split_whitespace().map(|p| p.parse::<f64>());
                ring.push([v.next()?.ok()?, v.next()?.ok()?]);
            }
            if ring.len() >= 3 {
                rings.push(ring);
            }
        }
        (!rings.is_empty()).then(|| Self::new(rings, margin))
    }

    fn new(rings: Vec<Vec<[f64; 2]>>, margin: f64) -> Self {
        let lo = rings.iter().flatten().fold([f64::MAX; 2], |a, p| [a[0].min(p[0]), a[1].min(p[1])]);
        let hi = rings.iter().flatten().fold([f64::MIN; 2], |a, p| [a[0].max(p[0]), a[1].max(p[1])]);
        let origin = [lo[0] - margin - CELL, lo[1] - margin - CELL];
        let cols = ((hi[0] - origin[0] + margin + CELL) / CELL).ceil() as usize + 1;
        let rows = ((hi[1] - origin[1] + margin + CELL) / CELL).ceil() as usize + 1;
        let mut r = Region { rings, margin, origin, cols, rows, cells: Vec::new(), bbox: None, grown: None };
        // A cell is clear of the edges when its middle is further from all
        // of them than the margin and half its diagonal.
        let reach = margin + CELL * std::f64::consts::FRAC_1_SQRT_2;
        let cells = {
            use rayon::prelude::*;
            (0..rows * cols)
                .into_par_iter()
                .map(|k| {
                    let c = [origin[0] + ((k % cols) as f64 + 0.5) * CELL, origin[1] + ((k / cols) as f64 + 0.5) * CELL];
                    if r.edge_distance(c) <= reach {
                        EDGE
                    } else if r.inside(c) {
                        IN
                    } else {
                        OUT
                    }
                })
                .collect()
        };
        r.cells = cells;
        r
    }

    /// Within the rings, even-odd.
    fn inside(&self, p: [f64; 2]) -> bool {
        let mut inside = false;
        for ring in &self.rings {
            let n = ring.len();
            for i in 0..n {
                let (a, b) = (ring[i], ring[(i + 1) % n]);
                if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
                    inside = !inside;
                }
            }
        }
        inside
    }

    fn edge_distance(&self, p: [f64; 2]) -> f64 {
        let mut d = f64::INFINITY;
        for ring in &self.rings {
            let n = ring.len();
            for i in 0..n {
                d = d.min(to_segment(p, ring[i], ring[(i + 1) % n]));
            }
        }
        d
    }

    fn cell(&self, p: [f64; 2]) -> u8 {
        let (x, y) = ((p[0] - self.origin[0]) / CELL, (p[1] - self.origin[1]) / CELL);
        if x < 0.0 || y < 0.0 || x >= self.cols as f64 || y >= self.rows as f64 {
            return OUT;
        }
        self.cells[y as usize * self.cols + x as usize]
    }

    /// The rings, 1e-7 degrees.
    pub fn rings_e7(&self) -> Vec<Vec<[i32; 2]>> {
        self.rings.iter().map(|r| r.iter().map(|p| [(p[0] * 1e7).round() as i32, (p[1] * 1e7).round() as i32]).collect()).collect()
    }

    /// Within the region itself (1e-7 degrees).
    pub fn contains(&self, c: [i32; 2]) -> bool {
        let p = [c[0] as f64 * 1e-7, c[1] as f64 * 1e-7];
        match self.cell(p) {
            IN => true,
            OUT => false,
            _ => self.inside(p),
        }
    }

    /// Within the region or its margin.
    pub fn near(&self, c: [i32; 2]) -> bool {
        let p = [c[0] as f64 * 1e-7, c[1] as f64 * 1e-7];
        if let Some(g) = self.grown {
            return p[0] >= g[0] && p[0] <= g[2] && p[1] >= g[1] && p[1] <= g[3];
        }
        match self.cell(p) {
            IN => true,
            OUT => false,
            _ => self.inside(p) || self.edge_distance(p) <= self.margin,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POLY: &str = "test\n1\n  0 0\n  10 0\n  10 10\n  0 10\nEND\n!2\n  4 4\n  6 4\n  6 6\n  4 6\nEND\nEND\n";

    fn e7(x: f64, y: f64) -> [i32; 2] {
        [(x * 1e7) as i32, (y * 1e7) as i32]
    }

    /// A square with a square hole, half a degree's margin.
    /// Inside but for the hole; the margin reaches half a degree out, and
    /// half a degree into the hole.
    #[test]
    fn polygon_with_hole() {
        let r = Region::poly(POLY, 0.5).unwrap();
        assert!(r.contains(e7(2.0, 2.0)) && r.contains(e7(9.95, 5.0)));
        assert!(!r.contains(e7(5.0, 5.0)) && !r.contains(e7(10.3, 5.0)));
        assert!(r.near(e7(10.3, 5.0)) && r.near(e7(5.0, 4.3)));
        assert!(!r.near(e7(10.7, 5.0)) && !r.near(e7(5.0, 5.0)) && !r.near(e7(-40.0, 5.0)));
    }

    /// A box.
    /// What's in the box is, and its margin is the box grown, corners and
    /// all.
    #[test]
    fn rect() {
        let r = Region::rect(Bbox::parse("-84.95,42.62,-84.25,43.20").unwrap(), 0.15);
        assert!(r.contains(e7(-84.5, 43.0)) && !r.contains(e7(-84.2, 43.0)));
        assert!(r.near(e7(-84.2, 43.0)) && !r.near(e7(-84.0, 43.0)));
        assert!(r.near(e7(-84.12, 43.33)));
        assert!(r.bbox.is_some());
    }
}
