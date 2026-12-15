//! A code editor: text kept as lines, any number of carets and selections, undo of grouped
//! edits, folding, highlighting from the app, diagnostics drawn as squiggles, a gutter of line
//! numbers and fold markers, and scrolling through a million lines by drawing only those in
//! view. Ported from Task Proxy's `wc/code-editor.js`.
//!
//! The app owns a [`CodeEditor`] (the document and its view) and draws it each frame with
//! [`Ui::code_editor`](crate::Ui::code_editor), reading what happened from the
//! [`CodeEditorResponse`]: edits as [`EditorEvent::Changed`] (the lines replaced, for a
//! highlighter or language server kept in step), the carets moving, Ctrl+S, and the lines in
//! view that have no highlighting yet (`wants_tokens`), for the app's highlighter to work on
//! only what's shown and hand back with [`CodeEditor::set_tokens`].
//!
//! - **Positions** are [`Pos`] `{ line, ch }`, `ch` a byte offset in the line. Task Proxy's
//!   highlighter and language servers count UTF-16 units: [`CodeEditor::pos_from_utf16`] and
//!   [`CodeEditor::utf16_of`] convert, and token lengths are read in [`TokenUnits`].
//! - **Edits** are [`Change`]s, not overlapping, made from the end so the places of those before
//!   stay put; [`text::final_ranges`] says where each lands. Every edit goes through
//!   [`CodeEditor::apply_edit`], which records it for undo with the changes that undo it.
//! - **Keys**: arrows, Home/End and Page Up/Down move (Shift extends, Ctrl by words and to the
//!   ends); Ctrl+A, Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y; Ctrl+D adds the next match, Ctrl+Shift+L
//!   selects them all; Alt+Shift+Up/Down (or Ctrl+Alt+Up/Down) add a caret above or below;
//!   Ctrl+Shift+`[` and `]` fold and unfold, Ctrl+K Ctrl+0 folds everything and Ctrl+K Ctrl+J opens
//!   it; Ctrl+S asks the app to save; Escape leaves one caret. Tab indents and Shift+Tab outdents,
//!   so Tab doesn't move focus out of the editor: **Ctrl+M** switches Tab to moving focus (and
//!   back), as in VS Code, and a read-only editor always lets Tab move focus.
//! - **Word wrap** (`CodeEditor::wrap`): lines wider than the view break into rows after the
//!   spaces before a word ([`wrap_breaks`]), and the text never scrolls across. Up and Down move
//!   by rows, keeping the column in the row; only the lines that wrap are kept with their breaks,
//!   so a million short lines cost nothing more, and a resize breaks again only the wide ones.
//! - **The app's help** ([`assist`](self::Completion)): completions (asked for with Ctrl+Space,
//!   filtered as the word is typed, put in with Enter or Tab), hover (asked for when the pointer
//!   rests on the text) and signature help, each shown in a popup by the caret when the app
//!   gives it (`show_completions`, `show_hover`, `show_signature`).
//! - **A minimap** (`minimap`) stands in the scrollbar's place: each row's code drawn small in its classes'
//!   colours, the rows in view marked by its thumb, clicked or dragged to scroll. An editor too narrow shows the
//!   scrollbar, and its marks of errors and warnings are drawn at its right.
//! - **Errors and warnings** (`set_diagnostics`) are marked beside the scrollbar, at their
//!   lines' height in the whole text: a mark for each pixel row holding any (the most serious
//!   there), so thousands cost what a few do. A click on a mark goes to its line; for a screen
//!   reader the marks are a button named by how many there are, which goes to the next after the
//!   caret.
//! - **Line tones** (`set_line_tones`): lines tinted (code coverage's covered and partly covered
//!   lines, say), in the theme's translucent colours for success, warning, danger and info, faint
//!   enough that the numbers and code read on them. Where is the app's choice (`set_tone_area`):
//!   the line-number column only (`ToneArea::Gutter`, the default), or the whole line.
//!   They move with the lines as the text is edited; a line whose own text changes loses its.
//! - **The mouse**: a click places the caret, Ctrl+click or Alt+click adds one, Shift+click
//!   extends, a drag selects, Alt+Shift+drag selects a column, a double click a word, a triple
//!   click a line; a click in the gutter folds or opens the block there, and one after a folded
//!   line's end opens it.

mod assist;
mod editing;
mod fold;
mod history;
/// Positions, selections and edits over lines, as pure functions.
pub mod text;
mod view;
mod wrap;

pub use assist::{Completion, CompletionRequest, MOST_COMPLETIONS, Signature};
pub use fold::FoldRange;
pub use editing::MOST_INSERTED;
pub use history::GROUP_SECONDS;
pub use text::{Change, Pos, Selection, Unit};
pub use wrap::wrap_breaks;

use crate::geom::{Color, Vec2};
use crate::text::FontId;
use crate::ui::Response;
use fold::Folds;
use history::History;
use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

/// The work counted in tests, to prove a command or a frame does work bounded by what's on
/// screen and what changed, not by the size of the text.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum Count {
    /// Characters read to find clusters.
    Scanned,
    /// Times the lines were replaced.
    Splices,
    /// Bytes read to find where blocks fold.
    FoldBytes,
    /// Characters of a line mapped to columns to draw it.
    Mapped,
    /// Characters read to colour a line's highlighting.
    Coloured,
    /// Lines whose width was measured.
    Measured,
    /// Steps taken counting the lines folded blocks hide.
    FoldRows,
    /// Diagnostics' places moved by an edit.
    DiagnosticMoves,
    /// A language server's fold ranges looked at.
    RangesRead,
    /// Selections looked at to find whether a match is free of them (Ctrl+D).
    MatchChecks,
    /// Selections and diagnostics looked at to draw the rows in view.
    DrawChecks,
    /// Characters stepped over converting UTF-16 offsets.
    Utf16Steps,
    /// Bytes of long lines read to index their columns.
    Indexed,
    /// Lines' kept highlighting looked at to drop what an edit changed.
    CacheVisits,
    /// Lines compared finding a match over several lines.
    MatchLines,
    /// Times a text field laid out its text.
    FieldLaidOut,
    /// Bytes of a text field's text copied.
    FieldCopied,
    /// Glyphs of a text field's text gone through to draw them.
    FieldGlyphs,
    /// Rectangles of a text field's selection drawn.
    FieldHighlighted,
    /// Changes looked at to count the bytes an undo step holds.
    HistoryChanges,
    /// Wrapped lines gone through keeping the wrap map and its row counts.
    WrapLines,
    /// Steps keeping the wrapped lines' chunks: entries counted again in one, and chunks moved.
    WrapSteps,
    /// Bytes of lines gone through to measure and break them for wrapping.
    WrapBytes,
    /// Diagnostics' squiggles drawn, a row's part each.
    Squiggles,
    /// Marks of errors and warnings drawn beside the scrollbar.
    ScrollMarks,
    /// Diagnostics gone through to find which pixel rows of the scrollbar are marked.
    MarksPlaced,
    /// Rows whose line's tone was drawn behind its number only (`ToneArea::Gutter`), across the
    /// whole gutter (`ToneArea::Line`), and behind its code (`ToneArea::Line`).
    ToneNumbers,
    ToneGutter,
    ToneCode,
    /// Rows of the minimap drawn.
    MinimapRows,
}

#[cfg(test)]
thread_local! {
    static COUNTS: std::cell::RefCell<HashMap<&'static str, usize>> = std::cell::RefCell::new(HashMap::new());
}

#[cfg(test)]
fn count_name(which: Count) -> &'static str {
    match which {
        Count::Scanned => "scanned",
        Count::Splices => "splices",
        Count::FoldBytes => "fold bytes",
        Count::Mapped => "mapped",
        Count::Coloured => "coloured",
        Count::Measured => "measured",
        Count::FoldRows => "fold rows",
        Count::DiagnosticMoves => "diagnostic moves",
        Count::RangesRead => "ranges read",
        Count::MatchChecks => "match checks",
        Count::DrawChecks => "draw checks",
        Count::Utf16Steps => "utf16 steps",
        Count::Indexed => "indexed",
        Count::CacheVisits => "cache visits",
        Count::MatchLines => "match lines",
        Count::FieldLaidOut => "field laid out",
        Count::FieldCopied => "field copied",
        Count::FieldGlyphs => "field glyphs",
        Count::FieldHighlighted => "field highlighted",
        Count::HistoryChanges => "history changes",
        Count::WrapLines => "wrap lines",
        Count::WrapSteps => "wrap steps",
        Count::WrapBytes => "wrap bytes",
        Count::Squiggles => "squiggles",
        Count::ScrollMarks => "scroll marks",
        Count::MarksPlaced => "marks placed",
        Count::ToneNumbers => "tone numbers",
        Count::ToneGutter => "tone gutter",
        Count::ToneCode => "tone code",
        Count::MinimapRows => "minimap rows",
    }
}

/// Adds `n` to the work counted as `which` (in tests; nothing otherwise).
#[inline]
pub(crate) fn count(which: Count, n: usize) {
    #[cfg(test)]
    COUNTS.with(|c| *c.borrow_mut().entry(count_name(which)).or_default() += n);
    #[cfg(not(test))]
    let _ = (which, n);
}

/// Whether a blinking caret shows at time `now`, its blink started at `start`: on for the
/// first 0.55 s of each second. (A clock gone back since keeps it blinking, not on.)
pub(crate) fn caret_on(now: f64, start: f64) -> bool {
    (now - start).rem_euclid(1.0) < 0.55
}

/// The work counted as `which` on this thread since last taken, and starts it again from 0.
#[cfg(test)]
pub(crate) fn take_count(which: Count) -> usize {
    COUNTS.with(|c| c.borrow_mut().remove(count_name(which)).unwrap_or(0))
}

/// The most blocks' ends kept, found for the lines drawn.
const FOLD_CACHE: usize = 4096;
/// The most columns a tab takes, so a tab width taken from a file can't make a line's columns
/// overflow or a drawn line millions of spaces wide.
pub const MOST_TAB_WIDTH: usize = 64;

/// The most diagnostics kept (the most serious first), so an edit moving them all and a frame
/// finding those in view stay quick whatever a language server sends.
pub const MOST_DIAGNOSTICS: usize = 10_000;


/// How the lengths in highlighting tokens count text.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum TokenUnits {
    /// UTF-16 units, as JavaScript, Task Proxy's highlighter and language servers count.
    #[default]
    Utf16,
    /// Characters (Unicode scalar values).
    Chars,
    /// UTF-8 bytes.
    Bytes,
}

/// The names of the highlighting classes Task Proxy's highlighter gives, in the order of their
/// ids (from 1; 0 is plain text). [`CodeTheme::palette`] colours them by id.
pub const CODE_CLASSES: [&str; 13] = ["comment", "string", "keyword", "number", "function", "type", "constant", "variable", "operator", "tag", "attr", "punct", "heading"];

/// The id of the highlighting class named `name` (see `CODE_CLASSES`), 0 for any other.
pub fn code_class(name: &str) -> u16 {
    CODE_CLASSES.iter().position(|c| *c == name).map(|i| i as u16 + 1).unwrap_or(0)
}

/// Where lines' tones are drawn (`CodeEditor::set_tone_area`): behind the line numbers only, or
/// across the whole line, its code too. Each app chooses; behind the numbers unless it says.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToneArea {
    /// The line-number column only (code coverage's, say: the code keeps its own background).
    #[default]
    Gutter,
    /// The line's number and its code, across the editor (a diff's added and removed lines, say).
    Line,
}

/// A tint behind a line's number in the gutter (`CodeEditor::set_line_tones`), such as code
/// coverage's, coloured by the theme (`CodeTheme::line_tone_color`) so the number still reads on it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum LineTone {
    Success,
    Warning,
    Danger,
    Info,
}

/// How serious a diagnostic is, which colours its squiggle.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Severity {
    #[default]
    Error,
    Warning,
    Info,
    Hint,
}

/// An error, warning or note on a range of the text (from a language server), drawn as a
/// squiggle under it. Edits move it with the text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diagnostic {
    pub from: Pos,
    pub to: Pos,
    pub severity: Severity,
    pub message: String,
}

/// What a code editor did, for the app (as the JavaScript editor's events).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorEvent {
    /// Lines `first..=last_old` became `first..=last_new` (send these lines to a highlighter or
    /// language server). Highlighting from `first` on was dropped. The lines are of the text as
    /// it was when events were last taken and the text now: every edit between (an undo of many,
    /// several in a frame) is told as one change.
    Changed { first: usize, last_old: usize, last_new: usize },
    /// The carets or selections moved.
    Selection,
    /// Ctrl+S.
    Save,
    /// A block was folded or opened.
    Folds,
    /// Ctrl+Space: completions are wanted at the caret `at`, answered with
    /// `CodeEditor::show_completions(id, ...)`.
    CompletionAsked { id: u64, at: Pos },
    /// The pointer rests on the place `at` in the text: what's there may be described
    /// (`CodeEditor::show_hover(id, ...)`). Asked once while it rests there.
    HoverAsked { id: u64, at: Pos },
    /// A link in hover's or a completion's help was clicked: its address, for the app to open (or not).
    LinkClicked(String),
}

/// A code editor's colours: its text and background, the gutter, the caret line, the selection,
/// diagnostics' squiggles, and the highlighting palette.
#[derive(Clone, Debug, PartialEq)]
pub struct CodeTheme {
    pub bg: Color,
    pub text: Color,
    pub gutter_bg: Color,
    pub line_number: Color,
    /// The caret's line's number.
    pub line_number_active: Color,
    /// The caret's line, behind its text.
    pub current_line: Color,
    pub selection: Color,
    /// Behind text a search found (`CodeEditor::set_marks`), under the selection.
    pub found: Color,
    /// Behind the numbers of lines given a tone (`CodeEditor::set_line_tones`), across the
    /// gutter: translucent, so the numbers read on them.
    pub line_success: Color,
    pub line_warning: Color,
    pub line_danger: Color,
    pub line_info: Color,
    pub caret: Color,
    /// Fold markers in the gutter, and the box after a folded line.
    pub fold_marker: Color,
    pub error: Color,
    pub warning: Color,
    pub info: Color,
    pub hint: Color,
    /// Colours of highlighting classes by id (see `CODE_CLASSES`); index 0 and ids past the end
    /// are drawn in `text`.
    pub palette: Vec<Color>,
}

impl CodeTheme {
    /// Light text on a near-black background, to go with `Theme::dark`.
    pub fn dark() -> CodeTheme {
        let text = Color::rgb(0.86, 0.86, 0.89);
        CodeTheme {
            bg: Color::rgb(0.075, 0.075, 0.09),
            text,
            gutter_bg: Color::rgb(0.09, 0.09, 0.11),
            // (Light enough that the numbers read on lines' tones)
            line_number: Color::rgb(0.68, 0.68, 0.72),
            line_number_active: Color::rgb(0.86, 0.86, 0.89),
            current_line: Color::rgba(1.0, 1.0, 1.0, 0.04),
            selection: Color::rgba(0.30, 0.52, 0.90, 0.40),
            found: crate::theme::FOUND_DARK,
            line_success: Color::rgba(0.30, 0.75, 0.40, 0.27),
            line_warning: Color::rgba(0.95, 0.60, 0.15, 0.26),
            line_danger: Color::rgba(0.95, 0.30, 0.30, 0.36),
            line_info: Color::rgba(0.40, 0.62, 0.98, 0.27),
            caret: Color::rgb(0.95, 0.95, 1.0),
            fold_marker: Color::rgb(0.62, 0.62, 0.68),
            error: Color::rgb(0.95, 0.36, 0.36),
            warning: Color::rgb(0.95, 0.75, 0.30),
            info: Color::rgb(0.40, 0.66, 0.98),
            hint: Color::rgb(0.55, 0.55, 0.62),
            palette: vec![
                text,
                Color::rgb(0.50, 0.62, 0.50), // comment
                Color::rgb(0.85, 0.66, 0.48), // string
                Color::rgb(0.47, 0.62, 0.95), // keyword
                Color::rgb(0.70, 0.85, 0.60), // number
                Color::rgb(0.88, 0.85, 0.58), // function
                Color::rgb(0.40, 0.80, 0.78), // type
                Color::rgb(0.55, 0.75, 0.98), // constant
                Color::rgb(0.65, 0.82, 0.98), // variable
                Color::rgb(0.82, 0.82, 0.85), // operator
                Color::rgb(0.47, 0.62, 0.95), // tag
                Color::rgb(0.62, 0.82, 0.98), // attr
                Color::rgb(0.75, 0.75, 0.78), // punct
                Color::rgb(0.47, 0.62, 0.95), // heading
            ],
        }
    }

    /// Dark text on a near-white background, to go with light themes.
    pub fn light() -> CodeTheme {
        let text = Color::rgb(0.12, 0.12, 0.15);
        CodeTheme {
            bg: Color::rgb(0.985, 0.985, 0.99),
            text,
            gutter_bg: Color::rgb(0.95, 0.95, 0.965),
            // (Dark enough that the numbers read on lines' tones)
            line_number: Color::rgb(0.28, 0.28, 0.32),
            line_number_active: text,
            current_line: Color::rgba(0.0, 0.0, 0.0, 0.04),
            selection: Color::rgba(0.30, 0.52, 0.90, 0.30),
            found: crate::theme::FOUND_LIGHT,
            line_success: Color::rgba(0.20, 0.65, 0.30, 0.35),
            line_warning: Color::rgba(0.95, 0.55, 0.05, 0.35),
            line_danger: Color::rgba(0.90, 0.20, 0.20, 0.35),
            line_info: Color::rgba(0.15, 0.45, 0.90, 0.35),
            caret: Color::rgb(0.10, 0.10, 0.12),
            fold_marker: Color::rgb(0.42, 0.42, 0.48),
            error: Color::rgb(0.78, 0.12, 0.12),
            warning: Color::rgb(0.62, 0.42, 0.0),
            info: Color::rgb(0.10, 0.40, 0.85),
            hint: Color::rgb(0.42, 0.42, 0.48),
            palette: vec![
                text,
                Color::rgb(0.30, 0.46, 0.30), // comment
                Color::rgb(0.64, 0.25, 0.10), // string
                Color::rgb(0.10, 0.30, 0.75), // keyword
                Color::rgb(0.10, 0.42, 0.22), // number
                Color::rgb(0.45, 0.33, 0.0),  // function
                Color::rgb(0.0, 0.42, 0.46),  // type
                Color::rgb(0.15, 0.33, 0.68), // constant
                Color::rgb(0.10, 0.30, 0.55), // variable
                Color::rgb(0.25, 0.25, 0.30), // operator
                Color::rgb(0.10, 0.30, 0.75), // tag
                Color::rgb(0.40, 0.20, 0.60), // attr
                Color::rgb(0.30, 0.30, 0.35), // punct
                Color::rgb(0.10, 0.30, 0.75), // heading
            ],
        }
    }

    /// The colour of class `class` (see `palette`).
    pub fn class_color(&self, class: u16) -> Color {
        if class == 0 { self.text } else { self.palette.get(class as usize).copied().unwrap_or(self.text) }
    }

    /// The tint behind a line given `tone`.
    pub fn line_tone_color(&self, tone: LineTone) -> Color {
        match tone {
            LineTone::Success => self.line_success,
            LineTone::Warning => self.line_warning,
            LineTone::Danger => self.line_danger,
            LineTone::Info => self.line_info,
        }
    }

    /// A diagnostic's colour.
    pub fn severity_color(&self, s: Severity) -> Color {
        match s {
            Severity::Error => self.error,
            Severity::Warning => self.warning,
            Severity::Info => self.info,
            Severity::Hint => self.hint,
        }
    }
}

impl Default for CodeTheme {
    fn default() -> Self {
        CodeTheme::dark()
    }
}

/// What the view keeps between frames: scrolling, the caret's blink, a drag, clicks counted,
/// what an input method is composing.
#[derive(Clone, Debug, Default)]
pub(crate) struct ViewState {
    /// How far the text is scrolled, in points (x across, y down).
    pub scroll: Vec2,
    /// Scroll the primary caret into view next frame.
    pub reveal: bool,
    /// Scroll the primary caret's line to the middle of the view next frame.
    pub centered: bool,
    /// Scroll this place (a mark's start) into view next frame.
    pub reveal_at: Option<Pos>,
    pub had_focus: bool,
    /// The focus generation (`Memory::focus_gen`) as it was last drawn: moved on while it had
    /// focus, focus left it and came back meanwhile.
    pub focus_gen: u64,
    pub blink_start: f64,
    pub preedit: Option<String>,
    pub drag: Option<view::Drag>,
    /// The text was changed since this was last cleared: by a key during the frame, or by the
    /// app between frames (either ends a drag).
    pub edited: bool,
    /// The selections were changed since this was last cleared: by the editor during the frame,
    /// or by the app between frames (answering Ctrl+F, go to line), which ends a drag.
    pub selected: bool,
    /// A key that moves carets, selects or edits was used this frame, whether or not anything
    /// changed (Ctrl+A with everything selected): it ends a drag.
    pub keyed: bool,
    /// The selection the last press added beside the others (Ctrl or Alt held), when it didn't
    /// join one of them: a press again there (a double click) replaces it.
    pub press_added: Option<Selection>,
    /// Where what an input method is composing was last drawn.
    pub preedit_rect: Option<crate::geom::Rect>,
    /// The last press: when, where the pointer was, how many in a row (a double or triple
    /// click), and its number (`Memory::presses`: only the press right after it counts on).
    pub clicks: (f64, Vec2, u32, u64),
    /// Rows a page holds, as last drawn.
    pub page_rows: usize,
    /// The tab width, and how many lines take each number of columns with it (their bytes, each
    /// tab to its stop): the widest is the width scrolled across. Counted when first needed, and
    /// kept up to date by edits from the lines they change.
    pub widths: Option<(usize, BTreeMap<usize, usize>)>,
    /// The scrollbar's thumb is being dragged: where it was grabbed, from its top.
    pub thumb_grab: Option<f32>,
}

/// A code editor's document and view (see the module's documentation), owned by the app.
/// The code editor's actions, with their default bindings, for an app's keymap (`Context::keymap`): an app that
/// registers them there can change them; until then each editor goes by these.
pub fn actions() -> Vec<crate::keymap::Action> {
    use crate::keymap::Action;
    vec![
        Action::new("editor.complete", "Suggest", "editor", &["Ctrl+Space"]),
        Action::new("editor.save", "Save File", "editor", &["Ctrl+S"]),
        Action::new("editor.selectAll", "Select All", "editor", &["Ctrl+A"]),
        Action::new("editor.undo", "Undo", "editor", &["Ctrl+Z"]),
        Action::new("editor.redo", "Redo", "editor", &["Ctrl+Y", "Ctrl+Shift+Z", "Ctrl+Shift+Y"]),
        Action::new("editor.addNextMatch", "Add Next Match", "editor", &["Ctrl+D"]),
        Action::new("editor.selectAllMatches", "Select All Matches", "editor", &["Ctrl+Shift+L"]),
        Action::new("editor.fold", "Fold", "editor", &["Ctrl+Shift+["]),
        Action::new("editor.unfold", "Unfold", "editor", &["Ctrl+Shift+]"]),
        Action::new("editor.foldAll", "Fold All", "editor", &["Ctrl+K Ctrl+0"]),
        Action::new("editor.unfoldAll", "Unfold All", "editor", &["Ctrl+K Ctrl+J"]),
        Action::new("editor.tabMovesFocus", "Tab Moves Focus", "editor", &["Ctrl+M"]),
        Action::new("editor.cursorAbove", "Add Cursor Above", "editor", &["Ctrl+Alt+Up", "Alt+Shift+Up"]),
        Action::new("editor.cursorBelow", "Add Cursor Below", "editor", &["Ctrl+Alt+Down", "Alt+Shift+Down"]),
    ]
}

/// A keymap of only the editor's actions, at their defaults.
fn own_keys() -> crate::keymap::Keymap {
    let mut keys = crate::keymap::Keymap::default();
    for action in actions() {
        keys.register(action);
    }
    keys
}

/// One view of an editor's text (`CodeEditor::take_view`): its selections, scrolling and what it keeps between
/// frames, so the same text can be shown in two places, each with its own caret and scroll.
#[derive(Clone, Debug, Default)]
pub struct EditorView {
    sels: Vec<Selection>,
    primary: usize,
    view: ViewState,
    wrapping: Option<wrap::Wrap>,
    /// The text's revision (`CodeEditor::revision`) when the view was taken: no other text has
    /// it, an editor's own set afresh or another editor's (the last step done, `History::top`,
    /// is none for both, so text set afresh read as the text the view was of).
    at: u64,
}

pub struct CodeEditor {
    /// The text's revision (`revision`): taken afresh from `REVISIONS` whenever the text changes.
    revision: u64,
    /// The editor's own keymap, used while the app's (`Context::keymap`) has none of its actions; its chord state.
    keys: crate::keymap::Keymap,
    lines: Vec<String>,
    sels: Vec<Selection>,
    primary: usize,
    history: History,
    /// The step the text was saved at (`History::top`).
    saved: u64,
    folds: Folds,
    /// Where blocks found from the text end, by their first line (None: nothing folds there),
    /// with the last line read to find it: an edit after that line leaves it as it is.
    fold_ends: BTreeMap<usize, (Option<usize>, usize)>,
    /// The tab width `fold_ends` were found with (blocks by indentation count a tab's columns).
    fold_tab: usize,
    /// Ranges a language server gave, used in place of those found from the text, moved with
    /// edits (those an edit reaches are dropped until the server sends them again). In order of
    /// their first lines.
    server_folds: Option<Vec<FoldRange>>,
    tokens: BTreeMap<usize, Vec<(u32, u16)>>,
    /// Lines' highlighting as runs ending at bytes, read from `tokens` as far as drawn so far.
    runs: BTreeMap<usize, view::Runs>,
    /// Where columns fall along long lines drawn lately, by line.
    columns: BTreeMap<usize, Arc<view::ColIndex>>,
    /// Lines asked for (in `wants_tokens`) since their highlighting was dropped.
    asked: BTreeSet<usize>,
    /// In order of where they start, each inside the text.
    diagnostics: Vec<Diagnostic>,
    /// The most lines a diagnostic reaches past the one it starts on.
    diagnostic_span: usize,
    /// Counts the times the diagnostics were set (`set_diagnostics`): with the text's revision,
    /// what tells the diagnostics now from those the scrollbar's marks were found for.
    diagnostics_set: u64,
    /// The marks beside the scrollbar as last found, and what they were found for
    /// (`view::MarksFor`): kept until any of it changes.
    marks_kept: Option<(view::MarksFor, Arc<view::ScrollMarks>)>,
    /// What a search found (`set_marks`), drawn on the theme's found tint: in order, none
    /// overlapping, each inside the text.
    marks: Vec<(Pos, Pos)>,
    /// Tints behind whole lines (`set_line_tones`), by line, moved with edits.
    line_tones: BTreeMap<usize, LineTone>,
    /// Where they're drawn (`set_tone_area`).
    tone_area: ToneArea,
    /// The indent Tab puts in (found from the text: a tab, or spaces).
    indent: String,
    /// Text copied from here last, and whether it was whole lines (copied with no selection).
    copied: Option<(String, bool)>,
    events: Vec<EditorEvent>,
    pub(crate) view: ViewState,
    /// How token lengths count (Task Proxy's highlighter: UTF-16 units).
    pub token_units: TokenUnits,
    /// Columns a tab takes on screen (0 counts as 1, more than `MOST_TAB_WIDTH` as that many).
    pub tab_width: usize,
    /// The text can be read, selected and copied, not changed.
    pub read_only: bool,
    /// What screen readers call it (a file's name).
    pub label: String,
    /// A monospace font added to the context's fonts, and its size (None: the theme's).
    pub font: FontId,
    pub font_size: Option<f32>,
    /// Tab moves focus on rather than indenting (Ctrl+M switches it).
    pub tab_moves_focus: bool,
    /// Lines wider than the view are broken into rows (`wrap_breaks`), and the text never
    /// scrolls across.
    pub wrap: bool,
    /// The rows the lines take wrapped, as last drawn (None: not wrapped).
    wrapping: Option<wrap::Wrap>,
    /// Completions, hover and signature help the app gave.
    assist: assist::Assist,
    /// A minimap of the text (each row's code drawn small, the part in view marked) in the scrollbar's place,
    /// dragged or clicked to scroll; an editor too narrow for one shows the scrollbar.
    pub minimap: bool,
}

impl CodeEditor {
    /// This view of the text, for another to be drawn in its place: `put_view` gives it back. The editor keeps
    /// showing it until then.
    pub fn take_view(&self) -> EditorView {
        let mut view = self.view.clone();
        // (Kept with the text, which edits keep up to date, never with a view)
        view.widths = None;
        EditorView { sels: self.sels.clone(), primary: self.primary, view, wrapping: self.wrapping.clone(), at: self.revision }
    }

    /// Shows `view` of the text: its selections (clipped into the text as it is now), scrolling and state. When the
    /// text changed since the view was taken (in the other place, or set afresh, or the view is of another
    /// editor's text), its drag ends and its wrapped rows are counted again.
    pub fn put_view(&mut self, view: EditorView) {
        let widths = self.view.widths.take();
        let changed = view.at != self.revision;
        self.view = view.view;
        self.view.widths = widths;
        if changed {
            self.view.edited = true;
            self.wrapping = None;
        } else {
            self.wrapping = view.wrapping;
        }
        let snap = |p: Pos| {
            let p = self.clip(p);
            Pos::new(p.line, text::cluster_start(&self.lines[p.line], p.ch))
        };
        let sels: Vec<Selection> = if view.sels.is_empty() { vec![Selection::default()] } else { view.sels };
        let clipped: Vec<Selection> = sels.iter().map(|s| Selection { anchor: snap(s.anchor), head: snap(s.head), goal: s.goal, up: s.up }).collect();
        let p = view.primary.min(clipped.len() - 1);
        let (merged, p) = text::merge_selections(&clipped, p);
        // (Set as they were, not as a change: a view put back mid-drag keeps dragging)
        self.sels = merged;
        self.primary = p;
    }
}

/// Revisions handed out, by every editor: one is never handed out twice, so two editors' (or an editor's before
/// `set_text`) never match.
static REVISIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Default for CodeEditor {
    fn default() -> Self {
        CodeEditor::new("")
    }
}

impl CodeEditor {
    /// The text's revision: a number that changes whenever the text does (an edit, undo, redo or `set_text`) and
    /// never otherwise, and that no other editor's text ever has. What an app keeps from the text (matches found,
    /// an outline) is kept until it changes.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The text changed: a revision no editor had before.
    fn revised(&mut self) {
        self.revision = REVISIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// An editor showing `text` (`\r\n` and `\r` read as `\n`), as saved.
    pub fn new(text: &str) -> CodeEditor {
        let mut e = CodeEditor {
            revision: 0,
            keys: own_keys(),
            lines: vec![String::new()],
            sels: vec![Selection::default()],
            primary: 0,
            history: History::default(),
            saved: 0,
            folds: Folds::default(),
            fold_ends: BTreeMap::new(),
            fold_tab: 0,
            server_folds: None,
            tokens: BTreeMap::new(),
            runs: BTreeMap::new(),
            columns: BTreeMap::new(),
            asked: BTreeSet::new(),
            diagnostics: Vec::new(),
            diagnostic_span: 0,
            diagnostics_set: 0,
            marks_kept: None,
            marks: Vec::new(),
            line_tones: BTreeMap::new(),
            tone_area: ToneArea::Gutter,
            indent: "    ".into(),
            copied: None,
            events: Vec::new(),
            view: ViewState { page_rows: 20, ..Default::default() },
            token_units: TokenUnits::Utf16,
            tab_width: 4,
            read_only: false,
            label: "Code".into(),
            font: FontId::DEFAULT,
            font_size: None,
            tab_moves_focus: false,
            wrap: false,
            wrapping: None,
            assist: assist::Assist::default(),
            minimap: false,
        };
        e.set_text(text);
        e
    }

    /// Shows `text` afresh: one caret at the start, no history, no folds, highlighting,
    /// diagnostics, line tones or events waiting, scrolled to the top, as saved.
    pub fn set_text(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.lines = text.split('\n').map(String::from).collect();
        self.revised();
        self.indent = text::detect_indent(&self.lines);
        self.sels = vec![Selection::default()];
        self.primary = 0;
        self.history.clear();
        self.saved = 0;
        self.folds = Folds::default();
        self.fold_ends.clear();
        self.server_folds = None;
        // (Wrapped again when next drawn)
        self.wrapping = None;
        // (Request ids go on counting, so an answer for the text before never fits a request
        // for this one)
        self.assist = assist::Assist { next_request: self.assist.next_request, ..assist::Assist::default() };
        self.tokens.clear();
        self.runs.clear();
        self.columns.clear();
        self.asked.clear();
        self.diagnostics.clear();
        self.diagnostic_span = 0;
        self.marks.clear();
        self.line_tones.clear();
        // Events about the text before belong to it, not to this
        self.events.clear();
        self.view = ViewState { page_rows: self.view.page_rows.max(1), ..Default::default() };
    }

    /// The whole text, lines joined by `\n`.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Every line, without line breaks.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Line `i`, if there is one.
    pub fn line(&self, i: usize) -> Option<&str> {
        self.lines.get(i).map(String::as_str)
    }

    /// How many lines the text has (at least one).
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// The text from `a` to `b`.
    pub fn text_between(&self, a: Pos, b: Pos) -> String {
        text::text_between(&self.lines, a, b)
    }

    /// The selections, in the text's order.
    pub fn selections(&self) -> &[Selection] {
        &self.sels
    }

    /// The selection keys and the input method act from (the last one added).
    pub fn primary_selection(&self) -> Selection {
        self.sels[self.primary]
    }

    /// The indent Tab puts in.
    pub fn indent_unit(&self) -> &str {
        &self.indent
    }

    /// Sets the indent Tab puts in (a tab, or some spaces).
    pub fn set_indent_unit(&mut self, indent: &str) {
        self.indent = indent.to_string();
    }

    /// The text has changed since it was saved (or loaded).
    pub fn is_dirty(&self) -> bool {
        self.history.top() != self.saved
    }

    /// The text as it is now is saved.
    pub fn mark_saved(&mut self) {
        self.history.seal();
        self.saved = self.history.top();
    }

    /// There's an edit to undo.
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    /// There's an edit undone to do again.
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// What happened since last asked (the widget's response carries them too).
    pub fn take_events(&mut self) -> Vec<EditorEvent> {
        std::mem::take(&mut self.events)
    }

    // --- Positions ------------------------------------------------------------------

    /// `at` moved into the text, onto a character's start.
    pub fn clip(&self, at: Pos) -> Pos {
        text::clip(&self.lines, at)
    }

    /// The place `u` UTF-16 units into line `line` (a language server's position).
    pub fn pos_from_utf16(&self, line: usize, u: usize) -> Pos {
        let line = line.min(self.lines.len() - 1);
        Pos::new(line, text::byte_of_utf16(&self.lines[line], u))
    }

    /// How many UTF-16 units into its line `at` is.
    pub fn utf16_of(&self, at: Pos) -> usize {
        let at = self.clip(at);
        text::utf16_of_byte(&self.lines[at.line], at.ch)
    }

    /// The places of many `(line, UTF-16 units)` (a language server's positions), in the order
    /// given, as `pos_from_utf16` gives each: each line is read once, however many are on it.
    pub fn positions_from_utf16(&self, list: &[(usize, usize)]) -> Vec<Pos> {
        let last = self.lines.len() - 1;
        let mut out = vec![Pos::default(); list.len()];
        for (line, group) in by_line(list.iter().map(|&(l, u)| (l.min(last), u))) {
            let us: Vec<usize> = group.iter().map(|&(_, u)| u).collect();
            for (&(i, _), b) in group.iter().zip(text::bytes_of_utf16(&self.lines[line], &us)) {
                out[i] = Pos::new(line, b);
            }
        }
        out
    }

    /// How many UTF-16 units into their lines `list`'s places are, as `utf16_of` gives each,
    /// each line read once.
    pub fn utf16_of_positions(&self, list: &[Pos]) -> Vec<usize> {
        let mut out = vec![0; list.len()];
        for (line, group) in by_line(list.iter().map(|&p| { let p = self.clip(p); (p.line, p.ch) })) {
            let chs: Vec<usize> = group.iter().map(|&(_, ch)| ch).collect();
            for (&(i, _), u) in group.iter().zip(text::utf16_of_bytes(&self.lines[line], &chs)) {
                out[i] = u;
            }
        }
        out
    }

    /// The place `offset` bytes into the whole text (lines joined by `\n`).
    pub fn pos_of_offset(&self, mut offset: usize) -> Pos {
        let mut line = 0;
        while line + 1 < self.lines.len() && offset > self.lines[line].len() {
            offset -= self.lines[line].len() + 1;
            line += 1;
        }
        self.clip(Pos::new(line, offset))
    }

    /// How many bytes into the whole text `at` is.
    pub fn offset_of(&self, at: Pos) -> usize {
        let at = self.clip(at);
        self.lines[..at.line].iter().map(|l| l.len() + 1).sum::<usize>() + at.ch
    }

    // --- Highlighting ------------------------------------------------------------------

    /// Line `line`'s highlighting: runs of `(length, class)` from its start, lengths counted in
    /// `token_units`. Text past the last run is plain.
    pub fn set_tokens(&mut self, line: usize, mut tokens: Vec<(u32, u16)>) {
        if line < self.lines.len() {
            // (Kept: no room past those given, as a list collected from a longer one has)
            tokens.shrink_to_fit();
            self.tokens.insert(line, tokens);
            self.runs.remove(&line);
        }
    }

    /// Drops the highlighting of `lines` (the highlighter found they changed with an edit after them): those in
    /// view are asked for again.
    pub fn forget_tokens(&mut self, lines: Range<usize>) {
        for line in lines {
            self.tokens.remove(&line);
            self.runs.remove(&line);
            self.asked.remove(&line);
        }
    }

    /// Drops all highlighting (the language changed): lines in view are asked for again.
    pub fn clear_tokens(&mut self) {
        self.tokens.clear();
        self.runs.clear();
        self.asked.clear();
    }

    /// Line `line`'s highlighting, if it has any.
    pub fn tokens(&self, line: usize) -> Option<&[(u32, u16)]> {
        self.tokens.get(&line).map(Vec::as_slice)
    }

    // --- Marks -------------------------------------------------------------------------

    /// Marks what a search found (each `(from, to)`, moved into the text) on the theme's found
    /// tint, under the selection, the first given scrolled into view next frame. They stay until
    /// the text is edited, Escape is pressed in the editor, or the app sets others or clears
    /// them. Empty ranges are left out.
    pub fn set_marks(&mut self, list: Vec<(Pos, Pos)>) {
        let mut list: Vec<(Pos, Pos)> = list
            .into_iter()
            .map(|(a, b)| {
                let (a, b) = (self.clip(a), self.clip(b));
                (a.min(b), a.max(b))
            })
            .filter(|(a, b)| a != b)
            .collect();
        self.view.reveal_at = list.first().map(|m| m.0);
        list.sort();
        // (None overlapping: one reaching into the next is joined to it)
        let mut joined: Vec<(Pos, Pos)> = Vec::with_capacity(list.len());
        for (a, b) in list {
            match joined.last_mut() {
                Some(last) if a <= last.1 => last.1 = last.1.max(b),
                _ => joined.push((a, b)),
            }
        }
        self.marks = joined;
    }

    /// What a search found, as marked (`set_marks`), in order.
    pub fn marks(&self) -> &[(Pos, Pos)] {
        &self.marks
    }

    /// Takes the marks away.
    pub fn clear_marks(&mut self) {
        self.marks.clear();
        self.view.reveal_at = None;
    }

    /// Scrolls the primary caret's line to the middle of the view next frame, or as near it as the
    /// text's start and end allow, so the lines round it are seen too.
    pub fn reveal_centered(&mut self) {
        self.view.centered = true;
    }

    // --- Line tones --------------------------------------------------------------------

    /// Tints lines' numbers across the gutter (each `(line, tone)`, from 0; lines past the
    /// text's end left out), such as code coverage's, in the theme's colour for the tone. Edits move them with their lines: a line
    /// inserted or removed above moves those below, and a line whose own text an edit changes
    /// loses its tone (what it said was of the text before). They stay until the app sets
    /// others, clears them, or sets the text.
    pub fn set_line_tones(&mut self, tones: impl IntoIterator<Item = (usize, LineTone)>) {
        let count = self.lines.len();
        self.line_tones = tones.into_iter().filter(|(line, _)| *line < count).collect();
    }

    /// The lines' tones, by line, moved with the edits made since they were set.
    pub fn line_tones(&self) -> &BTreeMap<usize, LineTone> {
        &self.line_tones
    }

    /// Line `line`'s tone, if it has one.
    pub fn line_tone(&self, line: usize) -> Option<LineTone> {
        self.line_tones.get(&line).copied()
    }

    /// Takes the lines' tones away.
    pub fn clear_line_tones(&mut self) {
        self.line_tones.clear();
    }

    /// Where lines' tones are drawn: behind their numbers only (the default), or across their code too.
    pub fn set_tone_area(&mut self, area: ToneArea) {
        self.tone_area = area;
    }

    /// Where lines' tones are drawn.
    pub fn tone_area(&self) -> ToneArea {
        self.tone_area
    }

    // --- Diagnostics -------------------------------------------------------------------

    /// Sets the errors and warnings drawn under the text (a language server's): their places
    /// moved into the text and put in order, and of more than `MOST_DIAGNOSTICS`, the most
    /// serious kept.
    pub fn set_diagnostics(&mut self, list: Vec<Diagnostic>) {
        let rank = |s: Severity| match s {
            Severity::Error => 0,
            Severity::Warning => 1,
            Severity::Info => 2,
            Severity::Hint => 3,
        };
        let mut list: Vec<Diagnostic> = list
            .into_iter()
            .map(|d| {
                let (a, b) = (self.clip(d.from), self.clip(d.to));
                let mut message = d.message;
                message.shrink_to_fit();
                Diagnostic { from: a.min(b), to: a.max(b), message, ..d }
            })
            .collect();
        if list.len() > MOST_DIAGNOSTICS {
            list.sort_by_key(|d| (rank(d.severity), d.from));
            list.truncate(MOST_DIAGNOSTICS);
        }
        list.sort_by_key(|d| d.from);
        // (Collected in place from the list given, and maybe cut down: kept, so no room for more)
        list.shrink_to_fit();
        self.diagnostic_span = list.iter().map(|d| d.to.line - d.from.line).max().unwrap_or(0);
        self.diagnostics_set = self.diagnostics_set.wrapping_add(1);
        self.diagnostics = list;
    }

    /// The errors and warnings, moved with the edits made since they were set, in order of
    /// where they start.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// The diagnostics touching `at`.
    pub fn diagnostics_at(&self, at: Pos) -> Vec<&Diagnostic> {
        self.diagnostics[self.diagnostics_reaching(at.line, at.line)].iter().filter(|d| d.from <= at && at <= d.to).collect()
    }

    /// The diagnostics that could reach lines `first..=last`, by index: those starting there or
    /// no further back than any reaches.
    pub(crate) fn diagnostics_reaching(&self, first: usize, last: usize) -> Range<usize> {
        let lo = self.diagnostics.partition_point(|d| d.from.line < first.saturating_sub(self.diagnostic_span));
        let hi = self.diagnostics.partition_point(|d| d.from.line <= last);
        lo..hi.max(lo)
    }

    // --- Folding -------------------------------------------------------------------------

    /// The ranges that fold, as a language server gives them (None: found from brackets and
    /// indentation). Those starting past the text are dropped and the rest end in it, so an
    /// edit moving them never meets a line number far past it. A range starting inside one
    /// before it (or on its last line) and ending past it is dropped, as VS Code does: folding
    /// it would open part of the other.
    pub fn set_fold_ranges(&mut self, ranges: Option<Vec<FoldRange>>) {
        let last = self.lines.len() - 1;
        self.server_folds = ranges.map(|r| {
            let mut r: Vec<FoldRange> = r.into_iter().filter(|f| f.start < last).map(|f| FoldRange { end: f.end.min(last), ..f }).filter(|f| f.end > f.start).collect();
            // (Those starting on one line stay in the order given: the first is used)
            r.sort_by_key(|f| f.start);
            // The ranges kept that hold the one looked at, outermost first: each inside the one
            // before, so only the innermost need be compared
            let mut holding: Vec<FoldRange> = Vec::new();
            r.retain(|f| {
                while holding.last().is_some_and(|h| h.end < f.start) {
                    holding.pop();
                }
                // (One after another starting on its line is never used: kept, it would hold
                // others out and count toward the most there may be)
                if holding.last().is_some_and(|h| f.end > h.end || h.start == f.start) {
                    return false;
                }
                holding.push(*f);
                true
            });
            // As many as can be folded at once, so an edit moving them stays quick
            r.truncate(fold::MOST_FOLDS);
            // (Collected in place from the list given, and cut down: kept, so no room for more)
            r.shrink_to_fit();
            r
        });
        self.fold_ends.clear();
    }

    /// Where a block starting at `line` ends, or None when none starts there.
    pub fn fold_end(&mut self, line: usize) -> Option<usize> {
        self.fold_ends_of(&[line])[0]
    }

    /// Where blocks starting at `lines` (in order, each once) end: those not known yet are found
    /// in one pass over the text.
    pub(crate) fn fold_ends_of(&mut self, lines: &[usize]) -> Vec<Option<usize>> {
        let total = self.lines.len();
        if let Some(ranges) = &self.server_folds {
            return lines
                .iter()
                .map(|&line| {
                    let k = ranges.partition_point(|f| {
                        count(Count::RangesRead, 1);
                        f.start < line
                    });
                    ranges.get(k).filter(|f| f.start == line && line < total).map(|f| f.end.min(total - 1)).filter(|&e| e > line)
                })
                .collect();
        }
        if self.fold_tab != self.tab() {
            self.fold_ends.clear();
            self.fold_tab = self.tab();
        }
        // (Each line once, in order: a wrapped line is asked for once for each of its rows, and
        // the scanner stuck on the second, whose nothing replaced what was found, 2026-12-03)
        let mut missing: Vec<usize> = lines.iter().copied().filter(|l| *l < total && !self.fold_ends.contains_key(l)).collect();
        missing.sort_unstable();
        missing.dedup();
        if !missing.is_empty() {
            let found = fold::find_fold_ends(&self.lines, &missing, self.tab());
            // Kept for the lines drawn lately, not every line ever drawn: those asked for now
            // stay (2026-12-03: all were dropped, and those found before read as none)
            if self.fold_ends.len() + missing.len() > FOLD_CACHE {
                let mut asked = lines.to_vec();
                asked.sort_unstable();
                self.fold_ends.retain(|l, _| asked.binary_search(l).is_ok());
            }
            self.fold_ends.extend(missing.into_iter().zip(found));
        }
        lines.iter().map(|l| self.fold_ends.get(l).and_then(|e| e.0)).collect()
    }

    /// Forgets where blocks end that an edit from line `first` on can change: those starting
    /// there or after, and those found by reading that far.
    fn forget_fold_ends(&mut self, first: usize) {
        self.fold_ends.split_off(&first);
        self.fold_ends.retain(|_, e| e.1 < first);
    }

    /// Columns a tab takes, from one to `MOST_TAB_WIDTH` whatever `tab_width` holds (an app
    /// may take it from a file): every use of the tab width goes through here.
    pub(crate) fn tab(&self) -> usize {
        self.tab_width.clamp(1, MOST_TAB_WIDTH)
    }

    /// The tab width a tab is drawn with: while wrapping, no wider than a row, so a tab never
    /// takes more room than the row has, and the caret after one is in view (with wrapping
    /// nothing scrolls across: 2026-12-03, a tab 64 wide at a row's start put it past the
    /// edge). Wrapping, drawing, carets, clicks and columns on screen all count with it;
    /// folding by indentation and outdenting keep `tab`.
    pub(crate) fn shown_tab(&self) -> usize {
        let tab = self.tab();
        self.wrapping.as_ref().map_or(tab, |w| tab.min(w.cols.max(1)))
    }

    /// The folded blocks.
    pub fn folds(&self) -> &[FoldRange] {
        self.folds.list()
    }

    /// Whether line `line` is hidden in a folded block.
    pub fn is_hidden(&self, line: usize) -> bool {
        self.folds.is_hidden(line)
    }

    /// How many rows the text takes on screen: folded lines take none, and a wrapped line one
    /// for each of its rows (as last drawn).
    pub fn row_count(&self) -> usize {
        match &self.wrapping {
            Some(w) => w.row_count(&self.folds, self.lines.len()),
            None => self.folds.row_count(self.lines.len()),
        }
    }

    /// Lines the app's highlighter should work on: the first run of lines in view (with a
    /// margin) that have no tokens and haven't been asked for, and whether more are left after
    /// it. A run never reaches over a folded block, so the lines hidden in it aren't asked for.
    /// Marks the run's lines asked.
    pub(crate) fn want_tokens(&mut self, rows: Range<usize>) -> (Option<Range<usize>>, bool) {
        let mut run: Option<Range<usize>> = None;
        let mut last = None;
        for row in rows {
            let line = self.row_line(row).0;
            if line >= self.lines.len() {
                break;
            }
            // (A wrapped line's rows after its first)
            if last == Some(line) {
                continue;
            }
            last = Some(line);
            let wanted = !self.tokens.contains_key(&line) && !self.asked.contains(&line);
            if wanted {
                match &mut run {
                    Some(r) if line == r.end => r.end = line + 1,
                    // Lines it doesn't want, or a fold's hidden lines, lie between the run and this
                    Some(r) => return self.asked_for(r.clone(), true),
                    None => run = Some(line..line + 1),
                }
            }
        }
        match run {
            Some(r) => self.asked_for(r, false),
            None => (None, false),
        }
    }

    /// Marks `lines` asked for, for `want_tokens`.
    fn asked_for(&mut self, lines: Range<usize>, more: bool) -> (Option<Range<usize>>, bool) {
        self.asked.extend(lines.clone());
        (Some(lines), more)
    }
}

/// The columns `line` takes with tabs `tab` columns wide, as `text::column_of` counts them (a
/// column a cluster, each tab to its stop), as long lines are drawn. What the width scrolled
/// across is reckoned from.
pub(crate) fn line_width(line: &str, tab: usize) -> usize {
    count(Count::Measured, 1);
    text::column_of(line, line.len(), tab)
}

/// `places` (`(line, key)`, in any order) grouped by line, each with its index in `places`.
fn by_line(places: impl Iterator<Item = (usize, usize)>) -> Vec<(usize, Vec<(usize, usize)>)> {
    let mut all: Vec<(usize, usize, usize)> = places.enumerate().map(|(i, (l, k))| (l, i, k)).collect();
    all.sort_unstable_by_key(|&(l, i, _)| (l, i));
    let mut out: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
    for (l, i, k) in all {
        match out.last_mut() {
            Some((line, group)) if *line == l => group.push((i, k)),
            _ => out.push((l, vec![(i, k)])),
        }
    }
    out
}

/// What happened to a code editor this frame.
#[derive(Clone, Debug, Default)]
pub struct CodeEditorResponse {
    pub response: Response,
    /// Edits, caret moves, saves and folds, in order.
    pub events: Vec<EditorEvent>,
    /// Lines in view with no highlighting, for the app's highlighter (`CodeEditor::set_tokens`):
    /// one run of them, never over a folded block. When more are in view, another frame is asked
    /// for, and they come in the next.
    pub wants_tokens: Option<Range<usize>>,
    /// The text differs from what was saved.
    pub dirty: bool,
}

impl CodeEditorResponse {
    /// The text changed this frame.
    pub fn changed(&self) -> bool {
        self.events.iter().any(|e| matches!(e, EditorEvent::Changed { .. }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_caret_blinks_after_the_clock_goes_back_too() {
        assert!(caret_on(10.2, 10.0));
        assert!(!caret_on(10.7, 10.0));
        // The clock went back 0.3 s: off, as 0.7 s into a blink
        assert!(!caret_on(9.7, 10.0));
        assert!(caret_on(9.2, 10.0));
    }

    #[test]
    fn a_new_editor_holds_its_text_as_lines_and_is_saved() {
        let e = CodeEditor::new("a\r\nb\rc\n");
        assert_eq!(e.lines(), &["a", "b", "c", ""]);
        assert_eq!(e.text(), "a\nb\nc\n");
        assert!(!e.is_dirty());
        assert_eq!(e.primary_selection(), Selection::caret(Pos::new(0, 0)));
    }

    #[test]
    fn offsets_and_utf16_positions_convert_both_ways() {
        let e = CodeEditor::new("ab\n😀x\nz");
        assert_eq!(e.pos_of_offset(3), Pos::new(1, 0));
        assert_eq!(e.offset_of(Pos::new(2, 1)), 10);
        assert_eq!(e.pos_from_utf16(1, 2), Pos::new(1, 4));
        assert_eq!(e.utf16_of(Pos::new(1, 5)), 3);
    }

    #[test]
    fn classes_have_ids_and_colours() {
        assert_eq!(code_class("comment"), 1);
        assert_eq!(code_class("heading"), 13);
        assert_eq!(code_class("nothing"), 0);
        let t = CodeTheme::dark();
        assert_eq!(t.palette.len(), CODE_CLASSES.len() + 1);
        assert_eq!(t.class_color(0), t.text);
        assert_eq!(t.class_color(999), t.text);
    }

    #[test]
    fn code_and_terminal_text_is_readable_on_their_backgrounds() {
        fn contrast(a: Color, b: Color) -> f32 {
            let lum = |c: Color| {
                let ch = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
                0.2126 * ch(c.0[0]) + 0.7152 * ch(c.0[1]) + 0.0722 * ch(c.0[2])
            };
            let (x, y) = (lum(a), lum(b));
            (x.max(y) + 0.05) / (x.min(y) + 0.05)
        }
        let t = CodeTheme::dark();
        for c in &t.palette {
            assert!(contrast(*c, t.bg) >= 4.5, "{c:?}: {}", contrast(*c, t.bg));
        }
        assert!(contrast(t.line_number, t.gutter_bg) >= 4.5);
        let term = crate::widgets::TerminalTheme::dark();
        assert!(contrast(term.fg, term.bg) >= 4.5);
        assert!(contrast(term.cursor_text, term.cursor) >= 4.5);
    }

    #[test]
    fn highlighting_is_asked_for_in_runs_that_skip_folded_lines() {
        let body: String = (0..500).map(|i| format!("    x{i}();\n")).collect();
        let mut e = CodeEditor::new(&format!("fn a() {{\n{body}}}\nz"));
        assert!(e.fold(0));
        let rows = e.row_count();
        assert_eq!(e.want_tokens(0..rows), (Some(0..1), true), "the line folded at, then a stop");
        assert_eq!(e.want_tokens(0..rows), (Some(501..503), false), "after the fold");
        assert_eq!(e.want_tokens(0..rows), (None, false), "asked for already");
        assert!(!e.asked.contains(&1) && !e.asked.contains(&500), "the hidden lines aren't asked for");
    }

    #[test]
    fn highlighting_already_had_on_both_sides_of_a_fold_doesnt_join_runs_over_it() {
        let body: String = (0..500).map(|i| format!("    x{i}();\n")).collect();
        let mut e = CodeEditor::new(&format!("w\nfn a() {{\n{body}}}\nz\nq"));
        assert!(e.fold(1));
        // The line folded at and the one after the fold have theirs
        e.set_tokens(1, vec![(1, 1)]);
        e.set_tokens(502, vec![(1, 1)]);
        let rows = e.row_count();
        assert_eq!(e.want_tokens(0..rows), (Some(0..1), true), "the line before, then a stop");
        assert_eq!(e.want_tokens(0..rows), (Some(503..505), false), "after the fold");
        assert!(!e.asked.contains(&2) && !e.asked.contains(&501), "the hidden lines aren't asked for");
    }

    /// Lines whose highlighting is forgotten are asked for again; the others keep theirs.
    #[test]
    fn forgotten_highlighting_is_asked_for_again() {
        let mut e = CodeEditor::new("a\nb\nc\nd");
        let rows = e.row_count();
        assert_eq!(e.want_tokens(0..rows), (Some(0..4), false));
        for line in 0..4 {
            e.set_tokens(line, vec![(1, 1)]);
        }
        e.forget_tokens(1..3);
        assert_eq!(e.tokens(0), Some(&[(1, 1)][..]));
        assert_eq!(e.tokens(1), None);
        assert_eq!(e.want_tokens(0..rows), (Some(1..3), false), "only those forgotten");
    }

    #[test]
    fn new_text_drops_the_events_of_the_text_before() {
        let mut e = CodeEditor::new("abc");
        e.type_text("x", 0.0);
        e.events.push(EditorEvent::Save);
        e.set_text("other");
        assert!(e.take_events().is_empty());
        assert!(!e.is_dirty());
    }

    /// Lists the app gives are kept: cut down to those used, they hold no room for the rest.
    #[test]
    fn diagnostics_and_fold_ranges_cut_down_keep_room_for_only_those_kept() {
        let mut e = CodeEditor::new("a\nb\nc");
        let many = MOST_DIAGNOSTICS * 4;
        e.set_diagnostics((0..many).map(|i| Diagnostic { from: Pos::new(i % 3, 0), to: Pos::new(i % 3, 1), ..Default::default() }).collect());
        assert_eq!(e.diagnostics().len(), MOST_DIAGNOSTICS);
        assert!(e.diagnostics.capacity() < MOST_DIAGNOSTICS * 2, "room for {}", e.diagnostics.capacity());
        // Ranges past the text dropped, and past the most kept
        let mut ranges: Vec<FoldRange> = (0..100_000).map(|i| FoldRange { start: 5 + i, end: 9 + i }).collect();
        ranges.push(FoldRange { start: 0, end: 2 });
        e.set_fold_ranges(Some(ranges));
        let kept = e.server_folds.as_ref().unwrap();
        assert_eq!(kept.len(), 1);
        assert!(kept.capacity() < 16, "room for {}", kept.capacity());
    }

    /// Highlighting and messages the app gives are kept with no room past what they hold.
    #[test]
    fn tokens_and_diagnostic_messages_keep_room_for_only_what_they_hold() {
        let mut e = CodeEditor::new("let x = 1;\nb");
        let all: Vec<(u32, u16)> = (0..10_000).map(|i| (1, (i % 7) as u16)).collect();
        let line: Vec<(u32, u16)> = all.into_iter().filter(|t| t.1 == 0).take(1).collect();
        assert!(line.capacity() > 16);
        e.set_tokens(0, line);
        assert_eq!(e.tokens(0), Some(&[(1, 0)][..]));
        assert!(e.tokens[&0].capacity() < 16, "room for {}", e.tokens[&0].capacity());
        let mut message = String::with_capacity(100_000);
        message.push_str("unused");
        e.set_diagnostics(vec![Diagnostic { from: Pos::new(0, 4), to: Pos::new(0, 5), message, ..Default::default() }]);
        assert_eq!(e.diagnostics()[0].message, "unused");
        assert!(e.diagnostics()[0].message.capacity() < 64, "room for {}", e.diagnostics()[0].message.capacity());
    }

    /// A language server's range starting inside one before it, or on its last line, and ending
    /// past it is dropped, so folding it never opens part of the other.
    #[test]
    fn a_range_never_used_for_its_start_line_keeps_no_other_out() {
        // (Only the first range starting on a line is used: one after it on that line held
        // nested ranges out of the list, and counted toward the most there may be)
        let fr = |start, end| FoldRange { start, end };
        let text = (0..12).map(|i| format!("l{i}")).collect::<Vec<_>>().join("\n");
        let mut e = CodeEditor::new(&text);
        e.set_fold_ranges(Some(vec![fr(0, 10), fr(0, 4), fr(3, 8)]));
        assert_eq!(e.server_folds.as_deref(), Some(&[fr(0, 10), fr(3, 8)][..]));
        assert_eq!(e.fold_end(3), Some(8));
    }

    /// Lines asked for more than once (a wrapped line, once for each of its rows) are found
    /// once, and each gets its own block's end, as do the lines after them (2026-12-03: the
    /// scanner stuck on the second, whose nothing replaced what was found, and the lines after
    /// lost theirs too).
    #[test]
    fn fold_ends_asked_for_a_line_more_than_once_are_each_its_own() {
        let text = format!("fn a() {{ // {}\n    x;\n}}\nfn b() {{\n    y;\n}}", "long ".repeat(40));
        let mut e = CodeEditor::new(&text);
        let asked = [0, 0, 0, 1, 2, 3, 3, 4, 5];
        let ends = e.fold_ends_of(&asked);
        let want: Vec<Option<usize>> = asked.iter().map(|&l| super::fold::find_fold_end(e.lines(), l, e.tab())).collect();
        assert_eq!(ends, want);
        assert!(ends[0].is_some() && ends[5].is_some(), "both blocks fold");
        // And from what was kept, asked again
        assert_eq!(e.fold_ends_of(&asked), want);
    }

    #[test]
    fn fold_ranges_crossing_one_before_them_are_dropped() {
        let fr = |start, end| FoldRange { start, end };
        let text = (0..12).map(|i| format!("l{i}")).collect::<Vec<_>>().join("\n");
        let mut e = CodeEditor::new(&text);
        e.set_fold_ranges(Some(vec![fr(4, 9), fr(3, 7), fr(3, 4), fr(4, 6), fr(5, 6), fr(5, 8), fr(10, 11), fr(8, 10)]));
        // ((3, 4) after (3, 7) is never used, so (4, 6) is inside (3, 7) and kept)
        assert_eq!(e.server_folds.as_deref(), Some(&[fr(3, 7), fr(4, 6), fr(5, 6), fr(8, 10)][..]));
        assert!(e.fold(4) && e.fold(3));
        assert_eq!(e.folds(), &[fr(3, 7)], "(4, 6) folded with it");
        assert!(!e.fold(5));
        assert!(e.is_hidden(7) && !e.is_hidden(8));
    }

    /// Lines asked for when the cache of where blocks end is full keep what was found for them
    /// (2026-12-03: the cache was emptied first, and they read as ending nowhere, their fold
    /// marks gone for a frame).
    #[test]
    fn blocks_asked_for_as_the_fold_cache_fills_keep_their_ends() {
        let mut e = CodeEditor::new(&"fn a() {\n    x\n}\n".repeat(4_500));
        let first: Vec<usize> = (0..4_000).map(|i| i * 3).collect();
        assert_eq!(e.fold_ends_of(&first)[0], Some(1));
        let mut next = vec![0];
        next.extend((4_000..4_200).map(|i| i * 3));
        let ends = e.fold_ends_of(&next);
        assert_eq!(ends[0], Some(1), "line 0 asked again");
        assert_eq!(ends[1], Some(12_001));
    }

    /// Two views of one text keep their own carets and scrolling; a view put back after the other changed the text
    /// has its carets clipped into it and its drag ended, and one put back unchanged keeps dragging.
    #[test]
    fn two_views_of_one_text_keep_their_own_carets_and_scrolling() {
        let mut e = CodeEditor::new("one\ntwo\nthree\nfour");
        e.set_selections(vec![Selection::caret(Pos::new(3, 4))], None, false);
        e.view.scroll = crate::geom::vec2(0.0, 40.0);
        let first = e.take_view();
        // The other view: its own caret and scroll
        e.set_selections(vec![Selection::caret(Pos::new(0, 1))], None, false);
        e.view.scroll = crate::geom::vec2(0.0, 0.0);
        e.view.drag = None;
        let second = e.take_view();
        e.put_view(first.clone());
        assert_eq!((e.primary_selection().head, e.view.scroll), (Pos::new(3, 4), crate::geom::vec2(0.0, 40.0)));
        assert!(!e.view.edited, "nothing changed: nothing ended");
        e.put_view(second);
        assert_eq!((e.primary_selection().head, e.view.scroll.y), (Pos::new(0, 1), 0.0));
        // Text cut short in this view: the first's caret is clipped into it when it's put back
        e.apply_edit(vec![Change::new(Pos::new(1, 0), Pos::new(3, 4), "")], vec![Selection::caret(Pos::new(1, 0))], 0.0);
        e.put_view(first);
        assert_eq!(e.primary_selection().head, Pos::new(1, 0));
        assert!(e.view.edited, "the text changed under it: its drag ends");
    }

    /// A view put back after the text was set afresh (a file read again while two panes show
    /// it), or one taken of another editor's text, is of text that's gone: its wrapped rows are
    /// counted again and its drag ends. Both texts have no step to undo, so the last step done
    /// never told them apart: the rows kept were the old text's, more than the new text has, and
    /// drawing them read lines that aren't there.
    #[test]
    fn a_view_put_back_over_other_text_is_wrapped_again() {
        let long = format!("{}\nsecond {}\nthird", "word ".repeat(40), "word ".repeat(40));
        let mut e = CodeEditor::new(&long);
        e.wrap = true;
        e.set_wrap_columns(Some(20));
        assert!(e.row_count() > 3, "the long lines wrap");
        let view = e.take_view();
        e.set_text("new");
        e.put_view(view.clone());
        e.set_wrap_columns(Some(20));
        assert_eq!(e.row_count(), 1, "one short line takes one row");
        assert_eq!(e.row_line(0), (0, 0));
        assert!(e.view.edited, "the text changed under it: its drag ends");
        e.move_rows(1, false);
        assert_eq!(e.primary_selection().head, Pos::new(0, 3));
        // Another editor's view, neither text edited
        let mut other = CodeEditor::new("a\nb");
        other.wrap = true;
        other.set_wrap_columns(Some(20));
        other.put_view(view);
        other.set_wrap_columns(Some(20));
        assert_eq!(other.row_count(), 2);
        assert_eq!((other.row_line(0), other.row_line(1)), ((0, 0), (1, 0)));
        // A view of the text as it is keeps its rows
        let mut same = CodeEditor::new(&long);
        same.wrap = true;
        same.set_wrap_columns(Some(20));
        let rows = same.row_count();
        let kept = same.take_view();
        same.put_view(kept);
        assert!(!same.view.edited, "nothing changed: nothing ended");
        assert_eq!(same.row_count(), rows);
    }
}
