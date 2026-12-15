//! Drives along chosen routes as the viewer drives them, the car's motion
//! measured as a driver's is judged, and drawn over aerial imagery:
//! - its sideways pull against what drivers take at that speed, and how
//!   fast the pull changes (lateral jerk);
//! - weaving: the steering swung one way and back, again and again, as no
//!   driver steers;
//! - its body off the road's paved edges as its lanes have them, and
//!   over a corner's kerb turning (a kerb return of `KERB` m assumed);
//! - into the oncoming lanes turning onto or off a road both ways.
//!
//! `trace <file.akr> <trips.tsv> [--out dir] [--images] [--only name]`:
//! each line of the trips is `name<TAB>lon,lat<TAB>lon,lat`. Writes
//! `summary.tsv` and `findings.tsv`, and with `--images`, a picture of
//! each finding and each turn, named by trip, metres along and kind:
//! the route's line white, the lane meant cyan, the car's outline every
//! quarter second by its pull (green within what drivers take, through
//! yellow to red at half as much again), the kerb assumed orange.

use annaiki_itest::{Options, Sim};
use annaiki_route::file::VERTEX_LEFT_HAND;
use annaiki_route::plan::Route;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const DT: f64 = 1.0 / 60.0;
/// The car's body about its antenna (m): back to its rear, on to its
/// front, and half its width (a Camry, XV80).
const REAR: f64 = 1.35;
const FRONT: f64 = 3.55;
const HALF_WIDTH: f64 = 0.92;
/// A kerb return's radius turning a corner, m: the tight end of the
/// usual (a city's 3 to 15 m).
const KERB: f64 = 4.0;

/// The sideways pull drivers take at `v` m/s, m/s²: about 0.4 g in a
/// tight corner in town, falling to 0.2 g at freeway speeds (as the side
/// friction design tables and drivers' measured curves have it).
fn taken(v: f64) -> f64 {
    (4.0 - 0.07 * v).max(2.0)
}

#[derive(Clone, Copy)]
struct Tick {
    t: f64,
    along: f64,
    v: f64,
    at: [f64; 2],
    heading: f64,
    kappa: f64,
    /// Metres right of the line it means to be, and is.
    meant: f64,
    lateral: f64,
    edges: [f64; 2],
    two_way: bool,
    tracking: f64,
}

struct Finding {
    kind: &'static str,
    along: f64,
    at: [f64; 2],
    detail: String,
}

/// Metres east and north of `o` (degrees).
fn local(o: [f64; 2], p: [f64; 2]) -> [f64; 2] {
    [(p[0] - o[0]) * 111_320.0 * o[1].to_radians().cos(), (p[1] - o[1]) * 110_574.0]
}

fn unlocal(o: [f64; 2], q: [f64; 2]) -> [f64; 2] {
    [o[0] + q[0] / (111_320.0 * o[1].to_radians().cos()), o[1] + q[1] / 110_574.0]
}

fn degrees(c: [i32; 2]) -> [f64; 2] {
    [c[0] as f64 * 1e-7, c[1] as f64 * 1e-7]
}

/// Metres right of the route's line `at` is, by its nearest stretch
/// within 30 m of `along`.
fn beside(r: &Route, at: [f64; 2], along: f64) -> f64 {
    let mut best = (f64::INFINITY, 0.0);
    let first = r.along.partition_point(|&a| a < along - 30.0).saturating_sub(1);
    for i in first..r.line.len().saturating_sub(1) {
        if r.along[i] > along + 30.0 {
            break;
        }
        let (a, b) = (local(at, degrees(r.line[i])), local(at, degrees(r.line[i + 1])));
        let ab = [b[0] - a[0], b[1] - a[1]];
        let len2 = ab[0] * ab[0] + ab[1] * ab[1];
        if len2 < 1e-6 {
            continue;
        }
        let t = (-(a[0] * ab[0] + a[1] * ab[1]) / len2).clamp(0.0, 1.0);
        let d = (a[0] + ab[0] * t).hypot(a[1] + ab[1] * t);
        if d < best.0 {
            best = (d, -(a[0] * ab[1] - a[1] * ab[0]).signum() * d);
        }
    }
    best.1
}

fn bearing_over(r: &Route, d: f64, span: f64) -> f64 {
    let (a, _) = r.at((d.min(d + span)).clamp(0.0, r.meters));
    let (b, _) = r.at((d.max(d + span)).clamp(0.0, r.meters));
    let v = local(degrees(a), degrees(b));
    v[0].atan2(v[1]).to_degrees()
}

fn turn(a: f64, b: f64) -> f64 {
    (a - b + 540.0).rem_euclid(360.0) - 180.0
}

/// The car's outline at a tick: its corners (degrees), back left, front
/// left, front right, back right.
fn outline(k: &Tick) -> [[f64; 2]; 4] {
    let (s, c) = k.heading.to_radians().sin_cos();
    let f = [s, c];
    let r = [c, -s];
    let at = |a: f64, b: f64| unlocal(k.at, [f[0] * a + r[0] * b, f[1] * a + r[1] * b]);
    [at(-REAR, -HALF_WIDTH), at(FRONT, -HALF_WIDTH), at(FRONT, HALF_WIDTH), at(-REAR, HALF_WIDTH)]
}

/// A turn at a junction, as the corner's kerb is placed: the inside's
/// paved edges in and out meet at `corner`, rounded by a kerb of `KERB`
/// m about `centre`, between `tangents` (all metres from `origin`).
struct Corner {
    along: f64,
    sweep: f64,
    origin: [f64; 2],
    corner: [f64; 2],
    centre: [f64; 2],
    tangents: [[f64; 2]; 2],
    /// The inside edges' lines: a point on each, its direction, and the
    /// normal pointing off the road.
    lines: [([f64; 2], [f64; 2], [f64; 2]); 2],
}

impl Corner {
    /// How far into the kerb's corner `q` (degrees) is, m; negative on
    /// the road.
    fn into(&self, q: [f64; 2]) -> f64 {
        let q = local(self.origin, q);
        let off = |(p, _d, n): ([f64; 2], [f64; 2], [f64; 2])| (q[0] - p[0]) * n[0] + (q[1] - p[1]) * n[1];
        let (s1, s2) = (off(self.lines[0]), off(self.lines[1]));
        if s1 <= 0.0 || s2 <= 0.0 {
            return s1.min(s2);
        }
        // In the sliver the kerb leaves paved between the corner and its
        // arc: the kite corner, tangent, centre, tangent.
        let kite = [self.corner, self.tangents[0], self.centre, self.tangents[1]];
        let inside = (0..4).all(|i| {
            let (a, b) = (kite[i], kite[(i + 1) % 4]);
            let cross = (b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0]);
            cross * self.sweep.signum() <= 0.0
        }) || (0..4).all(|i| {
            let (a, b) = (kite[i], kite[(i + 1) % 4]);
            let cross = (b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0]);
            cross * self.sweep.signum() >= 0.0
        });
        if inside {
            let d = (q[0] - self.centre[0]).hypot(q[1] - self.centre[1]);
            KERB - d
        } else {
            s1.min(s2)
        }
    }
}

fn corners(r: &Route, ticks: &[Tick]) -> Vec<Corner> {
    let mut out = Vec::new();
    for i in 0..r.segments.len().saturating_sub(1) {
        let at = r.segment_end[i];
        if at < 20.0 || at > r.meters - 20.0 {
            continue;
        }
        let (b_in, b_out) = (bearing_over(r, at, -15.0), bearing_over(r, at, 15.0));
        let sweep = turn(b_out, b_in);
        if sweep.abs() < 35.0 || sweep.abs() > 150.0 {
            continue;
        }
        let tick = |d: f64| ticks.iter().min_by(|a, b| (a.along - d).abs().total_cmp(&(b.along - d).abs())).copied();
        let (Some(a), Some(b)) = (tick(at - 15.0), tick(at + 15.0)) else { continue };
        let origin = degrees(r.at(at).0);
        let dir = |b: f64| {
            let (s, c) = b.to_radians().sin_cos();
            [s, c]
        };
        let (da, db) = (dir(b_in), dir(b_out));
        // Normals right of each way.
        let (na, nb) = ([da[1], -da[0]], [db[1], -db[0]]);
        let side = sweep.signum();
        // The inside edges: right for a turn right.
        let (ea, eb) = if side > 0.0 { (a.edges[1], b.edges[1]) } else { (a.edges[0], b.edges[0]) };
        let pa = [na[0] * ea, na[1] * ea];
        let pb = [nb[0] * eb, nb[1] * eb];
        let offa = [na[0] * side, na[1] * side];
        let offb = [nb[0] * side, nb[1] * side];
        // Where the inside edges cross.
        let det = da[0] * (-db[1]) - da[1] * (-db[0]);
        if det.abs() < 1e-6 {
            continue;
        }
        let w = [pb[0] - pa[0], pb[1] - pa[1]];
        let t = (w[0] * (-db[1]) - w[1] * (-db[0])) / det;
        let corner = [pa[0] + da[0] * t, pa[1] + da[1] * t];
        // The kerb's centre: `KERB` off the road from both edges.
        let (qa, qb) = ([pa[0] + offa[0] * KERB, pa[1] + offa[1] * KERB], [pb[0] + offb[0] * KERB, pb[1] + offb[1] * KERB]);
        let w = [qb[0] - qa[0], qb[1] - qa[1]];
        let t2 = (w[0] * (-db[1]) - w[1] * (-db[0])) / det;
        let centre = [qa[0] + da[0] * t2, qa[1] + da[1] * t2];
        let foot = |p: [f64; 2], d: [f64; 2]| {
            let s = (centre[0] - p[0]) * d[0] + (centre[1] - p[1]) * d[1];
            [p[0] + d[0] * s, p[1] + d[1] * s]
        };
        let tangents = [foot(pa, da), foot(pb, db)];
        out.push(Corner {
            along: at,
            sweep,
            origin,
            corner,
            centre,
            tangents,
            lines: [(pa, da, offa), (pb, db, offb)],
        });
    }
    out
}

/// Weaving: swung across the way it means to take one way and back by
/// more than `SWING` m at least `SWINGS` times running, each within `HALF`
/// seconds; as a driver never does, whatever the road's bends.
const SWING: f64 = 0.25;
const SWINGS: usize = 3;
const HALF: f64 = 4.0;

fn weaves(ticks: &[Tick]) -> Vec<(usize, usize, f64)> {
    let e = |k: &Tick| k.tracking;
    // Runs of swings.
    let mut out: Vec<(usize, usize, f64)> = Vec::new();
    let mut ext: Vec<usize> = Vec::new();
    let mut dir = 0.0;
    for i in 1..ticks.len() {
        let d = e(&ticks[i]) - e(&ticks[i - 1]);
        if d.abs() < 1e-6 {
            continue;
        }
        if d.signum() != dir {
            if dir != 0.0 {
                ext.push(i - 1);
            }
            dir = d.signum();
        }
    }
    // The extremes that swing by `SWING`, alternating.
    let mut big: Vec<usize> = Vec::new();
    for &x in &ext {
        match big.last().copied() {
            None => big.push(x),
            Some(l) => {
                let up = e(&ticks[x]) > e(&ticks[l]);
                if (e(&ticks[x]) - e(&ticks[l])).abs() >= SWING {
                    big.push(x);
                } else if big.len() >= 2 {
                    // Further out the same way: the extreme moves on.
                    let p = big[big.len() - 2];
                    let was_up = e(&ticks[l]) > e(&ticks[p]);
                    if was_up == up && (e(&ticks[x]) - e(&ticks[p])).abs() > (e(&ticks[l]) - e(&ticks[p])).abs() {
                        *big.last_mut().unwrap() = x;
                    }
                }
            }
        }
    }
    let mut run = 0;
    let mut start = 0;
    for w in big.windows(2) {
        let (a, b) = (&ticks[w[0]], &ticks[w[1]]);
        let calm = ticks[w[0]..=w[1]].iter().all(|k| k.v > 3.0) && ticks[w[0]..=w[1]].windows(2).all(|p| (p[1].meant - p[0].meant).abs() < 0.02);
        if b.t - a.t <= HALF && calm {
            if run == 0 {
                start = w[0];
            }
            run += 1;
            if run >= SWINGS {
                match out.last_mut() {
                    Some(l) if l.1 >= start => l.1 = w[1],
                    _ => out.push((start, w[1], 0.0)),
                }
            }
        } else {
            run = 0;
        }
    }
    for o in &mut out {
        let k = &ticks[o.0..=o.1];
        o.2 = k.iter().map(e).fold(f64::NEG_INFINITY, f64::max) - k.iter().map(e).fold(f64::INFINITY, f64::min);
    }
    out
}

/// Aerial imagery: Bing's, as the OSM editors and `tools/cip` use it,
/// cached where cip keeps it.
fn quadkey(x: u32, y: u32, z: u32) -> String {
    (1..=z).rev().map(|i| char::from(b'0' + ((x >> (i - 1)) & 1) as u8 + 2 * ((y >> (i - 1)) & 1) as u8)).collect()
}

fn tile(x: u32, y: u32, z: u32) -> Option<Vec<u8>> {
    let dir = std::env::var_os("CIP_DATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join("Downloads/osm-proc/cip")).join("cache/bing");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{z}_{x}_{y}.jpg"));
    if !path.exists() {
        let url = format!("https://ecn.t{}.tiles.virtualearth.net/tiles/a{}.jpeg?g=15642&pr=odbl", (x + y) % 4, quadkey(x, y, z));
        let ok = std::process::Command::new("curl").args(["-fsS", "-m", "20", "-A", "annaiki-cip/0.1", "-o"]).arg(&path).arg(&url).status().is_ok_and(|s| s.success());
        if !ok {
            return None;
        }
    }
    let data = std::fs::read(&path).ok()?;
    if data.len() < 1500 {
        return None;
    }
    let mut dec = zune_jpeg::JpegDecoder::new(std::io::Cursor::new(&data));
    let px = dec.decode().ok()?;
    let info = dec.info()?;
    (info.width == 256 && info.height == 256 && px.len() == 256 * 256 * 3).then_some(px)
}

fn world(p: [f64; 2], z: u32) -> [f64; 2] {
    let n = 256.0 * (1u64 << z) as f64;
    let la = p[1].to_radians();
    [(p[0] + 180.0) / 360.0 * n, (1.0 - (la.tan() + 1.0 / la.cos()).ln() / std::f64::consts::PI) / 2.0 * n]
}

struct Canvas {
    w: usize,
    h: usize,
    px: Vec<u8>,
    origin: [f64; 2],
    z: u32,
}

impl Canvas {
    fn aerial(centre: [f64; 2], meters: f64) -> Canvas {
        let z = 19;
        let mpp = 156_543.03 * centre[1].to_radians().cos() / (1u64 << z) as f64;
        let size = (meters / mpp).round() as usize;
        let c = world(centre, z);
        let origin = [c[0] - size as f64 / 2.0, c[1] - size as f64 / 2.0];
        let mut px = vec![40u8; size * size * 3];
        let (x0, y0) = ((origin[0] / 256.0).floor() as u32, (origin[1] / 256.0).floor() as u32);
        let (x1, y1) = (((origin[0] + size as f64) / 256.0).floor() as u32, ((origin[1] + size as f64) / 256.0).floor() as u32);
        for tx in x0..=x1 {
            for ty in y0..=y1 {
                let Some(t) = tile(tx, ty, z) else { continue };
                for j in 0..256 {
                    let y = (ty * 256 + j) as f64 - origin[1];
                    if y < 0.0 || y >= size as f64 {
                        continue;
                    }
                    for i in 0..256 {
                        let x = (tx * 256 + i) as f64 - origin[0];
                        if x < 0.0 || x >= size as f64 {
                            continue;
                        }
                        let (o, s) = ((y as usize * size + x as usize) * 3, ((j * 256 + i) * 3) as usize);
                        px[o..o + 3].copy_from_slice(&t[s..s + 3]);
                    }
                }
            }
        }
        Canvas { w: size, h: size, px, origin, z }
    }

    fn at(&self, p: [f64; 2]) -> [f64; 2] {
        let w = world(p, self.z);
        [w[0] - self.origin[0], w[1] - self.origin[1]]
    }

    fn dot(&mut self, x: f64, y: f64, c: [u8; 3]) {
        if x < 0.0 || y < 0.0 || x >= self.w as f64 || y >= self.h as f64 {
            return;
        }
        let o = (y as usize * self.w + x as usize) * 3;
        self.px[o..o + 3].copy_from_slice(&c);
    }

    fn line(&mut self, a: [f64; 2], b: [f64; 2], c: [u8; 3], thick: f64) {
        let (a, b) = (self.at(a), self.at(b));
        let n = ((b[0] - a[0]).hypot(b[1] - a[1]).ceil() as usize).clamp(1, 4000);
        for i in 0..=n {
            let u = i as f64 / n as f64;
            let (x, y) = (a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u);
            let r = (thick / 2.0).floor() as i32;
            for dx in -r..=r {
                for dy in -r..=r {
                    self.dot(x + dx as f64, y + dy as f64, c);
                }
            }
        }
    }

    fn save(&self, path: &Path) {
        let f = std::fs::File::create(path).expect("image");
        let mut e = png::Encoder::new(std::io::BufWriter::new(f), self.w as u32, self.h as u32);
        e.set_color(png::ColorType::Rgb);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().and_then(|mut w| w.write_image_data(&self.px)).expect("write image");
    }
}

fn pull_colour(pull: f64, v: f64) -> [u8; 3] {
    let x = ((pull / taken(v) - 1.0) / 0.5 + 1.0).clamp(0.0, 2.0);
    if x < 1.0 { [(255.0 * x) as u8, 230, 40] } else { [255, (230.0 * (2.0 - x)) as u8, 40] }
}

fn picture(path: &Path, r: &Route, ticks: &[Tick], plans: &[(f64, Vec<[f64; 2]>)], along: f64, centre: [f64; 2], corner: Option<&Corner>) {
    let mut c = Canvas::aerial(centre, 90.0);
    let near = |p: [f64; 2]| local(centre, p)[0].abs() < 70.0 && local(centre, p)[1].abs() < 70.0;
    for w in r.line.windows(2) {
        let (a, b) = (degrees(w[0]), degrees(w[1]));
        if near(a) || near(b) {
            c.line(a, b, [255, 255, 255], 1.0);
        }
    }
    // The lane meant.
    let meant: Vec<[f64; 2]> = ticks
        .iter()
        .filter(|k| near(k.at))
        .map(|k| {
            let (p, _) = r.at(k.along.clamp(0.0, r.meters));
            let b = bearing_over(r, k.along, 4.0).to_radians();
            unlocal(degrees(p), [b.cos() * k.meant, -b.sin() * k.meant])
        })
        .collect();
    for w in meant.windows(2) {
        c.line(w[0], w[1], [60, 220, 255], 1.0);
    }
    // The way planned from short of here.
    if let Some((_, p)) = plans.iter().rev().find(|p| p.0 <= along - 25.0).or(plans.first()) {
        for w in p.windows(2) {
            if near(w[0]) {
                c.line(w[0], w[1], [255, 60, 255], 1.0);
            }
        }
    }
    if let Some(k) = corner {
        let pts: Vec<[f64; 2]> = (0..=24)
            .map(|i| {
                let a0 = (k.tangents[0][1] - k.centre[1]).atan2(k.tangents[0][0] - k.centre[0]);
                let a1 = (k.tangents[1][1] - k.centre[1]).atan2(k.tangents[1][0] - k.centre[0]);
                let mut da = a1 - a0;
                while da > std::f64::consts::PI {
                    da -= std::f64::consts::TAU;
                }
                while da < -std::f64::consts::PI {
                    da += std::f64::consts::TAU;
                }
                let a = a0 + da * i as f64 / 24.0;
                unlocal(k.origin, [k.centre[0] + KERB * a.cos(), k.centre[1] + KERB * a.sin()])
            })
            .collect();
        for w in pts.windows(2) {
            c.line(w[0], w[1], [255, 140, 0], 2.0);
        }
        for (p, d, _) in k.lines {
            let s = |t: f64| unlocal(k.origin, [p[0] + d[0] * t, p[1] + d[1] * t]);
            c.line(s(-40.0), s(40.0), [255, 140, 0], 1.0);
        }
    }
    let mut last = f64::NEG_INFINITY;
    for k in ticks.iter().filter(|k| near(k.at)) {
        if k.t - last < 0.25 {
            continue;
        }
        last = k.t;
        let o = outline(k);
        let col = pull_colour(k.v * k.v * k.kappa.abs(), k.v);
        for i in 0..4 {
            c.line(o[i], o[(i + 1) % 4], col, 1.0);
        }
    }
    c.save(path);
}

struct Trip {
    name: String,
    from: [f64; 2],
    to: [f64; 2],
}

fn parse(ll: &str) -> Option<[f64; 2]> {
    let (a, b) = ll.split_once(',')?;
    Some([a.trim().parse().ok()?, b.trim().parse().ok()?])
}

fn main() {
    // Each drive's receiver solving as it did last time, unless told when.
    if std::env::var_os("ANNAIKI_DRIVE_UTC").is_none() {
        // SAFETY: before any thread is started.
        unsafe { std::env::set_var("ANNAIKI_DRIVE_UTC", "1762300800.04") };
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    if args.len() < 2 {
        eprintln!("usage: trace <file.akr> <trips.tsv> [--out dir] [--images] [--only name]");
        std::process::exit(2);
    }
    let akr = PathBuf::from(&args[0]);
    let trips: Vec<Trip> = std::fs::read_to_string(&args[1])
        .expect("trips")
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            Some(Trip { name: f.first()?.to_string(), from: parse(f.get(1)?)?, to: parse(f.get(2)?)? })
        })
        .collect();
    let out = PathBuf::from(flag("--out").map_or("trace", |s| s.as_str()));
    let images = args.iter().any(|a| a == "--images");
    let only = flag("--only");
    std::fs::create_dir_all(&out).expect("out");
    let state = std::env::temp_dir().join(format!("annaiki-trace-{}", std::process::id()));
    let mut summary = String::from("trip\tkm\tmin\tturns\tpull\tpull/taken\tlat jerk\tweaves\tweave/km\toff road\tkerb\toncoming\tmax v\n");
    let mut findings_tsv = String::from("trip\tkind\talong\tlon,lat\tdetail\n");
    for trip in &trips {
        if only.is_some_and(|o| o != &trip.name) {
            continue;
        }
        let t0 = std::time::Instant::now();
        let mut s = Sim::open(&akr, None, Options { at: trip.from, dt: DT, ..Default::default() }, state.join(&trip.name));
        if !s.nav_mut().plan(trip.from, None, trip.to) {
            eprintln!("{}: no route", trip.name);
            continue;
        }
        let (length, seconds) = s.nav().route.as_ref().map(|p| (p.route.meters, p.route.seconds)).unwrap();
        s.app.drive_from(0.0);
        let mut ticks: Vec<Tick> = Vec::new();
        let mut plans: Vec<(f64, Vec<[f64; 2]>)> = Vec::new();
        let mut leg = s.nav().route.as_ref().map_or(0, |p| p.id);
        let mut replans = 0;
        let limit = 2.5 * seconds + 240.0;
        loop {
            s.frame();
            let Some(d) = s.app.drive.as_ref() else { break };
            let Some(p) = s.nav().route.as_ref() else { break };
            if p.id != leg {
                // A new leg: what's measured is along the old one.
                replans += 1;
                leg = p.id;
                if replans > 3 {
                    break;
                }
            }
            if d.leg != p.id {
                continue;
            }
            if replans > 0 {
                // Only the first leg's measured.
                if d.parked() {
                    break;
                }
                if s.t > limit {
                    break;
                }
                continue;
            }
            let (at, heading) = d.position();
            let r = &p.route;
            ticks.push(Tick {
                t: s.t,
                along: d.along,
                v: d.speed,
                at,
                heading,
                kappa: d.curvature(),
                meant: d.offset(),
                lateral: beside(r, at, d.along),
                edges: d.edges(),
                two_way: d.two_way(),
                tracking: d.tracking(),
            });
            if plans.last().is_none_or(|p| d.along - p.0 >= 10.0) {
                plans.push((d.along, d.planned()));
            }
            if d.parked() || s.t > limit {
                break;
            }
        }
        let Some(r) = s.nav().route.as_ref().map(|p| p.route.clone()) else { continue };
        if only.is_some() {
            let mut t = String::from("t\talong\tv\tkappa\tpull\tmeant\tlateral\tleft\tright\ttracking\theading\tlon\tlat\n");
            for k in &ticks {
                let _ = writeln!(t, "{:.3}\t{:.2}\t{:.2}\t{:.5}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.7}\t{:.7}", k.t, k.along, k.v, k.kappa, k.v * k.v * k.kappa, k.meant, k.lateral, k.edges[0], k.edges[1], k.tracking, k.heading, k.at[0], k.at[1]);
            }
            std::fs::write(out.join(format!("{}-ticks.tsv", trip.name)), t).expect("ticks");
        }
        let mut found: Vec<Finding> = Vec::new();
        let mut find = |kind: &'static str, k: &Tick, detail: String| {
            if found.iter().any(|f| f.kind == kind && (f.along - k.along).abs() < 60.0) {
                return;
            }
            found.push(Finding { kind, along: k.along, at: k.at, detail });
        };
        // Pull and lateral jerk.
        let (mut most_pull, mut most_ratio, mut most_jerk) = ((0.0, 0.0), (0.0, 0.0), (0.0, 0.0));
        let n = 6;
        let lat: Vec<f64> = ticks.iter().map(|k| k.v * k.v * k.kappa).collect();
        for (i, k) in ticks.iter().enumerate() {
            let pull = lat[i].abs();
            if pull > most_pull.0 {
                most_pull = (pull, k.along);
            }
            let ratio = pull / taken(k.v);
            if ratio > most_ratio.0 && k.v > 2.0 {
                most_ratio = (ratio, k.along);
            }
            if ratio > 1.15 && pull > 2.0 && k.v > 2.0 {
                find("fast corner", k, format!("{pull:.1} m/s² at {:.0} km/h (drivers take {:.1})", k.v * 3.6, taken(k.v)));
            }
            if i >= n && i + n < ticks.len() {
                let dt = ticks[i + n].t - ticks[i - n].t;
                let jerk = ((lat[i + n] - lat[i - n]) / dt).abs();
                if jerk > most_jerk.0 && k.v > 2.0 {
                    most_jerk = (jerk, k.along);
                }
                if jerk > 3.0 && k.v > 2.0 {
                    find("lateral jerk", k, format!("{jerk:.1} m/s³ at {:.0} km/h", k.v * 3.6));
                }
            }
        }
        // Weaving.
        let wv = weaves(&ticks);
        for &(a, b, amp) in &wv {
            let k = &ticks[a];
            find("weaving", k, format!("{} s, swinging {:.1} m about its way at {:.0} km/h", (ticks[b].t - k.t).round(), amp, k.v * 3.6));
        }
        // Off the road, away from turns.
        let cs = corners(&r, &ticks);
        let mut off_max: f64 = 0.0;
        let mut off_since: Option<f64> = None;
        for k in &ticks {
            if cs.iter().any(|c| (c.along - k.along).abs() < 25.0) || k.v < 1.0 || k.along < 15.0 || k.along > r.meters - 15.0 {
                off_since = None;
                continue;
            }
            let x = k.lateral;
            let beyond = (x + HALF_WIDTH - k.edges[1]).max(k.edges[0] - (x - HALF_WIDTH));
            if beyond > 0.4 {
                let since = *off_since.get_or_insert(k.t);
                off_max = off_max.max(beyond);
                if k.t - since > 0.5 {
                    find("off the road", k, format!("{beyond:.1} m past its edge ({:.1} to {:.1}), {:.1} m right of the line meaning {:.1}", k.edges[0], k.edges[1], x, k.meant));
                }
            } else {
                off_since = None;
            }
        }
        // Kerbs and oncoming lanes turning.
        let g = s.nav().g;
        let left_hand = r.segments.first().is_some_and(|&x| g.vertices[g.ends(x).1 as usize].flags & VERTEX_LEFT_HAND != 0);
        let (mut kerb_max, mut oncoming_max): (f64, f64) = (0.0, 0.0);
        for c in &cs {
            let mut kerb: (f64, Option<&Tick>) = (0.0, None);
            let mut onc: (f64, Option<&Tick>) = (0.0, None);
            // The kerb's sure only on the near side: turning right where
            // traffic keeps right, left where it keeps left.
            let near_side = (c.sweep > 0.0) != left_hand;
            for k in ticks.iter().filter(|k| (k.along - c.along).abs() < 40.0) {
                let o = outline(k);
                // Points down each side of the body.
                for i in 0..4 {
                    for u in [0.0, 0.25, 0.5, 0.75] {
                        let (a, b) = (o[i], o[(i + 1) % 4]);
                        let q = [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u];
                        let from = local(c.origin, q);
                        let close = (from[0] - c.corner[0]).hypot(from[1] - c.corner[1]) < 15.0;
                        let d = if near_side && close { c.into(q) } else { 0.0 };
                        if d > kerb.0 {
                            kerb = (d, Some(k));
                        }
                    }
                }
            }
            kerb_max = kerb_max.max(kerb.0);
            oncoming_max = oncoming_max.max(onc.0);
            if let (d, Some(k)) = kerb
                && d > 0.3
            {
                find("over the kerb", k, format!("{d:.1} m into a {KERB} m kerb's corner turning {:.0}°", c.sweep));
            }
            // Into the oncoming lanes either side of the turn, by the line
            // of the road both ways there: past its middle by the body's
            // side.
            for k in ticks.iter().filter(|k| k.two_way && (8.0..30.0).contains(&(k.along - c.along).abs())) {
                let over = if left_hand { k.lateral + HALF_WIDTH } else { -(k.lateral - HALF_WIDTH) };
                if over > onc.0 {
                    onc = (over, Some(k));
                }
            }
            // A turn across the traffic crosses the road's other side; into
            // the way out's oncoming lanes, or the way in's turning right.
            if let (x, Some(k)) = onc
                && x > 0.5
            {
                find("into oncoming lanes", k, format!("{x:.1} m over the middle turning {:.0}°", c.sweep));
            }
        }
        let km = ticks.last().map_or(0.0, |k| k.along) / 1000.0;
        let vmax = ticks.iter().map(|k| k.v).fold(0.0, f64::max);
        let _ = writeln!(
            summary,
            "{}\t{:.2}\t{:.1}\t{}\t{:.2}@{:.0}\t{:.2}@{:.0}\t{:.2}@{:.0}\t{}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.0}",
            trip.name,
            km,
            ticks.last().map_or(0.0, |k| k.t) / 60.0,
            cs.len(),
            most_pull.0,
            most_pull.1,
            most_ratio.0,
            most_ratio.1,
            most_jerk.0,
            most_jerk.1,
            wv.len(),
            wv.len() as f64 / km.max(0.1),
            off_max,
            kerb_max,
            oncoming_max,
            vmax * 3.6
        );
        eprintln!("{}: {:.1} km of {:.1}, {} turns, {} findings, {} replans ({:.1?})", trip.name, km, length / 1000.0, cs.len(), found.len(), replans, t0.elapsed());
        for f in &found {
            eprintln!("  {} at {:.0} ({:.5},{:.5}): {}", f.kind, f.along, f.at[0], f.at[1], f.detail);
            let _ = writeln!(findings_tsv, "{}\t{}\t{:.0}\t{:.5},{:.5}\t{}", trip.name, f.kind, f.along, f.at[0], f.at[1], f.detail);
        }
        if images {
            let dir = out.join(&trip.name);
            std::fs::create_dir_all(&dir).expect("trip dir");
            for f in &found {
                let c = cs.iter().find(|c| (c.along - f.along).abs() < 40.0);
                let slug = f.kind.replace(' ', "-");
                picture(&dir.join(format!("{:05.0}-{slug}.png", f.along)), &r, &ticks, &plans, f.along, f.at, c);
            }
            for c in &cs {
                if found.iter().any(|f| (f.along - c.along).abs() < 40.0) {
                    continue;
                }
                picture(&dir.join(format!("{:05.0}-turn.png", c.along)), &r, &ticks, &plans, c.along, c.origin, Some(c));
            }
        }
    }
    std::fs::write(out.join("summary.tsv"), &summary).expect("summary");
    std::fs::write(out.join("findings.tsv"), &findings_tsv).expect("findings");
    print!("{summary}");
    let _ = std::fs::remove_dir_all(&state);
}
