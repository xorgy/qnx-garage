//! Whose roads they are: the state (province, prefecture) or country each
//! point lies in, as its ISO 3166 code ("US-MI", "CA-QC", "JP-13", "JP"),
//! from the admin boundaries a ROSM holds.
//!
//! Points are looked up by grid cell: a cell no boundary crosses is in one
//! area or none, and answers for all its points; only cells a boundary
//! crosses test points against the outlines.

use crate::rosm::Rosm;
use rayon::prelude::*;
use std::collections::HashMap;

/// Degrees a side of a grid cell, in 1e-7.
const CELL: i32 = 500_000;

/// An area's outline: its edges, sorted into horizontal bands so a test
/// looks only at the few that cross its band.
pub(crate) struct Area {
    code: u16,
    pub(crate) bbox: [i32; 4],
    edges: Vec<[i32; 4]>,
    band: f64,
    bands: Vec<Vec<u32>>,
}

impl Area {
    pub(crate) fn new(code: u16, rings: &[Vec<[i32; 2]>]) -> Self {
        let mut bbox = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
        let mut edges = Vec::new();
        // Rings come closed implicitly, the last point back to the first.
        for ring in rings {
            for (i, &a) in ring.iter().enumerate() {
                let b = ring[(i + 1) % ring.len()];
                bbox = [bbox[0].min(a[0]), bbox[1].min(a[1]), bbox[2].max(a[0]), bbox[3].max(a[1])];
                if a != b {
                    edges.push([a[0], a[1], b[0], b[1]]);
                }
            }
        }
        let n = (edges.len() / 8).clamp(1, 4096);
        let band = ((bbox[3] as f64 - bbox[1] as f64) / n as f64).max(1.0);
        let mut bands = vec![Vec::new(); n];
        for (i, e) in edges.iter().enumerate() {
            let (lo, hi) = (e[1].min(e[3]), e[1].max(e[3]));
            let (b0, b1) = (Self::band_of(bbox, band, n, lo), Self::band_of(bbox, band, n, hi));
            for b in &mut bands[b0..=b1] {
                b.push(i as u32);
            }
        }
        Area { code, bbox, edges, band, bands }
    }

    fn band_of(bbox: [i32; 4], band: f64, n: usize, y: i32) -> usize {
        (((y as f64 - bbox[1] as f64) / band).floor().max(0.0) as usize).min(n - 1)
    }

    pub(crate) fn contains(&self, p: [i32; 2]) -> bool {
        if p[0] < self.bbox[0] || p[0] > self.bbox[2] || p[1] < self.bbox[1] || p[1] > self.bbox[3] {
            return false;
        }
        let mut inside = false;
        for &i in &self.bands[Self::band_of(self.bbox, self.band, self.bands.len(), p[1])] {
            let e = self.edges[i as usize];
            let (ax, ay, bx, by) = (e[0] as f64, e[1] as f64, e[2] as f64, e[3] as f64);
            let (px, py) = (p[0] as f64, p[1] as f64);
            if (ay > py) != (by > py) && px < ax + (py - ay) / (by - ay) * (bx - ax) {
                inside = !inside;
            }
        }
        inside
    }

    /// Whether any of its edges passes through a box.
    fn crosses(&self, b: [i32; 4]) -> bool {
        let n = self.bands.len();
        let (b0, b1) = (Self::band_of(self.bbox, self.band, n, b[1]), Self::band_of(self.bbox, self.band, n, b[3]));
        self.bands[b0..=b1].iter().flatten().any(|&i| segment_meets_box(self.edges[i as usize], b))
    }
}

/// Whether a segment meets an axis-aligned box (Liang–Barsky clipping).
fn segment_meets_box(e: [i32; 4], b: [i32; 4]) -> bool {
    let (x0, y0) = (e[0] as f64, e[1] as f64);
    let (dx, dy) = (e[2] as f64 - x0, e[3] as f64 - y0);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [(-dx, x0 - b[0] as f64), (dx, b[2] as f64 - x0), (-dy, y0 - b[1] as f64), (dy, b[3] as f64 - y0)] {
        if p == 0.0 {
            if q < 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

/// A boundary relation's rings, where they close: an outline cut off by
/// a subset's edge isn't one.
pub(crate) fn outline(rosm: &Rosm, rel: &crate::rosm::Relation) -> Option<Vec<Vec<[i32; 2]>>> {
    let members = &rosm.members[rel.members[0] as usize..rel.members[1] as usize];
    let ways: Vec<&[[i32; 2]]> = members
        .iter()
        .filter(|m| matches!(rosm.str(m.role), "outer" | "inner" | ""))
        .map(|m| rosm.way_coords(&rosm.ways[m.way as usize]))
        .collect();
    let (rings, open) = crate::geom::assemble(&ways);
    (!rings.is_empty() && open.is_empty()).then_some(rings)
}

/// A cell's answer: the area wholly about it, or those its points must be
/// tested against, most specific first.
enum Cell {
    Within(u16),
    Test(Vec<u32>),
}

#[derive(Default)]
pub struct Jurisdictions {
    /// Codes, by number less one: number 0 is none.
    pub codes: Vec<String>,
    areas: Vec<Area>,
    grid: HashMap<(i32, i32), Vec<u32>>,
}

fn cell_of(p: [i32; 2]) -> (i32, i32) {
    (p[0].div_euclid(CELL), p[1].div_euclid(CELL))
}

/// The areas each grid cell's box meets, in their order.
fn grid_of(areas: &[Area]) -> HashMap<(i32, i32), Vec<u32>> {
    let mut grid: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
    for (i, a) in areas.iter().enumerate() {
        let (c0, c1) = (cell_of([a.bbox[0], a.bbox[1]]), cell_of([a.bbox[2], a.bbox[3]]));
        for x in c0.0..=c1.0 {
            for y in c0.1..=c1.1 {
                grid.entry((x, y)).or_default().push(i as u32);
            }
        }
    }
    grid
}

impl Jurisdictions {
    /// States and countries with whole outlines and ISO 3166 codes; a
    /// state's code is preferred to its country's where both are there.
    pub fn build(rosm: &Rosm) -> Self {
        // Level, code, rings.
        type Found = (u8, String, Vec<Vec<[i32; 2]>>);
        let found: Vec<Found> = rosm
            .relations
            .par_iter()
            .filter_map(|rel| {
                let t = rosm.tag_slice(rel.tags);
                if !t.is("boundary", "administrative") {
                    return None;
                }
                let level: u8 = t.get("admin_level")?.parse().ok()?;
                // Hong Kong and Macau are level 3 ("CN-HK"), inside China's
                // outline.
                let code = match level {
                    2 => t.get("ISO3166-1").or(t.get("ISO3166-1:alpha2"))?,
                    3 | 4 => t.get("ISO3166-2")?,
                    _ => return None,
                };
                if !code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') || code.is_empty() {
                    return None;
                }
                Some((level, code.to_uppercase(), outline(rosm, rel)?))
            })
            .collect();
        let mut found = found;
        // States first, so a point in one finds it before its country.
        found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        found.truncate(u16::MAX as usize);
        let codes: Vec<String> = found.iter().map(|f| f.1.clone()).collect();
        let areas: Vec<Area> = found.par_iter().enumerate().map(|(i, f)| Area::new(i as u16 + 1, &f.2)).collect();
        let grid = grid_of(&areas);
        Jurisdictions { codes, areas, grid }
    }

    /// Only its countries, and the subdivisions that are their own (Hong
    /// Kong's), for looking up points one at a time.
    pub fn countries(self) -> Self {
        let own = |code: &str| {
            let country = annaiki_format::conventions::country(code);
            country == code || !code.starts_with(country)
        };
        let areas: Vec<Area> = self.areas.into_iter().filter(|a| own(&self.codes[a.code as usize - 1])).collect();
        let grid = grid_of(&areas);
        Jurisdictions { codes: self.codes, areas, grid }
    }

    /// One point's jurisdiction code, or "".
    pub fn at(&self, p: [i32; 2]) -> &str {
        let found = self.grid.get(&cell_of(p)).and_then(|c| c.iter().map(|&a| &self.areas[a as usize]).find(|a| a.contains(p)));
        found.map_or("", |a| &self.codes[a.code as usize - 1])
    }

    /// Each point's jurisdiction: its code's number (1-based), or 0.
    pub fn assign(&self, points: &[[i32; 2]]) -> Vec<u16> {
        let mut cells: Vec<(i32, i32)> = points.par_iter().map(|&p| cell_of(p)).collect();
        cells.par_sort_unstable();
        cells.dedup();
        let answers: HashMap<(i32, i32), Cell> = cells
            .into_par_iter()
            .filter_map(|c| {
                let candidates = self.grid.get(&c)?;
                let b = [c.0 * CELL, c.1 * CELL, c.0 * CELL + CELL, c.1 * CELL + CELL];
                let mut test = Vec::new();
                for &a in candidates {
                    let area = &self.areas[a as usize];
                    if area.crosses(b) {
                        test.push(a);
                    } else if area.contains([b[0] + CELL / 2, b[1] + CELL / 2]) {
                        // Wholly inside it: the answer, unless a more
                        // specific area might hold some of the cell.
                        if test.is_empty() {
                            return Some((c, Cell::Within(area.code)));
                        }
                        test.push(a);
                        break;
                    }
                }
                (!test.is_empty()).then_some((c, Cell::Test(test)))
            })
            .collect();
        points
            .par_iter()
            .map(|&p| match answers.get(&cell_of(p)) {
                Some(Cell::Within(code)) => *code,
                Some(Cell::Test(areas)) => {
                    areas.iter().map(|&a| &self.areas[a as usize]).find(|a| a.contains(p)).map_or(0, |a| a.code)
                }
                None => 0,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square whose ring begins halfway up its right side, as assembled
    /// rings are given, without the first point again at the end.
    /// Points across its height are inside it, the band its closing edge
    /// spans too.
    #[test]
    fn rings_close_on_themselves() {
        let ring = vec![[10, 5], [10, 10], [0, 10], [0, 0], [10, 0]];
        let a = Area::new(1, &[ring]);
        for y in [1, 4, 6, 9] {
            assert!(a.contains([5, y]), "(5, {y})");
        }
        assert!(!a.contains([11, 2]));
    }

    #[test]
    fn segment_and_box() {
        let b = [0, 0, 10, 10];
        assert!(segment_meets_box([-5, 5, 15, 5], b));
        assert!(segment_meets_box([2, 2, 3, 3], b));
        assert!(!segment_meets_box([-5, 11, 15, 11], b));
        assert!(!segment_meets_box([-5, 0, 0, -5], [1, 1, 10, 10]));
    }

    #[test]
    fn area_with_hole() {
        let outer = vec![[0, 0], [100, 0], [100, 100], [0, 100], [0, 0]];
        let hole = vec![[40, 40], [60, 40], [60, 60], [40, 60], [40, 40]];
        let a = Area::new(1, &[outer, hole]);
        assert!(a.contains([10, 10]) && !a.contains([50, 50]) && !a.contains([150, 50]));
        assert!(a.crosses([35, 35, 45, 45]) && !a.crosses([10, 10, 20, 20]));
    }

    /// A territory inside its country's outline is found first, and alone
    /// once states are left out.
    #[test]
    fn territories_within_countries() {
        let square = |x0: i32, y0: i32, x1: i32, y1: i32| vec![vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]];
        let found = [
            ("CN-GD", square(0, 0, 4_000_000, 4_000_000)),
            ("CN-HK", square(5_000_000, 0, 6_000_000, 1_000_000)),
            ("CN", square(0, 0, 10_000_000, 10_000_000)),
        ];
        let codes = found.iter().map(|f| f.0.to_owned()).collect();
        let areas: Vec<Area> = found.iter().enumerate().map(|(i, f)| Area::new(i as u16 + 1, &f.1)).collect();
        let all = Jurisdictions { codes, grid: grid_of(&areas), areas };
        assert_eq!(all.at([1_000_000, 1_000_000]), "CN-GD");
        let countries = all.countries();
        assert_eq!(countries.at([1_000_000, 1_000_000]), "CN");
        assert_eq!(countries.at([5_500_000, 500_000]), "CN-HK");
        assert_eq!(countries.at([20_000_000, 500_000]), "");
    }
}
