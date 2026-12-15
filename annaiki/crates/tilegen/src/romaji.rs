//! Japanese names in the Latin alphabet, as Japan's signs letter them under
//! the Japanese: a road's or junction's own romanization where it's tagged,
//! else that of the place or road it names, as those are tagged.
//!
//! Signs name a place plainly, without its kind: 横浜 is "Yokohama", not
//! "Yokohama City"; so names are matched with their kinds taken off both
//! sides (市 and "City", 駅 and "Station"). They name an expressway short:
//! 北陸道 for 北陸自動車道, 名神 for 名神高速道路.

use crate::rosm::{Rosm, TagView};
use crate::text::is_upright;
use rayon::prelude::*;
use std::collections::HashMap;

/// Kinds a Japanese place name ends in, and what its romanization ends in
/// for each.
const KINDS: &[(&str, &[&str])] = &[
    ("市", &[" City", "-shi", " Shi"]),
    ("区", &[" Ward", "-ku", " Ku", " City"]),
    ("町", &[" Town", "-machi", "-chō", "-cho", " Machi", " Cho"]),
    ("村", &[" Village", "-mura", "-son"]),
    ("郡", &[" District", "-gun"]),
    ("都", &[" Metropolis", " Prefecture", "-to"]),
    ("道", &[" Prefecture", "-dō", "-do"]),
    ("府", &[" Prefecture", "-fu"]),
    ("県", &[" Prefecture", "-ken"]),
    ("駅", &[" Station", " Sta.", " Sta", "-eki"]),
];

/// Whether text is Japanese (has CJK in it).
pub fn is_japanese(s: &str) -> bool {
    s.chars().any(is_upright)
}

/// A name's own romanization: English as signs use it, else Hepburn.
pub fn own(tags: &TagView, key: &str) -> Option<String> {
    let suffixes: &[&str] = if key == "name" { &["en", "ja-Latn", "ja_rm"] } else { &["en", "ja-Latn"] };
    suffixes.iter().find_map(|s| tags.get(&format!("{key}:{s}"))).filter(|v| !v.is_empty() && !is_japanese(v)).map(str::to_owned)
}

pub struct Romaji {
    names: HashMap<String, String>,
    /// Roads' names, with the English most of them are tagged with.
    roads: HashMap<String, String>,
}

/// How much a place's romanization is trusted over another's of the same
/// name: a city's over a hamlet's.
fn rank(t: &TagView) -> u8 {
    match t.get("place") {
        Some("city") => 6,
        Some("town") => 5,
        Some("suburb" | "quarter") => 3,
        Some("village") => 2,
        Some(_) => 1,
        None if t.get("admin_level").is_some() => 4,
        None if t.get("railway").is_some() => 3,
        None => 2,
    }
}

impl Romaji {
    pub fn build(rosm: &Rosm) -> Self {
        let named = |t: &TagView| -> Option<(String, String, u8)> {
            let name = t.get("name").filter(|n| is_japanese(n))?;
            let latin = own(t, "name")?;
            Some((name.to_owned(), latin, rank(t)))
        };
        let mut found: Vec<(String, String, u8)> = rosm
            .nodes
            .par_iter()
            .filter_map(|n| {
                let t = rosm.tag_slice(n.tags);
                let wanted = t.get("place").is_some()
                    || t.is("railway", "station")
                    || matches!(t.get("highway"), Some("motorway_junction" | "services" | "rest_area"));
                if wanted { named(&t) } else { None }
            })
            .collect();
        found.extend(rosm.ways.par_iter().filter_map(|w| {
            let t = rosm.tag_slice(w.tags);
            if matches!(t.get("highway"), Some("services" | "rest_area")) { named(&t) } else { None }
        }).collect::<Vec<_>>());
        found.extend(rosm.relations.iter().filter_map(|r| {
            let t = rosm.tag_slice(r.tags);
            if t.is("boundary", "administrative") { named(&t) } else { None }
        }));
        // Most trusted last, so it's the one kept; a place over a road of
        // the same name. A road's name stays whole: 北陸道 isn't 北陸.
        let roads: HashMap<String, String> = roads(rosm).into_iter().collect();
        let mut names = roads.clone();
        found.sort_by_key(|f| f.2);
        for (name, latin, _) in found {
            for (n, l) in plain(&name, &latin) {
                names.insert(n, l);
            }
        }
        Romaji { names, roads }
    }

    /// A road's name in English, as most of the roads so named have it.
    pub fn road(&self, name: &str) -> Option<&str> {
        self.roads.get(name).map(String::as_str)
    }

    /// A destination or name in the Latin alphabet: itself whole, or each
    /// of its parts (a list of places, "横浜・町田"), if every one is known.
    pub fn latin(&self, text: &str) -> Option<String> {
        if !is_japanese(text) {
            return None;
        }
        if let Some(l) = self.one(text) {
            return Some(l);
        }
        let parts: Vec<&str> = text.split(['・', '/', ';', '／', '　', ' ']).map(str::trim).filter(|p| !p.is_empty()).collect();
        if parts.len() < 2 {
            return None;
        }
        let latin: Option<Vec<String>> = parts.iter().map(|p| self.one(p)).collect();
        latin.map(|l| l.join(" / "))
    }

    /// One name: known whole; or toward one (関越道方面, "Kan-Etsu
    /// Expressway"); or a facility named for one (浜名湖SA, "Hamanako SA").
    fn one(&self, name: &str) -> Option<String> {
        if let Some(l) = self.names.get(name) {
            return Some(l.clone());
        }
        // What a sign adds to the name: which way (方面), the ramp (出口,
        // インター出口), a note in brackets (関越道(E17), 安佐SA (下り)).
        let bare = name.split(['(', '（']).next().unwrap_or(name).trim();
        let bare = ["インター出口", "インター入口", "インター", "方面", "出入口", "出口", "入口"].iter().find_map(|s| bare.strip_suffix(s)).unwrap_or(bare);
        if bare != name && !bare.is_empty() {
            return self.one(bare);
        }
        let (base, kind) = FACILITIES.iter().find_map(|(jp, en)| Some((name.strip_suffix(jp)?, *en)))?;
        let base = base.trim_end_matches([' ', '　']);
        if base.is_empty() || !is_japanese(base) {
            return None;
        }
        self.names.get(base).map(|l| format!("{l} {kind}"))
    }
}

/// How a facility's English ends, for its place's name before it.
const FACILITY_LATIN: &[&str] = &[
    " Smart Interchange", " Smart IC", " Smart I.C.", " SIC", " Interchange", " I.C.", " IC", " Junction", " JCT", " Service Area", " SA", " Parking Area", " PA",
];

/// What a facility on an expressway is, after the name it's given, and as
/// signs abbreviate it in English; longest first, so スマートIC is not IC.
const FACILITIES: &[(&str, &str)] = &[
    ("スマートインターチェンジ", "Smart IC"),
    ("インターチェンジ", "IC"),
    ("ジャンクション", "JCT"),
    ("サービスエリア", "SA"),
    ("パーキングエリア", "PA"),
    ("スマートIC", "Smart IC"),
    ("スマートＩＣ", "Smart IC"),
    ("SIC", "Smart IC"),
    ("I.C.", "IC"),
    ("JCT", "JCT"),
    ("ＪＣＴ", "JCT"),
    ("IC", "IC"),
    ("ＩＣ", "IC"),
    ("SA", "SA"),
    ("ＳＡ", "SA"),
    ("PA", "PA"),
    ("ＰＡ", "PA"),
];

/// Roads' names in Japanese, in each form signs give them, with the English
/// most of the roads (and route relations, counting for more) so named
/// agree on: a bridge tagged with the road's name and its own English
/// doesn't outvote the road.
fn roads(rosm: &Rosm) -> Vec<(String, String)> {
    let named = |t: &TagView| -> Vec<(String, String)> {
        let Some(latin) = own(t, "name").map(|l| unsided(&l)) else { return Vec::new() };
        let mut out: Vec<String> = Vec::new();
        for n in ["name", "name:ja", "short_name", "official_name"].iter().filter_map(|k| t.get(k)).filter(|n| is_japanese(n)) {
            out.extend(short_forms(n));
        }
        out.sort();
        out.dedup();
        out.into_iter().map(|n| (n, latin.clone())).collect()
    };
    let mut votes: HashMap<(String, String), u32> = HashMap::new();
    let ways: Vec<(String, String)> = rosm
        .ways
        .par_iter()
        .flat_map_iter(|w| {
            let t = rosm.tag_slice(w.tags);
            let road = matches!(t.get("highway"), Some("motorway" | "trunk" | "primary" | "motorway_link" | "trunk_link"));
            if road { named(&t) } else { Vec::new() }
        })
        .collect();
    for k in ways {
        *votes.entry(k).or_default() += 1;
    }
    for r in rosm.relations {
        let t = rosm.tag_slice(r.tags);
        if t.is("type", "route") && t.is("route", "road") {
            for k in named(&t) {
                *votes.entry(k).or_default() += 10;
            }
        }
    }
    let mut best: HashMap<String, (u32, String)> = HashMap::new();
    for ((name, latin), n) in votes {
        let b = best.entry(name).or_insert((0, String::new()));
        if (n, &latin) > (b.0, &b.1) {
            *b = (n, latin);
        }
    }
    best.into_iter().map(|(name, (_, latin))| (name, latin)).collect()
}

/// A road's name and the shorter ones signs use for it, its direction
/// (上り, 下り) taken off: 北陸自動車道下り is also 北陸自動車道 and 北陸道;
/// 名神高速道路, 名神高速 and 名神.
fn short_forms(name: &str) -> Vec<String> {
    let name = name.trim();
    let base = ["上り", "下り", "（上り）", "（下り）", "(上り)", "(下り)"].iter().find_map(|d| name.strip_suffix(d)).unwrap_or(name).trim();
    let mut out = vec![name.to_owned(), base.to_owned()];
    if let Some(b) = base.strip_suffix("自動車道").filter(|b| !b.is_empty()) {
        out.push(format!("{b}道"));
    }
    if let Some(b) = base.strip_suffix("高速道路").filter(|b| !b.is_empty()) {
        out.push(format!("{b}高速"));
        out.push(b.to_owned());
    }
    out
}

/// A road's English without the direction its relation is for: "Meishin
/// Expressway (backward)" is "Meishin Expressway".
fn unsided(latin: &str) -> String {
    match latin.rsplit_once(" (") {
        Some((name, side)) if side.ends_with(')') => name.trim().to_owned(),
        _ => latin.trim().to_owned(),
    }
}

/// A name and its romanization, and both plain where the name ends in a
/// kind its romanization spells out ("横浜市", "Yokohama City" also give
/// "横浜", "Yokohama").
fn plain(name: &str, latin: &str) -> Vec<(String, String)> {
    let mut out = vec![(name.to_owned(), latin.to_owned())];
    // A facility named for its place, as signs name the place on the way
    // to it: 播磨新宮IC, "Harima-Shingu IC" is also 播磨新宮, "Harima-Shingu".
    if let Some(base) = FACILITIES.iter().find_map(|(jp, _)| name.strip_suffix(jp)).map(str::trim).filter(|b| is_japanese(b)) {
        let l = FACILITY_LATIN.iter().find_map(|e| latin.strip_suffix(e)).map(str::trim).filter(|l| !l.is_empty());
        if let Some(l) = l {
            out.push((base.to_owned(), l.to_owned()));
        }
        return out;
    }
    for (kind, endings) in KINDS {
        let Some(base) = name.strip_suffix(kind).filter(|b| !b.is_empty()) else { continue };
        // Its kind spelled out, taken off; else the romanization's plain
        // already ("町田市", "Machida").
        let l = endings.iter().find_map(|e| latin.strip_suffix(e)).map(str::trim).filter(|l| !l.is_empty()).unwrap_or(latin);
        out.push((base.to_owned(), l.to_owned()));
        break;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_names() {
        assert_eq!(plain("横浜市", "Yokohama City")[1], ("横浜".to_owned(), "Yokohama".to_owned()));
        assert_eq!(plain("新宿駅", "Shinjuku Station")[1], ("新宿".to_owned(), "Shinjuku".to_owned()));
        assert_eq!(plain("町田市", "Machida")[1], ("町田".to_owned(), "Machida".to_owned()));
        assert_eq!(plain("厚木", "Atsugi").len(), 1);
        assert_eq!(plain("播磨新宮IC", "Harima-Shingu IC")[1], ("播磨新宮".to_owned(), "Harima-Shingu".to_owned()));
        assert_eq!(plain("茂原長柄スマートIC", "Mobara-Nagara Smart IC")[1], ("茂原長柄".to_owned(), "Mobara-Nagara".to_owned()));
    }

    #[test]
    fn road_forms() {
        assert_eq!(short_forms("北陸自動車道下り"), ["北陸自動車道下り", "北陸自動車道", "北陸道"]);
        assert_eq!(short_forms("名神高速道路"), ["名神高速道路", "名神高速道路", "名神高速", "名神"]);
        assert_eq!(unsided("Meishin Expressway (backward)"), "Meishin Expressway");
        assert_eq!(unsided("Hokuriku Expressway"), "Hokuriku Expressway");
    }

    #[test]
    fn lists() {
        let r = Romaji { roads: HashMap::new(), names: [("横浜", "Yokohama"), ("町田", "Machida")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() };
        assert_eq!(r.latin("横浜・町田").as_deref(), Some("Yokohama / Machida"));
        assert_eq!(r.latin("横浜・厚木"), None);
        assert_eq!(r.latin("Yokohama"), None);
        assert_eq!(r.latin("横浜方面").as_deref(), Some("Yokohama"));
        assert_eq!(r.latin("町田SA").as_deref(), Some("Machida SA"));
        assert_eq!(r.latin("町田スマートIC").as_deref(), Some("Machida Smart IC"));
        assert_eq!(r.latin("横浜 町田").as_deref(), Some("Yokohama / Machida"));
        assert_eq!(r.latin("厚木出口 / 横浜").as_deref(), None);
        assert_eq!(r.latin("町田出口 / 横浜").as_deref(), Some("Machida / Yokohama"));
        assert_eq!(r.latin("町田SA (上り)").as_deref(), Some("Machida SA"));
    }
}
