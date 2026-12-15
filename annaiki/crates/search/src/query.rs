//! Queries: what was typed, read as an address, a street, a place, a kind
//! of place or a locality, and looked for around where it matters.
//!
//! A query isn't parsed once. Its words are given the roles they could
//! have: a house number first, a unit after "Apt", a postcode or state at
//! the end, a locality after a comma or as the last words, a kind of place
//! ("gas", "coffee"). Each reading is looked up, and the index decides
//! which fits. A word still being typed matches the start of a word, and a
//! long one matches with a letter or two wrong.
//!
//! The words pick the shards to read: those with every word in them, within
//! the locality or postcode named. Then where the search is decides which
//! of those to read first and how results rank:
//! - near the car: by driving time, the car's heading and the roads' turns
//!   counted, from a search over the roads out from the car;
//! - along the route: by the time a stop adds to it, from searches out from
//!   the route ahead and back to it;
//! - near a point: by distance from it;
//! - otherwise by distance from what the map shows.

use crate::category::{self, CATEGORIES};
use crate::file::*;
use crate::text::{self, HouseNumber, NO_STATE, STATES};
use annaiki_route::file::{CELL, Routing, cell};
use annaiki_route::metric::{Metric, Preferences};
use annaiki_route::plan::{self, Route, Snap, arrival_penalty, meters};
use annaiki_route::overlay::Weights;
use annaiki_route::query::{Goal, Spread, Start, spread, spread_overlay};
use std::collections::HashMap;

/// Where a search is.
#[derive(Clone, Copy)]
pub enum Around<'r> {
    /// Nowhere in particular; around what the map shows, if given.
    View(Option<[i32; 2]>),
    /// The car, where it is and heading where it's heading (degrees).
    Car { at: [i32; 2], heading: Option<f64> },
    /// A point on the map; with drive times from the car, if given.
    Point { at: [i32; 2], car: Option<([i32; 2], Option<f64>)> },
    /// A route being driven, `progress` metres along it: places a stop at
    /// costs at most `detour` seconds, within `horizon` seconds ahead.
    Route { route: &'r Route, progress: f64, horizon: f64, detour: f64 },
}

pub struct Request<'r> {
    pub text: &'r str,
    pub around: Around<'r>,
    pub limit: usize,
    pub prefs: Preferences,
    /// The overlay's weights for `prefs`, to search the roads by: without
    /// them, searches go turn by turn all the way.
    pub weights: Option<&'r Weights<'r>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Address,
    Street,
    Place,
    Locality,
    Postcode,
    /// A point by its code: a 地号 in Japan, or a plus code.
    Code,
}

/// How an address was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Number {
    /// As asked.
    Exact,
    /// The number, with another letter or part after it.
    Close,
    /// Between two along an interpolation line.
    Interpolated,
    /// Placed between the nearest numbers either side.
    Estimated,
    /// Not found: the street.
    Missing,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub what: What,
    pub name: String,
    pub detail: String,
    pub point: [i32; 2],
    pub access: Option<Access>,
    /// How well the words match, up to 1.
    pub score: f64,
    pub number: Option<Number>,
    pub category: u16,
    /// Metres from where the search is.
    pub meters: f64,
    /// Driving time from the car, seconds.
    pub seconds: Option<f64>,
    /// Seconds a stop here adds to the route.
    pub detour: Option<f64>,
    /// Metres ahead of the car along the route, to where the route comes
    /// closest.
    pub ahead: Option<f64>,
    /// Energy, J, a car draws driving there, and along a route what a stop
    /// there adds: as the caller works them out for its car.
    pub energy: Option<f64>,
    pub energy_added: Option<f64>,
    /// What it ranked by: the higher the better.
    pub rank: f64,
    /// For showing it: its address as written, its town and state, its
    /// opening hours as OSM gives them.
    pub address: String,
    pub town: String,
    pub hours: String,
    /// A filling or charging station's identifiers, as [`crate::file::Poi::ids`].
    pub ids: String,
}

impl Hit {
    /// Its identifiers, key and value.
    pub fn ids(&self) -> impl Iterator<Item = (&str, &str)> {
        self.ids.lines().filter_map(|l| l.split_once('='))
    }

    pub fn id(&self, key: &str) -> Option<&str> {
        self.ids().find(|(k, _)| *k == key).map(|(_, v)| v)
    }
}

/// What a search did, for measuring it.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub readings: usize,
    pub shards: usize,
    pub candidates: usize,
    pub settled: usize,
}

/// A reading of a query.
#[derive(Clone, Debug, Default)]
struct Reading {
    number: Option<HouseNumber>,
    unit: Option<String>,
    /// The words naming the street or place, canonical.
    name: Vec<String>,
    /// Whether the last of `name` may be cut short.
    partial: bool,
    locality: Vec<String>,
    locality_partial: bool,
    states: Vec<u8>,
    postcode: Option<String>,
    categories: Vec<u16>,
    /// The last words were split off as the locality.
    split: bool,
    /// Read only if the others find nothing good: the house number as part
    /// of the name.
    fallback: bool,
}

/// Shards read at most for one reading.
const MAX_SHARDS: usize = 48;
/// Results that go on to be timed by searching the roads.
const TIMED: usize = 64;
/// How much a doubling of distance or time counts against a match.
const DISTANCE_WEIGHT: f64 = 0.08;
/// Driving searches go no further than this, seconds...
const DRIVE_BUDGET: f64 = 45.0 * 60.0;
/// ...and time nothing further off than this, metres.
const DRIVE_REACH: f64 = 60_000.0;

/// The ways a query can be read: first as a Japanese address with its
/// numbers, where it's one, then the usual ways.
fn readings(q: &str) -> Vec<Reading> {
    let mut out: Vec<Reading> = text::japanese_address(q)
        .into_iter()
        .filter_map(|a| {
            let number = HouseNumber::parse(a.number.as_deref()?)?;
            let states = a.prefecture.map_or_else(Vec::new, |p| text::state_by_name(&text::normalize(p)));
            Some(Reading { number: Some(number), name: text::normalize(&a.district), locality: text::normalize(&a.locality), states, ..Default::default() })
        })
        .collect();
    out.extend(plain_readings(q));
    out
}

/// The ways a query can be read: a house number leading it, a locality
/// after a comma or at its end.
fn plain_readings(q: &str) -> Vec<Reading> {
    let typing = !q.ends_with([' ', ',']);
    let parts: Vec<&str> = q.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return Vec::new();
    }
    let mut base = Reading::default();
    // A house number leads the first part.
    let mut first: Vec<&str> = parts[0].split_whitespace().collect();
    let only_postcode = parts.len() == 1 && text::postcode(&first).is_some_and(|(_, used)| used == first.len());
    if first.len() > 1 && !only_postcode {
        let two = first.len() > 2 && first[1].contains('/');
        let lead = if two { format!("{} {}", first[0], first[1]) } else { first[0].to_owned() };
        if let Some(n) = HouseNumber::parse(&lead) {
            base.number = Some(n);
            first.drain(..if two { 2 } else { 1 });
        }
    }
    let mut first = first.join(" ");
    // A unit after "#", in an address.
    if base.number.is_some()
        && let Some(i) = first.find('#')
    {
        let after: Vec<String> = text::words(&first[i + 1..]);
        base.unit = after.first().cloned();
        let rest = after.get(1..).unwrap_or_default().join(" ");
        first = format!("{} {rest}", &first[..i]);
    }
    let mut name: Vec<String> = text::words(&first);
    // A unit, wherever it is in the first part.
    if let Some(i) = (0..name.len()).find(|&i| text::is_unit_word(&name[i], name.get(i + 1).map(String::as_str))) {
        let end = (i + 2).min(name.len());
        base.unit = name.get(end - 1).cloned();
        name.drain(i..end);
    }
    let mut rest: Vec<String> = parts[1..].iter().flat_map(|p| text::words(p)).collect();
    // A postcode at the very end.
    let tail = if rest.is_empty() { &mut name } else { &mut rest };
    for n in (1..=2).rev() {
        if tail.len() >= n {
            let refs: Vec<&str> = tail[tail.len() - n..].iter().map(String::as_str).collect();
            if let Some((code, used)) = text::postcode(&refs)
                && used == n
            {
                base.postcode = Some(code);
                tail.truncate(tail.len() - n);
                break;
            }
        }
    }
    let canon = |w: &[String]| -> Vec<String> { w.iter().map(|w| text::canonical(w).to_owned()).collect() };
    let typed_last = typing && base.postcode.is_none();
    let mut out = Vec::new();
    let with_kinds = |mut r: Reading| {
        if r.number.is_none() {
            r.categories = category::asked(&r.name);
        }
        r
    };
    if !rest.is_empty() {
        // After a comma: the locality, perhaps with its state ("Village of
        // Maine" may end in one).
        let loc = canon(&rest);
        let mut options = vec![(loc.clone(), Vec::new())];
        if let Some((n, states)) = text::trailing_state(&loc) {
            options.insert(0, (loc[..loc.len() - n].to_vec(), states));
        }
        for (locality, states) in options {
            let mut r = base.clone();
            r.name = canon(&name);
            r.locality_partial = typed_last && states.is_empty();
            r.locality = locality;
            r.states = states;
            out.push(with_kinds(r));
        }
        return number_as_name(out, &base);
    }
    // Without one, the last words may be a state ("NE" may be Nebraska or
    // northeast) and a locality before it, or neither.
    let all = canon(&name);
    let mut splits = vec![(all.clone(), Vec::new())];
    if let Some((n, states)) = text::trailing_state(&all)
        && n < all.len()
    {
        splits.push((all[..all.len() - n].to_vec(), states));
    }
    for (words, states) in splits {
        let partial = typed_last && states.is_empty();
        for n in 1..=4.min(words.len().saturating_sub(1)) {
            let mut r = base.clone();
            r.name = words[..words.len() - n].to_vec();
            r.locality = words[words.len() - n..].to_vec();
            r.split = true;
            r.locality_partial = partial;
            r.states = states.clone();
            out.push(with_kinds(r));
        }
        let mut r = base.clone();
        r.name = words;
        r.partial = partial;
        r.states = states;
        out.push(with_kinds(r));
    }
    number_as_name(out, &base)
}

/// The readings again with what was read as a house number as the first
/// word of the name: "1st Ave", "7 Mile Rd", "1 Under Bar & Grill".
fn number_as_name(mut out: Vec<Reading>, base: &Reading) -> Vec<Reading> {
    let Some(n) = &base.number else { return out };
    if !n.text.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return out;
    }
    let more: Vec<Reading> = out
        .iter()
        .map(|r| {
            let mut r = r.clone();
            r.name.insert(0, text::canonical(&n.text).to_owned());
            r.number = None;
            r.categories = category::asked(&r.name);
            r.fallback = true;
            r
        })
        .collect();
    out.extend(more);
    out
}

/// How well query words match a name's words, if they do: every word
/// must find one of the name's, exactly, by its start (the word being
/// typed, or any of three letters or more), or misspelt a little. Words
/// that only say a street's type or direction may be left out on either
/// side, at a small cost; other words of the name left over cost more.
pub fn match_words(q: &[String], partial: bool, name: &[String]) -> Option<f64> {
    match_names(q, partial, name, name.len() as u32)
}

/// [`match_words`] against a name's words and its other names' after them:
/// the name's own are the first `named & 0xFFFF`, and where the name is in
/// Japanese, its romaji the next `named >> 16`. Words of other names left
/// over cost nothing.
pub fn match_names(q: &[String], partial: bool, name: &[String], named: u32) -> Option<f64> {
    let (own, romaji) = ((named & 0xFFFF) as usize, (named >> 16) as usize);
    if q.is_empty() {
        return None;
    }
    let mut used = vec![false; name.len()];
    let mut score = 1.0;
    for (i, w) in q.iter().enumerate() {
        let last = i + 1 == q.len();
        // Japanese words are matched exactly or by prefix, never misspelt.
        let cjk = text::has_cjk(w);
        let mut best: Option<(f64, usize)> = None;
        for (j, n) in name.iter().enumerate() {
            if used[j] {
                continue;
            }
            let s = if n == w {
                1.0
            } else if (last && partial || w.len() >= 3) && text::prefix_of(w, n) {
                if last && partial { 0.9 } else { 0.75 }
            } else {
                // Misspelt: the word, or a word it's short for ("Steret"
                // for Street).
                let mut forms: Vec<&str> = text::spellings(n).collect();
                forms.push(n);
                if cjk {
                    continue;
                }
                let close = forms.into_iter().filter_map(|n| text::edits(w, n, text::tolerance(w.chars().count().min(n.chars().count()))));
                match close.min() {
                    Some(1) => 0.7,
                    Some(2) => 0.55,
                    _ => continue,
                }
            };
            if best.is_none_or(|b| s > b.0) {
                best = Some((s, j));
            }
        }
        match best {
            Some((s, j)) => {
                used[j] = true;
                score *= s;
            }
            // A direction the name has another of: East isn't West.
            None if text::is_direction(w) && name.iter().any(|n| text::is_direction(n)) => score *= 0.45,
            // Another kind of street: Walker Rd isn't Walker St, quite.
            None if text::is_weak(w) && name.iter().any(|n| text::is_weak(n) && !text::is_direction(n)) => score *= 0.75,
            None if text::is_weak(w) => score *= 0.85,
            None => return None,
        }
    }
    // Words of the name left over; for a query in Latin letters, of the
    // name in romaji instead of in Japanese.
    let latin = romaji > 0 && !q.iter().any(|w| text::has_cjk(w));
    let counted = if latin && romaji > 0 { own..own + romaji } else { 0..own };
    for j in counted {
        if !used[j] {
            score *= if text::is_weak(&name[j]) { 0.97 } else { 0.9 };
        }
    }
    Some(score)
}

/// Whether a query names a locality: every word of the query matched by
/// one of the name's, and every word of the name by one of the query's,
/// but for words saying what kind of locality it is.
fn covers(q: &[String], partial: bool, name: &[String]) -> bool {
    let like = |i: usize, w: &String, n: &String| {
        w == n || (partial && i + 1 == q.len() && text::prefix_of(w, n)) || text::edits(w, n, text::word_tolerance(w, w.chars().count().min(n.chars().count()))).is_some()
    };
    name.iter().all(|n| text::is_locality_kind(n) || q.iter().enumerate().any(|(i, w)| like(i, w, n)))
        && q.iter().enumerate().all(|(i, w)| text::is_locality_kind(w) || name.iter().any(|n| like(i, w, n)))
}

pub struct Searcher<'s, 'g, 'a> {
    pub file: &'s SearchFile<'s>,
    pub g: &'g Routing<'a>,
}

/// A candidate before it's placed and ranked.
struct Found {
    hit: Hit,
    /// A street's name and town, for one found in two shards.
    key: Option<(String, String)>,
}

impl<'s, 'g, 'a> Searcher<'s, 'g, 'a> {
    pub fn new(file: &'s SearchFile<'s>, g: &'g Routing<'a>) -> Self {
        Searcher { file, g }
    }

    /// The shards with streets or places using a word: exactly, or (cut
    /// short) any word it starts.
    fn word_shards(&self, w: &str, partial: bool) -> Option<Vec<u32>> {
        let mut terms: Vec<Term> = self.file.term(w).into_iter().collect();
        if partial {
            terms.extend(self.file.prefixed(w, 64));
            for c in text::completions(w) {
                terms.extend(self.file.term(c));
            }
        }
        if terms.is_empty() {
            return None;
        }
        let mut out: Vec<u32> = terms.iter().flat_map(|t| self.file.postings(t).shards).collect();
        out.sort_unstable();
        out.dedup();
        Some(out)
    }

    /// Localities named by words, best first: all of their name's words
    /// matching, in the states given.
    fn localities(&self, words: &[String], partial: bool, states: &[u8], near: Option<[i32; 2]>) -> Vec<(u32, f64)> {
        let strong: Vec<&String> = words.iter().collect();
        let Some(first) = strong.first() else { return Vec::new() };
        let mut cands: Vec<u32> = Vec::new();
        let last = strong.len() == 1 && partial;
        let mut terms: Vec<Term> = self.file.term(first).into_iter().collect();
        if last {
            terms.extend(self.file.prefixed(first, 32));
        }
        if terms.is_empty() && first.chars().count() >= 4 {
            // A misspelt name: words close to it, by their start.
            let start: String = first.chars().take(2).collect();
            terms.extend(self.file.prefixed(&start, 256));
        }
        for t in &terms {
            cands.extend(self.file.postings(t).localities);
        }
        cands.sort_unstable();
        cands.dedup();
        let mut out: Vec<(u32, f64)> = cands
            .into_iter()
            .filter_map(|i| {
                let l = &self.file.localities[i as usize];
                // A state not known (an outline cut off by an extract's
                // edge) might be it.
                if !states.is_empty() && l.state != NO_STATE && !states.contains(&l.state) {
                    return None;
                }
                let name = text::normalize(self.file.locality_name(i));
                let s = match_words(words, partial, &name).or_else(|| {
                    let short: Vec<String> = words.iter().filter(|w| !text::is_locality_kind(w)).cloned().collect();
                    match_words(&short, partial, &name)
                })?;
                // Whole names only: "Lansing" isn't "East Lansing", nor
                // "Johns" "St. Johns", nor "Clinton Ave" "Clinton County".
                if !covers(words, partial, &name) {
                    return None;
                }
                // A city before the state or county of its name: they're
                // named after it, and what's meant is usually the city.
                let broad = match l.kind {
                    LOC_STATE => 0.12,
                    LOC_COUNTY => 0.06,
                    LOC_TOWNSHIP => 0.02,
                    _ => 0.0,
                };
                let mut rank = s + (l.population as f64 + 1.0).ln() * 0.01 - broad;
                if let Some(p) = near {
                    rank -= DISTANCE_WEIGHT * 0.5 * (1.0 + meters(p, l.center) / 10_000.0).ln();
                }
                Some((i, rank.min(s + 0.2)))
            })
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        if std::env::var_os("AKS_DEBUG").is_some() {
            for &(i, r) in out.iter().take(8) {
                let l = &self.file.localities[i as usize];
                eprintln!("  locality #{i} {} ({}, pop {}) at {:?}: rank {r:.3}, {} shards", self.file.locality_name(i), locality_kind_name(l.kind), l.population, l.center, self.file.locality_shards(i).len());
            }
        }
        out
    }

    /// The point a code names (`lat`, `lon`), on its nearest road, called
    /// by the code and that road.
    fn code_hit(&self, code: String, lat: f64, lon: f64) -> Option<Hit> {
        let point = [(lon * 1e7).round() as i32, (lat * 1e7).round() as i32];
        let snap = annaiki_route::plan::snap_destination(self.g, point)?;
        let road = self.g.str(self.g.ways[self.g.edges[snap.edge as usize].way as usize].name).to_owned();
        let access = Access { edge: snap.edge, fraction: snap.fraction as f32, side: snap.side };
        Some(hit(What::Code, code, road, point, Some(access), 1.0))
    }

    /// The point a plus code names: a full code alone, a short one nearest
    /// the locality named after it, else nearest `focus`.
    fn plus_code_hit(&self, code: &str, rest: &str, focus: Option<[i32; 2]>) -> Option<Hit> {
        let full = if pluscode::is_full(code) {
            code.to_owned()
        } else {
            // The locality, its state or the like after it aside if need be.
            let mut words = text::normalize(rest);
            let mut near = None;
            while !words.is_empty() && near.is_none() {
                near = self.localities(&words, false, &[], focus).first().map(|&(i, _)| self.file.localities[i as usize].center);
                words.pop();
            }
            let [lon, lat] = near.or(focus)?.map(|v| v as f64 * 1e-7);
            pluscode::recover_nearest(code, lat, lon)?
        };
        let (lat, lon) = pluscode::decode(&full)?.center();
        self.code_hit(full, lat, lon)
    }

    /// Where a search is, as a point.
    fn focus(around: &Around) -> Option<[i32; 2]> {
        match around {
            Around::View(p) => *p,
            Around::Car { at, .. } | Around::Point { at, .. } => Some(*at),
            Around::Route { route, progress, .. } => Some(route.at(*progress).0),
        }
    }

    /// The locality's name for a street's or place's localities: the town
    /// its addresses give, else its city, village or township.
    pub fn place_line(&self, locs: &[u32]) -> String {
        let pick = |kinds: &[u8]| locs.iter().copied().find(|&l| kinds.contains(&self.file.localities[l as usize].kind));
        let town = pick(&[LOC_POSTAL]).or_else(|| pick(&[LOC_CITY, LOC_TOWN, LOC_VILLAGE])).or_else(|| pick(&[LOC_HAMLET, LOC_SUBURB])).or_else(|| pick(&[LOC_TOWNSHIP]));
        let state = locs.iter().map(|&l| self.file.localities[l as usize].state).find(|&s| s != NO_STATE);
        let mut out = town.map(|t| self.file.locality_name(t).to_owned()).unwrap_or_default();
        // Japan's prefecture leads, as its addresses are written.
        if let Some(s) = state.filter(|&s| STATES[s as usize].2 == "JP") {
            return format!("{}{out}", STATES[s as usize].0);
        }
        if let Some(s) = state {
            if !out.is_empty() {
                out.push_str(", ");
            }
            out.push_str(STATES[s as usize].0);
        }
        out
    }

    fn in_states(&self, locs: &[u32], states: &[u8]) -> bool {
        states.is_empty() || locs.iter().all(|&l| self.file.localities[l as usize].state == NO_STATE) || locs.iter().any(|&l| states.contains(&self.file.localities[l as usize].state))
    }

    pub fn search(&self, req: &Request) -> (Vec<Hit>, Stats) {
        let mut stats = Stats::default();
        let focus = Self::focus(&req.around);
        let mut found: Vec<Found> = Vec::new();
        // A code is the point it names, nothing else: a 地号, or a plus
        // code and what it's near.
        let reads = if let Some(code) = chigou::parse(req.text) {
            let hit = chigou::decode_center(code).and_then(|(lat, lon)| self.code_hit(code.to_string(), lat as f64, lon as f64));
            found.extend(hit.map(|hit| Found { hit, key: None }));
            Vec::new()
        } else if let Some((code, rest)) = pluscode::read(req.text) {
            found.extend(self.plus_code_hit(&code, rest, focus).map(|hit| Found { hit, key: None }));
            Vec::new()
        } else {
            readings(req.text)
        };
        stats.readings = reads.len();
        for r in reads.iter().filter(|r| !r.fallback) {
            self.read(r, focus, &req.around, req.limit, &mut found, &mut stats);
        }
        if !found.iter().any(|f| f.hit.score >= 0.85) {
            for r in reads.iter().filter(|r| r.fallback) {
                self.read(r, focus, &req.around, req.limit, &mut found, &mut stats);
            }
        }
        // The same thing found by two readings, or a street in two shards:
        // its best.
        found.sort_by(|a, b| b.hit.score.total_cmp(&a.hit.score));
        let mut seen: HashMap<(u8, String, i32, i32), ()> = HashMap::new();
        let mut streets: HashMap<(String, String), ()> = HashMap::new();
        let mut hits: Vec<Hit> = Vec::new();
        for f in found {
            let h = &f.hit;
            let k = (h.what as u8, h.name.clone(), h.point[0] / 2000, h.point[1] / 2000);
            if seen.insert(k, ()).is_some() {
                continue;
            }
            if let Some(k) = f.key
                && streets.insert(k, ()).is_some()
            {
                continue;
            }
            hits.push(f.hit);
        }
        stats.candidates = hits.len();
        for h in &mut hits {
            h.meters = focus.map_or(0.0, |p| meters(p, h.point));
        }
        // Rank by the words first, then where the search is, the closest of
        // equal matches first: along a route, closest to it, and as many
        // from each stretch of it as from another.
        if let Around::Route { route, progress, horizon, .. } = req.around {
            let points = route_samples(route, progress, horizon);
            let place = |h: &Hit| {
                let (k, d) = points.iter().enumerate().map(|(k, &p)| (k, meters(p, h.point))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((0, 0.0));
                (k, h.score - DISTANCE_WEIGHT * (1.0 + d / 1000.0).ln())
            };
            let mut placed: Vec<(usize, f64, Hit)> = hits.drain(..).map(|h| {
                let (k, r) = place(&h);
                (k, r, h)
            }).collect();
            placed.sort_by(|a, b| b.1.total_cmp(&a.1));
            let mut taken = vec![0usize; points.len()];
            let per = TIMED.div_ceil(points.len().max(1)).max(2);
            for (k, _, h) in placed {
                if taken[k] < per {
                    taken[k] += 1;
                    hits.push(h);
                }
            }
        } else {
            hits.sort_by(|a, b| (b.score - DISTANCE_WEIGHT * (1.0 + b.meters / 1000.0).ln()).total_cmp(&(a.score - DISTANCE_WEIGHT * (1.0 + a.meters / 1000.0).ln())));
            hits.truncate(TIMED.max(req.limit));
        }
        match req.around {
            Around::Car { at, heading } => self.time_from_car(&mut hits, at, heading, req, &mut stats),
            Around::Point { car: Some((at, heading)), .. } => self.time_from_car(&mut hits, at, heading, req, &mut stats),
            Around::Route { route, progress, horizon, detour } => self.time_along(&mut hits, route, progress, horizon, detour, req, &mut stats),
            _ => {}
        }
        for h in &mut hits {
            // A town is a destination from afar: its distance counts for
            // less, and its size for more.
            let (weight, bonus) = match h.what {
                What::Locality => (0.3, 0.02),
                _ => (1.0, 0.0),
            };
            h.rank = h.score + bonus
                - weight
                    * DISTANCE_WEIGHT
                    * match req.around {
                        Around::Car { .. } => (1.0 + h.seconds.unwrap_or(h.meters / 12.0 + 120.0) / 60.0).ln(),
                        Around::Route { .. } => match h.detour {
                            Some(d) => (1.0 + d / 60.0).ln(),
                            None => 10.0,
                        },
                        _ => (1.0 + h.meters / 1000.0).ln(),
                    };
        }
        // Along a route, a place it doesn't pass within the detour asked
        // isn't along it.
        if let Around::Route { detour, .. } = req.around {
            hits.retain(|h| h.detour.is_some_and(|d| d <= detour) || matches!(h.what, What::Locality | What::Postcode | What::Code));
        }
        hits.sort_by(|a, b| b.rank.total_cmp(&a.rank));
        // One of a name within a short walk: a rest area's two sides, a
        // shop mapped as a point and a building, a place and its drive.
        let mut kept: Vec<Hit> = Vec::new();
        for h in hits {
            if !kept.iter().any(|k| k.name.eq_ignore_ascii_case(&h.name) && meters(k.point, h.point) < 500.0) {
                kept.push(h);
            }
        }
        // Along a route: the best of each stretch, in the order they come.
        if let Around::Route { route, progress, horizon, .. } = req.around {
            let length = route_samples(route, progress, horizon).windows(2).map(|w| meters(w[0], w[1])).sum::<f64>();
            let stretch = (length / req.limit.max(1) as f64).max(5_000.0);
            let mut best: Vec<Hit> = Vec::new();
            let mut rest: Vec<Hit> = Vec::new();
            for h in kept {
                let bin = (h.ahead.unwrap_or(0.0) / stretch) as i64;
                if best.iter().any(|b| (b.ahead.unwrap_or(0.0) / stretch) as i64 == bin) {
                    rest.push(h);
                } else {
                    best.push(h);
                }
            }
            best.truncate(req.limit);
            best.extend(rest.into_iter().take(req.limit - best.len()));
            best.sort_by(|a, b| a.ahead.unwrap_or(0.0).total_cmp(&b.ahead.unwrap_or(0.0)));
            kept = best;
        }
        kept.truncate(req.limit);
        (kept, stats)
    }

    fn read(&self, r: &Reading, focus: Option<[i32; 2]>, around: &Around, limit: usize, found: &mut Vec<Found>, stats: &mut Stats) {
        // Localities and postcodes asked for constrain where to look.
        let mut within: Option<Vec<u32>> = None;
        let mut named: Vec<u32> = Vec::new();
        if !r.locality.is_empty() {
            let locs = self.localities(&r.locality, r.locality_partial, &r.states, focus);
            if locs.is_empty() {
                return;
            }
            let top = locs[0].1;
            named = locs.iter().take_while(|l| l.1 >= top - 0.15).take(4).map(|l| l.0).collect();
            // A state or county of the same name as a city named too is
            // too broad to look through.
            let kind = |l: u32| self.file.localities[l as usize].kind;
            if named.iter().any(|&l| kind(l) > LOC_COUNTY) {
                named.retain(|&l| kind(l) > LOC_COUNTY);
            }
            let mut s: Vec<u32> = named.iter().flat_map(|&l| self.file.locality_shards(l).iter().copied()).collect();
            s.sort_unstable();
            s.dedup();
            within = Some(s);
        }
        if let Some(code) = &r.postcode {
            match self.file.postcode(code).or_else(|| self.file.postcode(text::postcode_area(code))) {
                Some((i, shards)) => {
                    if r.name.is_empty() && r.number.is_none() {
                        let p = &self.file.postcodes[i];
                        found.push(Found { hit: hit(What::Postcode, p.code().to_owned(), STATES.get(p.state as usize).map_or("", |s| s.0).to_owned(), p.center, None, 1.0), key: None });
                        return;
                    }
                    within = Some(match within {
                        Some(w) => w.into_iter().filter(|s| shards.contains(s)).collect(),
                        None => shards.to_vec(),
                    });
                }
                None if r.name.is_empty() => return,
                None => {}
            }
        }
        // Just a locality ("Lansing", "Lansing, MI"): the localities.
        if r.number.is_none() && r.locality.is_empty() && !r.name.is_empty() {
            for (i, s) in self.localities(&r.name, r.partial, &r.states, focus).into_iter().take(5) {
                let l = &self.file.localities[i as usize];
                let state = STATES.get(l.state as usize).map_or("", |s| s.0);
                let detail = if state.is_empty() { locality_kind_name(l.kind).to_owned() } else { format!("{}, {state}", locality_kind_name(l.kind)) };
                let s = match_words(&r.name, r.partial, &text::normalize(self.file.locality_name(i))).unwrap_or(s).min(1.0);
                // A town or city by its name is what's meant before a street
                // of the name; a township or county, after.
                let s = if l.kind <= LOC_TOWNSHIP { s * 0.9 } else { s };
                found.push(Found { hit: hit(What::Locality, self.file.locality_name(i).to_owned(), detail, l.center, None, s), key: None });
            }
        }
        // Words only saying a kind of street ("St"), left when a locality
        // was split off ("St Johns"), name nothing: "North Street" whole
        // does.
        if r.split && r.categories.is_empty() && r.name.iter().all(|w| text::is_weak(w)) {
            return;
        }
        // Shards with every word.
        let mut shards: Option<Vec<u32>> = within;
        let strong: Vec<(usize, &String)> = r.name.iter().enumerate().filter(|(_, w)| !text::is_weak(w)).collect();
        let words: Vec<(usize, &String)> = if strong.is_empty() { r.name.iter().enumerate().collect() } else { strong };
        let mut by_category: Option<Vec<u32>> = None;
        if !r.categories.is_empty() {
            let mut s: Vec<u32> = r.categories.iter().filter_map(|&c| self.file.term(&category::term(c))).flat_map(|t| self.file.postings(&t).shards).collect();
            s.sort_unstable();
            s.dedup();
            by_category = Some(s);
        }
        let mut by_words: Option<Vec<u32>> = None;
        // Shards to read first: those with a word a word not found anywhere
        // may be misspelt for. Only first: the misspelling may be in its
        // first letters, and then the word it's for isn't among these.
        let mut likely: Option<Vec<u32>> = None;
        for (i, w) in &words {
            let partial = r.partial && *i + 1 == r.name.len();
            let Some(s) = self.word_shards(w, partial) else {
                let tol = text::word_tolerance(w, w.chars().count());
                if tol > 0 && w.is_char_boundary(2) {
                    let mut s: Vec<u32> = self
                        .file
                        .prefixed_within(&w[..2], usize::MAX, 512)
                        .into_iter()
                        .filter(|t| text::edits(w, &t.word, tol).is_some())
                        .flat_map(|t| self.file.postings(&t).shards)
                        .collect();
                    s.sort_unstable();
                    s.dedup();
                    likely = Some(match likely {
                        None => s,
                        Some(prev) => intersect(&prev, &s),
                    });
                }
                continue;
            };
            by_words = Some(match by_words {
                None => s,
                Some(prev) => intersect(&prev, &s),
            });
        }
        let by_words_len = by_words.as_ref().map(Vec::len);
        let by_category_len = by_category.as_ref().map(Vec::len);
        // A kind of place's words may also be in names ("Coffee Corner").
        let pick = match (by_words, by_category) {
            (Some(w), Some(c)) => Some(union(&w, &c)),
            (w, c) => w.or(c),
        }
        // Every word misspelt, and nowhere named: where words like them are.
        .or_else(|| likely.clone().filter(|_| shards.is_none()));
        if let Some(p) = pick {
            shards = Some(match shards {
                None => p,
                Some(s) => intersect(&s, &p),
            });
        }
        if std::env::var_os("AKS_DEBUG").is_some() {
            let names: Vec<String> = named.iter().map(|&l| format!("{} #{l} ({} shards)", self.file.locality_name(l), self.file.locality_shards(l).len())).collect();
            eprintln!(
                "reading {:?} #{:?} in {:?} {:?}: localities [{}]; shards: words {:?}, kinds {:?}, all {:?}",
                r.name,
                r.number.as_ref().map(|n| &n.text),
                r.locality,
                r.states,
                names.join(", "),
                by_words_len,
                by_category_len,
                shards.as_ref().map(Vec::len)
            );
        }
        let Some(mut shards) = shards else { return };
        // Nearest first.
        let route_points: Vec<[i32; 2]> = match around {
            Around::Route { route, progress, horizon, .. } => route_samples(route, *progress, *horizon),
            _ => Vec::new(),
        };
        // A locality or postcode named is where to look from; else where
        // the search is.
        let anchor = named
            .first()
            .map(|&l| self.file.localities[l as usize].center)
            .or_else(|| r.postcode.as_deref().and_then(|c| self.file.postcode(c)).map(|(i, _)| self.file.postcodes[i].center))
            .or(focus);
        let away = |s: u32| -> f64 {
            let b = self.file.shards[s as usize].bbox;
            let to = |p: [i32; 2]| {
                let q = [p[0].clamp(b[0], b[2]), p[1].clamp(b[1], b[3])];
                meters(p, q)
            };
            if !route_points.is_empty() {
                route_points.iter().map(|&p| to(p)).fold(f64::MAX, f64::min)
            } else {
                anchor.map_or(0.0, to)
            }
        };
        let mut order: Vec<(f64, u32)> = shards.drain(..).map(|s| (away(s), s)).collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        if let Some(l) = &likely {
            order.sort_by_key(|o| l.binary_search(&o.1).is_err());
        }
        let mut max_shards = MAX_SHARDS;
        if let Around::Route { detour, .. } = around {
            // Further from the route than a detour could go, at freeway
            // speed, isn't along it; what is, in the order the route
            // passes it.
            order.retain(|o| o.0 <= detour * 0.5 * 30.0);
            let passes = |s: u32| {
                let b = self.file.shards[s as usize].bbox;
                let mid = [((b[0] as i64 + b[2] as i64) / 2) as i32, ((b[1] as i64 + b[3] as i64) / 2) as i32];
                route_points.iter().enumerate().min_by(|a, b| meters(*a.1, mid).total_cmp(&meters(*b.1, mid))).map_or(0, |(k, _)| k)
            };
            order.sort_by_key(|o| passes(o.1));
            max_shards = 2 * MAX_SHARDS;
        }
        // Nearest first, until what's found is plenty and the next shard is
        // well beyond it.
        let before = found.len();
        // An address asked for is one place (or a few of one name, in
        // different towns); anything else, as many as are wanted.
        let enough = if r.number.is_some() { 1 } else { 2 * limit };
        for &(d, s) in order.iter().take(max_shards) {
            // Only good matches count: a street without the number asked
            // for doesn't.
            let mut near: Vec<f64> = found[before..].iter().filter(|f| f.hit.score >= 0.85).map(|f| anchor.map_or(0.0, |p| meters(p, f.hit.point))).collect();
            if near.len() >= enough && anchor.is_some() && route_points.is_empty() {
                near.sort_by(f64::total_cmp);
                if d > 2.0 * near[enough - 1] + 2000.0 {
                    break;
                }
            }
            stats.shards += 1;
            self.scan(s, r, &named, found);
        }
    }

    fn scan(&self, id: u32, r: &Reading, named: &[u32], found: &mut Vec<Found>) {
        let in_named = |locs: &[u32]| named.is_empty() || locs.iter().any(|l| named.contains(l));
        if !r.name.is_empty() {
            let streets = self.file.streets(id);
            for st in streets.iter() {
                let Some(mut s) = match_words(&r.name, r.partial, &st.words) else { continue };
                if !in_named(&st.localities) {
                    s *= 0.6;
                }
                if !self.in_states(&st.localities, &r.states) {
                    s *= 0.5;
                }
                if let Some(pc) = &r.postcode
                    && !st.postcodes.iter().any(|p| p == pc || p == text::postcode_area(pc))
                {
                    s *= 0.8;
                }
                let line = self.place_line(&st.localities);
                let key = Some((st.name.clone(), line.clone()));
                match &r.number {
                    None => {
                        let mut h = hit(What::Street, st.name.clone(), line.clone(), st.point, st.access, s * 0.98);
                        h.town = line;
                        found.push(Found { hit: h, key });
                    }
                    Some(n) => {
                        let (number, written, point, access) = self.house(id, st, n);
                        let factor = match number {
                            Number::Exact => 1.0,
                            Number::Close => 0.95,
                            Number::Interpolated => 0.92,
                            Number::Estimated => 0.8,
                            Number::Missing => 0.6,
                        };
                        // As addresses are written there: Japan's numbers after the district.
                        let name = match number {
                            Number::Missing => st.name.clone(),
                            _ if text::has_cjk(&st.name) => format!("{}{}", st.name, written),
                            _ => format!("{} {}", written.to_uppercase(), st.name),
                        };
                        let mut h = hit(if number == Number::Missing { What::Street } else { What::Address }, name, line.clone(), point, access, s * factor);
                        h.number = Some(number);
                        h.town = line;
                        found.push(Found { hit: h, key: (number == Number::Missing).then_some(key).flatten() });
                    }
                }
            }
        }
        if r.number.is_some() {
            return;
        }
        let pois = self.file.pois(id);
        for p in pois.iter() {
            let by_kind = r.categories.contains(&p.category);
            let by_name = if r.name.is_empty() { None } else { match_names(&r.name, r.partial, &p.words, p.named) };
            let Some(mut s) = by_name.or(by_kind.then_some(0.95)) else { continue };
            if by_kind && by_name.is_some() {
                s = s.max(0.97);
            }
            if !in_named(&p.localities) {
                s *= 0.6;
            }
            if !self.in_states(&p.localities, &r.states) {
                s *= 0.5;
            }
            let label = CATEGORIES[p.category as usize].label;
            let name = if !p.name.is_empty() { p.name.clone() } else if !p.brand.is_empty() { format!("{} ({label})", p.brand) } else { label.to_owned() };
            let town = self.place_line(&p.localities);
            let mut detail = if p.category != category::NONE { label.to_owned() } else { String::new() };
            for part in [&p.address, &town.clone()] {
                if !part.is_empty() {
                    if !detail.is_empty() {
                        detail.push_str(" · ");
                    }
                    detail.push_str(part);
                }
            }
            let mut h = hit(What::Place, name, detail, p.point, p.access, s);
            h.category = p.category;
            h.address = p.address.clone();
            h.town = town;
            h.hours = p.hours.clone();
            h.ids = p.ids.clone();
            found.push(Found { hit: h, key: None });
        }
    }

    /// Where house number `n` is on a street: the address, a point along an
    /// interpolation line, or between the nearest numbers either side; with
    /// the number as found (folded).
    fn house(&self, id: u32, st: &Street, n: &HouseNumber) -> (Number, String, [i32; 2], Option<Access>) {
        // Only a street with numbers near it is read for them.
        if st.addresses + st.lines == 0 || n.number + 200 < st.low || n.number > st.high + 200 {
            return (Number::Missing, n.text.clone(), st.point, st.access);
        }
        let (addrs, lines) = decode_addresses(&self.file.addresses(id), st);
        if let Some(a) = addrs.iter().find(|a| a.written() == n.text) {
            return (Number::Exact, a.written(), a.point, a.access);
        }
        if let Some(a) = addrs.iter().find(|a| a.number == n.number) {
            return (Number::Close, a.written(), a.point, a.access);
        }
        for l in &lines {
            if n.number >= l.from && n.number <= l.to && (n.number - l.from).is_multiple_of(l.step) && l.to > l.from {
                let t = (n.number - l.from) as f64 / (l.to - l.from) as f64;
                let p = along(&l.line, t);
                return (Number::Interpolated, n.text.clone(), p, self.access_on(p, &st.name));
            }
        }
        // The nearest either side on the same side of the street (parity).
        let same: Vec<&Address> = addrs.iter().filter(|a| a.number % 2 == n.number % 2).collect();
        let below = same.iter().filter(|a| a.number < n.number).max_by_key(|a| a.number);
        let above = same.iter().filter(|a| a.number > n.number).min_by_key(|a| a.number);
        match (below, above) {
            (Some(a), Some(b)) if b.number - a.number <= 200 => {
                let t = (n.number - a.number) as f64 / (b.number - a.number) as f64;
                let p = [a.point[0] + ((b.point[0] - a.point[0]) as f64 * t) as i32, a.point[1] + ((b.point[1] - a.point[1]) as f64 * t) as i32];
                (Number::Estimated, n.text.clone(), p, self.access_on(p, &st.name).or(a.access))
            }
            (Some(a), None) | (None, Some(a)) if a.number.abs_diff(n.number) <= 20 => (Number::Estimated, n.text.clone(), a.point, a.access),
            _ => (Number::Missing, n.text.clone(), st.point, st.access),
        }
    }

    /// A search over the roads: by the overlay where there are weights.
    #[allow(clippy::too_many_arguments)]
    fn spread(&self, metric: &Metric, req: &Request, starts: &[Start], goals: &[Goal], backward: bool, budget: i64, nearest: Option<usize>) -> Spread {
        match req.weights {
            Some(w) => spread_overlay(self.g, metric, w, starts, goals, backward, budget, nearest),
            None => spread(self.g, metric, starts, goals, backward, budget, nearest),
        }
    }

    /// The road position nearest a point.
    fn access_at(&self, p: [i32; 2]) -> Option<Access> {
        plan::snap_destination(self.g, p).map(|s| Access { edge: s.edge, fraction: s.fraction as f32, side: s.side })
    }

    /// The position nearest a point on a road called `name`, within about a
    /// kilometre; else on the nearest road.
    fn access_on(&self, p: [i32; 2], name: &str) -> Option<Access> {
        let c = [p[0].div_euclid(CELL), p[1].div_euclid(CELL)];
        let mut edges: Vec<u32> = Vec::new();
        for dx in -1..=1 {
            for dy in -1..=1 {
                edges.extend_from_slice(self.g.edges_in(cell([(c[0] + dx) * CELL, (c[1] + dy) * CELL])));
            }
        }
        edges.sort_unstable();
        edges.dedup();
        let mut best: Option<(f64, Access)> = None;
        for e in edges {
            let edge = &self.g.edges[e as usize];
            if edge.speed == [0, 0] || self.g.str(self.g.ways[edge.way as usize].name) != name {
                continue;
            }
            let mut walked = 0.0;
            for w in self.g.edge_points(e).windows(2) {
                let (ab, ap) = (plan::offset(w[0], w[1]), plan::offset(w[0], p));
                let len2 = ab[0] * ab[0] + ab[1] * ab[1];
                let t = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let d = (ap[0] - ab[0] * t).hypot(ap[1] - ab[1] * t);
                if best.as_ref().is_none_or(|b| d < b.0) {
                    let fraction = if edge.length > 0.0 { ((walked + t * len2.sqrt()) / edge.length as f64).clamp(0.0, 1.0) } else { 0.0 };
                    let cross = ab[0] * ap[1] - ab[1] * ap[0];
                    let side = if d < 2.0 { 0 } else if cross > 0.0 { -1 } else { 1 };
                    best = Some((d, Access { edge: e, fraction: fraction as f32, side }));
                }
                walked += len2.sqrt();
            }
        }
        best.map(|b| b.1).or_else(|| self.access_at(p))
    }

    /// The goals for arriving at a road position, and leaving it.
    fn goals(&self, metric: &Metric, a: &Access, backward: bool, group: u32) -> Vec<Goal> {
        let mut out = Vec::new();
        for (s, past) in [(2 * a.edge, 1.0 - a.fraction as f64), (2 * a.edge + 1, a.fraction as f64)] {
            if !self.g.drivable(s) {
                continue;
            }
            let cost = metric.segment(s) as f64;
            // Forward: the arrival, less the part past it. Backward: on
            // from it, the part after it.
            // Arriving on a private road or one for local traffic is what
            // they're there for.
            let offset = if backward {
                (cost * past).round() as i64
            } else {
                -(cost * past).round() as i64 + arrival_penalty(self.g, s, a.side) - metric.entering(s) as i64
            };
            out.push(Goal { segment: s, offset, group });
            out.extend(self.g.copies_of(s).map(|c| Goal { segment: c, offset, group }));
        }
        out
    }

    /// Driving times from the car to the nearest of the hits, by a search
    /// out from it that stops once it has reached as many as are wanted.
    fn time_from_car(&self, hits: &mut [Hit], at: [i32; 2], heading: Option<f64>, req: &Request, stats: &mut Stats) {
        let Some(from) = plan::snap(self.g, at, heading) else { return };
        let metric = Metric::new(self.g, req.prefs);
        let starts = car_starts(self.g, &metric, &from, heading);
        let mut goals: Vec<Goal> = Vec::new();
        let mut owner: Vec<usize> = Vec::new();
        for (i, h) in hits.iter_mut().enumerate() {
            let Some(a) = h.access else { continue };
            if meters(at, h.point) > DRIVE_REACH {
                continue;
            }
            for g in self.goals(&metric, &a, false, i as u32) {
                // On the car's own road ahead of it: straight there.
                if let Some(st) = starts.iter().find(|s| s.segment == g.segment) {
                    let forward = g.segment.is_multiple_of(2);
                    let car = if forward { from.fraction } else { 1.0 - from.fraction };
                    let place = if forward { a.fraction as f64 } else { 1.0 - a.fraction as f64 };
                    if place >= car {
                        let c = st.cost - (metric.segment(g.segment) as f64 * (1.0 - car)).round() as i64
                            + (metric.segment(g.segment) as f64 * (place - car)).round() as i64
                            + arrival_penalty(self.g, g.segment, a.side);
                        let s = c.max(0) as f64 / 10.0;
                        h.seconds = Some(h.seconds.map_or(s, |o: f64| o.min(s)));
                        continue;
                    }
                    // Behind: come round onto the segment again, through
                    // any turn into it.
                    for p in self.g.turns_to(g.segment) {
                        let into = metric.turn(p, g.segment) as i64 + metric.segment(g.segment) as i64;
                        goals.push(Goal { segment: p, offset: into + g.offset, group: g.group });
                        owner.push(i);
                    }
                    continue;
                }
                goals.push(g);
                owner.push(i);
            }
        }
        if goals.is_empty() {
            return;
        }
        let found = self.spread(&metric, req, &starts, &goals, false, (DRIVE_BUDGET * 10.0) as i64, Some(req.limit + req.limit / 2 + 2));
        stats.settled += found.settled;
        for (k, c) in found.costs.iter().enumerate() {
            if let Some(c) = c {
                let h = &mut hits[owner[k]];
                let s = *c as f64 / 10.0;
                h.seconds = Some(h.seconds.map_or(s, |o| o.min(s)));
            }
        }
    }

    /// What a stop at each hit adds to the route ahead: a search out from
    /// every segment of the route ahead at once (each starting at the cost
    /// of reaching it), and one back to them (each at minus that), within
    /// the detour allowed. A stop's cost is the sum: leaving the route
    /// where it's best to, and rejoining where it's best to.
    #[allow(clippy::too_many_arguments)]
    fn time_along(&self, hits: &mut [Hit], route: &Route, progress: f64, horizon: f64, detour: f64, req: &Request, stats: &mut Stats) {
        let metric = Metric::new(self.g, req.prefs);
        if route.segments.is_empty() {
            return;
        }
        // The cost to the end of each segment ahead, from the car.
        let i0 = route.segment_at(progress);
        let mut ends: Vec<(u32, i64)> = Vec::new();
        let start_of = |i: usize| if i == 0 { 0.0 } else { route.segment_end[i - 1] };
        let mut c = {
            let s = route.segments[i0];
            let len = (route.segment_end[i0] - start_of(i0)).max(1e-6);
            (metric.segment(s) as f64 * ((route.segment_end[i0] - progress) / len).clamp(0.0, 1.0)).round() as i64
        };
        ends.push((route.segments[i0], c));
        for i in i0 + 1..route.segments.len() {
            let (p, s) = (route.segments[i - 1], route.segments[i]);
            c += (metric.turn(p, s) + metric.segment(s)) as i64;
            if c as f64 > horizon * 10.0 {
                break;
            }
            ends.push((s, c));
        }
        let budget = (detour * 10.0) as i64;
        let forward: Vec<Start> = ends.iter().map(|&(s, c)| Start { segment: s, cost: c, base: c }).collect();
        let backward: Vec<Start> = ends.iter().map(|&(s, c)| Start { segment: s, cost: -c, base: -c }).collect();
        // How far into its first segment ahead the car is, as a share of
        // its edge in the direction driven.
        let first = self.g.original(route.segments[i0]);
        let car = {
            let len = (self.g.edge_of(first).length as f64).max(1e-6);
            if i0 == 0 { route.start + progress / len } else { (progress - start_of(i0)) / len }
        };
        let mut fg = Vec::new();
        let mut bg = Vec::new();
        let (mut fo, mut bo) = (Vec::new(), Vec::new());
        for (i, h) in hits.iter().enumerate() {
            let Some(a) = &h.access else { continue };
            for g in self.goals(&metric, a, false, i as u32) {
                // Behind the car on the road it's on: not reached by driving on.
                if self.g.original(g.segment) == first {
                    let place = if first.is_multiple_of(2) { a.fraction as f64 } else { 1.0 - a.fraction as f64 };
                    if place < car {
                        continue;
                    }
                }
                fg.push(g);
                fo.push(i);
            }
            for g in self.goals(&metric, a, true, i as u32) {
                bg.push(g);
                bo.push(i);
            }
        }
        let f = self.spread(&metric, req, &forward, &fg, false, budget, None);
        let b = self.spread(&metric, req, &backward, &bg, true, budget, None);
        stats.settled += f.settled + b.settled;
        let mut to = vec![None::<i64>; hits.len()];
        let mut back = vec![None::<i64>; hits.len()];
        for (k, c) in f.costs.iter().enumerate() {
            if let Some(c) = c {
                to[fo[k]] = Some(to[fo[k]].map_or(*c, |o: i64| o.min(*c)));
            }
        }
        for (k, c) in b.costs.iter().enumerate() {
            if let Some(c) = c {
                back[bo[k]] = Some(back[bo[k]].map_or(*c, |o: i64| o.min(*c)));
            }
        }
        for (i, h) in hits.iter_mut().enumerate() {
            let (Some(t), Some(b)) = (to[i], back[i]) else { continue };
            // Where the route comes closest, ahead and already driven: one
            // the route has passed isn't along the way.
            let (mut ahead, mut behind) = ((f64::MAX, progress), f64::MAX);
            for k in 0..route.line.len().saturating_sub(1) {
                let (a0, a1) = (route.along[k], route.along[k + 1]);
                let (ab, ap) = (plan::offset(route.line[k], route.line[k + 1]), plan::offset(route.line[k], h.point));
                let len2 = ab[0] * ab[0] + ab[1] * ab[1];
                let at = |t: f64| (ap[0] - ab[0] * t).hypot(ap[1] - ab[1] * t);
                let nearest = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
                // The car's share of this piece of the line.
                let split = if a1 > a0 { ((progress - a0) / (a1 - a0)).clamp(0.0, 1.0) } else if a0 < progress { 1.0 } else { 0.0 };
                if split > 0.0 {
                    behind = behind.min(at(nearest.min(split)));
                }
                if split < 1.0 {
                    let t = nearest.max(split);
                    if at(t) < ahead.0 {
                        ahead = (at(t), a0 + (a1 - a0) * t);
                    }
                }
            }
            if behind + 50.0 < ahead.0 {
                continue;
            }
            h.detour = Some(((t + b).max(0)) as f64 / 10.0);
            h.seconds = Some(t as f64 / 10.0);
            h.ahead = Some((ahead.1 - progress).max(0.0));
        }
    }
}

/// The starts for searching out from a car on a road: both ways it can be
/// driven, what's left of each to drive, and a U-turn's cost to face the
/// other way.
pub fn car_starts(g: &Routing, metric: &Metric, from: &Snap, heading: Option<f64>) -> Vec<Start> {
    let e = from.edge;
    let mut out = Vec::new();
    for (s, remaining) in [(2 * e, 1.0 - from.fraction), (2 * e + 1, from.fraction)] {
        if !g.drivable(s) {
            continue;
        }
        let mut c = (metric.segment(s) as f64 * remaining).round() as i64;
        if let Some(h) = heading {
            let b = if s % 2 == 0 { from.bearing } else { (from.bearing + 180.0) % 360.0 };
            let d = (b - h).rem_euclid(360.0);
            if d.min(360.0 - d) > 100.0 {
                c += (annaiki_route::file::UTURN_SECONDS * 10.0) as i64;
            }
        }
        out.push(Start { segment: s, cost: c, base: 0 });
    }
    out
}

/// Points along the route ahead, as far as it goes within `horizon`
/// seconds (at its average speed).
fn route_samples(route: &Route, progress: f64, horizon: f64) -> Vec<[i32; 2]> {
    let speed = if route.seconds > 0.0 { route.meters / route.seconds } else { 25.0 };
    let end = (progress + horizon * speed).min(route.meters);
    let n = 40;
    (0..=n).map(|k| route.at(progress + (end - progress) * k as f64 / n as f64).0).collect()
}

fn hit(what: What, name: String, detail: String, point: [i32; 2], access: Option<Access>, score: f64) -> Hit {
    Hit {
        what,
        name,
        detail,
        point,
        access,
        score,
        number: None,
        category: category::NONE,
        meters: 0.0,
        seconds: None,
        detour: None,
        ahead: None,
        energy: None,
        energy_added: None,
        rank: 0.0,
        address: String::new(),
        town: String::new(),
        hours: String::new(),
        ids: String::new(),
    }
}

/// The point a share `t` of the way along a line.
fn along(line: &[[i32; 2]], t: f64) -> [i32; 2] {
    let total: f64 = line.windows(2).map(|w| meters(w[0], w[1])).sum();
    let goal = total * t;
    let mut walked = 0.0;
    for w in line.windows(2) {
        let len = meters(w[0], w[1]);
        if walked + len >= goal && len > 0.0 {
            let u = (goal - walked) / len;
            return [w[0][0] + ((w[1][0] - w[0][0]) as f64 * u) as i32, w[0][1] + ((w[1][1] - w[0][1]) as f64 * u) as i32];
        }
        walked += len;
    }
    *line.last().unwrap_or(&[0, 0])
}

fn intersect(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out
}

fn union(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out: Vec<u32> = a.iter().chain(b).copied().collect();
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<String> {
        text::normalize(s)
    }

    #[test]
    fn matching() {
        assert_eq!(match_words(&w("main st"), false, &w("Main Street")), Some(1.0));
        assert!(match_words(&w("main"), false, &w("Main Street")).unwrap() > 0.9);
        assert!(match_words(&w("grand riv"), true, &w("Grand River Avenue")).is_some());
        assert!(match_words(&w("grnd river"), false, &w("Grand River Avenue")).is_none(), "four letters: no misspelling");
        assert!(match_words(&w("michgan ave"), false, &w("Michigan Avenue")).is_some());
        assert!(match_words(&w("oak"), false, &w("Main Street")).is_none());
        // The fuller name scores lower.
        assert!(match_words(&w("main st"), false, &w("Main St")) > match_words(&w("main st"), false, &w("Main Street Plaza")));
        // East isn't West; a road isn't a street, quite.
        let east = match_words(&w("e walker st"), false, &w("East Walker Street")).unwrap();
        let west = match_words(&w("e walker st"), false, &w("West Walker Street")).unwrap();
        let road = match_words(&w("e walker st"), false, &w("East Walker Road")).unwrap();
        assert!(east > road && road > west, "{east} {road} {west}");
        // A street type misspelt is still one.
        assert!(match_words(&w("main steret"), false, &w("Main Street")).is_some());
    }

    #[test]
    fn reading() {
        let r = readings("123 Main St, Lansing, MI 48906");
        let r = &r[0];
        assert_eq!(r.number.as_ref().unwrap().number, 123);
        assert_eq!(r.name, w("main st"));
        assert_eq!(r.locality, w("lansing"));
        assert_eq!(r.postcode.as_deref(), Some("48906"));
        assert_eq!(r.states.len(), 1);
        // Without commas, the locality is one reading among others.
        let r = readings("123 main st lansing");
        assert!(r.iter().any(|r| r.locality == w("lansing") && r.name == w("main st")));
        assert!(r.iter().any(|r| r.locality.is_empty() && r.name == w("main st lansing")));
        // A unit comes out.
        let r = readings("500 E Michigan Ave Apt 4B, Lansing");
        assert_eq!(r[0].unit.as_deref(), Some("4b"));
        assert_eq!(r[0].name, w("e michigan ave"));
        // A kind of place.
        let r = readings("gas");
        assert!(!r.last().unwrap().categories.is_empty());
        // "1st Ave" is also a street with no number.
        let r = readings("1st ave");
        assert!(r.iter().any(|r| r.number.is_none() && r.name == w("1st ave")));
        let r = readings("7 Mile Rd");
        assert!(r.iter().any(|r| r.number.is_none() && r.name == w("7 mile rd")));
        // Maine the state, or the end of the town's name.
        let r = readings("320 Loon Circle, Village of Maine");
        assert!(r.iter().any(|r| r.locality == w("village of maine") && r.states.is_empty()));
        // "NE" is a direction or Nebraska.
        let r = readings("12 Main St NE");
        assert!(r.iter().any(|r| r.name == w("main st ne") && r.states.is_empty()));
        assert!(r.iter().any(|r| r.name == w("main st") && !r.states.is_empty()));
    }
}
