//! The tile archive: which zooms have tiles, what each tile's batches and
//! labels hold and from which zoom, shields, the land flag and the exits.
//! Skipped without the tile build's assets.

use annaiki_format::abbrev::abbreviate;
use annaiki_format::archive::{Archive, FLAG_LAND};
use annaiki_format::class::{FillClass, LabelClass, LineClass};
use annaiki_format::font::{ICON_BUS, ICON_DOT, ICON_MASK, ICON_NONE, ICON_PARKING, ICON_PARKING_ENTRANCE, ICON_RAIL, LABEL_CUE};
use annaiki_format::signs::{
    SHIELD_COUNTY, SHIELD_INTERSTATE, SHIELD_JP_EXPRESSWAY, SHIELD_MI_TRUNKLINE, SHIELD_ON_ETR, SHIELD_ON_MUNICIPAL, SHIELD_ON_TERTIARY, SHIELD_STATE, SHIELD_US, decode_routes, signed_in,
};
use annaiki_format::tile::{EXTENT, KIND_FILL, LEVEL_GROUND, PATH_UNITS_ZOOM, STRUCT_BRIDGE, STRUCT_GROUND, STRUCT_TUNNEL, TileId, TileView};
use annaiki_format::{codec, exits};
use annaiki_itest::pbf::Kind;
use annaiki_itest::*;
use annaiki_tilegen::geom::project;
use annaiki_tilegen::region::Region;
use annaiki_tilegen::text::Shaper;
use std::collections::BTreeSet;
use std::sync::LazyLock;

const ZOOMS: [u8; 7] = [2, 4, 6, 8, 10, 12, 14];

/// A label as a tile holds it, its text read back where it has one.
#[derive(Debug, Clone)]
struct Label {
    class: LabelClass,
    priority: u16,
    icon: u8,
    /// A landmark kept along a route being driven.
    cue: bool,
    glyphs: Vec<u16>,
    /// Each glyph's pen x: what the text was shaped to, as atlas ids are
    /// given in the order glyphs are first used.
    pens: Vec<i16>,
    /// A shield's route list.
    routes: String,
    /// A point label's own first display zoom.
    shown_from: Option<f64>,
    /// A path label's first point in the world (Web Mercator) and where it
    /// starts along its chain.
    path: Option<([f64; 2], u32)>,
}

#[derive(Default, Debug)]
struct Tile {
    fills: BTreeSet<FillClass>,
    /// Class, structure, level.
    lines: BTreeSet<(LineClass, u8, u8)>,
    labels: Vec<Label>,
}

struct Tiles {
    _fix: Fixture,
    archive: Archive<'static>,
}

static SHAPER: LazyLock<Option<std::sync::Mutex<Shaper>>> =
    LazyLock::new(|| fixture::tile_assets().map(|o| std::sync::Mutex::new(Shaper::load(&o.fonts))));

/// The pen x of each glyph a label of `text` is shaped to.
fn shaped(text: &str) -> Vec<i16> {
    SHAPER.as_ref().unwrap().lock().unwrap().shape(text).0.iter().map(|g| g.x).collect()
}

/// The tile at zoom `z` holding `ll`.
fn tile_of(ll: [f64; 2], z: u8) -> TileId {
    let p = project(e7(ll));
    let n = (1u32 << z) as f64;
    TileId::new(z, (p[0] * n) as u32, (p[1] * n) as u32)
}

impl Tiles {
    fn build(m: &Map) -> Option<Self> {
        let fix = Fixture::build_with_tiles(m)?;
        let archive = fix.archive().unwrap();
        Some(Tiles { _fix: fix, archive })
    }

    fn build_in(m: &Map, region: &Region) -> Option<Self> {
        let fix = Fixture::build_with_tiles_in(m, Some(region))?;
        let archive = fix.archive().unwrap();
        Some(Tiles { _fix: fix, archive })
    }

    fn tile(&self, id: TileId) -> Option<Tile> {
        let (compressed, raw) = self.archive.get(id)?;
        let mut buf = zstd::bulk::decompress(compressed, raw).expect("decompress");
        if self.archive.meta.codec == 1 {
            codec::decode(&mut buf, &mut Vec::new());
        }
        let v = TileView::new(&buf).expect("tile payload");
        let mut t = Tile::default();
        for b in v.batches {
            if b.kind == KIND_FILL {
                t.fills.insert(FillClass::from_u8(b.class).unwrap());
            } else {
                t.lines.insert((LineClass::from_u8(b.class).unwrap(), b.structure, b.level));
            }
        }
        let scale = (1u64 << id.z) as f64 * EXTENT as f64;
        for l in v.labels {
            let class = LabelClass::from_u8(l.class).unwrap();
            let (glyphs, pens, routes) = if class == LabelClass::Shield {
                let s = l.glyphs_offset as usize;
                (Vec::new(), Vec::new(), String::from_utf8(buf[s..s + l.glyph_count as usize].to_vec()).unwrap())
            } else {
                let run = v.glyphs(l);
                (run.iter().map(|g| g.id).collect(), run.iter().map(|g| g.x).collect(), String::new())
            };
            let path = (l.path_count > 0).then(|| {
                let p = v.points(l.path_offset, 1)[0];
                ([(id.x as f64 * EXTENT as f64 + p[0] as f64) / scale, (id.y as f64 * EXTENT as f64 + p[1] as f64) / scale], l.path_start)
            });
            t.labels.push(Label { class, priority: l.priority, icon: l.flags & ICON_MASK, cue: l.flags & LABEL_CUE != 0, glyphs, pens, routes, path, shown_from: l.shown_from() });
        }
        Some(t)
    }

    /// Every tile at zoom `z`, merged.
    fn at(&self, z: u8) -> Tile {
        let mut all = Tile::default();
        for e in self.archive.entries() {
            let id = TileId::from_key(e.key);
            if id.z == z {
                let t = self.tile(id).unwrap();
                all.fills.extend(t.fills);
                all.lines.extend(t.lines);
                all.labels.extend(t.labels);
            }
        }
        all
    }

    fn zooms(&self) -> BTreeSet<u8> {
        self.archive.entries().iter().map(|e| TileId::from_key(e.key).z).collect()
    }
}

impl Tile {
    fn has_line(&self, class: LineClass) -> bool {
        self.lines.iter().any(|l| l.0 == class)
    }

    /// Labels reading `text`.
    fn named(&self, text: &str) -> Vec<&Label> {
        let g = shaped(text);
        self.labels.iter().filter(|l| l.class != LabelClass::Shield && !l.pens.is_empty() && l.pens == g).collect()
    }

    fn one(&self, text: &str) -> &Label {
        let l = self.named(text);
        assert!(!l.is_empty(), "no label {text:?}");
        assert!(l.windows(2).all(|w| w[0].class == w[1].class && w[0].priority == w[1].priority), "{text:?}: {l:?}");
        l[0]
    }

    fn shows(&self, text: &str) -> bool {
        !self.named(text).is_empty()
    }

    /// The shields' routes, as (kind, number).
    fn shields(&self) -> BTreeSet<(u8, String)> {
        self.labels.iter().filter(|l| l.class == LabelClass::Shield).flat_map(|l| decode_routes(&l.routes)).map(|r| (r.kind, r.number)).collect()
    }
}

/// Where things are, metres east and north of the map's origin.
fn at(east: f64, north: f64) -> [f64; 2] {
    Map::grid(1.0, "a").offset(Map::ORIGIN, east, north)
}

/// A small town with something of every kind the map draws and labels.
static TOWN: LazyLock<Option<Tiles>> = LazyLock::new(|| {
    let mut m = Map::grid(1.0, "");
    let node = |m: &mut Map, e: f64, n: f64| m.node_at(at(e, n));
    // Main Street, two ways end to end, carrying US 127.
    let (n0, n1, n2) = (node(&mut m, 0.0, 0.0), node(&mut m, 1000.0, 0.0), node(&mut m, 2400.0, 0.0));
    let main = [
        m.way_ids(&[n0, n1], &[("highway", "primary"), ("name", "Main Street")]),
        m.way_ids(&[n1, n2], &[("highway", "primary"), ("name", "Main Street")]),
    ];
    m.relation(&[(Kind::Way, main[0], ""), (Kind::Way, main[1], "")], &[("type", "route"), ("route", "road"), ("network", "US:US"), ("ref", "127")]);
    let n3 = node(&mut m, 1000.0, -1200.0);
    m.way_ids(&[n1, n3], &[("highway", "residential"), ("name", "Oak Street")]);
    // I 96, an exit and its ramp to M 21.
    let f0 = node(&mut m, -3000.0, -3000.0);
    let fj = m.point(at(2000.0, -3000.0), &[("highway", "motorway_junction"), ("ref", "5")]);
    let f1 = node(&mut m, 6000.0, -3000.0);
    m.way_ids(&[f0, fj, f1], &[("highway", "motorway"), ("ref", "I 96")]);
    let r1 = node(&mut m, 2400.0, -2700.0);
    let x = node(&mut m, 2400.0, -2400.0);
    m.way_ids(&[fj, r1, x], &[("highway", "motorway_link"), ("destination", "Testville")]);
    m.way_ids(&[x, n2], &[("highway", "secondary"), ("name", "Exit Road"), ("ref", "M 21")]);
    m.way_at(&[at(-1000.0, 0.0), at(-1000.0, -2000.0)], &[("highway", "tertiary"), ("name", "County Line Road"), ("ref", "CR 10")]);
    m.way_at(&[at(200.0, -200.0), at(600.0, -200.0)], &[("highway", "service")]);
    m.way_at(&[at(200.0, -300.0), at(600.0, -300.0)], &[("highway", "service"), ("service", "parking_aisle")]);
    m.way_at(&[at(0.0, -600.0), at(600.0, -600.0)], &[("highway", "residential"), ("name", "High Street"), ("bridge", "yes")]);
    m.way_at(&[at(0.0, -700.0), at(600.0, -700.0)], &[("highway", "residential"), ("name", "Low Street"), ("tunnel", "yes")]);
    m.way_at(&[at(0.0, -800.0), at(600.0, -800.0)], &[("highway", "residential"), ("name", "Sky Road"), ("bridge", "yes"), ("layer", "2")]);
    m.way_at(&[at(0.0, -1500.0), at(2400.0, -1500.0)], &[("railway", "rail")]);
    m.way_at(&[at(-500.0, 500.0), at(3000.0, 500.0)], &[("waterway", "river"), ("name", "Grand River")]);
    m.way_at(&[at(-500.0, 900.0), at(3000.0, 900.0)], &[("waterway", "stream"), ("name", "Mill Creek")]);
    m.way_at(&[at(0.0, -2000.0), at(2000.0, -2000.0)], &[("highway", "residential"), ("name", "Back Lane"), ("ref", "M 99")]);
    // Fills.
    m.area(at(1500.0, 300.0), 200.0, 150.0, &[("natural", "water"), ("name", "Mill Pond")]);
    m.area(at(1600.0, -600.0), 300.0, 300.0, &[("leisure", "park"), ("name", "City Park")]);
    m.area(at(500.0, -900.0), 400.0, 400.0, &[("landuse", "residential")]);
    m.area(at(2100.0, -1000.0), 300.0, 300.0, &[("landuse", "commercial")]);
    m.area(at(-1500.0, -1000.0), 500.0, 500.0, &[("landuse", "farmland")]);
    m.area(at(-1500.0, 500.0), 400.0, 400.0, &[("natural", "wood")]);
    m.area(at(300.0, -100.0), 80.0, 60.0, &[("amenity", "parking")]);
    m.area(at(700.0, -100.0), 60.0, 60.0, &[("amenity", "parking"), ("parking", "multi-storey"), ("name", "Center Garage")]);
    m.point(at(700.0, -140.0), &[("amenity", "parking_entrance")]);
    // A two-car lot.
    m.area(at(300.0, -400.0), 6.0, 5.0, &[("amenity", "parking")]);
    // Buildings and places of business, mapped every way they are.
    m.area(at(100.0, -50.0), 20.0, 20.0, &[("building", "yes")]);
    m.area(at(1200.0, -100.0), 40.0, 40.0, &[("building", "yes"), ("name", "Union Hall")]);
    m.area(at(1300.0, -100.0), 30.0, 30.0, &[("building", "yes"), ("amenity", "cafe"), ("name", "Waypoint Coffee Co")]);
    m.area(at(1400.0, -100.0), 40.0, 40.0, &[("amenity", "restaurant"), ("name", "Outline Pizza")]);
    let outer = m.area(at(1500.0, -100.0), 40.0, 40.0, &[]);
    m.relation(&[(Kind::Way, outer, "outer")], &[("type", "multipolygon"), ("amenity", "restaurant"), ("name", "Multi Diner")]);
    m.point(at(1600.0, -50.0), &[("shop", "bakery"), ("name", "Point Bakery")]);
    m.point(at(1700.0, -50.0), &[("amenity", "library"), ("name", "Town Library")]);
    m.point(at(1800.0, -50.0), &[("amenity", "bench"), ("name", "Memorial Bench")]);
    m.area(at(1900.0, -100.0), 20.0, 20.0, &[("building", "yes"), ("addr:housenumber", "45")]);
    m.point(at(1950.0, -50.0), &[("addr:housenumber", "123")]);
    m.point(at(2050.0, -50.0), &[("shop", "convenience"), ("brand", "Corner Mart"), ("name", "Corner Mart")]);
    m.point(at(2150.0, -50.0), &[("highway", "traffic_signals"), ("name", "Five Corners")]);
    // Transit and places.
    m.point(at(1200.0, -1500.0), &[("railway", "station"), ("name", "Union Station")]);
    m.point(at(1300.0, -1450.0), &[("amenity", "bus_station"), ("name", "Central Bus")]);
    m.point(at(500.0, 200.0), &[("place", "city"), ("name", "Bigton"), ("population", "100000")]);
    m.point(at(-200.0, 200.0), &[("place", "town"), ("name", "Midtown"), ("population", "12,000")]);
    m.point(at(2000.0, 200.0), &[("place", "village"), ("name", "Smallville"), ("population", "900")]);
    m.point(at(-500.0, -500.0), &[("place", "hamlet"), ("name", "Tiny"), ("population", "60")]);
    m.point(at(800.0, -400.0), &[("place", "neighbourhood"), ("name", "Old Town")]);
    Tiles::build(&m)
});

/// The middle of a 20 km lake, far enough from the island that they share
/// no tile from zoom 6.
static BIG_LAKE: LazyLock<[f64; 2]> = LazyLock::new(|| at(1_000_000.0, 0.0));

/// A 5 km island of coastline, a large lake 1000 km off and a pond.
static WATER: LazyLock<Option<Tiles>> = LazyLock::new(|| {
    let mut m = Map::grid(1.0, "");
    let ring = [at(0.0, 0.0), at(5000.0, 0.0), at(5000.0, 5000.0), at(0.0, 5000.0), at(0.0, 0.0)];
    m.way_at(&ring, &[("natural", "coastline")]);
    m.area(*BIG_LAKE, 20_000.0, 20_000.0, &[("natural", "water"), ("name", "Big Lake")]);
    m.area(at(2500.0, 2500.0), 300.0, 300.0, &[("natural", "water"), ("name", "Tarn")]);
    m.way_at(&[at(500.0, 500.0), at(4500.0, 500.0)], &[("highway", "primary"), ("name", "Shore Road")]);
    Tiles::build(&m)
});

/// Long roads of each class with their routes, and a ramp on its own.
static ROUTES: LazyLock<Option<Tiles>> = LazyLock::new(|| {
    let mut m = Map::grid(1.0, "");
    let road = |m: &mut Map, north: f64, t: &[(&str, &str)]| m.way_at(&[at(-30_000.0, north), at(30_000.0, north)], t);
    road(&mut m, 10_000.0, &[("highway", "motorway"), ("ref", "I 69")]);
    let us = road(&mut m, 12_000.0, &[("highway", "primary"), ("name", "Long Avenue")]);
    m.relation(&[(Kind::Way, us, "")], &[("type", "route"), ("route", "road"), ("network", "US:US"), ("ref", "27")]);
    road(&mut m, 14_000.0, &[("highway", "secondary"), ("name", "State Road"), ("ref", "M 46")]);
    road(&mut m, 16_000.0, &[("highway", "tertiary"), ("name", "County Road"), ("ref", "CR 7")]);
    m.way_at(&[at(300_000.0, 0.0), at(301_000.0, 0.0)], &[("highway", "motorway_link")]);
    Tiles::build(&m)
});

/// A box to cut a map to, by its corners, with a margin reaching about
/// 4 km out east and west and 5.5 km north and south.
fn cut_to(min: [f64; 2], max: [f64; 2]) -> Region {
    let ring = [at(min[0], min[1]), at(max[0], min[1]), at(max[0], max[1]), at(min[0], max[1])];
    let lines: String = ring.iter().map(|p| format!("  {} {}\n", p[0], p[1])).collect();
    Region::poly(&format!("box\n1\n{lines}END\nEND\n"), 0.05).unwrap()
}

/// A 20 km shore cut open by the region's west edge, whose east side has
/// a 2 km stretch retagged off the coastline.
static BROKEN_COAST: LazyLock<Option<Tiles>> = LazyLock::new(|| {
    let mut m = Map::grid(1.0, "");
    m.way_at(&[at(-30_000.0, 0.0), at(2_000.0, 0.0), at(20_000.0, 0.0), at(20_000.0, 9_000.0)], &[("natural", "coastline")]);
    m.way_at(&[at(20_000.0, 9_000.0), at(20_000.0, 11_000.0)], &[("highway", "service"), ("service", "parking_aisle")]);
    m.way_at(&[at(20_000.0, 11_000.0), at(20_000.0, 20_000.0), at(2_000.0, 20_000.0), at(-30_000.0, 20_000.0)], &[("natural", "coastline")]);
    Tiles::build_in(&m, &cut_to([5_000.0, -10_000.0], [60_000.0, 30_000.0]))
});

/// Two shores across a 4 km strait running north, with a pier in it, each
/// cut open by the region's north and south edges: the west shore's end and
/// the east shore's start face each other across the strait's north end.
static CUT_COASTS: LazyLock<Option<Tiles>> = LazyLock::new(|| {
    let mut m = Map::grid(1.0, "");
    m.way_at(&[at(-15_000.0, -13_000.0), at(0.0, -8_000.0), at(0.0, 13_000.0)], &[("natural", "coastline")]);
    m.way_at(&[at(4_000.0, 13_000.0), at(4_000.0, -8_000.0), at(19_000.0, -13_000.0)], &[("natural", "coastline")]);
    m.way_at(&[at(2_000.0, 0.0), at(2_000.0, 100.0)], &[("man_made", "pier")]);
    Tiles::build_in(&m, &cut_to([-20_000.0, -10_000.0], [24_000.0, 10_000.0]))
});

/// A 5 km island of coastline with a road on it and a pier off it.
static COAST: LazyLock<Option<Tiles>> = LazyLock::new(|| {
    let mut m = Map::grid(1.0, "");
    let ring = [at(0.0, 0.0), at(5000.0, 0.0), at(5000.0, 5000.0), at(0.0, 5000.0), at(0.0, 0.0)];
    m.way_at(&ring, &[("natural", "coastline")]);
    m.way_at(&[at(500.0, 500.0), at(4500.0, 500.0)], &[("highway", "primary"), ("name", "Shore Road")]);
    m.way_at(&[at(8000.0, 2500.0), at(8100.0, 2500.0)], &[("man_made", "pier")]);
    Tiles::build(&m)
});

macro_rules! tiles {
    ($t:expr) => {
        match $t.as_ref() {
            Some(t) => t,
            None => {
                eprintln!("skipped: no tile build assets on this machine");
                return;
            }
        }
    };
}

mod data_zooms {
    use super::*;

    /// An archive built with the default data zooms.
    /// Tiles exist at those zooms and no others, and the archive lists them.
    #[test]
    fn tiles_only_at_listed_zooms() {
        let t = tiles!(WATER);
        assert_eq!(t.zooms(), ZOOMS.into_iter().collect());
        assert_eq!(t.archive.meta.data_zooms(), ZOOMS);
        assert_eq!((t.archive.meta.min_zoom, t.archive.meta.max_zoom), (2, 14));
    }

    /// A lake at each zoom.
    /// One tile covers it at every listed zoom, and none at the zooms between.
    #[test]
    fn a_place_has_one_tile_per_level() {
        let t = tiles!(WATER);
        for z in 1..=15 {
            assert_eq!(t.archive.get(tile_of(*BIG_LAKE, z)).is_some(), ZOOMS.contains(&z), "zoom {z}");
        }
    }

    /// A town with nothing big enough to see from space.
    /// It has no tiles at zoom 2: empty tiles aren't stored.
    #[test]
    fn empty_tiles_not_stored() {
        let t = tiles!(TOWN);
        assert!(!t.zooms().contains(&2));
        assert!(t.zooms().contains(&4));
    }

    /// The archive's bounds and tile count.
    /// The bounds hold every road; the count is the directory's.
    #[test]
    fn bounds_and_count() {
        let t = tiles!(TOWN);
        let b = t.archive.meta.bounds;
        for p in [at(-3000.0, -3000.0), at(6000.0, -3000.0), at(3000.0, 500.0)] {
            let c = e7(p);
            assert!(c[0] >= b[0] - 1 && c[0] <= b[2] + 1 && c[1] >= b[1] - 1 && c[1] <= b[3] + 1, "{p:?} outside {b:?}");
        }
        assert_eq!(t.archive.meta.tile_count as usize, t.archive.len());
    }
}

mod fills {
    use super::*;

    /// Water, wood, park and land use at the deepest zoom.
    /// Each has its fill class.
    #[test]
    fn land_use_and_water() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        for c in [FillClass::Water, FillClass::Wood, FillClass::Park, FillClass::Residential, FillClass::Commercial, FillClass::Farmland] {
            assert!(z14.fills.contains(&c), "{c:?} missing: {:?}", z14.fills);
        }
    }

    /// Buildings, a surface lot and a multi-storey garage.
    /// Buildings and the garage are drawn as such, the lot as parking.
    #[test]
    fn buildings_and_parking() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        for c in [FillClass::Building, FillClass::Parking, FillClass::ParkingGarage] {
            assert!(z14.fills.contains(&c), "{c:?} missing: {:?}", z14.fills);
        }
    }

    /// Classes by zoom: wood from 8, residential from 10, parking from 13,
    /// buildings from 14.
    /// Each is in the tiles serving its first zoom and not those before.
    #[test]
    fn fills_come_in_by_zoom() {
        let t = tiles!(TOWN);
        for (class, first) in [(FillClass::Wood, 8), (FillClass::Residential, 10), (FillClass::Parking, 12), (FillClass::Building, 14)] {
            for z in ZOOMS {
                assert_eq!(t.at(z).fills.contains(&class), z >= first, "{class:?} at {z}");
            }
        }
    }
}

mod lakes {
    use super::*;

    /// A 20 km lake.
    /// Kept at every data zoom, down to 2.
    #[test]
    fn large_lake_kept_at_every_zoom() {
        let t = tiles!(WATER);
        for z in ZOOMS {
            let tile = t.tile(tile_of(*BIG_LAKE, z)).unwrap();
            assert!(tile.fills.contains(&FillClass::Water), "Big Lake at {z}");
        }
    }

    /// A 300 m pond, the only water within hundreds of kilometres.
    /// Too small to see at zoom 6, it's left out there; from 8 it's kept.
    #[test]
    fn small_pond_kept_by_size() {
        let t = tiles!(WATER);
        for z in [6, 8, 10, 12, 14] {
            let tile = t.tile(tile_of(at(2500.0, 2500.0), z)).unwrap();
            assert_eq!(tile.fills.contains(&FillClass::Water), z >= 8, "Tarn at {z}");
        }
    }

    /// Named water bodies.
    /// Each has a water label at the class's priority; a 20 km lake's comes
    /// in at 8, once it's big enough on screen to hold its name.
    #[test]
    fn water_labelled() {
        let t = tiles!(WATER);
        let l = t.at(14).one("Tarn").clone();
        assert_eq!((l.class, l.priority, l.icon), (LabelClass::Water, 12000, ICON_NONE));
        assert!(t.at(14).shows("Big Lake") && t.at(8).shows("Big Lake"));
        assert!(!t.at(6).shows("Big Lake"));
    }
}

mod coast {
    use super::*;

    /// A map whose coastline rings an island.
    /// The archive says land is drawn, and the island is a land fill from
    /// zoom 6, where it's big enough to see.
    #[test]
    fn coastline_gives_land() {
        let t = tiles!(COAST);
        assert_ne!(t.archive.meta.flags & FLAG_LAND, 0);
        for z in [6, 8, 10, 12, 14] {
            assert!(t.tile(tile_of(at(2500.0, 2500.0), z)).unwrap().fills.contains(&FillClass::Land), "land at {z}");
        }
    }

    /// Off the island, at a pier in the sea.
    /// No land there.
    #[test]
    fn sea_beyond_the_coast() {
        let t = tiles!(COAST);
        let sea = t.tile(tile_of(at(8050.0, 2500.0), 14)).unwrap();
        assert!(!sea.fills.contains(&FillClass::Land));
        assert!(sea.lines.iter().any(|l| l.0 == LineClass::Pier));
    }

    /// A shore cut open at the region's edge and broken within it.
    /// The break is bridged and the edge closed: the land behind both is
    /// land.
    #[test]
    fn broken_coast_bridged() {
        let t = tiles!(BROKEN_COAST);
        assert!(t.tile(tile_of(at(8_000.0, 10_000.0), 14)).unwrap().fills.contains(&FillClass::Land));
    }

    /// Two shores cut open at the region's edges, near each other there.
    /// Each is closed on itself, not joined to the other: both are land,
    /// the strait between them sea.
    #[test]
    fn cut_coasts_kept_apart() {
        let t = tiles!(CUT_COASTS);
        let land = |e: f64| t.tile(tile_of(at(e, 0.0), 14)).unwrap().fills.contains(&FillClass::Land);
        assert!(land(-3_000.0) && land(7_000.0));
        assert!(!land(2_000.0));
    }

    /// A map without coastline.
    /// The archive says land isn't drawn, and no tile has a land fill.
    #[test]
    fn inland_has_no_land_fill() {
        let t = tiles!(TOWN);
        assert_eq!(t.archive.meta.flags & FLAG_LAND, 0);
        assert!(ZOOMS.iter().all(|&z| !t.at(z).fills.contains(&FillClass::Land)));
    }

    /// An island's coastline in data spanning 1000 km.
    /// Too little of the map to make it a sea: no land is drawn.
    #[test]
    fn small_coast_in_a_large_map_ignored() {
        let t = tiles!(WATER);
        assert_eq!(t.archive.meta.flags & FLAG_LAND, 0);
        assert!(!t.at(14).fills.contains(&FillClass::Land));
    }
}

mod lines {
    use super::*;

    /// Roads of each class, a railway and a river.
    /// Each is a line of its class on the ground level.
    #[test]
    fn classes() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        for c in [LineClass::Motorway, LineClass::Primary, LineClass::Secondary, LineClass::Tertiary, LineClass::Minor, LineClass::Service, LineClass::ServiceMinor, LineClass::Rail, LineClass::River] {
            assert!(z14.lines.contains(&(c, STRUCT_GROUND, LEVEL_GROUND)), "{c:?}: {:?}", z14.lines);
        }
    }

    /// A bridge, a tunnel and a bridge on layer 2.
    /// The bridge is a level up, the tunnel a level down, the layer 2
    /// bridge two up.
    #[test]
    fn levels_from_layer_bridge_and_tunnel() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        let minor: Vec<(u8, u8)> = z14.lines.iter().filter(|l| l.0 == LineClass::Minor).map(|l| (l.1, l.2)).collect();
        assert!(minor.contains(&(STRUCT_BRIDGE, LEVEL_GROUND + 1)), "{minor:?}");
        assert!(minor.contains(&(STRUCT_TUNNEL, LEVEL_GROUND - 1)), "{minor:?}");
        assert!(minor.contains(&(STRUCT_BRIDGE, LEVEL_GROUND + 2)), "{minor:?}");
    }

    /// Main roads by zoom: motorways from 4, primaries from 7, secondaries
    /// from 9, tertiaries from 10.
    /// Each is in the tiles serving its first zoom and not those before.
    #[test]
    fn main_roads_come_in_by_zoom() {
        let t = tiles!(ROUTES);
        for (class, first, north) in [(LineClass::Motorway, 4, 10_000.0), (LineClass::Primary, 6, 12_000.0), (LineClass::Secondary, 8, 14_000.0), (LineClass::Tertiary, 10, 16_000.0)] {
            for z in ZOOMS {
                let tile = t.tile(tile_of(at(0.0, north), z)).unwrap_or_default();
                assert_eq!(tile.has_line(class), z >= first, "{class:?} at {z}");
            }
        }
    }

    /// Rail, minor streets and parking aisles by zoom: from 10, 12 and 15.
    /// Each is in the tiles serving its first zoom and not those before.
    #[test]
    fn local_lines_come_in_by_zoom() {
        let t = tiles!(TOWN);
        for (class, first) in [(LineClass::Rail, 10), (LineClass::Minor, 12), (LineClass::Service, 12), (LineClass::ServiceMinor, 14)] {
            for z in ZOOMS {
                assert_eq!(t.at(z).has_line(class), z >= first, "{class:?} at {z}");
            }
        }
    }

    /// A freeway ramp alone in its tiles from zoom 8.
    /// Not before zoom 10, where it reads as a ramp.
    #[test]
    fn ramps_wait_for_zoom_10() {
        let t = tiles!(ROUTES);
        for z in [8, 10, 12, 14] {
            let tile = t.tile(tile_of(at(300_500.0, 0.0), z)).unwrap_or_default();
            assert_eq!(tile.has_line(LineClass::Motorway), z >= 10, "ramp at {z}");
        }
    }
}

mod street_labels {
    use super::*;

    /// A street drawn as two ways end to end.
    /// They're one chain: every label piece starts where it lies along the
    /// whole street, from one end.
    #[test]
    fn streets_joined_into_chains() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        let pieces = z14.named(&abbreviate("Main Street"));
        assert!(pieces.len() >= 2, "{} pieces", pieces.len());
        let units = (1u64 << PATH_UNITS_ZOOM) as f64 * EXTENT as f64;
        let (west, east) = (project(e7(at(0.0, 0.0)))[0], project(e7(at(2400.0, 0.0)))[0]);
        let fits = |from: f64| pieces.iter().all(|l| {
            let (p, start) = l.path.unwrap();
            ((p[0] - from).abs() * units - start as f64).abs() < 64.0
        });
        assert!(fits(west) || fits(east), "{:?}", pieces.iter().map(|l| l.path).collect::<Vec<_>>());
        assert!(pieces.iter().any(|l| l.path.unwrap().1 as f64 > 1000.0 / 2400.0 * (east - west) * units), "a piece past the first way");
    }

    /// Street names as signs give them.
    /// "Main Street" is labelled "Main St", along its path, at a primary's
    /// priority; a residential street lower.
    #[test]
    fn names_abbreviated_along_paths() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        let main = z14.one("Main St");
        assert_eq!((main.class, main.priority), (LabelClass::Street, 8000));
        assert!(main.path.is_some());
        assert!(!z14.shows("Main Street"));
        assert_eq!(z14.one("Oak St").priority, 6000);
    }

    /// A named stream, drawn from zoom 12.
    /// Its name isn't in tiles before it's drawn.
    #[test]
    fn stream_name_waits_for_its_stream() {
        let t = tiles!(TOWN);
        for z in [8, 10, 12, 14] {
            let tile = t.at(z);
            assert_eq!(tile.shows("Mill Creek"), z >= 12, "Mill Creek at {z}");
            assert_eq!(tile.has_line(LineClass::Stream), z >= 12, "stream at {z}");
        }
    }

    /// A river and a freeway.
    /// The river's name runs along it as water; the freeway, known by its
    /// shield, has no street label.
    #[test]
    fn rivers_and_freeways() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        let river = z14.one("Grand River");
        assert_eq!((river.class, river.priority), (LabelClass::Water, 6500));
        assert!(river.path.is_some());
        assert!(!z14.shows("I 96"));
    }
}

mod shields {
    use super::*;

    /// An interstate by its ref, a US route by relation, a state route and
    /// a county road by their refs.
    /// Each has its shield, of its kind and number.
    #[test]
    fn shields_by_kind() {
        let t = tiles!(TOWN);
        let s = t.at(14).shields();
        for r in [(SHIELD_INTERSTATE, "96"), (SHIELD_US, "127"), (SHIELD_STATE, "21"), (SHIELD_COUNTY, "10")] {
            assert!(s.contains(&(r.0, r.1.to_owned())), "{r:?}: {s:?}");
        }
    }

    /// Shields on 60 km roads by zoom: interstates from 4, US routes from 7,
    /// state routes from 9.
    /// Each is in the tiles serving its first zoom and not those before.
    #[test]
    fn shields_come_in_by_kind() {
        let t = tiles!(ROUTES);
        for (kind, number, first) in [(SHIELD_INTERSTATE, "69", 4), (SHIELD_US, "27", 6), (SHIELD_STATE, "46", 8)] {
            for z in ZOOMS {
                assert_eq!(t.at(z).shields().contains(&(kind, number.to_owned())), z >= first, "{} {number} at {z}", kind as char);
            }
        }
    }

    /// Iowa's lettered county roads by their refs, one in a county's
    /// relation, and another in a relation mistagged with Japan's network;
    /// and the same refs in Tokyo.
    /// No shield in Iowa is one of Japan's, and in Tokyo C44 is an
    /// expressway number.
    #[test]
    fn shields_keep_to_their_country() {
        let build = |at: [f64; 2]| {
            let mut m = Map::grid_at(at, 400.0, "a b c\nd e f\ng h i");
            let c = m.way("abc", &[("highway", "secondary"), ("ref", "C44"), ("name", "C Ave")]);
            m.relation(&[(Kind::Way, c, "")], &[("type", "route"), ("route", "road"), ("network", "US:IA:Cherokee"), ("ref", "C44")]);
            m.way("def", &[("highway", "secondary"), ("ref", "E16"), ("name", "D Ave")]);
            let j = m.way("ghi", &[("highway", "secondary"), ("ref", "59"), ("name", "E Ave")]);
            m.relation(&[(Kind::Way, j, "")], &[("type", "route"), ("route", "road"), ("network", "JP:national"), ("ref", "59")]);
            Tiles::build(&m)
        };
        let Some(iowa) = build([-95.55, 42.75]) else { return eprintln!("skipped: no tile build assets on this machine") };
        let s = iowa.at(14).shields();
        assert!(!s.is_empty() && s.iter().all(|r| signed_in(r.0, "US")), "{s:?}");
        let tokyo = build([139.69, 35.70]).unwrap();
        let s = tokyo.at(14).shields();
        assert!(s.contains(&(SHIELD_JP_EXPRESSWAY, "C44".to_owned())) && s.iter().all(|r| signed_in(r.0, "JP")), "{s:?}");
    }

    /// A trunkline by its Michigan network, and another by its ref ("M 57"),
    /// within Michigan's outline; and the same within Ohio's.
    /// In Michigan both are on its diamond; in Ohio, both on the generic
    /// state marker.
    #[test]
    fn michigans_diamond_keeps_to_michigan() {
        let build = |place: &str| {
            let mut m = Map::grid_at([-84.55, 43.0], 400.0, "a b c\nd e f");
            let r = m.way("abc", &[("highway", "primary"), ("name", "State Street")]);
            m.relation(&[(Kind::Way, r, "")], &[("type", "route"), ("route", "road"), ("network", "US:MI"), ("ref", "21")]);
            m.way("def", &[("highway", "primary"), ("ref", "M 57"), ("name", "Cass Road")]);
            let ring = m.area(m.offset(m.origin, 400.0, -200.0), 3000.0, 3000.0, &[]);
            m.relation(&[(Kind::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", place)]);
            Tiles::build(&m)
        };
        let Some(michigan) = build("US-MI") else { return eprintln!("skipped: no tile build assets on this machine") };
        let s: Vec<_> = michigan.at(14).shields().into_iter().collect();
        assert_eq!(s, [(SHIELD_MI_TRUNKLINE, "21".to_owned()), (SHIELD_MI_TRUNKLINE, "57".to_owned())]);
        let s: Vec<_> = build("US-OH").unwrap().at(14).shields().into_iter().collect();
        assert_eq!(s, [(SHIELD_STATE, "21".to_owned()), (SHIELD_STATE, "57".to_owned())]);
    }

    /// A county road, a tertiary road and 407 ETR by their Ontario
    /// networks, within Ontario's outline and within Michigan's.
    /// In Ontario each on its own marker; in Michigan none on Ontario's.
    #[test]
    fn ontarios_markers_keep_to_ontario() {
        let build = |place: &str| {
            let mut m = Map::grid_at([-80.25, 43.55], 400.0, "a b c\nd e f\ng h i");
            for (way, network, number, name) in [("abc", "CA:ON:Wellington", "7", "Wellington Road 7"), ("def", "CA:ON:tertiary", "802", "Highway 802"), ("ghi", "CA:ON:private_toll", "407", "407 ETR")] {
                let w = m.way(way, &[("highway", "primary"), ("name", name)]);
                m.relation(&[(Kind::Way, w, "")], &[("type", "route"), ("route", "road"), ("network", network), ("ref", number)]);
            }
            let ring = m.area(m.offset(m.origin, 400.0, -400.0), 3000.0, 3000.0, &[]);
            m.relation(&[(Kind::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", place)]);
            Tiles::build(&m)
        };
        let Some(ontario) = build("CA-ON") else { return eprintln!("skipped: no tile build assets on this machine") };
        let mut s: Vec<_> = ontario.at(14).shields().into_iter().collect();
        s.sort();
        assert_eq!(s, [(SHIELD_ON_TERTIARY, "802".to_owned()), (SHIELD_ON_MUNICIPAL, "7".to_owned()), (SHIELD_ON_ETR, "407".to_owned())]);
        let s: Vec<_> = build("US-MI").unwrap().at(14).shields().into_iter().collect();
        assert!(s.iter().all(|r| ![SHIELD_ON_TERTIARY, SHIELD_ON_MUNICIPAL, SHIELD_ON_ETR].contains(&r.0)), "{s:?}");
    }

    /// The Northeast's state routes within their states' outlines, and
    /// their lookalikes elsewhere: Vermont 15 by its network and a
    /// town-maintained stretch of VT 127, Virginia's primary 33 and
    /// secondary 600, and "PA 61" and "NY 5" by their refs.
    /// Each carries its state, and is drawn on its state's own marker:
    /// Vermont's green, Virginia's shield or its secondary circle, the
    /// keystone; the town's stretch and a lookalike in Kansas on the MUTCD's.
    #[test]
    fn northeast_markers_by_state() {
        use annaiki::signs::Signs;
        use annaiki_format::signs::Route;
        let build = |place: &str, at: [f64; 2], roads: &[(&str, &str)]| {
            let mut m = Map::grid_at(at, 400.0, "a b c d\ne f g h");
            for (i, (network, number)) in roads.iter().enumerate() {
                let ends = ["ab", "cd", "ef", "gh"][i];
                if network.is_empty() {
                    m.way(ends, &[("highway", "primary"), ("ref", number)]);
                } else {
                    let w = m.way(ends, &[("highway", "primary")]);
                    m.relation(&[(Kind::Way, w, "")], &[("type", "route"), ("route", "road"), ("network", network), ("ref", number)]);
                }
            }
            let ring = m.area(m.offset(m.origin, 600.0, -200.0), 3000.0, 3000.0, &[]);
            m.relation(&[(Kind::Way, ring, "outer")], &[("type", "boundary"), ("boundary", "administrative"), ("admin_level", "4"), ("ISO3166-2", place)]);
            Tiles::build(&m)
        };
        let routes = |t: &Tiles| -> BTreeSet<(u8, String, String)> {
            t.at(14).labels.iter().filter(|l| l.class == LabelClass::Shield).flat_map(|l| decode_routes(&l.routes)).map(|r| (r.kind, r.number, r.county)).collect()
        };
        let Some(vt) = build("US-VT", [-73.19, 44.47], &[("US:VT", "15"), ("US:VT:Town", "127")]) else {
            return eprintln!("skipped: no tile build assets on this machine");
        };
        let r = |n: &str, c: &str| (SHIELD_STATE, n.to_owned(), c.to_owned());
        assert_eq!(routes(&vt), [r("127", "VT:Town"), r("15", "VT")].into_iter().collect());
        let va = build("US-VA", [-77.44, 37.54], &[("US:VA", "33"), ("US:VA:secondary", "600")]).unwrap();
        assert_eq!(routes(&va), [r("33", "VA"), r("600", "VA:secondary")].into_iter().collect());
        let pa = build("US-PA", [-76.88, 40.27], &[("", "PA 61"), ("", "NY 5")]).unwrap();
        assert_eq!(routes(&pa), [r("5", "PA"), r("61", "PA")].into_iter().collect());
        let ks = build("US-KS", [-95.68, 39.05], &[("", "PA 61")]).unwrap();
        assert_eq!(routes(&ks), [r("61", "KS")].into_iter().collect());

        // What each is drawn with: its template's first layer, and whether
        // any of it is green.
        let signs = Signs::load(&vt.archive);
        let drawn = |number: &str, county: &str| {
            let mut out = Vec::new();
            signs.shield(&Route { kind: SHIELD_STATE, number: number.into(), county: county.into(), direction: 0 }, [0.0, 0.0], 40.0, &mut out);
            let green = out.iter().any(|g| {
                let [r, g, b] = [g.color & 0xFF, g.color >> 8 & 0xFF, g.color >> 16 & 0xFF];
                g > r + 60 && g > b
            });
            (out.first().map(|g| g.id), green)
        };
        let generic = drawn("15", "");
        assert!(drawn("15", "VT").1, "Vermont's marker is green");
        assert!(!drawn("127", "VT:Town").1, "a town's stretch is on the circle");
        assert_ne!(drawn("33", "VA").0, generic.0, "Virginia's shield");
        assert_ne!(drawn("600", "VA:secondary").0, drawn("600", "VA").0, "its secondary circle");
        assert_ne!(drawn("61", "PA").0, generic.0, "the keystone");
        assert_eq!(drawn("61", "KS").0, generic.0, "Kansas's lookalike on the generic marker");
    }

    /// Business US 127 by its relation, and by a way's "US 127 BUS", in
    /// Michigan.
    /// Each its own plaqued shield, not US 127's.
    #[test]
    fn business_routes_on_their_plaque() {
        let mut m = Map::grid_at([-84.556, 43.003], 400.0, "a b c\nd e f");
        let b = m.way("abc", &[("highway", "primary"), ("name", "Clinton Avenue")]);
        m.relation(&[(Kind::Way, b, "")], &[("type", "route"), ("route", "road"), ("network", "US:US:Business"), ("ref", "127")]);
        m.way("def", &[("highway", "primary"), ("ref", "US 127 BUS"), ("name", "Whittmore Street")]);
        let Some(t) = Tiles::build(&m) else { return eprintln!("skipped: no tile build assets on this machine") };
        let s = t.at(14).shields();
        assert!(!s.is_empty() && s.iter().all(|r| *r == (annaiki_format::signs::SHIELD_US_BUSINESS, "127".to_owned())), "{s:?}");
    }

    /// A county route (shown from 12) on a tertiary road.
    /// Not in tiles serving zooms before 12.
    #[test]
    fn county_shield_waits_for_its_kind() {
        let t = tiles!(ROUTES);
        for z in [8, 10, 12, 14] {
            assert_eq!(t.at(z).shields().contains(&(SHIELD_COUNTY, "7".to_owned())), z >= 12, "CR 7 at {z}");
        }
    }

    /// A state route (shown from 9) signed on a residential street (drawn
    /// from 12).
    /// Its shield isn't in tiles before its street is.
    #[test]
    fn shield_waits_for_its_road() {
        let t = tiles!(TOWN);
        for z in [8, 10, 12, 14] {
            let tile = t.tile(tile_of(at(1000.0, -2000.0), z)).unwrap_or_default();
            assert_eq!(tile.shields().contains(&(SHIELD_STATE, "99".to_owned())), z >= 12, "M 99 at {z}");
        }
    }

    /// Shields against each other.
    /// An interstate's outranks a US route's, which outranks a state's.
    #[test]
    fn shield_priorities() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        let p = |kind: u8| z14.labels.iter().filter(|l| l.class == LabelClass::Shield && decode_routes(&l.routes)[0].kind == kind).map(|l| l.priority).max().unwrap();
        assert!(p(SHIELD_INTERSTATE) > p(SHIELD_US) && p(SHIELD_US) > p(SHIELD_STATE) && p(SHIELD_STATE) > p(SHIELD_COUNTY));
    }
}

mod places {
    use super::*;

    /// A city of 100,000, a town of 12,000, a village of 900, a hamlet of
    /// 60 and a neighbourhood.
    /// Each settlement comes in by its people, the neighbourhood at its
    /// class's zoom: 6, 8, 10, 12 and 14.
    #[test]
    fn places_come_in_by_size() {
        let t = tiles!(TOWN);
        for (name, first) in [("Bigton", 6), ("Midtown", 8), ("Smallville", 10), ("Tiny", 12), ("Old Town", 14)] {
            for z in ZOOMS {
                assert_eq!(t.at(z).shows(name), z >= first, "{name} at {z}");
            }
        }
    }

    /// Places of each size.
    /// More people outrank fewer, and a place counted nowhere ranks last.
    #[test]
    fn place_priorities() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        let p = |n: &str| z14.one(n).priority;
        assert!(p("Bigton") > p("Midtown") && p("Midtown") > p("Smallville") && p("Smallville") > p("Tiny") && p("Tiny") > p("Old Town"));
        assert_eq!(p("Bigton"), annaiki_format::class::place_priority(100_000.0));
        assert_eq!(z14.one("Bigton").class, LabelClass::City);
    }

    /// Place labels against shields.
    /// A city's name outranks an interstate shield; a town of 12,000's
    /// doesn't.
    #[test]
    fn places_against_shields() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        let interstate = z14.labels.iter().filter(|l| l.class == LabelClass::Shield).map(|l| l.priority).max().unwrap();
        assert!(z14.one("Bigton").priority > interstate);
        assert!(z14.one("Midtown").priority < interstate);
    }
}

mod pois {
    use super::*;

    /// A business mapped as a point, a building, a bare outline and a
    /// multipolygon (Waypoint Coffee Co is a building).
    /// Each is a POI label with a dot, at a business's priority.
    #[test]
    fn businesses_however_mapped() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        for name in ["Point Bakery", "Waypoint Coffee Co", "Outline Pizza", "Multi Diner"] {
            let l = z14.one(name);
            assert_eq!((l.class, l.priority, l.icon), (LabelClass::Poi, 7000, ICON_DOT), "{name}");
        }
    }

    /// A chain's convenience store, a library and a bakery; signals named
    /// for their corner.
    /// The store is a cue for a driver, the library and the bakery not; the
    /// signals are an intersection's name, above POIs.
    #[test]
    fn cues_and_intersections() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        let cue = |name: &str| z14.one(name).cue;
        assert!(cue("Corner Mart") && !cue("Town Library") && !cue("Point Bakery"));
        assert_eq!(z14.one("Corner Mart").icon, ICON_DOT);
        let j = z14.one("Five Corners");
        assert_eq!((j.class, j.icon), (LabelClass::Junction, ICON_NONE));
        assert!(j.priority > z14.one("Town Library").priority);
    }

    /// A library, a named building, and a named bench.
    /// The library is a landmark POI above businesses; the building is a
    /// landmark below it; the bench has no label.
    #[test]
    fn landmarks_and_street_furniture() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        let lib = z14.one("Town Library");
        assert_eq!((lib.class, lib.priority, lib.icon), (LabelClass::Poi, 10000, ICON_DOT));
        let hall = z14.one("Union Hall");
        assert_eq!((hall.class, hall.priority, hall.icon), (LabelClass::Landmark, 8000, ICON_NONE));
        assert!(!z14.shows("Memorial Bench"));
    }

    /// POIs, landmarks and house numbers by zoom.
    /// Only the deepest tiles have them.
    #[test]
    fn pois_only_at_the_deepest_zoom() {
        let t = tiles!(TOWN);
        for z in [2, 4, 6, 8, 10, 12] {
            let tile = t.at(z);
            assert!(!tile.labels.iter().any(|l| matches!(l.class, LabelClass::Poi | LabelClass::Landmark | LabelClass::HouseNumber)), "at {z}");
        }
        assert!(t.at(14).shows("Waypoint Coffee Co"));
    }

    /// A house number on a node and one on a building.
    /// Both are house number labels, below every other label.
    #[test]
    fn house_numbers() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        for n in ["45", "123"] {
            let l = z14.one(n);
            assert_eq!((l.class, l.priority), (LabelClass::HouseNumber, 100), "{n}");
        }
        assert!(z14.labels.iter().filter(|l| l.class != LabelClass::HouseNumber).all(|l| l.priority > 100));
    }
}

mod parking_and_transit {
    use super::*;

    /// A surface lot, a named garage and a garage entrance.
    /// The lot gets a P sign without a name; the garage its name; the
    /// entrance its own sign.
    #[test]
    fn parking_labels() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        let parking: Vec<&Label> = z14.labels.iter().filter(|l| l.class == LabelClass::Parking).collect();
        assert!(parking.iter().any(|l| l.icon == ICON_PARKING && l.glyphs.is_empty()), "lot sign");
        assert!(parking.iter().any(|l| l.icon == ICON_PARKING_ENTRANCE), "entrance");
        let garage = z14.one("Center Garage");
        assert_eq!((garage.class, garage.icon), (LabelClass::Parking, ICON_PARKING));
    }

    /// A big lot and a two-car one.
    /// The big lot's sign comes in with its class; the small one's once
    /// it's seen big enough, from about 17.
    #[test]
    fn small_lots_signed_close_in() {
        let t = tiles!(TOWN);
        let signs: Vec<Option<f64>> = t.at(14).labels.iter().filter(|l| l.icon == ICON_PARKING && l.glyphs.is_empty()).map(|l| l.shown_from).collect();
        assert!(signs.contains(&None), "{signs:?}");
        assert!(signs.iter().flatten().any(|&z| (17.0..18.0).contains(&z)), "{signs:?}");
    }

    /// A railway station and a bus station.
    /// Each is a transit label with its badge, above every POI.
    #[test]
    fn transit_badges() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        let rail = z14.one("Union Station");
        let bus = z14.one("Central Bus");
        assert_eq!((rail.class, rail.icon, rail.priority), (LabelClass::Transit, ICON_RAIL, 20000));
        assert_eq!((bus.class, bus.icon), (LabelClass::Transit, ICON_BUS));
    }

    /// A park, a pond and a garage, each named.
    /// Park and water names are labels of their own classes; the
    /// park's sits inside the park.
    #[test]
    fn area_names() {
        let t = tiles!(TOWN);
        let z14 = t.at(14);
        assert_eq!(z14.one("City Park").class, LabelClass::Park);
        assert_eq!(z14.one("Mill Pond").class, LabelClass::Water);
        assert!(!t.at(12).shows("City Park"));
    }
}

mod exits_section {
    use super::*;

    fn exits(t: &Tiles) -> (Vec<exits::Corridor>, Vec<exits::Exit>, &'static [u8]) {
        let a = &t.archive;
        (bytemuck_cast(a.section("corridor")), bytemuck_cast(a.section("exits")), a.section("exitstr"))
    }

    fn bytemuck_cast<T: Copy>(b: &[u8]) -> Vec<T> {
        let n = b.len() / size_of::<T>();
        (0..n).map(|i| unsafe { std::ptr::read_unaligned(b.as_ptr().add(i * size_of::<T>()) as *const T) }).collect()
    }

    /// A freeway with a numbered exit.
    /// The archive lists its corridor and the exit by number.
    #[test]
    fn freeway_exit_listed() {
        let t = tiles!(TOWN);
        let (corridors, list, strings) = exits(t);
        assert!(!corridors.is_empty());
        assert!(list.iter().any(|e| exits::string(strings, e.number) == "5"), "{:?}", list.iter().map(|e| exits::string(strings, e.number)).collect::<Vec<_>>());
    }

    /// The exit's place.
    /// It's where the ramp leaves, along its corridor.
    #[test]
    fn exit_where_ramp_leaves() {
        let t = tiles!(TOWN);
        let (_, list, strings) = exits(t);
        let e = list.iter().find(|e| exits::string(strings, e.number) == "5").unwrap();
        assert!(meters(degrees(e.coord), at(2000.0, -3000.0)) < 30.0, "{:?}", degrees(e.coord));
        assert!((e.along - 5000.0).abs() < 50.0, "along {}", e.along);
    }

    /// A map without freeways.
    /// No corridors and no exits.
    #[test]
    fn no_freeway_no_exits() {
        let t = tiles!(WATER);
        let (corridors, list, _) = exits(t);
        assert!(corridors.is_empty() && list.is_empty());
    }
}

mod reproducible {
    use super::*;

    /// The same map's archive built twice.
    /// Byte for byte the same.
    #[test]
    fn archive_is_deterministic() {
        let mut m = Map::grid(100.0, "a---b---c\n    |\n    d");
        m.way("abc", &[("highway", "primary"), ("name", "Main Street"), ("ref", "M 21")]);
        m.way("bd", &[("highway", "residential"), ("name", "Oak Street")]);
        m.area(m.ll('d'), 60.0, 60.0, &[("building", "yes"), ("name", "Union Hall")]);
        let Some(a) = Fixture::build_with_tiles(&m) else { return eprintln!("skipped: no tile build assets") };
        let b = Fixture::build_with_tiles(&m).unwrap();
        assert!(std::fs::read(a.akt.as_ref().unwrap()).unwrap() == std::fs::read(b.akt.as_ref().unwrap()).unwrap());
    }
}

