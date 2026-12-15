//! Route shields and FHWA lettering, from the FHWA Standard Highway Signs
//! vectors and the Roadgeek 2014 UFO sources.
//!
//! A shield's vector is taken apart into paint layers, one per run of paths
//! sharing a colour, each stored in the glyph atlas as a distance field: the
//! renderer stacks them like glyphs, each in its colour. The vectors carry a
//! sample legend ("20", "STRAFFORD … 16"); those paths are left out, and their
//! boxes become where the real legend goes, set in the series the sign's
//! drawing specifies.

use std::path::Path;

/// One filled path of a sign vector, flattened, in sign units (y down,
/// origin top left, the sign's height = 1).
pub struct SvgPath {
    pub color: [u8; 3],
    pub segments: Vec<[f32; 4]>,
    pub bbox: [f32; 4],
    /// Filled even-odd (a border drawn with its hole), else nonzero.
    pub even_odd: bool,
}

/// The paths of a sign vector in paint order, and the sign's aspect
/// (width / height).
pub fn load_svg(path: &Path) -> (Vec<SvgPath>, f32) {
    let data = std::fs::read(path).expect("read sign vector");
    let tree = usvg::Tree::from_data(&data, &usvg::Options::default()).expect("parse sign vector");
    let size = tree.size();
    let scale = 1.0 / size.height();
    let mut out = Vec::new();
    collect(tree.root(), scale, &mut out);
    (out, size.width() / size.height())
}

fn collect(group: &usvg::Group, scale: f32, out: &mut Vec<SvgPath>) {
    for node in group.children() {
        match node {
            usvg::Node::Group(g) => collect(g, scale, out),
            usvg::Node::Path(p) => {
                let t = p.abs_transform();
                let map = |mut pt: usvg::tiny_skia_path::Point| {
                    t.map_point(&mut pt);
                    [pt.x * scale, pt.y * scale]
                };
                let mut push = |color: usvg::Color, data: &usvg::tiny_skia_path::Path, even_odd: bool| {
                    let segments = flatten_svg(data, &map);
                    if segments.is_empty() {
                        return;
                    }
                    let mut bbox = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
                    for s in &segments {
                        for k in [0, 2] {
                            bbox[0] = bbox[0].min(s[k]);
                            bbox[1] = bbox[1].min(s[k + 1]);
                            bbox[2] = bbox[2].max(s[k]);
                            bbox[3] = bbox[3].max(s[k + 1]);
                        }
                    }
                    out.push(SvgPath { color: [color.red, color.green, color.blue], segments, bbox, even_odd });
                };
                // Fill, then stroke over it, as SVG paints them: a stroke as
                // the outline it covers, so a border drawn as one is a shape.
                if let Some(fill) = p.fill()
                    && let usvg::Paint::Color(c) = fill.paint()
                {
                    push(*c, p.data(), fill.rule() == usvg::FillRule::EvenOdd);
                }
                if let Some(stroke) = p.stroke()
                    && let usvg::Paint::Color(c) = stroke.paint()
                    && let Some(outline) = p.data().stroke(&stroke.to_tiny_skia(), 1.0)
                {
                    push(*c, &outline, false);
                }
            }
            _ => {}
        }
    }
}

fn flatten_svg(
    path: &usvg::tiny_skia_path::Path,
    map: &dyn Fn(usvg::tiny_skia_path::Point) -> [f32; 2],
) -> Vec<[f32; 4]> {
    use usvg::tiny_skia_path::PathSegment::*;
    let mut segs = Vec::new();
    let (mut start, mut last) = ([0.0; 2], [0.0; 2]);
    let line = |segs: &mut Vec<[f32; 4]>, a: [f32; 2], b: [f32; 2]| segs.push([a[0], a[1], b[0], b[1]]);
    for seg in path.segments() {
        match seg {
            MoveTo(p) => {
                if last != start {
                    line(&mut segs, last, start);
                }
                start = map(p);
                last = start;
            }
            LineTo(p) => {
                let b = map(p);
                line(&mut segs, last, b);
                last = b;
            }
            QuadTo(c, p) => {
                let (c, b) = (map(c), map(p));
                let a = last;
                for i in 1..=8 {
                    let t = i as f32 / 8.0;
                    let u = 1.0 - t;
                    let q = [u * u * a[0] + 2.0 * u * t * c[0] + t * t * b[0], u * u * a[1] + 2.0 * u * t * c[1] + t * t * b[1]];
                    line(&mut segs, last, q);
                    last = q;
                }
            }
            CubicTo(c1, c2, p) => {
                let (c1, c2, b) = (map(c1), map(c2), map(p));
                let a = last;
                for i in 1..=12 {
                    let t = i as f32 / 12.0;
                    let u = 1.0 - t;
                    let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                    let q = [
                        w[0] * a[0] + w[1] * c1[0] + w[2] * c2[0] + w[3] * b[0],
                        w[0] * a[1] + w[1] * c1[1] + w[2] * c2[1] + w[3] * b[1],
                    ];
                    line(&mut segs, last, q);
                    last = q;
                }
            }
            Close => {
                if last != start {
                    line(&mut segs, last, start);
                }
                last = start;
            }
        }
    }
    if last != start {
        line(&mut segs, last, start);
    }
    segs
}

/// Print a sign vector's paths: colour and box in inches of sign height.
pub fn debug(path: &Path, height_inches: f32) {
    let (paths, aspect) = load_svg(path);
    println!("{}: aspect {aspect:.4}, {} paths", path.display(), paths.len());
    for (i, p) in paths.iter().enumerate() {
        let b = p.bbox.map(|v| v * height_inches);
        println!(
            "{i:3} #{:02x}{:02x}{:02x} x {:7.3}..{:7.3}  y {:7.3}..{:7.3}  ({:6.3} x {:6.3}) {} segs",
            p.color[0], p.color[1], p.color[2], b[0], b[2], b[1], b[3], b[2] - b[0], b[3] - b[1], p.segments.len()
        );
    }
}

use crate::text::{Field, segments_field};
use annaiki_format::signs::*;
use rayon::prelude::*;
use skrifa::instance::{LocationRef, Size};
use skrifa::{GlyphId, MetadataProvider};
use std::collections::BTreeMap;

/// One FHWA series loaded from its UFO source.
pub struct FhwaFont {
    pub series: u8,
    upem: f32,
    cap_height: f32,
    ascender: f32,
    descender: f32,
    /// Outline segments (font units, y up) and advance, by character.
    glyphs: BTreeMap<char, (Vec<[f32; 4]>, f32)>,
}

impl FhwaFont {
    pub fn load(fonts: &Path, series: u8) -> Self {
        let name = SERIES[series as usize];
        let font = norad::Font::load(fonts.join(format!("RG2014{name}.ufo"))).expect("load FHWA UFO");
        let upem = font.font_info.units_per_em.map_or(1000.0, |u| u.as_f64() as f32);
        // Each glyph's own outline, then with its components (an accented
        // letter is its base and the accent, placed) resolved into it.
        let layer = font.default_layer();
        let own: std::collections::HashMap<&str, Vec<[f32; 4]>> =
            layer.iter().map(|g| (g.name().as_str(), outline_segments(&g.contours))).collect();
        fn resolve(layer: &norad::Layer, own: &std::collections::HashMap<&str, Vec<[f32; 4]>>, name: &str, depth: u32) -> Vec<[f32; 4]> {
            let mut segs = own.get(name).cloned().unwrap_or_default();
            let Some(glyph) = layer.get_glyph(name) else { return segs };
            if depth > 4 {
                return segs;
            }
            for c in &glyph.components {
                let t = c.transform;
                let map = |x: f32, y: f32| {
                    let (x, y) = (x as f64, y as f64);
                    [(t.x_scale * x + t.yx_scale * y + t.x_offset) as f32, (t.xy_scale * x + t.y_scale * y + t.y_offset) as f32]
                };
                for s in resolve(layer, own, c.base.as_str(), depth + 1) {
                    let (a, b) = (map(s[0], s[1]), map(s[2], s[3]));
                    segs.push([a[0], a[1], b[0], b[1]]);
                }
            }
            segs
        }
        let mut glyphs = BTreeMap::new();
        for glyph in layer.iter() {
            let segs = resolve(layer, &own, glyph.name().as_str(), 0);
            for &c in glyph.codepoints.iter().collect::<Vec<_>>().iter() {
                glyphs.insert(c, (segs.clone(), glyph.width as f32));
            }
        }
        let cap_height = font
            .font_info
            .cap_height
            .map(|c| c as f32)
            .or_else(|| glyphs.get(&'H').map(|g| ink(&g.0)[3]))
            .unwrap_or(upem * 0.7);
        let ascender = font.font_info.ascender.map_or(upem * 0.8, |a| a as f32);
        let descender = font.font_info.descender.map_or(-upem * 0.2, |d| d as f32);
        FhwaFont { series, upem, cap_height, ascender, descender, glyphs }
    }

    /// Ink box of a character, font units, y up: min x, min y, max x, max y.
    fn ink(&self, c: char) -> Option<[f32; 4]> {
        self.glyphs.get(&c).map(|g| ink(&g.0))
    }
}

/// A glyph's contours as line segments, font units, y up.
fn outline_segments(contours: &[norad::Contour]) -> Vec<[f32; 4]> {
    let mut segs = Vec::new();
    for contour in contours {
        let Some(path) = contour_path(contour) else { continue };
        let (mut start, mut last) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
        let mut push = |a: kurbo::Point, b: kurbo::Point| segs.push([a.x as f32, a.y as f32, b.x as f32, b.y as f32]);
        kurbo::flatten(&path, 0.5, |el| match el {
            kurbo::PathEl::MoveTo(p) => {
                start = p;
                last = p;
            }
            kurbo::PathEl::LineTo(p) => {
                push(last, p);
                last = p;
            }
            kurbo::PathEl::ClosePath => {
                if last != start {
                    push(last, start);
                }
                last = start;
            }
            _ => {}
        });
        if last != start {
            push(last, start);
        }
    }
    segs
}

/// A contour as a path. One of nothing but off-curve points is a closed
/// quadratic B-spline, on-curve points implied midway between them (as in
/// TrueType): the round letters of some series are drawn that way, and
/// norad's conversion makes nothing of it.
fn contour_path(contour: &norad::Contour) -> Option<kurbo::BezPath> {
    if contour.points.iter().any(|p| p.typ != norad::PointType::OffCurve) {
        return contour.to_kurbo().ok();
    }
    let pts: Vec<kurbo::Point> = contour.points.iter().map(|p| kurbo::Point::new(p.x, p.y)).collect();
    if pts.len() < 2 {
        return None;
    }
    let mid = |a: kurbo::Point, b: kurbo::Point| a.midpoint(b);
    let n = pts.len();
    let mut path = kurbo::BezPath::new();
    path.move_to(mid(pts[n - 1], pts[0]));
    for i in 0..n {
        path.quad_to(pts[i], mid(pts[i], pts[(i + 1) % n]));
    }
    path.close_path();
    Some(path)
}

fn ink(segs: &[[f32; 4]]) -> [f32; 4] {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for s in segs {
        for k in [0, 2] {
            b[0] = b[0].min(s[k]);
            b[1] = b[1].min(s[k + 1]);
            b[2] = b[2].max(s[k]);
            b[3] = b[3].max(s[k + 1]);
        }
    }
    b
}

/// The characters each series is lettered with.
fn charset(_series: u8) -> Vec<char> {
    // Every series in full: guide sign text steps down to condensed
    // series to fit, mixed case and all, and with the accented letters of
    // French place names (Saint-Eugène, Lévis), and the fractions advance
    // guide signs give distances in.
    (' '..='~').chain('À'..='ÿ').chain(['¼', '½', '¾']).collect()
}

/// A shield template's source: vector file, sample legend, and county name
/// sample where the sign has one.
struct Spec {
    kind: u8,
    digits: u8,
    file: &'static str,
    sample: &'static str,
    name_sample: Option<&'static str>,
    panel: Panel,
    /// The series the drawing's standard letters its numerals in, where the
    /// sample is drawn as one path rather than a glyph per character, so
    /// can't be matched against the alphabets: the legend box is then the
    /// sample's bounds.
    series: Option<u8>,
    /// The region whose own marker it is, for a regional kind: a state's
    /// ("TX"), or a system of its ("TX:FM", Texas's farm to market roads);
    /// "" for the kind's marker anywhere else. At most 16 bytes.
    region: &'static str,
}

/// Markers taller than their numerals: Saskatchewan's, under its wheat
/// sheaves, and British Columbia's, under its crest.
fn tall_marker(kind: u8) -> bool {
    matches!(kind, SHIELD_SK_PRIMARY | SHIELD_SK_SECONDARY | SHIELD_BC)
}

/// What to do with the guide sign a drawing shows its shield on.
#[derive(Clone, Copy, PartialEq)]
enum Panel {
    /// The drawing is the shield alone (the FHWA ones).
    None,
    /// The shield sits on a panel standing for the guide sign: leave the
    /// panel out and crop to the shield.
    Drop,
    /// The marker is drawn in the panel's colour on it, as the white maple
    /// leaf is on green: keep the panel, trimmed to the drawing.
    Keep,
    /// The marker is one of many things on a page (a figure in a manual):
    /// the paths wholly inside this area (x0, y0, x1, y1, in the page's
    /// heights), cropped to.
    Area([f32; 4]),
    /// As `Area`, for a drawing that leaves the sign's white blank to the
    /// paper, giving it its border alone: put back on a white blank.
    AreaOnWhite([f32; 4]),
    /// As `Area`, for a marker drawn on a square it isn't cut from (its
    /// figure's backdrop): the plain rectangles holding it left out.
    AreaDrop([f32; 4]),
    /// Japan's route crest (119-D): as `Area`, without the sample name over
    /// its number.
    Crest([f32; 4]),
    /// As `Area`, for a diamond drawn as its border alone among the
    /// drawing's dimension lines: those (hairline rules) left out, and the
    /// diamond put back on a white blank of its shape.
    Diamond([f32; 4]),
}

/// A rule thinner than this (page heights) is a drawing's dimension line,
/// not the sign's.
const HAIRLINE: f32 = 0.0005;

/// Prepare a drawing's paths for its panel, and crop them to what's left:
/// the paths rescaled to a height of 1, and their aspect.
fn prepare(mut paths: Vec<SvgPath>, aspect: f32, panel: Panel) -> (Vec<SvgPath>, f32) {
    if panel == Panel::None {
        return (paths, aspect);
    }
    if let Panel::Area(a) | Panel::AreaOnWhite(a) | Panel::AreaDrop(a) | Panel::Crest(a) | Panel::Diamond(a) = panel {
        paths.retain(|p| p.bbox[0] >= a[0] && p.bbox[1] >= a[1] && p.bbox[2] <= a[2] && p.bbox[3] <= a[3]);
        if matches!(panel, Panel::AreaDrop(_)) && !paths.is_empty() {
            // The backdrop, filled and stroked: the first paths about as
            // large as the first.
            let outer = paths[0].bbox;
            let same = |b: &[f32; 4]| (0..4).all(|k| (b[k] - outer[k]).abs() < 0.002);
            while paths.first().is_some_and(|p| same(&p.bbox)) {
                paths.remove(0);
            }
        }
        if matches!(panel, Panel::Diamond(_)) {
            paths.retain(|p| (p.bbox[2] - p.bbox[0]).min(p.bbox[3] - p.bbox[1]) >= HAIRLINE);
        }
        assert!(!paths.is_empty(), "nothing in the area");
        let (mut paths, aspect) = crop(paths);
        if matches!(panel, Panel::Crest(_)) {
            // The chart paints its lettering twice, under the crest and
            // over it: not the copies under it.
            let mut i = 0;
            while i < paths.len() {
                let p = &paths[i];
                if paths[i + 1..].iter().any(|q| q.color == p.color && q.bbox == p.bbox) {
                    paths.remove(i);
                } else {
                    i += 1;
                }
            }
        }
        if matches!(panel, Panel::Diamond(_)) {
            let (w, h) = (aspect, 1.0);
            let c = [[w * 0.5, 0.0], [w, h * 0.5], [w * 0.5, h], [0.0, h * 0.5]];
            paths.insert(0, SvgPath {
                color: [255, 255, 255],
                segments: (0..4).map(|i| [c[i][0], c[i][1], c[(i + 1) % 4][0], c[(i + 1) % 4][1]]).collect(),
                bbox: [0.0, 0.0, w, h],
                even_odd: false,
            });
        }
        if matches!(panel, Panel::AreaOnWhite(_)) {
            let (w, h) = (aspect, 1.0);
            paths.insert(0, SvgPath {
                color: [255, 255, 255],
                segments: vec![[0.0, 0.0, w, 0.0], [w, 0.0, w, h], [w, h, 0.0, h], [0.0, h, 0.0, 0.0]],
                bbox: [0.0, 0.0, w, h],
                even_odd: false,
            });
        }
        return (paths, aspect);
    }
    // The panel: the first path, a plain rectangle holding all the others.
    let holds = |o: &[f32; 4], i: &[f32; 4]| o[0] <= i[0] && o[1] <= i[1] && o[2] >= i[2] && o[3] >= i[3];
    let is_panel = paths.first().is_some_and(|p| p.segments.len() <= 4 && paths[1..].iter().all(|q| holds(&p.bbox, &q.bbox)));
    assert!(is_panel, "no guide sign panel found");
    match panel {
        Panel::Drop => {
            paths.remove(0);
        }
        Panel::Keep => {
            // It may run past the drawing's edge: trim it to it.
            let p = &mut paths[0];
            let [x0, y0, x1, y1] = [p.bbox[0].max(0.0), p.bbox[1].max(0.0), p.bbox[2].min(aspect), p.bbox[3].min(1.0)];
            p.segments = vec![[x0, y0, x1, y0], [x1, y0, x1, y1], [x1, y1, x0, y1], [x0, y1, x0, y0]];
            p.bbox = [x0, y0, x1, y1];
            p.even_odd = false;
        }
        Panel::None | Panel::Area(_) | Panel::AreaOnWhite(_) | Panel::AreaDrop(_) | Panel::Crest(_) | Panel::Diamond(_) => unreachable!(),
    }
    crop(paths)
}

/// Paths rescaled so their bounds' height is 1, from its top left; and their
/// aspect.
fn crop(mut paths: Vec<SvgPath>) -> (Vec<SvgPath>, f32) {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for p in &paths {
        b = [b[0].min(p.bbox[0]), b[1].min(p.bbox[1]), b[2].max(p.bbox[2]), b[3].max(p.bbox[3])];
    }
    let scale = 1.0 / (b[3] - b[1]);
    let map = |x: f32, y: f32| [(x - b[0]) * scale, (y - b[1]) * scale];
    for p in &mut paths {
        for seg in &mut p.segments {
            let (a, c) = (map(seg[0], seg[1]), map(seg[2], seg[3]));
            *seg = [a[0], a[1], c[0], c[1]];
        }
        let (a, c) = (map(p.bbox[0], p.bbox[1]), map(p.bbox[2], p.bbox[3]));
        p.bbox = [a[0], a[1], c[0], c[1]];
    }
    (paths, (b[2] - b[0]) * scale)
}

const SERIES_E: u8 = 3;

const SPECS: &[Spec] = &[
    Spec { kind: SHIELD_INTERSTATE, digits: 2, file: "M01-01 Interstate Route Sign/M01-01 Interstate Route (1, 2 digits) 36x36.svg", sample: "20", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_INTERSTATE, digits: 3, file: "M01-01 Interstate Route Sign/M01-01 Interstate Route (3 digits) 45x36.svg", sample: "240", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_BUSINESS_LOOP, digits: 2, file: "M01-02 Off-Interstate Route Sign - Loop/M01-02 Off-Interstate Route - Loop (1, 2 digits) 36x36.svg", sample: "70", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_BUSINESS_LOOP, digits: 3, file: "M01-02 Off-Interstate Route Sign - Loop/M01-02 Off-Interstate Route - Loop (3 digits) 45x36.svg", sample: "196", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_BUSINESS_SPUR, digits: 2, file: "M01-03 Off-Interstate Route Sign - Spur/M01-03 Off-Interstate Route - Spur (1, 2 digits) 36x36.svg", sample: "70", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_BUSINESS_SPUR, digits: 3, file: "M01-03 Off-Interstate Route Sign - Spur/M01-03 Off-Interstate Route - Spur (3 digits) 45x36.svg", sample: "526", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_US, digits: 2, file: "M01-04 U. S. Route Sign/M01-04 U.S. Route (1, 2 digits) - Guide Sign Use 36x36.svg", sample: "40", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_US, digits: 3, file: "M01-04 U. S. Route Sign/M01-04 U.S. Route (3 digits) - Guide Sign Use 45x36.svg", sample: "147", name_sample: None, panel: Panel::None, series: None, region: "" },
    // US business routes: the US marker under the BUSINESS plaque (M4-3P),
    // as wide as it, as the MUTCD assembles them (Figure 2D-2).
    Spec { kind: SHIELD_US_BUSINESS, digits: 2, file: "M01-04 U. S. Route Sign/M01-04 U.S. Route (1, 2 digits) - Guide Sign Use 36x36.svg", sample: "40", name_sample: Some("BUSINESS"), panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_US_BUSINESS, digits: 3, file: "M01-04 U. S. Route Sign/M01-04 U.S. Route (3 digits) - Guide Sign Use 45x36.svg", sample: "147", name_sample: Some("BUSINESS"), panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_STATE, digits: 2, file: "M01-05 State Route/M01-05 State Route (1 or 2 digits) - Guide Sign Use 36x36.svg", sample: "21", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "M01-05 State Route/M01-05 State Route (3 digits, Guide Sign Use) 45x36.svg", sample: "218", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_COUNTY, digits: 3, file: "M01-06 County Route/M01-06 County Route 36x36.svg", sample: "16", name_sample: Some("STRAFFORD"), panel: Panel::None, series: None, region: "" },
    // Canada. Each from its jurisdiction's own drawing of the marker as it
    // appears on guide signs (the panel it sits on left out, but for the
    // maple leaf, drawn in the panel's green on it).
    // Trans-Canada: Alberta Traffic Sign Catalogue IB-1(B2), the leaf as
    // guide signs carry it in every province (the provinces' stand-alone
    // markers add a banner and a ribbon with their names).
    Spec { kind: SHIELD_TRANS_CANADA, digits: 2, file: "CA/AB/IB-1(B2)-571x559.svg", sample: "16", name_sample: None, panel: Panel::Keep, series: None, region: "" },
    // Saskatchewan Traffic Control Devices Manual, IB-1, IB-2 & Thematic
    // Travel Corridors (September 2026), p. 1: its figures are raster, so
    // these are traced from them (signvecs/trace.py), each colour of the
    // manual's in turn. IB-2A, the provincial highways' (C series
    // numerals); IB-2B, the 900 series'.
    Spec { kind: SHIELD_SK_PRIMARY, digits: 2, file: "CA/SK/STCDM-IB-2A.svg", sample: "10", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_SK_SECONDARY, digits: 3, file: "CA/SK/STCDM-IB-2B.svg", sample: "956", name_sample: None, panel: Panel::None, series: None, region: "" },
    // New Brunswick: NBDTI's Sign Catalogue (January 2018, section 5,
    // route markers), traced from its raster figures: 5022, 5032 and 5042,
    // the arterials' green, the collectors' blue and the local highways'
    // black. They're drawn
    // blank, their numerals black (B/S/G, B/S/Bl): the drawing's black box
    // stands for them, on the outline's breadth below "NB", in Series D.
    // Its codes name the sheeting colours, its figures' blue a screen's:
    // the collectors' is drawn the signs' blue.
    Spec { kind: SHIELD_NB_ARTERIAL, digits: 2, file: "CA/NB/NBDTI-5022.svg", sample: "11", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "" },
    Spec { kind: SHIELD_NB_COLLECTOR, digits: 3, file: "CA/NB/NBDTI-5032.svg", sample: "111", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "" },
    Spec { kind: SHIELD_NB_LOCAL, digits: 3, file: "CA/NB/NBDTI-5042.svg", sample: "111", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "" },
    // Alberta: Traffic Sign Catalogue IB-2(B) primary, IB-100(B) secondary.
    Spec { kind: SHIELD_AB_PRIMARY, digits: 2, file: "CA/AB/IB-2(B)-22x22.svg", sample: "53", name_sample: None, panel: Panel::Drop, series: None, region: "" },
    Spec { kind: SHIELD_AB_PRIMARY, digits: 3, file: "CA/AB/IB-2(B)-21x18.svg", sample: "216", name_sample: None, panel: Panel::Drop, series: None, region: "" },
    Spec { kind: SHIELD_AB_SECONDARY, digits: 3, file: "CA/AB/IB-100(B)-26x18.svg", sample: "592", name_sample: None, panel: Panel::Drop, series: None, region: "" },
    // Ontario: the markers of OTM Book 8 (2010), its vector copies of MTO's
    // Master Sign Library. On guide signs the King's Highway and the QEW
    // take the white crown with black numerals (Book 8 §4, Fig. 5.14): the
    // 2-digit crown of Fig. 7.1 and the 3-digit MC-2 crown of Fig. 6.1;
    // secondary highways the M107 trapezoid, tertiary roads the M109
    // rectangle and municipal roads the M110 inverted trapezoid (Fig. 4.1).
    Spec { kind: SHIELD_ON_KINGS, digits: 2, file: "CA/ON/OTM-Book8-p118.svg", sample: "21", name_sample: None, panel: Panel::Area([0.50, 0.265, 0.59, 0.335]), series: None, region: "" },
    Spec { kind: SHIELD_ON_KINGS, digits: 3, file: "CA/ON/OTM-Book8-p114.svg", sample: "401", name_sample: None, panel: Panel::Area([0.155, 0.46, 0.225, 0.515]), series: None, region: "" },
    Spec { kind: SHIELD_ON_QEW, digits: 3, file: "CA/ON/OTM-Book8-p114.svg", sample: "401", name_sample: None, panel: Panel::Area([0.155, 0.46, 0.225, 0.515]), series: None, region: "" },
    // Provincial toll highways: the crown over a yellow TOLL tab
    // (Regulation 615, as amended by O. Reg. 335/15, its toll device signs).
    Spec { kind: SHIELD_ON_TOLL, digits: 3, file: "CA/ON/OTM-Book8-p114.svg", sample: "401", name_sample: None, panel: Panel::Area([0.155, 0.46, 0.225, 0.515]), series: None, region: "" },
    Spec { kind: SHIELD_ON_SECONDARY, digits: 3, file: "CA/ON/OTM-Book8-p60.svg", sample: "500", name_sample: None, panel: Panel::Area([0.165, 0.433, 0.289, 0.557]), series: None, region: "" },
    // 407 ETR: its box around the number and its wordmark, from Regulation
    // 615's toll device signs (O. Reg. 396/19), the wordmark traced from the
    // figure; toll highways take no crown (Book 8 §4.1).
    Spec { kind: SHIELD_ON_ETR, digits: 3, file: "CA/ON/Reg615-407ETR.svg", sample: "407", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "" },
    // Tertiary roads: M109, the rectangle (Fig. 4.1 e).
    Spec { kind: SHIELD_ON_TERTIARY, digits: 3, file: "CA/ON/OTM-Book8-p60.svg", sample: "800", name_sample: None, panel: Panel::Area([0.466, 0.178, 0.637, 0.296]), series: None, region: "" },
    // Municipal roads: M110, the inverted trapezoid (Fig. 4.1 f), its
    // jurisdiction's name over the number and its status under it.
    Spec { kind: SHIELD_ON_MUNICIPAL, digits: 3, file: "CA/ON/OTM-Book8-p60.svg", sample: "23", name_sample: Some("WELLAND"), panel: Panel::Area([0.496, 0.388, 0.598, 0.490]), series: None, region: "" },
    // British Columbia: the Sign Pattern Manual's G-011 (2003, guide signs
    // section, 2004), its vector drawing of the provincial marker, sample
    // "1A". Numerals in guide sign shields are Highway Gothic (the
    // ministry's TranBC on its sign shop): Series D.
    Spec { kind: SHIELD_BC, digits: 3, file: "CA/BC/BC-Sign-Pattern-Manual-2004-Guide-p42.svg", sample: "1A", name_sample: None, panel: Panel::Area([0.18, 0.225, 0.65, 0.78]), series: Some(SERIES_D), region: "" },
    // Manitoba: the Traffic Sign Pamphlet (2026), M-2A trunk highway and
    // M-2C provincial road markers. Its numerals are a stand-in face, so
    // the series is matched to them; it draws the borders on the paper,
    // which stands for the signs' white blanks.
    Spec { kind: SHIELD_MB_PTH, digits: 2, file: "CA/MB/MB-Traffic-Sign-Pamphlet-2026-p3.svg", sample: "59", name_sample: None, panel: Panel::AreaOnWhite([0.288, 0.155, 0.336, 0.213]), series: None, region: "" },
    Spec { kind: SHIELD_MB_PR, digits: 3, file: "CA/MB/MB-Traffic-Sign-Pamphlet-2026-p3.svg", sample: "206", name_sample: None, panel: Panel::AreaOnWhite([0.232, 0.430, 0.277, 0.4755]), series: None, region: "" },
    // Winnipeg's city routes, M-2P, without the gray square the pamphlet
    // shows it on.
    Spec { kind: SHIELD_STATE, digits: 3, file: "CA/MB/MB-Traffic-Sign-Pamphlet-2026-p3.svg", sample: "52", name_sample: None, panel: Panel::AreaDrop([0.294, 0.492, 0.335, 0.534]), series: None, region: "MB:Winnipeg" },
    // Québec: the MTQ guide to designing guide signs (Guide de conception
    // des panneaux de supersignalisation de destination, 2014), Tableau
    // 3.1-1: AUT-G2, AUT-G3 and RTE-G3, lettered in Highway Gothic E(M).
    Spec { kind: SHIELD_QC_AUTOROUTE, digits: 2, file: "CA/QC/MTQ-guide-supersignalisation-2014-p28.svg", sample: "10", name_sample: None, panel: Panel::Area([0.118, 0.219, 0.176, 0.277]), series: Some(SERIES_EM), region: "" },
    Spec { kind: SHIELD_QC_AUTOROUTE, digits: 3, file: "CA/QC/MTQ-guide-supersignalisation-2014-p28.svg", sample: "640", name_sample: None, panel: Panel::Area([0.111, 0.313, 0.183, 0.371]), series: Some(SERIES_EM), region: "" },
    Spec { kind: SHIELD_QC_ROUTE, digits: 3, file: "CA/QC/MTQ-guide-supersignalisation-2014-p28.svg", sample: "138", name_sample: None, panel: Panel::Area([0.112, 0.405, 0.184, 0.463]), series: Some(SERIES_EM), region: "" },
    // Michigan's trunkline marker as guide signs carry it: MDOT's Standard
    // Highway Signs, route markers (2020), M1-6a, its white diamond with a
    // black border and numerals.
    Spec { kind: SHIELD_MI_TRUNKLINE, digits: 2, file: "US/MI/MDOT-SHS-Route-Markers-p10.svg", sample: "39", name_sample: None, panel: Panel::Diamond([0.083, 0.194, 0.280, 0.391]), series: None, region: "" },
    Spec { kind: SHIELD_MI_TRUNKLINE, digits: 3, file: "US/MI/MDOT-SHS-Route-Markers-p10.svg", sample: "239", name_sample: None, panel: Panel::Diamond([0.4065, 0.2095, 0.6268, 0.3753]), series: None, region: "" },
    // Japan, from MLIT's chart of road signs (道路標識一覧): the national
    // route and prefectural road markers as guide signs carry them (118-B,
    // 118の2-B, without the plates they're mounted on), and expressway
    // numbers (118の3).
    Spec { kind: SHIELD_JP_NATIONAL, digits: 3, file: "JP/ichiran.svg", sample: "142", name_sample: None, panel: Panel::Area([1.069, 0.3447, 1.1018, 0.376]), series: None, region: "" },
    Spec { kind: SHIELD_JP_PREFECTURAL, digits: 3, file: "JP/ichiran.svg", sample: "142", name_sample: None, panel: Panel::Area([1.2187, 0.3475, 1.25, 0.3732]), series: None, region: "" },
    Spec { kind: SHIELD_JP_EXPRESSWAY, digits: 2, file: "JP/ichiran.svg", sample: "E1", name_sample: None, panel: Panel::Area([1.288, 0.348, 1.330, 0.379]), series: None, region: "" },
    Spec { kind: SHIELD_JP_EXPRESSWAY, digits: 3, file: "JP/ichiran.svg", sample: "E56", name_sample: None, panel: Panel::Area([1.2857, 0.3817, 1.3341, 0.4102]), series: None, region: "" },
    // Urban expressways' route numbers on the crest of 119-D (道路の通称名),
    // its number alone, as their signs carry it.
    Spec { kind: SHIELD_JP_CREST, digits: 2, file: "JP/ichiran.svg", sample: "3", name_sample: None, panel: Panel::Crest([0.745, 0.435, 0.785, 0.478]), series: None, region: "" },
    // US states' own markers (`region` its postal code), each from its
    // DOT's drawing: the Northeast and Mid-Atlantic.
    // Built from them by tools/signs/us_northeast.py, the legend a box the
    // number's set in. New Jersey, Delaware and the District sign the MUTCD's
    // circle; Maine, Rhode Island and West Virginia publish no drawing found.
    // Massachusetts: MassDOT, Standard Drawings for Signs and Supports
    // (1990), M1-6A Standard State Route Marker.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/MA/MassDOT-1990-M1-6A-24x24.svg", sample: "28", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "MA" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/MA/MassDOT-1990-M1-6A-30x24.svg", sample: "128", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "MA" },
    // Connecticut: CTDOT's Sign Catalog (rev. 2021) shows M1-5 as the same
    // bordered rectangle at the same sizes; its detail sheets aren't
    // public, so it's drawn to MassDOT's proportions.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/MA/MassDOT-1990-M1-6A-24x24.svg", sample: "15", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "CT" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/MA/MassDOT-1990-M1-6A-30x24.svg", sample: "117", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "CT" },
    // Maryland: MDOT SHA Standard Sign Book, M1-5(1) Maryland Route Shield
    // (for guide sign use); Series C for 3 digits.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/MD/MDOT-SHA-M1-5(1)-24x24.svg", sample: "32", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "MD" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/MD/MDOT-SHA-M1-5(1)-30x24.svg", sample: "295", name_sample: None, panel: Panel::None, series: Some(SERIES_C), region: "MD" },
    // Pennsylvania: PennDOT Publication 236 (2026), M1-5 Pennsylvania Route
    // Marker, its keystone.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/PA/PennDOT-Pub236-M1-5-24x24-keystone.svg", sample: "61", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "PA" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/PA/PennDOT-Pub236-M1-5-30x24-keystone.svg", sample: "309", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "PA" },
    // Vermont: VTrans Standard E-136B (2024), state route marker for guide
    // sign use.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/VT/VTrans-E-136B-guide-24x24.svg", sample: "15", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "VT" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/VT/VTrans-E-136B-guide-30x24.svg", sample: "100", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "VT" },
    // Its town-maintained stretches (US:VT:Town), on the MUTCD's circle.
    Spec { kind: SHIELD_STATE, digits: 2, file: "M01-05 State Route/M01-05 State Route (1 or 2 digits) - Guide Sign Use 36x36.svg", sample: "21", name_sample: None, panel: Panel::None, series: None, region: "VT:Town" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "M01-05 State Route/M01-05 State Route (3 digits, Guide Sign Use) 45x36.svg", sample: "218", name_sample: None, panel: Panel::None, series: None, region: "VT:Town" },
    // New Hampshire: NHDOT Standard Plans SG-1 (2010), the guide sign
    // marker's cut out "Old Man" outline; 14" Series C, 12" B for 3 digits.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/NH/NHDOT-SG-1-guide-2digit.svg", sample: "25", name_sample: None, panel: Panel::None, series: Some(SERIES_C), region: "NH" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/NH/NHDOT-SG-1-guide-3digit.svg", sample: "128", name_sample: None, panel: Panel::None, series: Some(SERIES_B), region: "NH" },
    // New York: NYSDOT Supplement to the MUTCD (2011), SD-G11, NYM3-1 and
    // NYM3-2, the white shield traced from the drawing.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/NY/NYSDOT-SD-G11-NYM3-1-24x24.svg", sample: "27", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "NY" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/NY/NYSDOT-SD-G11-NYM3-2-30x24.svg", sample: "110", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "NY" },
    // Virginia: VDOT's 2011 Virginia Standard Highway Signs Book, M1-V1b
    // and M1-V1d primary route signs for guide sign use (Series C); its
    // secondary routes on M1-V2b's circle (Series B).
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/VA/VDOT-SHS-2011-M1-V1b-24x24.svg", sample: "45", name_sample: None, panel: Panel::None, series: Some(SERIES_C), region: "VA" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/VA/VDOT-SHS-2011-M1-V1d-30x24.svg", sample: "256", name_sample: None, panel: Panel::None, series: Some(SERIES_C), region: "VA" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/VA/VDOT-SHS-2011-M1-V2b-24x24.svg", sample: "600", name_sample: None, panel: Panel::None, series: Some(SERIES_B), region: "VA:secondary" },

    // The Southeast, and Puerto Rico.
    // Tennessee: TDOT standard drawing T-S-8 (Highway Shields Used on State
    // Numbered Routes, 1996), the demountable markers guide signs carry:
    // the primary routes' with the state's outline, the secondary routes'
    // triangle. Its outlines are drawn as lines; they're filled as signed.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/TN/TDOT-TS-8-primary-2.svg", sample: "55", name_sample: None, panel: Panel::None, series: None, region: "TN" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/TN/TDOT-TS-8-primary-3.svg", sample: "155", name_sample: None, panel: Panel::None, series: None, region: "TN" },
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/TN/TDOT-TS-8-secondary-2.svg", sample: "44", name_sample: None, panel: Panel::None, series: None, region: "TN:secondary" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/TN/TDOT-TS-8-secondary-3.svg", sample: "144", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TN:secondary" },
    // Alabama: the white outline of the state on black, as the FHWA's
    // Standard Highway Signs (2004) draws M1-5 with it (sheet 3-6); for 3
    // digits widened to that sheet's 30 x 24, with the numerals of its 2024
    // 3-digit M1-5.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/AL/AL-M1-5-2.svg", sample: "21", name_sample: None, panel: Panel::None, series: None, region: "AL" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/AL/AL-M1-5-3.svg", sample: "218", name_sample: None, panel: Panel::None, series: None, region: "AL" },
    // Florida: the Florida Route Marker for guide signs of FDOT's Design
    // Standards (2006), Index 17355 sheet 3 (FTP-17-04): its outline of the
    // state and border, with Series D numerals (the drawing's are a
    // variable legend's dashed ones) where it sets them, beside the
    // peninsula.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/FL/FL-route-marker-guide-2.svg", sample: "21", name_sample: None, panel: Panel::None, series: None, region: "FL" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/FL/FL-route-marker-guide-3.svg", sample: "218", name_sample: None, panel: Panel::None, series: None, region: "FL" },
    // North Carolina: the state shield for guide signs of NCDOT's Roadway
    // Standard Drawing 901.50 (2024), its 36" diamond; for 3 digits with
    // the 12" numerals its table gives, those of SHS 2024's 3-digit M1-5.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/NC/NC-shield-36-2.svg", sample: "50", name_sample: None, panel: Panel::None, series: None, region: "NC" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/NC/NC-shield-36-3.svg", sample: "218", name_sample: None, panel: Panel::None, series: None, region: "NC" },
    // South Carolina: M1-5-45 of SCDOT's Supplement to the MUTCD (2024),
    // p. 201, one 45 x 36 blank for every number, with 18" Series D
    // numerals (SHS 2024's; the drawing's are its dimensioned "44").
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/SC/SC-M1-5-45-2.svg", sample: "21", name_sample: None, panel: Panel::None, series: None, region: "SC" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/SC/SC-M1-5-45-3.svg", sample: "218", name_sample: None, panel: Panel::None, series: None, region: "SC" },
    // Puerto Rico: the markers of the ACT's guide to the MUTCD 2009 (Guías
    // de rotulación, figures 1-3), traced, in the FHWA's colors and Series D:
    // M1-6A for the primary network, M1-6B the urban primary, M1-6C the
    // secondary. The tertiary's M1-6D is the generic M1-5.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/PR/PR-M1-6A.svg", sample: "21", name_sample: None, panel: Panel::None, series: None, region: "PR:primary" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/PR/PR-M1-6B.svg", sample: "218", name_sample: None, panel: Panel::None, series: None, region: "PR:primary_urban" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/PR/PR-M1-6C.svg", sample: "218", name_sample: None, panel: Panel::None, series: None, region: "PR:secondary" },

    // The Midwest.
    // North Dakota: NDDOT standard drawing D-754-11 (State Route Marker
    // M1-5, 2019), its 1–2 and 3-digit markers; the drawing's grey for its
    // black made black.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/ND/ND-M1-5-2-digit.svg", sample: "10", name_sample: None, panel: Panel::None, series: None, region: "ND" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/ND/ND-M1-5-3-digit.svg", sample: "100", name_sample: None, panel: Panel::None, series: None, region: "ND" },
    // Minnesota: MnDOT Standard Signs Manual, M series (2026), M1-5M sheets
    // M-1 and M-3, their guide sign markers.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/MN/MN-M1-5M-2-digit-guide.svg", sample: "40", name_sample: None, panel: Panel::None, series: None, region: "MN" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/MN/MN-M1-5M-3-digit-guide.svg", sample: "100", name_sample: None, panel: Panel::None, series: None, region: "MN" },
    // Ohio: ODOT Sign Design and Markings Manual, standard sign designs
    // M1-H5 (file 5, pp. 123 and 127), the guide sign markers.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/OH/OH-M1-H5-2-guide.svg", sample: "37", name_sample: None, panel: Panel::None, series: None, region: "OH" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/OH/OH-M1-H5-3-guide.svg", sample: "304", name_sample: None, panel: Panel::None, series: None, region: "OH" },
    // Nebraska: NDOT Guide Signs - Route Markers, M1-5, and the spur (M1-9S),
    // link (M1-9L) and recreation road (M1-8) markers, 24x24 for any ref.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/NE/NE-M1-5-2.svg", sample: "2", name_sample: None, panel: Panel::None, series: None, region: "NE" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/NE/NE-M1-5-3.svg", sample: "121", name_sample: None, panel: Panel::None, series: None, region: "NE" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/NE/NE-M1-9S.svg", sample: "26A", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "NE:Spur" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/NE/NE-M1-9L.svg", sample: "26D", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "NE:Link" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/NE/NE-M1-8.svg", sample: "23F", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "NE:Rec" },
    // South Dakota: SDDOT standard plate 632.20, its M1-5 and the guide
    // sign marker (STG).
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/SD/SD-M1-5-2-digit.svg", sample: "44", name_sample: None, panel: Panel::None, series: None, region: "SD" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/SD/SD-STG-3-digit-guide.svg", sample: "105", name_sample: None, panel: Panel::None, series: None, region: "SD" },
    // Wisconsin: WisDOT plate M1-56.10 (STH marker for guide signs, M1-56
    // and M1-56A), outlined from its line drawing; lettered in Series D.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/WI/WI-M1-56-2-digit.svg", sample: "43", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "WI" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/WI/WI-M1-56A-3-digit.svg", sample: "243", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "WI" },
    // Indiana: INDOT standard drawing E 802-SNGS-02 (2026), its M1-5 set to
    // the drawing's table (24x24 and 30x24, 12-inch numerals).
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/IN/IN-M1-5-2-digit.svg", sample: "52", name_sample: None, panel: Panel::None, series: None, region: "IN" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/IN/IN-M1-5-3-digit.svg", sample: "52", name_sample: None, panel: Panel::None, series: None, region: "IN" },
    // Illinois: IDOT Illinois Standard M1-I100a (p. 122), its legend to scale
    // in the table's border; 30x24 with three of its numerals.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/IL/IL-M1-I100a-2-digit.svg", sample: "88", name_sample: None, panel: Panel::None, series: None, region: "IL" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/IL/IL-M1-I100a-3-digit.svg", sample: "888", name_sample: None, panel: Panel::None, series: None, region: "IL" },
    // Missouri: MoDOT Engineering Policy Guide 903.4.11, its M1-5 and the
    // supplemental route sign (M1-5a, its letter Series D), traced.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/MO/MO-M1-5-2-digit.svg", sample: "18", name_sample: None, panel: Panel::None, series: None, region: "MO" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/MO/MO-M1-5-3-digit.svg", sample: "218", name_sample: None, panel: Panel::None, series: None, region: "MO" },
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/MO/MO-M1-5a.svg", sample: "A", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "MO:Supplemental" },

    // The West, Alaska and Hawaii. Each traced from its DOT's drawing by
    // tools/shields, or built to its dimensions there; the numerals' box is
    // the legend's.
    // Alaska: DOT&PF Alaska Sign Design Specifications (2026) p. 145, M1-5,
    // also a guide sign's inset; its routes have 1 or 2 digits.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/AK/DOTPF-ASDS-M1-5.svg", sample: "3", name_sample: None, panel: Panel::None, series: Some(SERIES_E), region: "AK" },
    // Arizona: ADOT Manual of Approved Signs, M1-5c and M1-5d (state route,
    // overhead and guide signs), M1-5e (its LOOP freeways).
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/AZ/ADOT-M1-5c.svg", sample: "00", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "AZ" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/AZ/ADOT-M1-5d.svg", sample: "000", name_sample: None, panel: Panel::None, series: Some(SERIES_C), region: "AZ" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/AZ/ADOT-M1-5e.svg", sample: "000", name_sample: None, panel: Panel::None, series: Some(SERIES_C), region: "AZ:Loop" },
    // California: Caltrans sign specification G28-1 (1971), state shields
    // on guide signs, built to its dimensions by tools/shields.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/CA/Caltrans-G28-1-2.svg", sample: "99", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "CA" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/CA/Caltrans-G28-1-3.svg", sample: "999", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "CA" },
    // Colorado: CDOT sign library, M1-5a with its white border for guide
    // signs.
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/CO/CDOT-M1-5a-guide.svg", sample: "470", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "CO" },
    // Idaho: ITD Supplement to the Standard Highway Signs (2026), M1-5 guide
    // sign assembly.
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/ID/ITD-M1-5-guide.svg", sample: "55", name_sample: None, panel: Panel::None, series: Some(SERIES_C), region: "ID" },
    // Montana: MDT sign design calculations, M1-5.2 (sign designs, 2015),
    // built to them by tools/shields; one width, 3 digits narrowed to fit.
    // Its secondary routes' arrowhead (M1-12) has no drawing published:
    // the MUTCD's, rather than its primary routes'.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/MT/MDT-M1-5.2.svg", sample: "44", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "MT" },
    Spec { kind: SHIELD_STATE, digits: 2, file: "M01-05 State Route/M01-05 State Route (1 or 2 digits) - Guide Sign Use 36x36.svg", sample: "21", name_sample: None, panel: Panel::None, series: None, region: "MT:secondary" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "M01-05 State Route/M01-05 State Route (3 digits, Guide Sign Use) 45x36.svg", sample: "218", name_sample: None, panel: Panel::None, series: None, region: "MT:secondary" },
    // Nevada: NDOT Standard Sign Supplement (2006), GNV1-1 for guide signs.
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/NV/NDOT-GNV1-1.svg", sample: "888", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "NV" },
    // New Mexico: NMDOT Sign Code Listing (2005), appendix D, M1-NM-5, its
    // state route marker (no guide sign drawing), built to it by
    // tools/shields; one width, 3 digits narrowed to fit.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/NM/NMDOT-M1-NM-5.svg", sample: "14", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "NM" },
    // Oklahoma: ODOT traffic standards T-121 (route marker sign details,
    // guide sign) with T-120's state outline table, built to them by
    // tools/shields.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/OK/ODOT-T-121-2.svg", sample: "74", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "OK" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/OK/ODOT-T-121-3.svg", sample: "259", name_sample: None, panel: Panel::None, series: Some(SERIES_B), region: "OK" },
    // Oregon: ODOT Oregon Standard Drawings TM212 (2024), Oregon route
    // signs, its shields for use as legend on regulatory and guide signs,
    // from the drawing's own outline by tools/shields.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/OR/ODOT-TM212-2.svg", sample: "00", name_sample: None, panel: Panel::None, series: Some(SERIES_C), region: "OR" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/OR/ODOT-TM212-3.svg", sample: "000", name_sample: None, panel: Panel::None, series: Some(SERIES_C), region: "OR" },
    // Texas: TxDOT Standard Highway Sign Designs (2026) §3 p. 3-22, route
    // signs for guide sign attachment (M1-5T[A] and its first lines: LOOP,
    // SPUR, FM, RM, PARK, BELTWAY), built to its dimensions by
    // tools/shields: as long as their numerals, 2, 3 or 4 of them.
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/TX/TxDOT-SHSD-3-22-TX-2.svg", sample: "35", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/TX/TxDOT-SHSD-3-22-TX-3.svg", sample: "357", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX" },
    Spec { kind: SHIELD_STATE, digits: 4, file: "US/TX/TxDOT-SHSD-3-22-TX-4.svg", sample: "1960", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX" },
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/TX/TxDOT-SHSD-3-22-TX-Loop-2.svg", sample: "35", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:Loop" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/TX/TxDOT-SHSD-3-22-TX-Loop-3.svg", sample: "357", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:Loop" },
    Spec { kind: SHIELD_STATE, digits: 4, file: "US/TX/TxDOT-SHSD-3-22-TX-Loop-4.svg", sample: "1960", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:Loop" },
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/TX/TxDOT-SHSD-3-22-TX-Spur-2.svg", sample: "35", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:Spur" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/TX/TxDOT-SHSD-3-22-TX-Spur-3.svg", sample: "357", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:Spur" },
    Spec { kind: SHIELD_STATE, digits: 4, file: "US/TX/TxDOT-SHSD-3-22-TX-Spur-4.svg", sample: "1960", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:Spur" },
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/TX/TxDOT-SHSD-3-22-TX-FM-2.svg", sample: "35", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:FM" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/TX/TxDOT-SHSD-3-22-TX-FM-3.svg", sample: "357", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:FM" },
    Spec { kind: SHIELD_STATE, digits: 4, file: "US/TX/TxDOT-SHSD-3-22-TX-FM-4.svg", sample: "1960", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:FM" },
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/TX/TxDOT-SHSD-3-22-TX-RM-2.svg", sample: "35", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:RM" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/TX/TxDOT-SHSD-3-22-TX-RM-3.svg", sample: "357", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:RM" },
    Spec { kind: SHIELD_STATE, digits: 4, file: "US/TX/TxDOT-SHSD-3-22-TX-RM-4.svg", sample: "1960", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:RM" },
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/TX/TxDOT-SHSD-3-22-TX-Park-2.svg", sample: "35", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:Park" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/TX/TxDOT-SHSD-3-22-TX-Park-3.svg", sample: "357", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:Park" },
    Spec { kind: SHIELD_STATE, digits: 4, file: "US/TX/TxDOT-SHSD-3-22-TX-Park-4.svg", sample: "1960", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:Park" },
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/TX/TxDOT-SHSD-3-22-TX-Beltway-2.svg", sample: "35", name_sample: None, panel: Panel::None, series: Some(SERIES_D), region: "TX:Beltway" },
    // Washington: WSDOT Sign Fabrication Manual, Series M (10/25), M1-5A,
    // its state route marker for guide signs, from the drawing's own
    // profile by tools/shields.
    Spec { kind: SHIELD_STATE, digits: 1, file: "US/WA/WSDOT-M1-5A-1.svg", sample: "5", name_sample: None, panel: Panel::None, series: Some(SERIES_C), region: "WA" },
    Spec { kind: SHIELD_STATE, digits: 2, file: "US/WA/WSDOT-M1-5A-2.svg", sample: "20", name_sample: None, panel: Panel::None, series: Some(SERIES_C), region: "WA" },
    Spec { kind: SHIELD_STATE, digits: 3, file: "US/WA/WSDOT-M1-5A-3.svg", sample: "512", name_sample: None, panel: Panel::None, series: Some(SERIES_C), region: "WA" },

    // Mexico: SCT's Manual de señalización vial y dispositivos de seguridad
    // (2014, II.4, p. 15–16), which NOM-034-SCT2/SEDATU-2022 §6.4.1.1.2
    // refers to: the federal shield (SII-7), the direct toll road's with
    // its "D" (SII-8), and the state's (SII-9) with the state's
    // abbreviation (Table II.4-5) over the number, as tools/signs/
    // mx_shields.py draws them from the manual's images.
    Spec { kind: SHIELD_MX_FEDERAL, digits: 2, file: "MX/MX-federal-2.svg", sample: "15", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_MX_FEDERAL, digits: 3, file: "MX/MX-federal-3.svg", sample: "200", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_MX_FEDERAL_TOLL, digits: 2, file: "MX/MX-federal-toll-2.svg", sample: "15", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_MX_FEDERAL_TOLL, digits: 3, file: "MX/MX-federal-toll-3.svg", sample: "200", name_sample: None, panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_MX_STATE, digits: 2, file: "MX/MX-state-2.svg", sample: "15", name_sample: Some("NL"), panel: Panel::None, series: None, region: "" },
    Spec { kind: SHIELD_MX_STATE, digits: 3, file: "MX/MX-state-3.svg", sample: "200", name_sample: Some("NL"), panel: Panel::None, series: None, region: "" },
];

/// The plaque a kind's marker is mounted under, if any.
fn plaque(kind: u8) -> Option<&'static str> {
    (kind == SHIELD_US_BUSINESS).then_some("M04-03P Business (plaque)/M04-03P Business (plaque) (black white) 36x18.svg")
}

/// Between a plaque and its marker, in the marker's heights.
const PLAQUE_GAP: f32 = 0.03;

/// A tab under a kind's marker, its legend lettered on it: its height, in
/// the marker's, its colour and its word. Ontario's provincial toll
/// highways' crowns stand over a yellow TOLL tab, 30.5 cm under 89
/// (Regulation 615's toll device signs).
fn tab(kind: u8) -> Option<(f32, [u8; 3], &'static str)> {
    (kind == SHIELD_ON_TOLL).then_some((0.34, [0xFF, 0xC7, 0x2C], "TOLL"))
}

/// A marker's paths (height 1) over a tab of `height` and `color` as wide
/// as it: the paths, their aspect and how many marker heights tall they
/// are. The tab is a blank, with the marker's, so the outline goes round
/// both.
fn with_tab(marker: Vec<SvgPath>, aspect: f32, height: f32, color: [u8; 3]) -> (Vec<SvgPath>, f32, f32) {
    let (y0, y1) = (1.0 + PLAQUE_GAP, 1.0 + PLAQUE_GAP + height);
    let corners = [[0.0, y0], [aspect, y0], [aspect, y1], [0.0, y1]];
    let segments = (0..4).map(|i| [corners[i][0], corners[i][1], corners[(i + 1) % 4][0], corners[(i + 1) % 4][1]]).collect();
    let rect = SvgPath { color, segments, bbox: [0.0, y0, aspect, y1], even_odd: false };
    let mut marker = marker.into_iter();
    let paths: Vec<SvgPath> = marker.next().into_iter().chain([rect]).chain(marker).collect();
    let (paths, aspect) = crop(paths);
    (paths, aspect, y1)
}

/// The sample of a kind's status legend, under its number: a municipal
/// road's jurisdiction's ("COUNTY").
fn status_sample(kind: u8) -> Option<&'static str> {
    (kind == SHIELD_ON_MUNICIPAL).then_some("COUNTY")
}

/// A marker's paths (height 1) under a plaque's, the plaque scaled to the
/// marker's width: the paths, their aspect and how many marker heights
/// tall they are. The blanks come first, so the outline drawn round the
/// first layer goes round both.
fn with_plaque(marker: Vec<SvgPath>, aspect: f32, plaque: Vec<SvgPath>, plaque_aspect: f32) -> (Vec<SvgPath>, f32, f32) {
    let k = aspect / plaque_aspect;
    let moved = |p: SvgPath, scale: f32, dy: f32| SvgPath {
        segments: p.segments.iter().map(|s| [s[0] * scale, s[1] * scale + dy, s[2] * scale, s[3] * scale + dy]).collect(),
        bbox: [p.bbox[0] * scale, p.bbox[1] * scale + dy, p.bbox[2] * scale, p.bbox[3] * scale + dy],
        ..p
    };
    let mut plaque = plaque.into_iter().map(|p| moved(p, k, 0.0));
    let mut marker = marker.into_iter().map(|p| moved(p, 1.0, k + PLAQUE_GAP));
    let blanks: Vec<SvgPath> = plaque.next().into_iter().chain(marker.next()).collect();
    let paths: Vec<SvgPath> = blanks.into_iter().chain(plaque).chain(marker).collect();
    let (paths, aspect) = crop(paths);
    (paths, aspect, 1.0 + k + PLAQUE_GAP)
}

/// A lettering face from an OpenType font: the first of its fonts that's
/// installed, how much bolder than its outlines it's drawn (atlas pixels at
/// `FHWA_EM_PX`), and whether it letters CJK (else Latin and figures).
struct FaceSpec {
    series: u8,
    fonts: &'static [&'static str],
    grow: f32,
    cjk: bool,
    /// Whose characters it letters.
    script: Script,
}

/// The scripts signs letter beyond Latin, each its places' own.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Script {
    Latin,
    Japanese,
    Simplified,
    Traditional,
    Hangul,
    Georgian,
}

const FACES: &[FaceSpec] = &[
    FaceSpec { series: FACE_JP_ROUNDED, fonts: &["~/.local/share/fonts/KosugiMaru-Regular.ttf", "/usr/share/fonts/TTF/KosugiMaru-Regular.ttf"], grow: 0.0, cjk: true, script: Script::Japanese },
    FaceSpec {
        series: FACE_JP_GOTHIC,
        fonts: &["/usr/share/fonts/Noto/NotoSansJP-Bold.otf", "/usr/share/fonts/adobe-source-han-sans/SourceHanSansJP-Bold.otf"],
        grow: 0.0,
        cjk: true,
        script: Script::Japanese,
    },
    FaceSpec { series: FACE_CONDENSED, fonts: &["/usr/share/fonts/noto/NotoSans-CondensedSemiBold.ttf"], grow: 0.0, cjk: false, script: Script::Latin },
    FaceSpec {
        series: FACE_SC_GOTHIC,
        fonts: &["/usr/share/fonts/adobe-source-han-sans/SourceHanSansCN-Bold.otf", "/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc"],
        grow: 0.0,
        cjk: true,
        script: Script::Simplified,
    },
    FaceSpec { series: FACE_TC_GOTHIC, fonts: &["/usr/share/fonts/adobe-source-han-sans/SourceHanSansTW-Bold.otf"], grow: 0.0, cjk: true, script: Script::Traditional },
    FaceSpec { series: FACE_KR_GOTHIC, fonts: &["/usr/share/fonts/adobe-source-han-sans/SourceHanSansKR-Bold.otf"], grow: 0.0, cjk: true, script: Script::Hangul },
    FaceSpec { series: FACE_GEORGIAN, fonts: &["/usr/share/fonts/noto/NotoSansGeorgian-CondensedBold.ttf"], grow: 0.0, cjk: false, script: Script::Georgian },
];

/// The words the other scripts' signs letter besides names: China's,
/// Taiwan's and Hong Kong's, Korea's; and Taiwan's routes' suffixes.
const SC_PANEL_TEXT: &str = "出口左右服务区停车区封闭国家高速东南西北";
const TC_PANEL_TEXT: &str = "出口左右服務區休息站停車區封閉東南西北甲乙丙";
const KR_PANEL_TEXT: &str = "출구나가는곳휴게소졸음쉼터폐쇄분기점동서남북";

/// The script a point's signs letter names in, by rough boxes about its
/// countries: Japan's, Korea's, Taiwan's, Hong Kong's and Macau's, then
/// China's; Latin elsewhere.
fn script_at(c: [i32; 2]) -> Script {
    let (x, y) = (c[0] as f64 * 1e-7, c[1] as f64 * 1e-7);
    if crate::routes::in_japan(c) {
        Script::Japanese
    } else if (124.5..131.0).contains(&x) && (33.0..38.7).contains(&y) {
        Script::Hangul
    } else if (119.3..122.2).contains(&x) && (21.8..25.4).contains(&y) || (113.5..114.5).contains(&x) && (22.1..22.6).contains(&y) {
        Script::Traditional
    } else if (73.0..135.0).contains(&x) && (18.0..54.0).contains(&y) {
        Script::Simplified
    } else {
        Script::Latin
    }
}

/// What Japan's sign-like elements letter beyond the map's own text: the
/// kana, full-width forms and punctuation, and the words they use.
const JP_PANEL_TEXT: &str = "出口入口出入口料金所方面上り下り本線高速道路国道都道府県一般有料先方向左右車線専用終点始点非常駐車帯";

/// The characters each script's signs here would letter: those of the
/// names and destinations of their roads, junctions and service areas,
/// with the scripts' own panel words (and Japan's kana). None for a script
/// with none here. Where they're more than the faces have room for, each
/// script keeps its most used, its words and kana always.
pub fn sign_chars(rosm: &crate::rosm::Rosm) -> std::collections::BTreeMap<Script, std::collections::BTreeSet<char>> {
    use crate::text::is_upright;
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    type Counts = BTreeMap<Script, HashMap<char, u64>>;
    let merge = |mut a: Counts, b: Counts| {
        for (k, v) in b {
            let m = a.entry(k).or_default();
            for (c, n) in v {
                *m.entry(c).or_default() += n;
            }
        }
        a
    };
    let count = |out: &mut Counts, script: Script, text: &str| {
        let m = out.entry(script).or_default();
        for c in text.chars().filter(|&c| is_upright(c)) {
            *m.entry(c).or_default() += 1;
        }
    };
    let mut counts = rosm
        .ways
        .par_iter()
        .filter_map(|w| {
            let script = script_at(*rosm.way_coords(w).first()?);
            (script != Script::Latin).then_some((script, rosm.tag_slice(w.tags)))
        })
        .filter(|(_, t)| t.get("highway").is_some())
        .fold(Counts::new, |mut out, (script, t)| {
            for k in ["name", "destination", "destination:forward", "destination:backward", "exit_to", "destination:street", "ref"] {
                if let Some(v) = t.get(k) {
                    count(&mut out, script, v);
                }
            }
            out
        })
        .reduce(Counts::new, merge);
    for n in rosm.nodes.iter() {
        let script = script_at(n.coord);
        if script == Script::Latin {
            continue;
        }
        let t = rosm.tag_slice(n.tags);
        if matches!(t.get("highway"), Some("motorway_junction" | "services" | "rest_area")) || t.get("place").is_some() {
            for k in ["name", "destination", "exit_to"] {
                if let Some(v) = t.get(k) {
                    count(&mut counts, script, v);
                }
            }
        }
    }
    counts.retain(|_, v| !v.is_empty());
    let always: BTreeMap<Script, Vec<char>> = counts
        .keys()
        .map(|&script| {
            let words: Vec<char> = match script {
                Script::Japanese => JP_PANEL_TEXT
                    .chars()
                    .chain(('\u{3041}'..='\u{3096}').chain('\u{30A1}'..='\u{30FA}').chain("ー・、。「」（）〜".chars()))
                    .chain(('\u{FF10}'..='\u{FF19}').chain('\u{FF21}'..='\u{FF3A}').chain('\u{FF41}'..='\u{FF5A}'))
                    .collect(),
                Script::Simplified => SC_PANEL_TEXT.chars().collect(),
                Script::Traditional => TC_PANEL_TEXT.chars().collect(),
                Script::Hangul => KR_PANEL_TEXT.chars().collect(),
                Script::Latin | Script::Georgian => Vec::new(),
            };
            (script, words)
        })
        .collect();
    // Japan's characters are lettered in two faces; the condensed face
    // (Latin and Cyrillic) and the Georgian take their few hundred.
    let faces = |s: Script| if s == Script::Japanese { 2 } else { 1 };
    let room = FACE_GLYPHS as usize - 1100;
    let want: usize = counts.iter().map(|(s, m)| faces(*s) * (m.len() + always[s].len())).sum();
    let share = (room as f64 / want.max(1) as f64).min(1.0);
    let mut out = BTreeMap::new();
    for (script, m) in counts {
        let mut set: BTreeSet<char> = always[&script].iter().copied().collect();
        let mut used: Vec<(char, u64)> = m.into_iter().collect();
        used.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let keep = ((used.len() + set.len()) as f64 * share) as usize;
        for (c, _) in used {
            if set.len() >= keep {
                break;
            }
            set.insert(c);
        }
        eprintln!("sign characters, {script:?}: {}", set.len());
        out.insert(script, set);
    }
    out
}

/// A face's metrics, and each of its characters with its field.
type Face = (FhwaSeries, Vec<(FhwaGlyph, Option<Field>)>);

/// A face's assets, its glyphs numbered from `next` on: none where none of
/// its fonts is installed.
fn face_assets(spec: &FaceSpec, chars: &std::collections::BTreeSet<char>, next: &mut u16) -> Option<Face> {
    if spec.cjk && chars.is_empty() {
        return None;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let path = spec.fonts.iter().map(|p| p.replacen('~', &home, 1)).find(|p| Path::new(p).exists())?;
    let data = std::fs::read(&path).ok()?;
    let font = skrifa::FontRef::new(&data).ok()?;
    let metrics = font.metrics(Size::unscaled(), LocationRef::default());
    let advances = font.glyph_metrics(Size::unscaled(), LocationRef::default());
    let charmap = font.charmap();
    let upem = metrics.units_per_em as f32;
    let scale = FHWA_EM_PX / upem;
    // Latin with the letters the FHWA alphabets lack: Central Europe's,
    // Turkey's, Romania's, Vietnam's; and Cyrillic, with Ukraine's,
    // Belarus's, Kazakhstan's and Mongolia's letters.
    let latin: Vec<char> = charset(0)
        .into_iter()
        .chain('\u{100}'..='\u{17F}')
        .chain(['Ơ', 'ơ', 'Ư', 'ư', 'Ș', 'ș', 'Ț', 'ț', '·'])
        .chain('\u{1EA0}'..='\u{1EF9}')
        .chain('\u{400}'..='\u{45F}')
        .chain(['Ґ', 'ґ', 'Ғ', 'ғ', 'Қ', 'қ', 'Ң', 'ң', 'Ү', 'ү', 'Ұ', 'ұ', 'Һ', 'һ', 'Ә', 'ә', 'Ө', 'ө', '№'])
        .collect();
    let wanted: Vec<char> = match spec.script {
        _ if spec.cjk => chars.iter().copied().collect(),
        Script::Georgian => ('\u{10D0}'..='\u{10FA}').chain(['-', ' ']).collect(),
        _ => latin,
    };
    let mut found: Vec<(char, GlyphId)> = wanted.into_iter().filter_map(|c| Some((c, charmap.map(c)?))).collect();
    // Within the faces' room, whatever the characters asked for.
    let room = (FACE_GLYPHS - *next) as usize;
    if found.len() > room {
        eprintln!("lettering face {}: {} of {} characters, for room", spec.series, room, found.len());
        found.truncate(room);
    }
    let first = *next;
    *next += found.len() as u16;
    let glyphs = found
        .par_iter()
        .enumerate()
        .map(|(i, &(c, gid))| {
            let id = face_glyph_id(first + i as u16);
            let advance = advances.advance_width(gid).unwrap_or(0.0) / upem;
            let mut f = crate::text::Flatten::new(scale);
            let field = crate::text::draw(&font, gid, &mut f).and_then(|_| {
                let segs = f.segments();
                crate::text::segments_field_grown(&[(&segs[..], false)], spec.grow)
            });
            (FhwaGlyph { ch: c as u32, glyph: id, series: spec.series, _pad: 0, advance }, field)
        })
        .collect();
    // A CJK face's "capital" is its em square, which the ideographic box
    // sits in: 0.88 above the baseline, 0.12 below.
    let metrics = if spec.cjk {
        FhwaSeries { series: spec.series, _pad: [0; 3], cap_height: 1.0, ascender: 0.88, descender: -0.12 }
    } else {
        let cap = metrics.cap_height.map_or(0.714, |c| c / upem);
        FhwaSeries { series: spec.series, _pad: [0; 3], cap_height: cap, ascender: metrics.ascent / upem, descender: metrics.descent / upem }
    };
    eprintln!("lettering face {} from {path}: {} glyphs", spec.series, found.len());
    Some((metrics, glyphs))
}

pub struct SignAssets {
    pub fields: Vec<(u16, Field)>,
    pub templates: Vec<ShieldTemplate>,
    /// Each template's region, as its spec's (ASCII, zero padded).
    pub regions: Vec<[u8; 16]>,
    /// Each template's status legend, under its number (series 0xFF for
    /// none).
    pub statuses: Vec<LegendBox>,
    pub layers: Vec<ShieldLayer>,
    pub series: Vec<FhwaSeries>,
    pub glyphs: Vec<FhwaGlyph>,
}

/// Where a legend is centered: the middle, unless the drawing sets it
/// clearly to one side (Florida's numerals, beside its peninsula).
fn centered(left: f32, right: f32, aspect: f32) -> f32 {
    let mid = (left + right) * 0.5;
    if (mid - aspect * 0.5).abs() > aspect * 0.05 { mid } else { aspect * 0.5 }
}

/// Fit a legend's FHWA series, size and baseline to a sample legend's paths
/// (sorted left to right): the series whose glyph widths match best at the
/// height the sample's glyphs have.
fn calibrate(fonts: &[FhwaFont], paths: &[&SvgPath], sample: &str, aspect: f32, color: [u8; 3]) -> LegendBox {
    let chars: Vec<char> = sample.chars().filter(|c| *c != ' ').collect();
    assert_eq!(chars.len(), paths.len(), "sample {sample:?} doesn't match its paths");
    let mut best = (f32::MAX, LegendBox::default());
    for f in fonts {
        let Some(inks) = chars.iter().map(|&c| f.ink(c)).collect::<Option<Vec<_>>>() else { continue };
        let mut scales: Vec<f32> = paths.iter().zip(&inks).map(|(p, g)| (p.bbox[3] - p.bbox[1]) / (g[3] - g[1])).collect();
        scales.sort_by(f32::total_cmp);
        let scale = scales[scales.len() / 2];
        let error: f32 = paths.iter().zip(&inks).map(|(p, g)| ((p.bbox[2] - p.bbox[0]) - (g[2] - g[0]) * scale).powi(2)).sum();
        if error < best.0 {
            let baseline = paths.iter().zip(&inks).map(|(p, g)| p.bbox[3] + g[1] * scale).sum::<f32>() / paths.len() as f32;
            let (left, right) = (paths.iter().map(|p| p.bbox[0]).fold(f32::MAX, f32::min), paths.iter().map(|p| p.bbox[2]).fold(f32::MIN, f32::max));
            let width = right - left;
            best = (
                error,
                LegendBox {
                    center_x: centered(left, right, aspect),
                    baseline,
                    cap: f.cap_height * scale,
                    max_width: width.max(aspect * 0.5) * 1.08,
                    color: rgba(color[0], color[1], color[2]),
                    series: f.series,
                    skip: 0,
                    _pad: [0; 2],
                },
            );
        }
    }
    best.1
}

pub fn build_assets(signvecs: &Path, fonts_dir: &Path, chars: &std::collections::BTreeMap<Script, std::collections::BTreeSet<char>>) -> SignAssets {
    let series_list = [SERIES_B, SERIES_C, SERIES_D, 3, SERIES_EM];
    let fonts: Vec<FhwaFont> = series_list.par_iter().map(|&s| FhwaFont::load(fonts_dir, s)).collect();

    // Lettering: each series' characters as atlas glyphs.
    let mut fields: Vec<(u16, Field)> = Vec::new();
    let mut glyphs = Vec::new();
    let mut series = Vec::new();
    for f in &fonts {
        series.push(FhwaSeries {
            series: f.series,
            _pad: [0; 3],
            cap_height: f.cap_height / f.upem,
            ascender: f.ascender / f.upem,
            descender: f.descender / f.upem,
        });
        let scale = FHWA_EM_PX / f.upem;
        let entries: Vec<(char, u16, f32, Option<Field>)> = charset(f.series)
            .into_par_iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let (segs, advance) = f.glyphs.get(&c)?;
                let id = fhwa_glyph_id(f.series, i as u16);
                // Atlas pixels, y down, pen on the baseline.
                let px: Vec<[f32; 4]> = segs.iter().map(|s| [s[0] * scale, -s[1] * scale, s[2] * scale, -s[3] * scale]).collect();
                Some((c, id, advance / f.upem, segments_field(&[&px])))
            })
            .collect();
        for (c, id, advance, field) in entries {
            glyphs.push(FhwaGlyph { ch: c as u32, glyph: id, series: f.series, _pad: 0, advance });
            if let Some(field) = field {
                fields.push((id, field));
            }
        }
    }

    // The other scripts' faces, where there's their lettering to do; the
    // condensed Latin face with Japan's.
    {
        let none = std::collections::BTreeSet::new();
        let mut next = 0u16;
        for spec in FACES {
            let set = chars.get(&spec.script).unwrap_or(&none);
            if set.is_empty() && spec.cjk {
                continue;
            }
            let Some((metrics, made)) = face_assets(spec, set, &mut next) else { continue };
            series.push(metrics);
            for (g, field) in made {
                if let Some(field) = field {
                    fields.push((g.glyph, field));
                }
                glyphs.push(g);
            }
        }
    }

    // Shields.
    let mut templates = Vec::new();
    let mut regions = Vec::new();
    let mut statuses = Vec::new();
    let mut layers = Vec::new();
    for spec in SPECS {
        let (paths, aspect) = load_svg(&signvecs.join(spec.file));
        let (paths, aspect) = prepare(paths, aspect, spec.panel);
        let (paths, aspect, stature) = match (plaque(spec.kind), tab(spec.kind)) {
            (Some(file), _) => {
                let (p, a) = load_svg(&signvecs.join(file));
                with_plaque(paths, aspect, p, a)
            }
            (None, Some((height, color, _))) => with_tab(paths, aspect, height, color),
            (None, None) => (paths, aspect, 1.0),
        };
        let is_number = |p: &SvgPath| {
            let (w, h) = (p.bbox[2] - p.bbox[0], p.bbox[3] - p.bbox[1]);
            (0.24..0.62).contains(&h) && w < 0.45
        };
        // A numeral run drawn as one path is wider than any one glyph.
        let is_number = |p: &SvgPath| is_number(p) || (spec.series.is_some() && {
            let (w, h) = (p.bbox[2] - p.bbox[0], p.bbox[3] - p.bbox[1]);
            (0.24..0.62).contains(&h) && w < aspect * 0.95
        });
        let mut number: Vec<usize> = (1..paths.len()).filter(|&i| is_number(&paths[i])).collect();
        // A traced marker's legend box: its last path, a plain rectangle.
        let boxed = |p: &SvgPath| p.segments.len() == 4 && p.segments.iter().all(|s| s[0] == s[2] || s[1] == s[3]);
        let traced = spec.series.is_some() && (1..paths.len()).last().is_some_and(|i| is_number(&paths[i]) && boxed(&paths[i]));
        if traced {
            number = vec![paths.len() - 1];
        }
        // A tall marker's smaller numerals (under a banner, over a ribbon):
        // the tallest glyph-sized paths, and those sharing its band.
        if number.is_empty() {
            let small = |p: &SvgPath| (0.12..0.24).contains(&(p.bbox[3] - p.bbox[1])) && p.bbox[2] - p.bbox[0] < 0.45;
            let tallest = (1..paths.len()).filter(|&i| small(&paths[i])).max_by(|&a, &b| {
                let h = |i: usize| paths[i].bbox[3] - paths[i].bbox[1];
                h(a).total_cmp(&h(b))
            });
            if let Some(t) = tallest {
                let tb = paths[t].bbox;
                let th = tb[3] - tb[1];
                number = (1..paths.len())
                    .filter(|&i| small(&paths[i]) && paths[i].color == paths[t].color && (paths[i].bbox[1] - tb[1]).abs() < 0.2 * th && (paths[i].bbox[3] - tb[3]).abs() < 0.2 * th)
                    .collect();
            }
        }
        assert!(!number.is_empty(), "{}: no numerals in its sample", spec.file);
        // Parts of the sample not set as the legend, left out all the same.
        let mut residue: Vec<usize> = Vec::new();
        number.sort_by(|&a, &b| paths[a].bbox[0].total_cmp(&paths[b].bbox[0]));
        // In the legend's colour: not the counters some drawings cut into
        // its numerals as paths of the background's.
        let legend = paths[number[0]].color;
        number.retain(|&i| paths[i].color == legend);
        if spec.series.is_some() {
            // The whole sample, its smaller suffixes too ("1A"): paths in the
            // legend's colour sharing the tallest numeral's band, but not
            // the border running past it. The box is set by the tallest.
            let tallest = number.iter().copied().max_by(|&a, &b| {
                let h = |i: usize| paths[i].bbox[3] - paths[i].bbox[1];
                h(a).total_cmp(&h(b))
            });
            if let Some(t) = tallest {
                let tb = paths[t].bbox;
                let th = tb[3] - tb[1];
                let sample: Vec<usize> = (1..paths.len())
                    .filter(|&i| {
                        let b = paths[i].bbox;
                        let h = b[3] - b[1];
                        let within = b[1] >= tb[1] - 0.1 * th && b[3] <= tb[3] + 0.1 * th;
                        paths[i].color == legend && h >= 0.5 * th && within
                    })
                    .collect();
                number = vec![t];
                residue = sample.into_iter().filter(|&i| i != t).collect();
            }
        }
        if matches!(spec.panel, Panel::Crest(_)) {
            // The sample name, over the number.
            let top = paths[number[0]].bbox[1];
            residue = (1..paths.len()).filter(|&i| paths[i].color == legend && paths[i].bbox[3] <= top).collect();
        }
        let mut name: Vec<usize> = Vec::new();
        if spec.name_sample.is_some() {
            // A plaque's letters are larger, against a marker's height, and
            // so are a municipal road's name's.
            let tallest = if plaque(spec.kind).is_some() || status_sample(spec.kind).is_some() { 0.2 } else { 0.15 };
            name = (2..paths.len())
                .filter(|&i| {
                    let p = &paths[i];
                    p.color == legend && (p.bbox[1] + p.bbox[3]) * 0.5 < 0.4 && p.bbox[3] - p.bbox[1] < tallest
                })
                .collect();
            name.sort_by(|&a, &b| paths[a].bbox[0].total_cmp(&paths[b].bbox[0]));
        }
        let number_box = match spec.series {
            Some(series) => {
                // The sample's bounds: its capitals' height and baseline.
                let b = number.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, &i| {
                    let p = paths[i].bbox;
                    [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[2]), b[3].max(p[3])]
                });
                // Where the whole sample sits.
                let whole = number.iter().chain(&residue).fold(b, |b, &i| {
                    let p = paths[i].bbox;
                    [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[2]), b[3].max(p[3])]
                });
                let mid = (whole[0] + whole[2]) * 0.5;
                // Beside a wordmark on a wide marker (407 ETR's), it has only
                // the room its sample takes.
                let beside = aspect > 2.0 && (mid - aspect * 0.5).abs() > aspect * 0.2;
                LegendBox {
                    // A traced box is where the numerals go across the sign
                    // too (Idaho's, beside its shape); else centered, unless
                    // the drawing sets them off the middle (as beside New
                    // Hampshire's profile, or 407 ETR's wordmark).
                    center_x: if traced {
                        (b[0] + b[2]) * 0.5
                    } else if (mid - aspect * 0.5).abs() > 0.03 * aspect {
                        mid
                    } else {
                        aspect * 0.5
                    },
                    baseline: b[3],
                    cap: b[3] - b[1],
                    max_width: if beside { b[2] - b[0] } else { (b[2] - b[0]).max(aspect * 0.5) * 1.08 },
                    color: rgba(legend[0], legend[1], legend[2]),
                    series,
                    skip: 0,
                    _pad: [0; 2],
                }
            }
            None => calibrate(&fonts, &number.iter().map(|&i| &paths[i]).collect::<Vec<_>>(), spec.sample, aspect, legend),
        };
        // The crest's number, in the chart's lettering, takes the room the
        // name leaves: as large as signs set it.
        let number_box = match spec.panel {
            Panel::Crest(_) => LegendBox { baseline: 0.673, cap: 0.52, max_width: aspect * 0.66, ..number_box },
            _ => number_box,
        };
        // A status under the number, lettered small.
        let mut status: Vec<usize> = Vec::new();
        if status_sample(spec.kind).is_some() {
            let below = paths[number[0]].bbox[3];
            status = (1..paths.len()).filter(|&i| paths[i].color == legend && paths[i].bbox[1] > below && paths[i].bbox[3] - paths[i].bbox[1] < 0.15).collect();
            status.sort_by(|&a, &b| paths[a].bbox[0].total_cmp(&paths[b].bbox[0]));
        }
        // The sample name's and status's counters (a D's hole, in the
        // background's colour) go with their letters.
        for letters in [&name, &status] {
            if letters.is_empty() {
                continue;
            }
            let b = letters.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, &i| {
                let p = paths[i].bbox;
                [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[2]), b[3].max(p[3])]
            });
            let inside = |p: &SvgPath| p.bbox[0] >= b[0] && p.bbox[1] >= b[1] && p.bbox[2] <= b[2] && p.bbox[3] <= b[3];
            residue.extend((1..paths.len()).filter(|&i| paths[i].color != legend && inside(&paths[i])));
        }
        let status_box = match status_sample(spec.kind) {
            Some(sample) => {
                let mut b = calibrate(&fonts, &status.iter().map(|&i| &paths[i]).collect::<Vec<_>>(), sample, aspect, legend);
                // Across the narrow foot, inside the border.
                b.max_width = aspect * 0.56;
                b
            }
            None => LegendBox { series: 0xFF, ..Default::default() },
        };
        let name_box = match (spec.name_sample, tab(spec.kind)) {
            // A tab's word, across it: its middle at the tab's, capitals
            // half its height.
            (_, Some((height, _, _))) => {
                let total = 1.0 + PLAQUE_GAP + height;
                let cap = height * 0.52 / total;
                LegendBox {
                    center_x: aspect * 0.5,
                    baseline: (1.0 + PLAQUE_GAP + height * 0.5) / total + cap * 0.5,
                    cap,
                    max_width: aspect * 0.86,
                    color: rgba(0, 0, 0),
                    series: SERIES_D,
                    skip: 0,
                    _pad: [0; 2],
                }
            }
            (Some(sample), None) => {
                let mut b = calibrate(&fonts, &name.iter().map(|&i| &paths[i]).collect::<Vec<_>>(), sample, aspect, legend);
                // A county name runs across the sign's top, inside its
                // border; a plaque's legend across the plaque, inside its.
                b.max_width = aspect * if plaque(spec.kind).is_some() { 0.88 } else { 0.78 };
                b
            }
            (None, None) => LegendBox { series: 0xFF, ..Default::default() },
        };
        // The rest, in paint order, merged into one layer per run of a colour.
        let first = layers.len() as u16;
        let kept: Vec<usize> = (0..paths.len()).filter(|i| !number.contains(i) && !name.contains(i) && !status.contains(i) && !residue.contains(i)).collect();
        let (made, painted) = paint(&paths, &kept, first);
        let runs = painted.len();
        layers.extend(painted);
        fields.extend(made);
        eprintln!(
            "shield {} ({} digits): {} layers, number series {} cap {:.3} baseline {:.3}{}",
            spec.kind as char,
            spec.digits,
            runs,
            SERIES[number_box.series as usize],
            number_box.cap,
            number_box.baseline,
            if name_box.series != 0xFF { format!(", name series {} cap {:.3}", SERIES[name_box.series as usize], name_box.cap) } else { String::new() }
        );
        let mut region = [0u8; 16];
        region[..spec.region.len().min(16)].copy_from_slice(&spec.region.as_bytes()[..spec.region.len().min(16)]);
        regions.push(region);
        statuses.push(status_box);
        // A marker whose numerals take less of its height than most (under
        // a band of symbols) is drawn taller, for them to read as large.
        let stature = if tall_marker(spec.kind) { (0.46 / number_box.cap).clamp(1.0, 1.4) } else { stature };
        templates.push(ShieldTemplate {
            kind: spec.kind,
            digits: spec.digits,
            layer_first: first,
            layer_count: runs as u16,
            stature: (stature * 100.0).round() as u16,
            aspect,
            number: number_box,
            name: name_box,
        });
    }
    // Other countries' markers, built from their standards' dimensions
    // (tools/shields/countries.py): their paint, and where their legends go.
    if let Ok(manifest) = std::fs::read_to_string(signvecs.join("countries/markers.tsv")) {
        for line in manifest.lines().filter(|l| !l.trim().is_empty()) {
            let f: Vec<&str> = line.split('\t').collect();
            let (region, chars, file) = (f[0], f[1].parse::<u8>().expect("marker characters"), f[2]);
            let (paths, aspect) = load_svg(&signvecs.join(file));
            let first = layers.len() as u16;
            let all: Vec<usize> = (0..paths.len()).collect();
            let (made, painted) = paint(&paths, &all, first);
            let count = painted.len() as u16;
            layers.extend(painted);
            fields.extend(made);
            let mut r = [0u8; 16];
            assert!(region.len() <= 16, "{region}: region too long");
            r[..region.len()].copy_from_slice(region.as_bytes());
            regions.push(r);
            statuses.push(LegendBox { series: 0xFF, ..Default::default() });
            let name = f.get(4).map_or(LegendBox { series: 0xFF, ..Default::default() }, |b| legend_box(b));
            templates.push(ShieldTemplate { kind: SHIELD_COUNTRY, digits: chars, layer_first: first, layer_count: count, stature: 100, aspect, number: legend_box(f[3]), name });
        }
    }
    fields.extend(crate::arrows::fields());
    SignAssets { fields, templates, regions, statuses, layers, series, glyphs }
}

/// A legend box as the markers' manifest gives it:
/// `center_x,baseline,cap,max_width,series,rrggbb,skip`.
fn legend_box(s: &str) -> LegendBox {
    let f: Vec<&str> = s.split(',').collect();
    let n = |i: usize| f[i].parse::<f32>().expect("legend box number");
    let c = u32::from_str_radix(f[5], 16).expect("legend colour");
    LegendBox {
        center_x: n(0),
        baseline: n(1),
        cap: n(2),
        max_width: n(3),
        color: rgba((c >> 16) as u8, (c >> 8) as u8, c as u8),
        series: f[4].parse().expect("legend series"),
        skip: f[6].parse().expect("legend skip"),
        _pad: [0; 2],
    }
}

/// The paths `kept`, in paint order, merged into one layer per run of a
/// colour: each layer's field, and the layers, numbered from `first`.
fn paint(paths: &[SvgPath], kept: &[usize], first: u16) -> (Vec<(u16, Field)>, Vec<ShieldLayer>) {
    let mut runs: Vec<([u8; 3], Vec<usize>)> = Vec::new();
    for &i in kept {
        match runs.last_mut() {
            Some((c, v)) if *c == paths[i].color => v.push(i),
            _ => runs.push((paths[i].color, vec![i])),
        }
    }
    let fields = runs
        .par_iter()
        .enumerate()
        .filter_map(|(li, (_, idx))| {
            let shapes: Vec<(Vec<[f32; 4]>, bool)> = idx
                .iter()
                .map(|&i| (paths[i].segments.iter().map(|s| s.map(|v| v * SHIELD_PX)).collect(), paths[i].even_odd))
                .collect();
            let refs: Vec<(&[[f32; 4]], bool)> = shapes.iter().map(|s| (s.0.as_slice(), s.1)).collect();
            Some((shield_layer_id(first + li as u16), crate::text::segments_field_spread(&refs, 0.0, SHIELD_SPREAD)?))
        })
        .collect();
    let layers = runs.iter().enumerate().map(|(li, (color, _))| ShieldLayer { glyph: shield_layer_id(first + li as u16), _pad: 0, color: rgba(color[0], color[1], color[2]) }).collect();
    (fields, layers)
}
