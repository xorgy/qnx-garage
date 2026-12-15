//! The look of each feature class, and the order layers paint in, in
//! either theme or between them. Each color is a day and night pair.

use annaiki_format::class::{FillClass, LineClass};
use color::{ColorSpace, LinearSrgb, Oklab, OpaqueColor, Srgb};
use annaiki_format::tile::{LEVEL_GROUND, LEVELS, STRUCT_BRIDGE, STRUCT_GROUND, STRUCT_TUNNEL};

pub type Rgba = [f32; 4];

pub const fn rgb(hex: u32) -> Rgba {
    [((hex >> 16) & 255) as f32 / 255.0, ((hex >> 8) & 255) as f32 / 255.0, (hex & 255) as f32 / 255.0, 1.0]
}

pub fn premultiply(c: Rgba, alpha: f32) -> Rgba {
    let a = c[3] * alpha;
    [c[0] * a, c[1] * a, c[2] * a, a]
}

/// Which of the styles the map is drawn in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Theme {
    Day,
    Night,
}

impl Theme {
    pub fn look(self) -> Look {
        match self {
            Theme::Day => Look::DAY,
            Theme::Night => Look::NIGHT,
        }
    }
}

/// How the theme is chosen: following the system's light or dark mode, or
/// fixed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ThemeMode {
    #[default]
    Auto,
    Day,
    Night,
}

impl ThemeMode {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "auto" => ThemeMode::Auto,
            "day" | "light" => ThemeMode::Day,
            "night" | "dark" => ThemeMode::Night,
            _ => return None,
        })
    }

    /// The theme drawn, given whether the system is in dark mode (day
    /// where it can't tell).
    pub fn theme(self, system_dark: Option<bool>) -> Theme {
        match self {
            ThemeMode::Auto if system_dark == Some(true) => Theme::Night,
            ThemeMode::Auto | ThemeMode::Day => Theme::Day,
            ThemeMode::Night => Theme::Night,
        }
    }

    /// The next of auto, day and night, as `N` steps through them.
    pub fn next(self) -> Self {
        match self {
            ThemeMode::Auto => ThemeMode::Day,
            ThemeMode::Day => ThemeMode::Night,
            ThemeMode::Night => ThemeMode::Auto,
        }
    }
}

/// How far a class has faded in at `zoom`: from nothing where it first
/// shows to whole a zoom later, so nothing pops in.
pub fn fade_in(min_zoom: u8, zoom: f64) -> f32 {
    if min_zoom == 0 { 1.0 } else { (zoom - min_zoom as f64).clamp(0.0, 1.0) as f32 }
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, 1.0]
}

fn srgb(c: Rgba) -> OpaqueColor<Srgb> {
    OpaqueColor::new([c[0], c[1], c[2]])
}

fn from_srgb(c: OpaqueColor<Srgb>) -> Rgba {
    let [r, g, b] = Srgb::clip(c.components);
    [r, g, b, 1.0]
}

/// `c` lit `k` times as brightly: its linear light scaled, so its hue and
/// its contrast with what's lit alike hold.
pub fn illuminate(c: Rgba, k: f32) -> Rgba {
    if k == 1.0 {
        return c;
    }
    let [r, g, b, _] = from_srgb(srgb(c).map_in::<LinearSrgb>(|r, g, b| [r * k, g * k, b * k]));
    [r, g, b, c[3]]
}

/// Oklab lightness, 0 black to 1 white.
pub fn lightness(c: Rgba) -> f32 {
    srgb(c).convert::<Oklab>().components[0]
}

/// The map as drawn at a moment: `night` of the way from day's palette (0)
/// to night's (1), the colors between mixed in Oklab; `flip` of the way
/// for colors that hold to one theme or the other, as text against what
/// it's drawn on does (see `held`); and lit `brightness` times as brightly
/// as in full.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub night: f32,
    pub flip: f32,
    pub brightness: f32,
}

/// Labels' halos by day and by night.
pub const LABEL_HALO: (u32, u32) = (0xffffff, 0x12161c);

/// How brightly shields are lit at night: whole, they'd glare off a dark map.
const SIGN_NIGHT: f32 = 0.6;

impl Look {
    pub const DAY: Look = Look { night: 0.0, flip: 0.0, brightness: 1.0 };
    pub const NIGHT: Look = Look { night: 1.0, flip: 1.0, brightness: 1.0 };

    /// Of a day color and a night one, as this look draws it.
    pub fn pair(self, day: u32, night: u32) -> Rgba {
        let c = if self.night <= 0.0 {
            rgb(day)
        } else if self.night >= 1.0 {
            rgb(night)
        } else {
            let (d, n) = (srgb(rgb(day)).convert::<Oklab>(), srgb(rgb(night)).convert::<Oklab>());
            from_srgb(d.lerp_rect(n, self.night).convert())
        };
        illuminate(c, self.brightness)
    }

    /// Of a day value and a night one, this look's.
    pub fn scalar(self, day: f32, night: f32) -> f32 {
        day + (night - day) * self.night.clamp(0.0, 1.0)
    }

    /// The look for colors that hold to one theme or the other: text and
    /// what sets it off, whose day colors are dark on light and night's
    /// light on dark. Mixed part way, they'd meet half way and be lost, so
    /// they stay on one side, flipping only past the fade's middle. What
    /// sets text off flips through; text jumps across (see `ink`).
    pub fn held(self) -> Look {
        Look { night: self.flip, ..self }
    }

    /// The look for text of `text`'s day and night colors over `back`, a
    /// held color as drawn: whichever theme's text stands further from it
    /// in lightness, so that as `back` flips through, text jumps across
    /// where the two stand off it alike and is never lost against it.
    pub fn ink(self, back: Rgba, text: (u32, u32)) -> Look {
        let b = lightness(back);
        let (d, n) = (lightness(rgb(text.0)), lightness(rgb(text.1)));
        let side = if (n - b).abs() > (d - b).abs() { 1.0 } else { 0.0 };
        Look { night: side, flip: side, brightness: self.brightness }
    }

    /// How brightly shields are lit, their own colors being the signs'.
    pub fn sign_light(self) -> f32 {
        self.scalar(1.0, SIGN_NIGHT) * self.brightness
    }

    /// The ground: land's color.
    pub fn ground(self) -> Rgba {
        self.pair(0xf4f1ea, 0x1d2228)
    }

    fn water(self) -> Rgba {
        self.pair(0xa8d4e8, 0x091b28)
    }

    /// What shows where nothing's drawn: the sea, where land is drawn as
    /// polygons; otherwise land.
    pub fn background(self, land_drawn: bool) -> Rgba {
        if land_drawn { self.water() } else { self.ground() }
    }

    /// The route's casing and stroke.
    pub fn route(self) -> (Rgba, Rgba) {
        (self.pair(0x123d8c, 0x203c6c), self.pair(0x3885f5, 0x619efa))
    }

    /// A greener way's, offered beside the route.
    pub fn route_greener(self) -> (Rgba, Rgba) {
        (self.pair(0x1c6b38, 0x1d5a33), self.pair(0x34b25c, 0x4cc274))
    }

    /// The route's, set back behind another: grayed toward the ground.
    pub fn route_faded(self) -> (Rgba, Rgba) {
        (self.pair(0x6a7686, 0x3a4350), self.pair(0xa9b9cf, 0x5d6c82))
    }

    pub fn fill_color(self, class: FillClass) -> Rgba {
        use FillClass::*;
        let c = |day, night| self.pair(day, night);
        match class {
            Farmland => c(0xeef0dc, 0x232419),
            Grass => c(0xdcecc8, 0x222919),
            Wood => c(0xc4e0aa, 0x202a15),
            Wetland => c(0xd6e8dc, 0x1a281f),
            Residential => c(0xeeebe4, 0x1c2026),
            Commercial => c(0xf6e8e4, 0x28211f),
            Industrial => c(0xece6ee, 0x262127),
            Institutional => c(0xf3ecd8, 0x26241c),
            Cemetery => c(0xd6e6d0, 0x1f281b),
            Park => c(0xcfe8b8, 0x212d15),
            Pitch => c(0xbfe2b0, 0x22341a),
            Parking => c(0xe6e4e8, 0x25262c),
            Airport => c(0xe9e7f0, 0x27252e),
            Beach => c(0xf6ecc6, 0x322e1f),
            Plaza => c(0xeceae6, 0x27292d),
            Water => self.water(),
            Building => c(0xddd7cd, 0x2c2f35),
            ParkingGarage => c(0xd3d6e3, 0x30323d),
            Land => c(0xf4f1ea, 0x1d2228),
        }
    }

    /// Fills fade in by color rather than alpha, so they stay in the opaque
    /// pass: from the ground's color where they first show to their own a
    /// zoom later. Buildings come up from the residential color they sit on.
    fn fade(self, class: FillClass, zoom: f64, c: Rgba) -> Rgba {
        if matches!(class, FillClass::Building | FillClass::ParkingGarage) {
            return mix(self.fill_color(FillClass::Residential), c, (zoom - 14.0).clamp(0.0, 1.0) as f32);
        }
        mix(self.ground(), c, fade_in(class.min_zoom(), zoom))
    }

    pub fn fill_color_at(self, class: FillClass, zoom: f64) -> Rgba {
        self.fade(class, zoom, self.fill_color(class))
    }

    pub fn outline_color_at(self, class: FillClass, zoom: f64) -> Rgba {
        self.fade(class, zoom, self.outline_color(class))
    }

    /// A fill's edge: its own color, except where a crisp edge helps tell
    /// neighbors apart, as with buildings.
    pub fn outline_color(self, class: FillClass) -> Rgba {
        let c = |day, night| self.pair(day, night);
        match class {
            FillClass::Building => c(0xc4baab, 0x393d45),
            FillClass::ParkingGarage => c(0xaeb3c8, 0x3e424f),
            FillClass::Parking => c(0xd2cfd6, 0x2f3036),
            FillClass::Plaza => c(0xd8d3cb, 0x303337),
            _ => self.fill_color(class),
        }
    }

    pub fn line_style(self, class: LineClass) -> LineStyle {
        use LineClass::*;
        let c = |day, night| self.pair(day, night);
        let (color, casing, width): (Rgba, Option<Rgba>, Stops) = match class {
            Motorway => (c(0xf7c06e, 0xba8736), Some(c(0xd59a4c, 0x664618)), &[(4.0, 0.7), (6.0, 1.0), (9.0, 2.0), (13.0, 5.0), (16.0, 14.0), (18.0, 36.0)]),
            Trunk => (c(0xfad48c, 0xa48445), Some(c(0xd6a660, 0x5a4320)), &[(6.0, 0.7), (9.0, 1.8), (13.0, 4.5), (16.0, 12.0), (18.0, 32.0)]),
            Primary => (c(0xfde7a2, 0x81725a), Some(c(0xd6bd7a, 0x3f3729)), &[(7.0, 0.6), (10.0, 1.6), (13.0, 4.0), (16.0, 11.0), (18.0, 30.0)]),
            Secondary => (c(0xffffff, 0x51565c), Some(c(0xbcb09c, 0x101419)), &[(9.0, 0.6), (11.0, 1.4), (13.0, 3.4), (16.0, 10.0), (18.0, 28.0)]),
            Tertiary => (c(0xffffff, 0x4b5056), Some(c(0xc2b7a4, 0x101419)), &[(10.0, 0.5), (12.0, 1.2), (14.0, 3.6), (16.0, 8.5), (18.0, 24.0)]),
            Minor => (c(0xffffff, 0x43484e), Some(c(0xc8bfb0, 0x101419)), &[(12.0, 0.5), (14.0, 2.6), (16.0, 7.0), (18.0, 20.0)]),
            Service => (c(0xffffff, 0x3c4046), Some(c(0xcfc7b9, 0x11151a)), &[(13.0, 0.5), (15.0, 1.6), (16.0, 3.2), (18.0, 10.0)]),
            ServiceMinor => (c(0xfbfafc, 0x34383e), Some(c(0xd6d2da, 0x13161c)), &[(15.0, 0.5), (16.0, 1.4), (18.0, 6.0)]),
            Pier => (c(0xe9e5df, 0x403d37), Some(c(0xc9c2b6, 0x1d1a15)), &[(14.0, 1.0), (16.0, 3.0), (18.0, 10.0)]),
            Tram => (c(0x8a7f9e, 0x7b6b97), None, &[(13.0, 0.6), (15.0, 1.0), (18.0, 2.0)]),
            Track => (c(0xc8b89a, 0x625742), None, &[(13.0, 0.5), (16.0, 1.4), (18.0, 3.0)]),
            Path => (c(0xbdb4a6, 0x605a50), None, &[(14.0, 0.5), (16.0, 1.2), (18.0, 2.4)]),
            Rail => (c(0xa49d96, 0x706b66), None, &[(10.0, 0.6), (14.0, 1.4), (18.0, 3.0)]),
            Runway => (c(0xcfccd8, 0x403e45), None, &[(10.0, 1.0), (13.0, 6.0), (16.0, 40.0)]),
            River => (self.water(), None, &[(8.0, 0.8), (12.0, 2.0), (16.0, 8.0), (18.0, 20.0)]),
            Stream => (self.water(), None, &[(12.0, 0.5), (14.0, 1.0), (18.0, 4.0)]),
            BoundaryState => (c(0xb6a2c8, 0x736084), None, &[(2.0, 0.6), (6.0, 1.0), (10.0, 1.6), (14.0, 2.5)]),
            BoundaryCountry => (c(0x9a84b4, 0x866ea0), None, &[(0.0, 1.0), (4.0, 1.4), (8.0, 2.0), (12.0, 3.0), (14.0, 3.5)]),
            BoundaryCounty => (c(0xc9bdd6, 0x5b5067), None, &[(8.0, 0.5), (12.0, 1.0), (14.0, 1.5)]),
        };
        LineStyle { color, casing, width }
    }

    /// A line's color for its structure: tunnels faded toward the ground,
    /// opaque, so where their strokes overlap nothing builds up.
    pub fn structure_color(self, c: Rgba, structure: u8) -> Rgba {
        if structure == STRUCT_TUNNEL { mix(c, self.ground(), self.scalar(0.55, 0.55)) } else { c }
    }
}

/// Width stops: (zoom, full width in px), interpolated exponentially.
type Stops = &'static [(f64, f64)];

fn interp(stops: Stops, z: f64, base: f64) -> f64 {
    let (first, last) = (stops[0], stops[stops.len() - 1]);
    if z <= first.0 {
        return first.1;
    }
    if z >= last.0 {
        return last.1 * base.powf(z - last.0);
    }
    let i = stops.iter().position(|s| s.0 > z).unwrap();
    let (a, b) = (stops[i - 1], stops[i]);
    let t = (base.powf(z - a.0) - 1.0) / (base.powf(b.0 - a.0) - 1.0);
    a.1 + (b.1 - a.1) * t
}

pub struct LineStyle {
    pub color: Rgba,
    /// The same classes are cased in either theme.
    pub casing: Option<Rgba>,
    /// Full width at zoom: past the last stop it doubles per zoom, so the
    /// stroke keeps its ground width.
    pub width: Stops,
}

impl LineStyle {
    /// Half width in map px at `zoom`.
    pub fn half_width(&self, zoom: f64) -> f64 {
        0.5 * interp(self.width, zoom, 1.5)
    }

    /// Casing half width: under a pixel either side for hairlines, growing
    /// with the stroke to a few pixels.
    pub fn casing_half_width(&self, zoom: f64) -> f64 {
        let hw = self.half_width(zoom);
        hw + (0.4 + 0.12 * hw).min(3.0)
    }
}

/// One drawing step, in painter's order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Layer {
    Fill(FillClass),
    /// A fill's antialiased outline.
    FillOutline(FillClass),
    /// A line class's casing and stroke, at a level (from OSM's `layer`) and
    /// structure.
    LineCasing(u8, u8, LineClass),
    Line(u8, u8, LineClass),
}

/// All layers back to front.
///
/// Lines go a level at a time, lowest first, each level's casings under its
/// fills: roads meeting on a level join cleanly, and one on a level above
/// passes over with its own edges, however the ramps of an interchange
/// stack. Tunnels go under the buildings over them.
pub fn layers() -> Vec<Layer> {
    use FillClass as F;
    use LineClass as L;
    let ground_fills = [
        F::Land, F::Farmland, F::Grass, F::Wood, F::Wetland, F::Residential, F::Commercial, F::Industrial,
        F::Institutional, F::Cemetery, F::Airport, F::Park, F::Pitch, F::Beach, F::Parking, F::Plaza, F::Water,
    ];
    let roads = [
        L::Pier, L::Path, L::Track, L::ServiceMinor, L::Service, L::Minor, L::Tertiary, L::Secondary, L::Primary,
        L::Trunk, L::Motorway,
    ];
    let mut v = Vec::new();
    for f in ground_fills {
        v.push(Layer::Fill(f));
        v.push(Layer::FillOutline(f));
    }
    for level in 0..LEVELS {
        v.push(Layer::Line(level, STRUCT_GROUND, L::Stream));
        v.push(Layer::Line(level, STRUCT_GROUND, L::River));
    }
    v.push(Layer::Line(LEVEL_GROUND, STRUCT_GROUND, L::Runway));
    // Tunnels, faded, under the buildings above them.
    for level in 0..LEVELS {
        level_lines(&mut v, level, &[STRUCT_TUNNEL], &roads);
    }
    // Buildings under roads: strokes are wider than the ground they cover.
    v.push(Layer::Fill(F::Building));
    v.push(Layer::FillOutline(F::Building));
    v.push(Layer::Fill(F::ParkingGarage));
    v.push(Layer::FillOutline(F::ParkingGarage));
    for level in 0..LEVELS {
        level_lines(&mut v, level, &[STRUCT_GROUND, STRUCT_BRIDGE], &roads);
        v.push(Layer::Line(level, STRUCT_BRIDGE, L::River));
    }
    v.push(Layer::Line(LEVEL_GROUND, STRUCT_GROUND, L::BoundaryCounty));
    v.push(Layer::Line(LEVEL_GROUND, STRUCT_GROUND, L::BoundaryState));
    v.push(Layer::Line(LEVEL_GROUND, STRUCT_GROUND, L::BoundaryCountry));
    v
}

/// A level's lines of some structures: all their casings, then all their
/// strokes, rail last.
fn level_lines(v: &mut Vec<Layer>, level: u8, structures: &[u8], roads: &[LineClass]) {
    for &s in structures {
        for &r in roads {
            if Look::DAY.line_style(r).casing.is_some() {
                v.push(Layer::LineCasing(level, s, r));
            }
        }
    }
    for &s in structures {
        for &r in roads {
            v.push(Layer::Line(level, s, r));
        }
        v.push(Layer::Line(level, s, LineClass::Rail));
        v.push(Layer::Line(level, s, LineClass::Tram));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ends_are_the_themes_own() {
        assert_eq!(Look::DAY.pair(0x123456, 0xabcdef), rgb(0x123456));
        assert_eq!(Look::NIGHT.pair(0x123456, 0xabcdef), rgb(0xabcdef));
    }

    /// White to black half way: half as light to the eye, not in sRGB.
    #[test]
    fn colors_between_are_mixed_in_oklab() {
        let c = Look { night: 0.5, flip: 0.0, brightness: 1.0 }.pair(0xffffff, 0x000000);
        assert!((lightness(c) - 0.5).abs() < 0.01, "{c:?}");
    }

    #[test]
    fn illuminating_scales_light() {
        let c = rgb(0x8899aa);
        let y = |c: Rgba| srgb(c).relative_luminance();
        assert!((y(illuminate(c, 0.5)) / y(c) - 0.5).abs() < 1e-3);
    }

    /// Half way from day to night, not yet flipped.
    /// Held colors are still day's own, while the rest are mixed.
    #[test]
    fn held_colors_keep_to_their_side() {
        let look = Look { night: 0.5, flip: 0.0, brightness: 1.0 };
        assert_eq!(look.held().pair(0x222222, 0xebebeb), rgb(0x222222));
        assert_ne!(look.pair(0x222222, 0xebebeb), rgb(0x222222));
    }

    /// Labels' text over their halos, frame by frame through a flip.
    /// It's day's or night's, never between, and stands off the halo
    /// throughout.
    #[test]
    fn text_jumps_across_a_flip() {
        for i in 0..=100 {
            let held = Look { night: 0.6, flip: i as f32 / 100.0, brightness: 1.0 }.held();
            let halo = held.pair(LABEL_HALO.0, LABEL_HALO.1);
            for text in [(0x222222, 0xebebeb), (0x3a3631, 0xd4d0cb)] {
                let c = held.ink(halo, text).pair(text.0, text.1);
                assert!(c == rgb(text.0) || c == rgb(text.1));
                assert!((lightness(c) - lightness(halo)).abs() > 0.25, "{text:x?} at {i}%");
            }
        }
    }

    /// Each theme's roads: lighter than the ground at night, and every
    /// casing darker than its stroke.
    #[test]
    fn roads_stand_off_the_ground() {
        for &class in LineClass::ALL {
            for look in [Look::DAY, Look::NIGHT] {
                let st = look.line_style(class);
                if let Some(casing) = st.casing {
                    assert!(lightness(casing) < lightness(st.color), "{class:?} casing in {look:?}");
                    if look == Look::NIGHT {
                        assert!(lightness(st.color) > lightness(look.ground()) + 0.08, "{class:?} at night");
                    }
                }
            }
        }
    }
}
