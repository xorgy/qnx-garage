//! Route markers of the countries outside North America and Japan: how
//! each country's refs and networks name its routes, the class of marker
//! each route is signed on, and how important the class is. A route of
//! one is a [`SHIELD_COUNTRY`] whose `county` is its class, the country's
//! code and the class's ("ZA:N", "CN:S:JS"), and whose `number` is its
//! legend as the country's signs letter it ("N1", "G4001", "SH 1"'s "1").
//!
//! Each country's rules are its own: a ref is read by them only in that
//! country, and a class's marker is drawn only there
//! ([`route_signed_in`](crate::signs::route_signed_in)).

use crate::conventions::country;
use crate::signs::{Route, SHIELD_COUNTRY};

/// The country of a class ("GB:M" → "GB").
pub fn country_of(class: &str) -> &str {
    class.split([':', '\t']).next().unwrap_or("")
}

/// How important a class's routes are, 0 for a country's motorways (its
/// trunk network's) to 4 for its local roads': which shields come first
/// and which show at which zooms.
pub fn tier(class: &str) -> u8 {
    let class = class.split('\t').next().unwrap_or("");
    match class {
        "AU:M" | "CN:G" | "KR:E" | "TW:F" | "HK:R" | "MY:E" | "PH:E" | "ZA:N" | "GB:M" | "FR:A" | "DE:A" | "IT:A" | "ES:blue" => 0,
        "GB:AP" | "FR:N" | "FR:E" | "DE:B" | "DE:E" | "IT:E" | "IT:RA" | "IT:SS" | "ES:red" | "ES:E" => 1,
        "GB:A" | "FR:D" | "FR:M" | "IT:SR" | "IT:SP" | "ES:orange" => 2,
        "GB:B" | "FR:C" | "IT:SC" | "ES:green" | "ES:yellow" | "ES:brown" => 3,
        "IN:NE" | "PK:M" | "TH:M" | "VN:CT" | "AE:E" | "PL:A" | "PL:S" | "NL:A" | "BE:A" | "BE:R" | "CZ:D" | "TR:O" => 0,
        "IN:NH" | "PK:N" | "TH:N" | "VN:QL" | "BR:F" | "AR:RN" | "SA:1" | "AE:D" | "PL:N" | "PL:E" | "NL:E" | "NL:N" | "BE:E" | "BE:N" | "CZ:I" | "CZ:E" | "TR:D" | "TR:E" => 1,
        "IN:SH" | "VN:DT" | "BR:S" | "AR:RP" | "SA:3" | "PL:W" | "NL:S" | "CZ:II" | "TR:IL" => 2,
        "VN:DH" | "SA:4" => 3,
        "RU:G" | "BY:M" | "UA:M" | "MD:M" | "KZ:G" | "GE:SG" | "NO:E" | "LT:A" | "SK:D" | "HU:M" | "RO:A" => 0,
        "RU:B" | "RU:E" | "BY:R" | "BY:E" | "UA:N" | "UA:E" | "MD:R" | "MD:E" | "KZ:B" | "KZ:E" | "GE:S" | "GE:E" | "AZ:M" | "AZ:E" | "MN:T" | "NO:R" | "FI:V" | "FI:E" | "EE:P"
        | "EE:E" | "LV:A" | "LV:E" | "LT:E" | "SK:I" | "SK:E" | "HU:F" | "HU:E" | "RO:DN" | "RO:E" => 1,
        "UA:R" | "GE:Sh" | "AZ:R" | "MN:O" | "NO:F" | "FI:K" | "EE:T" | "LV:P" | "LT:K" | "SK:II" | "RO:DJ" => 2,
        "BY:N" | "UA:T" | "MD:G" | "FI:S" | "EE:K" | "LT:R" | "RO:DC" => 3,
        "AU:A" | "AU:NH" | "AU:NR" | "AU:MR" | "NZ:SH" | "CN:GR" | "KR:N" | "TW:E" | "TW:P" | "MY:F" | "PH:N1" | "ID:N" | "ZA:R2" => 1,
        "AU:B" | "AU:S" | "AU:VIC:S" | "CN:SR" | "KR:L" | "MY:S" | "PH:N2" | "ID:P" | "ZA:R3" => 2,
        c if c.starts_with("CN:S:") => 1,
        "AU:C" | "NZ:UR" | "CN:X" | "TW:C" | "PH:N3" | "ZA:M" | "KR:C" | "ID:K" => 3,
        _ => 4,
    }
}

/// Whether routes of a class are signed with the way they head: Korea's
/// expressways (서W, 동E…), China's and Taiwan's (东/西, 東 EAST…).
pub fn cardinal(class: &str) -> bool {
    matches!(class.split('\t').next().unwrap_or(""), "KR:E" | "CN:G" | "TW:F" | "TW:E" | "TW:P") || class.starts_with("CN:S:")
}

/// The countries whose routes this module reads.
pub const KNOWN: [&str; 45] = [
    "AU", "NZ", "ZA", "MY", "PH", "CN", "HK", "TW", "KR", "ID", "GB", "FR", "DE", "IT", "ES", "IN", "PK", "TH", "VN", "BR", "AR", "SA", "AE", "PL", "NL", "BE", "CZ", "TR",
    "RU", "BY", "UA", "MD", "KZ", "GE", "AZ", "MN", "KP", "NO", "FI", "EE", "LV", "LT", "SK", "HU", "RO",
];

fn route(class: &str, number: &str) -> Route {
    Route { kind: SHIELD_COUNTRY, number: number.to_owned(), county: class.to_owned(), direction: 0 }
}

/// A ref's letters and digits, as "M31" splits into ("M", "31", "").
fn split(r: &str) -> (&str, &str, &str) {
    let letters = r.find(|c: char| c.is_ascii_digit()).unwrap_or(r.len());
    let digits = r[letters..].find(|c: char| !c.is_ascii_digit()).map_or(r.len(), |d| letters + d);
    (&r[..letters], &r[letters..digits], &r[digits..])
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// A ref with its Cyrillic letters that have Latin lookalikes written as
/// those ("М-11" as "M-11", "КАZ01" as "KAZ01"): how the countries that
/// letter Cyrillic refs mix them in OSM, and how their markers' letters
/// look.
fn lookalike(r: &str) -> String {
    r.chars()
        .map(|c| match c {
            'А' => 'A',
            'В' => 'B',
            'Е' => 'E',
            'К' => 'K',
            'М' => 'M',
            'Н' => 'H',
            'О' => 'O',
            'Р' => 'P',
            'С' => 'C',
            'Т' => 'T',
            'Х' => 'X',
            'І' => 'I',
            c => c,
        })
        .collect()
}

/// A route of a country lettering Cyrillic refs, by its letter and number
/// as `classes` give them: ("M", "RU:B"), its number at most `digits_max`
/// long. `hyphen`: the marker letters the two apart ("M-1").
fn cyrillic(r: &str, classes: &[(&str, &str)], hyphen: bool, digits_max: usize) -> Option<Route> {
    let l = lookalike(r).replace([' ', '-'], "");
    let (letter, n, rest) = split(&l);
    if !digits(n) || n.len() > digits_max || !rest.is_empty() {
        return None;
    }
    let class = classes.iter().find(|c| c.0 == letter)?.1;
    Some(route(class, &if hyphen { format!("{letter}-{n}") } else { format!("{letter}{n}") }))
}

/// A Russian federal route ("М-11", "Р-255", "А-108"), lettered as its
/// markers are, letter and number together ("М11"): blue, green on a
/// motorway (`refine`). Regional refs ("03К-001") aren't signed.
fn russia(r: &str) -> Option<Route> {
    cyrillic(r, &[("M", "RU:B"), ("P", "RU:B"), ("A", "RU:B")], false, 3)
}

/// A Belarusian route ("М1", "Р23", "Н9031", OSM's without the hyphen its
/// markers letter): republican М and Р on red, local Н on white.
fn belarus(r: &str) -> Option<Route> {
    cyrillic(r, &[("M", "BY:M"), ("P", "BY:R"), ("H", "BY:N")], true, 4)
}

/// A Ukrainian route ("М-06", "Н-08", "Р-84", "Т-04-12"), as its markers
/// letter them: international and national roads on red, regional and
/// territorial ones on blue. Branches ("Н-08-01") and local roads aren't
/// signed on markers.
fn ukraine(r: &str) -> Option<Route> {
    let l = lookalike(r).replace(' ', "");
    let parts: Vec<&str> = l.split('-').collect();
    let two = |p: &str| p.len() == 2 && digits(p);
    match parts.as_slice() {
        [letter, n] if two(n) => {
            let class = match *letter {
                "M" => "UA:M",
                "H" => "UA:N",
                "P" => "UA:R",
                _ => return None,
            };
            Some(route(class, &l))
        }
        ["T", a, b] if two(a) && two(b) => Some(route("UA:T", &l)),
        _ => None,
    }
}

/// A Moldovan route ("M5", "R6", "G91", a branch "M3.1"), as signed.
fn moldova(r: &str) -> Option<Route> {
    let r = r.trim();
    let (main, branch) = r.split_once('.').unwrap_or((r, ""));
    let (letter, n, rest) = split(main);
    if !digits(n) || !rest.is_empty() || !(branch.is_empty() || digits(branch)) {
        return None;
    }
    let class = match letter {
        "M" => "MD:M",
        "R" => "MD:R",
        "G" => "MD:G",
        _ => return None,
    };
    Some(route(class, r))
}

/// A Kazakh route: the 2024 numbering ("KAZ06", "KZ05-09") and the older
/// one ("М-36", "А-2", "Р-160"), as written; blue, green on a motorway.
/// Oblast and district roads ("КС-8") aren't signed on markers.
fn kazakhstan(r: &str) -> Option<Route> {
    let l = lookalike(r).replace(' ', "");
    if let Some(n) = l.strip_prefix("KAZ")
        && digits(n)
        && n.len() == 2
    {
        return Some(route("KZ:B", &l));
    }
    if let Some((a, b)) = l.strip_prefix("KZ").and_then(|x| x.split_once('-'))
        && digits(a)
        && digits(b)
        && a.len() == 2
    {
        return Some(route("KZ:B", &l));
    }
    let joined = l.replace('-', "");
    let (letter, n, rest) = split(&joined);
    (digits(n) && rest.is_empty() && n.len() <= 3 && matches!(letter, "M" | "A" | "P")).then(|| route("KZ:B", &format!("{letter}-{n}")))
}

/// A Georgian route ("ს 1", "შ 32"), its letter and number together as
/// signed: international and national (ს) roads blue, green on a
/// motorway; secondary (შ) roads blue.
fn georgia(r: &str) -> Option<Route> {
    let joined: String = r.chars().filter(|c| !matches!(c, ' ' | '-')).collect();
    let n = joined.trim_start_matches(['ს', 'შ']);
    if !digits(n) || n.len() > 3 {
        return None;
    }
    match joined.chars().next()? {
        'ს' => Some(route("GE:S", &joined)),
        'შ' => Some(route("GE:Sh", &joined)),
        _ => None,
    }
}

/// An Azerbaijani route ("M6", "R 28"), its letter and number apart as
/// signed ("M-6"). Its local roads ("Y01-02") aren't signed on markers.
fn azerbaijan(r: &str) -> Option<Route> {
    let joined = r.replace([' ', '-'], "");
    let (letter, n, rest) = split(&joined);
    if !digits(n) || !rest.is_empty() || n.len() > 3 {
        return None;
    }
    match letter {
        "M" => Some(route("AZ:M", &format!("M-{n}"))),
        "R" => Some(route("AZ:R", &format!("R-{n}"))),
        _ => None,
    }
}

/// A Mongolian route ("A0501", "A14", in either script), as signed: blue,
/// green on a trunk road (`refine`).
fn mongolia(r: &str) -> Option<Route> {
    let l = lookalike(r).replace(' ', "");
    let n = l.strip_prefix('A')?;
    (digits(n) && matches!(n.len(), 2 | 4)).then(|| route("MN:O", &l))
}

/// A route of a country whose refs are bare numbers, by `ranges` of
/// digits' counts or values: ("FI:V", 1, 39).
fn numbered(r: &str, ranges: &[(&str, u32, u32)]) -> Option<Route> {
    let r = r.trim();
    if !digits(r) || r.starts_with('0') {
        return None;
    }
    let v: u32 = r.parse().ok()?;
    let class = ranges.iter().find(|c| (c.1..=c.2).contains(&v))?.0;
    Some(route(class, r))
}

/// A Latvian or Lithuanian route by its letter ("A12", "P28"), lettered
/// as the country's markers are (Latvia's "A 12", Lithuania's "A1").
fn baltic(r: &str, classes: &[(&str, &str)], space: bool) -> Option<Route> {
    let joined = r.replace(' ', "");
    let (letter, n, rest) = split(&joined);
    if !digits(n) || !rest.is_empty() || n.len() > 3 {
        return None;
    }
    let class = classes.iter().find(|c| c.0 == letter)?.1;
    Some(route(class, &if space { format!("{letter} {n}") } else { format!("{letter}{n}") }))
}

/// A Slovak route: motorways and expressways by their letters ("D1",
/// "R1a"), class I and II roads by one or two digits and by three; class
/// III roads aren't signed.
fn slovakia(r: &str) -> Option<Route> {
    let r = r.trim();
    let (letter, n, rest) = split(r);
    if !digits(n) {
        return None;
    }
    match (letter, n.len()) {
        ("D" | "R", 1..=2) if rest.len() <= 1 => Some(route("SK:D", r)),
        ("", 1..=2) if rest.is_empty() => Some(route("SK:I", n)),
        ("", 3) if rest.is_empty() => Some(route("SK:II", n)),
        _ => None,
    }
}

/// A Hungarian route: motorways and expressways "M1", main roads by one
/// to three digits; connecting and access roads (four and five) aren't
/// signed.
fn hungary(r: &str) -> Option<Route> {
    let r = r.trim();
    let (letter, n, rest) = split(r);
    if !digits(n) || !rest.is_empty() {
        return None;
    }
    match (letter, n.len()) {
        ("M", 1..=2) => Some(route("HU:M", r)),
        ("", 1..=3) => Some(route("HU:F", n)),
        _ => None,
    }
}

/// A Romanian route ("A1", "DN1", "DN2A", "DJ107", "DC86"): its national,
/// county and communal roads on their shields by number alone.
fn romania(r: &str) -> Option<Route> {
    let joined = r.replace([' ', '-'], "");
    let (letter, n, rest) = split(&joined);
    if !digits(n) || rest.len() > 1 || !rest.chars().all(|c| c.is_ascii_uppercase()) {
        return None;
    }
    match letter {
        "A" if rest.is_empty() => Some(route("RO:A", &joined)),
        "DN" => Some(route("RO:DN", &format!("{n}{rest}"))),
        "DJ" => Some(route("RO:DJ", &format!("{n}{rest}"))),
        "DC" => Some(route("RO:DC", &format!("{n}{rest}"))),
        _ => None,
    }
}

/// The one-character abbreviation of a Chinese province, as its
/// expressways' band ("苏高速") and its plates letter it, by its ISO
/// 3166-2 letters ("JS").
pub fn cn_province(code: &str) -> Option<&'static str> {
    Some(match code {
        "BJ" => "京",
        "TJ" => "津",
        "HE" => "冀",
        "SX" => "晋",
        "NM" => "蒙",
        "LN" => "辽",
        "JL" => "吉",
        "HL" => "黑",
        "SH" => "沪",
        "JS" => "苏",
        "ZJ" => "浙",
        "AH" => "皖",
        "FJ" => "闽",
        "JX" => "赣",
        "SD" => "鲁",
        "HA" => "豫",
        "HB" => "鄂",
        "HN" => "湘",
        "GD" => "粤",
        "GX" => "桂",
        "HI" => "琼",
        "CQ" => "渝",
        "SC" => "川",
        "GZ" => "贵",
        "YN" => "云",
        "XZ" => "藏",
        "SN" => "陕",
        "GS" => "甘",
        "QH" => "青",
        "NX" => "宁",
        "XJ" => "新",
        _ => return None,
    })
}

/// A Chinese route by its ref ("G15", "G4001", "S20", "G105", "S203",
/// "X008"): 1, 2 or 4 digits an expressway, 3 a road; a province's
/// expressway with its province (`province`, "JS"), for its band.
fn china(r: &str, province: &str) -> Option<Route> {
    let (letter, n, rest) = split(r);
    if !rest.is_empty() || !digits(n) {
        return None;
    }
    let expressway = matches!(n.len(), 1 | 2 | 4);
    Some(match (letter, expressway) {
        ("G", true) => route("CN:G", r),
        ("S", true) => {
            let band = cn_province(province).map_or(String::new(), |p| format!("\t{p}高速"));
            route(&format!("CN:S:{province}{band}"), r)
        }
        ("G", false) => route("CN:GR", r),
        ("S", false) => route("CN:SR", r),
        ("X" | "Y", false) => route("CN:X", r),
        _ => return None,
    })
}

/// A European route's number, as its country letters it: "E 45" in
/// France, Germany and Italy, "E-5" in Spain (whose refs pad it, "E 05").
pub fn european(reference: &str, country: &str) -> Option<Route> {
    let r = lookalike(reference.trim()).replace(['-', ' '], "");
    let n = r.strip_prefix('E')?;
    if !digits(n) || n.len() > 3 {
        return None;
    }
    // The three-digit numbers of the routes east of Europe (E 002) keep
    // their zeros.
    let padded = n;
    let n = n.trim_start_matches('0');
    match country {
        "RU" | "MD" | "GE" | "LT" | "SK" => Some(route(&format!("{country}:E"), &format!("E{n}"))),
        "AZ" => Some(route("AZ:E", &format!("E-{padded}"))),
        "KZ" => Some(route("KZ:E", &format!("E {padded}"))),
        "BY" | "UA" | "NO" | "FI" | "EE" | "LV" | "HU" | "RO" => Some(route(&format!("{country}:E"), &format!("E {n}"))),
        "ES" => Some(route("ES:E", &format!("E-{n}"))),
        "TR" => Some(route("TR:E", &format!("E-{n}"))),
        "BE" => Some(route("BE:E", &format!("E{n}"))),
        "FR" | "DE" | "IT" | "PL" | "NL" | "CZ" => Some(route(&format!("{country}:E"), &format!("E {n}"))),
        _ => None,
    }
}

/// A British route by its ref ("M6", "A38", "A1(M)", "B1234"): a
/// motorway's, or an A road's motorway stretch, on blue; other A and B
/// roads on white (as primary routes, `refine`, on green).
fn britain(r: &str) -> Option<Route> {
    let (letter, n, rest) = split(r);
    if !digits(n) || n.len() > 4 || !(rest.is_empty() || rest == "(M)") {
        return None;
    }
    match letter {
        "M" if rest.is_empty() => Some(route("GB:M", r)),
        "A" if rest == "(M)" => Some(route("GB:M", r)),
        "A" => Some(route("GB:A", r)),
        "B" if rest.is_empty() => Some(route("GB:B", r)),
        _ => None,
    }
}

/// A French route ("A 6", "N 7", "D 906", "M 19", "C 6"), its suffix
/// lowercase as signed ("A 6b").
fn france(r: &str) -> Option<Route> {
    let joined = r.replace(' ', "");
    let (letter, n, rest) = split(&joined);
    if !digits(n) || n.len() > 4 || rest.len() > 1 {
        return None;
    }
    let class = match letter {
        "A" => "FR:A",
        "N" => "FR:N",
        "D" => "FR:D",
        "M" => "FR:M",
        "C" | "R" => "FR:C",
        "E" => return european(r, "FR"),
        _ => return None,
    };
    Some(route(class, &format!("{letter} {n}{}", rest.to_lowercase())))
}

/// A German Autobahn or Bundesstraße ("A 7", "B 27a"), on its marker by
/// number alone; Landes- and Kreisstraßen aren't signed.
fn germany(r: &str) -> Option<Route> {
    let joined = r.replace(' ', "");
    let (letter, n, rest) = split(&joined);
    if !digits(n) || n.len() > 3 || rest.len() > 1 {
        return None;
    }
    match letter {
        "A" if rest.is_empty() => Some(route("DE:A", n)),
        "B" => Some(route("DE:B", &format!("{n}{rest}"))),
        "E" => european(r, "DE"),
        _ => None,
    }
}

/// An Italian route ("A14", "SS16", "SS45bis", "SR11", "SP37", "RA6"), as
/// its markers letter them: "A 14", "SS 16", "SP37".
fn italy(r: &str) -> Option<Route> {
    let (letter, n, rest) = split(r);
    if !digits(n) || n.len() > 3 {
        return None;
    }
    let (class, sep) = match letter {
        "A" => ("IT:A", " "),
        "SS" => ("IT:SS", " "),
        "SR" => ("IT:SR", " "),
        "SP" => ("IT:SP", ""),
        "SC" => ("IT:SC", " "),
        "RA" => ("IT:RA", " "),
        "E" => return european(r, "IT"),
        _ => return None,
    };
    // A branch's suffix ("bis", "dir") isn't lettered on the marker.
    let _ = rest;
    Some(route(class, &format!("{letter}{sep}{n}")))
}

/// A Spanish route ("A-7", "AP-7", "N-340", "N-VI", "C-31", "EX-100"),
/// its box's colour by its kind: the state's motorways blue, its roads
/// red, a community's by its level (`refine` takes a way's own colour,
/// and its motorways blue). Catalonia's basic network (C-xx) red, its
/// comarcal roads green, its local ones yellow.
fn spain(r: &str, region: &str) -> Option<Route> {
    let (letter, rest) = r.trim().split_once('-')?;
    if letter.is_empty() || letter.len() > 4 || !letter.chars().all(|c| c.is_ascii_uppercase()) || rest.is_empty() {
        return None;
    }
    let roman = rest.chars().all(|c| matches!(c, 'I' | 'V' | 'X'));
    let (_, n, suffix) = split(rest);
    if !roman && (!digits(n) || suffix.len() > 1 || !rest.starts_with(|c: char| c.is_ascii_digit())) {
        return None;
    }
    let number: u32 = n.parse().unwrap_or(0);
    let class = match letter {
        "E" => return european(r, "ES"),
        "AP" | "AG" => "ES:blue",
        // The state's autovías by one or two digits (A-4); Andalusia's
        // and Álava's A- roads have more.
        "A" if roman || n.len() <= 2 => "ES:blue",
        "N" => "ES:red",
        "C" if region == "CT" && n.len() <= 2 => "ES:red",
        "C" if region == "CT" => "ES:green",
        _ if region == "CT" => "ES:yellow",
        _ if number < 1000 && n.len() <= 3 => "ES:orange",
        _ => "ES:yellow",
    };
    Some(route(class, r.trim()))
}

/// An Indian route ("NH44", "NH 344P", "NE-4", "SH 12"), its class's
/// letters over its number on the marker.
fn india(r: &str) -> Option<Route> {
    let joined = r.replace([' ', '-'], "");
    let (letter, n, rest) = split(&joined);
    if !digits(n) || n.len() > 3 || rest.len() > 1 {
        return None;
    }
    let class = match letter {
        "NH" => "IN:NH",
        "NE" => "IN:NE",
        "SH" => "IN:SH",
        _ => return None,
    };
    Some(route(class, &joined))
}

/// A Vietnamese route ("QL.1A", "CT.01", "ĐT.741", "DT.741", "ĐH.23"), as
/// its plates letter it.
fn vietnam(r: &str) -> Option<Route> {
    let (letters, rest) = r.split_once('.').or_else(|| r.split_once(' '))?;
    let (_, n, suffix) = split(rest.trim());
    if !digits(n) || suffix.len() > 2 || !rest.trim().starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let (class, letters) = match letters.trim() {
        "QL" => ("VN:QL", "QL"),
        "CT" => ("VN:CT", "CT"),
        "ĐT" | "DT" => ("VN:DT", "ĐT"),
        "ĐH" | "DH" => ("VN:DH", "ĐH"),
        _ => return None,
    };
    Some(route(class, &format!("{letters}.{}", rest.trim())))
}

/// A Brazilian route ("BR-116", "SP-348"): a federal one on its shield
/// under the state's abbreviation (`state`, "SP"), a state's on its
/// pentagon under the state's.
fn brazil(r: &str, state: &str) -> Option<Route> {
    let (letters, n) = r.trim().split_once(['-', ' '])?;
    let (_, d, rest) = split(n.trim());
    if !digits(d) || !rest.is_empty() || !letters.chars().all(|c| c.is_ascii_uppercase()) {
        return None;
    }
    match letters {
        "BR" => Some(route(&format!("BR:F\t{state}"), &format!("BR {d}"))),
        l if l.len() == 2 || (l.len() == 3 && l.ends_with(|c: char| c.is_ascii_uppercase())) => Some(route(&format!("BR:S\t{}", &l[..2]), d)),
        _ => None,
    }
}

/// A Polish route: motorways "A4", expressways "S7", national roads by
/// number to 99, voivodeship roads by three digits.
fn poland(r: &str) -> Option<Route> {
    let (letter, n, rest) = split(r.trim());
    if !digits(n) || !rest.is_empty() {
        return None;
    }
    Some(match (letter, n.len()) {
        ("A", 1..=2) => route("PL:A", r.trim()),
        ("S", 1..=2) => route("PL:S", r.trim()),
        ("", 1..=2) => route("PL:N", n),
        ("", 3) => route("PL:W", n),
        _ => return None,
    })
}

/// A Turkish route: motorways "O-4", state roads "D-400" (OSM's "D400",
/// "D010" normalized to it), provincial roads "06-80".
fn turkey(r: &str) -> Option<Route> {
    let r = r.trim();
    if let Some((a, b)) = r.split_once('-')
        && digits(a)
        && digits(b)
    {
        return Some(route("TR:IL", r));
    }
    let joined = r.replace('-', "");
    let (letter, n, rest) = split(&joined);
    if !digits(n) || !rest.is_empty() {
        return None;
    }
    match letter {
        "O" => Some(route("TR:O", &format!("O-{}", n.trim_start_matches('0')))),
        "D" => Some(route("TR:D", &format!("D-{n:0>3}"))),
        "E" => Some(route("TR:E", &format!("E-{}", n.trim_start_matches('0')))),
        _ => None,
    }
}

/// Routes spelled out in a ref, for a country this module knows: Some,
/// though there may be none; None for one it doesn't. `place` is the
/// jurisdiction's ISO 3166 code ("ZA-GP", "CN-JS").
pub fn routes(reference: &str, place: &str) -> Option<Vec<Route>> {
    let country = country(place);
    let region = place.split_once('-').map_or("", |p| p.1);
    let one = |r: &str| -> Option<Route> {
        let r = r.trim();
        let (letter, n, rest) = split(r);
        // A European route, where it's in a way's own ref.
        if r.starts_with('E')
            && let Some(e) = european(r, country)
        {
            return Some(e);
        }
        match country {
            // Australia's alphanumeric routes; its shields' bare numbers
            // are known only by their networks.
            "AU" if digits(n) && n.len() <= 3 && rest.is_empty() => match letter {
                "M" => Some(route("AU:M", r)),
                "A" => Some(route("AU:A", r)),
                "B" => Some(route("AU:B", r)),
                "C" | "D" => Some(route("AU:C", r)),
                _ => None,
            },
            // New Zealand's state highways ("SH 1", "SH1", "SH 1B"), on
            // the shield by their numbers alone.
            "NZ" => {
                let n = r.strip_prefix("SH")?.trim();
                let (_, d, suffix) = split(n);
                (digits(d) && suffix.len() <= 1 && n.starts_with(|c: char| c.is_ascii_digit())).then(|| route("NZ:SH", n))
            }
            // South Africa's by their letters and number ranges: national
            // N on the pentagon, provincial R (two digits) on the diamond,
            // regional R (three) on the rectangle, metropolitan M on the
            // upright one. Its unsigned provincial road numbers (D, P, L…)
            // aren't markers.
            "ZA" if digits(n) && rest.is_empty() => match (letter, n.len()) {
                ("N", 1 | 2) => Some(route("ZA:N", r)),
                ("R", 2) => Some(route("ZA:R2", r)),
                ("R", 3) => Some(route("ZA:R3", r)),
                ("M", 1..=3) => Some(route("ZA:M", r)),
                _ => None,
            },
            // Malaysia's one yellow hexagon: federal routes by number,
            // states' by their letter ("A13", "SA51"), expressways "E1".
            "MY" if digits(n) && n.len() <= 4 && rest.len() <= 1 => match letter {
                "" => Some(route("MY:F", r)),
                "E" => Some(route("MY:E", r)),
                l if (1..=2).contains(&l.len()) && l.chars().all(|c| c.is_ascii_uppercase()) && l != "AH" => Some(route("MY:S", r)),
                _ => None,
            },
            // The Philippines': national routes by number on the white
            // shield (its primaries under 50, secondaries under 100),
            // expressways "E1" on the yellow.
            "PH" if digits(n) && n.len() <= 3 && rest.is_empty() => match letter {
                "" | "N" => {
                    let v: u32 = n.parse().ok()?;
                    Some(route(if v < 50 { "PH:N1" } else if v < 100 { "PH:N2" } else { "PH:N3" }, n))
                }
                "E" => Some(route("PH:E", r)),
                _ => None,
            },
            "CN" => china(r, region),
            "GB" => britain(r),
            "FR" => france(r),
            "DE" => germany(r),
            "IT" => italy(r),
            "ES" => spain(r, region),
            "IN" => india(r),
            // Pakistan's motorways and national highways ("M-2", "N-5").
            "PK" => {
                let joined = r.replace('-', "");
                let (letter, n, rest) = split(&joined);
                (digits(n) && rest.is_empty() && matches!(letter, "M" | "N")).then(|| route(&format!("PK:{letter}"), &format!("{letter}-{n}")))
            }
            // Thailand's highways by number (its motorways, `refine`, by
            // their roads).
            "TH" if letter.is_empty() && digits(n) && n.len() <= 4 && rest.is_empty() => Some(route("TH:N", n)),
            "VN" => vietnam(r),
            "BR" => brazil(r, region),
            // Argentina's national and provincial routes ("RN40", "RP 2"),
            // on their markers by number.
            "AR" => {
                let joined = r.replace(' ', "");
                let (letter, n, rest) = split(&joined);
                (digits(n) && rest.len() <= 1).then_some(()).and_then(|_| match letter {
                    "RN" => Some(route("AR:RN", &format!("{n}{rest}"))),
                    "RP" => Some(route("AR:RP", &format!("{n}{rest}"))),
                    _ => None,
                })
            }
            // Saudi Arabia's by their numbers' length: national (one or two
            // digits), arterial (three), collector (four).
            "SA" if letter.is_empty() && digits(n) && rest.is_empty() => match n.len() {
                1 | 2 => Some(route("SA:1", n)),
                3 => Some(route("SA:3", n)),
                4 => Some(route("SA:4", n)),
                _ => None,
            },
            // The Emirates' federal routes ("E11"), Dubai's ("D89").
            "AE" if digits(n) && rest.is_empty() => match letter {
                "E" => Some(route("AE:E", r)),
                "D" if region == "DU" => Some(route("AE:D", r)),
                _ => None,
            },
            "PL" => poland(r),
            // The Netherlands': motorways "A44", N roads "N201", city routes
            // "s101" as signed.
            "NL" if digits(n) && rest.is_empty() => match letter {
                "A" => Some(route("NL:A", r)),
                "N" => Some(route("NL:N", r)),
                "S" | "s" => Some(route("NL:S", &format!("s{n}"))),
                _ => None,
            },
            // Belgium's, under its 2024 code: motorways "A54", rings "R0",
            // N roads "N 3".
            "BE" if digits(n) && rest.is_empty() => match letter {
                "A" => Some(route("BE:A", r)),
                "R" => Some(route("BE:R", r)),
                "N" => Some(route("BE:N", &format!("N {n}"))),
                _ => None,
            },
            // Czechia's motorways by number ("D1" signed "1"), its class I
            // and II roads by one or two digits and by three; class III
            // roads aren't signed.
            "CZ" if digits(n) && rest.is_empty() => match (letter, n.len()) {
                ("D", _) => Some(route("CZ:D", n)),
                ("", 1..=2) => Some(route("CZ:I", n)),
                ("", 3) => Some(route("CZ:II", n)),
                _ => None,
            },
            "TR" => turkey(r),
            "RU" => russia(r),
            "BY" => belarus(r),
            "UA" => ukraine(r),
            "MD" => moldova(r),
            "KZ" => kazakhstan(r),
            "GE" => georgia(r),
            "AZ" => azerbaijan(r),
            "MN" => mongolia(r),
            // Norway's national and county roads, both bare numbers: a
            // trunk road's a national one (`refine`); four-digit county
            // roads aren't signed.
            "NO" => numbered(r, &[("NO:F", 1, 999)]),
            "FI" => numbered(r, &[("FI:V", 1, 39), ("FI:K", 40, 99), ("FI:S", 100, 999), ("FI:Y", 1000, 9999)]),
            "EE" => numbered(r, &[("EE:P", 1, 11), ("EE:T", 12, 99), ("EE:K", 100, 99999)]),
            "LV" => baltic(r, &[("A", "LV:A"), ("P", "LV:P")], true),
            "LT" => baltic(r, &[("A", "LT:A")], false).or_else(|| numbered(r, &[("LT:K", 100, 999), ("LT:R", 1000, 9999)])),
            "SK" => slovakia(r),
            "HU" => hungary(r),
            "RO" => romania(r),
            // North Korea signs its roads by name alone.
            "KP" => None,
            // Hong Kong's ten numbered routes.
            "HK" if letter.is_empty() && rest.is_empty() && (1..=10).contains(&n.parse::<u32>().ok()?) => Some(route("HK:R", n)),
            // Korea's and Taiwan's numbers are bare: their kind is their
            // network's.
            _ => None,
        }
    };
    if !KNOWN.contains(&country) {
        return None;
    }
    // Asian highways aren't signed on China's guide signs, nor on these
    // markers elsewhere; a ref listing one ("G1;AH1") has it in error.
    Some(reference.split(';').map(str::trim).filter(|r| !r.starts_with("AH")).filter_map(one).collect())
}

/// A way's routes refined by its own tags, `tag` giving them: a British
/// A road that's a primary route (a trunk, as Britain maps them) on green;
/// a German Autobahn's ref only on an Autobahn (Bavaria's county roads
/// take their counties' letters, Augsburg's an "A"); a Spanish route's box
/// in the colour the way gives it, and on any motorway, blue.
pub fn refine<'a>(routes: &mut Vec<Route>, tag: impl Fn(&str) -> Option<&'a str>) {
    let highway = tag("highway").unwrap_or("");
    let motorway = matches!(highway, "motorway" | "motorway_link");
    let trunk = matches!(highway, "trunk" | "trunk_link");
    routes.retain(|r| r.county != "DE:A" || motorway || trunk);
    let colour = tag("ref:colour").map(str::to_ascii_lowercase);
    for r in routes.iter_mut() {
        match r.county.as_str() {
            "GB:A" | "GB:B" if trunk => r.county = "GB:AP".into(),
            "RU:B" if motorway => r.county = "RU:G".into(),
            "KZ:B" if motorway => r.county = "KZ:G".into(),
            "GE:S" if motorway => r.county = "GE:SG".into(),
            "MN:O" if motorway || trunk => r.county = "MN:T".into(),
            "NO:F" if (motorway || trunk) && r.number.len() <= 3 => r.county = "NO:R".into(),
            "TH:N" if motorway => r.county = "TH:M".into(),
            c if c.starts_with("ES:") && c != "ES:E" => {
                let named = match colour.as_deref() {
                    Some("blue" | "azul") => Some("ES:blue"),
                    Some("red" | "rojo") => Some("ES:red"),
                    Some("orange" | "naranja") => Some("ES:orange"),
                    Some("green" | "verde") => Some("ES:green"),
                    Some("yellow" | "amarillo") => Some("ES:yellow"),
                    Some("brown" | "marrón") => Some("ES:brown"),
                    _ => None,
                };
                if let Some(c) = if motorway { Some("ES:blue") } else { named } {
                    r.county = c.into();
                }
            }
            _ => {}
        }
    }
}

/// The European routes in a way's `int_ref`, where its country signs
/// them.
pub fn int_routes(reference: &str, place: &str) -> Vec<Route> {
    let country = country(place);
    reference.split(';').filter_map(|r| european(r, country)).collect()
}

/// A route by its relation's (or way's) network and ref, for a country
/// this module knows.
pub fn from_network(network: &str, reference: &str) -> Option<Route> {
    let parts: Vec<&str> = network.split(':').collect();
    let r = reference.trim();
    let (letter, n, rest) = split(r);
    let bare = letter.is_empty() && digits(n);
    match parts.as_slice() {
        ["AU", ..] => {
            // An alphanumeric route by its ref, wherever its network; a
            // shield's by its network's last part.
            if let Some(Some(v)) = routes(r, "AU").map(|v| v.into_iter().next()) {
                return Some(v);
            }
            if !bare {
                return None;
            }
            match parts.as_slice() {
                [_, _, "NH"] => Some(route("AU:NH", r)),
                [_, _, "NR" | "ALT_NR"] => Some(route("AU:NR", r)),
                [_, "VIC", "S"] => Some(route("AU:VIC:S", r)),
                [_, _, "S"] => Some(route("AU:S", r)),
                [_, _, "MR"] => Some(route("AU:MR", r)),
                _ => None,
            }
        }
        ["NZ", "SH"] if digits(n) && letter.is_empty() && rest.len() <= 1 => Some(route("NZ:SH", r)),
        ["NZ", "UR"] if bare => Some(route("NZ:UR", r)),
        ["za" | "ZA", ..] => routes(r, "ZA").and_then(|v| v.into_iter().next()),
        ["ID", "national"] if bare => Some(route("ID:N", r)),
        ["MY", ..] | ["my", ..] => routes(r, "MY").and_then(|v| v.into_iter().next()),
        ["PH", "N"] | ["ph", "nhn"] if bare => routes(r, "PH").and_then(|v| v.into_iter().next()),
        ["PH", "E"] => routes(if letter == "E" { r.to_owned() } else { format!("E{r}") }.as_str(), "PH").and_then(|v| v.into_iter().next()),
        ["CN", "expressway"] => china(&format!("G{}", r.trim_start_matches('G')), "").filter(|x| x.county == "CN:G"),
        ["CN", "national"] => china(&format!("G{}", r.trim_start_matches('G')), "").filter(|x| x.county == "CN:GR"),
        ["CN", province, "expressway"] => china(&format!("S{}", r.trim_start_matches('S')), province),
        ["CN", province] if province.len() == 2 => china(&format!("S{}", r.trim_start_matches('S')), province).filter(|x| x.county == "CN:SR"),
        ["CN", .., "county" | "township"] => china(r, "").filter(|x| x.county == "CN:X"),
        ["HK"] => routes(r, "HK").and_then(|v| v.into_iter().next()),
        ["GB", ..] => britain(r),
        ["FR", ..] => france(r),
        ["BAB"] | ["DE", ..] => germany(r).or_else(|| digits(r).then(|| route(if parts == ["BAB"] { "DE:A" } else { "DE:B" }, r))).filter(|_| parts != ["DE"] || !digits(r)),
        ["IT", ..] => italy(r),
        ["ES", ..] => spain(r, ""),
        ["IN", "NH", ..] if bare => india(&format!("NH{r}")),
        ["IN", "SH", ..] if bare => india(&format!("SH{r}")),
        ["IN", ..] => india(r),
        ["PK", ..] => routes(r, "PK").and_then(|v| v.into_iter().next()),
        ["TH", "motorway"] if bare => Some(route("TH:M", r)),
        ["TH", "national"] if bare => Some(route("TH:N", r)),
        ["VN", ..] => vietnam(r),
        ["BR"] => brazil(&format!("BR-{}", r.trim_start_matches("BR-")), ""),
        ["BR", state] if state.len() == 2 => brazil(&format!("{state}-{}", r.trim_start_matches(&format!("{state}-"))), ""),
        ["AR", "national"] if bare => Some(route("AR:RN", r)),
        ["AR", "provincial", ..] if bare => Some(route("AR:RP", r)),
        ["SA", "national"] => routes(r, "SA").and_then(|v| v.into_iter().next()),
        ["pl", "national"] | ["PL", "national"] if bare => poland(r),
        ["pl", "regional"] | ["PL", "regional"] if bare => poland(r),
        ["NL", "A"] => routes(&format!("A{}", r.trim_start_matches('A')), "NL").and_then(|v| v.into_iter().next()),
        ["NL", "N"] => routes(&format!("N{}", r.trim_start_matches('N')), "NL").and_then(|v| v.into_iter().next()),
        ["NL", "S", ..] => routes(&format!("S{}", r.trim_start_matches(['S', 's'])), "NL").and_then(|v| v.into_iter().next()),
        ["BE", _] => routes(r, "BE").and_then(|v| v.into_iter().next()),
        ["cz", "national"] | ["CZ", "national"] if bare => routes(r, "CZ").and_then(|v| v.into_iter().next()),
        ["cz", "regional"] | ["CZ", "regional"] if bare => routes(r, "CZ").and_then(|v| v.into_iter().next()),
        ["TR", ..] => turkey(r),
        // Those whose networks say no more than their refs.
        [cc, ..] if matches!(cc.to_ascii_uppercase().as_str(), "RU" | "BY" | "UA" | "MD" | "KZ" | "GE" | "AZ" | "MN" | "NO" | "FI" | "EE" | "LV" | "LT" | "SK" | "HU" | "RO") => {
            routes(r, &cc.to_ascii_uppercase()).and_then(|v| v.into_iter().next())
        }
        // Taiwan's: its freeways on the plum blossom, its expressways (61
        // to 88) on the provincial shield in red, its provincial highways
        // on the blue, county and city roads on the square; a suffix (3甲)
        // with them.
        ["TW", class] => {
            let (_, d, suffix) = split(r);
            if !digits(d) || suffix.chars().count() > 1 || !r.starts_with(|c: char| c.is_ascii_digit()) {
                return None;
            }
            match *class {
                "freeway" => Some(route("TW:F", r)),
                "expressway" => Some(route("TW:E", r)),
                "provincial" => Some(route("TW:P", r)),
                "county" | "city" => Some(route("TW:C", r)),
                _ => None,
            }
        }
        // Korea's: expressways on their shield, national routes on the
        // oval, local ones on the rectangle.
        ["KR", "expressway"] | ["KR", _, "expressway"] if bare => Some(route("KR:E", r)),
        ["KR", "national"] if bare => Some(route("KR:N", r)),
        ["KR", "local"] if bare => Some(route("KR:L", r)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classes(reference: &str, place: &str) -> Vec<(String, String)> {
        routes(reference, place).unwrap_or_default().into_iter().map(|r| (r.county, r.number)).collect()
    }

    fn pair(class: &str, n: &str) -> (String, String) {
        (class.to_owned(), n.to_owned())
    }

    /// Each country's refs, by its own rules.
    #[test]
    fn by_their_countries_rules() {
        assert_eq!(classes("M31;A39", "AU-VIC"), [pair("AU:M", "M31"), pair("AU:A", "A39")]);
        assert_eq!(classes("SH 1", "NZ-AUK"), [pair("NZ:SH", "1")]);
        assert_eq!(classes("N1;R21;R512;M52;D371", "ZA-GP"), [pair("ZA:N", "N1"), pair("ZA:R2", "R21"), pair("ZA:R3", "R512"), pair("ZA:M", "M52")]);
        assert_eq!(classes("G15;G105;S20;S203;X008;G1;AH1", "CN-JS"), [pair("CN:G", "G15"), pair("CN:GR", "G105"), pair("CN:S:JS\t苏高速", "S20"), pair("CN:SR", "S203"), pair("CN:X", "X008"), pair("CN:G", "G1")]);
        assert_eq!(classes("1;E1;SA51", "MY-14"), [pair("MY:F", "1"), pair("MY:E", "E1"), pair("MY:S", "SA51")]);
        assert_eq!(classes("1;410;E1", "PH-00"), [pair("PH:N1", "1"), pair("PH:N3", "410"), pair("PH:E", "E1")]);
        assert_eq!(classes("3;11", "HK"), [pair("HK:R", "3")]);
        assert_eq!(classes("M6;A38;A1(M);B1234", "GB-ENG"), [pair("GB:M", "M6"), pair("GB:A", "A38"), pair("GB:M", "A1(M)"), pair("GB:B", "B1234")]);
        assert_eq!(classes("A 6;N 7;D 906;M 19", "FR-IDF"), [pair("FR:A", "A 6"), pair("FR:N", "N 7"), pair("FR:D", "D 906"), pair("FR:M", "M 19")]);
        assert_eq!(classes("A 7;B 27;L 1100;K 12", "DE-BY"), [pair("DE:A", "7"), pair("DE:B", "27")]);
        assert_eq!(classes("A14;SS16;SS45bis;SP37", "IT-45"), [pair("IT:A", "A 14"), pair("IT:SS", "SS 16"), pair("IT:SS", "SS 45"), pair("IT:SP", "SP37")]);
        assert_eq!(classes("A-7;AP-7;N-340;N-VI;A-431;C-31;C-243", "ES-CT"), [pair("ES:blue", "A-7"), pair("ES:blue", "AP-7"), pair("ES:red", "N-340"), pair("ES:red", "N-VI"), pair("ES:yellow", "A-431"), pair("ES:red", "C-31"), pair("ES:green", "C-243")]);
        assert_eq!(int_routes("E 05;E 90", "ES-MD").into_iter().map(|r| r.number).collect::<Vec<_>>(), ["E-5", "E-90"]);
        assert_eq!(int_routes("E 45", "IT-21")[0].number, "E 45");
        assert!(int_routes("E 15", "GB-ENG").is_empty());
        assert_eq!(classes("NH44;NE-4;SH 12", "IN-GJ"), [pair("IN:NH", "NH44"), pair("IN:NE", "NE4"), pair("IN:SH", "SH12")]);
        assert_eq!(classes("QL.1A;CT.01;DT.741", "VN-HN"), [pair("VN:QL", "QL.1A"), pair("VN:CT", "CT.01"), pair("VN:DT", "ĐT.741")]);
        assert_eq!(classes("BR-116;SP-348", "BR-SP"), [pair("BR:F\tSP", "BR 116"), pair("BR:S\tSP", "348")]);
        assert_eq!(classes("RN40;RP 2", "AR-B"), [pair("AR:RN", "40"), pair("AR:RP", "2")]);
        assert_eq!(classes("40;100;5000", "SA-01"), [pair("SA:1", "40"), pair("SA:3", "100"), pair("SA:4", "5000")]);
        assert_eq!(classes("E11;D89", "AE-DU"), [pair("AE:E", "E11"), pair("AE:D", "D89")]);
        assert_eq!(classes("A4;S7;8;719", "PL-MZ"), [pair("PL:A", "A4"), pair("PL:S", "S7"), pair("PL:N", "8"), pair("PL:W", "719")]);
        assert_eq!(classes("D1;35;352;3521", "CZ-10"), [pair("CZ:D", "1"), pair("CZ:I", "35"), pair("CZ:II", "352")]);
        assert_eq!(classes("O-4;D400;D010;06-80", "TR-06"), [pair("TR:O", "O-4"), pair("TR:D", "D-400"), pair("TR:D", "D-010"), pair("TR:IL", "06-80")]);
        assert_eq!(classes("A44;N201;S100", "NL-NH"), [pair("NL:A", "A44"), pair("NL:N", "N201"), pair("NL:S", "s100")]);
    }

    /// Russia's, Ukraine's and their neighbors', by their own rules: the
    /// Cyrillic refs with their Latin lookalikes as markers letter them.
    #[test]
    fn russia_and_its_neighbors() {
        assert_eq!(classes("М-11;Р-255;А-108;03К-001", "RU-MOS"), [pair("RU:B", "M11"), pair("RU:B", "P255"), pair("RU:B", "A108")]);
        assert_eq!(int_routes("E 105;AH8", "RU-MOS")[0].number, "E105");
        assert_eq!(classes("М1;Р23;Н9031;М8/П7", "BY-MI"), [pair("BY:M", "M-1"), pair("BY:R", "P-23"), pair("BY:N", "H-9031")]);
        assert_eq!(classes("М-06;Н-08;Р-84;Т-04-12;О130101;А-291", "UA-32"), [pair("UA:M", "M-06"), pair("UA:N", "H-08"), pair("UA:R", "P-84"), pair("UA:T", "T-04-12")]);
        assert_eq!(classes("M3;R16.1;G91;L581", "MD-CU"), [pair("MD:M", "M3"), pair("MD:R", "R16.1"), pair("MD:G", "G91")]);
        assert_eq!(classes("KАZ06;KZ05-09;М-36;КС-8", "KZ-AKM"), [pair("KZ:B", "KAZ06"), pair("KZ:B", "KZ05-09"), pair("KZ:B", "M-36")]);
        assert_eq!(int_routes("E 012", "KZ-AKM")[0].number, "E 012");
        assert_eq!(classes("ს 1;შ 32", "GE-TB"), [pair("GE:S", "ს1"), pair("GE:Sh", "შ32")]);
        assert_eq!(classes("M6;R 28;Y01-02", "AZ-BA"), [pair("AZ:M", "M-6"), pair("AZ:R", "R-28")]);
        assert_eq!(int_routes("E 002", "AZ-BA")[0].number, "E-002");
        assert_eq!(classes("A0501;А0303;A14", "MN-1"), [pair("MN:O", "A0501"), pair("MN:O", "A0303"), pair("MN:O", "A14")]);
        assert!(classes("1;7", "KP-01").is_empty());
        assert_eq!(classes("E 6;7;116;1020", "NO-03"), [pair("NO:E", "E 6"), pair("NO:F", "7"), pair("NO:F", "116")]);
        assert_eq!(classes("4;45;101;1150;11000", "FI-18"), [pair("FI:V", "4"), pair("FI:K", "45"), pair("FI:S", "101"), pair("FI:Y", "1150")]);
        assert_eq!(classes("2;39;11390", "EE-37"), [pair("EE:P", "2"), pair("EE:T", "39"), pair("EE:K", "11390")]);
        assert_eq!(classes("A12;P28;V996", "LV-RIX"), [pair("LV:A", "A 12"), pair("LV:P", "P 28")]);
        assert_eq!(classes("A1;141;2202", "LT-VL"), [pair("LT:A", "A1"), pair("LT:K", "141"), pair("LT:R", "2202")]);
        assert_eq!(int_routes("E 85", "LT-VL")[0].number, "E85");
        assert_eq!(classes("D1;R1a;61;507;1234", "SK-BL"), [pair("SK:D", "D1"), pair("SK:D", "R1a"), pair("SK:I", "61"), pair("SK:II", "507")]);
        assert_eq!(classes("M1;47;311;1101", "HU-BU"), [pair("HU:M", "M1"), pair("HU:F", "47"), pair("HU:F", "311")]);
        assert_eq!(classes("A1;DN2A;DJ107;DC86;DEx12", "RO-B"), [pair("RO:A", "A1"), pair("RO:DN", "2A"), pair("RO:DJ", "107"), pair("RO:DC", "86")]);
    }

    /// Their refs where another country's rules hold, and the others'
    /// where theirs do.
    /// Each stays its own: Belarus's "Р23" isn't Russia's blue, nor
    /// Moldova's "G91" China's, nor a Cyrillic "М-06" Hungary's "M".
    #[test]
    fn neighbors_apart() {
        assert_eq!(classes("Р23", "BY-MI"), [pair("BY:R", "P-23")]);
        assert_eq!(classes("Р-23", "RU-PSK"), [pair("RU:B", "P23")]);
        assert!(classes("М-06", "HU-BU").is_empty());
        assert!(classes("G91", "CN-JS").iter().all(|c| c.0 == "CN:G"));
        assert!(classes("ს 1", "RU-MOS").is_empty() && classes("A0501", "KZ-AKM").is_empty());
        assert!(classes("А-291", "UA-43").is_empty());
        assert!(routes("М-11", "US-MI").is_none());
    }

    /// The same refs where another country's rules hold.
    /// None of these countries' markers: each is its own.
    #[test]
    fn not_elsewhere() {
        assert_eq!(classes("M1;A1", "AU-NSW"), [pair("AU:M", "M1"), pair("AU:A", "A1")]);
        assert!(classes("SS16", "FR").is_empty() && classes("A 1", "GB").is_empty());
        assert!(classes("N1", "AU-NSW").is_empty());
        assert!(routes("G15", "US-MI").is_none());
        assert_eq!(country_of("CN:S:JS\t苏高速"), "CN");
    }

    /// A British A road that's a primary route; a German "A 1" on a
    /// county road; a Spanish regional road given its colour, and one
    /// that's a motorway.
    #[test]
    fn by_their_ways() {
        let refine_with = |reference: &str, place: &str, tags: &[(&str, &'static str)]| {
            let mut v = routes(reference, place).unwrap();
            refine(&mut v, |k| tags.iter().find(|t| t.0 == k).map(|t| t.1));
            v.into_iter().map(|r| r.county).collect::<Vec<_>>()
        };
        assert_eq!(refine_with("A38", "GB-ENG", &[("highway", "trunk")]), ["GB:AP"]);
        assert_eq!(refine_with("A38", "GB-ENG", &[("highway", "primary")]), ["GB:A"]);
        assert!(refine_with("A 1", "DE-BY", &[("highway", "secondary")]).is_empty());
        assert_eq!(refine_with("A 1", "DE-NW", &[("highway", "motorway")]), ["DE:A"]);
        assert_eq!(refine_with("A-431", "ES-AN", &[("highway", "secondary"), ("ref:colour", "green")]), ["ES:green"]);
        assert_eq!(refine_with("C-32", "ES-CT", &[("highway", "motorway")]), ["ES:blue"]);
        assert_eq!(refine_with("М-11", "RU-TVE", &[("highway", "motorway")]), ["RU:G"]);
        assert_eq!(refine_with("М-11", "RU-TVE", &[("highway", "trunk")]), ["RU:B"]);
        assert_eq!(refine_with("7", "NO-03", &[("highway", "trunk")]), ["NO:R"]);
        assert_eq!(refine_with("A0501", "MN-1", &[("highway", "trunk")]), ["MN:T"]);
    }

    #[test]
    fn by_network() {
        assert_eq!(from_network("TW:freeway", "3甲").map(|r| r.county), Some("TW:F".into()));
        assert_eq!(from_network("KR:expressway", "1").map(|r| r.county), Some("KR:E".into()));
        assert_eq!(from_network("CN:GD:expressway", "S2").map(|r| (r.county, r.number)), Some(("CN:S:GD\t粤高速".into(), "S2".into())));
        assert_eq!(from_network("AU:WA:NH", "94").map(|r| r.county), Some("AU:NH".into()));
        assert_eq!(from_network("AU:NSW", "M1").map(|r| r.county), Some("AU:M".into()));
        assert!(from_network("KR:expressway", "E1").is_none());
    }
}
