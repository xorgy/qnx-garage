//! What's on screen over the map, and what touching it does.
//!
//! Browsing, a search field floats at the top left. Opened, it becomes a
//! sheet down the left: the field, where to search (nearby or the map's
//! area), and kinds of place and recent places until something's typed,
//! then results as they're typed, each with how far it is to drive. Choosing
//! one shows it: its card in the sheet, its pin on the map, and Go.
//!
//! Navigating, the guidance sign keeps the top left. Below it a trip bar
//! gives the arrival time, what's left, a search and an end. Search there
//! looks along the route: results by the time a stop adds and how far
//! ahead, and choosing one adds it as a stop.
//!
//! Everything works by pointer, touch and keyboard: `/` searches, arrows
//! and Enter choose, Escape goes back, and text comes from the keyboard,
//! input methods (composing shown underlined in place) and the clipboard.
//! The microphone takes a spoken search ("navigate to the nearest gas
//! station", "coffee along the way").

use super::edit::LineEdit;
use super::font::Weight;
use super::icons::Icon;
use super::Palette;
use super::paint::{Painter, fade};
use super::{Reading, Tank, approach, category_look, clock_in, duration};
use crate::input::{Input, TextEvent, TextField};
use annaiki_search::category::CATEGORIES;
use annaiki_search::query::{Hit, Number, What};

/// Where a search looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    /// Around the car (or the map's centre, without one), by drive time.
    Nearby,
    /// Around the middle of the map, by distance.
    MapArea,
    /// Along the route ahead, by what a stop adds.
    Route,
}

/// The trip under way, as the app knows it.
#[derive(Clone, Debug, Default)]
pub struct Trip {
    pub seconds: f64,
    pub meters: f64,
    pub destination: String,
    /// Stops on the way, in order, before the destination.
    pub stops: Vec<String>,
    /// Close to the end of the leg being driven: at a stop or the end.
    pub arriving: bool,
    pub arriving_at: String,
    /// Each stop and the end, in order.
    pub waypoints: Vec<Waypoint>,
}

/// A trip's stop, or its end, as it's coming up.
#[derive(Clone, Debug, Default)]
pub struct Waypoint {
    pub name: String,
    /// Seconds and metres from now.
    pub seconds: f64,
    pub meters: f64,
    /// How full the car is reaching it, a share of capacity.
    pub level: f64,
    /// Seconds charging or filling up there, if it's for that.
    pub refuel: Option<f64>,
}

/// Advice on the trip, as its card says it.
#[derive(Clone, Debug)]
pub struct AdviceCard {
    pub icon: Icon,
    pub color: u32,
    pub title: String,
    pub detail: String,
    /// What taking it is called.
    pub action: &'static str,
    /// The place it's about, whose card it opens.
    pub place: Option<Hit>,
}

/// What the shell needs to know of the world each frame.
pub struct World<'a> {
    /// Logical px.
    pub viewport: [f32; 2],
    pub trip: Option<Trip>,
    /// Where the guidance card ends, logical px from the top (0: none).
    pub guidance_bottom: f32,
    pub bearing: f64,
    pub following: bool,
    /// There's something to follow: a vehicle, or the route being driven.
    pub can_follow: bool,
    /// The conventions of where the map is: its units, its clock.
    pub conventions: annaiki_format::conventions::Conventions,
    /// A map point (1e-7 degrees) on screen, logical px, if in front.
    pub project: &'a dyn Fn([i32; 2]) -> Option<[f32; 2]>,
    pub searchable: bool,
    pub time: f64,
    /// What else is on screen over the map (the exit list), logical px:
    /// pins aren't drawn under it.
    pub occluded: Vec<[f32; 4]>,
    /// The map's been moved by hand off the area searched in.
    pub area_moved: bool,
    /// The car's energy, where it's known.
    pub tank: Option<Tank>,
    pub advice: Option<AdviceCard>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceCmd {
    Start,
    Stop,
    Cancel,
}

/// What the shell asks of the app.
#[derive(Clone, Debug)]
pub enum Action {
    Search { generation: u64, text: String, context: Context },
    /// Bring these points into the part of the map the sheet leaves open.
    Show(Vec<[i32; 2]>),
    Go(Hit),
    AddStop(Hit),
    /// The stop reached: on to the next leg.
    Continue,
    EndTrip,
    Follow,
    North,
    Voice(VoiceCmd),
    /// The clipboard's text is wanted, as a [`TextEvent::Paste`].
    Paste,
    /// Search the map where it is now, not where it was: sent before the
    /// search itself.
    SearchHere,
    /// The trip's stop (or end) `from` moved to be `to`th.
    MoveStop { from: usize, to: usize },
    RemoveStop(usize),
    TakeAdvice,
    DismissAdvice,
}

/// What the voice side reports.
#[derive(Clone, Debug)]
pub enum VoiceEvent {
    /// Getting ready (the model loading).
    Preparing,
    Listening,
    /// Loudness now, 0 to 1.
    Level(f32),
    Recognizing,
    Heard(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum VoiceUi {
    Off,
    Preparing,
    Listening { levels: Vec<f32> },
    Recognizing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Closed,
    Search,
    Place,
    /// The trip's stops, to rearrange.
    Trip,
}

/// Things that can be pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Id {
    Pill,
    PillMic,
    Back,
    Field,
    Clear,
    Mic,
    Context(usize),
    Category(usize),
    Recent(usize),
    Result(usize),
    Pin(usize),
    Go,
    Secondary,
    TripSearch,
    TripEnd,
    TripContinue,
    Follow,
    North,
    SearchHere,
    /// An area in the exit list a stop can be made at.
    Stop(usize),
    /// The trip bar's summary: the trip's stops.
    TripOpen,
    TripAdd,
    StopUp(usize),
    StopDown(usize),
    StopRemove(usize),
    AdviceOpen,
    AdviceTake,
    AdviceDismiss,
    Body,
    Sheet,
}

/// A place gone to, remembered.
#[derive(Clone, Debug)]
struct Recent {
    hit: Hit,
    when: u64,
}

/// Kinds of place offered before anything's typed: the category key, what
/// the tile says, what's searched.
const BROWSE_KINDS: [(&str, &str, &str); 8] = [
    ("fuel", "Gas", "gas"),
    ("charging", "Charging", "ev charging"),
    ("restaurant", "Food", "food"),
    ("cafe", "Coffee", "coffee"),
    ("grocery", "Groceries", "grocery"),
    ("parking", "Parking", "parking"),
    ("lodging", "Hotels", "hotel"),
    ("pharmacy", "Pharmacy", "pharmacy"),
];
const ROUTE_KINDS: [(&str, &str, &str); 8] = [
    ("fuel", "Gas", "gas"),
    ("charging", "Charging", "ev charging"),
    ("restaurant", "Food", "food"),
    ("cafe", "Coffee", "coffee"),
    ("rest_area", "Rest areas", "rest area"),
    ("toilets", "Restrooms", "restroom"),
    ("parking", "Parking", "parking"),
    ("lodging", "Hotels", "hotel"),
];

/// The cell the start of a code typed so far names, as its corners (1e-7
/// degrees): a plus code's anywhere, from its first pair with a letter in
/// it; a 地号's in Japan.
fn code_cell(text: &str, japan: bool) -> Option<Vec<[i32; 2]>> {
    let t = text.trim();
    let plus = t.chars().count() >= 2 && t.chars().any(|c| c.is_ascii_alphabetic() || c == '+');
    let [s, w, n, e] = match pluscode::prefix_area(t).filter(|_| plus) {
        Some(a) => [a.south, a.west, a.north, a.east],
        None if japan => chigou::prefix_area(t)?.map(|v| v as f64),
        None => return None,
    };
    let e7 = |lon: f64, lat: f64| [(lon * 1e7).round() as i32, (lat * 1e7).round() as i32];
    Some(vec![e7(w, s), e7(e, n)])
}

const MARGIN: f32 = 16.0;
const ROW: f32 = 68.0;
/// How tall the fade at the foot of a list with more below is.
const HINT: f32 = 28.0;
const FIELD_H: f32 = 48.0;
const TRIP_H: f32 = 84.0;
/// Seconds a spoken "navigate to" waits on its card before going.
const AUTO_GO: f64 = 4.0;

#[derive(Clone, Copy, Default)]
struct Mods {
    ctrl: bool,
    shift: bool,
    alt: bool,
    logo: bool,
}

pub struct Shell {
    page: Page,
    /// The "Search this area" button, easing in and out.
    search_here: f32,
    /// Where the list's easing to, to show a row.
    scroll_to: Option<f32>,
    /// The text of the key that opened the search, not to be typed into it
    /// (it comes with the key, in the same batch).
    swallow: Option<&'static str>,
    /// How open the sheet is, easing between 0 and 1.
    open: f32,
    edit: LineEdit,
    focused: bool,
    context: Context,
    /// The context was chosen, not just the default.
    context_chosen: bool,
    navigating: bool,
    /// The map's in Japan, where a 地号 is read as it's typed.
    japan: bool,
    results: Vec<Hit>,
    results_text: String,
    generation: u64,
    /// The search last asked for, and whether its answer's still to come.
    asked: Option<(String, Context)>,
    waiting: bool,
    selected: Option<usize>,
    place: Option<Hit>,
    scroll: f32,
    scroll_velocity: f32,
    content: f32,
    view: f32,
    regions: Vec<(Id, [f32; 4])>,
    hover: Option<Id>,
    press: Option<(Id, [f32; 2])>,
    pointer: [f32; 2],
    /// The pointer or a finger is dragging the list.
    dragging: Option<(i32, f32, f32)>,
    /// Touches the shell took, so their moves and ends aren't the map's.
    touches: Vec<i32>,
    /// The left button went down on the shell.
    button_ours: bool,
    mods: Mods,
    recents: Vec<Recent>,
    /// Where they're kept.
    state: Option<std::path::PathBuf>,
    voice: VoiceUi,
    /// A spoken "navigate to": go to the first result, unless stopped.
    go_spoken: Option<f64>,
    voice_go: bool,
    actions: Vec<Action>,
    toast: Option<(String, f64)>,
    time: f64,
    /// When the caret last moved, for its blink.
    typed_at: f64,
    /// Points last asked to be shown.
    shown: Vec<[i32; 2]>,
    /// The field's caret rectangle and text, for input methods.
    field: Option<TextField>,
    /// The sheet's rectangle, logical px, when open (for framing the map).
    pub sheet_rect: Option<[f32; 4]>,
    /// Where a click in the field was, to place the caret when it's laid
    /// out.
    caret_click: Option<f32>,
    /// Where the results start in the list, for keeping one in view.
    list_top: f32,
    /// How tall the place card's content is, and how tall the sheet is
    /// drawn for it (easing to that).
    place_height: f32,
    place_shown: f32,
    /// The areas in the exit list a stop can be made at: where each is
    /// drawn (logical px), and the place it is.
    stops: Vec<([f32; 4], Hit)>,
    /// The place card is up for an area in the exit list, not a result:
    /// back puts it away.
    from_list: bool,
    /// The page the sheet shows while it eases shut.
    shown_page: Page,
    /// The advice card as last painted, for what pressing it does.
    advice: Option<AdviceCard>,
}

impl Default for Shell {
    fn default() -> Self {
        Self::new()
    }
}

fn inside(r: [f32; 4], p: [f32; 2]) -> bool {
    p[0] >= r[0] && p[0] < r[2] && p[1] >= r[1] && p[1] < r[3]
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// A category's key for a hit.
fn kind_of(h: &Hit) -> &'static str {
    match h.what {
        What::Place => CATEGORIES.get(h.category as usize).map_or("other", |c| c.key),
        What::Address => "#address",
        What::Street => "#street",
        What::Locality => "#locality",
        What::Postcode => "#postcode",
        What::Code => "#code",
    }
}

/// A hit's badge: icon or letters, and colour.
fn look(h: &Hit) -> (Option<Icon>, &'static str, u32) {
    match h.what {
        What::Address => (Some(Icon::Home), "", 0x5B7083FF),
        What::Street => (Some(Icon::Road), "", 0x6B7685FF),
        What::Locality => (Some(Icon::City), "", 0x5B6BB0FF),
        What::Postcode => (Some(Icon::Pin), "", 0x5B6BB0FF),
        What::Code => (Some(Icon::Pin), "", 0x5B7083FF),
        What::Place => category_look(kind_of(h)),
    }
}

/// The category's label, for a place.
fn kind_label(h: &Hit) -> &'static str {
    match h.what {
        What::Place if h.category != 0 => CATEGORIES.get(h.category as usize).map_or("", |c| c.label),
        What::Place => "Place",
        What::Address => "Address",
        What::Street => "Street",
        What::Locality => "Town",
        What::Postcode => "Postcode",
        // Its figures say what it is.
        What::Code => "",
    }
}

/// Where recent places are kept, in the state directory `state`.
fn recents_path(state: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    Some(state?.join("recent.tsv"))
}

fn load_recents(state: Option<&std::path::Path>) -> Vec<Recent> {
    let Some(text) = recents_path(state).and_then(|p| std::fs::read_to_string(p).ok()) else { return Vec::new() };
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 10 {
                return None;
            }
            let what = match f[2] {
                "address" => What::Address,
                "street" => What::Street,
                "locality" => What::Locality,
                "postcode" => What::Postcode,
                "code" => What::Code,
                _ => What::Place,
            };
            let access = f[6].parse::<u32>().ok().map(|edge| annaiki_search::file::Access {
                edge,
                fraction: f[7].parse().unwrap_or(0.5),
                side: f[8].parse().unwrap_or(0),
            });
            let mut hit = Hit {
                what,
                name: f[3].to_owned(),
                detail: f[4].to_owned(),
                point: [f[5].split(',').next()?.parse().ok()?, f[5].split(',').nth(1)?.parse().ok()?],
                access,
                score: 1.0,
                number: None,
                category: f[9].parse().unwrap_or(0),
                meters: 0.0,
                seconds: None,
                detour: None,
                ahead: None,
                energy: None,
                energy_added: None,
                rank: 0.0,
                address: String::new(),
                town: String::new(),
                hours: String::new(),
                ids: String::new(),
            };
            hit.address = f.get(10).unwrap_or(&"").to_string();
            hit.town = f.get(11).unwrap_or(&"").to_string();
            Some(Recent { hit, when: f[1].parse().ok()? })
        })
        .collect()
}

fn save_recents(state: Option<&std::path::Path>, r: &[Recent]) {
    let Some(path) = recents_path(state) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let clean = |s: &str| s.replace(['\t', '\n'], " ");
    let text: String = r
        .iter()
        .map(|x| {
            let h = &x.hit;
            let what = match h.what {
                What::Address => "address",
                What::Street => "street",
                What::Locality => "locality",
                What::Postcode => "postcode",
                What::Code => "code",
                What::Place => "place",
            };
            let (e, f, s) = h.access.map_or((String::new(), String::new(), String::new()), |a| (a.edge.to_string(), a.fraction.to_string(), a.side.to_string()));
            format!(
                "1\t{}\t{what}\t{}\t{}\t{},{}\t{e}\t{f}\t{s}\t{}\t{}\t{}\n",
                x.when,
                clean(&h.name),
                clean(&h.detail),
                h.point[0],
                h.point[1],
                h.category,
                clean(&h.address),
                clean(&h.town)
            )
        })
        .collect();
    let _ = std::fs::write(path, text);
}

/// A spoken search, read: what to look for, where, and whether to go.
pub fn read_spoken(said: &str) -> (String, Option<Context>, bool) {
    let mut s: String = said.trim().trim_end_matches(['.', '!', '?']).to_lowercase();
    s = s.replace(',', "");
    let mut go = false;
    for p in ["navigate to ", "take me to ", "directions to ", "drive to ", "go to ", "get me to ", "route to ", "let's go to ", "head to "] {
        if let Some(rest) = s.strip_prefix(p) {
            s = rest.to_owned();
            go = true;
            break;
        }
    }
    for p in ["find me ", "find ", "search for ", "show me ", "where is ", "where's ", "look for ", "i need ", "i want ", "is there "] {
        if let Some(rest) = s.strip_prefix(p) {
            s = rest.to_owned();
            break;
        }
    }
    let mut context = None;
    for (suffix, c) in [
        (" along the way", Context::Route),
        (" along my route", Context::Route),
        (" along the route", Context::Route),
        (" on the way", Context::Route),
        (" on my route", Context::Route),
        (" on the route", Context::Route),
        (" near me", Context::Nearby),
        (" nearby", Context::Nearby),
        (" around here", Context::Nearby),
        (" close by", Context::Nearby),
    ] {
        if let Some(rest) = s.strip_suffix(suffix) {
            s = rest.to_owned();
            context = Some(c);
            break;
        }
    }
    for p in ["the nearest ", "the closest ", "a nearby ", "nearest ", "closest ", "the ", "a ", "an ", "some "] {
        if let Some(rest) = s.strip_prefix(p) {
            s = rest.to_owned();
            break;
        }
    }
    (s.trim().to_owned(), context, go)
}

impl Shell {
    pub fn new() -> Self {
        Self::with_state(super::state_dir())
    }

    /// Keeping what's remembered (recent places) in `state`, or nowhere.
    pub fn with_state(state: Option<std::path::PathBuf>) -> Self {
        Shell {
            page: Page::Closed,
            open: 0.0,
            edit: LineEdit::default(),
            focused: false,
            context: Context::Nearby,
            context_chosen: false,
            navigating: false,
            japan: false,
            results: Vec::new(),
            results_text: String::new(),
            generation: 0,
            asked: None,
            waiting: false,
            selected: None,
            place: None,
            scroll: 0.0,
            scroll_velocity: 0.0,
            content: 0.0,
            view: 0.0,
            regions: Vec::new(),
            hover: None,
            press: None,
            pointer: [-1.0, -1.0],
            dragging: None,
            touches: Vec::new(),
            button_ours: false,
            mods: Mods::default(),
            recents: load_recents(state.as_deref()),
            state,
            voice: VoiceUi::Off,
            go_spoken: None,
            voice_go: false,
            actions: Vec::new(),
            toast: None,
            time: 0.0,
            typed_at: 0.0,
            shown: Vec::new(),
            field: None,
            sheet_rect: None,
            caret_click: None,
            list_top: 0.0,
            place_height: 0.0,
            place_shown: 0.0,
            stops: Vec::new(),
            from_list: false,
            shown_page: Page::Closed,
            advice: None,
            search_here: 0.0,
            scroll_to: None,
            swallow: None,
        }
    }

    /// A scripted step, as `--ui` gives them: `open`, `type=p.pal.text`,
    /// `context=route|nearby|map`, `select=N`, `pick=N`, `go`, `blur`,
    /// `voice=preparing|listening|recognizing`, `toast=p.pal.text`.
    pub fn script(&mut self, step: &str) {
        let (what, arg) = step.split_once('=').unwrap_or((step, ""));
        match what {
            "open" => self.open(),
            "type" => {
                if self.page == Page::Closed {
                    self.open();
                }
                self.edit.set(arg);
                self.typed_at = self.time;
                self.ask();
            }
            "context" => {
                self.context = match arg {
                    "route" => Context::Route,
                    "map" => Context::MapArea,
                    _ => Context::Nearby,
                };
                self.context_chosen = true;
                self.ask();
            }
            "select" => {
                self.selected = arg.parse().ok();
                if let Some(i) = self.selected {
                    self.reveal(i);
                }
            }
            "pick" => self.click(Id::Result(arg.parse().unwrap_or(0))),
            "go" => self.click(Id::Go),
            // The exit list's nth area a stop can be made at.
            "stop" => self.click(Id::Stop(arg.parse().unwrap_or(0))),
            "blur" => self.focused = false,
            "trip" => self.click(Id::TripOpen),
            "up" => self.click(Id::StopUp(arg.parse().unwrap_or(0))),
            "down" => self.click(Id::StopDown(arg.parse().unwrap_or(0))),
            "remove" => self.click(Id::StopRemove(arg.parse().unwrap_or(0))),
            "advice" => self.click(match arg {
                "take" => Id::AdviceTake,
                "open" => Id::AdviceOpen,
                _ => Id::AdviceDismiss,
            }),
            "toast" => self.toast(arg),
            "voice" => {
                if self.page == Page::Closed {
                    self.open();
                }
                self.voice = match arg {
                    "listening" => VoiceUi::Listening { levels: (0..64).map(|k| (0.5 + 0.45 * ((k as f32) * 0.45).sin() * ((k as f32) * 0.13).cos()).abs()).collect() },
                    "recognizing" => VoiceUi::Recognizing,
                    _ => VoiceUi::Preparing,
                };
            }
            _ => eprintln!("ui: unknown step {step:?}"),
        }
    }

    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.actions)
    }

    /// The focused field, for the platform's input methods; none when the
    /// keyboard's the map's.
    pub fn text_field(&self) -> Option<&TextField> {
        self.field.as_ref()
    }

    /// Whether keys are the shell's (a field has focus), not the map's.
    pub fn wants_keys(&self) -> bool {
        self.focused && self.page != Page::Closed
    }

    /// Whether something's moving and wants frames.
    pub fn animating(&self) -> bool {
        let target = if self.page == Page::Closed { 0.0 } else { 1.0 };
        (self.open - target).abs() > 0.001
            || self.scroll_velocity.abs() > 1.0
            || self.waiting
            || !matches!(self.voice, VoiceUi::Off)
            || self.go_spoken.is_some()
            || self.toast.is_some()
            || self.time - self.typed_at < 0.7
            || (self.search_here > 0.0 && self.search_here < 1.0)
            || self.scroll_to.is_some()
    }

    /// When the caret next blinks, seconds from now, if it's showing: a
    /// frame then, rather than every frame.
    pub fn blink_in(&self) -> Option<f64> {
        if !(self.focused && self.page == Page::Search) {
            return None;
        }
        let t = (self.time - self.typed_at) * 1.8;
        Some(((t.floor() + 1.0 - t) / 1.8).max(0.02))
    }

    pub fn toast(&mut self, text: &str) {
        self.toast = Some((text.to_owned(), self.time + 3.0));
    }

    fn open(&mut self) {
        self.page = Page::Search;
        self.focused = true;
        self.scroll = 0.0;
        self.scroll_to = None;
        self.typed_at = self.time;
        if !self.context_chosen {
            self.context = if self.navigating { Context::Route } else { Context::Nearby };
        }
        self.edit.select_all();
        self.ask();
    }

    pub fn is_open(&self) -> bool {
        self.page != Page::Closed
    }

    /// What's showing: closed, searching, or a place's card.
    pub fn page(&self) -> Page {
        self.page
    }

    /// The field's text.
    pub fn query(&self) -> &str {
        &self.edit.text
    }

    /// What the input method is composing in the field.
    pub fn composing(&self) -> &str {
        &self.edit.preedit
    }

    /// The field's caret and selection's other end, bytes into its text.
    pub fn caret(&self) -> (usize, usize) {
        (self.edit.cursor, self.edit.anchor)
    }

    /// Whether the field has the keyboard.
    pub fn focused(&self) -> bool {
        self.focused
    }

    pub fn context(&self) -> Context {
        self.context
    }

    /// The results listed, and which is selected.
    pub fn hits(&self) -> &[Hit] {
        &self.results
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// The place whose card is showing.
    pub fn place(&self) -> Option<&Hit> {
        self.place.as_ref()
    }

    /// The message showing, if one is.
    pub fn toast_text(&self) -> Option<&str> {
        self.toast.as_ref().map(|t| t.0.as_str())
    }

    pub fn voice_ui(&self) -> &VoiceUi {
        &self.voice
    }

    /// Whether a search's answer is still to come.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// Whether search is along a trip (stops are added).
    pub fn navigating(&self) -> bool {
        self.navigating
    }

    /// Seconds until a spoken "navigate to" goes by itself, if it will.
    pub fn going_in(&self) -> Option<f64> {
        self.go_spoken.map(|t| t - self.time)
    }

    /// How far the list is scrolled, and how much of it shows: the list's
    /// height and the height shown (logical px).
    pub fn scroll(&self) -> (f32, f32, f32) {
        (self.scroll, self.content, self.view)
    }

    /// Where something that can be pressed was last painted (logical px).
    pub fn region(&self, id: Id) -> Option<[f32; 4]> {
        self.regions.iter().rev().find(|r| r.0 == id).map(|r| r.1)
    }

    /// Recent places, newest first.
    pub fn recent_places(&self) -> Vec<&Hit> {
        self.recents.iter().map(|r| &r.hit).collect()
    }

    fn close(&mut self) {
        self.page = Page::Closed;
        self.focused = false;
        self.place = None;
        self.selected = None;
        self.go_spoken = None;
        self.edit.preedit.clear();
        self.field = None;
        if !matches!(self.voice, VoiceUi::Off) {
            self.actions.push(Action::Voice(VoiceCmd::Cancel));
            self.voice = VoiceUi::Off;
        }
    }

    fn back(&mut self) {
        match self.page {
            Page::Place if self.from_list => self.close(),
            Page::Place => {
                self.page = Page::Search;
                self.place = None;
                self.go_spoken = None;
                self.focused = true;
                self.show_results();
            }
            _ => self.close(),
        }
    }

    /// Search for what's in the field, if it changed.
    fn ask(&mut self) {
        let text = self.edit.text.trim().to_owned();
        if text.is_empty() {
            self.results.clear();
            self.results_text.clear();
            self.asked = None;
            self.waiting = false;
            self.selected = None;
            return;
        }
        let key = (text.clone(), self.context);
        if self.asked.as_ref() == Some(&key) {
            return;
        }
        self.generation += 1;
        self.asked = Some(key);
        self.waiting = true;
        self.actions.push(Action::Search { generation: self.generation, text, context: self.context });
    }

    /// Answers to a search; stale ones are dropped.
    pub fn results(&mut self, generation: u64, hits: Vec<Hit>) {
        if generation != self.generation {
            return;
        }
        self.waiting = false;
        self.results = hits;
        self.results_text = self.asked.as_ref().map_or(String::new(), |a| a.0.clone());
        self.selected = if self.results.is_empty() { None } else { Some(0) };
        self.scroll = 0.0;
        self.scroll_to = None;
        if self.voice_go {
            self.voice_go = false;
            // Spoken, there's no looking: the first that isn't closed now.
            let closed = |h: &Hit| super::hours::describe(&h.hours, false).is_some_and(|d| !d.1);
            if let Some(h) = self.results.iter().find(|h| !closed(h)).or(self.results.first()).cloned() {
                self.choose(h);
                self.go_spoken = Some(self.time + AUTO_GO);
                return;
            }
        }
        if self.page == Page::Search {
            self.show_results();
        }
    }

    fn show_results(&mut self) {
        // Nothing else matching a code being typed: the cell it names so
        // far, narrowing as it's typed.
        if self.results.is_empty()
            && !self.navigating
            && let Some(cell) = code_cell(&self.results_text, self.japan)
        {
            if cell != self.shown {
                self.shown = cell.clone();
                self.actions.push(Action::Show(cell));
            }
            return;
        }
        let points: Vec<[i32; 2]> = self.results.iter().take(10).map(|h| h.point).collect();
        if !points.is_empty() && points != self.shown {
            self.shown = points.clone();
            self.actions.push(Action::Show(points));
        }
    }

    fn choose(&mut self, h: Hit) {
        self.from_list = false;
        self.shown = vec![h.point];
        self.actions.push(Action::Show(vec![h.point]));
        self.place = Some(h);
        self.page = Page::Place;
        self.focused = false;
        self.field = None;
    }

    fn go(&mut self, h: Hit, stop: bool) {
        self.remember(&h);
        self.actions.push(if stop { Action::AddStop(h) } else { Action::Go(h) });
        self.close();
        self.edit.set("");
        self.results.clear();
        self.asked = None;
        self.context_chosen = false;
    }

    fn remember(&mut self, h: &Hit) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.recents.retain(|r| r.hit.name != h.name || annaiki_route::plan::meters(r.hit.point, h.point) > 100.0);
        let mut hit = h.clone();
        hit.seconds = None;
        hit.detour = None;
        hit.ahead = None;
        hit.energy = None;
        hit.energy_added = None;
        self.recents.insert(0, Recent { hit, when: now });
        self.recents.truncate(12);
        save_recents(self.state.as_deref(), &self.recents);
    }

    pub fn voice(&mut self, e: VoiceEvent) {
        match e {
            VoiceEvent::Preparing => self.voice = VoiceUi::Preparing,
            VoiceEvent::Listening => self.voice = VoiceUi::Listening { levels: Vec::new() },
            VoiceEvent::Level(l) => {
                if let VoiceUi::Listening { levels } = &mut self.voice {
                    levels.push(l);
                    if levels.len() > 64 {
                        levels.remove(0);
                    }
                }
            }
            VoiceEvent::Recognizing => self.voice = VoiceUi::Recognizing,
            VoiceEvent::Heard(text) => {
                self.voice = VoiceUi::Off;
                let (what, context, go) = read_spoken(&text);
                if what.is_empty() {
                    self.toast("Didn't catch that");
                    return;
                }
                if let Some(c) = context
                    && (c != Context::Route || self.navigating)
                {
                    self.context = c;
                    self.context_chosen = true;
                }
                if self.page == Page::Closed {
                    self.page = Page::Search;
                }
                self.page = Page::Search;
                self.place = None;
                self.focused = true;
                self.edit.set(&what);
                self.voice_go = go;
                self.ask();
            }
            VoiceEvent::Failed(why) => {
                self.voice = VoiceUi::Off;
                self.toast(&why);
            }
        }
    }

    fn voice_button(&mut self) {
        match self.voice {
            VoiceUi::Off => {
                self.actions.push(Action::Voice(VoiceCmd::Start));
                self.voice = VoiceUi::Preparing;
            }
            VoiceUi::Listening { .. } => self.actions.push(Action::Voice(VoiceCmd::Stop)),
            _ => {
                self.actions.push(Action::Voice(VoiceCmd::Cancel));
                self.voice = VoiceUi::Off;
            }
        }
    }

    fn region_at(&self, p: [f32; 2]) -> Option<Id> {
        // Last painted is on top.
        self.regions.iter().rev().find(|(_, r)| inside(*r, p)).map(|(id, _)| *id)
    }

    fn click(&mut self, id: Id) {
        self.go_spoken = None;
        match id {
            Id::Pill => self.open(),
            Id::PillMic => {
                self.open();
                self.voice_button();
            }
            Id::TripSearch | Id::TripAdd => {
                self.context = Context::Route;
                self.context_chosen = false;
                self.open();
            }
            Id::TripOpen => {
                self.page = Page::Trip;
                self.focused = false;
                self.place = None;
                self.scroll = 0.0;
            }
            Id::StopUp(i) if i > 0 => self.actions.push(Action::MoveStop { from: i, to: i - 1 }),
            Id::StopDown(i) => self.actions.push(Action::MoveStop { from: i, to: i + 1 }),
            Id::StopUp(_) => {}
            Id::StopRemove(i) => self.actions.push(Action::RemoveStop(i)),
            Id::AdviceTake => self.actions.push(Action::TakeAdvice),
            Id::AdviceDismiss => self.actions.push(Action::DismissAdvice),
            Id::AdviceOpen => {
                if let Some(h) = self.advice.as_ref().and_then(|a| a.place.clone()) {
                    self.choose(h);
                    self.from_list = true;
                }
            }
            Id::TripEnd => self.actions.push(Action::EndTrip),
            Id::TripContinue => self.actions.push(Action::Continue),
            Id::Back => self.back(),
            Id::Field => {
                self.focused = true;
                self.typed_at = self.time;
            }
            Id::Clear => {
                self.edit.set("");
                self.focused = true;
                self.ask();
            }
            Id::Mic => self.voice_button(),
            Id::Context(i) => {
                let options = self.contexts();
                if let Some(&c) = options.get(i) {
                    self.context = c;
                    self.context_chosen = true;
                    self.ask();
                }
            }
            Id::Category(i) => {
                let kinds = if self.navigating { &ROUTE_KINDS } else { &BROWSE_KINDS };
                self.edit.set(kinds[i].1);
                self.focused = false;
                self.ask();
            }
            Id::Recent(i) => {
                if let Some(r) = self.recents.get(i) {
                    let h = r.hit.clone();
                    self.choose(h);
                }
            }
            Id::Result(i) | Id::Pin(i) => {
                if let Some(h) = self.results.get(i).cloned() {
                    self.selected = Some(i);
                    // To come back to it in the list.
                    self.reveal(i);
                    self.choose(h);
                }
            }
            Id::Go => {
                if let Some(h) = self.place.clone() {
                    let stop = self.navigating;
                    self.go(h, stop);
                }
            }
            Id::Secondary => {
                if let Some(h) = self.place.clone() {
                    self.go(h, false);
                }
            }
            Id::Follow => self.actions.push(Action::Follow),
            Id::North => self.actions.push(Action::North),
            Id::SearchHere => {
                self.actions.push(Action::SearchHere);
                self.asked = None;
                self.ask();
            }
            Id::Stop(i) => {
                if let Some((_, h)) = self.stops.get(i).cloned() {
                    self.choose(h);
                    self.from_list = true;
                }
            }
            Id::Body | Id::Sheet => {}
        }
    }

    /// The areas in the exit list a stop can be made at, as drawn this
    /// frame (logical px).
    pub fn set_stops(&mut self, stops: Vec<([f32; 4], Hit)>) {
        self.stops = stops;
    }

    fn contexts(&self) -> Vec<Context> {
        if self.navigating { vec![Context::Route, Context::Nearby] } else { vec![Context::Nearby, Context::MapArea] }
    }

    /// Take input, the shell's first; returns which events it took.
    pub fn input(&mut self, input: &[Input], text: &[TextEvent]) -> Vec<bool> {
        let taken: Vec<bool> = input.iter().map(|&e| self.event(e)).collect();
        for t in text {
            // Only into the field: elsewhere, letters are the map's commands.
            if self.page == Page::Closed || !self.focused {
                continue;
            }
            if let TextEvent::Commit(s) = t
                && self.swallow.take() == Some(s.as_str())
            {
                continue;
            }
            match t {
                TextEvent::Commit(s) => self.edit.insert(s),
                TextEvent::Paste(s) => self.edit.insert(s),
                TextEvent::Ime { delete, commit, preedit } => {
                    self.edit.ime(*delete, commit, preedit.as_ref().map(|(p, c)| (p.as_str(), *c)));
                }
            }
            self.typed_at = self.time;
            if self.page == Page::Place {
                self.page = Page::Search;
                self.place = None;
            }
            self.ask();
        }
        self.swallow = None;
        taken
    }

    /// One input event; whether the shell took it.
    fn event(&mut self, e: Input) -> bool {
        match e {
            Input::Modifiers { ctrl, shift, alt, logo } => {
                self.mods = Mods { ctrl, shift, alt, logo };
                false
            }
            Input::PointerMove { x, y } => {
                let p = [x as f32, y as f32];
                if let Some((id, start, s0)) = self.dragging
                    && id < 0
                {
                    let dy = p[1] - start;
                    self.scroll_to = None;
                    self.scroll = s0 - dy;
                    self.clamp_scroll();
                    self.pointer = p;
                    return true;
                }
                // A press on the list that moves becomes a drag.
                if let Some((Id::Result(_) | Id::Recent(_) | Id::Body | Id::Category(_), at)) = self.press
                    && self.button_ours
                    && (p[1] - at[1]).abs() > 6.0
                {
                    self.dragging = Some((-1, at[1], self.scroll + (p[1] - at[1]) * 0.0));
                    self.press = None;
                }
                self.pointer = p;
                self.hover = self.region_at(p);
                self.button_ours
            }
            Input::Button { button: 0x110, pressed: true } => {
                let id = self.region_at(self.pointer);
                self.button_ours = id.is_some();
                if let Some(id) = id {
                    self.press = Some((id, self.pointer));
                    if id == Id::Field {
                        self.focused = true;
                        self.place_caret(self.pointer);
                    }
                    true
                } else {
                    // Pressing the map leaves the field (keys go back to it)
                    // and stays a spoken "navigate to".
                    if self.page == Page::Search && !self.edit.text.is_empty() {
                        self.focused = false;
                    }
                    self.go_spoken = None;
                    false
                }
            }
            Input::Button { button: 0x110, pressed: false } => {
                let ours = std::mem::take(&mut self.button_ours);
                if self.dragging.take().is_some() {
                    return true;
                }
                if let Some((id, _)) = self.press.take()
                    && self.region_at(self.pointer) == Some(id)
                {
                    self.click(id);
                }
                ours
            }
            Input::Button { pressed, .. } => {
                let ours = self.region_at(self.pointer).is_some() || self.button_ours;
                if pressed && !ours {
                    self.go_spoken = None;
                }
                ours
            }
            Input::Scroll { dy } => {
                if matches!(self.region_at(self.pointer), Some(Id::Body | Id::Result(_) | Id::Recent(_) | Id::Category(_) | Id::Sheet)) {
                    self.scroll_to = None;
                    self.scroll += dy as f32 * 56.0;
                    self.clamp_scroll();
                    true
                } else {
                    self.region_at(self.pointer).is_some()
                }
            }
            Input::Pan { dy, .. } => {
                if matches!(self.region_at(self.pointer), Some(Id::Body | Id::Result(_) | Id::Recent(_) | Id::Category(_) | Id::Sheet)) {
                    self.scroll_to = None;
                    self.scroll -= dy as f32;
                    self.clamp_scroll();
                    true
                } else {
                    self.region_at(self.pointer).is_some()
                }
            }
            Input::Tilt { .. } | Input::Pinch { .. } => self.region_at(self.pointer).is_some(),
            Input::TouchDown { id, x, y } => {
                let p = [x as f32, y as f32];
                let Some(region) = self.region_at(p) else {
                    self.go_spoken = None;
                    return false;
                };
                self.touches.push(id);
                self.press = Some((region, p));
                if matches!(region, Id::Result(_) | Id::Recent(_) | Id::Body | Id::Category(_)) {
                    self.dragging = Some((id, p[1], self.scroll));
                }
                if region == Id::Field {
                    self.focused = true;
                    self.place_caret(p);
                }
                true
            }
            Input::TouchMove { id, x, y } => {
                if !self.touches.contains(&id) {
                    return false;
                }
                let p = [x as f32, y as f32];
                if let Some((tid, start, s0)) = self.dragging
                    && tid == id
                {
                    let d = p[1] - start;
                    if d.abs() > 8.0 {
                        self.press = None;
                    }
                    let before = self.scroll;
                    self.scroll_to = None;
                    self.scroll = s0 - d;
                    self.clamp_scroll();
                    self.scroll_velocity = (self.scroll - before) * 60.0;
                }
                true
            }
            Input::TouchUp { id } => {
                if !self.touches.contains(&id) {
                    return false;
                }
                self.touches.retain(|&t| t != id);
                if self.dragging.is_some_and(|d| d.0 == id) {
                    self.dragging = None;
                }
                if let Some((region, at)) = self.press.take()
                    && self.region_at(at) == Some(region)
                {
                    self.click(region);
                }
                true
            }
            Input::TouchCancel => {
                self.touches.clear();
                self.dragging = None;
                self.press = None;
                false
            }
            Input::Key { key, pressed: true } => self.key(key),
            Input::Key { pressed: false, .. } => self.wants_keys(),
        }
    }

    /// Scroll result `i` into view, clear of the hint of more below.
    fn reveal(&mut self, i: usize) {
        let top = self.list_top + i as f32 * ROW;
        let from = self.scroll_to.unwrap_or(self.scroll);
        let to = if top - from < 0.0 {
            top - 6.0
        } else if top + ROW - from > self.view - HINT {
            top + ROW - (self.view - HINT)
        } else {
            return;
        };
        self.scroll_to = Some(to.clamp(0.0, (self.content - self.view).max(0.0)));
        self.scroll_velocity = 0.0;
    }

    fn clamp_scroll(&mut self) {
        let max = (self.content - self.view).max(0.0);
        self.scroll = self.scroll.clamp(0.0, max);
    }

    /// Where a click in the field puts the caret.
    fn place_caret(&mut self, p: [f32; 2]) {
        self.typed_at = self.time;
        self.caret_click = Some(p[0]);
    }

    fn key(&mut self, key: u32) -> bool {
        const ESC: u32 = 1;
        const BACKSPACE: u32 = 14;
        const TAB: u32 = 15;
        const ENTER: u32 = 28;
        const KP_ENTER: u32 = 96;
        const A: u32 = 30;
        const V: u32 = 47;
        const F: u32 = 33;
        const K: u32 = 37;
        const SLASH: u32 = 53;
        const HOME: u32 = 102;
        const UP: u32 = 103;
        const LEFT: u32 = 105;
        const RIGHT: u32 = 106;
        const END: u32 = 107;
        const DOWN: u32 = 108;
        const DELETE: u32 = 111;
        let m = self.mods;
        if std::env::var_os("ANNAIKI_UI_DEBUG").is_some() {
            eprintln!("ui key {key} page {:?} focused {} results {} selected {:?} preedit {:?}", self.page, self.focused, self.results.len(), self.selected, self.edit.preedit);
        }
        let command = m.ctrl || m.logo;
        // A steering wheel's voice button, or Ctrl+M: speak a search.
        const VOICE_COMMAND: u32 = 582;
        const M: u32 = 50;
        if key == VOICE_COMMAND || (command && key == M) {
            if self.page == Page::Closed {
                self.open();
            }
            self.voice_button();
            return true;
        }
        if self.page == Page::Closed {
            if key == SLASH || (command && matches!(key, F | K)) {
                self.open();
                // The key that opened it isn't typed into it.
                if key == SLASH {
                    self.swallow = Some("/");
                }
                return true;
            }
            return false;
        }
        // Composing in an input method: its keys are its own.
        if !self.edit.preedit.is_empty() {
            return true;
        }
        self.go_spoken = None;
        match key {
            ESC => {
                if self.page == Page::Search && !self.edit.text.is_empty() && self.focused {
                    self.edit.set("");
                    self.ask();
                } else {
                    self.back();
                }
                true
            }
            ENTER | KP_ENTER => {
                match self.page {
                    Page::Search => {
                        if let Some(h) = self.selected.and_then(|i| self.results.get(i)).cloned() {
                            self.choose(h);
                        }
                    }
                    Page::Place => {
                        if let Some(h) = self.place.clone() {
                            let stop = self.navigating;
                            self.go(h, stop);
                        }
                    }
                    Page::Closed | Page::Trip => {}
                }
                true
            }
            UP | DOWN if self.page == Page::Search => {
                let n = self.results.len();
                if n > 0 {
                    let i = self.selected.unwrap_or(0) as isize + if key == DOWN { 1 } else { -1 };
                    let i = i.clamp(0, n as isize - 1) as usize;
                    self.selected = Some(i);
                    self.reveal(i);
                }
                true
            }
            TAB if self.page == Page::Search => {
                let options = self.contexts();
                let i = options.iter().position(|&c| c == self.context).unwrap_or(0);
                self.context = options[(i + 1) % options.len()];
                self.context_chosen = true;
                self.ask();
                true
            }
            _ if !self.focused => false,
            BACKSPACE => {
                self.edit.backspace(command || m.alt);
                self.edited();
                true
            }
            DELETE => {
                self.edit.delete(command || m.alt);
                self.edited();
                true
            }
            LEFT => {
                self.edit.left(m.shift, command || m.alt);
                self.typed_at = self.time;
                true
            }
            RIGHT => {
                self.edit.right(m.shift, command || m.alt);
                self.typed_at = self.time;
                true
            }
            HOME => {
                self.edit.home(m.shift);
                true
            }
            END => {
                self.edit.end(m.shift);
                true
            }
            A if command => {
                self.edit.select_all();
                true
            }
            V if command => {
                self.actions.push(Action::Paste);
                true
            }
            // Other keys type text, which comes as text.
            _ => true,
        }
    }

    fn edited(&mut self) {
        self.typed_at = self.time;
        if self.page == Page::Place {
            self.page = Page::Search;
            self.place = None;
        }
        self.ask();
    }

    /// Lay out and paint, recording what can be pressed.
    pub fn paint(&mut self, p: &mut Painter, w: &World, dt: f32) {
        self.time = w.time;
        let was = self.navigating;
        self.navigating = w.trip.is_some();
        self.japan = w.conventions.signs == annaiki_format::conventions::SignSystem::Japan;
        if was != self.navigating && self.page != Page::Closed && !self.context_chosen {
            self.context = if self.navigating { Context::Route } else { Context::Nearby };
        }
        if !w.searchable && matches!(self.page, Page::Search | Page::Place) {
            self.close();
        }
        if self.page == Page::Trip && w.trip.is_none() {
            self.close();
        }
        if self.page != Page::Closed {
            self.shown_page = self.page;
        }
        self.advice = w.advice.clone();
        self.regions.clear();
        let target = if self.page == Page::Closed { 0.0 } else { 1.0 };
        approach(&mut self.open, target, dt, 0.07);
        // Easing to show a row; or coasting after a flick.
        if let Some(to) = self.scroll_to {
            if !approach(&mut self.scroll, to, dt, 0.05) {
                self.scroll_to = None;
            }
        } else if self.dragging.is_none() && self.scroll_velocity.abs() > 1.0 {
            self.scroll += self.scroll_velocity * dt;
            self.scroll_velocity *= (-dt / 0.35).exp();
            self.clamp_scroll();
        } else if self.dragging.is_none() {
            self.scroll_velocity = 0.0;
        }
        if let Some(t) = self.go_spoken
            && w.time >= t
        {
            self.go_spoken = None;
            if let Some(h) = self.place.clone() {
                let stop = self.navigating;
                self.go(h, stop);
            }
        }
        if self.toast.as_ref().is_some_and(|t| w.time > t.1) {
            self.toast = None;
        }

        let [vw, vh] = w.viewport;
        let width = (vw * 0.34).clamp(340.0, 420.0).min(vw - 2.0 * MARGIN);
        let x0 = MARGIN;
        let x1 = x0 + width;

        // The exit list's areas, under everything else here; lit while
        // pointed at or pressed, and the one whose card is up.
        for (i, (r, h)) in self.stops.iter().enumerate() {
            let shown = self.page == Page::Place && self.place.as_ref().is_some_and(|q| q.point == h.point);
            let lit = self.hover == Some(Id::Stop(i)) || self.press.is_some_and(|(id, _)| id == Id::Stop(i)) || shown;
            if lit {
                p.rect(*r, 5.0, 0xFFFFFF38);
            }
            self.regions.push((Id::Stop(i), *r));
        }
        self.paint_pins(p, w);
        self.paint_map_buttons(p, w);
        let open = super::ease(self.open);

        // The collapsed thing the sheet grows out of: the search pill, or
        // the trip bar.
        let (c0, c1) = if self.navigating { (vh - MARGIN - TRIP_H, vh - MARGIN) } else { (MARGIN, MARGIN + 52.0) };
        // The open sheet's span.
        let (s0, s1) = if self.navigating {
            let top = (w.guidance_bottom + 12.0).max(MARGIN);
            let top = if vh - MARGIN - top < 360.0 { MARGIN } else { top };
            (top, vh - MARGIN)
        } else {
            (MARGIN, vh - MARGIN)
        };
        if open < 0.999 {
            p.alpha = 1.0 - open;
            if self.navigating {
                self.paint_trip(p, w, [x0, c0, x1, c1]);
                self.paint_advice(p, w, [x0, c0 - 12.0, x1]);
            } else {
                self.paint_pill(p, [x0, c0, x1, c1]);
            }
            p.alpha = 1.0;
        }
        // A place's card, and the trip's stops, are as tall as what they say.
        let s1 = if matches!(self.page, Page::Place | Page::Trip) && self.place_height > 0.0 {
            if self.place_shown == 0.0 {
                self.place_shown = s1 - s0;
            }
            approach(&mut self.place_shown, self.place_height.min(s1 - s0), dt, 0.06);
            s0 + self.place_shown
        } else {
            self.place_shown = 0.0;
            s1
        };
        if open > 0.001 {
            let rect = [x0, lerp(c0, s0, open), x1, lerp(c1, s1, open)];
            self.sheet_rect = Some([x0, s0, x1, s1]);
            p.alpha = open.min(1.0);
            p.card(rect, 18.0, p.pal.surface);
            self.regions.push((Id::Sheet, rect));
            p.push_clip(rect);
            p.alpha = ((open - 0.3) / 0.7).clamp(0.0, 1.0);
            let page = if self.page == Page::Closed { self.shown_page } else { self.page };
            match page {
                Page::Trip => self.paint_stops(p, w, rect),
                Page::Place | Page::Closed if self.place.is_some() => self.paint_place(p, w, rect),
                _ => self.paint_search(p, w, rect),
            }
            p.pop_clip();
            p.alpha = 1.0;
        } else {
            self.sheet_rect = None;
        }
        if self.page != Page::Search || !self.focused {
            self.field = None;
        }
        self.paint_search_here(p, w, x1, dt);
        self.paint_toast(p, w);
    }

    fn paint_pill(&mut self, p: &mut Painter, r: [f32; 4]) {
        p.card(r, 26.0, p.pal.surface);
        let hovered = self.hover == Some(Id::Pill);
        if hovered {
            p.rect(r, 26.0, p.pal.hover);
        }
        let cy = (r[1] + r[3]) * 0.5;
        p.icon(Icon::Search, [r[0] + 26.0, cy], 22.0, p.pal.secondary);
        p.text("Search places and addresses", r[0] + 48.0, cy + 6.0, 16.0, Weight::Regular, p.pal.tertiary);
        self.regions.push((Id::Pill, r));
        let mic = [r[2] - 50.0, r[1] + 4.0, r[2] - 6.0, r[3] - 4.0];
        if self.hover == Some(Id::PillMic) {
            p.rect(mic, 22.0, p.pal.field);
        }
        p.icon(Icon::Mic, [(mic[0] + mic[2]) * 0.5, cy], 22.0, p.pal.accent);
        self.regions.push((Id::PillMic, mic));
    }

    fn paint_trip(&mut self, p: &mut Painter, w: &World, r: [f32; 4]) {
        let Some(t) = &w.trip else { return };
        p.card(r, 18.0, p.pal.surface);
        self.regions.push((Id::Sheet, r));
        let x = r[0] + 18.0;
        let twelve = w.conventions.twelve_hour;
        if t.arriving {
            p.text("Arriving", x, r[1] + 32.0, 14.0, Weight::Semibold, p.pal.good);
            let room = r[2] - x - 130.0;
            p.text_fit(&t.arriving_at, x, r[1] + 58.0, 19.0, Weight::Semibold, p.pal.text, room);
            let more = !t.stops.is_empty();
            let b = [r[2] - 120.0, r[1] + 20.0, r[2] - 16.0, r[3] - 20.0];
            p.rect(b, 22.0, if self.hover == Some(if more { Id::TripContinue } else { Id::TripEnd }) { p.pal.accent_strong } else { p.pal.accent });
            let label = if more { "Continue" } else { "Done" };
            let tw = p.measure(label, 16.0, Weight::Semibold);
            p.text(label, (b[0] + b[2] - tw) * 0.5, (b[1] + b[3]) * 0.5 + 6.0, 16.0, Weight::Semibold, p.pal.on_accent);
            self.regions.push((if more { Id::TripContinue } else { Id::TripEnd }, b));
            return;
        }
        // Arrival time large, then what's left and how full the car gets
        // there; the next stop if any. Pressed, the trip's stops.
        let summary = [r[0], r[1], r[2] - 130.0, r[3]];
        if self.hover == Some(Id::TripOpen) {
            p.rect(summary, 18.0, p.pal.hover);
        }
        self.regions.push((Id::TripOpen, summary));
        let eta = clock_in(t.seconds, twelve);
        let ew = p.text(&eta, x, r[1] + 36.0, 24.0, Weight::Semibold, p.pal.text);
        p.text("arrival", x + ew + 8.0, r[1] + 36.0, 14.0, Weight::Regular, p.pal.secondary);
        let left = format!("{} · {}", duration(t.seconds), w.conventions.distances.text(t.meters));
        let lw = p.text(&left, x, r[1] + 58.0, 15.0, Weight::Medium, p.pal.secondary);
        if let (Some(tank), Some(end)) = (&w.tank, t.waypoints.last()) {
            level_text(p, tank, end.level, x + lw + 6.0, r[1] + 58.0, 15.0, p.pal.secondary);
        }
        let to = match t.stops.first() {
            Some(s) => format!("Via {s}"),
            None => t.destination.clone(),
        };
        let room = r[2] - x - 130.0;
        p.text_fit(&to, x, r[1] + 76.0, 13.0, Weight::Regular, p.pal.tertiary, room);
        // Search along the route, and end.
        let cy = (r[1] + r[3]) * 0.5;
        for (k, (id, icon, bg, fg)) in [(Id::TripSearch, Icon::Search, p.pal.field, p.pal.text), (Id::TripEnd, Icon::Close, p.pal.danger_soft, p.pal.danger)].into_iter().enumerate() {
            let cx = r[2] - 40.0 - (1 - k) as f32 * 58.0;
            let b = [cx - 25.0, cy - 25.0, cx + 25.0, cy + 25.0];
            p.rect(b, 25.0, if self.hover == Some(id) { fade(fg, 0.18) } else { bg });
            p.icon(icon, [cx, cy], 22.0, fg);
            self.regions.push((id, b));
        }
    }

    /// Advice on the trip, over the trip bar (`at`: its left, bottom and
    /// right): what it is, then taking it or putting it away. Pressed, the
    /// place it's about.
    fn paint_advice(&mut self, p: &mut Painter, w: &World, at: [f32; 3]) {
        let Some(a) = w.advice.clone() else { return };
        let [x0, bottom, x1] = at;
        let pad = 16.0;
        let tx = x0 + pad + 48.0;
        // Each paragraph on its own lines, three at most in all.
        let mut lines: Vec<String> = a.detail.lines().flat_map(|d| wrap(p, d, 13.5, Weight::Regular, x1 - tx - pad, 2)).collect();
        lines.truncate(3);
        let r = [x0, bottom - 100.0 - lines.len() as f32 * 18.0, x1, bottom];
        p.card(r, 18.0, p.pal.surface);
        if a.place.is_some() {
            if self.hover == Some(Id::AdviceOpen) {
                p.rect(r, 18.0, p.pal.hover);
            }
            self.regions.push((Id::AdviceOpen, r));
        } else {
            self.regions.push((Id::Sheet, r));
        }
        let c = [r[0] + pad + 18.0, r[1] + pad + 18.0];
        p.rect([c[0] - 18.0, c[1] - 18.0, c[0] + 18.0, c[1] + 18.0], 18.0, a.color);
        p.icon(a.icon, c, 21.0, 0xFFFFFFFF);
        p.text_fit(&a.title, tx, r[1] + 31.0, 16.0, Weight::Semibold, p.pal.text, r[2] - tx - 48.0);
        for (k, l) in lines.iter().enumerate() {
            p.text(l, tx, r[1] + 52.0 + k as f32 * 18.0, 13.5, Weight::Regular, p.pal.secondary);
        }
        let close = [r[2] - 44.0, r[1] + 8.0, r[2] - 8.0, r[1] + 44.0];
        if self.hover == Some(Id::AdviceDismiss) {
            p.rect(close, 18.0, p.pal.hover);
        }
        p.icon(Icon::Close, [(close[0] + close[2]) * 0.5, (close[1] + close[3]) * 0.5], 18.0, p.pal.secondary);
        self.regions.push((Id::AdviceDismiss, close));
        let tw = p.measure(a.action, 15.0, Weight::Semibold);
        let b = [r[2] - pad - tw - 36.0, r[3] - 46.0, r[2] - pad, r[3] - 12.0];
        p.rect(b, 17.0, if self.hover == Some(Id::AdviceTake) { p.pal.accent_strong } else { p.pal.accent });
        p.text(a.action, (b[0] + b[2] - tw) * 0.5, (b[1] + b[3]) * 0.5 + 5.5, 15.0, Weight::Semibold, p.pal.on_accent);
        self.regions.push((Id::AdviceTake, b));
    }

    /// The trip's stops and its end: each with when it's reached and how
    /// full the car is then, to move up or down or take off; then adding
    /// another.
    fn paint_stops(&mut self, p: &mut Painter, w: &World, r: [f32; 4]) {
        let Some(t) = w.trip.clone() else { return };
        let pad = 18.0;
        let back = [r[0] + 6.0, r[1] + 10.0, r[0] + 50.0, r[1] + 54.0];
        if self.hover == Some(Id::Back) {
            p.rect(back, 22.0, p.pal.hover);
        }
        p.icon(Icon::Back, [(back[0] + back[2]) * 0.5, (back[1] + back[3]) * 0.5], 22.0, p.pal.text);
        self.regions.push((Id::Back, back));
        p.text("Your trip", r[0] + 58.0, r[1] + 40.0, 20.0, Weight::Semibold, p.pal.text);
        let twelve = w.conventions.twelve_hour;
        let distances = w.conventions.distances;
        let summary = format!("Arrive {} · {} · {}", clock_in(t.seconds, twelve), duration(t.seconds), distances.text(t.meters));
        p.text_fit(&summary, r[0] + pad, r[1] + 80.0, 14.0, Weight::Regular, p.pal.secondary, r[2] - r[0] - 2.0 * pad);
        let row_h = 64.0;
        let mut y = r[1] + 94.0;
        let n = t.waypoints.len();
        for (i, wp) in t.waypoints.iter().enumerate() {
            let c = [r[0] + pad + 16.0, y + row_h * 0.5];
            if i + 1 < n {
                p.rect([c[0] - 1.5, c[1] + 16.0, c[0] + 1.5, c[1] + row_h - 16.0], 1.5, p.pal.divider);
            }
            let last = i + 1 == n;
            let disc = if last { p.pal.accent } else if wp.refuel.is_some() { category_look(if w.tank.is_some_and(|t| t.electric) { "charging" } else { "fuel" }).2 } else { 0x5B6B7AFF };
            p.rect([c[0] - 16.0, c[1] - 16.0, c[0] + 16.0, c[1] + 16.0], 16.0, disc);
            match (last, wp.refuel, &w.tank) {
                (true, ..) => p.icon(Icon::Flag, c, 17.0, 0xFFFFFFFF),
                (false, Some(_), Some(tank)) => p.icon(tank.icon(), c, 18.0, 0xFFFFFFFF),
                _ => {
                    let label = format!("{}", i + 1);
                    let lw = p.measure(&label, 14.0, Weight::Bold);
                    p.text(&label, c[0] - lw * 0.5, c[1] + 5.0, 14.0, Weight::Bold, 0xFFFFFFFF);
                }
            }
            // Up, down, off: on the right.
            let mut bx = r[2] - 10.0;
            for (id, icon, live) in [(Id::StopRemove(i), Icon::Close, true), (Id::StopDown(i), Icon::Down, !last), (Id::StopUp(i), Icon::Up, i > 0)] {
                let b = [bx - 36.0, c[1] - 18.0, bx, c[1] + 18.0];
                bx -= 38.0;
                if !live {
                    continue;
                }
                if self.hover == Some(id) {
                    p.rect(b, 18.0, p.pal.hover);
                }
                let color = if matches!(id, Id::StopRemove(_)) { p.pal.danger } else { p.pal.secondary };
                p.icon(icon, [(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5], 18.0, color);
                self.regions.push((id, b));
            }
            let tx = c[0] + 28.0;
            let room = bx - tx;
            p.text_fit(&wp.name, tx, c[1] - 3.0, 15.5, Weight::Semibold, p.pal.text, room);
            let mut detail = clock_in(wp.seconds, twelve);
            detail += &match wp.refuel {
                Some(s) if w.tank.is_some_and(|t| t.electric) => format!(" · charge {}", duration(s)),
                Some(_) => " · fill up".to_owned(),
                None => format!(" · {}", distances.text(wp.meters)),
            };
            let dw = p.text_fit(&detail, tx, c[1] + 16.0, 13.0, Weight::Regular, p.pal.secondary, room);
            if let Some(tank) = &w.tank {
                level_text(p, tank, wp.level, tx + dw + 5.0, c[1] + 16.0, 13.0, p.pal.secondary);
            }
            y += row_h;
        }
        let b = [r[0] + pad, y + 12.0, r[2] - pad, y + 60.0];
        p.bordered(b, 14.0, if self.hover == Some(Id::TripAdd) { p.pal.hover } else { p.pal.surface_solid }, p.pal.divider, 1.5);
        let label = "Add a stop";
        let tw = p.measure(label, 16.0, Weight::Semibold);
        let lx = (b[0] + b[2] - tw) * 0.5 + 12.0;
        p.icon(Icon::Plus, [lx - 16.0, (b[1] + b[3]) * 0.5], 18.0, p.pal.accent_strong);
        p.text(label, lx, (b[1] + b[3]) * 0.5 + 6.0, 16.0, Weight::Semibold, p.pal.accent_strong);
        self.regions.push((Id::TripAdd, b));
        self.place_height = b[3] + 18.0 - r[1];
    }

    /// The search field, the context switch, then the body: kinds of place
    /// and recents, or results.
    fn paint_search(&mut self, p: &mut Painter, w: &World, r: [f32; 4]) {
        let pad = 12.0;
        let top = r[1] + pad;
        // Back.
        let back = [r[0] + 6.0, top, r[0] + 50.0, top + FIELD_H];
        if self.hover == Some(Id::Back) {
            p.rect(back, 22.0, p.pal.hover);
        }
        p.icon(Icon::Back, [(back[0] + back[2]) * 0.5, (back[1] + back[3]) * 0.5], 22.0, p.pal.text);
        self.regions.push((Id::Back, back));
        let field = [back[2] + 2.0, top, r[2] - pad, top + FIELD_H];
        self.paint_field(p, field);
        // Where to look.
        let options = self.contexts();
        let seg = [r[0] + pad, field[3] + 10.0, r[2] - pad, field[3] + 46.0];
        p.rect(seg, 11.0, p.pal.field);
        let sw = (seg[2] - seg[0]) / options.len() as f32;
        for (i, c) in options.iter().enumerate() {
            let s = [seg[0] + sw * i as f32 + 3.0, seg[1] + 3.0, seg[0] + sw * (i + 1) as f32 - 3.0, seg[3] - 3.0];
            let on = *c == self.context;
            if on {
                p.shadow(s, 9.0, 3.0, 1.0, 0x0F172A22);
                p.rect(s, 9.0, p.pal.surface_solid);
            } else if self.hover == Some(Id::Context(i)) {
                p.rect(s, 9.0, p.pal.lift);
            }
            let label = match c {
                Context::Nearby => if w.can_follow { "Near me" } else { "Nearby" },
                Context::MapArea => "Map area",
                Context::Route => "Along route",
            };
            let tw = p.measure(label, 14.0, Weight::Medium);
            p.text(label, (s[0] + s[2] - tw) * 0.5, (s[1] + s[3]) * 0.5 + 5.0, 14.0, Weight::Medium, if on { p.pal.text } else { p.pal.secondary });
            self.regions.push((Id::Context(i), s));
        }
        // Short of the card's rounded foot, so nothing runs into its corners.
        let body = [r[0], seg[3] + 10.0, r[2], r[3] - 14.0];
        p.rect([body[0], body[1], body[2], body[1] + 1.0], 0.0, p.pal.divider);
        self.view = body[3] - body[1];
        self.regions.push((Id::Body, body));
        p.push_clip(body);
        let y0 = body[1] - self.scroll;
        let content = if self.edit.text.trim().is_empty() { self.paint_start(p, w, body, y0) } else { self.paint_results(p, w, body, y0) };
        self.content = content;
        // A hint of more below: the list fading into the card, over it and
        // within it.
        if self.content - self.scroll > self.view + 1.0 {
            for k in 0..HINT as usize {
                let y = body[3] - HINT + k as f32;
                let t = (k as f32 + 1.0) / HINT;
                p.rect([body[0], y, body[2], y + 1.0], 0.0, fade(p.pal.surface_solid, t * t * (3.0 - 2.0 * t)));
            }
        }
        p.pop_clip();
    }

    fn paint_field(&mut self, p: &mut Painter, f: [f32; 4]) {
        let listening = matches!(self.voice, VoiceUi::Listening { .. } | VoiceUi::Preparing | VoiceUi::Recognizing);
        p.bordered(f, 12.0, if listening { p.pal.accent_soft } else { p.pal.field }, if self.focused && !listening { p.pal.accent } else { 0 }, if self.focused { 2.0 } else { 0.0 });
        self.regions.push((Id::Field, f));
        let cy = (f[1] + f[3]) * 0.5;
        let mic = [f[2] - 46.0, f[1] + 2.0, f[2] - 2.0, f[3] - 2.0];
        let tx = f[0] + 14.0;
        let has = !self.edit.is_empty();
        let clear_w = if has && !listening { 40.0 } else { 0.0 };
        let room = mic[0] - tx - clear_w - 4.0;
        let size = 17.0;
        let base = cy + 6.0;
        match &self.voice {
            VoiceUi::Listening { levels } => {
                // The voice as bars, newest at the right.
                let n = (room / 5.0) as usize;
                for k in 0..n {
                    let l = levels.len().checked_sub(n - k).and_then(|i| levels.get(i)).copied().unwrap_or(0.0);
                    let h = 3.0 + l.sqrt() * 26.0;
                    let x = tx + k as f32 * 5.0;
                    p.rect([x, cy - h * 0.5, x + 3.0, cy + h * 0.5], 1.5, p.pal.accent);
                }
                if levels.iter().all(|&l| l < 0.02) {
                    p.text("Listening…", tx, base, size, Weight::Regular, p.pal.accent_strong);
                }
            }
            VoiceUi::Preparing | VoiceUi::Recognizing => {
                let label = if self.voice == VoiceUi::Preparing { "Getting ready…" } else { "Recognizing…" };
                let lw = p.text(label, tx, base, size, Weight::Regular, p.pal.accent_strong);
                let a = (self.time * 5.0) as f32;
                p.arc([tx + lw + 16.0, cy], 8.0, 2.2, a, a + 4.2, p.pal.accent);
            }
            VoiceUi::Off => {
                let (shown, pre, caret) = self.edit.shown();
                if shown.is_empty() {
                    let ph = if self.navigating { "Search along your route" } else { "Search places and addresses" };
                    p.text_fit(ph, tx, base, size, Weight::Regular, p.pal.tertiary, room);
                } else {
                    let run = p.shape(&shown, size, Weight::Regular);
                    let width = run.width / p.r;
                    // Keep the caret in view: the text slides left.
                    let cx = run.x_at(caret) / p.r;
                    let shift = (cx - room + 4.0).max(0.0).min((width - room + 4.0).max(0.0));
                    p.push_clip([tx - 2.0, f[1], tx + room, f[3]]);
                    let x = tx - shift;
                    // The selection, behind the text.
                    let (sa, sb) = self.edit.selection();
                    if sa != sb && pre.is_none() {
                        let (a, b) = (run.x_at(sa) / p.r, run.x_at(sb) / p.r);
                        p.rect([x + a, cy - 12.0, x + b, cy + 12.0], 3.0, if self.focused { fade(p.pal.accent, 0.25) } else { fade(p.pal.tertiary, 0.19) });
                    }
                    p.note(&shown, x, base, width);
                    p.run(&run, x, base, p.pal.text);
                    // What's being composed, underlined.
                    if let Some((a, b)) = pre {
                        let (xa, xb) = (run.x_at(a) / p.r, run.x_at(b) / p.r);
                        p.rect([x + xa, base + 3.0, x + xb, base + 4.5], 0.0, p.pal.text);
                    }
                    // The caret, blinking a second after typing stops.
                    let on = ((self.time - self.typed_at) * 1.8) as i64 % 2 == 0 || self.time - self.typed_at < 0.6;
                    if self.focused && on && (sa == sb || pre.is_some()) {
                        p.rect([x + cx - 0.75, cy - 11.0, x + cx + 0.75, cy + 11.0], 0.5, p.pal.accent);
                    }
                    // A click in the text placed the caret.
                    if let Some(click) = self.caret_click.take() {
                        let i = run.index_at((click - x) * p.r, shown.len());
                        if pre.is_none() {
                            self.edit.cursor = i.min(self.edit.text.len());
                            self.edit.anchor = self.edit.cursor;
                        }
                    }
                    p.pop_clip();
                    if self.focused {
                        self.field = Some(TextField {
                            cursor: [x + cx, cy - 12.0, 2.0, 24.0],
                            text: self.edit.text.clone(),
                            caret: self.edit.cursor,
                            anchor: self.edit.anchor,
                        });
                    }
                }
                if shown.is_empty() {
                    self.caret_click = None;
                    let on = ((self.time - self.typed_at) * 1.8) as i64 % 2 == 0 || self.time - self.typed_at < 0.6;
                    if self.focused && on {
                        p.rect([tx - 0.75, cy - 11.0, tx + 0.75, cy + 11.0], 0.5, p.pal.accent);
                    }
                    if self.focused {
                        self.field = Some(TextField { cursor: [tx, cy - 12.0, 2.0, 24.0], text: String::new(), caret: 0, anchor: 0 });
                    }
                }
                if has {
                    let c = [mic[0] - 40.0, f[1] + 4.0, mic[0] - 4.0, f[3] - 4.0];
                    if self.hover == Some(Id::Clear) {
                        p.rect(c, 18.0, p.pal.shade);
                    }
                    p.icon(Icon::Close, [(c[0] + c[2]) * 0.5, cy], 16.0, p.pal.tertiary);
                    self.regions.push((Id::Clear, c));
                }
                // Searching: a quiet spinner where the clear button is.
                if self.waiting && !has {
                    let a = (self.time * 6.0) as f32;
                    p.arc([mic[0] - 18.0, cy], 7.0, 2.0, a, a + 4.2, p.pal.tertiary);
                }
            }
        }
        let active = !matches!(self.voice, VoiceUi::Off);
        if active {
            // Recording: a red stop, ringed by the voice's level.
            let mc = [(mic[0] + mic[2]) * 0.5, cy];
            let level = if let VoiceUi::Listening { levels } = &self.voice { levels.last().copied().unwrap_or(0.0) } else { 0.0 };
            let ring = 17.0 + level.sqrt() * 5.0;
            p.rect([mc[0] - ring, mc[1] - ring, mc[0] + ring, mc[1] + ring], ring, fade(p.pal.danger, 0.2));
            p.rect([mc[0] - 16.0, mc[1] - 16.0, mc[0] + 16.0, mc[1] + 16.0], 16.0, p.pal.danger);
            p.icon(Icon::Stop, mc, 16.0, p.pal.on_accent);
        } else {
            if self.hover == Some(Id::Mic) {
                p.rect(mic, 20.0, p.pal.shade);
            }
            p.icon(Icon::Mic, [(mic[0] + mic[2]) * 0.5, cy], 22.0, p.pal.accent);
        }
        self.regions.push((Id::Mic, mic));
    }

    /// Before anything's typed: kinds of place, then recent places.
    fn paint_start(&mut self, p: &mut Painter, w: &World, body: [f32; 4], y0: f32) -> f32 {
        let kinds = if self.navigating { &ROUTE_KINDS } else { &BROWSE_KINDS };
        let pad = 12.0;
        let cols = 4;
        let tw = (body[2] - body[0] - 2.0 * pad) / cols as f32;
        let mut y = y0 + 14.0;
        let th = 84.0;
        for (i, (key, label, _)) in kinds.iter().enumerate() {
            let (cx, row) = (body[0] + pad + tw * ((i % cols) as f32 + 0.5), (i / cols) as f32);
            let t = [cx - tw * 0.5 + 2.0, y + row * th, cx + tw * 0.5 - 2.0, y + (row + 1.0) * th - 4.0];
            if self.hover == Some(Id::Category(i)) {
                p.rect(t, 14.0, p.pal.hover);
            }
            let (icon, letters, color) = category_look(key);
            let c = [cx, t[1] + 30.0];
            p.rect([c[0] - 23.0, c[1] - 23.0, c[0] + 23.0, c[1] + 23.0], 23.0, color);
            badge(p, icon, letters, c, 27.0);
            let lw = p.measure(label, 13.0, Weight::Medium);
            p.text(label, cx - lw * 0.5, t[1] + 72.0, 13.0, Weight::Medium, p.pal.text);
            self.regions.push((Id::Category(i), t));
        }
        y += th * kinds.len().div_ceil(cols) as f32 + 8.0;
        if !self.recents.is_empty() {
            p.text("Recent", body[0] + 20.0, y + 22.0, 13.0, Weight::Semibold, p.pal.tertiary);
            y += 34.0;
            let recents: Vec<Hit> = self.recents.iter().take(8).map(|r| r.hit.clone()).collect();
            for (i, h) in recents.iter().enumerate() {
                let row = [body[0] + 6.0, y, body[2] - 6.0, y + ROW - 8.0];
                if self.hover == Some(Id::Recent(i)) {
                    p.rect(row, 12.0, p.pal.hover);
                }
                let c = [row[0] + 30.0, (row[1] + row[3]) * 0.5];
                p.rect([c[0] - 18.0, c[1] - 18.0, c[0] + 18.0, c[1] + 18.0], 18.0, p.pal.field);
                p.icon(Icon::Clock, c, 18.0, p.pal.secondary);
                let tx = row[0] + 60.0;
                let room = row[2] - tx - 12.0;
                p.text_fit(&h.name, tx, c[1] - 3.0, 16.0, Weight::Semibold, p.pal.text, room);
                let sub = if h.town.is_empty() { h.detail.clone() } else { h.town.clone() };
                p.text_fit(&sub, tx, c[1] + 17.0, 13.5, Weight::Regular, p.pal.secondary, room);
                if row[3] > body[1] && row[1] < body[3] {
                    self.regions.push((Id::Recent(i), row));
                }
                y += ROW - 6.0;
            }
        } else {
            let hint = if self.navigating { "Stops along the way are found by the time they add." } else { "Try an address, a place, or a kind of place." };
            p.text_fit(hint, body[0] + 20.0, y + 22.0, 13.5, Weight::Regular, p.pal.tertiary, body[2] - body[0] - 40.0);
            y += 40.0;
        }
        let _ = w;
        y - y0 + 12.0
    }

    /// Results as rows: badge, name (what was typed in it stronger),
    /// where, and how far.
    fn paint_results(&mut self, p: &mut Painter, w: &World, body: [f32; 4], y0: f32) -> f32 {
        let mut y = y0 + 6.0;
        self.list_top = 6.0;
        if self.results.is_empty() {
            if !self.waiting {
                let q = self.edit.text.trim().to_owned();
                if code_cell(&q, self.japan).is_some() {
                    p.text_fit("A point code", body[0] + 20.0, y + 30.0, 16.0, Weight::Semibold, p.pal.text, body[2] - body[0] - 40.0);
                    p.text_fit("The map shows where it is so far. Type the rest.", body[0] + 20.0, y + 54.0, 14.0, Weight::Regular, p.pal.secondary, body[2] - body[0] - 40.0);
                    return 80.0;
                }
                p.text_fit(&format!("No results for “{q}”"), body[0] + 20.0, y + 30.0, 16.0, Weight::Semibold, p.pal.text, body[2] - body[0] - 40.0);
                let hint = match self.context {
                    Context::Route => "Nothing within a 10 minute detour. Try Near me.",
                    Context::MapArea => "Move the map, or try Near me.",
                    Context::Nearby => "Check the spelling, or add a town.",
                };
                p.text_fit(hint, body[0] + 20.0, y + 54.0, 14.0, Weight::Regular, p.pal.secondary, body[2] - body[0] - 40.0);
                return 80.0;
            }
            // Searching, nothing yet: quiet placeholder rows.
            for k in 0..4 {
                let r = [body[0] + 72.0, y + 22.0, body[2] - 90.0, y + 34.0];
                let a = 0.5 + 0.3 * ((self.time * 3.0) as f32 - k as f32 * 0.6).sin();
                p.rect(r, 6.0, fade(p.pal.field, a));
                p.rect([body[0] + 72.0, y + 42.0, body[2] - 160.0, y + 52.0], 5.0, fade(p.pal.field, a * 0.8));
                p.rect([body[0] + 18.0, y + 16.0, body[0] + 58.0, y + 56.0], 20.0, fade(p.pal.field, a));
                y += ROW;
            }
            return y - y0;
        }
        let words: Vec<String> = self.results_text.split_whitespace().map(|w| w.to_lowercase()).collect();
        let hits = self.results.clone();
        for (i, h) in hits.iter().enumerate() {
            let row = [body[0] + 6.0, y, body[2] - 6.0, y + ROW - 4.0];
            if row[3] < body[1] || row[1] > body[3] {
                y += ROW;
                continue;
            }
            let selected = self.selected == Some(i);
            if selected {
                p.rect(row, 12.0, p.pal.selected);
            } else if self.hover == Some(Id::Result(i)) {
                p.rect(row, 12.0, p.pal.hover);
            }
            let (icon, letters, color) = look(h);
            let c = [row[0] + 30.0, (row[1] + row[3]) * 0.5];
            p.rect([c[0] - 19.0, c[1] - 19.0, c[0] + 19.0, c[1] + 19.0], 19.0, color);
            badge(p, icon, letters, c, 23.0);
            // What's how far, on the right.
            let (main, sub, main_color) = self.metrics(h, w, &p.pal);
            let mw = p.measure(&main, 15.0, Weight::Semibold).max(p.measure(&sub, 12.5, Weight::Regular));
            let right = row[2] - 12.0;
            let mrun = p.shape_tabular(&main, 15.0, Weight::Semibold);
            p.note(&main, right - mrun.width / p.r, c[1] - 2.0, mrun.width / p.r);
            p.run(&mrun, right - mrun.width / p.r, c[1] - 2.0, main_color);
            // Closed now, where its hours say so.
            let closed = h.what == What::Place && super::hours::describe(&h.hours, false).is_some_and(|d| !d.1);
            let (sub, sub_color) = if closed { ("Closed".to_owned(), p.pal.danger) } else { (sub, p.pal.tertiary) };
            // How full the car gets there, right of the distance.
            let level = match (&w.tank, h.energy) {
                (Some(t), Some(e)) if !closed => Some((t, (t.level - e) / t.capacity)),
                _ => None,
            };
            let lw = level.map_or(0.0, |(t, share)| {
                let text = t.share_text(share);
                let tw = p.measure(&text, 12.5, Weight::Medium);
                let color = level_color(p, t, share, p.pal.tertiary);
                p.text(&text, right - tw, c[1] + 16.0, 12.5, Weight::Medium, color);
                p.icon(t.icon(), [right - tw - 8.0, c[1] + 11.5], 12.5, color);
                tw + 18.0 + if sub.is_empty() { 0.0 } else { 6.0 }
            });
            let srun = p.shape_tabular(&sub, 12.5, if closed { Weight::Medium } else { Weight::Regular });
            p.note(&sub, right - lw - srun.width / p.r, c[1] + 16.0, srun.width / p.r);
            p.run(&srun, right - lw - srun.width / p.r, c[1] + 16.0, sub_color);
            let mw = mw.max(srun.width / p.r + lw);
            let tx = row[0] + 62.0;
            let room = right - mw - 12.0 - tx;
            highlighted(p, &h.name, &words, tx, c[1] - 3.0, 16.0, room);
            let detail = if h.what == What::Place { h.detail.clone() } else { h.town.clone() };
            let detail = if h.what == What::Address && h.number == Some(Number::Estimated) { format!("{detail} · approximate") } else { detail };
            p.text_fit(&detail, tx, c[1] + 16.0, 13.5, Weight::Regular, p.pal.secondary, room);
            self.regions.push((Id::Result(i), [row[0], row[1].max(body[1]), row[2], row[3].min(body[3])]));
            y += ROW;
        }
        y - y0 + 8.0
    }

    /// What a result's distance is, as its row shows it: the main figure,
    /// below it the other, and the main one's colour.
    fn metrics(&self, h: &Hit, w: &World, pal: &Palette) -> (String, String, u32) {
        let side = |h: &Hit| match h.access.map(|a| a.side) {
            _ if h.what != What::Place && h.what != What::Address => "",
            _ => "",
        };
        let _ = side(h);
        match self.context {
            Context::Route => match (h.detour, h.ahead) {
                (Some(d), Some(a)) => {
                    let color = if d < 150.0 { pal.good } else if d < 420.0 { pal.text } else { pal.warn };
                    let main = if d < 45.0 { "+0 min".to_owned() } else { format!("+{}", duration(d)) };
                    (main, format!("{} ahead", w.conventions.distances.text(a)), color)
                }
                _ => (w.conventions.distances.text(h.meters), String::new(), pal.secondary),
            },
            Context::Nearby => match h.seconds {
                Some(s) => (duration(s), w.conventions.distances.text(h.meters), pal.text),
                None => (w.conventions.distances.text(h.meters), String::new(), pal.secondary),
            },
            Context::MapArea => (w.conventions.distances.text(h.meters), h.seconds.map(duration).unwrap_or_default(), pal.text),
        }
    }

    /// A place's card: badge, name, kind and town, address, how far and on
    /// which side, hours; then Go (or Add stop).
    fn paint_place(&mut self, p: &mut Painter, w: &World, r: [f32; 4]) {
        let Some(h) = self.place.clone() else { return };
        let top = r[1];
        let pad = 18.0;
        let back = [r[0] + 6.0, r[1] + 10.0, r[0] + 50.0, r[1] + 54.0];
        if self.hover == Some(Id::Back) {
            p.rect(back, 22.0, p.pal.hover);
        }
        p.icon(Icon::Back, [(back[0] + back[2]) * 0.5, (back[1] + back[3]) * 0.5], 22.0, p.pal.text);
        self.regions.push((Id::Back, back));
        let mut y = r[1] + 64.0;
        let (icon, letters, color) = look(&h);
        let c = [r[0] + pad + 26.0, y + 26.0];
        p.rect([c[0] - 26.0, c[1] - 26.0, c[0] + 26.0, c[1] + 26.0], 26.0, color);
        badge(p, icon, letters, c, 31.0);
        y += 78.0;
        let x = r[0] + pad;
        let room = r[2] - r[0] - 2.0 * pad;
        // The name, over two lines if it needs them.
        let lines = wrap(p, &h.name, 22.0, Weight::Semibold, room, 2);
        for l in &lines {
            p.text(l, x, y, 22.0, Weight::Semibold, p.pal.text);
            y += 28.0;
        }
        let kind = kind_label(&h);
        // A place's detail is its kind and address, both shown already.
        let town = if h.town.is_empty() && h.what != What::Place { h.detail.clone() } else { h.town.clone() };
        let line = if town.is_empty() || kind.is_empty() { format!("{kind}{town}") } else { format!("{kind} · {town}") };
        p.text_fit(&line, x, y, 15.0, Weight::Regular, p.pal.secondary, room);
        y += 22.0;
        if !h.address.is_empty() && h.what == What::Place {
            p.text_fit(&h.address, x, y, 15.0, Weight::Regular, p.pal.secondary, room);
            y += 22.0;
        }
        // A station's network (or operator) and the most a charger gives.
        if let Some(line) = station(&h) {
            p.text_fit(&line, x, y, 15.0, Weight::Regular, p.pal.secondary, room);
            y += 22.0;
        }
        // Its code, to give or look it up by: a 地号 in Japan, else a plus
        // code.
        if h.what != What::Code {
            let (lat, lon) = (h.point[1] as f64 * 1e-7, h.point[0] as f64 * 1e-7);
            let code = match chigou::encode(lat as f32, lon as f32) {
                Some(c) => Some(c.to_string()),
                None => pluscode::encode(lat, lon, 10),
            };
            if let Some(code) = code {
                p.text_fit(&code, x, y, 15.0, Weight::Regular, p.pal.secondary, room);
                y += 22.0;
            }
        }
        // The facts, as chips.
        y += 10.0;
        let mut chips: Vec<(Icon, String)> = Vec::new();
        if let Some(d) = h.detour {
            chips.push((Icon::Plus, if d < 45.0 { "No detour".into() } else { format!("{} detour", duration(d)) }));
        }
        if let Some(a) = h.ahead {
            chips.push((Icon::Road, format!("{} ahead", w.conventions.distances.text(a))));
        } else if let Some(s) = h.seconds {
            chips.push((Icon::Clock, duration(s)));
        }
        if h.ahead.is_none() && h.meters > 0.0 {
            chips.push((Icon::Pin, w.conventions.distances.text(h.meters)));
        }
        // How full the car gets there, and what a stop there takes besides.
        if let (Some(t), Some(e)) = (&w.tank, h.energy) {
            let share = (t.level - e) / t.capacity;
            chips.push((t.icon(), if share < 0.0 { t.share_text(share) } else { format!("{} on arrival", t.share_text(share)) }));
            if let Some(more) = h.energy_added {
                let gallons = w.conventions.distances == annaiki_format::conventions::Distances::Imperial;
                chips.push((t.icon(), format!("+{} for the stop", t.quantity_text(more, gallons))));
            }
        }
        let mut cx = x;
        for (icon, text) in &chips {
            let tw = p.measure(text, 14.0, Weight::Medium);
            let cw = tw + 40.0;
            if cx + cw > r[2] - pad {
                cx = x;
                y += 40.0;
            }
            let chip = [cx, y, cx + cw, y + 32.0];
            p.rect(chip, 16.0, p.pal.field);
            p.icon(*icon, [cx + 17.0, y + 16.0], 15.0, p.pal.secondary);
            p.text(text, cx + 30.0, y + 21.0, 14.0, Weight::Medium, p.pal.text);
            cx += cw + 8.0;
        }
        if !chips.is_empty() {
            y += 44.0;
        }
        if !h.hours.is_empty() {
            p.icon(Icon::Clock, [x + 9.0, y + 1.0], 16.0, p.pal.tertiary);
            // Open now, until when; or when it opens. Then the hours as
            // written, unless that's all they say.
            let twelve = w.conventions.twelve_hour;
            let told = super::hours::describe(&h.hours, twelve);
            if let Some((what, open)) = &told {
                p.text(what, x + 26.0, y + 6.0, 15.0, Weight::Semibold, if *open { p.pal.good } else { p.pal.danger });
                y += 22.0;
            }
            if h.hours != "24/7" {
                let lines = wrap(p, &h.hours.replace(';', " · "), 13.5, Weight::Regular, room - 26.0, 3);
                for l in &lines {
                    p.text(l, x + 26.0, y + 6.0, 13.5, Weight::Regular, p.pal.secondary);
                    y += 19.0;
                }
            }
        }
        // Actions, below what's said, or at the sheet's foot.
        let (primary, secondary) = if self.navigating { ("Add stop", Some("Go here instead")) } else { ("Go", None) };
        let actions = 54.0 + if secondary.is_some() { 58.0 } else { 0.0 } + 30.0;
        self.place_height = y - top + 18.0 + actions + 18.0;
        let foot = (y + 18.0 + actions).min(r[3] - 18.0);
        let bh = 54.0;
        let mut by = foot - bh;
        if let Some(s) = secondary {
            let b = [x, by, r[2] - pad, by + bh - 6.0];
            p.bordered(b, 14.0, if self.hover == Some(Id::Secondary) { p.pal.hover } else { p.pal.surface_solid }, p.pal.divider, 1.5);
            let tw = p.measure(s, 16.0, Weight::Semibold);
            p.text(s, (b[0] + b[2] - tw) * 0.5, (b[1] + b[3]) * 0.5 + 6.0, 16.0, Weight::Semibold, p.pal.accent_strong);
            self.regions.push((Id::Secondary, b));
            by -= bh + 4.0;
        }
        let b = [x, by, r[2] - pad, by + bh];
        p.shadow(b, 14.0, 8.0, 3.0, fade(p.pal.accent, 0.25));
        p.rect(b, 14.0, if self.hover == Some(Id::Go) { p.pal.accent_strong } else { p.pal.accent });
        let sub = match (self.navigating, h.detour, h.seconds) {
            (true, Some(d), _) => format!(" · +{}", duration(d)),
            (false, _, Some(s)) => format!(" · {}", duration(s)),
            _ => String::new(),
        };
        let label = format!("{primary}{sub}");
        let tw = p.measure(&label, 17.0, Weight::Semibold);
        p.text(&label, (b[0] + b[2] - tw) * 0.5, (b[1] + b[3]) * 0.5 + 6.0, 17.0, Weight::Semibold, p.pal.on_accent);
        self.regions.push((Id::Go, b));
        // Spoken "navigate to": going by itself, unless stopped.
        if let Some(t) = self.go_spoken {
            let left = ((t - self.time) / AUTO_GO).clamp(0.0, 1.0) as f32;
            let c = [b[2] - 30.0, (b[1] + b[3]) * 0.5];
            p.arc(c, 12.0, 3.0, 0.0, std::f32::consts::TAU, 0xFFFFFF40);
            p.arc(c, 12.0, 3.0, -std::f32::consts::FRAC_PI_2, -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * left, p.pal.on_accent);
            p.text("Tap anywhere to stay", x, by - 10.0, 13.0, Weight::Regular, p.pal.tertiary);
        } else if !self.navigating {
            p.text("Enter to go", x, by - 10.0, 12.5, Weight::Regular, p.pal.tertiary);
        }
    }

    /// Results' pins on the map: the chosen one larger and named.
    fn paint_pins(&mut self, p: &mut Painter, w: &World) {
        if self.open < 0.3 {
            return;
        }
        let a = ((self.open - 0.3) / 0.7).clamp(0.0, 1.0);
        p.alpha = a;
        let sheet = self.sheet_rect;
        let chosen = self.place.as_ref().map(|h| h.point);
        let mut list: Vec<(usize, Hit)> = if self.page == Page::Place { Vec::new() } else { self.results.iter().cloned().enumerate().take(20).collect() };
        list.reverse();
        for (i, h) in &list {
            let Some(s) = (w.project)(h.point) else { continue };
            if sheet.is_some_and(|r| inside(r, s)) || w.occluded.iter().any(|&r| inside(r, s)) || s[0] < -20.0 || s[1] < -20.0 || s[0] > w.viewport[0] + 20.0 || s[1] > w.viewport[1] + 20.0 {
                continue;
            }
            let (icon, letters, color) = look(h);
            let big = self.selected == Some(*i) || self.hover == Some(Id::Pin(*i));
            let rr = if big { 17.0 } else { 13.0 };
            p.shadow([s[0] - rr, s[1] - rr, s[0] + rr, s[1] + rr], rr, 4.0, 2.0, 0x0F172A40);
            p.rect([s[0] - rr - 2.5, s[1] - rr - 2.5, s[0] + rr + 2.5, s[1] + rr + 2.5], rr + 2.5, p.pal.surface_solid);
            p.rect([s[0] - rr, s[1] - rr, s[0] + rr, s[1] + rr], rr, color);
            badge(p, icon, letters, s, rr * 1.4);
            self.regions.push((Id::Pin(*i), [s[0] - rr, s[1] - rr, s[0] + rr, s[1] + rr]));
        }
        if let Some(pt) = chosen
            && let Some(s) = (w.project)(pt)
        {
            let h = self.place.clone().unwrap();
            let (icon, letters, color) = look(&h);
            // A drop, its point on the place, its kind in its head, rimmed
            // in white to stand off the map.
            let size = 52.0;
            let grid = |v: f32| v / 24.0 * size;
            let top = s[1] - grid(super::icons::DROP_TIP_PX);
            let center = [s[0], top + size * 0.5];
            let head = [s[0], top + grid(super::icons::DROP_HEAD.1)];
            p.shadow([s[0] - 7.0, s[1] - 2.5, s[0] + 7.0, s[1] + 2.5], 2.5, 3.0, 0.0, 0x0F172A55);
            p.icon(Icon::DropRim, center, size, p.pal.surface_solid);
            p.icon(Icon::Drop, center, size, color);
            if icon == Some(Icon::Pin) {
                // No kind to show: the head's own dot.
                p.rect([head[0] - 4.0, head[1] - 4.0, head[0] + 4.0, head[1] + 4.0], 4.0, p.pal.surface_solid);
            } else {
                badge(p, icon, letters, head, 20.0);
            }
            let top = head;
            // Its name beside it.
            let name = p.fit(&h.name, 14.0, Weight::Semibold, 220.0);
            let tw = p.measure(&name, 14.0, Weight::Semibold);
            let l = [s[0] + 22.0, top[1] - 14.0, s[0] + 22.0 + tw + 20.0, top[1] + 14.0];
            p.card(l, 14.0, p.pal.surface_solid);
            p.text(&name, l[0] + 10.0, top[1] + 5.0, 14.0, Weight::Semibold, p.pal.text);
        }
        p.alpha = 1.0;
    }

    /// The compass, while the map's turned, and following.
    fn paint_map_buttons(&mut self, p: &mut Painter, w: &World) {
        let x = w.viewport[0] - MARGIN - 48.0;
        let mut y = MARGIN;
        let turned = (w.bearing.rem_euclid(std::f64::consts::TAU)).min(std::f64::consts::TAU - w.bearing.rem_euclid(std::f64::consts::TAU)) > 0.02;
        if turned {
            let b = [x, y, x + 48.0, y + 48.0];
            p.card(b, 24.0, if self.hover == Some(Id::North) { p.pal.hover } else { p.pal.surface });
            // A needle, north red, turned as north is on screen.
            let c = [x + 24.0, y + 24.0];
            let a = w.bearing as f32;
            p.needle(c, 34.0, a, false, p.pal.needle_south);
            p.needle(c, 34.0, a, true, p.pal.danger);
            self.regions.push((Id::North, b));
            y += 58.0;
        }
        if w.can_follow && !w.following {
            let b = [x, y, x + 48.0, y + 48.0];
            p.card(b, 24.0, if self.hover == Some(Id::Follow) { p.pal.hover } else { p.pal.surface });
            p.icon(Icon::Locate, [x + 24.0, y + 24.0], 22.0, p.pal.accent);
            self.regions.push((Id::Follow, b));
        }
    }

    /// Over the map, once it's been moved off the area searched: a button
    /// to search where it is now, rather than searching at every nudge.
    fn paint_search_here(&mut self, p: &mut Painter, w: &World, sheet_right: f32, dt: f32) {
        let shown = w.area_moved && self.page == Page::Search && self.context == Context::MapArea && !self.edit.text.trim().is_empty();
        approach(&mut self.search_here, if shown { 1.0 } else { 0.0 }, dt, 0.05);
        if self.search_here < 0.01 {
            return;
        }
        let label = "Search this area";
        let tw = p.measure(label, 15.0, Weight::Semibold);
        // In the middle of the map the sheet leaves, clear of the buttons.
        let (l, r) = (sheet_right + MARGIN, w.viewport[0] - MARGIN - 48.0 - 12.0);
        let bw = tw + 36.0 + 26.0;
        let cx = ((l + r) * 0.5).clamp(l + bw * 0.5, (r - bw * 0.5).max(l + bw * 0.5));
        let a = super::ease(self.search_here);
        let y0 = MARGIN + 4.0 - (1.0 - a) * 12.0;
        let b = [cx - bw * 0.5, y0, cx + bw * 0.5, y0 + 40.0];
        p.alpha = a;
        p.card(b, 20.0, if self.hover == Some(Id::SearchHere) { p.pal.hover } else { p.pal.surface });
        p.icon(Icon::Search, [b[0] + 26.0, b[1] + 20.0], 18.0, p.pal.accent);
        p.text(label, b[0] + 42.0, b[1] + 25.5, 15.0, Weight::Semibold, p.pal.accent);
        p.alpha = 1.0;
        if shown {
            self.regions.push((Id::SearchHere, b));
        }
    }

    fn paint_toast(&mut self, p: &mut Painter, w: &World) {
        let Some((text, until)) = self.toast.clone() else { return };
        let a = ((until - self.time) / 0.3).clamp(0.0, 1.0) as f32;
        p.alpha = a;
        let tw = p.measure(&text, 15.0, Weight::Medium).min(w.viewport[0] - 80.0);
        let cx = w.viewport[0] * 0.5;
        let y1 = w.viewport[1] - MARGIN - if self.navigating && self.open < 0.5 { TRIP_H + 12.0 } else { 0.0 };
        let r = [cx - tw * 0.5 - 20.0, y1 - 44.0, cx + tw * 0.5 + 20.0, y1];
        p.shadow(r, 22.0, 12.0, 4.0, 0x0F172A40);
        p.rect(r, 22.0, p.pal.toast);
        p.text_fit(&text, r[0] + 20.0, r[1] + 28.0, 15.0, Weight::Medium, p.pal.on_toast, tw + 1.0);
        p.alpha = 1.0;
    }
}

/// A badge's content: an icon, or letters.
/// A filling or charging station's network or operator, where its name
/// doesn't say it, and the most its chargers give: "Electrify America ·
/// up to 350 kW".
fn station(h: &Hit) -> Option<String> {
    let who = h.id("network").or(h.id("operator")).filter(|w| !h.name.contains(w) && !w.contains(&h.name));
    let kw = h
        .ids()
        .filter(|(k, _)| k.starts_with("socket:") && k.ends_with(":output"))
        .filter_map(|(_, v)| {
            let n: f64 = v.trim().split(|c: char| !c.is_ascii_digit() && c != '.').next()?.parse().ok()?;
            Some(if v.to_lowercase().contains("kw") || n < 1000.0 { n } else { n / 1000.0 })
        })
        .fold(None, |m: Option<f64>, k| Some(m.map_or(k, |m| m.max(k))));
    let power = kw.map(|k| format!("up to {k:.0} kW"));
    match (who, power) {
        (Some(w), Some(p)) => Some(format!("{w} · {p}")),
        (Some(w), None) => Some(w.to_owned()),
        (None, p) => p,
    }
}

/// How full the car will be, as "· ⚡54%", its color saying when that's
/// low or short; returns the width drawn.
fn level_text(p: &mut Painter, tank: &Tank, share: f64, x: f32, y: f32, size: f32, plain: u32) -> f32 {
    let color = level_color(p, tank, share, plain);
    let dot = p.text("·", x, y, size, Weight::Medium, plain);
    let ix = x + dot + 4.0 + size * 0.45;
    p.icon(tank.icon(), [ix, y - size * 0.35], size, color);
    let tw = p.text(&tank.share_text(share), ix + size * 0.55, y, size, Weight::Medium, color);
    ix + size * 0.55 + tw - x
}

fn level_color(p: &Painter, tank: &Tank, share: f64, plain: u32) -> u32 {
    match tank.reading(share) {
        Reading::Plenty => plain,
        Reading::Low => p.pal.warn,
        Reading::Short => p.pal.danger,
    }
}

fn badge(p: &mut Painter, icon: Option<Icon>, letters: &str, c: [f32; 2], size: f32) {
    match icon {
        Some(i) => p.icon(i, c, size, p.pal.on_accent),
        None => {
            let s = size * if letters.len() > 1 { 0.5 } else { 0.68 };
            let w = p.measure(letters, s, Weight::Bold);
            p.text(letters, c[0] - w * 0.5, c[1] + s * 0.36, s, Weight::Bold, p.pal.on_accent);
        }
    }
}

/// A name with the words typed in it stronger.
fn highlighted(p: &mut Painter, name: &str, words: &[String], x: f32, y: f32, size: f32, room: f32) {
    let name = p.fit(name, size, Weight::Semibold, room);
    let lower = name.to_lowercase();
    if lower.len() != name.len() || words.is_empty() {
        p.text(&name, x, y, size, Weight::Semibold, p.pal.text);
        return;
    }
    // Marks: where a typed word starts a word of the name.
    let mut strong = vec![false; name.len()];
    for w in words {
        let mut from = 0;
        while let Some(i) = lower[from..].find(w.as_str()) {
            let at = from + i;
            let starts = at == 0 || !lower[..at].chars().last().is_some_and(char::is_alphanumeric);
            if starts {
                strong[at..at + w.len()].iter_mut().for_each(|s| *s = true);
            }
            from = at + w.len().max(1);
            if from >= lower.len() {
                break;
            }
        }
    }
    let mut cx = x;
    let mut start = 0;
    let bytes: Vec<(usize, char)> = name.char_indices().collect();
    for k in 0..=bytes.len() {
        let end = bytes.get(k).map_or(name.len(), |b| b.0);
        let boundary = k == bytes.len() || (k > 0 && strong[end] != strong[bytes[k - 1].0]);
        if boundary && end > start {
            let piece = &name[start..end];
            let s = strong[start];
            cx += p.text(piece, cx, y, size, if s { Weight::Bold } else { Weight::Medium }, if s { p.pal.text } else { p.pal.body });
            start = end;
        }
    }
}

/// Text in lines of at most `width`, at most `max` of them, the last cut
/// with an ellipsis.
fn wrap(p: &mut Painter, text: &str, size: f32, weight: Weight, width: f32, max: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let tried = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
        if p.measure(&tried, size, weight) <= width || line.is_empty() {
            line = tried;
        } else {
            lines.push(std::mem::take(&mut line));
            line = word.to_owned();
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.len() > max {
        let rest = lines[max - 1..].join(" ");
        lines.truncate(max - 1);
        lines.push(p.fit(&rest, size, weight, width));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken() {
        assert_eq!(read_spoken("Navigate to the nearest gas station."), ("gas station".into(), None, true));
        assert_eq!(read_spoken("Find coffee along the way"), ("coffee".into(), Some(Context::Route), false));
        assert_eq!(read_spoken("Take me to 500 East Michigan Avenue, Lansing"), ("500 east michigan avenue lansing".into(), None, true));
        assert_eq!(read_spoken("Is there a rest area nearby?"), ("rest area".into(), Some(Context::Nearby), false));
    }

    /// A plus code typed a pair at a time, and a chigou a group at a time.
    /// Each a cell inside the last; digits alone aren't a plus code, nor
    /// a chigou outside Japan.
    #[test]
    fn codes_as_typed() {
        let area = |c: &[[i32; 2]]| (c[1][0] - c[0][0]) as f64 * (c[1][1] - c[0][1]) as f64;
        let inside = |c: &[[i32; 2]], o: &[[i32; 2]]| c[0][0] >= o[0][0] && c[0][1] >= o[0][1] && c[1][0] <= o[1][0] && c[1][1] <= o[1][1];
        for steps in [&["86MQ", "86MQ2C", "86MQ2C2X", "86MQ2C2X+53"][..], &["1", "1 554", "1 554 652", "1 554 652*22"]] {
            let mut last: Option<Vec<[i32; 2]>> = None;
            for t in steps {
                let c = code_cell(t, true).unwrap_or_else(|| panic!("{t}"));
                if let Some(o) = &last {
                    assert!(inside(&c, o) && area(&c) < area(o), "{t}");
                }
                last = Some(c);
            }
        }
        assert_eq!(code_cell("86", false), None);
        assert_eq!(code_cell("123", false), None);
        assert!(code_cell("123", true).is_some());
        assert_eq!(code_cell("Main", false), None);
    }

    /// A chip searches for its label, which asks for its own category.
    #[test]
    fn chips_ask_for_their_kind() {
        use annaiki_search::{category::asked, text::normalize};
        for (key, label, _) in BROWSE_KINDS.iter().chain(&ROUTE_KINDS) {
            let kinds: Vec<&str> = asked(&normalize(label)).iter().map(|&c| CATEGORIES[c as usize].key).collect();
            assert!(kinds.contains(key), "{label:?} asks for {kinds:?}, not {key}");
        }
    }

    /// On a trip, a rest area in the exit list, clicked and its card backed
    /// out of, then touched with its card up and put away; and the map
    /// beside it touched.
    /// Each press on it puts its card up, offering a stop, and back closes
    /// it; the map's press is the map's.
    #[test]
    fn exit_list_area_opens_its_card() {
        let mut fonts = super::super::font::Fonts::load();
        let mut shell = Shell::with_state(None);
        let project = |_: [i32; 2]| None;
        let trip = Trip { seconds: 3600.0, meters: 100_000.0, destination: "Ann Arbor".into(), stops: Vec::new(), arriving: false, arriving_at: String::new(), waypoints: Vec::new() };
        let world = World {
            viewport: [1200.0, 800.0],
            trip: Some(trip),
            guidance_bottom: 0.0,
            bearing: 0.0,
            following: true,
            can_follow: true,
            conventions: Default::default(),
            project: &project,
            searchable: true,
            time: 0.0,
            occluded: Vec::new(),
            area_moved: false,
            tank: None,
            advice: None,
        };
        let hit = Hit {
            what: What::Place,
            name: "DeWitt Rest Area".into(),
            detail: String::new(),
            point: [-845192850, 428993220],
            access: None,
            score: 1.0,
            number: None,
            category: 0,
            meters: 0.0,
            seconds: None,
            detour: None,
            ahead: Some(9000.0),
            energy: None,
            energy_added: None,
            rank: 0.0,
            address: String::new(),
            town: String::new(),
            hours: String::new(),
            ids: String::new(),
        };
        let row = [880.0, 600.0, 1184.0, 660.0];
        let mut frame = |shell: &mut Shell| {
            shell.set_stops(vec![(row, hit.clone())]);
            let mut p = Painter::new(&mut fonts, world.viewport, 1.0);
            shell.paint(&mut p, &world, 0.016);
        };
        frame(&mut shell);
        let taken = shell.input(&[Input::PointerMove { x: 1000.0, y: 630.0 }, Input::Button { button: 0x110, pressed: true }, Input::Button { button: 0x110, pressed: false }], &[]);
        assert_eq!(taken[1..], [true, true]);
        assert_eq!(shell.page, Page::Place);
        assert_eq!(shell.place.as_ref().map(|h| h.name.as_str()), Some("DeWitt Rest Area"));
        // Back puts it away, as there's no search to go back to.
        shell.back();
        assert_eq!(shell.page, Page::Closed);
        shell.close();
        frame(&mut shell);
        assert!(shell.input(&[Input::TouchDown { id: 3, x: 1000.0, y: 620.0 }, Input::TouchUp { id: 3 }], &[]).iter().all(|&t| t));
        assert_eq!(shell.page, Page::Place);
        shell.close();
        frame(&mut shell);
        assert_eq!(shell.input(&[Input::TouchDown { id: 4, x: 700.0, y: 620.0 }], &[]), [false]);
    }
}
