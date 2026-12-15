//! Each country's guide signs, as the guidance card and the exit list take
//! them: the colours of a sign for a freeway, an ordinary road and a local
//! destination, and of a service sign; how an exit's number is shown;
//! whether a sign letters its routes' numbers or carries their markers;
//! and the words it uses. From the sources in each country's SPEC.md
//! (~/Downloads/osm-proc/signs-<cc>/).

use annaiki_format::conventions::SignSystem;
use annaiki_format::signs::{FACE_KR_GOTHIC, FACE_SC_GOTHIC, FACE_TC_GOTHIC, Route, SHIELD_COUNTRY};

/// A colour as 0xRRGGBB, opaque.
const fn rgb(c: u32) -> u32 {
    0xFF00_0000 | (c & 0xFF) << 16 | (c & 0xFF00) | (c >> 16 & 0xFF)
}

pub const WHITE: u32 = 0xFFFF_FFFF;
pub const BLACK: u32 = 0xFF00_0000;

/// A sign's background, its legend, and the colour route numbers are
/// lettered in on it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Colors {
    pub field: u32,
    pub ink: u32,
    pub routes: u32,
}

const fn colors(field: u32, ink: u32) -> Colors {
    Colors { field: rgb(field), ink: rgb(ink), routes: rgb(ink) }
}

/// How an exit's number is shown.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Exit {
    /// On a tab abutting the sign, on the exit's side: the word, then the
    /// number, in the sign's colours, or the number boxed in its own
    /// (China's green number on a white oval).
    Tab { word: &'static str, boxed: Option<(u32, u32)> },
    /// On a white panel below the sign, as wide as it, lettered black
    /// (Mexico's SALIDA).
    Below { word: &'static str },
    /// In a box on the sign, at its top on the exit's side: its field,
    /// legend and border (the sign's own where None), the word over the
    /// number, and the exit pictogram before it.
    Plate { field: Option<u32>, ink: Option<u32>, border: Option<u32>, word: Option<&'static str>, pictogram: bool },
}

/// What a sign says, where it says it in words.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Words {
    pub rest_area: &'static str,
    pub services: &'static str,
    pub parking: &'static str,
    pub welcome: &'static str,
    pub closed: &'static str,
    /// Before routes reached by way of the road ("TO"); None where signs
    /// put them in brackets, or say nothing.
    pub to: Option<&'static str>,
    pub brackets: bool,
}

const ENGLISH: Words = Words { rest_area: "REST AREA", services: "SERVICES", parking: "PARKING AREA", welcome: "WELCOME CENTER", closed: "CLOSED", to: Some("TO"), brackets: false };

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Class {
    Freeway,
    Road,
    Local,
}

#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub freeway: Colors,
    pub road: Colors,
    pub local: Colors,
    pub service: Colors,
    pub exit: Exit,
    /// Route numbers lettered on the sign in its `routes` colour, not on
    /// their markers (Australia's and South Africa's yellow).
    pub routes_as_text: bool,
    pub words: Words,
    /// The face its own script is lettered in, among the Latin (China's,
    /// Taiwan's, Korea's).
    pub cjk: Option<u8>,
    /// Road names abbreviated as English-speaking countries' signs do.
    pub abbreviates: bool,
    /// The compass words its signs use, whole and short, by N, E, S, W.
    compass: [[&'static str; 4]; 2],
    /// The class of sign for a road, by its routes and whether it's a
    /// freeway.
    class: fn(&[Route], bool) -> Class,
}

impl Style {
    /// A cardinal direction (b'N'…) as the country's signs letter it.
    pub fn compass(&self, d: u8, whole: bool) -> &'static str {
        let i = match d {
            b'N' => 0,
            b'E' => 1,
            b'S' => 2,
            b'W' => 3,
            _ => return "",
        };
        self.compass[!whole as usize][i]
    }

    pub fn colors(&self, routes: &[Route], freeway: bool) -> Colors {
        match (self.class)(routes, freeway) {
            Class::Freeway => self.freeway,
            Class::Road => self.road,
            Class::Local => self.local,
        }
    }
}

/// Whether any of the routes is of a country's class.
fn any(routes: &[Route], classes: &[&str]) -> bool {
    routes.iter().any(|r| r.kind == SHIELD_COUNTRY && classes.iter().any(|c| r.county.split('\t').next() == Some(c)))
}

fn by_freeway(_: &[Route], freeway: bool) -> Class {
    if freeway { Class::Freeway } else { Class::Road }
}

fn always_road(_: &[Route], _: bool) -> Class {
    Class::Road
}

/// The MUTCD's green, the Manual's figures' (#006F51), and its service blue.
pub const MUTCD: Style = Style {
    freeway: colors(0x006F51, 0xFFFFFF),
    road: colors(0x006F51, 0xFFFFFF),
    local: colors(0x006F51, 0xFFFFFF),
    service: colors(0x005B9D, 0xFFFFFF),
    exit: Exit::Tab { word: "EXIT", boxed: None },
    routes_as_text: false,
    words: ENGLISH,
    cjk: None,
    abbreviates: true,
    compass: ENGLISH_COMPASS,
    class: always_road,
};

const ENGLISH_COMPASS: [[&str; 4]; 2] = [["NORTH", "EAST", "SOUTH", "WEST"], ["N", "E", "S", "W"]];

pub fn style(system: SignSystem) -> Style {
    use SignSystem as S;
    let plate = |field: Option<u32>, ink: Option<u32>, border: Option<u32>, word, pictogram| Exit::Plate {
        field: field.map(rgb),
        ink: ink.map(rgb),
        border: border.map(rgb),
        word,
        pictogram,
    };
    match system {
        S::Mutcd | S::Japan => MUTCD,
        S::Mexico => Style {
            exit: Exit::Below { word: "SALIDA" },
            words: Words { closed: "CERRADA", ..ENGLISH },
            ..MUTCD
        },
        // Britain (TSM Chapter 7): motorways' signs blue, primary routes'
        // green with their numbers yellow, the rest white; a junction's
        // number white on black in a white border; routes reached by way
        // of the road in brackets.
        S::Britain => Style {
            freeway: colors(0x0072BB, 0xFFFFFF),
            road: Colors { routes: rgb(0xFFD500), ..colors(0x00633A, 0xFFFFFF) },
            local: colors(0xFFFFFF, 0x000000),
            service: colors(0x0072BB, 0xFFFFFF),
            exit: plate(Some(0x000000), Some(0xFFFFFF), Some(0xFFFFFF), None, false),
            words: Words { rest_area: "Rest Area", services: "Services", parking: "Parking", welcome: "Services", closed: "CLOSED", to: None, brackets: true },
            class: |routes, freeway| {
                if freeway || any(routes, &["GB:M"]) {
                    Class::Freeway
                } else if any(routes, &["GB:AP"]) {
                    Class::Road
                } else {
                    Class::Local
                }
            },
            ..MUTCD
        },
        // France (IISR, 5e partie): autoroutes' blue, the green of major
        // towns' routes, the white of local ones; the exit's number in its
        // white capsule outlined black, after the exit pictogram.
        S::France => Style {
            abbreviates: false,
            freeway: colors(0x0055A3, 0xFFFFFF),
            road: colors(0x00704A, 0xFFFFFF),
            local: colors(0xFFFFFF, 0x000000),
            service: colors(0x0055A3, 0xFFFFFF),
            exit: plate(Some(0xFFFFFF), Some(0x000000), Some(0x000000), None, true),
            words: Words { rest_area: "Aire", services: "Aire de services", parking: "Parking", welcome: "Aire", closed: "FERMÉE", to: None, brackets: false },
            class: |routes, freeway| {
                if freeway || any(routes, &["FR:A"]) {
                    Class::Freeway
                } else if any(routes, &["FR:N", "FR:E"]) || routes.is_empty() {
                    Class::Road
                } else {
                    Class::Local
                }
            },
            ..MUTCD
        },
        // Germany (StVO, RWB): the Autobahn's blue, every other road's
        // yellow; the junction's number white in a white frame on blue,
        // after the exit pictogram.
        S::Germany => Style {
            abbreviates: false,
            freeway: colors(0x154889, 0xFFFFFF),
            road: colors(0xF0C900, 0x000000),
            local: colors(0xFFFFFF, 0x000000),
            service: colors(0x154889, 0xFFFFFF),
            exit: plate(Some(0x154889), Some(0xFFFFFF), Some(0xFFFFFF), None, true),
            words: Words { rest_area: "Rastplatz", services: "Raststätte", parking: "Parkplatz", welcome: "Rastplatz", closed: "GESPERRT", to: None, brackets: false },
            class: |routes, freeway| if freeway || any(routes, &["DE:A"]) { Class::Freeway } else { Class::Road },
            ..MUTCD
        },
        // Italy (DPR 495/1992 art. 78, 124–129): green for autostrade, blue
        // for extraurban roads, white in towns; services green; exits by
        // name, "uscita".
        S::Italy => Style {
            abbreviates: false,
            freeway: colors(0x009366, 0xFFFFFF),
            road: colors(0x005EBB, 0xFFFFFF),
            local: colors(0xFFFFFF, 0x000000),
            service: colors(0x009366, 0xFFFFFF),
            exit: Exit::Tab { word: "uscita", boxed: None },
            words: Words { rest_area: "Area di sosta", services: "Area di servizio", parking: "Parcheggio", welcome: "Area di servizio", closed: "CHIUSA", to: None, brackets: false },
            class: |routes, freeway| if freeway || any(routes, &["IT:A"]) { Class::Freeway } else { Class::Road },
            ..MUTCD
        },
        // Spain (Norma 8.1-IC): blue for autopistas and autovías, white
        // for conventional roads; the exit's number (its kilometre) after
        // the exit pictogram, in the sign's own colours.
        S::Spain => Style {
            abbreviates: false,
            freeway: colors(0x0055A4, 0xFFFFFF),
            road: colors(0xFFFFFF, 0x000000),
            local: colors(0xFFFFFF, 0x000000),
            service: colors(0x0055A4, 0xFFFFFF),
            exit: plate(None, None, None, None, true),
            words: Words { rest_area: "Área de descanso", services: "Área de servicio", parking: "Aparcamiento", welcome: "Área de servicio", closed: "CERRADA", to: None, brackets: false },
            class: by_freeway,
            ..MUTCD
        },
        S::Netherlands | S::Belgium => Style {
            abbreviates: false,
            freeway: colors(0x003F87, 0xFFFFFF),
            road: colors(0x003F87, 0xFFFFFF),
            local: colors(0xFFFFFF, 0x000000),
            service: colors(0x003F87, 0xFFFFFF),
            exit: plate(Some(0xFFFFFF), Some(0x003F87), None, None, true),
            words: Words { rest_area: "Parkeerplaats", services: "Verzorgingsplaats", parking: "Parkeerplaats", welcome: "Verzorgingsplaats", closed: "AFGESLOTEN", to: None, brackets: false },
            class: by_freeway,
            ..MUTCD
        },
        S::Poland | S::Czechia | S::Turkey => Style {
            abbreviates: false,
            freeway: colors(0x007A3D, 0xFFFFFF),
            road: colors(0x00509E, 0xFFFFFF),
            local: colors(0xFFFFFF, 0x000000),
            service: colors(0x00509E, 0xFFFFFF),
            exit: plate(Some(0xFFFFFF), Some(0x000000), None, None, true),
            words: Words { closed: "", to: None, ..ENGLISH },
            class: by_freeway,
            ..MUTCD
        },
        // China (GB 5768.2-2022): expressways' green, ordinary roads' blue;
        // an exit's tab green, "出口" over its number on a white oval.
        S::China => Style {
            freeway: colors(0x006B45, 0xFFFFFF),
            road: colors(0x1F4E9A, 0xFFFFFF),
            local: colors(0x1F4E9A, 0xFFFFFF),
            service: colors(0x006B45, 0xFFFFFF),
            exit: Exit::Tab { word: "出口", boxed: Some((rgb(0xFFFFFF), rgb(0x006B45))) },
            words: Words { rest_area: "停车区", services: "服务区", parking: "停车区", welcome: "服务区", closed: "封闭", to: None, brackets: false },
            cjk: Some(FACE_SC_GOTHIC),
            abbreviates: false,
            compass: [["北", "东", "南", "西"], ["北", "东", "南", "西"]],
            class: by_freeway,
            ..MUTCD
        },
        // Hong Kong (TPDM Vol 3): expressways' green, other roads' blue,
        // local destinations' white; the exit's number white on black in
        // a white border.
        S::HongKong | S::Macau => Style {
            freeway: colors(0x007A3D, 0xFFFFFF),
            road: colors(0x1F4E9A, 0xFFFFFF),
            local: colors(0xFFFFFF, 0x000000),
            service: colors(0x1F4E9A, 0xFFFFFF),
            exit: plate(Some(0x000000), Some(0xFFFFFF), Some(0xFFFFFF), None, false),
            words: Words { to: None, ..ENGLISH },
            cjk: Some(FACE_TC_GOTHIC),
            class: by_freeway,
            ..MUTCD
        },
        // Taiwan: green throughout; the exit's number black on its yellow
        // tab.
        S::Taiwan => Style {
            freeway: colors(0x00873C, 0xFFFFFF),
            road: colors(0x00873C, 0xFFFFFF),
            local: colors(0x00873C, 0xFFFFFF),
            service: colors(0x003366, 0xFFFFFF),
            exit: plate(Some(0xFFCC00), Some(0x000000), None, None, false),
            words: Words { rest_area: "休息站", services: "服務區", parking: "停車區", welcome: "服務區", closed: "封閉", to: None, brackets: false },
            cjk: Some(FACE_TC_GOTHIC),
            abbreviates: false,
            compass: [["北 NORTH", "東 EAST", "南 SOUTH", "西 WEST"], ["北", "東", "南", "西"]],
            class: always_road,
            ..MUTCD
        },
        // Korea (도로표지규칙): green, blue for urban roads; the exit's
        // number white on black.
        S::Korea => Style {
            freeway: colors(0x006A3F, 0xFFFFFF),
            road: colors(0x006A3F, 0xFFFFFF),
            local: colors(0x00569B, 0xFFFFFF),
            service: colors(0x00569B, 0xFFFFFF),
            exit: plate(Some(0x000000), Some(0xFFFFFF), None, None, false),
            words: Words { rest_area: "졸음쉼터", services: "휴게소", parking: "졸음쉼터", welcome: "휴게소", closed: "폐쇄", to: None, brackets: false },
            cjk: Some(FACE_KR_GOTHIC),
            abbreviates: false,
            compass: [["북N", "동E", "남S", "서W"], ["북", "동", "남", "서"]],
            class: always_road,
            ..MUTCD
        },
        // Australia (AS 1742.15): green throughout, route numbers lettered
        // fluorescent yellow with no marker; Victoria's exit panel, green
        // "EXIT" over its number on white.
        S::Australia => Style {
            freeway: Colors { routes: rgb(0xFFF200), ..colors(0x1E5B35, 0xFFFFFF) },
            road: Colors { routes: rgb(0xFFF200), ..colors(0x1E5B35, 0xFFFFFF) },
            local: Colors { routes: rgb(0xFFF200), ..colors(0x1E5B35, 0xFFFFFF) },
            service: colors(0x2E3092, 0xFFFFFF),
            exit: plate(Some(0xFFFFFF), Some(0x1E5B35), None, Some("EXIT"), false),
            routes_as_text: true,
            words: ENGLISH,
            cjk: None,
            abbreviates: true,
            compass: ENGLISH_COMPASS,
            class: always_road,
        },
        // New Zealand (TCD Manual Part 10): green, its state highways on
        // their shields; routes reached by way of the road in brackets.
        S::NewZealand => Style {
            freeway: colors(0x1E5B35, 0xFFFFFF),
            road: colors(0x1E5B35, 0xFFFFFF),
            local: colors(0x1E5B35, 0xFFFFFF),
            service: colors(0x2E3092, 0xFFFFFF),
            words: Words { to: None, brackets: true, ..ENGLISH },
            ..MUTCD
        },
        // South Africa (SARTSM): a dual-carriageway freeway's signs blue,
        // every other road's green, route numbers lettered yellow; the
        // exit's number black on a white block; services brown.
        S::SouthAfrica => Style {
            freeway: Colors { routes: rgb(0xFFB700), ..colors(0x003C8A, 0xFFFFFF) },
            road: Colors { routes: rgb(0xFFB700), ..colors(0x00704D, 0xFFFFFF) },
            local: Colors { routes: rgb(0xFFB700), ..colors(0x00704D, 0xFFFFFF) },
            service: colors(0x6B3817, 0xFFFFFF),
            exit: plate(Some(0xFFFFFF), Some(0x000000), None, None, false),
            routes_as_text: true,
            words: Words { to: None, brackets: true, ..ENGLISH },
            cjk: None,
            abbreviates: true,
            compass: ENGLISH_COMPASS,
            class: by_freeway,
        },
        // Malaysia (JKR): expressways' green, JKR's roads' blue; the exit's
        // number black on its yellow tab.
        S::Malaysia => Style {
            freeway: colors(0x00704A, 0xFFFFFF),
            road: colors(0x0050A0, 0xFFFFFF),
            local: colors(0x0050A0, 0xFFFFFF),
            service: colors(0x0050A0, 0xFFFFFF),
            exit: plate(Some(0xFFCC00), Some(0x000000), None, Some("EXIT"), false),
            words: Words { rest_area: "R&R", services: "R&R", parking: "Hentian Sebelah", welcome: "R&R", closed: "DITUTUP", to: None, brackets: false },
            class: by_freeway,
            ..MUTCD
        },
        S::Philippines => MUTCD,
        // Indonesia (PM 13/2014): green; the exit's KELUAR tab, black on
        // white in a black border.
        S::Indonesia => Style {
            abbreviates: false,
            freeway: colors(0x006B3F, 0xFFFFFF),
            road: colors(0x006B3F, 0xFFFFFF),
            local: colors(0x006B3F, 0xFFFFFF),
            service: colors(0x0050A0, 0xFFFFFF),
            exit: plate(Some(0xFFFFFF), Some(0x000000), Some(0x000000), Some("KELUAR"), false),
            words: Words { rest_area: "Rest Area", services: "Rest Area", parking: "Rest Area", welcome: "Rest Area", closed: "DITUTUP", to: None, brackets: false },
            class: always_road,
            ..MUTCD
        },
        // India (IRC:67, MoRTH 2023): expressways' blue, highways' green.
        S::India => Style {
            freeway: colors(0x0A3D9A, 0xFFFFFF),
            road: colors(0x00703C, 0xFFFFFF),
            local: colors(0x0A3D9A, 0xFFFFFF),
            service: colors(0x0A3D9A, 0xFFFFFF),
            class: by_freeway,
            ..MUTCD
        },
        // Pakistan's motorways green, its other roads blue.
        S::Pakistan => Style {
            freeway: colors(0x00703C, 0xFFFFFF),
            road: colors(0x0A3D9A, 0xFFFFFF),
            local: colors(0x0A3D9A, 0xFFFFFF),
            service: colors(0x0A3D9A, 0xFFFFFF),
            class: by_freeway,
            ..MUTCD
        },
        // Thailand (DOH): green overhead and on motorways, white beside
        // ordinary roads.
        S::Thailand => Style {
            abbreviates: false,
            freeway: colors(0x00703C, 0xFFFFFF),
            road: colors(0xFFFFFF, 0x000000),
            local: colors(0xFFFFFF, 0x000000),
            service: colors(0x0A3D9A, 0xFFFFFF),
            class: by_freeway,
            ..MUTCD
        },
        // Vietnam (QCVN 41): expressways' green, other roads' blue.
        S::Vietnam => Style {
            abbreviates: false,
            freeway: colors(0x00703C, 0xFFFFFF),
            road: colors(0x1F4E9A, 0xFFFFFF),
            local: colors(0x1F4E9A, 0xFFFFFF),
            service: colors(0x1F4E9A, 0xFFFFFF),
            exit: Exit::Tab { word: "LỐI RA", boxed: None },
            words: Words { to: None, ..ENGLISH },
            class: by_freeway,
            ..MUTCD
        },
        // Brazil (CONTRAN Vol. III): green (Munsell 10G 3/8), roads and
        // services blue; the exit's number, its kilometre, in the sign's
        // top field after SAÍDA.
        S::Brazil => Style {
            abbreviates: false,
            freeway: colors(0x005643, 0xFFFFFF),
            road: colors(0x005643, 0xFFFFFF),
            local: colors(0x003166, 0xFFFFFF),
            service: colors(0x003166, 0xFFFFFF),
            exit: plate(None, None, None, Some("SAÍDA"), false),
            words: Words { rest_area: "Área de descanso", services: "Posto", parking: "Área de descanso", welcome: "Área de descanso", closed: "FECHADA", to: None, brackets: false },
            class: always_road,
            ..MUTCD
        },
        // Argentina (DNV): green for every road, services blue; exits by
        // SALIDA, unnumbered.
        S::Argentina => Style {
            abbreviates: false,
            freeway: colors(0x006B3F, 0xFFFFFF),
            road: colors(0x006B3F, 0xFFFFFF),
            local: colors(0x006B3F, 0xFFFFFF),
            service: colors(0x0050A0, 0xFFFFFF),
            exit: Exit::Tab { word: "SALIDA", boxed: None },
            words: Words { rest_area: "ÁREA DE DESCANSO", services: "SERVICIOS", parking: "ESTACIONAMIENTO", welcome: "SERVICIOS", closed: "CERRADA", to: Some("A RUTA"), brackets: false },
            class: always_road,
            ..MUTCD
        },
        // Saudi Arabia (SHC 602): green, services blue; the exit's number,
        // its kilometre, on an EXIT tab.
        S::Saudi => Style {
            freeway: colors(0x005632, 0xFFFFFF),
            road: colors(0x005632, 0xFFFFFF),
            local: colors(0xFFFFFF, 0x000000),
            service: colors(0x00346B, 0xFFFFFF),
            class: always_road,
            ..MUTCD
        },
        // The Emirates (Abu Dhabi TR-511): blue toward the federal E
        // routes, green elsewhere; routes reached by way of the road in
        // brackets.
        S::Emirates => Style {
            freeway: colors(0x00346B, 0xFFFFFF),
            road: colors(0x005632, 0xFFFFFF),
            local: colors(0x005632, 0xFFFFFF),
            service: colors(0x00346B, 0xFFFFFF),
            words: Words { to: None, brackets: true, ..ENGLISH },
            class: |routes, _| if any(routes, &["AE:E"]) { Class::Freeway } else { Class::Road },
            ..MUTCD
        },
        // Russia (GOST R 52289-2019, 52290-2024): the motorway's green,
        // other roads' blue, in towns white; exits by the pictogram and
        // number in the sign's colours.
        S::Russia => Style {
            words: Words { rest_area: "Место отдыха", services: "Зона сервиса", parking: "Стоянка", welcome: "Место отдыха", closed: "ЗАКРЫТО", to: None, brackets: false },
            compass: RUSSIAN_COMPASS,
            ..european(0x008C3C, 0x283CA0)
        },
        // Belarus (STB 1300-2014): as Russia's, in Belarusian.
        S::Belarus => Style {
            words: Words { rest_area: "Месца адпачынку", services: "Месца адпачынку", parking: "Стаянка", welcome: "Месца адпачынку", closed: "ЗАЧЫНЕНА", to: None, brackets: false },
            compass: RUSSIAN_COMPASS,
            ..european(0x049646, 0x00428C)
        },
        // Ukraine (DSTU 4100:2021).
        S::Ukraine => Style {
            words: Words { rest_area: "Місце відпочинку", services: "Місце відпочинку", parking: "Місце для стоянки", welcome: "Місце відпочинку", closed: "ЗАКРИТО", to: None, brackets: false },
            compass: [["ПІВНІЧ", "СХІД", "ПІВДЕНЬ", "ЗАХІД"], ["Пн", "Сх", "Пд", "Зх"]],
            ..european(0x21914A, 0x285F9B)
        },
        // Moldova (HG 357/2009, Anexa 3): blue on every road, white in
        // towns.
        S::Moldova => Style {
            words: Words { rest_area: "Loc pentru popas", services: "Loc pentru popas", parking: "Parcare", welcome: "Loc pentru popas", closed: "ÎNCHIS", to: None, brackets: false },
            ..european(0x285F9B, 0x285F9B)
        },
        // Kazakhstan (ST RK 1125): the motorway's green, other roads'
        // blue, in towns white.
        S::Kazakhstan => Style {
            words: Words { rest_area: "Демалыс орны", services: "Демалыс орны", parking: "Тұрақ", welcome: "Демалыс орны", closed: "ЖАБЫҚ", to: None, brackets: false },
            compass: [["СОЛТҮСТІК", "ШЫҒЫС", "ОҢТҮСТІК", "БАТЫС"], ["С", "Ш", "О", "Б"]],
            ..european(0x1E8C3A, 0x1B5EAB)
        },
        // Georgia (decree №546, 2023).
        S::Georgia => Style {
            words: Words { rest_area: "დასვენების ადგილი", services: "დასვენების ადგილი", parking: "ავტოსადგომი", welcome: "დასვენების ადგილი", closed: "დაკეტილია", to: None, brackets: false },
            ..european(0x009559, 0x0072BA)
        },
        // Azerbaijan (Law 517-IQ's annex).
        S::Azerbaijan => Style {
            words: Words { rest_area: "Dincəlmə yeri", services: "Dincəlmə yeri", parking: "Duracaq yeri", welcome: "Dincəlmə yeri", closed: "BAĞLIDIR", to: None, brackets: false },
            ..european(0x246542, 0x21508C)
        },
        // Mongolia (MNS 4597:2014): a trunk road's green, other roads'
        // blue.
        S::Mongolia => Style {
            words: Words { rest_area: "Амрах газар", services: "Амрах газар", parking: "Зогсоол", welcome: "Амрах газар", closed: "ХААЛТТАЙ", to: None, brackets: false },
            class: |routes, freeway| if freeway || any(routes, &["MN:T"]) { Class::Freeway } else { Class::Road },
            ..european(0x008836, 0x0072BC)
        },
        // North Korea: motorways' green, other roads' blue, Hangul in its
        // own spelling.
        S::NorthKorea => Style {
            words: Words { rest_area: "휴계소", services: "휴계소", parking: "주차장", welcome: "휴계소", closed: "페쇄", to: None, brackets: false },
            cjk: Some(FACE_KR_GOTHIC),
            compass: [["북", "동", "남", "서"], ["북", "동", "남", "서"]],
            ..european(0x0DA573, 0x2F476C)
        },
        // Norway (N300): blue on motorways and the roads straight onto
        // them, every other road's yellow; an exit's number in a white
        // field after the exit pictogram.
        S::Norway => Style {
            exit: plate(Some(0xFFFFFF), Some(0x000000), None, None, true),
            words: Words { rest_area: "Rasteplass", services: "Rasteplass", parking: "Parkering", welcome: "Rasteplass", closed: "STENGT", to: None, brackets: false },
            ..european(0x0047B6, 0xF1AB00).with_road_ink(0x000000)
        },
        // Finland (Väylävirasto 20/2020): blue, green toward a motorway;
        // an exit's number in a blue pill after the pictogram.
        S::Finland => Style {
            exit: plate(Some(0x005EB8), Some(0xFFFFFF), Some(0xFFFFFF), None, true),
            words: Words { rest_area: "Levähdysalue", services: "Palvelualue", parking: "Pysäköinti", welcome: "Levähdysalue", closed: "SULJETTU", to: None, brackets: false },
            ..european(0x009775, 0x005EB8)
        },
        // Estonia (regulation nr 12): blue outside towns, white in them.
        S::Estonia => Style {
            words: Words { rest_area: "Puhkekoht", services: "Puhkekoht", parking: "Parkla", welcome: "Puhkekoht", closed: "SULETUD", to: None, brackets: false },
            ..european(0x005EB8, 0x005EB8)
        },
        // Latvia (MK Nr. 279): blue on every road class.
        S::Latvia => Style {
            words: Words { rest_area: "Atpūtas vieta", services: "Atpūtas vieta", parking: "Stāvvieta", welcome: "Atpūtas vieta", closed: "SLĒGTS", to: None, brackets: false },
            ..european(0x25216B, 0x25216B)
        },
        // Lithuania (KET): motorways' green, other roads' blue.
        S::Lithuania => Style {
            words: Words { rest_area: "Poilsio vieta", services: "Poilsio vieta", parking: "Stovėjimo vieta", welcome: "Poilsio vieta", closed: "UŽDARYTA", to: None, brackets: false },
            ..european(0x00963F, 0x004E9E)
        },
        // Slovakia (TP 117): green on motorways and expressways, blue
        // elsewhere; an exit's number white in a white-outlined circle
        // after the pictogram.
        S::Slovakia => Style {
            exit: plate(None, Some(0xFFFFFF), Some(0xFFFFFF), None, true),
            words: Words { rest_area: "Odpočívadlo", services: "Služby", parking: "Parkovisko", welcome: "Odpočívadlo", closed: "UZAVRETÉ", to: None, brackets: false },
            class: |routes, freeway| if freeway || any(routes, &["SK:D"]) { Class::Freeway } else { Class::Road },
            ..european(0x008C27, 0x005B8C)
        },
        // Hungary (40/2001 KöViM, ÚTIR): motorways' blue, national roads'
        // green, local white; a junction's number in a white circle.
        S::Hungary => Style {
            exit: plate(Some(0xFFFFFF), Some(0x000000), None, None, true),
            words: Words { rest_area: "Pihenőhely", services: "Pihenőhely", parking: "Parkoló", welcome: "Pihenőhely", closed: "LEZÁRVA", to: None, brackets: false },
            class: |routes, freeway| if freeway || any(routes, &["HU:M"]) { Class::Freeway } else { Class::Road },
            ..european(0x2C4A8C, 0x038004)
        },
        // Romania (HG 1391/2006): motorways' green, other roads' blue.
        S::Romania => Style {
            words: Words { rest_area: "Parcare", services: "Spațiu de servicii", parking: "Parcare", welcome: "Parcare", closed: "ÎNCHIS", to: None, brackets: false },
            ..european(0x008033, 0x2847A3)
        },
    }
}

/// Continental guide signs: `freeway`'s colour for motorways, `road`'s
/// for other roads, white in towns, services on the road's; an exit's
/// number, where it has one, after the exit pictogram in the sign's own
/// colours.
const fn european(freeway: u32, road: u32) -> Style {
    Style {
        freeway: colors(freeway, 0xFFFFFF),
        road: colors(road, 0xFFFFFF),
        local: colors(0xFFFFFF, 0x000000),
        service: colors(road, 0xFFFFFF),
        exit: Exit::Plate { field: None, ink: None, border: None, word: None, pictogram: true },
        routes_as_text: false,
        words: Words { rest_area: "", services: "", parking: "", welcome: "", closed: "", to: None, brackets: false },
        cjk: None,
        abbreviates: false,
        compass: ENGLISH_COMPASS,
        class: by_freeway,
    }
}

impl Style {
    /// Its ordinary roads' signs lettered `ink` (Norway's black on
    /// yellow), their services as its motorways'.
    const fn with_road_ink(self, ink: u32) -> Style {
        Style { road: Colors { ink: rgb(ink), routes: rgb(ink), ..self.road }, service: self.freeway, ..self }
    }
}

const RUSSIAN_COMPASS: [[&str; 4]; 2] = [["СЕВЕР", "ВОСТОК", "ЮГ", "ЗАПАД"], ["С", "В", "Ю", "З"]];
