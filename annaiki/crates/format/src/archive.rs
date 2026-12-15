//! A single-file tile archive for offline maps, and the on-disk cache format
//! for online ones. A sorted directory of tile keys locates each tile's
//! compressed payload; the file is mapped, so a lookup is a binary search over
//! mapped pages and a read is a decompress from them.

use crate::podfile::{PodReader, PodStream};
use crate::tile::TileId;
use bytemuck::{Pod, Zeroable};
use std::io;

pub const MAGIC: [u8; 8] = *b"AKARCH\0\x01";

/// Land is drawn, as polygons made from the coastline, so the ground
/// beyond it is sea. Without it, everything not drawn is land.
pub const FLAG_LAND: u8 = 1;
/// Settlements' label priorities measure their population
/// ([`crate::class::place_priority`]).
pub const FLAG_POPULATION: u8 = 2;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Meta {
    pub min_zoom: u8,
    pub max_zoom: u8,
    /// Payload storage transform: 0 none, 1 [`crate::codec`].
    pub codec: u8,
    /// [`FLAG_LAND`], [`FLAG_POPULATION`].
    pub flags: u8,
    /// The zooms tiles exist at, one bit each; 0 means every zoom from
    /// `min_zoom` to `max_zoom`.
    pub zooms: u32,
    /// Bounds in 1e-7 degrees: min lon, min lat, max lon, max lat.
    pub bounds: [i32; 4],
    pub tile_count: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct DirEntry {
    pub key: u64,
    /// Offset into the data section.
    pub offset: u64,
    pub len: u32,
    pub raw_len: u32,
}

impl Meta {
    /// The zooms tiles exist at, ascending.
    pub fn data_zooms(&self) -> Vec<u8> {
        if self.zooms == 0 {
            (self.min_zoom..=self.max_zoom).collect()
        } else {
            (0..32).filter(|z| self.zooms & (1 << z) != 0).collect()
        }
    }
}

/// The data zoom serving display zoom `z`: the deepest at or below it, or
/// the shallowest if `z` is above none.
pub fn data_zoom_for(zooms: &[u8], z: u8) -> u8 {
    zooms.iter().rev().copied().find(|&d| d <= z).unwrap_or(zooms[0])
}

/// Writes an archive straight to disk: tile payloads stream into the data
/// section as they're added, so only the directory is held in memory.
pub struct ArchiveWriter {
    meta: Meta,
    out: PodStream,
    entries: Vec<DirEntry>,
    /// Where the data section starts in the file.
    data_start: u64,
    extra: Vec<(String, Vec<u8>)>,
    /// Payloads stored so far by content, so identical tiles (open water,
    /// unbroken forest) share one copy: hash and length → data offsets.
    stored: std::collections::HashMap<(u64, u32), Vec<u64>>,
    scratch: Vec<u8>,
    pub unique: usize,
}

impl ArchiveWriter {
    pub fn create(path: &std::path::Path, meta: Meta) -> io::Result<Self> {
        let mut out = PodStream::create(path, MAGIC, 64)?;
        let data_start = out.begin("data")?;
        Ok(Self {
            meta,
            out,
            entries: Vec::new(),
            data_start,
            extra: Vec::new(),
            stored: Default::default(),
            scratch: Vec::new(),
            unique: 0,
        })
    }

    /// Add a tile's compressed payload. Tiles may come in any order; a
    /// payload identical to one already stored is referenced, not copied.
    pub fn add(&mut self, id: TileId, compressed: &[u8], raw_len: usize) -> io::Result<()> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        compressed.hash(&mut h);
        let key = (h.finish(), compressed.len() as u32);
        let mut existing = None;
        if let Some(candidates) = self.stored.get(&key) {
            for &o in candidates {
                self.scratch.resize(compressed.len(), 0);
                self.out.read_at(self.data_start + o, &mut self.scratch)?;
                if self.scratch == compressed {
                    existing = Some(o);
                    break;
                }
            }
        }
        let offset = match existing {
            Some(o) => o,
            None => {
                let o = self.out.position() - self.data_start;
                self.out.write(compressed)?;
                self.stored.entry(key).or_default().push(o);
                self.unique += 1;
                o
            }
        };
        self.entries.push(DirEntry { key: id.key(), offset, len: compressed.len() as u32, raw_len: raw_len as u32 });
        Ok(())
    }

    /// Bytes of tile data stored, after sharing identical payloads.
    pub fn data_len(&self) -> usize {
        (self.out.position() - self.data_start) as usize
    }

    /// Add a named section alongside the tiles, such as the glyph atlas.
    pub fn add_section(&mut self, name: &str, bytes: Vec<u8>) {
        self.extra.push((name.to_owned(), bytes));
    }

    pub fn finish(mut self) -> io::Result<()> {
        self.out.end()?;
        self.entries.sort_unstable_by_key(|e| e.key);
        self.meta.tile_count = self.entries.len() as u64;
        self.out.add("meta", &[self.meta])?;
        self.out.add("dir", &self.entries)?;
        for (name, bytes) in &self.extra {
            self.out.add(name, bytes)?;
        }
        self.out.finish()
    }
}

pub struct Archive<'a> {
    pub meta: Meta,
    dir: &'a [DirEntry],
    data: &'a [u8],
    reader: PodReader<'a>,
}

impl<'a> Archive<'a> {
    pub fn new(bytes: &'a [u8]) -> io::Result<Self> {
        let r = PodReader::new(bytes, MAGIC)?;
        let meta = *r.get::<Meta>("meta")?.first().ok_or(io::ErrorKind::InvalidData)?;
        Ok(Self { meta, dir: r.get("dir")?, data: r.bytes("data"), reader: r })
    }

    /// The compressed payload of a tile and its decompressed size.
    pub fn get(&self, id: TileId) -> Option<(&'a [u8], usize)> {
        let i = self.dir.binary_search_by_key(&id.key(), |e| e.key).ok()?;
        let e = &self.dir[i];
        Some((self.bytes_of(e)?, e.raw_len as usize))
    }

    /// The directory, sorted by tile key.
    pub fn entries(&self) -> &'a [DirEntry] {
        self.dir
    }

    /// The compressed payload a directory entry points at; empty if it
    /// points outside the data.
    pub fn payload(&self, e: &DirEntry) -> &'a [u8] {
        self.bytes_of(e).unwrap_or(&[])
    }

    fn bytes_of(&self, e: &DirEntry) -> Option<&'a [u8]> {
        let start = e.offset as usize;
        self.data.get(start..start.checked_add(e.len as usize)?)
    }

    /// Bytes of tile data in the file.
    pub fn data_len(&self) -> usize {
        self.data.len()
    }

    /// A named extra section; empty if absent.
    pub fn section(&self, name: &str) -> &'a [u8] {
        self.reader.bytes(name)
    }

    pub fn len(&self) -> usize {
        self.dir.len()
    }

    pub fn is_empty(&self) -> bool {
        self.dir.is_empty()
    }
}
