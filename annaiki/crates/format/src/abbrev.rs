//! Abbreviating road names the way signs and maps do (USPS Publication 28
//! style): street types and compass directions shortened, the distinctive
//! part kept whole.
//!
//! Compass words are only shortened where they're part of a street's name
//! (it has a street type, or they follow one: "Lansing Rd NORTH"), so towns
//! like West Branch and North Branch keep their names.

const TYPES: &[(&str, &str)] = &[
    ("street", "St"),
    ("road", "Rd"),
    ("drive", "Dr"),
    ("avenue", "Ave"),
    ("highway", "Hwy"),
    ("boulevard", "Blvd"),
    ("parkway", "Pkwy"),
    ("lane", "Ln"),
    ("court", "Ct"),
    ("place", "Pl"),
    ("expressway", "Expy"),
    ("freeway", "Fwy"),
    ("trail", "Trl"),
    ("circle", "Cir"),
    ("terrace", "Ter"),
    ("turnpike", "Tpke"),
    ("square", "Sq"),
    ("crossing", "Xing"),
];

const COMPASS: &[(&str, &str)] = &[
    ("north", "N"),
    ("south", "S"),
    ("east", "E"),
    ("west", "W"),
    ("northeast", "NE"),
    ("northwest", "NW"),
    ("southeast", "SE"),
    ("southwest", "SW"),
];

const OTHER: &[(&str, &str)] = &[("junior", "Jr")];

/// A word's abbreviation from a table, matching the long form or (already
/// abbreviated, perhaps with a period) the short one.
fn lookup(table: &[(&str, &'static str)], word: &str) -> Option<&'static str> {
    let w = word.trim_end_matches(['.', ',']).to_ascii_lowercase();
    table.iter().find(|(long, short)| *long == w || short.to_ascii_lowercase() == w).map(|(_, short)| *short)
}

/// A road name with its street type and directions abbreviated.
pub fn abbreviate(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    if words.len() < 2 {
        return name.to_owned();
    }
    // A street type anywhere but first marks this as a street's name.
    let typed: Vec<bool> = words.iter().enumerate().map(|(i, w)| i > 0 && lookup(TYPES, w).is_some()).collect();
    let is_street = typed.iter().any(|&t| t);
    let last_type = typed.iter().rposition(|&t| t);
    words
        .iter()
        .enumerate()
        .map(|(i, w)| {
            if typed[i] {
                return lookup(TYPES, w).unwrap().to_owned();
            }
            if let Some(short) = lookup(OTHER, w) {
                return short.to_owned();
            }
            // "Highway 21": a type ahead of a number.
            if i == 0 && words.len() > 1 && words[1].starts_with(|c: char| c.is_ascii_digit())
                && let Some(short) = lookup(TYPES, w)
            {
                return short.to_owned();
            }
            if let Some(short) = lookup(COMPASS, w) {
                // A prefix or suffix direction of a street, not a word of a
                // place name.
                let prefix = i == 0 && is_street;
                let suffix = last_type.is_some_and(|t| i > t);
                if prefix || suffix {
                    return short.to_owned();
                }
            }
            (*w).to_owned()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A compass direction letter (b'N'…) as its abbreviation or whole word.
pub fn direction(d: u8, whole: bool) -> &'static str {
    match (d, whole) {
        (b'N', true) => "NORTH",
        (b'E', true) => "EAST",
        (b'S', true) => "SOUTH",
        (b'W', true) => "WEST",
        (b'N', false) => "N",
        (b'E', false) => "E",
        (b'S', false) => "S",
        (b'W', false) => "W",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::abbreviate;

    #[test]
    fn streets() {
        assert_eq!(abbreviate("Grand River Avenue"), "Grand River Ave");
        assert_eq!(abbreviate("West Saginaw Highway"), "W Saginaw Hwy");
        assert_eq!(abbreviate("28th Street Southeast"), "28th St SE");
        assert_eq!(abbreviate("Lansing Rd NORTH"), "Lansing Rd N");
        assert_eq!(abbreviate("Martin Luther King Junior Boulevard"), "Martin Luther King Jr Blvd");
        assert_eq!(abbreviate("Riley Center Road"), "Riley Center Rd");
        assert_eq!(abbreviate("Highway 21"), "Hwy 21");
    }

    #[test]
    fn places_keep_their_names() {
        assert_eq!(abbreviate("West Branch"), "West Branch");
        assert_eq!(abbreviate("North Branch"), "North Branch");
        assert_eq!(abbreviate("Downtown Lansing"), "Downtown Lansing");
        assert_eq!(abbreviate("Fort Wayne"), "Fort Wayne");
    }
}
