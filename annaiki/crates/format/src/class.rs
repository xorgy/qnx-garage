//! Feature classes: the vocabulary tiles and styles share. The tile builder
//! maps OSM tags onto these; the renderer's style gives each one its look.

macro_rules! classes {
    ($kind:ident { $($(#[$doc:meta])* $name:ident = $min:expr),* $(,)? }) => {
        #[repr(u8)]
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
        pub enum $kind { $($(#[$doc])* $name),* }

        impl $kind {
            pub const ALL: &[$kind] = &[$($kind::$name),*];
            pub const COUNT: usize = Self::ALL.len();

            /// The lowest zoom tiles include this class at.
            pub fn min_zoom(self) -> u8 {
                match self { $($kind::$name => $min),* }
            }

            pub fn from_u8(v: u8) -> Option<Self> {
                Self::ALL.get(v as usize).copied()
            }
        }
    };
}

classes!(FillClass {
    Farmland = 10,
    Grass = 10,
    Wood = 8,
    Wetland = 10,
    Residential = 10,
    Commercial = 11,
    Industrial = 11,
    Institutional = 12,
    Cemetery = 12,
    Park = 9,
    Pitch = 13,
    Parking = 13,
    Airport = 9,
    Beach = 11,
    /// Pedestrian squares and plazas.
    Plaza = 14,
    Water = 0,
    Building = 14,
    /// Multi-storey parking: a building, coloured as parking.
    ParkingGarage = 14,
    /// Land, from the coastline: where an archive has it, the ground beyond
    /// it is sea.
    Land = 0,
});

classes!(LineClass {
    // Water first: drawn beneath every road.
    River = 8,
    Stream = 12,
    Pier = 14,
    Path = 14,
    Track = 13,
    /// Parking aisles and driveways.
    ServiceMinor = 15,
    Service = 13,
    Minor = 12,
    Tertiary = 10,
    Secondary = 9,
    Primary = 7,
    Trunk = 6,
    Motorway = 4,
    Rail = 10,
    Tram = 13,
    Runway = 10,
    BoundaryCounty = 8,
    BoundaryState = 2,
    BoundaryCountry = 0,
});

classes!(LabelClass {
    City = 4,
    Town = 8,
    Village = 10,
    Hamlet = 12,
    Suburb = 12,
    Neighbourhood = 14,
    Street = 13,
    Water = 5,
    Park = 14,
    Poi = 15,
    Transit = 14,
    Parking = 14,
    /// Named buildings.
    Landmark = 14,
    HouseNumber = 14,
    /// Route shields along a road; the label's text is a route list.
    Shield = 4,
    /// Intersections by name (交差点名): signals and junctions.
    Junction = 15,
});

/// Whether a class names a settlement, its name ranked, sized and first
/// shown by its population (in archives with
/// [`crate::archive::FLAG_POPULATION`]).
pub fn is_settlement(class: LabelClass) -> bool {
    matches!(class, LabelClass::City | LabelClass::Town | LabelClass::Village | LabelClass::Hamlet)
}

/// A place's priority for its population, on the scale shields' are set
/// against: a thousand people's 32000, each tenfold 4000 more.
pub fn place_priority(population: f64) -> u16 {
    (20000.0 + 4000.0 * population.max(1.0).log10()).min(60000.0) as u16
}

/// The population a place's priority stands for.
pub fn place_population(priority: u16) -> f64 {
    10f64.powf((priority as f64 - 20000.0) / 4000.0)
}

/// The display zoom a settlement's name is shown from: a thousand
/// people's from 10.5, each tenfold two zooms sooner.
pub fn place_shown_from(population: f64) -> f64 {
    (16.5 - 2.0 * population.max(1.0).log10()).clamp(3.0, 14.0)
}

/// A settlement's name's size, px: a thousand people's 12, each tenfold 3
/// larger.
pub fn place_px(population: f64) -> f32 {
    (12.0 + 3.0 * (population.max(1.0).log10() as f32 - 3.0)).clamp(11.0, 26.0)
}

/// How far below a freeway's a shield stands against settlements' names,
/// in tenfolds of their population, by its route's first zoom
/// (`signs::shield_min_zoom`): a freeway's none, a minor route's two.
pub fn shield_step(route_zoom: u8) -> f64 {
    match route_zoom {
        ..=4 => 0.0,
        ..=7 => 0.5,
        ..=9 => 1.0,
        ..=10 => 1.5,
        _ => 2.0,
    }
}

/// A shield's priority at a display zoom: over the names of settlements
/// smaller than, for a freeway's, 100,000 people at zoom 7 and a quarter
/// tenfold fewer each zoom in, a lesser route's `step` tenfolds fewer.
pub fn shield_priority(zoom: f64, step: f64) -> u16 {
    place_priority(10f64.powf(5.0 - 0.25 * (zoom - 7.0) - step))
}

/// The class whose look a settlement of a population takes.
pub fn settlement_class(population: f64) -> LabelClass {
    match population {
        p if p >= 100_000.0 => LabelClass::City,
        p if p >= 10_000.0 => LabelClass::Town,
        p if p >= 1_000.0 => LabelClass::Village,
        _ => LabelClass::Hamlet,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A priority gives back the population it was made from, near enough
    /// to rank and size by.
    #[test]
    fn places_by_population() {
        for people in [20.0, 1_000.0, 56_000.0, 8_800_000.0] {
            let back = place_population(place_priority(people));
            assert!((back / people - 1.0).abs() < 0.01, "{people}: {back}");
        }
        assert_eq!(place_priority(1_000.0), 32000);
        assert_eq!(place_shown_from(1_000.0), 10.5);
        assert_eq!(place_px(1_000.0), 12.0);
        assert!(place_priority(1e12) <= 60000);
        assert_eq!(settlement_class(place_population(place_priority(250_000.0))), LabelClass::City);
        // At zoom 7 a freeway's shield gives way to a city of 120,000, a
        // US route's to a town of 40,000.
        assert!(shield_priority(7.0, shield_step(4)) < place_priority(120_000.0));
        assert!(shield_priority(7.0, shield_step(4)) > place_priority(80_000.0));
        assert!(shield_priority(7.0, shield_step(7)) < place_priority(40_000.0));
    }
}
