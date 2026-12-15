//! Route shields and FHWA lettering at runtime.
//!
//! Everything comes out as atlas glyphs for the text pipeline: a shield is its
//! template's paint layers stacked at one position, then its number (and
//! county name) lettered in the series its sign drawing specifies, falling
//! back to narrower series, then a smaller size, when a legend is too long for
//! the sign.

use annaiki_format::archive::Archive;
use annaiki_format::signs::*;
use foldhash::HashMap;

/// The smallest a plaque's word is lettered whole, px of capital height.
const PLAQUE_WORD_PX: f32 = 7.0;

/// How many plain markers' heights a template is drawn: a plaqued one's
/// as its template says; a diamond, whose numerals sit between its
/// corners, taller for them to be as large as the other markers'
/// (Michigan's, 0.385 of its height to the state marker's 0.5), and so is
/// a marker whose numerals share it with a name and a status (Ontario's
/// municipal roads', 0.34); and Mexico's shields, whose numerals stand
/// under a band (0.3 of theirs).
fn stature(t: &ShieldTemplate) -> f32 {
    let plaqued = if t.stature == 0 { 1.0 } else { t.stature as f32 / 100.0 };
    plaqued
        * match t.kind {
            SHIELD_MI_TRUNKLINE | SHIELD_ON_MUNICIPAL => 1.3,
            SHIELD_MX_FEDERAL | SHIELD_MX_FEDERAL_TOLL | SHIELD_MX_STATE => 1.6,
            _ => 1.0,
        }
}

/// A glyph's ink as much of the whole as is set aside, either side, to
/// find its optical edges.
const OPTICAL: f32 = 0.05;

/// Each lettering glyph's optical edges, from its distance field in the
/// atlas: where, from either side, its ink first amounts to `OPTICAL` of
/// the whole, so a thin flag or serif counts for less than a stem, and a
/// round glyph's overshoot for nothing. Left and right of its pen, in em.
fn optical_edges(font: &annaiki_format::font::FontHeader, infos: &[annaiki_format::font::GlyphInfo], atlas: &[u8]) -> HashMap<u16, [f32; 2]> {
    let spread = font.spread;
    infos
        .iter()
        .filter(|g| (0x8000..0xF000).contains(&g.id))
        .filter_map(|g| {
            let [x0, y0, w, h] = g.rect.map(|v| v as usize);
            // Each column's coverage, from the field's distances.
            let columns: Vec<f32> = (0..w)
                .map(|x| {
                    (0..h)
                        .map(|y| {
                            let v = *atlas.get((y0 + y) * font.width as usize + x0 + x).unwrap_or(&0) as f32 / 255.0;
                            ((v - 0.5) * 2.0 * spread + 0.5).clamp(0.0, 1.0)
                        })
                        .sum()
                })
                .collect();
            let total: f32 = columns.iter().sum();
            if total <= 0.0 {
                return None;
            }
            // Where the running sum passes the share, between columns.
            let edge = |cols: &mut dyn Iterator<Item = f32>| {
                let mut sum = 0.0;
                for (i, c) in cols.enumerate() {
                    if sum + c >= OPTICAL * total {
                        return i as f32 + (OPTICAL * total - sum) / c.max(f32::EPSILON);
                    }
                    sum += c;
                }
                w as f32
            };
            let left = edge(&mut columns.iter().copied());
            let right = w as f32 - edge(&mut columns.iter().rev().copied());
            Some((g.id, [(g.offset[0] as f32 + left) / FHWA_EM_PX, (g.offset[0] as f32 + right) / FHWA_EM_PX]))
        })
        .collect()
}

/// One glyph to draw: atlas id, pen position (screen px), screen px per
/// atlas px, colour.
#[derive(Clone, Copy, Debug)]
pub struct SignGlyph {
    pub id: u16,
    pub pos: [f32; 2],
    pub scale: f32,
    pub color: u32,
    /// Outline colour and width in px, for a shape that must stand off the
    /// map; width 0 for none.
    pub halo: u32,
    pub halo_px: f32,
}

pub struct Signs {
    /// In order of kind and region, as drawn otherwise.
    templates: Vec<ShieldTemplate>,
    /// Each template's region ("TX", "TX:FM", zero padded), all zero in
    /// archives from before regions.
    regions: Vec<[u8; 16]>,
    /// Each template's status legend, under its number (series 0xFF for
    /// none, and in archives from before them).
    statuses: Vec<LegendBox>,
    /// Each template's family's (its kind and region's) numerals for the
    /// fewest digits and tallest member, in plain markers' heights.
    family: Vec<(f32, f32)>,
    layers: Vec<ShieldLayer>,
    series: HashMap<u8, FhwaSeries>,
    glyphs: HashMap<(u8, char), (u16, f32)>,
    /// Each lettering glyph's optical edges, left and right of its pen, in
    /// em (see `optical_edges`).
    ink: HashMap<u16, [f32; 2]>,
}

impl Signs {
    pub fn load(archive: &Archive) -> Self {
        let get = |name: &str| archive.section(name);
        let templates: Vec<ShieldTemplate> = bytemuck::pod_collect_to_vec(get("shields"));
        let mut regions: Vec<[u8; 16]> = bytemuck::pod_collect_to_vec(get("shieldrg"));
        regions.resize(templates.len(), [0; 16]);
        let mut statuses: Vec<LegendBox> = bytemuck::pod_collect_to_vec(get("shieldst"));
        statuses.resize(templates.len(), LegendBox { series: 0xFF, ..Default::default() });
        let mut order: Vec<usize> = (0..templates.len()).collect();
        order.sort_by_key(|&i| (templates[i].kind, regions[i]));
        let templates: Vec<ShieldTemplate> = order.iter().map(|&i| templates[i]).collect();
        let regions: Vec<[u8; 16]> = order.iter().map(|&i| regions[i]).collect();
        let statuses = order.iter().map(|&i| statuses[i]).collect();
        let mut family = vec![(0.0, 0.0); templates.len()];
        let mut start = 0;
        for i in 1..=templates.len() {
            if i < templates.len() && (templates[i].kind, regions[i]) == (templates[start].kind, regions[start]) {
                continue;
            }
            let run = start..i;
            let fewest = run.clone().map(|j| &templates[j]).min_by_key(|t| t.digits).map_or(0.0, |t| t.number.cap * stature(t));
            let tall = run.clone().map(|j| stature(&templates[j])).fold(0.0f32, f32::max);
            family[run].fill((fewest, tall));
            start = i;
        }
        let layers: Vec<ShieldLayer> = bytemuck::pod_collect_to_vec(get("layers"));
        let series = bytemuck::pod_collect_to_vec::<u8, FhwaSeries>(get("fhwa")).into_iter().map(|s| (s.series, s)).collect();
        let glyphs: HashMap<(u8, char), (u16, f32)> = bytemuck::pod_collect_to_vec::<u8, FhwaGlyph>(get("fglyphs"))
            .into_iter()
            .filter_map(|g| Some(((g.series, char::from_u32(g.ch)?), (g.glyph, g.advance))))
            .collect();
        let font = get("font").get(..size_of::<annaiki_format::font::FontHeader>()).map(bytemuck::pod_read_unaligned::<annaiki_format::font::FontHeader>);
        let ink = font.map(|f| optical_edges(&f, &bytemuck::pod_collect_to_vec(get("glyphs")), get("atlas"))).unwrap_or_default();
        Signs { templates, regions, statuses, family, layers, series, glyphs, ink }
    }

    /// The template for a route: its kind, drawn wide enough for its number.
    fn template(&self, route: &Route) -> Option<&ShieldTemplate> {
        self.template_index(route).map(|i| &self.templates[i])
    }

    /// Which template a route's marker is drawn from, for the functions
    /// taking one (`template_size`, `shield_from`).
    pub fn template_index(&self, route: &Route) -> Option<usize> {
        // Its region's own marker for its system ("TX:FM"), its region's
        // ("TX"), its kind's, or the generic one where there's none.
        let padded = |s: &str| {
            let mut r = [0u8; 16];
            r[..s.len().min(16)].copy_from_slice(&s.as_bytes()[..s.len().min(16)]);
            r
        };
        let region = annaiki_format::signs::marker_region(route);
        // The templates of a kind and region: a run of them, in order.
        let of = |kind: u8, region: [u8; 16]| -> std::ops::Range<usize> {
            let bound = |past: bool| {
                let (mut lo, mut hi) = (0, self.templates.len());
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let at = (self.templates[mid].kind, self.regions[mid]);
                    if at < (kind, region) || past && at == (kind, region) { lo = mid + 1 } else { hi = mid }
                }
                lo
            };
            bound(false)..bound(true)
        };
        let mut all = of(route.kind, padded(region));
        if all.is_empty() && region.contains(':') {
            all = of(route.kind, padded(region.split(':').next().unwrap_or("")));
        }
        if all.is_empty() {
            all = of(route.kind, [0; 16]);
        }
        if all.is_empty() {
            all = of(fallback_kind(route.kind), [0; 16]);
        }
        // The narrowest drawn for as many digits, else the widest.
        let n = route.number.chars().count() as u8;
        all.clone().filter(|&i| self.templates[i].digits >= n).min_by_key(|&i| self.templates[i].digits).or_else(|| all.max_by_key(|&i| self.templates[i].digits))
    }

    /// Every template the archive holds: its kind, region and most digits.
    pub fn templates(&self) -> Vec<(u8, String, u8)> {
        self.templates
            .iter()
            .zip(&self.regions)
            .map(|(t, r)| (t.kind, String::from_utf8_lossy(r).trim_end_matches('\0').to_owned(), t.digits))
            .collect()
    }

    /// Whether the archive letters in a face (or series).
    pub fn has_face(&self, series: u8) -> bool {
        self.series.contains_key(&series)
    }

    /// Whether a face has a character.
    pub fn has(&self, series: u8, c: char) -> bool {
        self.glyphs.contains_key(&(series, c))
    }

    /// Whether a series letters a character, itself or from the face it
    /// falls back to.
    pub fn letters(&self, series: u8, c: char) -> bool {
        self.has(series, c) || self.fallback(series, c, 1.0).is_some()
    }

    /// A face's metrics.
    pub fn metrics(&self, series: u8) -> Option<&FhwaSeries> {
        self.series.get(&series)
    }

    /// How tall a shield is drawn for a height: a plaqued one, taller.
    pub fn shield_height(&self, route: &Route, height: f32) -> f32 {
        self.template(route).map_or(height, |t| height * stature(t))
    }

    /// A shield's width for a height.
    pub fn shield_width(&self, route: &Route, height: f32) -> f32 {
        self.template(route).map_or(0.0, |t| t.aspect * height * stature(t))
    }

    /// The height to draw a marker at for its family's numerals for the
    /// fewest digits to be `numerals` px, at most `ceiling` px as a plain
    /// marker, but its numerals at least `least` px, and its tallest member
    /// at most `room` px whatever its numerals (Brazil's federal shield,
    /// lettered a sixth of its height); `h` for one without numerals. A
    /// family (two- and three-digit interstates, the UK's A roads) stands
    /// one height, and kinds' numerals read alike.
    pub fn fitted(&self, template: Option<usize>, h: f32, numerals: f32, ceiling: f32, room: f32, least: f32) -> f32 {
        let Some(&(fewest, tall)) = template.and_then(|i| self.family.get(i)) else { return h };
        let h = if fewest > 0.0 { (numerals / fewest).min(ceiling).max(least / fewest) } else { h };
        h.min(room / tall)
    }

    /// A shield's width and height as drawn for a height, from its
    /// template, if it has one.
    pub fn template_size(&self, template: Option<usize>, height: f32) -> [f32; 2] {
        template.map(|i| &self.templates[i]).map_or([0.0, height], |t| [t.aspect * height * stature(t), height * stature(t)])
    }

    /// Where a series lacks a letter (Ł, Đ, ş), the face it's taken from,
    /// and that face's em for the series' capital height.
    fn fallback(&self, series: u8, c: char, cap: f32) -> Option<(u8, f32)> {
        if series >= FACE_JP_ROUNDED && series != FACE_CONDENSED && series != FACE_GEORGIAN {
            return None;
        }
        let face = [FACE_CONDENSED, FACE_GEORGIAN].into_iter().find(|&f| self.glyphs.contains_key(&(f, c)))?;
        Some((face, cap / self.series.get(&face)?.cap_height))
    }

    /// Where a series lacks a Han character (a branch route's 甲 in
    /// "113甲", a township's 竹 in "竹22"), the CJK face it's taken from, its
    /// em as tall as the series' capitals, centred on their middle line:
    /// the face, its em, and how far above the baseline its own goes.
    fn han(&self, c: char, cap: f32) -> Option<(u8, f32, f32)> {
        let face = [FACE_TC_GOTHIC, FACE_SC_GOTHIC, FACE_KR_GOTHIC, FACE_JP_GOTHIC].into_iter().find(|&f| self.glyphs.contains_key(&(f, c)))?;
        let em = cap / self.series.get(&face)?.cap_height;
        // The em square's baseline 0.12 above its foot.
        Some((face, em, cap * 0.5 - 0.38 * em))
    }

    /// A character a series lacks, from the face it falls back to: its
    /// glyph and advance, that face's em, and its rise above the baseline.
    fn lent(&self, series: u8, c: char, cap: f32) -> Option<((u16, f32), f32, f32, u8)> {
        let (face, em, rise) = match self.fallback(series, c, cap) {
            Some((f, em)) => (f, em, 0.0),
            None if series < FACE_JP_ROUNDED || series == FACE_CONDENSED => self.han(c, cap)?,
            None => return None,
        };
        Some((*self.glyphs.get(&(face, c))?, em, rise, face))
    }

    /// A word space after a letter lent from `lender` (its face and em),
    /// as that face spaces its words, not the series.
    fn lenders_space(&self, c: char, lender: Option<(u8, f32)>) -> Option<f32> {
        let (face, em) = lender.filter(|_| c == ' ')?;
        Some(self.glyphs.get(&(face, ' '))?.1 * em)
    }

    /// Width of `text` in a series at a capital height, in px.
    pub fn measure(&self, series: u8, text: &str, cap: f32) -> f32 {
        let Some(s) = self.series.get(&series) else { return 0.0 };
        let em = cap / s.cap_height;
        let mut lender = None;
        text.chars()
            .map(|c| match self.glyphs.get(&(series, c)) {
                Some(g) => self.lenders_space(c, lender.take()).unwrap_or(g.1 * em),
                None => self.lent(series, c, cap).map_or(0.3 * em, |(g, fem, _, face)| {
                    lender = Some((face, fem));
                    g.1 * fem
                }),
            })
            .sum::<f32>()
    }

    /// Where `text` starts and ends to the eye in a series at a capital
    /// height, px from its pen: its first glyph's left optical edge and its
    /// last's right; its advances where a glyph's edges aren't known.
    pub fn ink(&self, series: u8, text: &str, cap: f32) -> [f32; 2] {
        let width = self.measure(series, text, cap);
        let Some(s) = self.series.get(&series) else { return [0.0, width] };
        let em = cap / s.cap_height;
        // A glyph's edges and advance, px, in the series or lent.
        let edges = |c: char| match self.glyphs.get(&(series, c)) {
            Some(g) => self.ink.get(&g.0).map(|i| (i.map(|v| v * em), g.1 * em)),
            None => self.lent(series, c, cap).and_then(|(g, fem, _, _)| self.ink.get(&g.0).map(|i| (i.map(|v| v * fem), g.1 * fem))),
        };
        let (Some(first), Some(last)) = (text.chars().next(), text.chars().last()) else { return [0.0, width] };
        let left = edges(first).map_or(0.0, |(i, _)| i[0]);
        let right = edges(last).map_or(width, |(i, advance)| width - advance + i[1]);
        [left, right]
    }

    /// Letter `text` from `pen` (left end of the baseline) at a capital
    /// height; returns its width.
    pub fn text(&self, series: u8, text: &str, pen: [f32; 2], cap: f32, color: u32, out: &mut Vec<SignGlyph>) -> f32 {
        let Some(s) = self.series.get(&series) else { return 0.0 };
        let em = cap / s.cap_height;
        let scale = em / FHWA_EM_PX;
        let mut x = pen[0];
        let mut lender = None;
        for c in text.chars() {
            let Some(&(id, advance)) = self.glyphs.get(&(series, c)) else {
                match self.lent(series, c, cap) {
                    Some(((id, advance), fem, rise, face)) => {
                        out.push(SignGlyph { id, pos: [x, pen[1] - rise], scale: fem / FHWA_EM_PX, color, halo: 0, halo_px: 0.0 });
                        x += advance * fem;
                        lender = Some((face, fem));
                    }
                    None => x += 0.3 * em,
                }
                continue;
            };
            if c != ' ' {
                out.push(SignGlyph { id, pos: [x, pen[1]], scale, color, halo: 0, halo_px: 0.0 });
            }
            x += self.lenders_space(c, lender.take()).unwrap_or(advance * em);
        }
        x - pen[0]
    }

    /// Letter a legend into its box on a sign whose top left is `origin` and
    /// height `h`: the specified series if it fits, else narrower ones, else
    /// smaller.
    fn legend(&self, b: &LegendBox, text: &str, origin: [f32; 2], h: f32, out: &mut Vec<SignGlyph>) {
        let text = text.get(text.char_indices().nth(b.skip as usize).map_or(text.len(), |c| c.0)..).unwrap_or("");
        if b.series == 0xFF || text.is_empty() {
            return;
        }
        let mut cap = b.cap * h;
        let max = b.max_width * h;
        let mut series = b.series;
        let mut width = self.measure(series, text, cap);
        for narrower in (SERIES_B..b.series).rev() {
            if width <= max {
                break;
            }
            series = narrower;
            width = self.measure(series, text, cap);
        }
        // Shrunk to fit, it keeps the box's middle line, not its baseline.
        let mut baseline = b.baseline * h;
        if width > max {
            let shrunk = cap * max / width;
            baseline -= (cap - shrunk) * 0.5;
            cap = shrunk;
        }
        // Centred to the eye, as the MUTCD centres figures, not by their
        // advances: a "1" stands right of its flag.
        let [left, right] = self.ink(series, text, cap);
        let pen = [origin[0] + b.center_x * h - (left + right) * 0.5, origin[1] + baseline];
        self.text(series, text, pen, cap, b.color, out);
    }

    /// A lane-use arrow in a square box of side `size` from `top_left`.
    pub fn arrow(&self, kind: u8, top_left: [f32; 2], size: f32, color: u32, out: &mut Vec<SignGlyph>) {
        out.push(SignGlyph { id: arrow_glyph_id(kind), pos: top_left, scale: size / SHIELD_PX, color, halo: 0, halo_px: 0.0 });
    }

    /// The capital height of a shield's number, in its heights.
    pub fn number_cap(&self, route: &Route) -> Option<f32> {
        self.template(route).map(|t| t.number.cap).filter(|&c| c > 0.0)
    }

    /// Draw a route's shield of height `h` centred at `center`; returns its
    /// width.
    pub fn shield(&self, route: &Route, center: [f32; 2], h: f32, out: &mut Vec<SignGlyph>) -> f32 {
        self.shield_from(self.template_index(route), route, center, h, out)
    }

    /// As `shield`, from its template (see `template_index`).
    pub fn shield_from(&self, template: Option<usize>, route: &Route, center: [f32; 2], h: f32, out: &mut Vec<SignGlyph>) -> f32 {
        // The sign's edge is a hairline at map sizes; outline its
        // silhouette instead, so white signs stand off a light map.
        self.outlined_from(template, route, center, h, (0x8C20_1F23, (h / 20.0).clamp(0.8, 1.5)), out)
    }

    /// As `shield`, its silhouette outlined in a colour and width (px).
    pub fn outlined(&self, route: &Route, center: [f32; 2], h: f32, outline: (u32, f32), out: &mut Vec<SignGlyph>) -> f32 {
        self.outlined_from(self.template_index(route), route, center, h, outline, out)
    }

    fn outlined_from(&self, template: Option<usize>, route: &Route, center: [f32; 2], h: f32, outline: (u32, f32), out: &mut Vec<SignGlyph>) -> f32 {
        let Some(index) = template else { return 0.0 };
        let t = &self.templates[index];
        // A marker under a plaque, its marker as tall as a plain one.
        let h = h * stature(t);
        let w = t.aspect * h;
        let origin = [center[0] - w * 0.5, center[1] - h * 0.5];
        let scale = h / SHIELD_PX;
        for (i, l) in self.layers[t.layer_first as usize..(t.layer_first + t.layer_count) as usize].iter().enumerate() {
            let (halo, halo_px) = if i == 0 { outline } else { (0, 0.0) };
            out.push(SignGlyph { id: l.glyph, pos: origin, scale, color: l.color, halo, halo_px });
        }
        self.legend(&t.number, &route.number, origin, h, out);
        if t.kind == SHIELD_US_BUSINESS {
            // Its plaque's word, as the MUTCD abbreviates it where it's too
            // small to read whole, larger on the same middle line.
            let b = &t.name;
            if b.cap * h >= PLAQUE_WORD_PX {
                self.legend(b, "BUSINESS", origin, h, out);
            } else {
                let cap = b.cap * 1.7;
                let small = LegendBox { cap, baseline: b.baseline + (cap - b.cap) * 0.5, ..*b };
                self.legend(&small, "BUS", origin, h, out);
            }
        } else if t.kind == SHIELD_ON_TOLL {
            self.legend(&t.name, "TOLL", origin, h, out);
        } else if t.kind == SHIELD_ON_MUNICIPAL {
            // Its jurisdiction's name and status, where they're large
            // enough to read; the number alone smaller.
            let (name, status) = route.county.split_once('\t').unwrap_or((&route.county, ""));
            if t.name.cap * h >= PLAQUE_WORD_PX * 0.7 {
                self.legend(&t.name, name, origin, h, out);
                self.legend(&self.statuses[index], status, origin, h, out);
            }
        } else if t.kind == SHIELD_COUNTRY {
            // The word its class letters, after its class.
            self.legend(&t.name, route.county.split_once('\t').map_or("", |w| w.1), origin, h, out);
        } else {
            self.legend(&t.name, &route.county, origin, h, out);
        }
        w
    }
}


