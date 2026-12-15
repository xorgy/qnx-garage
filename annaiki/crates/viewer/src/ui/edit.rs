//! A one-line text field's contents: the text, a selection, and an input
//! method's text being composed (pre-edit) at the cursor, which is shown
//! but not yet the field's. Moves go by grapheme, so an accented letter or
//! a flag is one step.

use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug, Default)]
pub struct LineEdit {
    pub text: String,
    /// The cursor and the selection's other end, bytes.
    pub cursor: usize,
    pub anchor: usize,
    /// What an input method is composing, and its own cursor (bytes in
    /// it), or none.
    pub preedit: String,
    pub preedit_cursor: Option<(usize, usize)>,
}

impl LineEdit {
    pub fn selection(&self) -> (usize, usize) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.preedit.is_empty()
    }

    pub fn set(&mut self, s: &str) {
        self.text = s.to_owned();
        self.cursor = self.text.len();
        self.anchor = self.cursor;
        self.preedit.clear();
        self.preedit_cursor = None;
    }

    /// Put `s` in place of the selection.
    pub fn insert(&mut self, s: &str) {
        let (a, b) = self.selection();
        // One line: what's pasted with breaks in it reads as spaces.
        let s: String = s.chars().map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c }).filter(|c| !c.is_control()).collect();
        self.text.replace_range(a..b, &s);
        self.cursor = a + s.len();
        self.anchor = self.cursor;
    }

    fn prev(&self, from: usize, word: bool) -> usize {
        if word {
            // Back over spaces, then the word before them.
            let mut at = 0;
            for (i, w) in self.text[..from].split_word_bound_indices() {
                if !w.trim().is_empty() {
                    at = i;
                }
            }
            at
        } else {
            self.text[..from].grapheme_indices(true).next_back().map_or(0, |(i, _)| i)
        }
    }

    fn next(&self, from: usize, word: bool) -> usize {
        if word {
            for (i, w) in self.text[from..].split_word_bound_indices() {
                if !w.trim().is_empty() {
                    return from + i + w.len();
                }
            }
            self.text.len()
        } else {
            self.text[from..].graphemes(true).next().map_or(from, |g| from + g.len())
        }
    }

    pub fn backspace(&mut self, word: bool) {
        if self.cursor == self.anchor {
            self.anchor = self.prev(self.cursor, word);
        }
        self.insert("");
    }

    pub fn delete(&mut self, word: bool) {
        if self.cursor == self.anchor {
            self.anchor = self.next(self.cursor, word);
        }
        self.insert("");
    }

    pub fn left(&mut self, select: bool, word: bool) {
        let (a, b) = self.selection();
        self.cursor = if !select && a != b { a } else { self.prev(self.cursor, word) };
        if !select {
            self.anchor = self.cursor;
        }
        let _ = b;
    }

    pub fn right(&mut self, select: bool, word: bool) {
        let (a, b) = self.selection();
        self.cursor = if !select && a != b { b } else { self.next(self.cursor, word) };
        if !select {
            self.anchor = self.cursor;
        }
    }

    pub fn home(&mut self, select: bool) {
        self.cursor = 0;
        if !select {
            self.anchor = 0;
        }
    }

    pub fn end(&mut self, select: bool) {
        self.cursor = self.text.len();
        if !select {
            self.anchor = self.cursor;
        }
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
    }

    /// What an input method sends, in the order its protocol applies it:
    /// remove `before` and `after` bytes around the cursor, insert the text
    /// committed, then show what's still being composed.
    pub fn ime(&mut self, delete: (u32, u32), commit: &str, preedit: Option<(&str, Option<(usize, usize)>)>) {
        if delete != (0, 0) {
            let (a, b) = self.selection();
            let start = a.saturating_sub(delete.0 as usize);
            let end = (b + delete.1 as usize).min(self.text.len());
            if self.text.is_char_boundary(start) && self.text.is_char_boundary(end) {
                self.anchor = start;
                self.cursor = end;
                self.insert("");
            }
        }
        if !commit.is_empty() {
            self.insert(commit);
        }
        match preedit {
            Some((p, c)) => {
                self.preedit = p.to_owned();
                self.preedit_cursor = c;
            }
            None => {
                self.preedit.clear();
                self.preedit_cursor = None;
            }
        }
    }

    /// The text as shown, the pre-edit in it at the cursor: the text, the
    /// pre-edit's range in it, and where the caret is.
    pub fn shown(&self) -> (String, Option<(usize, usize)>, usize) {
        if self.preedit.is_empty() {
            return (self.text.clone(), None, self.cursor);
        }
        let (a, b) = self.selection();
        let mut s = String::with_capacity(self.text.len() + self.preedit.len());
        s.push_str(&self.text[..a]);
        s.push_str(&self.preedit);
        s.push_str(&self.text[b..]);
        let caret = a + self.preedit_cursor.map_or(self.preedit.len(), |c| c.1.min(self.preedit.len()));
        (s, Some((a, a + self.preedit.len())), caret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing() {
        let mut e = LineEdit::default();
        e.insert("500 E Michigan");
        e.backspace(true);
        assert_eq!(e.text, "500 E ");
        e.insert("Mich");
        e.left(false, true);
        assert_eq!(e.cursor, 6);
        e.home(false);
        e.right(true, true);
        assert_eq!(e.selection(), (0, 3));
        e.insert("12");
        assert_eq!(e.text, "12 E Mich");
        // An accented letter is one step back.
        e.end(false);
        e.insert("é");
        e.backspace(false);
        assert_eq!(e.text, "12 E Mich");
        e.select_all();
        e.delete(false);
        assert!(e.is_empty());
    }

    #[test]
    fn composing() {
        let mut e = LineEdit::default();
        e.insert("東京");
        e.ime((0, 0), "", Some(("えき", Some((6, 6)))));
        let (s, range, caret) = e.shown();
        assert_eq!(s, "東京えき");
        assert_eq!(range, Some((6, 12)));
        assert_eq!(caret, 12);
        assert_eq!(e.text, "東京");
        // Committed, replacing what was composed.
        e.ime((0, 0), "駅", None);
        assert_eq!(e.text, "東京駅");
        assert!(e.preedit.is_empty());
        // Surrounding text deleted, as a method correcting itself does.
        e.ime((3, 0), "", None);
        assert_eq!(e.text, "東京");
    }
}
