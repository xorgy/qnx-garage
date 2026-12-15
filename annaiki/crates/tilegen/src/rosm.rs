//! Resolved OSM: the tile builder's input. Ways carry their coordinates
//! inline and relations point at ways by index, so building tiles never looks
//! a node up. Every table is a POD array in a [`podfile`], read in place.
//!
//! Coordinates are WGS84 in 1e-7 degrees, `[lon, lat]`.
//!
//! Roads (and ferries) also keep their node ids, one per coordinate, for
//! routing: which ways meet where, and what a turn restriction's via node
//! is. Restrictions keep their node members too.

use annaiki_format::podfile::{PodReader, PodStream};
use bytemuck::{Pod, Zeroable};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

pub const MAGIC: [u8; 8] = *b"ROSM\0\0\0\x01";

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Tag {
    pub key: u32,
    pub value: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Node {
    pub id: i64,
    pub coord: [i32; 2],
    pub tags: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Way {
    pub id: i64,
    pub coords: [u64; 2],
    pub tags: [u32; 2],
}

/// A way whose node ids are kept: its index, and where its ids start in
/// the `refs` section (one per coordinate; they end where the next way's
/// start).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct RefWay {
    pub way: u32,
    pub _pad: u32,
    pub start: u64,
}

/// A relation's node member, by id: a turn restriction's via node.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct NodeMember {
    /// Index into the relation table.
    pub relation: u32,
    /// String index of the role.
    pub role: u32,
    pub id: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Member {
    /// Index into the way table.
    pub way: u32,
    /// String index of the role.
    pub role: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct Relation {
    pub id: i64,
    pub members: [u32; 2],
    pub tags: [u32; 2],
}

/// Interns strings, from any number of threads: each string gets the next
/// index the first time it's seen.
pub struct Strings {
    shards: Vec<Mutex<HashMap<Box<str>, u32>>>,
    next: AtomicU32,
}

const SHARDS: usize = 64;

impl Default for Strings {
    fn default() -> Self {
        Self { shards: (0..SHARDS).map(|_| Mutex::default()).collect(), next: AtomicU32::new(0) }
    }
}

impl Strings {
    pub fn intern(&self, s: &str) -> u32 {
        let h = s.bytes().fold(0x811c9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x01000193));
        let mut shard = self.shards[h as usize % SHARDS].lock().unwrap();
        if let Some(&i) = shard.get(s) {
            return i;
        }
        let i = self.next.fetch_add(1, Ordering::Relaxed);
        shard.insert(s.into(), i);
        i
    }

    /// The strings, by index.
    pub fn into_vec(self) -> Vec<Box<str>> {
        let mut all: Vec<(u32, Box<str>)> =
            self.shards.into_iter().flat_map(|m| m.into_inner().unwrap().into_iter().map(|(s, i)| (i, s))).collect();
        all.sort_unstable_by_key(|e| e.0);
        all.into_iter().map(|e| e.1).collect()
    }

    /// The string blob and the offset table indexing it.
    fn tables(self) -> (Vec<u8>, Vec<u32>) {
        let all = self.into_vec();
        let mut data = Vec::with_capacity(all.iter().map(|s| s.len()).sum());
        let mut offsets = Vec::with_capacity(all.len() + 1);
        offsets.push(0);
        for s in all {
            data.extend_from_slice(s.as_bytes());
            offsets.push(u32::try_from(data.len()).expect("over 4 GB of strings"));
        }
        (data, offsets)
    }
}

/// A table staged in a temporary file while the coordinates stream.
struct Staged<T> {
    path: PathBuf,
    out: BufWriter<File>,
    len: u64,
    _t: std::marker::PhantomData<T>,
}

impl<T: Pod> Staged<T> {
    fn new(path: PathBuf) -> std::io::Result<Self> {
        let out = BufWriter::with_capacity(4 << 20, File::create(&path)?);
        Ok(Self { path, out, len: 0, _t: Default::default() })
    }

    fn push(&mut self, items: &[T]) -> std::io::Result<u64> {
        let at = self.len;
        self.out.write_all(bytemuck::cast_slice(items))?;
        self.len += items.len() as u64;
        Ok(at)
    }
}

/// Writes a ROSM file as it's produced. Coordinates, the bulk of it, stream
/// straight into the file; nodes, ways and tags are staged beside it and
/// copied in at the end; relations are kept in memory, and strings are
/// interned separately, so workers can intern while ways are written.
pub struct RosmWriter {
    out: PodStream,
    /// Where the coordinates start in the file, and how many there are.
    coords_at: u64,
    coords: u64,
    tags: Staged<Tag>,
    nodes: Staged<Node>,
    ways: Staged<Way>,
    refs: Staged<i64>,
    ref_ways: Vec<RefWay>,
    relations: Vec<Relation>,
    members: Vec<Member>,
    node_members: Vec<NodeMember>,
    /// The area this was cut to, if a subset: min lon, min lat, max lon, max lat.
    pub bbox: Option<[i32; 4]>,
    /// The region this was cut to, as rings filled even-odd.
    pub region: Vec<Vec<[i32; 2]>>,
}

impl RosmWriter {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        let staged = |ext: &str| path.with_extension(format!("{ext}.tmp"));
        let mut out = PodStream::create(path, MAGIC, 16)?;
        let coords_at = out.begin("coords")?;
        Ok(Self {
            out,
            coords_at,
            coords: 0,
            tags: Staged::new(staged("tags"))?,
            nodes: Staged::new(staged("nodes"))?,
            ways: Staged::new(staged("ways"))?,
            refs: Staged::new(staged("refs"))?,
            ref_ways: Vec::new(),
            relations: Vec::new(),
            members: Vec::new(),
            node_members: Vec::new(),
            bbox: None,
            region: Vec::new(),
        })
    }

    /// Tags already interned; returns their range.
    pub fn push_tags(&mut self, tags: &[Tag]) -> [u32; 2] {
        let at = self.tags.push(tags).expect("write tags");
        [u32::try_from(at).expect("tag count"), u32::try_from(at + tags.len() as u64).expect("tag count")]
    }

    pub fn push_node(&mut self, node: Node) {
        self.nodes.push(&[node]).expect("write node");
    }

    /// A way and its coordinates, and its node ids if they're kept (one
    /// per coordinate); returns its index.
    pub fn push_way(&mut self, id: i64, coords: &[[i32; 2]], refs: Option<&[i64]>, tags: [u32; 2]) -> u32 {
        let start = self.coords;
        self.out.write(bytemuck::cast_slice(coords)).expect("write coords");
        self.coords += coords.len() as u64;
        let index = u32::try_from(self.ways.push(&[Way { id, coords: [start, self.coords], tags }]).expect("write way")).expect("way count");
        if let Some(refs) = refs {
            assert_eq!(refs.len(), coords.len(), "a node id per coordinate");
            let start = self.refs.push(refs).expect("write refs");
            self.ref_ways.push(RefWay { way: index, _pad: 0, start });
        }
        index
    }

    /// A relation over ways already pushed, by index, and nodes by id.
    pub fn push_relation(&mut self, id: i64, members: impl IntoIterator<Item = Member>, nodes: &[(i64, u32)], tags: [u32; 2]) {
        let start = self.members.len() as u32;
        self.members.extend(members);
        let relation = self.relations.len() as u32;
        self.node_members.extend(nodes.iter().map(|&(id, role)| NodeMember { relation, role, id }));
        self.relations.push(Relation { id, members: [start, self.members.len() as u32], tags });
    }

    /// The coordinates written so far, to change in place.
    pub fn coords_mut(&mut self) -> std::io::Result<memmap2::MmapMut> {
        let (at, len) = (self.coords_at, self.coords as usize * size_of::<[i32; 2]>());
        let file = self.out.file()?;
        unsafe { memmap2::MmapOptions::new().offset(at).len(len).map_mut(file) }
    }

    pub fn counts(&self) -> (u64, u64, u64, usize) {
        (self.nodes.len, self.ways.len, self.coords, self.relations.len())
    }

    /// Finish the file with the strings its tags were interned into.
    pub fn finish(mut self, strings: Strings) -> std::io::Result<()> {
        self.out.end()?;
        self.tags.out.flush()?;
        self.nodes.out.flush()?;
        self.ways.out.flush()?;
        self.refs.out.flush()?;
        self.out.add_file("tags", &self.tags.path)?;
        self.out.add_file("nodes", &self.nodes.path)?;
        self.out.add_file("ways", &self.ways.path)?;
        self.out.add_file("refs", &self.refs.path)?;
        for p in [&self.tags.path, &self.nodes.path, &self.ways.path, &self.refs.path] {
            std::fs::remove_file(p)?;
        }
        self.out.add("refways", &self.ref_ways)?;
        self.out.add("rels", &self.relations)?;
        self.out.add("members", &self.members)?;
        self.out.add("relnodes", &self.node_members)?;
        let (data, offsets) = strings.tables();
        self.out.add("strdata", &data)?;
        self.out.add("stroff", &offsets)?;
        if let Some(b) = self.bbox {
            self.out.add("bbox", &b)?;
        }
        if !self.region.is_empty() {
            let mut end = 0;
            let ends: Vec<u32> = self.region.iter().map(|r| {
                end += r.len() as u32;
                end
            }).collect();
            self.out.add("region", &self.region.concat())?;
            self.out.add("regends", &ends)?;
        }
        self.out.finish()
    }
}

/// A mapped ROSM file.
pub struct Rosm<'a> {
    strdata: &'a [u8],
    stroff: &'a [u32],
    pub tags: &'a [Tag],
    pub nodes: &'a [Node],
    pub ways: &'a [Way],
    pub coords: &'a [[i32; 2]],
    pub relations: &'a [Relation],
    pub members: &'a [Member],
    /// Node ids of the ways that keep them, and which ways those are,
    /// ascending.
    pub refs: &'a [i64],
    pub ref_ways: &'a [RefWay],
    /// Relations' node members, by relation, ascending.
    pub node_members: &'a [NodeMember],
    /// The area a subset was cut to: min lon, min lat, max lon, max lat.
    pub bbox: Option<[i32; 4]>,
    /// The rings of the region the data was cut to, one after another, and
    /// where each ends; empty if none is recorded.
    region: &'a [[i32; 2]],
    region_ends: &'a [u32],
}

impl<'a> Rosm<'a> {
    pub fn new(bytes: &'a [u8]) -> std::io::Result<Self> {
        let r = PodReader::new(bytes, MAGIC)?;
        Ok(Self {
            strdata: r.bytes("strdata"),
            stroff: r.get("stroff")?,
            tags: r.get("tags")?,
            nodes: r.get("nodes")?,
            ways: r.get("ways")?,
            coords: r.get("coords")?,
            relations: r.get("rels")?,
            members: r.get("members")?,
            refs: r.get("refs")?,
            ref_ways: r.get("refways")?,
            node_members: r.get("relnodes")?,
            bbox: r.get::<i32>("bbox")?.try_into().ok(),
            region: r.get("region")?,
            region_ends: r.get("regends")?,
        })
    }

    /// Within the region the data was cut to, not its margin; false where
    /// none is recorded.
    pub fn within(&self, c: [i32; 2]) -> bool {
        let (px, py) = (c[0] as f64, c[1] as f64);
        let mut inside = false;
        let mut start = 0;
        for &end in self.region_ends {
            let ring = &self.region[start..end as usize];
            start = end as usize;
            for (i, a) in ring.iter().enumerate() {
                let b = ring[(i + 1) % ring.len()];
                let (a, b) = ([a[0] as f64, a[1] as f64], [b[0] as f64, b[1] as f64]);
                if (a[1] > py) != (b[1] > py) && px < a[0] + (py - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
                    inside = !inside;
                }
            }
        }
        inside
    }

    /// Whether a box (min lon, min lat, max lon, max lat) meets the box of
    /// any ring of the region the data was cut to; true where none is
    /// recorded.
    pub fn meets_region(&self, b: [i32; 4]) -> bool {
        let mut start = 0;
        self.region_ends.is_empty()
            || self.region_ends.iter().any(|&end| {
                let ring = &self.region[start..end as usize];
                start = end as usize;
                ring.iter().any(|p| p[0] >= b[0]) && ring.iter().any(|p| p[0] <= b[2]) && ring.iter().any(|p| p[1] >= b[1]) && ring.iter().any(|p| p[1] <= b[3])
            })
    }

    pub fn str(&self, i: u32) -> &'a str {
        let (a, b) = (self.stroff[i as usize] as usize, self.stroff[i as usize + 1] as usize);
        // Strings were valid UTF-8 when interned.
        unsafe { std::str::from_utf8_unchecked(&self.strdata[a..b]) }
    }

    pub fn tag_slice(&self, range: [u32; 2]) -> TagView<'a, '_> {
        TagView { rosm: self, tags: &self.tags[range[0] as usize..range[1] as usize] }
    }

    pub fn way_coords(&self, way: &Way) -> &'a [[i32; 2]] {
        &self.coords[way.coords[0] as usize..way.coords[1] as usize]
    }

    /// The node ids of the `i`th way in `ref_ways`, one per coordinate.
    pub fn ref_way_ids(&self, i: usize) -> &'a [i64] {
        let start = self.ref_ways[i].start as usize;
        let end = self.ref_ways.get(i + 1).map_or(self.refs.len(), |r| r.start as usize);
        &self.refs[start..end]
    }

    /// A relation's node members.
    pub fn relation_nodes(&self, relation: u32) -> &'a [NodeMember] {
        let start = self.node_members.partition_point(|m| m.relation < relation);
        let end = start + self.node_members[start..].partition_point(|m| m.relation == relation);
        &self.node_members[start..end]
    }
}

#[derive(Clone, Copy)]
pub struct TagView<'a, 'r> {
    rosm: &'r Rosm<'a>,
    tags: &'a [Tag],
}

impl<'a> TagView<'a, '_> {
    pub fn get(&self, key: &str) -> Option<&'a str> {
        self.tags.iter().find(|t| self.rosm.str(t.key) == key).map(|t| self.rosm.str(t.value))
    }

    pub fn is(&self, key: &str, value: &str) -> bool {
        self.get(key) == Some(value)
    }


    pub fn iter(&self) -> impl Iterator<Item = (&'a str, &'a str)> + '_ {
        self.tags.iter().map(|t| (self.rosm.str(t.key), self.rosm.str(t.value)))
    }

    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }
}

/// Bits `x` and `y` interleaved, `x` low: the Morton (Z-order) code, which
/// keeps tiles near each other near each other, at every zoom at once.
pub fn morton(x: u32, y: u32) -> u32 {
    let spread = |v: u32| {
        let mut v = v & 0xFFFF;
        v = (v | (v << 8)) & 0x00FF_00FF;
        v = (v | (v << 4)) & 0x0F0F_0F0F;
        v = (v | (v << 2)) & 0x3333_3333;
        (v | (v << 1)) & 0x5555_5555
    };
    spread(x) | spread(y) << 1
}

/// The tile coordinates a Morton code stands for.
pub fn unmorton(m: u32) -> (u32, u32) {
    let pack = |v: u32| {
        let mut v = v & 0x5555_5555;
        v = (v | (v >> 1)) & 0x3333_3333;
        v = (v | (v >> 2)) & 0x0F0F_0F0F;
        v = (v | (v >> 4)) & 0x00FF_00FF;
        (v | (v >> 8)) & 0xFFFF
    };
    (pack(m), pack(m >> 1))
}

/// Zoom of the tiles a way is sorted by, and of the blocks it's gathered
/// into first.
const SORT_ZOOM: u32 = 14;
const SORT_BLOCK_ZOOM: u32 = 6;

/// Where a way goes: the Morton code of the z14 tile its first point is in.
fn sort_key(c: [i32; 2]) -> u32 {
    let p = crate::geom::project(c);
    let n = (1u32 << SORT_ZOOM) as f64;
    let t = |v: f64| (v * n).floor().clamp(0.0, n - 1.0) as u32;
    morton(t(p[0]), t(p[1]))
}

/// A table written from many threads at once, each to its own places.
struct Scatter<T>(*mut T, usize);

unsafe impl<T: Send> Sync for Scatter<T> {}

impl<T: Copy> Scatter<T> {
    fn of(v: &mut [T]) -> Self {
        Scatter(v.as_mut_ptr(), v.len())
    }

    /// # Safety
    /// No two threads may write the same places.
    unsafe fn put(&self, at: usize, items: &[T]) {
        assert!(at + items.len() <= self.1);
        unsafe { std::ptr::copy_nonoverlapping(items.as_ptr(), self.0.add(at), items.len()) };
    }

    /// # Safety
    /// As [`put`](Self::put), and none other may write them while it's held.
    #[allow(clippy::mut_from_ref)]
    unsafe fn range(&self, start: usize, end: usize) -> &mut [T] {
        assert!(start <= end && end <= self.1);
        unsafe { std::slice::from_raw_parts_mut(self.0.add(start), end - start) }
    }
}

/// Writes to the places in a file a block of ways goes, a buffer's worth at
/// a time.
struct Run {
    at: u64,
    buf: Vec<u8>,
}

impl Run {
    const SIZE: usize = 64 << 10;

    fn put(&mut self, file: &File, bytes: &[u8]) -> std::io::Result<()> {
        use std::os::unix::fs::FileExt;
        if self.buf.len() + bytes.len() > Self::SIZE {
            self.flush(file)?;
        }
        if bytes.len() > Self::SIZE {
            file.write_all_at(bytes, self.at)?;
            self.at += bytes.len() as u64;
        } else {
            self.buf.extend_from_slice(bytes);
        }
        Ok(())
    }

    fn flush(&mut self, file: &File) -> std::io::Result<()> {
        use std::os::unix::fs::FileExt;
        file.write_all_at(&self.buf, self.at)?;
        self.at += self.buf.len() as u64;
        self.buf.clear();
        Ok(())
    }
}

/// Memory a step may take, waited for when others hold it.
struct Budget {
    free: std::sync::Mutex<u64>,
    freed: std::sync::Condvar,
    total: u64,
}

impl Budget {
    fn take(&self, n: u64) -> u64 {
        let n = n.min(self.total);
        let mut free = self.free.lock().unwrap();
        while *free < n {
            free = self.freed.wait(free).unwrap();
        }
        *free -= n;
        n
    }

    fn give(&self, n: u64) {
        *self.free.lock().unwrap() += n;
        self.freed.notify_all();
    }
}

/// Rewrite a ROSM with its ways and nodes in the order tiles are built in:
/// by the Morton code of the z14 tile each way's first point (or the node)
/// is in, a z8 block's together, in turn, so a block's are read from one
/// stretch of the file, not from all over it. Their coordinates, tags and
/// node ids go with them; relations are pointed at their ways' new places.
///
/// The input is read once in order, each way copied to the next place in
/// its z6 block's run, written a buffer at a time; then each block is read
/// back, sorted and written again, a block's worth of memory at a time.
pub fn sort(input: &Path, output: &Path) -> std::io::Result<()> {
    use rayon::prelude::*;
    use std::os::unix::fs::FileExt;
    let file = File::open(input)?;
    let map = unsafe { memmap2::Mmap::map(&file)? };
    map.advise(memmap2::Advice::Sequential).ok();
    let r = Rosm::new(&map)?;
    let n = r.ways.len();
    // Each way's coordinates, tags and node ids, one way's after another's.
    let tag_span = (r.ways.first().map_or(0, |w| w.tags[0]), r.ways.last().map_or(0, |w| w.tags[1]));
    assert!(r.ways.par_windows(2).all(|w| w[0].coords[1] == w[1].coords[0] && w[0].tags[1] == w[1].tags[0]), "ways' tables in way order");
    assert!(r.ref_ways.windows(2).all(|w| w[0].way < w[1].way), "node ids in way order");
    let mut refs_of = vec![0u32; n];
    for (i, rw) in r.ref_ways.iter().enumerate() {
        refs_of[rw.way as usize] = r.ref_way_ids(i).len() as u32;
    }
    let key: Vec<u32> = r.ways.par_iter().map(|w| sort_key(r.coords[w.coords[0] as usize])).collect();
    let blocks = 1usize << (2 * SORT_BLOCK_ZOOM);
    let block = |i: usize| (key[i] >> (2 * (SORT_ZOOM - SORT_BLOCK_ZOOM))) as usize;
    // Ways, coordinates, tags and node ids, by table.
    let sizes = |i: usize| {
        let w = &r.ways[i];
        [1, w.coords[1] - w.coords[0], (w.tags[1] - w.tags[0]) as u64, refs_of[i] as u64]
    };

    // How much each run of input ways puts in each block, and where its
    // share starts: blocks in order, a block's runs in input order.
    const RUNS: usize = 8;
    let run_len = n.div_ceil(RUNS).max(1);
    let mut at: Vec<Vec<[u64; 4]>> = (0..RUNS)
        .into_par_iter()
        .map(|k| {
            let mut c = vec![[0u64; 4]; blocks];
            for i in k * run_len..((k + 1) * run_len).min(n) {
                let s = sizes(i);
                for t in 0..4 {
                    c[block(i)][t] += s[t];
                }
            }
            c
        })
        .collect();
    let mut next = [0u64, 0, tag_span.0 as u64, 0];
    let mut starts = vec![[0u64; 4]; blocks + 1];
    for b in 0..blocks {
        starts[b] = next;
        for run in at.iter_mut() {
            let size = run[b];
            run[b] = next;
            for t in 0..4 {
                next[t] += size[t];
            }
        }
    }
    starts[blocks] = next;
    let total = next;

    let mut out = PodStream::create(output, MAGIC, 16)?;
    let section = |out: &mut PodStream, name: &str, len: u64| -> std::io::Result<u64> {
        let at = out.begin(name)?;
        out.reserve(len)?;
        out.end()?;
        Ok(at)
    };
    const ITEM: [u64; 4] = [size_of::<Way>() as u64, 8, size_of::<Tag>() as u64, 8];
    let coords_at = section(&mut out, "coords", total[1] * ITEM[1])?;
    // Nodes the same way, and their tags, ahead of the ways': gathered in
    // order, as they're far fewer.
    let node_span = (r.nodes.first().map_or(0, |n| n.tags[0]), r.nodes.last().map_or(0, |n| n.tags[1]));
    assert!(r.nodes.par_windows(2).all(|w| w[0].tags[1] == w[1].tags[0]) && node_span.1 <= tag_span.0, "nodes' tags in node order, before ways'");
    let mut by_place: Vec<(u32, i64, u32)> = r.nodes.par_iter().enumerate().map(|(i, n)| (sort_key(n.coord), n.id, i as u32)).collect();
    by_place.par_sort_unstable();
    let tags_at = out.begin("tags")?;
    out.write(bytemuck::cast_slice(&r.tags[..node_span.0 as usize]))?;
    let mut nodes = Vec::with_capacity(r.nodes.len());
    let mut tag_at = node_span.0;
    for &(_, _, i) in &by_place {
        let n = r.nodes[i as usize];
        let tags = &r.tags[n.tags[0] as usize..n.tags[1] as usize];
        out.write(bytemuck::cast_slice(tags))?;
        nodes.push(Node { tags: [tag_at, tag_at + tags.len() as u32], ..n });
        tag_at += tags.len() as u32;
    }
    drop(by_place);
    out.write(bytemuck::cast_slice(&r.tags[node_span.1 as usize..tag_span.0 as usize]))?;
    out.reserve((tag_span.1 - tag_span.0) as u64 * ITEM[2])?;
    out.write(bytemuck::cast_slice(&r.tags[tag_span.1 as usize..]))?;
    out.end()?;
    out.add("nodes", &nodes)?;
    drop(nodes);
    let ways_at = section(&mut out, "ways", n as u64 * ITEM[0])?;
    let refs_at = section(&mut out, "refs", total[3] * ITEM[3])?;
    let base = [ways_at, coords_at, tags_at, refs_at];
    let f = out.file()?;

    // Each way to its block's run, in input order: the file read through
    // once, the runs written forward a buffer at a time.
    let mut old = vec![0u32; n];
    let olds = Scatter::of(&mut old);
    let run_refs: Vec<u64> = (0..RUNS)
        .map(|k| (k * run_len..((k + 1) * run_len).min(n)).map(|i| refs_of[i] as u64).sum::<u64>())
        .scan(0, |acc, len| {
            let start = *acc;
            *acc += len;
            Some(start)
        })
        .collect();
    at.par_iter().enumerate().try_for_each(|(k, cursor)| -> std::io::Result<()> {
        let mut runs: Vec<[Run; 4]> = cursor.iter().map(|c| [0, 1, 2, 3].map(|t| Run { at: base[t] + c[t] * ITEM[t], buf: Vec::new() })).collect();
        let mut slot: Vec<u64> = cursor.iter().map(|c| c[0]).collect();
        let mut ref_at = run_refs[k] as usize;
        for i in k * run_len..((k + 1) * run_len).min(n) {
            let w = r.ways[i];
            let (b, s) = (block(i), sizes(i));
            let run = &mut runs[b];
            let (c, t) = ((run[1].at - base[1]) / ITEM[1] + run[1].buf.len() as u64 / ITEM[1], (run[2].at - base[2]) / ITEM[2] + run[2].buf.len() as u64 / ITEM[2]);
            let way = Way { id: w.id, coords: [c, c + s[1]], tags: [t as u32, (t + s[2]) as u32] };
            run[0].put(f, bytemuck::bytes_of(&way))?;
            run[1].put(f, bytemuck::cast_slice(r.way_coords(&w)))?;
            run[2].put(f, bytemuck::cast_slice(&r.tags[w.tags[0] as usize..w.tags[1] as usize]))?;
            run[3].put(f, bytemuck::cast_slice(&r.refs[ref_at..ref_at + s[3] as usize]))?;
            unsafe { olds.put(slot[b] as usize, &[i as u32]) };
            slot[b] += 1;
            ref_at += s[3] as usize;
        }
        for run in runs.iter_mut().flatten() {
            run.flush(f)?;
        }
        Ok(())
    })?;
    drop(at);

    // Each block's ways in order, the block read back and written again,
    // as many blocks at once as memory allows.
    let budget = Budget { free: std::sync::Mutex::new(16 << 30), freed: Default::default(), total: 16 << 30 };
    let mut new_index = vec![0u32; n];
    let new = Scatter::of(&mut new_index);
    (0..blocks).into_par_iter().try_for_each(|b| -> std::io::Result<()> {
        let (s, e) = (starts[b], starts[b + 1]);
        if s[0] == e[0] {
            return Ok(());
        }
        let bytes: u64 = (0..4).map(|t| (e[t] - s[t]) * ITEM[t]).sum::<u64>() * 2;
        let held = budget.take(bytes);
        fn read<T: Pod>(f: &File, at: u64, len: u64) -> std::io::Result<Vec<T>> {
            let mut v = vec![T::zeroed(); len as usize];
            f.read_exact_at(bytemuck::cast_slice_mut(&mut v), at)?;
            Ok(v)
        }
        let table = |t: usize| (base[t] + s[t] * ITEM[t], e[t] - s[t]);
        let w0: Vec<Way> = read(f, table(0).0, table(0).1)?;
        let c0: Vec<[i32; 2]> = read(f, table(1).0, table(1).1)?;
        let t0: Vec<Tag> = read(f, table(2).0, table(2).1)?;
        let r0: Vec<i64> = read(f, table(3).0, table(3).1)?;
        let o0 = unsafe { olds.range(s[0] as usize, e[0] as usize) };
        let mut order: Vec<usize> = (0..w0.len()).collect();
        order.sort_unstable_by_key(|&j| (key[o0[j] as usize], w0[j].id));
        // Node ids where each way's start, in the run as it came.
        let mut ref_from = Vec::with_capacity(w0.len());
        let mut acc = 0usize;
        for &o in o0.iter() {
            ref_from.push(acc);
            acc += refs_of[o as usize] as usize;
        }
        let (mut ws, mut cs, mut ts, mut rs) = (Vec::with_capacity(w0.len()), Vec::with_capacity(c0.len()), Vec::with_capacity(t0.len()), Vec::with_capacity(r0.len()));
        let mut os = Vec::with_capacity(w0.len());
        for (slot, &j) in order.iter().enumerate() {
            let w = &w0[j];
            let (cf, tf) = ((w.coords[0] - s[1]) as usize, (w.tags[0] as u64 - s[2]) as usize);
            let (cl, tl, rl) = ((w.coords[1] - w.coords[0]) as usize, (w.tags[1] - w.tags[0]) as usize, refs_of[o0[j] as usize] as usize);
            let (c, t) = (s[1] + cs.len() as u64, (s[2] + ts.len() as u64) as u32);
            ws.push(Way { id: w.id, coords: [c, c + cl as u64], tags: [t, t + tl as u32] });
            cs.extend_from_slice(&c0[cf..cf + cl]);
            ts.extend_from_slice(&t0[tf..tf + tl]);
            rs.extend_from_slice(&r0[ref_from[j]..ref_from[j] + rl]);
            os.push(o0[j]);
            unsafe { new.put(o0[j] as usize, &[(s[0] as usize + slot) as u32]) };
        }
        o0.copy_from_slice(&os);
        f.write_all_at(bytemuck::cast_slice(&ws), base[0] + s[0] * ITEM[0])?;
        f.write_all_at(bytemuck::cast_slice(&cs), base[1] + s[1] * ITEM[1])?;
        f.write_all_at(bytemuck::cast_slice(&ts), base[2] + s[2] * ITEM[2])?;
        f.write_all_at(bytemuck::cast_slice(&rs), base[3] + s[3] * ITEM[3])?;
        budget.give(held);
        Ok(())
    })?;
    // Ways keeping node ids, in their new order.
    let mut ref_ways = Vec::with_capacity(r.ref_ways.len());
    let mut start = 0u64;
    for (slot, &o) in old.iter().enumerate() {
        let len = refs_of[o as usize];
        if len > 0 {
            ref_ways.push(RefWay { way: slot as u32, _pad: 0, start });
            start += len as u64;
        }
    }
    drop((old, key, refs_of));
    let members: Vec<Member> = r.members.par_iter().map(|m| Member { way: new_index[m.way as usize], role: m.role }).collect();
    out.add("refways", &ref_ways)?;
    out.add("rels", r.relations)?;
    out.add("members", &members)?;
    out.add("relnodes", r.node_members)?;
    out.add("strdata", r.strdata)?;
    out.add("stroff", r.stroff)?;
    if let Some(b) = r.bbox {
        out.add("bbox", &b)?;
    }
    if !r.region.is_empty() {
        out.add("region", r.region)?;
        out.add("regends", r.region_ends)?;
    }
    out.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Codes go back to their tiles, and a z8 block's code leads those of
    /// the z14 tiles in it: a block's ways sort together.
    #[test]
    fn morton_codes() {
        for (x, y) in [(0, 0), (1, 0), (0, 1), (16383, 16383), (9000, 300), (12345, 6789)] {
            assert_eq!(unmorton(morton(x, y)), (x, y));
            assert_eq!(morton(x, y) >> 12, morton(x >> 6, y >> 6));
        }
        assert!(morton(1, 0) < morton(0, 1) && morton(0, 1) < morton(2, 0));
    }
}
