//! Text for the interface: system fonts found by fontique, shaped by
//! harfrust, drawn from their outlines by skrifa, each glyph rasterized at
//! the size it's shown and kept in a coverage atlas.
//!
//! A string is split into runs by which font has its characters: the
//! system's interface face first (SF on a Mac, the configured sans on Linux),
//! then the system's own fallback for the character's script, so Japanese
//! typed through an input method reads as Japanese. Each run is shaped on
//! its own, with kerning and ligatures, and placed at whole pixels vertically
//! and quarter pixels across.

use fontique::{Attributes, Collection, CollectionOptions, FallbackKey, FontStyle, FontWeight, FontWidth, GenericFamily, QueryFamily, QueryStatus, Script, SourceCache};
use harfrust::{Feature, FontRef, ShaperData, ShaperInstance, Tag, UnicodeBuffer};
use skrifa::instance::{Location, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{GlyphId, MetadataProvider};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
    Bold,
}

impl Weight {
    fn value(self) -> f32 {
        match self {
            Weight::Regular => 400.0,
            Weight::Medium => 500.0,
            Weight::Semibold => 600.0,
            Weight::Bold => 700.0,
        }
    }
}

/// A font at a weight: its data, harfrust's tables for shaping it, and
/// where on its axes it is (for a variable font).
struct Face {
    blob: fontique::Blob<u8>,
    index: u32,
    shaping: ShaperData,
    instance: ShaperInstance,
    location: Location,
    upem: f32,
    /// Per em.
    ascent: f32,
    descent: f32,
}

impl Face {
    fn font(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(self.blob.as_ref(), self.index).ok()
    }

    fn has(&self, c: char) -> bool {
        self.font().is_some_and(|f| f.charmap().map(c).is_some())
    }
}

/// One glyph placed: its face, id, and pen position (px, from the run's
/// start on its baseline), and the byte in the text it came from.
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub face: u16,
    pub id: u16,
    pub x: f32,
    pub y: f32,
    pub cluster: u32,
}

/// Text shaped at a size.
#[derive(Clone, Debug, Default)]
pub struct Run {
    pub glyphs: Vec<Placed>,
    pub width: f32,
    /// Above and below the baseline, px (descent positive).
    pub ascent: f32,
    pub descent: f32,
    pub size: f32,
}

impl Run {
    /// The pen position at byte `i` of the text: before the glyph whose
    /// cluster it is, or at the end.
    pub fn x_at(&self, i: usize) -> f32 {
        self.glyphs.iter().find(|g| g.cluster as usize >= i).map_or(self.width, |g| g.x)
    }

    /// The byte nearest pen position `x`.
    pub fn index_at(&self, x: f32, len: usize) -> usize {
        let mut best = (f32::MAX, len);
        for (k, g) in self.glyphs.iter().enumerate() {
            let next = self.glyphs.get(k + 1).map_or(self.width, |n| n.x);
            for (pos, at) in [(g.x, g.cluster as usize), (next, self.glyphs.get(k + 1).map_or(len, |n| n.cluster as usize))] {
                let d = (pos - x).abs();
                if d < best.0 {
                    best = (d, at);
                }
            }
        }
        best.1
    }
}

/// A glyph in the atlas: where, and how its bitmap sits on the pen.
#[derive(Clone, Copy, Debug)]
pub struct Slot {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    /// From the pen to the bitmap's top left, px.
    pub left: f32,
    pub top: f32,
}

/// What a slot is for: a face's glyph at a size and sub-pixel offset, or an
/// icon (face [`ICON_FACE`]) at a size.
pub type Key = (u16, u16, u16, u8);
pub const ICON_FACE: u16 = u16::MAX;
pub const DRAWING_FACE: u16 = u16::MAX - 1;

/// Coverage, one byte a pixel, packed in shelves.
pub struct Atlas {
    pub size: u32,
    pub pixels: Vec<u8>,
    shelves: Vec<(u32, u32, u32)>,
    slots: HashMap<Key, Option<Slot>>,
    /// Rows written since the GPU last took them.
    pub dirty: Option<(u32, u32)>,
    /// Bumped when the atlas is cleared to start over.
    pub generation: u64,
}

impl Atlas {
    fn new(size: u32) -> Self {
        Atlas { size, pixels: vec![0; (size * size) as usize], shelves: Vec::new(), slots: HashMap::new(), dirty: None, generation: 0 }
    }

    fn reserve(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let (w, h) = (w + 1, h + 1);
        for s in &mut self.shelves {
            if h <= s.1 && h * 4 >= s.1 * 3 && s.2 + w <= self.size {
                let x = s.2;
                s.2 += w;
                return Some((x, s.0));
            }
        }
        let y = self.shelves.last().map_or(0, |s| s.0 + s.1);
        if y + h > self.size || w > self.size {
            return None;
        }
        // Shelves a little taller than asked, so near sizes share them.
        let sh = (h + 3) & !3;
        self.shelves.push((y, sh.min(self.size - y), w));
        Some((0, y))
    }

    /// The slot for `key`, drawing it with `draw` (width, height, then
    /// coverage by pixel) the first time it's asked for.
    pub fn get(&mut self, key: Key, draw: impl FnOnce() -> Option<(u32, u32, f32, f32, Vec<u8>)>) -> Option<Slot> {
        if let Some(s) = self.slots.get(&key) {
            return *s;
        }
        let Some((w, h, left, top, coverage)) = draw() else {
            self.slots.insert(key, None);
            return None;
        };
        let at = match self.reserve(w, h) {
            Some(at) => at,
            None => {
                // Full: start over. What's drawn this frame is drawn again.
                self.pixels.fill(0);
                self.shelves.clear();
                self.slots.clear();
                self.generation += 1;
                self.dirty = Some((0, self.size));
                self.reserve(w, h)?
            }
        };
        for row in 0..h {
            let src = &coverage[(row * w) as usize..((row + 1) * w) as usize];
            let dst = ((at.1 + row) * self.size + at.0) as usize;
            self.pixels[dst..dst + w as usize].copy_from_slice(src);
        }
        self.dirty = Some(match self.dirty {
            None => (at.1, at.1 + h),
            Some((a, b)) => (a.min(at.1), b.max(at.1 + h)),
        });
        let slot = Slot { x: at.0 as u16, y: at.1 as u16, w: w as u16, h: h as u16, left, top };
        self.slots.insert(key, Some(slot));
        Some(slot)
    }
}

/// Outlines as they come from skrifa (px, y up), kept to rasterize once
/// their bounds are known.
#[derive(Default)]
struct Recorder {
    ops: Vec<(u8, [f32; 6])>,
    lo: [f32; 2],
    hi: [f32; 2],
}

impl Recorder {
    fn see(&mut self, x: f32, y: f32) {
        if self.ops.is_empty() && self.lo == [0.0; 2] && self.hi == [0.0; 2] {
            self.lo = [x, y];
            self.hi = [x, y];
        }
        self.lo = [self.lo[0].min(x), self.lo[1].min(y)];
        self.hi = [self.hi[0].max(x), self.hi[1].max(y)];
    }
}

impl OutlinePen for Recorder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.see(x, y);
        self.ops.push((0, [x, y, 0.0, 0.0, 0.0, 0.0]));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.see(x, y);
        self.ops.push((1, [x, y, 0.0, 0.0, 0.0, 0.0]));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.see(cx, cy);
        self.see(x, y);
        self.ops.push((2, [cx, cy, x, y, 0.0, 0.0]));
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.see(cx0, cy0);
        self.see(cx1, cy1);
        self.see(x, y);
        self.ops.push((3, [cx0, cy0, cx1, cy1, x, y]));
    }
    fn close(&mut self) {
        self.ops.push((4, [0.0; 6]));
    }
}

/// Recorded outlines into a rasterizer, `dx` right and with y flipped
/// about `top`.
fn rasterize(rec: &Recorder, r: &mut ab_glyph_rasterizer::Rasterizer, dx: f32, top: f32) {
    use ab_glyph_rasterizer::point;
    let p = |x: f32, y: f32| point(x + dx, top - y);
    let (mut last, mut start) = (point(0.0, 0.0), point(0.0, 0.0));
    for (op, v) in &rec.ops {
        match op {
            0 => {
                if last != start {
                    r.draw_line(last, start);
                }
                last = p(v[0], v[1]);
                start = last;
            }
            1 => {
                let q = p(v[0], v[1]);
                r.draw_line(last, q);
                last = q;
            }
            2 => {
                let (c, q) = (p(v[0], v[1]), p(v[2], v[3]));
                r.draw_quad(last, c, q);
                last = q;
            }
            3 => {
                let (c0, c1, q) = (p(v[0], v[1]), p(v[2], v[3]), p(v[4], v[5]));
                r.draw_cubic(last, c0, c1, q);
                last = q;
            }
            _ => {
                if last != start {
                    r.draw_line(last, start);
                }
                last = start;
            }
        }
    }
    if last != start {
        r.draw_line(last, start);
    }
}

/// The script a character is written in, for finding a font for it: the
/// ones a map of North America or Japan needs, and Latin otherwise.
fn script_of(c: char) -> Script {
    let s: &[u8; 4] = match c as u32 {
        0x3040..=0x309F => b"Hira",
        0x30A0..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => b"Kana",
        0x2E80..=0x2FDF | 0x3000..=0x303F | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFF65 => b"Hani",
        0xAC00..=0xD7AF | 0x1100..=0x11FF | 0x3130..=0x318F => b"Hang",
        0x0370..=0x03FF => b"Grek",
        0x0400..=0x052F => b"Cyrl",
        0x0590..=0x05FF => b"Hebr",
        0x0600..=0x06FF | 0x0750..=0x077F => b"Arab",
        0x0900..=0x097F => b"Deva",
        0x0E00..=0x0E7F => b"Thai",
        0x1400..=0x167F => b"Cans",
        _ => b"Latn",
    };
    Script::from_bytes(*s)
}

/// The fonts in a directory, in their files' name order: the first the
/// interface's face, all of them fallbacks for what it lacks.
fn register_directory(collection: &mut Collection, dir: &std::path::Path) {
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| ["ttf", "otf", "ttc", "otc"].iter().any(|x| e.eq_ignore_ascii_case(x))))
        .collect();
    paths.sort();
    let mut families = Vec::new();
    for path in paths {
        let Ok(data) = std::fs::read(&path) else { continue };
        for (id, _) in collection.register_fonts(fontique::Blob::from(data), None) {
            if !families.contains(&id) {
                families.push(id);
            }
        }
    }
    eprintln!("ui: {} font families from {}", families.len(), dir.display());
    for generic in [GenericFamily::SystemUi, GenericFamily::SansSerif] {
        collection.set_generic_families(generic, families.iter().copied());
    }
}

/// Shaped runs kept a while, by text, size, weight and figures.
type ShapeKey = (String, u32, Weight, bool);

pub struct Fonts {
    collection: Collection,
    sources: SourceCache,
    faces: Vec<Face>,
    /// Faces by font (blob, index) and weight.
    by_font: HashMap<(u64, u32, Weight), usize>,
    /// The interface face for each weight.
    primary: HashMap<Weight, Option<usize>>,
    /// Which face draws a character, at a weight.
    for_char: HashMap<(char, Weight), usize>,
    /// Stretches' fallback faces, where one has all their characters.
    for_word: HashMap<(String, Weight), Option<usize>>,
    pub atlas: Atlas,
    shaped: HashMap<ShapeKey, (Run, u64)>,
    frame: u64,
}

impl Fonts {
    pub fn load() -> Self {
        // Fonts from a directory where ANNAIKI_FONTS names one, and on QNX,
        // which has no font service, from `fonts` beside the program.
        let dir = std::env::var_os("ANNAIKI_FONTS").map(std::path::PathBuf::from).or_else(|| {
            cfg!(target_os = "qnx").then(|| Some(std::env::current_exe().ok()?.parent()?.join("fonts"))).flatten()
        });
        let mut collection = Collection::new(CollectionOptions { shared: false, system_fonts: dir.is_none() });
        if let Some(dir) = dir {
            register_directory(&mut collection, &dir);
        }
        Fonts {
            collection,
            sources: SourceCache::default(),
            faces: Vec::new(),
            by_font: HashMap::new(),
            primary: HashMap::new(),
            for_char: HashMap::new(),
            for_word: HashMap::new(),
            atlas: Atlas::new(2048),
            shaped: HashMap::new(),
            frame: 0,
        }
    }

    /// A font at a weight, as a face, made the first time.
    fn face(&mut self, blob: fontique::Blob<u8>, index: u32, weight: Weight) -> Option<usize> {
        let key = (blob.id(), index, weight);
        if let Some(&f) = self.by_font.get(&key) {
            return Some(f);
        }
        let font = FontRef::from_index(blob.as_ref(), index).ok()?;
        let shaping = ShaperData::new(&font);
        let instance = ShaperInstance::from_variations(&font, [harfrust::Variation { tag: Tag::new(b"wght"), value: weight.value() }]);
        let location = font.axes().location([("wght", weight.value())]);
        let metrics = font.metrics(Size::unscaled(), &location);
        let upem = metrics.units_per_em as f32;
        let (ascent, descent) = (metrics.ascent / upem, -metrics.descent / upem);
        let i = self.faces.len();
        self.faces.push(Face { blob, index, shaping, instance, location, upem, ascent, descent });
        self.by_font.insert(key, i);
        Some(i)
    }

    fn attributes(weight: Weight) -> Attributes {
        Attributes::new(FontWidth::NORMAL, FontStyle::Normal, FontWeight::new(weight.value()))
    }

    /// The interface face for a weight: the system's UI face, else its sans.
    fn primary(&mut self, weight: Weight) -> Option<usize> {
        if let Some(&f) = self.primary.get(&weight) {
            return f;
        }
        let found = {
            let mut q = self.collection.query(&mut self.sources);
            q.set_families([QueryFamily::Generic(GenericFamily::SystemUi), QueryFamily::Generic(GenericFamily::SansSerif)]);
            q.set_attributes(Self::attributes(weight));
            q.first_available_font()
        };
        let f = found.and_then(|font| self.face(font.blob, font.index, weight));
        if f.is_none() {
            eprintln!("ui: no system font found; text won't show");
        }
        self.primary.insert(weight, f);
        f
    }

    /// The fallback face for a stretch of text's script having all its
    /// characters, if one does.
    fn face_covering(&mut self, word: &str, weight: Weight) -> Option<usize> {
        let first = word.chars().next()?;
        if word.chars().nth(1).is_none() {
            return self.face_of(first, weight);
        }
        if let Some(&f) = self.for_word.get(&(word.to_owned(), weight)) {
            return f;
        }
        let mut found = None;
        {
            let mut q = self.collection.query(&mut self.sources);
            q.set_families([QueryFamily::Generic(GenericFamily::SansSerif)]);
            q.set_attributes(Self::attributes(weight));
            q.set_fallbacks(FallbackKey::new(script_of(first), None));
            q.matches_with(|font| {
                if font.charmap().is_some_and(|m| word.chars().all(|c| m.map(c).is_some())) {
                    found = Some((font.blob.clone(), font.index));
                    QueryStatus::Stop
                } else {
                    QueryStatus::Continue
                }
            });
        }
        let f = found.and_then(|(blob, index)| self.face(blob, index, weight));
        self.for_word.insert((word.to_owned(), weight), f);
        f
    }

    /// Which face draws a character: the interface face if it has it, else
    /// the system's fallback for its script that does.
    fn face_of(&mut self, c: char, weight: Weight) -> Option<usize> {
        let primary = self.primary(weight)?;
        if c.is_whitespace() || c.is_control() || self.faces[primary].has(c) {
            return Some(primary);
        }
        if let Some(&f) = self.for_char.get(&(c, weight)) {
            return Some(f);
        }
        let mut found = None;
        {
            let mut q = self.collection.query(&mut self.sources);
            q.set_families([QueryFamily::Generic(GenericFamily::SansSerif)]);
            q.set_attributes(Self::attributes(weight));
            // Han characters as Japan writes them.
            let script = script_of(c);
            let ja = fontique::Language::parse("ja").ok();
            let locale = if matches!(&script.to_bytes(), b"Hani" | b"Hira" | b"Kana") { ja.as_ref() } else { None };
            q.set_fallbacks(FallbackKey::new(script, locale));
            q.matches_with(|font| {
                if font.charmap().is_some_and(|m| m.map(c).is_some()) {
                    found = Some((font.blob.clone(), font.index));
                    QueryStatus::Stop
                } else {
                    QueryStatus::Continue
                }
            });
        }
        let f = match found {
            Some((blob, index)) => self.face(blob, index, weight).unwrap_or(primary),
            None => primary,
        };
        self.for_char.insert((c, weight), f);
        Some(f)
    }

    /// Forget shaped runs not asked for in a while.
    pub fn end_frame(&mut self) {
        self.frame += 1;
        if self.frame.is_multiple_of(120) {
            let now = self.frame;
            self.shaped.retain(|_, v| now - v.1 < 240);
        }
    }

    /// Shape `text` at `size` px; `tabular`: figures of one width, for
    /// numbers that change in place (times, distances).
    pub fn shape(&mut self, text: &str, size: f32, weight: Weight, tabular: bool) -> Run {
        let key = (text.to_owned(), size.to_bits(), weight, tabular);
        if let Some(e) = self.shaped.get_mut(&key) {
            e.1 = self.frame;
            return e.0.clone();
        }
        let run = self.shape_new(text, size, weight, tabular);
        self.shaped.insert(key, (run.clone(), self.frame));
        run
    }

    fn shape_new(&mut self, text: &str, size: f32, weight: Weight, tabular: bool) -> Run {
        let mut run = Run { size, ..Default::default() };
        let Some(primary) = self.primary(weight) else { return run };
        run.ascent = self.faces[primary].ascent * size;
        run.descent = self.faces[primary].descent * size;
        // Runs of one face each; spaces go with what's before them, and a
        // character the fallback face before it has stays in it, so a word
        // isn't split between fonts.
        let mut pieces: Vec<(usize, usize, usize)> = Vec::new();
        for (i, c) in text.char_indices() {
            let f = match pieces.last() {
                Some(p) if c.is_whitespace() || p.0 != primary && self.faces[p.0].has(c) => p.0,
                _ if c.is_whitespace() => primary,
                _ if self.faces[primary].has(c) => primary,
                // A fallback face for the whole stretch the primary lacks,
                // for harfrust to shape it as one.
                _ => {
                    let word: String = text[i..].chars().take_while(|&w| w.is_whitespace() || !self.faces[primary].has(w)).collect();
                    let word = word.trim_end();
                    self.face_covering(word, weight).or_else(|| self.face_of(c, weight)).unwrap_or(primary)
                }
            };
            match pieces.last_mut() {
                Some(p) if p.0 == f => p.2 = i + c.len_utf8(),
                _ => pieces.push((f, i, i + c.len_utf8())),
            }
        }
        let features: Vec<Feature> = if tabular { vec![Feature::new(Tag::new(b"tnum"), 1, ..)] } else { Vec::new() };
        let mut x = 0.0f32;
        for (f, a, b) in pieces {
            let face = &self.faces[f];
            let Some(font) = face.font() else { continue };
            let shaper = face.shaping.shaper(&font).instance(Some(&face.instance)).build();
            let mut buffer = UnicodeBuffer::new();
            buffer.push_str(&text[a..b]);
            buffer.guess_segment_properties();
            let out = shaper.shape(buffer, harfrust::ShapeOptions::new().features(&features));
            let scale = size / face.upem;
            for (info, pos) in out.glyph_infos().iter().zip(out.glyph_positions()) {
                run.glyphs.push(Placed {
                    face: f as u16,
                    id: info.glyph_id as u16,
                    x: x + pos.x_offset as f32 * scale,
                    y: -pos.y_offset as f32 * scale,
                    cluster: (a + info.cluster as usize) as u32,
                });
                x += pos.x_advance as f32 * scale;
            }
            run.ascent = run.ascent.max(face.ascent * size);
            run.descent = run.descent.max(face.descent * size);
        }
        run.width = x;
        run
    }

    /// A glyph's slot, drawn at `size` and a pen `sub` quarters of a pixel
    /// right of a whole one.
    pub fn glyph(&mut self, face: u16, id: u16, size: f32, sub: u8) -> Option<Slot> {
        let faces = &self.faces;
        self.atlas.get((face, id, (size * 4.0).round() as u16, sub), || {
            let f = faces.get(face as usize)?;
            let font = f.font()?;
            let outlines = font.outline_glyphs();
            let glyph = outlines.get(GlyphId::new(id as u32))?;
            let mut rec = Recorder::default();
            glyph.draw(DrawSettings::unhinted(Size::new(size), &f.location), &mut rec).ok()?;
            if rec.ops.is_empty() {
                return None;
            }
            let dx = sub as f32 * 0.25;
            let x0 = (rec.lo[0] + dx).floor() - 1.0;
            let x1 = (rec.hi[0] + dx).ceil() + 1.0;
            let y0 = (-rec.hi[1]).floor() - 1.0;
            let y1 = (-rec.lo[1]).ceil() + 1.0;
            let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
            if w == 0 || h == 0 || w > 512 || h > 512 {
                return None;
            }
            let mut r = ab_glyph_rasterizer::Rasterizer::new(w as usize, h as usize);
            rasterize(&rec, &mut r, dx - x0, -y0);
            let mut coverage = vec![0u8; (w * h) as usize];
            r.for_each_pixel(|i, a| coverage[i] = (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            Some((w, h, x0, y0, coverage))
        })
    }

    /// A drawing's slot, `size` px square with a pixel's margin, its
    /// coverage from `draw`; kept by `key`.
    pub fn drawing(&mut self, key: u64, size: u32, draw: impl FnOnce() -> Vec<u8>) -> Option<Slot> {
        self.atlas.get((DRAWING_FACE, key as u16, (key >> 16) as u16, (key >> 32) as u8), || {
            let s = size + 2;
            Some((s, s, -1.0, -1.0, draw()))
        })
    }

    /// An icon's slot at `size` px square, drawn by `paint`.
    pub fn icon(&mut self, id: u16, size: f32, paint: impl FnOnce(&mut ab_glyph_rasterizer::Rasterizer, f32)) -> Option<Slot> {
        self.atlas.get((ICON_FACE, id, (size * 4.0).round() as u16, 0), || {
            let s = size.ceil() as u32 + 2;
            let mut r = ab_glyph_rasterizer::Rasterizer::new(s as usize, s as usize);
            paint(&mut r, size / 24.0);
            let mut coverage = vec![0u8; (s * s) as usize];
            r.for_each_pixel(|i, a| coverage[i] = (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            Some((s, s, -1.0, -1.0, coverage))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_and_draws() {
        let mut f = Fonts::load();
        if f.primary(Weight::Regular).is_none() {
            return;
        }
        let run = f.shape("Grand River Ave", 16.0, Weight::Regular, false);
        assert_eq!(run.glyphs.len(), 15);
        assert!(run.width > 80.0 && run.width < 160.0, "{}", run.width);
        // Wider when bolder.
        assert!(f.shape("Grand River Ave", 16.0, Weight::Bold, false).width > run.width);
        let g = run.glyphs[0];
        let slot = f.glyph(g.face, g.id, 16.0, 0).expect("drawn");
        assert!(slot.w > 6 && slot.h > 8, "{slot:?}");
        // Caret positions follow the text.
        assert!(run.x_at(5) > run.x_at(1));
        assert_eq!(run.index_at(run.width + 5.0, 15), 15);
        // Japanese comes from a face that has it, where the system has one.
        let ja = f.shape("東京駅", 16.0, Weight::Regular, false);
        let found = ja.glyphs.iter().all(|g| g.id != 0);
        eprintln!("Japanese drawn: {found}");
    }
}
