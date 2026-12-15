//! Spoken guidance: what a voice says of a route's steps, and when.
//!
//! The words are the voice's language, and its dialect's where they differ
//! (a "glorieta" in Mexico, "towards" in Britain). The units, and idioms
//! that follow the place's signs (Britain's motorway junctions, "the M40"),
//! are those of the place a step is at, as its signs give them.
//!
//! When is the culture's habit. Most voices speak twice ahead of a step,
//! once far enough out to get in lane and once as it's made, with a third
//! early word on fast roads, and on freeways from two miles or kilometres
//! out (as advance guide signs are placed). Japan's, China's and Korea's
//! count down further, and say the toll booths. A step close behind
//! another is said with it ("…, then turn left"); a long way to the next
//! one is said once a step's made ("Continue for 12 miles").
//!
//! What's said is first put without words, as [`Say`], then worded by the
//! voice's language.

mod chinese;
mod dutch;
mod english;
mod french;
mod german;
mod italian;
mod japanese;
mod korean;
mod portuguese;
mod russian;
mod spanish;

use crate::file::{EDGE_LIMITED_ACCESS, Routing, VERTEX_SIGNALS, VERTEX_TOLL};
use crate::guidance::{Kind, Step};
use crate::plan::Route;
use annaiki_format::conventions::{Conventions, Distances};
use annaiki_format::signs::Route as Shield;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    English,
    Japanese,
    German,
    French,
    Spanish,
    Italian,
    Portuguese,
    Dutch,
    Russian,
    Chinese,
    Korean,
}

/// Who speaks: a language, and the country whose dialect of it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Voice {
    pub lang: Lang,
    /// ISO 3166-1, upper case ("US", "GB", "TW"), or "" where the locale
    /// gives none.
    pub country: String,
}

impl Voice {
    /// The voice of a POSIX locale ("ja_JP.UTF-8") or a language tag
    /// ("en-GB", "zh-Hant-TW"); none for a language not spoken.
    pub fn from_locale(locale: &str) -> Option<Voice> {
        let tag = locale.split(['.', '@']).next().unwrap_or("");
        let mut parts = tag.split(['_', '-']);
        let lang = match parts.next()?.to_ascii_lowercase().as_str() {
            "en" => Lang::English,
            "ja" => Lang::Japanese,
            "de" => Lang::German,
            "fr" => Lang::French,
            "es" => Lang::Spanish,
            "it" => Lang::Italian,
            "pt" => Lang::Portuguese,
            "nl" => Lang::Dutch,
            "ru" => Lang::Russian,
            "zh" => Lang::Chinese,
            "ko" => Lang::Korean,
            _ => return None,
        };
        let mut country = String::new();
        for p in parts {
            match p.len() {
                2 => country = p.to_ascii_uppercase(),
                // A script: Chinese's, where no country says.
                4 if lang == Lang::Chinese && country.is_empty() => {
                    country = if p.eq_ignore_ascii_case("hant") { "TW".into() } else { "CN".into() }
                }
                _ => {}
            }
        }
        Some(Voice { lang, country })
    }

    /// The voice as a language tag, for a speech engine: "en-GB", "ja".
    pub fn tag(&self) -> String {
        let lang = match self.lang {
            Lang::English => "en",
            Lang::Japanese => "ja",
            Lang::German => "de",
            Lang::French => "fr",
            Lang::Spanish => "es",
            Lang::Italian => "it",
            Lang::Portuguese => "pt",
            Lang::Dutch => "nl",
            Lang::Russian => "ru",
            Lang::Chinese => "zh",
            Lang::Korean => "ko",
        };
        if self.country.is_empty() { lang.to_owned() } else { format!("{lang}-{}", self.country) }
    }

    /// Whether the voice counts down further and says toll booths, as
    /// navigation in Japan, China and Korea does.
    fn east_asian(&self) -> bool {
        matches!(self.lang, Lang::Japanese | Lang::Chinese | Lang::Korean)
    }

    /// Whether the voice can read a name as written: in its own script or
    /// the Latin alphabet.
    pub fn reads(&self, text: &str) -> bool {
        text.chars().filter(|c| c.is_alphabetic()).all(|c| {
            let u = c as u32;
            let latin = u < 0x250 || (0x1e00..0x1f00).contains(&u);
            let han = (0x4e00..0xa000).contains(&u) || (0x3400..0x4dc0).contains(&u) || (0xf900..0xfb00).contains(&u);
            let kana = (0x3040..0x3100).contains(&u) || (0x31f0..0x3200).contains(&u) || (0xff66..0xffa0).contains(&u);
            let hangul = (0xac00..0xd7b0).contains(&u) || (0x1100..0x1200).contains(&u) || (0x3130..0x3190).contains(&u);
            let cyrillic = (0x400..0x530).contains(&u);
            latin
                || match self.lang {
                    Lang::Japanese => han || kana || (0xff00..0xff66).contains(&u),
                    Lang::Chinese => han,
                    Lang::Korean => hangul,
                    Lang::Russian => cyrillic,
                    _ => false,
                }
        })
    }
}

/// Which voice speaks: one chosen (a configured locale's), or each
/// place's own, so a step is said in the language its signs are in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Voices {
    Fixed(Voice),
    Local,
}

impl Voices {
    /// The voice of what's said about `place` (an ISO 3166 code).
    pub fn at(&self, place: &str) -> Voice {
        match self {
            Voices::Fixed(v) => v.clone(),
            Voices::Local => local(place),
        }
    }
}

/// The voice of a place's signs (ISO 3166, "CA-QC"): its language where
/// it's one spoken here, by the country's dialect; else English. Quebec's
/// is French, Puerto Rico's Spanish, Flanders' Dutch, Ticino's Italian.
pub fn local(place: &str) -> Voice {
    let country = annaiki_format::conventions::country(place);
    let v = |lang, country: &str| Voice { lang, country: country.to_owned() };
    match place {
        "CA-QC" => return v(Lang::French, "CA"),
        "US-PR" | "PR" => return v(Lang::Spanish, "PR"),
        "CH-TI" => return v(Lang::Italian, "CH"),
        "CH-GE" | "CH-VD" | "CH-NE" | "CH-JU" => return v(Lang::French, "CH"),
        p if p.starts_with("BE-V") => return v(Lang::Dutch, "BE"),
        p if p.starts_with("BE-W") || p == "BE-BRU" => return v(Lang::French, "BE"),
        _ => {}
    }
    match country {
        "JP" => v(Lang::Japanese, "JP"),
        "CN" | "TW" | "HK" | "MO" => v(Lang::Chinese, country),
        "KR" | "KP" => v(Lang::Korean, country),
        "DE" | "AT" | "CH" | "LI" => v(Lang::German, country),
        "FR" | "MC" | "LU" => v(Lang::French, country),
        "IT" | "SM" | "VA" => v(Lang::Italian, country),
        "ES" | "MX" | "AR" | "CL" | "CO" | "PE" | "VE" | "EC" | "BO" | "PY" | "UY" | "CR" | "PA" | "GT" | "HN" | "SV" | "NI" | "CU" | "DO" => v(Lang::Spanish, country),
        "PT" | "BR" | "AO" | "MZ" => v(Lang::Portuguese, country),
        "NL" | "SR" => v(Lang::Dutch, country),
        "RU" | "BY" | "KZ" | "KG" => v(Lang::Russian, country),
        "" => v(Lang::English, "US"),
        c => v(Lang::English, c),
    }
}

/// Something said, and the voice it's said in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Spoken {
    pub voice: Voice,
    pub text: String,
}

/// A distance as it's said, rounded as the place's units are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Amount {
    Feet(u32),
    Yards(u32),
    /// Quarters of a mile.
    Miles(u32),
    Meters(u32),
    /// Half kilometres.
    Km(u32),
}

const MILE: f64 = 1609.344;

impl Amount {
    /// Metres as said in `units`: feet by the hundred to a thousand,
    /// then quarter miles, half miles from one and whole from three;
    /// Britain's yards by the fifty under a quarter mile; metres by the
    /// fifty and then the hundred, half kilometres to three and whole ones
    /// on, and in Japan never a half.
    pub fn of(m: f64, units: Distances) -> Amount {
        let miles = |m: f64| {
            let mi = m / MILE;
            let q = if mi < 1.0 {
                (mi * 4.0).round().max(1.0)
            } else if mi < 3.0 {
                (mi * 2.0).round() * 2.0
            } else {
                mi.round() * 4.0
            };
            Amount::Miles(q as u32)
        };
        match units {
            Distances::Imperial => {
                let ft = m / 0.3048;
                if ft < 1050.0 { Amount::Feet(((ft / 100.0).round() * 100.0).max(100.0) as u32) } else { miles(m) }
            }
            Distances::Yards => {
                let yd = m / 0.9144;
                if m < MILE / 4.0 - 20.0 { Amount::Yards(((yd / 50.0).round() * 50.0).max(50.0) as u32) } else { miles(m) }
            }
            Distances::MetricWhole => {
                if m < 950.0 {
                    let step = if m < 200.0 { 50.0 } else { 100.0 };
                    Amount::Meters(((m / step).round() * step).max(50.0) as u32)
                } else {
                    Amount::Km(((m / 1000.0).round() * 2.0) as u32)
                }
            }
            _ => {
                if m < 950.0 {
                    let step = if m < 300.0 { 50.0 } else { 100.0 };
                    Amount::Meters(((m / step).round() * step).max(50.0) as u32)
                } else if m < 2750.0 {
                    Amount::Km((m / 500.0).round() as u32)
                } else {
                    Amount::Km(((m / 1000.0).round() * 2.0) as u32)
                }
            }
        }
    }

    /// As a figure and a unit's index (0 feet, 1 yards, 2 miles, 3
    /// metres, 4 kilometres), for languages that say any number alike:
    /// "0.5", "1.5", "300".
    pub(crate) fn figure(self) -> (String, usize) {
        let decimal = |n: u32, per: u32| {
            let v = n as f64 / per as f64;
            if v.fract() == 0.0 { format!("{v:.0}") } else { format!("{}", v) }
        };
        match self {
            Amount::Feet(n) => (n.to_string(), 0),
            Amount::Yards(n) => (n.to_string(), 1),
            Amount::Miles(q) => (decimal(q, 4), 2),
            Amount::Meters(n) => (n.to_string(), 3),
            Amount::Km(h) => (decimal(h, 2), 4),
        }
    }
}

/// The distances, metres, that sound right as where a step's first said,
/// in a place's units: each said as it is.
fn ladder(units: Distances) -> &'static [f64] {
    match units {
        Distances::Imperial => &[152.4, 304.8, MILE / 4.0, MILE / 2.0, MILE, 1.5 * MILE, 2.0 * MILE],
        Distances::Yards => &[91.44, 182.88, 274.32, MILE / 4.0, MILE / 2.0, MILE, 1.5 * MILE, 2.0 * MILE],
        Distances::MetricWhole => &[100.0, 200.0, 300.0, 500.0, 700.0, 1000.0, 2000.0],
        _ => &[100.0, 200.0, 300.0, 400.0, 500.0, 800.0, 1000.0, 1500.0, 2000.0],
    }
}

/// The ladder's distance nearest `m`, by ratio.
fn round_to_ladder(m: f64, units: Distances) -> f64 {
    let l = ladder(units);
    *l.iter().min_by(|a, b| (m / **a).ln().abs().total_cmp(&(m / **b).ln().abs())).unwrap_or(&m)
}

/// The lanes to be in, where they're those to one side: how many, of more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lanes {
    Left(u8),
    Right(u8),
}

impl Lanes {
    /// Those a step's lanes lead, if they're some of them, all to a side.
    pub fn of(step: &Step) -> Option<Lanes> {
        let n = step.lanes.len();
        let valid: Vec<usize> = (0..n).filter(|&i| step.lanes[i].valid()).collect();
        let (&first, &last) = (valid.first()?, valid.last()?);
        if n < 2 || valid.len() == n || last - first + 1 != valid.len() {
            return None;
        }
        let count = valid.len() as u8;
        if first == 0 {
            Some(Lanes::Left(count))
        } else if last == n - 1 {
            Some(Lanes::Right(count))
        } else {
            None
        }
    }
}

/// A road as it's said: by its name, or its route.
#[derive(Clone, Debug, PartialEq)]
pub enum Road {
    Named(String),
    /// A route, and the way it's signed for (b'N'…, 0 where not).
    Route(Shield, u8),
}

/// What a step has the driver do, with what the voice may name of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Act {
    pub kind: Kind,
    /// The road taken.
    pub road: Option<Road>,
    /// The routes taken, with the ways they're signed: off a freeway, those
    /// the exit's for.
    pub routes: Vec<(Shield, u8)>,
    /// The places it's signed to, as the voice can read them.
    pub toward: Vec<String>,
    pub exit: String,
    /// It keeps to the road it's on, where that splits.
    pub stays: bool,
    /// At the nth traffic signals from here; 0 where not at signals, or
    /// too many come first to count.
    pub light: u8,
    pub lanes: Option<Lanes>,
    pub freeway: bool,
    /// The heading it leaves on, degrees.
    pub heading: f64,
    /// Where it is, as an ISO 3166 code ("GB-ENG", "JP-13").
    pub place: String,
    pub units: Distances,
    pub drives_left: bool,
}

/// Something to say, without its words.
#[derive(Clone, Debug, PartialEq)]
pub enum Say {
    /// Setting off: the trip's length and time, and the way it starts.
    Start { meters: f64, seconds: f64, depart: Act, then: Option<Act> },
    /// A step, at a distance or (none) as it's made, and one close after.
    Ahead { at: Option<Amount>, act: Act, then: Option<Act> },
    /// A long way on, along a road, to the next step.
    Follow { road: Option<Road>, far: Amount, place: String },
    /// A toll booth at a distance.
    Toll { at: Amount },
    /// Off the route, a new one planned.
    Rerouted,
}

/// What a voice says.
pub fn say(voice: &Voice, s: &Say) -> String {
    match voice.lang {
        Lang::English => english::say(voice, s),
        Lang::Japanese => japanese::say(voice, s),
        Lang::German => german::say(voice, s),
        Lang::French => french::say(voice, s),
        Lang::Spanish => spanish::say(voice, s),
        Lang::Italian => italian::say(voice, s),
        Lang::Portuguese => portuguese::say(voice, s),
        Lang::Dutch => dutch::say(voice, s),
        Lang::Russian => russian::say(voice, s),
        Lang::Chinese => chinese::say(voice, s),
        Lang::Korean => korean::say(voice, s),
    }
}

/// A route's number as it's said: with its network's letter where its
/// signs give only the number ("A 100" for Germany's autobahn, its blue
/// sign lettered "100").
pub fn designation(r: &Shield) -> String {
    if r.kind == annaiki_format::signs::SHIELD_COUNTRY && r.number.chars().all(|c| c.is_ascii_digit()) {
        let class = r.county.split('\t').next().unwrap_or("");
        if let Some(("DE" | "AT" | "CH", letter @ ("A" | "B"))) = class.split_once(':') {
            return format!("{letter} {}", r.number);
        }
    }
    r.number.clone()
}

/// The first letter upper case, as a sentence starts.
pub(crate) fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
}

/// The eight compass points' index for a heading: 0 north, 1 northeast…
pub(crate) fn compass(heading: f64) -> usize {
    ((heading + 22.5).rem_euclid(360.0) / 45.0) as usize % 8
}

/// What places know of a route's steps beyond the steps: the conventions
/// and code of where they are, the ways their routes are signed, and names
/// in the Latin alphabet.
pub trait Places {
    fn conventions(&self, vertex: u32) -> Conventions;
    /// The place's ISO 3166 code, or "".
    fn place(&self, vertex: u32) -> String;
    /// The way each of a step's routes is signed for (b'N'…, 0).
    fn directions(&self, step: &Step) -> Vec<u8> {
        step.routes.iter().map(|r| r.direction).collect()
    }
    /// A name in the Latin alphabet, where one's known.
    fn latin(&self, _text: &str) -> Option<&str> {
        None
    }
}

impl Places for Routing<'_> {
    fn conventions(&self, vertex: u32) -> Conventions {
        Routing::conventions(self, vertex)
    }

    fn place(&self, vertex: u32) -> String {
        self.region(vertex).to_owned()
    }
}

/// A step as the voice may name it.
pub fn act(voice: &Voice, steps: &[Step], k: usize, places: &dyn Places) -> Act {
    let s = &steps[k];
    let readable = |text: &str| -> Option<String> {
        let text = text.trim();
        if text.is_empty() {
            None
        } else if voice.reads(text) {
            Some(text.to_owned())
        } else {
            places.latin(text).filter(|l| voice.reads(l)).map(str::to_owned)
        }
    };
    let directions = places.directions(s);
    let routes: Vec<(Shield, u8)> = s.routes.iter().zip(directions.iter().copied().chain(std::iter::repeat(0))).map(|(r, d)| (r.clone(), d)).collect();
    let japanese = |r: &Shield| {
        use annaiki_format::signs::*;
        matches!(r.kind, SHIELD_JP_NATIONAL | SHIELD_JP_PREFECTURAL | SHIELD_JP_EXPRESSWAY | SHIELD_JP_CREST)
    };
    let named = readable(&s.street).or_else(|| readable(&s.name)).map(Road::Named);
    let route = routes.first().map(|(r, d)| Road::Route(r.clone(), *d));
    // A freeway's said by its route, but in Japan, whose are known by name.
    let road = if s.freeway && routes.first().is_some_and(|(r, _)| !japanese(r)) { route.or(named) } else { named.or(route) };
    // The places as a whole in the Latin alphabet, where they're known so.
    let places_text = if voice.reads(&s.destination) { None } else { places.latin(&s.destination).filter(|l| voice.reads(l)) };
    // Not those that only restate the routes taken, as bilingual signs do
    // ("417 East / 417 Est").
    let restates = |part: &str| {
        let english = [(" Est", " East"), (" Ouest", " West"), (" Nord", " North"), (" Sud", " South")]
            .iter()
            .find_map(|(fr, en)| part.strip_suffix(fr).map(|p| format!("{p}{en}")))
            .unwrap_or_else(|| part.to_owned());
        crate::guidance::restates_routes(&english, &s.routes)
    };
    let toward: Vec<String> = places_text.unwrap_or(&s.destination).split(" / ").filter(|p| !restates(p)).filter_map(readable).take(2).collect();
    let stays = stays(steps, k);
    let c = places.conventions(s.vertex);
    Act {
        kind: s.kind,
        road,
        routes,
        toward,
        exit: s.exit.clone(),
        stays,
        light: 0,
        lanes: Lanes::of(s),
        freeway: s.freeway,
        heading: s.bearing,
        place: places.place(s.vertex),
        units: c.distances,
        drives_left: c.drives_left,
    }
}

/// Whether a step keeps to the road it's on, where that splits: a route
/// or name it shares with the road before.
fn stays(steps: &[Step], k: usize) -> bool {
    let s = &steps[k];
    k > 0 && matches!(s.kind, Kind::Keep(_) | Kind::Continue) && {
        let before = &steps[k - 1];
        s.routes.iter().any(|r| before.routes.iter().any(|b| b.kind == r.kind && b.number == r.number)) || (!s.name.is_empty() && s.name == before.name)
    }
}

/// How long before a step it's said as it's made, at a speed (m/s):
/// four seconds and a little, never under 25 m.
fn now_distance(speed: f64) -> f64 {
    (speed * 4.0 + 10.0).max(25.0)
}

/// A step following another closer than this (at its speed, km/h) is said
/// with it.
fn chain_gap(kmh: f64) -> f64 {
    (kmh / 3.6 * 8.0).clamp(60.0, 250.0)
}

/// With further to go to the next step than this, metres, beyond where
/// it's first said, the way there is said once the step before is made.
const FOLLOW: f64 = 2000.0;

/// Signals this close together (m) are one junction's.
const ONE_JUNCTION: f64 = 40.0;

/// Where, metres before a step, a voice says it ahead of time, farthest
/// first; it's said as it's made besides.
fn stages(voice: &Voice, units: Distances, freeway: bool, kmh: f64, advance: f64) -> Vec<f64> {
    let metric = units.metric();
    let v = kmh / 3.6;
    let list: Vec<f64> = if voice.east_asian() {
        match (freeway, metric) {
            (true, true) => vec![2000.0, 1000.0, 500.0],
            (true, false) => vec![2.0 * MILE, MILE, MILE / 2.0],
            (false, true) if kmh >= 60.0 => vec![700.0, 300.0],
            (false, true) => vec![300.0],
            (false, false) if kmh >= 60.0 => vec![MILE / 2.0, 304.8],
            (false, false) => vec![304.8],
        }
    } else if freeway {
        match units {
            Distances::Imperial => vec![2.0 * MILE, MILE / 2.0],
            Distances::Yards => vec![MILE, MILE / 2.0],
            _ => vec![2000.0, 500.0],
        }
    } else {
        let near = round_to_ladder((v * 20.0).max(advance).clamp(100.0, MILE), units);
        if kmh >= 70.0 { vec![round_to_ladder((v * 45.0).min(2.0 * MILE), units), near] } else { vec![near] }
    };
    // Each well before the next, and before it's said as it's made.
    let mut out: Vec<f64> = Vec::new();
    for d in list {
        if d > now_distance(v) * 1.5 && out.last().is_none_or(|&l| l > d * 1.4) {
            out.push(d);
        }
    }
    out
}

#[derive(Clone)]
struct Cued {
    /// The voice it's said in.
    voice: Voice,
    at: f64,
    until: f64,
    vertex: u32,
    kmh: f64,
    stages: Vec<f64>,
    /// How many of its stages have been said or passed.
    said: usize,
    now: bool,
    /// Said with the step before.
    chained: bool,
    /// It keeps to its road: said once, ahead of time where there's time.
    stays: bool,
    /// Said ahead of time.
    ahead: bool,
    /// Where along its own signals are, if it's at some.
    light: Option<f64>,
}

/// Says a route's steps as it's driven: polled with how far along the
/// vehicle is and how fast, it gives what's to be said then.
#[derive(Clone)]
pub struct Announcer {
    pub voices: Voices,
    cued: Vec<Cued>,
    /// Signals along the route, a junction's as one, metres along.
    lights: Vec<f64>,
    /// Toll booths along it, and whether each has been said.
    tolls: Vec<(f64, bool)>,
    start: Option<bool>,
    meters: f64,
    seconds: f64,
    /// The step after which the way on has been said.
    followed: usize,
}

impl Announcer {
    /// For a route's steps; `rerouted` where it replaces one left.
    pub fn new(voices: Voices, g: &Routing, r: &Route, steps: &[Step], places: &dyn Places, rerouted: bool) -> Self {
        let speed = |i: usize| {
            let Some(&s) = r.segments.get(i) else { return 50.0 };
            let (e, back) = g.segment_edge(s);
            g.edges[e as usize].speed[back as usize].max(1) as f64
        };
        let mut lights: Vec<f64> = Vec::new();
        let mut tolls = Vec::new();
        for (i, &s) in r.segments.iter().enumerate() {
            let (e, back) = g.segment_edge(s);
            let edge = &g.edges[e as usize];
            let end = r.segment_end[i];
            let to = g.ends(s).1;
            let flags = g.vertices[to as usize].flags;
            // Signals along a short way are its end's; along a long one,
            // halfway.
            if edge.signals[back as usize] > 0 {
                lights.push(if edge.length < 60.0 { end } else { end - edge.length as f64 / 2.0 });
            }
            if flags & VERTEX_SIGNALS != 0 {
                lights.push(end);
            }
            if flags & VERTEX_TOLL != 0 && edge.flags & EDGE_LIMITED_ACCESS != 0 {
                tolls.push((end, false));
            }
        }
        lights.sort_by(f64::total_cmp);
        lights.dedup_by(|b, a| *b - *a < ONE_JUNCTION);
        let cued = steps
            .iter()
            .enumerate()
            .map(|(k, s)| {
                let kmh = speed(s.index);
                let c = places.conventions(s.vertex);
                let light = lights.iter().copied().find(|&l| l <= s.at + 5.0 && l > s.at - ONE_JUNCTION);
                let voice = voices.at(&places.place(s.vertex));
                Cued {
                    stages: if s.kind == Kind::Depart { Vec::new() } else { stages(&voice, c.distances, s.freeway, kmh, s.advance) },
                    voice,
                    at: s.at,
                    until: s.until,
                    vertex: s.vertex,
                    kmh,
                    said: 0,
                    now: s.kind == Kind::Depart,
                    chained: false,
                    stays: stays(steps, k),
                    ahead: false,
                    light,
                }
            })
            .collect();
        Announcer { voices, cued, lights, tolls, start: Some(rerouted), meters: r.meters, seconds: r.seconds, followed: 0 }
    }

    /// The step after `k`, if it's close enough behind to be said with it:
    /// by its speed, or within `within` metres.
    fn chain(&mut self, voice: &Voice, steps: &[Step], k: usize, places: &dyn Places, progress: f64, within: f64) -> Option<Act> {
        let next = self.cued.get(k + 1)?;
        if next.at - self.cued[k].until >= chain_gap(next.kmh).max(within) {
            return None;
        }
        self.cued[k + 1].chained = true;
        Some(self.act_at(voice, steps, k + 1, places, progress))
    }

    /// A step's act, with its signals counted from `progress`.
    fn act_at(&self, voice: &Voice, steps: &[Step], k: usize, places: &dyn Places, progress: f64) -> Act {
        let mut a = act(voice, steps, k, places);
        if let Some(l) = self.cued[k].light
            && matches!(a.kind, Kind::Turn(_) | Kind::UTurn)
            && !a.freeway
        {
            let n = self.lights.iter().filter(|&&x| x > progress && x <= l).count();
            a.light = if n <= 3 { n as u8 } else { 0 };
        }
        a
    }

    /// What's to be said with the vehicle `progress` metres along at
    /// `speed` m/s, if anything: one thing at a time, in the voice of the
    /// place it's about.
    pub fn poll(&mut self, steps: &[Step], places: &dyn Places, progress: f64, speed: f64) -> Option<Spoken> {
        let spoken = |voice: &Voice, s: Say| Some(Spoken { voice: voice.clone(), text: say(voice, &s) });
        if let Some(rerouted) = self.start.take() {
            let voice = self.cued.first().map_or_else(|| self.voices.at(""), |c| c.voice.clone());
            if rerouted {
                return spoken(&voice, Say::Rerouted);
            }
            let depart = act(&voice, steps, 0, places);
            // A first step that would be said at once is said with the start,
            // but by voices whose start is an announcement of its own.
            let first = self.cued.get(1).and_then(|c| c.stages.first()).copied().unwrap_or(0.0);
            let then = if voice.east_asian() { None } else { self.chain(&voice, steps, 0, places, progress, first) };
            return spoken(&voice, Say::Start { meters: self.meters, seconds: self.seconds, depart, then });
        }
        let k = (1..self.cued.len()).find(|&k| self.cued[k].until > progress + 1.0)?;
        let voice = self.cued[k].voice.clone();
        let d = self.cued[k].at - progress;
        let now = now_distance(speed);
        // The way on, a long one, once the step before is made.
        let first = (k >= 2 || voice.east_asian()) && self.followed < k && progress > self.cued[k - 1].until + 10.0;
        if first {
            self.followed = k;
            let c = &self.cued[k];
            let ahead = c.stages.get(c.said).copied().unwrap_or(now);
            if !c.chained && d - ahead > FOLLOW {
                let voice = self.cued[k - 1].voice.clone();
                let before = act(&voice, steps, k - 1, places);
                let far = Amount::of(d, before.units);
                return spoken(&voice, Say::Follow { road: before.road, far, place: before.place });
            }
        }
        if !self.cued[k].chained
            && let Some(i) = (self.cued[k].said..self.cued[k].stages.len()).rev().find(|&i| self.cued[k].stages[i] >= d)
        {
            // Said late, as where it's first said comes before the step
            // before is made: the next too close after to be said again.
            let c = &mut self.cued[k];
            c.said = (i + 1..c.stages.len()).find(|&j| c.stages[j] * 1.4 < d).unwrap_or(c.stages.len());
            // The lanes, and a road kept to, said only last.
            let last = c.said == c.stages.len();
            if d > now * 1.5 + 20.0 && (last || !c.stays) {
                c.ahead = true;
                let mut a = self.act_at(&voice, steps, k, places, progress);
                if !last {
                    a.lanes = None;
                }
                let then = self.chain(&voice, steps, k, places, progress, 0.0);
                let at = Some(Amount::of(d, a.units));
                return spoken(&voice, Say::Ahead { at, act: a, then });
            }
        }
        let arriving = matches!(steps[k].kind, Kind::Arrive(_));
        if !self.cued[k].now && d <= if arriving { now.max(40.0) } else { now } {
            self.cued[k].now = true;
            self.cued[k].said = self.cued[k].stages.len();
            // Just said with the step before, and right after it; or a
            // road kept to, said already.
            if (self.cued[k].chained && self.cued[k].at - self.cued[k - 1].until < 40.0) || (self.cued[k].stays && self.cued[k].ahead) {
                return None;
            }
            let a = self.act_at(&voice, steps, k, places, progress);
            let then = self.chain(&voice, steps, k, places, progress, 0.0);
            return spoken(&voice, Say::Ahead { at: None, act: a, then });
        }
        if voice.east_asian() {
            let units = places.conventions(self.cued[k].vertex).distances;
            for t in self.tolls.iter_mut().filter(|t| !t.1) {
                let to = t.0 - progress;
                if to < 0.0 {
                    t.1 = true;
                } else if to <= 1000.0 {
                    t.1 = true;
                    if to > 150.0 {
                        return spoken(&voice, Say::Toll { at: Amount::of(to, units) });
                    }
                }
            }
        }
        None
    }

    /// What's next to be said, up to `count` things in the next 8 km,
    /// driving on from `progress` at the roads' expected speeds: for the
    /// speech to be made ready before it's wanted.
    pub fn forecast(&self, steps: &[Step], places: &dyn Places, progress: f64, count: usize) -> Vec<Spoken> {
        let mut a = self.clone();
        let mut out = Vec::new();
        let end = self.cued.last().map_or(progress, |c| c.at);
        let mut along = progress;
        while out.len() < count && along <= end && along < progress + 8000.0 {
            let kmh = (1..a.cued.len()).find(|&k| a.cued[k].until > along + 1.0).map_or(50.0, |k| a.cued[k].kmh);
            while let Some(s) = a.poll(steps, places, along, kmh / 3.6) {
                out.push(s);
            }
            along += 5.0;
        }
        out.truncate(count);
        out
    }

    /// Everything said driving a route at its roads' expected speeds, with
    /// where along it's said: for review.
    pub fn script(voices: Voices, g: &Routing, r: &Route, steps: &[Step], places: &dyn Places) -> Vec<(f64, Spoken)> {
        let mut a = Announcer::new(voices, g, r, steps, places, false);
        let mut out = Vec::new();
        let mut along = 0.0;
        while along <= r.meters {
            let i = r.segment_at(along);
            let (e, back) = g.segment_edge(r.segments[i]);
            let speed = g.edges[e as usize].speed[back as usize].max(5) as f64 / 3.6;
            while let Some(s) = a.poll(steps, places, along, speed) {
                out.push((along, s));
            }
            along += 2.0;
        }
        out
    }
}

#[cfg(test)]
mod tests;
