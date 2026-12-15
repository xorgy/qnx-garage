//! The search file (`.aks`, beside a routing file): a pod file of sections.
//!
//! Places are kept in shards, one per cell of the routing file's partition
//! at a chosen level. A shard is three zstd frames, each unpacked only when
//! a query needs it and kept in a small cache:
//! - streets: a road's name within one locality (as its own name, and as
//!   canonical words), the localities and postcodes its addresses give, a
//!   point and the road position to drive to, and how many addresses it
//!   has, between which numbers, and where they are in the next frame;
//! - addresses, street by street: each by number, with its point and road
//!   position, then the street's interpolation lines (`addr:interpolation`).
//!   A street's are read only when it's matched, with a number in range;
//! - places (POIs): name, words (with brand and other names), category,
//!   brand, address and opening hours as written, identifiers (a filling
//!   or charging station's: see [`Poi::ids`]), point, road position.
//!
//! A road position is an edge of the routing file, how far along it, and
//! which side of it the place is on, driving the edge forward.
//!
//! Beside the shards:
//! - `meta` ([`Meta`]) and `shards` ([`ShardEntry`]), `blob` (the frames,
//!   each shard's three in turn);
//! - the word dictionary: `terms` (blocks of [`BLOCK`] words, each with
//!   where its postings are and how many shards use it), `thead`/`theadoff` (each block's
//!   first word, to binary search, and where the block starts), `post`
//!   (for each word, the shards with a street or place using it, then the
//!   localities whose names do, ascending). Category pseudo-words (`#fuel`)
//!   list the shards with places of that kind;
//! - localities ([`Locality`], `locstr` their names), with `locsf`/`locsh`,
//!   the shards holding streets or places in each;
//! - postcodes ([`Postcode`], by code), with `pcsf`/`pcsh`, their shards.

use crate::codec::{Reader, Writer};
use annaiki_format::podfile::{PodReader, PodWriter};
use bytemuck::{Pod, Zeroable};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub const MAGIC: [u8; 8] = *b"AKSEARCH";
pub const VERSION: u32 = 2;
/// The oldest version still read: version 1's places have no identifiers.
pub const OLDEST: u32 = 1;
/// Words to a dictionary block.
pub const BLOCK: usize = 32;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Meta {
    pub version: u32,
    /// The partition level shards are cells of.
    pub level: u32,
    /// The routing file it was built against: its edge and vertex counts,
    /// and a hash of its vertices.
    pub edges: u32,
    pub vertices: u32,
    pub check: u64,
    pub _pad: u64,
}

/// A shard's frames.
pub const STREETS: usize = 0;
pub const ADDRESSES: usize = 1;
pub const POIS: usize = 2;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct ShardEntry {
    /// Where its frames start; they follow one another.
    pub offset: u64,
    /// Each frame's size, packed and unpacked.
    pub len: [u32; 3],
    pub raw: [u32; 3],
    /// Min lon, min lat, max lon, max lat of what's in it.
    pub bbox: [i32; 4],
    pub streets: u32,
    pub addresses: u32,
    pub pois: u32,
    pub cell: u32,
}

/// Locality kinds, broadest first.
pub const LOC_STATE: u8 = 0;
pub const LOC_COUNTY: u8 = 1;
/// A township or other minor civil division.
pub const LOC_TOWNSHIP: u8 = 2;
pub const LOC_CITY: u8 = 3;
pub const LOC_TOWN: u8 = 4;
pub const LOC_VILLAGE: u8 = 5;
pub const LOC_HAMLET: u8 = 6;
pub const LOC_SUBURB: u8 = 7;
pub const LOC_NEIGHBOURHOOD: u8 = 8;
/// A name only addresses give (`addr:city`), a postal town.
pub const LOC_POSTAL: u8 = 9;

pub fn locality_kind_name(k: u8) -> &'static str {
    ["state", "county", "township", "city", "town", "village", "hamlet", "suburb", "neighbourhood", "postal town"].get(k as usize).copied().unwrap_or("place")
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Locality {
    pub center: [i32; 2],
    pub population: u32,
    /// Offset of its name in `locstr` (NUL-terminated).
    pub name: u32,
    /// Roughly how far it reaches from its centre, metres.
    pub radius: u32,
    pub kind: u8,
    /// Index in [`crate::text::STATES`], or [`crate::text::NO_STATE`].
    pub state: u8,
    pub _pad: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Postcode {
    /// Uppercase, NUL-padded.
    pub code: [u8; 8],
    pub center: [i32; 2],
    pub count: u32,
    pub state: u8,
    pub _pad: [u8; 3],
}

impl Postcode {
    pub fn code(&self) -> &str {
        let n = self.code.iter().position(|&b| b == 0).unwrap_or(8);
        std::str::from_utf8(&self.code[..n]).unwrap_or("")
    }
}

/// Where to drive to for a place: along routing edge `edge` (as a share of
/// its length from its first vertex), on the side given (1 right, -1 left
/// of the edge driven forward, 0 not known).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Access {
    pub edge: u32,
    pub fraction: f32,
    pub side: i8,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Street {
    pub name: String,
    pub words: Vec<String>,
    pub localities: Vec<u32>,
    pub postcodes: Vec<String>,
    pub point: [i32; 2],
    pub access: Option<Access>,
    /// How many addresses and interpolation lines it has, and its lowest
    /// and highest numbers, theirs included.
    pub addresses: u32,
    pub lines: u32,
    pub low: u32,
    pub high: u32,
    /// Where its addresses are in the shard's address frame, unpacked.
    pub block: std::ops::Range<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Address {
    pub number: u32,
    /// The number as written, folded, where that's more than the number.
    pub text: String,
    pub unit: String,
    pub point: [i32; 2],
    pub access: Option<Access>,
}

impl Address {
    pub fn written(&self) -> String {
        if self.text.is_empty() { self.number.to_string() } else { self.text.clone() }
    }
}

/// An interpolation line: numbers from `from` to `to` by `step`, evenly
/// along `line`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub from: u32,
    pub to: u32,
    pub step: u32,
    pub line: Vec<[i32; 2]>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Poi {
    pub name: String,
    /// Its name's words, then those of its brand and other names.
    pub words: Vec<String>,
    /// How many of `words` are its name's (low half), and where its name
    /// is Japanese, how many after them its romaji's (high half).
    pub named: u32,
    pub category: u16,
    pub brand: String,
    pub address: String,
    pub hours: String,
    /// Who runs it and what they and others know it by, as OSM tags it,
    /// `key=value` a line: a filling or charging station's operator,
    /// network and brand (and their Wikidata items), its references
    /// (`ref`, `ref:EU:EVSE`, `ref:ocm`...), and a charger's sockets and
    /// what each gives.
    pub ids: String,
    pub point: [i32; 2],
    pub access: Option<Access>,
    /// Localities it's in.
    pub localities: Vec<u32>,
}

/// A shard as built: each street with its addresses and lines.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shard {
    pub streets: Vec<(Street, Vec<Address>, Vec<Line>)>,
    pub pois: Vec<Poi>,
}

fn put_access(w: &mut Writer, a: &Option<Access>) {
    match a {
        None => w.u(0),
        Some(a) => {
            w.u(a.edge as u64 + 1);
            w.u((a.fraction.clamp(0.0, 1.0) * 65535.0).round() as u64);
            w.u(match a.side {
                1 => 1,
                -1 => 2,
                _ => 0,
            });
        }
    }
}

fn get_access(r: &mut Reader) -> Option<Access> {
    let e = r.u();
    if e == 0 {
        return None;
    }
    let fraction = r.u() as f32 / 65535.0;
    let side = match r.u() {
        1 => 1,
        2 => -1,
        _ => 0,
    };
    Some(Access { edge: (e - 1) as u32, fraction, side })
}

/// Points as steps from the one before.
struct Cursor([i32; 2]);

impl Cursor {
    fn put(&mut self, w: &mut Writer, p: [i32; 2]) {
        w.i(p[0] as i64 - self.0[0] as i64);
        w.i(p[1] as i64 - self.0[1] as i64);
        self.0 = p;
    }

    fn get(&mut self, r: &mut Reader) -> [i32; 2] {
        self.0 = [(self.0[0] as i64 + r.i()) as i32, (self.0[1] as i64 + r.i()) as i32];
        self.0
    }
}

fn split_words(s: &str) -> Vec<String> {
    s.split(' ').filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// A shard's frames, compressed, and their unpacked sizes.
pub struct Packed {
    frames: [Vec<u8>; 3],
    raw: [u32; 3],
}

impl Shard {
    /// Its frames, compressed: the slow part of adding it, from any thread.
    pub fn pack(&self) -> Packed {
        let frames = self.encode();
        let raw = frames.each_ref().map(|f| f.len() as u32);
        Packed { frames: frames.map(|f| zstd::bulk::compress(&f, 19).expect("zstd")), raw }
    }

    /// Its three frames, unpacked.
    pub fn encode(&self) -> [Vec<u8>; 3] {
        // Addresses first, to know each street's block.
        let mut a = Writer::default();
        let mut blocks = Vec::with_capacity(self.streets.len());
        for (s, addresses, lines) in &self.streets {
            let start = a.buf.len();
            // Each street's points from its own, so a block reads alone.
            let mut c = Cursor(s.point);
            let mut prev = 0u32;
            for x in addresses {
                a.i(x.number as i64 - prev as i64);
                prev = x.number;
                a.str(&x.text);
                a.str(&x.unit);
                c.put(&mut a, x.point);
                put_access(&mut a, &x.access);
            }
            for l in lines {
                a.u(l.from as u64);
                a.u(l.to as u64);
                a.u(l.step as u64);
                a.u(l.line.len() as u64);
                for &p in &l.line {
                    c.put(&mut a, p);
                }
            }
            blocks.push(a.buf.len() - start);
        }
        let mut w = Writer::default();
        let mut c = Cursor([0, 0]);
        w.u(self.streets.len() as u64);
        for ((s, addresses, lines), len) in self.streets.iter().zip(blocks) {
            w.str(&s.name);
            w.str(&s.words.join(" "));
            w.ascending(&s.localities);
            w.u(s.postcodes.len() as u64);
            for p in &s.postcodes {
                w.str(p);
            }
            c.put(&mut w, s.point);
            put_access(&mut w, &s.access);
            let numbers = addresses.iter().map(|x| x.number).chain(lines.iter().flat_map(|l| [l.from, l.to]));
            let (low, high) = numbers.fold((u32::MAX, 0), |(lo, hi), n| (lo.min(n), hi.max(n)));
            w.u(addresses.len() as u64);
            w.u(lines.len() as u64);
            w.u(if low == u32::MAX { 0 } else { low as u64 });
            w.u(high as u64);
            w.u(len as u64);
        }
        let mut p = Writer::default();
        let mut c = Cursor([0, 0]);
        p.u(self.pois.len() as u64);
        for x in &self.pois {
            p.str(&x.name);
            p.str(&x.words.join(" "));
            p.u(x.named as u64);
            p.u(x.category as u64);
            p.str(&x.brand);
            p.str(&x.address);
            p.str(&x.hours);
            p.str(&x.ids);
            c.put(&mut p, x.point);
            put_access(&mut p, &x.access);
            p.ascending(&x.localities);
        }
        [w.buf, a.buf, p.buf]
    }
}

/// A shard's streets, from its first frame.
pub fn decode_streets(bytes: &[u8]) -> Vec<Street> {
    let mut r = Reader::new(bytes);
    let mut c = Cursor([0, 0]);
    let n = r.u() as usize;
    let mut out = Vec::with_capacity(n);
    let mut at = 0usize;
    for _ in 0..n {
        let name = r.str().to_owned();
        let words = split_words(r.str());
        let localities = r.ascending();
        let np = r.u() as usize;
        let postcodes = (0..np).map(|_| r.str().to_owned()).collect();
        let point = c.get(&mut r);
        let access = get_access(&mut r);
        let (addresses, lines, low, high) = (r.u32(), r.u32(), r.u32(), r.u32());
        let len = r.u() as usize;
        out.push(Street { name, words, localities, postcodes, point, access, addresses, lines, low, high, block: at..at + len });
        at += len;
    }
    out
}

/// A street's addresses and lines, from its shard's second frame.
pub fn decode_addresses(bytes: &[u8], s: &Street) -> (Vec<Address>, Vec<Line>) {
    let mut r = Reader::new(&bytes[s.block.start.min(bytes.len())..s.block.end.min(bytes.len())]);
    let mut c = Cursor(s.point);
    let mut prev = 0i64;
    let addresses = (0..s.addresses)
        .map(|_| {
            prev += r.i();
            let text = r.str().to_owned();
            let unit = r.str().to_owned();
            let point = c.get(&mut r);
            let access = get_access(&mut r);
            Address { number: prev as u32, text, unit, point, access }
        })
        .collect();
    let lines = (0..s.lines)
        .map(|_| {
            let (from, to, step) = (r.u32(), r.u32(), r.u32());
            let n = r.u() as usize;
            let line = (0..n).map(|_| c.get(&mut r)).collect();
            Line { from, to, step, line }
        })
        .collect();
    (addresses, lines)
}

/// A shard's places, from its last frame, in a file of `version`.
pub fn decode_pois(bytes: &[u8], version: u32) -> Vec<Poi> {
    let mut r = Reader::new(bytes);
    let mut c = Cursor([0, 0]);
    let n = r.u() as usize;
    (0..n)
        .map(|_| {
            let name = r.str().to_owned();
            let words = split_words(r.str());
            let named = r.u32();
            let category = r.u() as u16;
            let brand = r.str().to_owned();
            let address = r.str().to_owned();
            let hours = r.str().to_owned();
            let ids = if version >= 2 { r.str().to_owned() } else { String::new() };
            let point = c.get(&mut r);
            let access = get_access(&mut r);
            let localities = r.ascending();
            Poi { name, words, named, category, brand, address, hours, ids, point, access, localities }
        })
        .collect()
}

/// A word's postings: the shards its streets and places are in, and the
/// localities named with it.
#[derive(Clone, Debug, Default)]
pub struct Postings {
    pub shards: Vec<u32>,
    pub localities: Vec<u32>,
}

/// Builds a search file.
#[derive(Default)]
pub struct FileWriter {
    pub meta: Meta,
    shards: Vec<ShardEntry>,
    blob: Vec<u8>,
    pub words: HashMap<String, Postings>,
    pub localities: Vec<(Locality, String, Vec<u32>)>,
    pub postcodes: Vec<(Postcode, Vec<u32>)>,
}

impl FileWriter {
    /// Add a shard, for cell `cell`; its words go in the dictionary.
    pub fn add_shard(&mut self, cell: u32, shard: &Shard) {
        self.add_packed(cell, shard, shard.pack());
    }

    /// As [`add_shard`](Self::add_shard), its frames packed already.
    pub fn add_packed(&mut self, cell: u32, shard: &Shard, packed: Packed) {
        let id = self.shards.len() as u32;
        let offset = self.blob.len() as u64;
        let (len, raw) = (packed.frames.each_ref().map(|f| f.len() as u32), packed.raw);
        for f in &packed.frames {
            self.blob.extend_from_slice(f);
        }
        let mut bbox = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
        let mut grow = |p: [i32; 2]| {
            bbox = [bbox[0].min(p[0]), bbox[1].min(p[1]), bbox[2].max(p[0]), bbox[3].max(p[1])];
        };
        for (s, a, _) in &shard.streets {
            grow(s.point);
            a.iter().for_each(|a| grow(a.point));
        }
        shard.pois.iter().for_each(|p| grow(p.point));
        self.shards.push(ShardEntry {
            offset,
            len,
            raw,
            bbox,
            streets: shard.streets.len() as u32,
            addresses: shard.streets.iter().map(|s| s.1.len() as u32).sum(),
            pois: shard.pois.len() as u32,
            cell,
        });
        let mut seen: Vec<&str> = Vec::new();
        for (s, _, _) in &shard.streets {
            seen.extend(s.words.iter().map(String::as_str));
        }
        let cats: Vec<String> = shard.pois.iter().filter(|p| p.category != 0).map(|p| crate::category::term(p.category)).collect();
        for p in &shard.pois {
            seen.extend(p.words.iter().map(String::as_str));
        }
        seen.extend(cats.iter().map(String::as_str));
        seen.sort_unstable();
        seen.dedup();
        for w in seen {
            self.words.entry(w.to_owned()).or_default().shards.push(id);
        }
    }

    pub fn shard_count(&self) -> usize {
        self.shards.len()
    }

    pub fn write(mut self, out: &mut impl std::io::Write) -> std::io::Result<()> {
        // Localities' names into the dictionary.
        for (i, (_, name, _)) in self.localities.iter().enumerate() {
            let mut words = crate::text::normalize(name);
            words.sort_unstable();
            words.dedup();
            for w in words {
                self.words.entry(w).or_default().localities.push(i as u32);
            }
        }
        let mut words: Vec<(String, Postings)> = std::mem::take(&mut self.words).into_iter().collect();
        words.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let mut terms = Writer::default();
        let mut post = Writer::default();
        let mut heads: Vec<u8> = Vec::new();
        let mut head_off: Vec<u32> = Vec::new();
        let mut block_off: Vec<u64> = Vec::new();
        for (i, (word, p)) in words.iter_mut().enumerate() {
            if i % BLOCK == 0 {
                head_off.push(heads.len() as u32);
                heads.extend_from_slice(word.as_bytes());
                heads.push(0);
                block_off.push(terms.buf.len() as u64);
            }
            p.shards.sort_unstable();
            p.shards.dedup();
            p.localities.sort_unstable();
            p.localities.dedup();
            terms.str(word);
            terms.u(post.buf.len() as u64);
            terms.u(p.shards.len() as u64);
            post.ascending(&p.shards);
            post.ascending(&p.localities);
        }
        head_off.push(heads.len() as u32);
        block_off.push(terms.buf.len() as u64);

        let mut w = PodWriter::new(MAGIC);
        self.meta.version = VERSION;
        w.add("meta", &[self.meta]);
        w.add("shards", &self.shards);
        w.add_bytes("blob", std::mem::take(&mut self.blob));
        w.add_bytes("terms", terms.buf);
        w.add("tblock", &block_off);
        w.add_bytes("thead", heads);
        w.add("theadoff", &head_off);
        w.add_bytes("post", post.buf);
        let mut locstr = Vec::new();
        let mut locs = Vec::new();
        let (mut lf, mut ls) = (vec![0u32], Vec::new());
        for (mut l, name, shards) in std::mem::take(&mut self.localities) {
            l.name = locstr.len() as u32;
            locstr.extend_from_slice(name.as_bytes());
            locstr.push(0);
            locs.push(l);
            ls.extend_from_slice(&shards);
            lf.push(ls.len() as u32);
        }
        w.add("locs", &locs);
        w.add_bytes("locstr", locstr);
        w.add("locsf", &lf);
        w.add("locsh", &ls);
        let mut pcs = std::mem::take(&mut self.postcodes);
        pcs.sort_by_key(|p| p.0.code);
        let (mut pf, mut ps) = (vec![0u32], Vec::new());
        for (_, shards) in &pcs {
            ps.extend_from_slice(shards);
            pf.push(ps.len() as u32);
        }
        w.add("pcodes", &pcs.iter().map(|p| p.0).collect::<Vec<_>>());
        w.add("pcsf", &pf);
        w.add("pcsh", &ps);
        w.write(out)
    }
}

/// A word and where its postings are.
#[derive(Clone, Debug)]
pub struct Term {
    pub word: String,
    pub post: u64,
    /// How many shards use it.
    pub shards: u32,
}

/// A mapped search file.
pub struct SearchFile<'a> {
    pub meta: Meta,
    pub shards: &'a [ShardEntry],
    blob: &'a [u8],
    terms: &'a [u8],
    tblock: &'a [u64],
    thead: &'a [u8],
    theadoff: &'a [u32],
    post: &'a [u8],
    pub localities: &'a [Locality],
    locstr: &'a [u8],
    locsf: &'a [u32],
    locsh: &'a [u32],
    pub postcodes: &'a [Postcode],
    pcsf: &'a [u32],
    pcsh: &'a [u32],
    cache: Mutex<Cache>,
}

/// A shard's frame, unpacked.
#[derive(Clone)]
enum Frame {
    Streets(Arc<Vec<Street>>),
    Addresses(Arc<Vec<u8>>),
    Pois(Arc<Vec<Poi>>),
}

/// Frames unpacked lately.
#[derive(Default)]
struct Cache {
    frames: HashMap<(u32, usize), (Frame, u64)>,
    clock: u64,
    /// How many frames were unpacked, ever, and their bytes.
    misses: u64,
    bytes: u64,
}

/// Unpacked frames kept.
const CACHE: usize = 96;

impl<'a> SearchFile<'a> {
    pub fn new(bytes: &'a [u8]) -> std::io::Result<Self> {
        let r = PodReader::new(bytes, MAGIC)?;
        let meta = r.get::<Meta>("meta")?.first().copied().unwrap_or_default();
        if !(OLDEST..=VERSION).contains(&meta.version) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "search file version"));
        }
        Ok(SearchFile {
            meta,
            shards: r.get("shards")?,
            blob: r.bytes("blob"),
            terms: r.bytes("terms"),
            tblock: r.get("tblock")?,
            thead: r.bytes("thead"),
            theadoff: r.get("theadoff")?,
            post: r.bytes("post"),
            localities: r.get("locs")?,
            locstr: r.bytes("locstr"),
            locsf: r.get("locsf")?,
            locsh: r.get("locsh")?,
            postcodes: r.get("pcodes")?,
            pcsf: r.get("pcsf")?,
            pcsh: r.get("pcsh")?,
            cache: Mutex::default(),
        })
    }

    /// Whether it was built against this routing file.
    pub fn matches(&self, g: &annaiki_route::file::Routing) -> bool {
        self.meta.edges as usize == g.edges.len() && self.meta.vertices as usize == g.vertices.len() && self.meta.check == routing_check(g)
    }

    /// A shard's frame, from the cache or unpacked.
    fn frame(&self, id: u32, k: usize) -> Frame {
        let mut c = self.cache.lock().unwrap();
        c.clock += 1;
        let now = c.clock;
        if let Some(e) = c.frames.get_mut(&(id, k)) {
            e.1 = now;
            return e.0.clone();
        }
        let e = &self.shards[id as usize];
        let start = e.offset as usize + e.len[..k].iter().map(|&l| l as usize).sum::<usize>();
        let raw = zstd::bulk::decompress(&self.blob[start..start + e.len[k] as usize], e.raw[k] as usize).expect("unpack shard");
        let frame = match k {
            STREETS => Frame::Streets(Arc::new(decode_streets(&raw))),
            ADDRESSES => Frame::Addresses(Arc::new(raw)),
            _ => Frame::Pois(Arc::new(decode_pois(&raw, self.meta.version))),
        };
        if c.frames.len() >= CACHE
            && let Some(&old) = c.frames.iter().min_by_key(|(_, v)| v.1).map(|(k, _)| k)
        {
            c.frames.remove(&old);
        }
        c.misses += 1;
        c.bytes += e.raw[k] as u64;
        c.frames.insert((id, k), (frame.clone(), now));
        frame
    }

    pub fn streets(&self, id: u32) -> Arc<Vec<Street>> {
        match self.frame(id, STREETS) {
            Frame::Streets(s) => s,
            _ => unreachable!(),
        }
    }

    /// The shard's address frame, unpacked: see [`decode_addresses`].
    pub fn addresses(&self, id: u32) -> Arc<Vec<u8>> {
        match self.frame(id, ADDRESSES) {
            Frame::Addresses(a) => a,
            _ => unreachable!(),
        }
    }

    pub fn pois(&self, id: u32) -> Arc<Vec<Poi>> {
        match self.frame(id, POIS) {
            Frame::Pois(p) => p,
            _ => unreachable!(),
        }
    }

    /// How many frames have been unpacked, and how many bytes they came to.
    pub fn unpacked(&self) -> (u64, u64) {
        let c = self.cache.lock().unwrap();
        (c.misses, c.bytes)
    }

    fn head(&self, b: usize) -> &'a [u8] {
        let s = &self.thead[self.theadoff[b] as usize..self.theadoff[b + 1] as usize];
        &s[..s.len().saturating_sub(1)]
    }

    fn blocks(&self) -> usize {
        self.theadoff.len().saturating_sub(1)
    }

    /// The words of block `b`.
    fn block(&self, b: usize) -> Vec<Term> {
        let mut r = Reader::new(&self.terms[self.tblock[b] as usize..self.tblock[b + 1] as usize]);
        let mut out = Vec::with_capacity(BLOCK);
        while !r.done() {
            let word = r.str().to_owned();
            let post = r.u();
            let shards = r.u32();
            out.push(Term { word, post, shards });
        }
        out
    }

    /// The block a word would be in.
    fn block_of(&self, word: &str) -> usize {
        let (mut lo, mut hi) = (0, self.blocks());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.head(mid) <= word.as_bytes() {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo.saturating_sub(1)
    }

    pub fn term(&self, word: &str) -> Option<Term> {
        if self.blocks() == 0 {
            return None;
        }
        self.block(self.block_of(word)).into_iter().find(|t| t.word == word)
    }

    /// Words starting with `prefix`, at most `limit` of them, those used in
    /// most shards first.
    pub fn prefixed(&self, prefix: &str, limit: usize) -> Vec<Term> {
        self.prefixed_within(prefix, limit, 64)
    }

    /// [`SearchFile::prefixed`], reading at most `blocks` blocks: a short,
    /// common prefix has more words than are worth reading.
    pub fn prefixed_within(&self, prefix: &str, limit: usize, blocks: usize) -> Vec<Term> {
        if self.blocks() == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut b = self.block_of(prefix);
        // Scanning stops at the first word past the prefix, or after a
        // bounded number of blocks.
        let mut scanned = 0;
        'outer: while b < self.blocks() && scanned < blocks {
            for t in self.block(b) {
                if t.word.as_str() < prefix {
                    continue;
                }
                if !t.word.starts_with(prefix) {
                    break 'outer;
                }
                out.push(t);
            }
            b += 1;
            scanned += 1;
        }
        out.sort_by_key(|t| std::cmp::Reverse(t.shards));
        out.truncate(limit);
        out
    }

    pub fn postings(&self, t: &Term) -> Postings {
        let mut r = Reader::new(&self.post[t.post as usize..]);
        let shards = r.ascending();
        let localities = r.ascending();
        Postings { shards, localities }
    }

    pub fn locality_name(&self, i: u32) -> &'a str {
        let l = &self.localities[i as usize];
        let rest = &self.locstr[l.name as usize..];
        let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
        std::str::from_utf8(&rest[..end]).unwrap_or("")
    }

    /// The country of the nearest locality within 60 km whose state is
    /// known: "US", "CA", "MX", "JP".
    pub fn country_near(&self, p: [i32; 2]) -> Option<&'static str> {
        let near = |l: &Locality| annaiki_route::plan::meters(p, l.center);
        self.localities
            .iter()
            .filter(|l| l.state != crate::text::NO_STATE && (l.center[1] - p[1]).abs() < 6_000_000)
            .map(|l| (near(l), l.state))
            .filter(|(d, _)| *d < 60_000.0)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .and_then(|(_, s)| crate::text::STATES.get(s as usize).map(|s| s.2))
    }

    /// Names someone at `points` might say, nearest first, `limit` of
    /// them: places' and their brands', streets', and localities', a
    /// locality counted nearer the more people live there.
    pub fn names_near(&self, points: &[[i32; 2]], limit: usize) -> Vec<String> {
        let near = |p: [i32; 2]| points.iter().map(|&q| annaiki_route::plan::meters(p, q)).fold(f64::INFINITY, f64::min);
        let boxed = |b: [i32; 4]| near_box(points, b);
        let mut order: Vec<(f64, usize)> = self.shards.iter().enumerate().map(|(i, s)| (boxed(s.bbox), i)).collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut found: Vec<(f64, String)> = Vec::new();
        // The `limit`th nearest found, once there are that many.
        let mut reach = f64::INFINITY;
        for &(d, i) in order.iter().take(SHARDS_NAMED) {
            if d > reach {
                break;
            }
            for s in self.streets(i as u32).iter() {
                found.push((near(s.point), s.name.clone()));
            }
            for p in self.pois(i as u32).iter() {
                let d = near(p.point);
                found.push((d, p.name.clone()));
                if !p.brand.is_empty() {
                    found.push((d, p.brand.clone()));
                }
            }
            if found.len() >= limit {
                let mut d: Vec<f64> = found.iter().map(|f| f.0).collect();
                reach = *d.select_nth_unstable_by(limit - 1, f64::total_cmp).1;
            }
        }
        for (i, l) in self.localities.iter().enumerate() {
            // Within about 400 km, by latitude alone, before measuring.
            if points.iter().any(|q| (l.center[1] - q[1]).abs() < 36_000_000) {
                let d = near(l.center) / (1.0 + (l.population as f64 / 1000.0).sqrt());
                found.push((d, self.locality_name(i as u32).to_owned()));
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut seen = std::collections::HashSet::new();
        found.into_iter().map(|f| f.1).filter(|n| !n.is_empty() && seen.insert(n.to_lowercase())).take(limit).collect()
    }

    pub fn locality_shards(&self, i: u32) -> &'a [u32] {
        &self.locsh[self.locsf[i as usize] as usize..self.locsf[i as usize + 1] as usize]
    }

    pub fn postcode(&self, code: &str) -> Option<(usize, &'a [u32])> {
        let i = self.postcodes.binary_search_by(|p| p.code().cmp(code)).ok()?;
        Some((i, &self.pcsh[self.pcsf[i] as usize..self.pcsf[i + 1] as usize]))
    }
}

/// Shards read at most for [`SearchFile::names_near`].
const SHARDS_NAMED: usize = 48;

/// Metres from the nearest of `points` to a box (min lon, min lat, max
/// lon, max lat).
fn near_box(points: &[[i32; 2]], b: [i32; 4]) -> f64 {
    if b[0] > b[2] || b[1] > b[3] {
        return f64::INFINITY;
    }
    points.iter().map(|&p| annaiki_route::plan::meters(p, [p[0].clamp(b[0], b[2]), p[1].clamp(b[1], b[3])])).fold(f64::INFINITY, f64::min)
}

/// A routing file's fingerprint: a hash of a few of its vertices and
/// edges, from pages a search reads anyway or few others.
pub fn routing_check(g: &annaiki_route::file::Routing) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |x: u32| h = (h ^ x as u64).wrapping_mul(0x100_0000_01b3);
    let (nv, ne) = (g.vertices.len(), g.edges.len());
    for i in [0, nv / 2, nv.saturating_sub(1)] {
        if let Some(v) = g.vertices.get(i) {
            mix(v.coord[0] as u32);
            mix(v.coord[1] as u32);
        }
    }
    for i in [0, ne / 2, ne.saturating_sub(1)] {
        if let Some(e) = g.edges.get(i) {
            mix(e.from);
            mix(e.to);
            mix(e.length.to_bits());
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Shard {
        let access = Some(Access { edge: 7, fraction: 0.25, side: -1 });
        let main = Street {
            name: "Main St".into(),
            words: vec!["main".into(), "st".into()],
            localities: vec![3, 9],
            postcodes: vec!["48879".into()],
            point: [-845_000_000, 430_000_000],
            access,
            ..Default::default()
        };
        let oak = Street { name: "Oak Rd".into(), words: vec!["oak".into(), "rd".into()], point: [-845_100_000, 430_100_000], ..Default::default() };
        Shard {
            streets: vec![
                (
                    main,
                    vec![
                        Address { number: 12, text: String::new(), unit: String::new(), point: [-845_000_100, 430_000_100], access },
                        Address { number: 14, text: "14b".into(), unit: "2".into(), point: [-845_000_200, 430_000_200], access: None },
                    ],
                    vec![Line { from: 100, to: 198, step: 2, line: vec![[-845_001_000, 430_001_000], [-845_002_000, 430_002_000]] }],
                ),
                (oak, Vec::new(), Vec::new()),
            ],
            pois: vec![Poi {
                name: "Speedway".into(),
                words: vec!["speedway".into(), "gas".into()],
                named: 1,
                category: 1,
                brand: "Speedway".into(),
                address: "200 Main St".into(),
                hours: "24/7".into(),
                ids: "operator=Speedway LLC\nref=4721".into(),
                point: [-845_003_000, 430_003_000],
                access,
                localities: vec![3],
            }],
        }
    }

    /// Fractions come back to a 65535th: the sample's are quarters.
    fn quarter(a: Option<Access>) -> Option<Access> {
        a.map(|a| Access { fraction: (a.fraction * 4.0).round() / 4.0, ..a })
    }

    /// The shard as its frames read back.
    fn read_back(frames: &[Vec<u8>]) -> Shard {
        let streets = decode_streets(&frames[STREETS]);
        let mut out = Shard::default();
        for s in streets {
            let (mut a, l) = decode_addresses(&frames[ADDRESSES], &s);
            a.iter_mut().for_each(|a| a.access = quarter(a.access));
            let s = Street { access: quarter(s.access), addresses: 0, lines: 0, low: 0, high: 0, block: 0..0, ..s };
            out.streets.push((s, a, l));
        }
        out.pois = decode_pois(&frames[POIS], VERSION).into_iter().map(|p| Poi { access: quarter(p.access), ..p }).collect();
        out
    }

    #[test]
    fn shard_round_trip() {
        let s = sample();
        let frames = s.encode();
        assert_eq!(read_back(&frames), s);
        // A street knows its numbers' range, its lines' included.
        let st = &decode_streets(&frames[STREETS])[0];
        assert_eq!((st.addresses, st.lines, st.low, st.high), (2, 1, 12, 198));
    }

    #[test]
    fn dictionary() {
        let mut fw = FileWriter::default();
        let s = sample();
        fw.add_shard(5, &s);
        fw.add_shard(6, &Shard { pois: vec![Poi { name: "Main Bakery".into(), words: vec!["main".into(), "bakery".into()], named: 2, ..Default::default() }], ..Default::default() });
        // Enough words to fill several blocks.
        for i in 0..200 {
            fw.words.entry(format!("w{i:03}")).or_default().shards.push(1);
        }
        fw.localities.push((Locality { kind: LOC_CITY, ..Default::default() }, "Main Town".into(), vec![0]));
        let mut bytes = Vec::new();
        fw.write(&mut bytes).unwrap();
        // Aligned, as a mapping would be.
        let mut aligned = vec![0u128; bytes.len().div_ceil(16)];
        bytemuck::cast_slice_mut::<u128, u8>(&mut aligned)[..bytes.len()].copy_from_slice(&bytes);
        let f = SearchFile::new(&bytemuck::cast_slice::<u128, u8>(&aligned)[..bytes.len()]).unwrap();
        let t = f.term("main").unwrap();
        let p = f.postings(&t);
        assert_eq!(p.shards, vec![0, 1]);
        assert_eq!(p.localities, vec![0]);
        assert!(f.term("mai").is_none());
        let pre: Vec<String> = f.prefixed("w1", 100).into_iter().map(|t| t.word).collect();
        assert_eq!(pre.len(), 100);
        assert!(f.term("w199").is_some() && f.term("w000").is_some());
        assert_eq!(f.postings(&f.term("#fuel").unwrap()).shards, vec![0]);
        let streets = f.streets(0);
        let (a, _) = decode_addresses(&f.addresses(0), &streets[0]);
        assert_eq!(a.len(), 2);
        assert_eq!(f.pois(0)[0].name, "Speedway");
        assert_eq!(f.locality_name(0), "Main Town");
    }
}
