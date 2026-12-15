//! How a place presents its roads to drivers: the units distances are given
//! in and how they're written, which side traffic keeps to, the clock, and
//! the sign system whose look signs and sign-like elements take. Looked up
//! by the ISO 3166 code of the jurisdiction ("US-MI", "JP-13", "JP"): the
//! place a sign or instruction is about, not where the viewer is.

/// How distances are given.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Distances {
    /// Miles, and feet under a tenth of one; signs give quarter miles.
    #[default]
    Imperial,
    /// Kilometres to a tenth under ten, metres under one.
    Metric,
    /// Whole kilometres, and metres in round steps under one, as Japan's
    /// signs give them: never a decimal.
    MetricWhole,
    /// Miles, and yards close by, as Britain's signs give them: "½ m",
    /// "1¼ m", "300 yds".
    Yards,
    /// Kilometres, and metres under two of them, as continental Europe's
    /// advance signs give them ("2000 m", "500 m"); a decimal comma.
    Metres,
    /// As `Metric`, with a decimal comma on signs ("2,5 km").
    MetricComma,
    /// As `Metres`, its units in Cyrillic on signs ("800 м", "2 км").
    MetresCyrillic,
}

impl Distances {
    pub fn metric(self) -> bool {
        !matches!(self, Distances::Imperial | Distances::Yards)
    }

    /// A distance as interface text gives it: "2.4 mi", "400 m", "25 km".
    pub fn text(self, m: f64) -> String {
        let (number, unit) = self.parts(m);
        format!("{number} {unit}")
    }

    /// The number and unit of a distance as interface text gives it.
    pub fn parts(self, m: f64) -> (String, &'static str) {
        match self {
            Distances::Yards if m < 1609.344 / 4.0 => (format!("{}", ((m / 0.9144 / 10.0).round() * 10.0).max(10.0) as i64), "yd"),
            Distances::Imperial | Distances::Yards => {
                let mi = m / 1609.344;
                if mi < 0.1 {
                    (format!("{}", ((m * 3.2808 / 50.0).round() * 50.0).max(50.0) as i64), "ft")
                } else if mi < 10.0 {
                    (format!("{mi:.1}"), "mi")
                } else {
                    (format!("{mi:.0}"), "mi")
                }
            }
            Distances::Metric | Distances::Metres | Distances::MetricComma | Distances::MetresCyrillic => {
                if m < 950.0 {
                    (format!("{}", ((m / 50.0).round() * 50.0).max(50.0) as i64), "m")
                } else if m < 10_000.0 {
                    (format!("{:.1}", m / 1000.0), "km")
                } else {
                    (format!("{:.0}", m / 1000.0), "km")
                }
            }
            Distances::MetricWhole => {
                if m < 1000.0 {
                    // Tens close by, as a turn nears; fifties, then hundreds.
                    let step = if m < 100.0 { 10.0 } else if m < 300.0 { 50.0 } else { 100.0 };
                    (format!("{}", ((m / step).round() * step).max(10.0) as i64), "m")
                } else {
                    (format!("{:.0}", (m / 1000.0).round()), "km")
                }
            }
        }
    }

    /// A distance as an advance guide sign gives it, number and unit.
    pub fn sign_parts(self, m: f64) -> (String, &'static str) {
        match self {
            Distances::Imperial => {
                let feet = m / 0.3048;
                if feet <= 1000.0 {
                    return (format!("{}", ((feet / 100.0).round() * 100.0).max(100.0) as u32), "FT");
                }
                let quarters = (m / 1609.344 * 4.0).round() as u32;
                let (whole, part) = (quarters / 4, quarters % 4);
                let frac = ["", "¼", "½", "¾"][part as usize];
                let number = match (whole, frac) {
                    (0, f) => f.to_owned(),
                    (w, "") => w.to_string(),
                    (w, f) => format!("{w} {f}"),
                };
                (number, if quarters <= 4 { "MILE" } else { "MILES" })
            }
            Distances::Metric | Distances::MetricComma => {
                if m < 1000.0 {
                    return (format!("{}", ((m / 100.0).round() * 100.0).max(100.0) as u32), "m");
                }
                let km = (m / 500.0).round() * 0.5;
                let text = if km.fract() == 0.0 { format!("{km:.0}") } else { format!("{km:.1}") };
                (if self == Distances::MetricComma { text.replace('.', ",") } else { text }, "km")
            }
            Distances::Metres | Distances::MetresCyrillic => {
                let cyrillic = self == Distances::MetresCyrillic;
                if m < 1950.0 {
                    return (format!("{}", ((m / 100.0).round() * 100.0).max(100.0) as u32), if cyrillic { "м" } else { "m" });
                }
                let km = (m / 500.0).round() * 0.5;
                (if km.fract() == 0.0 { format!("{km:.0}") } else { format!("{km:.1}").replace('.', ",") }, if cyrillic { "км" } else { "km" })
            }
            // Britain's: yards to the nearest ten under a quarter mile; then
            // quarters, "m" for miles; whole miles from three.
            Distances::Yards => {
                let mi = m / 1609.344;
                if mi < 0.25 {
                    return (format!("{}", ((m / 0.9144 / 10.0).round() * 10.0).max(10.0) as u32), "yds");
                }
                if mi >= 3.0 {
                    return (format!("{:.0}", mi.round()), "m");
                }
                let quarters = (mi * 4.0).round() as u32;
                let (whole, part) = (quarters / 4, quarters % 4);
                let frac = ["", "¼", "½", "¾"][part as usize];
                (if whole == 0 { frac.to_owned() } else { format!("{whole}{frac}") }, "m")
            }
            // As Japan's advance signs: 150 m, 300 m, 500 m, 1 km, 2 km.
            Distances::MetricWhole => {
                if m < 1000.0 {
                    let step = if m < 200.0 { 50.0 } else { 100.0 };
                    return (format!("{}", ((m / step).round() * step).max(50.0) as u32), "m");
                }
                (format!("{:.0}", (m / 1000.0).round().max(1.0)), "km")
            }
        }
    }

    /// A sign's distance as one string: "½ MILE", "500 m", "2 km".
    pub fn sign(self, m: f64) -> String {
        let (number, unit) = self.sign_parts(m);
        format!("{number} {unit}")
    }

    /// A distance as a list of a sign's (an exit list's rows) gives it: as
    /// interface text, with the sign's decimal and its units' script.
    pub fn listed(self, m: f64) -> String {
        let (number, unit) = self.parts(m);
        let number = if matches!(self, Distances::Metres | Distances::MetricComma | Distances::MetresCyrillic) { number.replace('.', ",") } else { number };
        let unit = match (self, unit) {
            (Distances::MetresCyrillic, "km") => "км",
            (Distances::MetresCyrillic, "m") => "м",
            (_, u) => u,
        };
        format!("{number} {unit}")
    }
}

/// Whose signs, and so how sign-like elements look.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SignSystem {
    /// The MUTCD's: green guide signs, blue service signs, FHWA lettering,
    /// exits on tabs; the US's, and as Canada follows it.
    #[default]
    Mutcd,
    /// Mexico's (NOM-034-SCT2/SEDATU-2022, and SCT's Manual de
    /// señalización vial): the MUTCD's green guide signs with route shields
    /// black on white, destinations without the compass, and an exit's
    /// number on a white SALIDA panel below its destination sign.
    Mexico,
    /// Japan's (道路標識令): guide signs blue on ordinary roads and green on
    /// expressways, Japanese over its romaji, exit numbers boxed in white,
    /// lane-use panels with their lanes lined off.
    Japan,
    /// Each other country's own (see the viewer's `panel::style`).
    Britain,
    France,
    Germany,
    Italy,
    Spain,
    Netherlands,
    Belgium,
    Poland,
    Czechia,
    Turkey,
    China,
    HongKong,
    Macau,
    Taiwan,
    Korea,
    Australia,
    NewZealand,
    SouthAfrica,
    Malaysia,
    Philippines,
    Indonesia,
    India,
    Pakistan,
    Thailand,
    Vietnam,
    Brazil,
    Argentina,
    Saudi,
    Emirates,
    Russia,
    Belarus,
    Ukraine,
    Moldova,
    Kazakhstan,
    Georgia,
    Azerbaijan,
    Mongolia,
    NorthKorea,
    Norway,
    Finland,
    Estonia,
    Latvia,
    Lithuania,
    Slovakia,
    Hungary,
    Romania,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Conventions {
    pub distances: Distances,
    pub drives_left: bool,
    /// Times on the twelve-hour clock.
    pub twelve_hour: bool,
    pub signs: SignSystem,
}

impl Default for Conventions {
    fn default() -> Self {
        US
    }
}

const US: Conventions = Conventions { distances: Distances::Imperial, drives_left: false, twelve_hour: true, signs: SignSystem::Mutcd };
const METRIC_MUTCD: Conventions = Conventions { distances: Distances::Metric, twelve_hour: false, ..US };
const MEXICO: Conventions = Conventions { signs: SignSystem::Mexico, ..METRIC_MUTCD };
const JAPAN: Conventions =
    Conventions { distances: Distances::MetricWhole, drives_left: true, twelve_hour: false, signs: SignSystem::Japan };

/// The conventions of the country whose route a shield kind marks, for
/// where there's no jurisdiction to go by.
pub fn of_route_kind(kind: u8) -> Conventions {
    use crate::signs::*;
    match kind {
        SHIELD_JP_NATIONAL | SHIELD_JP_PREFECTURAL | SHIELD_JP_EXPRESSWAY | SHIELD_JP_CREST => JAPAN,
        SHIELD_MX_FEDERAL | SHIELD_MX_FEDERAL_TOLL | SHIELD_MX_STATE => MEXICO,
        k if crate::signs::metric(k) && k != SHIELD_NAMED => of("CA"),
        _ => US,
    }
}

/// Whether a point (degrees × 1e7) is in Japan, roughly, for where no
/// boundary says: its islands' box, less the Asian mainland, Korea's side of
/// the Korea Strait (Ulleungdo too, not Tsushima or Kyushu), China's islands
/// off Shanghai and the southern Kurils.
pub fn in_japan(c: [i32; 2]) -> bool {
    let (x, y) = (c[0] as f64 * 1e-7, c[1] as f64 * 1e-7);
    // The strait's line, as (latitude, longitude): Korea lies west of it.
    const STRAIT: [(f64, f64); 7] = [(33.0, 128.0), (34.0, 128.4), (34.6, 128.95), (35.0, 129.35), (35.6, 129.8), (36.5, 129.8), (37.3, 131.3)];
    let strait = |y: f64| {
        let i = STRAIT.partition_point(|p| p.0 <= y);
        match i {
            0 => STRAIT[0].1,
            i if i == STRAIT.len() => STRAIT[i - 1].1,
            i => {
                let ((y0, x0), (y1, x1)) = (STRAIT[i - 1], STRAIT[i]);
                x0 + (y - y0) / (y1 - y0) * (x1 - x0)
            }
        }
    };
    let korea = (33.0..38.8).contains(&y) && x < strait(y);
    let mainland = y >= 38.8 && x < 139.0;
    let china = y > 26.0 && x < 125.0;
    let kurils = x > 145.85 || (x > 145.45 && y > 43.6);
    (122.0..154.0).contains(&x) && (20.0..45.6).contains(&y) && !korea && !mainland && !china && !kurils
}

/// The country a point's routes are signed by, where no jurisdiction says:
/// "JP" in Japan, else "".
pub fn country_at(c: [i32; 2]) -> &'static str {
    if in_japan(c) { "JP" } else { "" }
}

/// The country of a jurisdiction's code: "US-MI" → "US"; Hong Kong's and
/// Macau's, as China's subdivisions are coded, their own.
pub fn country(code: &str) -> &str {
    match code {
        "CN-HK" | "CN-91" => "HK",
        "CN-MO" | "CN-92" => "MO",
        "CN-TW" | "CN-71" => "TW",
        _ => code.split('-').next().unwrap_or(""),
    }
}

/// A jurisdiction's conventions, by its ISO 3166 code; the US's for one
/// unknown.
pub fn of(code: &str) -> Conventions {
    // Puerto Rico's signs give kilometers (and speeds in miles per hour).
    if matches!(code, "US-PR" | "PR") {
        return Conventions { distances: Distances::Metric, ..US };
    }
    let c = |distances, drives_left, twelve_hour, signs| Conventions { distances, drives_left, twelve_hour, signs };
    use Distances::*;
    use SignSystem as S;
    match country(code) {
        "" | "US" | "GU" | "AS" | "MP" => US,
        "GB" | "IM" | "JE" | "GG" => c(Yards, true, true, S::Britain),
        "FR" => c(Metres, false, false, S::France),
        "DE" => c(Metres, false, false, S::Germany),
        "IT" => c(Metres, false, false, S::Italy),
        "ES" => c(Metres, false, false, S::Spain),
        "NL" => c(Metres, false, false, S::Netherlands),
        "BE" => c(Metres, false, false, S::Belgium),
        "PL" => c(Metres, false, false, S::Poland),
        "CZ" => c(Metres, false, false, S::Czechia),
        "TR" => c(Metres, false, false, S::Turkey),
        "CN" => c(Metric, false, false, S::China),
        "HK" => c(Metric, true, true, S::HongKong),
        "MO" => c(Metric, true, false, S::Macau),
        "TW" => c(Metric, false, false, S::Taiwan),
        "KR" => c(Metric, false, false, S::Korea),
        "AU" => c(Metric, true, true, S::Australia),
        "NZ" => c(Metric, true, true, S::NewZealand),
        "ZA" => c(MetricComma, true, false, S::SouthAfrica),
        "MY" => c(Metric, true, true, S::Malaysia),
        "PH" => c(Metric, false, true, S::Philippines),
        "ID" => c(Metric, true, false, S::Indonesia),
        "IN" => c(Metric, true, true, S::India),
        "PK" => c(Metric, true, true, S::Pakistan),
        "TH" => c(Metric, true, false, S::Thailand),
        "VN" => c(Metric, false, false, S::Vietnam),
        "BR" => c(Metric, false, false, S::Brazil),
        "AR" => c(Metric, false, false, S::Argentina),
        "SA" => c(Metric, false, true, S::Saudi),
        "AE" => c(Metric, false, true, S::Emirates),
        "RU" => c(MetresCyrillic, false, false, S::Russia),
        "BY" => c(MetresCyrillic, false, false, S::Belarus),
        "UA" => c(MetresCyrillic, false, false, S::Ukraine),
        "MD" => c(Metres, false, false, S::Moldova),
        "KZ" => c(MetresCyrillic, false, false, S::Kazakhstan),
        "GE" => c(Metres, false, false, S::Georgia),
        "AZ" => c(Metres, false, false, S::Azerbaijan),
        "MN" => c(MetresCyrillic, false, false, S::Mongolia),
        "KP" => c(Metric, false, false, S::NorthKorea),
        "NO" => c(Metres, false, false, S::Norway),
        "FI" => c(Metres, false, false, S::Finland),
        "EE" => c(Metres, false, false, S::Estonia),
        "LV" => c(Metres, false, false, S::Latvia),
        "LT" => c(Metres, false, false, S::Lithuania),
        "SK" => c(Metres, false, false, S::Slovakia),
        "HU" => c(Metres, false, false, S::Hungary),
        "RO" => c(Metres, false, false, S::Romania),
        // The US Virgin Islands keep left with American signs and miles.
        "VI" => Conventions { drives_left: true, ..US },
        "JP" => JAPAN,
        "MX" => MEXICO,
        "CA" => Conventions { twelve_hour: true, ..METRIC_MUTCD },
        // Where traffic keeps left, among the places a map of North America,
        // Europe or Japan reaches.
        "IE" | "MT" | "CY" | "BS" | "JM" | "TT" | "BB" | "AG" | "DM" | "GD" | "KN" | "LC" | "VC" | "AI"
        | "VG" | "KY" | "TC" | "BM" | "MS" | "GY" | "SR" | "FK" => Conventions { drives_left: true, ..METRIC_MUTCD },
        _ => METRIC_MUTCD,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Places either side of Japan's seas, in degrees.
    /// Japan's islands are in it, Kyushu's north and Tsushima too; Korea,
    /// the mainland, China's and Russia's islands nearby aren't.
    #[test]
    fn japan_by_its_box() {
        let at = |x: f64, y: f64| in_japan([(x * 1e7) as i32, (y * 1e7) as i32]);
        let japan = [
            (130.40, 33.59, "Fukuoka"),
            (130.88, 33.88, "Kitakyushu"),
            (130.94, 33.96, "Shimonoseki"),
            (129.29, 34.20, "Tsushima"),
            (129.71, 33.79, "Iki"),
            (128.84, 32.70, "Goto"),
            (139.69, 35.70, "Tokyo"),
            (141.35, 43.06, "Sapporo"),
            (141.67, 45.41, "Wakkanai"),
            (145.58, 43.33, "Nemuro"),
            (127.68, 26.21, "Naha"),
            (123.00, 24.47, "Yonaguni"),
            (138.40, 38.00, "Sado"),
        ];
        let not = [
            (129.07, 35.18, "Busan"),
            (129.43, 35.53, "Ulsan"),
            (126.98, 37.57, "Seoul"),
            (126.53, 33.50, "Jeju"),
            (130.90, 37.48, "Ulleungdo"),
            (125.75, 39.03, "Pyongyang"),
            (131.88, 43.12, "Vladivostok"),
            (122.45, 30.72, "Shengsi"),
            (145.86, 44.03, "Yuzhno-Kurilsk"),
            (121.56, 25.04, "Taipei"),
            (-95.55, 42.75, "Cherokee"),
        ];
        for (x, y, name) in japan {
            assert!(at(x, y), "{name}");
        }
        for (x, y, name) in not {
            assert!(!at(x, y), "{name}");
        }
    }

    #[test]
    fn by_jurisdiction() {
        assert_eq!(of("US-MI"), US);
        assert_eq!(of("JP-13").signs, SignSystem::Japan);
        assert!(of("JP").drives_left && !of("CA-ON").drives_left && of("GB").drives_left);
        assert_eq!(of("").distances, Distances::Imperial);
        assert_eq!(of("US-PR"), Conventions { distances: Distances::Metric, ..US });
        assert_eq!(of("PR").distances, Distances::Metric);
        assert_eq!(of("MX-NLE").signs, SignSystem::Mexico);
        assert!(of("MX").distances.metric() && of("CA-ON").signs == SignSystem::Mutcd);
    }

    #[test]
    fn distances() {
        let d = Distances::Imperial;
        assert_eq!(d.text(3862.0), "2.4 mi");
        assert_eq!(d.text(60.0), "200 ft");
        assert_eq!(d.sign(805.0), "½ MILE");
        let d = Distances::Metric;
        assert_eq!(d.text(420.0), "400 m");
        assert_eq!(d.text(25_400.0), "25 km");
        assert_eq!(d.text(1_430.0), "1.4 km");
        // Japan: never a decimal.
        let d = Distances::MetricWhole;
        assert_eq!(d.text(1_430.0), "1 km");
        assert_eq!(d.text(1_600.0), "2 km");
        assert_eq!(d.text(47.0), "50 m");
        assert_eq!(d.text(420.0), "400 m");
        assert_eq!(d.sign(140.0), "150 m");
        assert_eq!(d.sign(2_300.0), "2 km");
        assert_eq!(d.sign(700.0), "700 m");
        // Britain's: yards, then quarters of a mile, "m" for miles.
        let d = Distances::Yards;
        assert_eq!(d.sign(270.0), "300 yds");
        assert_eq!(d.sign(805.0), "½ m");
        assert_eq!(d.sign(2_000.0), "1¼ m");
        assert_eq!(d.sign(8_000.0), "5 m");
        assert_eq!(d.text(200.0), "220 yd");
        // Continental Europe's advance signs: metres under two km.
        let d = Distances::Metres;
        assert_eq!(d.sign(1_020.0), "1000 m");
        assert_eq!(d.sign(2_480.0), "2,5 km");
        assert_eq!(Distances::MetricComma.sign(2_480.0), "2,5 km");
    }

    /// Each market's side of the road, units and signs.
    #[test]
    fn around_the_world() {
        for (code, left, signs) in [
            ("GB-ENG", true, SignSystem::Britain),
            ("FR-IDF", false, SignSystem::France),
            ("CN-HK", true, SignSystem::HongKong),
            ("CN-JS", false, SignSystem::China),
            ("AU-NSW", true, SignSystem::Australia),
            ("ZA-GP", true, SignSystem::SouthAfrica),
            ("IN-MH", true, SignSystem::India),
            ("BR-SP", false, SignSystem::Brazil),
        ] {
            assert_eq!((of(code).drives_left, of(code).signs), (left, signs), "{code}");
        }
        assert!(!of("GB").distances.metric() && of("IE").distances.metric());
    }
}
