//! Encode and decode 地号.
//!
//! A point in Japan as a compact zone / block / unit / core code.

#![cfg_attr(not(test), no_std)]

mod zones;

use zones::ZONES;

/// A cell on the Japan zone grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChiGou {
    pub zone: u16,
    pub block: u16, // 0..899
    pub unit: u16,  // 0..899
    pub core: u8,   // 0..99
}

/// Find the zone containing the given WGS84 point.
///
/// Returns `None` if the point is outside all known zones.
#[inline]
pub const fn find_zone(lat: f32, lon: f32) -> Option<u16> {
    let mut i = 0u16;
    while (i as usize) < ZONES.len() {
        let z = ZONES[i as usize];
        if lat >= z[0] && lat < z[2] && lon >= z[1] && lon < z[3] {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Encode a lat/lon into a ChiGou (zone + block + unit + core).
///
/// Core is the high-resolution 10×10 subdivision (~3 m).
#[inline]
pub const fn encode(lat: f32, lon: f32) -> Option<ChiGou> {
    let zone = match find_zone(lat, lon) {
        Some(z) => z,
        None => return None,
    };
    let z = ZONES[zone as usize];
    let dlat = z[2] - z[0];
    let dlon = z[3] - z[1];

    // Relative position inside the zone (0.0 .. 1.0)
    let py = (lat - z[0]) / dlat;
    let px = (lon - z[1]) / dlon;

    // 30×30 block grid
    let block_y = cell(py, 30);
    let block_x = cell(px, 30);
    let block = block_y * 30 + block_x;

    // Relative inside the block
    let py_b = py * 30.0 - block_y as f32;
    let px_b = px * 30.0 - block_x as f32;

    // 30×30 unit grid
    let unit_y = cell(py_b, 30);
    let unit_x = cell(px_b, 30);
    let unit = unit_y * 30 + unit_x;

    // Relative inside the unit
    let py_u = py_b * 30.0 - unit_y as f32;
    let px_u = px_b * 30.0 - unit_x as f32;

    // 10×10 core (high-resolution)
    let core_y = cell(py_u, 10) as u8;
    let core_x = cell(px_u, 10) as u8;
    let core = core_y * 10 + core_x;

    Some(ChiGou {
        zone,
        block,
        unit,
        core,
    })
}

/// Approximate center of a ChiGou cell.
#[inline]
pub const fn decode_center(code: ChiGou) -> Option<(f32, f32)> {
    if code.zone as usize >= ZONES.len()
        || code.block >= 900
        || code.unit >= 900
        || code.core >= 100
    {
        return None;
    }
    let z = ZONES[code.zone as usize];
    let dlat = z[2] - z[0];
    let dlon = z[3] - z[1];

    let block_y = code.block / 30;
    let block_x = code.block % 30;
    let unit_y = code.unit / 30;
    let unit_x = code.unit % 30;
    let core_y = code.core / 10;
    let core_x = code.core % 10;

    // Center of the core cell
    let py = (block_y as f32 + (unit_y as f32 + (core_y as f32 + 0.5) / 10.0) / 30.0) / 30.0;
    let px = (block_x as f32 + (unit_x as f32 + (core_x as f32 + 0.5) / 10.0) / 30.0) / 30.0;

    let lat = z[0] + py * dlat;
    let lon = z[1] + px * dlon;
    Some((lat, lon))
}

/// Written as its zone (numbered from 1), block and unit, three digits
/// each, grouped in threes from the right, then `*` and its core:
/// `1 340 271*37`.
impl core::fmt::Display for ChiGou {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let zone = self.zone as u32 + 1;
        if zone >= 1000 {
            write!(f, "{} {:03} ", zone / 1000, zone % 1000)?;
        } else {
            write!(f, "{zone} ")?;
        }
        write!(f, "{:03} {:03}*{:02}", self.block, self.unit, self.core)
    }
}

/// A code as it's written or typed: digits in any grouping (or none), in
/// full width too, then `*` and the core; without the core, the middle of
/// its unit.
pub fn parse(s: &str) -> Option<ChiGou> {
    let mut digits = [0u8; 10];
    let mut n = 0;
    let mut core: Option<u8> = None;
    let mut core_digits = 0;
    for c in s.trim().chars() {
        let c = match c as u32 {
            0xFF10..=0xFF19 => char::from_u32(c as u32 - 0xFF10 + '0' as u32)?,
            0xFF0A => '*',
            0x3000 => ' ',
            _ => c,
        };
        match c {
            '0'..='9' if core.is_some() => {
                core_digits += 1;
                if core_digits > 2 {
                    return None;
                }
                core = Some(core? * 10 + (c as u8 - b'0'));
            }
            '0'..='9' => {
                if n == digits.len() {
                    return None;
                }
                digits[n] = c as u8 - b'0';
                n += 1;
            }
            '*' if core.is_none() => core = Some(0),
            ' ' | '-' if core.is_none() => {}
            _ => return None,
        }
    }
    // A zone of at least one digit, then the block and the unit.
    if n < 7 || core.is_some() && core_digits != 2 {
        return None;
    }
    let number = |d: &[u8]| d.iter().fold(0u32, |a, &x| a * 10 + x as u32);
    let zone = number(&digits[..n - 6]);
    let (block, unit) = (number(&digits[n - 6..n - 3]), number(&digits[n - 3..n]));
    let code = ChiGou { zone: zone.checked_sub(1)? as u16, block: block as u16, unit: unit as u16, core: core.unwrap_or(55) };
    let valid = (code.zone as usize) < ZONES.len() && code.block < 900 && code.unit < 900 && code.core < 100;
    valid.then_some(code)
}

/// The cell the start of a code typed so far names, as `[min_lat, min_lon,
/// max_lat, max_lon]`: its zone, block, unit or core, as far as it's
/// whole. The groups typed say where the zone ends ("1 340" is zone 1's
/// block 340), the fewest digits first; run together, it needs all seven
/// digits, or names a zone alone.
pub fn prefix_area(s: &str) -> Option<[f32; 4]> {
    // Groups of digits, and the core's, as typed.
    let mut groups = [(0u32, 0u8); 6];
    let mut n = 0;
    let mut core: Option<(u32, u8)> = None;
    let mut open = false;
    for c in s.trim().chars() {
        let c = match c as u32 {
            0xFF10..=0xFF19 => char::from_u32(c as u32 - 0xFF10 + '0' as u32)?,
            0xFF0A => '*',
            0x3000 => ' ',
            _ => c,
        };
        match c {
            '0'..='9' => {
                let d = c as u32 - '0' as u32;
                if let Some((v, k)) = core.as_mut() {
                    *v = *v * 10 + d;
                    *k += 1;
                } else {
                    if !open {
                        if n == groups.len() {
                            return None;
                        }
                        n += 1;
                        open = true;
                    }
                    let g = &mut groups[n - 1];
                    if g.1 >= 9 {
                        return None;
                    }
                    *g = (g.0 * 10 + d, g.1 + 1);
                }
            }
            '*' if core.is_none() && n > 0 => core = Some((0, 0)),
            ' ' | '-' if core.is_none() => open = false,
            _ => return None,
        }
    }
    if n == 0 {
        return None;
    }
    if n == 1 && groups[0].1 >= 7 {
        // Run together: the last six digits are the block and the unit.
        let (v, k) = groups[0];
        let tail = v % 1_000_000;
        groups = [(v / 1_000_000, k - 6), (tail / 1000, 3), (tail % 1000, 3), (0, 0), (0, 0), (0, 0)];
        n = 3;
    } else if n == 1 && groups[0].1 > 4 {
        return None;
    }
    // The zone is the first group, or the first two ("1 163" for 1163),
    // and every group after it has three digits but the one being typed.
    for zone_groups in 1..=2.min(n) {
        let zone = if zone_groups == 1 {
            groups[0].0
        } else if groups[0].1 == 1 && groups[0].0 > 0 && groups[1].1 == 3 {
            groups[0].0 * 1000 + groups[1].0
        } else {
            continue;
        };
        let rest = &groups[zone_groups..n];
        let typing = rest.len().saturating_sub(1);
        if zone == 0 || zone as usize > ZONES.len() || rest.len() > 2 || rest.iter().any(|g| g.1 > 3) || rest[..typing].iter().any(|g| g.1 != 3) {
            continue;
        }
        let z = ZONES[zone as usize - 1];
        let whole: usize = rest.iter().take_while(|g| g.1 == 3).count();
        let (block, unit) = (rest.first().map_or(0, |g| g.0), rest.get(1).map_or(0, |g| g.0));
        if (whole >= 1 && block >= 900) || (whole == 2 && unit >= 900) {
            continue;
        }
        let digits = core.filter(|c| c.1 == 2 && whole == 2).map(|c| c.0);
        if digits.is_some_and(|c| c >= 100) {
            continue;
        }
        // The cell, in fractions of the zone.
        let (mut y, mut x, mut size) = (0.0f32, 0.0f32, 1.0f32);
        for (v, cells, at) in [(block, 30u32, 1usize), (unit, 30, 2)] {
            if whole >= at {
                size /= cells as f32;
                y += (v / cells) as f32 * size;
                x += (v % cells) as f32 * size;
            }
        }
        if let Some(c) = digits {
            size /= 10.0;
            y += (c / 10) as f32 * size;
            x += (c % 10) as f32 * size;
        }
        let (dlat, dlon) = (z[2] - z[0], z[3] - z[1]);
        return Some([z[0] + y * dlat, z[1] + x * dlon, z[0] + (y + size) * dlat, z[1] + (x + size) * dlon]);
    }
    None
}

/// Index of `v` in an `n`-cell grid covering `[0, 1)`, clamped.
const fn cell(v: f32, n: u16) -> u16 {
    if v <= 0.0 {
        0
    } else {
        let i = (v * n as f32) as u16;
        if i >= n { n - 1 } else { i }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tokyo Station, Osaka Station, Sapporo, Naha.
    const TOKYO: (f32, f32) = (35.681_236, 139.767_12);
    const OSAKA: (f32, f32) = (34.702_485, 135.495_96);
    const SAPPORO: (f32, f32) = (43.068_66, 141.350_75);
    const NAHA: (f32, f32) = (26.212_4, 127.679_19);

    #[test]
    fn zone_table() {
        assert_eq!(ZONES.len(), 1163);
        assert_eq!(ZONES[0][0], 35.503_39);
        assert_eq!(ZONES[0][1], 139.621_9);
        assert_eq!(ZONES[1162][0], 43.669_18);
        assert_eq!(ZONES[1162][3], 145.620_6);
    }

    #[test]
    fn known_zones() {
        assert_eq!(find_zone(TOKYO.0, TOKYO.1), Some(0));
        assert_eq!(find_zone(OSAKA.0, OSAKA.1), Some(1));
        assert_eq!(find_zone(SAPPORO.0, SAPPORO.1), Some(9));
        assert_eq!(find_zone(NAHA.0, NAHA.1), Some(33));
        assert_eq!(find_zone(40.7, -74.0), None);
        assert_eq!(find_zone(51.5, -0.1), None);
    }

    #[test]
    fn encode_roundtrip() {
        for (lat, lon) in [TOKYO, OSAKA, SAPPORO, NAHA] {
            let code = encode(lat, lon).unwrap();
            assert!(code.block < 900 && code.unit < 900 && code.core < 100);
            let (clat, clon) = decode_center(code).unwrap();
            assert_eq!(encode(clat, clon), Some(code));
            // Center of a ~3 m cell is well inside 10 m of the original point.
            let dlat = (clat - lat) as f64;
            let dlon = (clon - lon) as f64;
            let m = (dlat * dlat + dlon * dlon).sqrt() * 111_000.0;
            assert!(m < 10.0, "{lat},{lon} -> {m} m");
        }
    }

    #[test]
    fn decode_rejects_out_of_range() {
        assert_eq!(
            decode_center(ChiGou {
                zone: 1163,
                block: 0,
                unit: 0,
                core: 0
            }),
            None
        );
        assert_eq!(
            decode_center(ChiGou {
                zone: 0,
                block: 900,
                unit: 0,
                core: 0
            }),
            None
        );
        assert_eq!(
            decode_center(ChiGou {
                zone: 0,
                block: 0,
                unit: 900,
                core: 0
            }),
            None
        );
        assert_eq!(
            decode_center(ChiGou {
                zone: 0,
                block: 0,
                unit: 0,
                core: 100
            }),
            None
        );
    }

    #[test]
    fn written_and_read() {
        extern crate std;
        use std::string::ToString;
        let code = ChiGou { zone: 0, block: 340, unit: 271, core: 37 };
        assert_eq!(code.to_string(), "1 340 271*37");
        assert_eq!(parse("1 340 271*37"), Some(code));
        assert_eq!(parse("1340271*37"), Some(code));
        assert_eq!(parse("１ ３４０ ２７１＊３７"), Some(code));
        assert_eq!(parse("1 340 271"), Some(ChiGou { core: 55, ..code }));
        let far = ChiGou { zone: 1162, block: 5, unit: 899, core: 0 };
        assert_eq!(far.to_string(), "1 163 005 899*00");
        assert_eq!(parse(&far.to_string()), Some(far));
        for bad in ["", "1 340", "1 340 271*3", "1 340 271*370", "0 340 271*37", "1 900 271*37", "1164 000 000", "Main Street", "1 340 271*3a"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        for (lat, lon) in [TOKYO, OSAKA, SAPPORO, NAHA] {
            let code = encode(lat, lon).unwrap();
            assert_eq!(parse(&code.to_string()), Some(code));
        }
    }

    /// Tokyo Tower's code as it's typed: its zone, block, unit and core,
    /// each inside the last and around the point.
    #[test]
    fn typed_so_far() {
        let code = ChiGou { zone: 0, block: 554, unit: 652, core: 22 };
        let (lat, lon) = decode_center(code).unwrap();
        let inside = |a: [f32; 4]| a[0] <= lat && lat <= a[2] && a[1] <= lon && lon <= a[3];
        let mut last = [-90.0, -180.0, 90.0, 180.0];
        for typed in ["1", "1 554", "1 554 652", "1 554 652*22"] {
            let a = prefix_area(typed).unwrap_or_else(|| panic!("{typed}"));
            assert!(inside(a), "{typed}: {a:?}");
            assert!(a[2] - a[0] < last[2] - last[0], "{typed}: {a:?} within {last:?}");
            last = a;
        }
        assert_eq!(prefix_area("1 554 6"), prefix_area("1 554"));
        assert_eq!(prefix_area("1554652"), prefix_area("1 554 652"));
        assert_eq!(prefix_area("１ ５５４"), prefix_area("1 554"));
        assert!(prefix_area("1 163").is_some());
        assert_eq!(prefix_area("1 163 005 899").map(|a| a[0] > 43.0), Some(true));
        for bad in ["", "Main", "0 554", "1 954", "1 55 652", "12345"] {
            assert_eq!(prefix_area(bad), None, "{bad}");
        }
    }

    #[test]
    fn const_encode() {
        const CODE: ChiGou = match encode(TOKYO.0, TOKYO.1) {
            Some(c) => c,
            None => panic!(),
        };
        assert_eq!(CODE.zone, 0);
    }
}
