//! Land polygons from the coastline. OSM draws coastlines with the land on
//! their left, so joined head to tail they close into rings that run
//! anticlockwise (north up) around each continent and island, and clockwise
//! around water inside them, such as lagoons.
//!
//! An extract cuts the coastline where its boundary crosses land: the chain
//! around a continent then has two loose ends, and is closed with a straight
//! line between them, across the land at the extract's edge. A break in the
//! coastline (a way of it retagged) leaves loose ends too, but within the
//! region the extract was cut to rather than in its margin: there, each joins
//! the nearest loose start, nearest pairs first. A subset cut to a bbox has
//! its coastline cut all over, so there only closed rings count, and if any
//! chain is left open none do: better no sea than a wrong one.
//! Nor do a few islands that happen to be coastline in an inland area (a
//! lighthouse islet in Lake Huron): land replaces the land background only
//! where it covers a fair share of the data.

use crate::rosm::Rosm;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

type C = [i32; 2];

/// Loose ends this close (1e-7 degrees, about 20 m) are one coastline with
/// a gap in it.
const GAP: i64 = 2_000;

/// Twice the signed area, positive anticlockwise.
fn area2(ring: &[C]) -> f64 {
    let n = ring.len();
    (0..n)
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            a[0] as f64 * b[1] as f64 - b[0] as f64 * a[1] as f64
        })
        .sum()
}

fn ring_bounds(ring: &[C]) -> [i32; 4] {
    ring.iter().fold([i32::MAX, i32::MAX, i32::MIN, i32::MIN], |b, c| [b[0].min(c[0]), b[1].min(c[1]), b[2].max(c[0]), b[3].max(c[1])])
}

fn inside(p: C, ring: &[C]) -> bool {
    let (px, py) = (p[0] as f64, p[1] as f64);
    let mut c = false;
    let mut j = ring.len() - 1;
    for i in 0..ring.len() {
        let (a, b) = ([ring[i][0] as f64, ring[i][1] as f64], [ring[j][0] as f64, ring[j][1] as f64]);
        if (a[1] > py) != (b[1] > py) && px < a[0] + (py - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
            c = !c;
        }
        j = i;
    }
    c
}

fn near(a: C, b: C) -> bool {
    (a[0] as i64 - b[0] as i64).abs() <= GAP && (a[1] as i64 - b[1] as i64).abs() <= GAP
}

fn degrees(c: C) -> String {
    format!("{:.5},{:.5}", c[1] as f64 * 1e-7, c[0] as f64 * 1e-7)
}

/// Squared distance, in degrees of latitude squared.
fn spread(a: C, b: C) -> f64 {
    let k = ((a[1] as f64 + b[1] as f64) * 0.5e-7).to_radians().cos();
    let (dx, dy) = ((a[0] as f64 - b[0] as f64) * k, a[1] as f64 - b[1] as f64);
    (dx * dx + dy * dy) * 1e-14
}

/// Of the data's bounds, the least share land must cover to be drawn.
const MIN_COVER: f64 = 0.01;

/// Land as polygons, each an outer ring and its holes, without repeated
/// closing points. `bounds` (min lon, min lat, max lon, max lat) is the
/// data's extent.
pub fn land(rosm: &Rosm, bounds: [i32; 4]) -> Vec<Vec<Vec<C>>> {
    let t = std::time::Instant::now();
    // In id order, so the rings don't follow the file's order.
    let mut ways: Vec<(i64, &[C])> = rosm
        .ways
        .par_iter()
        .filter(|w| rosm.tag_slice(w.tags).is("natural", "coastline"))
        .map(|w| (w.id, rosm.way_coords(w)))
        .filter(|(_, c)| c.len() >= 2)
        .collect();
    ways.par_sort_unstable_by_key(|w| w.0);
    let ways: Vec<&[C]> = ways.into_iter().map(|w| w.1).collect();
    if ways.is_empty() {
        return Vec::new();
    }

    // Head to tail, starting from chains' first ways, then round loops.
    let mut starts: HashMap<C, Vec<usize>> = HashMap::new();
    let ends: HashSet<C> = ways.iter().map(|w| w[w.len() - 1]).collect();
    for (i, w) in ways.iter().enumerate() {
        starts.entry(w[0]).or_default().push(i);
    }
    let heads = (0..ways.len()).filter(|&i| !ends.contains(&ways[i][0]));
    let mut used = vec![false; ways.len()];
    let (mut rings, mut open): (Vec<Vec<C>>, Vec<Vec<C>>) = (Vec::new(), Vec::new());
    for first in heads.collect::<Vec<_>>().into_iter().chain(0..ways.len()) {
        if used[first] {
            continue;
        }
        used[first] = true;
        let mut chain = ways[first].to_vec();
        while chain[0] != chain[chain.len() - 1] {
            let end = chain[chain.len() - 1];
            let Some(&next) = starts.get(&end).and_then(|v| v.iter().find(|&&j| !used[j])) else { break };
            used[next] = true;
            chain.extend_from_slice(&ways[next][1..]);
        }
        if chain[0] == chain[chain.len() - 1] {
            chain.pop();
            rings.push(chain);
        } else {
            open.push(chain);
        }
    }

    // A loose end within the region the data was cut to is a break
    // mid-shore: it joins the nearest loose start there, nearest first, as
    // ends join starts a small gap off anywhere. The rest are cut by the
    // extract's edge, and a chain so joined is closed across it.
    let n = open.len();
    let tail = |i: usize| open[i][open[i].len() - 1];
    let mut links: Vec<(f64, usize, usize)> = Vec::new();
    for i in 0..n {
        for j in 0..n {
            let (a, b) = (tail(i), open[j][0]);
            if near(a, b) || (rosm.within(a) && rosm.within(b)) {
                links.push((spread(a, b), i, j));
            }
        }
    }
    links.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut next, mut led) = (vec![None; n], vec![false; n]);
    let mut bridged = 0;
    for (_, i, j) in links {
        if next[i].is_none() && !led[j] {
            (next[i], led[j]) = (Some(j), true);
            if !near(tail(i), open[j][0]) {
                bridged += 1;
                eprintln!("coastline: a break bridged, {} to {}", degrees(tail(i)), degrees(open[j][0]));
            }
        }
    }
    let mut closed_by_line = 0;
    let mut done = vec![false; n];
    for first in (0..n).filter(|&i| !led[i]).chain(0..n) {
        if done[first] {
            continue;
        }
        let mut ring = Vec::new();
        let mut i = Some(first);
        while let Some(k) = i.filter(|&k| !done[k]) {
            done[k] = true;
            ring.extend_from_slice(&open[k]);
            i = next[k];
        }
        if !led[first] && !near(ring[ring.len() - 1], ring[0]) {
            if rosm.bbox.is_some() {
                eprintln!("coastline: open chains in a subset; no land polygons");
                return Vec::new();
            }
            closed_by_line += 1;
        }
        if ring.len() >= 3 {
            rings.push(ring);
        }
    }

    // Land anticlockwise; water inside it clockwise, a hole in the smallest
    // land ring around it.
    let (mut outers, mut holes): (Vec<(f64, [i32; 4], Vec<C>)>, Vec<Vec<C>>) = (Vec::new(), Vec::new());
    for r in rings {
        let a = area2(&r);
        if a > 0.0 {
            outers.push((a, ring_bounds(&r), r));
        } else if a < 0.0 {
            holes.push(r);
        }
    }
    outers.sort_by(|a, b| a.0.total_cmp(&b.0));
    let hosts: Vec<Option<usize>> = holes
        .par_iter()
        .map(|h| {
            let b = ring_bounds(h);
            outers.iter().position(|(_, ob, o)| {
                ob[0] <= b[0] && ob[1] <= b[1] && ob[2] >= b[2] && ob[3] >= b[3] && inside(h[0], o)
            })
        })
        .collect();
    let mut polygons: Vec<Vec<Vec<C>>> = outers.into_iter().map(|(_, _, r)| vec![r]).collect();
    let mut orphans = 0;
    for (h, host) in holes.into_iter().zip(hosts) {
        match host {
            Some(i) => polygons[i].push(h),
            None => orphans += 1,
        }
    }
    let land_area: f64 = polygons.iter().map(|p| area2(&p[0]) + p[1..].iter().map(|h| area2(h)).sum::<f64>()).sum::<f64>() * 0.5;
    let extent = (bounds[2] as f64 - bounds[0] as f64) * (bounds[3] as f64 - bounds[1] as f64);
    if land_area < extent * MIN_COVER {
        eprintln!(
            "coastline: {} land polygons cover {:.3}% of the data; not drawn",
            polygons.len(),
            100.0 * land_area / extent.max(1.0)
        );
        return Vec::new();
    }
    let points: usize = polygons.iter().flatten().map(|r| r.len()).sum();
    eprintln!(
        "coastline: {} ways → {} land polygons, {} points; {bridged} breaks bridged, {closed_by_line} closed across the extract's edge, {orphans} stray holes ({:.1?})",
        ways.len(),
        polygons.len(),
        points,
        t.elapsed()
    );
    polygons
}
