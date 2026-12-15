//! Japan's sign system, for the guidance card and the exit list, after
//! MLIT's guide signs (道路標識令, 案内標識): blue on ordinary roads and green
//! on expressways, lettered in white; Japanese in a rounded gothic on blue
//! and a square one on green, its romaji under it in a condensed gothic;
//! exit numbers boxed in white in the sign's own colour; distances in whole
//! kilometres or round metres, the unit set small after the figure; and
//! lane-use panels with their lanes lined off.

use super::*;
use annaiki_format::conventions::Conventions;

/// The chart's blue and green (道路標識一覧).
pub const BLUE: u32 = 0xFFB7_631C;
pub const GREEN: u32 = 0xFF50_A600;
/// Green darkened, about an outline.
const GREEN_RIM: u32 = 0xFF1E_4000;

/// Whether the archive letters Japan's signs.
pub fn ready(signs: &Signs) -> bool {
    signs.has_face(FACE_JP_GOTHIC) && signs.has_face(FACE_CONDENSED)
}

/// The face Japanese is lettered in on a sign of this colour.
fn face(expressway: bool) -> u8 {
    if expressway { FACE_JP_GOTHIC } else { FACE_JP_ROUNDED }
}

/// An exit number's capital height in the list, logical px: its box's
/// height (22) by `number_box`'s 0.62.
const NUMBER_CAP: f32 = 22.0 * 0.62;
/// Romaji under Japanese of em `size`: its capitals this much of it.
const ROMAJI_CAP: f32 = 0.36;
/// Latin and figures set among Japanese: capitals this much of its em.
const INLINE_CAP: f32 = 0.7;

impl Ctx<'_> {
    /// Japanese lettered in `face` (its Latin and figures in the condensed
    /// gothic, as tall as its capitals sit among the Japanese) at em `size`
    /// logical px, centred on `cy`, from `x`; returns its width. Measures
    /// alone where `draw` is false.
    #[allow(clippy::too_many_arguments)]
    fn japanese(&mut self, face: u8, text: &str, x: f32, cy: f32, size: f32, color: u32, draw: bool) -> f32 {
        let face = if self.signs.has_face(face) { face } else { FACE_JP_GOTHIC };
        let em = size * self.r;
        // The em square centred on `cy`: its baseline 0.12 above its foot.
        let baseline = cy + 0.38 * em;
        let mut pen = x;
        let mut run = String::new();
        let mut latin = String::new();
        let flush = |ctx: &mut Ctx, run: &mut String, latin: &mut String, pen: &mut f32| {
            if !run.is_empty() {
                *pen += if draw {
                    ctx.signs.text(face, run, [*pen, baseline], em, color, ctx.glyphs)
                } else {
                    ctx.signs.measure(face, run, em)
                };
                run.clear();
            }
            if !latin.is_empty() {
                let cap = em * INLINE_CAP;
                *pen += if draw {
                    ctx.signs.text(FACE_CONDENSED, latin, [*pen, baseline], cap, color, ctx.glyphs)
                } else {
                    ctx.signs.measure(FACE_CONDENSED, latin, cap)
                };
                latin.clear();
            }
        };
        for c in text.chars() {
            if self.signs.has(face, c) {
                if !latin.is_empty() {
                    flush(self, &mut String::new(), &mut latin, &mut pen);
                }
                run.push(c);
            } else {
                if !run.is_empty() {
                    flush(self, &mut run, &mut String::new(), &mut pen);
                }
                latin.push(c);
            }
        }
        flush(self, &mut run, &mut latin, &mut pen);
        pen - x
    }

    fn japanese_width(&mut self, face: u8, text: &str, size: f32) -> f32 {
        self.japanese(face, text, 0.0, 0.0, size, 0, false)
    }

    /// Romaji at a capital height, centred on `cy`, from `x`.
    fn romaji(&mut self, text: &str, x: f32, cy: f32, cap: f32, color: u32) -> f32 {
        let cap = cap * self.r;
        self.signs.text(FACE_CONDENSED, text, [x, cy + cap * 0.5], cap, color, self.glyphs)
    }

    /// Names in Japanese with their romaji under them, the pair centred on
    /// `cy`, from `x`, shrunk to fit `room` px, as the best of Japan's
    /// signs set a list: each name's romaji centred under it, 中黒 between
    /// the Japanese and a slash between the romaji, one over the other.
    /// Where the romaji doesn't go name by name (`latin` isn't one to a
    /// name), it's centred under the lot. Returns the width used.
    #[allow(clippy::too_many_arguments)]
    fn bilingual(&mut self, face: u8, jp: &[&str], latin: &[&str], x: f32, cy: f32, size: f32, room: f32) -> f32 {
        let paired = latin.len() == jp.len();
        // Each name's width, its column's, the separators' column's, and
        // the whole's, at an em.
        let measure = |ctx: &mut Ctx, jp: &[&str], latin: &[&str], s: f32| {
            let cap = s * ROMAJI_CAP * ctx.r;
            let j: Vec<f32> = jp.iter().map(|t| ctx.japanese_width(face, t, s)).collect();
            let l: Vec<f32> = latin.iter().map(|t| ctx.signs.measure(FACE_CONDENSED, t, cap)).collect();
            let cols: Vec<f32> = if paired { j.iter().zip(&l).map(|(a, b)| a.max(*b)).collect() } else { j.clone() };
            let sep = ctx.japanese_width(face, "・", s).max(ctx.signs.measure(FACE_CONDENSED, "/", cap) + 1.4 * cap);
            let whole = cols.iter().sum::<f32>() + sep * (cols.len().max(1) - 1) as f32;
            let lines = if paired { whole } else { whole.max(ctx.signs.measure(FACE_CONDENSED, &latin.join(" / "), cap)) };
            (j, l, cols, sep, lines)
        };
        let (mut jp, mut latin) = (jp, latin);
        let mut size = size;
        let mut m = measure(self, jp, latin, size);
        // Too long at its smallest: the first name alone.
        if m.4 * 0.6 > room && jp.len() > 1 {
            jp = &jp[..1];
            latin = if paired { &latin[..1] } else { &[] };
            m = measure(self, jp, latin, size);
        }
        if m.4 > room && m.4 > 0.0 {
            size *= (room / m.4).max(0.6);
            m = measure(self, jp, latin, size);
        }
        let (j, l, cols, sep, lines) = m;
        let rc = size * ROMAJI_CAP;
        let gap = if latin.is_empty() { 0.0 } else { (rc + 0.18 * size) * self.r };
        let (jy, ly) = (cy - gap * 0.5, cy + (0.5 * size + 0.1 * size) * self.r - gap * 0.5 + rc * 0.5 * self.r);
        let mut cx = x;
        for (i, t) in jp.iter().enumerate() {
            if i > 0 {
                let w = self.japanese_width(face, "・", size);
                self.japanese(face, "・", cx + (sep - w) * 0.5, jy, size, WHITE, true);
                if paired {
                    let w = self.signs.measure(FACE_CONDENSED, "/", rc * self.r);
                    self.romaji("/", cx + (sep - w) * 0.5, ly, rc, WHITE);
                }
                cx += sep;
            }
            self.japanese(face, t, cx + (cols[i] - j[i]) * 0.5, jy, size, WHITE, true);
            if paired {
                self.romaji(latin[i], cx + (cols[i] - l[i]) * 0.5, ly, rc, WHITE);
            }
            cx += cols[i];
        }
        if !paired && !latin.is_empty() {
            let text = latin.join(" / ");
            let w = self.signs.measure(FACE_CONDENSED, &text, rc * self.r);
            self.romaji(&text, x + (cx - x - w).max(0.0) * 0.5, ly, rc, WHITE);
        }
        lines
    }

    /// A distance as Japan's signs set it: the figure, then its unit small;
    /// right-aligned at `x1`, centred on `cy`. Returns its width.
    fn jp_distance(&mut self, m: f64, conventions: &Conventions, x1: f32, cy: f32, cap: f32) -> f32 {
        let (number, unit) = conventions.distances.sign_parts(m);
        let (big, small) = (cap * self.r, cap * 0.62 * self.r);
        let nw = self.signs.measure(FACE_CONDENSED, &number, big);
        let uw = self.signs.measure(FACE_CONDENSED, unit, small);
        let x0 = x1 - nw - uw - 1.5 * self.r;
        let baseline = cy + big * 0.5;
        self.signs.text(FACE_CONDENSED, &number, [x0, baseline], big, WHITE, self.glyphs);
        self.signs.text(FACE_CONDENSED, unit, [x0 + nw + 1.5 * self.r, baseline], small, WHITE, self.glyphs);
        x1 - x0
    }

    /// An exit number in a white box, in the sign's colour, its letters set
    /// small ("5B"); `h` the box's height. Returns the box's width.
    fn number_box(&mut self, number: &str, x: f32, cy: f32, h: f32, color: u32) -> f32 {
        let r = self.r;
        let body: String = number.chars().take_while(|c| !c.is_ascii_alphabetic() || number.starts_with(*c)).collect();
        let tail = &number[body.len()..];
        let (big, small) = (h * 0.62, h * 0.38);
        let w = self.signs.measure(FACE_CONDENSED, &body, big) + self.signs.measure(FACE_CONDENSED, tail, small);
        let bw = w + 8.0 * r;
        self.rects.push(RectInstance { rect: [x, cy - h * 0.5, x + bw, cy + h * 0.5], color: WHITE, radius: 2.0 * r, _pad: [0.0; 2] });
        let baseline = cy + big * 0.5;
        let used = self.signs.text(FACE_CONDENSED, &body, [x + 4.0 * r, baseline], big, color, self.glyphs);
        self.signs.text(FACE_CONDENSED, tail, [x + 4.0 * r + used, baseline], small, color, self.glyphs);
        bw
    }

    /// Route shields as Japan's signs set them, left to right from `x`,
    /// centred on `cy`: each in its own proportions, its family's numerals
    /// as tall as an exit number's or a national route's, standing no
    /// taller than a national route's marker; those in the sign's green
    /// set off from it by a white hairline. Returns their width.
    fn jp_shields(&mut self, routes: &[Route], x: f32, cy: f32) -> f32 {
        let r = self.r;
        let national = Route { kind: SHIELD_JP_NATIONAL, number: "1".into(), county: String::new(), direction: 0 };
        let cap = self.signs.number_cap(&national).map_or(NUMBER_CAP, |c| (c * SHIELD).min(NUMBER_CAP));
        let mut cx = x;
        for route in routes {
            let t = self.signs.template_index(route);
            let h = self.signs.fitted(t, SHIELD * r, cap * r, f32::INFINITY, SHIELD * r, 0.0);
            let w = self.signs.template_size(t, h)[0];
            let edge = if matches!(route.kind, SHIELD_JP_CREST | SHIELD_JP_EXPRESSWAY) { (WHITE, 0.6 * r) } else { (0, 0.0) };
            self.signs.outlined(route, [cx + w * 0.5, cy], h, edge, self.glyphs);
            cx += w + 4.0 * r;
        }
        cx - x
    }

    /// A white box holding a word ("JCT", "SA"), in the sign's colour.
    fn word_box(&mut self, word: &str, x: f32, cy: f32, h: f32, color: u32) -> f32 {
        let r = self.r;
        let cap = h * 0.55;
        let w = self.signs.measure(FACE_CONDENSED, word, cap) + 8.0 * r;
        self.rects.push(RectInstance { rect: [x, cy - h * 0.5, x + w, cy + h * 0.5], color: WHITE, radius: 2.0 * r, _pad: [0.0; 2] });
        self.signs.text(FACE_CONDENSED, word, [x + 4.0 * r, cy + cap * 0.5], cap, color, self.glyphs);
        w
    }
}

/// A name without what the list already says of it: "高樹町出口" →
/// "高樹町", "海老名SA (上り)" → "海老名".
fn plain(text: &str) -> String {
    let mut s = text.split(['(', '（']).next().unwrap_or("").trim().to_owned();
    for suffix in ["出入口", "出口", "入口", "ジャンクション", "JCT", "ＪＣＴ", "サービスエリア", "パーキングエリア", "SA", "PA", "ＳＡ", "ＰＡ", " 上り", " 下り"] {
        if let Some(rest) = s.strip_suffix(suffix) {
            s = rest.trim().to_owned();
        }
    }
    s
}

/// Romaji without what the list already says: "Ebina SA (Up)" → "Ebina";
/// an expressway's name as signs abbreviate it ("Hokuriku Expwy").
fn plain_latin(text: &str) -> String {
    let mut s = text.split('(').next().unwrap_or("").trim().to_owned();
    for suffix in [" Service Area", " Parking Area", " Junction", " JCT", " S.A.", " P.A.", " SA", " PA", " Exit", " Entrance"] {
        if let Some(rest) = s.strip_suffix(suffix) {
            s = rest.trim().to_owned();
        }
    }
    if let Some(rest) = s.strip_suffix(" Expressway") {
        s = format!("{rest} Expwy");
    }
    s
}

/// A list of names, each plain, and its romaji the same way, as `bilingual`
/// takes them: "北陸道 / 福井IC", "Hokuriku Expressway / Fukui IC".
fn names(text: &str, latin: &str) -> (Vec<String>, Vec<String>) {
    let jp: Vec<String> = text.split(" / ").map(plain).filter(|t| !t.is_empty()).collect();
    let latin: Vec<String> = latin.split(" / ").map(plain_latin).filter(|t| !t.is_empty()).collect();
    (jp, latin)
}

/// Borrowed, as `bilingual` takes them.
fn strs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

/// What a service area is, as its sign's box says.
fn area_word(kind: u8, text: &str) -> &'static str {
    match kind {
        EXIT_SERVICES => "SA",
        _ if text.contains("SA") || text.contains("サービス") => "SA",
        _ => "PA",
    }
}

/// The exit list, in Japan's way: as `super::exit_panel`.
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
) -> Vec<(usize, [f32; 4])> {
    let r = ratio;
    let mut ctx = Ctx { signs, r, glyphs, rects, style: style::MUTCD, colors: style::MUTCD.road, system: None };
    let x1 = viewport[0] - MARGIN * r;
    let x0 = x1 - (WIDTH * r).min(viewport[0] * 0.42);
    let mut y1 = viewport[1] - MARGIN * r;
    let mut budget = viewport[1] / r - 2.0 * MARGIN - HEADER - GAP - 80.0;
    let rows: Vec<&Upcoming> = rows
        .iter()
        .take_while(|_| {
            budget -= ROW + GAP;
            budget >= 0.0
        })
        .collect();
    let face = face(true);
    let mut stops = Vec::new();
    for (i, row) in rows.into_iter().enumerate() {
        let y0 = y1 - ROW * r;
        let cy = (y0 + y1) * 0.5;
        if row.taken {
            let (o, rim) = (3.0 * r, 4.5 * r);
            ctx.rects.push(RectInstance { rect: [x0 - rim, y0 - rim, x1 + rim, y1 + rim], color: GREEN_RIM, radius: 8.5 * r, _pad: [0.0; 2] });
            ctx.rects.push(RectInstance { rect: [x0 - o, y0 - o, x1 + o, y1 + o], color: WHITE, radius: 7.0 * r, _pad: [0.0; 2] });
        }
        ctx.rect(x0, y0, x1, y1, GREEN);
        let mut x = x0 + PAD * r;
        let service = matches!(row.kind, EXIT_REST_AREA | EXIT_SERVICES | EXIT_PARKING_AREA | EXIT_WELCOME_CENTER);
        if service && row.stop.is_some() {
            stops.push((i, [x0, y0, x1, y1]));
        }
        let boxed = 22.0 * r;
        let junction = row.kind == EXIT_JUNCTION || row.text.ends_with("JCT") || row.text.ends_with("ジャンクション");
        if service {
            x += ctx.word_box(area_word(row.kind, &row.text), x, cy, boxed, GREEN) + 8.0 * r;
        } else if junction {
            x += ctx.word_box("JCT", x, cy, boxed, GREEN) + 8.0 * r;
        } else if !row.number.is_empty() {
            x += ctx.number_box(&row.number, x, cy, boxed, GREEN) + 8.0 * r;
        }
        let dw = ctx.jp_distance(row.distance as f64, &row.conventions, x1 - PAD * r, cy, DISTANCE_CAP * 1.05);
        let mut right = x1 - PAD * r - dw;
        if row.closed {
            let cap = DISTANCE_CAP * 0.9;
            let w = ctx.japanese_width(face, "閉鎖", cap * 1.3) + 10.0 * r;
            let h = SHIELD * 0.72 * r;
            let bx = right - 8.0 * r - w;
            ctx.rects.push(RectInstance { rect: [bx, cy - h * 0.5, bx + w, cy + h * 0.5], color: WORK_ORANGE, radius: 3.0 * r, _pad: [0.0; 2] });
            ctx.japanese(face, "閉鎖", bx + 5.0 * r, cy, cap * 1.3, BLACK, true);
            right = bx;
        }
        if !service && !row.routes.is_empty() {
            x += ctx.jp_shields(&row.routes[..row.routes.len().min(2)], x, cy) + 6.0 * r;
        }
        let room = right - 8.0 * r - x;
        if room > 20.0 * r {
            let (jp, latin) = names(&row.text, &row.text_latin);
            ctx.bilingual(face, &strs(&jp), &strs(&latin), x, cy, 17.0, room);
        }
        y1 = y0 - GAP * r;
    }

    // The road: its numbers, then its name, as a route sign over the
    // lanes gives them.
    let y0 = y1 - HEADER * r;
    let cy = (y0 + y1) * 0.5;
    ctx.rect(x0, y0, x1, y1, GREEN);
    let mut x = x0 + PAD * r;
    for (route, _) in road.iter().filter(|(r, _)| r.kind != SHIELD_NAMED).take(3) {
        x += ctx.jp_shields(std::slice::from_ref(route), x, cy) + 8.0 * r;
    }
    let room = x1 - PAD * r - x;
    if !road_name[0].is_empty() && room > 30.0 * r {
        let latin = plain_latin(road_name[1]);
        let latin: &[&str] = if latin.is_empty() { &[] } else { &[&latin] };
        ctx.bilingual(face, &[road_name[0]], latin, x, cy, 15.0, room);
    }
    stops
}

/// The guidance card, in Japan's way: as `super::guidance`. `latin` gives
/// the step's name and destination in romaji.
#[allow(clippy::too_many_arguments)]
pub fn guidance(
    signs: &Signs,
    gd: &Guidance,
    latin: [&str; 2],
    viewport: [f32; 2],
    ratio: f32,
    glyphs: &mut Vec<SignGlyph>,
    rects: &mut Vec<RectInstance>,
    diagrams: &mut Vec<Placed>,
) {
    let r = ratio;
    let s = gd.step;
    let conv = gd.conventions;
    let mut ctx = Ctx { signs, r, glyphs, rects, style: style::MUTCD, colors: style::MUTCD.road, system: None };
    let x0 = MARGIN * r;
    let x1 = x0 + (WIDTH * r).min(viewport[0] * 0.46);
    let mut y = MARGIN * r;
    let keep_on = matches!(s.kind, Kind::Keep(_)) && s.freeway && s.exit.is_empty() && gd.distance > s.advance + 400.0;
    let arrow = if keep_on { Some(ARROW_THROUGH) } else { step_arrow(s, conv.drives_left) };
    let expressway = s.freeway || matches!(s.kind, Kind::Exit(_)) || (matches!(s.kind, Kind::Keep(_)) && !s.exit.is_empty());
    let (color, face) = if expressway { (GREEN, face(true)) } else { (BLUE, face(false)) };
    let lanes = if gd.lanes { &s.lanes[..] } else { &[] };
    // What it's signed for: its first two destinations, else the road's
    // name.
    let (jp, romaji) = match s.kind {
        Kind::Arrive(_) => (vec!["目的地".to_owned()], vec!["Destination".to_owned()]),
        _ if !s.destination.is_empty() => {
            let (mut jp, mut romaji) = names(&s.destination, latin[1]);
            if romaji.len() == jp.len() {
                romaji.truncate(2);
            }
            jp.truncate(2);
            (jp, romaji)
        }
        _ => names(&s.name, latin[0]),
    };
    let h = 86.0 * r;
    let top = y;
    ctx.rect(x0, top, x1, top + h, color);
    // The arrow, at the sign's left, or the roundabout's diagram.
    let size = 56.0 * r;
    let at = [x0 + 10.0 * r, top + (h - size) * 0.5];
    match (&s.roundabout, arrow) {
        (Some(rb), _) => {
            let size = h - 8.0 * r;
            roundabout_sign(rb, [x0 + 6.0 * r, top + 4.0 * r, x0 + 6.0 * r + size, top + 4.0 * r + size], diagrams);
        }
        (None, Some(a)) => ctx.signs.arrow(a, at, size, WHITE, ctx.glyphs),
        (None, None) => {
            let (cx, cy, rad) = (at[0] + size * 0.5, at[1] + size * 0.5, size * 0.3);
            for (k, c) in [(1.0, WHITE), (0.68, color), (0.36, WHITE)] {
                ctx.rects.push(RectInstance { rect: [cx - rad * k, cy - rad * k, cx + rad * k, cy + rad * k], color: c, radius: rad * k, _pad: [0.0; 2] });
            }
        }
    }
    // Across its top, the exit's number boxed and the distance; under
    // them, where it goes, Japanese over romaji, with its routes.
    let tx = x0 + 78.0 * r;
    let band = top + 20.0 * r;
    if !s.exit.is_empty() {
        let w = ctx.number_box(&s.exit.replace(' ', ""), tx, band, 20.0 * r, color);
        ctx.japanese(face, "出口", tx + w + 6.0 * r, band, 14.0, WHITE, true);
    }
    if gd.distance < 15.0 {
        let w = ctx.japanese_width(face, "まもなく", 14.0);
        ctx.japanese(face, "まもなく", x1 - PAD * r - w, band, 14.0, WHITE, true);
    } else {
        ctx.jp_distance(gd.distance, &conv, x1 - PAD * r, band, 15.0);
    }
    let line = top + 58.0 * r;
    let mut lx = tx;
    let routes = &s.routes[..s.routes.len().min(2)];
    if !routes.is_empty() {
        lx += ctx.jp_shields(routes, lx, line) + 6.0 * r;
    }
    let room = x1 - PAD * r - lx;
    if room > 20.0 * r && !jp.is_empty() {
        ctx.bilingual(face, &strs(&jp), &strs(&romaji), lx, line, 21.0, room);
    }
    y = top + h + GAP * r;
    match &s.roundabout {
        Some(rb) => {
            if let Some(l) = rb.lanes.as_deref().filter(|_| gd.lanes) {
                roundabout_lanes(&mut ctx, rb, l, x0, x1, y, diagrams);
            }
        }
        None => lane_panel(&mut ctx, lanes, conv.drives_left, x0, x1, y, color),
    }
}

/// Japan's lane-use panel (進行方向別通行区分): an arrow per lane, white on
/// the sign's colour, the lanes lined off, dashed between and solid at the
/// edges; the lanes leading the route's way white, the others faded.
fn lane_panel(ctx: &mut Ctx, lanes: &[Lane], left_hand: bool, x0: f32, x1: f32, y: f32, color: u32) {
    if lanes.is_empty() {
        return;
    }
    let r = ctx.r;
    let width = x1 - x0;
    let lane_w = (width / lanes.len() as f32).min(64.0 * r);
    let lh = 64.0 * r;
    ctx.rect(x0, y, x1, y + lh, color);
    let start = x0 + (width - lane_w * lanes.len() as f32) * 0.5;
    let line = 2.0 * r;
    let (top, bottom) = (y + 6.0 * r, y + lh - 6.0 * r);
    for i in 0..=lanes.len() {
        let lx = start + lane_w * i as f32 - line * 0.5;
        if i == 0 || i == lanes.len() {
            ctx.rects.push(RectInstance { rect: [lx, top, lx + line, bottom], color: WHITE, radius: 0.0, _pad: [0.0; 2] });
        } else {
            let dash = 7.0 * r;
            let mut dy = top;
            while dy < bottom {
                ctx.rects.push(RectInstance { rect: [lx, dy, lx + line, (dy + dash).min(bottom)], color: WHITE, radius: 0.0, _pad: [0.0; 2] });
                dy += dash * 1.8;
            }
        }
    }
    for (i, lane) in lanes.iter().enumerate() {
        let size = 44.0 * r;
        let lx = start + lane_w * (i as f32 + 0.5) - size * 0.5;
        let arrows = lane_arrows(lane, left_hand);
        for taken in [false, true] {
            for &(a, _) in arrows.iter().filter(|a| (a.1 & lane.taken != 0) == taken) {
                ctx.signs.arrow(a, [lx, y + (lh - size) * 0.5], size, if taken { WHITE } else { faded(WHITE) }, ctx.glyphs);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_names() {
        assert_eq!(plain("高樹町出口"), "高樹町");
        assert_eq!(plain("海老名SA (上り)"), "海老名");
        assert_eq!(plain("三軒茶屋出入口"), "三軒茶屋");
        assert_eq!(plain_latin("Ebina SA (Up)"), "Ebina");
        assert_eq!(plain_latin("Hokuriku Expressway"), "Hokuriku Expwy");
        assert_eq!(plain_latin("Kanda P.A."), "Kanda");
        let (jp, latin) = names("北陸道 / 福井IC", "Hokuriku Expressway / Fukui IC");
        assert_eq!((jp, latin), (vec!["北陸道".to_owned(), "福井IC".to_owned()], vec!["Hokuriku Expwy".to_owned(), "Fukui IC".to_owned()]));
    }
}
