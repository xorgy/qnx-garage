//! Test maps drawn as text, after OSRM's: each letter or digit on a
//! character grid is a node, `cell` metres from its neighbours across and
//! down, and everything else is decoration. Ways, tags and relations are
//! added by the nodes' names.
//!
//! ```text
//!     a-----b-----c
//!           |
//!           d
//! ```

use crate::pbf::{self, Kind, Node, Relation, Tags, Way};
use std::collections::BTreeMap;

/// Metres per degree of latitude, and of longitude at the equator.
const M_LAT: f64 = 110_574.0;
const M_LON: f64 = 111_320.0;

#[derive(Clone)]
pub struct Map {
    /// The top left cell, degrees.
    pub origin: [f64; 2],
    /// Metres per character, across and down.
    pub cell: f64,
    names: BTreeMap<char, i64>,
    nodes: Vec<Node>,
    ways: Vec<Way>,
    relations: Vec<Relation>,
    next: i64,
}

pub fn tags(t: &[(&str, &str)]) -> Tags {
    t.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

impl Map {
    /// Mid-Michigan, for US conventions: right-hand traffic, miles.
    pub const ORIGIN: [f64; 2] = [-84.40, 43.10];

    pub fn grid(cell: f64, text: &str) -> Self {
        Self::grid_at(Self::ORIGIN, cell, text)
    }

    /// A grid with its top left at `origin` (longitude, latitude).
    pub fn grid_at(origin: [f64; 2], cell: f64, text: &str) -> Self {
        let mut m = Map { origin, cell, names: BTreeMap::new(), nodes: Vec::new(), ways: Vec::new(), relations: Vec::new(), next: 1000 };
        // Common indentation doesn't count.
        let lines: Vec<&str> = text.lines().collect();
        let indent = lines.iter().filter(|l| !l.trim().is_empty()).map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
        let mut row = 0;
        let mut started = false;
        for line in lines {
            if !started && line.trim().is_empty() {
                continue;
            }
            started = true;
            for (col, ch) in line.chars().enumerate() {
                if col < indent || !ch.is_ascii_alphanumeric() {
                    continue;
                }
                assert!(!m.names.contains_key(&ch), "node {ch} drawn twice");
                let at = m.cell_at((col - indent) as f64, row as f64);
                m.add_node(ch, at);
            }
            row += 1;
        }
        m
    }

    fn id(&mut self) -> i64 {
        self.next += 1;
        self.next
    }

    /// Where the cell `col` across and `row` down is.
    pub fn cell_at(&self, col: f64, row: f64) -> [f64; 2] {
        let lat = self.origin[1] - row * self.cell / M_LAT;
        [self.origin[0] + col * self.cell / (M_LON * self.origin[1].to_radians().cos()), lat]
    }

    fn add_node(&mut self, name: char, at: [f64; 2]) {
        let id = self.id();
        self.names.insert(name, id);
        self.nodes.push(Node { id, at, tags: Vec::new() });
    }

    /// A named node off the grid.
    pub fn node(&mut self, name: char, at: [f64; 2]) -> &mut Self {
        assert!(!self.names.contains_key(&name), "node {name} exists");
        self.add_node(name, at);
        self
    }

    fn node_mut(&mut self, name: char) -> &mut Node {
        let id = self.names[&name];
        self.nodes.iter_mut().find(|n| n.id == id).unwrap()
    }

    /// A named node moved `east` and `north` metres, as a road drawn by
    /// hand wanders.
    pub fn nudge(&mut self, name: char, east: f64, north: f64) -> &mut Self {
        let at = self.ll(name);
        let to = self.offset(at, east, north);
        self.node_mut(name).at = to;
        self
    }

    /// The OSM id of a named node.
    pub fn node_id(&self, name: char) -> i64 {
        *self.names.get(&name).unwrap_or_else(|| panic!("no node {name}"))
    }

    /// Adds tags to a named node.
    pub fn tag(&mut self, name: char, t: &[(&str, &str)]) -> &mut Self {
        self.node_mut(name).tags.extend(tags(t));
        self
    }

    /// A tagged node on no way.
    pub fn point(&mut self, at: [f64; 2], t: &[(&str, &str)]) -> i64 {
        let id = self.id();
        self.nodes.push(Node { id, at, tags: tags(t) });
        id
    }

    /// A tagged node on no way, `east` and `north` metres from a named
    /// node.
    pub fn point_near(&mut self, name: char, east: f64, north: f64, t: &[(&str, &str)]) -> i64 {
        let at = self.offset(self.ll(name), east, north);
        self.point(at, t)
    }

    /// `at` moved metres east and north.
    pub fn offset(&self, at: [f64; 2], east: f64, north: f64) -> [f64; 2] {
        [at[0] + east / (M_LON * at[1].to_radians().cos()), at[1] + north / M_LAT]
    }

    /// A way through the named nodes in order; returns its id.
    pub fn way(&mut self, path: &str, t: &[(&str, &str)]) -> i64 {
        let refs: Vec<i64> = path.chars().filter(|c| !c.is_whitespace()).map(|c| self.node_id(c)).collect();
        assert!(refs.len() >= 2, "way {path} needs two nodes");
        let id = self.id();
        self.ways.push(Way { id, refs, tags: tags(t) });
        id
    }

    /// A way through new nodes at `points`; a repeated first point closes
    /// it.
    pub fn way_at(&mut self, points: &[[f64; 2]], t: &[(&str, &str)]) -> i64 {
        let mut refs = Vec::new();
        for (i, &p) in points.iter().enumerate() {
            if i > 0 && i == points.len() - 1 && p == points[0] {
                refs.push(refs[0]);
                continue;
            }
            let id = self.id();
            self.nodes.push(Node { id, at: p, tags: Vec::new() });
            refs.push(id);
        }
        let id = self.id();
        self.ways.push(Way { id, refs, tags: tags(t) });
        id
    }

    /// A closed rectangle `w` by `h` metres around `center`, as a way.
    pub fn area(&mut self, center: [f64; 2], w: f64, h: f64, t: &[(&str, &str)]) -> i64 {
        let c = |e: f64, n: f64| self.offset(center, e, n);
        let ring = [c(-w / 2.0, -h / 2.0), c(w / 2.0, -h / 2.0), c(w / 2.0, h / 2.0), c(-w / 2.0, h / 2.0), c(-w / 2.0, -h / 2.0)];
        self.way_at(&ring, t)
    }

    /// Adds tags to a way.
    pub fn tag_way(&mut self, way: i64, t: &[(&str, &str)]) -> &mut Self {
        self.ways.iter_mut().find(|w| w.id == way).expect("no such way").tags.extend(tags(t));
        self
    }

    pub fn relation(&mut self, members: &[(Kind, i64, &str)], t: &[(&str, &str)]) -> i64 {
        let id = self.id();
        self.relations.push(Relation { id, members: members.iter().map(|&(k, i, r)| (k, i, r.to_owned())).collect(), tags: tags(t) });
        id
    }

    /// A turn restriction (`no_left_turn`, `only_straight_on`...) from a
    /// way, at a node, onto a way.
    pub fn restriction(&mut self, kind: &str, from: i64, via: char, to: i64) -> i64 {
        let via = self.node_id(via);
        self.relation(&[(Kind::Way, from, "from"), (Kind::Node, via, "via"), (Kind::Way, to, "to")], &[("type", "restriction"), ("restriction", kind)])
    }

    /// A restriction with a way as its via.
    pub fn restriction_via_way(&mut self, kind: &str, from: i64, via: i64, to: i64) -> i64 {
        self.relation(&[(Kind::Way, from, "from"), (Kind::Way, via, "via"), (Kind::Way, to, "to")], &[("type", "restriction"), ("restriction", kind)])
    }

    /// A named node's position, degrees.
    pub fn ll(&self, name: char) -> [f64; 2] {
        let id = self.node_id(name);
        self.nodes.iter().find(|n| n.id == id).unwrap().at
    }

    /// A named node's position, 1e-7 degrees.
    pub fn e7(&self, name: char) -> [i32; 2] {
        e7(self.ll(name))
    }

    /// `t` of the way from one named node to another.
    pub fn between(&self, a: char, b: char, t: f64) -> [f64; 2] {
        let (a, b) = (self.ll(a), self.ll(b));
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    }

    /// The compass heading from one named node to another, degrees.
    pub fn heading(&self, a: char, b: char) -> f64 {
        heading(self.ll(a), self.ll(b))
    }

    /// An unnamed, untagged node; returns its id.
    pub fn node_at(&mut self, at: [f64; 2]) -> i64 {
        self.point(at, &[])
    }

    /// A way through nodes by id; returns its id.
    pub fn way_ids(&mut self, refs: &[i64], t: &[(&str, &str)]) -> i64 {
        let id = self.id();
        self.ways.push(Way { id, refs: refs.to_vec(), tags: tags(t) });
        id
    }

    /// The map as a PBF file's bytes.
    pub fn pbf(&self) -> Vec<u8> {
        pbf::write(&self.nodes, &self.ways, &self.relations)
    }
}

pub fn e7(ll: [f64; 2]) -> [i32; 2] {
    [(ll[0] * 1e7).round() as i32, (ll[1] * 1e7).round() as i32]
}

pub fn degrees(c: [i32; 2]) -> [f64; 2] {
    [c[0] as f64 * 1e-7, c[1] as f64 * 1e-7]
}

/// Metres between two positions in degrees (equirectangular).
pub fn meters(a: [f64; 2], b: [f64; 2]) -> f64 {
    let lat = ((a[1] + b[1]) * 0.5).to_radians();
    ((b[0] - a[0]) * M_LON * lat.cos()).hypot((b[1] - a[1]) * M_LAT)
}

/// Compass heading from `a` to `b`, degrees.
pub fn heading(a: [f64; 2], b: [f64; 2]) -> f64 {
    let lat = ((a[1] + b[1]) * 0.5).to_radians();
    let (e, n) = ((b[0] - a[0]) * M_LON * lat.cos(), (b[1] - a[1]) * M_LAT);
    e.atan2(n).to_degrees().rem_euclid(360.0)
}
