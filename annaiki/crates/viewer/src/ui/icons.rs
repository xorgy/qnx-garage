//! The interface's icons, drawn from shapes on a 24 unit grid into the
//! glyph atlas at the size they're shown: crisp at any scale, one colour,
//! tinted when drawn.

use ab_glyph_rasterizer::{Point, Rasterizer, point};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum Icon {
    Search,
    Mic,
    Close,
    Back,
    Clock,
    Pin,
    /// A map marker's drop: the pin without its hole, and the rim round it.
    Drop,
    DropRim,
    Road,
    City,
    Locate,
    Fuel,
    Charging,
    Food,
    Coffee,
    Grocery,
    Lodging,
    Tree,
    Hospital,
    Bag,
    Plane,
    Train,
    Wrench,
    Flag,
    Plus,
    Stop,
    Home,
    Up,
    Down,
    Leaf,
}

/// Fills on the grid: the rasterizer counts windings, so shapes going one
/// way add up and a hole goes the other way.
struct Draw<'a> {
    r: &'a mut Rasterizer,
    s: f32,
}

const K: f32 = 0.552_284_8;

impl Draw<'_> {
    fn p(&self, x: f32, y: f32) -> Point {
        point(x * self.s + 1.0, y * self.s + 1.0)
    }

    /// A polygon, clockwise on screen unless a hole.
    fn poly(&mut self, pts: &[(f32, f32)], hole: bool) {
        let area: f32 = (0..pts.len()).map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
            a.0 * b.1 - b.0 * a.1
        }).sum();
        let mut v: Vec<(f32, f32)> = pts.to_vec();
        if (area > 0.0) == hole {
            v.reverse();
        }
        for i in 0..v.len() {
            let (a, b) = (v[i], v[(i + 1) % v.len()]);
            let (pa, pb) = (self.p(a.0, a.1), self.p(b.0, b.1));
            self.r.draw_line(pa, pb);
        }
    }

    fn circle(&mut self, cx: f32, cy: f32, r: f32, hole: bool) {
        let k = r * K;
        // Clockwise on screen: right, bottom, left, top.
        let mut q = [
            ((cx + r, cy), (cx + r, cy + k), (cx + k, cy + r), (cx, cy + r)),
            ((cx, cy + r), (cx - k, cy + r), (cx - r, cy + k), (cx - r, cy)),
            ((cx - r, cy), (cx - r, cy - k), (cx - k, cy - r), (cx, cy - r)),
            ((cx, cy - r), (cx + k, cy - r), (cx + r, cy - k), (cx + r, cy)),
        ];
        if hole {
            q.reverse();
            for c in &mut q {
                *c = (c.3, c.2, c.1, c.0);
            }
        }
        for (a, b, c, d) in q {
            let (pa, pb, pc, pd) = (self.p(a.0, a.1), self.p(b.0, b.1), self.p(c.0, c.1), self.p(d.0, d.1));
            self.r.draw_cubic(pa, pb, pc, pd);
        }
    }

    fn ring(&mut self, cx: f32, cy: f32, r: f32, w: f32) {
        self.circle(cx, cy, r + w * 0.5, false);
        self.circle(cx, cy, r - w * 0.5, true);
    }

    /// A line `w` wide with round ends.
    fn stroke(&mut self, a: (f32, f32), b: (f32, f32), w: f32) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l = (dx * dx + dy * dy).sqrt().max(1e-6);
        let (nx, ny) = (-dy / l * w * 0.5, dx / l * w * 0.5);
        self.poly(&[(a.0 + nx, a.1 + ny), (b.0 + nx, b.1 + ny), (b.0 - nx, b.1 - ny), (a.0 - nx, a.1 - ny)], false);
        self.circle(a.0, a.1, w * 0.5, false);
        self.circle(b.0, b.1, w * 0.5, false);
    }

    fn polyline(&mut self, pts: &[(f32, f32)], w: f32) {
        for p in pts.windows(2) {
            self.stroke(p[0], p[1], w);
        }
    }

    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, hole: bool) {
        self.poly(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)], hole);
    }

    /// A rounded rectangle, as a polygon with arcs of a few segments.
    fn rounded(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, hole: bool) {
        let mut pts = Vec::new();
        for (cx, cy, a0) in [(x1 - r, y0 + r, -90.0f32), (x1 - r, y1 - r, 0.0), (x0 + r, y1 - r, 90.0), (x0 + r, y0 + r, 180.0)] {
            for k in 0..=6 {
                let a = (a0 + k as f32 * 15.0).to_radians();
                pts.push((cx + r * a.cos(), cy + r * a.sin()));
            }
        }
        self.poly(&pts, hole);
    }

    /// An arc as a polyline stroke, degrees clockwise from east.
    fn arc(&mut self, cx: f32, cy: f32, r: f32, from: f32, to: f32, w: f32) {
        let n = (((to - from).abs() / 12.0).ceil() as usize).max(2);
        let pts: Vec<(f32, f32)> = (0..=n)
            .map(|k| {
                let a = (from + (to - from) * k as f32 / n as f32).to_radians();
                (cx + r * a.cos(), cy + r * a.sin())
            })
            .collect();
        self.polyline(&pts, w);
    }
}

/// The drop's head: its centre and radius, and its point, on the grid.
pub const DROP_HEAD: (f32, f32) = (12.0, 9.0);
const DROP_R: f32 = 7.0;
const DROP_TIP: f32 = 21.0;
/// Where the rimmed drop's point is, on the grid: where it touches.
pub const DROP_TIP_PX: f32 = 21.0 + DROP_RIM / 0.583_383;
/// The rim round a marker's drop.
const DROP_RIM: f32 = 1.5;

/// A teardrop grown by `grow` all round: a circle about the head, and a
/// point below it that its sides meet at tangents. Grown, the sides move
/// out by `grow` and the point down along its own bisector, so a rim of
/// even width goes all the way round.
fn drop_outline(d: &mut Draw, grow: f32) {
    let (c, r) = (DROP_HEAD, DROP_R + grow);
    let tip0 = DROP_TIP - c.1;
    // Half the point's angle, and the tangents' angle round from down.
    let half = (DROP_R / tip0).asin();
    let tip = c.1 + tip0 + grow / half.sin();
    let beta = (r / (tip - c.1)).acos();
    let mut pts = vec![(c.0, tip)];
    let n = 32;
    for k in 0..=n {
        let t = beta + (std::f32::consts::TAU - 2.0 * beta) * k as f32 / n as f32;
        pts.push((c.0 + r * t.sin(), c.1 + r * t.cos()));
    }
    d.poly(&pts, false);
}

/// Draw an icon into `r` at `scale` px per grid unit.
/// A sign's lines, cut square at their ends and round at their joins, its
/// heads and discs, filled as one shape where they overlap.
pub fn paint_shapes(r: &mut Rasterizer, scale: f32, s: &super::diagram::Shapes) {
    let mut d = Draw { r, s: scale };
    let w = s.half_width;
    for line in &s.lines {
        for (k, seg) in line.windows(2).enumerate() {
            let (a, b) = (seg[0], seg[1]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let l = (dx * dx + dy * dy).sqrt();
            if l < 1e-6 {
                continue;
            }
            let (nx, ny) = (-dy / l * w, dx / l * w);
            d.poly(&[(a[0] + nx, a[1] + ny), (b[0] + nx, b[1] + ny), (b[0] - nx, b[1] - ny), (a[0] - nx, a[1] - ny)], false);
            if k > 0 {
                d.circle(a[0], a[1], w, false);
            }
        }
    }
    for t in &s.heads {
        d.poly(&t.map(|p| (p[0], p[1])), false);
    }
    for &(c, radius) in &s.discs {
        d.circle(c[0], c[1], radius, false);
    }
}

/// Half a compass needle, north or south, turned `angle` radians clockwise.
pub fn paint_needle(r: &mut Rasterizer, scale: f32, angle: f32, north: bool) {
    let mut d = Draw { r, s: scale };
    let (s, c) = angle.sin_cos();
    let at = |x: f32, y: f32| (12.0 + x * c - y * s, 12.0 + x * s + y * c);
    let tip = if north { -10.5 } else { 10.5 };
    d.poly(&[at(0.0, tip), at(3.8, 0.0), at(-3.8, 0.0)], false);
}

pub fn paint(icon: Icon, r: &mut Rasterizer, scale: f32) {
    let mut d = Draw { r, s: scale };
    match icon {
        Icon::Search => {
            d.ring(10.5, 10.5, 6.2, 2.4);
            d.stroke((15.2, 15.2), (20.0, 20.0), 2.6);
        }
        Icon::Mic => {
            d.rounded(8.6, 2.5, 15.4, 14.5, 3.4, false);
            d.arc(12.0, 11.0, 6.2, 0.0, 180.0, 2.0);
            d.stroke((12.0, 17.4), (12.0, 21.0), 2.0);
            d.stroke((8.6, 21.0), (15.4, 21.0), 2.0);
        }
        Icon::Close => {
            d.stroke((6.5, 6.5), (17.5, 17.5), 2.4);
            d.stroke((17.5, 6.5), (6.5, 17.5), 2.4);
        }
        Icon::Back => d.polyline(&[(15.0, 5.0), (8.0, 12.0), (15.0, 19.0)], 2.6),
        Icon::Clock => {
            d.ring(12.0, 12.0, 8.0, 2.0);
            d.polyline(&[(12.0, 7.5), (12.0, 12.0), (15.2, 14.2)], 2.0);
        }
        Icon::Pin => {
            drop_outline(&mut d, 0.0);
            d.circle(DROP_HEAD.0, DROP_HEAD.1, 2.8, true);
        }
        Icon::Drop => drop_outline(&mut d, 0.0),
        Icon::DropRim => drop_outline(&mut d, DROP_RIM),
        Icon::Road => {
            d.poly(&[(9.0, 3.0), (11.0, 3.0), (8.5, 21.0), (4.0, 21.0)], false);
            d.poly(&[(13.0, 3.0), (15.0, 3.0), (20.0, 21.0), (15.5, 21.0)], false);
            d.rect(11.3, 5.0, 12.7, 8.0, false);
            d.rect(11.3, 11.0, 12.7, 14.0, false);
            d.rect(11.3, 17.0, 12.7, 20.5, false);
        }
        Icon::City => {
            d.rect(3.5, 9.0, 10.0, 21.0, false);
            d.rect(10.8, 3.5, 20.5, 21.0, false);
            for y in [6.5f32, 10.5, 14.5] {
                d.rect(13.0, y, 15.0, y + 2.0, true);
                d.rect(16.5, y, 18.5, y + 2.0, true);
            }
            d.rect(5.5, 12.0, 8.0, 14.0, true);
            d.rect(5.5, 16.0, 8.0, 18.0, true);
        }
        Icon::Locate => d.poly(&[(12.0, 2.5), (20.0, 21.0), (12.0, 16.8), (4.0, 21.0)], false),
        Icon::Fuel => {
            d.rounded(4.0, 3.0, 14.0, 21.0, 1.6, false);
            d.rect(6.2, 5.4, 11.8, 10.0, true);
            d.polyline(&[(14.0, 8.0), (17.5, 10.0), (17.5, 17.0), (19.0, 18.5), (20.0, 17.0), (20.0, 8.5), (17.5, 5.5)], 1.7);
        }
        Icon::Charging => d.poly(&[(13.5, 2.0), (5.5, 13.5), (11.0, 13.5), (9.5, 22.0), (18.5, 9.8), (12.8, 9.8)], false),
        Icon::Food => {
            for x in [6.0f32, 8.5, 11.0] {
                d.stroke((x, 3.0), (x, 8.0), 1.5);
            }
            d.poly(&[(5.25, 7.5), (11.75, 7.5), (11.0, 10.5), (9.6, 11.4), (9.6, 21.0), (7.4, 21.0), (7.4, 11.4), (6.0, 10.5)], false);
            d.poly(&[(15.0, 3.0), (17.2, 3.0), (19.0, 8.0), (19.0, 12.5), (17.4, 13.4), (17.4, 21.0), (15.0, 21.0)], false);
        }
        Icon::Coffee => {
            d.poly(&[(4.0, 9.0), (16.0, 9.0), (15.0, 18.0), (13.0, 20.0), (7.0, 20.0), (5.0, 18.0)], false);
            d.ring(17.0, 13.0, 2.6, 1.8);
            d.arc(8.0, 5.6, 1.6, -90.0, 90.0, 1.4);
            d.arc(12.0, 5.6, 1.6, -90.0, 90.0, 1.4);
        }
        Icon::Grocery => {
            d.polyline(&[(2.5, 4.0), (5.5, 4.0), (7.6, 15.0), (18.0, 15.0)], 1.9);
            d.poly(&[(6.4, 6.5), (20.5, 6.5), (18.8, 12.6), (7.6, 12.6)], false);
            d.circle(8.6, 19.0, 1.8, false);
            d.circle(16.8, 19.0, 1.8, false);
        }
        Icon::Lodging => {
            d.rect(3.0, 5.0, 5.2, 20.0, false);
            d.rect(3.0, 14.0, 21.0, 16.4, false);
            d.rect(18.8, 10.0, 21.0, 20.0, false);
            d.circle(8.6, 10.6, 2.2, false);
            d.rounded(11.6, 8.2, 21.0, 13.4, 2.0, false);
        }
        Icon::Tree => {
            d.circle(12.0, 9.0, 6.4, false);
            d.rect(10.9, 13.0, 13.1, 21.5, false);
        }
        Icon::Hospital => {
            d.rect(9.8, 4.0, 14.2, 20.0, false);
            d.rect(4.0, 9.8, 20.0, 14.2, false);
        }
        Icon::Bag => {
            d.poly(&[(5.0, 8.0), (19.0, 8.0), (20.0, 21.0), (4.0, 21.0)], false);
            d.arc(12.0, 8.2, 3.6, 180.0, 360.0, 1.8);
        }
        Icon::Plane => d.poly(
            &[(12.0, 2.0), (13.5, 3.5), (13.5, 9.5), (21.0, 14.0), (21.0, 16.0), (13.5, 13.5), (13.5, 18.5), (16.0, 20.5), (16.0, 22.0), (12.0, 21.0), (8.0, 22.0), (8.0, 20.5), (10.5, 18.5), (10.5, 13.5), (3.0, 16.0), (3.0, 14.0), (10.5, 9.5), (10.5, 3.5)],
            false,
        ),
        Icon::Train => {
            d.rounded(5.5, 3.0, 18.5, 17.5, 3.0, false);
            d.rect(7.5, 5.5, 16.5, 10.5, true);
            d.circle(9.0, 14.0, 1.3, true);
            d.circle(15.0, 14.0, 1.3, true);
            d.stroke((8.5, 18.5), (6.5, 21.5), 1.8);
            d.stroke((15.5, 18.5), (17.5, 21.5), 1.8);
        }
        Icon::Wrench => {
            d.stroke((7.0, 17.0), (14.0, 10.0), 3.0);
            d.ring(16.5, 7.5, 3.4, 2.4);
            d.circle(5.8, 18.2, 2.2, false);
        }
        Icon::Flag => {
            d.stroke((6.0, 3.5), (6.0, 21.0), 2.0);
            d.poly(&[(6.0, 4.0), (18.5, 4.0), (16.0, 8.5), (18.5, 13.0), (6.0, 13.0)], false);
        }
        Icon::Plus => {
            d.stroke((12.0, 5.0), (12.0, 19.0), 2.4);
            d.stroke((5.0, 12.0), (19.0, 12.0), 2.4);
        }
        Icon::Stop => d.rounded(6.0, 6.0, 18.0, 18.0, 2.5, false),
        Icon::Up => d.polyline(&[(5.5, 15.0), (12.0, 8.5), (18.5, 15.0)], 2.6),
        Icon::Down => d.polyline(&[(5.5, 9.0), (12.0, 15.5), (18.5, 9.0)], 2.6),
        Icon::Leaf => {
            // Two arcs from the stalk to the tip, bowed out each side.
            let (a, b) = ((6.0f32, 18.0f32), (19.5f32, 4.5f32));
            let mut pts = Vec::new();
            for side in [1.0f32, -1.0] {
                for k in 0..=12 {
                    let t = if side > 0.0 { k as f32 / 12.0 } else { 1.0 - k as f32 / 12.0 };
                    let bow = (std::f32::consts::PI * t).sin() * 5.2 * side * std::f32::consts::FRAC_1_SQRT_2;
                    pts.push((a.0 + (b.0 - a.0) * t + bow, a.1 + (b.1 - a.1) * t + bow));
                }
            }
            d.poly(&pts, false);
            d.stroke((3.5, 20.5), (8.5, 15.5), 2.0);
        }
        Icon::Home => {
            d.poly(&[(12.0, 3.5), (21.0, 11.5), (19.0, 11.5), (19.0, 20.5), (5.0, 20.5), (5.0, 11.5), (3.0, 11.5)], false);
            d.rect(10.2, 14.0, 13.8, 20.5, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With ANNAIKI_ICON_SHEET set to a path, every icon large, in a row,
    /// to look at.
    #[test]
    fn sheet() {
        let Some(path) = std::env::var_os("ANNAIKI_ICON_SHEET") else { return };
        let icons = [
            Icon::Search, Icon::Mic, Icon::Close, Icon::Back, Icon::Clock, Icon::Pin, Icon::Drop, Icon::DropRim, Icon::Road, Icon::City, Icon::Locate, Icon::Fuel,
            Icon::Charging, Icon::Food, Icon::Coffee, Icon::Grocery, Icon::Lodging, Icon::Tree, Icon::Hospital, Icon::Bag, Icon::Plane,
            Icon::Train, Icon::Wrench, Icon::Flag, Icon::Plus, Icon::Stop, Icon::Home,
        ];
        let px = 96usize;
        let s = px + 2;
        let (w, h) = (s * icons.len(), s);
        let mut img = vec![255u8; w * h];
        for (k, &icon) in icons.iter().enumerate() {
            let mut r = Rasterizer::new(s, s);
            paint(icon, &mut r, px as f32 / 24.0);
            r.for_each_pixel_2d(|x, y, a| img[y as usize * w + k * s + x as usize] = 255 - (a.clamp(0.0, 1.0) * 255.0) as u8);
        }
        let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut enc = png::Encoder::new(file, w as u32, h as u32);
        enc.set_color(png::ColorType::Grayscale);
        enc.write_header().unwrap().write_image_data(&img).unwrap();
    }
}
