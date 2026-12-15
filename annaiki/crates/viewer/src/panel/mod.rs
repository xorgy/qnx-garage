//! The exit list: upcoming freeway exits in a column at the screen's right,
//! nearest at the bottom, styled after guide signs (green, for interchanges
//! and junctions) and road-user service signs (blue, for rest areas and
//! services), in the lettering those signs use, without their borders.

use crate::exits::Upcoming;
use crate::labels::RectInstance;
use crate::signs::{SignGlyph, Signs};
use crate::ui::diagram::{Placed, Sign};
use annaiki_format::exits::*;
use annaiki_format::abbrev::abbreviate;
use annaiki_format::signs::*;
use annaiki_format::conventions::{Conventions, SignSystem};
use annaiki_route::guidance::{self, Kind, Lane, Step};

pub mod japan;
pub mod style;

use style::{Colors, Exit, Style};
use crate::ui::font::{Fonts, Weight};

/// FHWA Series E. Series E(M), its modified form, is drawn heavier, for
/// signs with retroreflective buttons; a field that steps down to fit
/// keeps to E and the plain series below it, so its weight doesn't jump.
const SERIES_E: u8 = 3;

const WHITE: u32 = 0xFFFF_FFFF;
/// Temporary traffic control orange, and its legend.
const WORK_ORANGE: u32 = 0xFF1D_94F7;
const BLACK: u32 = 0xFF00_0000;

const WIDTH: f32 = 340.0;
const ROW: f32 = 44.0;
const HEADER: f32 = 36.0;
const GAP: f32 = 4.0;
const MARGIN: f32 = 14.0;
const PAD: f32 = 10.0;
const SHIELD: f32 = 28.0;
/// The most shields' heights a tall marker (plaqued, or Mexico's) takes on
/// a sign's line: inside the exit list's header, with a margin.
const PLAQUE_ROOM: f32 = 1.22;
const TEXT_CAP: f32 = 13.5;
/// Latin capitals among a CJK script's characters, as much of their em.
const CJK_CAP: f32 = 0.7;
const DISTANCE_CAP: f32 = 12.5;
/// The band below a row for the area it also serves: a chip as tall as a
/// row of its own, inset at the bottom as the exit tab is at the top.
const CHIP_ROW: f32 = ROW + EXIT_INSET;
/// Distances in a condensed series, leaving the room to destinations.
const DISTANCE_SERIES: u8 = SERIES_D;
/// The exit tab: "EXIT" small over the number, in a square block inset
/// from the row's left by what "EXIT" is from its top.
const EXIT_CAP: f32 = 6.5;
const EXIT_BASELINE: f32 = 13.0;
const EXIT_INSET: f32 = EXIT_BASELINE - EXIT_CAP;
const NUMBER_CAP: f32 = 15.0;
/// The number's capitals are centred this far below the row's middle.
const NUMBER_DROP: f32 = 6.0;
/// As wide as "EXIT" and the number stand together.
const NUMBER_BLOCK: f32 = ROW * 0.5 + NUMBER_DROP + NUMBER_CAP * 0.5 - EXIT_INSET;
/// The series the number tries, widest first.
const NUMBER_SERIES: [u8; 4] = [SERIES_E, SERIES_D, SERIES_C, SERIES_B];


/// A rest area's name without its kind, site number or direction (the list
/// is for one direction already): "Saranac Rest Area 532" → "Saranac",
/// "Cabin Creek Rest Area Northbound" → "Cabin Creek".
fn short_name(name: &str) -> String {
    let mut s = name.split('(').next().unwrap_or("").to_owned();
    for kind in ["Rest Area", "Welcome Center", "Travel Plaza", "Service Plaza", "Parking Area", "Services", "Rest Stop"] {
        s = s.replace(kind, "");
    }
    let bound = |w: &str| {
        let w = w.to_ascii_lowercase();
        matches!(w.as_str(), "northbound" | "southbound" | "eastbound" | "westbound" | "nb" | "sb" | "eb" | "wb")
    };
    s.split_whitespace().filter(|w| !w.chars().all(|c| c.is_ascii_digit()) && !bound(w)).collect::<Vec<_>>().join(" ")
}


/// What a service sign calls a kind of area.
fn area_label(style: &Style, kind: u8) -> &'static str {
    let w = &style.words;
    match kind {
        EXIT_SERVICES => w.services,
        EXIT_PARKING_AREA => w.parking,
        EXIT_WELCOME_CENTER => w.welcome,
        _ => w.rest_area,
    }
}

/// A colour darkened, about an outline.
fn darker(c: u32) -> u32 {
    let k = |shift: u32| (((c >> shift) & 0xFF) * 35 / 100) << shift;
    0xFF00_0000 | k(0) | k(8) | k(16)
}

/// A colour faded, for what the route doesn't take.
fn faded(c: u32) -> u32 {
    (c & 0x00FF_FFFF) | 0x5900_0000
}

/// What a kind of area is called, where it has no name of its own.
pub fn area_name(kind: u8) -> &'static str {
    match kind {
        EXIT_SERVICES => "Services",
        EXIT_PARKING_AREA => "Parking Area",
        EXIT_WELCOME_CENTER => "Welcome Center",
        _ => "Rest Area",
    }
}

/// A row's height: taller with an area's chip.
fn row_height(row: &Upcoming) -> f32 {
    if row.area != 0 { ROW + CHIP_ROW } else { ROW }
}

/// How many rows fit above the bottom margin, under the header.
pub fn capacity(viewport: [f32; 2], ratio: f32) -> usize {
    let usable = viewport[1] / ratio - 2.0 * MARGIN - HEADER - GAP - 80.0;
    (usable / (ROW + GAP)).floor().clamp(0.0, 10.0) as usize
}

/// Lettering in a script the sign faces lack (Thai, Arabic, Devanagari…),
/// set from the system's fonts by the interface: its pen (the left end of
/// its baseline, px), em (px), and colour, as a sign glyph's.
#[derive(Clone, Debug, PartialEq)]
pub struct Lettering {
    pub text: String,
    pub pen: [f32; 2],
    pub size: f32,
    pub color: u32,
}

/// The system's fonts, for the scripts the sign faces lack, and the
/// lettering set in them.
pub struct System<'a> {
    pub fonts: &'a mut Fonts,
    pub out: &'a mut Vec<Lettering>,
}

/// The system's capitals, as much of their em.
const SYSTEM_CAP: f32 = 0.714;

/// Which face lettering takes: the sign's series, its country's own
/// script's face, or the system's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Face {
    Series,
    Own(u8),
    System,
}

struct Ctx<'a> {
    signs: &'a Signs,
    r: f32,
    glyphs: &'a mut Vec<SignGlyph>,
    rects: &'a mut Vec<RectInstance>,
    style: Style,
    /// The sign being lettered's.
    colors: Colors,
    system: Option<(std::cell::RefCell<&'a mut Fonts>, &'a mut Vec<Lettering>)>,
}

impl Ctx<'_> {
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: u32) {
        self.rects.push(RectInstance { rect: [x0, y0, x1, y1], color, radius: 5.0 * self.r, _pad: [0.0; 2] });
    }

    /// Letter text with its left end at `x`, its capitals centred on `cy`.
    fn text(&mut self, series: u8, text: &str, x: f32, cy: f32, cap: f32) -> f32 {
        let ink = self.colors.ink;
        self.lettered(series, text, x, cy, cap * self.r, ink, true)
    }

    fn measure(&self, series: u8, text: &str, cap: f32) -> f32 {
        self.runs(series, text).into_iter().map(|(face, run)| self.width(series, face, &run, cap * self.r)).sum()
    }

    /// A run's width in a face, its capitals `cap` px.
    fn width(&self, series: u8, face: Face, run: &str, cap: f32) -> f32 {
        match face {
            Face::Series => self.signs.measure(series, run, cap),
            Face::Own(f) => self.signs.measure(f, run, cap / CJK_CAP),
            Face::System => self.system.as_ref().map_or(0.0, |s| s.0.borrow_mut().shape(run, cap / SYSTEM_CAP, Weight::Bold, false).width),
        }
    }

    /// `text` in runs of a face each: the series' where it has the
    /// character, else the country's own script's, else the system's.
    fn runs(&self, series: u8, text: &str) -> Vec<(Face, String)> {
        let own = self.style.cjk.filter(|&f| self.signs.has_face(f));
        let mut out: Vec<(Face, String)> = Vec::new();
        for c in text.chars() {
            let face = match own {
                _ if self.signs.letters(series, c) => Face::Series,
                Some(f) if self.signs.has(f, c) => Face::Own(f),
                _ if self.system.is_some() => Face::System,
                _ => Face::Series,
            };
            match out.last_mut() {
                Some((k, run)) if *k == face || c == ' ' => run.push(c),
                _ => out.push((face, c.to_string())),
            }
        }
        out
    }

    /// Letter text in `series`, its country's own script in its face (its
    /// Latin capitals as tall as `CJK_CAP` of that face's em), what neither
    /// has in the system's, capitals `cap` px tall centred on `cy`;
    /// measured alone where `draw` is false.
    #[allow(clippy::too_many_arguments)]
    fn lettered(&mut self, series: u8, text: &str, x: f32, cy: f32, cap: f32, ink: u32, draw: bool) -> f32 {
        let mut pen = x;
        for (face, run) in self.runs(series, text) {
            if !draw {
                pen += self.width(series, face, &run, cap);
                continue;
            }
            pen += match face {
                // The em square centred on `cy`: its baseline 0.12 above its foot.
                Face::Own(f) => {
                    let em = cap / CJK_CAP;
                    self.signs.text(f, &run, [pen, cy + 0.38 * em], em, ink, self.glyphs)
                }
                Face::Series => self.signs.text(series, &run, [pen, cy + cap * 0.5], cap, ink, self.glyphs),
                Face::System => {
                    let w = self.width(series, face, &run, cap);
                    if let Some((_, out)) = &mut self.system {
                        out.push(Lettering { text: run, pen: [pen, cy + cap * 0.5], size: cap / SYSTEM_CAP, color: ink });
                    }
                    w
                }
            };
        }
        pen - x
    }

    /// A cardinal direction as guide signs letter it: the initial taller;
    /// in another script, as it's written.
    fn direction(&mut self, word: &str, x: f32, baseline: f32, cap: f32) -> f32 {
        if !word.is_ascii() {
            let ink = self.colors.ink;
            let cap = cap * self.r;
            return self.lettered(SERIES_EM, word, x, baseline - cap * 0.5, cap, ink, true);
        }
        let (first, rest) = word.split_at(1.min(word.len()));
        let big = cap * self.r;
        let ink = self.colors.ink;
        let w = self.signs.text(SERIES_EM, first, [x, baseline], big, ink, self.glyphs);
        w + self.signs.text(SERIES_EM, rest, [x + w, baseline], big * 0.8, ink, self.glyphs)
    }

    /// A cardinal direction plaque: the letter in green on white, as tall
    /// as a shield's legend; returns its width.
    fn plaque(&mut self, letter: &str, x: f32, cy: f32) -> f32 {
        let cap = TEXT_CAP * 0.9 * self.r;
        let w = self.measure(SERIES_EM, letter, TEXT_CAP * 0.9) + 8.0 * self.r;
        let h = SHIELD * 0.72 * self.r;
        self.rects.push(RectInstance { rect: [x, cy - h * 0.5, x + w, cy + h * 0.5], color: WHITE, radius: 3.0 * self.r, _pad: [0.0; 2] });
        let field = self.colors.field;
        self.lettered(SERIES_EM, letter, x + 4.0 * self.r, cy, cap, field, true);
        w
    }

    /// "TO", as before routes reached by way of the road, from `x`
    /// centred on `cy`; returns where what follows goes. Where signs say
    /// nothing, nothing.
    fn to(&mut self, x: f32, cy: f32) -> f32 {
        let Some(word) = self.style.words.to else { return x };
        let size = 11.0;
        let w = self.measure(SERIES_EM, word, size);
        self.text(SERIES_EM, word, x, cy, size);
        x + w + 5.0 * self.r
    }

    /// Routes reached by way of the road, from `x` centred on `cy`: after
    /// "TO", or in brackets, as the country's signs have them; returns the
    /// width used.
    fn reached(&mut self, routes: &[Route], x: f32, cy: f32) -> f32 {
        if !self.style.words.brackets {
            let after = self.to(x, cy);
            return after - x + self.shields(routes, after, cy);
        }
        let cap = TEXT_CAP * 1.1;
        let w = self.text(SERIES_EM, "(", x, cy, cap) + 2.0 * self.r;
        let w = w + self.shields(routes, x + w, cy);
        w + self.text(SERIES_EM, ")", x + w, cy, cap)
    }

    /// Shields side by side from `x`, centred on `cy`; returns the width
    /// used. Where signs letter their numbers instead, the numbers.
    fn shields(&mut self, routes: &[Route], x: f32, cy: f32) -> f32 {
        let mut cx = x;
        if self.style.routes_as_text {
            for route in routes {
                let cap = TEXT_CAP * 1.1 * self.r;
                cx += self.signs.text(SERIES_EM, &route.number, [cx, cy + cap * 0.5], cap, self.colors.routes, self.glyphs) + 6.0 * self.r;
            }
            return cx - x;
        }
        for route in routes {
            // Its numerals as tall as the text beside them; a plaqued or
            // tall marker in the room a sign's line has for it.
            let t = self.signs.template_index(route);
            let h = self.signs.fitted(t, SHIELD * self.r, TEXT_CAP * self.r, f32::INFINITY, SHIELD * PLAQUE_ROOM * self.r, 0.0);
            let w = self.signs.template_size(t, h)[0];
            self.signs.shield_from(t, route, [cx + w * 0.5, cy], h, self.glyphs);
            cx += w + 4.0 * self.r;
        }
        cx - x
    }
}

/// The FHWA series to try for guide sign text, widest first: E, then the
/// same alphabet progressively condensed.
const FIT_SERIES: [u8; 3] = [SERIES_E, SERIES_D, SERIES_C];

/// Fit text into `width`: in the widest series it fits whole, else with
/// only its first destination, else cut short in the narrowest.
fn fit(ctx: &Ctx, text: &str, cap: f32, width: f32) -> (u8, String) {
    let first = text.split_once(" / ").map(|(a, _)| a);
    for candidate in std::iter::once(text).chain(first) {
        for series in FIT_SERIES {
            if ctx.measure(series, candidate, cap) <= width {
                return (series, candidate.to_owned());
            }
        }
    }
    let series = SERIES_C;
    let mut s: String = first.unwrap_or(text).to_owned();
    while !s.is_empty() && ctx.measure(series, &format!("{s}..."), cap) > width {
        s.pop();
        // Not leaving a mark without what it's set on.
        while s.chars().last().is_some_and(is_mark) {
            s.pop();
        }
    }
    (series, format!("{}...", s.trim_end()))
}

/// Whether a character is set on the one before it, roughly: combining
/// diacritics, Hebrew and Arabic points, Indic signs and viramas, Thai,
/// Lao and Khmer vowels and tones.
fn is_mark(c: char) -> bool {
    let u = c as u32;
    let indic = (0x0900..0x0E00).contains(&u) && {
        let o = (u - 0x0900) % 0x80;
        o <= 3 || (0x3A..=0x4F).contains(&o) || (0x51..=0x57).contains(&o) || (0x62..=0x63).contains(&o)
    };
    indic
        || matches!(u, 0x0300..=0x036F | 0x0591..=0x05C7 | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06ED | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E | 0x0EB1 | 0x0EB4..=0x0EBC | 0x0EC8..=0x0ECD | 0x17B4..=0x17D3 | 0x17DD)
}

impl Ctx<'_> {
    /// A road's name as the country's signs letter it: abbreviated as
    /// English-speaking countries' are ("Grand River Ave"), else whole.
    fn abbr(&self, name: &str) -> String {
        if self.style.abbreviates { abbreviate(name) } else { name.to_owned() }
    }

    /// Destinations as a sign would letter them: each road name abbreviated.
    fn destinations(&self, text: &str) -> String {
        text.split(" / ").map(|t| self.abbr(t)).collect::<Vec<_>>().join(" / ")
    }
}

/// Lay out the column: a header naming the road and direction, then the
/// exits ahead, nearest at the bottom, in the sign system of the place the
/// nearest is in. `road_name` is the road's name and its romaji, where
/// signs give them (Japan's). Returns the rows a stop can be made at (by
/// index in `rows`), each with what's touched for it: a service row, or
/// the area's chip under an interchange's.
#[allow(clippy::too_many_arguments)]
pub fn exit_panel(
    signs: &Signs,
    road: &[(Route, u8)],
    rows: &[Upcoming],
    road_name: [&str; 2],
    viewport: [f32; 2],
    ratio: f32,
    glyphs: &mut Vec<SignGlyph>,
    rects: &mut Vec<RectInstance>,
    system: Option<System>,
) -> Vec<(usize, [f32; 4])> {
    let mut stops = Vec::new();
    if road.is_empty() {
        return stops;
    }
    let here = rows.first().map_or_else(|| annaiki_format::conventions::of_route_kind(road[0].0.kind), |r| r.conventions);
    if here.signs == SignSystem::Japan && japan::ready(signs) {
        return japan::exit_panel(signs, road, rows, road_name, viewport, ratio, glyphs, rects);
    }
    let r = ratio;
    let style = style::style(here.signs);
    let mut ctx = Ctx { signs, r, glyphs, rects, style, colors: style.freeway, system: system.map(|s| (std::cell::RefCell::new(s.fonts), s.out)) };
    let x1 = viewport[0] - MARGIN * r;
    // At most about two fifths of a narrow screen.
    let x0 = x1 - (WIDTH * r).min(viewport[0] * 0.42);
    let mut y1 = viewport[1] - MARGIN * r;

    // As many rows as fit, nearest first; those serving an area as well
    // stand taller, with the area on a chip below.
    let mut budget = viewport[1] / r - 2.0 * MARGIN - HEADER - GAP - 80.0;
    // A junction with nothing to sign but the road's own route (where a
    // road meets its own elevated lanes) is left out.
    let own = |row: &Upcoming| {
        row.kind == EXIT_JUNCTION && row.number.is_empty() && row.text.is_empty() && row.routes.iter().all(|r| road.iter().any(|(o, _)| o.kind == r.kind && o.number == r.number && o.county == r.county))
    };
    let rows: Vec<(usize, &Upcoming)> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| !own(row))
        .take_while(|(_, row)| {
            budget -= row_height(row) + GAP;
            budget >= 0.0
        })
        .collect();
    for (i, row) in rows {
        let y0 = y1 - row_height(row) * r;
        // The junction's line, across the card's top.
        let cy = y0 + ROW * 0.5 * r;
        let service = matches!(row.kind, EXIT_REST_AREA | EXIT_SERVICES | EXIT_PARKING_AREA | EXIT_WELCOME_CENTER);
        if service && row.stop.is_some() {
            stops.push((i, [x0, y0, x1, y1]));
        }
        // The exit the route takes, outlined in white, rimmed dark so the
        // outline shows on a light map too.
        let row_style = style::style(row.conventions.signs);
        ctx.style = row_style;
        ctx.colors = if service { row_style.service } else { row_style.colors(&row.routes, true) };
        if row.taken {
            let (o, rim) = (3.0 * r, 4.5 * r);
            let (outer, inner) = if ctx.colors.field == WHITE { (BLACK, WHITE) } else { (darker(ctx.colors.field), WHITE) };
            ctx.rects.push(RectInstance { rect: [x0 - rim, y0 - rim, x1 + rim, y1 + rim], color: outer, radius: 8.5 * r, _pad: [0.0; 2] });
            ctx.rects.push(RectInstance { rect: [x0 - o, y0 - o, x1 + o, y1 + o], color: inner, radius: 7.0 * r, _pad: [0.0; 2] });
            if ctx.colors.field == WHITE {
                ctx.rects.push(RectInstance { rect: [x0 - 1.0 * r, y0 - 1.0 * r, x1 + 1.0 * r, y1 + 1.0 * r], color: BLACK, radius: 6.0 * r, _pad: [0.0; 2] });
            }
        }
        ctx.rect(x0, y0, x1, y1, ctx.colors.field);
        let mut x_text = x0 + PAD * r;
        // The exit number, as the country's signs show it: on a tab,
        // "EXIT" small over the number; in Mexico, black on its white
        // SALIDA panel; elsewhere in its own box.
        let (word, ink, plate) = match row_style.exit {
            Exit::Tab { word, boxed } => (word, ctx.colors.ink, boxed.map(|(field, ink)| (field, ink, None))),
            Exit::Below { word } => (word, BLACK, Some((WHITE, BLACK, None))),
            Exit::Plate { field, ink, border, word, .. } => {
                let ink = ink.unwrap_or(ctx.colors.ink);
                (word.unwrap_or(""), ink, Some((field.unwrap_or(ctx.colors.field), ink, border.or(Some(ink)).filter(|_| field.is_none() || border.is_some()))))
            }
        };
        if !row.number.is_empty() {
            // A square block, inset from the left as "EXIT" is from the top.
            let x = x0 + EXIT_INSET * r;
            let block = NUMBER_BLOCK * r;
            if let Some((field, _, border)) = plate {
                let inset = 3.0 * r;
                let rect = [x - inset, y0 + inset, x + block + inset, y0 + ROW * r - inset];
                if let Some(b) = border {
                    let o = 1.5 * r;
                    ctx.rects.push(RectInstance { rect: [rect[0] - o, rect[1] - o, rect[2] + o, rect[3] + o], color: b, radius: 4.0 * r, _pad: [0.0; 2] });
                }
                ctx.rects.push(RectInstance { rect, color: field, radius: 3.0 * r, _pad: [0.0; 2] });
            }
            // What the series doesn't letter at a number's head (高架 of
            // 高架59, an elevated road's exit) stands over it, as "EXIT" does.
            let whole: String = row.number.chars().filter(|c| !c.is_whitespace()).collect();
            let head = whole.char_indices().find(|&(_, c)| ctx.signs.letters(SERIES_D, c)).map_or(0, |(i, _)| i);
            let (word, number) = match whole.split_at(head) {
                (head, number) if !head.is_empty() && !number.is_empty() => (head, number),
                _ => (word, whole.as_str()),
            };
            let pictogram = word.is_empty() && matches!(row_style.exit, Exit::Plate { pictogram: true, .. });
            let small_cap = EXIT_CAP.min(EXIT_CAP * NUMBER_BLOCK / (ctx.measure(SERIES_D, word, EXIT_CAP) / r).max(1.0));
            let small = ctx.measure(SERIES_D, word, small_cap);
            let ink = plate.map_or(ink, |p| p.1);
            if !word.is_empty() {
                let cap = small_cap * r;
                ctx.lettered(SERIES_D, word, x + (block - small) * 0.5, y0 + EXIT_BASELINE * r - cap * 0.5, cap, ink, true);
            } else if pictogram {
                // The exit pictogram over the number.
                let size = EXIT_CAP * 1.6 * r;
                ctx.signs.arrow(ARROW_SLIGHT_RIGHT, [x + (block - size) * 0.5, y0 + EXIT_BASELINE * r - size * 0.8], size, ink, ctx.glyphs);
            }
            // Longer numbers ("106A", "647/648") step down through the
            // condensed series, and shrink only past the narrowest; centred
            // in the block, below what stands over them.
            let mut cap = NUMBER_CAP;
            let series = NUMBER_SERIES.into_iter().find(|&s| ctx.measure(s, number, cap) <= block).unwrap_or(SERIES_B);
            let mut w = ctx.measure(series, number, cap);
            if w > block {
                cap *= block / w;
                w = block;
            }
            let drop = if word.is_empty() && !pictogram { 0.0 } else { NUMBER_DROP * r };
            // Its ink centred, where the series letters it all.
            let pen = if number.chars().all(|c| ctx.signs.has(series, c)) {
                let [left, right] = ctx.signs.ink(series, number, cap * r);
                x + block * 0.5 - (left + right) * 0.5
            } else {
                x + (block - w) * 0.5
            };
            ctx.lettered(series, number, pen, cy + drop, cap * r, ink, true);
            x_text = x + block + 6.0 * r;
        }
        let mut x = x_text;
        let dist = row.conventions.distances.listed(row.distance as f64);
        let dist_w = ctx.measure(DISTANCE_SERIES, &dist, DISTANCE_CAP);
        let mut right = x1 - PAD * r - dist_w;
        ctx.text(DISTANCE_SERIES, &dist, right, cy, DISTANCE_CAP);
        // Closed: as a work zone's EXIT CLOSED panel says, black on orange.
        if row.closed {
            let cap = DISTANCE_CAP * 0.9;
            let closed = if row_style.words.closed.is_empty() { "CLOSED" } else { row_style.words.closed };
            let w = ctx.measure(SERIES_EM, closed, cap) + 10.0 * r;
            let h = SHIELD * 0.72 * r;
            let x0 = right - 8.0 * r - w;
            ctx.rects.push(RectInstance { rect: [x0, cy - h * 0.5, x0 + w, cy + h * 0.5], color: WORK_ORANGE, radius: 3.0 * r, _pad: [0.0; 2] });
            ctx.signs.text(SERIES_EM, closed, [x0 + 5.0 * r, cy + cap * r * 0.5], cap * r, BLACK, ctx.glyphs);
            right = x0;
        }
        if service {
            let label = area_label(&row_style, row.kind);
            let w = ctx.text(SERIES_EM, label, x, cy, TEXT_CAP);
            // Its own name, shorn of what the label already says.
            let name = short_name(&row.text);
            let room = right - 10.0 * r - (x + w + 8.0 * r);
            if !name.is_empty() && room > 30.0 * r {
                let (series, name) = fit(&ctx, &name, TEXT_CAP * 0.85, room);
                ctx.text(series, &name, x + w + 8.0 * r, cy, TEXT_CAP * 0.85);
            }
        } else {
            if !row.routes.is_empty() {
                x += ctx.shields(&row.routes[..row.routes.len().min(3)], x, cy) + 4.0 * r;
                // Joining a freeway: which way, on a plaque by the shield, so
                // "127 S Jackson" doesn't read as a street called S Jackson.
                if row.kind == EXIT_JUNCTION
                    && let Some(d) = row.routes.first().map(|r| r.direction).filter(|&d| d != 0)
                {
                    x += ctx.plaque(ctx.style.compass(d, false), x, cy) + 8.0 * r;
                }
            }
            let room = right - 10.0 * r - x;
            if room > 20.0 * r && !row.text.is_empty() {
                let (series, text) = fit(&ctx, &ctx.destinations(&row.text), TEXT_CAP, room);
                ctx.text(series, &text, x, cy, TEXT_CAP);
            }
            // The area it also serves: a service sign's chip below.
            if row.area != 0 {
                // Lettered as a service row of its own would be.
                let (cx0, cx1) = (x_text, x1 - EXIT_INSET * r);
                let (cy0, cy1) = (y1 - CHIP_ROW * r, y1 - EXIT_INSET * r);
                ctx.colors = row_style.service;
                ctx.rect(cx0, cy0, cx1, cy1, ctx.colors.field);
                if row.stop.is_some() {
                    stops.push((i, [cx0, cy0, cx1, cy1]));
                }
                let mid = (cy0 + cy1) * 0.5;
                let lx = cx0 + PAD * r;
                let w = ctx.text(SERIES_EM, area_label(&row_style, row.area), lx, mid, TEXT_CAP);
                let name = short_name(&row.area_name);
                let room = cx1 - PAD * r - (lx + w + 8.0 * r);
                if !name.is_empty() && room > 24.0 * r {
                    let (series, name) = fit(&ctx, &name, TEXT_CAP * 0.85, room);
                    ctx.text(series, &name, lx + w + 8.0 * r, mid, TEXT_CAP * 0.85);
                }
            }
        }
        y1 = y0 - GAP * r;
    }

    // The road: its shield and direction, like a pull-through sign.
    let y0 = y1 - HEADER * r;
    let cy = (y0 + y1) * 0.5;
    ctx.style = style;
    ctx.colors = style.colors(&road.iter().map(|r| r.0.clone()).collect::<Vec<_>>(), true);
    ctx.rect(x0, y0, x1, y1, ctx.colors.field);
    // Each concurrent route with its own direction, as an assembly would;
    // a road with no number, by its name.
    let mut x = x0 + PAD * r;
    if let Some((route, _)) = road.iter().find(|(r, _)| r.kind == SHIELD_NAMED) {
        let (series, name) = fit(&ctx, &ctx.abbr(&route.number), TEXT_CAP, x1 - PAD * r - x);
        ctx.text(series, &name, x, cy, TEXT_CAP);
        return stops;
    }
    for (route, dir) in road.iter().take(3) {
        let w = ctx.shields(std::slice::from_ref(route), x, cy);
        x += w + 4.0 * r;
        x += ctx.direction(ctx.style.compass(*dir, true), x, cy + TEXT_CAP * 0.5 * r, TEXT_CAP) + 12.0 * r;
        if x > x1 - 80.0 * r {
            break;
        }
    }
    stops
}

/// The arrow a step shows.
fn step_arrow(s: &Step, left_hand: bool) -> Option<u8> {
    let by_angle = |a: f64| match guidance::Direction::of(a) {
        guidance::Direction::Straight => ARROW_THROUGH,
        guidance::Direction::SlightLeft => ARROW_SLIGHT_LEFT,
        guidance::Direction::Left => ARROW_LEFT,
        guidance::Direction::SharpLeft => ARROW_SHARP_LEFT,
        guidance::Direction::SlightRight => ARROW_SLIGHT_RIGHT,
        guidance::Direction::Right => ARROW_RIGHT,
        guidance::Direction::SharpRight => ARROW_SHARP_RIGHT,
        guidance::Direction::UTurn if left_hand => ARROW_UTURN_RIGHT,
        guidance::Direction::UTurn => ARROW_UTURN_LEFT,
    };
    Some(match s.kind {
        Kind::Turn(_) | Kind::Roundabout(_) => by_angle(s.turn),
        Kind::Keep(left) | Kind::Exit(left) => if left { ARROW_SLIGHT_LEFT } else { ARROW_SLIGHT_RIGHT },
        Kind::UTurn => by_angle(180.0),
        Kind::Continue | Kind::Depart | Kind::Ferry => ARROW_THROUGH,
        Kind::Arrive(_) => return None,
    })
}

/// A lane's arrows, as `turn:lanes` gives them, each with the indications
/// it stands for; an unmarked lane goes straight on, and so does one
/// merging into its neighbor: it's no turn, and leads where that one does.
fn lane_arrows(lane: &Lane, left_hand: bool) -> Vec<(u8, u16)> {
    let mut out: Vec<(u8, u16)> = Vec::new();
    for (bits, arrow) in [
        (guidance::LANE_REVERSE, if left_hand { ARROW_UTURN_RIGHT } else { ARROW_UTURN_LEFT }),
        (guidance::LANE_SHARP_LEFT, ARROW_SHARP_LEFT),
        (guidance::LANE_LEFT, ARROW_LEFT),
        (guidance::LANE_SLIGHT_LEFT, ARROW_SLIGHT_LEFT),
        (guidance::LANE_THROUGH | guidance::LANE_MERGE_LEFT | guidance::LANE_MERGE_RIGHT, ARROW_THROUGH),
        (guidance::LANE_SLIGHT_RIGHT, ARROW_SLIGHT_RIGHT),
        (guidance::LANE_RIGHT, ARROW_RIGHT),
        (guidance::LANE_SHARP_RIGHT, ARROW_SHARP_RIGHT),
    ] {
        if lane.arrows & bits != 0 {
            match out.iter_mut().find(|o| o.0 == arrow) {
                Some(o) => o.1 |= bits,
                None => out.push((arrow, bits)),
            }
        }
    }
    if out.is_empty() {
        out.push((ARROW_THROUGH, guidance::LANE_THROUGH));
    }
    out
}

/// The next step, as the driver is shown it.
pub struct Guidance<'a> {
    pub step: &'a Step,
    /// The direction each of its routes is signed for, or 0.
    pub directions: Vec<u8>,
    /// Metres to it.
    pub distance: f64,
    /// The conventions of the place it's in.
    pub conventions: Conventions,
    /// Within its advance distance: the lanes are shown.
    pub lanes: bool,
    /// Its name and destination in romaji, where they're in Japanese.
    pub latin: [&'a str; 2],
}

/// The guidance card, top left, a guide sign over its arrow-per-lane
/// panel: for a freeway's exit or split, an advance guide sign (an exit
/// number tab abutting its top on the exit's side, the routes and
/// destinations, the distance); elsewhere the turn's arrow, the distance and
/// the road taken. A roundabout's signs are left in `diagrams` for the
/// interface to draw.
#[allow(clippy::too_many_arguments)]
pub fn guidance(signs: &Signs, gd: &Guidance, viewport: [f32; 2], ratio: f32, glyphs: &mut Vec<SignGlyph>, rects: &mut Vec<RectInstance>, diagrams: &mut Vec<Placed>, system: Option<System>) {
    if gd.conventions.signs == SignSystem::Japan && japan::ready(signs) {
        return japan::guidance(signs, gd, gd.latin, viewport, ratio, glyphs, rects, diagrams);
    }
    let r = ratio;
    let s = gd.step;
    let style = style::style(gd.conventions.signs);
    let mut ctx = Ctx { signs, r, glyphs, rects, style, colors: style.road, system: system.map(|s| (std::cell::RefCell::new(s.fonts), s.out)) };
    let x0 = MARGIN * r;
    let x1 = x0 + (WIDTH * r).min(viewport[0] * 0.46);
    let width = x1 - x0;
    let mut y = MARGIN * r;
    let distance = if gd.distance < 15.0 { "NOW".to_owned() } else { gd.conventions.distances.sign(gd.distance) };
    // Keeping to a freeway, while the keeping is still well ahead: on along
    // it, as a pull-through sign says.
    let keep_on = matches!(s.kind, Kind::Keep(_)) && s.freeway && s.exit.is_empty() && gd.distance > s.advance + 400.0;
    let arrow = if keep_on { Some(ARROW_THROUGH) } else { step_arrow(s, gd.conventions.drives_left) };
    // A split along a ramp, numbered, is signed as a freeway's is.
    let freeway = s.freeway || matches!(s.kind, Kind::Exit(_)) || (matches!(s.kind, Kind::Keep(_)) && !s.exit.is_empty());
    let lanes = if gd.lanes { &s.lanes[..] } else { &[] };
    // Mexico's exit number is a white SALIDA panel under the destination
    // sign, as wide as it (NOM-034-SCT2/SEDATU-2022 §6.4.1.3.4, §6.4.1.4.4).
    let below = matches!(style.exit, Exit::Below { .. });
    ctx.colors = style.colors(&s.routes, freeway);
    if freeway {
        if !s.exit.is_empty() && !below {
            // The exit number, on the side the exit leaves: on a tab
            // abutting the sign, or in its own box over it.
            let number = s.exit.replace(' ', "");
            let left = matches!(s.kind, Kind::Exit(true) | Kind::Keep(true));
            let th = 24.0 * r;
            let cap = 11.0;
            let sign = ctx.colors;
            let (word, boxed, field, ink, border, pictogram) = match style.exit {
                Exit::Tab { word, boxed } => (word, boxed, sign.field, sign.ink, None, false),
                Exit::Plate { field, ink, border, word, pictogram } => {
                    let ink = ink.unwrap_or(sign.ink);
                    (word.unwrap_or(""), None, field.unwrap_or(sign.field), ink, border.or(field.is_none().then_some(ink)), pictogram)
                }
                Exit::Below { .. } => unreachable!(),
            };
            let gap = 4.0 * r;
            let word_w = if word.is_empty() { 0.0 } else { ctx.measure(SERIES_EM, word, cap) + gap };
            let picto = if pictogram { 16.0 * r + gap } else { 0.0 };
            let number_w = ctx.measure(SERIES_EM, &number, cap) + if boxed.is_some() { 10.0 * r } else { 0.0 };
            let tw = word_w + picto + number_w + 2.0 * PAD * r;
            let (tx0, tx1) = if left { (x0, x0 + tw) } else { (x1 - tw, x1) };
            if let Some(b) = border {
                let o = 1.5 * r;
                ctx.rect(tx0 - o, y - o, tx1 + o, y + th + 6.0 * r, b);
            }
            ctx.rect(tx0, y, tx1, y + th + 6.0 * r, field);
            ctx.colors = Colors { field, ink, routes: ink };
            let mut tx = tx0 + PAD * r;
            if !word.is_empty() {
                tx += ctx.text(SERIES_EM, word, tx, y + th * 0.5, cap) + gap;
            }
            if pictogram {
                let size = 16.0 * r;
                ctx.signs.arrow(if left { ARROW_SLIGHT_LEFT } else { ARROW_SLIGHT_RIGHT }, [tx, y + th * 0.5 - size * 0.5], size, ink, ctx.glyphs);
                tx += size + gap;
            }
            if let Some((bf, bi)) = boxed {
                let h = cap * 1.5 * r;
                ctx.rects.push(RectInstance { rect: [tx, y + th * 0.5 - h * 0.5, tx + number_w, y + th * 0.5 + h * 0.5], color: bf, radius: h * 0.5, _pad: [0.0; 2] });
                ctx.colors = Colors { field: bf, ink: bi, routes: bi };
                tx += 5.0 * r;
            }
            ctx.text(SERIES_EM, &number, tx, y + th * 0.5, cap);
            ctx.colors = sign;
            y += th;
        }
        // The street it's signed for over the places, else its name.
        let mut destinations: Vec<String> = s.street.split(" / ").filter(|v| !v.is_empty()).map(|t| ctx.abbr(t)).collect();
        if !s.destination.is_empty() && !guidance::restates_routes(&s.destination, &s.routes) {
            destinations.extend(s.destination.split(" / ").map(|t| ctx.abbr(t)));
        }
        if destinations.is_empty() && !s.name.is_empty() {
            destinations.push(s.name.clone());
        }
        destinations.truncate(2);
        let shields = s.routes.len().min(3);
        let to = s.to_routes.len().min(3 - shields);
        let h = 2.0 * PAD + if shields + to > 0 { 38.0 } else { 0.0 } + destinations.len() as f32 * 24.0 + 30.0;
        let top = y;
        ctx.rect(x0, top, x1, top + h * r, ctx.colors.field);
        let mut cy = top + PAD * r;
        if shields + to > 0 {
            let mut x = x0 + PAD * r;
            // Each with its direction, as an assembly over the lanes has it.
            for (i, route) in s.routes[..shields].iter().enumerate() {
                x += ctx.shields(std::slice::from_ref(route), x, cy + 18.0 * r);
                match gd.directions.get(i).copied().filter(|&d| d != 0) {
                    Some(d) => x += ctx.direction(ctx.style.compass(d, true), x + 2.0 * r, cy + (18.0 + TEXT_CAP * 0.5) * r, TEXT_CAP) + 14.0 * r,
                    None => x += 4.0 * r,
                }
            }
            if to > 0 {
                ctx.reached(&s.to_routes[..to], x, cy + 18.0 * r);
            }
            cy += 38.0 * r;
        }
        for d in &destinations {
            let (series, text) = fit(&ctx, d, TEXT_CAP * 1.1, width - 2.0 * PAD * r);
            ctx.text(series, &text, x0 + PAD * r, cy + 11.0 * r, TEXT_CAP * 1.1);
            cy += 24.0 * r;
        }
        if let Some(a) = arrow {
            ctx.signs.arrow(a, [x0 + PAD * r, cy], 26.0 * r, ctx.colors.ink, ctx.glyphs);
        }
        let dw = ctx.measure(SERIES_EM, &distance, 13.0);
        ctx.text(SERIES_EM, &distance, x1 - PAD * r - dw, cy + 13.0 * r, 13.0);
        y = top + h * r + GAP * r;
        if let Exit::Below { word } = style.exit
            && !s.exit.is_empty()
        {
            let label = format!("{word} {}", s.exit.replace(' ', ""));
            let th = 26.0 * r;
            ctx.rect(x0, y, x1, y + th, WHITE);
            let cap = 11.0;
            let w = ctx.measure(SERIES_EM, &label, cap);
            ctx.signs.text(SERIES_EM, &label, [(x0 + x1 - w) * 0.5, y + th * 0.5 + cap * r * 0.5], cap * r, BLACK, ctx.glyphs);
            y += th + GAP * r;
        }
        lane_panel(&mut ctx, lanes, gd.conventions.drives_left, x0, x1, y);
    } else {
        // A conventional road's guide sign: the turn's arrow, the distance,
        // the road with its routes, as its signs name it, and under them
        // the places it's toward.
        let places = if s.destination.is_empty() || guidance::restates_routes(&s.destination, &s.routes) || s.street.is_empty() && s.name.is_empty() {
            String::new()
        } else {
            s.destination.split(" / ").take(2).map(|t| ctx.abbr(t)).collect::<Vec<_>>().join(" / ")
        };
        let h = if places.is_empty() { 78.0 } else { 100.0 } * r;
        ctx.rect(x0, y, x1, y + h, ctx.colors.field);
        let size = 58.0 * r;
        let at = [x0 + 10.0 * r, y + (h - size) * 0.5];
        match (&s.roundabout, arrow) {
            (Some(rb), _) => {
                let size = h - 8.0 * r;
                roundabout_sign(rb, [x0 + 6.0 * r, y + 4.0 * r, x0 + 6.0 * r + size, y + 4.0 * r + size], diagrams);
            }
            (None, Some(a)) => ctx.signs.arrow(a, at, size, ctx.colors.ink, ctx.glyphs),
            // Arriving: a destination's mark, a ring about a dot.
            (None, None) => {
                let (cx, cy, rad) = (at[0] + size * 0.5, at[1] + size * 0.5, size * 0.3);
                let disc = |ctx: &mut Ctx, rad: f32, color: u32| {
                    ctx.rects.push(RectInstance { rect: [cx - rad, cy - rad, cx + rad, cy + rad], color, radius: rad, _pad: [0.0; 2] });
                };
                let (field, ink) = (ctx.colors.field, ctx.colors.ink);
                disc(&mut ctx, rad, ink);
                disc(&mut ctx, rad * 0.68, field);
                disc(&mut ctx, rad * 0.36, ink);
            }
        }
        let tx = x0 + 80.0 * r;
        ctx.text(SERIES_EM, &distance, tx, y + 24.0 * r, 13.0);
        let mut nx = tx;
        let routes = &s.routes[..s.routes.len().min(2)];
        if !routes.is_empty() {
            // Each with its direction, as a trailblazer to a freeway has it.
            for (i, route) in routes.iter().enumerate() {
                nx += ctx.shields(std::slice::from_ref(route), nx, y + 55.0 * r) + 6.0 * r;
                if let Some(d) = gd.directions.get(i).copied().filter(|&d| d != 0) {
                    nx += ctx.direction(ctx.style.compass(d, true), nx, y + (55.0 + TEXT_CAP * 0.5) * r, TEXT_CAP) + 10.0 * r;
                }
            }
        } else if !s.to_routes.is_empty() {
            nx += ctx.reached(&s.to_routes[..s.to_routes.len().min(2)], nx, y + 55.0 * r) + 6.0 * r;
        }
        let label = match s.kind {
            Kind::Roundabout(n) => format!("Exit {n}  {}", ctx.abbr(&s.name)),
            Kind::Arrive(None) => "Destination".to_owned(),
            Kind::Arrive(Some(left)) => format!("Destination on {}", if left { "left" } else { "right" }),
            _ if !s.street.is_empty() => ctx.abbr(&s.street),
            _ if !s.name.is_empty() => ctx.abbr(&s.name),
            _ if guidance::restates_routes(&s.destination, &s.routes) => String::new(),
            _ => ctx.abbr(&s.destination),
        };
        let room = x1 - PAD * r - nx;
        if room > 20.0 * r && !label.is_empty() {
            let (series, text) = fit(&ctx, &label, TEXT_CAP * 1.1, room);
            ctx.text(series, &text, nx, y + 55.0 * r, TEXT_CAP * 1.1);
        }
        if !places.is_empty() {
            let (series, text) = fit(&ctx, &places, TEXT_CAP, x1 - PAD * r - tx);
            ctx.text(series, &text, tx, y + 80.0 * r, TEXT_CAP);
        }
        y += h + GAP * r;
        match &s.roundabout {
            // Lane by lane where every exit's lane is known, else none.
            Some(rb) => {
                if let Some(l) = rb.lanes.as_deref().filter(|_| gd.lanes) {
                    roundabout_lanes(&mut ctx, rb, l, x0, x1, y, diagrams);
                }
            }
            None => lane_panel(&mut ctx, lanes, gd.conventions.drives_left, x0, x1, y),
        }
    }
}

/// A roundabout's sign of its exits, Figure 2B-5's curved stem with every
/// exit's arrow on it and the one taken lit, not telling lanes apart; for
/// the interface to draw in `rect` (px).
fn roundabout_sign(rb: &guidance::Roundabout, rect: [f32; 4], out: &mut Vec<Placed>) {
    let turns: Vec<f32> = rb.turns().iter().map(|&t| t as f32).collect();
    let exits = (1u32 << turns.len()) - 1;
    out.push(Placed { rect, sign: Sign { turns, exits, taken: Some(rb.taken), clockwise: rb.clockwise, island: false } });
}

/// A roundabout's signs lane by lane, as over its lanes: each with the
/// exits its lane is for, the island on the inside lane's.
#[allow(clippy::too_many_arguments)]
fn roundabout_lanes(ctx: &mut Ctx, rb: &guidance::Roundabout, lanes: &[u32], x0: f32, x1: f32, y: f32, out: &mut Vec<Placed>) {
    let r = ctx.r;
    let turns: Vec<f32> = rb.turns().iter().map(|&t| t as f32).collect();
    let width = x1 - x0;
    let lane_w = (width / lanes.len() as f32).min(84.0 * r);
    let lh = 84.0 * r;
    ctx.rect(x0, y, x1, y + lh, ctx.colors.field);
    let start = x0 + (width - lane_w * lanes.len() as f32) * 0.5;
    let size = lh - 8.0 * r;
    let inside = if rb.clockwise { lanes.len() - 1 } else { 0 };
    for (i, &exits) in lanes.iter().enumerate() {
        let x = start + lane_w * (i as f32 + 0.5) - size * 0.5;
        let sign = Sign { turns: turns.clone(), exits, taken: (exits & 1 << rb.taken != 0).then_some(rb.taken), clockwise: rb.clockwise, island: i == inside };
        out.push(Placed { rect: [x, y + 4.0 * r, x + size, y + 4.0 * r + size], sign });
    }
}

/// Arrow per lane on green, as an overhead guide sign spans its lanes: the
/// lanes leading the route's way in white, the others faded.
fn lane_panel(ctx: &mut Ctx, lanes: &[Lane], left_hand: bool, x0: f32, x1: f32, y: f32) {
    if lanes.is_empty() {
        return;
    }
    let r = ctx.r;
    let width = x1 - x0;
    let lane_w = (width / lanes.len() as f32).min(64.0 * r);
    let lh = 60.0 * r;
    ctx.rect(x0, y, x1, y + lh, ctx.colors.field);
    let start = x0 + (width - lane_w * lanes.len() as f32) * 0.5;
    for (i, lane) in lanes.iter().enumerate() {
        let size = 44.0 * r;
        let lx = start + lane_w * (i as f32 + 0.5) - size * 0.5;
        // The way the route takes over the lane's others, which stay faded
        // beneath: a shared lane shows which of its movements is the one.
        let arrows = lane_arrows(lane, left_hand);
        for taken in [false, true] {
            for &(a, _) in arrows.iter().filter(|a| (a.1 & lane.taken != 0) == taken) {
                let ink = ctx.colors.ink;
                ctx.signs.arrow(a, [lx, y + (lh - size) * 0.5], size, if taken { ink } else { faded(ink) }, ctx.glyphs);
            }
        }
    }
}

/// A short status, bottom left: dark, lettered white.
pub fn status(signs: &Signs, text: &str, viewport: [f32; 2], ratio: f32, glyphs: &mut Vec<SignGlyph>, rects: &mut Vec<RectInstance>) {
    let r = ratio;
    let mut ctx = Ctx { signs, r, glyphs, rects, style: style::MUTCD, colors: style::MUTCD.road, system: None };
    let w = ctx.measure(SERIES_EM, text, TEXT_CAP) + 2.0 * PAD * r;
    let (x0, y1) = (MARGIN * r, viewport[1] - MARGIN * r);
    let y0 = y1 - 34.0 * r;
    ctx.rect(x0, y0, x0 + w, y1, 0xD820_1C1A);
    ctx.text(SERIES_EM, text, x0 + PAD * r, (y0 + y1) * 0.5, TEXT_CAP);
}
