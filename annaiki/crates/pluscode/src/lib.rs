//! Open Location Codes (plus codes): a point anywhere as base-20 digits,
//! pairs of latitude and longitude to the tenth digit, then a grid of 5
//! rows by 4 columns a digit, with `+` after the eighth: `86JQ2C8V+QX`.
//! A short code drops the leading digits a nearby place supplies: `2C8V+QX`.

const ALPHABET: &[u8; 20] = b"23456789CFGHJMPQRVWX";
const SEPARATOR: char = '+';
const SEPARATOR_AT: usize = 8;
const PADDING: char = '0';
const BASE: i64 = 20;
const LAT_MAX: f64 = 90.0;
const LON_MAX: f64 = 180.0;
pub const MAX_DIGITS: usize = 15;
const PAIR_DIGITS: usize = 10;
const GRID_DIGITS: usize = MAX_DIGITS - PAIR_DIGITS;
const GRID_COLUMNS: i64 = 4;
const GRID_ROWS: i64 = 5;
/// The place value of the first pair, in units of the last pair's cell.
const PAIR_FIRST_PLACE: i64 = 160_000;
/// Cells a degree at the tenth digit.
const PAIR_PRECISION: i64 = 8000;
const GRID_LAT_FIRST_PLACE: i64 = 625;
const GRID_LON_FIRST_PLACE: i64 = 256;
/// Cells a degree at the fifteenth digit.
const FINAL_LAT_PRECISION: i64 = PAIR_PRECISION * 3125;
const FINAL_LON_PRECISION: i64 = PAIR_PRECISION * 1024;
/// The fewest digits a code may be shortened to leave.
const MIN_TRIMMABLE: usize = 6;
/// Each pair's cell, degrees.
const PAIR_RESOLUTIONS: [f64; 5] = [20.0, 1.0, 0.05, 0.0025, 0.000125];

/// The cell a code names, degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub south: f64,
    pub west: f64,
    pub north: f64,
    pub east: f64,
    /// Its digits, padding and separator aside.
    pub digits: usize,
}

impl Area {
    /// Its middle, as (latitude, longitude), kept within the world.
    pub fn center(&self) -> (f64, f64) {
        (((self.south + self.north) / 2.0).min(LAT_MAX), ((self.west + self.east) / 2.0).min(LON_MAX))
    }
}

fn digit(c: char) -> Option<i64> {
    let c = c.to_ascii_uppercase();
    ALPHABET.iter().position(|&a| a as char == c).map(|i| i as i64)
}

/// Whether `code` is a code, full or short.
pub fn is_valid(code: &str) -> bool {
    let chars: Vec<char> = code.chars().collect();
    let Some(sep) = chars.iter().position(|&c| c == SEPARATOR) else { return false };
    if chars.len() == 1 || chars.iter().filter(|&&c| c == SEPARATOR).count() > 1 || sep > SEPARATOR_AT || sep % 2 == 1 {
        return false;
    }
    if let Some(pad) = chars.iter().position(|&c| c == PADDING) {
        // Only before the separator of a full code, not first, one even
        // run, and the code ends there.
        if sep < SEPARATOR_AT || pad == 0 {
            return false;
        }
        let end = chars.iter().rposition(|&c| c == PADDING).unwrap() + 1;
        if (end - pad) % 2 == 1 || chars[pad..end].iter().any(|&c| c != PADDING) || chars.last() != Some(&SEPARATOR) {
            return false;
        }
    }
    if chars.len() - sep - 1 == 1 {
        return false;
    }
    chars.iter().all(|&c| c == SEPARATOR || c == PADDING || digit(c).is_some())
}

/// Whether `code` is a short code: one that needs a place near it.
pub fn is_short(code: &str) -> bool {
    is_valid(code) && code.find(SEPARATOR).is_some_and(|s| s < SEPARATOR_AT)
}

/// Whether `code` is a full code: one that names its cell alone.
pub fn is_full(code: &str) -> bool {
    if !is_valid(code) || is_short(code) {
        return false;
    }
    let mut c = code.chars();
    let lat = c.next().and_then(digit).unwrap_or(0) * BASE;
    let lon = c.next().and_then(digit).unwrap_or(0) * BASE;
    (lat as f64) < LAT_MAX * 2.0 && (lon as f64) < LON_MAX * 2.0
}

fn clip_latitude(lat: f64) -> f64 {
    lat.clamp(-LAT_MAX, LAT_MAX)
}

fn normalize_longitude(mut lon: f64) -> f64 {
    if !lon.is_finite() {
        return 0.0;
    }
    while lon < -LON_MAX {
        lon += 2.0 * LON_MAX;
    }
    while lon >= LON_MAX {
        lon -= 2.0 * LON_MAX;
    }
    lon
}

/// A point as whole cells of the finest grid, from the south pole and the
/// antimeridian.
pub fn to_integers(lat: f64, lon: f64) -> (i64, i64) {
    let lat_max = 2 * LAT_MAX as i64 * FINAL_LAT_PRECISION;
    let lon_max = 2 * LON_MAX as i64 * FINAL_LON_PRECISION;
    let lat = ((lat * FINAL_LAT_PRECISION as f64).floor() as i64 + LAT_MAX as i64 * FINAL_LAT_PRECISION).clamp(0, lat_max - 1);
    let lon = ((lon * FINAL_LON_PRECISION as f64).floor() as i64 + LON_MAX as i64 * FINAL_LON_PRECISION).rem_euclid(lon_max);
    (lat, lon)
}

/// The code of `digits` digits (2, 4, 6, 8, or 10 to 15) for a point given
/// as [`to_integers`] gives it.
pub fn encode_integers(mut lat: i64, mut lon: i64, digits: usize) -> Option<String> {
    if digits < 2 || (digits < PAIR_DIGITS && digits % 2 == 1) {
        return None;
    }
    let digits = digits.min(MAX_DIGITS);
    let mut code = [b'0'; MAX_DIGITS];
    if digits > PAIR_DIGITS {
        for i in (PAIR_DIGITS..MAX_DIGITS).rev() {
            code[i] = ALPHABET[((lat % GRID_ROWS) * GRID_COLUMNS + lon % GRID_COLUMNS) as usize];
            lat /= GRID_ROWS;
            lon /= GRID_COLUMNS;
        }
    } else {
        lat /= GRID_ROWS.pow(GRID_DIGITS as u32);
        lon /= GRID_COLUMNS.pow(GRID_DIGITS as u32);
    }
    for i in (0..PAIR_DIGITS / 2).rev() {
        code[i * 2 + 1] = ALPHABET[(lon % BASE) as usize];
        code[i * 2] = ALPHABET[(lat % BASE) as usize];
        lat /= BASE;
        lon /= BASE;
    }
    let mut out = String::with_capacity(MAX_DIGITS + 1);
    for (i, &c) in code.iter().enumerate() {
        if i == SEPARATOR_AT {
            out.push(SEPARATOR);
        }
        if i >= digits && i >= SEPARATOR_AT {
            break;
        }
        out.push(if i < digits { c as char } else { PADDING });
    }
    Some(out)
}

/// The code of `digits` digits for a point, degrees.
pub fn encode(lat: f64, lon: f64, digits: usize) -> Option<String> {
    let (lat, lon) = to_integers(lat, lon);
    encode_integers(lat, lon, digits)
}

/// The cell a full code names; digits past the fifteenth are ignored.
pub fn decode(code: &str) -> Option<Area> {
    if !is_full(code) {
        return None;
    }
    let ds: Vec<i64> = code.chars().filter(|&c| c != SEPARATOR && c != PADDING).take(MAX_DIGITS).map(|c| digit(c).unwrap()).collect();
    Some(area_of(&ds))
}

/// The cell of digits read, each in range.
fn area_of(ds: &[i64]) -> Area {
    let mut lat = -(LAT_MAX as i64) * PAIR_PRECISION;
    let mut lon = -(LON_MAX as i64) * PAIR_PRECISION;
    let (mut grid_lat, mut grid_lon) = (0i64, 0i64);
    let pairs = ds.len().min(PAIR_DIGITS);
    let mut place = PAIR_FIRST_PLACE;
    for i in (0..pairs).step_by(2) {
        lat += ds[i] * place;
        lon += ds.get(i + 1).copied().unwrap_or(0) * place;
        if i + 2 < pairs {
            place /= BASE;
        }
    }
    let mut lat_size = place as f64 / PAIR_PRECISION as f64;
    let mut lon_size = lat_size;
    if ds.len() > PAIR_DIGITS {
        let (mut row_place, mut col_place) = (GRID_LAT_FIRST_PLACE, GRID_LON_FIRST_PLACE);
        for (i, &d) in ds.iter().enumerate().skip(PAIR_DIGITS) {
            grid_lat += d / GRID_COLUMNS * row_place;
            grid_lon += d % GRID_COLUMNS * col_place;
            if i + 1 < ds.len() {
                row_place /= GRID_ROWS;
                col_place /= GRID_COLUMNS;
            }
        }
        lat_size = row_place as f64 / FINAL_LAT_PRECISION as f64;
        lon_size = col_place as f64 / FINAL_LON_PRECISION as f64;
    }
    let south = lat as f64 / PAIR_PRECISION as f64 + grid_lat as f64 / FINAL_LAT_PRECISION as f64;
    let west = lon as f64 / PAIR_PRECISION as f64 + grid_lon as f64 / FINAL_LON_PRECISION as f64;
    Area { south, west, north: south + lat_size, east: west + lon_size, digits: ds.len() }
}

/// `code` without the leading digits a point near it supplies; the code
/// itself if none can go.
pub fn shorten(code: &str, lat: f64, lon: f64) -> Option<String> {
    if !is_full(code) || code.contains(PADDING) {
        return None;
    }
    let code = code.to_ascii_uppercase();
    let area = decode(&code)?;
    if area.digits < MIN_TRIMMABLE {
        return None;
    }
    let (clat, clon) = area.center();
    let range = (clat - clip_latitude(lat)).abs().max((clon - normalize_longitude(lon)).abs());
    for i in (1..PAIR_RESOLUTIONS.len() - 1).rev() {
        if range < PAIR_RESOLUTIONS[i] * 0.3 {
            return Some(code[(i + 1) * 2..].to_owned());
        }
    }
    Some(code)
}

/// The full code nearest the point a short code is given near; a full
/// code as it is.
pub fn recover_nearest(code: &str, lat: f64, lon: f64) -> Option<String> {
    if !is_short(code) {
        return is_full(code).then(|| code.to_ascii_uppercase());
    }
    let (lat, lon) = (clip_latitude(lat), normalize_longitude(lon));
    let code = code.to_ascii_uppercase();
    let padding = SEPARATOR_AT - code.find(SEPARATOR)?;
    let resolution = 20f64.powi(2 - (padding / 2) as i32);
    let half = resolution / 2.0;
    let near = encode(lat, lon, MAX_DIGITS)?;
    let area = decode(&format!("{}{code}", &near[..padding]))?;
    let (mut clat, mut clon) = area.center();
    // The cell of that code nearest the point may be one over.
    if lat + half < clat && clat - resolution >= -LAT_MAX {
        clat -= resolution;
    } else if lat - half > clat && clat + resolution <= LAT_MAX {
        clat += resolution;
    }
    if lon + half < clon {
        clon -= resolution;
    } else if lon - half > clon {
        clon += resolution;
    }
    encode(clat, clon, area.digits)
}

/// The cell the start of a full code typed so far names: its first digits,
/// with or without the separator, a trailing digit of a pair narrowing
/// only latitude.
/// `86JQ` is a degree square; `86JQ2` that square's twentieth to the south
/// to north, all its width.
pub fn prefix_area(typed: &str) -> Option<Area> {
    let t = typed.trim();
    let sep = t.find(SEPARATOR);
    if sep.is_some_and(|s| s != SEPARATOR_AT) || t.matches(SEPARATOR).count() > 1 || t.contains(PADDING) {
        return None;
    }
    let ds: Vec<i64> = t.chars().filter(|&c| c != SEPARATOR).map(digit).collect::<Option<_>>()?;
    if ds.is_empty() || ds.len() > MAX_DIGITS || (sep.is_none() && ds.len() > SEPARATOR_AT) {
        return None;
    }
    if ds[0] * BASE >= 2 * LAT_MAX as i64 || ds.get(1).is_some_and(|&d| d * BASE >= 2 * LON_MAX as i64) {
        return None;
    }
    if ds.len() < PAIR_DIGITS && ds.len() % 2 == 1 {
        // A latitude digit alone: the pair before, a twentieth of its height.
        let mut a = if ds.len() == 1 { Area { south: -LAT_MAX, west: -LON_MAX, north: LAT_MAX, east: LON_MAX, digits: 0 } } else { area_of(&ds[..ds.len() - 1]) };
        let step = PAIR_RESOLUTIONS[ds.len() / 2];
        a.south = if ds.len() == 1 { -LAT_MAX } else { a.south } + ds[ds.len() - 1] as f64 * step;
        a.north = (a.south + step).min(LAT_MAX);
        a.digits = ds.len();
        return Some(a);
    }
    Some(area_of(&ds))
}

/// A code at the start of a query, and the rest: a full code, or a short
/// one with what it's near ("2C8V+QX St. Johns").
pub fn read(query: &str) -> Option<(String, &str)> {
    let q = query.trim();
    let end = q.find(|c: char| c.is_whitespace() || c == ',').unwrap_or(q.len());
    let code = &q[..end];
    if !is_full(code) && !is_short(code) {
        return None;
    }
    Some((code.to_ascii_uppercase(), q[end..].trim_start_matches(|c: char| c.is_whitespace() || c == ',')))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rows of a test file from the specification, comments aside.
    fn rows(csv: &'static str) -> impl Iterator<Item = Vec<&'static str>> {
        csv.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).map(|l| l.split(',').collect())
    }

    #[test]
    fn validity() {
        for r in rows(include_str!("testdata/validityTests.csv")) {
            let want = (r[1] == "true", r[2] == "true", r[3] == "true");
            assert_eq!((is_valid(r[0]), is_short(r[0]), is_full(r[0])), want, "{}", r[0]);
        }
    }

    #[test]
    fn encoding_integers() {
        for r in rows(include_str!("testdata/encoding.csv")) {
            let (lat, lon, digits): (i64, i64, usize) = (r[2].parse().unwrap(), r[3].parse().unwrap(), r[4].parse().unwrap());
            assert_eq!(encode_integers(lat, lon, digits).as_deref(), Some(r[5]), "{r:?}");
        }
    }

    /// Degrees to integers is within one cell of the specification's: a
    /// float's representation can put it either side.
    #[test]
    fn encoding_degrees() {
        let (mut total, mut off) = (0, 0);
        for r in rows(include_str!("testdata/encoding.csv")) {
            let (lat, lon): (f64, f64) = (r[0].parse().unwrap(), r[1].parse().unwrap());
            let (ilat, ilon) = to_integers(lat, lon);
            let (wlat, wlon): (i64, i64) = (r[2].parse().unwrap(), r[3].parse().unwrap());
            assert!((ilat - wlat).abs() <= 1 && (ilon - wlon).abs() <= 1, "{r:?}: {ilat} {ilon}");
            total += 1;
            if encode(lat, lon, r[4].parse().unwrap()).as_deref() != Some(r[5]) {
                off += 1;
            }
        }
        assert!(off * 20 <= total, "{off} of {total} encoded otherwise");
    }

    #[test]
    fn decoding() {
        for r in rows(include_str!("testdata/decoding.csv")) {
            let a = decode(r[0]).unwrap_or_else(|| panic!("{}", r[0]));
            let want: Vec<f64> = r[2..6].iter().map(|v| v.parse().unwrap()).collect();
            assert_eq!(a.digits, r[1].parse::<usize>().unwrap(), "{}", r[0]);
            for (got, want) in [a.south, a.west, a.north, a.east].iter().zip(&want) {
                assert!((got - want).abs() < 1e-10, "{}: {got} for {want}", r[0]);
            }
        }
    }

    #[test]
    fn shortening_and_recovering() {
        for r in rows(include_str!("testdata/shortCodeTests.csv")) {
            let (full, lat, lon, short, kind) = (r[0], r[1].parse().unwrap(), r[2].parse().unwrap(), r[3], r[4]);
            if kind == "S" || kind == "B" {
                assert_eq!(shorten(full, lat, lon).as_deref(), Some(short), "{r:?}");
            }
            if kind == "R" || kind == "B" {
                assert_eq!(recover_nearest(short, lat, lon).as_deref(), Some(full), "{r:?}");
            }
        }
    }

    #[test]
    fn typed_so_far() {
        let a = prefix_area("86").unwrap();
        assert_eq!((a.south, a.west, a.north, a.east), (30.0, -100.0, 50.0, -80.0));
        let a = prefix_area("86jq").unwrap();
        assert_eq!((a.south, a.west, a.north, a.east), (42.0, -85.0, 43.0, -84.0));
        // A latitude digit alone narrows it south to north.
        let a = prefix_area("86JQ2").unwrap();
        assert!((a.south - 42.0).abs() < 1e-12 && (a.north - 42.05).abs() < 1e-12 && a.west == -85.0 && a.east == -84.0);
        let whole = decode("86JQ2C8V+QX").unwrap();
        assert_eq!(prefix_area("86JQ2C8V+QX"), Some(whole));
        assert!(prefix_area("86JQ2C8V+Q").unwrap().north - whole.south < 0.000_125 + 1e-12);
        for bad in ["", "Main", "X2", "86JQ2C8VQ", "86JQ00", "2C8V+QX"] {
            assert_eq!(prefix_area(bad), None, "{bad}");
        }
    }

    #[test]
    fn in_queries() {
        assert_eq!(read("86JQ2C8V+QX"), Some(("86JQ2C8V+QX".to_owned(), "")));
        assert_eq!(read("2c8v+qx, St. Johns"), Some(("2C8V+QX".to_owned(), "St. Johns")));
        assert_eq!(read("2C8V+QX St. Johns MI"), Some(("2C8V+QX".to_owned(), "St. Johns MI")));
        assert_eq!(read("Main Street"), None);
        assert_eq!(read("2345"), None);
    }
}
