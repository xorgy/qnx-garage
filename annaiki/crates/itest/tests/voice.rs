//! Spoken search: what's said read for intent, what a heard phrase does to
//! the sheet, a spoken "navigate to" going by itself, the voice button, and
//! the whole way through whisper-server where this machine has it.

use annaiki::input::Input;
use annaiki::ui::font::Fonts;
use annaiki::ui::paint::Painter;
use annaiki::ui::shell::{Action, Context, Id, Page, Shell, VoiceCmd, VoiceEvent, VoiceUi, World, read_spoken};
use annaiki_itest::*;
use std::sync::LazyLock;

fn read(said: &str) -> (String, Option<Context>, bool) {
    read_spoken(said)
}

mod intents {
    use super::*;

    /// Phrases asking to be taken somewhere.
    /// Each reads as going there, with the lead-in gone.
    #[test]
    fn going_phrasings() {
        for (said, what) in [
            ("Navigate to 500 Main Street.", "500 main street"),
            ("take me to the airport", "airport"),
            ("Directions to Bean There!", "bean there"),
            ("drive to Costco", "costco"),
            ("let's go to the library", "library"),
            ("Head to grandma's house", "grandma's house"),
            ("route to Lansing", "lansing"),
        ] {
            assert_eq!(read(said), (what.to_owned(), None, true), "{said:?}");
        }
    }

    /// Phrases asking to find something.
    /// Each reads as a search for it, not going there.
    #[test]
    fn finding_phrasings() {
        for (said, what) in [
            ("find me a pharmacy", "pharmacy"),
            ("Search for coffee", "coffee"),
            ("where is the library?", "library"),
            ("Show me gas stations", "gas stations"),
            ("I need a hotel", "hotel"),
            ("is there a car wash", "car wash"),
            ("pizza", "pizza"),
        ] {
            assert_eq!(read(said), (what.to_owned(), None, false), "{said:?}");
        }
    }

    /// Where to look, said at the end.
    /// "Along the way" and the like read as the route; "near me" and the like as nearby.
    #[test]
    fn where_to_look() {
        for (said, what, ctx) in [
            ("coffee along the way", "coffee", Context::Route),
            ("gas along my route", "gas", Context::Route),
            ("find a rest area on the way", "rest area", Context::Route),
            ("food on the route", "food", Context::Route),
            ("find a pharmacy near me", "pharmacy", Context::Nearby),
            ("tacos nearby", "tacos", Context::Nearby),
            ("parking around here", "parking", Context::Nearby),
            ("an atm close by", "atm", Context::Nearby),
        ] {
            assert_eq!(read(said), (what.to_owned(), Some(ctx), false), "{said:?}");
        }
    }

    /// Articles and "nearest" or "closest" before what's wanted.
    /// They're dropped, once; a name starting with a letter word stays whole.
    #[test]
    fn articles_and_superlatives() {
        assert_eq!(read("navigate to the nearest gas station"), ("gas station".into(), None, true));
        assert_eq!(read("find the closest pharmacy near me"), ("pharmacy".into(), Some(Context::Nearby), false));
        assert_eq!(read("find a nearby restaurant"), ("restaurant".into(), None, false));
        assert_eq!(read("some coffee"), ("coffee".into(), None, false));
        assert_eq!(read("navigate to A&W"), ("a&w".into(), None, true));
        assert_eq!(read("find bath and body works"), ("bath and body works".into(), None, false));
    }

    /// Case, commas, trailing punctuation and stray spaces.
    /// None of them reach the search.
    #[test]
    fn punctuation_and_case() {
        assert_eq!(read("  NAVIGATE TO TIM HORTONS.  "), ("tim hortons".into(), None, true));
        assert_eq!(read("Coffee, please?"), ("coffee please".into(), None, false));
        assert_eq!(read("Find gas, near me!"), ("gas".into(), Some(Context::Nearby), false));
        assert_eq!(read("..."), (String::new(), None, false));
    }
}

/// Nearest first from `a` heading east: a closed café, an open one, a
/// pharmacy and a gas station along Main Street.
struct Town {
    fix: Fixture,
}

/// An opening_hours value that's closed now, by some hours either side.
fn closed_now() -> String {
    let rule = |h: u32| format!("Mo-Su {:02}:00-{:02}:00", h, h + 1);
    let closed = |h: u32| annaiki::ui::hours::describe(&rule(h), false).is_some_and(|d| !d.1);
    let h = (2..20).find(|&h| (h - 2..=h + 2).all(closed)).expect("an hour well away from now");
    rule(h)
}

static TOWN: LazyLock<Town> = LazyLock::new(|| {
    let mut m = Map::grid(
        100.0,
        "
        a---b---c---d---e
        ",
    );
    m.way("abcde", &[("highway", "residential"), ("name", "Main Street")]);
    m.point_near('b', 0.0, 15.0, &[("amenity", "cafe"), ("name", "Night Owl Coffee"), ("opening_hours", &closed_now())]);
    m.point_near('c', 0.0, 15.0, &[("amenity", "cafe"), ("name", "Daybreak Coffee"), ("opening_hours", "24/7")]);
    m.point_near('c', 30.0, -15.0, &[("amenity", "pharmacy"), ("name", "Corner Pharmacy")]);
    m.point_near('d', 0.0, 15.0, &[("amenity", "fuel"), ("name", "Fuel Stop")]);
    Town { fix: Fixture::build(&m) }
});

fn town_sim() -> Sim {
    let t = &*TOWN;
    let mut sim = Sim::new(&t.fix, t.fix.map.ll('a'));
    sim.fix(t.fix.map.ll('a'), 90.0);
    sim.frame();
    sim
}

/// A trip from `a` to `e`, so the sheet searches along it.
fn navigating(sim: &mut Sim) {
    let m = &TOWN.fix.map;
    let (a, e) = (m.ll('a'), m.ll('e'));
    assert!(sim.nav_mut().plan(a, Some(90.0), e));
    sim.run(0.2);
    assert!(sim.shell().navigating());
}

mod heard {
    use super::*;

    /// A phrase heard with the sheet closed.
    /// The sheet opens on its words, focused, and their results come back.
    #[test]
    fn opens_search_with_the_words() {
        let mut sim = town_sim();
        assert_eq!(sim.shell().page(), Page::Closed);
        sim.say("Find a pharmacy.");
        sim.settle();
        assert_eq!(sim.shell().page(), Page::Search);
        assert_eq!(sim.shell().query(), "pharmacy");
        assert!(sim.shell().focused());
        assert_eq!(*sim.shell().voice_ui(), VoiceUi::Off);
        assert_eq!(sim.shell().hits().first().map(|h| h.name.as_str()), Some("Corner Pharmacy"));
        assert!(sim.shell().place().is_none(), "found, not chosen");
    }

    /// "Along the way" said with no trip.
    /// There's no route to search along: the search stays nearby.
    #[test]
    fn along_the_way_without_a_trip_stays_nearby() {
        let mut sim = town_sim();
        sim.say("coffee along the way");
        sim.settle();
        assert_eq!(sim.shell().query(), "coffee");
        assert_eq!(sim.shell().context(), Context::Nearby);
        assert!(!sim.shell().hits().is_empty());
    }

    /// "Along the way" said during a trip.
    /// The search looks along the route, and its results carry what a stop adds.
    #[test]
    fn along_the_way_on_a_trip_searches_the_route() {
        let mut sim = town_sim();
        navigating(&mut sim);
        sim.say("gas along my route");
        sim.settle();
        assert_eq!(sim.shell().context(), Context::Route);
        let h = sim.shell().hits().first().expect("a result along the route");
        assert_eq!(h.name, "Fuel Stop");
        assert!(h.detour.is_some(), "a route result says what a stop adds");
    }

    /// "Near me" said during a trip.
    /// The search looks around the car, not along the route.
    #[test]
    fn near_me_on_a_trip_searches_nearby() {
        let mut sim = town_sim();
        navigating(&mut sim);
        sim.say("pharmacy near me");
        sim.settle();
        assert_eq!(sim.shell().context(), Context::Nearby);
        let h = sim.shell().hits().first().expect("a result nearby");
        assert_eq!(h.name, "Corner Pharmacy");
        assert!(h.detour.is_none());
    }

    /// A phrase heard while a place's card is showing.
    /// The card gives way to a search for what was said.
    #[test]
    fn replaces_a_card() {
        let mut sim = town_sim();
        sim.say("find a pharmacy");
        sim.settle();
        sim.click(Id::Result(0));
        sim.settle();
        assert_eq!(sim.shell().page(), Page::Place);
        sim.say("find gas");
        sim.settle();
        assert_eq!(sim.shell().page(), Page::Search);
        assert!(sim.shell().place().is_none());
        assert_eq!(sim.shell().query(), "gas");
    }
}

mod failures {
    use super::*;

    /// Speech that's only filler or punctuation.
    /// "Didn't catch that" is shown and nothing is searched.
    #[test]
    fn nothing_said() {
        for said in ["", "   ", "...", "?!"] {
            let mut sim = town_sim();
            sim.say(said);
            assert_eq!(sim.shell().toast_text(), Some("Didn't catch that"), "{said:?}");
            assert_eq!(sim.shell().page(), Page::Closed, "{said:?}");
            assert_eq!(*sim.shell().voice_ui(), VoiceUi::Off);
        }
    }

    /// The voice side failing (no microphone, no server).
    /// Its reason is shown and listening ends.
    #[test]
    fn failure_is_shown() {
        let mut sim = town_sim();
        sim.voice(VoiceEvent::Listening);
        sim.voice(VoiceEvent::Failed("The microphone stopped".into()));
        assert_eq!(sim.shell().toast_text(), Some("The microphone stopped"));
        assert_eq!(*sim.shell().voice_ui(), VoiceUi::Off);
        assert!(sim.sees("The microphone stopped"));
    }

    /// A failure's message.
    /// It goes after three seconds.
    #[test]
    fn failure_message_goes() {
        let mut sim = town_sim();
        sim.voice(VoiceEvent::Failed("Didn't hear anything".into()));
        sim.run(2.5);
        assert!(sim.shell().toast_text().is_some());
        sim.run(1.0);
        assert_eq!(sim.shell().toast_text(), None);
        assert!(!sim.sees("Didn't hear anything"));
    }
}

mod listening {
    use super::*;

    /// The voice side getting ready, listening, then recognizing.
    /// The field says each in turn.
    #[test]
    fn field_follows_the_stages() {
        let mut sim = town_sim();
        sim.click(Id::Pill);
        sim.voice(VoiceEvent::Preparing);
        assert!(sim.sees("Getting ready…"));
        sim.voice(VoiceEvent::Listening);
        assert!(sim.sees("Listening…"));
        sim.voice(VoiceEvent::Recognizing);
        assert!(sim.sees("Recognizing…"));
    }

    /// Loudness reported while listening.
    /// The last 64 levels are kept for the bars, and "Listening…" gives way to them.
    #[test]
    fn levels_are_kept() {
        let mut sim = town_sim();
        sim.click(Id::Pill);
        sim.voice(VoiceEvent::Listening);
        for k in 0..80 {
            sim.app.iface.shell.voice(VoiceEvent::Level(k as f32 / 80.0));
        }
        sim.frame();
        let VoiceUi::Listening { levels } = sim.shell().voice_ui() else { panic!("not listening") };
        assert_eq!(levels.len(), 64);
        assert_eq!(*levels.last().unwrap(), 79.0 / 80.0);
        assert!(!sim.sees("Listening…"));
    }

    /// Levels reported when not listening.
    /// They're ignored.
    #[test]
    fn levels_outside_listening_ignored() {
        let mut sim = town_sim();
        sim.voice(VoiceEvent::Level(0.8));
        assert_eq!(*sim.shell().voice_ui(), VoiceUi::Off);
        sim.voice(VoiceEvent::Recognizing);
        sim.voice(VoiceEvent::Level(0.8));
        assert_eq!(*sim.shell().voice_ui(), VoiceUi::Recognizing);
    }
}

mod spoken_go {
    use super::*;

    fn trip_to(sim: &Sim) -> Option<String> {
        sim.trip().map(|t| t.destination)
    }

    /// "Navigate to" a kind of place.
    /// The nearest open one's card shows, and after four seconds on it the trip there starts.
    #[test]
    fn goes_after_four_seconds() {
        let mut sim = town_sim();
        sim.say("navigate to the nearest coffee");
        assert_eq!(sim.shell().page(), Page::Place);
        let going = sim.shell().going_in().expect("counting down");
        assert!((going - 4.0).abs() < 0.1, "{going}");
        assert!(sim.sees("Tap anywhere to stay"));
        sim.run(3.5);
        assert_eq!(trip_to(&sim), None, "not yet");
        sim.run(1.0);
        assert_eq!(trip_to(&sim).as_deref(), Some("Daybreak Coffee"));
        assert_eq!(sim.shell().page(), Page::Closed);
    }

    /// "Navigate to" where the nearest match is closed now.
    /// The nearest open one is chosen instead.
    #[test]
    fn skips_closed_places() {
        let mut sim = town_sim();
        sim.say("find coffee");
        sim.settle();
        let names: Vec<&str> = sim.shell().hits().iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names.first(), Some(&"Night Owl Coffee"), "the closed one is nearest: {names:?}");
        let mut sim = town_sim();
        sim.say("take me to a coffee");
        assert_eq!(sim.shell().place().map(|h| h.name.as_str()), Some("Daybreak Coffee"));
    }

    /// "Navigate to" where every match is closed.
    /// The first is chosen all the same.
    #[test]
    fn all_closed_takes_the_first() {
        let mut sim = town_sim();
        sim.say("navigate to night owl");
        assert_eq!(sim.shell().place().map(|h| h.name.as_str()), Some("Night Owl Coffee"));
        assert!(sim.shell().going_in().is_some());
    }

    /// A key pressed during the countdown.
    /// The trip doesn't start; the card stays.
    #[test]
    fn key_stays() {
        let mut sim = town_sim();
        sim.say("navigate to daybreak coffee");
        sim.run(1.0);
        sim.key(keys::DOWN);
        assert_eq!(sim.shell().going_in(), None);
        sim.run(5.0);
        assert_eq!(trip_to(&sim), None);
        assert_eq!(sim.shell().page(), Page::Place);
    }

    /// A click on the card during the countdown.
    /// The trip doesn't start; the card stays.
    #[test]
    fn click_on_card_stays() {
        let mut sim = town_sim();
        sim.say("navigate to daybreak coffee");
        sim.run(1.0);
        let sheet = sim.shell().region(Id::Sheet).expect("the card's sheet");
        sim.click_at([(sheet[0] + sheet[2]) * 0.5, sheet[3] - 4.0]);
        assert_eq!(sim.shell().going_in(), None);
        sim.run(5.0);
        assert_eq!(trip_to(&sim), None);
        assert_eq!(sim.shell().page(), Page::Place);
    }

    /// A tap on the map during the countdown ("Tap anywhere to stay").
    /// The trip doesn't start.
    #[test]
    fn tap_on_map_stays() {
        let mut sim = town_sim();
        sim.say("navigate to daybreak coffee");
        sim.run(1.0);
        let [w, h] = sim.viewport();
        sim.click_at([w - 200.0, h - 150.0]);
        assert_eq!(sim.shell().going_in(), None);
        sim.run(5.0);
        assert_eq!(trip_to(&sim), None);
    }

    /// A search spoken without "navigate to".
    /// Nothing is chosen and nothing goes by itself.
    #[test]
    fn finding_never_goes() {
        let mut sim = town_sim();
        sim.say("find coffee");
        sim.run(6.0);
        assert_eq!(sim.shell().page(), Page::Search);
        assert_eq!(sim.shell().going_in(), None);
        assert_eq!(trip_to(&sim), None);
    }
}

/// The shell alone, painted each step, so the voice button's asks can be
/// seen without the microphone being opened.
struct Rig {
    shell: Shell,
    fonts: Fonts,
    t: f64,
    actions: Vec<Action>,
}

impl Rig {
    fn new() -> Self {
        let mut r = Rig { shell: Shell::with_state(None), fonts: Fonts::load(), t: 0.0, actions: Vec::new() };
        r.paint();
        r
    }

    fn paint(&mut self) {
        let project = |_: [i32; 2]| None;
        let w = World {
            viewport: [1280.0, 800.0],
            trip: None,
            guidance_bottom: 0.0,
            bearing: 0.0,
            following: false,
            can_follow: false,
            conventions: Default::default(),
            project: &project,
            searchable: true,
            time: self.t,
            occluded: Vec::new(),
            area_moved: false,
            tank: None,
            advice: None,
        };
        let mut p = Painter::new(&mut self.fonts, [1280.0, 800.0], 1.0);
        self.shell.paint(&mut p, &w, 1.0 / 30.0);
        drop(p);
        self.fonts.end_frame();
        self.t += 1.0 / 30.0;
        self.actions.extend(self.shell.take_actions());
    }

    fn input(&mut self, events: &[Input]) {
        self.shell.input(events, &[]);
        self.actions.extend(self.shell.take_actions());
        self.paint();
    }

    fn click(&mut self, id: Id) {
        let r = self.shell.region(id).unwrap_or_else(|| panic!("{id:?} isn't showing"));
        let (x, y) = (((r[0] + r[2]) * 0.5) as f64, ((r[1] + r[3]) * 0.5) as f64);
        self.input(&[Input::PointerMove { x, y }, Input::Button { button: keys::BTN_LEFT, pressed: true }, Input::Button { button: keys::BTN_LEFT, pressed: false }]);
    }

    fn key(&mut self, key: u32, ctrl: bool) {
        let m = |ctrl| Input::Modifiers { ctrl, shift: false, alt: false, logo: false };
        self.input(&[m(ctrl), Input::Key { key, pressed: true }, Input::Key { key, pressed: false }, m(false)]);
    }

    /// The voice asks since last taken.
    fn voice_asks(&mut self) -> Vec<VoiceCmd> {
        std::mem::take(&mut self.actions)
            .into_iter()
            .filter_map(|a| match a {
                Action::Voice(c) => Some(c),
                _ => None,
            })
            .collect()
    }
}

mod button {
    use super::*;

    /// The pill's microphone, with the sheet closed.
    /// The sheet opens and listening is asked for, shown as getting ready.
    #[test]
    fn pill_mic_starts() {
        let mut r = Rig::new();
        r.click(Id::PillMic);
        assert_eq!(r.shell.page(), Page::Search);
        assert_eq!(*r.shell.voice_ui(), VoiceUi::Preparing);
        assert_eq!(r.voice_asks(), [VoiceCmd::Start]);
    }

    /// The sheet's microphone, pressed in each state.
    /// Off it starts; listening it stops (to recognize); getting ready or recognizing it cancels.
    #[test]
    fn sheet_mic_by_state() {
        let mut r = Rig::new();
        r.click(Id::Pill);
        r.voice_asks();
        r.click(Id::Mic);
        assert_eq!(r.voice_asks(), [VoiceCmd::Start]);
        r.click(Id::Mic);
        assert_eq!(r.voice_asks(), [VoiceCmd::Cancel], "getting ready: cancelled");
        assert_eq!(*r.shell.voice_ui(), VoiceUi::Off);
        r.click(Id::Mic);
        r.voice_asks();
        r.shell.voice(VoiceEvent::Listening);
        r.click(Id::Mic);
        assert_eq!(r.voice_asks(), [VoiceCmd::Stop], "listening: stopped, to recognize");
        r.shell.voice(VoiceEvent::Recognizing);
        r.click(Id::Mic);
        assert_eq!(r.voice_asks(), [VoiceCmd::Cancel], "recognizing: cancelled");
        assert_eq!(*r.shell.voice_ui(), VoiceUi::Off);
    }

    /// Ctrl+M and a steering wheel's voice key, with the sheet closed and while listening.
    /// Each opens the sheet and starts listening; pressed again while listening, stops.
    #[test]
    fn keys_start_and_stop() {
        for (key, ctrl) in [(keys::M, true), (keys::VOICE, false)] {
            let mut r = Rig::new();
            r.key(key, ctrl);
            assert_eq!(r.shell.page(), Page::Search, "key {key}");
            assert_eq!(r.voice_asks(), [VoiceCmd::Start], "key {key}");
            r.shell.voice(VoiceEvent::Listening);
            r.key(key, ctrl);
            assert_eq!(r.voice_asks(), [VoiceCmd::Stop], "key {key}");
        }
    }

    /// M without Control.
    /// It's a letter, not the voice key: nothing is asked of the voice side.
    #[test]
    fn plain_m_is_not_voice() {
        let mut r = Rig::new();
        r.key(keys::M, false);
        assert_eq!(r.shell.page(), Page::Closed);
        assert!(r.voice_asks().is_empty());
    }

    /// The sheet closed while listening.
    /// Listening is cancelled.
    #[test]
    fn closing_cancels() {
        let mut r = Rig::new();
        r.key(keys::M, true);
        r.shell.voice(VoiceEvent::Listening);
        r.voice_asks();
        // Escape on an empty field goes back: the sheet closes.
        r.key(keys::ESC, false);
        assert_eq!(r.shell.page(), Page::Closed);
        assert_eq!(r.voice_asks(), [VoiceCmd::Cancel]);
        assert_eq!(*r.shell.voice_ui(), VoiceUi::Off);
    }
}

/// Through the microphone's stand-in, whisper-server and the search, in a
/// process of its own (the voice file is read from the environment).
mod live {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant};

    const CHILD: &str = "ANNAIKI_ITEST_LIVE_VOICE";

    fn on_path(name: &str) -> bool {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|d| d.join(name).is_file())
    }

    fn has_model() -> bool {
        let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
        std::env::var_os("ANNAIKI_WHISPER_MODEL").is_some_and(|p| Path::new(&p).exists())
            || ["turbo", "small", "large-v3", "base"].iter().any(|m| home.join(".local/share/annaiki/whisper").join(m).join("model.safetensors").exists())
            || std::fs::read_dir(home.join("whisper.cpp/models"))
                .into_iter()
                .flatten()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("ggml-") && e.file_name().to_string_lossy().ends_with(".bin"))
    }

    /// 16 kHz mono s16le of `text`, spoken by espeak-ng, after half a second of quiet.
    fn speech(text: &str) -> Option<Vec<u8>> {
        let out = Command::new("espeak-ng").args(["-v", "en-us", "-s", "150", "--stdout", text]).output().ok()?;
        let wav = out.stdout;
        let rate = u32::from_le_bytes(wav.get(24..28)?.try_into().ok()?) as f64;
        let data = wav.windows(4).position(|w| w == b"data")? + 8;
        let src: Vec<i16> = wav[data..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let n = (src.len() as f64 * 16_000.0 / rate) as usize;
        let mut out = vec![0u8; 16_000];
        for i in 0..n {
            let x = i as f64 * rate / 16_000.0;
            let (k, f) = (x as usize, x.fract());
            let (a, b) = (src[k.min(src.len() - 1)] as f64, src[(k + 1).min(src.len() - 1)] as f64);
            out.extend_from_slice(&((a + (b - a) * f) as i16).to_le_bytes());
        }
        Some(out)
    }

    fn servers() -> usize {
        let out = Command::new("pgrep").args(["-f", "whisper-server.*18765"]).output();
        out.map_or(0, |o| String::from_utf8_lossy(&o.stdout).lines().count())
    }

    /// "Find coffee near me" spoken into the voice button, transcribed by whisper-server.
    /// The sheet searches nearby for coffee and finds the cafés; the server ends with the viewer.
    #[test]
    fn spoken_search_end_to_end() {
        if std::env::var_os(CHILD).is_some() {
            return in_child();
        }
        if !on_path("whisper-server") || !on_path("espeak-ng") || !has_model() {
            eprintln!("skipped: needs whisper-server, a whisper model and espeak-ng");
            return;
        }
        let dir = std::env::temp_dir().join(format!("annaiki-voice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let raw = dir.join("speech.raw");
        std::fs::write(&raw, speech("Find coffee near me.").expect("espeak-ng's speech")).unwrap();
        let before = servers();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "live::spoken_search_end_to_end", "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .env("ANNAIKI_VOICE_FILE", &raw)
            .env("XDG_STATE_HOME", dir.join("state"))
            .status()
            .unwrap();
        // The server goes with the process that started it.
        let t = Instant::now();
        while servers() > before && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(100));
        }
        let left = servers();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(status.success(), "the spoken search failed");
        assert!(left <= before, "whisper-server outlived the viewer");
    }

    fn in_child() {
        let mut sim = town_sim();
        sim.ctrl(keys::M);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(120) {
            sim.frame();
            if !sim.shell().hits().is_empty() || sim.shell().toast_text().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(sim.shell().toast_text(), None, "voice failed");
        assert_eq!(sim.shell().query(), "coffee");
        assert_eq!(sim.shell().context(), Context::Nearby);
        let names: Vec<&str> = sim.shell().hits().iter().map(|h| h.name.as_str()).collect();
        assert!(names.contains(&"Daybreak Coffee"), "{names:?}");
    }
}
