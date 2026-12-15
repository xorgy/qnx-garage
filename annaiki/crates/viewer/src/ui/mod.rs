//! The interface over the map: searching, choosing a place and going there,
//! and the trip once under way.
//!
//! - `font`, `icons`: text and icons, drawn at the size shown into an atlas.
//! - `paint`, `render`: drawing it, in one pipeline over the map.
//! - `edit`: a text field's contents, with input methods' composing.
//! - `shell`: what's on screen, and what touching it does.
//! - `ownship`: the car on the map.

pub mod diagram;
pub mod edit;
pub mod font;
pub mod hours;
pub mod icons;
pub mod ownship;
pub mod paint;
pub mod render;
pub mod shell;

use crate::style::Look;
use icons::Icon;

/// The interface's colors, as 0xRRGGBBAA, in a look of the map's: each a
/// day and night pair.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub surface: u32,
    pub surface_solid: u32,
    pub field: u32,
    pub text: u32,
    /// Text a little quieter than `text`, as the unmatched part of a name.
    pub body: u32,
    pub secondary: u32,
    pub tertiary: u32,
    pub divider: u32,
    pub hover: u32,
    pub selected: u32,
    /// The route's blue, for buttons and what's active.
    pub accent: u32,
    /// The accent hovered, and as text.
    pub accent_strong: u32,
    pub accent_soft: u32,
    pub on_accent: u32,
    pub danger: u32,
    pub danger_soft: u32,
    pub good: u32,
    pub warn: u32,
    pub needle_south: u32,
    /// Over a field, a part of it hovered: lighter.
    pub lift: u32,
    /// Over a surface, a button hovered: set off from it.
    pub shade: u32,
    /// A passing note, set off from the map either way.
    pub toast: u32,
    pub on_toast: u32,
    /// How brightly signs are lit, their own colors being the signs'.
    pub sign_light: f32,
}

impl Palette {
    pub fn at(look: Look) -> Self {
        // The sheets are text and what it's set on throughout, so all of
        // their colors hold to one side: surfaces and what's set in them
        // flip through, what's drawn on them jumps across (see `Look::held`).
        let held = look.held();
        let pack = |l: Look, day: u32, night: u32| {
            let [r, g, b, _] = l.pair(day >> 8, night >> 8);
            let a = l.scalar((day & 255) as f32, (night & 255) as f32);
            let u = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
            u(r) << 24 | u(g) << 16 | u(b) << 8 | a.round() as u32
        };
        let surface = (0xFFFFFFFF, 0x2A2F37FF);
        let back = held.pair(surface.0 >> 8, surface.1 >> 8);
        let c = |day: u32, night: u32| pack(held, day, night);
        let f = |day: u32, night: u32| pack(held.ink(back, (day >> 8, night >> 8)), day, night);
        Palette {
            surface: c(surface.0, surface.1),
            surface_solid: c(surface.0, surface.1),
            field: c(0xEEF0F3FF, 0x373D46FF),
            text: f(0x111418FF, 0xE9ECEFFF),
            body: f(0x2B323BFF, 0xCDD2D8FF),
            secondary: f(0x5A636EFF, 0xA3ABB5FF),
            tertiary: f(0x8B939DFF, 0x7D8691FF),
            divider: c(0xE4E7EBFF, 0x3B414AFF),
            hover: c(0xF2F4F7FF, 0x343A43FF),
            selected: c(0xE8F0FEFF, 0x27374FFF),
            accent: c(0x3885F5FF, 0x3D82EEFF),
            accent_strong: f(0x1F5FCFFF, 0x7AAEF8FF),
            accent_soft: c(0x3885F51F, 0x3D82EE33),
            on_accent: c(0xFFFFFFFF, 0xFFFFFFFF),
            danger: f(0xD93D30FF, 0xEF6A5EFF),
            danger_soft: c(0xD93D301A, 0xEF6A5E29),
            good: f(0x1E8E4EFF, 0x4CC27FFF),
            warn: f(0xB86E00FF, 0xE5A23EFF),
            needle_south: f(0xA9B0B9FF, 0x6E7782FF),
            lift: c(0xFFFFFF80, 0xFFFFFF14),
            shade: c(0x0000000D, 0xFFFFFF12),
            toast: c(0x1C2128F0, 0x3A414BF0),
            on_toast: c(0xFFFFFFFF, 0xF2F4F7FF),
            sign_light: look.sign_light(),
        }
    }
}

/// How a kind of place shows: its icon (or letters) and colour.
pub fn category_look(key: &str) -> (Option<Icon>, &'static str, u32) {
    match key {
        "fuel" => (Some(Icon::Fuel), "", 0xE8710AFF),
        "charging" | "fast_charging" => (Some(Icon::Charging), "", 0x12A150FF),
        "restaurant" | "fast_food" => (Some(Icon::Food), "", 0xE24A3BFF),
        "cafe" => (Some(Icon::Coffee), "", 0x9A6233FF),
        "bar" => (Some(Icon::Food), "", 0xC2417AFF),
        "grocery" | "convenience" => (Some(Icon::Grocery), "", 0x2E9E5BFF),
        "pharmacy" => (Some(Icon::Hospital), "", 0x1A9C8CFF),
        "hospital" | "clinic" => (Some(Icon::Hospital), "", 0xD93D30FF),
        "parking" => (None, "P", 0x2F6FDDFF),
        "lodging" => (Some(Icon::Lodging), "", 0x7B4FD6FF),
        "atm" | "bank" => (None, "$", 0x3A7D44FF),
        "rest_area" => (Some(Icon::Tree), "", 0x4E7D3AFF),
        "toilets" => (None, "WC", 0x5C6B7AFF),
        "park" | "camping" => (Some(Icon::Tree), "", 0x3E8E41FF),
        "shopping" | "hardware" => (Some(Icon::Bag), "", 0x2B7BB9FF),
        "airport" => (Some(Icon::Plane), "", 0x5160C7FF),
        "station" => (Some(Icon::Train), "", 0x5160C7FF),
        "car_repair" | "car_wash" => (Some(Icon::Wrench), "", 0x5C6B7AFF),
        "museum" | "attraction" | "cinema" => (Some(Icon::Flag), "", 0xC2417AFF),
        _ => (Some(Icon::Pin), "", 0xE24A3BFF),
    }
}

/// A duration as a driver reads it: "45 s", "6 min", "1 h 12 min".
pub fn duration(s: f64) -> String {
    let min = (s / 60.0).round() as i64;
    if s < 45.0 {
        "<1 min".to_owned()
    } else if min < 60 {
        format!("{min} min")
    } else {
        let (h, m) = (min / 60, min % 60);
        if m == 0 { format!("{h} h") } else { format!("{h} h {m} min") }
    }
}

/// The local clock time `seconds` from now: "2:41 PM" or "14:41".
pub fn clock_in(seconds: f64, twelve_hour: bool) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let t = (now + seconds.round() as i64) as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    let (h, m) = (tm.tm_hour, tm.tm_min);
    if twelve_hour {
        let h12 = if h % 12 == 0 { 12 } else { h % 12 };
        format!("{h12}:{m:02} {}", if h < 12 { "AM" } else { "PM" })
    } else {
        format!("{h}:{m:02}")
    }
}

/// The car's energy, as the interface tells of it.
#[derive(Clone, Copy, Debug)]
pub struct Tank {
    pub electric: bool,
    /// Joules when full, and in hand now.
    pub capacity: f64,
    pub level: f64,
    /// The share to keep in hand.
    pub reserve: f64,
    /// Joules in a kilowatt-hour of charge, or a litre of fuel.
    pub unit: f64,
}

/// How a level reads, a share of capacity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    Plenty,
    /// Under the reserve.
    Low,
    /// Short of getting there.
    Short,
}

impl Tank {
    pub fn reading(&self, share: f64) -> Reading {
        if share < 0.0 {
            Reading::Short
        } else if share < self.reserve {
            Reading::Low
        } else {
            Reading::Plenty
        }
    }

    /// A share of capacity: "54%", or "Out of range" short of it.
    pub fn share_text(&self, share: f64) -> String {
        if share < 0.0 { "Out of range".to_owned() } else { format!("{:.0}%", (share * 100.0).floor()) }
    }

    /// Energy as the driver buys it: "1.4 kWh", "0.6 L", "0.2 gal".
    pub fn quantity_text(&self, joules: f64, gallons: bool) -> String {
        let q = joules / self.unit.max(1.0);
        let (q, unit) = if self.electric { (q, "kWh") } else if gallons { (q / 3.785_411_784, "gal") } else { (q, "L") };
        if q < 9.95 { format!("{q:.1} {unit}") } else { format!("{q:.0} {unit}") }
    }

    pub fn icon(&self) -> Icon {
        if self.electric { Icon::Charging } else { Icon::Fuel }
    }
}

/// Ease out: fast, then settling.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Where the viewer keeps what it remembers and logs.
pub fn state_dir() -> Option<std::path::PathBuf> {
    let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
    #[cfg(target_os = "macos")]
    let dir = home.join("Library/Application Support/annaiki");
    #[cfg(not(target_os = "macos"))]
    let dir = std::env::var_os("XDG_STATE_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| home.join(".local/state")).join("annaiki");
    Some(dir)
}

/// Move `value` towards `target` over about `tau` seconds.
pub fn approach(value: &mut f32, target: f32, dt: f32, tau: f32) -> bool {
    let d = target - *value;
    if d.abs() < 0.002 {
        *value = target;
        return false;
    }
    *value += d * (1.0 - (-dt / tau).exp());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Past the fade's middle toward night, not yet flipped; then flipped.
    /// The sheets are day's throughout, then night's.
    #[test]
    fn the_sheets_keep_to_their_side() {
        let (day, night) = (Palette::at(Look::DAY), Palette::at(Look::NIGHT));
        let p = Palette::at(Look { night: 0.55, flip: 0.0, brightness: 1.0 });
        assert_eq!((p.surface, p.text, p.tertiary), (day.surface, day.text, day.tertiary));
        let p = Palette::at(Look { night: 0.65, flip: 1.0, brightness: 1.0 });
        assert_eq!((p.surface, p.text, p.tertiary), (night.surface, night.text, night.tertiary));
    }

    /// Frame by frame through a flip.
    /// Text is day's or night's, never between, and stands off the surface
    /// throughout.
    #[test]
    fn text_jumps_across_a_flip() {
        let (day, night) = (Palette::at(Look::DAY), Palette::at(Look::NIGHT));
        let l = |c: u32| crate::style::lightness([(c >> 24) as f32 / 255.0, ((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, 1.0]);
        for i in 0..=100 {
            let p = Palette::at(Look { night: 0.6, flip: i as f32 / 100.0, brightness: 1.0 });
            assert!(p.text == day.text || p.text == night.text);
            assert!((l(p.text) - l(p.surface)).abs() > 0.35, "at {i}%");
        }
    }

    #[test]
    fn formats() {
        assert_eq!(duration(30.0), "<1 min");
        assert_eq!(duration(360.0), "6 min");
        assert_eq!(duration(4320.0), "1 h 12 min");
    }
}
