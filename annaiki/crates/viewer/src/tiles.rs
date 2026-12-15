//! Resident tiles and the threads that load them.
//!
//! A tile's payload is decompressed on a loader thread into a small scratch
//! buffer that stays in cache, then copied once into the mapped arena the GPU
//! draws from. Decompressing straight into the arena would be one write fewer
//! on paper, but the arena is write-combined on most UMA parts and zstd reads
//! back what it wrote for every match, which would be uncached reads. So the
//! DRAM traffic per tile is: compressed bytes in, payload bytes out, once.
//!
//! The render thread never waits on a loader. Each frame it publishes the
//! tiles it wants, most important first; loaders take from the front of that
//! list, so a stale request is simply never served once the view moves on.

use crate::gpu::{Allocator, MappedBuffer};
use annaiki_format::archive::Archive;
use annaiki_format::class::LabelClass;
use annaiki_format::codec;
use annaiki_format::signs::{Route, decode_routes, shield_min_zoom};
use annaiki_format::tile::{Batch, Label, PATH_UNITS_ZOOM, TileId, TileView};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

pub struct Resident {
    /// Byte offset of the payload in the arena.
    pub offset: u64,
    pub size: u64,
    pub batches: Vec<Batch>,
    pub labels: Labels,
    pub last_used: u64,
}

/// A tile's labels, kept on the CPU that places them.
#[derive(Default)]
pub struct Labels {
    /// Each label, its `glyphs_offset` into `data`.
    pub table: Vec<Label>,
    /// The labels' glyph runs (a shield's, its routes' text), the rest of
    /// the payload gone once read.
    data: Vec<u8>,
    /// For each label, by its place in `table`, its path's place in
    /// `paths`, or `NO_PATH`.
    path_of: Vec<u32>,
    paths: Vec<LabelPath>,
    /// Each path's points, thinned (see `path_importance`), and how far a
    /// path may be simplified before each must stay.
    points: Vec<[i16; 2]>,
    importance: Vec<f32>,
    /// How far along its whole chain each point lies, in path units (see
    /// `Label::path_start`), as measured on the path in full.
    along: Vec<f64>,
    /// Each path's chunks (see `PathChunk`).
    chunks: Vec<PathChunk>,
    /// Shield labels' routes (see `LabelPath::routes`).
    routes: Vec<ShieldRoute>,
}

/// A shield label's route, the zoom it shows from, and which of the signs'
/// templates its marker is drawn from, once looked up (see `template`).
pub struct ShieldRoute {
    pub route: Route,
    pub min_zoom: u8,
    template: std::cell::Cell<u32>,
}

/// A `ShieldRoute::template` not yet looked up, and one there's none for.
const UNKNOWN: u32 = u32::MAX;
const NONE: u32 = u32::MAX - 1;

impl ShieldRoute {
    /// Its marker's template (see `Signs::template_index`).
    pub fn template(&self, signs: &crate::signs::Signs) -> Option<usize> {
        match self.template.get() {
            UNKNOWN => {
                let found = signs.template_index(&self.route);
                self.template.set(found.map_or(NONE, |i| i as u32));
                found
            }
            NONE => None,
            t => Some(t as usize),
        }
    }
}

/// A label along a path: where its points start in `Labels::points` and
/// `along`, how many it has, where its chunks start in `chunks`, the bounds
/// of all its points, and the most of its chunks' `most`; and for a shield,
/// where its routes start in `routes` and how many it has.
struct LabelPath {
    start: u32,
    n: u32,
    chunk: u32,
    routes: (u32, u32),
    bounds: [i16; 4],
    most: f64,
}

/// A label with no path in `Labels::paths`.
const NO_PATH: u32 = u32::MAX;
/// In `Labels::path_of`: another label in the tile has the same path.
const SHARED_PATH: u32 = 1 << 31;

/// How far a thinned label path may stray from the full one, in tile units,
/// and how far any distance along it may be out: half a unit, which is what
/// the tile's rounding to units already allows, and at most a sixteenth of a
/// pixel on screen.
const PATH_THINNING: f32 = 0.5;

/// How far, in tile units, a label path may be simplified before each of its
/// points must stay: Douglas–Peucker, no more than its parent in the
/// subdivision's, so the points over any tolerance are just those
/// simplifying to it keeps. With distances `along` the path, a point also
/// stays where dropping it would move where a distance along the path falls
/// by more than the tolerance, so anchors at distances along the chain land
/// where they would on the full path.
///
/// Label paths keep detail for the deepest zoom. At a coarse tile's units
/// most of it is rounding, steps a unit apart that would turn glyphs every
/// which way, so a tile's are thinned, distances and all, to what its
/// rounding allows; and seen from afar, more than a pixel's worth is left,
/// so placing labels lays them along the path simplified to what the screen
/// shows (without distances: it finds anchors on the thinned path itself).
fn path_importance(path: &[[i16; 2]], along: Option<&[f64]>, importance: &mut Vec<f32>) {
    importance.clear();
    importance.resize(path.len(), 0.0);
    importance[0] = f32::INFINITY;
    importance[path.len() - 1] = f32::INFINITY;
    let p = |i: usize| [path[i][0] as f64, path[i][1] as f64];
    let mut stack = vec![(0, path.len() - 1, f32::INFINITY)];
    while let Some((a, b, cap)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (pa, pb) = (p(a), p(b));
        let c = [pb[0] - pa[0], pb[1] - pa[1]];
        let len2 = c[0] * c[0] + c[1] * c[1];
        let span = along.map_or(1.0, |along| along[b] - along[a]);
        // Squared errors, scaled by the chord's squared length.
        let (mut worst, mut worst_err) = (a + 1, -1.0f64);
        if len2 > 0.0 && span > 0.0 {
            let k = len2 / span;
            for i in a + 1..b {
                let q = [p(i)[0] - pa[0], p(i)[1] - pa[1]];
                let across = q[0] * c[1] - q[1] * c[0];
                let mut err = across * across;
                if let Some(along) = along {
                    let off = (q[0] * c[0] + q[1] * c[1]) - (along[i] - along[a]) * k;
                    err = err.max(off * off);
                }
                if err > worst_err {
                    (worst, worst_err) = (i, err);
                }
            }
            worst_err = (worst_err / len2).sqrt();
        } else {
            worst_err = f64::INFINITY;
        }
        let own = (worst_err as f32).min(cap);
        importance[worst] = own;
        stack.push((a, worst, own));
        stack.push((worst, b, own));
    }
}

/// A label path's points, how far it may be simplified before each must
/// stay, their distances along its chain, and its chunks' bounds and most
/// tile units per unit along (see `Labels`).
pub struct PathMeasures<'a> {
    /// Min x, min y, max x, max y of its points.
    pub bounds: [i16; 4],
    /// The most tile units a segment of it spans per unit along the chain.
    pub most: f64,
    pub points: &'a [[i16; 2]],
    pub importance: &'a [f32],
    pub along: &'a [f64],
    pub chunks: &'a [PathChunk],
}

/// A run of `PATH_CHUNK` segments of a label path, consecutive chunks
/// sharing their end point: what placing labels bounds the path by without
/// projecting each of its points.
#[derive(Clone, Copy)]
pub struct PathChunk {
    /// Min x, min y, max x, max y of its points.
    pub bounds: [i16; 4],
    /// The most tile units a segment of it spans per unit along the chain.
    pub most: f64,
    /// The most importance of its points but the last (see
    /// `path_importance`): any simplifying past it drops all of them.
    pub importance: f32,
}

/// Segments of a label path in one of its `Labels::chunks`.
pub const PATH_CHUNK: usize = 16;

impl Labels {
    /// From a tile's label table and its payload from the table on, which
    /// label offsets index after subtracting `base`.
    fn new(mut table: Vec<Label>, data: Vec<u8>, base: usize, z: u8) -> Self {
        let at = |offset: u32| offset as usize - base;
        let (mut path_of, mut paths, mut points, mut importance, mut along, mut chunks, mut routes) =
            (Vec::with_capacity(table.len()), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut full_along, mut full_importance) = (Vec::new(), Vec::new());
        for label in &table {
            if label.path_count < 2 {
                path_of.push(NO_PATH);
                continue;
            }
            let path: &[[i16; 2]] = bytemuck::cast_slice(&data[at(label.path_offset)..at(label.path_offset) + label.path_count as usize * 4]);
            let stretch = if label.path_stretch == 0 { 1.0 } else { label.path_stretch as f64 / 32768.0 };
            let to_ref = ((PATH_UNITS_ZOOM as i32 - z as i32) as f64).exp2() * stretch;
            let mut g = label.path_start as f64;
            full_along.clear();
            full_along.push(g);
            for w in path.windows(2) {
                g += ((w[1][0] as f64 - w[0][0] as f64).powi(2) + (w[1][1] as f64 - w[0][1] as f64).powi(2)).sqrt() * to_ref;
                full_along.push(g);
            }
            path_importance(path, Some(&full_along), &mut full_importance);
            let start = points.len();
            for (i, _) in full_importance.iter().enumerate().filter(|(_, m)| **m > PATH_THINNING) {
                points.push(path[i]);
                along.push(full_along[i]);
            }
            let kept = &points[start..];
            path_importance(kept, None, &mut full_importance);
            importance.extend_from_slice(&full_importance);
            let bounds = kept.iter().fold([i16::MAX, i16::MAX, i16::MIN, i16::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]);
            let first_chunk = chunks.len();
            let kept_along = &along[start..];
            for first in (0..kept.len() - 1).step_by(PATH_CHUNK) {
                let last = (first + PATH_CHUNK).min(kept.len() - 1);
                let mut b = [i16::MAX, i16::MAX, i16::MIN, i16::MIN];
                for p in &kept[first..=last] {
                    b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
                }
                let mut most = 0.0f64;
                for j in first..last {
                    let units = kept_along[j + 1] - kept_along[j];
                    if units > 0.0 {
                        let (p, q) = (kept[j], kept[j + 1]);
                        most = most.max((q[0] as f64 - p[0] as f64).hypot(q[1] as f64 - p[1] as f64) / units);
                    }
                }
                let importance = importance[start + first..start + last].iter().copied().fold(0.0, f32::max);
                chunks.push(PathChunk { bounds: b, most, importance });
            }
            let most = chunks[first_chunk..].iter().map(|c: &PathChunk| c.most).fold(0.0, f64::max);
            let first_route = routes.len() as u32;
            if LabelClass::from_u8(label.class) == Some(LabelClass::Shield) && label.glyph_count > 0 {
                let text = &data[at(label.glyphs_offset)..at(label.glyphs_offset) + label.glyph_count as usize];
                routes.extend(std::str::from_utf8(text).map(decode_routes).unwrap_or_default().into_iter().map(|r| ShieldRoute {
                    min_zoom: shield_min_zoom(&r),
                    route: r,
                    template: std::cell::Cell::new(UNKNOWN),
                }));
            }
            path_of.push(paths.len() as u32);
            paths.push(LabelPath { start: start as u32, n: kept.len() as u32, chunk: first_chunk as u32, routes: (first_route, routes.len() as u32), bounds, most });
        }
        // Only the glyph runs kept, each as many bytes as `glyphs` reads
        // (`bytes` reads fewer), where runs overlap their union.
        let run = |l: &Label| (at(l.glyphs_offset), (at(l.glyphs_offset) + l.glyph_count as usize * 4).min(data.len()));
        let mut runs: Vec<(usize, usize)> = table.iter().filter(|l| l.glyph_count > 0).map(run).collect();
        runs.sort_unstable();
        let mut kept: Vec<(usize, usize)> = Vec::with_capacity(runs.len());
        for (a, b) in runs {
            match kept.last_mut() {
                Some(last) if a < last.1 => last.1 = last.1.max(b),
                _ => kept.push((a, b)),
            }
        }
        let mut glyphs = Vec::with_capacity(kept.iter().map(|(a, b)| b - a).sum());
        let moved: Vec<usize> = kept
            .iter()
            .map(|&(a, b)| {
                glyphs.extend_from_slice(&data[a..b]);
                glyphs.len() - (b - a)
            })
            .collect();
        for l in table.iter_mut().filter(|l| l.glyph_count > 0) {
            let (a, _) = run(l);
            let i = kept.partition_point(|k| k.1 <= a);
            l.glyphs_offset = (moved[i] + a - kept[i].0) as u32;
        }
        // Paths more than one label lie along, marked.
        let mut offsets: Vec<(u32, usize)> = table.iter().enumerate().filter(|(_, l)| l.path_count >= 2).map(|(i, l)| (l.path_offset, i)).collect();
        offsets.sort_unstable();
        for w in offsets.windows(2).filter(|w| w[0].0 == w[1].0) {
            path_of[w[0].1] |= SHARED_PATH;
            path_of[w[1].1] |= SHARED_PATH;
        }
        let mut l = Labels { table, data: glyphs, path_of, paths, points, importance, along, chunks, routes };
        l.paths.shrink_to_fit();
        l.points.shrink_to_fit();
        l.importance.shrink_to_fit();
        l.along.shrink_to_fit();
        l.chunks.shrink_to_fit();
        l.routes.shrink_to_fit();
        l
    }

    /// A shield label along a path's routes.
    pub fn routes(&self, index: usize) -> &[ShieldRoute] {
        let Some(p) = self.paths.get((self.path_of[index] & !SHARED_PATH) as usize) else { return &[] };
        &self.routes[p.routes.0 as usize..p.routes.1 as usize]
    }

    /// Whether another label in the tile lies along the same path as one
    /// along a path.
    pub fn shares_path(&self, index: usize) -> bool {
        self.path_of[index] != NO_PATH && self.path_of[index] & SHARED_PATH != 0
    }

    /// A path label's points and what's measured of them.
    pub fn path_measures(&self, index: usize) -> PathMeasures<'_> {
        let p = &self.paths[(self.path_of[index] & !SHARED_PATH) as usize];
        let (start, n, c) = (p.start as usize, p.n as usize, p.chunk as usize);
        PathMeasures {
            bounds: p.bounds,
            most: p.most,
            points: &self.points[start..start + n],
            importance: &self.importance[start..start + n],
            along: &self.along[start..start + n],
            chunks: &self.chunks[c..c + (n - 1).div_ceil(PATH_CHUNK)],
        }
    }

    pub fn glyphs(&self, l: &Label) -> &[annaiki_format::tile::Glyph] {
        let at = l.glyphs_offset as usize;
        bytemuck::cast_slice(&self.data[at..at + l.glyph_count as usize * 4])
    }
}

enum Outcome {
    Loaded(u64, u64, Vec<Batch>, Box<Labels>),
    Absent,
    /// The arena had no room for so many bytes; the tile will be asked for
    /// again.
    NoRoom(u64),
}

struct Loaded {
    id: TileId,
    outcome: Outcome,
}

struct Shared {
    wanted: Mutex<(VecDeque<TileId>, bool)>,
    signal: Condvar,
}

pub struct TileStore {
    /// The zooms the archive has tiles at, ascending.
    pub zooms: Vec<u8>,
    pub resident: HashMap<TileId, Resident>,
    in_flight: HashSet<TileId>,
    /// Tiles the archive doesn't have.
    absent: HashSet<TileId>,
    shared: Arc<Shared>,
    done: Receiver<Loaded>,
    alloc: Arc<Mutex<Allocator>>,
    /// Freed ranges waiting for the frames that might read them to finish.
    retired: VecDeque<(u64, u64, u64)>,
    pub budget: u64,
    pub arena_address: u64,
    pub loaded_bytes: u64,
    /// Tiles the arena had no room for, since the last was made, and ever.
    no_room: (u64, u64),
    archive_bytes: Arc<annaiki_pager::FileMap>,
    threads: Vec<std::thread::JoinHandle<()>>,
    /// Readable when loaders have finished a tile, for waking an idle loop
    /// that polls it.
    pub event_fd: i32,
    notify: Arc<Notify>,
}

/// How loaders say a tile's done: a byte down a pipe (polled on Linux), and
/// a call that wakes an event loop that can't poll it (macOS).
struct Notify {
    write_fd: i32,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Notify {
    fn send(&self) {
        let one = 1u8;
        // A full pipe already says as much.
        unsafe { libc::write(self.write_fd, &one as *const u8 as *const _, 1) };
        if let Some(w) = &self.wake {
            w();
        }
    }
}

/// A non-blocking, close-on-exec pipe: (read end, write end).
fn pipe() -> (i32, i32) {
    let mut fds = [0i32; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0, "pipe");
    for fd in fds {
        unsafe {
            libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK);
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
    (fds[0], fds[1])
}

impl TileStore {
    /// Open an archive, with `loaders` threads reading tiles into `arena`;
    /// `wake`, if given, is called as each tile is done.
    pub fn open(path: &std::path::Path, arena: Arc<MappedBuffer>, budget: u64, loaders: usize, wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        let or_say = |e: std::io::Error| -> ! { panic!("{}: {e}", path.display()) };
        let file = std::fs::File::open(path).unwrap_or_else(|e| or_say(e));
        let map = Arc::new(annaiki_pager::FileMap::open(&file).unwrap_or_else(|e| or_say(e)));
        let meta = Archive::new(&map).unwrap_or_else(|e| or_say(e)).meta;
        let alloc = Arc::new(Mutex::new(Allocator::new(arena.size)));
        let shared = Arc::new(Shared { wanted: Mutex::new((VecDeque::new(), false)), signal: Condvar::new() });
        let (tx, rx) = channel();
        let (event_fd, write_fd) = pipe();
        let notify = Arc::new(Notify { write_fd, wake });
        let threads = (0..loaders)
            .map(|i| {
                let (map, arena, alloc, shared, tx, notify) = (map.clone(), arena.clone(), alloc.clone(), shared.clone(), tx.clone(), notify.clone());
                std::thread::Builder::new()
                    .name(format!("tile-loader-{i}"))
                    .spawn(move || loader(map, arena, alloc, shared, tx, notify))
                    .unwrap()
            })
            .collect();
        TileStore {
            zooms: meta.data_zooms(),
            resident: HashMap::new(),
            in_flight: HashSet::new(),
            absent: HashSet::new(),
            shared,
            done: rx,
            alloc,
            retired: VecDeque::new(),
            budget,
            arena_address: arena.address,
            loaded_bytes: 0,
            no_room: (0, 0),
            archive_bytes: map,
            threads,
            event_fd,
            notify,
        }
    }

    pub fn archive(&self) -> Archive<'_> {
        Archive::new(&self.archive_bytes).unwrap()
    }

    /// Keeps the archive's sections `names` in memory (see
    /// [`annaiki_pager::FileMap::keep`]).
    pub fn keep_sections(&self, names: &[&str]) {
        let base = self.archive_bytes.as_ptr() as usize;
        let archive = self.archive();
        for name in names {
            let s = archive.section(name);
            if !s.is_empty() {
                let at = s.as_ptr() as usize - base;
                self.archive_bytes.keep(at..at + s.len());
            }
        }
    }

    /// Whether the archive is paged (rather than mapped).
    pub fn is_paged(&self) -> bool {
        self.archive_bytes.is_paged()
    }

    /// Take finished loads. Returns whether another frame is wanted for
    /// them: something new is resident, or [`TileStore::request`] can make
    /// room for what there was none for.
    pub fn receive(&mut self, frame: u64) -> bool {
        let mut any = false;
        let mut buf = [0u8; 64];
        while unsafe { libc::read(self.event_fd, buf.as_mut_ptr() as *mut _, buf.len()) } > 0 {}
        while let Ok(l) = self.done.try_recv() {
            self.in_flight.remove(&l.id);
            match l.outcome {
                Outcome::Loaded(offset, size, batches, labels) => {
                    self.loaded_bytes += size;
                    self.resident.insert(l.id, Resident { offset, size, batches, labels: *labels, last_used: frame });
                    any = true;
                }
                Outcome::Absent => {
                    self.absent.insert(l.id);
                }
                Outcome::NoRoom(size) => {
                    self.no_room.0 += 1;
                    self.no_room.1 += 1;
                    let n = self.no_room.1;
                    if n.is_power_of_two() {
                        eprintln!("tiles: no room for {:?} ({} KB, {n} times so far), with {} MB resident", l.id, size >> 10, self.loaded_bytes >> 20);
                    }
                    // (the last frame drew what it used)
                    any |= !self.retired.is_empty() || self.resident.values().any(|r| r.last_used + 1 < frame);
                }
            }
        }
        any
    }

    /// Publish the tiles wanted this frame, most important first, and keep
    /// the arena under budget by evicting the least recently used.
    pub fn request(&mut self, wanted: &[TileId], frame: u64, frames_in_flight: u64) {
        // Release ranges no frame in flight can still read.
        while let Some(&(f, offset, size)) = self.retired.front() {
            if f + frames_in_flight > frame {
                break;
            }
            self.alloc.lock().unwrap().free(offset, size);
            self.retired.pop_front();
        }
        for id in wanted {
            if let Some(r) = self.resident.get_mut(id) {
                r.last_used = frame;
            }
        }
        // The arena may be too broken up for a tile well within the budget:
        // then a quarter of what's resident goes.
        let short = std::mem::take(&mut self.no_room.0) > 0;
        let keep = if short { self.loaded_bytes.min(self.budget) * 3 / 4 } else { self.budget * 7 / 8 };
        if self.loaded_bytes > self.budget || short {
            let mut lru: Vec<(u64, TileId)> =
                self.resident.iter().filter(|(_, r)| r.last_used < frame).map(|(id, r)| (r.last_used, *id)).collect();
            lru.sort_unstable();
            for (_, id) in lru {
                if self.loaded_bytes <= keep {
                    break;
                }
                let r = self.resident.remove(&id).unwrap();
                self.loaded_bytes -= r.size;
                self.retired.push_back((frame, r.offset, r.size));
            }
        }
        let mut q = self.shared.wanted.lock().unwrap();
        // Requests no loader took yet are dropped; what's left in flight is
        // being decoded and will report back.
        for id in q.0.drain(..) {
            self.in_flight.remove(&id);
        }
        for &id in wanted {
            if !self.resident.contains_key(&id) && !self.absent.contains(&id) && self.in_flight.insert(id) {
                q.0.push_back(id);
            }
        }
        drop(q);
        self.shared.signal.notify_all();
    }

    pub fn is_absent(&self, id: TileId) -> bool {
        self.absent.contains(&id)
    }
}

impl Drop for TileStore {
    fn drop(&mut self) {
        self.shared.wanted.lock().unwrap().1 = true;
        self.shared.signal.notify_all();
        for t in self.threads.drain(..) {
            t.join().ok();
        }
        unsafe {
            libc::close(self.event_fd);
            libc::close(self.notify.write_fd);
        }
    }
}

fn loader(
    map: Arc<annaiki_pager::FileMap>,
    arena: Arc<MappedBuffer>,
    alloc: Arc<Mutex<Allocator>>,
    shared: Arc<Shared>,
    tx: Sender<Loaded>,
    notify: Arc<Notify>,
) {
    let archive = Archive::new(&map).expect("parse archive");
    let transformed = archive.meta.codec == 1;
    let mut scratch: Vec<u8> = Vec::new();
    let mut codec_scratch: Vec<u8> = Vec::new();
    let mut dctx = zstd::bulk::Decompressor::new().unwrap();
    loop {
        let id = {
            let mut q = shared.wanted.lock().unwrap();
            loop {
                if q.1 {
                    return;
                }
                if let Some(id) = q.0.pop_front() {
                    break id;
                }
                q = shared.signal.wait(q).unwrap();
            }
        };
        let outcome = (|| {
            let Some((compressed, raw_len)) = archive.get(id) else { return Outcome::Absent };
            scratch.clear();
            scratch.reserve(raw_len);
            if dctx.decompress_to_buffer(compressed, &mut scratch).is_err() {
                eprintln!("tile {id:?} is corrupt");
                return Outcome::Absent;
            }
            if transformed {
                codec::decode(&mut scratch, &mut codec_scratch);
            }
            let view = TileView::new(&scratch);
            let Some(view) = view else {
                eprintln!("tile {id:?} is corrupt");
                return Outcome::Absent;
            };
            let batches = view.batches.to_vec();
            let base = view.gpu_size;
            let labels = Labels::new(view.labels.to_vec(), scratch[base..].to_vec(), base, id.z);
            // Only geometry goes to the GPU.
            let size = view.gpu_size as u64;
            let Some(offset) = alloc.lock().unwrap().alloc(size) else { return Outcome::NoRoom(size) };
            // SAFETY: the range was just allocated to this tile alone.
            unsafe { std::ptr::copy_nonoverlapping(scratch.as_ptr(), arena.ptr.add(offset as usize), size as usize) };
            Outcome::Loaded(offset, size, batches, Box::new(labels))
        })();
        if tx.send(Loaded { id, outcome }).is_err() {
            return;
        }
        notify.send();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Douglas–Peucker as tilegen does it: keeping the farthest point while
    /// it's farther than the tolerance from the chord.
    fn simplified(path: &[[i16; 2]], tolerance: f32) -> Vec<usize> {
        let mut keep = vec![false; path.len()];
        keep[0] = true;
        keep[path.len() - 1] = true;
        let mut stack = vec![(0, path.len() - 1)];
        while let Some((a, b)) = stack.pop() {
            let (pa, pb) = (path[a].map(|v| v as f64), path[b].map(|v| v as f64));
            let c = [pb[0] - pa[0], pb[1] - pa[1]];
            let len = c[0].hypot(c[1]);
            let mut worst = None;
            let mut most = tolerance as f64;
            for (i, p) in path.iter().enumerate().take(b).skip(a + 1) {
                let q = [p[0] as f64 - pa[0], p[1] as f64 - pa[1]];
                let d = (q[0] * c[1] - q[1] * c[0]).abs() / len;
                if d > most {
                    (worst, most) = (Some(i), d);
                }
            }
            if let Some(i) = worst {
                keep[i] = true;
                stack.push((a, i));
                stack.push((i, b));
            }
        }
        (0..path.len()).filter(|&i| keep[i]).collect()
    }

    /// A wandering path, from a simple generator.
    fn path(seed: u32, n: usize) -> Vec<[i16; 2]> {
        let mut x = seed;
        let mut rand = move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x % 1000) as f64 / 1000.0
        };
        let (mut p, mut heading) = ([4000.0f64, 4000.0f64], 0.0f64);
        let mut out = Vec::new();
        for _ in 0..n {
            heading += (rand() - 0.5) * 1.5;
            let step = 1.0 + rand() * 20.0;
            p = [p[0] + step * heading.cos(), p[1] + step * heading.sin()];
            let q = [p[0].round() as i16, p[1].round() as i16];
            if out.last() != Some(&q) {
                out.push(q);
            }
        }
        out
    }

    /// The points important past a tolerance are those simplifying the
    /// path to it keeps, whatever the tolerance.
    #[test]
    fn importance_orders_simplification() {
        let mut importance = Vec::new();
        for seed in 1..20 {
            let p = path(seed, 400);
            path_importance(&p, None, &mut importance);
            for tolerance in [0.5f32, 1.0, 2.5, 7.0, 30.0] {
                let kept: Vec<usize> = (0..p.len()).filter(|&i| importance[i] > tolerance).collect();
                assert_eq!(kept, simplified(&p, tolerance), "seed {seed}, tolerance {tolerance}");
            }
        }
    }

    /// With distances along, what's dropped puts no distance further out
    /// than the tolerance.
    #[test]
    fn importance_keeps_distances_along() {
        let mut importance = Vec::new();
        for seed in 1..10 {
            let p = path(seed, 300);
            let mut along = vec![0.0];
            for w in p.windows(2) {
                along.push(along[along.len() - 1] + (w[1][0] as f64 - w[0][0] as f64).hypot(w[1][1] as f64 - w[0][1] as f64));
            }
            path_importance(&p, Some(&along), &mut importance);
            let tolerance = 2.0;
            let kept: Vec<usize> = (0..p.len()).filter(|&i| importance[i] > tolerance).collect();
            for w in kept.windows(2) {
                let (a, b) = (w[0], w[1]);
                let (pa, pb) = (p[a].map(|v| v as f64), p[b].map(|v| v as f64));
                let c = [pb[0] - pa[0], pb[1] - pa[1]];
                let len = c[0].hypot(c[1]);
                for i in a + 1..b {
                    let q = [p[i][0] as f64 - pa[0], p[i][1] as f64 - pa[1]];
                    let on = (q[0] * c[0] + q[1] * c[1]) / len;
                    let expected = (along[i] - along[a]) / (along[b] - along[a]) * len;
                    assert!((on - expected).abs() <= tolerance as f64 + 1e-6, "seed {seed}: {on} vs {expected}");
                    assert!((q[0] * c[1] - q[1] * c[0]).abs() / len <= tolerance as f64 + 1e-6);
                }
            }
        }
    }
}
