use super::*;
use crate::guidance::Direction;
use annaiki_format::signs::{SHIELD_COUNTRY, SHIELD_INTERSTATE, SHIELD_US};

fn voice(tag: &str) -> Voice {
    Voice::from_locale(tag).expect(tag)
}

fn shield(kind: u8, number: &str) -> Shield {
    Shield { kind, number: number.into(), county: String::new(), direction: 0 }
}

fn act(kind: Kind) -> Act {
    Act {
        kind,
        road: None,
        routes: Vec::new(),
        toward: Vec::new(),
        exit: String::new(),
        stays: false,
        light: 0,
        lanes: None,
        freeway: false,
        heading: 90.0,
        place: "US-MI".into(),
        units: Distances::Imperial,
        drives_left: false,
    }
}

fn named(kind: Kind, name: &str) -> Act {
    Act { road: Some(Road::Named(name.into())), ..act(kind) }
}

fn ahead(v: &Voice, m: f64, a: Act, then: Option<Act>) -> String {
    say(v, &Say::Ahead { at: Some(Amount::of(m, a.units)), act: a, then })
}

fn now(v: &Voice, a: Act) -> String {
    say(v, &Say::Ahead { at: None, act: a, then: None })
}

#[test]
fn locales() {
    assert_eq!(voice("ja_JP.UTF-8"), Voice { lang: Lang::Japanese, country: "JP".into() });
    assert_eq!(voice("en-GB"), Voice { lang: Lang::English, country: "GB".into() });
    assert_eq!(voice("zh-Hant"), Voice { lang: Lang::Chinese, country: "TW".into() });
    assert_eq!(voice("pt_BR.utf8@euro").tag(), "pt-BR");
    assert_eq!(voice("de").tag(), "de");
    assert!(Voice::from_locale("C").is_none() && Voice::from_locale("uk_UA.UTF-8").is_none());
}

/// Distances as each place's units say them, at the steps' usual places.
#[test]
fn amounts() {
    use Distances::*;
    assert_eq!(Amount::of(152.4, Imperial), Amount::Feet(500));
    assert_eq!(Amount::of(304.8, Imperial), Amount::Feet(1000));
    assert_eq!(Amount::of(330.0, Imperial), Amount::Miles(1));
    assert_eq!(Amount::of(805.0, Imperial), Amount::Miles(2));
    assert_eq!(Amount::of(2.0 * MILE, Imperial), Amount::Miles(8));
    assert_eq!(Amount::of(1.4 * MILE, Imperial), Amount::Miles(6));
    assert_eq!(Amount::of(274.3, Yards), Amount::Yards(300));
    assert_eq!(Amount::of(MILE / 4.0, Yards), Amount::Miles(1));
    assert_eq!(Amount::of(800.0, Metres), Amount::Meters(800));
    assert_eq!(Amount::of(1500.0, Metric), Amount::Km(3));
    assert_eq!(Amount::of(4300.0, Metric), Amount::Km(8));
    // Japan: never a half.
    assert_eq!(Amount::of(1500.0, MetricWhole), Amount::Km(4));
    assert_eq!(Amount::of(700.0, MetricWhole), Amount::Meters(700));
    // Each of the ladder's rungs, said as itself.
    for units in [Imperial, Yards, Metric, MetricWhole] {
        for &m in ladder(units) {
            let (n, unit) = Amount::of(m, units).figure();
            let back = n.parse::<f64>().unwrap() * [0.3048, 0.9144, MILE, 1.0, 1000.0][unit];
            assert!((back - m).abs() < 1.0, "{units:?} {m} said as {n} ({unit})");
        }
    }
}

#[test]
fn american() {
    let v = voice("en_US");
    let exit = Act {
        exit: "148 A-B".into(),
        routes: vec![(shield(SHIELD_US, "23"), b'S')],
        toward: vec!["Ann Arbor".into(), "Flint".into()],
        freeway: true,
        lanes: Some(Lanes::Right(1)),
        ..act(Kind::Exit(false))
    };
    assert_eq!(ahead(&v, 2.0 * MILE, exit.clone(), None), "In 2 miles, use the right lane to take exit 148 A and B for U.S. 23 South toward Ann Arbor and Flint.");
    assert_eq!(now(&v, exit), "Take exit 148 A and B for U.S. 23 South toward Ann Arbor and Flint.");
    let left = Act { exit: "73A".into(), toward: vec!["Detroit".into()], freeway: true, ..act(Kind::Exit(true)) };
    assert_eq!(now(&v, left), "Take exit 73 A on the left toward Detroit.");
    let stay = Act { road: Some(Road::Route(shield(SHIELD_INTERSTATE, "96"), b'E')), stays: true, freeway: true, ..act(Kind::Keep(true)) };
    assert_eq!(ahead(&v, 805.0, stay, None), "In half a mile, keep left to stay on I 96 East.");
    let turn = Act { light: 2, ..named(Kind::Turn(Direction::Right), "N Territorial Rd") };
    let then = named(Kind::Turn(Direction::Left), "Platt Rd");
    assert_eq!(ahead(&v, 152.4, turn, Some(then)), "In 500 feet, turn right at the second light onto North Territorial Road, then turn left onto Platt Road.");
    assert_eq!(now(&v, act(Kind::Arrive(Some(false)))), "You have arrived. Your destination is on the right.");
    assert_eq!(ahead(&v, 152.4, act(Kind::Arrive(Some(true))), None), "In 500 feet, your destination will be on the left.");
    let state = Act { road: Some(Road::Route(shield(annaiki_format::signs::SHIELD_STATE, "21"), 0)), ..act(Kind::Turn(Direction::Right)) };
    assert_eq!(now(&v, state), "Turn right onto M 21.");
    assert_eq!(say(&v, &Say::Follow { road: Some(Road::Route(shield(SHIELD_INTERSTATE, "96"), 0)), far: Amount::Miles(240), place: "US-MI".into() }), "Continue on I 96 for 60 miles.");
}

#[test]
fn british() {
    let v = voice("en_GB");
    let gb = |a: Act| Act { place: "GB-ENG".into(), units: Distances::Yards, drives_left: true, ..a };
    let exit = gb(Act { exit: "4".into(), toward: vec!["High Wycombe".into()], freeway: true, ..act(Kind::Exit(true)) });
    assert_eq!(ahead(&v, MILE, exit, None), "In 1 mile, at junction 4, take the exit towards High Wycombe.");
    let turn = gb(Act { light: 1, road: Some(Road::Route(shield(SHIELD_COUNTRY, "A40"), 0)), ..act(Kind::Turn(Direction::Left)) });
    assert_eq!(ahead(&v, 274.32, turn, None), "In 300 yards, turn left at the traffic lights onto the A40.");
    let round = gb(Act { road: Some(Road::Route(shield(SHIELD_COUNTRY, "M40"), 0)), ..act(Kind::Roundabout(3)) });
    assert_eq!(now(&v, round), "At the roundabout, take the third exit onto the M40.");
    let metric = Act { units: Distances::Metric, place: "IE".into(), ..act(Kind::Turn(Direction::Right)) };
    assert_eq!(ahead(&voice("en_IE"), 400.0, metric, None), "In 400 metres, turn right.");
}

#[test]
fn japanese() {
    let v = voice("ja_JP");
    let jp = |a: Act| Act { place: "JP-13".into(), units: Distances::MetricWhole, drives_left: true, ..a };
    let turn = jp(Act { light: 2, toward: vec!["新宿".into()], ..act(Kind::Turn(Direction::Right)) });
    assert_eq!(ahead(&v, 300.0, turn.clone(), None), "およそ300メートル先、二つ目の信号を右方向です。新宿方面です。");
    assert_eq!(now(&v, Act { light: 1, ..turn }), "まもなく、信号を右方向です。新宿方面です。");
    let jct = jp(Act { toward: vec!["浜崎橋JCT".into()], freeway: true, ..act(Kind::Keep(true)) });
    assert_eq!(ahead(&v, 2000.0, jct, None), "およそ2キロ先、左方向です。浜崎橋ジャンクション方面です。");
    let exit = jp(Act { toward: vec!["横浜公園".into()], freeway: true, ..act(Kind::Exit(true)) });
    let then = jp(act(Kind::Turn(Direction::Left)));
    assert_eq!(ahead(&v, 1000.0, exit, Some(then)), "およそ1キロ先、左方向、出口です。横浜公園方面です。その先、左方向です。");
    assert_eq!(now(&v, jp(act(Kind::Arrive(Some(true))))), "目的地周辺です。目的地は左側です。音声案内を終了します。");
    assert_eq!(say(&v, &Say::Follow { road: None, far: Amount::Km(24), place: "JP-13".into() }), "この先、およそ12キロ道なりです。");
    assert_eq!(say(&v, &Say::Toll { at: Amount::Km(2) }), "およそ1キロ先、料金所です。");
}

#[test]
fn chinese() {
    let cn = |a: Act| Act { place: "CN-SH".into(), units: Distances::Metric, ..a };
    let turn = cn(named(Kind::Turn(Direction::Right), "中山东一路"));
    assert_eq!(ahead(&voice("zh_CN"), 300.0, turn.clone(), None), "前方300米，右转，进入中山东一路。");
    assert_eq!(now(&voice("zh_CN"), turn), "请右转，进入中山东一路。");
    let tw = Act { light: 1, place: "TW".into(), ..cn(named(Kind::Turn(Direction::Left), "忠孝東路")) };
    assert_eq!(ahead(&voice("zh_TW"), 200.0, tw, None), "前方200公尺，在紅綠燈路口左轉，進入忠孝東路。");
    let exit = cn(Act { toward: vec!["虹桥机场".into()], freeway: true, ..act(Kind::Exit(false)) });
    assert_eq!(ahead(&voice("zh_CN"), 2000.0, exit, None), "前方2公里，从右侧出口离开，往虹桥机场方向。");
    assert_eq!(now(&voice("zh_CN"), cn(act(Kind::Arrive(Some(false))))), "已到达目的地附近，目的地在您的右侧，本次导航结束。");
    let start = Say::Start { meters: 15_400.0, seconds: 5520.0, depart: cn(act(Kind::Depart)), then: None };
    assert_eq!(say(&voice("zh_CN"), &start), "开始导航，全程15公里，大约需要1小时32分钟。");
}

#[test]
fn korean() {
    let v = voice("ko_KR");
    let kr = |a: Act| Act { place: "KR-11".into(), units: Distances::Metric, ..a };
    assert_eq!(ahead(&v, 300.0, kr(Act { light: 1, ..act(Kind::Turn(Direction::Left)) }), None), "300미터 앞에서 신호등에서 좌회전입니다.");
    assert_eq!(now(&v, kr(act(Kind::Turn(Direction::Right)))), "잠시 후 우회전입니다.");
    assert_eq!(now(&v, kr(act(Kind::Roundabout(3)))), "잠시 후 회전교차로에서 세 번째 출구로 나가세요.");
    assert_eq!(now(&v, kr(act(Kind::Arrive(None)))), "목적지에 도착했습니다. 안내를 종료합니다.");
}

#[test]
fn german() {
    let v = voice("de_DE");
    let de = |a: Act| Act { place: "DE-BE".into(), units: Distances::Metres, ..a };
    assert_eq!(ahead(&v, 300.0, de(named(Kind::Turn(Direction::Right), "Karl-Liebknecht-Straße")), None), "In 300 Metern rechts auf die Karl-Liebknecht-Straße abbiegen.");
    assert_eq!(now(&v, de(Act { light: 2, ..named(Kind::Turn(Direction::Left), "Mittlerer Ring") })), "Jetzt an der zweiten Ampel links auf den Mittlerer Ring abbiegen.");
    let exit = de(Act { exit: "17".into(), toward: vec!["Stuttgart-Vaihingen".into()], freeway: true, ..act(Kind::Exit(false)) });
    assert_eq!(ahead(&v, 2000.0, exit, None), "In 2 Kilometern die Ausfahrt 17 nehmen, Richtung Stuttgart-Vaihingen.");
    assert_eq!(ahead(&v, 1500.0, de(act(Kind::Roundabout(3))), Some(de(act(Kind::UTurn)))), "In anderthalb Kilometern im Kreisverkehr die dritte Ausfahrt nehmen, danach wenden.");
    assert_eq!(now(&v, de(act(Kind::UTurn))), "Bitte wenden.");
    assert_eq!(now(&v, de(act(Kind::Arrive(Some(false))))), "Sie haben Ihr Ziel erreicht. Es liegt auf der rechten Seite.");
    let a9 = Road::Route(shield(SHIELD_COUNTRY, "A9"), 0);
    assert_eq!(say(&v, &Say::Follow { road: Some(a9), far: Amount::Km(40), place: "DE-BY".into() }), "20 Kilometer der A 9 folgen.");
}

#[test]
fn french() {
    let v = voice("fr_FR");
    let fr = |a: Act| Act { place: "FR-IDF".into(), units: Distances::Metres, ..a };
    assert_eq!(ahead(&v, 200.0, fr(named(Kind::Turn(Direction::Right), "Rue de Rivoli")), None), "Dans 200 mètres, tournez à droite sur la rue de Rivoli.");
    assert_eq!(now(&v, fr(Act { light: 1, ..named(Kind::Turn(Direction::Left), "Avenue Foch") })), "Au feu, tournez à gauche sur l'avenue Foch.");
    let exit = fr(Act { exit: "12".into(), toward: vec!["Lyon".into()], freeway: true, ..act(Kind::Exit(false)) });
    assert_eq!(ahead(&v, 2000.0, exit, None), "Dans 2 kilomètres, prenez la sortie 12, direction Lyon.");
    assert_eq!(now(&v, fr(act(Kind::Roundabout(2)))), "Au rond-point, prenez la deuxième sortie.");
    let a6 = Road::Route(shield(SHIELD_COUNTRY, "A6"), 0);
    assert_eq!(say(&v, &Say::Follow { road: Some(a6), far: Amount::Km(40), place: "FR".into() }), "Continuez sur l'A6 pendant 20 kilomètres.");
}

#[test]
fn spanish() {
    let es = |a: Act| Act { place: "ES-MD".into(), units: Distances::Metres, ..a };
    assert_eq!(ahead(&voice("es_ES"), 300.0, es(named(Kind::Turn(Direction::Right), "Calle de Alcalá")), None), "En 300 metros, gire a la derecha hacia la calle de Alcalá.");
    assert_eq!(now(&voice("es_ES"), es(act(Kind::UTurn))), "Cambie de sentido.");
    let mx = |a: Act| Act { place: "MX-CMX".into(), units: Distances::Metric, ..a };
    assert_eq!(now(&voice("es_MX"), mx(act(Kind::Roundabout(3)))), "En la glorieta, tome la tercera salida.");
    assert_eq!(now(&voice("es_MX"), mx(act(Kind::Turn(Direction::Left)))), "Dé vuelta a la izquierda.");
    let road = Road::Route(shield(annaiki_format::signs::SHIELD_MX_FEDERAL, "15"), 0);
    assert_eq!(now(&voice("es_MX"), mx(Act { road: Some(road), ..act(Kind::Turn(Direction::Right)) })), "Dé vuelta a la derecha hacia la carretera federal 15.");
    assert_eq!(ahead(&voice("es_US"), 805.0, act(Kind::Turn(Direction::Right)), None), "En media milla, gire a la derecha.");
}

#[test]
fn italian() {
    let v = voice("it_IT");
    let it = |a: Act| Act { place: "IT-RM".into(), units: Distances::Metres, ..a };
    assert_eq!(ahead(&v, 300.0, it(named(Kind::Turn(Direction::Right), "Via del Corso")), None), "Tra 300 metri, svolta a destra in via del Corso.");
    assert_eq!(now(&v, it(Act { light: 2, ..act(Kind::Turn(Direction::Left)) })), "Al secondo semaforo, svolta a sinistra.");
    assert_eq!(now(&v, it(act(Kind::Arrive(Some(false))))), "Sei arrivato a destinazione. La destinazione è sulla destra.");
}

#[test]
fn portuguese() {
    let br = |a: Act| Act { place: "BR-SP".into(), units: Distances::Metric, ..a };
    assert_eq!(ahead(&voice("pt_BR"), 300.0, br(named(Kind::Turn(Direction::Right), "Rua Augusta")), None), "Em 300 metros, vire à direita na Rua Augusta.");
    assert_eq!(now(&voice("pt_BR"), br(act(Kind::UTurn))), "Faça o retorno.");
    let pt = |a: Act| Act { place: "PT-11".into(), units: Distances::Metres, ..a };
    assert_eq!(ahead(&voice("pt_PT"), 1500.0, pt(act(Kind::Roundabout(2))), None), "Daqui a um quilómetro e meio, na rotunda, tome a segunda saída.");
}

#[test]
fn dutch() {
    let v = voice("nl_NL");
    let nl = |a: Act| Act { place: "NL-NH".into(), units: Distances::Metres, ..a };
    assert_eq!(ahead(&v, 300.0, nl(named(Kind::Turn(Direction::Right), "Damrak")), Some(nl(act(Kind::Turn(Direction::Left))))), "Sla over 300 meter rechtsaf naar Damrak, daarna linksaf.");
    let exit = nl(Act { exit: "12".into(), toward: vec!["Utrecht".into()], freeway: true, ..act(Kind::Exit(false)) });
    assert_eq!(ahead(&v, 2000.0, exit, None), "Neem over 2 kilometer afrit 12, richting Utrecht.");
    assert_eq!(ahead(&v, 300.0, nl(act(Kind::Arrive(None))), None), "Over 300 meter bereikt u uw bestemming.");
    assert_eq!(now(&v, nl(act(Kind::Arrive(None)))), "U hebt uw bestemming bereikt.");
}

#[test]
fn russian() {
    let v = voice("ru_RU");
    let ru = |a: Act| Act { place: "RU-MOW".into(), units: Distances::MetresCyrillic, ..a };
    assert_eq!(ahead(&v, 300.0, ru(named(Kind::Turn(Direction::Right), "Тверская улица")), None), "Через 300 метров поверните направо на Тверскую улицу.");
    assert_eq!(ahead(&v, 1000.0, ru(named(Kind::Turn(Direction::Left), "улица Ленина")), None), "Через километр поверните налево на улицу Ленина.");
    assert_eq!(ahead(&v, 1500.0, ru(Act { toward: vec!["Москва".into()], ..act(Kind::Keep(false)) }), None), "Через полтора километра держитесь правее, на Москву.");
    assert_eq!(now(&v, ru(Act { light: 2, ..act(Kind::Turn(Direction::Left)) })), "На втором светофоре поверните налево.");
    assert_eq!(now(&v, ru(act(Kind::Arrive(Some(false))))), "Вы приехали. Пункт назначения справа.");
    assert_eq!(super::russian::say(&v, &Say::Follow { road: None, far: Amount::Km(44), place: String::new() }), "Двигайтесь прямо 22 километра.");
}

/// Names a voice can't read are left out, or said in the Latin alphabet.
#[test]
fn scripts() {
    let en = voice("en_US");
    assert!(en.reads("Champs-Élysées") && !en.reads("鍛冶橋通り") && !en.reads("Тверская"));
    assert!(voice("ja").reads("首都高速1号羽田線") && voice("ja").reads("IC"));
    assert!(voice("ru").reads("Тверская") && !voice("zh").reads("にほん"));
}

/// Every step in one place.
struct Plain(&'static str);

impl Places for Plain {
    fn conventions(&self, _: u32) -> Conventions {
        annaiki_format::conventions::of(self.0)
    }
    fn place(&self, _: u32) -> String {
        self.0.into()
    }
}

fn step(kind: Kind, at: f64, name: &str) -> Step {
    Step {
        kind,
        at,
        index: 0,
        vertex: 0,
        name: name.into(),
        routes: Vec::new(),
        destination: String::new(),
        street: String::new(),
        to_routes: Vec::new(),
        exit: String::new(),
        lanes: Vec::new(),
        advance: 0.0,
        until: at,
        freeway: false,
        bearing: 0.0,
        turn: 0.0,
        roundabout: None,
    }
}

/// An announcer for steps on roads of a speed, without a routing file.
fn announcer(v: Voice, places: &Plain, steps: &[Step], kmh: f64, lights: Vec<f64>) -> Announcer {
    let c = places.conventions(0);
    let cued = steps
        .iter()
        .enumerate()
        .map(|(k, s)| Cued {
            voice: v.clone(),
            at: s.at,
            until: s.until,
            vertex: 0,
            kmh,
            stages: if s.kind == Kind::Depart { Vec::new() } else { stages(&v, c.distances, s.freeway, kmh, s.advance) },
            said: 0,
            now: s.kind == Kind::Depart,
            chained: false,
            stays: super::stays(steps, k),
            ahead: false,
            light: lights.iter().copied().find(|&l| l <= s.at + 5.0 && l > s.at - ONE_JUNCTION),
        })
        .collect();
    let meters = steps.last().map_or(0.0, |s| s.at);
    Announcer { voices: Voices::Fixed(v), cued, lights, tolls: Vec::new(), start: Some(false), meters, seconds: meters / 13.0, followed: 0 }
}

/// Driven at the roads' speed, what's said and where.
fn drive(a: &mut Announcer, places: &Plain, steps: &[Step], kmh: f64) -> Vec<(f64, String)> {
    let mut out = Vec::new();
    let mut along = 0.0;
    let end = steps.last().map_or(0.0, |s| s.at);
    while along <= end {
        while let Some(s) = a.poll(steps, places, along, kmh / 3.6) {
            out.push((along, s.text));
        }
        along += 2.0;
    }
    out
}

/// A town drive: each step said ahead and as it's made, one close behind
/// another said with it, a long way on said once.
#[test]
fn cadence() {
    let steps = vec![
        step(Kind::Depart, 0.0, "Maple Street"),
        step(Kind::Turn(Direction::Right), 900.0, "State Street"),
        step(Kind::Turn(Direction::Left), 1000.0, "Clinton Avenue"),
        step(Kind::Turn(Direction::Right), 6000.0, "Main Street"),
        step(Kind::Arrive(Some(false)), 6600.0, ""),
    ];
    let p = Plain("US-MI");
    let mut a = announcer(voice("en_US"), &p, &steps, 50.0, vec![1000.0]);
    let said = drive(&mut a, &p, &steps, 50.0);
    let text: Vec<&str> = said.iter().map(|s| s.1.as_str()).collect();
    assert_eq!(
        text,
        [
            "Head north on Maple Street.",
            "In 1000 feet, turn right onto State Street, then turn left at the light onto Clinton Avenue.",
            "Turn right onto State Street, then turn left at the light onto Clinton Avenue.",
            "Turn left at the light onto Clinton Avenue.",
            "Continue on Clinton Avenue for 3 miles.",
            "In 1000 feet, turn right onto Main Street.",
            "Turn right onto Main Street.",
            "In 1000 feet, your destination will be on the right.",
            "You have arrived. Your destination is on the right.",
        ]
    );
    // Said at their distances: 1000 ft ahead, and four seconds out.
    let first = said[1].0;
    assert!((900.0 - first - 304.8).abs() < 3.0, "{first}");
    assert!((900.0 - said[2].0 - (50.0 / 3.6 * 4.0 + 10.0)).abs() < 3.0);
}

/// Japan's: further ahead, the way on said after the start, no heading.
#[test]
fn cadence_japanese() {
    let mut steps = vec![step(Kind::Depart, 0.0, ""), step(Kind::Turn(Direction::Right), 5000.0, ""), step(Kind::Arrive(None), 5400.0, "")];
    steps[1].destination = "新宿".into();
    let p = Plain("JP-13");
    let mut a = announcer(voice("ja_JP"), &p, &steps, 60.0, Vec::new());
    let text: Vec<String> = drive(&mut a, &p, &steps, 60.0).into_iter().map(|s| s.1).collect();
    assert_eq!(
        text,
        [
            "ルート案内を開始します。実際の交通規制に従って走行してください。",
            "この先、およそ5キロ道なりです。",
            "およそ700メートル先、右方向です。新宿方面です。",
            "およそ300メートル先、右方向です。新宿方面です。",
            "まもなく、右方向です。新宿方面です。",
            "およそ400メートル先、目的地です。",
            "目的地周辺です。音声案内を終了します。",
        ]
    );
}

/// The stages: twice, and three times on fast roads; freeways from two
/// miles; a voice from Japan four times on freeways.
#[test]
fn stage_distances() {
    let us = voice("en_US");
    assert_eq!(stages(&us, Distances::Imperial, false, 40.0, 150.0), vec![304.8]);
    assert_eq!(stages(&us, Distances::Imperial, false, 25.0, 60.0), vec![152.4]);
    assert_eq!(stages(&us, Distances::Imperial, true, 110.0, FREEWAY), vec![2.0 * MILE, MILE / 2.0]);
    assert_eq!(stages(&us, Distances::Imperial, false, 90.0, 300.0).len(), 2);
    assert_eq!(stages(&voice("ja"), Distances::MetricWhole, true, 80.0, FREEWAY), vec![2000.0, 1000.0, 500.0]);
    assert_eq!(stages(&voice("de"), Distances::Metres, true, 120.0, FREEWAY), vec![2000.0, 500.0]);
}

const FREEWAY: f64 = 2.0 * MILE;

/// What's forecast is what's said, word for word, so it can be made
/// ready before it is.
#[test]
fn forecast_is_what_is_said() {
    let steps = vec![
        step(Kind::Depart, 0.0, "Maple Street"),
        step(Kind::Turn(Direction::Right), 900.0, "State Street"),
        step(Kind::Turn(Direction::Left), 1000.0, "Clinton Avenue"),
        step(Kind::Turn(Direction::Right), 6000.0, "Main Street"),
        step(Kind::Arrive(Some(false)), 6600.0, ""),
    ];
    let p = Plain("US-MI");
    let a = announcer(voice("en_US"), &p, &steps, 50.0, vec![1000.0]);
    let ahead: Vec<String> = a.forecast(&steps, &p, 0.0, 4).into_iter().map(|s| s.text).collect();
    let said: Vec<String> = drive(&mut a.clone(), &p, &steps, 50.0).into_iter().map(|s| s.1).take(4).collect();
    assert_eq!(ahead, said);
    // From partway, what's left.
    let mut b = a.clone();
    let mut along = 0.0;
    while along < 2000.0 {
        while b.poll(&steps, &p, along, 50.0 / 3.6).is_some() {}
        along += 2.0;
    }
    let ahead: Vec<String> = b.forecast(&steps, &p, along, 2).into_iter().map(|s| s.text).collect();
    assert_eq!(ahead, ["In 1000 feet, turn right onto Main Street.", "Turn right onto Main Street."]);
}

/// Each place's voice: its signs' language, by its country's dialect.
#[test]
fn local_voices() {
    let at = |p: &str| local(p).tag();
    assert_eq!(at("CA-QC"), "fr-CA");
    assert_eq!(at("CA-ON"), "en-CA");
    assert_eq!(at("US-PR"), "es-PR");
    assert_eq!(at("US-MI"), "en-US");
    assert_eq!(at("JP-13"), "ja-JP");
    assert_eq!(at("CN-TW"), "zh-TW");
    assert_eq!(at("BE-VLG"), "nl-BE");
    assert_eq!(at("BE-WAL"), "fr-BE");
    assert_eq!(at("CH-TI"), "it-CH");
    assert_eq!(at("CH-ZH"), "de-CH");
    assert_eq!(at("MX-CMX"), "es-MX");
    assert_eq!(at("GB-ENG"), "en-GB");
    assert_eq!(at("PL-14"), "en-PL");
    assert_eq!(Voices::Fixed(voice("ja_JP")).at("CA-QC").tag(), "ja-JP");
}

/// Quebec's roads as its French says them.
#[test]
fn quebec() {
    let qc = |a: Act| Act { place: "CA-QC".into(), units: Distances::Metric, ..a };
    let v = local("CA-QC");
    let a40 = Road::Route(shield(annaiki_format::signs::SHIELD_QC_AUTOROUTE, "40"), 0);
    assert_eq!(ahead(&v, 500.0, qc(Act { road: Some(a40.clone()), stays: true, freeway: true, ..act(Kind::Keep(true)) }), None), "Dans 500 mètres, serrez à gauche pour rester sur l'autoroute 40.");
    let route = Road::Route(shield(annaiki_format::signs::SHIELD_QC_ROUTE, "132"), 0);
    assert_eq!(now(&v, qc(Act { road: Some(route), ..act(Kind::Turn(Direction::Right)) })), "Tournez à droite sur la route 132.");
    assert_eq!(say(&v, &Say::Follow { road: Some(a40), far: Amount::Km(24), place: "CA-QC".into() }), "Continuez sur l'autoroute 40 pendant 12 kilomètres.");
}
