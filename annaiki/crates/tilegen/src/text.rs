//! Shaping label text and rasterising the glyph atlas.
//!
//! Text is shaped once here, with full OpenType shaping (kerning, ligatures,
//! the letterforms of the place's language), so the renderer only lays out
//! pre-positioned glyphs. The atlas holds a signed distance field of each
//! glyph used, rendered from its outline.

use annaiki_format::font::{
    FontHeader, GlyphInfo, ICON_BUS, ICON_COUNT, ICON_DOT, ICON_PARKING, ICON_PARKING_ENTRANCE, ICON_RAIL, ICON_TRAM,
    IconInfo, SHAPE_CIRCLE, SHAPE_ROUNDED_SQUARE, VERTICAL_SIDEWAYS,
};
use annaiki_format::tile::Glyph;
use harfrust::{Feature, FontRef, ShaperData, Tag, UnicodeBuffer};
use rayon::prelude::*;
use skrifa::charmap::Charmap;
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::TableProvider;
use skrifa::{GlyphId, MetadataProvider};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// Atlas pixels per em, and the distance range either side of an edge.
pub const EM_PX: f32 = 28.0;
pub const SPREAD: f32 = 5.0;
const ATLAS_WIDTH: u32 = 1024;
const MAX_ATLAS_WIDTH: u32 = 8192;
/// Atlas ids the fonts' glyphs may take: those below the sign lettering's.
pub const FONT_IDS: usize = 0x8000;

/// A language whose letterforms differ from its script's defaults in the
/// label fonts: Han characters as each place writes them, Urdu in
/// Nastaliq, Persian's digits, Serbian and Macedonian Cyrillic, Romanian's
/// comma accents, Catalan's middle dot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Japanese = 1,
    Korean,
    Simplified,
    Traditional,
    HongKong,
    Urdu,
    Persian,
    Serbian,
    Macedonian,
    Romanian,
    Catalan,
}

impl Lang {
    const ALL: [Lang; 11] = [
        Lang::Japanese,
        Lang::Korean,
        Lang::Simplified,
        Lang::Traditional,
        Lang::HongKong,
        Lang::Urdu,
        Lang::Persian,
        Lang::Serbian,
        Lang::Macedonian,
        Lang::Romanian,
        Lang::Catalan,
    ];

    fn tag(self) -> &'static str {
        match self {
            Lang::Japanese => "ja",
            Lang::Korean => "ko",
            Lang::Simplified => "zh-Hans",
            Lang::Traditional => "zh-TW",
            Lang::HongKong => "zh-HK",
            Lang::Urdu => "ur",
            Lang::Persian => "fa",
            Lang::Serbian => "sr",
            Lang::Macedonian => "mk",
            Lang::Romanian => "ro",
            Lang::Catalan => "ca",
        }
    }

    /// The faces only this language is set in, by file name.
    fn of_font(path: &std::path::Path) -> Option<Lang> {
        path.file_name()?.to_str()?.starts_with("NotoNastaliqUrdu").then_some(Lang::Urdu)
    }
}

/// A text's language is marked by a private-use character before it.
const LANG_MARK: u32 = 0xF8F0;

fn is_han(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x2FDF | 0x3005..=0x3007 | 0x3021..=0x3029 | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFD)
}

fn is_kana(c: char) -> bool {
    matches!(c as u32, 0x3041..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F)
}

fn is_hangul(c: char) -> bool {
    matches!(c as u32, 0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF)
}

fn is_arabic(c: char) -> bool {
    matches!(c as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
}

fn is_cyrillic(c: char) -> bool {
    matches!(c as u32, 0x0400..=0x052F)
}

/// Whether a text's letterforms can depend on the place it's in.
pub fn placed(text: &str) -> bool {
    text.chars().any(|c| is_han(c) || is_kana(c) || is_hangul(c) || is_arabic(c) || is_cyrillic(c) || "şţŞŢ".contains(c))
}

/// The language a text is set in at a place (its ISO 3166 code), where
/// that changes its letterforms. Han text outside the countries that
/// write it is Japanese with kana, Korean with Hangul, else Simplified.
pub fn lang(text: &str, place: &str) -> Option<Lang> {
    let country = annaiki_format::conventions::country(place);
    let has = |f: fn(char) -> bool| text.chars().any(f);
    if has(is_han) || has(is_kana) || has(is_hangul) {
        return Some(match country {
            "JP" => Lang::Japanese,
            "KR" | "KP" => Lang::Korean,
            "TW" => Lang::Traditional,
            "HK" | "MO" => Lang::HongKong,
            "CN" | "SG" | "MY" => Lang::Simplified,
            _ if has(is_kana) => Lang::Japanese,
            _ if has(is_hangul) => Lang::Korean,
            _ => Lang::Simplified,
        });
    }
    match country {
        "PK" | "IN" if has(is_arabic) => Some(Lang::Urdu),
        "IR" | "AF" if has(is_arabic) => Some(Lang::Persian),
        "RS" | "ME" | "BA" if has(is_cyrillic) => Some(Lang::Serbian),
        "MK" if has(is_cyrillic) => Some(Lang::Macedonian),
        "RO" | "MD" if text.contains(['ş', 'ţ', 'Ş', 'Ţ']) => Some(Lang::Romanian),
        _ if text.contains("l·l") || text.contains("L·L") => Some(Lang::Catalan),
        _ => None,
    }
}

/// A label's text, marked with the language it's set in at `place` (an
/// ISO 3166 code; "" for none) where that changes its letterforms.
pub fn localize(text: Arc<str>, place: &str) -> Arc<str> {
    match lang(&text, place) {
        Some(l) => {
            let mut s = String::with_capacity(text.len() + 3);
            s.push(char::from_u32(LANG_MARK + l as u32).unwrap());
            s.push_str(&text);
            s.into()
        }
        None => text,
    }
}

/// A marked text's language, and the text.
fn unmark(text: &str) -> (Option<Lang>, &str) {
    let mut chars = text.chars();
    match chars.next().map(|c| c as u32) {
        Some(m) if m > LANG_MARK && m <= LANG_MARK + Lang::ALL.len() as u32 => (Some(Lang::ALL[(m - LANG_MARK - 1) as usize]), chars.as_str()),
        _ => (None, text),
    }
}

/// A label's font and the ones it falls back to, in order: a character is
/// set in the first that has it (and is for its language). Atlas ids are
/// given to glyphs as they're first used.
pub struct Shaper {
    data: Vec<Vec<u8>>,
    /// The language each face is only for.
    only: Vec<Option<Lang>>,
    /// Each atlas id's glyph, as `face << 16 | glyph`, and the reverse.
    glyphs: Vec<u32>,
    ids: HashMap<u32, u16>,
    pub used: BTreeSet<u16>,
    /// Glyphs set upright in vertical text, and the glyph each is set as
    /// there (its vertical alternate, or itself).
    pub upright: BTreeMap<u16, u16>,
    /// Glyphs given no atlas id for want of room, shown as missing.
    pub dropped: usize,
}

/// Faces of a [`Shaper`]'s fonts, for one thread.
pub struct Faces<'a> {
    faces: Vec<Face<'a>>,
}

struct Face<'a> {
    font: FontRef<'a>,
    charmap: Charmap<'a>,
    shaping: ShaperData,
    upem: f32,
    only: Option<Lang>,
}

impl<'a> Face<'a> {
    fn new(font: FontRef<'a>, only: Option<Lang>) -> Self {
        let upem = font.head().map_or(1000, |h| h.units_per_em()) as f32;
        Face { charmap: font.charmap(), shaping: ShaperData::new(&font), font, upem, only }
    }

    fn has(&self, c: char, lang: Option<Lang>) -> bool {
        self.only.is_none_or(|l| Some(l) == lang) && self.charmap.map(c).is_some()
    }
}

/// A font file's face: a collection's first (Noto Sans CJK's Japanese,
/// whose glyphs it shares with its other languages).
fn face_of(data: &[u8]) -> Result<FontRef<'_>, skrifa::raw::ReadError> {
    FontRef::from_index(data, 0)
}

/// Shaped text before it has atlas ids: each glyph as `face << 16 | glyph`
/// with its pen x in 1/64 em, the total width, and the upright glyphs with
/// how each is set vertically.
pub struct Raw {
    glyphs: Vec<(u32, i16)>,
    width: u16,
    upright: Vec<(u32, u32)>,
}

impl Shaper {
    pub fn load(paths: &[std::path::PathBuf]) -> Self {
        let data: Vec<Vec<u8>> = paths.iter().map(|p| std::fs::read(p).unwrap_or_else(|e| panic!("read font {}: {e}", p.display()))).collect();
        for (d, p) in data.iter().zip(paths) {
            face_of(d).unwrap_or_else(|e| panic!("parse font {}: {e}", p.display()));
        }
        let only = paths.iter().map(|p| Lang::of_font(p)).collect();
        // Id 0 is the first face's missing glyph.
        let mut shaper = Shaper { data, only, glyphs: Vec::new(), ids: HashMap::new(), used: BTreeSet::new(), upright: BTreeMap::new(), dropped: 0 };
        shaper.id(0);
        shaper
    }

    pub fn faces(&self) -> Faces<'_> {
        Faces { faces: self.data.iter().zip(&self.only).map(|(d, &only)| Face::new(face_of(d).unwrap(), only)).collect() }
    }

    /// A glyph's atlas id, given one if it has none.
    fn id(&mut self, key: u32) -> u16 {
        if let Some(&id) = self.ids.get(&key) {
            return id;
        }
        if self.glyphs.len() >= FONT_IDS {
            self.ids.insert(key, 0);
            self.dropped += 1;
            return 0;
        }
        let id = self.glyphs.len() as u16;
        self.glyphs.push(key);
        self.ids.insert(key, id);
        self.used.insert(id);
        id
    }

    /// Shape a run: glyphs with pen x in 1/64 em, and the total width.
    pub fn shape(&mut self, text: &str) -> (Vec<Glyph>, u16) {
        let raw = Self::shape_with(&self.faces(), text);
        self.note(std::slice::from_ref(&raw));
        self.glyphs_of(&raw)
    }

    /// Give atlas ids to the glyphs of runs shaped by [`shape_with`](Self::shape_with),
    /// in a fixed order.
    pub fn note(&mut self, runs: &[Raw]) {
        let mut keys: Vec<u32> = runs.par_iter().flat_map_iter(|r| r.glyphs.iter().map(|g| g.0).chain(r.upright.iter().flat_map(|u| [u.0, u.1]))).collect();
        keys.par_sort_unstable();
        keys.dedup();
        for k in keys {
            self.id(k);
        }
        for r in runs {
            for &(h, v) in &r.upright {
                self.upright.insert(self.ids[&h], self.ids[&v]);
            }
        }
    }

    /// A noted run's glyphs, by atlas id, and its width.
    pub fn glyphs_of(&self, raw: &Raw) -> (Vec<Glyph>, u16) {
        (raw.glyphs.iter().map(|&(k, x)| Glyph { id: self.ids.get(&k).copied().unwrap_or(0), x }).collect(), raw.width)
    }

    /// Shape a run with this font's faces, from any thread; it must then be
    /// [noted](Self::note) for the atlas. Each stretch of text is set in the
    /// first face with its characters (spaces and marks keep the face of
    /// the text around them), in its marked language.
    pub fn shape_with(faces: &Faces, text: &str) -> Raw {
        let (lang, text) = unmark(text);
        let mut runs: Vec<(usize, usize, usize)> = Vec::new();
        for (i, c) in text.char_indices() {
            let own = |f: &Face| f.has(c, lang);
            let current = runs.last().map(|r| r.2);
            let neutral = c.is_whitespace() || c.is_ascii_punctuation() || is_mark(c);
            let face = match current {
                Some(f) if neutral || own(&faces.faces[f]) && !faces.faces[..f].iter().any(own) => f,
                _ => faces.faces.iter().position(own).unwrap_or(0),
            };
            match runs.last_mut() {
                Some(r) if r.2 == face => r.1 = i + c.len_utf8(),
                _ => runs.push((i, i + c.len_utf8(), face)),
            }
        }
        let language = lang.map(|l| l.tag().parse::<harfrust::Language>().unwrap());
        let mut glyphs = Vec::new();
        let mut upright = Vec::new();
        let mut pen = 0f32;
        for (start, end, f) in runs {
            let face = &faces.faces[f];
            let key = |g: u32| (f as u32) << 16 | g;
            let piece = &text[start..end];
            let per_em = 64.0 / face.upem;
            let shaper = face.shaping.shaper(&face.font).build();
            let shaped = |features: &[Feature]| {
                let mut buf = UnicodeBuffer::new();
                buf.push_str(piece);
                if let Some(l) = &language {
                    buf.set_language(l.clone());
                }
                buf.guess_segment_properties();
                shaper.shape(buf, harfrust::ShapeOptions::new().features(features))
            };
            let out = shaped(&[]);
            let vertical = piece.chars().any(is_upright).then(|| shaped(&[Feature::new(Tag::new(b"vert"), 1, ..)]));
            let mut x = 0i32;
            for (k, (info, pos)) in out.glyph_infos().iter().zip(out.glyph_positions()).enumerate() {
                let id = key(info.glyph_id);
                glyphs.push((id, (pen + (x + pos.x_offset) as f32 * per_em).round() as i16));
                x += pos.x_advance;
                let c = piece[info.cluster as usize..].chars().next().unwrap_or(' ');
                if is_upright(c) {
                    let v = vertical.as_ref().filter(|v| v.len() == out.len()).map_or(id, |v| key(v.glyph_infos()[k].glyph_id));
                    upright.push((id, v));
                }
            }
            pen += x as f32 * per_em;
        }
        let width = pen.round().clamp(0.0, u16::MAX as f32) as u16;
        Raw { glyphs, width, upright }
    }

    /// The face an atlas id is from, and its glyph there.
    fn glyph_of(&self, id: u16) -> (usize, u16) {
        let k = self.glyphs[id as usize];
        ((k >> 16) as usize, k as u16)
    }

    /// The icon table: each icon's shape and the letter drawn on it.
    pub fn icons(&mut self) -> Vec<IconInfo> {
        let mut table = vec![IconInfo::default(); ICON_COUNT];
        for (icon, shape, letter) in [
            (ICON_PARKING, SHAPE_ROUNDED_SQUARE, "P"),
            (ICON_PARKING_ENTRANCE, SHAPE_CIRCLE, "P"),
            (ICON_BUS, SHAPE_ROUNDED_SQUARE, "B"),
            (ICON_RAIL, SHAPE_ROUNDED_SQUARE, "R"),
            (ICON_TRAM, SHAPE_ROUNDED_SQUARE, "T"),
            (ICON_DOT, SHAPE_CIRCLE, ""),
        ] {
            self.used.insert(shape);
            let (glyphs, width) = if letter.is_empty() { (Vec::new(), 0) } else { self.shape(letter) };
            table[icon as usize] =
                IconInfo { shape, letter: glyphs.first().map_or(0, |g| g.id), letter_width: width, _pad: 0 };
        }
        table
    }

    /// Rasterise the used glyphs' distance fields and pack them: returns the
    /// font section, glyph table and atlas bytes.
    pub fn atlas(&self, extra: Vec<(u16, Field)>) -> (FontHeader, Vec<GlyphInfo>, Vec<u8>) {
        let used: Vec<u16> = self.used.iter().copied().collect();
        let mut bitmaps: Vec<(u16, u32, u32, [i16; 2], Vec<u8>)> = used
            .par_iter()
            .map_init(
                || self.faces(),
                |faces, &id| {
                    let (w, h, offset, field) = if id >= SHAPE_ROUNDED_SQUARE {
                        shape_field(id)?
                    } else {
                        let (f, gid) = self.glyph_of(id);
                        let face = &faces.faces[f];
                        glyph_field(&face.font, gid, EM_PX / face.upem)?
                    };
                    Some((id, w, h, offset, field))
                },
            )
            .flatten()
            .collect();
        bitmaps.extend(extra.into_iter().map(|(id, (w, h, offset, field))| (id, w, h, offset, field)));
        // Shelf packing, tallest first, in the narrowest width (a power of
        // two) that keeps the atlas no taller than it is wide.
        bitmaps.sort_by_key(|b| (std::cmp::Reverse(b.2), b.0));
        let pack = |width: u32| {
            let (mut x, mut y, mut shelf) = (0u32, 0u32, 0u32);
            let mut placed = Vec::with_capacity(bitmaps.len());
            for b in &bitmaps {
                if x + b.1 > width {
                    x = 0;
                    y += shelf + 1;
                    shelf = 0;
                }
                placed.push((x, y));
                x += b.1 + 1;
                shelf = shelf.max(b.2);
            }
            (placed, (y + shelf + 1).next_multiple_of(4))
        };
        let mut width = ATLAS_WIDTH;
        let (placed, height) = loop {
            let (placed, height) = pack(width);
            if height <= width || width >= MAX_ATLAS_WIDTH {
                break (placed, height);
            }
            width *= 2;
        };
        let mut atlas = vec![0u8; (width * height) as usize];
        let mut infos = Vec::new();
        for (b, &(px, py)) in bitmaps.iter().zip(&placed) {
            for row in 0..b.2 {
                let dst = ((py + row) * width + px) as usize;
                atlas[dst..dst + b.1 as usize].copy_from_slice(&b.4[(row * b.1) as usize..((row + 1) * b.1) as usize]);
            }
            let vertical = self.upright.get(&b.0).copied().unwrap_or(VERTICAL_SIDEWAYS);
            infos.push(GlyphInfo { id: b.0, vertical, rect: [px as u16, py as u16, b.1 as u16, b.2 as u16], offset: b.3 });
        }
        infos.sort_by_key(|g| g.id);
        let metrics = face_of(&self.data[0]).unwrap().metrics(Size::unscaled(), LocationRef::default());
        let upem = metrics.units_per_em as f32;
        // An upright glyph's baseline in its em square: where the fonts
        // that set text upright put it (their ideographic ascent).
        let upright_baseline = self
            .data
            .iter()
            .filter_map(|d| face_of(d).ok())
            .find(|f| f.charmap().map('\u{56fd}').is_some())
            .and_then(|f| Some(f.os2().ok()?.s_typo_ascender() as f32 / f.head().ok()?.units_per_em() as f32))
            .unwrap_or(0.88);
        let header = FontHeader {
            em_px: EM_PX,
            spread: SPREAD,
            width,
            height,
            glyph_count: infos.len() as u32,
            ascender: metrics.ascent / upem,
            descender: metrics.descent / upem,
            upright_baseline,
        };
        (header, infos, atlas)
    }
}

/// Characters set upright in vertical text (Unicode's Vertical_Orientation
/// U and Tu, and Tr where a font has a vertical form): ideographs, kana,
/// Hangul, CJK symbols and punctuation, and full-width forms.
pub fn is_upright(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11FF | 0x2E80..=0x2FDF | 0x2FF0..=0x303F | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF01..=0xFF60 | 0xFFE0..=0xFFE6
        | 0x20000..=0x3FFFD)
}

fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x20D0..=0x20FF | 0x3099..=0x309A | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F)
}

/// Outline flattened to segments, in atlas pixels, y down.
#[derive(Default)]
pub(crate) struct Flatten {
    segs: Vec<[f32; 4]>,
    start: [f32; 2],
    last: [f32; 2],
    scale: f32,
}

impl Flatten {
    pub(crate) fn new(scale: f32) -> Self {
        Flatten { scale, ..Default::default() }
    }

    pub(crate) fn segments(self) -> Vec<[f32; 4]> {
        self.segs
    }

    fn p(&self, x: f32, y: f32) -> [f32; 2] {
        [x * self.scale, -y * self.scale]
    }

    fn line(&mut self, to: [f32; 2]) {
        self.segs.push([self.last[0], self.last[1], to[0], to[1]]);
        self.last = to;
    }
}

impl OutlinePen for Flatten {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = self.p(x, y);
        self.last = self.start;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let to = self.p(x, y);
        self.line(to);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, c, b) = (self.last, self.p(x1, y1), self.p(x, y));
        const N: usize = 8;
        for i in 1..=N {
            let t = i as f32 / N as f32;
            let u = 1.0 - t;
            self.line([u * u * a[0] + 2.0 * u * t * c[0] + t * t * b[0], u * u * a[1] + 2.0 * u * t * c[1] + t * t * b[1]]);
        }
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, c1, c2, b) = (self.last, self.p(x1, y1), self.p(x2, y2), self.p(x, y));
        const N: usize = 12;
        for i in 1..=N {
            let t = i as f32 / N as f32;
            let u = 1.0 - t;
            let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            self.line([
                w[0] * a[0] + w[1] * c1[0] + w[2] * c2[0] + w[3] * b[0],
                w[0] * a[1] + w[1] * c1[1] + w[2] * c2[1] + w[3] * b[1],
            ]);
        }
    }

    fn close(&mut self) {
        if self.last != self.start {
            self.line(self.start);
        }
    }
}

/// A glyph's distance field: width, height, offset of its top-left from the
/// pen, and the bytes. None for glyphs without ink (spaces).
fn glyph_field(font: &FontRef, id: u16, scale: f32) -> Option<(u32, u32, [i16; 2], Vec<u8>)> {
    let mut f = Flatten { scale, ..Default::default() };
    draw(font, GlyphId::new(id as u32), &mut f)?;
    if f.segs.is_empty() {
        return None;
    }
    segments_field(&[&f.segs])
}

/// Draw a glyph's outline, unhinted in font units at the default
/// instance.
pub(crate) fn draw(font: &FontRef, id: GlyphId, pen: &mut impl OutlinePen) -> Option<()> {
    let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
    font.outline_glyphs().get(id)?.draw(settings, pen).ok().map(|_| ())
}

/// A distance field, its size and top-left offset, for the union of shapes
/// given as closed outlines (segments in atlas pixels, y down, any winding).
pub type Field = (u32, u32, [i16; 2], Vec<u8>);

/// The distance field of the union of `shapes`: inside where any shape's
/// nonzero winding says so, distance to the nearest edge of any.
pub fn segments_field(shapes: &[&[[f32; 4]]]) -> Option<Field> {
    let shapes: Vec<(&[[f32; 4]], bool)> = shapes.iter().map(|s| (*s, false)).collect();
    segments_field_rules(&shapes)
}

/// As [`segments_field`], each shape filled by its own rule: nonzero, or
/// even-odd where its flag says (a border drawn as one path with its hole).
pub fn segments_field_rules(shapes: &[(&[[f32; 4]], bool)]) -> Option<Field> {
    segments_field_grown(shapes, 0.0)
}

/// As [`segments_field_rules`], the shapes grown by `grow` atlas pixels all
/// round: a face drawn bolder than its outlines.
pub fn segments_field_grown(shapes: &[(&[[f32; 4]], bool)], grow: f32) -> Option<Field> {
    segments_field_spread(shapes, grow, SPREAD)
}

/// As [`segments_field_grown`], distances encoded `spread` atlas pixels
/// either side of the edge.
pub fn segments_field_spread(shapes: &[(&[[f32; 4]], bool)], grow: f32, spread: f32) -> Option<Field> {
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for s in shapes.iter().flat_map(|s| s.0.iter()) {
        for k in 0..2 {
            lo[k] = lo[k].min(s[k]).min(s[k + 2]);
            hi[k] = hi[k].max(s[k]).max(s[k + 2]);
        }
    }
    if lo[0] > hi[0] {
        return None;
    }
    let pad = spread + grow;
    let x0 = (lo[0] - pad).floor();
    let y0 = (lo[1] - pad).floor();
    let w = ((hi[0] + pad).ceil() - x0) as u32;
    let h = ((hi[1] + pad).ceil() - y0) as u32;
    let mut field = vec![0u8; (w * h) as usize];
    for py in 0..h {
        for px in 0..w {
            let p = [x0 + px as f32 + 0.5, y0 + py as f32 + 0.5];
            let mut best = f32::MAX;
            let mut inside = false;
            for &(shape, even_odd) in shapes {
                let mut winding = 0i32;
                for s in shape.iter() {
                    let (a, b) = ([s[0], s[1]], [s[2], s[3]]);
                    let d = [b[0] - a[0], b[1] - a[1]];
                    let len2 = d[0] * d[0] + d[1] * d[1];
                    let t = if len2 > 0.0 { (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
                    let q = [a[0] + t * d[0] - p[0], a[1] + t * d[1] - p[1]];
                    best = best.min(q[0] * q[0] + q[1] * q[1]);
                    // Nonzero winding by crossings of a ray towards +x.
                    if (a[1] <= p[1]) != (b[1] <= p[1]) {
                        let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * d[0];
                        if x > p[0] {
                            winding += if b[1] > a[1] { 1 } else { -1 };
                        }
                    }
                }
                inside |= if even_odd { winding % 2 != 0 } else { winding != 0 };
            }
            let dist = best.sqrt() * if inside { 1.0 } else { -1.0 } + grow;
            field[(py * w + px) as usize] = ((0.5 + dist / (2.0 * spread)).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    Some((w, h, [x0 as i16, y0 as i16], field))
}

/// An analytic shape's distance field, centred on the pen.
fn shape_field(id: u16) -> Option<(u32, u32, [i16; 2], Vec<u8>)> {
    // Half extent and corner radius, atlas pixels.
    let (half, radius) = match id {
        SHAPE_ROUNDED_SQUARE => (11.0f32, 4.5f32),
        SHAPE_CIRCLE => (8.5, 8.5),
        _ => return None,
    };
    let size = (2.0 * (half + SPREAD)).ceil() as u32;
    let c = size as f32 * 0.5;
    let mut field = vec![0u8; (size * size) as usize];
    for y in 0..size {
        for x in 0..size {
            // Rounded-box distance, negative inside.
            let p = [(x as f32 + 0.5 - c).abs(), (y as f32 + 0.5 - c).abs()];
            let q = [p[0] - (half - radius), p[1] - (half - radius)];
            let outside = (q[0].max(0.0).powi(2) + q[1].max(0.0).powi(2)).sqrt();
            let d = outside + q[0].max(q[1]).min(0.0) - radius;
            field[(y * size + x) as usize] = ((0.5 - d / (2.0 * SPREAD)).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    let o = -(size as i16 / 2);
    Some((size, size, [o, o], field))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_by_place() {
        let at = |text: &str, place: &str| lang(text, place);
        assert_eq!(at("直方", "JP-40"), Some(Lang::Japanese));
        assert_eq!(at("直辖市", "CN-GD"), Some(Lang::Simplified));
        assert_eq!(at("骨科", "TW"), Some(Lang::Traditional));
        assert_eq!(at("骨科", "CN-HK"), Some(Lang::HongKong));
        assert_eq!(at("서울", "KR-11"), Some(Lang::Korean));
        assert_eq!(at("中華街", "US-CA"), Some(Lang::Simplified));
        assert_eq!(at("すすきの", "US-CA"), Some(Lang::Japanese));
        assert_eq!(at("لاہور", "PK"), Some(Lang::Urdu));
        assert_eq!(at("الرياض", "SA"), None);
        assert_eq!(at("Београд", "RS"), Some(Lang::Serbian));
        assert_eq!(at("Москва", "RU"), None);
        assert_eq!(at("Timişoara", "RO"), Some(Lang::Romanian));
        assert_eq!(at("Kuşadası", "TR"), None);
        assert_eq!(at("Paral·lel", ""), Some(Lang::Catalan));
        assert_eq!(at("Main Street", "US-MI"), None);
        for l in Lang::ALL {
            let marked = localize("x".into(), "");
            assert_eq!(unmark(&marked), (None, "x"));
            let mut s = String::from(char::from_u32(LANG_MARK + l as u32).unwrap());
            s.push_str("骨");
            assert_eq!(unmark(&s), (Some(l), "骨"));
        }
    }

    /// Han characters take each place's forms, from the one face; Thai and
    /// Khmer are set in their own.
    #[test]
    fn letterforms_by_language() {
        let fonts = crate::build::default_fonts();
        if !fonts.last().is_some_and(|p| p.extension().is_some_and(|e| e == "ttc")) {
            eprintln!("skipped: Noto Sans CJK isn't installed");
            return;
        }
        let shaper = Shaper::load(&fonts);
        let faces = shaper.faces();
        let glyph = |text: &str, place: &str| Shaper::shape_with(&faces, &localize(text.into(), place)).glyphs[0].0;
        for c in ["骨", "令"] {
            let (ja, sc, tc) = (glyph(c, "JP"), glyph(c, "CN"), glyph(c, "TW"));
            assert!(ja != sc && sc != tc && ja != tc, "{c}: {ja:x} {sc:x} {tc:x}");
            assert_eq!(ja >> 16, sc >> 16);
        }
        assert_ne!(glyph("直", "CN-HK"), glyph("直", "TW"));
        assert_eq!(glyph("中", "JP"), glyph("中", "CN"));
        for text in ["กรุงเทพมหานคร", "ភ្នំពេញ", "ঢাকা", "ລາວ", "ⵜⴰⵎⴰⵣⵉⵖⵜ"] {
            let raw = Shaper::shape_with(&faces, text);
            assert!(raw.glyphs.iter().all(|g| g.0 & 0xFFFF != 0 && g.0 >> 16 != 0), "{text}");
        }
    }

    #[test]
    fn ids_given_densely() {
        let mut shaper = Shaper::load(&crate::build::default_fonts());
        let (a, _) = shaper.shape("ab");
        let (b, _) = shaper.shape("ba");
        assert_eq!((a[0].id, a[1].id), (b[1].id, b[0].id));
        assert_eq!(shaper.glyphs.len(), 3);
    }
}
