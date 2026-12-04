//! Help the app gives while typing, drawn in popups by the caret: completions to choose from,
//! a description of what the pointer rests on (hover), and the call being typed with its
//! parameter (signature help). The editor knows nothing of where they come from (a language
//! server, say): it asks with events (`EditorEvent::CompletionAsked` on Ctrl+Space,
//! `EditorEvent::HoverAsked` when the pointer rests on the text), or the app asks itself
//! (`request_completions`, after a character it knows starts them), the app answers with
//! `show_completions`, `show_hover` and `show_signature`, and the editor keeps them in step.
//! Completions answer a request by its id: one answered after a newer request, or after the
//! caret left the word it was asked for, or after an edit elsewhere, is dropped, so an answer
//! that comes late never lands on another word.
//!
//! - **Completions** are filtered by the word before the caret as it's typed (those starting
//!   with it first, then those holding it), chosen with Up, Down, Page Up and Page Down or the
//!   mouse, put in with Enter or Tab (replacing the word, as one step to undo), and closed with
//!   Escape, or when the caret leaves the word.
//! - **Hover** closes when a key is pressed or the pointer moves away.
//! - **Signature help** closes with Escape, or when the caret leaves its line.

use super::{Change, CodeEditor, Pos, Selection, text};
use std::ops::Range;

/// The most completions listed after filtering.
pub const MOST_COMPLETIONS: usize = 100;

/// A completion the app offers (`CodeEditor::show_completions`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Completion {
    /// What's listed.
    pub label: String,
    /// What sort of thing it is ("function", "variable"), shown beside it.
    pub kind: String,
    /// A short description (a type), shown beside it.
    pub detail: String,
    /// More about it, shown under the list while it's chosen.
    pub documentation: String,
    /// What it puts in, in place of the word before the caret (the label when empty).
    pub insert: String,
    /// What the word typed is matched against (the label when empty).
    pub filter: String,
}

impl Completion {
    pub fn new(label: impl Into<String>) -> Completion {
        Completion { label: label.into(), ..Completion::default() }
    }

    fn key(&self) -> String {
        if self.filter.is_empty() { &self.label } else { &self.filter }.to_lowercase()
    }
}

/// The call being typed, as signature help shows it (`CodeEditor::show_signature`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Signature {
    /// The call's whole signature (`fn open(path: &str, mode: Mode)`).
    pub label: String,
    /// The bytes of `label` naming the parameter being typed, drawn in bold.
    pub active: Option<Range<usize>>,
    /// The line it was asked for on.
    pub line: usize,
}

/// A request for completions (`CodeEditor::request_completions`): its id, to answer with, and
/// the place to ask about (the caret's).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct CompletionRequest {
    pub id: u64,
    pub at: Pos,
}

#[derive(Clone, Debug)]
pub(crate) struct Completions {
    items: Vec<Completion>,
    /// Where the word being completed starts, and where it ends (the caret, as typing moves it):
    /// an edit outside them closes the list.
    pub start: Pos,
    pub end: Pos,
    /// The items matching the word, in the order listed.
    pub shown: Vec<usize>,
    pub selected: usize,
    /// The word they were filtered by.
    prefix: String,
}

/// What's shown and asked for.
#[derive(Clone, Debug, Default)]
pub(crate) struct Assist {
    pub completions: Option<Completions>,
    /// The list couldn't be drawn last frame (the caret scrolled out of view): its keys are
    /// the editor's until it's drawn again, so a list no one sees takes no Enter or Tab.
    pub completions_hidden: bool,
    /// Where the list was last drawn: a click on it may take focus from the editor as it's
    /// pressed, and still chooses.
    pub list_rect: Option<crate::geom::Rect>,
    /// The request for completions waiting for its answer: its id, and where its word starts
    /// and ends.
    pub pending: Option<(u64, Pos, Pos)>,
    pub next_request: u64,
    pub hover: Option<(Pos, String)>,
    pub signature: Option<Signature>,
    /// Signature help and hover couldn't be drawn last frame (no room, or their place out of
    /// view): Escape closes them, and is still the editor's, as no one saw them.
    pub signature_hidden: bool,
    pub hover_hidden: bool,
    /// Where the pointer is resting over the text, and since when.
    pub rest: Option<(crate::geom::Vec2, f64)>,
    /// The place in the text under the resting pointer: the text scrolling under it is the
    /// pointer moving on.
    pub rest_at: Option<Pos>,
    /// The place a hover was asked for while the pointer rests there.
    pub hover_asked: Option<Pos>,
    /// The hover request whose answer is wanted: none once the pointer moved on or a key was
    /// pressed.
    pub hover_request: Option<u64>,
    /// Where the hover popup was drawn, which the pointer may move onto without closing it.
    pub hover_rect: Option<crate::geom::Rect>,
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl CodeEditor {
    /// Where the word before `at` starts.
    fn word_start(&self, at: Pos) -> Pos {
        let line = &self.lines[at.line];
        let start = line[..at.ch].char_indices().rev().take_while(|(_, c)| word_char(*c)).last().map_or(at.ch, |(b, _)| b);
        Pos::new(at.line, start)
    }

    /// Asks for completions at the primary caret: the request's id answers it
    /// (`show_completions`), and its place is the one to ask about. A request made since, the
    /// caret leaving the word, or an edit outside it, makes it stale.
    /// A read-only editor takes no completions: its request is never answered.
    pub fn request_completions(&mut self) -> CompletionRequest {
        let head = self.primary_selection().head;
        self.assist.next_request += 1;
        let id = self.assist.next_request;
        self.assist.pending = (!self.read_only).then(|| (id, self.word_start(head), head));
        CompletionRequest { id, at: head }
    }

    /// Lists `items`, the answer to request `id`, by the primary caret, filtered by the word
    /// before it. False, showing nothing, when the request is stale (see `request_completions`),
    /// or nothing matches, or there are several carets or a selection.
    pub fn show_completions(&mut self, id: u64, items: Vec<Completion>) -> bool {
        self.keep_assist();
        let Some((pending, start, end)) = self.assist.pending else { return false };
        if pending != id || self.read_only {
            return false;
        }
        self.assist.pending = None;
        self.assist.completions_hidden = false;
        self.assist.completions = Some(Completions { items, start, end, shown: Vec::new(), selected: 0, prefix: String::from("\u{0}") });
        self.keep_assist();
        self.assist.completions.is_some()
    }

    /// Edits were made (`changes`, landing at `finals`): places shown move with them, and a
    /// request or list whose word an edit reached outside of goes stale or closes.
    pub(crate) fn assist_edited(&mut self, changes: &[Change], finals: &[(Pos, Pos)]) {
        // (Typing in the word, between its start and the caret, keeps it; an edit anywhere else,
        // later on the line too, makes what was asked about stale)
        let within = |start: Pos, end: Pos| changes.iter().all(|c| c.from.line == start.line && c.to.line == start.line && c.from.ch >= start.ch && c.to.ch <= end.ch && !c.text.contains('\n'));
        // (The start stays where it is: one put in at the start, the word's first letter typed,
        // is in the word. The end moves with what's typed at it)
        let moved = |end: Pos| text::map_through(changes, finals, end);
        self.assist.pending = self.assist.pending.filter(|&(_, start, end)| within(start, end)).map(|(id, start, end)| (id, start, moved(end)));
        if self.assist.completions.as_ref().is_some_and(|c| !within(c.start, c.end)) {
            self.assist.completions = None;
        }
        if let Some(c) = &mut self.assist.completions {
            c.end = moved(c.end);
        }
        // Hover goes, asked for or shown: the text it's about may have changed (2026-12-03: a
        // late answer described what was there before). The pointer rests afresh
        self.close_hover();
        self.assist.hover_asked = None;
        self.assist.rest = None;
        if let Some(s) = &mut self.assist.signature {
            s.line = text::map_through(changes, finals, Pos::new(s.line, 0)).line;
        }
    }

    /// The word being completed, from `start` to the primary caret, when the caret is still in
    /// it: between `start` and `end`, where it was asked at as typing has moved it (2026-12-03:
    /// only the start was checked, so a caret moved on to the rest of a longer word kept it,
    /// and a completion replaced text past where it was asked).
    fn word_typed(&self, start: Pos, end: Pos) -> Option<&str> {
        let s = self.primary_selection();
        if self.sels.len() != 1 || !s.is_empty() || s.head.line != start.line || s.head.ch < start.ch || s.head > end {
            return None;
        }
        self.lines.get(start.line)?.get(start.ch..s.head.ch).filter(|w| w.chars().all(word_char))
    }

    /// The completions listed, in order, and which is chosen.
    pub fn completions(&self) -> Option<(Vec<&Completion>, usize)> {
        let c = self.assist.completions.as_ref()?;
        Some((c.shown.iter().map(|&i| &c.items[i]).collect(), c.selected))
    }

    /// Closes the list, and drops a request waiting for its answer, so the answer opens
    /// nothing when it comes.
    pub fn close_completions(&mut self) {
        self.assist.completions = None;
        self.assist.pending = None;
    }

    /// Puts in the completion chosen in place of the word before the caret, as one step to
    /// undo, and closes the list. False when none is listed, or the caret left its word.
    pub fn accept_completion(&mut self, now: f64) -> bool {
        // (Filtered by the word as it is now: typed into since the last frame, the one chosen
        // then may no longer match it, 2026-12-03)
        self.keep_assist();
        let Some(c) = self.assist.completions.take() else { return false };
        if self.read_only || self.word_typed(c.start, c.end).is_none() {
            return false;
        }
        let Some(item) = c.shown.get(c.selected).map(|&i| &c.items[i]) else { return false };
        let text = if item.insert.is_empty() { item.label.clone() } else { item.insert.clone() };
        // Its line breaks as the text will have them, so the caret is counted after what's
        // really put in (2026-12-03: counted before, a bare CR left it on the wrong line)
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let head = self.primary_selection().head;
        let change = Change::new(c.start, head, text);
        let end = text::final_ranges(std::slice::from_ref(&change))[0].1;
        // (The word may already be the completion: then nothing changes, and the caret still
        // goes after it)
        if !self.apply_edit(vec![change], vec![Selection::caret(end)], now) {
            self.set_selections(vec![Selection::caret(end)], None, true);
        }
        // (A request still waiting would open the list again over the word just completed)
        self.assist.pending = None;
        true
    }

    /// Asks to describe the place `at`: the request's id answers it (`show_hover`). Asking
    /// again, the pointer moving on, or a key, makes it stale. The editor asks itself when the
    /// pointer rests on the text (`EditorEvent::HoverAsked`).
    pub fn request_hover(&mut self, at: Pos) -> u64 {
        self.assist.next_request += 1;
        let id = self.assist.next_request;
        self.assist.hover_request = Some(id);
        self.assist.hover_asked = Some(at);
        id
    }

    /// Shows `text` about the place `at`, the answer to hover request `id`, until a key is
    /// pressed or the pointer moves away. False, showing nothing, when the request is stale or
    /// the text empty.
    pub fn show_hover(&mut self, id: u64, at: Pos, text: impl Into<String>) -> bool {
        let text = text.into();
        if self.assist.hover_request != Some(id) || text.trim().is_empty() {
            return false;
        }
        self.assist.hover = Some((self.clip(at), text));
        true
    }

    /// What hover shows, and the place it's about.
    pub fn hover(&self) -> Option<(Pos, &str)> {
        self.assist.hover.as_ref().map(|(at, text)| (*at, text.as_str()))
    }

    pub fn close_hover(&mut self) {
        self.assist.hover = None;
        self.assist.hover_request = None;
    }

    /// Shows the call being typed above the primary caret's line, with the parameter `active`
    /// (bytes of `label`) in bold, until Escape or the caret leaves the line.
    pub fn show_signature(&mut self, label: impl Into<String>, active: Option<Range<usize>>) {
        let label = label.into();
        let active = active.filter(|r| r.start < r.end && r.end <= label.len() && label.is_char_boundary(r.start) && label.is_char_boundary(r.end));
        let line = self.primary_selection().head.line;
        self.assist.signature = (!label.is_empty()).then_some(Signature { label, active, line });
    }

    pub fn signature(&self) -> Option<&Signature> {
        self.assist.signature.as_ref()
    }

    pub fn close_signature(&mut self) {
        self.assist.signature = None;
    }

    /// Keeps what's shown in step with the carets: the completions filtered by the word typed
    /// (closed once the caret leaves it), and signature help closed once the caret leaves its
    /// line.
    /// The selections moved: a request or list whose word the caret left goes stale or closes
    /// now, not at the next frame, so the caret moved away and back meanwhile doesn't keep it
    /// (2026-12-03).
    pub(crate) fn assist_selection_moved(&mut self) {
        if self.assist.pending.is_some_and(|(_, start, end)| self.word_typed(start, end).is_none()) {
            self.assist.pending = None;
        }
        if self.assist.completions.as_ref().is_some_and(|c| self.word_typed(c.start, c.end).is_none()) {
            self.assist.completions = None;
        }
    }

    pub(crate) fn keep_assist(&mut self) {
        // (A read-only editor takes none: Tab moves focus on, 2026-12-03: one made read-only
        // with a list open kept it)
        if self.read_only {
            self.close_completions();
        }
        let head = self.primary_selection().head;
        let single = self.sels.len() == 1 && self.primary_selection().is_empty();
        if self.assist.signature.as_ref().is_some_and(|s| s.line != head.line || !single) {
            self.assist.signature = None;
        }
        if self.assist.pending.is_some_and(|(_, start, end)| self.word_typed(start, end).is_none()) {
            self.assist.pending = None;
        }
        let Some(mut c) = self.assist.completions.take() else { return };
        // (Closed once the caret left the word, or the word isn't one any more)
        let Some(prefix) = self.word_typed(c.start, c.end).map(str::to_lowercase) else { return };
        if prefix != c.prefix {
            let keys: Vec<String> = c.items.iter().map(Completion::key).collect();
            let starting = (0..c.items.len()).filter(|&i| keys[i].starts_with(&prefix));
            let holding = (0..c.items.len()).filter(|&i| !keys[i].starts_with(&prefix) && keys[i].contains(&prefix));
            c.shown = starting.chain(holding).take(MOST_COMPLETIONS).collect();
            c.selected = 0;
            c.prefix = prefix;
        }
        if !c.shown.is_empty() {
            c.selected = c.selected.min(c.shown.len() - 1);
            self.assist.completions = Some(c);
        }
    }

    /// A key while a popup is open: Some(used) when it was the popup's.
    pub(crate) fn assist_key(&mut self, k: crate::input::Key, cmd: bool, shift: bool, alt: bool, now: f64) -> Option<bool> {
        use crate::input::Key;
        // (In step with the carets and the text first: a list whose word was left, or filtered
        // to nothing, takes no key, 2026-12-03)
        self.keep_assist();
        let shown = !self.assist.completions_hidden;
        if !cmd && !alt && shown && let Some(c) = &mut self.assist.completions {
            let n = c.shown.len().max(1);
            let step = |by: isize| (c.selected as isize + by).rem_euclid(n as isize) as usize;
            let accept = match k {
                Key::Up => {
                    c.selected = step(-1);
                    false
                }
                Key::Down => {
                    c.selected = step(1);
                    false
                }
                Key::PageUp => {
                    c.selected = c.selected.saturating_sub(8);
                    false
                }
                Key::PageDown => {
                    c.selected = (c.selected + 8).min(n - 1);
                    false
                }
                Key::Enter | Key::Tab if !shift => true,
                // (Signature help and hover with it: one Escape closes what's open, 2026-12-03)
                Key::Escape => {
                    self.close_completions();
                    self.assist.signature = None;
                    self.close_hover();
                    false
                }
                _ => return None,
            };
            // (A completion that can't be put in leaves the key the editor's, 2026-12-03: Enter
            // was taken and did nothing)
            if accept && !self.accept_completion(now) {
                return None;
            }
            return Some(true);
        }
        // (Completions asked for and not yet shown are dismissed too: the answer, coming late,
        // would otherwise open the list and take the next Enter, 2026-12-03)
        // (And a list that can't be drawn: scrolled back into view it would take Enter,
        // 2026-12-03)
        // (Signature help or hover never drawn closes, and Escape is still the editor's,
        // 2026-12-03: it took Escape, which then left the selection as it was)
        if k == Key::Escape {
            let a = &self.assist;
            let seen = (a.signature.is_some() && !a.signature_hidden) || (a.hover.is_some() && !a.hover_hidden) || a.pending.is_some() || a.completions.is_some();
            self.assist.signature = None;
            self.close_hover();
            self.close_completions();
            return seen.then_some(true);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Key;

    /// An edit before the word that changes how many bytes come before it (2026-12-03): the
    /// word's start, kept as a byte offset, fell inside a character and slicing the line
    /// panicked.
    #[test]
    fn an_edit_before_the_word_being_completed_moves_where_it_starts() {
        let mut e = CodeEditor::new("x ab");
        e.set_selections(vec![Selection::caret(Pos::new(0, 4))], None, false);
        let r = e.request_completions();
        assert!(e.show_completions(r.id, items(&["abc"])));
        // "x " (two bytes) becomes "€" (three): typed elsewhere, so the list closes, unharmed
        e.apply_edit(vec![Change::new(Pos::new(0, 0), Pos::new(0, 2), "€")], vec![Selection::caret(Pos::new(0, 5))], 0.0);
        e.keep_assist();
        assert!(e.completions().is_none());
        assert!(!e.accept_completion(1.0));
        // Typed within the word, it stays, its start where it is
        let r = e.request_completions();
        assert!(e.show_completions(r.id, items(&["abc"])));
        e.type_text("c", 2.0);
        e.keep_assist();
        assert_eq!(listed(&e), vec!["abc"]);
        assert!(e.accept_completion(3.0));
        assert_eq!(e.text(), "€abc");
    }

    /// The first letter typed after the list opened (2026-12-03) went before the word's start,
    /// which moved past it: the completion went in after it (`pprint`).
    #[test]
    fn the_first_letter_typed_after_the_list_opens_is_in_the_word() {
        let mut e = CodeEditor::new("x ");
        e.set_selections(vec![Selection::caret(Pos::new(0, 2))], None, false);
        let r = e.request_completions();
        assert!(e.show_completions(r.id, items(&["print", "max"])));
        e.type_text("p", 0.0);
        e.keep_assist();
        assert_eq!(listed(&e), vec!["print"]);
        assert!(e.accept_completion(1.0));
        assert_eq!(e.text(), "x print");
    }

    /// New text reset the request ids (2026-12-03): an answer for the text before could fit a
    /// request for the new text. And an answer about where the pointer was before could show
    /// where it rests now.
    #[test]
    fn answers_for_text_replaced_or_a_place_left_are_dropped() {
        let mut e = CodeEditor::new("ab");
        e.set_selections(vec![Selection::caret(Pos::new(0, 2))], None, false);
        let old = e.request_completions();
        e.set_text("cd");
        e.set_selections(vec![Selection::caret(Pos::new(0, 2))], None, false);
        let new = e.request_completions();
        assert_ne!(old.id, new.id);
        assert!(!e.show_completions(old.id, items(&["abc"])));
        let a = e.request_hover(Pos::new(0, 0));
        let b = e.request_hover(Pos::new(0, 1));
        assert!(!e.show_hover(a, Pos::new(0, 0), "about a"));
        assert!(e.show_hover(b, Pos::new(0, 1), "about b"));
        assert_eq!(e.assist_key(Key::Escape, false, false, false, 0.0), Some(true));
        assert!(!e.show_hover(b, Pos::new(0, 1), "about b"), "dismissed");
    }

    /// An edit later on the line (2026-12-03) left the request and list as they were, though what
    /// they were asked about changed. And a read-only editor took completions, and Tab with them.
    #[test]
    fn an_edit_past_the_word_makes_it_stale_and_a_read_only_editor_takes_none() {
        let mut e = CodeEditor::new("pri + old");
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        let r = e.request_completions();
        e.apply_edit(vec![Change::new(Pos::new(0, 6), Pos::new(0, 9), "new")], vec![Selection::caret(Pos::new(0, 3))], 0.0);
        assert!(!e.show_completions(r.id, items(&["print"])));
        let r = e.request_completions();
        assert!(e.show_completions(r.id, items(&["print"])));
        e.apply_edit(vec![Change::new(Pos::new(0, 6), Pos::new(0, 9), "old")], vec![Selection::caret(Pos::new(0, 3))], 1.0);
        assert!(e.completions().is_none());
        // Typing at the caret keeps it
        let r = e.request_completions();
        assert!(e.show_completions(r.id, items(&["print"])));
        e.type_text("n", 2.0);
        e.keep_assist();
        assert_eq!(listed(&e), vec!["print"]);
        // Read-only
        let mut e = CodeEditor::new("pri");
        e.read_only = true;
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        let r = e.request_completions();
        assert!(!e.show_completions(r.id, items(&["print"])));
        assert_eq!(e.assist_key(Key::Tab, false, false, false, 0.0), None, "Tab is the editor's own");
        assert!(!e.accept_completion(0.0));
    }

    /// An answer coming after the caret moved on (2026-12-03) was put in at the new place.
    #[test]
    fn an_answer_to_a_stale_request_is_dropped() {
        let mut e = CodeEditor::new("pri\nfoo");
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        let old = e.request_completions();
        e.set_selections(vec![Selection::caret(Pos::new(1, 3))], None, false);
        assert!(!e.show_completions(old.id, items(&["print"])), "the caret left the word");
        assert!(e.completions().is_none());
        // A newer request makes an older one stale
        let first = e.request_completions();
        let second = e.request_completions();
        assert!(!e.show_completions(first.id, items(&["foobar"])));
        assert!(e.show_completions(second.id, items(&["foobar"])));
        // An edit on another line makes it stale too
        let r = e.request_completions();
        e.apply_edit(vec![Change::insert(Pos::new(0, 0), "x")], Vec::new(), 0.0);
        assert!(!e.show_completions(r.id, items(&["foobar"])));
    }

    fn items(labels: &[&str]) -> Vec<Completion> {
        labels.iter().map(|l| Completion::new(*l)).collect()
    }

    fn listed(e: &CodeEditor) -> Vec<String> {
        e.completions().map(|(l, _)| l.iter().map(|c| c.label.clone()).collect()).unwrap_or_default()
    }

    #[test]
    fn completions_filter_as_the_word_is_typed_and_one_chosen_replaces_it_as_one_step() {
        let mut e = CodeEditor::new("let x = pri");
        e.set_selections(vec![Selection::caret(Pos::new(0, 11))], None, false);
        let r = e.request_completions();
        assert_eq!(r.at, Pos::new(0, 11));
        assert!(e.show_completions(r.id, items(&["sprint", "print", "println", "format"])));
        assert_eq!(listed(&e), vec!["print", "println", "sprint"], "starting with the word first, then holding it");
        e.type_text("ntl", 0.0);
        e.keep_assist();
        assert_eq!(listed(&e), vec!["println"]);
        e.type_text("x", 1.0);
        e.keep_assist();
        assert!(e.completions().is_none(), "nothing matches");
        e.undo();
        let r = e.request_completions();
        e.show_completions(r.id, items(&["println", "printf"]));
        assert_eq!(e.assist_key(Key::Down, false, false, false, 2.0), Some(true));
        assert_eq!(e.completions().unwrap().1, 0, "round to the first: only one starts with printl");
        assert_eq!(e.assist_key(Key::Enter, false, false, false, 2.0), Some(true));
        assert_eq!(e.text(), "let x = println");
        assert_eq!(e.primary_selection().head, Pos::new(0, 15));
        assert!(e.completions().is_none());
        e.undo();
        assert_eq!(e.text(), "let x = printl", "one step");
    }

    #[test]
    fn the_list_closes_when_the_caret_leaves_the_word_and_escape_closes_each_popup() {
        let mut e = CodeEditor::new("ab cd");
        e.set_selections(vec![Selection::caret(Pos::new(0, 5))], None, false);
        let r = e.request_completions();
        e.show_completions(r.id, items(&["cde"]));
        assert_eq!(listed(&e), vec!["cde"]);
        e.set_selections(vec![Selection::caret(Pos::new(0, 1))], None, false);
        e.keep_assist();
        assert!(e.completions().is_none());
        e.show_signature("fn f(a: u8, b: u8)", Some(12..17));
        let id = e.request_hover(Pos::new(0, 0));
        assert!(e.show_hover(id, Pos::new(0, 0), "a thing"));
        assert_eq!(e.signature().unwrap().active, Some(12..17));
        assert_eq!(e.assist_key(Key::Escape, false, false, false, 0.0), Some(true));
        assert!(e.signature().is_none() && e.hover().is_none());
        assert_eq!(e.assist_key(Key::Escape, false, false, false, 0.0), None, "the editor's own Escape then");
        e.show_signature("fn f()", Some(3..99));
        assert_eq!(e.signature().unwrap().active, None, "a range outside it is left out");
        e.type_text("\n", 1.0);
        e.keep_assist();
        assert!(e.signature().is_none(), "the caret left its line");
    }

    /// Escape while completions are asked for and not yet shown, or closing the list, drops
    /// the request: its answer coming late opens nothing, and Enter and Tab stay the editor's
    /// (2026-12-03: the late answer opened the list, which took the next Enter).
    #[test]
    fn completions_dismissed_while_asked_for_never_open_when_the_answer_comes() {
        let mut e = CodeEditor::new("pri");
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        let r = e.request_completions();
        assert_eq!(e.assist_key(Key::Escape, false, false, false, 0.0), Some(true), "Escape is the request's");
        assert!(!e.show_completions(r.id, items(&["print"])), "dropped");
        assert!(e.completions().is_none());
        assert_eq!(e.assist_key(Key::Enter, false, false, false, 0.0), None, "Enter is the editor's");
        // Closed by the app while asked for: the same
        let r = e.request_completions();
        e.close_completions();
        assert!(!e.show_completions(r.id, items(&["print"])));
        // Closed with Escape while a list shows and a newer request waits
        let r = e.request_completions();
        e.show_completions(r.id, items(&["print"]));
        let newer = e.request_completions();
        assert_eq!(e.assist_key(Key::Escape, false, false, false, 0.0), Some(true));
        assert!(!e.show_completions(newer.id, items(&["print"])));
    }

    /// A completion putting in CR or CRLF line breaks leaves the caret after what it put in,
    /// counted in the text as it is once the breaks are LF (2026-12-03: counted before, a
    /// bare CR left it on the wrong line, or in the text after the word).
    #[test]
    fn a_completion_with_cr_line_breaks_leaves_the_caret_after_it() {
        for (insert, text, caret) in [("print\r", "print\nsuffix", Pos::new(1, 0)), ("a\r\nbc", "a\nbcsuffix", Pos::new(1, 2)), ("one\rtwo\r\n", "one\ntwo\nsuffix", Pos::new(2, 0))] {
            let mut e = CodeEditor::new("prsuffix");
            e.set_selections(vec![Selection::caret(Pos::new(0, 2))], None, false);
            let r = e.request_completions();
            assert!(e.show_completions(r.id, vec![Completion { insert: insert.into(), ..Completion::new("print") }]));
            assert!(e.accept_completion(0.0));
            assert_eq!(e.text(), text, "{insert:?}");
            assert_eq!(e.primary_selection(), Selection::caret(caret), "{insert:?}");
        }
    }

    /// An edit makes a hover asked for stale and closes one shown: the text it's about may
    /// have changed (2026-12-03: a late answer described what was there before).
    #[test]
    fn an_edit_drops_hover_asked_for_or_shown() {
        let mut e = CodeEditor::new("fn main() {}");
        let id = e.request_hover(Pos::new(0, 4));
        e.apply_edit(vec![Change::insert(Pos::new(0, 0), "pub ")], Vec::new(), 0.0);
        assert!(!e.show_hover(id, Pos::new(0, 8), "fn main()"), "asked before the edit");
        let id = e.request_hover(Pos::new(0, 8));
        assert!(e.show_hover(id, Pos::new(0, 8), "fn main()"));
        e.apply_edit(vec![Change::insert(Pos::new(0, 12), " ")], Vec::new(), 1.0);
        assert!(e.hover().is_none(), "closed by the edit");
    }

    /// The caret leaving the word asked about makes the request stale at once, even when it
    /// comes back before the answer (2026-12-03: only where it was at the next frame counted).
    #[test]
    fn a_caret_leaving_the_word_and_coming_back_makes_the_request_stale() {
        let mut e = CodeEditor::new("pri\nother");
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        let r = e.request_completions();
        e.set_selections(vec![Selection::caret(Pos::new(1, 2))], None, false);
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        assert!(!e.show_completions(r.id, items(&["print"])), "stale");
        // A list shown closes the same way
        let r = e.request_completions();
        assert!(e.show_completions(r.id, items(&["print"])));
        e.set_selections(vec![Selection::caret(Pos::new(1, 2))], None, false);
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        assert!(e.completions().is_none(), "closed");
        // Moving within the word keeps it
        let r = e.request_completions();
        e.set_selections(vec![Selection::caret(Pos::new(0, 2))], None, false);
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        assert!(e.show_completions(r.id, items(&["print"])));
    }

    /// Accepting puts in what matches the word as it is now, and drops any request still
    /// waiting (2026-12-03: `print` went in for `prix` typed since, and a late answer reopened
    /// the list, taking the next Enter).
    #[test]
    fn accepting_a_completion_uses_the_word_as_it_is_now_and_drops_requests_waiting() {
        let mut e = CodeEditor::new("pri");
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        let r = e.request_completions();
        assert!(e.show_completions(r.id, items(&["print", "prix_rate"])));
        e.type_text("x", 0.0);
        assert!(e.accept_completion(1.0));
        assert_eq!(e.text(), "prix_rate", "the one matching prix");
        // Nothing matching any more: nothing put in
        let mut e = CodeEditor::new("pri");
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        let r = e.request_completions();
        e.show_completions(r.id, items(&["print"]));
        e.type_text("z", 0.0);
        assert!(!e.accept_completion(1.0));
        assert_eq!(e.text(), "priz");
        // A request made while the list showed is dropped when one is accepted
        let r = e.request_completions();
        e.show_completions(r.id, items(&["prize"]));
        let late = e.request_completions();
        assert!(e.accept_completion(2.0));
        assert!(!e.show_completions(late.id, items(&["prize"])), "the late answer opens nothing");
    }

    /// Escape closes the list while it can't be drawn too: scrolled back into view, the list
    /// dismissed doesn't come back to take Enter (2026-12-03: only a list drawn heard it).
    #[test]
    fn escape_closes_a_list_that_cant_be_drawn() {
        let mut e = CodeEditor::new("pri");
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        let r = e.request_completions();
        assert!(e.show_completions(r.id, items(&["print"])));
        e.assist.completions_hidden = true;
        assert_eq!(e.assist_key(Key::Escape, false, false, false, 0.0), Some(true));
        e.assist.completions_hidden = false;
        assert!(e.completions().is_none(), "closed");
        assert_eq!(e.assist_key(Key::Enter, false, false, false, 0.0), None, "Enter is the editor's");
    }

    /// Escape with the list and signature help both open closes both: signature help doesn't
    /// come back as the list goes (2026-12-03: the list took Escape alone).
    #[test]
    fn escape_closes_signature_help_with_the_list() {
        let mut e = CodeEditor::new("f(pri");
        e.set_selections(vec![Selection::caret(Pos::new(0, 5))], None, false);
        e.show_signature("fn f(a: u8)", Some(5..10));
        let r = e.request_completions();
        assert!(e.show_completions(r.id, items(&["print"])));
        assert_eq!(e.assist_key(Key::Escape, false, false, false, 0.0), Some(true));
        assert!(e.completions().is_none() && e.signature().is_none(), "both closed");
    }

    /// A request or list holds only while the caret is between where its word starts and
    /// where typing has taken it: moved on past that, to the rest of a longer word, it's stale,
    /// so a completion never replaces text past the caret it was asked at (2026-12-03: only
    /// the start was checked).
    #[test]
    fn completions_hold_only_while_the_caret_is_within_the_word_asked_about() {
        let mut e = CodeEditor::new("private");
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        let r = e.request_completions();
        e.set_selections(vec![Selection::caret(Pos::new(0, 7))], None, false);
        assert!(!e.show_completions(r.id, items(&["privateer"])), "the caret went past where it was asked");
        // A list shown closes the same way, and accepts nothing
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        let r = e.request_completions();
        assert!(e.show_completions(r.id, items(&["privateer", "print"])));
        e.set_selections(vec![Selection::caret(Pos::new(0, 7))], None, false);
        assert!(e.completions().is_none());
        assert!(!e.accept_completion(0.0));
        assert_eq!(e.text(), "private");
        // Typing at the caret takes the end on with it
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        let r = e.request_completions();
        e.type_text("v", 1.0);
        assert!(e.show_completions(r.id, items(&["privvy"])), "typed on: still the word asked about");
        // Back within it is fine
        e.set_selections(vec![Selection::caret(Pos::new(0, 2))], None, false);
        assert!(e.completions().is_some());
    }

    /// Any key closes hover, also one the editor leaves to the app (a shortcut of its own), and
    /// an answer asked for before it opens nothing (2026-12-03: only keys the editor used did).
    #[test]
    fn a_key_the_editor_leaves_to_the_app_closes_hover_too() {
        use crate::input::{InputEvent, Modifiers};
        let mut e = CodeEditor::new("fn main() {}");
        let id = e.request_hover(Pos::new(0, 4));
        assert!(e.show_hover(id, Pos::new(0, 4), "fn main()"));
        let (left, _) = e.take_keys(vec![InputEvent::Key(Key::F5)], Modifiers::NONE, 0.0);
        assert_eq!(left, vec![InputEvent::Key(Key::F5)], "the app's key, still");
        assert!(e.hover().is_none(), "closed");
        let late = e.request_hover(Pos::new(0, 4));
        e.take_keys(vec![InputEvent::Key(Key::F5)], Modifiers::NONE, 1.0);
        assert!(!e.show_hover(late, Pos::new(0, 4), "fn main()"), "asked before the key");
    }

    /// Backspace in the word keeps the list and a request waiting: the caret where the edit
    /// leaves it is what's checked, not where it was before (2026-12-03: the old caret, still a
    /// place in the line after the word, was past the word's end, which closed them).
    #[test]
    fn backspace_in_the_word_keeps_the_list_and_requests() {
        use crate::input::{InputEvent, Modifiers};
        let mut e = CodeEditor::new("prin value");
        e.set_selections(vec![Selection::caret(Pos::new(0, 4))], None, false);
        let r = e.request_completions();
        assert!(e.show_completions(r.id, items(&["print"])));
        e.take_keys(vec![InputEvent::Key(Key::Backspace)], Modifiers::NONE, 0.0);
        assert_eq!(e.text(), "pri value");
        assert!(e.completions().is_some(), "pri still matches print");
        let r = e.request_completions();
        e.take_keys(vec![InputEvent::Key(Key::Backspace)], Modifiers::NONE, 1.0);
        assert!(e.show_completions(r.id, items(&["print"])), "the request is still the word's");
    }

    /// A key the list would take, after typing left it nothing to show, is the editor's: Enter
    /// makes a new line (2026-12-03: the list, not yet filtered by what was typed, took Enter
    /// and put in nothing).
    #[test]
    fn enter_after_typing_past_every_completion_is_the_editors() {
        use crate::input::{InputEvent, Modifiers};
        let mut e = CodeEditor::new("pri");
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        let r = e.request_completions();
        assert!(e.show_completions(r.id, items(&["print"])));
        e.take_keys(vec![InputEvent::Text("z".into()), InputEvent::Key(Key::Enter)], Modifiers::NONE, 0.0);
        assert_eq!(e.text(), "priz\n");
    }

    /// An editor made read-only with a list open closes it, as one read-only from the start
    /// never opens one (2026-12-03: it stayed shown until a key).
    #[test]
    fn a_list_closes_when_the_editor_becomes_read_only() {
        let mut e = CodeEditor::new("pri");
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        let r = e.request_completions();
        assert!(e.show_completions(r.id, items(&["print"])));
        e.read_only = true;
        e.keep_assist();
        assert!(e.completions().is_none());
    }

    /// Signature help or hover that couldn't be drawn closes on Escape, and Escape is still the
    /// editor's, as no one saw them (2026-12-03: they took it, and the selection stayed).
    #[test]
    fn escape_is_the_editors_when_signature_help_wasnt_drawn() {
        let mut e = CodeEditor::new("f(a");
        e.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        e.show_signature("fn f(a: u8)", None);
        e.assist.signature_hidden = true;
        let id = e.request_hover(Pos::new(0, 0));
        assert!(e.show_hover(id, Pos::new(0, 0), "f"));
        e.assist.hover_hidden = true;
        assert_eq!(e.assist_key(Key::Escape, false, false, false, 0.0), None);
        assert!(e.signature().is_none() && e.hover().is_none(), "closed");
    }
}
