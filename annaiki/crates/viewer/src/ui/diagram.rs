//! Roundabout lane-use arrows, as the MUTCD draws them (Figure 2B-5, B:
//! curved-stem arrows), with an arrow for each exit pointing the way its
//! road goes. Proportions are the figure's, in units of the stem's width:
//! the stem bends out to the right and round the island anticlockwise; an
//! exit left of straight on leaves the bend where it heads that way, one
//! straight on bends back to the middle, one to the right curves off the
//! stem's foot.

/// What one sign shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Sign {
    /// Each exit as a turn from the way in, degrees, positive right, in
    /// the order passed.
    pub turns: Vec<f32>,
    /// The exits it has arrows for, a bit each.
    pub exits: u32,
    /// The exit the route takes, when it's one of them.
    pub taken: Option<usize>,
    /// Round clockwise, as where traffic keeps left.
    pub clockwise: bool,
    /// The central island drawn: the inside lane's sign, where every lane
    /// is known. It's lit when the lane leads the route's way.
    pub island: bool,
}

/// A sign to draw, and where (px).
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub rect: [f32; 4],
    pub sign: Sign,
}

/// Lines `half_width` either side, cut square at their ends and round at
/// their joins; arrowheads; discs.
#[derive(Clone, Debug, Default)]
pub struct Shapes {
    pub half_width: f32,
    pub lines: Vec<Vec<[f32; 2]>>,
    pub heads: Vec<[[f32; 2]; 3]>,
    pub discs: Vec<([f32; 2], f32)>,
    /// The bend round the island: its centre and its middle line's radius.
    pub bend: ([f32; 2], f32),
}

// Figure 2B-5 B, in stem widths, from the stem's foot, y down.

/// Up the stem to where it's furthest out to the right, heading up again.
const S_UP: f32 = 4.0;
const S_OUT: f32 = 1.28;
/// The bend round the island: its centre, left of the stem's furthest
/// point by its radius.
const BEND: f32 = 2.475;
/// The island, in the middle of the bend.
const ISLAND_RADIUS: f32 = 0.855;
/// Straight on: straight from the bend back to the middle to the head.
const THROUGH_STRAIGHT: f32 = 0.754;
const HEAD_LENGTH: f32 = 2.0;
const HEAD_HALF_WIDTH: f32 = 1.3;
/// A right turn off the foot: straight, then round this radius.
const RIGHT_STRAIGHT: f32 = 0.67;
const RIGHT_RADIUS: f32 = 2.2;
/// An exit leaves the bend this far before heading its way, and peels off
/// outward round this radius, then runs straight this far to its head.
const PEEL: f32 = 35.0;
const PEEL_RADIUS: f32 = 1.2;
const PEEL_STRAIGHT: f32 = 0.6;
/// Turns nearer straight on than this go straight on.
const STRAIGHT: f32 = 12.0;
/// Turns right more than this leave from the foot.
const FROM_FOOT: f32 = 60.0;

type P = [f32; 2];

/// The unit vector of a heading, degrees clockwise from up.
fn unit(h: f32) -> P {
    let (s, c) = h.to_radians().sin_cos();
    [s, -c]
}

fn add(a: P, d: P, k: f32) -> P {
    [a[0] + d[0] * k, a[1] + d[1] * k]
}

fn cubic(p: [P; 4], n: usize) -> Vec<P> {
    (0..=n)
        .map(|k| {
            let t = k as f32 / n as f32;
            let u = 1.0 - t;
            let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            [(0..4).map(|i| p[i][0] * w[i]).sum(), (0..4).map(|i| p[i][1] * w[i]).sum()]
        })
        .collect()
}

/// The stem's S out to the right: the figure's centre line.
fn s_bend() -> Vec<P> {
    cubic([[0.0, 0.0], [0.0, -1.461], [0.386, -1.988], [0.737, -2.466]], 12)
        .into_iter()
        .chain(cubic([[0.737, -2.466], [1.021, -2.854], [S_OUT, -3.207], [S_OUT, -S_UP]], 12).into_iter().skip(1))
        .collect()
}

/// Round the bend's centre anticlockwise from its right (`phi` 90°,
/// clockwise from up) to `to`.
fn bend(to: f32) -> Vec<P> {
    let c = [S_OUT - BEND, -S_UP];
    let n = ((90.0 - to) / 4.0).ceil().max(1.0) as usize;
    (0..=n).map(|k| add(c, unit(90.0 - (90.0 - to) * k as f32 / n as f32), BEND)).collect()
}

/// From `from` heading `h0`, round to the right by `turn` degrees on
/// `radius`, then `straight` on; the points after `from`.
fn peel(from: P, h0: f32, turn: f32, radius: f32, straight: f32) -> Vec<P> {
    let c = add(from, unit(h0 + 90.0), radius);
    let n = (turn / 4.0).ceil().max(1.0) as usize;
    let mut out: Vec<P> = (1..=n).map(|k| add(c, unit(h0 - 90.0 + turn * k as f32 / n as f32), radius)).collect();
    let end = *out.last().unwrap();
    out.push(add(end, unit(h0 + turn), straight));
    out
}

/// A head with its base at `at`, pointing `h`.
fn head(at: P, h: f32) -> [P; 3] {
    let (u, side) = (unit(h), unit(h + 90.0));
    [add(at, u, HEAD_LENGTH), add(at, side, HEAD_HALF_WIDTH), add(at, side, -HEAD_HALF_WIDTH)]
}

/// An exit's arrow for a turn of `t`: its line from where it leaves the
/// stem, its head, and the stem's lines up to where it leaves.
fn exit(t: f32) -> (Vec<P>, [P; 3], Vec<Vec<P>>) {
    let s = s_bend();
    let top = *s.last().unwrap();
    if t > FROM_FOOT {
        // Off the foot, curving right.
        let c = [RIGHT_RADIUS, -RIGHT_STRAIGHT];
        let n = (t / 4.0).ceil() as usize;
        let mut line = vec![[0.0, 0.0]];
        line.extend((0..=n).map(|k| add(c, unit(-90.0 + t * k as f32 / n as f32), RIGHT_RADIUS)));
        let end = *line.last().unwrap();
        return (line, head(end, t), Vec::new());
    }
    if t > STRAIGHT {
        // Bearing right from the stem's furthest point.
        let mut line = vec![top];
        line.extend(peel(top, 0.0, t, BEND, PEEL_STRAIGHT));
        let end = *line.last().unwrap();
        return (line, head(end, t), vec![s]);
    }
    if t >= -STRAIGHT {
        // Back to the middle, and straight up: the S mirrored.
        let mut line: Vec<P> = s.iter().rev().map(|p| [p[0], -2.0 * S_UP - p[1]]).collect();
        let end = *line.last().unwrap();
        let base = [end[0], end[1] - THROUGH_STRAIGHT];
        line.push(base);
        return (line, head(base, 0.0), vec![s]);
    }
    // Round the bend, and peeling off outward to head its way; past the
    // way back, the way back.
    let t = t.max(-180.0);
    let line = bend(t - PEEL + 90.0);
    let from = *line.last().unwrap();
    // Out far enough for the whole head to clear the bend.
    let c = [S_OUT - BEND, -S_UP];
    let clear = |h: &[P; 3]| h.iter().all(|p| (p[0] - c[0]).hypot(p[1] - c[1]) > BEND + 0.6);
    let mut straight = PEEL_STRAIGHT;
    loop {
        let out = peel(from, t - PEEL, PEEL, PEEL_RADIUS, straight);
        let h = head(*out.last().unwrap(), t);
        if clear(&h) || straight > 4.0 {
            let mut line = line;
            line.extend(out);
            return (line, h, vec![s]);
        }
        straight += 0.1;
    }
}

/// Everything a sign draws, and the part of it the route takes: the stem
/// as far as the taken exit's arrow leaves it, and that arrow. Fitted to a
/// box 24 square, y down.
pub fn shapes(sign: &Sign) -> (Shapes, Shapes) {
    let (mut all, mut taken) = (Shapes::default(), Shapes::default());
    let turn = |t: f32| if sign.clockwise { -t } else { t };
    let mut stem: Vec<Vec<P>> = Vec::new();
    for i in (0..sign.turns.len()).filter(|&i| sign.exits & 1 << i != 0) {
        let (line, h, from) = exit(turn(sign.turns[i]));
        if sign.taken == Some(i) {
            taken.lines.extend(from.iter().cloned());
            taken.lines.push(line.clone());
            taken.heads.push(h);
        }
        for f in from {
            if !stem.contains(&f) {
                stem.push(f);
            }
        }
        all.lines.push(line);
        all.heads.push(h);
    }
    all.lines.extend(stem);
    if sign.island {
        let island = ([S_OUT - BEND, -S_UP], ISLAND_RADIUS);
        all.discs.push(island);
        // Lit with its lane, where its lane leads the route's way.
        if sign.taken.is_some() {
            taken.discs.push(island);
        }
    }
    all.bend = ([S_OUT - BEND, -S_UP], BEND);
    taken.bend = all.bend;
    fit(sign.clockwise, &mut all, &mut taken);
    (all, taken)
}

/// Clear round a sign in its box, grid units.
const MARGIN: f32 = 0.8;

/// Scale and place the shapes in the 24 unit box, centred across and on
/// its bottom; mirrored where they go clockwise.
fn fit(mirror: bool, all: &mut Shapes, taken: &mut Shapes) {
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    let mut grow = |p: P, r: f32| {
        lo = [lo[0].min(p[0] - r), lo[1].min(p[1] - r)];
        hi = [hi[0].max(p[0] + r), hi[1].max(p[1] + r)];
    };
    all.lines.iter().flatten().for_each(|&p| grow(p, 0.5));
    all.heads.iter().flatten().for_each(|&p| grow(p, 0.0));
    all.discs.iter().for_each(|&(c, r)| grow(c, r));
    hi[1] = hi[1].max(0.0);
    let room = 24.0 - 2.0 * MARGIN;
    let k = (room / (hi[0] - lo[0])).min(room / (hi[1] - lo[1]));
    let x0 = 12.0 - (lo[0] + hi[0]) * 0.5 * k;
    let place = |p: &mut P| {
        let x = x0 + p[0] * k;
        *p = [if mirror { 24.0 - x } else { x }, 24.0 - MARGIN + (p[1] - hi[1]) * k];
    };
    for s in [all, taken] {
        s.half_width = 0.5 * k;
        place(&mut s.bend.0);
        s.bend.1 *= k;
        s.lines.iter_mut().flatten().for_each(place);
        s.heads.iter_mut().flatten().for_each(place);
        s.discs.iter_mut().for_each(|d| {
            place(&mut d.0);
            d.1 *= k;
        });
    }
}

/// Where each exit's arrow points, and its tip: (tip x, tip y, heading).
pub fn tips(sign: &Sign) -> Vec<[f32; 3]> {
    let (all, _) = shapes(sign);
    all.heads.iter().map(|h| [h[0][0], h[0][1], (h[0][0] - (h[1][0] + h[2][0]) * 0.5).atan2((h[1][1] + h[2][1]) * 0.5 - h[0][1]).to_degrees()]).collect()
}

/// `shapes` as coverage, `px` square with a pixel's margin, a byte a pixel,
/// rows from the top.
pub fn coverage(shapes: &Shapes, px: u32) -> Vec<u8> {
    let mut r = ab_glyph_rasterizer::Rasterizer::new(px as usize + 2, px as usize + 2);
    super::icons::paint_shapes(&mut r, px as f32 / 24.0, shapes);
    let mut out = vec![0u8; ((px + 2) * (px + 2)) as usize];
    r.for_each_pixel(|i, a| out[i] = (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
    out
}
