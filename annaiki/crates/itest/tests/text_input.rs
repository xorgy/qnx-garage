//! The search field as typed into: keys, editing, the clipboard and input
//! methods.

use annaiki::input::Input;
use annaiki::ui::shell::{Id, Page};
use annaiki_itest::*;

fn town() -> Map {
    let mut m = Map::grid(
        100.0,
        "
        a---b---c
        |   |   |
        d---e---f
        ",
    );
    m.way("abc", &[("highway", "secondary"), ("name", "Main Street")]);
    m.way("def", &[("highway", "residential"), ("name", "Michigan Avenue")]);
    m.way("ad", &[("highway", "residential"), ("name", "First Avenue")]);
    m.way("cf", &[("highway", "residential"), ("name", "Third Avenue")]);
    m.point_near('b', 10.0, 15.0, &[("amenity", "cafe"), ("name", "Arbor Coffee")]);
    m.point_near('e', 10.0, 15.0, &[("amenity", "restaurant"), ("name", "東京駅 Ramen")]);
    m
}

/// The search open and focused, empty.
fn field() -> (Fixture, Sim) {
    let f = Fixture::build(&town());
    let mut s = Sim::new(&f, f.map.ll('e'));
    s.type_keys("/");
    (f, s)
}

/// A key with modifiers held.
fn chord(s: &mut Sim, ctrl: bool, shift: bool, alt: bool, key: u32) {
    s.send(Input::Modifiers { ctrl, shift, alt, logo: false });
    s.send(Input::Key { key, pressed: true });
    s.send(Input::Key { key, pressed: false });
    s.send(Input::Modifiers { ctrl: false, shift: false, alt: false, logo: false });
    s.frame();
}

fn caret(s: &Sim) -> usize {
    s.shell().caret().0
}

mod graphemes {
    use super::*;

    /// Backspace after an emoji with a skin tone.
    /// The whole emoji goes in one step.
    #[test]
    fn emoji_with_modifier() {
        let (_f, mut s) = field();
        s.type_keys("ok ");
        s.commit("👍🏽");
        s.key(keys::BACKSPACE);
        assert_eq!(s.shell().query(), "ok ");
    }

    /// Backspace after a letter with a combining accent.
    /// The letter and its accent go together.
    #[test]
    fn combining_mark() {
        let (_f, mut s) = field();
        s.commit("cafe\u{301}");
        s.key(keys::BACKSPACE);
        assert_eq!(s.shell().query(), "caf");
    }

    /// Left over a flag, then Delete.
    /// The caret steps over both of its letters at once, and Delete removes the flag whole.
    #[test]
    fn flag_one_step() {
        let (_f, mut s) = field();
        s.commit("🇨🇦x");
        s.key(keys::LEFT);
        s.key(keys::LEFT);
        assert_eq!(caret(&s), 0);
        s.key(keys::DELETE);
        assert_eq!(s.shell().query(), "x");
    }

    /// Left and Right through accented text.
    /// The caret lands on character boundaries, a step a letter.
    #[test]
    fn arrows_by_grapheme() {
        let (_f, mut s) = field();
        s.commit("é\u{301}ü");
        s.key(keys::LEFT);
        assert_eq!(caret(&s), "é\u{301}".len());
        s.key(keys::LEFT);
        assert_eq!(caret(&s), 0);
        s.key(keys::RIGHT);
        s.key(keys::RIGHT);
        assert_eq!(caret(&s), "é\u{301}ü".len());
    }
}

mod words {
    use super::*;

    /// Ctrl+Backspace after a street name.
    /// The last word goes, the space before it stays.
    #[test]
    fn ctrl_backspace() {
        let (_f, mut s) = field();
        s.type_keys("500 E Michigan");
        chord(&mut s, true, false, false, keys::BACKSPACE);
        assert_eq!(s.shell().query(), "500 E ");
    }

    /// Alt+Backspace, as on a Mac.
    /// Deletes a word, as Ctrl+Backspace does.
    #[test]
    fn alt_backspace() {
        let (_f, mut s) = field();
        s.type_keys("arbor coffee");
        chord(&mut s, false, false, true, keys::BACKSPACE);
        assert_eq!(s.shell().query(), "arbor ");
    }

    /// Ctrl+Left and Ctrl+Right.
    /// The caret jumps to the start of the word before and the end of the word after.
    #[test]
    fn ctrl_arrows() {
        let (_f, mut s) = field();
        s.type_keys("500 E Michigan");
        chord(&mut s, true, false, false, keys::LEFT);
        assert_eq!(caret(&s), 6);
        chord(&mut s, true, false, false, keys::LEFT);
        assert_eq!(caret(&s), 4);
        chord(&mut s, true, false, false, keys::RIGHT);
        assert_eq!(caret(&s), 5);
    }

    /// Ctrl+Delete at the start.
    /// The first word goes.
    #[test]
    fn ctrl_delete() {
        let (_f, mut s) = field();
        s.type_keys("500 E Michigan");
        s.key(keys::HOME);
        chord(&mut s, true, false, false, keys::DELETE);
        assert_eq!(s.shell().query(), " E Michigan");
    }
}

mod selection {
    use super::*;

    /// Shift+Left three times, then typing.
    /// The last three characters are selected and replaced.
    #[test]
    fn shift_arrows_then_type() {
        let (_f, mut s) = field();
        s.type_keys("coffee");
        for _ in 0..3 {
            chord(&mut s, false, true, false, keys::LEFT);
        }
        assert_eq!(s.shell().caret(), (3, 6));
        s.type_keys("l");
        assert_eq!(s.shell().query(), "cofl");
    }

    /// Shift+Home, then Delete.
    /// Everything before the caret is selected and removed.
    #[test]
    fn shift_home() {
        let (_f, mut s) = field();
        s.type_keys("arbor coffee");
        chord(&mut s, true, false, false, keys::LEFT);
        chord(&mut s, false, true, false, keys::HOME);
        assert_eq!(s.shell().caret(), (0, 6));
        s.key(keys::DELETE);
        assert_eq!(s.shell().query(), "coffee");
    }

    /// Ctrl+A, then typing.
    /// All of it is replaced.
    #[test]
    fn select_all() {
        let (_f, mut s) = field();
        s.type_keys("arbor");
        s.ctrl(keys::A);
        assert_eq!(s.shell().caret(), (5, 0));
        s.type_keys("main");
        assert_eq!(s.shell().query(), "main");
    }

    /// Left with a selection.
    /// The selection collapses to its start rather than moving on.
    #[test]
    fn left_collapses() {
        let (_f, mut s) = field();
        s.type_keys("coffee");
        chord(&mut s, false, true, false, keys::LEFT);
        chord(&mut s, false, true, false, keys::LEFT);
        s.key(keys::LEFT);
        assert_eq!(s.shell().caret(), (4, 4));
    }

    /// The field opened again on text left in it.
    /// All of it is selected, so typing replaces it.
    #[test]
    fn reopened_selects_all() {
        let (_f, mut s) = field();
        s.type_keys("arbor");
        s.click_at([1000.0, 700.0]);
        s.key(keys::ESC);
        assert_eq!(s.shell().page(), Page::Closed);
        s.type_keys("/");
        assert_eq!(s.shell().caret(), (5, 0));
        s.type_keys("main");
        assert_eq!(s.shell().query(), "main");
    }
}

mod home_end {
    use super::*;

    /// Home, then typing.
    /// The text goes in at the start.
    #[test]
    fn home_inserts_at_start() {
        let (_f, mut s) = field();
        s.type_keys("Main Street");
        s.key(keys::HOME);
        assert_eq!(caret(&s), 0);
        s.type_keys("12 ");
        assert_eq!(s.shell().query(), "12 Main Street");
    }

    /// End after moving left.
    /// The caret goes back to the end.
    #[test]
    fn end() {
        let (_f, mut s) = field();
        s.type_keys("Main");
        s.key(keys::HOME);
        s.key(keys::END);
        assert_eq!(caret(&s), 4);
        s.type_keys(" St");
        assert_eq!(s.shell().query(), "Main St");
    }

    /// Shift+End from the start.
    /// Everything is selected.
    #[test]
    fn shift_end_selects() {
        let (_f, mut s) = field();
        s.type_keys("Main");
        s.key(keys::HOME);
        chord(&mut s, false, true, false, keys::END);
        assert_eq!(s.shell().caret(), (4, 0));
    }
}

mod paste {
    use super::*;

    /// Ctrl+V in the field.
    /// The clipboard is asked for; nothing's typed yet.
    #[test]
    fn ctrl_v_asks_for_clipboard() {
        let (_f, mut s) = field();
        s.type_keys("x");
        assert!(!s.app.iface.paste);
        s.ctrl(keys::V);
        assert!(s.app.iface.paste);
        assert_eq!(s.shell().query(), "x");
    }

    /// The clipboard's text arriving, with a line break in it.
    /// It's inserted at the caret on one line, and searched for.
    #[test]
    fn inserted_on_one_line() {
        let (_f, mut s) = field();
        s.paste("arbor\ncoffee");
        assert_eq!(s.shell().query(), "arbor coffee");
        s.settle();
        assert_eq!(s.shell().hits().first().map(|h| h.name.as_str()), Some("Arbor Coffee"));
    }

    /// A paste over a selection.
    /// The selection is replaced.
    #[test]
    fn replaces_selection() {
        let (_f, mut s) = field();
        s.type_keys("12 Elm Street");
        s.key(keys::HOME);
        for _ in 0..2 {
            chord(&mut s, false, true, false, keys::RIGHT);
        }
        s.paste("500");
        assert_eq!(s.shell().query(), "500 Elm Street");
        assert_eq!(caret(&s), 3);
    }

    /// The clipboard's text arriving with the search closed.
    /// It goes nowhere.
    #[test]
    fn ignored_when_closed() {
        let f = Fixture::build(&town());
        let mut s = Sim::new(&f, f.map.ll('e'));
        s.paste("hello");
        assert_eq!(s.shell().page(), Page::Closed);
        assert_eq!(s.shell().query(), "");
    }
}

mod composition {
    use super::*;

    /// An input method composing.
    /// What's composed shows in the field, but isn't its text and isn't searched for.
    #[test]
    fn preedit_shown_not_searched() {
        let (_f, mut s) = field();
        s.type_keys("arbor");
        s.settle();
        let hits = s.shell().hits().len();
        s.ime((0, 0), "", Some((" cof", Some((4, 4)))));
        assert_eq!(s.shell().composing(), " cof");
        assert_eq!(s.shell().query(), "arbor");
        assert!(s.sees("arbor cof"), "{:?}", s.lines());
        assert_eq!(s.shell().hits().len(), hits);
    }

    /// A composition committed.
    /// The committed text replaces what was composed and is searched for.
    #[test]
    fn commit_replaces_preedit() {
        let (_f, mut s) = field();
        s.ime((0, 0), "", Some(("arb", None)));
        s.ime((0, 0), "arbor", None);
        assert_eq!(s.shell().query(), "arbor");
        assert_eq!(s.shell().composing(), "");
        s.settle();
        assert_eq!(s.shell().hits().first().map(|h| h.name.as_str()), Some("Arbor Coffee"));
    }

    /// The method deleting around the caret before committing.
    /// The bytes it names go, then its text goes in.
    #[test]
    fn delete_surrounding() {
        let (_f, mut s) = field();
        s.type_keys("cofee");
        s.ime((2, 0), "fee", None);
        assert_eq!(s.shell().query(), "coffee");
        s.key(keys::LEFT);
        s.key(keys::LEFT);
        s.ime((0, 2), "", None);
        assert_eq!(s.shell().query(), "coff");
    }

    /// Backspace, Enter and Escape while composing.
    /// They're the method's: the field, the page and the results stay as they were.
    #[test]
    fn keys_swallowed() {
        let (_f, mut s) = field();
        s.type_keys("arbor");
        s.settle();
        s.ime((0, 0), "", Some(("x", None)));
        s.key(keys::BACKSPACE);
        s.key(keys::ENTER);
        s.key(keys::ESC);
        assert_eq!(s.shell().query(), "arbor");
        assert_eq!(s.shell().page(), Page::Search);
        assert_eq!(s.shell().composing(), "x");
    }

    /// とうきょうえき composed, then converted and committed as 東京駅.
    /// The kana show while composing; the kanji become the text and find the place named with them.
    #[test]
    fn japanese() {
        let (_f, mut s) = field();
        let kana = "とうきょうえき";
        s.ime((0, 0), "", Some((kana, Some((kana.len(), kana.len())))));
        assert!(s.sees(kana));
        assert_eq!(s.shell().query(), "");
        s.ime((0, 0), "", Some(("東京駅", Some((9, 9)))));
        assert!(s.sees("東京駅"));
        s.ime((0, 0), "東京駅", None);
        assert_eq!(s.shell().query(), "東京駅");
        let field = s.app.iface.text_field(1.0).expect("reported to the method");
        assert_eq!(field.text, "東京駅");
        assert_eq!(field.caret, "東京駅".len());
        s.settle();
        assert_eq!(s.shell().hits().first().map(|h| h.name.as_str()), Some("東京駅 Ramen"));
    }
}

mod field_report {
    use super::*;

    /// Text typed into the focused field.
    /// The field is reported with its text, caret and a caret rectangle that moves right as it grows.
    #[test]
    fn reported_while_focused() {
        let (_f, mut s) = field();
        let empty = s.app.iface.text_field(1.0).expect("reported");
        assert_eq!(empty.text, "");
        s.type_keys("main");
        let f = s.app.iface.text_field(1.0).expect("reported");
        assert_eq!((f.text.as_str(), f.caret, f.anchor), ("main", 4, 4));
        assert!(f.cursor[0] > empty.cursor[0]);
        let r = s.shell().region(Id::Field).unwrap();
        assert!(f.cursor[1] >= r[1] && f.cursor[1] + f.cursor[3] <= r[3]);
    }

    /// The field closed, or the keyboard handed to the map.
    /// Nothing is reported, so the input method stands down.
    #[test]
    fn none_when_not_focused() {
        let (_f, mut s) = field();
        s.type_keys("main");
        s.click_at([1000.0, 700.0]);
        assert!(s.app.iface.text_field(1.0).is_none());
        s.click(Id::Field);
        assert!(s.app.iface.text_field(1.0).is_some());
        s.key(keys::ESC);
        s.key(keys::ESC);
        assert!(s.app.iface.text_field(1.0).is_none());
    }

    /// The field at content scale 2.
    /// The caret rectangle is reported in the window's units: twice the interface's.
    #[test]
    fn scaled() {
        let f = Fixture::build(&town());
        let mut s = Sim::with(&f, Options { at: f.map.ll('e'), scale: 2.0, ..Default::default() });
        s.type_keys("/");
        s.type_keys("ab");
        let own = s.shell().text_field().unwrap().cursor;
        let told = s.app.iface.text_field(2.0).unwrap().cursor;
        assert_eq!(told, own.map(|v| v * 2.0));
    }

    /// A click in the text.
    /// The caret goes where the click was.
    #[test]
    fn click_places_caret() {
        let (_f, mut s) = field();
        s.type_keys("arbor coffee");
        let r = s.shell().region(Id::Field).unwrap();
        s.click_at([r[0] + 15.0, (r[1] + r[3]) * 0.5]);
        s.frame();
        assert_eq!(caret(&s), 0);
        let end = s.app.iface.text_field(1.0).unwrap();
        assert!(end.cursor[0] < r[0] + 20.0);
    }
}
