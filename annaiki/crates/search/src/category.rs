//! What kinds of places there are to look for, which OSM tags make each,
//! and what people call them.

use crate::text::normalize;
use std::sync::OnceLock;

pub struct Category {
    /// The key a category is stored under.
    pub key: &'static str,
    /// What it's shown as.
    pub label: &'static str,
    /// OSM `key=value` pairs that make a place one (any of them).
    pub tags: &'static [(&'static str, &'static str)],
    /// What a query may call it, in English and Japanese.
    pub words: &'static [&'static str],
    /// Whether places without a name count: a pump is a pump.
    pub unnamed: bool,
}

/// Category 0 is none: a place found only by its name.
pub const NONE: u16 = 0;

pub const CATEGORIES: &[Category] = &[
    Category { key: "other", label: "Place", tags: &[], words: &[], unnamed: false },
    Category {
        key: "fuel",
        label: "Gas station",
        tags: &[("amenity", "fuel")],
        words: &["gas", "gas station", "gas stations", "fuel", "petrol", "gasoline", "diesel", "filling station", "ガソリンスタンド", "ガソスタ", "給油所"],
        unnamed: true,
    },
    Category {
        key: "charging",
        label: "EV charging",
        tags: &[("amenity", "charging_station")],
        words: CHARGING,
        unnamed: true,
    },
    Category {
        key: "restaurant",
        label: "Restaurant",
        tags: &[("amenity", "restaurant"), ("amenity", "food_court")],
        words: &["restaurant", "restaurants", "food", "dinner", "lunch", "breakfast", "eat", "レストラン", "飲食店", "食事"],
        unnamed: false,
    },
    Category {
        key: "fast_food",
        label: "Fast food",
        tags: &[("amenity", "fast_food")],
        words: &["fast food", "food", "drive thru", "drive through", "burgers", "ファストフード", "ファーストフード"],
        unnamed: false,
    },
    Category {
        key: "cafe",
        label: "Café",
        tags: &[("amenity", "cafe"), ("shop", "coffee")],
        words: &["coffee", "cafe", "coffee shop", "espresso", "カフェ", "喫茶店", "喫茶", "コーヒー", "珈琲"],
        unnamed: false,
    },
    Category { key: "bar", label: "Bar", tags: &[("amenity", "bar"), ("amenity", "pub")], words: &["bar", "bars", "pub", "brewery", "バー", "居酒屋", "パブ"], unnamed: false },
    Category {
        key: "grocery",
        label: "Grocery store",
        tags: &[("shop", "supermarket"), ("shop", "grocery"), ("shop", "greengrocer")],
        words: &["grocery", "groceries", "grocery store", "supermarket", "food store", "スーパー", "スーパーマーケット"],
        unnamed: false,
    },
    Category {
        key: "convenience",
        label: "Convenience store",
        tags: &[("shop", "convenience")],
        words: &["convenience store", "convenience", "party store", "corner store", "depanneur", "コンビニ", "コンビニエンスストア"],
        unnamed: false,
    },
    Category {
        key: "pharmacy",
        label: "Pharmacy",
        tags: &[("amenity", "pharmacy"), ("shop", "chemist"), ("healthcare", "pharmacy")],
        words: &["pharmacy", "drugstore", "drug store", "pharmacie", "薬局", "ドラッグストア"],
        unnamed: false,
    },
    Category {
        key: "hospital",
        label: "Hospital",
        tags: &[("amenity", "hospital"), ("healthcare", "hospital")],
        words: &["hospital", "emergency room", "er", "hopital", "病院", "救急病院"],
        unnamed: false,
    },
    Category {
        key: "clinic",
        label: "Clinic",
        tags: &[("amenity", "clinic"), ("healthcare", "clinic"), ("amenity", "doctors"), ("healthcare", "doctor")],
        words: &["urgent care", "clinic", "doctor", "walk in clinic", "クリニック", "診療所", "医院"],
        unnamed: false,
    },
    Category {
        key: "parking",
        label: "Parking",
        tags: &[("amenity", "parking")],
        words: &["parking", "parking lot", "parking garage", "car park", "駐車場", "パーキング", "コインパーキング"],
        unnamed: true,
    },
    Category {
        key: "lodging",
        label: "Lodging",
        tags: &[("tourism", "hotel"), ("tourism", "motel"), ("tourism", "guest_house"), ("tourism", "hostel")],
        words: &["hotel", "hotels", "motel", "motels", "lodging", "inn", "hostel", "ホテル", "旅館", "宿", "宿泊"],
        unnamed: false,
    },
    Category { key: "atm", label: "ATM", tags: &[("amenity", "atm")], words: &["atm", "cash machine"], unnamed: true },
    Category { key: "bank", label: "Bank", tags: &[("amenity", "bank")], words: &["bank", "banks", "credit union", "銀行", "信用金庫"], unnamed: false },
    Category {
        key: "post_office",
        label: "Post office",
        tags: &[("amenity", "post_office")],
        words: &["post office", "postal", "mail", "郵便局"],
        unnamed: false,
    },
    Category { key: "library", label: "Library", tags: &[("amenity", "library")], words: &["library", "bibliotheque", "図書館"], unnamed: false },
    Category {
        key: "school",
        label: "School",
        tags: &[("amenity", "school"), ("amenity", "college"), ("amenity", "university")],
        words: &["school", "college", "university", "campus", "学校", "大学"],
        unnamed: false,
    },
    Category { key: "police", label: "Police", tags: &[("amenity", "police")], words: &["police", "police station", "警察", "警察署", "交番"], unnamed: false },
    Category { key: "fire", label: "Fire station", tags: &[("amenity", "fire_station")], words: &["fire station", "消防署"], unnamed: false },
    Category {
        key: "car_repair",
        label: "Car repair",
        tags: &[("shop", "car_repair"), ("shop", "tyres"), ("shop", "car_parts")],
        words: &["auto repair", "car repair", "mechanic", "tires", "tire shop", "auto parts", "oil change", "自動車整備", "車検", "カー用品", "タイヤ"],
        unnamed: false,
    },
    Category { key: "car_wash", label: "Car wash", tags: &[("amenity", "car_wash")], words: &["car wash", "洗車", "洗車場"], unnamed: false },
    Category {
        key: "rest_area",
        label: "Rest area",
        tags: &[("highway", "rest_area"), ("highway", "services")],
        words: &["rest area", "rest stop", "services", "travel plaza", "service area", "サービスエリア", "パーキングエリア"],
        unnamed: true,
    },
    Category {
        key: "toilets",
        label: "Restrooms",
        tags: &[("amenity", "toilets")],
        words: &["restroom", "restrooms", "bathroom", "toilet", "toilets", "トイレ", "お手洗い"],
        unnamed: true,
    },
    Category { key: "museum", label: "Museum", tags: &[("tourism", "museum")], words: &["museum", "museums", "博物館", "美術館"], unnamed: false },
    Category {
        key: "attraction",
        label: "Attraction",
        tags: &[("tourism", "attraction"), ("tourism", "zoo"), ("tourism", "theme_park"), ("tourism", "viewpoint")],
        words: &["attraction", "attractions", "zoo", "theme park", "viewpoint", "scenic view", "観光", "観光地", "展望台"],
        unnamed: false,
    },
    Category {
        key: "park",
        label: "Park",
        tags: &[("leisure", "park"), ("leisure", "nature_reserve"), ("boundary", "national_park")],
        words: &["park", "parks", "playground", "公園"],
        unnamed: false,
    },
    Category {
        key: "worship",
        label: "Place of worship",
        tags: &[("amenity", "place_of_worship")],
        words: &["church", "churches", "mosque", "synagogue", "temple", "place of worship", "神社", "寺", "お寺", "教会"],
        unnamed: false,
    },
    Category {
        key: "shopping",
        label: "Shopping",
        tags: &[("shop", "mall"), ("shop", "department_store")],
        words: &["mall", "shopping", "shopping mall", "department store", "shopping center", "ショッピングモール", "モール", "デパート", "百貨店"],
        unnamed: false,
    },
    Category {
        key: "hardware",
        label: "Hardware store",
        tags: &[("shop", "hardware"), ("shop", "doityourself")],
        words: &["hardware", "hardware store", "home improvement", "ホームセンター"],
        unnamed: false,
    },
    Category { key: "cinema", label: "Cinema", tags: &[("amenity", "cinema")], words: &["movies", "cinema", "movie theater", "theater", "映画館"], unnamed: false },
    Category { key: "airport", label: "Airport", tags: &[("aeroway", "aerodrome")], words: &["airport", "airports", "空港"], unnamed: false },
    Category {
        key: "station",
        label: "Station",
        tags: &[("railway", "station"), ("amenity", "bus_station"), ("public_transport", "station")],
        words: &["train station", "station", "bus station", "train", "amtrak", "駅"],
        unnamed: false,
    },
    Category {
        key: "camping",
        label: "Campground",
        tags: &[("tourism", "camp_site"), ("tourism", "caravan_site")],
        words: &["campground", "camping", "campsite", "rv park", "キャンプ場"],
        unnamed: false,
    },
    Category { key: "dentist", label: "Dentist", tags: &[("amenity", "dentist"), ("healthcare", "dentist")], words: &["dentist", "歯医者", "歯科"], unnamed: false },
    Category { key: "vet", label: "Veterinarian", tags: &[("amenity", "veterinary")], words: &["vet", "veterinarian", "animal hospital", "動物病院"], unnamed: false },
    Category { key: "laundry", label: "Laundry", tags: &[("shop", "laundry"), ("shop", "dry_cleaning")], words: &["laundry", "laundromat", "dry cleaning", "コインランドリー", "クリーニング"], unnamed: false },
    // A charging station with a fast (direct current) charger: asked for as
    // any charger is, and on its own.
    Category {
        key: "fast_charging",
        label: "Fast charging",
        tags: &[],
        words: &[
            "ev charging", "charging", "charging station", "charger", "ev charger", "ev", "充電", "充電スタンド", "充電器", "EV充電", "fast charging", "fast charger",
            "dc fast charging", "dc fast charger", "supercharger", "急速充電", "急速充電器",
        ],
        unnamed: true,
    },
];

/// What any charger is asked for by.
const CHARGING: &[&str] = &["ev charging", "charging", "charging station", "charger", "ev charger", "ev", "充電", "充電スタンド", "充電器", "EV充電"];

/// Keys a place is a place by, beyond the categories' own: a named one of
/// these is searchable by its name.
pub const PLACE_KEYS: &[&str] = &["amenity", "shop", "tourism", "leisure", "office", "craft", "healthcare", "historic", "aeroway", "railway", "public_transport"];

/// The category of a place by its tags, `get` looking a key up.
pub fn of<'a>(get: impl Fn(&str) -> Option<&'a str>) -> u16 {
    let c = CATEGORIES.iter().position(|c| c.tags.iter().any(|&(k, v)| get(k) == Some(v))).map_or(NONE, |i| i as u16);
    if CATEGORIES[c as usize].key == "charging" && fast(&get) {
        return CATEGORIES.iter().position(|c| c.key == "fast_charging").map_or(c, |i| i as u16);
    }
    c
}

/// Sockets charging by direct current, as OSM names them; and every
/// kind whose output may be given.
const FAST_SOCKETS: &[&str] = &["type1_combo", "type2_combo", "chademo", "tesla_supercharger", "gb_dc"];
const SOCKETS: &[&str] = &["type1", "type2", "type2_cable", "type1_combo", "type2_combo", "chademo", "tesla_supercharger", "tesla_destination", "nacs", "gb_dc", "gb_ac"];

/// Whether a charging station charges fast: a Tesla Supercharger; where
/// what its sockets give is said, 50 kW or more from one; else a socket
/// for direct current (a NACS socket may be either).
fn fast<'a>(get: &impl Fn(&str) -> Option<&'a str>) -> bool {
    let kw = |v: &str| {
        let n: f64 = v.trim().split(|c: char| !c.is_ascii_digit() && c != '.').next()?.parse().ok()?;
        Some(if v.to_lowercase().contains("kw") || n < 1000.0 { n } else { n / 1000.0 })
    };
    if ["name", "brand", "network"].iter().any(|k| get(k).is_some_and(|v| v.contains("Supercharger"))) {
        return true;
    }
    let most = SOCKETS.iter().filter_map(|s| get(&format!("socket:{s}:output")).and_then(kw)).fold(None, |m: Option<f64>, k| Some(m.map_or(k, |m| m.max(k))));
    match most {
        Some(k) => k >= 50.0,
        None => FAST_SOCKETS.iter().any(|s| get(&format!("socket:{s}")).is_some_and(|v| v != "no" && v != "0")),
    }
}

/// Each category's words, canonical.
fn phrases() -> &'static Vec<(u16, Vec<String>)> {
    static P: OnceLock<Vec<(u16, Vec<String>)>> = OnceLock::new();
    P.get_or_init(|| {
        CATEGORIES.iter().enumerate().flat_map(|(i, c)| c.words.iter().map(move |w| (i as u16, normalize(w)))).collect()
    })
}

/// The categories a query's words (canonical) ask for, if they're all one
/// category's words: "gas", "coffee shop", "ev charging", or with the last
/// in the plural ("rest areas", "pharmacies").
pub fn asked(words: &[String]) -> Vec<u16> {
    let find = |words: &[String]| -> Vec<u16> {
        let mut out: Vec<u16> = phrases().iter().filter(|(_, p)| p == words).map(|(c, _)| *c).collect();
        out.dedup();
        out
    };
    let out = find(words);
    if !out.is_empty() {
        return out;
    }
    let Some((last, rest)) = words.split_last() else { return out };
    singulars(last).into_iter().map(|s| find(&[rest, &[s]].concat())).find(|o| !o.is_empty()).unwrap_or_default()
}

/// What an English plural may be the plural of.
fn singulars(w: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(stem) = w.strip_suffix("ies") {
        out.push(format!("{stem}y"));
    }
    if let Some(stem) = w.strip_suffix("es") {
        out.push(stem.to_owned());
    }
    if let Some(stem) = w.strip_suffix('s') {
        out.push(stem.to_owned());
    }
    out.retain(|s| s.chars().count() > 1);
    out
}

/// The pseudo-word a category is indexed under.
pub fn term(category: u16) -> String {
    format!("#{}", CATEGORIES[category as usize].key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking() {
        let fuel = CATEGORIES.iter().position(|c| c.key == "fuel").unwrap() as u16;
        assert_eq!(asked(&normalize("Gas station")), vec![fuel]);
        assert_eq!(asked(&normalize("gas")), vec![fuel]);
        assert!(asked(&normalize("Main Street")).is_empty());
        let parking = CATEGORIES.iter().position(|c| c.key == "parking").unwrap() as u16;
        assert_eq!(asked(&normalize("駐車場")), vec![parking]);
        assert_eq!(asked(&normalize("パーキング")), vec![parking]);
        // "food" asks for both kinds of restaurant.
        assert_eq!(asked(&normalize("food")).len(), 2);
        let rest = CATEGORIES.iter().position(|c| c.key == "rest_area").unwrap() as u16;
        assert_eq!(asked(&normalize("Rest areas")), vec![rest]);
        assert_eq!(asked(&normalize("rest stops")), vec![rest]);
        let pharmacy = CATEGORIES.iter().position(|c| c.key == "pharmacy").unwrap() as u16;
        assert_eq!(asked(&normalize("pharmacies")), vec![pharmacy]);
        assert!(asked(&normalize("Main Streets")).is_empty());
    }

    #[test]
    fn tagging() {
        let key = |tags: &[(&str, &'static str)]| CATEGORIES[of(|k| tags.iter().find(|t| t.0 == k).map(|t| t.1)) as usize].key;
        assert_eq!(key(&[("amenity", "fuel"), ("brand", "Speedway")]), "fuel");
        // Chargers: slow, and fast by their sockets, power or name.
        assert_eq!(key(&[("amenity", "charging_station"), ("socket:type1", "2")]), "charging");
        assert_eq!(key(&[("amenity", "charging_station"), ("socket:type1_combo", "4")]), "fast_charging");
        assert_eq!(key(&[("amenity", "charging_station"), ("socket:type2", "2"), ("socket:type2:output", "150 kW")]), "fast_charging");
        assert_eq!(key(&[("amenity", "charging_station"), ("socket:type2", "2"), ("socket:type2:output", "22 kW")]), "charging");
        assert_eq!(key(&[("amenity", "charging_station"), ("brand", "Tesla Supercharger")]), "fast_charging");
        // What a socket gives outranks its kind; NACS alone may be slow.
        assert_eq!(key(&[("amenity", "charging_station"), ("socket:type1_combo", "4"), ("socket:type1_combo:output", "13.3 kW")]), "charging");
        assert_eq!(key(&[("amenity", "charging_station"), ("socket:nacs", "1")]), "charging");
        assert_eq!(key(&[("amenity", "charging_station"), ("socket:nacs", "8"), ("socket:nacs:output", "250")]), "fast_charging");
    }

    #[test]
    fn chargers_asked_for() {
        let at = |k: &str| CATEGORIES.iter().position(|c| c.key == k).unwrap() as u16;
        let mut any = asked(&normalize("EV charging"));
        any.sort_unstable();
        assert_eq!(any, vec![at("charging"), at("fast_charging")]);
        assert_eq!(asked(&normalize("fast chargers")), vec![at("fast_charging")]);
        assert_eq!(asked(&normalize("supercharger")), vec![at("fast_charging")]);
    }
}
