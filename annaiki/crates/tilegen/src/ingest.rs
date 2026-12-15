//! PBF → ROSM, streaming: two ordered passes over the file's blobs, decoded
//! in parallel. The first indexes node locations and keeps tagged nodes and
//! the relations wanted; the second resolves each way's coordinates and
//! writes it straight out. Memory is the location index (about ten bytes a
//! node), the strings and the relations; everything else goes to disk as
//! it's made.
//!
//! With a region (a box, or a polygon as extracts are cut to), only nodes
//! within it plus a margin are kept, ways touching the region itself are
//! kept, and their nodes beyond the margin are dropped: a long way leaving
//! it is cut short outside it. Ways are written as they come, but for
//! multipolygons' members cut short, which are fetched whole, with any
//! other members of multipolygons reaching the region, so rings close.
//!
//! A box is a subset, recorded as such (its tiles clipped to it, no land
//! made of a coastline it cuts open). A polygon is a region's extract, as
//! one cut from the planet would be: nothing recorded.

use crate::region::Region;
use crate::rosm::{Member, Node, RosmWriter, Strings, Tag};
use osmpbf::{BlobDecode, BlobReader, PrimitiveBlock, RelMemberType};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
pub struct Bbox {
    /// [min_lon, min_lat, max_lon, max_lat] in 1e-7 degrees.
    pub min: [i32; 2],
    pub max: [i32; 2],
}

impl Bbox {
    pub fn parse(s: &str) -> Option<Self> {
        let v: Vec<f64> = s.split(',').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
        let e7 = |d: f64| (d * 1e7).round() as i32;
        (v.len() == 4).then(|| Self { min: [e7(v[0]), e7(v[1])], max: [e7(v[2]), e7(v[3])] })
    }

    pub fn contains(&self, c: [i32; 2]) -> bool {
        c[0] >= self.min[0] && c[0] <= self.max[0] && c[1] >= self.min[1] && c[1] <= self.max[1]
    }
}

/// Keys kept: what the tile builder and exit extraction read, and a few more
/// a navigation map is likely to want. The rest (import ids, survey notes,
/// contact details, most of the tag soup) is dropped here.
fn kept(key: &str) -> bool {
    matches!(
        key,
        "name"
            | "name:en"
            | "name:ja"
            | "name:ja-Latn"
            | "name:ja_rm"
            | "name:ja-Hira"
            | "name:ja_kana"
            | "short_name"
            | "ref"
            | "int_ref"
            | "highway"
            | "building"
            | "landuse"
            | "natural"
            | "waterway"
            | "water"
            | "wetland"
            | "leisure"
            | "amenity"
            | "shop"
            | "tourism"
            | "historic"
            | "man_made"
            | "parking"
            | "place"
            | "population"
            | "capital"
            | "railway"
            | "station"
            | "public_transport"
            | "bus"
            | "tram"
            | "train"
            | "subway"
            | "aeroway"
            | "boundary"
            | "admin_level"
            // Whose roads they are, for the conventions of the place.
            | "ISO3166-1"
            | "ISO3166-1:alpha2"
            | "ISO3166-2"
            | "maritime"
            | "type"
            | "route"
            | "network"
            | "modifier"
            | "oneway"
            | "junction"
            | "junction:ref"
            | "layer"
            | "level"
            | "bridge"
            | "tunnel"
            | "covered"
            | "location"
            | "area"
            | "area:highway"
            | "service"
            | "access"
            | "motor_vehicle"
            | "motorcar"
            | "vehicle"
            | "hgv"
            | "exit_to"
            | "noexit"
            | "maxspeed"
            | "lanes"
            | "toll"
            | "motorroad"
            | "expressway"
            | "surface"
            | "entrance"
            | "height"
            | "min_height"
            | "building:levels"
            | "barrier"
            | "duration"
            | "except"
            | "direction"
            | "hov"
            | "maxheight"
            | "maxweight"
            | "maxwidth"
            | "maxlength"
            | "hazmat"
            // Search: what places are called, what they are, and when
            // they're open.
            | "alt_name"
            | "old_name"
            | "official_name"
            | "loc_name"
            | "name:fr"
            | "name:es"
            | "brand"
            | "brand:wikidata"
            | "operator"
            | "office"
            | "craft"
            | "healthcare"
            | "cuisine"
            | "opening_hours"
            | "postal_code"
    ) || key.starts_with("destination")
        // Addresses: `addr:housenumber`, `addr:street`, `addr:city`,
        // `addr:postcode`, `addr:unit`, `addr:interpolation`...
        || key.starts_with("addr:")
        // Chargers' sockets, and what each gives: which charge fast.
        || key.starts_with("socket:")
        // Stations' references, for their operators' apps.
        || key.starts_with("ref:")
        || matches!(key, "operator:wikidata" | "network:wikidata" | "capacity")
        // Routing: turn restrictions, posted and advisory speeds, signals,
        // and lanes (`turn:lanes`, `lanes:forward`, `access:lanes`...).
        || key.starts_with("restriction")
        || key.starts_with("maxspeed")
        || key.starts_with("traffic_signals")
        || key.starts_with("turn")
        || key.contains("lanes")
}

/// Whether a way's node ids are kept, for routing: roads and ferries.
fn keeps_refs<'a>(mut tags: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
    tags.any(|(k, v)| k == "highway" || (k == "route" && v == "ferry"))
}

/// A feature's kept tags; a place's `wikidata` too, for its population
/// (see `places::Populations`).
fn intern<'k, 'v>(strings: &Strings, tags: impl Iterator<Item = (&'k str, &'v str)>, out: &mut Vec<Tag>) {
    let mut wikidata = None;
    let mut place = false;
    for (k, v) in tags {
        if kept(k) {
            place |= k == "place";
            out.push(Tag { key: strings.intern(k), value: strings.intern(v) });
        } else if k == "wikidata" {
            wikidata = Some(v);
        }
    }
    if place && let Some(v) = wikidata {
        out.push(Tag { key: strings.intern("wikidata"), value: strings.intern(v) });
    }
}

/// Node locations by id, compactly: each id is a 16-bit offset from its
/// group's base, so a location costs ten bytes. Ids must come ascending,
/// as they do in a sorted PBF.
#[derive(Default)]
struct Locations {
    /// Base id and first index of each group.
    groups: Vec<(i64, u64)>,
    low: Vec<u16>,
    coords: Vec<[i32; 2]>,
}

const GROUP: u64 = 128;

impl Locations {
    /// Room for `nodes`, in 2 MiB pages where the system has them: looked
    /// up at random, a table this large otherwise misses the TLB almost
    /// every time.
    fn with_capacity(nodes: usize) -> Self {
        let l = Locations { groups: Vec::new(), low: Vec::with_capacity(nodes), coords: Vec::with_capacity(nodes) };
        huge_pages(&l.low);
        huge_pages(&l.coords);
        l
    }

    fn push(&mut self, id: i64, c: [i32; 2]) {
        let len = self.low.len() as u64;
        match self.groups.last() {
            Some(&(base, start)) if id >= base && id - base <= u16::MAX as i64 && len - start < GROUP => {
                assert!(self.low.last().is_none_or(|&l| base + (l as i64) < id), "PBF nodes not sorted by id");
                self.low.push((id - base) as u16);
            }
            last => {
                assert!(last.is_none_or(|&(base, _)| id > base), "PBF nodes not sorted by id");
                self.groups.push((id, len));
                self.low.push(0);
            }
        }
        self.coords.push(c);
    }

    fn get(&self, id: i64) -> Option<[i32; 2]> {
        let g = self.groups.partition_point(|g| g.0 <= id).checked_sub(1)?;
        let (base, start) = self.groups[g];
        let end = self.groups.get(g + 1).map_or(self.low.len() as u64, |n| n.1);
        let offset = u16::try_from(id - base).ok()?;
        let i = self.low[start as usize..end as usize].binary_search(&offset).ok()?;
        Some(self.coords[start as usize + i])
    }

    fn len(&self) -> usize {
        self.coords.len()
    }

    fn bytes(&self) -> usize {
        self.groups.len() * 16 + self.low.len() * 2 + self.coords.len() * 8
    }
}

/// Ask for a table's memory in huge pages.
fn huge_pages<T>(v: &Vec<T>) {
    #[cfg(target_os = "linux")]
    {
        let (start, end) = (v.as_ptr() as usize, v.as_ptr() as usize + v.capacity() * size_of::<T>());
        let from = start.next_multiple_of(4096);
        if end > from {
            unsafe { libc::madvise(from as *mut libc::c_void, end - from, libc::MADV_HUGEPAGE) };
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = v;
}

/// Bytes a node's location takes in [`Locations`], about.
const LOCATION_BYTES: usize = 10;

/// How large the location index may grow before it's split by id range, a
/// pass over the ways for each range: half the memory this may use.
fn index_budget() -> usize {
    let kb = |text: &str, key: &str| text.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok());
    let total = kb(&std::fs::read_to_string("/proc/meminfo").unwrap_or_default(), "MemTotal:").map_or(u64::MAX, |k| k * 1024);
    // The cgroup's limit, where it has one.
    let limit = std::fs::read_to_string("/proc/self/cgroup")
        .ok()
        .and_then(|c| c.lines().find_map(|l| l.strip_prefix("0::").map(str::to_owned)))
        .and_then(|path| std::fs::read_to_string(format!("/sys/fs/cgroup{path}/memory.max")).ok())
        .and_then(|m| m.trim().parse::<u64>().ok())
        .unwrap_or(u64::MAX);
    (total.min(limit) / 2).min(usize::MAX as u64) as usize
}

/// Decode the file's blobs in parallel, handing each one's result to
/// `sink` in file order. Blobs `skip` names aren't read past their headers.
/// One thread reads ahead while the pool decodes each blob as it comes, a
/// task each, so no blob waits on another's batch; at most `IN_FLIGHT` are
/// read and not yet handed on.
fn each_blob<T: Send>(
    path: &Path,
    skip: &(dyn Fn(usize) -> bool + Sync),
    f: &(dyn Fn(usize, PrimitiveBlock) -> T + Sync),
    mut sink: impl FnMut(usize, T),
) {
    const IN_FLIGHT: usize = 1024;
    let (done, results) = std::sync::mpsc::channel::<(usize, Option<T>)>();
    let (give, take) = std::sync::mpsc::sync_channel::<()>(IN_FLIGHT);
    for _ in 0..IN_FLIGHT {
        give.send(()).unwrap();
    }
    std::thread::scope(|threads| {
        threads.spawn(move || {
            let file = std::fs::File::open(path).expect("open pbf");
            // Read ahead further: blobs are read in order, skipped ones aside.
            #[cfg(target_os = "linux")]
            unsafe {
                use std::os::fd::AsRawFd;
                libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_SEQUENTIAL);
            }
            let mut reader = BlobReader::new_seekable(std::io::BufReader::new(file)).expect("open pbf");
            rayon::scope(move |s| {
                for i in 0.. {
                    take.recv().unwrap();
                    if skip(i) {
                        let Some(header) = reader.next_header_skip_blob() else { break };
                        header.expect("read blob header");
                        done.send((i, None)).unwrap();
                        continue;
                    }
                    let Some(blob) = reader.next() else { break };
                    let blob = blob.expect("read blob");
                    let done = done.clone();
                    s.spawn(move |_| {
                        let r = match blob.decode().expect("decode blob") {
                            BlobDecode::OsmData(block) => Some(f(i, block)),
                            _ => None,
                        };
                        let _ = done.send((i, r));
                    });
                }
            });
        });
        let mut waiting: std::collections::BTreeMap<usize, Option<T>> = Default::default();
        let mut next = 0;
        for (i, r) in results {
            waiting.insert(i, r);
            while let Some(r) = waiting.remove(&next) {
                if let Some(r) = r {
                    sink(next, r);
                }
                next += 1;
                let _ = give.send(());
            }
        }
    });
}

/// The relations wanted: multipolygons and boundaries for areas, road
/// routes for shields, turn restrictions. Their strings are interned apart
/// from the rest, and only into the file's once each is known to be kept.
/// Held flat, as the planet has millions: a relation's way members, node
/// members (restrictions' via nodes, boundaries' seats) and tags run from
/// its starts to the
/// next one's.
#[derive(Default)]
struct Relations {
    heads: Vec<Head>,
    member_ids: Vec<i64>,
    member_roles: Vec<u32>,
    node_ids: Vec<i64>,
    node_roles: Vec<u32>,
    tags: Vec<Tag>,
}

struct Head {
    id: i64,
    starts: [u32; 3],
    multipolygon: bool,
    country: bool,
}

/// One of [`Relations`].
struct Relation<'a> {
    id: i64,
    multipolygon: bool,
    /// A country's outline (or a territory's coded as its own), which a
    /// region completes wherever it is, so its places are known as in the
    /// whole planet.
    country: bool,
    member_ids: &'a [i64],
    member_roles: &'a [u32],
    node_ids: &'a [i64],
    node_roles: &'a [u32],
    tags: &'a [Tag],
}

impl Relations {
    /// Begin a relation: its members and tags are pushed after.
    fn begin(&mut self, id: i64, multipolygon: bool, country: bool) {
        let starts = [self.member_ids.len(), self.node_ids.len(), self.tags.len()].map(|n| u32::try_from(n).expect("relation members fit in u32"));
        self.heads.push(Head { id, starts, multipolygon, country });
    }

    fn append(&mut self, other: Relations) {
        let base = [self.member_ids.len(), self.node_ids.len(), self.tags.len()].map(|n| n as u32);
        self.heads.extend(other.heads.into_iter().map(|h| Head { starts: [0, 1, 2].map(|k| h.starts[k] + base[k]), ..h }));
        self.member_ids.extend(other.member_ids);
        self.member_roles.extend(other.member_roles);
        self.node_ids.extend(other.node_ids);
        self.node_roles.extend(other.node_roles);
        self.tags.extend(other.tags);
    }

    fn shrink_to_fit(&mut self) {
        self.heads.shrink_to_fit();
        self.member_ids.shrink_to_fit();
        self.member_roles.shrink_to_fit();
        self.node_ids.shrink_to_fit();
        self.node_roles.shrink_to_fit();
        self.tags.shrink_to_fit();
    }

    fn len(&self) -> usize {
        self.heads.len()
    }

    fn iter(&self) -> impl Iterator<Item = Relation<'_>> {
        let ends = [self.member_ids.len(), self.node_ids.len(), self.tags.len()];
        self.heads.iter().enumerate().map(move |(i, h)| {
            let range = |k: usize| h.starts[k] as usize..self.heads.get(i + 1).map_or(ends[k], |n| n.starts[k] as usize);
            Relation {
                id: h.id,
                multipolygon: h.multipolygon,
                country: h.country,
                member_ids: &self.member_ids[range(0)],
                member_roles: &self.member_roles[range(0)],
                node_ids: &self.node_ids[range(1)],
                node_roles: &self.node_roles[range(1)],
                tags: &self.tags[range(2)],
            }
        })
    }
}

#[derive(Default)]
struct NodePart {
    /// The block's lowest and highest node ids.
    ids: Option<[i64; 2]>,
    located: Vec<(i64, [i32; 2])>,
    /// Tagged nodes and the end of each one's tags.
    tagged: Vec<(i64, [i32; 2], u32)>,
    tags: Vec<Tag>,
    relations: Relations,
    has_ways: bool,
}

fn node_part(block: PrimitiveBlock, strings: &Strings, rel_strings: &Strings, region: Option<&Region>) -> NodePart {
    let mut part = NodePart::default();
    for group in block.groups() {
        let mut push = |id: i64, c: [i32; 2], tags: &mut dyn Iterator<Item = (&str, &str)>| {
            part.ids = Some(part.ids.map_or([id, id], |[lo, hi]| [lo.min(id), hi.max(id)]));
            if region.is_some_and(|r| !r.near(c)) {
                return;
            }
            part.located.push((id, c));
            if region.is_none_or(|r| r.contains(c)) {
                let before = part.tags.len();
                intern(strings, tags, &mut part.tags);
                if part.tags.len() > before {
                    part.tagged.push((id, c, part.tags.len() as u32));
                }
            }
        };
        for n in group.dense_nodes() {
            push(n.id(), [n.decimicro_lon(), n.decimicro_lat()], &mut n.tags());
        }
        for n in group.nodes() {
            push(n.id(), [n.decimicro_lon(), n.decimicro_lat()], &mut n.tags());
        }
        part.has_ways |= group.ways().next().is_some();
        for r in group.relations() {
            let kind = r.tags().find(|(k, _)| *k == "type").map(|(_, v)| v);
            // Road routes too, for their network and number: what a road's
            // shields say.
            let road_route = kind == Some("route") && r.tags().any(|(k, v)| k == "route" && v == "road");
            // Turn restrictions, for routing.
            let restriction = kind == Some("restriction");
            if !matches!(kind, Some("multipolygon" | "boundary")) && !road_route && !restriction {
                continue;
            }
            let of = |t: RelMemberType| {
                r.members().filter(move |m| m.member_type == t).map(|m| (m.member_id, rel_strings.intern(m.role().unwrap_or(""))))
            };
            let rels = &mut part.relations;
            let country = kind == Some("boundary")
                && r.tags().any(|(k, v)| k == "admin_level" && matches!(v, "2" | "3"))
                && r.tags().any(|(k, _)| k == "ISO3166-1" || k == "ISO3166-2");
            rels.begin(r.id(), kind == Some("multipolygon"), country);
            for (id, role) in of(RelMemberType::Way) {
                rels.member_ids.push(id);
                rels.member_roles.push(role);
            }
            // Restrictions' via nodes; boundaries' seats.
            let boundary = kind == Some("boundary");
            if restriction || boundary {
                for (id, role) in r.members().filter(|m| m.member_type == RelMemberType::Node && (restriction || m.role().is_ok_and(|r| r == "admin_centre"))).map(|m| (m.member_id, rel_strings.intern(m.role().unwrap_or("")))) {
                    rels.node_ids.push(id);
                    rels.node_roles.push(role);
                }
            }
            intern(rel_strings, r.tags(), &mut rels.tags);
        }
    }
    part
}

/// A block's ways, resolved: ids, the ends of their coordinate, tag and
/// node id ranges (a way without kept ids has an empty one), and whether
/// nodes of it were left out.
#[derive(Default)]
struct WayPart {
    /// The block's lowest and highest way ids.
    ids: Option<[i64; 2]>,
    ways: Vec<(i64, u32, u32, u32, bool)>,
    coords: Vec<[i32; 2]>,
    tags: Vec<Tag>,
    refs: Vec<i64>,
}

/// Where a node's location goes that a later pass fills in.
const UNRESOLVED: [i32; 2] = [i32::MIN, i32::MIN];

/// A block's ways, resolved by `locations`. Nodes it doesn't hold are left
/// out, or with `later`, held a place [`UNRESOLVED`].
fn way_part(block: PrimitiveBlock, strings: &Strings, locations: &Locations, needed: &Ids, region: Option<&Region>, later: bool) -> WayPart {
    let mut part = WayPart::default();
    let mut tags = Vec::new();
    for group in block.groups() {
        for w in group.ways() {
            part.ids = Some(part.ids.map_or([w.id(), w.id()], |[lo, hi]| [lo.min(w.id()), hi.max(w.id())]));
            // Untagged ways only matter as relation members.
            if !w.tags().any(|(k, _)| kept(k)) && !needed.contains(&w.id()) {
                continue;
            }
            let (start, refs_start) = (part.coords.len(), part.refs.len());
            let with_refs = keeps_refs(w.tags());
            let mut cut = false;
            for r in w.refs() {
                match locations.get(r) {
                    Some(c) => {
                        part.coords.push(c);
                        if with_refs {
                            part.refs.push(r);
                        }
                    }
                    None if later => {
                        part.coords.push(UNRESOLVED);
                        if with_refs {
                            part.refs.push(r);
                        }
                    }
                    None => cut = true,
                }
            }
            let coords = &part.coords[start..];
            if coords.len() < 2 || region.is_some_and(|b| !coords.iter().any(|&c| b.contains(c))) {
                part.coords.truncate(start);
                part.refs.truncate(refs_start);
                continue;
            }
            tags.clear();
            intern(strings, w.tags(), &mut tags);
            part.tags.extend_from_slice(&tags);
            part.ways.push((w.id(), part.coords.len() as u32, part.tags.len() as u32, part.refs.len() as u32, cut));
        }
    }
    part
}

/// Fill in what a block's ways left [`UNRESOLVED`] that a shard of the
/// location index holds, in the places the block's ways were given
/// (`coords`), as [`way_part`] kept them. With `last`, a node no shard held
/// takes its way's previous location (or next): returns how many.
fn fill_part(block: PrimitiveBlock, shard: &Locations, needed: &Ids, coords: &mut [[i32; 2]], last: bool) -> usize {
    let (mut at, mut missing) = (0, 0);
    let mut refs: Vec<i64> = Vec::new();
    for group in block.groups() {
        for w in group.ways() {
            if !w.tags().any(|(k, _)| kept(k)) && !needed.contains(&w.id()) {
                continue;
            }
            refs.clear();
            refs.extend(w.refs());
            if refs.len() < 2 {
                continue;
            }
            let way = &mut coords[at..at + refs.len()];
            at += refs.len();
            for (c, &r) in way.iter_mut().zip(&refs) {
                if *c == UNRESOLVED
                    && let Some(found) = shard.get(r)
                {
                    *c = found;
                }
            }
            if last {
                for i in 0..way.len() {
                    if way[i] == UNRESOLVED {
                        missing += 1;
                        let near = way[..i].iter().rev().chain(&way[i + 1..]).find(|&&c| c != UNRESOLVED);
                        way[i] = near.copied().unwrap_or([0, 0]);
                    }
                }
            }
        }
    }
    assert_eq!(at, coords.len(), "ways kept as before");
    missing
}

/// A block's node locations.
fn node_locations(block: PrimitiveBlock) -> Vec<(i64, [i32; 2])> {
    let mut v = Vec::new();
    for group in block.groups() {
        v.extend(group.dense_nodes().map(|n| (n.id(), [n.decimicro_lon(), n.decimicro_lat()])));
        v.extend(group.nodes().map(|n| (n.id(), [n.decimicro_lon(), n.decimicro_lat()])));
    }
    v
}

/// Coordinates written from many threads at once, each to its own range.
struct Shared(*mut [i32; 2], usize);

unsafe impl Sync for Shared {}

impl Shared {
    /// A range, read in at once where it isn't in memory: one large read,
    /// not a fault a page.
    ///
    /// # Safety
    /// No two threads may take overlapping ranges.
    #[allow(clippy::mut_from_ref)]
    unsafe fn slice(&self, start: usize, len: usize) -> &mut [[i32; 2]] {
        assert!(start + len <= self.1);
        let range = unsafe { std::slice::from_raw_parts_mut(self.0.add(start), len) };
        #[cfg(target_os = "linux")]
        {
            let (from, to) = (range.as_ptr() as usize / 4096 * 4096, range.as_ptr() as usize + size_of_val(range));
            unsafe { libc::madvise(from as *mut libc::c_void, to - from, libc::MADV_WILLNEED) };
        }
        range
    }
}

/// A set of ids, sorted: half what a hash set of them takes.
struct Ids(Vec<i64>);

impl Ids {
    fn new(mut ids: Vec<i64>) -> Self {
        ids.par_sort_unstable();
        ids.dedup();
        Ids(ids)
    }

    fn contains(&self, id: &i64) -> bool {
        self.0.binary_search(id).is_ok()
    }
}

/// Hand memory freed back to the system: the allocator keeps what's freed
/// for reuse otherwise, and a phase's garbage would count against the next.
pub fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Resident and peak memory, for progress lines.
pub fn memory() -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = |key: &str| -> f64 {
        status.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()).unwrap_or(0.0)
    };
    // Mapped input pages count as resident too, but can be dropped at will;
    // what was allocated is what matters.
    format!("{:.1} GB allocated, {:.1} GB resident, {:.1} GB peak", kb("RssAnon:") / 1e6, kb("VmRSS:") / 1e6, kb("VmHWM:") / 1e6)
}

pub fn ingest(pbf: &Path, out: &Path, region: Option<&Region>) {
    let t = Instant::now();
    // Written as the PBF comes, then sorted into place.
    let unsorted = out.with_extension("unsorted.tmp");
    let mut w = RosmWriter::create(&unsorted).expect("create rosm");
    w.bbox = region.and_then(|r| r.bbox).map(|b| [b.min[0], b.min[1], b.max[0], b.max[1]]);
    w.region = region.map(Region::rings_e7).unwrap_or_default();
    let strings = Strings::default();
    let rel_strings = Strings::default();

    // Pass 1: node locations, tagged nodes, relations. The locations of as
    // many nodes as the budget holds; the rest, by blob, for later.
    let budget = index_budget();
    let mut locations = Locations::with_capacity(budget / LOCATION_BYTES);
    let mut later: Vec<(usize, usize)> = Vec::new();
    let mut relations = Relations::default();
    let mut way_blobs: HashSet<usize> = HashSet::new();
    let mut node_ranges: Vec<(usize, [i64; 2])> = Vec::new();
    each_blob(pbf, &|_| false, &|_, block| node_part(block, &strings, &rel_strings, region), |i, part| {
        node_ranges.extend(part.ids.map(|r| (i, r)));
        if !later.is_empty() || locations.bytes() + part.located.len() * LOCATION_BYTES > budget && locations.len() > 0 {
            later.extend((!part.located.is_empty()).then_some((i, part.located.len())));
        } else {
            for &(id, c) in &part.located {
                locations.push(id, c);
            }
        }
        let mut start = 0;
        for &(id, coord, end) in &part.tagged {
            let tags = w.push_tags(&part.tags[start..end as usize]);
            w.push_node(Node { id, coord, tags });
            start = end as usize;
        }
        if part.has_ways {
            way_blobs.insert(i);
        }
        relations.append(part.relations);
    });
    relations.shrink_to_fit();
    // The rest of the index, a shard to a budget's worth of blobs.
    let mut shards: Vec<Vec<usize>> = Vec::new();
    let mut size = 0;
    for &(i, n) in &later {
        if shards.is_empty() || size + n * LOCATION_BYTES > budget {
            shards.push(Vec::new());
            size = 0;
        }
        shards.last_mut().unwrap().push(i);
        size += n * LOCATION_BYTES;
    }
    let located: usize = locations.len() + later.iter().map(|l| l.1).sum::<usize>();
    eprintln!(
        "nodes: {located} located ({:.1} GB index, in {} parts), {} tagged; {} relations; {} ({:.1?})",
        located as f64 * LOCATION_BYTES as f64 / 1e9,
        shards.len() + 1,
        w.counts().0,
        relations.len(),
        memory(),
        t.elapsed()
    );

    // Pass 2: ways, written as they come, but in a region for
    // multipolygons' members cut short, held back to be completed.
    // Untagged ones are kept only as relation members.
    let needed = Ids::new(relations.member_ids.clone());
    let in_multipolygons = Ids::new(relations.iter().filter(|r| r.multipolygon || r.country).flat_map(|r| r.member_ids.iter().copied()).collect());
    let mut index: HashMap<i64, u32> = HashMap::new();
    let mut held: Vec<SubsetWay> = Vec::new();
    // Multipolygons' members kept whole.
    let mut whole: HashSet<i64> = HashSet::new();
    let mut way_ranges: Vec<(usize, [i64; 2])> = Vec::new();
    // Where each blob's ways' coordinates went, for the later parts to fill.
    let mut placed: Vec<(usize, u64, u64)> = Vec::new();
    let parts = |_, block| way_part(block, &strings, &locations, &needed, region, !shards.is_empty());
    assert!(shards.is_empty() || region.is_none(), "a region's nodes are over the index's budget: ingest it from a smaller extract");
    each_blob(pbf, &|i| !way_blobs.contains(&i), &parts, |i, part| {
        way_ranges.extend(part.ids.map(|r| (i, r)));
        let start = w.counts().2;
        let (mut c0, mut t0, mut r0) = (0usize, 0usize, 0usize);
        for &(id, c1, t1, r1, cut) in &part.ways {
            let coords = &part.coords[c0..c1 as usize];
            let tags = &part.tags[t0..t1 as usize];
            let refs = (r1 as usize > r0).then(|| &part.refs[r0..r1 as usize]);
            if region.is_some() && cut && in_multipolygons.contains(&id) {
                held.push((id, coords.to_vec(), refs.map(|r| r.to_vec()), tags.to_vec()));
            } else {
                if in_multipolygons.contains(&id) {
                    whole.insert(id);
                }
                let tags = w.push_tags(tags);
                let wi = w.push_way(id, coords, refs, tags);
                if needed.contains(&id) {
                    index.insert(id, wi);
                }
            }
            (c0, t0, r0) = (c1 as usize, t1 as usize, r1 as usize);
        }
        placed.push((i, start, w.counts().2 - start));
    });
    drop(in_multipolygons);
    // The other parts of the index, each in turn, and what of the ways'
    // coordinates each holds, in place.
    if !shards.is_empty() {
        let mut map = w.coords_mut().expect("map coordinates");
        let all: &mut [[i32; 2]] = bytemuck::cast_slice_mut(&mut map[..]);
        let coords = Shared(all.as_mut_ptr(), all.len());
        let mut missing = 0;
        for (k, shard) in shards.iter().enumerate() {
            drop(std::mem::take(&mut locations));
            locations = Locations::with_capacity(later.iter().filter(|l| shard.binary_search(&l.0).is_ok()).map(|l| l.1).sum());
            each_blob(pbf, &|i| shard.binary_search(&i).is_err(), &|_, block| node_locations(block), |_, part| {
                for (id, c) in part {
                    locations.push(id, c);
                }
            });
            let last = k + 1 == shards.len();
            let fill = |i: usize, block| {
                let Ok(at) = placed.binary_search_by_key(&i, |p| p.0) else { return 0 };
                let (_, start, len) = placed[at];
                // Each blob's ways' coordinates are their own.
                fill_part(block, &locations, &needed, unsafe { coords.slice(start as usize, len as usize) }, last)
            };
            each_blob(pbf, &|i| !way_blobs.contains(&i), &fill, |_, n| missing += n);
            eprintln!("ways: part {} of the index ({:.1} GB) filled in; {} ({:.1?})", k + 2, locations.bytes() as f64 / 1e9, memory(), t.elapsed());
        }
        if missing > 0 {
            eprintln!("ways: {missing} nodes not in the file, each at its way's node before (or after)");
        }
    }
    drop(locations);
    if region.is_some() {
        complete_multipolygons(pbf, &strings, &mut held, &whole, &relations, [&node_ranges, &way_ranges]);
        for (id, coords, refs, tags) in &held {
            let tags = w.push_tags(tags);
            let wi = w.push_way(*id, coords, refs.as_deref(), tags);
            if needed.contains(id) {
                index.insert(*id, wi);
            }
        }
    }
    eprintln!("ways: {}; {} ({:.1?})", w.counts().1, memory(), t.elapsed());

    let rel_strings = rel_strings.into_vec();
    let mut moved: HashMap<u32, u32> = HashMap::new();
    let mut to_file = |i: u32| *moved.entry(i).or_insert_with(|| strings.intern(&rel_strings[i as usize]));
    for r in relations.iter() {
        if r.tags.is_empty() || !r.member_ids.iter().any(|id| index.contains_key(id)) {
            continue;
        }
        let members: Vec<Member> = r
            .member_ids
            .iter()
            .zip(r.member_roles)
            .filter_map(|(id, &role)| index.get(id).map(|&way| Member { way, role: to_file(role) }))
            .collect();
        let nodes: Vec<(i64, u32)> = r.node_ids.iter().zip(r.node_roles).map(|(&id, &role)| (id, to_file(role))).collect();
        let tags: Vec<Tag> = r.tags.iter().map(|t| Tag { key: to_file(t.key), value: to_file(t.value) }).collect();
        let tags = w.push_tags(&tags);
        w.push_relation(r.id, members, &nodes, tags);
    }
    let (nodes, ways, coords, rels) = w.counts();
    w.finish(strings).expect("write rosm");
    eprintln!("ways: written in file order; {} ({:.1?})", memory(), t.elapsed());
    crate::rosm::sort(&unsorted, out).expect("sort rosm");
    std::fs::remove_file(&unsorted).expect("remove unsorted rosm");
    eprintln!(
        "wrote {}: {nodes} nodes, {ways} ways, {coords} coords, {rels} relations; {} ({:.1?})",
        out.display(),
        memory(),
        t.elapsed()
    );
}

/// A subset's way, held back: id, coordinates, node ids if kept, tags.
type SubsetWay = (i64, Vec<[i32; 2]>, Option<Vec<i64>>, Vec<Tag>);

/// Whether a blob holds any of `ids` (ascending), by the id range of each
/// blob holding any (`ranges`, by blob).
fn may_hold(ranges: &[(usize, [i64; 2])], blob: usize, ids: &[i64]) -> bool {
    let Ok(k) = ranges.binary_search_by_key(&blob, |r| r.0) else { return false };
    let [lo, hi] = ranges[k].1;
    ids.get(ids.partition_point(|&id| id < lo)).is_some_and(|&id| id <= hi)
}

/// Fetch the member ways of the multipolygons that reach the region, and of
/// every country's outline, whole, but for those already kept whole
/// (`whole`): a lake or river cut at the region's edge wouldn't close into
/// a ring. Those held back cut short
/// (`ways`) are completed, and the rest added to them. Only blobs whose
/// node or way id ranges (`ranges`) might hold what's wanted are read.
fn complete_multipolygons(
    pbf: &Path,
    strings: &Strings,
    ways: &mut Vec<SubsetWay>,
    whole: &HashSet<i64>,
    rels: &Relations,
    ranges: [&[(usize, [i64; 2])]; 2],
) {
    let held: HashSet<i64> = ways.iter().map(|w| w.0).collect();
    let wanted: HashSet<i64> = rels
        .iter()
        .filter(|r| r.country || r.multipolygon && r.member_ids.iter().any(|id| held.contains(id) || whole.contains(id)))
        .flat_map(|r| r.member_ids.iter().copied())
        .filter(|id| !whole.contains(id))
        .collect();
    if wanted.is_empty() {
        return;
    }
    // Their node refs and tags, then those nodes' locations.
    let mut sorted: Vec<i64> = wanted.iter().copied().collect();
    sorted.sort_unstable();
    let mut fetched: Vec<(i64, Vec<i64>, Vec<Tag>, bool)> = Vec::new();
    each_blob(
        pbf,
        &|i| !may_hold(ranges[1], i, &sorted),
        &|_, block: PrimitiveBlock| {
            let mut v = Vec::new();
            for group in block.groups() {
                for w in group.ways() {
                    if wanted.contains(&w.id()) {
                        let mut tags = Vec::new();
                        intern(strings, w.tags(), &mut tags);
                        v.push((w.id(), w.refs().collect::<Vec<i64>>(), tags, keeps_refs(w.tags())));
                    }
                }
            }
            v
        },
        |_, mut v| fetched.append(&mut v),
    );
    let nodes: HashSet<i64> = fetched.iter().flat_map(|w| w.1.iter().copied()).collect();
    let mut sorted: Vec<i64> = nodes.iter().copied().collect();
    sorted.sort_unstable();
    let mut locations: HashMap<i64, [i32; 2]> = HashMap::new();
    each_blob(
        pbf,
        &|i| !may_hold(ranges[0], i, &sorted),
        &|_, block: PrimitiveBlock| {
            let mut v = Vec::new();
            for group in block.groups() {
                for n in group.dense_nodes() {
                    if nodes.contains(&n.id()) {
                        v.push((n.id(), [n.decimicro_lon(), n.decimicro_lat()]));
                    }
                }
                for n in group.nodes() {
                    if nodes.contains(&n.id()) {
                        v.push((n.id(), [n.decimicro_lon(), n.decimicro_lat()]));
                    }
                }
            }
            v
        },
        |_, v| locations.extend(v),
    );
    let index: HashMap<i64, usize> = ways.iter().enumerate().map(|(i, w)| (w.0, i)).collect();
    let mut added = 0;
    for (id, refs, tags, with_refs) in fetched {
        let located: Vec<(i64, [i32; 2])> = refs.iter().filter_map(|r| Some((*r, *locations.get(r)?))).collect();
        if located.len() < 2 {
            continue;
        }
        let coords = located.iter().map(|l| l.1).collect();
        let ids = with_refs.then(|| located.iter().map(|l| l.0).collect());
        match index.get(&id) {
            Some(&i) => {
                ways[i].1 = coords;
                ways[i].2 = ids;
            }
            None => {
                ways.push((id, coords, ids, tags));
                added += 1;
            }
        }
    }
    ways.sort_unstable_by_key(|w| w.0);
    eprintln!("completed multipolygons: {} member ways ({added} new), {} nodes", wanted.len(), locations.len());
}
