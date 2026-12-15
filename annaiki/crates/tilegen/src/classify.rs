//! OSM tags → feature classes.

use crate::rosm::TagView;
use annaiki_format::class::{FillClass, LabelClass, LineClass};
use annaiki_format::font::{ICON_BUS, ICON_DOT, ICON_NONE, ICON_PARKING, ICON_PARKING_ENTRANCE, ICON_RAIL, ICON_TRAM};
use std::sync::Arc;
use annaiki_format::tile::{LEVEL_GROUND, STRUCT_BRIDGE, STRUCT_GROUND, STRUCT_TUNNEL};

pub fn fill_class(t: &TagView) -> Option<FillClass> {
    use FillClass::*;
    if t.is("area", "no") {
        return None;
    }
    // Parking before buildings: a garage is a building, drawn as parking.
    if t.is("amenity", "parking") {
        return match t.get("parking") {
            Some("multi-storey") => Some(ParkingGarage),
            Some("underground" | "rooftop") => None,
            _ if t.get("building").is_some_and(|v| v != "no") => Some(ParkingGarage),
            _ => Some(Parking),
        };
    }
    if t.is("building", "parking") {
        return Some(ParkingGarage);
    }
    if t.get("building").is_some_and(|v| v != "no") {
        return Some(Building);
    }
    if t.is("place", "square")
        || (t.is("highway", "pedestrian") && t.is("area", "yes"))
        || t.is("area:highway", "pedestrian")
        || t.is("man_made", "pier")
    {
        return Some(Plaza);
    }
    if let Some(v) = t.get("natural") {
        match v {
            "water" => return Some(Water),
            "wood" => return Some(Wood),
            "wetland" => return Some(Wetland),
            "grassland" | "scrub" | "heath" => return Some(Grass),
            "beach" | "sand" => return Some(Beach),
            _ => {}
        }
    }
    if matches!(t.get("waterway"), Some("riverbank" | "dock")) {
        return Some(Water);
    }
    if let Some(v) = t.get("leisure") {
        match v {
            "park" | "garden" | "nature_reserve" | "golf_course" | "playground" | "dog_park" => return Some(Park),
            "pitch" | "track" | "stadium" | "sports_centre" => return Some(Pitch),
            _ => {}
        }
    }
    if let Some(v) = t.get("amenity") {
        match v {
            "school" | "university" | "college" | "hospital" | "kindergarten" => return Some(Institutional),
            "grave_yard" => return Some(Cemetery),
            _ => {}
        }
    }
    if t.is("aeroway", "aerodrome") {
        return Some(Airport);
    }
    match t.get("landuse")? {
        "reservoir" | "basin" => Some(Water),
        "forest" => Some(Wood),
        "grass" | "meadow" | "village_green" | "recreation_ground" => Some(Grass),
        "farmland" | "orchard" | "vineyard" | "farmyard" | "plant_nursery" => Some(Farmland),
        "residential" => Some(Residential),
        "commercial" | "retail" => Some(Commercial),
        "industrial" | "railway" | "quarry" => Some(Industrial),
        "education" => Some(Institutional),
        "cemetery" => Some(Cemetery),
        _ => None,
    }
}

pub fn line_class(t: &TagView) -> Option<(LineClass, u8)> {
    use LineClass::*;
    let class = if let Some(v) = t.get("highway") {
        match v {
            "motorway" | "motorway_link" => Motorway,
            "trunk" | "trunk_link" => Trunk,
            "primary" | "primary_link" => Primary,
            "secondary" | "secondary_link" => Secondary,
            "tertiary" | "tertiary_link" => Tertiary,
            "residential" | "unclassified" | "living_street" | "road" => Minor,
            "service" => match t.get("service") {
                Some("parking_aisle" | "driveway" | "drive-through") => ServiceMinor,
                _ => Service,
            },
            "track" => Track,
            "footway" | "path" | "cycleway" | "pedestrian" | "steps" | "bridleway" => Path,
            _ => return None,
        }
    } else if let Some(v) = t.get("railway") {
        match v {
            "rail" | "light_rail" | "subway" | "narrow_gauge" | "monorail" => Rail,
            "tram" => Tram,
            _ => return None,
        }
    } else if let Some(v) = t.get("waterway") {
        match v {
            "river" => River,
            "stream" | "canal" | "drain" | "ditch" => Stream,
            _ => return None,
        }
    } else if t.is("aeroway", "runway") {
        Runway
    } else if t.is("man_made", "pier") {
        Pier
    } else {
        return None;
    };
    let structure = if t.get("bridge").is_some_and(|v| v != "no") {
        STRUCT_BRIDGE
    } else if t.get("tunnel").is_some_and(|v| v != "no") {
        STRUCT_TUNNEL
    } else {
        STRUCT_GROUND
    };
    Some((class, structure))
}

/// The level a line is drawn at: its `layer`, else a bridge's 1 or a
/// tunnel's −1, clamped to −3…3 and offset so the ground is
/// [`LEVEL_GROUND`].
pub fn line_level(t: &TagView, structure: u8) -> u8 {
    let default = match structure {
        STRUCT_BRIDGE => 1,
        STRUCT_TUNNEL => -1,
        _ => 0,
    };
    let layer = t.get("layer").and_then(|l| l.trim().parse::<i32>().ok()).unwrap_or(default);
    (layer.clamp(-3, 3) + LEVEL_GROUND as i32) as u8
}

/// A place's class and the people living there, as its tags or its
/// Wikidata item count them; one counted nowhere, below those that are,
/// its class's ranking it.
pub fn place_people(t: &TagView, populations: &crate::places::Populations) -> Option<(LabelClass, f64)> {
    let (class, uncounted) = match t.get("place")? {
        "city" => (LabelClass::City, 300.0),
        "town" => (LabelClass::Town, 200.0),
        "suburb" => (LabelClass::Suburb, 150.0),
        "village" => (LabelClass::Village, 100.0),
        "hamlet" => (LabelClass::Hamlet, 20.0),
        "neighbourhood" | "quarter" => (LabelClass::Neighbourhood, 10.0),
        _ => return None,
    };
    Some((class, t.get("population").and_then(population).or_else(|| populations.of(t.get("wikidata")?)).unwrap_or(uncounted)))
}

/// A place label's class and priority, by its people, or as many as it
/// counts for as a seat (`places::Seats`).
pub fn place_label(t: &TagView, populations: &crate::places::Populations, seat: Option<f64>) -> Option<(LabelClass, u16)> {
    let (class, people) = place_people(t, populations)?;
    Some((class, annaiki_format::class::place_priority(seat.map_or(people, |s| s.max(people)))))
}

/// A `population` as written: "12345", "12,345", "12 345", "1.234.567",
/// "~5000", "5000 (2010)". None for none.
pub fn population(v: &str) -> Option<f64> {
    let v = v.trim_start_matches(['~', '≈', ' ']);
    let mut digits = String::new();
    let mut group = 0;
    let mut chars = v.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '0'..='9' => {
                digits.push(c);
                group += 1;
            }
            // A thousands separator: three digits follow it.
            ',' | '.' | ' ' | '\u{a0}' | '\'' if !digits.is_empty() => {
                let ahead: String = chars.clone().take(4).collect();
                let three = ahead.chars().take(3).all(|c| c.is_ascii_digit()) && ahead.chars().count() >= 3 && !ahead.chars().nth(3).is_some_and(|c| c.is_ascii_digit());
                if !three || group > 3 {
                    break;
                }
                group = 0;
            }
            _ => break,
        }
    }
    digits.parse::<f64>().ok().filter(|&p| p > 0.0)
}

/// A label at a point: a node, or a representative point of an area.
#[derive(Clone, Debug)]
pub struct PointSpec {
    pub class: LabelClass,
    pub priority: u16,
    pub text: Option<Arc<str>>,
    pub icon: u8,
    /// A landmark drivers find their way by (see [`cue`]).
    pub cue: bool,
}

/// Whether a place is one drivers find their way by at a turn: what Japan's
/// car navigation names there (convenience stores, filling stations, fast
/// food and restaurant chains: 「○○が目印です」), other chains' outlets by
/// their brand, and the civic buildings that stay put.
fn cue(t: &TagView) -> bool {
    let branded = t.get("brand").is_some() || t.get("brand:wikidata").is_some();
    match (t.get("amenity"), t.get("shop")) {
        (Some("fuel" | "police" | "fire_station" | "post_office" | "hospital" | "school" | "university" | "townhall" | "place_of_worship"), _) => true,
        (Some("fast_food" | "restaurant" | "bank" | "pharmacy"), _) => branded,
        (_, Some("supermarket")) => true,
        (_, Some("convenience" | "chemist" | "doityourself" | "car" | "car_repair" | "car_parts")) => branded,
        _ => t.is("leisure", "stadium"),
    }
}

/// Whether something named is a place people go to: a shop, a business,
/// somewhere to eat, stay or be seen. Not street furniture.
fn business(t: &TagView) -> bool {
    let has = |k| t.get(k).is_some_and(|v| v != "no");
    if has("shop") || has("craft") || has("office") || has("healthcare") {
        return true;
    }
    if let Some(v) = t.get("amenity") {
        return !matches!(
            v,
            "bench" | "shelter" | "waste_basket" | "waste_disposal" | "recycling" | "vending_machine" | "atm"
                | "bicycle_parking" | "motorcycle_parking" | "parking_space" | "post_box" | "telephone"
                | "drinking_water" | "toilets" | "fountain" | "clock" | "loading_dock" | "grave_yard"
                | "charging_station" | "bicycle_rental" | "hunting_stand" | "letter_box"
        );
    }
    if let Some(v) = t.get("tourism") {
        return !matches!(v, "information" | "viewpoint" | "picnic_site" | "camp_pitch");
    }
    matches!(
        t.get("leisure"),
        Some(
            "fitness_centre" | "sports_centre" | "bowling_alley" | "amusement_arcade" | "water_park" | "ice_rink"
                | "dance" | "escape_game" | "miniature_golf" | "trampoline_park" | "marina" | "sauna" | "golf_course"
        )
    )
}

/// Point labels for a node or area: POIs with icons, names of parks, water
/// and buildings, and house numbers.
pub fn point_labels(t: &TagView, area: Option<FillClass>) -> Vec<PointSpec> {
    let mut out = Vec::new();
    let name: Option<Arc<str>> = t.get("name").map(Into::into);
    let is_cue = cue(t);
    let mut spec = |class, priority, text: Option<Arc<str>>, icon| out.push(PointSpec { class, priority, text, icon, cue: is_cue && class == LabelClass::Poi });
    let transit = if t.is("amenity", "bus_station") || (t.is("public_transport", "station") && t.is("bus", "yes")) {
        Some(ICON_BUS)
    } else if matches!(t.get("railway"), Some("station" | "halt")) && !t.is("station", "subway") {
        Some(if t.is("station", "light_rail") || t.is("tram", "yes") { ICON_TRAM } else { ICON_RAIL })
    } else if t.is("railway", "tram_stop") {
        Some(ICON_TRAM)
    } else {
        None
    };
    if let Some(icon) = transit {
        spec(LabelClass::Transit, 20000, name.clone(), icon);
    } else if t.is("amenity", "parking_entrance") {
        spec(LabelClass::Parking, 9500, None, ICON_PARKING_ENTRANCE);
    } else if t.is("amenity", "parking") {
        if !matches!(t.get("parking"), Some("underground" | "street_side" | "lane")) && !t.is("access", "private") {
            // Garages by name; lots just get the sign.
            let text = if area == Some(FillClass::ParkingGarage) { name.clone() } else { None };
            spec(LabelClass::Parking, 9000, text, ICON_PARKING);
        }
    } else if matches!(area, Some(FillClass::Water)) {
        if let Some(n) = &name {
            spec(LabelClass::Water, 12000, Some(n.clone()), ICON_NONE);
        }
    } else if matches!(area, Some(FillClass::Park | FillClass::Plaza | FillClass::Cemetery)) {
        if let Some(n) = &name {
            spec(LabelClass::Park, 11000, Some(n.clone()), ICON_NONE);
        }
    } else if area.is_none() && (t.is("highway", "traffic_signals") || t.is("junction", "yes")) {
        if let Some(n) = &name {
            spec(LabelClass::Junction, 10500, Some(n.clone()), ICON_NONE);
        }
    } else if let Some(n) = &name {
        let landmark = matches!(
            t.get("amenity"),
            Some(
                "place_of_worship" | "school" | "hospital" | "townhall" | "library" | "police" | "fire_station"
                    | "post_office" | "university" | "college" | "theatre" | "cinema" | "fuel" | "courthouse"
                    | "arts_centre" | "community_centre"
            )
        ) || matches!(t.get("tourism"), Some("museum" | "hotel" | "attraction" | "gallery"))
            || t.is("shop", "supermarket")
            || t.is("leisure", "stadium");
        if landmark {
            spec(LabelClass::Poi, 10000, Some(n.clone()), ICON_DOT);
        } else if business(t) {
            // However it's drawn: a point, a building, or an outline alone.
            spec(LabelClass::Poi, 7000, Some(n.clone()), ICON_DOT);
        } else if area == Some(FillClass::Building) {
            // Named buildings are the landmarks drivers see.
            spec(LabelClass::Landmark, 8000, Some(n.clone()), ICON_NONE);
        }
    }
    if matches!(area, Some(FillClass::Building) | None)
        && let Some(n) = t.get("addr:housenumber")
    {
        spec(LabelClass::HouseNumber, 100, Some(n.into()), ICON_NONE);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn populations_as_written() {
        for (v, p) in [("12345", 12345.0), ("12,345", 12345.0), ("12 345", 12345.0), ("1.234.567", 1234567.0), ("~5000", 5000.0), ("5000 (2010)", 5000.0), ("1'234", 1234.0), ("12.5", 12.0)] {
            assert_eq!(population(v), Some(p), "{v}");
        }
        for v in ["", "0", "unknown", "-"] {
            assert_eq!(population(v), None, "{v}");
        }
    }
}
