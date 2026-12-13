//! Text fields: caret, selection, clipboard, undo, word and line moves, input methods (IME),
//! any Unicode text.
//!
//! A field is meant for short text (a name, a message, notes): what it does for a key, a click
//! or an idle frame reads only around the caret, but it lays out its whole text again each time
//! the text changes. A large document belongs in a [`CodeEditor`](super::CodeEditor), which lays
//! out only what's in view.

use super::code_editor::text::{cluster_start, each_char, each_char_back, floor_char};
use super::code_editor::{Count, count};
use crate::access::{AccessAction, Role, TextRow};
use crate::context::{CursorIcon, ImeOutput};
use crate::geom::{Rect, Vec2, vec2};
use crate::input::{Ime, InputEvent, Key, Modifiers};
use crate::paint::{Quad, TextureId, kind};
use crate::text::{FontId, Fonts, Galley, PlacedGlyph};
use crate::ui::{Response, Sense, Ui};

/// The most undo steps a field keeps.
const UNDO_LIMIT: usize = 200;
/// The most bytes of text a field's undo steps keep (what each edit replaced and put in): the
/// oldest steps go first past it.
const UNDO_BYTES: usize = 4 << 20;
/// The most bytes of a field's text given to screen readers: of a longer text, this much around
/// the caret.
const MOST_SPOKEN: usize = 10_000;
/// How often along a text the character a byte is is kept, to go between the two.
const MAP_STRIDE: usize = 1024;

/// What an edit was, for grouping undo steps: typing a word is one step, as is deleting a run
/// of characters with Backspace.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum EditKind {
    Typing,
    Deleting,
    Other,
}

/// Bytes `at..at + old.len()` of the text, `old`, replaced by `new`.
#[derive(Clone, Debug, PartialEq)]
struct Replaced {
    at: usize,
    old: String,
    new: String,
}

/// An undo step: the edits made, in order, and the selection to go back to (before them on the
/// undo list, after them on the redo list).
#[derive(Clone, Debug, PartialEq)]
struct Step {
    edits: Vec<Replaced>,
    cursor: usize,
    anchor: usize,
}

impl Step {
    fn bytes(&self) -> usize {
        self.edits.iter().map(|e| e.old.len() + e.new.len()).sum()
    }
}

/// Where the characters of a text are, for its layout (which counts characters, not bytes): the
/// character at a byte about every `MAP_STRIDE` bytes.
#[derive(Debug, Default)]
struct CharMap {
    /// Every character a byte: a byte is its own character's index.
    ascii: bool,
    marks: Vec<(usize, usize)>,
    len: usize,
}

impl CharMap {
    fn new(text: &str) -> CharMap {
        if text.is_ascii() {
            return CharMap { ascii: true, marks: Vec::new(), len: text.len() };
        }
        let mut marks = Vec::with_capacity(text.len() / MAP_STRIDE + 1);
        let mut next = 0;
        for (i, (b, _)) in text.char_indices().enumerate() {
            if b >= next {
                marks.push((b, i));
                next = b + MAP_STRIDE;
            }
        }
        CharMap { ascii: false, marks, len: text.len() }
    }

    /// The index of the character at byte `b` of `text` (the one this maps).
    fn char_of(&self, text: &str, b: usize) -> usize {
        let b = floor_char(text, b.min(self.len));
        if self.ascii {
            return b;
        }
        let (from, c) = self.marks[self.marks.partition_point(|m| m.0 <= b).saturating_sub(1)];
        c + text[from..b].chars().count()
    }

    /// The byte character `c` of `text` starts at (the text's end past it).
    fn byte_of(&self, text: &str, c: usize) -> usize {
        if self.ascii {
            return c.min(self.len);
        }
        let (from, at) = self.marks[self.marks.partition_point(|m| m.1 <= c).saturating_sub(1)];
        text[from..].char_indices().nth(c - at).map_or(self.len, |(b, _)| from + b)
    }
}

/// A text laid out as a field draws it, with the map between its bytes and characters, and what
/// it was laid out with: kept while the fonts' layouts hold (`Fonts::layout_generation`), so an
/// idle frame or a caret moved lays nothing out.
#[derive(Debug)]
struct Laid {
    galley: Galley,
    map: CharMap,
    generation: u64,
    size: u32,
    wrap: Option<u32>,
}

impl Laid {
    fn new(fonts: &mut Fonts, text: &str, size: f32, wrap: Option<f32>) -> Laid {
        count(Count::FieldLaidOut, 1);
        Laid { galley: fonts.layout(text, FontId::DEFAULT, size, wrap), map: CharMap::new(text), generation: fonts.layout_generation(), size: size.to_bits(), wrap: wrap.map(f32::to_bits) }
    }

    /// Whether this is still good laid out with `size` and `wrap` (of the text it was made
    /// from).
    fn fits(&self, fonts: &Fonts, size: f32, wrap: Option<f32>) -> bool {
        self.generation == fonts.layout_generation() && self.size == size.to_bits() && self.wrap == wrap.map(f32::to_bits)
    }
}

#[derive(Default, Debug)]
struct EditState {
    /// Caret and selection anchor, in bytes, each at a cluster's start.
    cursor: usize,
    anchor: usize,
    /// Horizontal scroll of single-line text, in points.
    scroll: f32,
    /// Vertical scroll of multiline text taller than the field, in points.
    scroll_y: f32,
    /// The caret (char index) and text length the vertical scroll last kept in view: it follows the caret only when
    /// either moves, so the wheel can scroll the text away from it.
    followed: Option<(usize, usize)>,
    had_focus: bool,
    /// The focus generation (`Memory::focus_gen`) as it was last drawn: moved on while it had
    /// focus, focus left it meanwhile, and coming back is focus arriving.
    focus_gen: u64,
    blink_start: f64,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The bytes of text the undo and redo steps hold.
    undo_bytes: usize,
    /// The last edit's kind and where it left the caret: an edit of the same kind there joins
    /// its undo step.
    last_edit: Option<(EditKind, usize)>,
    /// The text as this field last left it: a text that differs was changed by the app, and the
    /// undo history no longer fits it. (Compared each frame; never hashed or copied unless it
    /// changed.)
    known: String,
    /// `known` laid out.
    laid: Option<Laid>,
    /// What's shown while an input method composes laid out: the text composed, and the
    /// selection it's shown over.
    shown: Option<(String, usize, usize, Laid)>,
    /// The x a caret moving up and down keeps to (multiline).
    goal_x: Option<f32>,
    /// Text an input method is composing, not yet typed, and its caret.
    preedit: Option<(String, Option<(usize, usize)>)>,
    /// A press held in the text, followed as the pointer moves.
    drag: Option<FieldDrag>,
    /// Text the app asked to type at the caret (`Ui::insert_in_text_field`), typed when the
    /// field is next drawn.
    insert: Vec<String>,
    /// Text the app asked to type where a point is (`Ui::insert_in_text_field_at`: files
    /// dropped there), typed there when the field is next drawn.
    insert_at: Vec<(String, Vec2)>,
}

/// A press held in a field's text.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FieldDrag {
    /// Where the pointer last put the caret: it's put again only once the pointer reaches
    /// another place, so keys pressed while it's held (typing, Ctrl+A) aren't undone.
    last: usize,
    /// The press that gave focus selected everything: once it drags, it selects from here
    /// instead.
    from: Option<usize>,
    /// The pointer went past the drag threshold from the press: only then does it move the
    /// caret, so a tremor between press and release keeps a click (and a double click) whole.
    dragging: bool,
    /// The field's scroll when pressed (`scroll`, `scroll_y`): the focusing press scrolls to
    /// the end it selects to, and its drag selects from what was under the pointer.
    scroll: (f32, f32),
}

/// The start of the cluster before byte `i` (a caret moving left: past a letter and its marks),
/// reading only around it.
fn prev_boundary(text: &str, i: usize) -> usize {
    super::code_editor::text::prev_boundary(text, floor_char(text, i))
}

/// The start of the cluster after the one at byte `i`.
fn next_boundary(text: &str, i: usize) -> usize {
    super::code_editor::text::next_boundary(text, floor_char(text, i))
}

/// Byte `i`, no further than the text's end, moved back to the start of the cluster it's
/// inside.
fn snap(text: &str, i: usize) -> usize {
    cluster_start(text, floor_char(text, i))
}

/// Byte `i`, no further than the text's end, moved on to the end of the cluster it's inside:
/// where a caret goes when an edit joined what's before it and after it into one (an `e` typed
/// before an accent).
fn snap_forward(text: &str, i: usize) -> usize {
    let i = floor_char(text, i);
    if i >= text.len() || cluster_start(text, i) == i { i } else { next_boundary(text, i) }
}

/// The start of the word before byte `i` (Ctrl+Left): back over spaces and punctuation, then
/// over the word, cluster by cluster, reading only as far as it goes.
fn prev_word_at(text: &str, i: usize) -> usize {
    let (mut k, mut in_word) = (floor_char(text, i), false);
    each_char_back(text, k, |b, c, first| {
        if !first {
            return true;
        }
        let w = is_word(c);
        if in_word && !w {
            return false;
        }
        in_word |= w;
        k = b;
        true
    });
    k
}

/// The end of the word after byte `i` (Ctrl+Right): on over spaces and punctuation, then over
/// the word.
fn next_word_at(text: &str, i: usize) -> usize {
    let i = floor_char(text, i);
    let (mut out, mut in_word) = (text.len(), false);
    each_char(text, cluster_start(text, i), |b, c, first| {
        if !first {
            return true;
        }
        let w = is_word(c);
        if in_word && !w {
            out = b;
            return false;
        }
        in_word |= w;
        true
    });
    out.max(i)
}

/// The word round byte `i` (a double click): its start and end, or the run of spaces or the
/// punctuation mark there, in whole clusters.
fn word_at_byte(text: &str, i: usize) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }
    let kind = |c: char| if is_word(c) { 0 } else if c.is_whitespace() { 1 } else { 2 };
    let at = snap(text, i.min(text.len() - 1));
    let after = next_boundary(text, at);
    let k = kind(text[at..].chars().next().unwrap_or(' '));
    if k == 2 {
        return (at, after);
    }
    let mut a = at;
    each_char_back(text, at, |b, c, first| {
        if !first {
            return true;
        }
        if kind(c) != k {
            return false;
        }
        a = b;
        true
    });
    let mut e = text.len();
    each_char(text, after, |b, c, first| {
        if first && kind(c) != k {
            e = b;
            return false;
        }
        true
    });
    (a, e)
}

pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where each cluster starts (a letter with its accents, an emoji with its modifiers), then the
/// text's end, with each cluster's first character: words are told from spaces and punctuation
/// by that, so a word move never splits a cluster.
fn clusters(text: &str) -> (Vec<usize>, Vec<char>) {
    let chars: Vec<char> = text.chars().collect();
    let starts = crate::text::cluster_starts(&chars);
    let mut bounds: Vec<usize> = (0..chars.len()).filter(|&j| starts[j] == j).collect();
    bounds.push(chars.len());
    (bounds, chars)
}

/// The start of the word before character `i` (Ctrl+Left): back over spaces and punctuation,
/// then over the word.
pub(crate) fn prev_word(text: &str, i: usize) -> usize {
    let (b, chars) = clusters(text);
    // The clusters before `i` are `..k`
    let mut k = b.partition_point(|&s| s < i.min(chars.len()));
    while k > 0 && !is_word(chars[b[k - 1]]) {
        k -= 1;
    }
    while k > 0 && is_word(chars[b[k - 1]]) {
        k -= 1;
    }
    b[k].min(i)
}

/// The end of the word after character `i` (Ctrl+Right): on over spaces and punctuation, then
/// over the word.
pub(crate) fn next_word(text: &str, i: usize) -> usize {
    let (b, chars) = clusters(text);
    let last = b.len() - 1;
    // The cluster holding `i`
    let mut k = b.partition_point(|&s| s <= i).saturating_sub(1);
    while k < last && !is_word(chars[b[k]]) {
        k += 1;
    }
    while k < last && is_word(chars[b[k]]) {
        k += 1;
    }
    b[k].max(i.min(chars.len()))
}

/// The word round character `i` (a double click): its start and end, or the run of spaces or
/// the punctuation mark there, in whole clusters.
pub(crate) fn word_at(text: &str, i: usize) -> (usize, usize) {
    let (b, chars) = clusters(text);
    if chars.is_empty() {
        return (0, 0);
    }
    let last = b.len() - 1;
    let kind = |k: usize| {
        let c = chars[b[k]];
        if is_word(c) { 0 } else if c.is_whitespace() { 1 } else { 2 }
    };
    let at = b.partition_point(|&s| s <= i.min(chars.len() - 1)) - 1;
    let k = kind(at);
    if k == 2 {
        return (b[at], b[at + 1]);
    }
    let (mut a, mut e) = (at, at + 1);
    while a > 0 && kind(a - 1) == k {
        a -= 1;
    }
    while e < last && kind(e) == k {
        e += 1;
    }
    (b[a], b[e])
}

/// The row of `galley` the caret before character `i` is on.
pub(crate) fn row_of(galley: &Galley, i: usize) -> usize {
    galley.rows.iter().rposition(|r| r.char_start <= i).unwrap_or(0)
}

/// The first and last caret places on row `row`: at a wrap, the end stops before the space the
/// line wrapped at, so the caret stays on that row.
pub(crate) fn row_ends(galley: &Galley, row: usize) -> (usize, usize) {
    let r = &galley.rows[row];
    let end = r.char_start + r.x.len() - 1;
    let wrapped = galley.rows.get(row + 1).is_some_and(|n| n.char_start == end);
    (r.char_start, if wrapped && end > r.char_start { end - 1 } else { end })
}

/// How a frame's events are applied to a field.
struct Editing<'a> {
    multiline: bool,
    modifiers: Modifiers,
    /// Lays out text as the field does (for moving by rows).
    layout: &'a mut dyn FnMut(&str) -> Laid,
    /// The text as it is laid out, once a key has needed it since it last changed.
    laid: Option<Laid>,
    /// Rows a page holds (Page Up and Page Down).
    page_rows: usize,
}

impl Editing<'_> {
    /// `text` (as it is now) laid out.
    fn laid(&mut self, text: &str) -> &Laid {
        if self.laid.is_none() {
            self.laid = Some((self.layout)(text));
        }
        self.laid.as_ref().unwrap()
    }
}

/// What applying a frame's events did.
#[derive(Default, Debug, PartialEq)]
struct Applied {
    changed: bool,
    /// Enter in a one-line field, or Escape: editing is done. (A one-line field leaves an
    /// Escape that cancelled nothing of its own for others, such as a dialog to close.)
    finished: bool,
    copied: Option<String>,
    /// Events used (the rest are left for others: Tab moves focus).
    used: Vec<usize>,
    /// A key that moves the caret, selects or edits was used, whether or not anything changed
    /// (Ctrl+A with everything selected): it ends a drag.
    keyed: bool,
}

/// The byte of `text` nearest point `at` of the field's text as drawn (`under`: of the character
/// under it only, None between characters). While an input method composes, what's drawn has
/// the composed text in place of the selection: a point in it is the selection's start.
fn byte_at(st: &EditState, text: &str, at: Vec2, under: bool) -> Option<usize> {
    let plain = st.laid.as_ref()?;
    let pick = |g: &Galley| if under { g.char_under(at) } else { Some(g.char_at(at)) };
    if let (Some((p, _)), Some((sp, a, b, laid))) = (&st.preedit, &st.shown)
        && sp == p
        && (*a, *b) == sel(st)
    {
        let c = pick(&laid.galley)?;
        let (ca, cb) = (plain.map.char_of(text, *a), plain.map.char_of(text, *b));
        let len = p.chars().count();
        let byte = if c < ca {
            plain.map.byte_of(text, c)
        } else if c < ca + len {
            *a
        } else {
            plain.map.byte_of(text, c - len + (cb - ca))
        };
        return Some(snap(text, byte));
    }
    Some(snap(text, plain.map.byte_of(text, pick(&plain.galley)?)))
}

fn sel(st: &EditState) -> (usize, usize) {
    (st.cursor.min(st.anchor), st.cursor.max(st.anchor))
}

/// Starts an undo step for an edit of `kind` with the caret at `at`, unless it continues the last
/// edit's step: typing on in the same word, or deleting on from where the last deletion stopped.
fn record(st: &mut EditState, kind: EditKind, at: usize, starts_word: bool) {
    let continues = kind != EditKind::Other && st.last_edit == Some((kind, at)) && !(kind == EditKind::Typing && starts_word) && !st.undo.is_empty();
    st.undo_bytes -= st.redo.drain(..).map(|s| s.bytes()).sum::<usize>();
    if !continues {
        st.undo.push(Step { edits: Vec::new(), cursor: st.cursor, anchor: st.anchor });
        if st.undo.len() > UNDO_LIMIT {
            st.undo_bytes -= st.undo.remove(0).bytes();
        }
    }
}

/// Replaces bytes `a..b` of `text` with `s`, recorded in the undo step `record` started (joined
/// with the edit before when it goes on from it: typing on after it, deleting back or on from
/// it). The oldest steps are dropped past `UNDO_BYTES`.
fn replace(text: &mut String, st: &mut EditState, a: usize, b: usize, s: &str) {
    let old = &text[a..b];
    st.undo_bytes += old.len() + s.len();
    if let Some(step) = st.undo.last_mut() {
        match step.edits.last_mut() {
            Some(last) if old.is_empty() && a == last.at + last.new.len() => last.new.push_str(s),
            Some(last) if s.is_empty() && last.new.is_empty() && b == last.at => {
                last.old.insert_str(0, old);
                last.at = a;
            }
            Some(last) if s.is_empty() && last.new.is_empty() && a == last.at => last.old.push_str(old),
            _ => step.edits.push(Replaced { at: a, old: old.to_string(), new: s.to_string() }),
        }
    }
    text.replace_range(a..b, s);
    while st.undo_bytes > UNDO_BYTES && st.undo.len() > 1 {
        st.undo_bytes -= st.undo.remove(0).bytes();
    }
}

fn delete_sel(text: &mut String, st: &mut EditState) -> bool {
    let (a, b) = sel(st);
    if a == b {
        return false;
    }
    replace(text, st, a, b, "");
    st.cursor = a;
    st.anchor = a;
    true
}

/// `s` as the field takes it: one line keeps no line breaks.
fn as_typed(s: &str, multiline: bool) -> String {
    if multiline { s.replace("\r\n", "\n").replace('\r', "\n") } else { s.replace(['\n', '\r'], " ") }
}

/// Types `s` at the caret (over the selection) as one edit of `kind`. False, with no undo step
/// (the redo steps kept) and the caret put after the selection, when `s` is what's selected.
fn type_text(text: &mut String, st: &mut EditState, s: &str, kind: EditKind, multiline: bool) -> bool {
    let s = as_typed(s, multiline);
    let (a, b) = sel(st);
    if text[a..b] == s {
        (st.cursor, st.anchor) = (b, b);
        st.last_edit = None;
        return false;
    }
    let before = text[..st.cursor].chars().next_back();
    let starts_word = s.chars().next().is_some_and(is_word) && before.is_some_and(|c| !is_word(c));
    let kind = if st.cursor != st.anchor { EditKind::Other } else { kind };
    record(st, kind, st.cursor, starts_word);
    delete_sel(text, st);
    let at = st.cursor;
    replace(text, st, at, at, &s);
    st.cursor += s.len();
    st.anchor = st.cursor;
    st.last_edit = Some((kind, st.cursor));
    true
}

/// Applies the frame's key, text and input method events to `text`.
fn apply_events(text: &mut String, st: &mut EditState, events: &[InputEvent], ed: &mut Editing) -> Applied {
    let mut out = Applied::default();
    let (shift, command) = (ed.modifiers.shift, ed.modifiers.command);
    let multiline = ed.multiline;
    for (ei, e) in events.iter().enumerate() {
        let mut used = true;
        // Whether this event changed the text (`out.changed` is the whole frame's)
        let changed_before = std::mem::take(&mut out.changed);
        match e {
            InputEvent::Text(t) => {
                if !t.is_empty() && t.chars().all(|c| !c.is_control() || (multiline && c == '\n')) {
                    out.changed = type_text(text, st, t, EditKind::Typing, multiline);
                    st.goal_x = None;
                }
            }
            InputEvent::Paste(t) => {
                // (An empty clipboard pastes nothing, as the code editor's: no undo step, the
                // redo steps kept, and the selection left)
                if !t.is_empty() {
                    out.changed = type_text(text, st, t, EditKind::Other, multiline);
                    st.goal_x = None;
                }
            }
            InputEvent::Ime(ime) => match ime {
                Ime::Preedit { text: p, cursor } => {
                    // Shown over the selection, which stays until the text is committed (as one
                    // edit with it), so cancelling leaves it as it was
                    st.preedit = (!p.is_empty()).then(|| (p.clone(), *cursor));
                }
                Ime::Commit(t) => {
                    st.preedit = None;
                    if !t.is_empty() {
                        out.changed = type_text(text, st, t, EditKind::Typing, multiline);
                        // (As typed text: Up and Down start again from the caret's column)
                        st.goal_x = None;
                    }
                }
                Ime::Disabled => st.preedit = None,
                Ime::Enabled => {}
            },
            InputEvent::Key(k) => {
                let n = text.len();
                let move_to = |st: &mut EditState, to: usize| {
                    st.cursor = to.min(n);
                    if !shift {
                        st.anchor = st.cursor;
                    }
                    st.last_edit = None;
                };
                if !matches!(k, Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Tab) {
                    st.goal_x = None;
                }
                // While an input method composes, Enter, Backspace and Delete are its own: they
                // never reach the text under what's being composed (Escape cancels it, below)
                let composing = st.preedit.is_some();
                match k {
                    Key::Enter | Key::Backspace | Key::Delete if composing => {}
                    Key::Left => {
                        let (a, b) = sel(st);
                        if a != b && !shift && !command {
                            move_to(st, a);
                        } else if command {
                            move_to(st, prev_word_at(text, st.cursor));
                        } else {
                            move_to(st, prev_boundary(text, st.cursor));
                        }
                    }
                    Key::Right => {
                        let (a, b) = sel(st);
                        if a != b && !shift && !command {
                            move_to(st, b);
                        } else if command {
                            move_to(st, next_word_at(text, st.cursor));
                        } else {
                            move_to(st, next_boundary(text, st.cursor));
                        }
                    }
                    Key::Home if command || !multiline => move_to(st, 0),
                    Key::End if command || !multiline => move_to(st, n),
                    Key::Home | Key::End => {
                        let l = ed.laid(text);
                        let (a, b) = row_ends(&l.galley, row_of(&l.galley, l.map.char_of(text, st.cursor)));
                        // (Never inside a cluster: a row can start with a mark joined to the line
                        // break before it, which goes with the row before)
                        let to = if *k == Key::Home { snap_forward(text, l.map.byte_of(text, a)) } else { snap(text, l.map.byte_of(text, b)) };
                        move_to(st, to);
                    }
                    Key::Up | Key::Down | Key::PageUp | Key::PageDown if multiline => {
                        let step = if matches!(k, Key::PageUp | Key::PageDown) { ed.page_rows.max(1) } else { 1 };
                        let up = matches!(k, Key::Up | Key::PageUp);
                        let l = ed.laid(text);
                        let (g, at) = (&l.galley, l.map.char_of(text, st.cursor));
                        let row = row_of(g, at);
                        let x = *st.goal_x.get_or_insert(g.caret_pos(at).x);
                        // Past the first or last row: the text's start or end
                        let to = if up && row < step {
                            0
                        } else if !up && row + step >= g.rows.len() {
                            n
                        } else {
                            let target = if up { row.saturating_sub(step) } else { (row + step).min(g.rows.len() - 1) };
                            let (a, b) = row_ends(g, target);
                            let y = g.rows[target].y + g.line_height * 0.5;
                            l.map.byte_of(text, g.char_at(vec2(x, y)).clamp(a, b))
                        };
                        let goal = st.goal_x;
                        move_to(st, snap(text, to));
                        st.goal_x = goal;
                    }
                    Key::Up | Key::PageUp => move_to(st, 0),
                    Key::Down | Key::PageDown => move_to(st, n),
                    Key::Backspace | Key::Delete => {
                        let (a, b) = sel(st);
                        if a != b {
                            record(st, EditKind::Other, st.cursor, false);
                            delete_sel(text, st);
                            st.last_edit = Some((EditKind::Other, st.cursor));
                            out.changed = true;
                        } else {
                            let back = *k == Key::Backspace;
                            let (from, to) = match (back, command) {
                                (true, true) => (prev_word_at(text, st.cursor), st.cursor),
                                (true, false) => (prev_boundary(text, st.cursor), st.cursor),
                                (false, true) => (st.cursor, next_word_at(text, st.cursor)),
                                (false, false) => (st.cursor, next_boundary(text, st.cursor)),
                            };
                            if from < to {
                                record(st, EditKind::Deleting, st.cursor, false);
                                replace(text, st, from, to, "");
                                st.cursor = from;
                                st.anchor = from;
                                st.last_edit = Some((EditKind::Deleting, from));
                                out.changed = true;
                            }
                        }
                    }
                    Key::Enter => {
                        if multiline {
                            out.changed = type_text(text, st, "\n", EditKind::Other, true);
                        } else {
                            out.finished = true;
                        }
                    }
                    Key::Escape => {
                        out.finished = true;
                        // A one-line field with nothing of its own to cancel ends its edit and
                        // leaves Escape for others too (a dialog closes), as Windows and GTK do;
                        // what an input method was composing is cancelled by it alone
                        if st.preedit.take().is_none() && !multiline {
                            used = false;
                        }
                    }
                    Key::A if command => {
                        st.anchor = 0;
                        st.cursor = n;
                        st.last_edit = None;
                    }
                    Key::C | Key::X if command => {
                        let (a, b) = sel(st);
                        if a != b {
                            out.copied = Some(text[a..b].to_string());
                            if *k == Key::X {
                                record(st, EditKind::Other, st.cursor, false);
                                delete_sel(text, st);
                                st.last_edit = Some((EditKind::Other, st.cursor));
                                out.changed = true;
                            }
                        }
                    }
                    Key::Z if command && !shift => out.changed |= undo(text, st),
                    Key::Z | Key::Y if command => out.changed |= redo(text, st),
                    // Pasting comes as `InputEvent::Paste`, from the app's clipboard
                    Key::V if command => {}
                    // Typed as text: the key itself has nothing more to do
                    Key::Space if !command && !ed.modifiers.alt => {}
                    _ => used = false,
                }
                // (Copying, and the keys whose work comes as other events, select nothing)
                out.keyed |= used && !matches!(k, Key::C | Key::V | Key::Space);
            }
            InputEvent::Access(_) | InputEvent::AltTapped | InputEvent::Dropped { .. } => used = false,
        }
        if out.changed {
            // The text laid out before is of the text before
            ed.laid = None;
            // Never inside a cluster the edit made, for the next event to split
            st.cursor = snap_forward(text, st.cursor);
            st.anchor = snap_forward(text, st.anchor);
            if let Some((kind, _)) = st.last_edit {
                st.last_edit = Some((kind, st.cursor));
            }
        }
        out.changed |= changed_before;
        if used {
            out.used.push(ei);
        }
        // Editing is done: the events after it aren't this field's
        if out.finished {
            break;
        }
    }
    out
}

fn undo(text: &mut String, st: &mut EditState) -> bool {
    let Some(mut s) = st.undo.pop() else { return false };
    for e in s.edits.iter().rev() {
        text.replace_range(e.at..e.at + e.new.len(), &e.old);
    }
    // (Redone, the selection goes back to where it is now)
    let back = (s.cursor, s.anchor);
    (s.cursor, s.anchor) = (st.cursor, st.anchor);
    st.redo.push(s);
    (st.cursor, st.anchor) = back;
    st.last_edit = None;
    true
}

fn redo(text: &mut String, st: &mut EditState) -> bool {
    let Some(mut s) = st.redo.pop() else { return false };
    for e in &s.edits {
        text.replace_range(e.at..e.at + e.old.len(), &e.new);
    }
    let back = (s.cursor, s.anchor);
    (s.cursor, s.anchor) = (st.cursor, st.anchor);
    st.undo.push(s);
    (st.cursor, st.anchor) = back;
    st.last_edit = None;
    true
}

/// The glyphs of `galley`, drawn at `origin`, that can show in `clip`: of a multiline text's,
/// only those of the rows there, found by halving (its rows go down in order).
fn glyphs_in_view(galley: &Galley, origin: Vec2, clip: Rect, multiline: bool) -> &[PlacedGlyph] {
    if !multiline {
        return &galley.glyphs;
    }
    // (A row's tall glyphs can reach into the next: a row's height to spare)
    let margin = galley.line_height;
    let a = galley.glyphs.partition_point(|g| origin.y + g.rect.max.y < clip.min.y - margin);
    let b = galley.glyphs.partition_point(|g| origin.y + g.rect.min.y <= clip.max.y + margin).max(a);
    &galley.glyphs[a..b]
}

/// The part of `text` given to screen readers, by bytes: all of it, or of a longer text the
/// `MOST_SPOKEN` bytes around byte `at`.
fn spoken_part(text: &str, at: usize) -> (usize, usize) {
    if text.len() <= MOST_SPOKEN {
        return (0, text.len());
    }
    let from = floor_char(text, at.saturating_sub(MOST_SPOKEN / 2).min(text.len() - MOST_SPOKEN));
    (from, floor_char(text, from + MOST_SPOKEN))
}

/// The rows of `galley` drawn at `origin` holding characters `from..to` of what it laid out,
/// as screen readers are told of them: those characters only, counted from `from`.
fn text_rows(galley: &Galley, origin: Vec2, from: usize, to: usize) -> Vec<TextRow> {
    let first = galley.rows.partition_point(|r| r.char_start + r.spans.len() < from);
    let mut out = Vec::new();
    for r in galley.rows[first..].iter().take_while(|r| r.char_start <= to) {
        let (a, b) = (from.max(r.char_start), to.min(r.char_start + r.spans.len()));
        if a > b || (a == b && !(r.spans.is_empty() && a == r.char_start)) {
            continue;
        }
        let spans = &r.spans[a - r.char_start..b - r.char_start];
        let xs = r.x.iter().copied().chain(spans.iter().flatten().copied());
        let (x0, x1) = xs.fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), x| (a.min(x), b.max(x)));
        let (x0, x1) = if x0 <= x1 { (x0, x1) } else { (0.0, 0.0) };
        out.push(TextRow {
            char_start: a - from,
            rect: Rect::from_min_max(vec2(origin.x + x0, origin.y + r.y), vec2(origin.x + x1, origin.y + r.y + r.height)),
            spans: spans.iter().map(|s| [origin.x + s[0], origin.x + s[1]]).collect(),
            rtl: r.x.len() > 1 && r.x[r.x.len() - 1] < r.x[0],
        });
    }
    out
}

impl Ui<'_> {
    fn text_edit_impl(&mut self, text: &mut String, hint: &str, multiline: bool, rows: usize) -> Response {
        let theme = self.theme().clone();
        let pad = theme.button_padding;
        let line_h = self.ctx.fonts.line_height(crate::text::FontId::DEFAULT, theme.text_size);
        let h = if multiline { line_h * rows.max(1) as f32 + pad.y * 2.0 } else { theme.row_height };
        let rect = self.allocate(vec2(f32::INFINITY, h));
        let id = self.next_id();
        self.text_field_at(rect, id, text, hint, multiline)
    }

    /// Types `text` at the caret of the text field `id` (`Response::id`), over its selection, as
    /// one edit its undo takes back, when the field is next drawn: the app's own paste, such as
    /// a picture's link once the picture is saved. A field not drawn before types it at its start.
    pub fn insert_in_text_field(&mut self, id: crate::context::Id, text: &str) {
        self.ctx.state::<EditState>(id).insert.push(text.to_string());
        self.request_repaint();
    }

    /// Types `text` into the text field `id` at the place in its text nearest `at` (a point
    /// in the window, as the pointer's: where files were dropped on it), the caret left after
    /// it, when the field is next drawn: an edit of its own that undo takes back.
    pub fn insert_in_text_field_at(&mut self, id: crate::context::Id, text: &str, at: Vec2) {
        self.ctx.state::<EditState>(id).insert_at.push((text.to_string(), at));
        self.request_repaint();
    }

    /// The text field `id`'s caret and the other end of its selection (the same when nothing is
    /// selected), in bytes of its text as last drawn; None for a field not drawn yet.
    pub fn text_field_caret(&mut self, id: crate::context::Id) -> Option<(usize, usize)> {
        self.ctx.memory.data.get(&id).and_then(|b| b.downcast_ref::<EditState>()).map(|st| (st.cursor, st.anchor))
    }

    /// Forgets what the text field `id` kept from its last edit (its undo history, caret and
    /// scroll), so editing it again starts afresh.
    pub(crate) fn forget_text_field(&mut self, id: crate::context::Id) {
        *self.ctx.state::<EditState>(id) = EditState::default();
    }

    /// A text field drawn in `rect` (already allocated) with its own `id`.
    pub(crate) fn text_field_at(&mut self, rect: Rect, id: crate::context::Id, text: &mut String, hint: &str, multiline: bool) -> Response {
        let theme = self.theme().clone();
        let pad = theme.button_padding;
        let size = theme.text_size;
        let mut r = self.interact(rect, id, Sense::FOCUS);
        let inner = rect.expand(-pad.x.min(6.0));
        let wrap = if multiline { Some(inner.width()) } else { None };

        let mut st: EditState = std::mem::take(self.ctx.state::<EditState>(id));
        if *text != st.known {
            // The app changed the text: the history no longer fits it
            st.undo.clear();
            st.redo.clear();
            st.undo_bytes = 0;
            st.last_edit = None;
            st.preedit = None;
            // (Nor does the column the caret was going down the lines in)
            st.goal_x = None;
            // A press held since before no longer points at this text: the pointer moving on
            // never puts back a place in the text before
            st.drag = None;
            // and the caret and selection may now be inside a cluster, or past the end
            st.cursor = snap(text, st.cursor);
            st.anchor = snap(text, st.anchor);
            count(Count::FieldCopied, text.len());
            st.known.clone_from(text);
            st.laid = None;
            st.shown = None;
        }
        let fonts = &mut self.ctx.fonts;
        if !st.laid.as_ref().is_some_and(|l| l.fits(fonts, size, wrap)) {
            st.laid = Some(Laid::new(fonts, text, size, wrap));
        }
        let line_height = st.laid.as_ref().map_or(0.0, |l| l.galley.line_height);
        let text_origin_y = if multiline { inner.min.y } else { rect.center().y - line_height * 0.5 };
        // A disabled field takes no edits: it lets focus go, and what an input method was
        // composing is dropped
        if !r.enabled {
            self.ctx.surrender_focus(id);
            st.preedit = None;
        }
        // A screen reader's requests (none reach a disabled field), about the part of the text
        // it's given
        let mut text_changed = false;
        if r.enabled && let Some(a) = self.take_access_request(id, |a| matches!(a, AccessAction::Click | AccessAction::SetValue(_) | AccessAction::SetTextSelection(..))) {
            let had = st.had_focus;
            // (What it set stays chosen: not taken for focus arriving)
            let mut set = false;
            let (from, to) = spoken_part(text, st.cursor);
            match a {
                AccessAction::SetValue(v) => {
                    // Setting it replaces the text, or the part given, as typed text is taken (its
                    // line breaks as the field keeps them, 2026-12-03: a CR stayed), and ends
                    // what an input method composed
                    let v = as_typed(&v, multiline);
                    st.preedit = None;
                    // (The same text is no edit: no undo step, the redo steps kept)
                    if text[from..to] != v {
                        let at = st.cursor;
                        record(&mut st, EditKind::Other, at, false);
                        replace(text, &mut st, from, to, &v);
                        text_changed = true;
                    }
                    st.cursor = from + v.len();
                    st.anchor = st.cursor;
                    st.last_edit = None;
                    st.goal_x = None;
                    st.had_focus = true;
                    set = true;
                }
                AccessAction::SetTextSelection(a, b) => {
                    // Never inside a cluster (between a letter and its accent), so an edit
                    // after takes the cluster whole
                    let byte = |c: usize| snap(text, text[from..to].char_indices().nth(c).map_or(to, |(b, _)| from + b));
                    // (Moving the caret ends what an input method composed, 2026-12-03: it stayed)
                    st.preedit = None;
                    st.anchor = byte(a);
                    st.cursor = byte(b);
                    st.goal_x = None;
                    st.had_focus = true;
                    set = true;
                }
                _ => st.had_focus = had,
            }
            // (What it set isn't undone by a drag going on)
            st.drag = None;
            self.ctx.request_focus(id);
            if set {
                st.focus_gen = self.ctx.memory.focus_generation();
            }
        }
        let focused = self.ctx.has_focus(id);
        let now = self.ctx.input.time;
        // (Focused as last drawn, but focus went elsewhere and came back since: a click on
        // another field, then back on this one, before it was drawn again)
        // Focus lent to its own context menu, or to the menu bar, is still its own: given back, it
        // hasn't arrived (nothing is selected for it), and while lent, it hasn't left
        // Taken back from it (a click on the field, clear of its menu, or a screen reader
        // focusing it), focus hasn't arrived either: the press places the caret
        let lent_out = super::menu::focus_lent_by(self.ctx, id);
        let lent = !focused && lent_out;
        let returned = focused && (lent_out || super::menu::focus_returned_to(self.ctx, id));
        let left = st.had_focus && !returned && st.focus_gen != self.ctx.memory.focus_generation();
        let just_focused = focused && (!st.had_focus || left);
        if just_focused {
            // Focus just arrived: select everything for a quick replace
            st.anchor = 0;
            st.cursor = text.len();
            st.blink_start = now;
        }
        // Text the app asked to type at the caret, each an edit of its own that undo takes back
        for s in std::mem::take(&mut st.insert) {
            if r.enabled && !s.is_empty() && type_text(text, &mut st, &s, EditKind::Other, multiline) {
                text_changed = true;
                st.goal_x = None;
                st.drag = None;
            }
        }
        // (The text a screen reader set is laid out again before a click reads it)
        if text_changed {
            st.laid = Some(Laid::new(&mut self.ctx.fonts, text, size, wrap));
        }
        let in_text = |p: Vec2, st: &EditState| vec2(p.x - inner.min.x + st.scroll, p.y - text_origin_y + st.scroll_y);
        // Text the app asked to type where a point is: the caret goes to the place in the text
        // nearest it (past the text: its end), and it's typed there
        for (s, p) in std::mem::take(&mut st.insert_at) {
            if !r.enabled || s.is_empty() {
                continue;
            }
            let at = byte_at(&st, text, in_text(p, &st), false).unwrap_or(text.len());
            st.preedit = None;
            st.cursor = at;
            st.anchor = at;
            if type_text(text, &mut st, &s, EditKind::Other, multiline) {
                text_changed = true;
                st.goal_x = None;
                st.drag = None;
                st.laid = Some(Laid::new(&mut self.ctx.fonts, text, size, wrap));
            }
        }
        // Clicking places the caret (the click that gives focus selects everything instead, until
        // it drags); dragging extends the selection; a double click selects a word, a triple
        // click its line
        if !r.is_pointer_down && !r.pressed && !r.drag_released {
            st.drag = None;
        }
        // A press becomes a drag once the pointer is past the threshold from where it was
        // pressed (let go then, it's not a click, nor the first of a double click, though the
        // pointer never reached another place in the text). The focusing press scrolled the
        // field to the end it selected to, which would put the pointer over text far from where
        // it was pressed: its drag goes back to the scroll it was pressed at, and selects what
        // the pointer moves over
        if self.press_dragged(&mut r)
            && let Some(d) = &mut st.drag
            && !d.dragging {
                d.dragging = true;
                if let Some(from) = d.from.take() {
                    (st.scroll, st.scroll_y) = d.scroll;
                    st.anchor = snap(text, from);
                    st.cursor = st.anchor;
                }
            }
        // Only the press that gives focus leaves everything chosen: one on a field focused before
        // this frame (by a Tab the frame before, which it saw only as it was drawn now) places
        // the caret
        let press_focuses = r.pressed && self.ctx.memory.focus_start != Some(id) && !lent_out;
        // (Let go too: the press and the release can come in one frame, or the pointer move in
        // the frame it's let go)
        if (r.is_pointer_down || r.pressed || r.drag_released)
            && let Some(p) = self.ctx.input.pointer
            && let Some(at) = byte_at(&st, text, in_text(p, &st), false) {
                // (Held still, or once a key changed the selection, the pointer has nothing new
                // to place)
                let mut placed = true;
                if r.pressed {
                    st.drag = Some(FieldDrag { last: at, from: press_focuses.then_some(at), dragging: false, scroll: (st.scroll, st.scroll_y) });
                    if !press_focuses {
                        st.cursor = at;
                        if !self.ctx.input.modifiers.shift {
                            st.anchor = at;
                        }
                    }
                } else if let Some(d) = &mut st.drag
                    && d.dragging
                    && d.last != at {
                    d.last = at;
                    st.cursor = at;
                    // While an input method composes, what's drawn has the composed text in place
                    // of the selection, so a selection growing would slide the text under a
                    // pointer held still: a drag then moves the caret only, which keeps the same
                    // point at the same place
                    if st.preedit.is_some() {
                        st.anchor = at;
                    }
                } else {
                    placed = false;
                }
                if placed {
                    st.blink_start = now;
                    st.last_edit = None;
                    st.goal_x = None;
                }
            }
        if r.drag_released {
            st.drag = None;
        }
        if r.double_clicked && focused {
            // The word of the character clicked: the caret nearest the click may be past it,
            // before the space after the word
            let under = self.ctx.input.pointer.and_then(|p| byte_at(&st, text, in_text(p, &st), true));
            (st.anchor, st.cursor) = word_at_byte(text, under.unwrap_or(st.cursor));
        }
        if r.triple_clicked && focused {
            // A triple click: the line clicked (a single-line field's text)
            let under = self.ctx.input.pointer.and_then(|p| byte_at(&st, text, in_text(p, &st), false)).unwrap_or(st.cursor).min(text.len());
            let start = text[..under].rfind('\n').map_or(0, |i| i + 1);
            let end = text[under..].find('\n').map_or(text.len(), |i| under + i);
            (st.anchor, st.cursor) = (start, end);
        }
        if focused {
            let events = self.take_events();
            let fonts = &mut self.ctx.fonts;
            let mut layout = |t: &str| Laid::new(fonts, t, size, wrap);
            let page_rows = ((inner.height() / line_height.max(1.0)).floor() as usize).max(1);
            let mut ed = Editing { multiline, modifiers: self.ctx.input.modifiers, layout: &mut layout, laid: st.laid.take(), page_rows };
            let before = (st.cursor, st.anchor);
            let applied = apply_events(text, &mut st, &events, &mut ed);
            st.laid = ed.laid.take();
            // A key that changed the text or the selection while the button is held ends the
            // drag: the pointer moving on doesn't undo it
            if applied.changed || applied.keyed || (st.cursor, st.anchor) != before {
                st.drag = None;
            }
            // Events the field used are taken; the rest (Tab, keys it has no use for) are left
            self.give_back_events(events.into_iter().enumerate().filter(|(i, _)| !applied.used.contains(i)).map(|(_, e)| e).collect());
            if applied.copied.is_some() {
                self.ctx.output.copied_text = applied.copied;
            }
            if applied.changed {
                text_changed = true;
                st.blink_start = now;
            }
            if applied.finished {
                self.ctx.surrender_focus(id);
                st.preedit = None;
            }
        }
        st.cursor = floor_char(text, st.cursor);
        st.anchor = floor_char(text, st.anchor);
        let focused_now = self.ctx.has_focus(id);
        if !focused_now {
            st.preedit = None;
        }
        r.lost_focus = st.had_focus && (!focused_now || left) && !lent;
        r.has_focus = focused_now;
        r.changed = text_changed;
        if !lent {
            st.had_focus = focused_now;
            st.focus_gen = self.ctx.memory.focus_generation();
        }
        if text_changed {
            count(Count::FieldCopied, text.len());
            st.known.clone_from(text);
            st.shown = None;
        }
        let fonts = &mut self.ctx.fonts;
        if !st.laid.as_ref().is_some_and(|l| l.fits(fonts, size, wrap)) {
            st.laid = Some(Laid::new(fonts, text, size, wrap));
        }

        // What's shown: the text, with what an input method is composing at the caret, in place
        // of the selection (laid out once for each thing composed)
        let (a, b) = sel(&st);
        let pre = st.preedit.clone();
        if let Some((p, _)) = &pre
            && !st.shown.as_ref().is_some_and(|s| s.0 == *p && (s.1, s.2) == (a, b) && s.3.fits(fonts, size, wrap))
        {
            let shown = format!("{}{p}{}", &text[..a], &text[b..]);
            count(Count::FieldCopied, shown.len());
            st.shown = Some((p.clone(), a, b, Laid::new(fonts, &shown, size, wrap)));
        }
        let plain = st.laid.as_ref().expect("laid out above");
        let (galley, pre_range, caret_index) = match (&pre, &st.shown) {
            (Some((p, c)), Some(shown)) => {
                let at = plain.map.char_of(text, a);
                let end = at + p.chars().count();
                (&shown.3.galley, Some((at, end)), c.map_or(end, |c| at + c.1.min(end - at)))
            }
            _ => (&plain.galley, None, plain.map.char_of(text, st.cursor)),
        };
        let sel_chars = (plain.map.char_of(text, a), plain.map.char_of(text, b));
        let bg = if r.hovered || focused_now { theme.field_bg_hovered } else { theme.field_bg };
        self.paint_rect(rect, bg, theme.radius);
        if focused_now {
            self.paint_stroke(rect, theme.field_border_focused, theme.radius, 1.0);
        }
        let caret = galley.caret_pos(caret_index);
        if !multiline {
            // Keep the caret in view
            let view = inner.width();
            if caret.x - st.scroll > view - 2.0 {
                st.scroll = caret.x - view + 2.0;
            } else if caret.x - st.scroll < 0.0 {
                st.scroll = caret.x;
            }
            st.scroll = st.scroll.clamp(0.0, (galley.size.x - view + 2.0).max(0.0));
            st.scroll_y = 0.0;
        } else {
            // Keep the caret's row in view when it moves or the text changes, the text scrolled up past the field's
            // top; the wheel over text taller than the field scrolls it (2026-12-11: a long commit message couldn't be
            // read past its first rows without moving the caret)
            st.scroll = 0.0;
            let view = inner.height();
            let line_h = galley.line_height;
            let now = (caret_index, text.len());
            if st.followed != Some(now) {
                if focused_now || st.followed.is_some() {
                    if caret.y + line_h - st.scroll_y > view {
                        st.scroll_y = caret.y + line_h - view;
                    } else if caret.y < st.scroll_y {
                        st.scroll_y = caret.y;
                    }
                }
                st.followed = Some(now);
            }
            if galley.size.y > view {
                st.scroll_y -= self.take_wheel_y(inner);
            }
            st.scroll_y = st.scroll_y.clamp(0.0, (galley.size.y - view).max(0.0));
        }
        // (On whole pixels, as the painter places text: see `snap_to_pixels`)
        let origin = crate::paint::snap_to_pixels(vec2(inner.min.x - st.scroll, text_origin_y - st.scroll_y), self.ctx.pixels_per_point());
        let saved = self.clip;
        self.clip = self.clip.intersect(&inner.expand(1.0));
        if focused_now && st.cursor != st.anchor && pre_range.is_none() {
            // One rectangle per span on screen: right-to-left text can split a selection. Only
            // of the rows in view: a long text's selection isn't gone through each frame
            let (top, bottom) = (self.clip.min.y - origin.y, self.clip.max.y - origin.y);
            let ra = galley.rows.partition_point(|r| r.y + r.height <= top);
            let rb = galley.rows.partition_point(|r| r.y < bottom).max(ra);
            if ra < rb {
                let last = &galley.rows[rb - 1];
                let (va, vb) = (sel_chars.0.max(galley.rows[ra].char_start), sel_chars.1.min(last.char_start + last.spans.len()));
                for sr in galley.selection_rects(va, vb) {
                    count(Count::FieldHighlighted, 1);
                    self.paint_rect(sr.translate(origin), theme.selection, 2.0);
                }
            }
        }
        if text.is_empty() && pre.is_none() && !hint.is_empty() {
            let hg = self.layout_text(hint, theme.text_size, wrap);
            self.paint_galley(origin, &hg, theme.weak_text.alpha(0.6));
        } else {
            // (Only what's in view: a long text's other rows aren't gone through each frame)
            let color = if r.enabled { theme.text } else { theme.weak_text };
            let (layer, clip) = (self.layer, self.clip);
            let glyphs = glyphs_in_view(galley, origin, clip, multiline);
            count(Count::FieldGlyphs, glyphs.len());
            for g in glyphs {
                let gr = g.rect.translate(origin);
                self.ctx.painter.quad(layer, clip, TextureId::FONT, Quad {
                    rect: [gr.min.x, gr.min.y, gr.max.x, gr.max.y],
                    uv: [g.atlas[0] as f32, g.atlas[1] as f32, g.atlas[2] as f32, g.atlas[3] as f32],
                    color: if g.color { [1.0, 1.0, 1.0, color.0[3]] } else { color.0 },
                    kind: if g.color { kind::COLOR_GLYPH } else { kind::GLYPH },
                    ..Default::default()
                });
            }
        }
        if let Some((a, b)) = pre_range {
            // What's being composed is underlined
            for ur in galley.selection_rects(a, b) {
                let u = Rect::from_min_max(vec2(ur.min.x, ur.max.y - 1.5), ur.max).translate(origin);
                self.paint_rect(u, theme.text, 0.0);
            }
        }
        let caret_rect = Rect::from_min_size(vec2(origin.x + caret.x, origin.y + caret.y), vec2(1.5, galley.line_height));
        let blink_on = theme.reduce_motion || super::code_editor::caret_on(now, st.blink_start);
        let caret_hidden = matches!(&st.preedit, Some((_, None)));
        if focused_now && blink_on && !caret_hidden {
            self.paint_rect(caret_rect, theme.strong_text, 0.0);
        }
        self.clip = saved;
        if focused_now {
            // (A drag held past the text scrolls on a step each frame, the pointer held still,
            // so it asks for the next frame even when the caret doesn't blink)
            let held_outside = st.drag.is_some_and(|d| d.dragging) && self.ctx.input.pointer.is_some_and(|p| !inner.contains(p));
            if !theme.reduce_motion || held_outside {
                self.ctx.output.needs_repaint = true;
            }
            self.ctx.output.ime = Some(ImeOutput { rect: caret_rect });
        }
        if r.hovered {
            self.set_cursor_icon(CursorIcon::Text);
        }
        // For screen readers: the text, or of a longer one the part around the caret, where the
        // selection is in it, and where its characters are drawn
        let (from, to) = spoken_part(text, st.cursor);
        let value = text[from..to].to_string();
        count(Count::FieldCopied, value.len());
        let chars = |b: usize| value[..b.clamp(from, to) - from].chars().count();
        let selection = (chars(st.anchor), chars(st.cursor));
        let rows = if pre_range.is_none() {
            let first = plain.map.char_of(text, from);
            text_rows(galley, origin, first, first + value.chars().count())
        } else {
            Vec::new()
        };
        *self.ctx.state::<EditState>(id) = st;
        let role = if multiline { Role::MultilineTextInput } else { Role::TextInput };
        let node = self.access(&r, role, hint);
        node.value = Some(value);
        node.text_selection = Some(selection);
        // Where its characters are, unless what's drawn isn't the text (an input method composing)
        node.text_rows = rows;
        r
    }

    /// A one-line text field. `hint` shows while it's empty (and names it for screen readers).
    /// `changed()` reports edits; `lost_focus` is set when editing finishes (Enter, Escape, Tab
    /// or a click elsewhere). Ctrl+Z undoes, Ctrl+Shift+Z or Ctrl+Y redoes; Ctrl with the arrows,
    /// Backspace and Delete moves and deletes by word.
    pub fn text_edit(&mut self, text: &mut String, hint: &str) -> Response {
        self.text_edit_impl(text, hint, false, 1)
    }

    /// A one-line field for a secret (a password or token): what's typed or pasted is added at
    /// its end and Backspace takes the last character off (Ctrl+Backspace all of it), and it's
    /// drawn as a dot a character, so it can't be read over a shoulder or copied out. `hint`
    /// shows while it's empty and names it for screen readers, which aren't given its value.
    pub fn secret_edit(&mut self, text: &mut String, hint: &str) -> Response {
        let theme = self.theme().clone();
        let rect = self.allocate(vec2(f32::INFINITY, theme.row_height));
        let id = self.next_id();
        let mut r = self.interact(rect, id, Sense::FOCUS);
        if r.has_focus && r.enabled {
            let ours = |e: &InputEvent| matches!(e, InputEvent::Text(_) | InputEvent::Paste(_) | InputEvent::Key(Key::Backspace));
            while let Some(event) = self.take_event(ours) {
                match event {
                    // (One line: line breaks a paste brings are left out)
                    InputEvent::Text(t) | InputEvent::Paste(t) => text.extend(t.chars().filter(|c| !c.is_control())),
                    InputEvent::Key(Key::Backspace) if self.ctx.input.modifiers.command => text.clear(),
                    _ => {
                        text.pop();
                    }
                }
                r.changed = true;
            }
        }
        let v = if r.has_focus { theme.field_border_focused } else { theme.separator };
        self.paint_rect(rect, if r.hovered { theme.field_bg_hovered } else { theme.field_bg }, theme.radius);
        self.paint_stroke(rect, v, theme.radius, 1.0);
        let pad = theme.button_padding.x.min(6.0);
        let shown = "•".repeat(text.chars().count());
        let (label, color) = if shown.is_empty() { (hint.to_string(), theme.weak_text) } else { (shown, theme.text) };
        let g = self.layout_text(&label, theme.text_size, None);
        let saved = self.clip;
        self.clip = self.clip.intersect(&rect.expand(-2.0));
        let at = vec2(rect.min.x + pad, rect.center().y - g.size.y * 0.5);
        self.paint_galley(at, &g, color);
        if r.has_focus {
            let x = if text.is_empty() { at.x } else { at.x + g.size.x + 1.0 };
            self.paint_rect(Rect::from_min_size(vec2(x, at.y), vec2(1.5, g.size.y)), theme.text, 0.0);
        }
        self.clip = saved;
        if r.hovered && r.enabled {
            self.set_cursor_icon(CursorIcon::Text);
        }
        self.access(&r, Role::TextInput, hint);
        r
    }

    /// A text field `rows` lines tall that wraps and accepts Enter. Home and End go to the
    /// row's ends (with Ctrl, the text's), Up and Down move by rows, Page Up and Page Down by
    /// `rows`.
    pub fn text_edit_multiline(&mut self, text: &mut String, hint: &str, rows: usize) -> Response {
        self.text_edit_impl(text, hint, true, rows)
    }
}

#[cfg(test)]
mod secret_tests {
    use crate::input::{InputEvent, Key, UiInput};
    use crate::{Context, Rect, vec2};

    fn frame(ctx: &mut Context, events: Vec<InputEvent>, text: &mut String) -> crate::ui::Response {
        ctx.begin_frame(UiInput { events, ..Default::default() });
        let r;
        {
            let mut ui = ctx.ui(Rect::from_min_size(vec2(0.0, 0.0), vec2(300.0, 100.0)), "t");
            r = ui.secret_edit(text, "Token");
        }
        ctx.end_frame();
        r
    }

    #[test]
    fn a_secret_takes_what_is_typed_and_pasted_and_backspace_at_its_end() {
        let mut ctx = Context::new();
        let mut text = String::new();
        let r = frame(&mut ctx, Vec::new(), &mut text);
        ctx.request_focus(r.id);
        frame(&mut ctx, vec![InputEvent::Text(String::from("ab")), InputEvent::Paste(String::from("c\nd"))], &mut text);
        assert_eq!(text, "abcd");
        let r = frame(&mut ctx, vec![InputEvent::Key(Key::Backspace)], &mut text);
        assert_eq!(text, "abc");
        assert!(r.changed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{InputEvent, Key, Modifiers, UiInput};
    use crate::testing::Driver;
    use crate::text::FontId;

    fn apply_with(text: &mut String, st: &mut EditState, ev: &[InputEvent], m: Modifiers, multiline: bool, wrap: Option<f32>) -> Applied {
        let mut fonts = crate::text::test_fonts();
        let mut layout = |t: &str| Laid::new(&mut fonts, t, 14.0, wrap);
        let mut ed = Editing { multiline, modifiers: m, layout: &mut layout, laid: None, page_rows: 3 };
        apply_events(text, st, ev, &mut ed)
    }

    fn keys(text: &mut String, st: &mut EditState, ev: &[InputEvent], shift: bool, command: bool) -> Option<String> {
        apply_with(text, st, ev, Modifiers { shift, command, ..Default::default() }, false, None).copied
    }

    fn typed(s: &str) -> Vec<InputEvent> {
        s.chars().map(|c| InputEvent::Text(c.to_string())).collect()
    }

    fn at(i: usize) -> EditState {
        EditState { cursor: i, anchor: i, ..Default::default() }
    }

    /// The app types at a field's caret (a picture's link pasted by the app), over its
    /// selection, as one edit undo takes back; the caret is read where it was left.
    #[test]
    fn the_app_types_at_a_fields_caret_as_one_edit_undo_takes_back() {
        use crate::access::Role;
        use crate::harness::Harness;
        #[derive(Default)]
        struct S {
            text: String,
            id: Option<crate::context::Id>,
            insert: Option<String>,
            caret: Option<(usize, usize)>,
            changed: bool,
        }
        let mut h = Harness::new_state(
            |ui, s: &mut S| {
                if let (Some(t), Some(id)) = (s.insert.take(), s.id) {
                    ui.insert_in_text_field(id, &t);
                }
                let r = ui.text_edit_multiline(&mut s.text, "Body", 4);
                s.changed |= r.changed;
                s.id = Some(r.id);
                s.caret = ui.text_field_caret(r.id);
            },
            S { text: String::from("one\ntwo"), ..Default::default() },
        );
        h.step();
        h.focus(Role::MultilineTextInput, "Body");
        h.press(Key::Home);
        assert_eq!(h.state().caret, Some((4, 4)), "at the start of the second line");
        h.state_mut().insert = Some(String::from("![a](b.png)\n"));
        h.steps(2);
        assert_eq!(h.state().text, "one\n![a](b.png)\ntwo");
        assert!(h.state().changed, "the field says it changed");
        assert_eq!(h.state().caret, Some((16, 16)), "after what was typed");
        h.shortcut(Modifiers::COMMAND, Key::Z);
        assert_eq!(h.state().text, "one\ntwo", "undone in one step");
    }

    /// The app types where a point is in a field (files dropped there), wherever its caret
    /// was and focused or not; past the text, at its end.
    #[test]
    fn the_app_types_where_a_point_is_in_a_field() {
        use crate::access::Role;
        use crate::harness::Harness;
        #[derive(Default)]
        struct S {
            text: String,
            id: Option<crate::context::Id>,
            insert: Option<(String, Vec2)>,
            changed: bool,
        }
        let mut h = Harness::new_state(
            |ui, s: &mut S| {
                if let (Some((t, at)), Some(id)) = (s.insert.take(), s.id) {
                    ui.insert_in_text_field_at(id, &t, at);
                }
                let r = ui.text_edit_multiline(&mut s.text, "Body", 6);
                s.changed |= r.changed;
                s.id = Some(r.id);
            },
            S { text: String::from("one\ntwo\nthree"), ..Default::default() },
        );
        h.step();
        let field = h.get(Role::MultilineTextInput, "Body").rect;
        let line = (field.height() - 12.0) / 6.0;
        // At the start of the second line: left of its text, a line and a half down
        let second = vec2(field.min.x + 1.0, field.min.y + 6.0 + line * 1.5);
        h.state_mut().insert = Some((String::from("X"), second));
        h.steps(2);
        assert_eq!(h.state().text, "one\nXtwo\nthree");
        assert!(h.state().changed);
        // Below the last line: at the end
        h.state_mut().insert = Some((String::from("!"), vec2(field.center().x, field.max.y - 2.0)));
        h.steps(2);
        assert_eq!(h.state().text, "one\nXtwo\nthree!");
    }

    #[test]
    fn typing_moving_and_deleting() {
        let mut t = String::from("héllo");
        let mut st = at(6);
        keys(&mut t, &mut st, &[InputEvent::Text("!".into())], false, false);
        assert_eq!(t, "héllo!");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Home), InputEvent::Key(Key::Right), InputEvent::Key(Key::Delete)], false, false);
        assert_eq!(t, "hllo!", "deletes the multi-byte é");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Backspace)], false, false);
        assert_eq!(t, "llo!");
        assert_eq!(st.cursor, 0);
    }

    #[test]
    fn selection_copy_cut_and_replace() {
        let mut t = String::from("abcdef");
        let mut st = at(1);
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Right), InputEvent::Key(Key::Right)], true, false);
        assert_eq!((st.anchor, st.cursor), (1, 3));
        let copied = keys(&mut t, &mut st, &[InputEvent::Key(Key::C)], false, true);
        assert_eq!(copied.as_deref(), Some("bc"));
        keys(&mut t, &mut st, &[InputEvent::Text("X".into())], false, false);
        assert_eq!(t, "aXdef");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::A)], false, true);
        let cut = keys(&mut t, &mut st, &[InputEvent::Key(Key::X)], false, true);
        assert_eq!((cut.as_deref(), t.as_str()), (Some("aXdef"), ""));
    }

    #[test]
    fn carets_and_deletion_take_a_whole_emoji_or_accented_letter() {
        // A thumbs up with a skin tone, a flag, and e with a combining accent
        let mut t = String::from("👍🏽🇺🇸e\u{0301}");
        let mut st = at(19);
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Backspace)], false, false);
        assert_eq!((t.as_str(), st.cursor), ("👍🏽🇺🇸", 16), "the accented letter goes whole");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Left)], false, false);
        assert_eq!(st.cursor, 8, "past the whole flag");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Backspace)], false, false);
        assert_eq!((t.as_str(), st.cursor), ("🇺🇸", 0), "the thumb and its skin tone go together");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Delete)], false, false);
        assert_eq!(t, "");
        // A click inside a cluster lands at its start
        assert_eq!(snap("e\u{0301}x", 1), 0);
        assert_eq!(next_boundary("ab", 1), 2);
        assert_eq!(prev_boundary("ab", 9), 1, "a caret past the end steps back from the end");
    }

    #[test]
    fn single_line_turns_pasted_newlines_into_spaces() {
        let mut t = String::new();
        let mut st = EditState::default();
        keys(&mut t, &mut st, &[InputEvent::Paste("a\nb".into())], false, false);
        assert_eq!(t, "a b");
    }

    #[test]
    fn an_empty_paste_changes_nothing_and_keeps_what_can_be_redone() {
        let mut t = String::new();
        let mut st = EditState::default();
        keys(&mut t, &mut st, &typed("abc"), false, false);
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Z)], false, true);
        assert_eq!(t, "");
        assert!(!apply_with(&mut t, &mut st, &[InputEvent::Paste(String::new())], Modifiers::NONE, false, None).changed, "nothing pasted");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Y)], false, true);
        assert_eq!(t, "abc", "the step undone is still there to redo");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Z)], false, true);
        assert_eq!(t, "", "and undone again in one step");
        // Over a selection: it stays
        let mut t = String::from("abc");
        let mut st = EditState { cursor: 3, anchor: 1, ..Default::default() };
        keys(&mut t, &mut st, &[InputEvent::Paste(String::new())], false, false);
        assert_eq!((t.as_str(), st.anchor, st.cursor), ("abc", 1, 3));
    }

    #[test]
    fn typing_the_text_selected_over_it_makes_no_step() {
        let mut t = String::from("ab");
        let mut st = at(2);
        keys(&mut t, &mut st, &typed("c"), false, false);
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Z)], false, true);
        assert_eq!(t, "ab");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::A)], false, true);
        for e in [InputEvent::Text("ab".into()), InputEvent::Paste("ab".into()), InputEvent::Ime(Ime::Commit("ab".into()))] {
            (st.anchor, st.cursor) = (0, 2);
            assert!(!apply_with(&mut t, &mut st, std::slice::from_ref(&e), Modifiers::NONE, false, None).changed, "{e:?}");
            assert_eq!((t.as_str(), st.anchor, st.cursor), ("ab", 2, 2), "{e:?}: the caret after it");
        }
        // A line break typed over the one selected
        let mut t2 = String::from("a\nb");
        let mut st2 = EditState { cursor: 2, anchor: 1, ..Default::default() };
        assert!(!apply_with(&mut t2, &mut st2, &[InputEvent::Key(Key::Enter)], Modifiers::NONE, true, None).changed);
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Y)], false, true);
        assert_eq!(t, "abc", "the step undone is still there to redo");
    }

    #[test]
    fn undo_takes_back_a_word_at_a_time_and_redo_puts_it_back() {
        let mut t = String::new();
        let mut st = EditState::default();
        keys(&mut t, &mut st, &typed("hello big world"), false, false);
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Z)], false, true);
        assert_eq!(t, "hello big ");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Z)], false, true);
        assert_eq!(t, "hello ");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Z)], true, true);
        assert_eq!(t, "hello big ", "Ctrl+Shift+Z redoes");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Y)], false, true);
        assert_eq!((t.as_str(), st.cursor), ("hello big world", 15), "and Ctrl+Y");
        // Backspacing a run is one step; a new edit drops what could be redone
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Backspace), InputEvent::Key(Key::Backspace)], false, false);
        assert_eq!(t, "hello big wor");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Z)], false, true);
        assert_eq!(t, "hello big world");
        keys(&mut t, &mut st, &typed("!"), false, false);
        assert!(!apply_with(&mut t, &mut st, &[InputEvent::Key(Key::Y)], Modifiers::COMMAND, false, None).changed, "nothing to redo");
        // Moving the caret starts a new step
        let mut t = String::new();
        let mut st = EditState::default();
        keys(&mut t, &mut st, &typed("ab"), false, false);
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Left)], false, false);
        keys(&mut t, &mut st, &typed("x"), false, false);
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Z)], false, true);
        assert_eq!(t, "ab");
    }

    #[test]
    fn ctrl_moves_and_deletes_by_word() {
        let mut t = String::from("let total = sum(a, b);");
        let mut st = at(t.chars().count());
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Left)], false, true);
        assert_eq!(st.cursor, 19, "before b");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Left), InputEvent::Key(Key::Left)], false, true);
        assert_eq!(st.cursor, 12, "before sum");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Right)], true, true);
        assert_eq!((st.anchor, st.cursor), (12, 15), "Shift selects the word");
        let mut t = String::from("one two three");
        let mut st = at(13);
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Backspace)], false, true);
        assert_eq!(t, "one two ");
        let mut st = at(0);
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Delete)], false, true);
        assert_eq!(t, " two ");
        assert_eq!(word_at("one two", 5), (4, 7));
        assert_eq!(word_at("a, b", 1), (1, 2), "punctuation alone");
    }

    #[test]
    fn multiline_home_end_and_up_down_move_by_rows() {
        let mut t = String::from("first line\nsecond line here\nend");
        let m = Modifiers::NONE;
        let mut st = at(13);
        apply_with(&mut t, &mut st, &[InputEvent::Key(Key::Home)], m, true, None);
        assert_eq!(st.cursor, 11, "the row's start");
        apply_with(&mut t, &mut st, &[InputEvent::Key(Key::End)], m, true, None);
        assert_eq!(st.cursor, 27, "the row's end, before its newline");
        let mut st = at(3);
        apply_with(&mut t, &mut st, &[InputEvent::Key(Key::Down)], m, true, None);
        assert!((13..16).contains(&st.cursor), "about under it: {}", st.cursor);
        apply_with(&mut t, &mut st, &[InputEvent::Key(Key::Down)], m, true, None);
        assert!((28..=31).contains(&st.cursor), "{}", st.cursor);
        apply_with(&mut t, &mut st, &[InputEvent::Key(Key::Down)], m, true, None);
        assert_eq!(st.cursor, 31, "past the last row: the end");
        apply_with(&mut t, &mut st, &[InputEvent::Key(Key::Home)], Modifiers::COMMAND, true, None);
        assert_eq!(st.cursor, 0, "Ctrl+Home: the text's start");
        apply_with(&mut t, &mut st, &[InputEvent::Key(Key::PageDown)], m, true, None);
        assert_eq!(st.cursor, 31, "a page down from the top of three rows");
        // A wrapped row's end stays on it
        let mut t = String::from("aaaa bbbb cccc dddd");
        let mut st = at(0);
        apply_with(&mut t, &mut st, &[InputEvent::Key(Key::End)], m, true, Some(60.0));
        let mut fonts = crate::text::test_fonts();
        let g = fonts.layout(&t, FontId::DEFAULT, 14.0, Some(60.0));
        assert!(g.rows.len() > 1);
        assert_eq!(st.cursor, g.rows[1].char_start - 1, "before the space it wrapped at");
    }

    /// Text committed by an input method moves Up and Down's column as typed text does
    /// (2026-12-03: winit sends every character as a commit, which kept the column from before
    /// it, so Down then went to another place than on GTK).
    #[test]
    fn text_an_input_method_commits_moves_up_and_downs_column() {
        let typed = |e: InputEvent| {
            let mut t = String::from("line 0\nline 1\nline 2");
            let m = Modifiers::NONE;
            let mut st = at(0);
            apply_with(&mut t, &mut st, &[InputEvent::Key(Key::Down)], m, true, None);
            apply_with(&mut t, &mut st, &[e], m, true, None);
            apply_with(&mut t, &mut st, &[InputEvent::Key(Key::Down)], m, true, None);
            apply_with(&mut t, &mut st, &[InputEvent::Text("x".into())], m, true, None);
            t
        };
        let text = typed(InputEvent::Text("zz".into()));
        assert!(!text.ends_with("xline 2"), "{text:?}");
        assert_eq!(typed(InputEvent::Ime(Ime::Commit("zz".into()))), text);
    }

    #[test]
    fn an_input_method_composes_then_types() {
        let mut t = String::from("ab");
        let mut st = at(1);
        let pre = |s: &str| InputEvent::Ime(Ime::Preedit { text: s.into(), cursor: Some((s.chars().count(), s.chars().count())) });
        keys(&mut t, &mut st, &[InputEvent::Ime(Ime::Enabled), pre("ni")], false, false);
        assert_eq!(t, "ab", "nothing typed while composing");
        assert_eq!(st.preedit.as_ref().map(|p| p.0.as_str()), Some("ni"));
        keys(&mut t, &mut st, &[pre(""), InputEvent::Ime(Ime::Commit("你".into()))], false, false);
        assert_eq!((t.as_str(), st.cursor), ("a你b", 4));
        assert!(st.preedit.is_none());
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Z)], false, true);
        assert_eq!(t, "ab", "committed text undoes");
    }

    #[test]
    fn enter_or_escape_ends_the_edit_and_leaves_the_events_after_it() {
        for finish in [Key::Enter, Key::Escape] {
            let mut t = String::from("12");
            let mut st = at(2);
            let ev = [InputEvent::Text("3".into()), InputEvent::Key(finish), InputEvent::Text("4".into()), InputEvent::Key(Key::Backspace)];
            let r = apply_with(&mut t, &mut st, &ev, Modifiers::NONE, false, None);
            assert!(r.finished);
            assert_eq!(t, "123", "{finish:?}: nothing after it is typed");
            let used = if finish == Key::Enter { vec![0, 1] } else { vec![0] };
            assert_eq!(r.used, used, "{finish:?}: the events after it are left for others");
        }
        // A multiline field takes Enter as a line break and goes on
        let mut t = String::new();
        let mut st = at(0);
        let r = apply_with(&mut t, &mut st, &[InputEvent::Key(Key::Enter), InputEvent::Text("x".into())], Modifiers::NONE, true, None);
        assert_eq!((t.as_str(), r.finished), ("\nx", false));
    }

    #[test]
    fn an_edit_never_leaves_the_caret_inside_a_cluster_it_made() {
        // An e typed before an accent standing alone makes é: the caret goes after the accent
        let mut t = String::from("\u{301}");
        let mut st = at(0);
        keys(&mut t, &mut st, &[InputEvent::Text("e".into())], false, false);
        assert_eq!((t.as_str(), st.cursor, st.anchor), ("e\u{301}", 3, 3));
        keys(&mut t, &mut st, &[InputEvent::Text("x".into())], false, false);
        assert_eq!(t, "e\u{301}x", "typing goes on after the letter and its accent");
        // Deleting what was between two flag halves joins them into one flag
        let mut t = String::from("\u{1F1FA} \u{1F1F8}\u{1F1EB}");
        let mut st = at(5);
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Backspace)], false, false);
        assert_eq!(t, "\u{1F1FA}\u{1F1F8}\u{1F1EB}");
        assert_eq!(st.cursor, 8, "after the flag, not between its halves");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Backspace)], false, false);
        assert_eq!(t, "\u{1F1EB}", "the flag goes whole");
    }

    #[test]
    fn the_field_takes_the_keys_it_uses_and_leaves_tab() {
        let mut t = String::from("ab");
        let mut st = at(2);
        let r = apply_with(&mut t, &mut st, &[InputEvent::Key(Key::Left), InputEvent::Key(Key::Tab), InputEvent::Key(Key::F5)], Modifiers::NONE, false, None);
        assert_eq!(r.used, vec![0]);
    }

    #[test]
    fn a_field_in_a_frame_reports_itself_and_where_its_caret_is() {
        let mut d = Driver::new();
        let mut name = String::from("Ada");
        let f = d.idle(|ui| ui.text_edit(&mut name, "Name"));
        d.click(f.rect.center(), |ui| ui.text_edit(&mut name, "Name"));
        let (_, out) = d.frame(UiInput { events: vec![InputEvent::Text("X".into())], ..Default::default() }, |ui| ui.text_edit(&mut name, "Name"));
        assert_eq!(name, "X", "focus selected it all; typing replaced it");
        let node = out.access.find(Role::TextInput, "Name").unwrap();
        assert_eq!(node.value.as_deref(), Some("X"));
        assert_eq!(node.text_selection, Some((1, 1)));
        assert!(node.focused);
        let ime = out.ime.expect("the input method's window goes by the caret");
        assert!(f.rect.contains(ime.rect.center()));
        // A screen reader sets the text
        use crate::access::AccessRequest;
        let set = InputEvent::Access(AccessRequest { target: f.id, action: AccessAction::SetValue("Grace".into()) });
        let (r, _) = d.frame(UiInput { events: vec![set], ..Default::default() }, |ui| ui.text_edit(&mut name, "Name"));
        assert!(r.changed && name == "Grace");
        // Undo history ends when the app changes the text
        name = "Other".into();
        d.idle(|ui| ui.text_edit(&mut name, "Name"));
        d.frame(UiInput { events: vec![InputEvent::Key(Key::Z)], modifiers: Modifiers::COMMAND, ..Default::default() }, |ui| ui.text_edit(&mut name, "Name"));
        assert_eq!(name, "Other");
    }

    #[test]
    fn composing_over_a_selection_replaces_it_only_when_committed() {
        let pre = |s: &str| InputEvent::Ime(Ime::Preedit { text: s.into(), cursor: Some((s.chars().count(), s.chars().count())) });
        // Cancelled: the selection is still there
        let mut t = String::from("abcd");
        let mut st = EditState { cursor: 3, anchor: 1, ..Default::default() };
        let r = apply_with(&mut t, &mut st, &[pre("ni")], Modifiers::NONE, false, None);
        assert!(!r.changed);
        assert_eq!(t, "abcd", "composing changes nothing yet");
        keys(&mut t, &mut st, &[pre("")], false, false);
        assert_eq!((t.as_str(), st.anchor, st.cursor), ("abcd", 1, 3));
        // Committed: one step replaced the selection
        keys(&mut t, &mut st, &[pre("ni"), InputEvent::Ime(Ime::Commit("你".into()))], false, false);
        assert_eq!(t, "a你d");
        keys(&mut t, &mut st, &[InputEvent::Key(Key::Z)], false, true);
        assert_eq!((t.as_str(), st.anchor, st.cursor), ("abcd", 1, 3), "undone at once");
        assert!(st.undo.is_empty());
    }

    #[test]
    fn escape_ends_a_one_line_edit_and_is_left_for_others_unless_it_cancels_composing() {
        let esc = [InputEvent::Key(Key::Escape)];
        // Nothing to cancel: done, and Escape goes on (to close a dialog the field is in)
        let mut t = String::from("ab");
        let mut st = at(2);
        let r = apply_with(&mut t, &mut st, &esc, Modifiers::NONE, false, None);
        assert!(r.finished && r.used.is_empty());
        // Composing: Escape cancels that, and is the field's
        let mut st = at(2);
        st.preedit = Some(("ni".into(), None));
        let r = apply_with(&mut t, &mut st, &esc, Modifiers::NONE, false, None);
        assert!(r.finished && st.preedit.is_none());
        assert_eq!(r.used, vec![0]);
        // A multiline field keeps it
        let mut st = at(2);
        let r = apply_with(&mut t, &mut st, &esc, Modifiers::NONE, true, None);
        assert_eq!(r.used, vec![0]);
        // In a frame: the field lets focus go and the Escape is left for what's drawn after it
        let mut d = Driver::new();
        let mut name = String::from("Ada");
        let f = d.idle(|ui| ui.text_edit(&mut name, "Name"));
        d.click(f.rect.center(), |ui| ui.text_edit(&mut name, "Name"));
        let mut left = Vec::new();
        let (r, _) = d.frame(UiInput { events: esc.to_vec(), ..Default::default() }, |ui| {
            let r = ui.text_edit(&mut name, "Name");
            left = ui.events().to_vec();
            r
        });
        assert!(r.lost_focus);
        assert_eq!(left, esc.to_vec());
    }

    /// A focused; a click on B (drawn after it) in one frame, then one on A in the next, before
    /// A was drawn without focus (2026-12-03): A took the click for one inside it, choosing
    /// nothing, and never said it lost focus.
    #[test]
    fn focus_leaving_and_coming_back_between_draws_is_focus_arriving() {
        use crate::input::ButtonState;
        let mut d = Driver::new();
        let (mut a, mut b) = (String::from("hello world"), String::from("foo bar"));
        let mut both = |ui: &mut Ui| {
            let ra = ui.text_edit(&mut a, "A");
            let rb = ui.text_edit(&mut b, "B");
            (ra, rb)
        };
        let (ra, rb) = d.idle(&mut both);
        d.click(ra.rect.center(), &mut both);
        let click = |p| UiInput { pointer: Some(p), primary: ButtonState { down: false, pressed: true, released: true }, ..Default::default() };
        let (on_b, _) = d.frame(click(rb.rect.center()), &mut both);
        assert!(!on_b.0.lost_focus, "A was drawn before the click on B");
        let (on_a, _) = d.frame(click(ra.rect.center()), &mut both);
        assert!(on_a.0.lost_focus, "focus left A meanwhile");
        assert!(on_a.0.has_focus);
        d.frame(UiInput { events: vec![InputEvent::Text("x".into())], ..Default::default() }, &mut both);
        assert_eq!(a, "x", "the click that gave focus back chose everything");
    }

    /// A field's own context menu borrows its focus and gives it back (2026-12-03): the field
    /// took it back for focus arriving, chose everything, and the next key replaced the text.
    /// Closed by Escape, by an item, or opened from the keyboard, the selection stays. Focus
    /// that really leaves (a click on another field) and comes back still chooses everything.
    #[test]
    fn focus_lent_to_its_context_menu_and_given_back_keeps_the_selection() {
        use crate::Harness;
        use crate::access::Role;
        type Way = fn(&mut Harness<(String, String)>);
        let ways: [Way; 3] = [
            |h| {
                h.right_click(Role::TextInput, "Name");
                h.press(Key::Escape);
            },
            |h| {
                h.right_click(Role::TextInput, "Name");
                h.click(Role::MenuItem, "Something");
            },
            |h| {
                h.shortcut(Modifiers::SHIFT, Key::F10);
                h.press(Key::Escape);
            },
        ];
        for (i, way) in ways.into_iter().enumerate() {
            let mut h = Harness::new_state(|ui, s: &mut (String, String)| {
                let r = ui.text_edit(&mut s.0, "Name");
                ui.context_menu(&r, |ui| {
                    ui.menu_item("Something");
                });
                ui.text_edit(&mut s.1, "Other");
            }, ("hello world again".to_string(), String::new()));
            h.click(Role::TextInput, "Name");
            // "again" chosen
            h.press(Key::End);
            for _ in 0..5 {
                h.shortcut(Modifiers::SHIFT, Key::Left);
            }
            way(&mut h);
            assert_eq!(h.focused().map(|n| n.label), Some("Name".to_string()), "way {i}");
            h.type_text("Z");
            assert_eq!(h.state().0, "hello world Z", "way {i}");
        }
        // Focus that left for another field (above it, clear of the menu) and came back:
        // everything chosen
        let mut h = Harness::new_state(|ui, s: &mut (String, String)| {
            ui.text_edit(&mut s.1, "Other");
            let r = ui.text_edit(&mut s.0, "Name");
            ui.context_menu(&r, |ui| {
                ui.menu_item("Something");
            });
        }, ("hello world again".to_string(), String::new()));
        h.click(Role::TextInput, "Name");
        h.press(Key::End);
        h.right_click(Role::TextInput, "Name");
        h.click(Role::TextInput, "Other");
        h.click(Role::TextInput, "Name");
        h.type_text("Z");
        assert_eq!(h.state().0, "Z");
    }

    /// A field with its own context menu, the app told when it loses focus, with "again"
    /// chosen; `menu` false stops drawing the menu.
    type Lending = (String, Vec<&'static str>, bool);
    fn lending() -> crate::Harness<'static, Lending> {
        use crate::Harness;
        use crate::access::Role;
        let mut h = Harness::new_state(|ui, s: &mut Lending| {
            let r = ui.text_edit(&mut s.0, "Name");
            if r.lost_focus {
                s.1.push("lost_focus");
            }
            if s.2 {
                ui.context_menu(&r, |ui| {
                    ui.menu_item("Something");
                });
            }
        }, ("hello world again".to_string(), Vec::new(), true));
        h.click(Role::TextInput, "Name");
        h.press(Key::End);
        for _ in 0..5 {
            h.shortcut(Modifiers::SHIFT, Key::Left);
        }
        h
    }

    /// A right-click at `p`, pressed and let go a frame each.
    fn right_click_at<S>(h: &mut crate::Harness<S>, p: crate::Vec2) {
        use crate::input::ButtonState;
        h.run(UiInput { pointer: Some(p), secondary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
        h.run(UiInput { pointer: Some(p), secondary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
    }

    /// Focus taken back from a field's own context menu by the field (2026-12-03): a click on
    /// it clear of the menu was taken for focus arriving, chose everything, and the next key
    /// replaced the text; a screen reader focusing it chose everything too. The click places
    /// the caret, and the screen reader's focus keeps the selection.
    #[test]
    fn focus_taken_back_from_its_context_menu_is_not_focus_arriving() {
        use crate::access::{AccessAction, Role};
        let mut h = lending();
        h.right_click(Role::TextInput, "Name");
        assert_eq!(h.focused().map(|n| n.role), Some(Role::Menu));
        let f = h.get(Role::TextInput, "Name").rect;
        h.click_at(vec2(f.min.x + 12.0, f.center().y));
        assert!(h.query(Role::Menu, "").is_none());
        h.type_text("Z");
        let text = h.state().0.clone();
        assert!(text.len() == 18 && text.contains('Z') && text.contains("again"), "the click placed the caret: {text:?}");
        assert_eq!(h.state().1, Vec::<&str>::new(), "it never lost focus");

        let mut h = lending();
        h.right_click(Role::TextInput, "Name");
        h.request(Role::TextInput, "Name", AccessAction::Focus);
        h.steps(2);
        h.type_text("Z");
        assert_eq!(h.state().0, "hello world Z");
        assert_eq!(h.state().1, Vec::<&str>::new());
    }

    /// A field's context menu closed by a second right-click on the field, clear of the menu, or
    /// asked for again by a screen reader while open (2026-12-03): its lent focus was left on
    /// the menu gone, the field said it lost focus, and focus given back later (Escape) was
    /// taken for arriving, choosing everything for the next key to replace. The reopened menu
    /// borrows it again, and the selection stays.
    #[test]
    fn a_context_menu_opened_again_while_open_keeps_the_field_s_focus_lent() {
        use crate::access::{AccessAction, Role};
        type Way = fn(&mut crate::Harness<Lending>);
        let ways: [Way; 3] = [
            |h| {
                let f = h.get(Role::TextInput, "Name").rect;
                right_click_at(h, vec2(f.max.x - 10.0, f.center().y));
                right_click_at(h, vec2(f.min.x + 10.0, f.center().y));
            },
            |h| {
                h.shortcut(Modifiers::SHIFT, Key::F10);
                h.right_click(Role::TextInput, "Name");
            },
            |h| {
                h.right_click(Role::TextInput, "Name");
                h.request(Role::TextInput, "Name", AccessAction::ShowContextMenu);
                h.steps(2);
            },
        ];
        for (i, way) in ways.into_iter().enumerate() {
            let mut h = lending();
            way(&mut h);
            h.step();
            assert!(matches!(h.focused().map(|n| n.role), Some(Role::Menu | Role::MenuItem)), "way {i}: open again");
            assert_eq!(h.state().1, Vec::<&str>::new(), "way {i}: focus only lent");
            h.press(Key::Escape);
            assert_eq!(h.focused().map(|n| n.label), Some("Name".to_string()), "way {i}");
            h.type_text("Z");
            assert_eq!(h.state().0, "hello world Z", "way {i}");
        }
    }

    /// A field's context menu the app stops drawing (2026-12-03): focus was left on the menu,
    /// then on nothing, the field said it lost focus, and keys went nowhere. It goes back to the
    /// field, which keeps its selection.
    #[test]
    fn a_context_menu_no_longer_drawn_gives_the_field_its_focus_back() {
        use crate::access::Role;
        let mut h = lending();
        h.right_click(Role::TextInput, "Name");
        h.state_mut().2 = false;
        h.steps(4);
        assert_eq!(h.focused().map(|n| n.label), Some("Name".to_string()));
        assert_eq!(h.state().1, Vec::<&str>::new());
        h.type_text("Z");
        assert_eq!(h.state().0, "hello world Z");
    }

    /// A screen reader setting the caret, or the text, or the app changing the text, starts a
    /// new column for Up and Down (2026-12-03: Down after a screen reader put the caret at the
    /// start went to the column the keys had last gone down in).
    #[test]
    fn the_caret_set_by_a_screen_reader_or_the_app_goes_down_from_its_own_column() {
        use crate::Harness;
        use crate::access::{AccessAction, Role};
        for way in 0..3 {
            let mut h = Harness::new_state(|ui, s: &mut String| {
                ui.text_edit_multiline(s, "Notes", 4);
            }, "aaaaaaaaaa\nb\ncccccccccc".to_string());
            h.click(Role::MultilineTextInput, "Notes");
            h.shortcut(Modifiers::COMMAND, Key::Home);
            // To the end of the first line, then down: going down in its last column
            h.press(Key::End);
            h.press(Key::Down);
            let want = match way {
                0 => {
                    h.request(Role::MultilineTextInput, "Notes", AccessAction::SetTextSelection(0, 0));
                    h.press(Key::Down);
                    11
                }
                1 => {
                    // The caret at the end of the text set, on "b"
                    h.request(Role::MultilineTextInput, "Notes", AccessAction::SetValue("cccccccccccc\nb".into()));
                    h.press(Key::Up);
                    1
                }
                _ => {
                    // The caret stays where it was, at the end of "b"
                    *h.state_mut() = "aaaaaaaaaa\nb\ncccccccccc!".to_string();
                    h.step();
                    h.press(Key::Down);
                    14
                }
            };
            let sel = h.get(Role::MultilineTextInput, "Notes").text_selection;
            assert_eq!(sel, Some((want, want)), "way {way}");
        }
    }

    /// A click on a field in the frame after Tab focused it (2026-12-03: input queued before a
    /// frame comes as exactly these two) places the caret, as one a frame later does: it was
    /// taken for the click giving focus, leaving everything chosen for the next key to replace.
    /// The click that gives focus still chooses everything.
    #[test]
    fn a_click_the_frame_after_tab_focused_a_field_places_the_caret() {
        use crate::input::ButtonState;
        let click = |p| UiInput { pointer: Some(p), primary: ButtonState { down: false, pressed: true, released: true }, ..Default::default() };
        let x = || UiInput { events: vec![InputEvent::Text("x".into())], ..Default::default() };
        for idle in [false, true] {
            let mut d = Driver::new();
            let mut a = String::from("hello world");
            let f = d.idle(|ui| ui.text_edit(&mut a, "A"));
            d.frame(UiInput { events: vec![InputEvent::Key(Key::Tab)], ..Default::default() }, |ui| ui.text_edit(&mut a, "A"));
            if idle {
                d.idle(|ui| ui.text_edit(&mut a, "A"));
            }
            d.frame(click(vec2(f.rect.min.x + 30.0, f.rect.center().y)), |ui| ui.text_edit(&mut a, "A"));
            d.frame(x(), |ui| ui.text_edit(&mut a, "A"));
            assert!(a.len() == 12 && a.contains('x'), "idle {idle}: {a:?}");
        }
        let mut d = Driver::new();
        let mut a = String::from("hello world");
        let f = d.idle(|ui| ui.text_edit(&mut a, "A"));
        d.frame(click(vec2(f.rect.min.x + 30.0, f.rect.center().y)), |ui| ui.text_edit(&mut a, "A"));
        d.frame(x(), |ui| ui.text_edit(&mut a, "A"));
        assert_eq!(a, "x");
    }

    #[test]
    fn a_field_losing_focus_while_composing_keeps_its_selected_text() {
        let mut d = Driver::new();
        let mut name = String::from("Ada");
        let f = d.idle(|ui| ui.text_edit(&mut name, "Name"));
        // The click that focuses selects it all
        d.click(f.rect.center(), |ui| ui.text_edit(&mut name, "Name"));
        let pre = InputEvent::Ime(Ime::Preedit { text: "ni".into(), cursor: Some((2, 2)) });
        let (r, _) = d.frame(UiInput { events: vec![pre], ..Default::default() }, |ui| ui.text_edit(&mut name, "Name"));
        assert!(!r.changed);
        d.frame(UiInput { events: vec![InputEvent::Key(Key::Escape)], ..Default::default() }, |ui| ui.text_edit(&mut name, "Name"));
        assert_eq!(name, "Ada");
    }

    #[test]
    fn word_moves_and_double_clicks_keep_accents_on_their_letters() {
        // e and a combining accent, then a word after
        let t = "e\u{0301}e\u{0301} x\u{0301}y";
        assert_eq!(next_word(t, 0), 4, "over both accented letters");
        assert_eq!(prev_word(t, 4), 0);
        assert_eq!(prev_word(t, t.chars().count()), 5);
        assert_eq!(word_at(t, 1), (0, 4));
        assert_eq!(word_at(t, 6), (5, 8));
        let mut text = String::from("e\u{0301}e\u{0301} b");
        let mut st = at(0);
        keys(&mut text, &mut st, &[InputEvent::Key(Key::Delete)], false, true);
        assert_eq!(text, " b", "Ctrl+Delete takes the accents with the word");
        // A mark after punctuation stays with it
        assert_eq!(word_at("a.\u{0301}b", 1), (1, 3));
    }

    #[test]
    fn ctrl_right_and_ctrl_delete_keep_flag_halves_joined_to_a_cluster_across_a_block() {
        // A letter, 126 marks and a joiner (ending at byte 256), then two flag halves joined to it
        let line = format!("a{}\u{200d}\u{1F1FA}\u{1F1FA} next", "\u{301}".repeat(126));
        assert_eq!(next_word_at(&line, 0), 264, "Ctrl+Right");
        let mut text = line.clone();
        let mut st = at(0);
        keys(&mut text, &mut st, &[InputEvent::Key(Key::Delete)], false, true);
        assert_eq!(text, " next", "Ctrl+Delete takes the whole cluster");
    }

    #[test]
    fn a_multiline_field_scrolls_to_its_caret_for_clicks_and_the_input_method() {
        let mut d = Driver::new();
        let mut t: String = (0..10).map(|i| format!("l{i}")).collect::<Vec<_>>().join("\n");
        let field = |ui: &mut Ui, t: &mut String| ui.text_edit_multiline(t, "Notes", 3);
        let f = d.idle(|ui| field(ui, &mut t));
        d.click(f.rect.center(), |ui| field(ui, &mut t));
        let (_, out) = d.frame(UiInput { events: vec![InputEvent::Key(Key::End)], modifiers: Modifiers::COMMAND, ..Default::default() }, |ui| field(ui, &mut t));
        let ime = out.ime.expect("the input method goes by the caret");
        assert!(f.rect.contains(ime.rect.center()), "the last line is scrolled into view");
        // A click on the row shown there is on the last line
        d.click(vec2(f.rect.min.x + 8.0, ime.rect.center().y), |ui| field(ui, &mut t));
        let (_, out) = d.frame(UiInput::default(), |ui| field(ui, &mut t));
        let (_, cursor) = out.access.find(Role::MultilineTextInput, "Notes").unwrap().text_selection.unwrap();
        assert!(cursor >= t.find("l9").unwrap(), "{cursor}");
    }

    /// The wheel over a field of more lines than it shows scrolls them, without its caret moving: 2026-12-11, a long
    /// commit message couldn't be read past its first rows.
    #[test]
    fn the_wheel_scrolls_a_multiline_fields_text() {
        let mut d = Driver::new();
        let mut t: String = (0..10).map(|i| format!("l{i}")).collect::<Vec<_>>().join("\n");
        let field = |ui: &mut Ui, t: &mut String| ui.text_edit_multiline(t, "Notes", 3);
        let f = d.idle(|ui| field(ui, &mut t));
        // (Focused, its caret at the start, its first rows shown)
        d.click(f.rect.center(), |ui| field(ui, &mut t));
        d.frame(UiInput { events: vec![InputEvent::Key(Key::Home)], modifiers: Modifiers::COMMAND, ..Default::default() }, |ui| field(ui, &mut t));
        for _ in 0..3 {
            d.frame(UiInput { pointer: Some(f.rect.center()), wheel: vec2(0.0, -400.0), ..Default::default() }, |ui| field(ui, &mut t));
        }
        // (A click on its top row now is on a line past the first three)
        d.click(vec2(f.rect.min.x + 8.0, f.rect.min.y + 6.0), |ui| field(ui, &mut t));
        let (_, out) = d.frame(UiInput::default(), |ui| field(ui, &mut t));
        let (_, cursor) = out.access.find(Role::MultilineTextInput, "Notes").unwrap().text_selection.unwrap();
        assert!(cursor >= t.find("l3").unwrap(), "the text scrolled: {cursor}");
    }

    #[test]
    fn a_disabled_field_takes_no_edits_from_keys_screen_readers_or_input_methods() {
        // (The text, and whether the field is enabled)
        let mut h = crate::harness::Harness::new_state(|ui, (t, on): &mut (String, bool)| {
            ui.add_enabled(*on, |ui| ui.text_edit(t, "Name"));
        }, (String::from("Ada"), true));
        h.click(Role::TextInput, "Name");
        h.events(vec![InputEvent::Ime(Ime::Preedit { text: "ni".into(), cursor: Some((2, 2)) })], Modifiers::NONE);
        // Disabled while it has focus, composing
        h.state_mut().1 = false;
        h.step();
        h.type_text("X");
        h.events(vec![InputEvent::Ime(Ime::Commit("你".into()))], Modifiers::NONE);
        h.request(Role::TextInput, "Name", AccessAction::SetValue("Grace".into()));
        assert_eq!(h.state().0, "Ada");
        let n = h.get(Role::TextInput, "Name");
        assert!(!n.focused && n.disabled);
        // Enabled again, nothing composed is left over
        h.state_mut().1 = true;
        h.click(Role::TextInput, "Name");
        h.events(vec![InputEvent::Ime(Ime::Commit("B".into()))], Modifiers::NONE);
        assert_eq!(h.state().0, "B", "focus selected it all; the commit replaced it");
    }

    #[test]
    fn a_screen_reader_setting_the_same_value_makes_no_step() {
        let mut h = crate::harness::Harness::new_state(|ui, t: &mut String| {
            ui.text_edit(t, "Name");
        }, String::from("Ada"));
        h.click(Role::TextInput, "Name");
        h.shortcut(Modifiers::NONE, Key::End);
        h.type_text("X");
        h.shortcut(Modifiers::COMMAND, Key::Z);
        assert_eq!(h.state(), "Ada");
        h.request(Role::TextInput, "Name", AccessAction::SetValue("Ada".into()));
        h.shortcut(Modifiers::COMMAND, Key::Y);
        assert_eq!(h.state(), "AdaX", "the step undone is still there to redo");
    }

    #[test]
    fn a_screen_reader_selects_text_in_a_field() {
        let mut h = crate::harness::Harness::new_state(|ui, t: &mut String| {
            ui.text_edit(t, "Name");
        }, String::from("Grace"));
        h.request(Role::TextInput, "Name", AccessAction::SetTextSelection(1, 3));
        let n = h.get(Role::TextInput, "Name");
        assert!(n.focused);
        assert_eq!(n.text_selection, Some((1, 3)), "not everything, as focus arriving would select");
        h.type_text("X");
        assert_eq!(h.state().as_str(), "GXce");
    }

    #[test]
    fn a_screen_readers_selection_never_splits_a_letter_from_its_accent() {
        let mut h = crate::harness::Harness::new_state(|ui, t: &mut String| {
            ui.text_edit(t, "Name");
        }, String::from("ae\u{301}b"));
        // Between the e and its accent
        h.request(Role::TextInput, "Name", AccessAction::SetTextSelection(2, 9));
        assert_eq!(h.get(Role::TextInput, "Name").text_selection, Some((1, 4)), "snapped back, and to the end");
        h.request(Role::TextInput, "Name", AccessAction::SetTextSelection(2, 2));
        h.press(Key::Delete);
        assert_eq!(h.state().as_str(), "ab", "the accent goes with its letter");
        // The app puts an accent where the caret was: it moves to the letter's start
        *h.state_mut() = String::from("e\u{301}x");
        h.step();
        assert_eq!(h.get(Role::TextInput, "Name").text_selection, Some((0, 0)));
        h.type_text("Z");
        assert_eq!(h.state().as_str(), "Ze\u{301}x");
    }

    #[test]
    fn a_double_click_on_a_words_last_letter_selects_the_word_not_the_space() {
        let mut h = crate::harness::Harness::new_state(|ui, t: &mut String| {
            ui.text_edit(t, "Name");
        }, String::from("one two"));
        let n = h.get(Role::TextInput, "Name");
        let row = &n.text_rows[0];
        // The right half of the e, nearer the caret after it
        let e = row.spans[2];
        let p = vec2(e[0] + (e[1] - e[0]) * 0.8, row.rect.center().y);
        h.click_at(p).click_at(p);
        assert_eq!(h.get(Role::TextInput, "Name").text_selection, Some((0, 3)));
        h.type_text("1");
        assert_eq!(h.state().as_str(), "1 two");
    }

    #[test]
    fn a_field_tells_screen_readers_where_its_rows_and_characters_are() {
        let mut h = crate::harness::Harness::new_state(|ui, t: &mut String| {
            ui.text_edit_multiline(t, "Notes", 3);
        }, String::from("ab\ncde"));
        let n = h.get(Role::MultilineTextInput, "Notes");
        let rows: Vec<(usize, usize, bool)> = n.text_rows.iter().map(|r| (r.char_start, r.spans.len(), r.rtl)).collect();
        assert_eq!(rows, vec![(0, 2, false), (3, 3, false)]);
        assert!(n.text_rows.iter().all(|r| n.rect.contains(r.rect.center())), "inside the field");
        // While an input method composes, what's drawn isn't the text
        h.click(Role::MultilineTextInput, "Notes");
        h.events(vec![InputEvent::Ime(Ime::Preedit { text: "ni".into(), cursor: Some((2, 2)) })], Modifiers::NONE);
        assert!(h.get(Role::MultilineTextInput, "Notes").text_rows.is_empty());
    }

    #[test]
    fn while_composing_enter_backspace_and_delete_are_the_input_methods() {
        let pre = InputEvent::Ime(Ime::Preedit { text: "ni".into(), cursor: Some((2, 2)) });
        for multiline in [false, true] {
            let mut t = String::from("ab");
            let mut st = at(1);
            let ev = [pre.clone(), InputEvent::Key(Key::Enter), InputEvent::Key(Key::Backspace), InputEvent::Key(Key::Delete)];
            let r = apply_with(&mut t, &mut st, &ev, Modifiers::NONE, multiline, None);
            assert_eq!((t.as_str(), r.changed, r.finished), ("ab", false, false), "{multiline}: nothing under what's composed changed");
            assert_eq!(r.used, vec![0, 1, 2, 3]);
            assert!(st.preedit.is_some());
        }
    }

    use crate::widgets::code_editor::take_count;

    #[test]
    fn undo_keeps_what_edits_replaced_not_copies_of_the_text() {
        let big = "x".repeat(1_000_000);
        let mut t = big.clone();
        let mut st = at(t.len());
        for _ in 0..100 {
            // A word typed after a space: a step each
            keys(&mut t, &mut st, &typed(" w"), false, false);
        }
        assert_eq!(st.undo.len(), 101, "the first space, then a word and the space after it a step");
        let held: usize = st.undo.iter().map(Step::bytes).sum();
        assert!(held < 1_000 && held == st.undo_bytes, "{held}");
        let typed_text = t.clone();
        while undo(&mut t, &mut st) {}
        assert_eq!(t, big, "undone to the start");
        while redo(&mut t, &mut st) {}
        assert_eq!(t, typed_text, "and redone");
        // Big pastes: the oldest steps go once they hold too much
        let chunk = "y".repeat(UNDO_BYTES / 3);
        for _ in 0..8 {
            keys(&mut t, &mut st, &[InputEvent::Paste(chunk.clone())], false, false);
        }
        let held: usize = st.undo.iter().chain(&st.redo).map(Step::bytes).sum();
        assert!(held == st.undo_bytes && held <= UNDO_BYTES, "{held}");
        let before = t.clone();
        assert!(undo(&mut t, &mut st));
        assert_eq!(t.len(), before.len() - chunk.len(), "the last paste undoes");
    }

    #[test]
    fn random_edits_undo_back_to_the_start_and_redo_to_the_end() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut r = |k: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % k as u64) as usize
        };
        let pieces = ["a", "é", "e\u{301}", "\u{301}", "👍🏽", " ", "\n", "x\u{302}", "\u{1F1FA}", ".", "字"];
        let keys_ = [Key::Left, Key::Right, Key::Home, Key::End, Key::Up, Key::Down, Key::Backspace, Key::Delete, Key::Enter, Key::A, Key::X, Key::Z, Key::Y];
        for round in 0..400 {
            let mut t: String = (0..r(12)).map(|_| pieces[r(pieces.len())]).collect();
            let mut st = at(0);
            let multiline = r(2) == 0;
            for step in 0..30 {
                let ev = match r(5) {
                    // (An empty clipboard now and then)
                    0 => InputEvent::Paste(pieces[r(pieces.len())].repeat(r(3))),
                    1 | 2 => InputEvent::Text(pieces[r(pieces.len())].into()),
                    _ => InputEvent::Key(keys_[r(keys_.len())]),
                };
                let m = Modifiers { shift: r(3) == 0, command: r(3) == 0, ..Default::default() };
                let empty_paste = ev == InputEvent::Paste(String::new());
                let before = (t.clone(), st.cursor, st.anchor, st.undo.len(), st.redo.len());
                let changed = apply_with(&mut t, &mut st, &[ev], m, multiline, Some(80.0)).changed;
                let at = format!("round {round}, step {step}");
                if empty_paste {
                    assert!(!changed && before == (t.clone(), st.cursor, st.anchor, st.undo.len(), st.redo.len()), "{at}: an empty paste changed {:?}", before.0);
                }
                for p in [st.cursor, st.anchor] {
                    assert!(t.is_char_boundary(p) && snap(&t, p) == p, "{at}: {p} inside a cluster of {t:?}");
                }
                let held: usize = st.undo.iter().chain(&st.redo).map(Step::bytes).sum();
                assert_eq!(held, st.undo_bytes, "{at}: the bytes held counted");
            }
            while redo(&mut t, &mut st) {}
            let last = t.clone();
            let mut back = t.clone();
            let mut sb = EditState { undo: st.undo.clone(), redo: Vec::new(), ..Default::default() };
            while undo(&mut back, &mut sb) {}
            while redo(&mut back, &mut sb) {}
            assert_eq!(back, last, "round {round}: undone and redone, the same");
        }
    }

    #[test]
    fn a_fields_idle_frames_and_caret_moves_lay_out_and_copy_none_of_its_text() {
        let text = "word ".repeat(10_000);
        let mut h = crate::harness::Harness::new_state(|ui, t: &mut String| {
            ui.text_edit_multiline(t, "Notes", 5);
        }, text.clone());
        h.click(Role::MultilineTextInput, "Notes");
        h.shortcut(Modifiers::COMMAND, Key::End);
        h.step();
        for c in [Count::FieldLaidOut, Count::FieldCopied, Count::Scanned, Count::FieldGlyphs, Count::FieldHighlighted] {
            take_count(c);
        }
        let quads = h.step().quads.len();
        assert!(quads > 20, "the rows in view are drawn: {quads} quads");
        let glyphs = take_count(Count::FieldGlyphs);
        assert!(glyphs < 2_000, "and only those gone through: {glyphs} glyphs");
        assert_eq!(take_count(Count::FieldLaidOut), 0, "an idle frame lays nothing out");
        assert!(take_count(Count::FieldCopied) <= MOST_SPOKEN, "nor copies the text");
        for k in [Key::Left, Key::Left, Key::Right, Key::Home, Key::End, Key::Up, Key::Down] {
            h.press(k);
        }
        h.shortcut(Modifiers::COMMAND, Key::Left);
        assert_eq!(take_count(Count::FieldLaidOut), 0, "nor do the caret's moves");
        assert!(take_count(Count::Scanned) < 10_000, "which read only around the caret");
        let copied = take_count(Count::FieldCopied);
        assert!(copied <= 16 * MOST_SPOKEN, "{copied}: the part screen readers get, each of the 16 frames");
        // Screen readers get the part around the caret, and where the caret is in it
        let n = h.get(Role::MultilineTextInput, "Notes");
        let value = n.value.unwrap_or_default();
        assert_eq!(value.len(), MOST_SPOKEN);
        let (_, caret) = n.text_selection.unwrap();
        assert!(value[..caret].ends_with("word word ") && caret > MOST_SPOKEN / 2 - 50, "{caret}");
        assert!(!n.text_rows.is_empty() && n.text_rows.iter().all(|r| r.char_start <= value.len()));
        // Typing lays it out again once, and changes only what was typed
        h.type_text("Z");
        assert_eq!(take_count(Count::FieldLaidOut), 1);
        let t = h.state().clone();
        assert_eq!(t.len(), text.len() + 1);
        assert_eq!(t.replace('Z', ""), text);
        let at = t.find('Z').unwrap();
        assert!(t[..at].ends_with("word ") || t[..at].ends_with("wor"), "{}", &t[at - 10..at]);
        // A screen reader setting the value sets that part
        h.request(Role::MultilineTextInput, "Notes", AccessAction::SetValue("part".into()));
        assert_eq!(h.state().len(), text.len() + 1 - MOST_SPOKEN + 4);
        // All of it selected: only the selection of the rows in view is drawn
        h.shortcut(Modifiers::COMMAND, Key::A);
        take_count(Count::FieldHighlighted);
        h.step();
        let lit = take_count(Count::FieldHighlighted);
        assert!(lit > 0 && lit < 50, "{lit} rectangles of the selection drawn");
    }

    #[test]
    fn home_never_puts_the_caret_between_a_line_break_and_a_mark_joined_to_it() {
        // The second row starts with an accent, which goes with the line break before it
        let mut t = String::from("a\n\u{301}b");
        let mut st = at(t.len());
        apply_with(&mut t, &mut st, &[InputEvent::Key(Key::Home)], Modifiers::NONE, true, None);
        assert_eq!(st.cursor, 4, "after the accent, before the b");
        apply_with(&mut t, &mut st, &[InputEvent::Text("x".into())], Modifiers::NONE, true, None);
        assert_eq!(t, "a\n\u{301}xb");
    }

    fn field<'a>(text: &str, multiline: bool) -> crate::harness::Harness<'a, String> {
        crate::harness::Harness::new_state(
            move |ui, t: &mut String| {
                if multiline {
                    ui.text_edit_multiline(t, "Notes", 4);
                } else {
                    ui.text_edit(t, "Notes");
                }
            },
            String::from(text),
        )
    }

    fn role(multiline: bool) -> Role {
        if multiline { Role::MultilineTextInput } else { Role::TextInput }
    }

    /// Where the caret before character `i` of row `row` goes, as the field tells screen readers.
    fn caret_point(h: &crate::harness::Harness<'_, String>, multiline: bool, row: usize, i: usize) -> Vec2 {
        let n = h.get(role(multiline), "Notes");
        let r = &n.text_rows[row];
        let x = if i < r.spans.len() { r.spans[i][0] + 0.5 } else { r.rect.max.x + 4.0 };
        vec2(x, r.rect.center().y)
    }

    #[test]
    fn typing_with_the_button_held_types_where_the_caret_is() {
        let mut h = field("xyz\nq", true);
        h.click(Role::MultilineTextInput, "Notes");
        let p = caret_point(&h, true, 0, 3);
        h.drag_hold(p, p);
        h.type_text("\na");
        h.release_at(p);
        assert_eq!(h.state(), "xyz\na\nq");
    }

    #[test]
    fn keys_pressed_during_a_drag_are_not_undone_until_the_pointer_moves() {
        // Typing over what was dragged over
        let mut h = field("hello world", false);
        h.click(Role::TextInput, "Notes");
        let (from, to) = (caret_point(&h, false, 0, 6), caret_point(&h, false, 0, 11));
        h.drag_hold(from, to);
        h.type_text("ab");
        h.release_at(to);
        assert_eq!(h.state(), "hello ab");
        // Ctrl+A with the button held selects everything, and holding on keeps it
        let mut h = field("hello world", false);
        h.click(Role::TextInput, "Notes");
        h.drag_hold(from, from);
        h.shortcut(Modifiers::COMMAND, Key::A);
        h.steps(2);
        assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((0, 11)));
        // and the pointer moving on after it doesn't undo it either
        h.release_at(caret_point(&h, false, 0, 3));
        assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((0, 11)));
        // A key moving the caret, the button held still
        let mut h = field("hello world", false);
        h.click(Role::TextInput, "Notes");
        h.drag_hold(from, from);
        h.press(Key::End);
        h.release_at(from);
        h.press(Key::Left);
        assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((10, 10)), "End was kept");
        // A screen reader setting the selection with the button held, the pointer moving on
        let mut h = field("hello world", false);
        h.click(Role::TextInput, "Notes");
        h.drag_hold(from, from);
        h.request(Role::TextInput, "Notes", AccessAction::SetTextSelection(0, 2));
        h.release_at(to);
        assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((0, 2)));
    }

    #[test]
    fn a_drag_that_focuses_a_field_selects_from_where_it_was_pressed() {
        let mut h = field("hello world", false);
        let (from, to) = (caret_point(&h, false, 0, 6), caret_point(&h, false, 0, 11));
        h.drag_at(from, to + vec2(20.0, 0.0), 4);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("world"));
        // A click that focuses it, not dragged, still selects everything, held still a while
        // or not
        let mut h = field("hello world", false);
        h.click_at(from);
        assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((0, 11)));
        let mut h = field("hello world", false);
        h.drag_hold(from, from);
        h.steps(3);
        h.release_at(from);
        assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((0, 11)), "held");
    }

    #[test]
    fn a_click_that_focuses_a_long_field_selects_everything_though_the_field_scrolls() {
        // The press selects everything and scrolls to its end, which puts another byte under the
        // pointer: that isn't a drag, quick or held
        for (text, multiline) in [("word ".repeat(80), false), ("a few words that wrap in the field ".repeat(60), true)] {
            let role = if multiline { Role::MultilineTextInput } else { Role::TextInput };
            let all = |h: &crate::harness::Harness<'_, String>| {
                let n = h.get(role, "Notes");
                (n.text_selection, n.value.map_or(0, |v| v.chars().count()))
            };
            let mut h = field(&text, multiline);
            h.step();
            let n = h.get(role, "Notes");
            let p = vec2(n.rect.min.x + 40.0, n.rect.min.y + 12.0);
            h.click_at(p);
            let (sel, len) = all(&h);
            assert_eq!(sel, Some((0, len)), "clicked, multiline {multiline}");
            let mut h = field(&text, multiline);
            h.step();
            h.drag_hold(p, p);
            h.release_at(p);
            let (sel, len) = all(&h);
            assert_eq!(sel, Some((0, len)), "held, multiline {multiline}");
            // Moved on from the press, it's a drag that selects from where it was pressed
            let mut h = field(&text, multiline);
            h.step();
            h.drag_hold(p, p + vec2(30.0, 0.0));
            h.release_at(p + vec2(30.0, 0.0));
            let (sel, len) = all(&h);
            assert_ne!(sel, Some((0, len)), "dragged, multiline {multiline}");
        }
    }

    #[test]
    fn the_app_replacing_the_text_while_the_focusing_press_is_held_ends_the_drag() {
        // Pressed far into a long text and held: the drag would select from there once moved
        let down = crate::input::ButtonState { down: true, pressed: false, released: false };
        let pressed = crate::input::ButtonState { down: true, pressed: true, released: false };
        for (key, want) in [(Key::C, "hi"), (Key::Backspace, ""), (Key::Delete, "")] {
            let mut h = field("hello world, a long text", false);
            h.step();
            let n = h.get(Role::TextInput, "Notes");
            let (p, q) = (vec2(n.rect.min.x + 150.0, n.rect.center().y), vec2(n.rect.min.x + 4.0, n.rect.center().y));
            h.hover_at(p);
            h.run(UiInput { pointer: Some(p), primary: pressed, ..Default::default() });
            // The app replaces it with a shorter text (a reload, a value normalised)
            *h.state_mut() = String::from("hi");
            h.run(UiInput { pointer: Some(q), primary: down, modifiers: if key == Key::C { Modifiers::COMMAND } else { Modifiers::NONE }, events: vec![InputEvent::Key(key)], ..Default::default() });
            h.run(UiInput { pointer: Some(q), primary: crate::input::ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
            if key == Key::C {
                assert_eq!(h.take_copied().as_deref(), Some(want), "everything of the new text was selected");
                // and the pointer moving on didn't select from where it was pressed in the old
                assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((0, 2)));
            } else {
                assert_eq!(h.state(), want, "{key:?}");
            }
        }
    }

    #[test]
    fn a_selection_key_with_the_focusing_press_held_ends_the_drag_even_changing_nothing() {
        // Everything is selected by the press that focuses it; Ctrl+A selects it again
        let mut h = field("hello world", false);
        h.step();
        let p = caret_point(&h, false, 0, 3);
        h.drag_hold(p, p);
        assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((0, 11)));
        h.shortcut(Modifiers::COMMAND, Key::A);
        h.hover_at(p + vec2(20.0, 0.0));
        h.release_at(p + vec2(20.0, 0.0));
        assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((0, 11)), "Ctrl+A was kept");
    }

    #[test]
    fn a_drag_held_past_the_field_asks_for_frames_to_scroll_with_reduce_motion() {
        let mut h = field(&"word ".repeat(80), false);
        h.ctx().theme.reduce_motion = true;
        // (No tooltip waiting on the pointer held still)
        h.ctx().theme.tooltip_delay = f64::INFINITY;
        h.click(Role::TextInput, "Notes");
        let n = h.get(Role::TextInput, "Notes");
        let inside = vec2(n.rect.min.x + 20.0, n.rect.center().y);
        h.steps(40);
        // Held still in the text: nothing to do, no frame asked for
        h.drag_hold(inside, inside);
        assert!(!h.step().needs_repaint, "held still in the text");
        // Held still past its left end (scrolled to the end, by the click that focused it): it
        // scrolls back, a step each frame
        h.hover_at(vec2(n.rect.min.x - 20.0, n.rect.center().y));
        assert!(h.step().needs_repaint, "held past the field");
        let before = h.get(Role::TextInput, "Notes").text_selection;
        h.steps(5);
        assert_ne!(h.get(Role::TextInput, "Notes").text_selection, before, "it went on selecting");
        h.release_at(inside);
    }

    #[test]
    fn a_click_while_composing_places_the_caret_in_the_text_drawn() {
        for (shown_before, want) in [("abWWWWWc", "abcWWWWWd"), ("abWW", "abWWWWWcd")] {
            let mut h = field("abcd", false);
            h.click(Role::TextInput, "Notes");
            h.press(Key::End).press(Key::Left).press(Key::Left);
            h.events(vec![InputEvent::Ime(Ime::Preedit { text: "WWWWW".into(), cursor: Some((5, 5)) })], Modifiers::NONE);
            let n = h.get(Role::TextInput, "Notes");
            let size = h.ctx().theme.text_size;
            let pad = h.ctx().theme.button_padding.x.min(6.0);
            let x = h.ctx().fonts.measure(shown_before, FontId::DEFAULT, size).x;
            // (Long enough after the last click not to make a double click)
            h.steps(40);
            h.click_at(vec2(n.rect.min.x + pad + x + 0.5, n.rect.center().y));
            h.events(vec![InputEvent::Ime(Ime::Commit("WWWWW".into()))], Modifiers::NONE);
            assert_eq!(h.state(), want, "clicked after {shown_before:?} as drawn");
        }
    }

    #[test]
    fn a_drag_while_composing_moves_the_caret_and_holds_still_with_the_pointer() {
        // Composing at the caret after "ab"; pressed there and dragged to after "abWWcde" as
        // drawn, then held still
        let mut h = field("abcdefghijklmnopqrstuvwxyz", false);
        h.click(Role::TextInput, "Notes");
        h.press(Key::Home).press(Key::Right).press(Key::Right);
        h.events(vec![InputEvent::Ime(Ime::Preedit { text: "WW".into(), cursor: Some((2, 2)) })], Modifiers::NONE);
        h.steps(40);
        let n = h.get(Role::TextInput, "Notes");
        let size = h.ctx().theme.text_size;
        let pad = h.ctx().theme.button_padding.x.min(6.0);
        let mut x = |s: &str| n.rect.min.x + pad + h.ctx().fonts.measure(s, FontId::DEFAULT, size).x + 0.5;
        let (from, to) = (vec2(x("ab"), n.rect.center().y), vec2(x("abWWcde"), n.rect.center().y));
        h.drag_hold(from, to);
        h.steps(8);
        h.release_at(to);
        // What's composed lands where the pointer is, replacing nothing
        h.events(vec![InputEvent::Ime(Ime::Commit("WW".into()))], Modifiers::NONE);
        assert_eq!(h.state(), "abcdeWWfghijklmnopqrstuvwxyz");
    }

    #[test]
    fn an_input_methods_caret_past_what_it_composes_is_kept_at_its_end() {
        let mut h = field("ab", false);
        h.click(Role::TextInput, "Notes");
        h.press(Key::End);
        h.events(vec![InputEvent::Ime(Ime::Preedit { text: "ni".into(), cursor: Some((usize::MAX, usize::MAX)) })], Modifiers::NONE);
        h.events(vec![InputEvent::Ime(Ime::Commit("ni".into()))], Modifiers::NONE);
        assert_eq!(h.state(), "abni");
    }

    #[test]
    fn two_quick_clicks_far_apart_are_not_a_double_click() {
        let mut h = field("one two", false);
        h.click(Role::TextInput, "Notes");
        h.steps(40);
        let (a, b) = (caret_point(&h, false, 0, 1), caret_point(&h, false, 0, 5));
        h.click_at(a).press(Key::Right).click_at(b);
        assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((5, 5)), "a caret, not the word");
        h.click_at(b);
        assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((4, 7)), "again there: the word");
    }

    #[test]
    fn a_triple_click_selects_the_line() {
        // (Before, a triple click was a second double click, selecting the word again)
        let mut h = field("one two\nthree four", true);
        h.click(Role::MultilineTextInput, "Notes");
        h.steps(40);
        let p = caret_point(&h, true, 1, 7);
        h.click_at(p).click_at(p);
        assert_eq!(h.get(Role::MultilineTextInput, "Notes").text_selection, Some((14, 18)), "a double click: the word");
        h.click_at(p);
        assert_eq!(h.get(Role::MultilineTextInput, "Notes").text_selection, Some((8, 18)), "a triple click: the line");
        let mut h = field("one two", false);
        h.click(Role::TextInput, "Notes");
        h.steps(40);
        let p = caret_point(&h, false, 0, 1);
        h.click_at(p).click_at(p).click_at(p);
        assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((0, 7)), "a field's text");
    }

    /// The middle of character `i` of the field's first row: a pointer moving across it moves
    /// the caret from before the character to after it.
    fn char_middle(h: &crate::harness::Harness<'_, String>, i: usize) -> Vec2 {
        let n = h.get(Role::TextInput, "Notes");
        let r = &n.text_rows[0];
        vec2((r.spans[i][0] + r.spans[i][1]) / 2.0, r.rect.center().y)
    }

    #[test]
    fn a_tremor_between_press_and_release_keeps_a_click_and_a_double_click() {
        // A pointer moving 1 point across a character's middle, held, is no drag: the click is
        // a caret, not that character selected, and the next click makes a double click
        for i in 0..5 {
            let mut h = field("hello world", false);
            h.click(Role::TextInput, "Notes");
            h.steps(40);
            let m = char_middle(&h, i);
            let (a, b) = (m - vec2(0.5, 0.0), m + vec2(0.5, 0.0));
            h.drag_at(a, b, 1);
            let (x, y) = h.get(Role::TextInput, "Notes").text_selection.unwrap();
            assert_eq!(x, y, "character {i}: a caret, not a selection");
            h.click_at(b);
            assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((0, 5)), "character {i}: the word");
        }
        // Past the drag threshold it is a drag
        let mut h = field("hello world", false);
        h.click(Role::TextInput, "Notes");
        h.steps(40);
        h.drag_at(caret_point(&h, false, 0, 0), caret_point(&h, false, 0, 5), 3);
        assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((0, 5)));
    }

    #[test]
    fn a_focusing_press_moved_a_little_selects_everything_and_its_drag_selects_what_it_moves_over() {
        for (text, multiline) in [("word ".repeat(80), false), ("a few words that wrap in the field ".repeat(60), true)] {
            let role = if multiline { Role::MultilineTextInput } else { Role::TextInput };
            let start = |h: &mut crate::harness::Harness<'_, String>| {
                h.step();
                let n = h.get(role, "Notes");
                vec2(n.rect.min.x + 40.0, n.rect.min.y + 12.0)
            };
            let sel = |h: &crate::harness::Harness<'_, String>| h.get(role, "Notes").text_selection.unwrap();
            let len = text.len();
            // Within the threshold: still the click that selects everything
            for d in [vec2(3.0, 0.0), vec2(0.0, 3.0)] {
                let mut h = field(&text, multiline);
                let p = start(&mut h);
                h.drag_at(p, p + d, 2);
                assert_eq!(sel(&h), (0, len), "moved {d:?}, multiline {multiline}");
            }
            // Past it, a drag over what was under the pointer when pressed, not on from where
            // the field scrolled to (down, in a field of one row, is to its end)
            let moves: &[Vec2] = if multiline { &[vec2(6.0, 0.0), vec2(0.0, 6.0)] } else { &[vec2(6.0, 0.0)] };
            for &d in moves {
                let mut h = field(&text, multiline);
                let p = start(&mut h);
                h.drag_at(p, p + d, 2);
                h.steps(2);
                let (a, b) = sel(&h);
                assert!(a < 10 && b < 80, "moved {d:?}, multiline {multiline}: selected {a}..{b}");
            }
        }
    }

    /// A drag that selects isn't counted as a click: neither the release (which selected the
    /// word there as a double click) nor the next click (a triple click's third).
    #[test]
    fn a_drag_after_a_click_selects_and_the_next_click_places_a_caret() {
        use crate::input::{ButtonState, UiInput};
        for quick in [true, false] {
            let mut h = field("one two three", false);
            h.click(Role::TextInput, "Notes");
            h.steps(40);
            let p = caret_point(&h, false, 0, 1);
            let q = caret_point(&h, false, 0, 6);
            h.click_at(p);
            if quick {
                // (Let go in the frame after the press, where it moved)
                h.run(UiInput { pointer: Some(p), primary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
                h.run(UiInput { pointer: Some(q), primary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
            } else {
                h.drag_at(p, q, 3);
            }
            assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((1, 6)), "quick {quick}: what was dragged over");
            h.click_at(p);
            assert_eq!(h.get(Role::TextInput, "Notes").text_selection, Some((1, 1)), "quick {quick}: a caret");
        }
    }

    /// A press dragged past the threshold is a drag, though the pointer never reached another
    /// place in the text (down a row of a one-line field and back): the focusing press let go
    /// isn't reported clicked.
    #[test]
    fn a_focusing_press_dragged_and_brought_back_is_no_click() {
        let mut h = crate::harness::Harness::new_state(
            |ui, s: &mut (String, usize)| {
                if ui.text_edit(&mut s.0, "Notes").clicked {
                    s.1 += 1;
                }
            },
            (String::from("hello world"), 0),
        );
        h.step();
        let n = h.get(Role::TextInput, "Notes");
        let r = &n.text_rows[0];
        let p = vec2((r.spans[1][0] + r.spans[1][1]) / 2.0, r.rect.center().y);
        // The focusing press, dragged down and back
        h.drag_hold(p, p + vec2(0.0, 8.0));
        h.hover_at(p + vec2(0.0, 8.0));
        h.release_at(p);
        assert_eq!(h.state().1, 0, "the focusing press dragged isn't a click");
    }

    /// Focused: pressed on a character, dragged down a row of a one-line field and back (never
    /// reaching another place in the text), it's no click, and a click there next is no double
    /// click.
    #[test]
    fn a_drag_that_never_reaches_another_place_is_not_a_double_clicks_first() {
        let mut h = field("hello world", false);
        h.click(Role::TextInput, "Notes");
        h.steps(40);
        let n = h.get(Role::TextInput, "Notes");
        let r = &n.text_rows[0];
        let p = vec2((r.spans[1][0] + r.spans[1][1]) / 2.0, r.rect.center().y);
        h.drag_hold(p, p + vec2(0.0, 8.0));
        h.hover_at(p + vec2(0.0, 8.0));
        h.release_at(p);
        h.click_at(p);
        let (a, b) = h.get(Role::TextInput, "Notes").text_selection.unwrap();
        assert_eq!(a, b, "the next click places a caret: it's not a double click's second");
    }

    /// A press held still in the field's padding, by its edge, scrolls nothing until it drags:
    /// it asks for no frames (with motion reduced, nothing blinks).
    #[test]
    fn a_press_held_still_by_the_fields_edge_asks_for_no_frames() {
        let mut h = field(&"word ".repeat(80), false);
        h.ctx().theme.reduce_motion = true;
        h.ctx().theme.tooltip_delay = f64::INFINITY;
        h.click(Role::TextInput, "Notes");
        h.steps(40);
        let n = h.get(Role::TextInput, "Notes");
        let pad = vec2(n.rect.min.x + 1.5, n.rect.center().y);
        h.drag_hold(pad, pad);
        let asked = (0..20).filter(|_| h.step().needs_repaint).count();
        h.release_at(pad);
        assert_eq!(asked, 0);
    }

    /// A screen reader setting a field's text gives its line breaks as the field keeps them,
    /// and setting the text or the selection ends what an input method composed (2026-12-03:
    /// a CR stayed, and the composition stayed drawn over the text).
    #[test]
    fn a_screen_readers_edits_are_taken_as_typed_and_end_a_composition() {
        use crate::harness::Harness;
        let mut h = Harness::new_state(
            |ui, s: &mut String| {
                ui.text_edit_multiline(s, "Notes", 4);
            },
            String::from("ab"),
        );
        let compose = |h: &mut Harness<'_, String>| {
            h.click(Role::MultilineTextInput, "Notes");
            h.events(vec![InputEvent::Ime(Ime::Preedit { text: "ni".into(), cursor: Some((2, 2)) })], Modifiers::NONE);
            assert!(h.get(Role::MultilineTextInput, "Notes").text_rows.is_empty(), "composing");
        };
        compose(&mut h);
        h.request(Role::MultilineTextInput, "Notes", AccessAction::SetValue("a\r\nb\rc".into()));
        assert_eq!(h.state(), "a\nb\nc");
        assert!(!h.get(Role::MultilineTextInput, "Notes").text_rows.is_empty(), "no longer composing");
        compose(&mut h);
        h.request(Role::MultilineTextInput, "Notes", AccessAction::SetTextSelection(0, 1));
        assert!(!h.get(Role::MultilineTextInput, "Notes").text_rows.is_empty(), "no longer composing");
    }
}
