//! Which numbered routes each road carries: what its shields say.
//!
//! Route relations are the authority (their `network` says which kind of
//! route, and so which shield); a way in none falls back to its own `ref`.

use crate::jurisdiction::Jurisdictions;
use crate::rosm::{Rosm, TagView};
use rayon::prelude::*;
pub use annaiki_format::conventions::{country_at, in_japan};
use annaiki_format::signs::*;
use std::collections::HashMap;

/// A route from a relation's network, ref and modifier, if it has a shield.
pub fn from_network(network: &str, reference: &str, modifier: Option<&str>) -> Option<Route> {
    // A county road's ref may carry what its network already says: "CR 10".
    let reference = reference.trim();
    // An urban expressway's own numbers, on the crest.
    if JP_URBAN_NETWORKS.contains(&network)
        && let Some(n) = jp_crest_number(reference)
    {
        return Some(Route { kind: SHIELD_JP_CREST, number: n.to_owned(), county: String::new(), direction: 0 });
    }
    let number = ["County Road ", "CR ", "CR-", "Co Rd "]
        .iter()
        .find_map(|p| reference.strip_prefix(p))
        .unwrap_or(reference)
        .trim();
    // And a business route's, its banner: "127 BUS".
    let number = [" BUS", " Bus", " Business"].iter().find_map(|b| number.strip_suffix(b)).unwrap_or(number).trim().to_owned();
    if let Some(r) = annaiki_format::countries::from_network(network, reference) {
        return Some(r);
    }
    if number.is_empty() || number.len() > 4 {
        return None;
    }
    let parts: Vec<&str> = network.split(':').collect();
    let route = |kind: u8, county: &str| Some(Route { kind, number: number.clone(), county: county.to_owned(), direction: 0 });
    match parts.as_slice() {
        ["US", "I"] => route(SHIELD_INTERSTATE, ""),
        ["US", "I", "Business", "Loop"] => route(SHIELD_BUSINESS_LOOP, ""),
        ["US", "I", "Business", "Spur"] => route(SHIELD_BUSINESS_SPUR, ""),
        ["US", "I", "Business"] => match modifier {
            Some("Spur") => route(SHIELD_BUSINESS_SPUR, ""),
            _ => route(SHIELD_BUSINESS_LOOP, ""),
        },
        ["US", "I", ..] => route(SHIELD_INTERSTATE, ""),
        // A business route under its plaque; the other banners keep the
        // route's own marker.
        ["US", "US", "Business", ..] => route(SHIELD_US_BUSINESS, ""),
        ["US", "US"] if modifier == Some("Business") => route(SHIELD_US_BUSINESS, ""),
        ["US", "US", ..] => route(SHIELD_US, ""),
        // Michigan's trunklines, on its own marker (where they're in
        // Michigan: see `kind_in`).
        ["US", "MI"] => route(SHIELD_MI_TRUNKLINE, ""),
        ["US", "MI", kind] if is_banner(kind) => route(SHIELD_MI_TRUNKLINE, ""),
        ["US", state] if state.len() == 2 => route(SHIELD_STATE, state),
        // Scenic byways are signed as trails, not numbered routes, and so
        // are Wisconsin's rustic roads; Minnesota's legislative routes
        // aren't signed at all.
        ["US", _, "Scenic" | "Byway", ..] | ["US", "WI", "Rustic"] | ["US", "MN", "legislative"] => None,
        // Vermont's town-maintained stretches of its routes: the MUTCD's
        // circle, where the state's own stretches have its marker.
        ["US", "VT", "Town"] => route(SHIELD_STATE, "VT:Town"),
        // Nebraska's spurs, a system on their own marker.
        ["US", "NE", "Spur"] => route(SHIELD_STATE, "NE:Spur"),
        // A state's banner variants (Business, Connector, Truck…) keep its sign,
        // and so do its systems (Montana's and Tennessee's secondary, Texas's
        // farm to market roads): neither is a county.
        // Each with its system or banner, for a state that signs it on a
        // marker of its own (Texas's LOOP); the state's otherwise.
        ["US", state, kind] if state.len() == 2 && (is_banner(kind) || is_state_system(kind)) => route(SHIELD_STATE, &format!("{state}:{kind}")),
        // And a system's banner variants (`US:TN:secondary:Connector`).
        ["US", state, kind, banner] if state.len() == 2 && is_state_system(kind) && is_banner(banner) => {
            route(SHIELD_STATE, &format!("{state}:{kind}"))
        }
        // County routes: `US:WI:Dodge`, `US:MN:Cook:CR`, `US:MI:CR`.
        ["US", state, rest @ ..] if state.len() == 2 && !rest.is_empty() => {
            let county = rest.iter().find(|p| p.len() > 3 && **p != "County").map_or(String::new(), |c| c.replace('_', " ").to_uppercase());
            route(SHIELD_COUNTY, &county)
        }
        ["CA", "transcanada"] => route(SHIELD_TRANS_CANADA, ""),
        ["CA", "ON", rest @ ..] => ontario(rest, &number),
        // Provincial highways, each system on its own marker. Not a region's
        // roads (`CA:ON:Durham`), which are signed as theirs.
        ["CA", province, rest @ ..] if province.len() == 2 && rest.len() <= 1 => {
            let class = rest.first().copied().unwrap_or("");
            let numeric: u32 = number.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
            let kind = match (*province, class) {
                ("QC", "A") => SHIELD_QC_AUTOROUTE,
                ("QC", "R" | "") => SHIELD_QC_ROUTE,
                ("BC", "") => SHIELD_BC,
                ("AB", "primary" | "") => SHIELD_AB_PRIMARY,
                ("AB", "secondary") => SHIELD_AB_SECONDARY,
                // Saskatchewan's 900s are its northern highways, on their
                // own marker; the rest, its primaries and secondaries alike,
                // on the provincial one.
                ("SK", _) if (900..1000).contains(&numeric) => SHIELD_SK_SECONDARY,
                ("SK", "primary" | "secondary" | "") => SHIELD_SK_PRIMARY,
                ("SK", "tertiary") => SHIELD_SK_SECONDARY,
                ("MB", "PTH" | "") => SHIELD_MB_PTH,
                ("MB", "PR") => SHIELD_MB_PR,
                // New Brunswick's by their numbers, as its signs are.
                ("NB", _) if (1..100).contains(&numeric) => SHIELD_NB_ARTERIAL,
                ("NB", _) if (100..200).contains(&numeric) => SHIELD_NB_COLLECTOR,
                ("NB", _) if numeric >= 200 => SHIELD_NB_LOCAL,
                ("NB", "primary" | "") => SHIELD_NB_ARTERIAL,
                ("NB", "secondary") => SHIELD_NB_COLLECTOR,
                ("NB", "tertiary") => SHIELD_NB_LOCAL,
                // Winnipeg's city routes, on its own marker.
                ("MB", "Winnipeg") => return route(SHIELD_STATE, "MB:Winnipeg"),
                ("NS", "H") => SHIELD_NS_100,
                ("NS", "T" | "R" | "") => SHIELD_NS_ROUTE,
                ("NL", _) => SHIELD_NL,
                ("PE", _) => SHIELD_PE,
                (_, c) if c.is_empty() || is_provincial_class(c) => SHIELD_STATE,
                _ => return None,
            };
            route(kind, if kind == SHIELD_STATE { province } else { "" })
        }
        // Mexico's federal highways (`MX:MX`, and `MX:MEX` as most of its
        // relations have it), a direct toll road's on the shield with its
        // "D"; its states' by their abbreviations (`MX:QRO`; the State of
        // Mexico's `MX:EM`), lettered on their shield as Table II.4-5 has
        // them.
        ["MX", "MX" | "MEX", ..] => match number.strip_suffix(['D', 'd']) {
            Some(n) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => {
                Some(Route { kind: SHIELD_MX_FEDERAL_TOLL, number: n.to_owned(), county: String::new(), direction: 0 })
            }
            _ => route(SHIELD_MX_FEDERAL, ""),
        },
        ["MX", state] => route(SHIELD_MX_STATE, mx_state_legend(state)?),
        // Japan's national routes and prefectural roads, numbered; its
        // expressways by their numbers (as the national network, Shuto's and
        // Nagoya's carry them), not their companies' route codes.
        ["JP", "national"] if number.chars().all(|c| c.is_ascii_digit()) => route(SHIELD_JP_NATIONAL, ""),
        ["JP", class, ..] if class.starts_with("pref") || class.starts_with("perf") => {
            number.chars().all(|c| c.is_ascii_digit()).then(|| route(SHIELD_JP_PREFECTURAL, "")).flatten()
        }
        ["主要地方道" | "一般県道" | "一般都道" | "一般道道" | "一般府道"] if number.chars().all(|c| c.is_ascii_digit()) => route(SHIELD_JP_PREFECTURAL, ""),
        p if matches!(p, ["JP", "E" | "C"] | ["JP", "national", "expressway"] | ["JP", "expressway"]) || matches!(p, [n] if JP_URBAN_NETWORKS.contains(n)) => {
            annaiki_format::signs::jp_expressway_number(&number).map(|n| Route { kind: SHIELD_JP_EXPRESSWAY, number: n, county: String::new(), direction: 0 })
        }
        _ => None,
    }
}

/// An urban expressway's route number, the first of a `ref` ("6;455": its
/// 6, the 455 being the prefectural road it legally is).
fn jp_crest_number(reference: &str) -> Option<&str> {
    let n = reference.split(';').next()?.trim();
    ((1..=2).contains(&n.len()) && n.chars().all(|c| c.is_ascii_digit())).then_some(n)
}

/// Japan's urban expressways' networks.
const JP_URBAN_NETWORKS: [&str; 6] = ["首都高速道路", "名古屋高速道路", "阪神高速道路", "福岡高速道路", "広島高速道路", "北九州高速道路"];

/// Japan's urban expressways, as their roads' names begin.
const JP_URBAN_EXPRESSWAYS: [&str; 6] = ["首都高速", "阪神高速", "名古屋高速", "福岡都市高速", "北九州都市高速", "広島高速"];

/// A Canadian province's classes of highway, as networks name them.
fn is_provincial_class(s: &str) -> bool {
    matches!(s, "primary" | "secondary" | "tertiary" | "R" | "A" | "PTH" | "PR" | "Hwy")
}

/// A state's class of highway, as networks name it: a lowercase word
/// (`secondary`, `primary`, `legislative`) or a system's code.
fn is_state_system(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_lowercase())
        || matches!(s, "FM" | "RM" | "Rec" | "PR" | "SR" | "Link" | "Supplemental" | "Park" | "Parkway" | "Toll" | "Turnpike" | "Express")
}

fn is_banner(s: &str) -> bool {
    matches!(s, "Business" | "Bypass" | "Connector" | "Spur" | "Loop" | "Truck" | "Alternate" | "Express")
}

/// Routes spelled out in a way's `ref` ("I 69;I 94", "US 127", "M 21"),
/// or a sign's (`destination:ref`, "US 23 South").
pub fn from_ref(reference: &str, place: &str) -> Vec<Route> {
    annaiki_format::signs::routes_in(reference, place)
}


fn rank(route: &Route) -> u8 {
    if route.kind == SHIELD_COUNTRY {
        return annaiki_format::countries::tier(&route.county);
    }
    match route.kind {
        SHIELD_INTERSTATE | SHIELD_TRANS_CANADA | SHIELD_JP_EXPRESSWAY | SHIELD_JP_CREST => 0,
        SHIELD_BUSINESS_LOOP | SHIELD_BUSINESS_SPUR | SHIELD_QC_AUTOROUTE | SHIELD_ON_QEW | SHIELD_ON_TOLL | SHIELD_ON_ETR | SHIELD_NS_100 => 1,
        SHIELD_US | SHIELD_ON_KINGS | SHIELD_BC | SHIELD_AB_PRIMARY | SHIELD_SK_PRIMARY | SHIELD_MB_PTH | SHIELD_NB_ARTERIAL | SHIELD_NL | SHIELD_JP_NATIONAL => 2,
        SHIELD_STATE | SHIELD_MI_TRUNKLINE | SHIELD_US_BUSINESS | SHIELD_QC_ROUTE | SHIELD_NS_ROUTE | SHIELD_PE | SHIELD_MX_FEDERAL | SHIELD_MX_FEDERAL_TOLL | SHIELD_JP_PREFECTURAL => 3,
        _ => 4,
    }
}

/// Order routes as a sign assembly would, most significant first, without
/// repeats.
pub fn order(routes: &mut Vec<Route>) {
    routes.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then(a.number.len().cmp(&b.number.len()))
            .then(a.number.cmp(&b.number))
            .then(a.county.cmp(&b.county))
    });
    // One shield per route, keeping a direction where any copy has one.
    routes.dedup_by(|a, b| {
        let same = a.kind == b.kind && a.number == b.number && a.county == b.county;
        if same && b.direction == 0 {
            b.direction = a.direction;
        }
        same
    });
}

/// What a way's routes are read with: the routes its relations give it,
/// and the jurisdiction each road is in.
pub struct WayRoutes {
    relations: HashMap<u32, Vec<Route>>,
    /// Each way's jurisdiction, by way index: its number in it (1-based),
    /// 0 where no outline holds the road's first point, or it's no road.
    region: Vec<u16>,
    pub jurisdictions: Jurisdictions,
}

impl WayRoutes {
    /// The place a way's routes are signed by, as its ISO 3166 code
    /// ("US-IA", "JP-13"): its jurisdiction's, else where no outline holds
    /// it, the country `country_at` its point `at`.
    pub fn place(&self, way: u32, at: [i32; 2]) -> &str {
        match self.region.get(way as usize).copied().unwrap_or(0) {
            0 => country_at(at),
            n => &self.jurisdictions.codes[n as usize - 1],
        }
    }
}

/// Every road's routes from its relations, and its jurisdiction.
pub fn way_routes(rosm: &Rosm) -> WayRoutes {
    let mut relations: HashMap<u32, Vec<Route>> = HashMap::new();
    for r in rosm.relations {
        let tags = rosm.tag_slice(r.tags);
        if !tags.is("type", "route") || !tags.is("route", "road") {
            continue;
        }
        let (Some(network), Some(reference)) = (tags.get("network"), tags.get("ref")) else { continue };
        let Some(route) = from_network(network, reference, tags.get("modifier")) else { continue };
        for m in &rosm.members[r.members[0] as usize..r.members[1] as usize] {
            relations.entry(m.way).or_default().push(route.clone());
        }
    }
    for v in relations.values_mut() {
        order(v);
    }
    let jurisdictions = Jurisdictions::build(rosm);
    let roads: Vec<(u32, [i32; 2])> = rosm
        .ways
        .par_iter()
        .enumerate()
        .filter_map(|(i, w)| {
            let first = *rosm.way_coords(w).first()?;
            rosm.tag_slice(w.tags).get("highway").map(|_| (i as u32, first))
        })
        .collect();
    let found = jurisdictions.assign(&roads.iter().map(|r| r.1).collect::<Vec<_>>());
    let mut region = vec![0u16; rosm.ways.len()];
    for (&(i, _), n) in roads.iter().zip(found) {
        region[i as usize] = n;
    }
    WayRoutes { relations, region, jurisdictions }
}

/// The routes a bare number in a Japanese road's `ref` is: national
/// routes on its trunks (as Japan maps them), prefectural roads on its
/// primary and secondary roads, an urban expressway's own on its crest
/// (首都高速3号渋谷線's 3); not on another expressway, nor on a
/// municipality's road (市道15号線).
fn jp_bare_refs(tags: &TagView) -> Vec<Route> {
    let name = tags.get("name").unwrap_or("");
    let municipal = ["市道", "町道", "村道", "区道"].iter().any(|p| name.starts_with(p));
    let urban = JP_URBAN_EXPRESSWAYS.iter().any(|p| name.starts_with(p));
    let kind = match tags.get("highway") {
        _ if municipal => return Vec::new(),
        Some("motorway" | "motorway_link") if urban => {
            let number = tags.get("ref").and_then(jp_crest_number);
            return number.map(|n| Route { kind: SHIELD_JP_CREST, number: n.to_owned(), county: String::new(), direction: 0 }).into_iter().collect();
        }
        Some("trunk" | "trunk_link") => SHIELD_JP_NATIONAL,
        Some("primary" | "secondary" | "primary_link" | "secondary_link") => SHIELD_JP_PREFECTURAL,
        _ => return Vec::new(),
    };
    tags.get("ref")
        .into_iter()
        .flat_map(|r| r.split(';'))
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.len() <= 3 && n.chars().all(|c| c.is_ascii_digit()))
        .map(|n| Route { kind, number: n.to_owned(), county: String::new(), direction: 0 })
        .collect()
}

/// An Ontario route by the rest of its network (`CA:ON:…`), as the
/// Ontario Traffic Manual (Book 8, Figure 4.1; Regulation 615) marks it:
/// - `primary`: the King's Highway crown, QEW's letters in it; 407 (407
///   East, a provincial toll highway) over its TOLL tab;
/// - `private_toll`: 407 ETR's own marker;
/// - `secondary`: the trapezoid (M107); `tertiary`: the rectangle (M109);
/// - a county's, region's or city's own (`Wellington`, `Durham`,
///   `Ottawa`) and its highways (`Durham:Highway`): the municipal marker
///   (M110), with its name and status.
///
/// None for the rest: the 7000 series (`quaternary`), signed by its roads'
/// names; emergency detour routes (`primary:EDR`), on their own
/// trailblazers; and townships' lines and concessions, expressways and
/// commemorative names, by their names.
fn ontario(rest: &[&str], number: &str) -> Option<Route> {
    let route = |kind: u8, county: String| Some(Route { kind, number: number.to_owned(), county, direction: 0 });
    match rest {
        ["primary"] | [] if number == "QEW" => route(SHIELD_ON_QEW, String::new()),
        ["primary"] | [] if number == "407" => route(SHIELD_ON_TOLL, String::new()),
        ["primary"] | [] => route(SHIELD_ON_KINGS, String::new()),
        ["private_toll" | "toll"] => route(SHIELD_ON_ETR, String::new()),
        ["secondary"] => route(SHIELD_ON_SECONDARY, String::new()),
        ["tertiary"] => route(SHIELD_ON_TERTIARY, String::new()),
        ["quaternary" | "commemorative" | "primary" | "secondary" | "tertiary", ..] => None,
        [jurisdiction] => route(SHIELD_ON_MUNICIPAL, municipal(jurisdiction, false)),
        [jurisdiction, "Highway"] => route(SHIELD_ON_MUNICIPAL, municipal(jurisdiction, true)),
        _ => None,
    }
}

/// A municipal marker's legends: its jurisdiction's name, as its markers
/// letter it, and its status, tab between ("WELLINGTON\tCOUNTY").
fn municipal(jurisdiction: &str, highway: bool) -> String {
    let status = match jurisdiction {
        _ if highway => "HIGHWAY",
        "Durham" | "Halton" | "Niagara" | "Peel" | "Waterloo" | "York" => "REGION",
        "Muskoka" => "DISTRICT",
        "Stormont, Dundas and Glengarry" | "Leeds and Grenville" | "Prescott and Russell" => "UNITED COUNTIES",
        "Ottawa" | "Hamilton" | "Greater Sudbury" | "Kawartha Lakes" | "Kingston" | "Quinte West" | "Cornwall" | "Toronto" => "CITY",
        "Chatham-Kent" => "MUNICIPALITY",
        _ => "COUNTY",
    };
    let name = match jurisdiction {
        "Stormont, Dundas and Glengarry" => "S.D.&G.".to_owned(),
        "Greater Sudbury" => "SUDBURY".to_owned(),
        n => n.replace(" and ", " & ").to_uppercase(),
    };
    format!("{name}\t{status}")
}

/// A way's routes: its relations', or else its `ref`'s (in Japan, a bare
/// number by the road's class), each as its country signs them. Japan's
/// expressway numbers, which few relations carry, come from its `ref`
/// either way. `at` is a point of the way.
pub fn for_way(index: u32, tags: &TagView, at: [i32; 2], routes: &WayRoutes) -> Vec<Route> {
    let place = routes.place(index, at);
    let country = annaiki_format::conventions::country(place);
    // A relation's network can be mistagged as another country's: such a
    // route is none. A state's own marker is its alone.
    let related: Vec<Route> = routes
        .relations
        .get(&index)
        .into_iter()
        .flatten()
        .map(|r| Route { kind: kind_in(r.kind, place), ..r.clone() })
        .filter(|r| route_signed_in(r, country))
        .collect();
    let mut own = tags.get("ref").map(|r| from_ref(r, place)).unwrap_or_default();
    // A way's own network, where its country tags one (Australia's,
    // Taiwan's): its bare numbers by it.
    if own.is_empty()
        && let (Some(network), Some(r)) = (tags.get("network"), tags.get("ref"))
    {
        own = network.split(';').flat_map(|n| r.split(';').filter_map(move |r| annaiki_format::countries::from_network(n, r))).collect();
    }
    if related.is_empty() && country == "JP" {
        own.extend(jp_bare_refs(tags));
    }
    let mut v: Vec<Route> = if related.is_empty() { own } else { related.into_iter().chain(own.into_iter().filter(|o| o.kind == SHIELD_JP_EXPRESSWAY)).collect() };
    if let Some(r) = tags.get("int_ref") {
        v.extend(annaiki_format::countries::int_routes(r, place));
    }
    annaiki_format::countries::refine(&mut v, |k| tags.get(k));
    v.retain(|r| route_signed_in(r, country));
    // A state's route on its state's marker, where its network didn't say;
    // and in the US, a network naming another state than the road's is that
    // state's marker nowhere but there: the road's state's instead.
    let here = region_of(place);
    for r in v.iter_mut().filter(|r| regional(r.kind) && r.kind != SHIELD_COUNTRY) {
        let named = r.county.split(':').next().unwrap_or("");
        if r.county.is_empty() || (country == "US" && r.kind == SHIELD_STATE && !here.is_empty() && named != here) {
            r.county = here.to_owned();
        }
    }
    order(&mut v);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKYO: [i32; 2] = [1_397_000_000, 356_900_000];
    const MICHIGAN: [i32; 2] = [-845_000_000, 430_000_000];
    /// Cherokee, Iowa, among its lettered county roads.
    const IOWA: [i32; 2] = [-955_500_000, 427_500_000];

    /// A road on a boundary, numbered alike on both sides, met by each of
    /// its carriageways: one shield per municipality.
    #[test]
    fn one_shield_per_municipality() {
        let r = |county: &str| Route { kind: SHIELD_ON_MUNICIPAL, number: "33".into(), county: county.into(), direction: 0 };
        let mut v = vec![r("WELLINGTON\tCOUNTY"), r("WATERLOO\tREGION"), r("WELLINGTON\tCOUNTY")];
        order(&mut v);
        assert_eq!(v, [r("WATERLOO\tREGION"), r("WELLINGTON\tCOUNTY")]);
    }

    /// Japan's networks, misspelt ones too, and its expressway numbers.
    #[test]
    fn japan() {
        let r = |n: &str, r: &str| from_network(n, r, None).map(|x| (x.kind, x.number));
        assert_eq!(r("JP:national", "16"), Some((SHIELD_JP_NATIONAL, "16".into())));
        assert_eq!(r("JP:prefectural:kanagawa", "45"), Some((SHIELD_JP_PREFECTURAL, "45".into())));
        assert_eq!(r("JP:perfectural", "44"), Some((SHIELD_JP_PREFECTURAL, "44".into())));
        assert_eq!(r("JP:E", "E85"), Some((SHIELD_JP_EXPRESSWAY, "E85".into())));
        assert_eq!(r("首都高速道路", "C1"), Some((SHIELD_JP_EXPRESSWAY, "C1".into())));
        assert_eq!(r("首都高速道路", "B"), None);
        assert_eq!(r("首都高速道路", "3"), Some((SHIELD_JP_CREST, "3".into())));
        assert_eq!(r("名古屋高速道路", "6;455"), Some((SHIELD_JP_CREST, "6".into())));
        assert_eq!(r("JP:city:Osaka", "12"), None);
        assert_eq!(from_ref("E83;466", country_at(TOKYO)).iter().map(|x| x.kind).collect::<Vec<_>>(), [SHIELD_JP_EXPRESSWAY]);
        assert!(in_japan([1_397_000_000, 356_900_000]) && in_japan([1_293_000_000, 342_000_000]));
        assert!(!in_japan([1_270_000_000, 375_000_000]) && !in_japan([-845_000_000, 430_000_000]));
    }

    #[test]
    fn provinces() {
        let kind = |n: &str| from_network(n, "401", None).map(|r| r.kind);
        assert_eq!(kind("CA:ON:primary"), Some(SHIELD_ON_KINGS));
        assert_eq!(kind("CA:ON:private_toll"), Some(SHIELD_ON_ETR));
        assert_eq!(kind("CA:QC:A"), Some(SHIELD_QC_AUTOROUTE));
        assert_eq!(kind("CA:transcanada"), Some(SHIELD_TRANS_CANADA));
        assert_eq!(kind("CA:NS:H"), Some(SHIELD_NS_100));
        assert_eq!(kind("CA:YT"), Some(SHIELD_STATE));
        assert_eq!(kind("MX:MX"), Some(SHIELD_MX_FEDERAL));
        // Mexico's federal highways as most of its relations have them, a
        // direct toll road by its "D"; its states' by their abbreviations.
        let r = |n: &str, r: &str| from_network(n, r, None).map(|x| (x.kind, x.number, x.county));
        assert_eq!(r("MX:MEX", "180"), Some((SHIELD_MX_FEDERAL, "180".into(), String::new())));
        assert_eq!(r("MX:MX", "57D"), Some((SHIELD_MX_FEDERAL_TOLL, "57".into(), String::new())));
        assert_eq!(r("MX:QRO", "40"), Some((SHIELD_MX_STATE, "40".into(), "QRO".into())));
        assert_eq!(r("MX:EM", "5D"), Some((SHIELD_MX_STATE, "5D".into(), "MEX".into())));
        assert_eq!(r("MX:CDMX:EJE:SUR", "3"), None);
        assert_eq!(from_network("CA:ON:primary", "QEW", None).map(|r| r.kind), Some(SHIELD_ON_QEW));
    }

    /// Ontario's networks, each with its marker as Book 8 and Regulation
    /// 615 have it, and those signed by name with none.
    #[test]
    fn ontario_networks() {
        let r = |n: &str, number: &str| from_network(n, number, None).map(|x| (x.kind, x.county));
        let plain = |kind: u8| Some((kind, String::new()));
        assert_eq!(r("CA:ON:primary", "401"), plain(SHIELD_ON_KINGS));
        // 412 and 418 are toll-free; 407 East isn't.
        assert_eq!(r("CA:ON:primary", "412"), plain(SHIELD_ON_KINGS));
        assert_eq!(r("CA:ON:primary", "407"), plain(SHIELD_ON_TOLL));
        assert_eq!(r("CA:ON:private_toll", "407"), plain(SHIELD_ON_ETR));
        assert_eq!(r("CA:ON:secondary", "537"), plain(SHIELD_ON_SECONDARY));
        assert_eq!(r("CA:ON:tertiary", "802"), plain(SHIELD_ON_TERTIARY));
        assert_eq!(r("CA:ON:Wellington", "7"), Some((SHIELD_ON_MUNICIPAL, "WELLINGTON\tCOUNTY".into())));
        assert_eq!(r("CA:ON:York", "7"), Some((SHIELD_ON_MUNICIPAL, "YORK\tREGION".into())));
        assert_eq!(r("CA:ON:Leeds and Grenville", "2"), Some((SHIELD_ON_MUNICIPAL, "LEEDS & GRENVILLE\tUNITED COUNTIES".into())));
        assert_eq!(r("CA:ON:Ottawa", "174"), Some((SHIELD_ON_MUNICIPAL, "OTTAWA\tCITY".into())));
        assert_eq!(r("CA:ON:Durham:Highway", "2"), Some((SHIELD_ON_MUNICIPAL, "DURHAM\tHIGHWAY".into())));
        for none in ["CA:ON:quaternary", "CA:ON:primary:EDR", "CA:ON:Toronto:Expressway", "CA:ON:Perth:Line", "CA:ON:Simcoe:Ramara:Concession Road", "CA:ON:commemorative"] {
            assert_eq!(r(none, "7"), None, "{none}");
        }
    }

    #[test]
    fn canadian_networks() {
        let r = |n: &str, r: &str| from_network(n, r, None).map(|x| (x.kind, x.county));
        // Saskatchewan's primaries and secondaries on its provincial marker,
        // its 900s on theirs, by number whatever the class says.
        assert_eq!(r("CA:SK:primary", "11"), Some((SHIELD_SK_PRIMARY, String::new())));
        assert_eq!(r("CA:SK:secondary", "602"), Some((SHIELD_SK_PRIMARY, String::new())));
        assert_eq!(r("CA:SK:tertiary", "956"), Some((SHIELD_SK_SECONDARY, String::new())));
        assert_eq!(r("CA:SK:primary", "905"), Some((SHIELD_SK_SECONDARY, String::new())));
        // New Brunswick's by its numbers: arterial, collector, local.
        assert_eq!(r("CA:NB:primary", "2"), Some((SHIELD_NB_ARTERIAL, String::new())));
        assert_eq!(r("CA:NB:secondary", "7"), Some((SHIELD_NB_ARTERIAL, String::new())));
        assert_eq!(r("CA:NB:secondary", "126"), Some((SHIELD_NB_COLLECTOR, String::new())));
        assert_eq!(r("CA:NB:tertiary", "940"), Some((SHIELD_NB_LOCAL, String::new())));
        // Winnipeg's city routes, on Winnipeg's marker.
        assert_eq!(r("CA:MB:Winnipeg", "90"), Some((SHIELD_STATE, "MB:Winnipeg".into())));
        assert_eq!(r("CA:transcanada", "1"), Some((SHIELD_TRANS_CANADA, String::new())));
    }

    #[test]
    fn networks() {
        let r = |n: &str, r: &str| from_network(n, r, None).map(|x| (x.kind, x.number, x.county));
        assert_eq!(r("US:I", "96"), Some((SHIELD_INTERSTATE, "96".into(), String::new())));
        assert_eq!(r("US:I:Business:Loop", "94").map(|x| x.0), Some(SHIELD_BUSINESS_LOOP));
        assert_eq!(r("US:I:Business:Spur", "75").map(|x| x.0), Some(SHIELD_BUSINESS_SPUR));
        assert_eq!(r("US:US:Business", "127").map(|x| x.0), Some(SHIELD_US_BUSINESS));
        assert_eq!(r("US:US:Business", "127 BUS"), Some((SHIELD_US_BUSINESS, "127".into(), String::new())));
        assert_eq!(from_network("US:US", "127", Some("Business")).map(|x| x.kind), Some(SHIELD_US_BUSINESS));
        assert_eq!(r("US:US:Truck", "127").map(|x| x.0), Some(SHIELD_US));
        assert_eq!(r("US:MI", "21").map(|x| x.0), Some(SHIELD_MI_TRUNKLINE));
        assert_eq!(r("US:MI:Business", "21").map(|x| x.0), Some(SHIELD_MI_TRUNKLINE));
        assert_eq!(r("US:OH", "21").map(|x| x.0), Some(SHIELD_STATE));
        assert_eq!(r("US:WI:Dodge", "A"), Some((SHIELD_COUNTY, "A".into(), "DODGE".into())));
        assert_eq!(r("US:MN:Cook:CR", "12").map(|x| x.2), Some("COOK".into()));
        assert_eq!(r("US:MI:CR", "H58").map(|x| (x.0, x.2)), Some((SHIELD_COUNTY, String::new())));
        // A state's route carries its state, for its marker.
        assert_eq!(r("US:MT:secondary", "201"), Some((SHIELD_STATE, "201".into(), "MT:secondary".into())));
        assert_eq!(r("US:TX:FM", "1960").map(|x| (x.0, x.2)), Some((SHIELD_STATE, "TX:FM".into())));
        assert_eq!(r("US:NE:Link", "56A").map(|x| (x.0, x.2)), Some((SHIELD_STATE, "NE:Link".into())));
        // Vermont's town-maintained stretches: a state route, not a county's.
        assert_eq!(r("US:VT:Town", "127").map(|x| (x.0, x.2)), Some((SHIELD_STATE, "VT:Town".into())));
        assert_eq!(r("US:VA:secondary", "600").map(|x| (x.0, x.2)), Some((SHIELD_STATE, "VA:secondary".into())));
        assert_eq!(r("US:TN:secondary:Connector", "45").map(|x| (x.0, x.2)), Some((SHIELD_STATE, "TN:secondary".into())));
        assert_eq!(r("US:PR:primary_urban", "177").map(|x| (x.0, x.2)), Some((SHIELD_STATE, "PR:primary_urban".into())));
        assert_eq!(r("US:FL:Toll", "408").map(|x| x.0), Some(SHIELD_STATE));
        assert_eq!(r("US:OH:Byway", "ABO"), None);
        assert_eq!(r("US:ID:Boundary", "CR 10"), Some((SHIELD_COUNTY, "10".into(), "BOUNDARY".into())));
    }

    /// The Midwest's own systems, each on its region's marker, and those
    /// signed otherwise or not at all left out.
    #[test]
    fn midwest() {
        let r = |n: &str, r: &str| from_network(n, r, None).map(|x| (x.kind, x.county));
        assert_eq!(r("US:NE:Spur", "13A"), Some((SHIELD_STATE, "NE:Spur".into())));
        assert_eq!(r("US:NE:Rec", "64H"), Some((SHIELD_STATE, "NE:Rec".into())));
        assert_eq!(r("US:MO:Supplemental", "FF"), Some((SHIELD_STATE, "MO:Supplemental".into())));
        assert_eq!(r("US:ND", "200"), Some((SHIELD_STATE, "ND".into())));
        // Elsewhere a spur keeps its banner as its system, its state's
        // marker where the state has none for it.
        assert_eq!(r("US:KS:Spur", "18"), Some((SHIELD_STATE, "KS:Spur".into())));
        assert_eq!(r("US:WI:Rustic", "R1"), None);
        assert_eq!(r("US:MN:legislative", "101"), None);
    }

    #[test]
    fn refs() {
        let kinds: Vec<(u8, String)> = from_ref("I 69;I 94", country_at(MICHIGAN)).into_iter().map(|r| (r.kind, r.number)).collect();
        assert_eq!(kinds, vec![(SHIELD_INTERSTATE, "69".into()), (SHIELD_INTERSTATE, "94".into())]);
        assert_eq!(from_ref("US 127", country_at(MICHIGAN))[0].kind, SHIELD_US);
        assert_eq!(from_ref("M-21", country_at(MICHIGAN))[0].kind, SHIELD_STATE);
        assert_eq!(from_ref("PTH 75", country_at(MICHIGAN))[0].kind, SHIELD_MB_PTH);
        assert_eq!(from_ref("A-20", country_at(MICHIGAN))[0].kind, SHIELD_QC_AUTOROUTE);
        assert!(from_ref("Grand River", country_at(MICHIGAN)).is_empty());
        // A sign's ref, with the direction it's signed for.
        let signed: Vec<(u8, String, u8)> = from_ref("US 23 South;M 14 West;I-96 E", country_at(MICHIGAN)).into_iter().map(|r| (r.kind, r.number, r.direction)).collect();
        assert_eq!(signed, vec![(SHIELD_US, "23".into(), b'S'), (SHIELD_STATE, "14".into(), b'W'), (SHIELD_INTERSTATE, "96".into(), b'E')]);
        assert!(from_ref("CTH E", country_at(MICHIGAN)).is_empty());
    }

    /// A letter and a number is an expressway's in Japan, a county road's in
    /// Iowa, and nothing elsewhere.
    #[test]
    fn refs_by_country() {
        assert!(from_ref("C44;E16", country_at(IOWA)).is_empty());
        let iowa: Vec<(u8, String)> = from_ref("C44;E16", "US-IA").into_iter().map(|r| (r.kind, r.number)).collect();
        assert_eq!(iowa, [(SHIELD_COUNTY, "C44".to_owned()), (SHIELD_COUNTY, "E16".to_owned())]);
        assert!(from_ref("C44;E16", "US-MI").is_empty() && from_ref("C444", "US-IA").is_empty());
        assert_eq!(from_ref("E16", country_at(TOKYO)).iter().map(|r| (r.kind, r.number.as_str())).collect::<Vec<_>>(), [(SHIELD_JP_EXPRESSWAY, "E16")]);
        assert!(from_ref("US 59", country_at(TOKYO)).is_empty());
        for kind in [SHIELD_JP_NATIONAL, SHIELD_JP_PREFECTURAL, SHIELD_JP_EXPRESSWAY, SHIELD_JP_CREST] {
            assert!(signed_in(kind, country_at(TOKYO)) && !signed_in(kind, country_at(IOWA)));
        }
        for kind in [SHIELD_INTERSTATE, SHIELD_US, SHIELD_STATE, SHIELD_COUNTY, SHIELD_ON_KINGS] {
            assert!(!signed_in(kind, country_at(TOKYO)) && signed_in(kind, country_at(IOWA)));
        }
    }

    /// An M and a number is a trunkline on Michigan's diamond in Michigan,
    /// the generic state marker in another state, and its prefix alone
    /// nowhere says Michigan (a British motorway's M1, unplaced).
    /// A Michigan network's route outside Michigan is on the generic marker.
    #[test]
    fn michigans_diamond_stays_in_michigan() {
        let kinds = |r: &str, place: &str| from_ref(r, place).into_iter().map(|x| (x.kind, x.number)).collect::<Vec<_>>();
        assert_eq!(kinds("M 21;M-14 West", "US-MI"), [(SHIELD_MI_TRUNKLINE, "21".to_owned()), (SHIELD_MI_TRUNKLINE, "14".to_owned())]);
        assert_eq!(kinds("M 21", "US-OH"), [(SHIELD_STATE, "21".to_owned())]);
        assert_eq!(kinds("M 1", ""), [(SHIELD_STATE, "1".to_owned())]);
        assert!(from_ref("M 21", country_at(TOKYO)).is_empty());
        assert_eq!(kind_in(SHIELD_MI_TRUNKLINE, "US-MI"), SHIELD_MI_TRUNKLINE);
        assert_eq!(kind_in(SHIELD_MI_TRUNKLINE, "US-IN"), SHIELD_STATE);
        assert_eq!(kind_in(SHIELD_MI_TRUNKLINE, "CA-ON"), SHIELD_STATE);
        assert_eq!(kind_in(SHIELD_STATE, "US-MI"), SHIELD_STATE);
        assert!(signed_in(SHIELD_MI_TRUNKLINE, "US") && !signed_in(SHIELD_MI_TRUNKLINE, "JP") && !signed_in(SHIELD_MI_TRUNKLINE, "CA"));
    }

    #[test]
    fn route_lists_round_trip() {
        let routes = vec![
            Route { kind: SHIELD_INTERSTATE, number: "94".into(), county: String::new(), direction: b'W' },
            Route { kind: SHIELD_COUNTY, number: "A".into(), county: "DODGE".into(), direction: 0 },
        ];
        assert_eq!(decode_routes(&encode_routes(&routes)), routes);
    }

    #[test]
    fn directions_follow_parity() {
        let i = |n: &str| Route { kind: SHIELD_INTERSTATE, number: n.into(), ..Default::default() };
        // Heading north-east: an even route is eastbound, an odd one north.
        assert_eq!(cardinal(&i("94"), 0.6), b'E');
        assert_eq!(cardinal(&i("75"), 0.6), b'N');
        assert_eq!(cardinal(&i("75"), 3.0), b'S');
    }
}
