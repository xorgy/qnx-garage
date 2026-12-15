//! The glyph atlas an archive carries: signed distance fields of exactly the
//! glyphs its labels use, so text renders at any size from one small texture.
//!
//! Each atlas texel holds `0.5 + d / (2 · spread)` as a byte, `d` being the
//! distance in atlas pixels to the outline, positive inside.

use bytemuck::{Pod, Zeroable};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct FontHeader {
    /// Pixels per em the atlas was rendered at.
    pub em_px: f32,
    /// Atlas pixels of distance the field spans either side of an edge.
    pub spread: f32,
    pub width: u32,
    pub height: u32,
    pub glyph_count: u32,
    /// Ascender and descender, in em.
    pub ascender: f32,
    pub descender: f32,
    /// Where an upright glyph's baseline sits below the top of its em
    /// square in vertical text, in em; 0 when no glyph is set upright.
    pub upright_baseline: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct GlyphInfo {
    pub id: u16,
    /// How the glyph is set in vertical text: upright, as this glyph (its
    /// vertical form, or itself), or [`VERTICAL_SIDEWAYS`], turned with the
    /// line as horizontal text is.
    pub vertical: u16,
    /// Atlas rectangle: x, y, width, height in pixels.
    pub rect: [u16; 4],
    /// Offset of the rectangle's top-left from the pen position on the
    /// baseline, in atlas pixels, y down.
    pub offset: [i16; 2],
}

pub const VERTICAL_SIDEWAYS: u16 = 0;

/// Glyph ids past the font's, for shapes drawn from the atlas like glyphs.
pub const SHAPE_ROUNDED_SQUARE: u16 = 0xFFF0;
pub const SHAPE_CIRCLE: u16 = 0xFFF1;

/// Icons, as kept in a label's `flags`.
pub const ICON_NONE: u8 = 0;
pub const ICON_PARKING: u8 = 1;
pub const ICON_PARKING_ENTRANCE: u8 = 2;
pub const ICON_BUS: u8 = 3;
pub const ICON_RAIL: u8 = 4;
pub const ICON_TRAM: u8 = 5;
pub const ICON_DOT: u8 = 6;
pub const ICON_COUNT: usize = 7;
/// The icon in a label's `flags`.
pub const ICON_MASK: u8 = 0x7F;
/// Beside the icon in a label's `flags`: a landmark drivers find their way
/// by, kept on the map along a route being driven.
pub const LABEL_CUE: u8 = 0x80;

/// How an icon is drawn: a shape with a letter on it (glyph 0 for none).
/// The archive's `icons` section holds one per icon, indexed by icon.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct IconInfo {
    pub shape: u16,
    pub letter: u16,
    /// The letter's advance, in 1/64 em.
    pub letter_width: u16,
    pub _pad: u16,
}
