//! Ramps drawn from the lanes they leave a divided highway by, or join it
//! by, rather than from the road's middle: where the road has more lanes
//! before an exit than after it, the lanes it gains on the way open up on
//! the exit's side, and the ramp is drawn from the road's middle where they
//! begin, out to its edge at the junction, and on from there easing off the
//! edge; an entrance the same way round.
//!
//! The road's drawn width depends on the zoom, so these give where the ramp
//! lies as a share of the way from the road's middle to its edge, and for
//! the ramp's own points their distance from the road, for the viewer to
//! place (see `annaiki_format::tile::LEAD_RIGHT`).

use crate::geom::{self, P};
use crate::rosm::Rosm;
use rayon::prelude::*;
use std::collections::HashMap;

/// How far back along the road a lead reaches at most, metres.
const REACH: f64 = 3000.0;
/// The ramp's own points are placed by how far they are from the road, up
/// to this, metres: beyond it the road is never drawn so wide.
const NEAR: f64 = 31.75;

/// A ramp's lead at one of its ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Lead {
    /// The ramp is on the road's right.
    pub right: bool,
    /// Runs of points, projected, each with its code: on the road, 128 and
    /// up; the ramp's own, its distance from the road in quarter metres.
    pub runs: Vec<Vec<(P, u8)>>,
}

/// A ramp's leads, and which of its own points are drawn as usual.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ramp {
    pub leads: Vec<Lead>,
    pub rest: std::ops::Range<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Road,
    Ramp,
}

struct Way {
    index: u32,
    role: Role,
    lanes: Option<u32>,
}

/// Divided highways' carriageways and their ramps, driven along the way.
fn role(tags: &crate::rosm::TagView) -> Option<Role> {
    let oneway = tags.get("oneway");
    let forward = |implied: bool| match oneway {
        Some("yes" | "true" | "1") => true,
        None => implied,
        _ => false,
    };
    match tags.get("highway")? {
        "motorway" if forward(true) => Some(Role::Road),
        "trunk" if forward(false) => Some(Role::Road),
        "motorway_link" if forward(true) => Some(Role::Ramp),
        "trunk_link" if forward(false) => Some(Role::Ramp),
        _ => None,
    }
}

/// Metres per projected unit at a projected point.
fn meters_per_unit(p: P) -> f64 {
    let lat = (std::f64::consts::PI * (1.0 - 2.0 * p[1])).sinh().atan();
    40_075_016.686 * lat.cos()
}

fn unit(a: P, b: P) -> P {
    let d = [b[0] - a[0], b[1] - a[1]];
    let l = d[0].hypot(d[1]).max(f64::MIN_POSITIVE);
    [d[0] / l, d[1] / l]
}

/// Distance from `p` to the polyline `line`, projected units.
fn distance(p: P, line: &[P]) -> f64 {
    line.windows(2)
        .map(|w| {
            let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
            let t = (((p[0] - w[0][0]) * d[0] + (p[1] - w[0][1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
            (p[0] - w[0][0] - d[0] * t).hypot(p[1] - w[0][1] - d[1] * t)
        })
        .fold(f64::INFINITY, f64::min)
}

/// Every ramp with a lead, by way index.
pub fn ramps(rosm: &Rosm) -> HashMap<u32, Ramp> {
    let ways: Vec<Way> = (0..rosm.ways.len())
        .into_par_iter()
        .filter_map(|i| {
            let tags = rosm.tag_slice(rosm.ways[i].tags);
            let role = role(&tags)?;
            (rosm.way_coords(&rosm.ways[i]).len() >= 2).then(|| Way {
                index: i as u32,
                role,
                lanes: tags.get("lanes").and_then(|l| l.trim().parse().ok()),
            })
        })
        .collect();
    // What starts and ends at each point.
    let mut at: HashMap<[i32; 2], (Vec<usize>, Vec<usize>)> = HashMap::new();
    for (k, w) in ways.iter().enumerate() {
        let c = rosm.way_coords(&rosm.ways[w.index as usize]);
        at.entry(c[0]).or_default().0.push(k);
        at.entry(c[c.len() - 1]).or_default().1.push(k);
    }
    let coords = |k: usize| rosm.way_coords(&rosm.ways[ways[k].index as usize]);
    let line = |k: usize| -> Vec<P> { coords(k).iter().map(|&c| geom::project(c)).collect() };
    let starting = |p: [i32; 2], role: Role| -> Vec<usize> { at.get(&p).map_or(Vec::new(), |e| e.0.iter().copied().filter(|&k| ways[k].role == role).collect()) };
    let ending = |p: [i32; 2], role: Role| -> Vec<usize> { at.get(&p).map_or(Vec::new(), |e| e.1.iter().copied().filter(|&k| ways[k].role == role).collect()) };
    // Heading into a way's end, and out of its start.
    let into = |k: usize| {
        let l = line(k);
        unit(l[l.len() - 2], l[l.len() - 1])
    };
    let out_of = |k: usize| {
        let l = line(k);
        unit(l[0], l[1])
    };
    let cross = |a: P, b: P| a[0] * b[1] - a[1] * b[0];
    let dot = |a: P, b: P| a[0] * b[0] + a[1] * b[1];
    // The road going on most nearly straight from heading `h`.
    let straightest = |options: Vec<usize>, h: P| options.into_iter().max_by(|&a, &b| dot(out_of(a), h).total_cmp(&dot(out_of(b), h)));
    // The ramp's own points near the road, from its end at the junction
    // (`from_end`: its last point): each with its distance from `road` in
    // quarter metres, up to the first as far as `NEAR`; and the index of
    // that one.
    let near = |ramp: usize, road: &[P], from_end: bool| -> (Vec<(P, u8)>, usize) {
        let mut l = line(ramp);
        if from_end {
            l.reverse();
        }
        let mut out = Vec::new();
        let mut last = l.len() - 1;
        for (i, &p) in l.iter().enumerate() {
            let m = if i == 0 { 0.0 } else { distance(p, road) * meters_per_unit(p) };
            out.push((p, (m * 4.0).round().min(127.0) as u8));
            if m >= NEAR {
                last = i;
                break;
            }
        }
        if from_end {
            out.reverse();
            last = l.len() - 1 - last;
        }
        (out, last)
    };
    let found: Vec<(u32, Lead, Option<usize>, Option<usize>)> = (0..ways.len())
        .into_par_iter()
        .filter(|&k| ways[k].role == Role::Ramp)
        .flat_map_iter(|ramp| {
            let c = coords(ramp);
            let mut out = Vec::new();
            // An exit: the road arriving at the ramp's start with more lanes
            // than it goes on with.
            let j = c[0];
            if let [arriving] = ending(j, Role::Road)[..]
                && let Some(on) = straightest(starting(j, Role::Road), into(arriving))
                && let (Some(before), Some(after)) = (ways[arriving].lanes, ways[on].lanes)
                && before > after
            {
                let right = cross(into(arriving), out_of(ramp)) > 0.0;
                // Back to where the lanes open, or to an entrance on the same
                // side whose lane they are, carried on.
                let mut stretch = vec![arriving];
                let mut length = geom::length(&line(arriving)) * meters_per_unit(line(arriving)[0]);
                let mut carried = false;
                loop {
                    let s = coords(*stretch.last().unwrap())[0];
                    let head = out_of(*stretch.last().unwrap());
                    if ending(s, Role::Ramp).into_iter().any(|e| (cross(head, into(e)) < 0.0) == right) {
                        carried = true;
                        break;
                    }
                    let [prev] = ending(s, Role::Road)[..] else { break };
                    if !ways[prev].lanes.is_some_and(|n| n > after) || length > REACH || stretch.contains(&prev) {
                        break;
                    }
                    length += geom::length(&line(prev)) * meters_per_unit(line(prev)[0]);
                    stretch.push(prev);
                }
                let mut road: Vec<P> = Vec::new();
                for &k in stretch.iter().rev() {
                    let l = line(k);
                    road.extend(l.into_iter().skip(usize::from(!road.is_empty())));
                }
                let total = geom::length(&road).max(f64::MIN_POSITIVE);
                let mut along = 0.0;
                let mut run = Vec::with_capacity(road.len());
                for (i, &p) in road.iter().enumerate() {
                    if i > 0 {
                        along += (p[0] - road[i - 1][0]).hypot(p[1] - road[i - 1][1]);
                    }
                    let k = if carried { 1.0 } else { along / total };
                    run.push((p, 128 + (k * 127.0).round() as u8));
                }
                let mut beside = road.clone();
                beside.extend(line(on).into_iter().skip(1));
                let (own, last) = near(ramp, &beside, false);
                out.push((ways[ramp].index, Lead { right, runs: vec![run, own] }, Some(last), None));
            }
            // An entrance: the road going on from the ramp's end with more
            // lanes than it arrived with.
            let m = c[c.len() - 1];
            if let [leaving] = starting(m, Role::Road)[..]
                && let Some(arriving) = ending(m, Role::Road).into_iter().max_by(|&a, &b| dot(into(a), out_of(leaving)).total_cmp(&dot(into(b), out_of(leaving))))
                && let (Some(before), Some(after)) = (ways[arriving].lanes, ways[leaving].lanes)
                && after > before
            {
                let right = cross(out_of(leaving), into(ramp)) < 0.0;
                // On to where the lanes close; where an exit on the same side
                // takes them, its lead draws them.
                let mut stretch = vec![leaving];
                let mut length = geom::length(&line(leaving)) * meters_per_unit(line(leaving)[0]);
                let mut carried = false;
                loop {
                    let e = *coords(*stretch.last().unwrap()).last().unwrap();
                    let head = into(*stretch.last().unwrap());
                    if starting(e, Role::Ramp).into_iter().any(|x| (cross(head, out_of(x)) > 0.0) == right) {
                        carried = true;
                        break;
                    }
                    let [next] = starting(e, Role::Road)[..] else { break };
                    if !ways[next].lanes.is_some_and(|n| n > before) || length > REACH || stretch.contains(&next) {
                        break;
                    }
                    length += geom::length(&line(next)) * meters_per_unit(line(next)[0]);
                    stretch.push(next);
                }
                let mut road: Vec<P> = Vec::new();
                for &k in &stretch {
                    let l = line(k);
                    road.extend(l.into_iter().skip(usize::from(!road.is_empty())));
                }
                let mut beside = line(arriving);
                beside.extend(road.iter().skip(1));
                let (own, first) = near(ramp, &beside, true);
                let mut runs = vec![own];
                if !carried {
                    let total = geom::length(&road).max(f64::MIN_POSITIVE);
                    let mut along = 0.0;
                    let mut run = Vec::with_capacity(road.len());
                    for (i, &p) in road.iter().enumerate() {
                        if i > 0 {
                            along += (p[0] - road[i - 1][0]).hypot(p[1] - road[i - 1][1]);
                        }
                        run.push((p, 128 + ((1.0 - along / total) * 127.0).round() as u8));
                    }
                    runs.push(run);
                }
                out.push((ways[ramp].index, Lead { right, runs }, None, Some(first)));
            }
            out
        })
        .collect();
    let mut ramps: HashMap<u32, Ramp> = HashMap::new();
    for (way, lead, rest_from, rest_to) in found {
        let n = rosm.way_coords(&rosm.ways[way as usize]).len();
        let r = ramps.entry(way).or_insert_with(|| Ramp { leads: Vec::new(), rest: 0..n });
        if let Some(f) = rest_from {
            r.rest.start = r.rest.start.max(f);
        }
        if let Some(t) = rest_to {
            r.rest.end = r.rest.end.min(t + 1);
        }
        r.leads.push(lead);
    }
    ramps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rosm::{RosmWriter, Strings, Tag};

    /// A way: its points (x east, y north, in hundred-thousandths of a
    /// degree) and its tags.
    type TestWay<'a> = (&'a [[i32; 2]], &'a [(&'a str, &'a str)]);

    fn found(ways: &[TestWay]) -> HashMap<u32, Ramp> {
        let dir = std::env::temp_dir().join(format!("leads-test-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.rosm");
        let strings = Strings::default();
        let mut w = RosmWriter::create(&path).unwrap();
        for (i, (points, tags)) in ways.iter().enumerate() {
            let t: Vec<Tag> = tags.iter().map(|(k, v)| Tag { key: strings.intern(k), value: strings.intern(v) }).collect();
            let range = w.push_tags(&t);
            let coords: Vec<[i32; 2]> = points.iter().map(|p| [p[0] * 100 - 844_000_000, p[1] * 100 + 431_000_000]).collect();
            w.push_way(i as i64 + 1, &coords, None, range);
        }
        w.finish(strings).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let out = ramps(&Rosm::new(&bytes).unwrap());
        std::fs::remove_dir_all(&dir).ok();
        out
    }

    const ROAD2: &[(&str, &str)] = &[("highway", "motorway"), ("lanes", "2")];
    const ROAD3: &[(&str, &str)] = &[("highway", "motorway"), ("lanes", "3")];
    const RAMP: &[(&str, &str)] = &[("highway", "motorway_link")];

    fn codes(run: &[(P, u8)]) -> Vec<u8> {
        run.iter().map(|p| p.1).collect()
    }

    #[test]
    fn exit_from_opened_lane() {
        // Two lanes, three from x 100 to the exit at 200, two after; the
        // ramp off to the right (south).
        let r = found(&[
            (&[[0, 0], [100, 0]], ROAD2),
            (&[[100, 0], [150, 0], [200, 0]], ROAD3),
            (&[[200, 0], [300, 0]], ROAD2),
            (&[[200, 0], [210, -2], [260, -60]], RAMP),
        ]);
        let ramp = &r[&3];
        assert_eq!(ramp.leads.len(), 1);
        let lead = &ramp.leads[0];
        assert!(lead.right);
        // Along the road from where the lane opens, the middle out to the edge.
        assert_eq!(codes(&lead.runs[0]), vec![128, 192, 255]);
        // The ramp from the edge at the junction, its points near the road
        // by their distance; drawn as usual from the first well clear.
        assert_eq!(lead.runs[1][0].1, 0);
        assert!(lead.runs[1][1].1 > 0 && lead.runs[1][1].1 < 127);
        assert_eq!(lead.runs[1].last().unwrap().1, 127);
        assert_eq!(ramp.rest, 2..3);
    }

    #[test]
    fn entrance_into_closing_lane() {
        let r = found(&[
            (&[[0, 0], [100, 0]], ROAD2),
            (&[[40, -20], [90, -2], [100, 0]], RAMP),
            (&[[100, 0], [150, 0], [200, 0]], ROAD3),
            (&[[200, 0], [300, 0]], ROAD2),
        ]);
        let lead = &r[&1].leads[0];
        assert!(lead.right);
        assert_eq!(lead.runs[0].last().unwrap().1, 0);
        assert_eq!(codes(&lead.runs[1]), vec![255, 192, 128]);
        assert_eq!(r[&1].rest, 0..1);
    }

    #[test]
    fn auxiliary_lane() {
        // An entrance's lane carried on to the next exit: the exit's lead
        // keeps to the edge all the way back, the entrance has none along
        // the road.
        let r = found(&[
            (&[[0, 0], [100, 0]], ROAD2),
            (&[[40, -20], [90, -2], [100, 0]], RAMP),
            (&[[100, 0], [150, 0], [200, 0]], ROAD3),
            (&[[200, 0], [300, 0]], ROAD2),
            (&[[200, 0], [210, -2], [260, -20]], RAMP),
        ]);
        assert_eq!(codes(&r[&4].leads[0].runs[0]), vec![255, 255, 255]);
        assert_eq!(r[&1].leads[0].runs.len(), 1);
    }

    #[test]
    fn left_exit() {
        let r = found(&[
            (&[[0, 0], [100, 0]], ROAD3),
            (&[[100, 0], [200, 0]], ROAD2),
            (&[[100, 0], [110, 2], [160, 20]], RAMP),
        ]);
        assert!(!r[&2].leads[0].right);
    }

    #[test]
    fn no_lane_change() {
        let r = found(&[(&[[0, 0], [100, 0]], ROAD2), (&[[100, 0], [200, 0]], ROAD2), (&[[100, 0], [110, -2], [160, -20]], RAMP)]);
        assert!(r.is_empty());
        // Lanes not known: nothing either.
        let road = &[("highway", "motorway")][..];
        assert!(found(&[(&[[0, 0], [100, 0]], road), (&[[100, 0], [200, 0]], road), (&[[100, 0], [110, -2], [160, -20]], RAMP)]).is_empty());
    }
}
