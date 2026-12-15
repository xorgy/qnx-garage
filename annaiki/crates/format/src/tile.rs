//! The tile payload: GPU-ready geometry, laid out so the decompressed bytes are
//! the buffer the GPU reads. A tile is decompressed straight into mapped device
//! memory and drawn from there; nothing in it is touched by the CPU again
//! except the small header and batch table.
//!
//! Payload layout, every section 16-byte aligned:
//!
//! ```text
//! TileHeader
//! [Batch; batch_count]
//! point streams and index arrays            ← GPU reads up to here
//! [Label; label_count]
//! glyph runs and label paths
//! ```
//!
//! Geometry is in tile units: `0..EXTENT` spans the tile, as `[i16; 2]`.
//! A *point stream* is a run of points where [`BREAK`] separates polylines.
//! Lines draw one instance per consecutive pair, skipping pairs with a break.
//! Fills draw triangles from a `u16` index array into their point stream; the
//! same stream drawn as a line gives the fill's antialiased outline, with
//! breaks where the outline was cut by the tile edge so seams aren't outlined.
//! A ring drawn whole is closed by repeating its first point, and has a guard
//! point either end: a copy of its last point before it and of its second
//! after, flagged by the breaks either side ([`BREAK_GUARD_BEFORE`],
//! [`BREAK_GUARD_AFTER`]). They aren't drawn, but give its first and closing
//! points their neighbours, so the closing joint is drawn like the rest.

use crate::class::LabelClass;
use bytemuck::{Pod, Zeroable};

/// Tile units across a tile.
pub const EXTENT: i32 = 8192;
/// Sentinel x coordinate marking a break in a point stream.
pub const BREAK: i16 = i16::MIN;
/// In a fill's outline stream, a break's y: the point before it is a guard
/// (see above), or the point after it is. Breaks without guards have y 0, or
/// [`BREAK`] in older archives.
pub const BREAK_GUARD_BEFORE: i16 = 1;
pub const BREAK_GUARD_AFTER: i16 = 2;
pub const MAGIC: u32 = u32::from_le_bytes(*b"AKT1");

/// Pixels across a tile at its own zoom; display zoom is in these units.
pub const TILE_PIXELS: f64 = 512.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct TileHeader {
    pub magic: u32,
    pub batch_count: u32,
    pub label_count: u32,
    /// Bytes of payload, including this header.
    pub size: u32,
    /// Bytes from the start the GPU reads: header, batch table, geometry.
    pub gpu_size: u32,
    /// Byte offset of the label table.
    pub labels_offset: u32,
    pub _pad: [u32; 2],
}

pub const KIND_FILL: u8 = 0;
pub const KIND_LINE: u8 = 1;

/// Structure a line is on, which orders it among its class.
pub const STRUCT_GROUND: u8 = 0;
pub const STRUCT_TUNNEL: u8 = 1;
pub const STRUCT_BRIDGE: u8 = 2;

/// Line levels: OSM `layer` −3 to 3 (bridges 1 and tunnels −1 unless tagged
/// otherwise), stored offset so the ground is 3.
pub const LEVELS: u8 = 7;
pub const LEVEL_GROUND: u8 = 3;

/// Line point streams start and end with a break marker, and have one
/// between polylines; a marker's y carries the flags of the polyline ends
/// either side of it, the one before in bits 0–3 and the one after in 4–7:
/// the road goes on drawn under it there (a bridge's abutment, a tunnel's
/// portal), so its casing ends square, not round.
pub const END_TRANSITION: i16 = 1;
/// The other side of the transition is a tunnel: the stroke ends square
/// too, its round cap would show on the tunnel's fainter one.
pub const END_TUNNEL: i16 = 2;
/// Cut off at the tile's edge, where the next tile's piece goes on: both
/// end there cut sharp, so the road's drawn across the seam exactly once.
pub const END_EDGE: i16 = 4;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Batch {
    pub kind: u8,
    pub class: u8,
    pub structure: u8,
    /// Lines: the level they're drawn at, from OSM's `layer` (see
    /// [`LEVEL_GROUND`]); within a level, casings go under fills.
    pub level: u8,
    /// Byte offset of the point stream within the payload, and its points.
    pub points_offset: u32,
    pub point_count: u32,
    /// Byte offset of the u16 index array (fills only), and its indices.
    pub index_offset: u32,
    pub index_count: u32,
    /// Lines: [`LEAD_RIGHT`] or [`LEAD_LEFT`] for ramps' leads, else 0.
    pub lead: u8,
    pub _pad1: [u8; 3],
    pub _pad2: [u32; 2],
}

/// A ramp's lead: where it leaves a divided highway by lanes that open up on
/// the road's outer side (or joins by lanes that close), the ramp drawn from
/// the road's middle where they open out to its edge at the junction, and
/// on from there easing off the edge. Each segment of a lead batch is a
/// polyline of its own, and the break markers either side give in bits
/// 8–15 of their y where its ends are drawn, out to the batch's side of
/// the road: from 128 up, a point on the road, 128 + 127k drawn k of the
/// way from its middle to its edge; below 128, a point of the ramp's own,
/// its distance from the road's middle in quarter metres (127 for that or
/// more), drawn out to the edge where that's nearer.
pub const LEAD_RIGHT: u8 = 1;
pub const LEAD_LEFT: u8 = 2;

/// A label with pre-shaped glyphs, anchored at a point or along a path.
///
/// Label tables and the data they point at (glyph runs, paths) follow the
/// GPU geometry in the payload, from [`TileHeader::gpu_size`] on: they stay
/// on the CPU, which places labels, and never take arena space.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Label {
    pub anchor: [i16; 2],
    pub class: u8,
    /// The icon drawn with a point label (`font::ICON_*`), and whether it's
    /// a cue (`font::LABEL_CUE`).
    pub flags: u8,
    /// Higher wins collisions.
    pub priority: u16,
    /// Byte offset of the [`Glyph`] run, and its glyphs; a shield's, its
    /// routes' text and how many bytes.
    pub glyphs_offset: u32,
    pub glyph_count: u16,
    /// Run width in 1/64 em.
    pub width: u16,
    /// For labels along a line, byte offset of the path's points, else 0.
    pub path_offset: u32,
    pub path_count: u16,
    /// Path units per unit of length along this (simplified) path, in
    /// 1/32768: what the full geometry measures for each unit drawn.
    pub path_stretch: u16,
    /// Identifies the text, so the same name from neighbouring tiles or
    /// zooms is recognised as one label.
    pub text_hash: u32,
    /// For labels along a line: how far along the whole named line (all its
    /// tiles, at every zoom) the path's first point lies, in
    /// [`PATH_UNITS_ZOOM`] tile units. Anchors placed at fixed distances
    /// along it stay put however the view moves. For point labels: the
    /// display zoom it's shown from, in 1/16, where that's after its
    /// class's; else 0.
    pub path_start: u32,
}

impl Label {
    /// A point label's own first display zoom, where it's after its class's.
    pub fn shown_from(&self) -> Option<f64> {
        (self.path_offset == 0 && self.path_start != 0).then(|| self.path_start as f64 / 16.0)
    }
}

/// The zoom whose tile units measure [`Label::path_start`].
pub const PATH_UNITS_ZOOM: u8 = 14;

/// One glyph of a pre-shaped run: atlas glyph index and pen x in 1/64 em.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct Glyph {
    pub id: u16,
    pub x: i16,
}

/// A parsed view of a payload's tables.
pub struct TileView<'a> {
    pub bytes: &'a [u8],
    pub gpu_size: usize,
    pub batches: &'a [Batch],
    pub labels: &'a [Label],
}

impl<'a> TileView<'a> {
    pub fn new(bytes: &'a [u8]) -> Option<Self> {
        let header: &TileHeader = bytemuck::try_from_bytes(bytes.get(..size_of::<TileHeader>())?).ok()?;
        if header.magic != MAGIC || header.size as usize != bytes.len() || header.gpu_size > header.size {
            return None;
        }
        let b0 = size_of::<TileHeader>();
        let b1 = b0 + header.batch_count as usize * size_of::<Batch>();
        let l0 = header.labels_offset as usize;
        let l1 = l0 + header.label_count as usize * size_of::<Label>();
        let batches: &[Batch] = bytemuck::try_cast_slice(bytes.get(b0..b1)?).ok()?;
        let labels: &[Label] = bytemuck::try_cast_slice(bytes.get(l0..l1)?).ok()?;
        // What the tables point at is where it should be too, as whoever
        // reads it takes for granted: geometry before `gpu_size`, and what
        // labels use after it.
        let gpu = header.gpu_size as usize;
        let within = |at: u32, bytes: usize, from: usize, to: usize| {
            bytes == 0 || (at as usize >= from && at as usize + bytes <= to && at.is_multiple_of(2))
        };
        let whole = batches.iter().all(|b| within(b.points_offset, b.point_count as usize * 4, b1, gpu) && within(b.index_offset, b.index_count as usize * 2, b1, gpu))
            && labels.iter().all(|l| {
                // (a shield's run is its routes' text, counted in bytes)
                let each = if l.class == LabelClass::Shield as u8 { 1 } else { size_of::<Glyph>() };
                within(l.glyphs_offset, l.glyph_count as usize * each, gpu, bytes.len())
                    && within(l.path_offset, l.path_count as usize * 4, gpu, bytes.len())
            });
        whole.then_some(Self { bytes, gpu_size: gpu, batches, labels })
    }

    pub fn glyphs(&self, label: &Label) -> &'a [Glyph] {
        let start = label.glyphs_offset as usize;
        bytemuck::cast_slice(&self.bytes[start..start + label.glyph_count as usize * 4])
    }

    pub fn points(&self, offset: u32, count: u32) -> &'a [[i16; 2]] {
        let start = offset as usize;
        bytemuck::cast_slice(&self.bytes[start..start + count as usize * 4])
    }
}

/// Tile address. Ids order tiles by zoom, then along a Z-order curve, so
/// neighbours sit near each other in an archive.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct TileId {
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

impl TileId {
    pub fn new(z: u8, x: u32, y: u32) -> Self {
        Self { z, x, y }
    }

    pub fn key(self) -> u64 {
        (self.z as u64) << 58 | morton(self.x, self.y)
    }

    pub fn from_key(key: u64) -> Self {
        let m = key & ((1 << 58) - 1);
        Self { z: (key >> 58) as u8, x: unmorton(m), y: unmorton(m >> 1) }
    }

    pub fn parent(self) -> Option<Self> {
        (self.z > 0).then(|| Self::new(self.z - 1, self.x / 2, self.y / 2))
    }

    /// The tile containing this one at zoom `z`, which must not be deeper.
    pub fn ancestor(self, z: u8) -> Self {
        let d = self.z - z;
        Self::new(z, self.x >> d, self.y >> d)
    }
}

fn morton(x: u32, y: u32) -> u64 {
    fn spread(v: u32) -> u64 {
        let mut v = v as u64;
        v = (v | v << 16) & 0x0000_FFFF_0000_FFFF;
        v = (v | v << 8) & 0x00FF_00FF_00FF_00FF;
        v = (v | v << 4) & 0x0F0F_0F0F_0F0F_0F0F;
        v = (v | v << 2) & 0x3333_3333_3333_3333;
        (v | v << 1) & 0x5555_5555_5555_5555
    }
    spread(x) | spread(y) << 1
}

fn unmorton(m: u64) -> u32 {
    let mut v = m & 0x5555_5555_5555_5555;
    v = (v | v >> 1) & 0x3333_3333_3333_3333;
    v = (v | v >> 2) & 0x0F0F_0F0F_0F0F_0F0F;
    v = (v | v >> 4) & 0x00FF_00FF_00FF_00FF;
    v = (v | v >> 8) & 0x0000_FFFF_0000_FFFF;
    (v | v >> 16) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_roundtrip() {
        for &(z, x, y) in &[(0, 0, 0), (14, 4383, 6007), (20, 1 << 19, 12345)] {
            let id = TileId::new(z, x, y);
            assert_eq!(TileId::from_key(id.key()), id);
        }
    }
}
