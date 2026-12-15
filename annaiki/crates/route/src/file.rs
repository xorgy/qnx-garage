//! The routing file (`.akr`, beside an archive): a pod file of sections,
//! read in place.
//!
//! The network:
//! - `meta` ([`Meta`]).
//! - `vertices` ([`Vertex`]): junctions, dead ends and closed barriers,
//!   numbered so that every cell is a range of them.
//! - `edges` ([`Edge`]): the roads between them, ordered by their first
//!   vertex (`efirst` gives each vertex's first, then the count), and
//!   `byto`/`tofirst`, the edges by their second vertex.
//! - `points`: each edge's line between its vertices (see
//!   [`encode_points`]), starting at its `points` word and ending where the
//!   next edge's starts.
//! - Segments, the search's nodes, are edges driven one way: segment
//!   `2e` drives edge `e` forward, `2e + 1` backward. Segments from
//!   `2 * edges` on are copies of others (`copies` holds each one's
//!   original, ascending), carrying a turn restriction over a via way.
//! - `headings` (`[u8; 2]` per segment): the heading a segment leaves its
//!   first vertex at and reaches its last with, in 256ths of a turn
//!   clockwise from north.
//! - Turns are every move from a segment onto one leaving the vertex it
//!   reaches that [`turn_allowed`] allows, less those in `forbid`, plus
//!   those in `extra` (each `[from, to]`, ascending; `forbidto` and
//!   `extrato` hold the same pairs as `[to, from]`, ascending). A copy's
//!   turns are only its `extra` ones.
//!
//! The overlay, for each level `l` from 1:
//! - `cells{l}`: the first vertex of each cell, then the vertex count.
//! - `entf{l}`/`ent{l}`, `extf{l}`/`ext{l}`: each cell's entries (segments
//!   reaching a vertex in it from one outside) and exits (segments leaving
//!   it), ascending.
//! - `mof{l}` (u64): where each cell's matrix starts in a metric's weights
//!   for the level, entries by exits, row by row.
//! - Beside each entry, `enth{l}` and `entt{l}`, the vertex it reaches and
//!   the one it leaves, and `entb{l}`, its boundary level; beside each exit,
//!   `exth{l}`, the vertex it reaches, and `extb{l}`. A search crossing
//!   cells needs no more of a segment than these, so it reads only the
//!   overlay, never the network, away from its ends.
//! - `blevel` (u8 per segment): the highest level whose cells its two ends
//!   are in different ones of, 0 if none.
//! - `m{k}w{l}`: precomputed weights of metric `k` (see
//!   [`crate::metric::PRECOMPUTED`]) at level `l`.
//!
//! Guidance:
//! - `ways` ([`WayInfo`]) and `strings` (NUL-terminated, indexed by byte
//!   offset; 0 is the empty string): what roads are called and signed as;
//!   `wlatin` (`[u32; 3]` beside each way), its name and destinations
//!   (forward, backward) in the Latin alphabet where they're in another,
//!   as Japan's signs give them under the Japanese.
//! - `gcells`/`gfirst`/`gedges`: for each grid cell an edge passes through,
//!   ascending, the edges that do, for finding the road at a position.
//! - `regions`: the jurisdictions vertices are in, as ISO 3166 codes
//!   ("US-MI", "JP-13"), NUL-terminated; a vertex's `region` numbers them
//!   from 1.
//! - `exits`, `exitstr`, `exitlat`, `exitstop`, `exitrgn`, `corridor` (as in the
//!   archive), `exitvtx` (the
//!   vertex each exit leaves its freeway at, or [`NONE`]) and `exitbyv`
//!   (`[vertex, exit]`, ascending).

use annaiki_format::exits::{Corridor, Exit};
use annaiki_format::podfile::PodReader;
use bytemuck::{Pod, Zeroable};

pub const MAGIC: [u8; 8] = *b"AKROUTE\x01";
pub const VERSION: u32 = 4;
pub const NONE: u32 = u32::MAX;
/// At most this many overlay levels.
pub const MAX_LEVELS: usize = 8;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Meta {
    pub version: u32,
    pub levels: u32,
    pub edges: u32,
    pub copies: u32,
    /// How many precomputed metrics there are.
    pub metrics: u32,
    pub _pad: [u32; 3],
}

/// Traffic signals at the vertex.
pub const VERTEX_SIGNALS: u8 = 1;
/// A stop sign (all-way or for some approaches; it's not said which).
pub const VERTEX_STOP: u8 = 2;
pub const VERTEX_GIVE_WAY: u8 = 4;
/// A barrier closed to cars: no way through, only back.
pub const VERTEX_BARRIER: u8 = 8;
/// A gate, toll booth or the like, passed slowly.
pub const VERTEX_SLOW: u8 = 16;
/// Traffic keeps left here.
pub const VERTEX_LEFT_HAND: u8 = 32;
pub const VERTEX_MINI_ROUNDABOUT: u8 = 64;
/// A toll booth.
pub const VERTEX_TOLL: u8 = 128;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Vertex {
    pub coord: [i32; 2],
    pub flags: u8,
    /// Roads meeting here (a loop counts twice), at most 255.
    pub roads: u8,
    /// Whose road it is: a number in `regions`, or 0 where unknown.
    pub region: u16,
}

/// Road classes, most significant first.
pub const CLASS_MOTORWAY: u8 = 0;
pub const CLASS_TRUNK: u8 = 1;
pub const CLASS_PRIMARY: u8 = 2;
pub const CLASS_SECONDARY: u8 = 3;
pub const CLASS_TERTIARY: u8 = 4;
pub const CLASS_UNCLASSIFIED: u8 = 5;
pub const CLASS_RESIDENTIAL: u8 = 6;
pub const CLASS_LIVING_STREET: u8 = 7;
pub const CLASS_SERVICE: u8 = 8;
pub const CLASS_TRACK: u8 = 9;
pub const CLASS_FERRY: u8 = 10;

/// A ramp or slip road (`*_link`).
pub const EDGE_LINK: u16 = 1;
pub const EDGE_ROUNDABOUT: u16 = 2;
pub const EDGE_TOLL: u16 = 4;
pub const EDGE_UNPAVED: u16 = 8;
/// For local traffic only (`access=destination`).
pub const EDGE_DESTINATION: u16 = 16;
/// Private, or for customers or deliveries: driven only to get somewhere
/// on it.
pub const EDGE_PRIVATE: u16 = 32;
/// A freeway, or a road like one: what "avoid highways" avoids.
pub const EDGE_LIMITED_ACCESS: u16 = 64;
pub const EDGE_TUNNEL: u16 = 128;
pub const EDGE_BRIDGE: u16 = 256;
/// Its way goes on past `to`, or before `from`: the way's `turn:lanes`
/// that way are for a junction further along it.
pub const EDGE_WAY_ON: u16 = 512;
pub const EDGE_WAY_BEFORE: u16 = 1024;
/// No drive from the main network arrives on it, or gets back to the main
/// network from it (see [`crate::reach`]).
pub const EDGE_UNREACHABLE: u16 = 2048;
pub const EDGE_TRAPPED: u16 = 4096;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Edge {
    pub from: u32,
    pub to: u32,
    /// Index into `ways`.
    pub way: u32,
    /// First point; the edge's points end where the next edge's start.
    pub points: u32,
    /// Metres.
    pub length: f32,
    /// Expected speed from `from` to `to`, and back, km/h; 0 where it can't
    /// be driven that way.
    pub speed: [u8; 2],
    pub class: u8,
    pub _pad: u8,
    pub flags: u16,
    /// Signals passed along the edge (not at its ends), each way.
    pub signals: [u8; 2],
    /// Stop and give-way signs and gates passed along it, each way.
    pub stops: [u8; 2],
    /// The posted limit each way, km/h, or its advisory speed where lower;
    /// 0 where none is posted.
    pub maxspeed: [u8; 2],
}

/// A road's guidance details: what it's called and signed as, and its
/// lanes, each way (from the edge's `from` to `to`, then back).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct WayInfo {
    pub name: u32,
    /// Routes, as by [`annaiki_format::signs::encode_routes`].
    pub routes: u32,
    /// Its signs' places and streets (`destination`, `destination:street`,
    /// `destination:to`), as [`Legends`].
    pub destination: [u32; 2],
    pub destination_ref: [u32; 2],
    /// Routes signed "TO" (`destination:ref:to`), encoded as `routes`.
    pub destination_to: [u32; 2],
    /// The lanes cars may use, left to right: what each is marked for
    /// (`turn:lanes`), and signed to (`destination:lanes`,
    /// `destination:ref:lanes`...), each lane's [`Legends`], `|` between.
    pub turn_lanes: [u32; 2],
    pub destination_lanes: [u32; 2],
    /// The exit number its signs give (`junction:ref`).
    pub junction_ref: u32,
    /// Lanes cars may use, 0 where not known.
    pub lanes: [u8; 2],
    /// `WAY_*` flags, each way.
    pub flags: [u8; 2],
    /// Lanes reserved for others (buses, carpools), a bit each from the
    /// left.
    pub reserved: [u16; 2],
}

/// What a sign says, by the kind of legend, as each has its own place on
/// a guide sign: places (`destination`), streets (`destination:street`),
/// routes (`destination:ref`), and places and routes signed "TO"
/// (`destination:to`, `destination:ref:to`). Stored each kind
/// `;`-separated, the kinds in that order apart by [`LEGEND_KIND`], those
/// after the last given left off: plain places read as places.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Legends {
    pub places: Vec<String>,
    pub streets: Vec<String>,
    pub refs: Vec<String>,
    pub to_places: Vec<String>,
    pub to_refs: Vec<String>,
}

pub const LEGEND_KIND: char = '\u{1f}';

impl Legends {
    pub fn decode(s: &str) -> Legends {
        let mut out = Legends::default();
        for (kind, part) in out.kinds_mut().into_iter().zip(s.split(LEGEND_KIND)) {
            *kind = part.split(';').map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned).collect();
        }
        out
    }

    pub fn encode(&self) -> String {
        let kinds: Vec<String> = self.kinds().iter().map(|k| k.join(";")).collect();
        let given = kinds.iter().rposition(|k| !k.is_empty()).map_or(0, |i| i + 1);
        kinds[..given].join(&LEGEND_KIND.to_string())
    }

    pub fn kinds(&self) -> [&Vec<String>; 5] {
        [&self.places, &self.streets, &self.refs, &self.to_places, &self.to_refs]
    }

    pub fn kinds_mut(&mut self) -> [&mut Vec<String>; 5] {
        [&mut self.places, &mut self.streets, &mut self.refs, &mut self.to_places, &mut self.to_refs]
    }

    pub fn is_empty(&self) -> bool {
        self.kinds().iter().all(|k| k.is_empty())
    }

    /// The places it's signed toward: its own, else those signed "TO"
    /// where it names no street.
    pub fn toward(&self) -> &[String] {
        if self.places.is_empty() && self.streets.is_empty() { &self.to_places } else { &self.places }
    }

    /// Every legend, whatever its kind.
    pub fn all(&self) -> impl Iterator<Item = &str> {
        self.kinds().into_iter().flatten().map(String::as_str)
    }
}

/// Its first lane (last where traffic keeps left) is a centre turn lane,
/// turned from anywhere along it (`turn:lanes:both_ways`).
pub const WAY_CENTRE_LANE: u8 = 1;
/// Lane changes are barred across some of its lanes (`change:lanes`).
pub const WAY_NO_CHANGE: u8 = 2;
/// One lane for both ways (`lanes=1` on a road both ways): single track.
pub const WAY_SINGLE_TRACK: u8 = 4;

/// Grid cells for finding roads: a hundredth of a degree.
pub const CELL: i32 = 100_000;

pub fn cell(coord: [i32; 2]) -> u32 {
    let x = (coord[0].div_euclid(CELL) + 18_000) as u32;
    let y = (coord[1].div_euclid(CELL) + 9_000) as u32;
    x * 18_000 + y
}

/// An edge's points between its vertices, as words: each a step from the
/// point before, in millionths of a degree (`[dx, dy]` as two i16s), or
/// where a step won't fit, an escape word followed by the point itself (two
/// i32s, millionths). Positions are rounded to millionths (about 11 cm)
/// from the first vertex on, so errors don't add up.
pub fn encode_points(from: [i32; 2], interior: &[[i32; 2]], out: &mut Vec<u32>) {
    let q = |c: [i32; 2]| [(c[0] as f64 / 10.0).round() as i32, (c[1] as f64 / 10.0).round() as i32];
    let mut prev = q(from);
    for &p in interior {
        let p = q(p);
        let d = [p[0] - prev[0], p[1] - prev[1]];
        if d.iter().all(|&v| v > i16::MIN as i32 && v <= i16::MAX as i32) {
            out.push((d[0] as i16 as u16 as u32) | ((d[1] as i16 as u16 as u32) << 16));
        } else {
            out.push(ESCAPE);
            out.push(p[0] as u32);
            out.push(p[1] as u32);
        }
        prev = p;
    }
}

const ESCAPE: u32 = 0x8000_8000;

fn decode_points(from: [i32; 2], words: &[u32], out: &mut Vec<[i32; 2]>) {
    let mut prev = [(from[0] as f64 / 10.0).round() as i32, (from[1] as f64 / 10.0).round() as i32];
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        if w == ESCAPE && i + 2 < words.len() {
            prev = [words[i + 1] as i32, words[i + 2] as i32];
            i += 3;
        } else {
            prev = [prev[0] + (w as u16 as i16) as i32, prev[1] + ((w >> 16) as u16 as i16) as i32];
            i += 1;
        }
        out.push([prev[0] * 10, prev[1] * 10]);
    }
}

/// Whether a turn may be made at all, before restrictions: never through a
/// closed barrier, and back the way it came only at a dead end or barrier,
/// or across an ordinary road's junction (not on freeways and their ramps,
/// nor round a roundabout).
pub fn turn_allowed(vertex: &Vertex, from: &Edge, uturn: bool) -> bool {
    let dead_end = vertex.roads <= 1 || vertex.flags & VERTEX_BARRIER != 0;
    if uturn {
        let ordinary = from.class > CLASS_TRUNK && from.flags & (EDGE_LINK | EDGE_ROUNDABOUT) == 0;
        dead_end || (vertex.roads > 2 && ordinary)
    } else {
        vertex.flags & VERTEX_BARRIER == 0
    }
}

/// Seconds a turn takes at a junction: little going straight, more the
/// sharper it is, and more again across oncoming traffic (left where
/// traffic keeps right). `angle` in degrees, positive to the right.
pub fn turn_seconds(angle: f64, left_hand: bool) -> f64 {
    let across = if left_hand { angle > 0.0 } else { angle < 0.0 };
    let a = angle.abs() / 180.0;
    let full = if across { 10.0 } else { 7.5 };
    full / (1.0 + (-(13.0 * a - 6.5)).exp())
}

/// A U-turn: the turn itself and the manoeuvring around it.
pub const UTURN_SECONDS: f64 = 30.0;

/// A heading in 256ths of a turn, from degrees.
pub fn heading_byte(degrees: f64) -> u8 {
    ((degrees.rem_euclid(360.0) / 360.0 * 256.0).round() as u32 % 256) as u8
}

/// The turn from arriving at heading `a` to leaving at `b` (256ths): degrees,
/// positive to the right.
pub fn turn_degrees(a: u8, b: u8) -> f64 {
    (b.wrapping_sub(a) as i8) as f64 * (360.0 / 256.0)
}

/// One overlay level, borrowed.
#[derive(Clone, Copy)]
pub struct Level<'a> {
    /// Each cell's first vertex, then the vertex count.
    pub cells: &'a [u32],
    pub entry_first: &'a [u32],
    pub entries: &'a [u32],
    pub exit_first: &'a [u32],
    pub exits: &'a [u32],
    pub matrix: &'a [u64],
    pub entry_head: &'a [u32],
    pub entry_tail: &'a [u32],
    pub entry_level: &'a [u8],
    pub exit_head: &'a [u32],
    pub exit_level: &'a [u8],
}

impl<'a> Level<'a> {
    pub fn count(&self) -> usize {
        self.cells.len() - 1
    }

    pub fn cell_of(&self, vertex: u32) -> u32 {
        (self.cells.partition_point(|&s| s <= vertex) - 1) as u32
    }

    pub fn range(&self, cell: u32) -> std::ops::Range<u32> {
        self.cells[cell as usize]..self.cells[cell as usize + 1]
    }

    pub fn entries(&self, cell: u32) -> &'a [u32] {
        &self.entries[self.entry_first[cell as usize] as usize..self.entry_first[cell as usize + 1] as usize]
    }

    pub fn exits(&self, cell: u32) -> &'a [u32] {
        &self.exits[self.exit_first[cell as usize] as usize..self.exit_first[cell as usize + 1] as usize]
    }

    /// Where entry `x` of cell `c` is in the level's entry list.
    pub fn entry_index(&self, c: u32, x: u32) -> Option<usize> {
        self.entries(c).binary_search(&x).ok().map(|i| self.entry_first[c as usize] as usize + i)
    }

    /// Where exit `y` of cell `c` is in the level's exit list.
    pub fn exit_index(&self, c: u32, y: u32) -> Option<usize> {
        self.exits(c).binary_search(&y).ok().map(|i| self.exit_first[c as usize] as usize + i)
    }

    /// Weights for the whole level.
    pub fn weights(&self) -> usize {
        *self.matrix.last().unwrap_or(&0) as usize
    }
}

/// A mapped routing file.
pub struct Routing<'a> {
    pub meta: Meta,
    pub vertices: &'a [Vertex],
    pub edges: &'a [Edge],
    pub edge_first: &'a [u32],
    pub by_to: &'a [u32],
    pub to_first: &'a [u32],
    pub points: &'a [u32],
    pub copies: &'a [u32],
    pub headings: &'a [[u8; 2]],
    pub forbid: &'a [[u32; 2]],
    pub forbid_to: &'a [[u32; 2]],
    pub extra: &'a [[u32; 2]],
    pub extra_to: &'a [[u32; 2]],
    pub boundary_level: &'a [u8],
    pub levels: Vec<Level<'a>>,
    /// Precomputed metrics' weights, by metric then level.
    pub precomputed: Vec<Vec<&'a [u32]>>,
    pub ways: &'a [WayInfo],
    pub strings: &'a [u8],
    pub way_latin: &'a [[u32; 3]],
    pub grid_cells: &'a [u32],
    pub grid_first: &'a [u32],
    pub grid_edges: &'a [u32],
    pub exits: &'a [Exit],
    pub exit_strings: &'a [u8],
    /// Beside each exit, its text in the Latin alphabet (an `exitstr`
    /// offset, 0 for none).
    pub exit_latin: &'a [u32],
    /// Beside each exit, where a stop at the area it serves is (`[0, 0]`
    /// for none).
    pub exit_stops: &'a [[i32; 2]],
    pub corridors: &'a [Corridor],
    pub exit_vertex: &'a [u32],
    pub exits_by_vertex: &'a [[u32; 2]],
    pub regions: &'a [u8],
}

impl<'a> Routing<'a> {
    pub fn new(bytes: &'a [u8]) -> std::io::Result<Self> {
        let r = PodReader::new(bytes, MAGIC)?;
        let meta = r.get::<Meta>("meta")?.first().copied().unwrap_or_default();
        if meta.version != VERSION {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "routing file version"));
        }
        let levels = (1..=meta.levels)
            .map(|l| -> std::io::Result<Level> {
                Ok(Level {
                    cells: r.get(&format!("cells{l}"))?,
                    entry_first: r.get(&format!("entf{l}"))?,
                    entries: r.get(&format!("ent{l}"))?,
                    exit_first: r.get(&format!("extf{l}"))?,
                    exits: r.get(&format!("ext{l}"))?,
                    matrix: r.get(&format!("mof{l}"))?,
                    entry_head: r.get(&format!("enth{l}"))?,
                    entry_tail: r.get(&format!("entt{l}"))?,
                    entry_level: r.get(&format!("entb{l}"))?,
                    exit_head: r.get(&format!("exth{l}"))?,
                    exit_level: r.get(&format!("extb{l}"))?,
                })
            })
            .collect::<std::io::Result<_>>()?;
        let precomputed = (0..meta.metrics)
            .map(|k| (1..=meta.levels).map(|l| r.get(&format!("m{k}w{l}"))).collect::<std::io::Result<_>>())
            .collect::<std::io::Result<_>>()?;
        Ok(Routing {
            meta,
            vertices: r.get("vertices")?,
            edges: r.get("edges")?,
            edge_first: r.get("efirst")?,
            by_to: r.get("byto")?,
            to_first: r.get("tofirst")?,
            points: r.get("points")?,
            copies: r.get("copies")?,
            headings: r.get("headings")?,
            forbid: r.get("forbid")?,
            forbid_to: r.get("forbidto")?,
            extra: r.get("extra")?,
            extra_to: r.get("extrato")?,
            boundary_level: r.get("blevel")?,
            levels,
            precomputed,
            ways: r.get("ways")?,
            strings: r.bytes("strings"),
            way_latin: r.get("wlatin").unwrap_or(&[]),
            grid_cells: r.get("gcells")?,
            grid_first: r.get("gfirst")?,
            grid_edges: r.get("gedges")?,
            exits: r.get("exits")?,
            exit_strings: r.bytes("exitstr"),
            exit_latin: r.get("exitlat").unwrap_or(&[]),
            exit_stops: r.get("exitstop").unwrap_or(&[]),
            corridors: r.get("corridor")?,
            exit_vertex: r.get("exitvtx")?,
            exits_by_vertex: r.get("exitbyv")?,
            regions: r.bytes("regions"),
        })
    }

    /// The jurisdiction a vertex is in, as its ISO 3166 code, or "".
    pub fn region(&self, vertex: u32) -> &'a str {
        let n = self.vertices.get(vertex as usize).map_or(0, |v| v.region);
        if n == 0 {
            return "";
        }
        self.regions.split(|&b| b == 0).nth(n as usize - 1).and_then(|s| std::str::from_utf8(s).ok()).unwrap_or("")
    }

    /// The conventions of the place a vertex is in.
    pub fn conventions(&self, vertex: u32) -> annaiki_format::conventions::Conventions {
        annaiki_format::conventions::of(self.region(vertex))
    }

    pub fn str(&self, offset: u32) -> &'a str {
        let rest = self.strings.get(offset as usize..).unwrap_or(&[]);
        let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
        std::str::from_utf8(&rest[..end]).unwrap_or("")
    }

    pub fn segments(&self) -> usize {
        2 * self.edges.len() + self.copies.len()
    }

    /// The original a segment is, or copies.
    pub fn original(&self, segment: u32) -> u32 {
        let base = 2 * self.edges.len() as u32;
        if segment >= base { self.copies[(segment - base) as usize] } else { segment }
    }

    /// A segment's copies.
    pub fn copies_of(&self, segment: u32) -> impl Iterator<Item = u32> + '_ {
        let base = 2 * self.edges.len() as u32;
        let a = self.copies.partition_point(|&o| o < segment);
        self.copies[a..].iter().take_while(move |&&o| o == segment).enumerate().map(move |(i, _)| base + (a + i) as u32)
    }

    /// The exits leaving their freeways at a vertex.
    pub fn exits_at(&self, vertex: u32) -> impl Iterator<Item = usize> + '_ {
        let a = self.exits_by_vertex.partition_point(|e| e[0] < vertex);
        self.exits_by_vertex[a..].iter().take_while(move |e| e[0] == vertex).map(|e| e[1] as usize)
    }

    pub fn is_copy(&self, segment: u32) -> bool {
        segment as usize >= 2 * self.edges.len()
    }

    /// The segment's edge, and whether it's driven backward.
    pub fn segment_edge(&self, segment: u32) -> (u32, bool) {
        let s = self.original(segment);
        (s / 2, s % 2 == 1)
    }

    pub fn edge_of(&self, segment: u32) -> &'a Edge {
        &self.edges[self.segment_edge(segment).0 as usize]
    }

    /// The vertices a segment leaves and reaches.
    pub fn ends(&self, segment: u32) -> (u32, u32) {
        let (e, back) = self.segment_edge(segment);
        let e = &self.edges[e as usize];
        if back { (e.to, e.from) } else { (e.from, e.to) }
    }

    /// Whether a segment can be driven: its edge can, that way.
    pub fn drivable(&self, segment: u32) -> bool {
        let (e, back) = self.segment_edge(segment);
        self.edges[e as usize].speed[back as usize] > 0
    }

    /// An edge's points, from its `from` vertex to its `to`.
    pub fn edge_points(&self, edge: u32) -> Vec<[i32; 2]> {
        let mut out = Vec::new();
        self.push_edge_points(edge, &mut out);
        out
    }

    /// An edge's points, as [`edge_points`](Self::edge_points), onto `out`.
    pub fn push_edge_points(&self, edge: u32, out: &mut Vec<[i32; 2]>) {
        let e = &self.edges[edge as usize];
        let start = e.points as usize;
        let end = self.edges.get(edge as usize + 1).map_or(self.points.len(), |e| e.points as usize);
        let from = self.vertices[e.from as usize].coord;
        out.reserve(end - start + 2);
        out.push(from);
        decode_points(from, &self.points[start..end], out);
        out.push(self.vertices[e.to as usize].coord);
    }

    /// Edges with points in a grid cell.
    pub fn edges_in(&self, cell: u32) -> &'a [u32] {
        match self.grid_cells.binary_search(&cell) {
            Ok(i) => &self.grid_edges[self.grid_first[i] as usize..self.grid_first[i + 1] as usize],
            Err(_) => &[],
        }
    }

    /// The (original) segments leaving a vertex: its edges from it driven
    /// forward, and to it driven back.
    pub fn leaving(&self, v: u32) -> impl Iterator<Item = u32> + '_ {
        let v = v as usize;
        let fwd = (self.edge_first[v]..self.edge_first[v + 1]).filter(|&e| self.edges[e as usize].speed[0] > 0).map(|e| 2 * e);
        let bwd = self.by_to[self.to_first[v] as usize..self.to_first[v + 1] as usize]
            .iter()
            .filter(|&&e| self.edges[e as usize].speed[1] > 0)
            .map(|&e| 2 * e + 1);
        fwd.chain(bwd)
    }

    /// The (original) segments reaching a vertex.
    pub fn reaching(&self, v: u32) -> impl Iterator<Item = u32> + '_ {
        let v = v as usize;
        let fwd = self.by_to[self.to_first[v] as usize..self.to_first[v + 1] as usize]
            .iter()
            .filter(|&&e| self.edges[e as usize].speed[0] > 0)
            .map(|&e| 2 * e);
        let bwd = (self.edge_first[v]..self.edge_first[v + 1]).filter(|&e| self.edges[e as usize].speed[1] > 0).map(|e| 2 * e + 1);
        fwd.chain(bwd)
    }

    fn pairs(list: &'a [[u32; 2]], first: u32) -> &'a [[u32; 2]] {
        let a = list.partition_point(|p| p[0] < first);
        &list[a..a + list[a..].partition_point(|p| p[0] == first)]
    }

    /// The segments a turn from `segment` may go onto.
    pub fn turns_from(&self, segment: u32) -> impl Iterator<Item = u32> + '_ {
        let extra = Self::pairs(self.extra, segment).iter().map(|p| p[1]);
        let implicit = (!self.is_copy(segment)).then(|| {
            let (_, v) = self.ends(segment);
            let forbidden = Self::pairs(self.forbid, segment);
            let vertex = &self.vertices[v as usize];
            let from = self.edge_of(segment);
            self.leaving(v).filter(move |&t| {
                let uturn = t ^ 1 == segment;
                turn_allowed(vertex, from, uturn) && !forbidden.iter().any(|p| p[1] == t)
            })
        });
        implicit.into_iter().flatten().chain(extra)
    }

    /// The segments a turn onto `segment` may come from.
    pub fn turns_to(&self, segment: u32) -> impl Iterator<Item = u32> + '_ {
        let extra = Self::pairs(self.extra_to, segment).iter().map(|p| p[1]);
        let implicit = (!self.is_copy(segment)).then(|| {
            let (u, _) = self.ends(segment);
            let forbidden = Self::pairs(self.forbid_to, segment);
            let vertex = &self.vertices[u as usize];
            self.reaching(u).filter(move |&s| {
                let uturn = s ^ 1 == segment;
                turn_allowed(vertex, self.edge_of(s), uturn) && !forbidden.iter().any(|p| p[1] == s)
            })
        });
        implicit.into_iter().flatten().chain(extra)
    }

    /// The turn from `from` onto `to` at the vertex between: degrees,
    /// positive to the right.
    pub fn turn_angle(&self, from: u32, to: u32) -> f64 {
        turn_degrees(self.headings[from as usize][1], self.headings[to as usize][0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each kind of legend comes back as itself; plain places, as files
    /// without kinds hold them, read as places.
    #[test]
    fn legends_round_trip() {
        let v = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let street = Legends { streets: v(&["Sterling Highway"]), refs: v(&["AK 1 South"]), ..Default::default() };
        assert_eq!(Legends::decode(&street.encode()), street);
        let places = Legends { places: v(&["Anchorage", "Homer"]), ..Default::default() };
        assert_eq!(places.encode(), "Anchorage;Homer");
        assert_eq!(Legends::decode("Anchorage; Homer"), places);
        assert_eq!(Legends::default().encode(), "");
        assert!(Legends::decode("").is_empty());
    }

    /// Points come back within half a millionth of a degree, without
    /// drift, steps too long for 16 bits included.
    #[test]
    fn points_round_trip() {
        let from = [-845_526_013, 430_002_017];
        let interior = [[-845_526_100, 430_002_100], [-845_500_000, 430_100_000], [-835_000_000, 440_000_000], [-835_000_003, 440_000_007]];
        let mut words = Vec::new();
        encode_points(from, &interior, &mut words);
        let mut out = Vec::new();
        decode_points(from, &words, &mut out);
        assert_eq!(out.len(), interior.len());
        for (a, b) in out.iter().zip(&interior) {
            assert!((a[0] - b[0]).abs() <= 5 && (a[1] - b[1]).abs() <= 5, "{a:?} vs {b:?}");
        }
        assert!(words.contains(&ESCAPE));
    }
}
