//! Painting the interface: boxes, shadows, text and icons into a list of
//! instances, in screen pixels, clipped.

use super::font::{Fonts, Run, Weight};
use super::icons::{self, Icon};
use super::render::*;
use super::Palette;
use crate::style::{self, Look};

/// A colour as 0xRRGGBBAA, packed for the shader (red in the low byte).
pub fn rgba(c: u32) -> u32 {
    (c >> 24) | ((c >> 16) & 0xFF) << 8 | ((c >> 8) & 0xFF) << 16 | (c & 0xFF) << 24
}

/// `c` (0xRRGGBBAA) lit `k` times as brightly.
pub fn lit(c: u32, k: f32) -> u32 {
    if k == 1.0 {
        return c;
    }
    let f = |s: u32| ((c >> s) & 255) as f32 / 255.0;
    let [r, g, b, _] = style::illuminate([f(24), f(16), f(8), 1.0], k);
    let u = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    u(r) << 24 | u(g) << 16 | u(b) << 8 | (c & 255)
}

/// `c` (0xRRGGBBAA) with its alpha scaled by `a`.
pub fn fade(c: u32, a: f32) -> u32 {
    (c & 0xFFFF_FF00) | (((c & 0xFF) as f32 * a.clamp(0.0, 1.0)).round() as u32)
}

pub struct Painter<'f> {
    pub fonts: &'f mut Fonts,
    pub out: Vec<UiInstance>,
    /// Physical px, as the shader compares them.
    clips: Vec<[f32; 4]>,
    /// Physical px per logical px.
    pub r: f32,
    /// Everything painted is faded by this (for things easing in and out).
    pub alpha: f32,
    pub pal: Palette,
    /// When kept, each run of text drawn, clipped or not: x, baseline and
    /// width, logical px.
    pub texts: Option<Vec<(String, [f32; 3])>>,
}

impl<'f> Painter<'f> {
    pub fn new(fonts: &'f mut Fonts, viewport: [f32; 2], r: f32) -> Self {
        Painter { fonts, out: Vec::with_capacity(4096), clips: vec![[0.0, 0.0, viewport[0], viewport[1]]], r, alpha: 1.0, pal: Palette::at(Look::DAY), texts: None }
    }

    fn clip(&self) -> [f32; 4] {
        *self.clips.last().unwrap()
    }

    /// Clip what's painted after to `c` (logical px) within the current clip.
    pub fn push_clip(&mut self, c: [f32; 4]) {
        let (p, c) = (self.clip(), c.map(|v| v * self.r));
        self.clips.push([c[0].max(p[0]), c[1].max(p[1]), c[2].min(p[2]), c[3].min(p[3])]);
    }

    pub fn pop_clip(&mut self) {
        if self.clips.len() > 1 {
            self.clips.pop();
        }
    }

    fn push(&mut self, mut i: UiInstance) {
        i.clip = self.clip();
        if self.alpha < 1.0 {
            i.color = rgba(fade(unpack(i.color), self.alpha));
            i.border_color = rgba(fade(unpack(i.border_color), self.alpha));
        }
        self.out.push(i);
    }

    /// A filled rounded box, logical px.
    pub fn rect(&mut self, rect: [f32; 4], radius: f32, fill: u32) {
        let r = self.r;
        self.push(UiInstance { rect: rect.map(|v| v * r), color: rgba(fill), radius: radius * r, kind: KIND_BOX, ..Default::default() });
    }

    /// A rounded box with a border inside its edge.
    pub fn bordered(&mut self, rect: [f32; 4], radius: f32, fill: u32, border: u32, width: f32) {
        let r = self.r;
        self.push(UiInstance {
            rect: rect.map(|v| v * r),
            color: rgba(fill),
            border_color: rgba(border),
            radius: radius * r,
            border: width * r,
            kind: KIND_BOX,
            ..Default::default()
        });
    }

    /// A box's soft shadow, `blur` px, moved down by `dy`.
    pub fn shadow(&mut self, rect: [f32; 4], radius: f32, blur: f32, dy: f32, color: u32) {
        let r = self.r;
        let rect = [rect[0], rect[1] + dy, rect[2], rect[3] + dy].map(|v| v * r);
        self.push(UiInstance { rect, aux: [blur * r, 0.0, 0.0, 0.0], color: rgba(color), radius: radius * r, kind: KIND_SHADOW, ..Default::default() });
    }

    /// A card: shadow and fill.
    pub fn card(&mut self, rect: [f32; 4], radius: f32, fill: u32) {
        self.shadow(rect, radius, 18.0, 6.0, 0x0F172A2E);
        self.shadow(rect, radius, 2.0, 1.0, 0x0F172A1A);
        self.rect(rect, radius, fill);
    }

    /// An arc of a circle centred at `c` (logical px), radians clockwise
    /// from east.
    pub fn arc(&mut self, c: [f32; 2], radius: f32, width: f32, from: f32, to: f32, color: u32) {
        let r = self.r;
        let rect = [c[0] - radius, c[1] - radius, c[0] + radius, c[1] + radius].map(|v| v * r);
        self.push(UiInstance { rect, aux: [from, to, 0.0, 0.0], color: rgba(color), border: width * r, kind: KIND_ARC, ..Default::default() });
    }

    /// Text shaped at `size` logical px.
    pub fn shape(&mut self, text: &str, size: f32, weight: Weight) -> Run {
        self.fonts.shape(text, size * self.r, weight, false)
    }

    /// Figures of one width, for numbers that change.
    pub fn shape_tabular(&mut self, text: &str, size: f32, weight: Weight) -> Run {
        self.fonts.shape(text, size * self.r, weight, true)
    }

    /// How wide text is, logical px.
    pub fn measure(&mut self, text: &str, size: f32, weight: Weight) -> f32 {
        self.shape(text, size, weight).width / self.r
    }

    /// Draw a shaped run with its pen at `x` on baseline `y` (logical px);
    /// returns its width (logical).
    pub fn run(&mut self, run: &Run, x: f32, y: f32, color: u32) -> f32 {
        let r = self.r;
        let (px, py) = (x * r, (y * r).round());
        for g in &run.glyphs {
            let gx = px + g.x;
            let whole = gx.floor();
            let sub = ((gx - whole) * 4.0).floor().clamp(0.0, 3.0) as u8;
            let Some(slot) = self.fonts.glyph(g.face, g.id, run.size, sub) else { continue };
            let x0 = whole + slot.left;
            let y0 = py + g.y.round() + slot.top;
            self.push(UiInstance {
                rect: [x0, y0, x0 + slot.w as f32, y0 + slot.h as f32],
                aux: [slot.x as f32, slot.y as f32, (slot.x + slot.w) as f32, (slot.y + slot.h) as f32],
                color: rgba(color),
                kind: KIND_GLYPH,
                ..Default::default()
            });
        }
        run.width / r
    }

    /// Keep `text` as drawn with its pen at `x` on baseline `y`, `width`
    /// wide, when texts are kept.
    pub fn note(&mut self, text: &str, x: f32, y: f32, width: f32) {
        if let Some(t) = &mut self.texts
            && self.alpha > 0.0
        {
            t.push((text.to_owned(), [x, y, width]));
        }
    }

    /// Text with its pen at `x` on baseline `y`; returns its width.
    pub fn text(&mut self, text: &str, x: f32, y: f32, size: f32, weight: Weight, color: u32) -> f32 {
        let run = self.shape(text, size, weight);
        let width = self.run(&run, x, y, color);
        self.note(text, x, y, width);
        width
    }

    /// Text cut to `width` with an ellipsis if it won't fit; returns the
    /// width drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn text_fit(&mut self, text: &str, x: f32, y: f32, size: f32, weight: Weight, color: u32, width: f32) -> f32 {
        let fitted = self.fit(text, size, weight, width);
        self.text(&fitted, x, y, size, weight, color)
    }

    /// `text`, or as much of it as fits in `width` with an ellipsis.
    pub fn fit(&mut self, text: &str, size: f32, weight: Weight, width: f32) -> String {
        if self.measure(text, size, weight) <= width {
            return text.to_owned();
        }
        let mut cut: Vec<char> = text.chars().collect();
        // Halve towards the longest that fits.
        let (mut lo, mut hi) = (0usize, cut.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let s: String = cut[..mid].iter().collect::<String>().trim_end().to_owned() + "…";
            if self.measure(&s, size, weight) <= width {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        cut.truncate(lo);
        cut.iter().collect::<String>().trim_end().to_owned() + "…"
    }

    /// An icon `size` logical px square centred at `c`.
    pub fn icon(&mut self, icon: Icon, c: [f32; 2], size: f32, color: u32) {
        self.drawn(icon as u16, c, size, color, |rz, s| icons::paint(icon, rz, s));
    }

    /// Half a compass needle, north or south, turned `angle` radians
    /// clockwise, `size` logical px square centred at `c`.
    pub fn needle(&mut self, c: [f32; 2], size: f32, angle: f32, north: bool, color: u32) {
        let degrees = angle.to_degrees().rem_euclid(360.0).round() as u16 % 360;
        let id = 0x4000 + north as u16 * 360 + degrees;
        self.drawn(id, c, size, color, |rz, s| icons::paint_needle(rz, s, (degrees as f32).to_radians(), north));
    }

    /// A roundabout's sign in `rect` (logical px, square): the way taken
    /// white, the rest of it faded.
    pub fn diagram(&mut self, rect: [f32; 4], sign: &super::diagram::Sign) {
        use std::hash::{Hash, Hasher};
        let r = self.r;
        let px = ((rect[2] - rect[0]) * r).round().max(4.0) as u32;
        let (all, taken) = super::diagram::shapes(sign);
        let light = self.pal.sign_light;
        for (layer, shapes, color) in [(0u8, all, lit(0xFFFFFF59, light)), (1, taken, lit(0xFFFFFFFF, light))] {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (layer, px, sign.exits, sign.taken, sign.clockwise, sign.island).hash(&mut h);
            sign.turns.iter().for_each(|t| t.to_bits().hash(&mut h));
            let Some(slot) = self.fonts.drawing(h.finish(), px, || super::diagram::coverage(&shapes, px)) else { continue };
            let (x0, y0) = ((rect[0] * r).round() + slot.left, (rect[1] * r).round() + slot.top);
            self.push(UiInstance {
                rect: [x0, y0, x0 + slot.w as f32, y0 + slot.h as f32],
                aux: [slot.x as f32, slot.y as f32, (slot.x + slot.w) as f32, (slot.y + slot.h) as f32],
                color: rgba(color),
                kind: KIND_GLYPH,
                ..Default::default()
            });
        }
    }

    /// A shape lying on the map, as the camera shows it: `outline`
    /// (buffer px, a polygon all of whose points its first sees), grown by
    /// `spread` px with round corners and softened by `blur` px. Kept in
    /// the atlas by how it looks, so a car followed draws it once.
    pub fn ground(&mut self, outline: &[[f32; 2]], spread: f32, blur: f32, color: u32) {
        use std::hash::{Hash, Hasher};
        if outline.len() < 3 {
            return;
        }
        let lo = outline.iter().fold([f32::MAX; 2], |a, p| [a[0].min(p[0]), a[1].min(p[1])]);
        let hi = outline.iter().fold([f32::MIN; 2], |a, p| [a[0].max(p[0]), a[1].max(p[1])]);
        let margin = spread + 2.0 * blur + 1.0;
        let (x0, y0) = ((lo[0] - margin).floor(), (lo[1] - margin).floor());
        let px = ((hi[0] - lo[0]).max(hi[1] - lo[1]) + 2.0 * margin + 1.0).ceil().clamp(4.0, 512.0) as u32;
        let k = 24.0 / px as f32;
        let pts: Vec<[f32; 2]> = outline.iter().map(|p| [(p[0] - x0) * k, (p[1] - y0) * k]).collect();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (0x0057_u16, px, (spread * 4.0).round() as i32, (blur * 4.0).round() as i32).hash(&mut h);
        pts.iter().for_each(|p| ((p[0] * 64.0 / k).round() as i32, (p[1] * 64.0 / k).round() as i32).hash(&mut h));
        let draw = || {
            let shapes = super::diagram::Shapes {
                half_width: spread * k,
                lines: if spread > 0.0 { vec![pts.iter().chain(pts.first()).copied().collect()] } else { Vec::new() },
                heads: (1..pts.len() - 1).map(|i| [pts[0], pts[i], pts[i + 1]]).collect(),
                discs: if spread > 0.0 { vec![(pts[0], spread * k)] } else { Vec::new() },
                bend: ([0.0; 2], 0.0),
            };
            let mut c = super::diagram::coverage(&shapes, px);
            if blur > 0.0 {
                let n = px as usize + 2;
                let radius = (blur * 0.5).round().max(1.0) as usize;
                for _ in 0..2 {
                    box_blur(&mut c, n, radius);
                }
            }
            c
        };
        let Some(slot) = self.fonts.drawing(h.finish(), px, draw) else { return };
        let (x0, y0) = (x0 + slot.left, y0 + slot.top);
        self.push(UiInstance {
            rect: [x0, y0, x0 + slot.w as f32, y0 + slot.h as f32],
            aux: [slot.x as f32, slot.y as f32, (slot.x + slot.w) as f32, (slot.y + slot.h) as f32],
            color: rgba(color),
            kind: KIND_GLYPH,
            ..Default::default()
        });
    }

    /// A shape drawn on the icons' 24 unit grid by `paint`, kept as `id`.
    fn drawn(&mut self, id: u16, c: [f32; 2], size: f32, color: u32, paint: impl FnOnce(&mut ab_glyph_rasterizer::Rasterizer, f32)) {
        let r = self.r;
        let px = (size * r).round();
        let Some(slot) = self.fonts.icon(id, px, paint) else { return };
        let x0 = (c[0] * r - px * 0.5).round() + slot.left;
        let y0 = (c[1] * r - px * 0.5).round() + slot.top;
        self.push(UiInstance {
            rect: [x0, y0, x0 + slot.w as f32, y0 + slot.h as f32],
            aux: [slot.x as f32, slot.y as f32, (slot.x + slot.w) as f32, (slot.y + slot.h) as f32],
            color: rgba(color),
            kind: KIND_GLYPH,
            ..Default::default()
        });
    }
}

/// A square coverage image of `n` px a side blurred across and down by a
/// box `radius` px either side.
fn box_blur(c: &mut [u8], n: usize, radius: usize) {
    let mut line = vec![0u32; n];
    for pass in 0..2 {
        for i in 0..n {
            let at = |j: usize| if pass == 0 { i * n + j } else { j * n + i };
            for (j, v) in line.iter_mut().enumerate() {
                *v = c[at(j)] as u32;
            }
            for j in 0..n {
                let (a, b) = (j.saturating_sub(radius), (j + radius).min(n - 1));
                let sum: u32 = line[a..=b].iter().sum();
                c[at(j)] = (sum / (2 * radius as u32 + 1)) as u8;
            }
        }
    }
}

/// The packed colour back to 0xRRGGBBAA.
fn unpack(c: u32) -> u32 {
    (c & 0xFF) << 24 | ((c >> 8) & 0xFF) << 16 | ((c >> 16) & 0xFF) << 8 | (c >> 24)
}
