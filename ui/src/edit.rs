//! What a text field does to its text, free of any window: selection, words, undo, masking.
//! [`crate::input`] draws it and feeds it keys. Offsets are bytes, on grapheme boundaries.

use gpui::SharedString;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Undo steps kept per field.
const UNDO_MAX: usize = 200;

/// What an edit is, which decides whether it joins the undo step before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A typed character: a word is one step.
    Type,
    /// Backspace or Delete: a run of them is one step.
    Delete,
    /// Text an input method is still composing: one step with its [`Kind::Commit`].
    Compose,
    /// The input method's final text.
    Commit,
    /// Paste, cut, clear, a deleted word: a step of its own.
    Other,
}

#[derive(Clone)]
struct Snapshot {
    text: SharedString,
    selection: Range<usize>,
    reversed: bool,
}

/// One line of text, its selection and its history.
pub struct Line {
    text: SharedString,
    selection: Range<usize>,
    reversed: bool,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last: Option<Kind>,
    /// Off for passwords: no old copies kept, none brought back.
    pub history: bool,
}

impl Line {
    /// `text`, all of it selected.
    pub fn new(text: SharedString) -> Line {
        let selection = 0..text.len();
        Line { text, selection, reversed: false, undo: Vec::new(), redo: Vec::new(), last: None, history: true }
    }

    pub fn text(&self) -> &SharedString {
        &self.text
    }

    pub fn selection(&self) -> Range<usize> {
        self.selection.clone()
    }

    pub fn reversed(&self) -> bool {
        self.reversed
    }

    pub fn selected(&self) -> &str {
        &self.text[self.selection.clone()]
    }

    /// The end of the selection that moves.
    pub fn caret(&self) -> usize {
        if self.reversed { self.selection.start } else { self.selection.end }
    }

    /// Different text altogether (not an edit): the caret at its end, the history gone.
    pub fn reset(&mut self, text: SharedString) {
        let end = text.len();
        self.text = text;
        self.undo.clear();
        self.redo.clear();
        self.select(end..end, false);
    }

    /// Selects `range`, clamped to the text and to whole characters.
    pub fn select(&mut self, range: Range<usize>, reversed: bool) {
        let end = floor(&self.text, range.end);
        self.selection = floor(&self.text, range.start).min(end)..end;
        self.reversed = reversed && !self.selection.is_empty();
        self.last = None;
    }

    /// Moves the caret to `to`, dropping the selection.
    pub fn move_to(&mut self, to: usize) {
        self.select(to..to, false);
    }

    /// Moves the caret to `to`, the selection's other end staying.
    pub fn extend_to(&mut self, to: usize) {
        let anchor = if self.reversed { self.selection.end } else { self.selection.start };
        self.select(anchor.min(to)..anchor.max(to), to < anchor);
    }

    /// Puts `new` in place of `range`, the caret after it.
    pub fn replace(&mut self, range: Range<usize>, new: &str, kind: Kind) {
        let end = floor(&self.text, range.end);
        let range = floor(&self.text, range.start).min(end)..end;
        if range.is_empty() && new.is_empty() {
            return;
        }
        let joins = match (kind, self.last) {
            (Kind::Type, Some(Kind::Type)) => {
                // A new word starts a new step.
                let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
                !space(self.text[..range.start].chars().next_back()) || space(new.chars().next())
            }
            (Kind::Delete, Some(Kind::Delete)) => true,
            (Kind::Compose | Kind::Commit, Some(Kind::Compose)) => true,
            _ => false,
        };
        if self.history && !joins {
            if self.undo.len() == UNDO_MAX {
                self.undo.remove(0);
            }
            self.undo.push(self.snapshot());
        }
        self.redo.clear();
        self.text = [&self.text[..range.start], new, &self.text[range.end..]].concat().into();
        let caret = range.start + new.len();
        self.selection = caret..caret;
        self.reversed = false;
        self.last = Some(kind);
    }

    /// The selection within text being composed: does not end the undo step.
    pub fn select_composing(&mut self, range: Range<usize>) {
        let last = self.last;
        self.select(range, false);
        self.last = last;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else { return false };
        self.redo.push(self.snapshot());
        self.restore(s);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else { return false };
        self.undo.push(self.snapshot());
        self.restore(s);
        true
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot { text: self.text.clone(), selection: self.selection.clone(), reversed: self.reversed }
    }

    fn restore(&mut self, s: Snapshot) {
        self.text = s.text;
        self.selection = s.selection;
        self.reversed = s.reversed;
        self.last = None;
    }
}

/// `at`, or the start of the character it falls into.
fn floor(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The caret one character to the left.
pub fn prev(text: &str, at: usize) -> usize {
    text.grapheme_indices(true).map(|(i, _)| i).take_while(|&i| i < at).last().unwrap_or(0)
}

/// The caret one character to the right.
pub fn next(text: &str, at: usize) -> usize {
    text.grapheme_indices(true).map(|(i, _)| i).find(|&i| i > at).unwrap_or(text.len())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Other,
}

fn class(grapheme: &str) -> Class {
    match grapheme.chars().next() {
        Some(c) if c.is_whitespace() => Class::Space,
        Some(c) if c.is_alphanumeric() || c == '_' => Class::Word,
        _ => Class::Other,
    }
}

/// Runs of one class: "foo.txt" is "foo", ".", "txt" (so a file name's parts are words).
fn runs(text: &str) -> Vec<(Range<usize>, Class)> {
    let mut out: Vec<(Range<usize>, Class)> = Vec::new();
    for (i, g) in text.grapheme_indices(true) {
        let (end, c) = (i + g.len(), class(g));
        match out.last_mut() {
            Some((r, last)) if *last == c => r.end = end,
            _ => out.push((i..end, c)),
        }
    }
    out
}

/// The start of the word before `at`.
pub fn word_left(text: &str, at: usize) -> usize {
    runs(text).into_iter().rev().find(|(r, c)| *c == Class::Word && r.start < at).map_or(0, |(r, _)| r.start)
}

/// The end of the word after `at`.
pub fn word_right(text: &str, at: usize) -> usize {
    runs(text).into_iter().find(|(r, c)| *c == Class::Word && r.end > at).map_or(text.len(), |(r, _)| r.end)
}

/// The word (or run of spaces, or of signs) the character at `at` belongs to.
pub fn word_at(text: &str, at: usize) -> Range<usize> {
    let runs = runs(text);
    runs.iter().find(|(r, _)| r.contains(&at)).or(runs.last()).map_or(0..0, |(r, _)| r.clone())
}

/// Clipboard text as one line: breaks and tabs become spaces, other control characters go.
pub fn one_line(text: &str) -> String {
    text.trim_end_matches(['\r', '\n'])
        .replace("\r\n", " ")
        .chars()
        .map(|c| if matches!(c, '\n' | '\r' | '\t' | '\u{2028}' | '\u{2029}') { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect()
}

/// What stands for one character of a password.
const DOT: &str = "•";

/// The password as dots, one a character.
pub fn mask(text: &str) -> String {
    DOT.repeat(text.graphemes(true).count())
}

/// Where offset `at` of `text` lies in [`mask`]`(text)`.
pub fn to_mask(text: &str, at: usize) -> usize {
    text.grapheme_indices(true).filter(|(i, _)| *i < at).count() * DOT.len()
}

/// Where offset `at` of [`mask`]`(text)` lies in `text`.
pub fn from_mask(text: &str, at: usize) -> usize {
    text.grapheme_indices(true).nth(at / DOT.len()).map_or(text.len(), |(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &'static str) -> Line {
        let mut l = Line::new(text.into());
        l.move_to(text.len());
        l
    }

    fn type_in(l: &mut Line, s: &str) {
        for c in s.chars() {
            l.replace(l.selection(), &c.to_string(), Kind::Type);
        }
    }

    #[test]
    fn words() {
        let t = "Grüße an foo_bar.txt";
        assert_eq!(word_left(t, t.len()), t.find("txt").unwrap());
        assert_eq!(word_left(t, t.find("txt").unwrap()), t.find("foo").unwrap());
        assert_eq!(word_left(t, 3), 0);
        assert_eq!(word_right(t, 0), "Grüße".len());
        assert_eq!(word_right(t, "Grüße".len()), "Grüße an".len());
        assert_eq!(word_right("a  ", 1), 3);
        assert_eq!(&t[word_at(t, 2)], "Grüße");
        assert_eq!(&t[word_at(t, t.len())], "txt");
        assert_eq!(word_at("", 0), 0..0);
        // a letter with a combining accent is one character of its word
        assert_eq!(word_at("cafe\u{301} x", 0), 0.."cafe\u{301}".len());
    }

    #[test]
    fn characters() {
        let t = "a👩‍🚀ü";
        assert_eq!(next(t, 1), t.len() - 'ü'.len_utf8());
        assert_eq!(prev(t, t.len() - 'ü'.len_utf8()), 1);
        assert_eq!((prev(t, 0), next(t, t.len())), (0, t.len()));
    }

    #[test]
    fn extending_flips_over_the_anchor() {
        let mut l = line("hello");
        l.move_to(2);
        l.extend_to(4);
        assert_eq!((l.selection(), l.caret()), (2..4, 4));
        l.extend_to(1);
        assert_eq!((l.selection(), l.caret()), (1..2, 1));
        l.extend_to(2);
        assert_eq!((l.selection(), l.reversed()), (2..2, false));
    }

    #[test]
    fn selection_stays_on_characters() {
        let mut l = line("ü");
        l.select(1..99, false);
        assert_eq!(l.selection(), 0..2);
    }

    #[test]
    fn typing_undoes_by_word() {
        let mut l = line("");
        type_in(&mut l, "one two");
        assert!(l.undo());
        assert_eq!(l.text().as_ref(), "one ");
        assert!(l.undo());
        assert_eq!(l.text().as_ref(), "");
        assert!(!l.undo());
        assert!(l.redo() && l.redo() && !l.redo());
        assert_eq!(l.text().as_ref(), "one two");
        // a new edit ends redo
        l.undo();
        type_in(&mut l, "x");
        assert!(!l.can_redo());
    }

    #[test]
    fn moving_or_deleting_starts_a_step() {
        let mut l = line("");
        type_in(&mut l, "ab");
        l.move_to(0);
        type_in(&mut l, "c");
        l.undo();
        assert_eq!((l.text().as_ref(), l.selection()), ("ab", 0..0));
        l.move_to(2);
        l.replace(1..2, "", Kind::Delete);
        l.replace(0..1, "", Kind::Delete);
        l.undo();
        assert_eq!(l.text().as_ref(), "ab");
    }

    #[test]
    fn composing_is_one_step() {
        let mut l = line("x");
        l.replace(1..1, "n", Kind::Compose);
        l.select_composing(1..2);
        l.replace(1..2, "ni", Kind::Compose);
        l.replace(1..3, "你", Kind::Commit);
        assert_eq!(l.text().as_ref(), "x你");
        l.undo();
        assert_eq!(l.text().as_ref(), "x");
    }

    #[test]
    fn passwords_keep_no_history() {
        let mut l = line("");
        l.history = false;
        type_in(&mut l, "secret");
        assert!(!l.can_undo());
    }

    #[test]
    fn pasting_is_one_line() {
        assert_eq!(one_line("a\r\nb\tc\u{7}\rd\n\n"), "a b c d");
    }

    #[test]
    fn dots_are_one_a_character() {
        let t = "aüe\u{301}b";
        assert_eq!(mask(t).chars().count(), 4);
        for at in [0, 1, 3, 6, 7] {
            assert_eq!(from_mask(t, to_mask(t, at)), at);
        }
        assert_eq!(to_mask(t, t.len()), mask(t).len());
    }
}
