//! Route shields and FHWA sign lettering, as an archive carries them.
//!
//! A shield template is a stack of paint layers, each a distance field in the
//! glyph atlas drawn in one colour, plus where its route number (and, on a
//! county route sign, the county name) is lettered and in which FHWA series.
//! All geometry is in units of the sign's height, origin top left, y down.
//!
//! Sections: `shields` ([`ShieldTemplate`]), `layers` ([`ShieldLayer`]),
//! `fhwa` ([`FhwaSeries`]) and `fglyphs` ([`FhwaGlyph`]).

use bytemuck::{Pod, Zeroable};

/// Atlas pixels across a shield's height.
pub const SHIELD_PX: f32 = 128.0;
/// Distance range either side of a shield layer's edge, atlas pixels: wide
/// enough for the outline drawn about its silhouette at map sizes.
pub const SHIELD_SPREAD: f32 = 16.0;
/// Atlas pixels per em of FHWA lettering.
pub const FHWA_EM_PX: f32 = 40.0;

/// Shield kinds, as route lists name them.
pub const SHIELD_INTERSTATE: u8 = b'I';
pub const SHIELD_BUSINESS_LOOP: u8 = b'L';
pub const SHIELD_BUSINESS_SPUR: u8 = b'S';
pub const SHIELD_US: u8 = b'U';
/// A US route's business route: its marker under a BUSINESS plaque (M4-3).
pub const SHIELD_US_BUSINESS: u8 = b'u';
pub const SHIELD_STATE: u8 = b'T';
pub const SHIELD_COUNTY: u8 = b'C';
/// Michigan's state trunklines (M-21), on its diamond.
pub const SHIELD_MI_TRUNKLINE: u8 = b'm';
/// The Trans-Canada Highway's maple leaf.
pub const SHIELD_TRANS_CANADA: u8 = b'M';
/// Canadian provincial systems, each on its province's own marker.
pub const SHIELD_ON_KINGS: u8 = b'O';
pub const SHIELD_ON_QEW: u8 = b'W';
/// Ontario's toll highways the province runs (407 East): its crown over a
/// TOLL tab.
pub const SHIELD_ON_TOLL: u8 = b'E';
/// 407 ETR, on its own marker.
pub const SHIELD_ON_ETR: u8 = b'r';
/// Ontario's secondary highways (the 500s and 600s), on their trapezoid.
pub const SHIELD_ON_SECONDARY: u8 = b'o';
/// Its tertiary roads (the 800s), on their rectangle.
pub const SHIELD_ON_TERTIARY: u8 = b'G';
/// Its counties', regions' and cities' numbered roads, on the municipal
/// marker: the jurisdiction's name over the number and its status under
/// it, `county` "NAME\tSTATUS" ("WELLINGTON\tCOUNTY").
pub const SHIELD_ON_MUNICIPAL: u8 = b'R';
pub const SHIELD_QC_AUTOROUTE: u8 = b'A';
pub const SHIELD_QC_ROUTE: u8 = b'Q';
pub const SHIELD_BC: u8 = b'B';
pub const SHIELD_AB_PRIMARY: u8 = b'P';
pub const SHIELD_AB_SECONDARY: u8 = b'p';
/// Saskatchewan's provincial highways, on the blue marker under its
/// wheat sheaves (IB-2A), and its 900-series northern ones on the white
/// (IB-2B).
pub const SHIELD_SK_PRIMARY: u8 = b'K';
pub const SHIELD_SK_SECONDARY: u8 = b'k';
pub const SHIELD_MB_PTH: u8 = b'H';
pub const SHIELD_MB_PR: u8 = b'h';
/// New Brunswick's arterial highways (routes 1 to 99), on the green
/// marker with the province's outline; its collectors (100 to 199) on the
/// blue, its local highways (200 and up) on the black.
pub const SHIELD_NB_ARTERIAL: u8 = b'N';
pub const SHIELD_NB_COLLECTOR: u8 = b'n';
pub const SHIELD_NB_LOCAL: u8 = b'a';
/// Nova Scotia's 100-series controlled-access highways.
pub const SHIELD_NS_100: u8 = b'V';
/// Nova Scotia's trunks and routes.
pub const SHIELD_NS_ROUTE: u8 = b'v';
pub const SHIELD_NL: u8 = b'F';
pub const SHIELD_PE: u8 = b'D';
/// Mexico's federal highways (SII-7), and its states' (SII-9), whose shield
/// carries the state's abbreviation (in the route's `county`) over its number.
pub const SHIELD_MX_FEDERAL: u8 = b'X';
pub const SHIELD_MX_STATE: u8 = b'x';
/// Mexico's direct toll federal highways (carreteras directas de cuota,
/// SII-8): the federal shield with a "D" under the number ("MEX 57D").
pub const SHIELD_MX_FEDERAL_TOLL: u8 = b'w';
/// Japan's national routes (国道), on the inverted shield.
pub const SHIELD_JP_NATIONAL: u8 = b'J';
/// Japan's prefectural roads (都道府県道), on the hexagon.
pub const SHIELD_JP_PREFECTURAL: u8 = b'j';
/// Japan's expressway numbers (高速道路ナンバリング): E1, C4, E56.
pub const SHIELD_JP_EXPRESSWAY: u8 = b'Y';
/// Japan's urban expressways' route numbers (首都高速3号渋谷線's 3,
/// 阪神高速13号東大阪線's 13), on the crest.
pub const SHIELD_JP_CREST: u8 = b'Z';

/// A route on its country's own marker, outside North America and
/// Japan: its class in `county` as the country's code and the class's
/// ("GB:M", "ZA:R3", "CN:S:JS"), followed where the marker letters a word
/// of its own by a tab and the word; its legend as its signs letter it in
/// `number` ("M1", "N 7", "G4001"). See `crate::countries`.
pub const SHIELD_COUNTRY: u8 = b'#';

/// A freeway known by its name alone (Shuto's radial routes, most of
/// Japan's lesser expressways): its name is lettered where a shield would be.
pub const SHIELD_NAMED: u8 = b'-';

/// Whether a route of this kind can be signed in `country` (ISO 3166-1,
/// "JP"; "" where it's not known): Japan's routes in Japan alone, and no
/// other country's there; a US state's own marker, and a Canadian
/// province's (Ontario's among them), nowhere else known. A shield's kind is where its rules come
/// from, so nothing that makes a route may make one this doesn't allow.
pub fn signed_in(kind: u8, country: &str) -> bool {
    let japanese = matches!(kind, SHIELD_JP_NATIONAL | SHIELD_JP_PREFECTURAL | SHIELD_JP_EXPRESSWAY | SHIELD_JP_CREST);
    // Another country's own marker, where it's not North America's or
    // Japan's; whose country, `route_signed_in` checks.
    if kind == SHIELD_COUNTRY {
        return !matches!(country, "US" | "CA" | "MX" | "JP");
    }
    // The US's own markers (Michigan's, the plaqued ones), in the US.
    let american = matches!(kind, SHIELD_MI_TRUNKLINE | SHIELD_US_BUSINESS);
    let elsewhere = (american && !matches!(country, "US" | "")) || (canadian(kind) && !matches!(country, "CA" | ""));
    // Mexico's shields in Mexico (or where no country's known), and only
    // they there.
    let mexican = matches!(kind, SHIELD_MX_FEDERAL | SHIELD_MX_FEDERAL_TOLL | SHIELD_MX_STATE);
    let in_mexico = if country == "MX" { mexican } else { !mexican || country.is_empty() };
    kind == SHIELD_NAMED || (japanese == (country == "JP") && !elsewhere && in_mexico)
}

/// Whether a route can be signed in `country`: its kind can, and a
/// country's own marker only in that country.
pub fn route_signed_in(route: &Route, country: &str) -> bool {
    signed_in(route.kind, country) && (route.kind != SHIELD_COUNTRY || country.is_empty() || crate::countries::country_of(&route.county) == country)
}

/// The province (territory) a place is in, by its postal code ("NB"), but
/// Ontario's, whose refs aren't its prefix.
fn province(place: &str) -> Option<&str> {
    place.strip_prefix("CA-").filter(|p| *p != "ON")
}

/// The marker a province signs its route `number` on, its systems told
/// apart by number as its signs are; a territory's on its region's.
fn provincial(province: &str, number: &str) -> Option<u8> {
    let n: u32 = number.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()?;
    Some(match province {
        "AB" if n >= 500 => SHIELD_AB_SECONDARY,
        "AB" => SHIELD_AB_PRIMARY,
        "BC" => SHIELD_BC,
        "MB" if n >= 200 => SHIELD_MB_PR,
        "MB" => SHIELD_MB_PTH,
        "SK" if (900..1000).contains(&n) => SHIELD_SK_SECONDARY,
        "SK" => SHIELD_SK_PRIMARY,
        "NB" if n < 100 => SHIELD_NB_ARTERIAL,
        "NB" if n < 200 => SHIELD_NB_COLLECTOR,
        "NB" => SHIELD_NB_LOCAL,
        "NS" if (100..200).contains(&n) => SHIELD_NS_100,
        "NS" => SHIELD_NS_ROUTE,
        "NL" => SHIELD_NL,
        "PE" => SHIELD_PE,
        "QC" => SHIELD_QC_ROUTE,
        _ => SHIELD_STATE,
    })
}

/// Whether a kind is one of Canada's: the Trans-Canada's or a province's.
pub fn canadian(kind: u8) -> bool {
    matches!(
        kind,
        SHIELD_TRANS_CANADA
            | SHIELD_ON_KINGS
            | SHIELD_ON_QEW
            | SHIELD_ON_TOLL
            | SHIELD_ON_SECONDARY
            | SHIELD_ON_TERTIARY
            | SHIELD_ON_ETR
            | SHIELD_ON_MUNICIPAL
            | SHIELD_QC_AUTOROUTE
            | SHIELD_QC_ROUTE
            | SHIELD_BC
            | SHIELD_AB_PRIMARY
            | SHIELD_AB_SECONDARY
            | SHIELD_SK_PRIMARY
            | SHIELD_SK_SECONDARY
            | SHIELD_MB_PTH
            | SHIELD_MB_PR
            | SHIELD_NB_ARTERIAL
            | SHIELD_NB_COLLECTOR
            | SHIELD_NB_LOCAL
            | SHIELD_NS_100
            | SHIELD_NS_ROUTE
            | SHIELD_NL
            | SHIELD_PE
    )
}

/// The region a route's marker is drawn for: its state's (province's) part
/// of an ISO 3166-2 code ("US-TX" → "TX"), and Puerto Rico's own "PR".
pub fn region_of(place: &str) -> &str {
    match place.split_once('-') {
        // A Mexican state's route carries the abbreviation its shield does.
        Some(("MX", r)) => mx_state_legend(r).unwrap_or(""),
        Some((_, r)) => r,
        None if place == "PR" => "PR",
        None => "",
    }
}

/// The abbreviation a Mexican state's route shield letters over its number
/// (SCT, Manual de señalización vial, Table II.4-5), from the state's ISO
/// 3166-2 code ("NLE") or the abbreviation OSM's networks and refs use
/// ("NL", "QROO", "EM").
pub fn mx_state_legend(code: &str) -> Option<&'static str> {
    Some(match code.to_ascii_uppercase().as_str() {
        "AGU" | "AGS" => "AGS",
        "BCN" | "BC" => "BC",
        "BCS" => "BCS",
        "CAM" | "CAMP" => "CAM",
        "CHP" | "CHIS" => "CHIS",
        "CHH" | "CHIH" => "CHIH",
        "CMX" | "CDMX" | "DF" => "CDMX",
        "COA" | "COAH" => "COAH",
        "COL" => "COL",
        "DUR" | "DGO" => "DGO",
        "GUA" | "GTO" => "GTO",
        "GRO" => "GRO",
        "HID" | "HGO" => "HGO",
        "JAL" => "JAL",
        // The State of Mexico's: "MEX" on its shield, "EM" in OSM, where a
        // bare "MEX" is a federal highway's.
        "MEX" | "EM" | "EDOMEX" => "MEX",
        "MIC" | "MICH" => "MICH",
        "MOR" => "MOR",
        "NAY" => "NAY",
        "NLE" | "NL" => "NL",
        "OAX" => "OAX",
        "PUE" => "PUE",
        "QUE" | "QRO" => "QRO",
        "ROO" | "QROO" | "Q ROO" => "Q ROO",
        "SLP" => "SLP",
        "SIN" => "SIN",
        "SON" => "SON",
        "TAB" => "TAB",
        "TAM" | "TAMPS" => "TAM",
        "TLA" | "TLAX" => "TLAX",
        "VER" => "VER",
        "YUC" => "YUC",
        "ZAC" => "ZAC",
        _ => return None,
    })
}

/// A Mexican route from a way's or a sign's ref, as OSM writes them: a
/// federal highway "MEX 15" (its direct toll road "MEX 15D"), a state's
/// "QRO 40" or "EM 5D".
fn mx_route(reference: &str) -> Option<Route> {
    let r = reference.replace('-', " ");
    let mut words: Vec<&str> = r.split_whitespace().collect();
    // "MEX 15 D": the toll road's letter apart.
    if words.len() >= 3 && words.last() == Some(&"D") {
        words.pop();
        let n = words.pop()?;
        let joined = format!("{n}D");
        return mx_route(&format!("{} {joined}", words.join(" ")));
    }
    let (number, prefix) = words.split_last()?;
    let number = number.to_ascii_uppercase();
    if number.len() > 5 || !number.chars().any(|c| c.is_ascii_digit()) || !number.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let prefix = prefix.join(" ").to_ascii_uppercase();
    let route = |kind, number: &str, county: &str| Some(Route { kind, number: number.to_owned(), county: county.to_owned(), direction: 0 });
    match prefix.as_str() {
        "MEX" | "MEXICO" | "MÉXICO" | "FED" | "FEDERAL" => match number.strip_suffix('D') {
            Some(n) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => route(SHIELD_MX_FEDERAL_TOLL, n, ""),
            _ => route(SHIELD_MX_FEDERAL, &number, ""),
        },
        p => route(SHIELD_MX_STATE, &number, mx_state_legend(p)?),
    }
}

/// Whether a kind is drawn on its region's own marker: a state's route on
/// Texas's square, California's spade. Its region is in the route's
/// `county`: the state's code ("TX"), or with a system of its own marker
/// ("TX:FM"); the generic marker where there's none for it.
pub fn regional(kind: u8) -> bool {
    matches!(kind, SHIELD_STATE | SHIELD_MX_STATE | SHIELD_COUNTRY)
}

/// The region a route's marker is drawn for: its `county`, but for a
/// country's own marker, the part before any word it letters.
pub fn marker_region(route: &Route) -> &str {
    if !regional(route.kind) {
        return "";
    }
    route.county.split('\t').next().unwrap_or("")
}

/// The kind a route of `kind` is signed as in `place` (ISO 3166-2,
/// "US-MI"; "" where it's not known): a state's own marker, as its network
/// gives it, only where no other place is known; the generic state marker
/// in any other.
pub fn kind_in(kind: u8, place: &str) -> u8 {
    if kind == SHIELD_MI_TRUNKLINE && !matches!(place, "US-MI" | "") { SHIELD_STATE } else { kind }
}

/// Whether a route is signed with the way it heads (North, East…): not
/// in Japan or Mexico, whose signs give destinations instead, nor in most
/// other countries (see `countries::cardinal`).
pub fn signs_cardinal(route: &Route) -> bool {
    if route.kind == SHIELD_COUNTRY {
        return crate::countries::cardinal(&route.county);
    }
    let kind = route.kind;
    !matches!(
        kind,
        SHIELD_JP_NATIONAL | SHIELD_JP_PREFECTURAL | SHIELD_JP_EXPRESSWAY | SHIELD_JP_CREST | SHIELD_NAMED | SHIELD_MX_FEDERAL | SHIELD_MX_FEDERAL_TOLL | SHIELD_MX_STATE
    )
}

/// Whether a route's country measures in kilometres: everywhere but the US.
pub fn metric(kind: u8) -> bool {
    !matches!(kind, SHIELD_INTERSTATE | SHIELD_BUSINESS_LOOP | SHIELD_BUSINESS_SPUR | SHIELD_US | SHIELD_US_BUSINESS | SHIELD_STATE | SHIELD_MI_TRUNKLINE | SHIELD_COUNTY)
}
/// A shield kind's stand-in where there's no template for it: a business
/// route's parent's marker, else the generic state marker.
pub fn fallback_kind(kind: u8) -> u8 {
    match kind {
        SHIELD_US_BUSINESS => SHIELD_US,
        SHIELD_MX_FEDERAL_TOLL => SHIELD_MX_FEDERAL,
        SHIELD_INTERSTATE | SHIELD_BUSINESS_LOOP | SHIELD_BUSINESS_SPUR | SHIELD_US | SHIELD_COUNTY | SHIELD_NAMED | SHIELD_COUNTRY => kind,
        _ => SHIELD_STATE,
    }
}

/// Lettering faces past the FHWA series, numbered as series are (in
/// `fhwa` and `fglyphs`): Japan's signs letter Japanese in a rounded gothic
/// on ordinary roads and a square one on expressways, and romaji and
/// figures in a condensed gothic. A CJK face's "capital" is its em square.
pub const FACE_JP_ROUNDED: u8 = 16;
pub const FACE_JP_GOTHIC: u8 = 17;
pub const FACE_CONDENSED: u8 = 18;
/// Bold gothics for China's simplified characters, Taiwan's and Hong
/// Kong's traditional ones, and Korea's Hangul, as their signs letter
/// them (see each country's SPEC.md for the official faces these stand
/// in for).
pub const FACE_SC_GOTHIC: u8 = 19;
pub const FACE_TC_GOTHIC: u8 = 20;
pub const FACE_KR_GOTHIC: u8 = 21;
/// A condensed Georgian, for Georgia's refs ("ს1") and names.
pub const FACE_GEORGIAN: u8 = 22;

/// How many glyphs the lettering faces may have between them.
pub const FACE_GLYPHS: u16 = (0xA000 - 0x8A00) + (0xF000 - 0xA100);

/// Atlas glyph ids for a lettering face's glyphs, numbered across faces:
/// past the FHWA series' (whose five use no more than 0x8A00) to the
/// arrows', then past the arrows' to the shield layers'.
pub fn face_glyph_id(n: u16) -> u16 {
    assert!(n < FACE_GLYPHS, "lettering face glyph {n} out of range");
    if n < 0xA000 - 0x8A00 { 0x8A00 + n } else { 0xA100 + n - (0xA000 - 0x8A00) }
}

/// FHWA alphabet series, narrowest first.
pub const SERIES: [&str; 7] = ["B", "C", "D", "E", "EM", "EEM", "F"];
pub const SERIES_B: u8 = 0;
pub const SERIES_C: u8 = 1;
pub const SERIES_D: u8 = 2;
pub const SERIES_EM: u8 = 4;

/// Where a legend is lettered on a sign.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct LegendBox {
    pub center_x: f32,
    pub baseline: f32,
    /// Capital height.
    pub cap: f32,
    /// The widest the legend may be before a narrower series is used.
    pub max_width: f32,
    /// RGBA, red in the low byte.
    pub color: u32,
    /// The series the drawing specifies; 0xFF when there's no such legend.
    pub series: u8,
    /// Leading characters of the legend the marker draws itself (South
    /// Africa's route letter, over its number), left out here.
    pub skip: u8,
    pub _pad: [u8; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct ShieldTemplate {
    pub kind: u8,
    /// The most digits the template is drawn for (1 to 4).
    pub digits: u8,
    pub layer_first: u16,
    pub layer_count: u16,
    /// How tall it's drawn against a plain marker, in hundredths (0 for
    /// 100): a marker under a plaque is drawn the plaque taller.
    pub stature: u16,
    /// Width over height.
    pub aspect: f32,
    pub number: LegendBox,
    /// The county name on a county route sign.
    pub name: LegendBox,
}

/// One paint layer: an atlas glyph whose pen position is the shield's top
/// left, drawn in `color`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct ShieldLayer {
    pub glyph: u16,
    pub _pad: u16,
    pub color: u32,
}

/// Metrics of one FHWA series, in em.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct FhwaSeries {
    pub series: u8,
    pub _pad: [u8; 3],
    pub cap_height: f32,
    pub ascender: f32,
    pub descender: f32,
}

/// A lettered character: its atlas glyph and advance in em.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug, Default)]
pub struct FhwaGlyph {
    pub ch: u32,
    pub glyph: u16,
    pub series: u8,
    pub _pad: u8,
    pub advance: f32,
}

/// The lowest display zoom a route's shield shows at: interstates and the
/// other freeway systems as soon as their roads do, lesser routes as theirs
/// come in.
pub fn shield_min_zoom(route: &Route) -> u8 {
    let number: u32 = route.number.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
    if route.kind == SHIELD_COUNTRY {
        return [4, 7, 9, 10, 12][crate::countries::tier(&route.county).min(4) as usize];
    }
    match route.kind {
        SHIELD_INTERSTATE | SHIELD_TRANS_CANADA | SHIELD_QC_AUTOROUTE | SHIELD_ON_QEW | SHIELD_ON_TOLL | SHIELD_ON_ETR | SHIELD_NS_100 | SHIELD_JP_EXPRESSWAY => 4,
        // Ontario's 400-series are its freeways.
        SHIELD_ON_KINGS if (400..500).contains(&number) => 4,
        SHIELD_US | SHIELD_ON_KINGS | SHIELD_BC | SHIELD_AB_PRIMARY | SHIELD_SK_PRIMARY | SHIELD_MB_PTH | SHIELD_NB_ARTERIAL | SHIELD_NL | SHIELD_JP_NATIONAL | SHIELD_JP_CREST => 7,
        // Mexico's federal highways, toll and free, are its trunk network.
        SHIELD_MX_FEDERAL | SHIELD_MX_FEDERAL_TOLL => 7,
        SHIELD_STATE | SHIELD_MI_TRUNKLINE | SHIELD_QC_ROUTE | SHIELD_PE | SHIELD_NS_ROUTE | SHIELD_MX_STATE | SHIELD_JP_PREFECTURAL => 9,
        SHIELD_BUSINESS_LOOP | SHIELD_BUSINESS_SPUR | SHIELD_US_BUSINESS | SHIELD_ON_SECONDARY | SHIELD_ON_TERTIARY | SHIELD_AB_SECONDARY | SHIELD_SK_SECONDARY | SHIELD_MB_PR | SHIELD_NB_COLLECTOR | SHIELD_NB_LOCAL => 10,
        _ => 12,
    }
}

/// A route's class in its road hierarchy, 0 for the freeway systems to 3
/// for county and local routes: what its marker's numerals are sized by.
/// The US's: Interstates; their business loops and spurs with the US
/// routes; state routes, and US routes' business ones; county routes.
pub fn shield_class(route: &Route) -> u8 {
    if route.kind == SHIELD_COUNTRY {
        return crate::countries::tier(&route.county).min(3);
    }
    let number: u32 = route.number.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
    match route.kind {
        SHIELD_INTERSTATE | SHIELD_TRANS_CANADA | SHIELD_QC_AUTOROUTE | SHIELD_ON_QEW | SHIELD_ON_TOLL | SHIELD_ON_ETR | SHIELD_NS_100 | SHIELD_JP_EXPRESSWAY => 0,
        SHIELD_ON_KINGS if (400..500).contains(&number) => 0,
        SHIELD_BUSINESS_LOOP | SHIELD_BUSINESS_SPUR | SHIELD_US | SHIELD_ON_KINGS | SHIELD_BC | SHIELD_AB_PRIMARY | SHIELD_SK_PRIMARY | SHIELD_MB_PTH | SHIELD_NB_ARTERIAL | SHIELD_NL => 1,
        SHIELD_JP_NATIONAL | SHIELD_JP_CREST | SHIELD_MX_FEDERAL | SHIELD_MX_FEDERAL_TOLL => 1,
        SHIELD_STATE | SHIELD_MI_TRUNKLINE | SHIELD_US_BUSINESS | SHIELD_QC_ROUTE | SHIELD_PE | SHIELD_NS_ROUTE | SHIELD_MX_STATE | SHIELD_JP_PREFECTURAL => 2,
        SHIELD_ON_SECONDARY | SHIELD_AB_SECONDARY | SHIELD_SK_SECONDARY | SHIELD_MB_PR | SHIELD_NB_COLLECTOR => 2,
        _ => 3,
    }
}

/// Atlas glyph ids for FHWA lettering: series in bits 9..12, index below.
pub fn fhwa_glyph_id(series: u8, index: u16) -> u16 {
    assert!(series <= SERIES_EM && index < 0x200, "FHWA glyph {series}/{index} out of range");
    0x8000 | (series as u16) << 9 | index
}

/// Atlas glyph ids for shield layers, numbered across templates in
/// order, below the analytic shapes at 0xFFF0.
pub fn shield_layer_id(layer: u16) -> u16 {
    assert!(layer < 0xFFF0 - 0xF000, "shield layer {layer} out of range");
    0xF000 + layer
}

/// Whether an atlas glyph is a shield layer (its field [`SHIELD_SPREAD`]
/// wide).
pub fn is_shield_layer(id: u16) -> bool {
    (0xF000..0xFFF0).contains(&id)
}

/// Lane-use arrows, as on the MUTCD's R3-8 and arrow-per-lane signs: a
/// shaft up from the bottom middle of a square box, turned the arrow's way.
pub const ARROW_THROUGH: u8 = 0;
pub const ARROW_SLIGHT_LEFT: u8 = 1;
pub const ARROW_LEFT: u8 = 2;
pub const ARROW_SHARP_LEFT: u8 = 3;
pub const ARROW_SLIGHT_RIGHT: u8 = 4;
pub const ARROW_RIGHT: u8 = 5;
pub const ARROW_SHARP_RIGHT: u8 = 6;
/// Round to the left and back down, as where traffic keeps right.
pub const ARROW_UTURN_LEFT: u8 = 7;
pub const ARROW_UTURN_RIGHT: u8 = 8;
pub const ARROW_COUNT: u8 = 9;

/// An arrow's atlas glyph, drawn from the top left of its box at
/// `SHIELD_PX` atlas pixels to the box's side.
pub fn arrow_glyph_id(kind: u8) -> u16 {
    0xA000 | kind as u16
}

/// The turn an arrow shows, degrees, positive right.
pub fn arrow_angle(kind: u8) -> f32 {
    match kind {
        ARROW_SLIGHT_LEFT => -45.0,
        ARROW_LEFT => -90.0,
        ARROW_SHARP_LEFT => -135.0,
        ARROW_SLIGHT_RIGHT => 45.0,
        ARROW_RIGHT => 90.0,
        ARROW_SHARP_RIGHT => 135.0,
        ARROW_UTURN_LEFT => -180.0,
        ARROW_UTURN_RIGHT => 180.0,
        _ => 0.0,
    }
}

pub fn rgba(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16 | 0xFF << 24
}

/// A route a road carries, as label text spells it:
/// `kind|number|county|direction`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Route {
    pub kind: u8,
    pub number: String,
    pub county: String,
    /// Cardinal direction of travel (b'N', b'E', b'S', b'W') where it
    /// matters, as when an exit joins the route; 0 otherwise.
    pub direction: u8,
}

/// Several routes, `;`-separated.
pub fn encode_routes(routes: &[Route]) -> String {
    routes
        .iter()
        .map(|r| {
            if r.direction != 0 {
                format!("{}|{}|{}|{}", r.kind as char, r.number, r.county, r.direction as char)
            } else {
                format!("{}|{}|{}", r.kind as char, r.number, r.county)
            }
        })
        .collect::<Vec<_>>()
        .join(";")
}

pub fn decode_routes(s: &str) -> Vec<Route> {
    s.split(';')
        .filter_map(|r| {
            let mut parts = r.split('|');
            let kind = *parts.next()?.as_bytes().first()?;
            let number = parts.next()?.to_owned();
            let county = parts.next().unwrap_or("").to_owned();
            let direction = parts.next().and_then(|d| d.bytes().next()).unwrap_or(0);
            Some(Route { kind, number, county, direction })
        })
        .collect()
}

/// An Ontario route as its ways and signs write it: "QEW", "407 ETR",
/// "407 Toll East", a municipal road by its prefix ("RR 7", "RH 12", "CR
/// 21"), "Highway 401", or a freeway's bare number ("401 East"). Other bare
/// numbers could be any road's, and are none.
fn ontario_ref(r: &str) -> Option<Route> {
    let route = |kind: u8, number: &str, county: &str, direction: u8| Some(Route { kind, number: number.to_owned(), county: county.to_owned(), direction });
    let words: Vec<&str> = r.split_whitespace().collect();
    let (words, direction) = match words.split_last() {
        Some((last, body)) if !body.is_empty() => match last.to_ascii_lowercase().as_str() {
            "north" | "n" => (body, b'N'),
            "south" | "s" => (body, b'S'),
            "east" | "e" => (body, b'E'),
            "west" | "w" => (body, b'W'),
            _ => (&words[..], 0),
        },
        _ => (&words[..], 0),
    };
    let number = |w: &str| w.chars().next().is_some_and(|c| c.is_ascii_digit()) && w.len() <= 4;
    let provincial = |n: &str| match n.parse::<u32>().unwrap_or(0) {
        500..=699 => SHIELD_ON_SECONDARY,
        800..=899 => SHIELD_ON_TERTIARY,
        _ => SHIELD_ON_KINGS,
    };
    match words {
        ["QEW"] => route(SHIELD_ON_QEW, "QEW", "", direction),
        [n, etr] if number(n) && etr.eq_ignore_ascii_case("ETR") => route(SHIELD_ON_ETR, n, "", direction),
        [n, toll] if number(n) && toll.eq_ignore_ascii_case("Toll") => route(SHIELD_ON_TOLL, n, "", direction),
        ["Highway" | "Hwy" | "ON", n] if number(n) => route(provincial(n), n, "", direction),
        [prefix, n] if number(n) => {
            let status = match *prefix {
                "RR" => "REGION",
                "RH" => "HIGHWAY",
                "CR" | "CH" => "COUNTY",
                "DR" => "DISTRICT",
                _ => return None,
            };
            route(SHIELD_ON_MUNICIPAL, n, &format!("\t{status}"), direction)
        }
        [n] if number(n) && (400..500).contains(&n.parse::<u32>().unwrap_or(0)) => route(SHIELD_ON_KINGS, n, "", direction),
        _ => None,
    }
}

/// Routes spelled out in a `ref` ("I 69;I 94", "US 127", "M 21"), each
/// with the direction a sign's ref gives it ("US 23 South", "I 96 E"), as
/// the place it's in signs them, by its ISO 3166 code ("US-IA", "JP-13",
/// "JP"; "" where it's not known): "E16" is an expressway in Japan, a
/// county road in Iowa, and nothing elsewhere.
pub fn routes_in(reference: &str, place: &str) -> Vec<Route> {
    let country = crate::conventions::country(place);
    if let Some(routes) = crate::countries::routes(reference, place) {
        return routes;
    }
    reference
        .split(';')
        .filter_map(|r| {
            if country == "JP" {
                return jp_expressway_number(r.trim()).map(|number| Route { kind: SHIELD_JP_EXPRESSWAY, number, county: String::new(), direction: 0 });
            }
            if country == "MX" {
                return mx_route(r.trim());
            }
            if place == "US-IA" && let Some(number) = iowa_county_number(r.trim()) {
                return Some(Route { kind: SHIELD_COUNTY, number, county: String::new(), direction: 0 });
            }
            if place == "CA-ON" {
                return ontario_ref(r.trim());
            }
            if place == "US-MO" && let Some((number, direction)) = missouri_lettered(r.trim()) {
                return Some(Route { kind: SHIELD_STATE, number, county: "MO:Supplemental".into(), direction });
            }
            let r = r.trim().replace('-', " ");
            let (r, direction) = match r.rsplit_once(' ') {
                Some((body, word)) => match word.to_ascii_lowercase().as_str() {
                    "north" | "n" | "nb" => (body.to_owned(), b'N'),
                    "south" | "s" | "sb" => (body.to_owned(), b'S'),
                    "east" | "e" | "eb" => (body.to_owned(), b'E'),
                    "west" | "w" | "wb" => (body.to_owned(), b'W'),
                    _ => (r.clone(), 0),
                },
                None => (r.clone(), 0),
            };
            // A business route's banner, after its number or before it:
            // "US 127 BUS", "BUS US 127", "US 127 Business".
            let banner = |w: &str| matches!(w.to_ascii_lowercase().as_str(), "bus" | "business");
            let (r, business) = match (r.rsplit_once(' '), r.split_once(' ')) {
                (Some((body, last)), _) if banner(last) => (body.to_owned(), true),
                (_, Some((first, body))) if banner(first) && !body.starts_with("I ") => (body.to_owned(), true),
                _ => (r, false),
            };
            let (prefix, number) = r.rsplit_once(' ')?;
            if number.is_empty() || !number.chars().next()?.is_ascii_digit() {
                return None;
            }
            let kind = match prefix.trim() {
                "I" => SHIELD_INTERSTATE,
                "BL I" | "I BL" | "BUS I" => SHIELD_BUSINESS_LOOP,
                "BS I" | "I BS" => SHIELD_BUSINESS_SPUR,
                "US" => SHIELD_US,
                "US BUS" | "US Bus" | "US Business" => SHIELD_US_BUSINESS,
                "CR" | "CTH" | "CH" | "CSAH" | "County Road" => SHIELD_COUNTY,
                // Canadian prefixes that say whose road it is, there (or
                // where no place is known): "PR" is Manitoba's provincial
                // road, and Puerto Rico's own.
                "PTH" if matches!(place, "CA-MB" | "") => SHIELD_MB_PTH,
                "PR" if matches!(place, "CA-MB" | "") => SHIELD_MB_PR,
                "A" if matches!(place, "CA-QC" | "") => SHIELD_QC_AUTOROUTE,
                // A province's by its own prefix, there ("NB 126", "AB 646"),
                // and its systems by number; Quebec's routes by "R".
                p if province(place).is_some_and(|v| v == p) => match provincial(p, number) {
                    Some(k) => k,
                    None => return None,
                },
                "R" if place == "CA-QC" => SHIELD_QC_ROUTE,
                // Winnipeg's city routes, "Route 90", on Winnipeg's marker.
                "Route" if place == "CA-MB" => {
                    return Some(Route { kind: SHIELD_STATE, number: number.to_owned(), county: "MB:Winnipeg".to_owned(), direction }).filter(|r| signed_in(r.kind, country));
                }
                // Michigan's by its own prefix, there.
                "M" if place == "US-MI" => SHIELD_MI_TRUNKLINE,
                // Texas's systems by theirs, there, as its networks name them.
                p if place == "US-TX" && texas_system(p).is_some() => SHIELD_STATE,
                // A state route by its state's prefix: M, WIS, IL, SR, OH…
                p if (1..=4).contains(&p.len()) && p.chars().all(|c| c.is_ascii_uppercase()) => SHIELD_STATE,
                _ => return None,
            };
            let kind = match (kind, business) {
                (SHIELD_US, true) => SHIELD_US_BUSINESS,
                (SHIELD_INTERSTATE, true) => SHIELD_BUSINESS_LOOP,
                (k, _) => k,
            };
            let county = match texas_system(prefix.trim()).filter(|_| place == "US-TX" && kind == SHIELD_STATE) {
                Some("") => "TX".to_owned(),
                Some(system) => format!("TX:{system}"),
                None if regional(kind) => region_of(place).to_owned(),
                None => String::new(),
            };
            Some(Route { kind, number: number.to_owned(), county, direction })
        })
        .filter(|r| signed_in(r.kind, country))
        .collect()
}

/// A Texas route's system by its ref's prefix ("FM 1960", "Loop 12", "PR
/// 100"), as its network's (US:TX:FM): "" for a state highway's own.
fn texas_system(prefix: &str) -> Option<&'static str> {
    Some(match prefix {
        "SH" | "TX" => "",
        "FM" => "FM",
        "RM" => "RM",
        "RR" => "RR",
        "Loop" | "SL" | "LP" => "Loop",
        "Spur" | "SS" | "SP" => "Spur",
        "PR" | "Park Road" => "Park",
        "BW" | "Beltway" => "Beltway",
        "RE" | "Rec Road" => "Rec",
        "PA" => "PA",
        _ => return None,
    })
}

/// An Iowa county road's number, a letter for its band of the state and
/// one or two digits ("C44", "E16"), if `reference` is one.
fn iowa_county_number(reference: &str) -> Option<String> {
    let mut chars = reference.chars();
    let letter = chars.next().filter(char::is_ascii_uppercase)?;
    let digits: String = chars.collect();
    ((1..=2).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit())).then(|| format!("{letter}{digits}"))
}

/// A Missouri supplemental route, one or two letters after the state's
/// prefix ("MO D", "Route FF"), and the direction it's signed for, if
/// `reference` is one.
fn missouri_lettered(reference: &str) -> Option<(String, u8)> {
    let r = reference.replace('-', " ");
    let mut words = r.split_whitespace();
    let (prefix, letters) = (words.next()?, words.next()?);
    let direction = match words.next().map(str::to_ascii_lowercase).as_deref() {
        None => 0,
        Some("north") => b'N',
        Some("south") => b'S',
        Some("east") => b'E',
        Some("west") => b'W',
        Some(_) => return None,
    };
    let lettered = (1..=2).contains(&letters.len()) && letters.chars().all(|c| c.is_ascii_uppercase());
    (matches!(prefix, "MO" | "Route" | "Rte") && lettered && words.next().is_none()).then(|| (letters.to_owned(), direction))
}

/// A Japanese expressway number as signs letter it ("E1", "E1A", "C4"),
/// if `reference` is one.
pub fn jp_expressway_number(reference: &str) -> Option<String> {
    let mut chars = reference.chars();
    let letter = chars.next().filter(|c| matches!(c, 'E' | 'C'))?;
    let rest: String = chars.collect();
    let digits = rest.trim_end_matches(|c: char| c.is_ascii_uppercase());
    ((1..=3).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit()) && rest.len() - digits.len() <= 1)
        .then(|| format!("{letter}{rest}"))
}

/// The cardinal direction a route is signed for when travelled on
/// `bearing` (radians clockwise from north). Interstates and US routes are
/// signed by their number's parity: even east–west, odd north–south, and
/// so are Québec's autoroutes; 0 where routes aren't signed with one.
pub fn cardinal(route: &Route, bearing: f64) -> u8 {
    if !signs_cardinal(route) {
        return 0;
    }
    let (east, north) = (bearing.sin(), bearing.cos());
    let digits: String = route.number.chars().take_while(|c| c.is_ascii_digit()).collect();
    let east_west = match (route.kind, digits.parse::<u32>()) {
        (SHIELD_INTERSTATE | SHIELD_US | SHIELD_US_BUSINESS | SHIELD_BUSINESS_LOOP | SHIELD_BUSINESS_SPUR | SHIELD_QC_AUTOROUTE, Ok(n)) => n % 2 == 0,
        _ => east.abs() > north.abs(),
    };
    if east_west {
        if east > 0.0 { b'E' } else { b'W' }
    } else if north > 0.0 {
        b'N'
    } else {
        b'S'
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(reference: &str, place: &str) -> Vec<(u8, String, u8)> {
        routes_in(reference, place).into_iter().map(|r| (r.kind, r.number, r.direction)).collect()
    }

    /// A business route's ref as ways and signs write it, banner after its
    /// number or before.
    /// Each the US route's business route, with the direction a sign gives.
    #[test]
    fn business_routes_by_ref() {
        let business = |n: &str, d: u8| (SHIELD_US_BUSINESS, n.to_owned(), d);
        for r in ["US 127 BUS", "US-127 BUS", "US 127 Business", "BUS US 127", "US BUS 127", "US 127 Bus"] {
            assert_eq!(read(r, "US-MI"), [business("127", 0)], "{r}");
        }
        assert_eq!(read("US 127 BUS North", "US-MI"), [business("127", b'N')]);
        assert_eq!(read("US 127;US 127 BUS", "US-MI"), [(SHIELD_US, "127".to_owned(), 0), business("127", 0)]);
        // An interstate's is its business loop.
        assert_eq!(read("I 96 BUS", "US-MI"), [(SHIELD_BUSINESS_LOOP, "96".to_owned(), 0)]);
        assert_eq!(read("BUS I 96", "US-MI"), [(SHIELD_BUSINESS_LOOP, "96".to_owned(), 0)]);
    }

    /// The same ref outside the US.
    /// No business route: it's the US's marker.
    /// A state's route by its ref, in Texas and in Puerto Rico, and
    /// Manitoba's "PR" there.
    /// Each state's carries its state, for its marker; Puerto Rico's "PR"
    /// is its own, not Manitoba's provincial road.
    #[test]
    fn state_routes_carry_their_state() {
        let r = |reference: &str, place: &str| routes_in(reference, place).into_iter().map(|r| (r.kind, r.number, r.county)).collect::<Vec<_>>();
        assert_eq!(r("SH 71", "US-TX"), [(SHIELD_STATE, "71".to_owned(), "TX".to_owned())]);
        assert_eq!(r("PR 22", "US-PR"), [(SHIELD_STATE, "22".to_owned(), "PR".to_owned())]);
        assert_eq!(r("PR 22", "PR"), [(SHIELD_STATE, "22".to_owned(), "PR".to_owned())]);
        assert_eq!(r("PR 220", "CA-MB"), [(SHIELD_MB_PR, "220".to_owned(), String::new())]);
        assert_eq!(r("US 59", "US-TX"), [(SHIELD_US, "59".to_owned(), String::new())]);
        assert_eq!(region_of("US-TX"), "TX");
        assert_eq!(region_of("JP"), "");
    }

    /// Ontario's refs as its ways and signs write them, there and in New
    /// York, across the river.
    /// Each its marker in Ontario; in New York, none of Ontario's.
    #[test]
    fn ontario_refs() {
        let r = |reference: &str, place: &str| routes_in(reference, place).into_iter().map(|r| (r.kind, r.number, r.county, r.direction)).collect::<Vec<_>>();
        let one = |kind: u8, n: &str, county: &str, d: u8| vec![(kind, n.to_owned(), county.to_owned(), d)];
        assert_eq!(r("401 East", "CA-ON"), one(SHIELD_ON_KINGS, "401", "", b'E'));
        assert_eq!(r("QEW;403", "CA-ON"), [(SHIELD_ON_QEW, "QEW".to_owned(), String::new(), 0), (SHIELD_ON_KINGS, "403".to_owned(), String::new(), 0)]);
        assert_eq!(r("407 ETR", "CA-ON"), one(SHIELD_ON_ETR, "407", "", 0));
        assert_eq!(r("407 Toll East", "CA-ON"), one(SHIELD_ON_TOLL, "407", "", b'E'));
        assert_eq!(r("RH 12", "CA-ON"), one(SHIELD_ON_MUNICIPAL, "12", "\tHIGHWAY", 0));
        assert_eq!(r("RR 7", "CA-ON"), one(SHIELD_ON_MUNICIPAL, "7", "\tREGION", 0));
        assert_eq!(r("Highway 537", "CA-ON"), one(SHIELD_ON_SECONDARY, "537", "", 0));
        // A bare number off the 400s could be any road's.
        assert!(r("13", "CA-ON").is_empty());
        for (reference, place) in [("407 ETR", "US-NY"), ("RR 7", "US-NY"), ("QEW", "US-NY")] {
            assert!(r(reference, place).iter().all(|x| !matches!(x.0, SHIELD_ON_ETR | SHIELD_ON_MUNICIPAL | SHIELD_ON_QEW)), "{reference} in {place}");
        }
        assert!(!signed_in(SHIELD_ON_MUNICIPAL, "US") && signed_in(SHIELD_ON_MUNICIPAL, "CA"));
    }

    /// Canada's markers in Canada, or where it isn't known; not in the US
    /// or Japan.
    #[test]
    fn provinces_by_their_prefixes() {
        let r = |reference: &str, place: &str| routes_in(reference, place).into_iter().map(|r| (r.kind, r.number, r.county)).collect::<Vec<_>>();
        let k = |reference: &str, place: &str| r(reference, place).into_iter().map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(k("NB 15;NB 126;NB 940", "CA-NB"), [SHIELD_NB_ARTERIAL, SHIELD_NB_COLLECTOR, SHIELD_NB_LOCAL]);
        assert_eq!(k("AB 2;AB 646", "CA-AB"), [SHIELD_AB_PRIMARY, SHIELD_AB_SECONDARY]);
        assert_eq!(k("NS 101;NS 4", "CA-NS"), [SHIELD_NS_100, SHIELD_NS_ROUTE]);
        assert_eq!(k("R-132", "CA-QC"), [SHIELD_QC_ROUTE]);
        assert_eq!(r("Route 90", "CA-MB"), [(SHIELD_STATE, "90".to_owned(), "MB:Winnipeg".to_owned())]);
        assert_eq!(r("NT 3", "CA-NT"), [(SHIELD_STATE, "3".to_owned(), "NT".to_owned())]);
        // Another province's prefix, or one where the place isn't known
        // (Peru's "PE 22"), is no province's marker.
        assert_eq!(k("NB 15", "CA-NS"), [SHIELD_STATE]);
        assert_eq!(k("PE 22", ""), [SHIELD_STATE]);
        assert_eq!(k("PE 22", "PE"), [SHIELD_STATE]);
    }

    #[test]
    fn canadian_markers_stay_canadian() {
        for kind in [SHIELD_TRANS_CANADA, SHIELD_SK_PRIMARY, SHIELD_NB_LOCAL, SHIELD_QC_AUTOROUTE] {
            assert!(signed_in(kind, "CA") && signed_in(kind, ""), "{}", kind as char);
            assert!(!signed_in(kind, "US") && !signed_in(kind, "JP"), "{}", kind as char);
        }
    }

    /// Mexico's refs as OSM writes them, in Nuevo León.
    /// Federal highways on the federal shield, a direct toll road's "D" on
    /// its own; a state's with its abbreviation, the State of Mexico's
    /// "EM" as its shield says it, "MEX".
    #[test]
    fn mexico_by_its_refs() {
        let r = |reference: &str, place: &str| routes_in(reference, place).into_iter().map(|r| (r.kind, r.number, r.county)).collect::<Vec<_>>();
        let route = |kind, n: &str, county: &str| (kind, n.to_owned(), county.to_owned());
        assert_eq!(r("MEX 85", "MX-NLE"), [route(SHIELD_MX_FEDERAL, "85", "")]);
        assert_eq!(r("MEX 40D", "MX-NLE"), [route(SHIELD_MX_FEDERAL_TOLL, "40", "")]);
        assert_eq!(r("MEX-57D", "MX-SLP"), [route(SHIELD_MX_FEDERAL_TOLL, "57", "")]);
        assert_eq!(r("MEX 15 D", "MX-SIN"), [route(SHIELD_MX_FEDERAL_TOLL, "15", "")]);
        assert_eq!(r("NL 1;MEX 54", "MX-NLE"), [route(SHIELD_MX_STATE, "1", "NL"), route(SHIELD_MX_FEDERAL, "54", "")]);
        assert_eq!(r("EM 5D", "MX-MEX"), [route(SHIELD_MX_STATE, "5D", "MEX")]);
        assert_eq!(r("QROO 307", "MX-ROO"), [route(SHIELD_MX_STATE, "307", "Q ROO")]);
        assert!(r("I 35", "MX-NLE").is_empty() && r("Avenida Constitución", "MX-NLE").is_empty());
        assert_eq!(region_of("MX-QUE"), "QRO");
    }

    /// The same refs in Texas.
    /// None is Mexico's: "MEX 85" there is no more than a state's ref.
    #[test]
    fn mexico_stays_in_mexico() {
        for r in routes_in("MEX 85;MEX 40D;NL 1", "US-TX") {
            assert!(!matches!(r.kind, SHIELD_MX_FEDERAL | SHIELD_MX_FEDERAL_TOLL | SHIELD_MX_STATE), "{r:?}");
        }
        assert!(!signed_in(SHIELD_MX_FEDERAL, "US") && !signed_in(SHIELD_US, "MX") && signed_in(SHIELD_MX_STATE, "MX"));
        let r = |kind| Route { kind, number: "85".into(), ..Default::default() };
        assert!(!signs_cardinal(&r(SHIELD_MX_FEDERAL)) && signs_cardinal(&r(SHIELD_US)));
    }

    /// Missouri's lettered routes, on its supplemental route sign, there
    /// alone; "MO E" is route E, not a direction.
    #[test]
    fn missouris_lettered_routes() {
        let r = |reference: &str, place: &str| routes_in(reference, place).into_iter().map(|r| (r.number, r.county, r.direction)).collect::<Vec<_>>();
        let supplemental = |n: &str, d: u8| vec![(n.to_owned(), "MO:Supplemental".to_owned(), d)];
        assert_eq!(r("MO E", "US-MO"), supplemental("E", 0));
        assert_eq!(r("MO-FF", "US-MO"), supplemental("FF", 0));
        assert_eq!(r("Route AB North", "US-MO"), supplemental("AB", b'N'));
        assert_eq!(r("MO 179", "US-MO"), [("179".to_owned(), "MO".to_owned(), 0)]);
        assert!(r("MO E", "US-KS").is_empty());
        assert!(r("Route D", "US-IL").is_empty());
    }

    /// Texas's systems by its refs' prefixes, there and elsewhere.
    /// Each its system's in Texas; in Oklahoma a state prefix of its own,
    /// or none; Puerto Rico's and Manitoba's "PR" theirs.
    #[test]
    fn texas_systems_keep_to_texas() {
        let r = |reference: &str, place: &str| routes_in(reference, place).into_iter().map(|r| (r.kind, r.number, r.county)).collect::<Vec<_>>();
        let state = |n: &str, region: &str| (SHIELD_STATE, n.to_owned(), region.to_owned());
        for (reference, region) in [("FM 1960", "TX:FM"), ("RM 620", "TX:RM"), ("Loop 12", "TX:Loop"), ("SL 12", "TX:Loop"), ("Spur 330", "TX:Spur"), ("PR 100", "TX:Park"), ("BW 8", "TX:Beltway"), ("SH 71", "TX")] {
            let n = reference.rsplit_once(' ').unwrap().1;
            assert_eq!(r(reference, "US-TX"), [state(n, region)], "{reference}");
        }
        assert_eq!(r("FM 1960", "US-OK"), [state("1960", "OK")]);
        assert!(r("Loop 12", "US-OK").is_empty() && r("Spur 330", "US-AZ").is_empty());
        assert_eq!(r("PR 100", "US-PR"), [state("100", "PR")]);
        assert_eq!(r("PR 100", "CA-MB"), [(SHIELD_MB_PR, "100".to_owned(), String::new())]);
    }

    #[test]
    fn business_routes_stay_american() {
        assert!(read("US 127 BUS", "JP-13").is_empty());
        assert!(read("US 127 BUS", "CA-ON").is_empty());
        assert!(signed_in(SHIELD_US_BUSINESS, "US") && signed_in(SHIELD_US_BUSINESS, ""));
        assert!(!signed_in(SHIELD_US_BUSINESS, "JP") && !signed_in(SHIELD_US_BUSINESS, "MX"));
    }
}
