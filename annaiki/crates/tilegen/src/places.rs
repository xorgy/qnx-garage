//! What ranks a place's name beyond its own tags: populations from
//! Wikidata, by item, for the places OpenStreetMap counts none for
//! (fetched apart from any build by `tools/places/populations.py`); and
//! the seats of countries, states and counties.

use crate::jurisdiction::{Area, outline};
use crate::rosm::Rosm;
use annaiki_format::class::{LabelClass, is_settlement};
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Populations(HashMap<u32, f64>);

impl Populations {
    /// Where `tools/places/populations.py` writes them.
    pub fn default_path() -> PathBuf {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".local/share/annaiki/places/population.tsv")
    }

    /// From `Q<id>\t<population>` lines; none where there's no file.
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else { return Self::default() };
        let map = text
            .lines()
            .filter_map(|l| {
                let mut cells = l.split('\t');
                let item = cells.next()?.strip_prefix('Q')?.parse().ok()?;
                Some((item, cells.next()?.parse().ok()?))
            })
            .collect();
        Self(map)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// A `wikidata` tag's item's population ("Q60"; the first of several).
    pub fn of(&self, wikidata: &str) -> Option<f64> {
        let item = wikidata.split(';').next()?.trim().strip_prefix('Q')?.parse().ok()?;
        self.0.get(&item).copied()
    }
}

/// The fewest people a seat counts for, by its boundary's level: a
/// country's capital is named as a city of a million is, a county seat
/// as a town of 20,000.
const SEAT_FLOORS: [(u8, f64); 5] = [(2, 1_000_000.0), (3, 300_000.0), (4, 200_000.0), (5, 50_000.0), (6, 20_000.0)];

/// How many a seat counts for at most, against the most populous other
/// place in its boundary: fewer, so that place is named more prominently.
const UNDER_RIVAL: f64 = 0.8;

/// Degrees a side of a grid cell, in 1e-7.
const CELL: i32 = 5_000_000;

/// The settlements that are seats of a boundary (its `admin_centre`, or
/// one inside it with its level's `capital` tag), by node, and how many
/// people each counts for: at least its level's floor, but fewer than
/// the most populous other place of its class or larger in that
/// boundary; its own people where those are more.
#[derive(Default)]
pub struct Seats(HashMap<u32, f64>);

impl Seats {
    pub fn find(rosm: &Rosm, populations: &Populations) -> Self {
        // Settlements: node, point, people, and class (larger first).
        let towns: Vec<(u32, [i32; 2], f64, LabelClass)> = rosm
            .nodes
            .par_iter()
            .enumerate()
            .filter_map(|(i, n)| {
                let t = rosm.tag_slice(n.tags);
                t.get("name")?;
                let (class, people) = crate::classify::place_people(&t, populations)?;
                is_settlement(class).then_some((i as u32, n.coord, people, class))
            })
            .collect();
        let by_id: HashMap<i64, u32> = towns.iter().enumerate().map(|(k, t)| (rosm.nodes[t.0 as usize].id, k as u32)).collect();
        // Boundaries a seat is named for: level, outline, and the seat its
        // relation names.
        let found: Vec<(u8, Area, Option<u32>)> = rosm
            .relations
            .par_iter()
            .enumerate()
            .filter_map(|(ri, rel)| {
                let t = rosm.tag_slice(rel.tags);
                if !t.is("boundary", "administrative") {
                    return None;
                }
                let level: u8 = t.get("admin_level")?.parse().ok()?;
                SEAT_FLOORS.iter().any(|f| f.0 == level).then_some(())?;
                let seat = rosm.relation_nodes(ri as u32).iter().find(|m| rosm.str(m.role) == "admin_centre").and_then(|m| by_id.get(&m.id).copied());
                Some((level, Area::new(0, &outline(rosm, rel)?), seat))
            })
            .collect();
        let mut grid: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        let cell = |p: [i32; 2]| (p[0].div_euclid(CELL), p[1].div_euclid(CELL));
        for (i, (_, a, _)) in found.iter().enumerate() {
            let (c0, c1) = (cell([a.bbox[0], a.bbox[1]]), cell([a.bbox[2], a.bbox[3]]));
            for x in c0.0..=c1.0 {
                for y in c0.1..=c1.1 {
                    grid.entry((x, y)).or_default().push(i as u32);
                }
            }
        }
        // Each boundary's settlements.
        let mut within: Vec<(u32, u32)> = towns
            .par_iter()
            .enumerate()
            .flat_map_iter(|(k, &(_, p, _, _))| {
                let found = &found;
                grid.get(&cell(p)).into_iter().flatten().filter(move |&&a| found[a as usize].1.contains(p)).map(move |&a| (a, k as u32))
            })
            .collect();
        within.par_sort_unstable();
        let mut seats: HashMap<u32, f64> = HashMap::new();
        for run in within.chunk_by(|a, b| a.0 == b.0) {
            let (level, _, named) = &found[run[0].0 as usize];
            let floor = SEAT_FLOORS.iter().find(|f| f.0 == *level).map_or(0.0, |f| f.1);
            let capital = |k: u32| {
                let t = rosm.tag_slice(rosm.nodes[towns[k as usize].0 as usize].tags);
                t.get("capital").is_some_and(|c| c == level.to_string() || *level == 2 && c == "yes")
            };
            let Some(seat) = named.filter(|s| run.iter().any(|w| w.1 == *s)).or_else(|| run.iter().map(|w| w.1).find(|&k| capital(k))) else { continue };
            let own = towns[seat as usize].2;
            // Its rivals: the places mapped as settlements as large as it
            // (not a township's village-tagged label beside a city).
            let class = towns[seat as usize].3;
            let rival = run.iter().map(|w| &towns[w.1 as usize]).filter(|t| t.0 != towns[seat as usize].0 && t.3 <= class).map(|t| t.2).fold(0.0, f64::max);
            let counted = if own >= rival { own.max(floor) } else { own.max(floor.min(rival * UNDER_RIVAL)) };
            let node = towns[seat as usize].0;
            let e = seats.entry(node).or_insert(0.0);
            *e = e.max(counted);
        }
        Self(seats)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many people a node's settlement counts for as a seat.
    pub fn of(&self, node: u32) -> Option<f64> {
        self.0.get(&node).copied()
    }
}
