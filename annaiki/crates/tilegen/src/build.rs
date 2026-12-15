//! ROSM → tile archive.
//!
//! First an index is made of every feature and label source: what it is, the
//! zoom it first shows at and its bounds, about 24 bytes each. Named lines
//! are joined into label chains, measured end to end, by their ways'
//! endpoints. That's all that's held for the whole area.
//!
//! Tiles are then built a block at a time: a z8 tile's worth at each deeper
//! zoom, or one tile at a time for shallower zooms. The features reaching a
//! block are projected, simplified for each zoom, split across its tiles by
//! recursive halving (so a feature spanning T tiles costs O(N log T), not
//! O(N T)), and each tile's pieces encoded into a GPU-ready payload and
//! written out. Memory follows the densest block, not the area.

use crate::classify::{PointSpec, fill_class, line_class, place_label, point_labels};
use crate::geom::{self, P, Rect};
use crate::ingest::memory;
use crate::rosm::{Rosm, TagView, morton, unmorton};
use crate::text::Shaper;
use annaiki_format::archive::{ArchiveWriter, Meta};
use annaiki_format::codec;
use annaiki_format::class::{FillClass, LabelClass, LineClass};
use annaiki_format::signs::Route;
use annaiki_format::tile::{self, BREAK, BREAK_GUARD_AFTER, BREAK_GUARD_BEFORE, Batch, END_TRANSITION, END_TUNNEL, EXTENT, Glyph, KIND_FILL, KIND_LINE, Label, END_EDGE, STRUCT_TUNNEL, TileHeader, TileId};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

/// Tile units beyond the tile edge fills are clipped to, so neighbouring
/// tiles overlap by a hair rather than leave cracks.
const FILL_BUFFER: f64 = 4.0;
/// Tile units beyond the tile edge label paths reach, so a label anchored
/// near the edge has a path to lay its glyphs along.
const LABEL_BUFFER: f64 = 2048.0;
/// Street label size in px, for judging whether a name fits its road.
const STREET_TEXT_PX: f64 = 13.0;
/// Zooms from this one down are built in blocks of one tile at it.
const BLOCK_ZOOM: u8 = 8;
/// Blocks built at once: as many as hold this many items between them, up
/// to a limit.
const WINDOW_ITEMS: usize = 2_000_000;
const WINDOW_BLOCKS: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
enum Kind {
    Fill(FillClass),
    /// Level (from `layer`), then structure, then class, then for a ramp's
    /// lead its side (`tile::LEAD_*`), else 0.
    Line(u8, u8, LineClass, u8),
}

enum Geom {
    /// A line, and for a ramp with a lead, the stretch of it drawn as a
    /// line where roads are seen close.
    Line(Vec<P>, Option<std::ops::Range<usize>>),
    /// A ramp's lead: runs of points, each with its code.
    Lead(Vec<Vec<(P, u8)>>),
    /// Polygons, each an outer ring followed by its holes.
    Area(Vec<Vec<Vec<P>>>),
}

/// Text a feature is labelled with, its class and priority.
type LabelText = (Arc<str>, LabelClass, u16);

use crate::jurisdiction::Jurisdictions;
use crate::routes::WayRoutes;

struct Feature {
    kind: Kind,
    min_zoom: u8,
    geom: Geom,
    bbox: Rect,
    /// An area's point labels, placed in each tile it covers.
    points: Vec<PointSpec>,
    /// Identifies the feature, for labels that aren't unique by text.
    hash: u32,
}

/// A label at a fixed point (a node, or a small area's representative point).
#[derive(Clone)]
struct PointLabel {
    spec: PointSpec,
    at: P,
    hash: u32,
    /// The display zoom it's shown from, in 1/16, where that's after its
    /// class's; else 0.
    from: u32,
}

fn mix(kind: u64, id: i64) -> u32 {
    let h = (id as u64 ^ kind << 60).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (h >> 32) as u32
}

/// The display zoom a settlement's name is shown from, by its population.
fn settlement_from(class: LabelClass, priority: u16) -> Option<f64> {
    use annaiki_format::class::*;
    is_settlement(class).then(|| place_shown_from(place_population(priority)))
}

/// Labels that name one thing are shown once on screen whatever tile they
/// come from; others (house numbers, parking signs) once per feature.
fn label_hash(spec: &PointSpec, feature: u32) -> u32 {
    use LabelClass::*;
    match (&spec.text, spec.class) {
        (Some(t), City | Town | Village | Hamlet | Suburb | Neighbourhood | Water | Park | Transit | Landmark | Poi | Junction) => fnv(t),
        _ => feature,
    }
}

/// A road's shields, as a label: its routes, ranked by the most important.
fn shield_label(routes: &[Route], class: LineClass) -> Option<LabelText> {
    use annaiki_format::signs::*;
    use LineClass::*;
    if routes.is_empty() || !matches!(class, Motorway | Trunk | Primary | Secondary | Tertiary | Minor) {
        return None;
    }
    // Against place names, ranked by population (a thousand people's
    // 32000, each tenfold 4000 more). A shield has other places along its
    // road, a name only its own: a freeway's gives way to a town of
    // 20,000, a US route's to one of 5,000, a state route's to a village
    // of 1,000, lesser routes to hamlets.
    let priority = match annaiki_format::signs::shield_min_zoom(&routes[0]) {
        ..=4 => 37200,
        ..=7 => 34800,
        ..=9 => 32000,
        ..=10 => 29900,
        _ => 28000,
    };
    Some((encode_routes(routes).into(), LabelClass::Shield, priority))
}

/// Roads by their name (motorways by their route number), waterways by name.
/// A line's name label. A freeway or trunk without a shield goes by its
/// `ref` where refs are what drivers know it by, and by its name in Japan,
/// where its name is (首都高速湾岸線, not "B").
fn line_label(tags: &TagView, class: LineClass, by_name: bool) -> Option<LabelText> {
    use LineClass::*;
    let priority = match class {
        Motorway => 9000,
        Trunk => 8500,
        Primary => 8000,
        Secondary => 7500,
        Tertiary => 7000,
        Minor => 6000,
        Service => 3000,
        Track | Path => 1000,
        River => 6500,
        Stream => 2500,
        _ => return None,
    };
    let label_class = if matches!(class, River | Stream) { LabelClass::Water } else { LabelClass::Street };
    let text = match class {
        Motorway | Trunk if by_name => tags.get("name").or(tags.get("ref")),
        Motorway | Trunk => tags.get("ref").or(tags.get("name")),
        _ => tags.get("name"),
    }?;
    // Several routes on one road: "I 69;I 94" → "I 69 / I 94". Street
    // names as signs give them: "W Saginaw Hwy".
    let text = if text.contains(';') { text.replace(';', " / ") } else { text.to_owned() };
    let text: Arc<str> = if label_class == LabelClass::Street { annaiki_format::abbrev::abbreviate(&text).into() } else { text.into() };
    Some((text, label_class, priority))
}

/// A line's labels: its name, and its shields. A freeway is known by its
/// shields, not a name or ref.
fn way_labels(rosm: &Rosm, wi: u32, way_routes: &WayRoutes) -> [Option<LabelText>; 2] {
    let tags = rosm.tag_slice(rosm.ways[wi as usize].tags);
    let Some((class, _)) = line_class(&tags) else { return [None, None] };
    let coords = rosm.way_coords(&rosm.ways[wi as usize]);
    // Closed ways that are areas aren't lines.
    if coords.len() >= 4 && coords.first() == coords.last() && fill_class(&tags).is_some() {
        return [None, None];
    }
    let routes = crate::routes::for_way(wi, &tags, coords[0], way_routes);
    let shields = shield_label(&routes, class);
    let label = if shields.is_some() && matches!(class, LineClass::Motorway | LineClass::Trunk) {
        None
    } else {
        line_label(&tags, class, crate::routes::in_japan(coords[0]))
    };
    let label = label.map(|(text, class, priority)| (local(&way_routes.jurisdictions, text, coords[0]), class, priority));
    [label, shields]
}

/// A label's text as it's set where it is (see [`crate::text::localize`]),
/// looking the place up only for text whose letterforms depend on it;
/// where no outline holds it, the country `country_at` its point.
fn local(places: &Jurisdictions, text: Arc<str>, at: [i32; 2]) -> Arc<str> {
    let place = if crate::text::placed(&text) {
        Some(places.at(at)).filter(|p| !p.is_empty()).unwrap_or_else(|| crate::routes::country_at(at))
    } else if text.contains('·') {
        ""
    } else {
        return text;
    };
    crate::text::localize(text, place)
}

/// Point labels' texts as they're set where they are.
fn local_points(places: &Jurisdictions, mut specs: Vec<PointSpec>, at: [i32; 2]) -> Vec<PointSpec> {
    for s in &mut specs {
        s.text = s.text.take().map(|t| local(places, t, at));
    }
    specs
}

/// The zoom a line comes into tiles at: its class's, but ramps not until
/// they read as ramps rather than specks beside the road.
fn line_min_zoom(tags: &TagView, class: LineClass) -> u8 {
    const RAMPS: u8 = 10;
    if tags.get("highway").is_some_and(|h| h.ends_with("_link")) { class.min_zoom().max(RAMPS) } else { class.min_zoom() }
}

fn boundary_class(admin_level: u8) -> LineClass {
    match admin_level {
        2 => LineClass::BoundaryCountry,
        4 => LineClass::BoundaryState,
        _ => LineClass::BoundaryCounty,
    }
}

/// What an index item stands for.
const ITEM_WAY: u8 = 0;
/// A multipolygon.
const ITEM_RELATION: u8 = 1;
/// A way as an administrative boundary; `aux` is its admin level.
const ITEM_BOUNDARY: u8 = 2;
const ITEM_NODE: u8 = 3;
/// A way's part in a label chain; `src` indexes the chain ways.
const ITEM_CHAIN: u8 = 4;
/// A land polygon made from the coastline; `src` indexes them.
const ITEM_LAND: u8 = 5;
/// A ramp's lead; `src` indexes them.
const ITEM_LEAD: u8 = 6;

/// A feature or a source of labels, by where it is: 16 bytes.
#[derive(Clone, Copy)]
struct Item {
    kind: u8,
    aux: u8,
    min_zoom: u8,
    /// Way, relation or node index, or chain way.
    src: u32,
    /// Projected bounds, min x, min y, max x, max y, in 65535ths, rounded
    /// outward: only which blocks an item reaches is told by them, and the
    /// planet has 1.4 billion.
    bbox: [u16; 4],
}

const _: () = assert!(size_of::<Item>() == 16);

/// [`Item::bbox`]'s units.
const BBOX_UNITS: f64 = u16::MAX as f64;

/// Bounds of coordinates, projected.
/// Min lon, min lat, max lon, max lat.
fn coords_box(coords: &[[i32; 2]]) -> [i32; 4] {
    let (mut lo, mut hi) = ([i32::MAX; 2], [i32::MIN; 2]);
    for c in coords {
        lo = [lo[0].min(c[0]), lo[1].min(c[1])];
        hi = [hi[0].max(c[0]), hi[1].max(c[1])];
    }
    [lo[0], lo[1], hi[0], hi[1]]
}

fn coords_rect(coords: &[[i32; 2]]) -> Rect {
    let b = coords_box(coords);
    // Mercator y runs down as latitude rises.
    Rect { min: geom::project([b[0], b[3]]), max: geom::project([b[2], b[1]]) }
}

fn item_bbox(r: Rect) -> [u16; 4] {
    let down = |v: f64| (v * BBOX_UNITS).floor().clamp(0.0, BBOX_UNITS) as u16;
    let up = |v: f64| (v * BBOX_UNITS).ceil().clamp(0.0, BBOX_UNITS) as u16;
    [down(r.min[0]), down(r.min[1]), up(r.max[0]), up(r.max[1])]
}

/// A way's place in a label chain.
#[derive(Clone, Copy)]
struct ChainWay {
    way: u32,
    chain: u32,
    /// Its position along the chain.
    seq: u32,
    /// Whether the chain runs along it last point to first.
    reversed: bool,
    /// Path units from the chain's start to where it enters this way.
    along: f64,
    /// Not before the road it's on, nor, for a shield, before its kind.
    min_zoom: u8,
}

/// Everything held for the whole area while tiles are built.
struct Index {
    items: Vec<Item>,
    /// Land polygons from the coastline: outer ring then holes.
    land: Vec<Vec<Vec<[i32; 2]>>>,
    chain_ways: Vec<ChainWay>,
    /// Each chain's label, indexing `labels`.
    chains: Vec<u32>,
    labels: Vec<LabelText>,
    /// Ramps' leads, by the ramp's way, and each ramp's stretch drawn as
    /// a line where roads are seen close.
    leads: Vec<(u32, crate::leads::Lead)>,
    rests: HashMap<u32, std::ops::Range<usize>>,
    /// Where the nodes' items start.
    first_node: u32,
    /// The countries, for the language labels are set in.
    places: Jurisdictions,
    populations: crate::places::Populations,
    seats: crate::places::Seats,
}

/// Path units (tile units at [`tile::PATH_UNITS_ZOOM`]) per projected unit.
fn path_units() -> f64 {
    (1u64 << tile::PATH_UNITS_ZOOM) as f64 * EXTENT as f64
}

/// A labelled way, for joining into chains: its label's hash and which of
/// its two labels it is, its id, its length in path units, its ends and
/// bounds, and the zoom its road first shows at.
struct Labelled {
    hash: u64,
    id: i64,
    length: f64,
    ends: [[i32; 2]; 2],
    way: u32,
    bbox: [u16; 4],
    k: u8,
    road: u8,
}

/// Join a label's ways into chains end to end where exactly two meet, as
/// a name reads continuously along a road. Each chain is its ways (by
/// position in `ways`) in order, with whether each is run backwards.
fn join_ways(ways: &[Labelled]) -> Vec<Vec<(usize, bool)>> {
    let (first, last) = (|i: usize| ways[i].ends[0], |i: usize| ways[i].ends[1]);
    let mut ends: HashMap<[i32; 2], Vec<usize>> = HashMap::new();
    for i in 0..ways.len() {
        ends.entry(first(i)).or_default().push(i);
        ends.entry(last(i)).or_default().push(i);
    }
    let other = |at: [i32; 2], me: usize, used: &[bool]| -> Option<usize> {
        let v = &ends[&at];
        (v.len() == 2).then(|| if v[0] == me { v[1] } else { v[0] }).filter(|&o| o != me && !used[o])
    };
    let mut used = vec![false; ways.len()];
    let mut out = Vec::new();
    for start in 0..ways.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let mut chain = std::collections::VecDeque::from([(start, false)]);
        // Extend from the end, then from the start.
        let (mut back, mut me) = (last(start), start);
        while let Some(o) = other(back, me, &used) {
            used[o] = true;
            let forward = first(o) == back;
            chain.push_back((o, !forward));
            back = if forward { last(o) } else { first(o) };
            me = o;
        }
        let (mut front, mut me) = (first(start), start);
        while let Some(o) = other(front, me, &used) {
            used[o] = true;
            let forward = last(o) == front;
            chain.push_front((o, !forward));
            front = if forward { first(o) } else { last(o) };
            me = o;
        }
        out.push(chain.into_iter().collect());
    }
    out
}

fn index(rosm: &Rosm, way_routes: &WayRoutes, bounds: [i32; 4], populations: crate::places::Populations, seats: crate::places::Seats) -> Index {
    let mut items: Vec<Item> = rosm
        .ways
        .par_iter()
        .enumerate()
        .filter_map(|(wi, w)| {
            let tags = rosm.tag_slice(w.tags);
            if tags.is_empty() {
                return None;
            }
            let coords = rosm.way_coords(w);
            let closed = coords.len() >= 4 && coords.first() == coords.last();
            let min_zoom = if closed && let Some(class) = fill_class(&tags) {
                class.min_zoom()
            } else if let Some((class, _)) = line_class(&tags) {
                line_min_zoom(&tags, class)
            } else if closed {
                // An area that isn't drawn but is labelled, like a fuel station.
                point_labels(&tags, None).iter().map(|s| s.class.min_zoom()).min()?
            } else {
                return None;
            };
            Some(Item { kind: ITEM_WAY, aux: 0, min_zoom, src: wi as u32, bbox: item_bbox(coords_rect(coords)) })
        })
        .collect();
    let way_id = |wi: u32| rosm.ways[wi as usize].id;

    // Multipolygons, by the bounds of all their ways.
    let shown: Vec<(u32, u8)> = rosm
        .relations
        .par_iter()
        .enumerate()
        .filter_map(|(ri, r)| {
            let tags = rosm.tag_slice(r.tags);
            if !tags.is("type", "multipolygon") || r.members[0] == r.members[1] {
                return None;
            }
            let min_zoom = match fill_class(&tags) {
                Some(class) => class.min_zoom(),
                // Not drawn, but labelled, like a shop outlined in parts.
                None => point_labels(&tags, None).iter().map(|s| s.class.min_zoom()).min()?,
            };
            Some((ri as u32, min_zoom))
        })
        .collect();
    // Their bounds, their ways read in the file's order.
    let mut members: Vec<(u32, u32)> = shown
        .par_iter()
        .enumerate()
        .flat_map_iter(|(k, &(ri, _))| {
            let r = &rosm.relations[ri as usize];
            rosm.members[r.members[0] as usize..r.members[1] as usize].iter().map(move |m| (m.way, k as u32))
        })
        .collect();
    members.par_sort_unstable();
    let mut rects: Vec<(u32, Rect)> = members.par_iter().map(|&(way, k)| (k, coords_rect(rosm.way_coords(&rosm.ways[way as usize])))).collect();
    drop(members);
    rects.par_sort_unstable_by_key(|r| r.0);
    let outlines: Vec<Rect> = rects.chunk_by(|a, b| a.0 == b.0).map(|g| g.iter().map(|r| r.1).reduce(Rect::union).unwrap()).collect();
    drop(rects);
    items.extend(shown.iter().zip(outlines).map(|(&(ri, min_zoom), bbox)| Item { kind: ITEM_RELATION, aux: 0, min_zoom, src: ri, bbox: item_bbox(bbox) }));

    // Boundaries: each way once, at the most significant level it bounds.
    let mut boundary_level: HashMap<u32, u8> = HashMap::new();
    for r in rosm.relations {
        let tags = rosm.tag_slice(r.tags);
        if !tags.is("type", "boundary") || !tags.is("boundary", "administrative") {
            continue;
        }
        let Some(level) = tags.get("admin_level").and_then(|l| l.parse::<u8>().ok()) else { continue };
        if matches!(level, 2 | 4 | 6) {
            for m in &rosm.members[r.members[0] as usize..r.members[1] as usize] {
                // Not the lines out at sea: territorial waters aren't on a
                // road map.
                if rosm.tag_slice(rosm.ways[m.way as usize].tags).is("maritime", "yes") {
                    continue;
                }
                let e = boundary_level.entry(m.way).or_insert(level);
                *e = (*e).min(level);
            }
        }
    }
    // Read in the file's order, kept in id order.
    // Countries' outlines are whole in a region's data, but drawn only
    // about it.
    let mut boundaries: Vec<(u32, u8)> =
        boundary_level.into_iter().filter(|b| rosm.meets_region(coords_box(rosm.way_coords(&rosm.ways[b.0 as usize])))).collect();
    boundaries.par_sort_unstable();
    let mut boundaries: Vec<(i64, Item)> = boundaries
        .into_par_iter()
        .map(|(way, level)| {
            let class = boundary_class(level);
            let bbox = item_bbox(coords_rect(rosm.way_coords(&rosm.ways[way as usize])));
            (way_id(way), Item { kind: ITEM_BOUNDARY, aux: level, min_zoom: class.min_zoom(), src: way, bbox })
        })
        .collect();
    boundaries.par_sort_unstable_by_key(|b| b.0);
    items.extend(boundaries.into_iter().map(|b| b.1));

    // Nodes with labels.
    let first_node = items.len() as u32;
    items.par_extend(rosm.nodes.par_iter().enumerate().filter_map(|(ni, n)| {
        let tags = rosm.tag_slice(n.tags);
        let min_zoom = match place_label(&tags, &populations, seats.of(ni as u32)) {
            Some((class, priority)) if tags.get("name").is_some() => settlement_from(class, priority).map_or(class.min_zoom(), |z| z as u8),
            _ => point_labels(&tags, None).iter().map(|s| s.class.min_zoom()).min()?,
        };
        let p = geom::project(n.coord);
        Some(Item { kind: ITEM_NODE, aux: 0, min_zoom, src: ni as u32, bbox: item_bbox(Rect { min: p, max: p }) })
    }));

    // Land, from the coastline.
    let land = crate::coast::land(rosm, bounds);
    items.extend(land.iter().enumerate().map(|(i, p)| Item {
        kind: ITEM_LAND,
        aux: 0,
        min_zoom: FillClass::Land.min_zoom(),
        src: i as u32,
        bbox: item_bbox(coords_rect(&p[0])),
    }));

    // Label chains: every labelled line, grouped by its label, joined.
    use std::hash::{Hash, Hasher};
    let hash = |l: &LabelText| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        l.hash(&mut h);
        h.finish()
    };
    // Each labelled way read once, in the file's order, for all the chains
    // need of it; grouped by label, in id order within each.
    let mut labelled: Vec<Labelled> = (0..rosm.ways.len() as u32)
        .into_par_iter()
        .flat_map_iter(|wi| -> Vec<Labelled> {
            let labels = way_labels(rosm, wi, way_routes);
            if labels.iter().all(Option::is_none) {
                return Vec::new();
            }
            let w = &rosm.ways[wi as usize];
            let coords = rosm.way_coords(w);
            let tags = rosm.tag_slice(w.tags);
            let line: Vec<P> = coords.iter().map(|&c| geom::project(c)).collect();
            let length = geom::length(&line) * path_units();
            let (ends, bbox) = ([coords[0], *coords.last().unwrap()], item_bbox(coords_rect(coords)));
            (0..2u8).filter_map(move |k| {
                let l = labels[k as usize].as_ref()?;
                let shield = l.1 == LabelClass::Shield;
                // A ramp a route takes is shown as its route is.
                let road = line_class(&tags).map_or(0, |(c, _)| if shield { c.min_zoom() } else { line_min_zoom(&tags, c) });
                Some(Labelled { hash: hash(l), id: w.id, length, ends, way: wi, bbox, k, road })
            })
            .collect()
        })
        .collect();
    labelled.par_sort_unstable_by_key(|l| (l.hash, l.k, l.id));
    let groups: Vec<&[Labelled]> = labelled.chunk_by(|a, b| a.hash == b.hash && a.k == b.k).collect();
    // Each chain's ways: way, run backwards, path units along, road zoom, bounds.
    type Chain = Vec<(u32, bool, f64, u8, [u16; 4])>;
    let joined: Vec<(LabelText, Vec<Chain>)> = groups
        .par_iter()
        .map(|group| {
            let label = way_labels(rosm, group[0].way, way_routes)[group[0].k as usize].clone().unwrap();
            let chains = join_ways(group)
                .into_iter()
                .map(|chain| {
                    let mut along = 0.0;
                    chain
                        .into_iter()
                        .map(|(i, reversed)| {
                            let (l, start) = (&group[i], along);
                            along += l.length;
                            (l.way, reversed, start, l.road, l.bbox)
                        })
                        .collect()
                })
                .collect();
            (label, chains)
        })
        .collect();
    drop(labelled);
    let ramps = crate::leads::ramps(rosm);
    let mut rests = HashMap::new();
    let mut leads = Vec::new();
    for (way, ramp) in ramps {
        rests.insert(way, ramp.rest);
        leads.extend(ramp.leads.into_iter().map(|l| (way, l)));
    }
    leads.sort_by_key(|l| (way_id(l.0), !l.1.right));
    eprintln!("{} ramps drawn from their lanes", rests.len());
    items.extend(leads.iter().enumerate().filter_map(|(i, (way, lead))| {
        let tags = rosm.tag_slice(rosm.ways[*way as usize].tags);
        let (class, _) = line_class(&tags)?;
        let points: Vec<P> = lead.runs.iter().flatten().map(|p| p.0).collect();
        Some(Item { kind: ITEM_LEAD, aux: 0, min_zoom: line_min_zoom(&tags, class), src: i as u32, bbox: item_bbox(Rect::of(&points)) })
    }));
    let mut index = Index { items, land, chain_ways: Vec::new(), chains: Vec::new(), labels: Vec::new(), leads, rests, first_node, places: Jurisdictions::default(), populations, seats };
    let mut chain_bbox: Vec<[u16; 4]> = Vec::new();
    for (label, chains) in joined {
        let li = index.labels.len() as u32;
        index.labels.push(label);
        for chain in chains {
            let ci = index.chains.len() as u32;
            index.chains.push(li);
            for (seq, (way, reversed, along, road, bbox)) in chain.into_iter().enumerate() {
                index.chain_ways.push(ChainWay { way, chain: ci, seq: seq as u32, reversed, along, min_zoom: road });
                chain_bbox.push(bbox);
            }
        }
    }
    let Index { items, chain_ways, chains, labels, .. } = &mut index;
    // Not before the road it's on (its zoom so far), nor before its label.
    chain_ways.par_iter_mut().for_each(|cw| {
        let label = &labels[chains[cw.chain as usize] as usize];
        let shield = label.1 == LabelClass::Shield;
        let kind = if shield { annaiki_format::signs::decode_routes(&label.0).first().map_or(0, annaiki_format::signs::shield_min_zoom) } else { 0 };
        cw.min_zoom = label.1.min_zoom().max(cw.min_zoom).max(kind);
    });
    items.par_extend(chain_ways.par_iter().zip(chain_bbox).enumerate().map(|(i, (cw, bbox))| Item {
        kind: ITEM_CHAIN,
        aux: 0,
        min_zoom: cw.min_zoom,
        src: i as u32,
        bbox,
    }));
    index
}

/// An index item made whole for the block it's in.
enum Mat {
    Feature(Feature),
    Points(Vec<PointLabel>),
    Chain(u32),
    Nothing,
}

/// An item reaching several blocks, made whole once and kept until the last
/// of them is built: for each level, simplified once and cut into the blocks
/// it reaches. So a lake spanning dozens of blocks, or a continent spanning
/// thousands, is assembled, simplified and cut once, not in each block.
struct Shared {
    mat: Mat,
    levels: Vec<std::sync::OnceLock<HashMap<(u32, u32), Piece>>>,
}

/// A block's item: made for it alone, or shared with other blocks.
enum Held {
    Own(Mat),
    Shared(Arc<Shared>),
}

/// A block: one tile at `zoom`, at (`x`, `y`).
#[derive(Clone, Copy)]
struct BlockId {
    zoom: u8,
    x: u32,
    y: u32,
}

impl Held {
    fn mat(&self) -> &Mat {
        match self {
            Held::Own(m) => m,
            Held::Shared(s) => &s.mat,
        }
    }

    /// A feature's pieces over `range`, part of `block`, at the `li`th
    /// level of its group.
    fn pieces(&self, f: &Feature, li: usize, level: Level, block: BlockId, range: Range) -> Vec<(TileId, Piece)> {
        let piece = match self {
            Held::Own(_) => simplified(f, level),
            Held::Shared(s) => {
                let cut = s.levels[li].get_or_init(|| simplified(f, level).map_or_else(HashMap::new, |p| cut_blocks(f, level, p, block.zoom)));
                cut.get(&(block.x, block.y)).cloned()
            }
        };
        piece.map_or_else(Vec::new, |p| split_feature(f, level, p, range))
    }
}

/// A feature's simplified geometry cut into the blocks (tiles at `block_zoom`)
/// it reaches.
fn cut_blocks(f: &Feature, level: Level, piece: Piece, block_zoom: u8) -> HashMap<(u32, u32), Piece> {
    let shift = level.z - block_zoom;
    let scale = (1u64 << level.z) as f64 * EXTENT as f64;
    let cell = EXTENT as f64 * (1u64 << shift) as f64;
    let n = (1u32 << block_zoom) - 1;
    let t = |v: f64| ((v / cell).floor().max(0.0) as u32).min(n);
    let (lo, hi) = (f.bbox.min, f.bbox.max);
    let b = FILL_BUFFER;
    let x = [t(lo[0] * scale - b), t(hi[0] * scale + b)];
    let y = [t(lo[1] * scale - b), t(hi[1] * scale + b)];
    let mut out = HashMap::new();
    split_cells(piece, shift, x, y, &mut |cx, cy, p| {
        out.insert((cx, cy), p);
    });
    out
}

fn materialize(rosm: &Rosm, index: &Index, item: &Item) -> Mat {
    match item.kind {
        ITEM_WAY => {
            let w = &rosm.ways[item.src as usize];
            let tags = rosm.tag_slice(w.tags);
            let coords = rosm.way_coords(w);
            let closed = coords.len() >= 4 && coords.first() == coords.last();
            let hash = mix(1, w.id);
            if closed && let Some(class) = fill_class(&tags) {
                let ring: Vec<P> = coords[..coords.len() - 1].iter().map(|&c| geom::project(c)).collect();
                let bbox = Rect::of(&ring);
                let points = local_points(&index.places, point_labels(&tags, Some(class)), coords[0]);
                return Mat::Feature(Feature {
                    kind: Kind::Fill(class),
                    min_zoom: class.min_zoom(),
                    geom: Geom::Area(vec![vec![ring]]),
                    bbox,
                    points,
                    hash,
                });
            }
            if let Some((class, structure)) = line_class(&tags) {
                let level = crate::classify::line_level(&tags, structure);
                let line: Vec<P> = coords.iter().map(|&c| geom::project(c)).collect();
                let bbox = Rect::of(&line);
                return Mat::Feature(Feature {
                    kind: Kind::Line(level, structure, class, 0),
                    min_zoom: line_min_zoom(&tags, class),
                    geom: Geom::Line(line, index.rests.get(&item.src).cloned()),
                    bbox,
                    points: Vec::new(),
                    hash,
                });
            }
            let ring: Vec<P> = coords[..coords.len() - 1].iter().map(|&c| geom::project(c)).collect();
            let at = geom::representative_point(&[ring]);
            let specs = local_points(&index.places, point_labels(&tags, None), coords[0]);
            Mat::Points(specs.into_iter().map(|spec| PointLabel { hash: label_hash(&spec, hash), spec, at, from: 0 }).collect())
        }
        ITEM_RELATION => {
            let r = &rosm.relations[item.src as usize];
            let tags = rosm.tag_slice(r.tags);
            let class = fill_class(&tags);
            let members = &rosm.members[r.members[0] as usize..r.members[1] as usize];
            let ways = |inner: bool| -> Vec<&[[i32; 2]]> {
                members
                    .iter()
                    .filter(|m| (rosm.str(m.role) == "inner") == inner)
                    .map(|m| rosm.way_coords(&rosm.ways[m.way as usize]))
                    .collect()
            };
            let proj = |rings: Vec<Vec<[i32; 2]>>| -> Vec<Vec<P>> {
                rings.into_iter().map(|r| r.into_iter().map(geom::project).collect()).collect()
            };
            let first = ways(false).first().and_then(|w| w.first().copied()).unwrap_or_default();
            let outers = proj(geom::assemble_rings(&ways(false)));
            let inners = proj(geom::assemble_rings(&ways(true)));
            if outers.is_empty() {
                return Mat::Nothing;
            }
            let hash = mix(3, r.id);
            let Some(class) = class else {
                // Labels only, at the largest part.
                let largest = outers.into_iter().max_by(|a, b| geom::ring_area(a).abs().total_cmp(&geom::ring_area(b).abs())).unwrap();
                let at = geom::representative_point(&[largest]);
                let specs = local_points(&index.places, point_labels(&tags, None), first);
                return Mat::Points(specs.into_iter().map(|spec| PointLabel { hash: label_hash(&spec, hash), spec, at, from: 0 }).collect());
            };
            let mut polygons: Vec<Vec<Vec<P>>> = outers.into_iter().map(|o| vec![o]).collect();
            for inner in inners {
                // The smallest outer containing it.
                let host = polygons
                    .iter_mut()
                    .filter(|p| geom::point_in_ring(inner[0], &p[0]))
                    .min_by(|a, b| geom::ring_area(&a[0]).abs().total_cmp(&geom::ring_area(&b[0]).abs()));
                if let Some(p) = host {
                    p.push(inner);
                }
            }
            let bbox = polygons.iter().map(|p| Rect::of(&p[0])).reduce(Rect::union).unwrap();
            Mat::Feature(Feature {
                kind: Kind::Fill(class),
                min_zoom: class.min_zoom(),
                geom: Geom::Area(polygons),
                bbox,
                points: local_points(&index.places, point_labels(&tags, Some(class)), first),
                hash,
            })
        }
        ITEM_BOUNDARY => {
            let w = &rosm.ways[item.src as usize];
            let line: Vec<P> = rosm.way_coords(w).iter().map(|&c| geom::project(c)).collect();
            let class = boundary_class(item.aux);
            let bbox = Rect::of(&line);
            Mat::Feature(Feature {
                kind: Kind::Line(annaiki_format::tile::LEVEL_GROUND, 0, class, 0),
                min_zoom: class.min_zoom(),
                geom: Geom::Line(line, None),
                bbox,
                points: Vec::new(),
                hash: mix(1, w.id),
            })
        }
        ITEM_NODE => {
            let n = &rosm.nodes[item.src as usize];
            let tags = rosm.tag_slice(n.tags);
            let at = geom::project(n.coord);
            let hash = mix(0, n.id);
            if let Some((class, priority)) = place_label(&tags, &index.populations, index.seats.of(item.src))
                && let Some(name) = tags.get("name")
            {
                let spec = PointSpec { class, priority, text: Some(local(&index.places, name.into(), n.coord)), icon: 0, cue: false };
                let from = settlement_from(class, priority).map_or(0, |z| (z * 16.0).ceil() as u32);
                return Mat::Points(vec![PointLabel { hash: label_hash(&spec, hash), spec, at, from }]);
            }
            let specs = local_points(&index.places, point_labels(&tags, None), n.coord);
            Mat::Points(specs.into_iter().map(|spec| PointLabel { hash: label_hash(&spec, hash), spec, at, from: 0 }).collect())
        }
        ITEM_CHAIN => Mat::Chain(item.src),
        ITEM_LAND => {
            let rings: Vec<Vec<P>> =
                index.land[item.src as usize].iter().map(|r| r.iter().map(|&c| geom::project(c)).collect()).collect();
            let bbox = Rect::of(&rings[0]);
            Mat::Feature(Feature {
                kind: Kind::Fill(FillClass::Land),
                min_zoom: FillClass::Land.min_zoom(),
                geom: Geom::Area(vec![rings]),
                bbox,
                points: Vec::new(),
                hash: mix(4, item.src as i64),
            })
        }
        ITEM_LEAD => {
            let (way, lead) = &index.leads[item.src as usize];
            let tags = rosm.tag_slice(rosm.ways[*way as usize].tags);
            let Some((class, structure)) = line_class(&tags) else { return Mat::Nothing };
            let level = crate::classify::line_level(&tags, structure);
            let points: Vec<P> = lead.runs.iter().flatten().map(|p| p.0).collect();
            let side = if lead.right { tile::LEAD_RIGHT } else { tile::LEAD_LEFT };
            Mat::Feature(Feature {
                kind: Kind::Line(level, structure, class, side),
                min_zoom: item.min_zoom,
                geom: Geom::Lead(lead.runs.clone()),
                bbox: Rect::of(&points),
                points: Vec::new(),
                hash: mix(6, item.src as i64),
            })
        }
        _ => Mat::Nothing,
    }
}

/// A stretch of a label chain within reach of a block, its ways joined,
/// each point with its distance along the whole chain.
#[derive(Clone)]
struct Run {
    label: u32,
    line: Vec<(P, f64)>,
    bbox: Rect,
    /// Each way's end in `line` (exclusive) and its [`ChainWay::min_zoom`].
    ways: Vec<(usize, u8)>,
}

impl Run {
    /// Its stretches over ways shown at `level`.
    fn shown(&self, level: Level) -> Vec<std::borrow::Cow<'_, Run>> {
        if self.ways.iter().all(|w| level.includes(w.1)) {
            return vec![std::borrow::Cow::Borrowed(self)];
        }
        let mut out = Vec::new();
        let mut cut = |a: usize, b: usize| {
            if b >= a + 2 {
                let line = self.line[a..b].to_vec();
                let bbox = Rect::of(&line.iter().map(|p| p.0).collect::<Vec<_>>());
                out.push(std::borrow::Cow::Owned(Run { label: self.label, line, bbox, ways: Vec::new() }));
            }
        };
        let (mut start, mut end) = (None, 0usize);
        for &(next, z) in &self.ways {
            // A way after the first starts at the last one's end point.
            let first = end.saturating_sub(1);
            if level.includes(z) {
                start.get_or_insert(first);
            } else if let Some(a) = start.take() {
                cut(a, end);
            }
            end = next;
        }
        if let Some(a) = start {
            cut(a, end);
        }
        out
    }
}

/// How closely label paths follow their roads, in projected units: a pixel
/// at zoom 14, at every level alike.
const LABEL_PATH_TOLERANCE: f64 = 1.0 / (tile::TILE_PIXELS * 16384.0);

/// Join the chain ways a block has into runs of consecutive ways.
fn runs(rosm: &Rosm, index: &Index, mut ways: Vec<u32>) -> Vec<Run> {
    let cw = |i: u32| &index.chain_ways[i as usize];
    ways.sort_unstable_by_key(|&i| (cw(i).chain, cw(i).seq));
    let groups: Vec<&[u32]> = ways.chunk_by(|&a, &b| cw(a).chain == cw(b).chain && cw(a).seq + 1 == cw(b).seq).collect();
    groups
        .par_iter()
        .map(|group| {
            let mut line: Vec<(P, f64)> = Vec::new();
            let mut ways = Vec::with_capacity(group.len());
            for &i in group.iter() {
                let c = cw(i);
                let coords = rosm.way_coords(&rosm.ways[c.way as usize]);
                let mut pts: Vec<P> = coords.iter().map(|&c| geom::project(c)).collect();
                if c.reversed {
                    pts.reverse();
                }
                // Each way simplified alone, ends kept, to one fine tolerance
                // whatever the zoom: every level and block then lays labels
                // along the same vertices, so an anchor (a distance along
                // the chain) falls on the same spot in all of them. Distances
                // are measured on the full geometry.
                let keep = geom::simplify_mask(&pts, LABEL_PATH_TOLERANCE);
                let mut along = c.along;
                // Each way after the first starts where the last ended.
                let skip = usize::from(!line.is_empty());
                for (k, p) in pts.iter().enumerate() {
                    if k > 0 {
                        let q = pts[k - 1];
                        along += ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt() * path_units();
                    }
                    if k >= skip && keep[k] {
                        line.push((*p, along));
                    }
                }
                ways.push((line.len(), c.min_zoom));
            }
            let bbox = Rect::of(&line.iter().map(|p| p.0).collect::<Vec<_>>());
            Run { label: index.chains[cw(group[0]).chain as usize], line, bbox, ways }
        })
        .collect()
}

/// A feature's geometry within one tile, in tile units.
#[derive(Clone)]
enum Piece {
    Lines(Vec<Vec<P>>),
    Polygons(Vec<Vec<Vec<P>>>),
    /// Ramps' leads, each point with its code.
    Lead(Vec<Vec<(P, f64)>>),
    /// A labelled line, clipped generously to lay text along. Each point
    /// carries how far along its whole chain it lies, measured on the chain's
    /// full geometry, so every zoom agrees whatever it simplified away.
    LabelPath(Vec<Vec<(P, f64)>>),
}

fn tile_rect(x0: u32, y0: u32, x1: u32, y1: u32, buffer: f64) -> Rect {
    let e = EXTENT as f64;
    Rect {
        min: [x0 as f64 * e - buffer, y0 as f64 * e - buffer],
        max: [(x1 + 1) as f64 * e + buffer, (y1 + 1) as f64 * e + buffer],
    }
}

/// Recursively halve the tile range, clipping as we go.
fn split(piece: Piece, z: u8, x: [u32; 2], y: [u32; 2], out: &mut Vec<(TileId, Piece)>) {
    split_cells(piece, 0, x, y, &mut |cx, cy, p| out.push((TileId::new(z, cx, cy), p)));
}

/// Recursively halve a range of cells, each `1 << shift` tiles square,
/// clipping as we go, and hand each cell its piece.
fn split_cells(piece: Piece, shift: u8, x: [u32; 2], y: [u32; 2], out: &mut dyn FnMut(u32, u32, Piece)) {
    let buffer = match piece {
        Piece::Lines(_) | Piece::Lead(_) => 0.0,
        Piece::Polygons(_) => FILL_BUFFER,
        Piece::LabelPath(_) => LABEL_BUFFER,
    };
    let rect = |x: [u32; 2], y: [u32; 2]| tile_rect(x[0] << shift, y[0] << shift, ((x[1] + 1) << shift) - 1, ((y[1] + 1) << shift) - 1, buffer);
    let clip = |piece: &Piece, r: Rect| -> Option<Piece> {
        match piece {
            Piece::Lines(lines) => {
                let v: Vec<Vec<P>> = lines.iter().flat_map(|l| geom::clip_line(l, r)).collect();
                (!v.is_empty()).then_some(Piece::Lines(v))
            }
            Piece::LabelPath(paths) => {
                let v: Vec<Vec<(P, f64)>> = paths.iter().flat_map(|l| geom::clip_line_refs(l, r)).collect();
                (!v.is_empty()).then_some(Piece::LabelPath(v))
            }
            Piece::Lead(runs) => {
                let v: Vec<Vec<(P, f64)>> = runs.iter().flat_map(|l| geom::clip_line_refs(l, r)).collect();
                (!v.is_empty()).then_some(Piece::Lead(v))
            }
            Piece::Polygons(polys) => {
                let v: Vec<Vec<Vec<P>>> = polys
                    .iter()
                    .filter_map(|rings| {
                        let outer = geom::clip_ring(&rings[0], r);
                        // Clipping a concave ring can leave a sliver of no
                        // area along the edge where none of it is inside.
                        if outer.len() < 3 || geom::ring_area(&outer).abs() < 0.5 {
                            return None;
                        }
                        let mut p = vec![outer];
                        p.extend(rings[1..].iter().map(|h| geom::clip_ring(h, r)).filter(|h| h.len() >= 3));
                        Some(p)
                    })
                    .collect();
                (!v.is_empty()).then_some(Piece::Polygons(v))
            }
        }
    };
    if x[0] == x[1] && y[0] == y[1] {
        if let Some(p) = clip(&piece, rect(x, y)) {
            out(x[0], y[0], p);
        }
        return;
    }
    let halves = if x[1] - x[0] >= y[1] - y[0] {
        let m = (x[0] + x[1]) / 2;
        [([x[0], m], y), ([m + 1, x[1]], y)]
    } else {
        let m = (y[0] + y[1]) / 2;
        [(x, [y[0], m]), (x, [m + 1, y[1]])]
    };
    for (hx, hy) in halves {
        if let Some(p) = clip(&piece, rect(hx, hy)) {
            split_cells(p, shift, hx, hy, out);
        }
    }
}

/// Tiles `x[0]..=x[1]`, `y[0]..=y[1]` at a zoom.
#[derive(Clone, Copy, Debug)]
struct Range {
    x: [u32; 2],
    y: [u32; 2],
}

impl Range {
    /// The tiles at zoom `z` under tile (`x`, `y`) at zoom `pz`.
    fn under(pz: u8, x: u32, y: u32, z: u8) -> Self {
        let s = z - pz;
        Range { x: [x << s, ((x + 1) << s) - 1], y: [y << s, ((y + 1) << s) - 1] }
    }

    /// The tiles at zoom `z` over a projected rectangle.
    fn over(r: Rect, z: u8) -> Self {
        let n = (1u32 << z) - 1;
        let s = (1u64 << z) as f64;
        let t = |v: f64| ((v * s).floor().max(0.0) as u32).min(n);
        Range { x: [t(r.min[0]), t(r.max[0])], y: [t(r.min[1]), t(r.max[1])] }
    }

    fn and(self, o: Range) -> Option<Range> {
        let r = Range { x: [self.x[0].max(o.x[0]), self.x[1].min(o.x[1])], y: [self.y[0].max(o.y[0]), self.y[1].min(o.y[1])] };
        (r.x[0] <= r.x[1] && r.y[0] <= r.y[1]).then_some(r)
    }

    fn contains(self, x: u32, y: u32) -> bool {
        (self.x[0]..=self.x[1]).contains(&x) && (self.y[0]..=self.y[1]).contains(&y)
    }
}

/// Split a piece over the tiles of `range` its bbox (in tile units) covers.
fn split_bbox(piece: Piece, z: u8, bbox: Rect, buffer: f64, range: Range) -> Vec<(TileId, Piece)> {
    let n = (1u32 << z) - 1;
    let e = EXTENT as f64;
    let t = |v: f64| ((v / e).floor().max(0.0) as u32).min(n);
    let covered = Range { x: [t(bbox.min[0] - buffer), t(bbox.max[0] + buffer)], y: [t(bbox.min[1] - buffer), t(bbox.max[1] + buffer)] };
    let Some(r) = covered.and(range) else { return Vec::new() };
    let mut out = Vec::new();
    split(piece, z, r.x, r.y, &mut out);
    out
}

/// A data zoom and the display zooms it serves, up to the next data zoom.
#[derive(Clone, Copy, Debug)]
struct Level {
    z: u8,
    /// The first display zoom the next level serves; 255 for the last.
    next: u8,
}

impl Level {
    fn last(self) -> bool {
        self.next == u8::MAX
    }

    /// Whether a class first shown at `min_zoom` is in this level's tiles:
    /// anything shown before the next level takes over. The last level
    /// carries everything, overzoomed.
    fn includes(self, min_zoom: u8) -> bool {
        min_zoom < self.next
    }

    /// How much larger than its own zoom this level's tiles are seen at the
    /// deepest display zoom it serves, which is what it's generalised for.
    fn magnification(self) -> f64 {
        if self.last() { 1.0 } else { ((self.next - 1 - self.z) as f64).exp2() }
    }
}

/// A run's label path pieces: smoothed more than its stroke, since glyphs
/// follow it, and clipped with room to spare.
fn label_pieces(run: &Run, level: Level, range: Range) -> Vec<(TileId, Piece)> {
    let z = level.z;
    let scale = (1u64 << z) as f64 * EXTENT as f64;
    // Not simplified per level: see `runs`.
    let l: Vec<(P, f64)> = run.line.iter().map(|&(p, a)| ([p[0] * scale, p[1] * scale], a)).collect();
    let b = &run.bbox;
    let bbox = Rect { min: [b.min[0] * scale, b.min[1] * scale], max: [b.max[0] * scale, b.max[1] * scale] };
    split_bbox(Piece::LabelPath(vec![l]), z, bbox, LABEL_BUFFER, range)
}

/// How far a level's geometry may stray from the truth, in tile units at its
/// zoom, and the smallest area it keeps: half a pixel and two square pixels
/// at the deepest display zoom it serves, or at the last level, detail for
/// overzooming.
fn tolerance(level: Level) -> (f64, f64) {
    let px = EXTENT as f64 / tile::TILE_PIXELS;
    let m = level.magnification();
    if level.last() { (1.0, 4.0) } else { (0.5 * px / m, 2.0 * px * px / (m * m)) }
}

/// How far a level's tiles simplify their joined lines again (see
/// `encode_tile`): half its tolerance, the other half going on each way by
/// itself. Not the last level, whose detail is kept for overzooming.
fn line_retolerance(level: Level) -> f64 {
    if level.last() { 0.0 } else { 0.5 * tolerance(level).0 }
}

/// A feature simplified for a level, in tile units at its zoom, within the
/// level's tolerance, less what its tile takes simplifying the line again.
/// None if nothing's left of it.
fn simplified(f: &Feature, level: Level) -> Option<Piece> {
    let scale = (1u64 << level.z) as f64 * EXTENT as f64;
    let (tolerance, min_area) = tolerance(level);
    let w = |p: &P| [p[0] * scale, p[1] * scale];
    Some(match &f.geom {
        Geom::Line(line, rest) => {
            let line = match rest.clone().filter(|_| level.last()) {
                Some(r) if r.len() < 2 => return None,
                Some(r) => &line[r],
                None => &line[..],
            };
            let l: Vec<P> = line.iter().map(w).collect();
            Piece::Lines(vec![geom::simplify(&l, tolerance - line_retolerance(level))])
        }
        // Drawn only where roads are seen close.
        Geom::Lead(runs) if level.last() => Piece::Lead(runs.iter().map(|r| r.iter().map(|&(p, c)| (w(&p), c as f64)).collect()).collect()),
        Geom::Lead(_) => return None,
        Geom::Area(polys) => {
            let polys: Vec<Vec<Vec<P>>> = polys
                .iter()
                .filter_map(|rings| {
                    let outer: Vec<P> = rings[0].iter().map(w).collect();
                    if geom::ring_area(&outer).abs() < min_area {
                        return None;
                    }
                    let mut p = vec![geom::simplify_ring(&outer, tolerance)?];
                    for h in &rings[1..] {
                        let h: Vec<P> = h.iter().map(w).collect();
                        if geom::ring_area(&h).abs() >= min_area
                            && let Some(h) = geom::simplify_ring(&h, tolerance)
                        {
                            p.push(h);
                        }
                    }
                    Some(p)
                })
                .collect();
            if polys.is_empty() {
                return None;
            }
            Piece::Polygons(polys)
        }
    })
}

/// A feature's simplified geometry split over the tiles of `range`.
fn split_feature(f: &Feature, level: Level, piece: Piece, range: Range) -> Vec<(TileId, Piece)> {
    let scale = (1u64 << level.z) as f64 * EXTENT as f64;
    let bbox = Rect { min: [f.bbox.min[0] * scale, f.bbox.min[1] * scale], max: [f.bbox.max[0] * scale, f.bbox.max[1] * scale] };
    split_bbox(piece, level.z, bbox, FILL_BUFFER, range)
}

/// The closest the viewer goes.
const MAX_DISPLAY_ZOOM: f64 = 20.0;

/// Smallest area, in square pixels at the tile's zoom, worth a label of
/// each class.
fn label_min_area(class: LabelClass) -> f64 {
    use LabelClass::*;
    match class {
        Water => 3000.0,
        Park => 1500.0,
        Parking => 250.0,
        Landmark => 150.0,
        HouseNumber => 30.0,
        _ => 0.0,
    }
}

/// Labels for an area's piece in one tile, at the representative point of
/// its largest polygon there. Large areas get one per tile they cover; the
/// renderer shows a name once on screen.
fn area_point_labels(f: &Feature, polys: &[Vec<Vec<P>>], level: Level, out: &mut Vec<PointLabel>) {
    let Some(largest) = polys.iter().max_by(|a, b| geom::ring_area(&a[0]).abs().total_cmp(&geom::ring_area(&b[0]).abs())) else {
        return;
    };
    let px2 = (EXTENT as f64 / tile::TILE_PIXELS).powi(2);
    // Tiles are seen larger than their own zoom, overzoomed ones far larger.
    let scale = if level.last() { 1.0 / 16.0 } else { 1.0 / level.magnification().powi(2) };
    let area = geom::ring_area(&largest[0]).abs() / px2;
    let mut at = None;
    for spec in &f.points {
        if !level.includes(spec.class.min_zoom()) {
            continue;
        }
        // Too small for the label at this level: the last level's from
        // where it's seen big enough, as far in as the map goes.
        let mut from = 0;
        if area < label_min_area(spec.class) * scale {
            let zoom = level.z as f64 + 0.5 * (label_min_area(spec.class) / area).log2();
            if !level.last() || !zoom.is_finite() || zoom > MAX_DISPLAY_ZOOM {
                continue;
            }
            from = (zoom * 16.0).ceil() as u32;
        }
        let at = *at.get_or_insert_with(|| geom::representative_point(largest));
        out.push(PointLabel { spec: spec.clone(), at, hash: label_hash(spec, f.hash), from });
    }
}

/// A line batch's level, structure, class, and lead side.
type LineKey = (u8, u8, LineClass, u8);

/// Accumulates one tile's batches.
#[derive(Default)]
struct TileContent {
    fills: BTreeMap<FillClass, Vec<Vec<Vec<P>>>>,
    lines: BTreeMap<LineKey, Vec<Vec<P>>>,
    /// Ramps' leads, each point with its code.
    leads: BTreeMap<LineKey, Vec<Vec<(P, f64)>>>,
    /// Label paths by their text, each point with its distance along its chain.
    paths: BTreeMap<LabelText, Vec<Vec<(P, f64)>>>,
    points: Vec<PointLabel>,
}

type Shaped = foldhash::HashMap<Arc<str>, (Vec<Glyph>, u16)>;

struct Encoder {
    batches: Vec<Batch>,
    data: Vec<u8>,
}

impl Encoder {
    fn align(&mut self) -> u32 {
        let n = self.data.len().next_multiple_of(16);
        self.data.resize(n, 0);
        n as u32
    }

    fn push_points(&mut self, points: &[[i16; 2]]) -> u32 {
        let at = self.align();
        self.data.extend_from_slice(bytemuck::cast_slice(points));
        at
    }

    fn push_indices(&mut self, indices: &[u16]) -> u32 {
        let at = self.align();
        self.data.extend_from_slice(bytemuck::cast_slice(indices));
        at
    }
}

fn q(p: P, origin: P) -> [i16; 2] {
    let c = |v: f64| v.round().clamp(-32767.0, 32767.0) as i16;
    [c(p[0] - origin[0]), c(p[1] - origin[1])]
}

/// Emit a fill class's polygons as point streams + indices, starting a new
/// batch whenever a stream would outgrow u16 indices.
fn encode_fills(enc: &mut Encoder, class: FillClass, polys: &[Vec<Vec<P>>], origin: P, earcut: &mut earcut::Earcut<f64>) {
    let lo = -FILL_BUFFER as i16;
    let hi = (EXTENT as f64 + FILL_BUFFER) as i16;
    let seam = |a: [i16; 2], b: [i16; 2]| {
        (a[0] == b[0] && (a[0] == lo || a[0] == hi)) || (a[1] == b[1] && (a[1] == lo || a[1] == hi))
    };
    let mut stream: Vec<[i16; 2]> = Vec::new();
    let mut indices: Vec<u16> = Vec::new();
    let mut flat: Vec<[f64; 2]> = Vec::new();
    let mut holes: Vec<u32> = Vec::new();
    let mut tris: Vec<u32> = Vec::new();
    let flush = |enc: &mut Encoder, stream: &mut Vec<[i16; 2]>, indices: &mut Vec<u16>| {
        if indices.is_empty() {
            stream.clear();
            return;
        }
        let points_offset = enc.push_points(stream);
        let index_offset = enc.push_indices(indices);
        enc.batches.push(Batch {
            kind: KIND_FILL,
            class: class as u8,
            points_offset,
            point_count: stream.len() as u32,
            index_offset,
            index_count: indices.len() as u32,
            ..Default::default()
        });
        stream.clear();
        indices.clear();
    };
    for poly in polys {
        // Quantize and drop repeated points.
        let rings: Vec<Vec<[i16; 2]>> = poly
            .iter()
            .map(|r| {
                let mut v: Vec<[i16; 2]> = r.iter().map(|&p| q(p, origin)).collect();
                v.dedup();
                while v.len() > 1 && v.first() == v.last() {
                    v.pop();
                }
                v
            })
            .filter(|r| r.len() >= 3)
            .collect();
        if rings.is_empty() {
            continue;
        }
        let total: usize = rings.iter().map(|r| r.len() * 2 + 4).sum();
        if total > u16::MAX as usize {
            continue; // A single polygon this large at one tile is a data error.
        }
        if stream.len() + total > u16::MAX as usize {
            flush(enc, &mut stream, &mut indices);
        }
        flat.clear();
        holes.clear();
        // Stream position of each flattened vertex.
        let mut position: Vec<u16> = Vec::new();
        for (ri, ring) in rings.iter().enumerate() {
            if ri > 0 {
                holes.push(flat.len() as u32);
            }
            // Start just after a seam edge, so the seam becomes the closing
            // edge and can simply be left out.
            let n = ring.len();
            let seamed = (0..n).find(|&i| seam(ring[(i + n - 1) % n], ring[i]));
            let start = seamed.unwrap_or(0);
            // Whole, it's closed between guards (see the tile format).
            let whole = seamed.is_none();
            if !stream.is_empty() || whole {
                if stream.last().is_some_and(|p| p[0] == BREAK) {
                    stream.last_mut().unwrap()[1] |= BREAK_GUARD_AFTER * whole as i16;
                } else {
                    stream.push([BREAK, BREAK_GUARD_AFTER * whole as i16]);
                }
            }
            if whole {
                stream.push(ring[n - 1]);
            }
            for k in 0..n {
                let v = ring[(start + k) % n];
                if k > 0 && seam(ring[(start + k - 1) % n], v) {
                    stream.push([BREAK, 0]);
                }
                position.push(stream.len() as u16);
                stream.push(v);
                flat.push([v[0] as f64, v[1] as f64]);
            }
            if whole {
                stream.extend([ring[0], ring[1 % n], [BREAK, BREAK_GUARD_BEFORE]]);
            }
        }
        earcut.earcut(flat.iter().copied(), &holes, &mut tris);
        indices.extend(tris.iter().map(|&i| position[i as usize]));
    }
    flush(enc, &mut stream, &mut indices);
}

/// Join a class's line pieces end to end into polylines: where exactly two
/// ends meet, and where more do, those that carry on most nearly straight,
/// pair by pair. So a polyline's ends are where the road really ends (a
/// bridge's abutments, a dead end, the tile's edge) or turns off at a
/// junction, not wherever its ways were split or the two carriageways of a
/// divided road happen to meet at a point at this zoom. Joins draw round,
/// as the caps they replace did, so nothing changes on screen but the
/// number of pieces and where the tile's simplification may smooth over.
fn join_pieces(mut lines: Vec<Vec<[i16; 2]>>) -> Vec<Vec<[i16; 2]>> {
    // The ends of piece i are 2i (its start) and 2i + 1 (its end).
    const NONE: usize = usize::MAX;
    let point = |l: &[[i16; 2]], e: usize| if e.is_multiple_of(2) { l[0] } else { l[l.len() - 1] };
    // The way a piece leaves the point at its end, as a unit vector.
    let away = |l: &[[i16; 2]], e: usize| {
        let (p, q) = if e.is_multiple_of(2) { (l[0], l[1]) } else { (l[l.len() - 1], l[l.len() - 2]) };
        let d = [q[0] as f64 - p[0] as f64, q[1] as f64 - p[1] as f64];
        let n = d[0].hypot(d[1]).max(1e-9);
        [d[0] / n, d[1] / n]
    };
    let mut ends: HashMap<[i16; 2], Vec<usize>> = HashMap::new();
    for (i, l) in lines.iter().enumerate() {
        for e in [2 * i, 2 * i + 1] {
            ends.entry(point(l, e)).or_default().push(e);
        }
    }
    let mut partner = vec![NONE; 2 * lines.len()];
    // Deterministic whatever the hash order: pairs depend only on the ends at
    // each point, which are listed in piece order.
    for v in ends.values() {
        if v.len() == 2 {
            // A piece's own two ends meeting is a closed loop; it stays one.
            if v[0] / 2 != v[1] / 2 {
                partner[v[0]] = v[1];
                partner[v[1]] = v[0];
            }
            continue;
        }
        // Carrying on within 60° of straight, straightest first.
        let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
        for (k, &a) in v.iter().enumerate() {
            for &b in &v[k + 1..] {
                let (da, db) = (away(&lines[a / 2], a), away(&lines[b / 2], b));
                let dot = da[0] * db[0] + da[1] * db[1];
                if a / 2 != b / 2 && dot < -0.5 {
                    pairs.push((dot, a, b));
                }
            }
        }
        pairs.sort_by(|x, y| x.0.total_cmp(&y.0).then((x.1, x.2).cmp(&(y.1, y.2))));
        for (_, a, b) in pairs {
            if partner[a] == NONE && partner[b] == NONE {
                partner[a] = b;
                partner[b] = a;
            }
        }
    }
    // Pieces and their pairings form paths and cycles: walk each from its
    // first piece (or, around a cycle, from where it was found).
    let mut used = vec![false; lines.len()];
    let mut out = Vec::new();
    for s in 0..lines.len() {
        if used[s] {
            continue;
        }
        // Back to the first piece, and which way it runs.
        let (mut i, mut forward) = (s, true);
        loop {
            let p = partner[if forward { 2 * i } else { 2 * i + 1 }];
            if p == NONE || p / 2 == s {
                break;
            }
            (i, forward) = (p / 2, !p.is_multiple_of(2));
        }
        let mut chain: Vec<[i16; 2]> = Vec::new();
        loop {
            used[i] = true;
            let mut l = std::mem::take(&mut lines[i]);
            if !forward {
                l.reverse();
            }
            let skip = usize::from(!chain.is_empty());
            chain.extend(l.into_iter().skip(skip));
            let p = partner[if forward { 2 * i + 1 } else { 2 * i }];
            if p == NONE || used[p / 2] {
                break;
            }
            (i, forward) = (p / 2, p.is_multiple_of(2));
        }
        out.push(chain);
    }
    out
}

/// Simplify a joined polyline within `tolerance`, keeping the points in
/// `keep` (where other polylines end, which their ends are judged by).
fn resimplify(line: &[[i16; 2]], tolerance: f64, keep: &HashSet<[i16; 2]>) -> Vec<[i16; 2]> {
    if line.len() <= 2 {
        return line.to_vec();
    }
    let pts: Vec<P> = line.iter().map(|p| [p[0] as f64, p[1] as f64]).collect();
    // Runs between kept points, each simplified with its ends fixed. A closed
    // loop is split at its farthest point too, so it can't fold to nothing.
    let mut cuts: Vec<usize> = (1..line.len() - 1).filter(|&i| keep.contains(&line[i])).collect();
    if line[0] == line[line.len() - 1] && cuts.is_empty() {
        let far = (1..line.len() - 1)
            .max_by(|&i, &j| {
                let d = |k: usize| (pts[k][0] - pts[0][0]).powi(2) + (pts[k][1] - pts[0][1]).powi(2);
                d(i).total_cmp(&d(j)).then(j.cmp(&i))
            })
            .unwrap();
        cuts.push(far);
    }
    let mut bounds = vec![0];
    bounds.extend(cuts);
    bounds.push(line.len() - 1);
    let mut out = vec![line[0]];
    for w in bounds.windows(2) {
        let mask = geom::simplify_mask(&pts[w[0]..=w[1]], tolerance);
        out.extend(line[w[0]..=w[1]].iter().zip(&mask).skip(1).filter(|(_, k)| **k).map(|(p, _)| *p));
    }
    out
}

/// `line_tolerance`: how far the joined lines may be simplified (see
/// `line_retolerance`).
fn encode_tile(id: TileId, content: &TileContent, line_tolerance: f64, shaped: &Shaped, earcut: &mut earcut::Earcut<f64>) -> Vec<u8> {
    let origin = [id.x as f64 * EXTENT as f64, id.y as f64 * EXTENT as f64];
    let mut enc = Encoder { batches: Vec::new(), data: Vec::new() };
    for (&class, polys) in &content.fills {
        encode_fills(&mut enc, class, polys, origin, earcut);
    }
    // Each class's pieces joined, at its level and structure.
    let joined: Vec<(LineKey, Vec<Vec<[i16; 2]>>)> = content
        .lines
        .iter()
        .map(|(&key, lines)| {
            let quantized: Vec<Vec<[i16; 2]>> = lines
                .iter()
                .map(|l| {
                    let mut v: Vec<[i16; 2]> = l.iter().map(|&p| q(p, origin)).collect();
                    v.dedup();
                    v
                })
                .filter(|v| v.len() >= 2)
                .collect();
            (key, join_pieces(quantized))
        })
        .collect();
    // Joined, simplified again: across where the ways were split, and along
    // the stretches the divided road's carriageways now share. Every point a
    // polyline ends at stays on the lines through it, so its end is judged
    // as before (see `end_flags`).
    let ends: HashSet<[i16; 2]> = joined.iter().flat_map(|(_, ls)| ls.iter().flat_map(|l| [l[0], l[l.len() - 1]])).collect();
    let joined: Vec<(LineKey, Vec<Vec<[i16; 2]>>)> = if line_tolerance > 0.0 {
        joined.into_iter().map(|(key, lines)| (key, lines.iter().map(|l| resimplify(l, line_tolerance, &ends)).collect())).collect()
    } else {
        joined
    };
    // What meets at each vertex: the levels and structures of the lines
    // through it, so a polyline's end can tell a dead end or a junction on
    // its own level from where the road goes on at another (a bridge's
    // abutment, a tunnel's portal).
    let mut at: HashMap<[i16; 2], Vec<((u8, u8), u32)>> = HashMap::new();
    for ((level, structure, _, _), lines) in &joined {
        for l in lines {
            // Each polyline once at each point it passes, however often.
            let mut seen: Vec<[i16; 2]> = l.clone();
            seen.sort_unstable();
            seen.dedup();
            for p in seen {
                let v = at.entry(p).or_default();
                match v.iter_mut().find(|e| e.0 == (*level, *structure)) {
                    Some(e) => e.1 += 1,
                    None => v.push(((*level, *structure), 1)),
                }
            }
        }
    }
    // Draw order between levels and structures: tunnels under everything
    // else, then by level.
    let rank = |level: u8, structure: u8| (structure != STRUCT_TUNNEL, level);
    let end_flags = |p: [i16; 2], level: u8, structure: u8| -> i16 {
        // Cut off by the tile: the piece in the next tile carries on from
        // the same edge, and the two meet there cut, each pixel drawn once.
        let edge = p[0] == 0 || p[1] == 0 || p[0] == EXTENT as i16 || p[1] == EXTENT as i16;
        if edge {
            return END_EDGE;
        }
        let v = &at[&p];
        // Another line of its own level and structure here, besides itself:
        // a junction, where round caps fill the corners.
        if v.iter().any(|e| e.0 == (level, structure) && e.1 > 1) {
            return 0;
        }
        // Where the road goes on drawn under it (a bridge's abutment over
        // the road it rises from, a road at a tunnel's portal), this end is
        // cut, and the road below runs on round under the cut, its edges
        // unbroken. The end drawn underneath keeps its round cap.
        let below: Vec<(u8, u8)> = v.iter().map(|e| e.0).filter(|&(l, s)| rank(l, s) < rank(level, structure)).collect();
        if below.is_empty() {
            return 0;
        }
        let tunnel = structure != STRUCT_TUNNEL && below.iter().any(|&(_, s)| s == STRUCT_TUNNEL);
        END_TRANSITION | if tunnel { END_TUNNEL } else { 0 }
    };
    for ((level, structure, class, _), lines) in &joined {
        let (level, structure) = (*level, *structure);
        // Polylines between break markers, each marker carrying the flags of
        // the ends either side of it: the low bits the end before it, the
        // next four the start after it.
        let mut stream: Vec<[i16; 2]> = Vec::new();
        let mut before = 0i16;
        for l in lines {
            let start = end_flags(l[0], level, structure);
            stream.push([BREAK, before | start << 4]);
            stream.extend_from_slice(l);
            before = end_flags(l[l.len() - 1], level, structure);
        }
        if stream.is_empty() {
            continue;
        }
        stream.push([BREAK, before]);
        let points_offset = enc.push_points(&stream);
        enc.batches.push(Batch {
            kind: KIND_LINE,
            class: *class as u8,
            structure,
            level,
            points_offset,
            point_count: stream.len() as u32,
            ..Default::default()
        });
    }
    // Ramps' leads: a polyline a segment, the markers between giving each
    // point's code (see `tile::LEAD_RIGHT`), cut sharp at the tile's edge.
    for (&(level, structure, class, side), runs) in &content.leads {
        let edge = |p: [i16; 2]| if p[0] == 0 || p[1] == 0 || p[0] == EXTENT as i16 || p[1] == EXTENT as i16 { END_EDGE } else { 0 };
        let mark = |code: f64, flags: i16| ((code.round().clamp(0.0, 255.0) as u16) << 8) as i16 | flags;
        let mut stream: Vec<[i16; 2]> = Vec::new();
        for run in runs {
            let mut pts: Vec<([i16; 2], f64)> = run.iter().map(|&(p, c)| (q(p, origin), c)).collect();
            pts.dedup_by_key(|p| p.0);
            if pts.len() < 2 {
                continue;
            }
            stream.push([BREAK, mark(pts[0].1, edge(pts[0].0) << 4)]);
            for (k, w) in pts.windows(2).enumerate() {
                stream.extend_from_slice(&[w[0].0, w[1].0]);
                let last = k + 2 == pts.len();
                stream.push([BREAK, mark(w[1].1, if last { edge(w[1].0) } else { 0 })]);
            }
        }
        if stream.is_empty() {
            continue;
        }
        let points_offset = enc.push_points(&stream);
        enc.batches.push(Batch {
            kind: KIND_LINE,
            class: class as u8,
            structure,
            level,
            points_offset,
            point_count: stream.len() as u32,
            lead: side,
            ..Default::default()
        });
    }
    // Lay out: header, batch table, then data, rebasing data offsets.
    let tables = (size_of::<TileHeader>() + enc.batches.len() * size_of::<Batch>()).next_multiple_of(16) as u32;
    for b in &mut enc.batches {
        b.points_offset += tables;
        if b.index_count > 0 {
            b.index_offset += tables;
        }
    }
    let gpu_size = tables as usize + enc.data.len().next_multiple_of(16);
    let (labels, label_data) = encode_labels(content, id.z, origin, shaped, gpu_size);
    let labels_offset = gpu_size;
    let size = labels_offset + labels.len() * size_of::<Label>() + label_data.len();
    let header = TileHeader {
        magic: tile::MAGIC,
        batch_count: enc.batches.len() as u32,
        label_count: labels.len() as u32,
        size: size as u32,
        gpu_size: gpu_size as u32,
        labels_offset: labels_offset as u32,
        _pad: [0; 2],
    };
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(bytemuck::bytes_of(&header));
    out.extend_from_slice(bytemuck::cast_slice(&enc.batches));
    out.resize(tables as usize, 0);
    out.extend_from_slice(&enc.data);
    out.resize(gpu_size, 0);
    out.extend_from_slice(bytemuck::cast_slice(&labels));
    out.extend_from_slice(&label_data);
    debug_assert_eq!(out.len(), size);
    out
}

fn fnv(s: &str) -> u32 {
    s.bytes().fold(0x811c9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x01000193))
}

/// The label table and the glyph runs and paths it points into, which start
/// at `base` in the payload once the table is placed there.
fn encode_labels(content: &TileContent, z: u8, origin: P, shaped: &Shaped, base: usize) -> (Vec<Label>, Vec<u8>) {
    struct Pending {
        label: Label,
        text: Option<Arc<str>>,
        path: Option<usize>,
    }
    let inside = |p: P| {
        let (x, y) = (p[0] - origin[0], p[1] - origin[1]);
        (0.0..EXTENT as f64).contains(&x) && (0.0..EXTENT as f64).contains(&y)
    };
    let mut pending: Vec<Pending> = Vec::new();
    let mut paths: Vec<Vec<[i16; 2]>> = Vec::new();
    for p in &content.points {
        if !inside(p.at) {
            continue;
        }
        let label = Label {
            anchor: q(p.at, origin),
            class: p.spec.class as u8,
            flags: p.spec.icon | if p.spec.cue { annaiki_format::font::LABEL_CUE } else { 0 },
            priority: p.spec.priority,
            text_hash: p.hash,
            path_start: p.from,
            ..Default::default()
        };
        pending.push(Pending { label, text: p.spec.text.clone(), path: None });
    }
    let px = EXTENT as f64 / tile::TILE_PIXELS;
    for ((text, class, priority), lines) in &content.paths {
        let text_len = if *class == LabelClass::Shield {
            // Shields, about a shield's height across each.
            (text.split(';').count() as f64 * 24.0) * px
        } else {
            let Some((_, width)) = shaped.get(text) else { continue };
            *width as f64 / 64.0 * STREET_TEXT_PX * px
        };
        for chain in lines {
            // The renderer anchors labels at fixed distances along the whole
            // chain; a piece needs only to reach into the tile and be long
            // enough to ever fit the name once zoomed in a little.
            let points: Vec<P> = chain.iter().map(|p| p.0).collect();
            let len = geom::length(&points);
            if !points.iter().any(|&p| inside(p)) || len < text_len * 0.5 {
                continue;
            }
            paths.push(points.iter().map(|&p| q(p, origin)).collect());
            // Path units per tile unit of this simplified piece, so the
            // renderer measures along it as along the full geometry.
            let span = chain[chain.len() - 1].1 - chain[0].1;
            let stretch = span / (len * ((tile::PATH_UNITS_ZOOM as i32 - z as i32) as f64).exp2()).max(1e-9);
            let label = Label {
                anchor: q(points[0], origin),
                class: *class as u8,
                priority: *priority,
                text_hash: fnv(text),
                path_start: chain[0].1.round().clamp(0.0, u32::MAX as f64) as u32,
                path_stretch: (stretch * 32768.0).round().clamp(1.0, u16::MAX as f64) as u16,
                ..Default::default()
            };
            pending.push(Pending { label, text: Some(text.clone()), path: Some(paths.len() - 1) });
        }
    }
    pending.sort_by_key(|p| std::cmp::Reverse(p.label.priority));

    // Data after the table: glyph runs (shared by text), then paths.
    let mut data: Vec<u8> = Vec::new();
    let table = pending.len() * size_of::<Label>();
    let at = |data: &Vec<u8>| (base + table + data.len()) as u32;
    let mut runs: HashMap<&str, (u32, u16, u16)> = HashMap::new();
    for p in &pending {
        let Some(text) = &p.text else { continue };
        if runs.contains_key(&**text) {
            continue;
        }
        if p.label.class == LabelClass::Shield as u8 {
            // Shields are lettered at runtime from their route list: its
            // bytes stand where glyphs would, the count in bytes.
            runs.insert(text, (at(&data), text.len().min(u16::MAX as usize) as u16, 0));
            data.extend_from_slice(text.as_bytes());
            data.resize(data.len().next_multiple_of(4), 0);
            continue;
        }
        let Some((glyphs, width)) = shaped.get(text) else { continue };
        runs.insert(text, (at(&data), glyphs.len().min(u16::MAX as usize) as u16, *width));
        data.extend_from_slice(bytemuck::cast_slice(glyphs));
    }
    let mut path_offsets = Vec::with_capacity(paths.len());
    for path in &paths {
        path_offsets.push(at(&data));
        data.extend_from_slice(bytemuck::cast_slice(path));
    }
    let labels = pending
        .iter()
        .filter_map(|p| {
            // Icon-only labels have no run.
            let (offset, count, width) = match &p.text {
                Some(t) => *runs.get(&**t)?,
                None => (0, 0, 0),
            };
            let mut l = p.label;
            l.glyphs_offset = offset;
            l.glyph_count = count;
            l.width = width;
            if let Some(pi) = p.path {
                l.path_offset = path_offsets[pi];
                l.path_count = paths[pi].len().min(u16::MAX as usize) as u16;
            }
            Some(l)
        })
        .collect();
    (labels, data)
}

/// Noto Sans for labels, falling back to Noto's face for each other
/// script, then Noto Sans CJK (all its languages' forms in one face) or,
/// where that's not installed, Noto Sans JP.
pub fn default_fonts() -> Vec<std::path::PathBuf> {
    const SCRIPTS: &[&str] = &[
        "NotoNastaliqUrdu-Regular", "NotoNaskhArabicUI-Medium", "NotoSansHebrew-Medium", "NotoSansDevanagari-Medium",
        "NotoSansBengali-Medium", "NotoSansGurmukhi-Medium", "NotoSansGujarati-Medium", "NotoSansOriya-Regular",
        "NotoSansTamil-Medium", "NotoSansTelugu-Medium", "NotoSansKannada-Medium", "NotoSansMalayalam-Medium",
        "NotoSansSinhala-Medium", "NotoSansThaiLooped-Medium", "NotoSansLaoLooped-Medium", "NotoSansKhmer-Medium",
        "NotoSansMyanmar-Medium", "NotoSerifTibetan-Medium", "NotoSansGeorgian-Medium", "NotoSansArmenian-Medium",
        "NotoSansEthiopic-Medium", "NotoSansThaana-Medium", "NotoSansMongolian-Regular", "NotoSansCanadianAboriginal-Medium",
        "NotoSansCherokee-Medium", "NotoSansTifinagh-Regular", "NotoSansSyriac-Regular", "NotoSansNKo-Regular",
        "NotoSansJavanese-Regular", "NotoSansOlChiki-Medium", "NotoSansAdlam-Regular", "NotoSansYi-Regular",
        "NotoSansNewTaiLue-Medium", "NotoSansTaiTham-Medium", "NotoSansBalinese-Medium", "NotoSansSundanese-Medium",
    ];
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    let cjk = [
        home.join(".local/share/annaiki/fonts/NotoSansCJK-Medium.ttc"),
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Medium.ttc".into(),
        "/usr/share/fonts/Noto/NotoSansJP-Medium.otf".into(),
    ];
    let mut fonts = vec![std::path::PathBuf::from("/usr/share/fonts/noto/NotoSans-Medium.ttf")];
    fonts.extend(SCRIPTS.iter().map(|f| std::path::PathBuf::from(format!("/usr/share/fonts/noto/{f}.ttf"))).filter(|p| p.exists()));
    fonts.extend(cjk.into_iter().find(|p| p.exists()));
    fonts
}

pub struct Options {
    /// Data zooms, ascending.
    pub zooms: Vec<u8>,
    pub level: i32,
    /// The label font, then those it falls back to.
    pub fonts: Vec<std::path::PathBuf>,
    /// FHWA Standard Highway Signs vectors, and the Roadgeek UFO sources.
    pub signvecs: std::path::PathBuf,
    pub fhwa_fonts: std::path::PathBuf,
    /// Wikidata's populations (see `places`), for place names' ranks.
    pub populations: Option<std::path::PathBuf>,
}

/// Levels built together, in blocks of one tile at `zoom`.
struct Group {
    zoom: u8,
    levels: Vec<Level>,
}

struct Ctx<'a> {
    index: &'a Index,
    /// The area a subset was cut to, projected.
    clip: Option<Rect>,
    zstd_level: i32,
}

/// Piece order keys from this up are label runs; below, materialized items.
const RUN: u64 = 1 << 40;

/// One tile's share of a block: its pieces, by order key, and point labels.
type TileWork = (TileId, Vec<(u64, Piece)>, Vec<PointLabel>);

/// A block ready to build: its items made, its label chains' runs joined.
struct Prepared {
    bx: u32,
    by: u32,
    mats: Vec<Held>,
    runs: Vec<Run>,
}

/// Shape the texts a window of blocks shows that haven't been yet.
fn shape_texts(index: &Index, blocks: &[Prepared], shaper: &mut Shaper, shaped: &mut Shaped) {
    let mut missing: Vec<&Arc<str>> = blocks
        .par_iter()
        .flat_map_iter(|b| {
            let points = b.mats.iter().flat_map(|m| {
                let (specs, labels): (&[PointSpec], &[PointLabel]) = match m.mat() {
                    Mat::Feature(f) => (&f.points, &[]),
                    Mat::Points(ps) => (&[], ps),
                    _ => (&[], &[]),
                };
                specs.iter().filter_map(|p| p.text.as_ref()).chain(labels.iter().filter_map(|p| p.spec.text.as_ref()))
            });
            let runs = b.runs.iter().map(|r| &index.labels[r.label as usize]).filter(|l| l.1 != LabelClass::Shield).map(|l| &l.0);
            points.chain(runs)
        })
        .filter(|t| !shaped.contains_key(*t))
        .collect();
    missing.par_sort_unstable();
    missing.dedup();
    let missing: Vec<Arc<str>> = missing.into_iter().cloned().collect();
    let fonts: &Shaper = shaper;
    let (texts, raws): (Vec<Arc<str>>, Vec<crate::text::Raw>) =
        missing.into_par_iter().map_init(|| fonts.faces(), |faces, t| { let raw = Shaper::shape_with(faces, &t); (t, raw) }).unzip();
    shaper.note(&raws);
    let fonts: &Shaper = shaper;
    let runs: Vec<(Vec<Glyph>, u16)> = raws.par_iter().map(|r| fonts.glyphs_of(r)).collect();
    shaped.extend(texts.into_iter().zip(runs));
}

/// Build a block's tiles at each of its group's levels: compressed payloads
/// and raw sizes.
fn block(ctx: &Ctx, group: &Group, b: &Prepared, shaped: &Shaped) -> Vec<(TileId, Vec<u8>, usize)> {
    let index = ctx.index;
    let (bx, by, mats, runs) = (b.bx, b.by, &b.mats, &b.runs);
    let block = BlockId { zoom: group.zoom, x: bx, y: by };
    let mut out = Vec::new();
    for (li, &level) in group.levels.iter().enumerate() {
        let z = level.z;
        let mut range = Range::under(group.zoom, bx, by, z);
        if let Some(c) = ctx.clip {
            match range.and(Range::over(c, z)) {
                Some(r) => range = r,
                None => continue,
            }
        }
        let mut all: Vec<(TileId, u64, Piece)> = mats
            .par_iter()
            .enumerate()
            .filter_map(|(i, m)| match m.mat() {
                Mat::Feature(f) if level.includes(f.min_zoom) => Some((i, m, f)),
                _ => None,
            })
            .flat_map_iter(|(i, m, f)| m.pieces(f, li, level, block, range).into_iter().map(move |(id, p)| (id, i as u64, p)))
            .collect();
        all.par_extend(
            runs.par_iter().enumerate().flat_map_iter(|(i, r)| {
                r.shown(level).into_iter().flat_map(|r| label_pieces(&r, level, range)).map(move |(id, p)| (id, RUN + i as u64, p))
            }),
        );
        // Feature order within a tile follows input order, for determinism.
        all.par_sort_unstable_by_key(|(id, o, _)| (id.key(), *o));
        let mut tiles: Vec<TileWork> = Vec::new();
        for (id, o, piece) in all {
            if tiles.last().is_none_or(|t| t.0 != id) {
                tiles.push((id, Vec::new(), Vec::new()));
            }
            tiles.last_mut().unwrap().1.push((o, piece));
        }

        // Point labels go to the tile they sit in.
        let scale = (1u64 << z) as f64 * EXTENT as f64;
        let n = 1u32 << z;
        let mut points: Vec<(TileId, PointLabel)> = Vec::new();
        for m in mats {
            let Mat::Points(ps) = m.mat() else { continue };
            for l in ps.iter().filter(|l| level.includes(l.spec.class.min_zoom())) {
                if ctx.clip.is_some_and(|c| l.at[0] < c.min[0] || l.at[0] > c.max[0] || l.at[1] < c.min[1] || l.at[1] > c.max[1]) {
                    continue;
                }
                let at = [l.at[0] * scale, l.at[1] * scale];
                let t = |v: f64| ((v / EXTENT as f64) as u32).min(n - 1);
                let (x, y) = (t(at[0]), t(at[1]));
                if range.contains(x, y) {
                    points.push((TileId::new(z, x, y), PointLabel { at, ..l.clone() }));
                }
            }
        }
        // Stable, so each tile's keep their order.
        points.sort_by_key(|p| p.0.key());
        let mut lonely: Vec<TileWork> = Vec::new();
        for (id, label) in points {
            match tiles.binary_search_by_key(&id.key(), |t| t.0.key()) {
                Ok(i) => tiles[i].2.push(label),
                Err(_) => {
                    if lonely.last().is_none_or(|t| t.0 != id) {
                        lonely.push((id, Vec::new(), Vec::new()));
                    }
                    lonely.last_mut().unwrap().2.push(label);
                }
            }
        }
        tiles.extend(lonely);

        let encoded: Vec<(TileId, Vec<u8>, usize)> = tiles
            .into_par_iter()
            .map_init(
                || (earcut::Earcut::new(), Vec::new()),
                |(ec, scratch), (id, pieces, points)| {
                    let mut content = TileContent::default();
                    for (o, piece) in pieces {
                        if o >= RUN {
                            if let Piece::LabelPath(l) = piece {
                                let label = &index.labels[runs[(o - RUN) as usize].label as usize];
                                content.paths.entry(label.clone()).or_default().extend(l);
                            }
                            continue;
                        }
                        let Mat::Feature(f) = mats[o as usize].mat() else { unreachable!() };
                        match (f.kind, piece) {
                            (Kind::Fill(c), Piece::Polygons(p)) => {
                                if !f.points.is_empty() {
                                    area_point_labels(f, &p, level, &mut content.points);
                                }
                                content.fills.entry(c).or_default().extend(p)
                            }
                            (Kind::Line(v, s, c, n), Piece::Lines(l)) => content.lines.entry((v, s, c, n)).or_default().extend(l),
                            (Kind::Line(v, s, c, n), Piece::Lead(l)) => content.leads.entry((v, s, c, n)).or_default().extend(l),
                            _ => unreachable!(),
                        }
                    }
                    content.points.extend(points);
                    let mut raw = encode_tile(id, &content, line_retolerance(level), shaped, ec);
                    codec::encode(&mut raw, scratch);
                    let comp = zstd::bulk::compress(&raw, ctx.zstd_level).expect("compress");
                    (id, comp, raw.len())
                },
            )
            .collect();
        out.extend(encoded);
    }
    out
}

#[derive(Default, Clone, Copy)]
struct LevelStats {
    tiles: usize,
    raw: usize,
    comp: usize,
    max: usize,
}

pub fn build(rosm_path: &Path, out: &Path, opts: &Options) {
    let t = Instant::now();
    let file = std::fs::File::open(rosm_path).expect("open rosm");
    let map = unsafe { memmap2::Mmap::map(&file) }.expect("map rosm");
    let rosm = Rosm::new(&map).expect("parse rosm");
    let mut way_routes = crate::routes::way_routes(&rosm);
    // Exits first, so their working set is gone before tiling.
    let exits = crate::exits::extract(&rosm, &way_routes);
    crate::ingest::trim();
    eprintln!("{} corridors, {} exits; {} ({:.1?})", exits.corridors.len(), exits.exits.len(), memory(), t.elapsed());
    let empty = Rect { min: [f64::MAX; 2], max: [f64::MIN; 2] };
    let mut bounds = rosm
        .coords
        .par_iter()
        .fold(|| empty, |r, c| r.union(Rect { min: [c[0] as f64, c[1] as f64], max: [c[0] as f64, c[1] as f64] }))
        .reduce(|| empty, Rect::union);
    // A subset only has whole data inside the area it was cut to; relations
    // completed beyond it (a lake's far shore) needn't be tiled.
    let clip = rosm.bbox.map(|b| {
        bounds = Rect { min: [b[0] as f64, b[1] as f64], max: [b[2] as f64, b[3] as f64] };
        let (p, q) = (geom::project([b[0], b[3]]), geom::project([b[2], b[1]]));
        Rect { min: p, max: q }
    });
    let populations = opts.populations.as_deref().map(crate::places::Populations::load).unwrap_or_default();
    let found = std::time::Instant::now();
    let seats = crate::places::Seats::find(&rosm, &populations);
    eprintln!("{} populations from Wikidata, {} seats ({:.1?})", populations.len(), seats.len(), found.elapsed());
    let mut index = index(&rosm, &way_routes, [bounds.min[0] as i32, bounds.min[1] as i32, bounds.max[0] as i32, bounds.max[1] as i32], populations, seats);
    index.places = std::mem::take(&mut way_routes.jurisdictions).countries();
    drop(way_routes);
    crate::ingest::trim();
    eprintln!(
        "indexed {} items, {} label chains over {} ways; {} ({:.1?})",
        index.items.len(),
        index.chains.len(),
        index.chain_ways.len(),
        memory(),
        t.elapsed()
    );

    let archive = ArchiveWriter::create(
        out,
        Meta {
            min_zoom: opts.zooms[0],
            max_zoom: *opts.zooms.last().unwrap(),
            zooms: opts.zooms.iter().fold(0, |m, &z| m | 1 << z),
            codec: 1,
            flags: annaiki_format::archive::FLAG_POPULATION | if index.land.is_empty() { 0 } else { annaiki_format::archive::FLAG_LAND },
            bounds: [bounds.min[0] as i32, bounds.min[1] as i32, bounds.max[0] as i32, bounds.max[1] as i32],
            ..Default::default()
        },
    )
    .expect("create archive");

    let levels: Vec<Level> = opts
        .zooms
        .iter()
        .enumerate()
        .map(|(i, &z)| Level { z, next: opts.zooms.get(i + 1).copied().unwrap_or(u8::MAX) })
        .collect();
    let mut groups: Vec<Group> = levels.iter().filter(|l| l.z < BLOCK_ZOOM).map(|&l| Group { zoom: l.z, levels: vec![l] }).collect();
    let deep: Vec<Level> = levels.iter().filter(|l| l.z >= BLOCK_ZOOM).copied().collect();
    if !deep.is_empty() {
        groups.push(Group { zoom: BLOCK_ZOOM, levels: deep });
    }

    let ctx = Ctx { index: &index, clip, zstd_level: opts.level };
    let mut shaper = Shaper::load(&opts.fonts);
    let mut shaped: Shaped = Shaped::default();
    // Tiles are written on a thread of their own, a window's while the next
    // is built.
    let written = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (to_writer, from_blocks) = std::sync::mpsc::sync_channel::<Vec<(TileId, Vec<u8>, usize)>>(2);
    let writer = {
        let written = written.clone();
        let mut archive = archive;
        std::thread::spawn(move || {
            let mut stats: BTreeMap<u8, LevelStats> = BTreeMap::new();
            for tiles in from_blocks {
                for (id, comp, raw) in tiles {
                    let s = stats.entry(id.z).or_default();
                    s.tiles += 1;
                    s.raw += raw;
                    s.comp += comp.len();
                    s.max = s.max.max(raw);
                    archive.add(id, &comp, raw).expect("write tile");
                }
                written.store(archive.data_len() as u64, std::sync::atomic::Ordering::Relaxed);
            }
            (archive, stats)
        })
    };
    for group in &groups {
        // Blocks go in Morton order, as the ROSM's ways do: a block's ways
        // are together in the file, and so are those of the blocks after it.
        // Which blocks each item reaches, with the most any level's pieces
        // reach beyond a tile: the group's shallowest.
        let units = (1u64 << group.levels[0].z) as f64 * EXTENT as f64;
        let clip_range = clip.map(|c| Range::over(c, group.zoom));
        let wanted = |it: &Item| group.levels.iter().any(|l| l.includes(it.min_zoom));
        let blocks_of = |it: &Item| -> Option<Range> {
            let buffer = match it.kind {
                ITEM_CHAIN => LABEL_BUFFER,
                _ => FILL_BUFFER,
            } / units;
            let r = Rect {
                min: [it.bbox[0] as f64 / BBOX_UNITS - buffer, it.bbox[1] as f64 / BBOX_UNITS - buffer],
                max: [it.bbox[2] as f64 / BBOX_UNITS + buffer, it.bbox[3] as f64 / BBOX_UNITS + buffer],
            };
            let range = Range::over(r, group.zoom);
            match clip_range {
                Some(c) => range.and(c),
                None => Some(range),
            }
        };
        let mut pairs: Vec<(u32, u32)> = index
            .items
            .par_iter()
            .enumerate()
            .filter(|(_, it)| wanted(it))
            .flat_map_iter(|(i, it)| {
                blocks_of(it)
                    .into_iter()
                    .flat_map(move |r| (r.y[0]..=r.y[1]).flat_map(move |y| (r.x[0]..=r.x[1]).map(move |x| (morton(x, y), i as u32))))
            })
            .collect();
        // Features in more than one block, and how many.
        let mut shared_uses: foldhash::HashMap<u32, u32> = index
            .items
            .par_iter()
            .enumerate()
            .filter(|(_, it)| it.kind != ITEM_CHAIN && wanted(it))
            .filter_map(|(i, it)| {
                let r = blocks_of(it)?;
                let count = (r.x[1] - r.x[0] + 1) * (r.y[1] - r.y[0] + 1);
                (count > 1).then_some((i as u32, count))
            })
            .collect();
        let mut shared: foldhash::HashMap<u32, Arc<Shared>> = foldhash::HashMap::default();
        pairs.par_sort_unstable();
        let blocks: Vec<&[(u32, u32)]> = pairs.chunk_by(|a, b| a.0 == b.0).collect();
        let zooms: Vec<String> = group.levels.iter().map(|l| format!("z{}", l.z)).collect();
        eprintln!(
            "{}: {} blocks of z{}, {} block items; {} ({:.1?})",
            zooms.join(","),
            blocks.len(),
            group.zoom,
            pairs.len(),
            memory(),
            t.elapsed()
        );
        let mut reported = Instant::now();
        // Blocks are built a window at a time, so one block's stragglers
        // don't idle the rest of the machine: up to a budget of items.
        let mut end = 0;
        while end < blocks.len() {
            let start = end;
            let mut items = 0;
            while end < blocks.len() && (end == start || (items + blocks[end].len() <= WINDOW_ITEMS && end - start < WINDOW_BLOCKS)) {
                items += blocks[end].len();
                end += 1;
            }
            // Make what the window needs that isn't held already.
            let window = &blocks[start..end];
            let mut todo: Vec<u32> =
                window.iter().flat_map(|b| b.iter().map(|p| p.1)).filter(|i| !shared.contains_key(i)).collect();
            todo.par_sort_unstable();
            todo.dedup();
            let mut made: Vec<Option<Mat>> = todo.par_iter().map(|&i| Some(materialize(&rosm, &index, &index.items[i as usize]))).collect();
            // Label chain items aren't shared (they're only an index), so
            // one can be wanted by two blocks here: make it again.
            let mut take = |i: u32| {
                made[todo.binary_search(&i).unwrap()].take().unwrap_or_else(|| materialize(&rosm, &index, &index.items[i as usize]))
            };
            // Each block's items as its tiles list their features: by kind,
            // as indexed, and ways and nodes in id order within their kinds
            // (whatever order the file's in).
            let lists: Vec<Vec<u32>> = window
                .par_iter()
                .map(|b| {
                    let mut list: Vec<u32> = b.iter().map(|p| p.1).collect();
                    list.sort_by_cached_key(|&i| {
                        let it = &index.items[i as usize];
                        match it.kind {
                            ITEM_WAY => (0, rosm.ways[it.src as usize].id),
                            ITEM_NODE => (index.first_node, rosm.nodes[it.src as usize].id),
                            _ => (i, 0),
                        }
                    });
                    list
                })
                .collect();
            // Shared items are kept while other blocks still need them.
            let mut prepared: Vec<Prepared> = window
                .iter()
                .zip(&lists)
                .map(|(b, list)| {
                    let mats = list
                        .iter()
                        .map(|&i| {
                            let Some(uses) = shared_uses.get_mut(&i) else { return Held::Own(take(i)) };
                            let s = match shared.get(&i) {
                                Some(s) => s.clone(),
                                None => {
                                    let s = Arc::new(Shared { mat: take(i), levels: group.levels.iter().map(|_| Default::default()).collect() });
                                    shared.insert(i, s.clone());
                                    s
                                }
                            };
                            *uses -= 1;
                            if *uses == 0 {
                                shared.remove(&i);
                            }
                            Held::Shared(s)
                        })
                        .collect();
                    let (bx, by) = unmorton(b[0].0);
                    Prepared { bx, by, mats, runs: Vec::new() }
                })
                .collect();
            prepared.par_iter_mut().for_each(|p| {
                let chain_ways: Vec<u32> = p.mats.iter().filter_map(|m| if let Mat::Chain(c) = m.mat() { Some(*c) } else { None }).collect();
                p.runs = runs(&rosm, &index, chain_ways);
            });
            shape_texts(&index, &prepared, &mut shaper, &mut shaped);
            let built: Vec<Vec<(TileId, Vec<u8>, usize)>> = prepared.par_iter().map(|p| block(&ctx, group, p, &shaped)).collect();
            drop(prepared);
            to_writer.send(built.into_iter().flatten().collect()).expect("tile writer");
            let bi = end - 1;
            if reported.elapsed().as_secs() >= 30 {
                reported = Instant::now();
                eprintln!(
                    "  block {}/{}, {} shared features held, {:.1} GB written; {} ({:.1?})",
                    bi + 1,
                    blocks.len(),
                    shared.len(),
                    written.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e9,
                    memory(),
                    t.elapsed()
                );
            }
        }
    }
    drop(to_writer);
    let (mut archive, stats) = writer.join().expect("tile writer");
    let (mut raw_total, mut comp_total) = (0usize, 0usize);
    for (z, s) in &stats {
        eprintln!(
            "z{z}: {} tiles, {:.1} MB raw, {:.1} MB compressed, max {:.0} KB raw",
            s.tiles,
            s.raw as f64 / 1e6,
            s.comp as f64 / 1e6,
            s.max as f64 / 1e3
        );
        raw_total += s.raw;
        comp_total += s.comp;
    }
    eprintln!("{} texts shaped, {} glyphs used; {} ({:.1?})", shaped.len(), shaper.used.len(), memory(), t.elapsed());
    if shaper.dropped > 0 {
        eprintln!("warning: {} glyphs past the label font's {} atlas ids, shown as missing", shaper.dropped, crate::text::FONT_IDS);
    }
    drop(shaped);
    let icons = shaper.icons();
    archive.add_section("icons", bytemuck::cast_slice(&icons).to_vec());
    archive.add_section("corridor", bytemuck::cast_slice(&exits.corridors).to_vec());
    archive.add_section("cpoints", bytemuck::cast_slice(&exits.points).to_vec());
    archive.add_section("exits", bytemuck::cast_slice(&exits.exits).to_vec());
    archive.add_section("exitstr", exits.strings);
    archive.add_section("exitlat", bytemuck::cast_slice(&exits.latin).to_vec());
    archive.add_section("exitstop", bytemuck::cast_slice(&exits.stops).to_vec());
    archive.add_section("exitrgn", bytemuck::cast_slice(&exits.regions).to_vec());
    let sign_chars = crate::signs::sign_chars(&rosm);
    let signs = crate::signs::build_assets(&opts.signvecs, &opts.fhwa_fonts, &sign_chars);
    archive.add_section("shields", bytemuck::cast_slice(&signs.templates).to_vec());
    archive.add_section("shieldrg", bytemuck::cast_slice(&signs.regions).to_vec());
    archive.add_section("shieldst", bytemuck::cast_slice(&signs.statuses).to_vec());
    archive.add_section("layers", bytemuck::cast_slice(&signs.layers).to_vec());
    archive.add_section("fhwa", bytemuck::cast_slice(&signs.series).to_vec());
    archive.add_section("fglyphs", bytemuck::cast_slice(&signs.glyphs).to_vec());
    let (font, glyphs, atlas) = shaper.atlas(signs.fields);
    eprintln!("atlas {}x{}, {} glyphs ({:.1?})", font.width, font.height, glyphs.len(), t.elapsed());
    archive.add_section("font", bytemuck::bytes_of(&font).to_vec());
    archive.add_section("glyphs", bytemuck::cast_slice(&glyphs).to_vec());
    archive.add_section("atlas", atlas);
    let stored = archive.data_len();
    archive.finish().expect("write archive");
    eprintln!(
        "wrote {}: {:.1} MB raw, {:.1} MB compressed, {:.1} MB stored after sharing identical tiles; {} ({:.1?})",
        out.display(),
        raw_total as f64 / 1e6,
        comp_total as f64 / 1e6,
        stored as f64 / 1e6,
        memory(),
        t.elapsed()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pieces as a set of polylines, each read either way.
    fn canonical(mut lines: Vec<Vec<[i16; 2]>>) -> Vec<Vec<[i16; 2]>> {
        for l in &mut lines {
            if l.last() < l.first() {
                l.reverse();
            }
        }
        lines.sort();
        lines
    }

    #[test]
    fn joins_where_two_meet() {
        let out = join_pieces(vec![vec![[0, 0], [10, 0]], vec![[20, 5], [10, 0]], vec![[20, 5], [30, 5]]]);
        assert_eq!(canonical(out), vec![vec![[0, 0], [10, 0], [20, 5], [30, 5]]]);
    }

    /// Where four ends meet, the two carrying straight on join, each pair.
    #[test]
    fn joins_straight_through_a_crossing() {
        let out = join_pieces(vec![
            vec![[0, 0], [10, 0]],
            vec![[10, 0], [20, 1]],
            vec![[10, -10], [10, 0]],
            vec![[10, 0], [11, 10]],
        ]);
        assert_eq!(canonical(out), vec![vec![[0, 0], [10, 0], [20, 1]], vec![[10, -10], [10, 0], [11, 10]]]);
    }

    /// A side road meeting at a sharp angle stays a piece of its own.
    #[test]
    fn leaves_sharp_turns() {
        let out = join_pieces(vec![vec![[0, 0], [10, 0]], vec![[10, 0], [20, 0]], vec![[10, 0], [2, 3]]]);
        assert_eq!(canonical(out), vec![vec![[0, 0], [10, 0], [20, 0]], vec![[2, 3], [10, 0]]]);
    }

    /// Closed loops come out whole, and nothing's lost or doubled.
    #[test]
    fn keeps_loops_and_every_point() {
        let ring = vec![vec![[0, 0], [10, 0]], vec![[10, 0], [10, 10]], vec![[10, 10], [0, 10]], vec![[0, 10], [0, 0]]];
        let out = join_pieces(ring);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].len(), 5);
        assert_eq!(out[0][0], out[0][4]);
    }

    /// Simplifying again keeps where other lines end, and the ends.
    #[test]
    fn resimplify_keeps_junctions() {
        let line: Vec<[i16; 2]> = (0..=20).map(|i: i16| [i * 10, i % 2]).collect();
        let keep: HashSet<[i16; 2]> = [[100, 0]].into();
        let out = resimplify(&line, 2.0, &keep);
        assert_eq!(out, vec![[0, 0], [100, 0], [200, 0]]);
    }
}
