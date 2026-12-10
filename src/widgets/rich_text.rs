//! Rich text: one paragraph (or several, with line breaks) of spans in their own weight, slant,
//! size and colour, with inline code, headings and links, and text that can be selected with the
//! mouse and keyboard and copied, without being editable.
//!
//! ```
//! use fabric_ui::{Harness, RichText, Role};
//!
//! let rich = RichText::new()
//!     .heading("Tests")
//!     .text("Run ")
//!     .code("cargo test")
//!     .text(" or see ")
//!     .link("the docs", "https://example.com/docs")
//!     .text(". ")
//!     .bold("Now.")
//!     .selectable(true);
//! let mut h = Harness::new_state(|ui, opened: &mut Option<String>| {
//!     if let Some(url) = ui.rich_label(&rich).clicked_link {
//!         *opened = Some(url);
//!     }
//! }, None);
//! h.click(Role::Link, "the docs");
//! assert_eq!(h.state().as_deref(), Some("https://example.com/docs"));
//! ```

use super::text_edit::{next_word, prev_word, row_ends, row_of, word_at};
use crate::access::{AccessAction, Role};
use crate::context::{CursorIcon, Id};
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::input::{InputEvent, Key, Modifiers};
use crate::paint::SpanColors;
use crate::text::{FontId, Fonts, Galley, SharedGalley, SpanStyle};
use std::sync::Arc;
use crate::theme::Theme;
use crate::ui::{DRAG_THRESHOLD, MULTI_CLICK_DISTANCE, MULTI_CLICK_TIME, Response, Sense, Ui};

/// One span of rich text and how it's drawn. Anything not set takes the theme's.
///
/// Fields are added as it learns more, so build one from `RichSpan::new` and set what's wanted,
/// or end a struct literal with `..Default::default()`: a literal naming every field stops
/// building when one is added (`link_continued`, 2026-12-03, needs `link_continued: false`, or
/// `true` on a link's later spans to keep them one link).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RichSpan {
    pub text: String,
    /// In points (the theme's text size when None, or its heading size for a heading).
    pub size: Option<f32>,
    /// The font (the default font when None; the theme's code font for code).
    pub font: Option<FontId>,
    /// 100 to 900 (regular, 400, when None; bold, 700, for a heading).
    pub weight: Option<u16>,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    /// Inline code: in the theme's code font, on its code background.
    pub code: bool,
    /// Inline code's background (the theme's code background when None).
    pub background: Option<Color>,
    /// The text's colour (the theme's text colour, its link colour for a link, its strong text
    /// colour for a heading, when None).
    pub color: Option<Color>,
    /// Where the span links to: it reports clicks, shows the pointing hand, and is a stop on
    /// the Tab order (Enter opens it).
    pub link: Option<String>,
    /// Part of the link of the span before it (one link in several styles, as markdown's
    /// `[Read **the docs**](...)`): one Tab stop and one link for screen readers with it.
    /// Otherwise each link span is a link of its own, though it goes where the one before goes
    /// (2026-12-03: links side by side to one place were one, `PDFHTML`).
    pub link_continued: bool,
    /// A heading of this level (from 1), for screen readers.
    pub heading: Option<u32>,
    /// What a search found (`RichText::marked`): drawn on the theme's `found` tint.
    pub found: bool,
    /// Room added after each letter, in ems of its size, as CSS's `letter-spacing` (headings in
    /// capitals are spaced out by the theme's `heading_spacing`).
    pub letter_spacing: f32,
}

impl RichSpan {
    /// Plain text.
    pub fn new(text: impl Into<String>) -> RichSpan {
        RichSpan { text: text.into(), ..Default::default() }
    }

    /// Its style for layout, with what it doesn't set taken from `theme`. (A hovered link is
    /// underlined over its layout, not laid out again: `Galley::underline_rects`.)
    fn style(&self, theme: &Theme) -> SpanStyle {
        let size = self.size.unwrap_or(match self.heading {
            Some(1) => theme.heading_size + 5.0,
            Some(2) => theme.heading_size,
            Some(_) => theme.text_size + 1.0,
            None => theme.text_size,
        });
        let font = self.font.unwrap_or(if self.code { theme.code_font } else { FontId::DEFAULT });
        let weight = self.weight.unwrap_or(if self.heading.is_some() { 700 } else { 400 });
        let underline = self.underline || (self.link.is_some() && theme.underline_links);
        SpanStyle { font, size, weight, italic: self.italic, underline, strikethrough: self.strikethrough, background: self.code, letter_spacing: self.letter_spacing * size }
    }

    fn colors(&self, theme: &Theme, enabled: bool) -> SpanColors {
        let text = self.color.unwrap_or(if self.link.is_some() {
            theme.link
        } else if self.heading.is_some() {
            theme.strong_text
        } else {
            theme.text
        });
        let text = if enabled { text } else { theme.weak_text };
        // (Found inline code on the found tint, which its own box would cover)
        let background = match (self.code, self.found) {
            (true, true) => theme.found,
            (true, false) => self.background.unwrap_or(theme.code_bg),
            _ => Color::TRANSPARENT,
        };
        SpanColors { text, background }
    }
}

/// Rich text, built span by span:
///
/// ```
/// # use fabric_ui::RichText;
/// let rich = RichText::new().text("Run ").code("cargo test").text(" or see ").link("the docs", "https://example.com").bold(" now");
/// assert_eq!(rich.plain_text(), "Run cargo test or see the docs now");
/// ```
///
/// Each method adds a span; `size`, `color`, `weight` and `font` change the last one. Shown
/// with `Ui::rich_label`, wrapped to the width it's given, as one paragraph (`newline` and
/// `heading` break lines within it).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RichText {
    pub spans: Vec<RichSpan>,
    /// Its text is selected on its own, with the keyboard as well as the mouse (focused when
    /// clicked; Shift with the arrows, Ctrl+A), and copied (Ctrl+C). Without it, its text is
    /// selected with the mouse along with the other text round it, as all text is (see
    /// `text_select`).
    pub selectable: bool,
    /// Kept on one line rather than wrapped to the width given.
    pub no_wrap: bool,
    /// A heading was added last: the next span starts on a line of its own.
    break_pending: bool,
}

impl From<&str> for RichText {
    fn from(text: &str) -> RichText {
        RichText::new().text(text)
    }
}

impl RichText {
    pub fn new() -> RichText {
        RichText::default()
    }

    /// Adds `span`.
    pub fn span(mut self, span: RichSpan) -> RichText {
        // (A span starting with its own line break is the break a heading wants)
        if std::mem::take(&mut self.break_pending) && !span.text.starts_with('\n') {
            self.spans.push(RichSpan::new("\n"));
        }
        self.spans.push(span);
        self
    }

    /// Plain text.
    pub fn text(self, text: impl Into<String>) -> RichText {
        self.span(RichSpan::new(text))
    }

    /// Bold text.
    pub fn bold(self, text: impl Into<String>) -> RichText {
        self.span(RichSpan { weight: Some(700), ..RichSpan::new(text) })
    }

    /// Italic text.
    pub fn italic(self, text: impl Into<String>) -> RichText {
        self.span(RichSpan { italic: true, ..RichSpan::new(text) })
    }

    pub fn underline(self, text: impl Into<String>) -> RichText {
        self.span(RichSpan { underline: true, ..RichSpan::new(text) })
    }

    pub fn strikethrough(self, text: impl Into<String>) -> RichText {
        self.span(RichSpan { strikethrough: true, ..RichSpan::new(text) })
    }

    /// Inline code: in the theme's code font, on its code background.
    pub fn code(self, text: impl Into<String>) -> RichText {
        self.span(RichSpan { code: true, ..RichSpan::new(text) })
    }

    /// Text in `color`.
    pub fn colored(self, text: impl Into<String>, color: Color) -> RichText {
        self.span(RichSpan { color: Some(color), ..RichSpan::new(text) })
    }

    /// A link to `url`: a click on it, or Enter when Tab has reached it, is reported in the
    /// label's `RichResponse::clicked_link` and `FrameOutput::open_url`.
    pub fn link(self, text: impl Into<String>, url: impl Into<String>) -> RichText {
        self.span(RichSpan { link: Some(url.into()), ..RichSpan::new(text) })
    }

    /// A heading (level 2) on a line of its own: what follows starts on the next line.
    pub fn heading(self, text: impl Into<String>) -> RichText {
        self.heading_level(text, 2)
    }

    /// A heading of `level` (1 is the largest) on a line of its own.
    /// A heading of several spans (its links, code and emphasis kept), at `level`: one heading,
    /// on a line of its own, as `heading_level`.
    pub(crate) fn heading_spans(mut self, spans: Vec<RichSpan>, level: u32) -> RichText {
        if self.spans.last().is_some_and(|s| !s.text.ends_with('\n')) {
            self = self.newline();
        }
        for span in spans {
            self = self.span(RichSpan { heading: Some(level.max(1)), ..span });
        }
        self.break_pending = true;
        self
    }

    pub fn heading_level(mut self, text: impl Into<String>, level: u32) -> RichText {
        if self.spans.last().is_some_and(|s| !s.text.ends_with('\n')) {
            self = self.newline();
        }
        let mut r = self.span(RichSpan { heading: Some(level.max(1)), ..RichSpan::new(text) });
        r.break_pending = true;
        r
    }

    /// A line break.
    pub fn newline(self) -> RichText {
        self.text("\n")
    }

    /// A blank line between paragraphs.
    pub fn paragraph(self) -> RichText {
        self.text("\n\n")
    }

    /// The last span's size in points (one that isn't a positive number: the theme's).
    pub fn size(mut self, size: f32) -> RichText {
        if let Some(s) = self.spans.last_mut() {
            s.size = (size.is_finite() && size > 0.0).then_some(size);
        }
        self
    }

    /// The last span's colour.
    pub fn color(mut self, color: Color) -> RichText {
        if let Some(s) = self.spans.last_mut() {
            s.color = Some(color);
        }
        self
    }

    /// The last span's weight (100 to 900; 700 is bold).
    pub fn weight(mut self, weight: u16) -> RichText {
        if let Some(s) = self.spans.last_mut() {
            s.weight = Some(weight);
        }
        self
    }

    /// The last span's font (one added to the context's fonts).
    pub fn font(mut self, font: FontId) -> RichText {
        if let Some(s) = self.spans.last_mut() {
            s.font = Some(font);
        }
        self
    }

    /// Whether its text is selected on its own, with the keyboard too (see the field).
    pub fn selectable(mut self, selectable: bool) -> RichText {
        self.selectable = selectable;
        self
    }

    /// Kept on one line rather than wrapped.
    pub fn no_wrap(mut self) -> RichText {
        self.no_wrap = true;
        self
    }

    /// Its text without styles, as it's copied.
    pub fn plain_text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }

}

/// What a rich label did this frame.
#[derive(Clone, Debug, Default)]
pub struct RichResponse {
    /// The whole text's.
    pub response: Response,
    /// The link opened this frame (clicked, or Enter on it), for the app to open.
    pub clicked_link: Option<String>,
    /// The link under the pointer.
    pub hovered_link: Option<String>,
    /// What's selected, in characters of its text (start, end), when anything is.
    pub selection: Option<(usize, usize)>,
    /// Where the first of its spans marked `found` is drawn (on screen), when it has any.
    pub found: Option<Rect>,
}

/// What a rich label keeps between frames: its selection, and the presses that make it.
#[derive(Default, Debug)]
struct RichState {
    /// Where the selection started and where it ends (the caret, unseen), in characters.
    anchor: usize,
    cursor: usize,
    had_focus: bool,
    /// The focus generation (`Memory::focus_gen`) as it was last drawn: moved on while it had
    /// focus, focus left it meanwhile.
    focus_gen: u64,
    /// Presses in quick succession at one place: 1, then 2 (a word), then 3 (a paragraph).
    clicks: u32,
    last_press: f64,
    press_pos: Vec2,
    /// The last press's number (`Memory::presses`): only the press right after it counts on.
    press_number: u64,
    /// The link the pointer went down on.
    pressed_link: Option<usize>,
    /// The x a selection moving up and down keeps to.
    goal_x: Option<f32>,
    /// A press held to select, the caret following the pointer. A key that changes the
    /// selection meanwhile (Ctrl+A, Shift with the arrows) ends it, so it isn't undone.
    drag: bool,
    /// The held press went past the drag threshold from where it was pressed: only then does
    /// the caret follow the pointer, so a tremor between press and release selects nothing.
    dragging: bool,
}

impl RichState {
    /// As a label starts: nothing selected, pressed or focused.
    fn at_rest(&self) -> bool {
        self.anchor == 0 && self.cursor == 0 && !self.had_focus && self.clicks == 0 && self.pressed_link.is_none() && self.goal_x.is_none() && !self.drag && !self.dragging
    }
}

/// Rich text longer than this (in bytes) keeps what it's drawn from between frames, and tells
/// screen readers the part in view rather than all of it (as a long label does).
const LONG_TEXT: usize = 10_000;
/// Where every this many characters start is noted, to find a character's byte.
const MARK_EVERY: usize = 1024;

#[cfg(test)]
thread_local! {
    /// Bytes of long rich texts copied (into what's kept of them), and times one was laid out.
    static RICH_COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RICH_LAID: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Rectangles of selections drawn.
    static RICH_HIGHLIGHTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Where links and headings are drawn, found from a layout (once a layout, for a long text).
    static RICH_MARKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Characters stepped over to find one's byte (`Plain::byte_of`), and pieces of a hovered
    /// link's underline drawn.
    static RICH_STEPPED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RICH_UNDERLINED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A text as selecting it needs it, without a `char` or a cluster start for every character:
/// where every `MARK_EVERY`th character starts, and the characters joined to a cluster before
/// them.
#[derive(Default)]
struct Plain {
    text: String,
    /// Its length in characters.
    n: usize,
    /// Where every `MARK_EVERY`th character starts, in bytes.
    marks: Vec<usize>,
    /// Each character that isn't the first of its cluster, with the cluster's first, in order.
    joined: Vec<(usize, usize)>,
}

impl Plain {
    fn new(text: String) -> Plain {
        let chars: Vec<char> = text.chars().collect();
        let joined = crate::text::cluster_starts(&chars).into_iter().enumerate().filter(|&(i, s)| i != s).collect();
        let marks = text.char_indices().step_by(MARK_EVERY).map(|(b, _)| b).collect();
        Plain { n: chars.len(), text, marks, joined }
    }

    /// Where character `c` starts, in bytes (the text's end from its end on).
    fn byte_of(&self, c: usize) -> usize {
        let Some(&from) = self.marks.get(c / MARK_EVERY) else { return self.text.len() };
        #[cfg(test)]
        RICH_STEPPED.with(|n| n.set(n.get() + c % MARK_EVERY));
        self.text[from..].char_indices().nth(c % MARK_EVERY).map_or(self.text.len(), |(b, _)| from + b)
    }

    /// Character `i`.
    fn char_at(&self, i: usize) -> Option<char> {
        self.text[self.byte_of(i)..].chars().next()
    }

    /// Characters `a..b`.
    fn chars(&self, a: usize, b: usize) -> &str {
        &self.text[self.byte_of(a)..self.byte_of(b)]
    }

    /// Where the cluster holding character `i` starts (`i` itself when it's a cluster's first).
    fn start_of(&self, i: usize) -> usize {
        self.joined.binary_search_by_key(&i, |j| j.0).map_or(i, |k| self.joined[k].1)
    }

    /// Character `i`, no further than the text's end, moved back to the start of the cluster
    /// it's inside, so a selection never splits a letter from its accent.
    fn snap(&self, i: usize) -> usize {
        if i >= self.n { self.n } else { self.start_of(i) }
    }

    /// Character `i` moved on to the end of the cluster it's inside: where a row's start goes
    /// when a mark there is joined to the line break before it.
    fn snap_forward(&self, i: usize) -> usize {
        if i >= self.n {
            return self.n;
        }
        let Ok(mut k) = self.joined.binary_search_by_key(&i, |j| j.0) else { return i };
        let mut j = i;
        while self.joined.get(k).is_some_and(|x| x.0 == j) {
            (j, k) = (j + 1, k + 1);
        }
        j.min(self.n)
    }

    /// The cluster boundary before and after character `i` (a caret steps over a whole emoji
    /// or an accented letter).
    fn prev_boundary(&self, i: usize) -> usize {
        let i = i.min(self.n);
        if i == 0 { 0 } else { self.start_of(i - 1) }
    }

    fn next_boundary(&self, i: usize) -> usize {
        if i >= self.n { self.n } else { self.snap_forward(i + 1) }
    }

    /// The paragraph round character `i` (a triple click): from the line break before it to the
    /// one after (which isn't included), in whole clusters (a mark after a line break goes with
    /// it).
    fn paragraph_at(&self, i: usize) -> (usize, usize) {
        let i = i.min(self.n);
        let at = self.byte_of(i);
        let (before, after) = self.text.split_at(at);
        let a = before.rfind('\n').map_or(0, |p| i - before[p + 1..].chars().count());
        let b = after.find('\n').map_or(self.n, |p| i + after[..p].chars().count());
        let a = self.snap_forward(a);
        (a, self.snap(b).max(a))
    }
}

/// What a rich label is drawn from, kept between frames for a long one: its text, laid out, so
/// a frame drawing it unchanged compares the spans, without joining their text, laying it out,
/// hashing or copying it.
#[derive(Default)]
struct RichKept {
    plain: Plain,
    /// The spans as given, without their text: theirs is `plain`'s, at `bytes`.
    spans: Vec<RichSpan>,
    bytes: Vec<(usize, usize)>,
    /// Each span's characters: where it starts and ends, in characters of the whole text.
    ranges: Vec<(usize, usize)>,
    /// The layout, with the styles and width it was laid out at.
    laid: Option<SharedGalley>,
    styles: Vec<SpanStyle>,
    wrap: Option<u32>,
    /// Its links and its headings, in order, where each is drawn in `marked` (the layout they
    /// were found in).
    links: Vec<Mark>,
    headings: Vec<Mark>,
    marked: Option<Arc<Galley>>,
    /// The span of the link that had focus last frame: it and the links beside it are stops on
    /// the Tab order wherever they are.
    focused: Option<usize>,
    /// The character screen readers' part of the text starts at, as last given.
    spoken_from: usize,
}

/// A link or heading: its spans `span..=last` (a link's are the spans side by side going to the
/// same place, as a link of several styles is: one link, 2026-12-03, not one for each style),
/// the rectangle round its text (from the text's top-left), and the rows `a..b` it's on.
#[derive(Copy, Clone, Debug)]
struct Mark {
    span: usize,
    last: usize,
    rect: Rect,
    rows: (usize, usize),
}

/// The marks `a..b` of `marks` on rows `ra..rb`.
fn marks_on(marks: &[Mark], (ra, rb): (usize, usize)) -> std::ops::Range<usize> {
    let a = marks.partition_point(|m| m.rows.1 <= ra);
    a..marks.partition_point(|m| m.rows.0 < rb).max(a)
}

/// Whether two spans are alike but for their text.
fn same_but_text(a: &RichSpan, b: &RichSpan) -> bool {
    let RichSpan { text: _, size, font, weight, italic, underline, strikethrough, code, background, color, link, link_continued, heading, found, letter_spacing } = a;
    *found == b.found
        && letter_spacing.to_bits() == b.letter_spacing.to_bits()
        && (*size, *font, *weight, *italic, *underline, *strikethrough, *code, *background, *color, link, *link_continued, *heading)
            == (b.size, b.font, b.weight, b.italic, b.underline, b.strikethrough, b.code, b.background, b.color, &b.link, b.link_continued, b.heading)
}

impl RichKept {
    /// Kept of `spans`: built again when they changed.
    fn take(&mut self, spans: &[RichSpan]) {
        let same = self.spans.len() == spans.len()
            && spans.iter().zip(&self.spans).zip(&self.bytes).all(|((s, k), &(a, b))| s.text == self.plain.text[a..b] && same_but_text(s, k));
        if same {
            return;
        }
        let text: String = spans.iter().map(|s| s.text.as_str()).collect();
        #[cfg(test)]
        RICH_COPIED.with(|n| n.set(n.get() + text.len()));
        let (mut at, mut c) = (0, 0);
        self.bytes.clear();
        self.ranges.clear();
        for s in spans {
            let n = s.text.chars().count();
            self.bytes.push((at, at + s.text.len()));
            self.ranges.push((c, c + n));
            (at, c) = (at + s.text.len(), c + n);
        }
        self.spans = spans
            .iter()
            .map(|s| RichSpan {
                text: String::new(),
                size: s.size,
                font: s.font,
                weight: s.weight,
                italic: s.italic,
                underline: s.underline,
                strikethrough: s.strikethrough,
                code: s.code,
                background: s.background,
                color: s.color,
                link: s.link.clone(),
                link_continued: s.link_continued,
                heading: s.heading,
                found: s.found,
                letter_spacing: s.letter_spacing,
            })
            .collect();
        self.plain = Plain::new(text);
        (self.laid, self.marked) = (None, None);
    }

    /// The text laid out in `styles` at `wrap`: this one's, when it's of them still. Its links
    /// and headings are found in it once.
    fn galley(&mut self, fonts: &mut Fonts, styles: &[SpanStyle], wrap: Option<f32>) -> Arc<Galley> {
        let wrap_bits = wrap.map(f32::to_bits);
        if !(self.laid.as_ref().is_some_and(|l| l.is_current(fonts)) && self.styles == styles && self.wrap == wrap_bits) {
            #[cfg(test)]
            RICH_LAID.with(|n| n.set(n.get() + 1));
            let spans: Vec<(&str, SpanStyle)> = self.bytes.iter().zip(styles).map(|(&(a, b), &st)| (&self.plain.text[a..b], st)).collect();
            self.laid = Some(fonts.layout_spans_shared(&spans, wrap));
            self.styles.clear();
            self.styles.extend_from_slice(styles);
            self.wrap = wrap_bits;
        }
        let galley = self.laid.as_ref().map(|l| l.galley.clone()).expect("laid out");
        if !self.marked.as_ref().is_some_and(|m| Arc::ptr_eq(m, &galley)) {
            let mark = |(i, last): (usize, usize)| {
                #[cfg(test)]
                RICH_MARKED.with(|n| n.set(n.get() + 1));
                let (a, b) = (self.ranges[i].0, self.ranges[last].1);
                let rect = galley.selection_rects(a, b).iter().fold(Rect::NOTHING, |u, r| u.union(r));
                let ra = galley.rows.partition_point(|r| r.char_start + r.spans.len() <= a);
                Mark { span: i, last, rect, rows: (ra, galley.rows.partition_point(|r| r.char_start < b).max(ra + 1)) }
            };
            // (A link's spans: those going on from the one before, to the same place)
            let mut runs: Vec<(usize, usize)> = Vec::new();
            for i in (0..self.spans.len()).filter(|&i| self.spans[i].link.is_some()) {
                match runs.last_mut() {
                    Some((_, last)) if *last + 1 == i && self.spans[i].link_continued && self.spans[i].link == self.spans[*last].link => *last = i,
                    _ => runs.push((i, i)),
                }
            }
            let links = runs.into_iter().map(mark).collect();
            // (A heading's spans: those side by side at its level, its links and code among them)
            let mut heads: Vec<(usize, usize)> = Vec::new();
            for i in (0..self.spans.len()).filter(|&i| self.spans[i].heading.is_some()) {
                match heads.last_mut() {
                    Some((_, last)) if *last + 1 == i && self.spans[i].heading == self.spans[*last].heading => *last = i,
                    _ => heads.push((i, i)),
                }
            }
            let headings = heads.into_iter().map(mark).collect();
            (self.links, self.headings, self.marked) = (links, headings, Some(galley.clone()));
        }
        galley
    }

    /// The link whose text character `c` is in, if any.
    fn link_of(&self, c: usize) -> Option<usize> {
        let k = self.links.partition_point(|m| self.ranges[m.last].1 <= c);
        self.links.get(k).filter(|m| self.ranges[m.span].0 <= c).map(|m| m.span)
    }

    /// The spans of the link starting at span `i`.
    fn link_spans(&self, i: usize) -> std::ops::RangeInclusive<usize> {
        let k = self.links.partition_point(|m| m.span < i);
        self.links.get(k).filter(|m| m.span == i).map_or(i..=i, |m| m.span..=m.last)
    }

    /// Which of its links (in `links`) are stops on the Tab order and in screen readers' tree,
    /// in order, with the rows `rows` in view: all of a short text's. Of a long one, those in
    /// view, and those that Tab moves to from what's there: the first and last, those beside
    /// the ones in view, and those beside the one with focus.
    fn link_stops(&self, long: bool, rows: (usize, usize)) -> Vec<usize> {
        let n = self.links.len();
        if !long {
            return (0..n).collect();
        }
        if n == 0 {
            return Vec::new();
        }
        let seen = marks_on(&self.links, rows);
        let mut stops = vec![0, n - 1];
        stops.extend(seen.start.saturating_sub(1)..(seen.end + 1).min(n));
        if let Some(f) = self.focused {
            let k = self.links.partition_point(|m| m.span < f);
            stops.extend(k.saturating_sub(1)..(k + 2).min(n));
        }
        stops.sort_unstable();
        stops.dedup();
        stops
    }

    /// The part of the text screen readers are told, by bytes, and the character it starts at:
    /// all of it, or of a long text the rows of `galley` (drawn at `origin`) in `clip`, or the
    /// start when none is, at most `LONG_TEXT` bytes.
    fn spoken(&self, galley: &Galley, origin: Vec2, clip: Rect) -> (usize, usize, usize) {
        let text = &self.plain.text;
        if text.len() <= LONG_TEXT {
            return (0, text.len(), 0);
        }
        let (a, b) = rows_in(galley, origin, clip);
        let first = if a < b { galley.rows[a].char_start } else { 0 };
        let from = self.plain.byte_of(first);
        let to = if a < b { self.plain.byte_of(galley.rows[b - 1].char_start + galley.rows[b - 1].spans.len()) } else { text.len() };
        let mut to = to.min(from + LONG_TEXT).max(from);
        while !text.is_char_boundary(to) {
            to -= 1;
        }
        (from, to, first)
    }
}

/// The rows `a..b` of `galley`, drawn at `origin`, inside `clip`.
fn rows_in(galley: &Galley, origin: Vec2, clip: Rect) -> (usize, usize) {
    let (top, bottom) = (clip.min.y - origin.y, clip.max.y - origin.y);
    let a = galley.rows.partition_point(|r| r.y + r.height <= top);
    (a, galley.rows.partition_point(|r| r.y < bottom).max(a))
}

fn sel(st: &RichState) -> (usize, usize) {
    (st.anchor.min(st.cursor), st.anchor.max(st.cursor))
}

/// Applies a frame's keys to a focused selectable text: Shift with the arrows, Home and End
/// selects (Ctrl moves by words, or to the text's ends), Ctrl+A selects everything, Ctrl+C
/// copies, Escape clears the selection. Returns the events used and the text copied.
fn apply_keys(plain: &Plain, galley: &Galley, st: &mut RichState, events: &[InputEvent], m: Modifiers) -> (Vec<usize>, Option<String>) {
    let (text, n) = (plain.text.as_str(), plain.n);
    let mut used = Vec::new();
    let mut copied = None;
    for (ei, e) in events.iter().enumerate() {
        let InputEvent::Key(k) = e else { continue };
        let k = *k;
        // (Always to a cluster's start: a row's ends and the place under a goal x needn't be)
        let move_to = |st: &mut RichState, to: usize| {
            st.cursor = plain.snap(to);
            if !m.shift {
                st.anchor = st.cursor;
            }
        };
        if !matches!(k, Key::Up | Key::Down) {
            st.goal_x = None;
        }
        let (a, b) = sel(st);
        match k {
            Key::Left if a != b && !m.shift && !m.command => move_to(st, a),
            Key::Right if a != b && !m.shift && !m.command => move_to(st, b),
            Key::Left if m.command => move_to(st, prev_word(text, st.cursor)),
            Key::Right if m.command => move_to(st, next_word(text, st.cursor)),
            Key::Left => move_to(st, plain.prev_boundary(st.cursor)),
            Key::Right => move_to(st, plain.next_boundary(st.cursor)),
            Key::Home if m.command => move_to(st, 0),
            Key::End if m.command => move_to(st, n),
            Key::Home | Key::End => {
                let (ra, rb) = row_ends(galley, row_of(galley, st.cursor));
                move_to(st, if k == Key::Home { plain.snap_forward(ra) } else { rb });
            }
            Key::Up | Key::Down => {
                let row = row_of(galley, st.cursor);
                let x = *st.goal_x.get_or_insert(galley.caret_pos(st.cursor).x);
                let to = if k == Key::Up && row == 0 {
                    0
                } else if k == Key::Down && row + 1 >= galley.rows.len() {
                    n
                } else {
                    let target = if k == Key::Up { row - 1 } else { row + 1 };
                    let (ra, rb) = row_ends(galley, target);
                    let r = &galley.rows[target];
                    galley.char_at(vec2(x, r.y + r.height * 0.5)).clamp(ra, rb)
                };
                let goal = st.goal_x;
                move_to(st, to);
                st.goal_x = goal;
            }
            Key::A if m.command => {
                st.anchor = 0;
                st.cursor = n;
            }
            // (Only with something to copy: otherwise it's left, for the app's Ctrl+C,
            // 2026-12-03: it was taken and did nothing)
            Key::C if m.command && a != b => copied = Some(plain.chars(a, b).to_string()),
            // Only used when there's a selection to clear: otherwise it's left (to close a
            // dialog, say)
            Key::Escape if a != b => st.anchor = st.cursor,
            _ => continue,
        }
        used.push(ei);
    }
    (used, copied)
}

impl Ui<'_> {
    /// How wide `rich` is on one line, laid out as `rich_label` lays it out (its fonts, sizes,
    /// weights and code boxes): the room it needs not to wrap.
    pub fn rich_width(&mut self, rich: &RichText) -> f32 {
        let theme = self.theme().clone();
        let styles: Vec<SpanStyle> = rich.spans.iter().map(|s| s.style(&theme)).collect();
        let spans: Vec<(&str, SpanStyle)> = rich.spans.iter().zip(styles).map(|(s, st)| (s.text.as_str(), st)).collect();
        self.ctx.fonts.layout_spans_shared(&spans, None).galley.size.x
    }

    /// Rich text (see `RichText`): wrapped to the width available unless `no_wrap`, its links
    /// clicked or reached with Tab, and its text selected and copied: on its own, with the
    /// keyboard too, when it's `selectable`, or else with the mouse, with the text round it.
    pub fn rich_label(&mut self, rich: &RichText) -> RichResponse {
        let theme = self.theme().clone();
        let id = self.next_id();
        let wrap = if rich.no_wrap { None } else { Some(self.available_width().max(1.0)) };
        let enabled = self.enabled;
        // (A long text's text and layout are kept, so an unchanged frame costs what's in view)
        let long = rich.spans.iter().map(|s| s.text.len()).sum::<usize>() > LONG_TEXT;
        // (Under an id of its own: the selection is kept under the label's)
        let kept_id = id.with("kept");
        let mut kept = if long { self.ctx.take_state::<RichKept>(kept_id) } else { RichKept::default() };
        kept.take(&rich.spans);
        let styles: Vec<SpanStyle> = rich.spans.iter().map(|s| s.style(&theme)).collect();
        let galley = kept.galley(&mut self.ctx.fonts, &styles, wrap);
        let rect = self.allocate(galley.size);
        let origin = rect.min;
        // (Text that isn't `selectable` is selected with the rest of the page's, by `text_select`:
        // it takes a press only on a link, or while one it took is held)
        let on_link = || self.ctx.input.pointer.is_some_and(|p| galley.char_under(p - origin).is_some_and(|c| kept.link_of(c).is_some()));
        let sense = if rich.selectable {
            // Clicked into for the keyboard, but not a stop on the Tab order: its links are
            Sense { click: true, drag: true, focusable: true, tab: false }
        } else if kept.links.is_empty() || !(self.ctx.memory.active == Some(id) || on_link()) {
            Sense::HOVER
        } else {
            Sense::CLICK_NO_TAB
        };
        let mut r = self.interact(rect, id, sense);
        let mut st: RichState = self.ctx.take_state::<RichState>(id);
        // Focused as last drawn, but focus went elsewhere and came back since, before it was
        // drawn again: it lost it, and its selection went
        // (Not when lent to its own context menu, or the menu bar, which give it back: its Copy
        // copies the selection; given back as drawn, it's still lent)
        let lent_out = super::menu::focus_lent_by(self.ctx, id);
        let lent = !self.ctx.has_focus(id) && lent_out;
        let returned = self.ctx.has_focus(id) && (lent_out || super::menu::focus_returned_to(self.ctx, id));
        if st.had_focus && !lent && !returned && st.focus_gen != self.ctx.memory.focus_generation() {
            st.had_focus = false;
            st.anchor = st.cursor;
        }
        // (Kept to whole clusters, as the text may have changed since)
        st.anchor = kept.plain.snap(st.anchor);
        st.cursor = kept.plain.snap(st.cursor);

        // The link under the pointer: only where its text is drawn
        let pointer = self.ctx.input.pointer;
        let link_at = |p: Vec2, g: &Galley| -> Option<usize> {
            if kept.links.is_empty() {
                return None;
            }
            kept.link_of(g.char_under(p - origin)?)
        };
        let hovered_link = if r.hovered && enabled { pointer.and_then(|p| link_at(p, &galley)) } else { None };
        let plain = &kept.plain;

        // The pointer: pressing on a link and letting go on it opens it; pressing on the text
        // selects from there, and presses in quick succession select a word, then a paragraph
        let mut opened: Option<usize> = None;
        // (By when the press was made, which may be before this frame: see `UiInput::button_time`)
        let now = self.ctx.input.click_time();
        if r.pressed
            && let Some(p) = pointer
        {
            // (With no press of either button between, and not after a clock gone back)
            let number = self.ctx.memory.presses;
            let again = st.press_number + 1 == number && (0.0..MULTI_CLICK_TIME).contains(&(now - st.last_press)) && (p - st.press_pos).length() < MULTI_CLICK_DISTANCE;
            st.clicks = if again { (st.clicks % 3) + 1 } else { 1 };
            st.last_press = now;
            st.press_pos = p;
            st.press_number = number;
            st.pressed_link = link_at(p, &galley);
            st.goal_x = None;
            if rich.selectable {
                let c = plain.snap(galley.char_at(p - origin));
                st.drag = st.clicks == 1;
                st.dragging = false;
                match st.clicks {
                    2 => (st.anchor, st.cursor) = word_at(&plain.text, galley.char_under(p - origin).unwrap_or(c)),
                    3 => (st.anchor, st.cursor) = plain.paragraph_at(c),
                    _ => {
                        st.cursor = c;
                        if !(self.ctx.input.modifiers.shift && st.had_focus) {
                            st.anchor = c;
                        }
                    }
                }
            }
        }
        // Held, or let go (the pointer can move in the frame it's let go, with no held frame
        // since the press): past the threshold from the press, in whichever frame, it's a drag
        // (`press_dragged`), and the caret follows the pointer. A drag isn't a click: it opens
        // no link, and the next press isn't the second of a double click
        let dragged = rich.selectable && self.press_dragged(&mut r);
        if !r.pressed
            && (r.is_pointer_down || r.drag_released)
            && rich.selectable
            && st.drag
            && let Some(p) = pointer
        {
            st.dragging |= dragged;
            if st.dragging {
                st.cursor = plain.snap(galley.char_at(p - origin));
            }
        }
        if dragged && r.drag_released {
            st.clicks = 0;
        }
        if !r.is_pointer_down {
            st.drag = false;
            st.dragging = false;
        }
        // A screen reader setting the selection, in whole clusters, in the part of the text it
        // was given
        if rich.selectable
            && enabled
            && let Some(AccessAction::SetTextSelection(a, b)) = self.take_access_request(id, |a| matches!(a, AccessAction::SetTextSelection(..)))
        {
            let from = kept.spoken_from;
            st.anchor = plain.snap(from.saturating_add(a));
            st.cursor = plain.snap(from.saturating_add(b));
            st.goal_x = None;
            st.drag = false;
            self.ctx.request_focus(id);
        }
        if r.clicked
            && let (Some(link), Some(p)) = (st.pressed_link, pointer)
            && link_at(p, &galley) == Some(link)
            && (p - st.press_pos).length() <= DRAG_THRESHOLD
        {
            opened = Some(link);
        }
        if r.drag_released {
            st.pressed_link = None;
        }

        // The keyboard, while it has focus
        let focused = self.ctx.has_focus(id);
        if focused && rich.selectable {
            // (None behind an open modal dialog, or disabled)
            let events = self.take_events();
            let before = (st.anchor, st.cursor);
            let (used, copied) = apply_keys(plain, &galley, &mut st, &events, self.ctx.input.modifiers);
            if (st.anchor, st.cursor) != before {
                st.drag = false;
            }
            self.give_back_events(events.into_iter().enumerate().filter(|(i, _)| !used.contains(i)).map(|(_, e)| e).collect());
            if copied.is_some() {
                self.ctx.output.copied_text = copied;
            }
        }
        // A selection goes when focus does (as one selection in a window does)
        let lent = !focused && super::menu::focus_lent_by(self.ctx, id);
        if st.had_focus && !focused && !r.pressed && !lent {
            st.anchor = st.cursor;
        }
        if !lent {
            st.had_focus = focused;
            st.focus_gen = self.ctx.memory.focus_generation();
        }

        // Drawn: the selection of the rows in view, then the text
        let shared = !rich.selectable;
        let passive = if shared { self.selectable_text(&r, origin, &galley, || galley.clone(), || kept.plain.text.clone()) } else { None };
        let (a, b) = sel(&st);
        let (ra, rb) = rows_in(&galley, origin, self.clip);
        if rich.selectable && a != b && ra < rb {
            let last = &galley.rows[rb - 1];
            let (va, vb) = (a.max(galley.rows[ra].char_start), b.min(last.char_start + last.spans.len()));
            for sr in galley.selection_rects(va, vb) {
                #[cfg(test)]
                RICH_HIGHLIGHTED.with(|n| n.set(n.get() + 1));
                self.paint_rect(sr.translate(origin), theme.selection, 2.0);
            }
        }
        // What a search found, on its tint under the text (the first's place told, drawn or not)
        let mut found = None;
        for (i, _) in rich.spans.iter().enumerate().filter(|(_, s)| s.found) {
            let (a, b) = kept.ranges[i];
            for fr in galley.selection_rects(a, b) {
                let fr = fr.translate(origin);
                found.get_or_insert(fr);
                if !rich.spans[i].code {
                    self.paint_rect(fr, theme.found, 2.0);
                }
            }
        }
        let colors: Vec<SpanColors> = rich.spans.iter().map(|s| s.colors(&theme, enabled)).collect();
        self.paint_rich_galley(origin, &galley, &colors);
        // A hovered link is underlined, even where links aren't: over the layout, as laying it
        // out underlined would draw it, on the rows in view
        if let Some(link) = hovered_link
            && ra < rb
        {
            let last = &galley.rows[rb - 1];
            // (Each of its spans, in its own size and colour)
            for i in kept.link_spans(link).filter(|&i| !styles[i].underline) {
                let (a, b) = kept.ranges[i];
                let (a, b) = (a.max(galley.rows[ra].char_start), b.min(last.char_start + last.spans.len()));
                for u in galley.underline_rects(a, b, styles[i].size, |c| plain.char_at(c)) {
                    #[cfg(test)]
                    RICH_UNDERLINED.with(|n| n.set(n.get() + 1));
                    self.paint_rect(u.translate(origin), colors[i].text, 0.0);
                }
            }
        }
        if hovered_link.is_some() {
            self.set_cursor_icon(CursorIcon::PointingHand);
        } else if r.hovered && rich.selectable {
            self.set_cursor_icon(CursorIcon::Text);
        }

        // The text (of a long one, the part in view), and under it its headings and links (each
        // a stop on the Tab order)
        let role = if rich.selectable { Role::Document } else { Role::Paragraph };
        let (from, to, first) = kept.spoken(&galley, origin, self.clip);
        let said = &plain.text[from..to];
        let node = self.access(&r, role, said);
        node.read_only = true;
        if shared && to - from == plain.text.len() {
            node.text_selection = passive;
        }
        if rich.selectable {
            let last = if to - from == plain.text.len() { plain.n } else { first + said.chars().count() };
            let at = |i: usize| i.clamp(first, last) - first;
            node.text_selection = Some((at(st.anchor), at(st.cursor)));
        }
        // (Of a long text, those of the rows in view, and the links Tab moves to from there:
        // their places were found as it was laid out)
        let rows = rows_in(&galley, origin, self.clip);
        let headings = if long { &kept.headings[marks_on(&kept.headings, rows)] } else { &kept.headings[..] };
        let stops = kept.link_stops(long, rows);
        let mut focused_link = None;
        self.with_access_parent(id, |ui| {
            for m in headings {
                let span = &rich.spans[m.span];
                let Some(level) = span.heading else { continue };
                let hid = id.with(("heading", m.span));
                // (All its spans' text)
                let label: String = (m.span..=m.last).map(|j| rich.spans[j].text.as_str()).collect();
                ui.access_node(hid, m.rect.translate(origin), Role::Heading, label.trim_end_matches('\n')).level = Some(level);
            }
            for &k in &stops {
                let (i, lr) = (kept.links[k].span, kept.links[k].rect.translate(origin));
                let lid = id.with(("link", i));
                let (has_focus, activated) = ui.link_stop(lid, lr);
                if activated {
                    opened = Some(i);
                }
                if has_focus {
                    focused_link = Some(i);
                }
                let lresp = Response { id: lid, rect: lr, enabled, hovered: hovered_link == Some(i), has_focus, ..Default::default() };
                let label: String = (i..=kept.links[k].last).map(|j| rich.spans[j].text.as_str()).collect();
                ui.access(&lresp, Role::Link, &label).url = rich.spans[i].link.clone();
            }
        });

        let clicked_link = opened.and_then(|i| rich.spans[i].link.clone());
        if clicked_link.is_some() {
            self.ctx.output.open_url = clicked_link.clone();
        }
        let selection = (rich.selectable && a != b).then_some((a, b));
        // (A label at rest keeps nothing: most labels are never selected or clicked)
        if !st.at_rest() {
            *self.ctx.state::<RichState>(id) = st;
        }
        if long {
            (kept.spoken_from, kept.focused) = (first, focused_link);
            *self.ctx.state::<RichKept>(kept_id) = kept;
        }
        RichResponse { response: r, clicked_link, hovered_link: hovered_link.and_then(|i| rich.spans[i].link.clone()), selection, found }
    }

    /// Text that wraps to the width available and can be selected and copied (drag, double
    /// click a word, triple click a paragraph, Shift with a click or the arrows, Ctrl+A,
    /// Ctrl+C), but not edited.
    pub fn selectable_label(&mut self, text: &str) -> RichResponse {
        self.rich_label(&RichText::new().text(text).selectable(true))
    }

    /// A link's stop on the Tab order, its focus ring at `rect`: whether it has focus, and
    /// whether Enter or a screen reader opened it this frame. The pointer is the label's, which
    /// knows where on its rows the link's text is.
    fn link_stop(&mut self, id: Id, rect: Rect) -> (bool, bool) {
        if !self.enabled {
            // (A link drawn disabled gives up focus, as other widgets do)
            self.ctx.surrender_focus(id);
            return (false, false);
        }
        // (A link in a popup has its ring drawn in the popup's own drawing)
        let ring_area = self.ctx.painter.current_area().map(|(i, _)| i).filter(|_| self.layer != crate::paint::LayerId::Background);
        if let Some(s) = self.focus_scope {
            self.ctx.memory.scopes.insert(id, s);
        }
        self.tab_stop(id, rect);
        // (A screen reader may move focus to it)
        self.ctx.memory.focus_targets.insert(id);
        let mem = &mut self.ctx.memory;
        let has_focus = mem.focus == Some(id);
        if has_focus {
            mem.focus_ring = Some((rect, self.clip, self.layer, ring_area));
        }
        let keyed = has_focus && self.keys_reach(rect) && self.consume_plain_key(Key::Enter);
        let asked = self.take_access_request(id, |a| *a == AccessAction::Click).is_some();
        (has_focus, keyed || asked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Harness;
    use crate::UiInput;
    use crate::input::InputEvent;

    const DOCS: &str = "https://example.com/docs";

    fn task_proxy_line() -> RichText {
        RichText::new().text("Run ").code("cargo test").text(" or see ").link("the docs", DOCS).text(" and ").link("the guide", "https://example.com/guide").bold(" now.")
    }

    /// Text chosen in a focused label; a click on a field drawn after it, then a screen reader
    /// focusing the label again, before it was drawn without focus (2026-12-03): the choice
    /// stayed, as though focus never left.
    #[test]
    fn focus_leaving_and_coming_back_between_draws_clears_the_selection() {
        use crate::access::{AccessAction, AccessRequest};
        let mut h = Harness::new_state(
            |ui, s: &mut (Option<(usize, usize)>, String)| {
                s.0 = ui.rich_label(&RichText::new().text("hello world").selectable(true)).selection;
                ui.text_edit(&mut s.1, "B");
            },
            (None, String::new()),
        );
        let label = h.get(Role::Document, "hello world");
        h.click(Role::Document, "hello world");
        h.shortcut(crate::input::Modifiers::COMMAND, crate::input::Key::A);
        assert_eq!(h.state().0, Some((0, 11)));
        let b = h.get(Role::TextInput, "B").rect.center();
        h.run(UiInput { pointer: Some(b), primary: crate::ButtonState { down: false, pressed: true, released: true }, ..Default::default() });
        h.run(UiInput { events: vec![InputEvent::Access(AccessRequest { target: label.id, action: AccessAction::Focus })], ..Default::default() });
        assert_eq!(h.focused().map(|n| n.id), Some(label.id));
        assert_eq!(h.state().0.filter(|(a, b)| a != b), None, "focus left it: nothing chosen");
    }

    /// A selectable label's own context menu borrows its focus and gives it back (2026-12-03):
    /// its selection went as the menu opened, so the menu's Copy saw none, and Ctrl+C after
    /// Escape copied nothing.
    #[test]
    fn focus_lent_to_its_context_menu_keeps_the_selection() {
        // The label's selection, and the one its menu's Copy saw
        type Seen = (Option<(usize, usize)>, Option<Option<(usize, usize)>>);
        let mut h = Harness::new_state(
            |ui, s: &mut Seen| {
                let r = ui.rich_label(&RichText::new().text("hello world").selectable(true));
                s.0 = r.selection;
                ui.context_menu(&r.response, |ui| {
                    if ui.menu_item("Copy").clicked {
                        s.1 = Some(r.selection);
                    }
                });
            },
            (None, None),
        );
        h.click(Role::Document, "hello world");
        h.shortcut(crate::input::Modifiers::COMMAND, crate::input::Key::A);
        assert_eq!(h.state().0, Some((0, 11)));
        h.right_click(Role::Document, "hello world");
        assert_eq!(h.focused().map(|n| n.role), Some(Role::Menu));
        assert_eq!(h.state().0, Some((0, 11)), "kept while the menu is open");
        h.press(crate::input::Key::Escape);
        assert_eq!(h.state().0, Some((0, 11)));
        h.shortcut(crate::input::Modifiers::COMMAND, crate::input::Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("hello world"));
        h.right_click(Role::Document, "hello world");
        h.click(Role::MenuItem, "Copy");
        assert_eq!(h.state().1, Some(Some((0, 11))), "the menu's Copy sees the selection");
    }

    /// Focus taken from a selectable label to the menu bar and back (F10 then Escape, F10 twice,
    /// Escape out of a menu then off the bar) keeps its selection, as lent to its context menu
    /// (2026-12-03: it went as focus left, and Ctrl+C after coming back copied nothing).
    #[test]
    fn focus_lent_to_the_menu_bar_keeps_the_selection() {
        use crate::input::{Key, Modifiers};
        // (Drawn after the bar, and before it: it sees focus given back as it's drawn, or the
        // next frame)
        for (way, label_first) in (0..3).flat_map(|w| [(w, false), (w, true)]) {
            let mut h = Harness::new(move |ui| {
                if label_first {
                    ui.rich_label(&RichText::new().text("hello world").selectable(true));
                }
                ui.menu_bar(|ui| {
                    ui.menu("File", |ui| {
                        ui.menu_item("New");
                    });
                });
                if !label_first {
                    ui.rich_label(&RichText::new().text("hello world").selectable(true));
                }
            });
            h.steps(2);
            h.click(Role::Document, "hello world");
            h.shortcut(Modifiers::COMMAND, Key::A);
            h.press(Key::F10);
            assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("File"), "way {way}, label first {label_first}");
            match way {
                0 => {
                    h.press(Key::Escape);
                }
                1 => {
                    h.press(Key::F10);
                }
                _ => {
                    h.press(Key::Down).steps(1);
                    h.press(Key::Escape).press(Key::Escape);
                }
            }
            h.steps(1);
            assert_eq!(h.focused().map(|n| n.role), Some(Role::Document), "way {way}, label first {label_first}");
            h.shortcut(Modifiers::COMMAND, Key::C);
            assert_eq!(h.take_copied().as_deref(), Some("hello world"), "way {way}, label first {label_first}");
        }
    }

    /// A selectable label's context menu closed by a second right-click on the label, clear of
    /// the menu (2026-12-03): the focus it lent was left on the menu gone, the selection went
    /// with it, and the reopened menu's Copy had nothing. It's lent again, and Copy sees it.
    #[test]
    fn a_context_menu_opened_again_by_a_second_right_click_keeps_the_selection() {
        use crate::input::ButtonState;
        type Seen = (Option<(usize, usize)>, Option<Option<(usize, usize)>>);
        const TEXT: &str = "hello world, a selectable label with more words";
        let mut h = Harness::new_state(
            |ui, s: &mut Seen| {
                let r = ui.rich_label(&RichText::new().text(TEXT).selectable(true));
                s.0 = r.selection;
                ui.context_menu(&r.response, |ui| {
                    if ui.menu_item("Copy").clicked {
                        s.1 = Some(r.selection);
                    }
                });
            },
            (None, None),
        );
        h.click(Role::Document, TEXT);
        h.shortcut(crate::input::Modifiers::COMMAND, crate::input::Key::A);
        let all = Some((0, TEXT.len()));
        assert_eq!(h.state().0, all);
        let f = h.get(Role::Document, TEXT).rect;
        for x in [f.max.x - 10.0, f.min.x + 5.0] {
            let p = vec2(x, f.center().y);
            h.run(UiInput { pointer: Some(p), secondary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
            h.run(UiInput { pointer: Some(p), secondary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
        }
        assert_eq!(h.state().0, all, "kept as the menu opens again");
        h.click(Role::MenuItem, "Copy");
        assert_eq!(h.state().1, Some(all), "the menu's Copy sees the selection");
    }

    #[test]
    fn the_builder_keeps_spans_in_order_and_headings_on_lines_of_their_own() {
        let rich = RichText::new().heading("Tests").text("Run ").code("cargo test").heading_level("More", 3).italic("then").size(20.0);
        assert_eq!(rich.plain_text(), "Tests\nRun cargo test\nMore\nthen");
        assert_eq!(rich.spans.last().unwrap().size, Some(20.0), "size changes the last span");
        assert!(rich.spans.last().unwrap().italic);
        assert_eq!(rich.spans.iter().filter_map(|s| s.heading).collect::<Vec<_>>(), vec![2, 3]);
        assert_eq!(RichText::from("plain").plain_text(), "plain");
    }

    #[test]
    fn consecutive_headings_are_a_line_each_with_no_blank_line_between() {
        let rich = RichText::new().heading("One").heading_level("Two", 3).heading("Three").text("Body");
        assert_eq!(rich.plain_text(), "One\nTwo\nThree\nBody");
        // A line break or paragraph written after a heading is the heading's own break
        assert_eq!(RichText::new().heading("One").newline().text("Body").plain_text(), "One\nBody");
        assert_eq!(RichText::new().heading("One").paragraph().text("Body").plain_text(), "One\n\nBody");
    }

    #[test]
    fn links_are_in_the_tree_with_where_they_go_and_a_click_opens_one() {
        let mut h = Harness::new_state(
            |ui, opened: &mut Vec<String>| {
                let r = ui.rich_label(&task_proxy_line());
                opened.extend(r.clicked_link);
            },
            Vec::new(),
        );
        let p = h.get(Role::Paragraph, "Run cargo test or see the docs and the guide now.");
        let link = h.get(Role::Link, "the docs");
        assert_eq!(link.url.as_deref(), Some(DOCS));
        assert_eq!(link.parent, Some(p.id), "inside its paragraph");
        assert!(link.focusable);
        assert_eq!(h.all(Role::Link).len(), 2);
        h.hover(Role::Link, "the docs");
        assert_eq!(h.output().cursor, CursorIcon::PointingHand);
        h.click(Role::Link, "the docs");
        assert_eq!(h.state(), &vec![DOCS.to_string()]);
        // The app is told to open it too, the frame it's opened
        h.click(Role::Link, "the guide");
        assert_eq!(h.state().last().map(String::as_str), Some("https://example.com/guide"));
        // A click on the paragraph's other text opens nothing
        let x = p.rect.min.x + 4.0;
        h.click_at(vec2(x, p.rect.center().y));
        assert_eq!(h.state().len(), 2);
    }

    #[test]
    fn the_frame_a_link_opens_says_so_to_the_app() {
        let mut h = Harness::new(|ui| {
            ui.rich_label(&task_proxy_line());
        });
        let at = h.get(Role::Link, "the docs").rect.center();
        h.hover_at(at);
        h.run(crate::UiInput { pointer: Some(at), primary: crate::ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
        let out = h.run(crate::UiInput { pointer: Some(at), primary: crate::ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
        assert_eq!(out.open_url.as_deref(), Some(DOCS));
        assert_eq!(h.step().open_url, None, "only that frame");
    }

    /// A link of several styles (`[Read **the docs**](...)` in markdown) is one link: one Tab
    /// stop and one link for a screen reader, with its whole text, and a click on any part
    /// opens it (2026-12-03: each styled part was a link of its own).
    #[test]
    fn a_link_of_several_styles_is_one_link() {
        let mut h = Harness::new_state(
            |ui, opened: &mut Vec<String>| {
                ui.button("Before");
                opened.extend(ui.rich_label(&crate::widgets::markdown("Go [Read **the docs**](https://example.com/docs) now")).clicked_link);
                ui.button("After");
            },
            Vec::new(),
        );
        let links: Vec<String> = h.all(Role::Link).into_iter().map(|n| n.label).collect();
        assert_eq!(links, ["Read the docs"]);
        let mut seen = Vec::new();
        for _ in 0..3 {
            h.press(Key::Tab);
            seen.push(h.focused().map(|n| n.label).unwrap());
        }
        assert_eq!(seen, ["Before", "Read the docs", "After"]);
        h.click(Role::Link, "Read the docs");
        assert_eq!(h.state(), &vec!["https://example.com/docs".to_string()]);
    }

    /// Links side by side going to one place are each a link: a Tab stop and a link for screen
    /// readers each, with its own text (2026-12-03: `[PDF](u)[HTML](u)` was one, `PDFHTML`).
    #[test]
    fn links_side_by_side_to_one_place_are_each_a_link() {
        let h = Harness::new(|ui| {
            ui.rich_label(&crate::widgets::markdown("[PDF](https://example.com/doc)[HTML](https://example.com/doc) [**Both** parts](https://example.com/doc)"));
        });
        let links: Vec<String> = h.all(Role::Link).into_iter().map(|n| n.label).collect();
        assert_eq!(links, ["PDF", "HTML", "Both parts"]);
        let h = Harness::new(|ui| {
            ui.rich_label(&RichText::new().link("One", "https://x.dev").link("Two", "https://x.dev"));
        });
        assert_eq!(h.all(Role::Link).into_iter().map(|n| n.label).collect::<Vec<_>>(), ["One", "Two"]);
    }

    #[test]
    fn tab_reaches_each_link_and_enter_opens_it() {
        let mut h = Harness::new_state(
            |ui, opened: &mut Vec<String>| {
                ui.button("Before");
                opened.extend(ui.rich_label(&task_proxy_line()).clicked_link);
                ui.button("After");
            },
            Vec::new(),
        );
        let mut seen = Vec::new();
        for _ in 0..4 {
            h.press(Key::Tab);
            seen.push(h.focused().map(|n| (n.role, n.label)).unwrap());
        }
        assert_eq!(seen, vec![(Role::Button, "Before".into()), (Role::Link, "the docs".into()), (Role::Link, "the guide".into()), (Role::Button, "After".into())]);
        h.hold(Modifiers::SHIFT).press(Key::Tab).hold(Modifiers::NONE);
        assert_eq!(h.focused().unwrap().label, "the guide");
        h.press(Key::Enter);
        assert_eq!(h.state(), &vec!["https://example.com/guide".to_string()]);
        // Space scrolls a page, as on the web: it doesn't open a link
        h.press(Key::Space);
        assert_eq!(h.state().len(), 1);
        h.request(Role::Link, "the docs", AccessAction::Click);
        assert_eq!(h.state().last().map(String::as_str), Some(DOCS), "a screen reader opens it too");
    }

    #[test]
    fn headings_in_rich_text_are_in_the_tree_with_their_level() {
        let h = Harness::new(|ui| {
            ui.rich_label(&RichText::new().heading_level("Setup", 1).text("Install ").code("pwsh").text(" first."));
        });
        let heading = h.get(Role::Heading, "Setup");
        assert_eq!(heading.level, Some(1));
        let para = h.get(Role::Paragraph, "Setup\nInstall pwsh first.");
        assert_eq!(heading.parent, Some(para.id));
        assert!(heading.rect.max.y <= h.get(Role::Paragraph, "Setup\nInstall pwsh first.").rect.max.y);
    }

    #[test]
    fn wrapping_keeps_every_spans_text_in_order() {
        let mut h = Harness::new(|ui| {
            ui.rich_label(&task_proxy_line());
        });
        let one_line = h.get(Role::Paragraph, "Run cargo test or see the docs and the guide now.").rect.height();
        h.set_size(vec2(120.0, 600.0));
        let para = h.get(Role::Paragraph, "Run cargo test or see the docs and the guide now.");
        assert!(para.rect.height() > one_line * 2.5, "wrapped onto rows: {} {one_line}", para.rect.height());
        // The links are still whole, in order, and inside the narrower paragraph
        let (docs, guide) = (h.get(Role::Link, "the docs"), h.get(Role::Link, "the guide"));
        assert!(docs.rect.min.y < guide.rect.min.y || docs.rect.min.x < guide.rect.min.x);
        assert!(para.rect.contains(docs.rect.center()) && para.rect.contains(guide.rect.center()));
        // Selecting it all copies the text as it was given
        let mut h = Harness::new(|ui| {
            ui.rich_label(&task_proxy_line().selectable(true));
        });
        h.set_size(vec2(120.0, 600.0));
        let doc = h.get(Role::Document, "Run cargo test or see the docs and the guide now.");
        h.click_at(doc.rect.min + vec2(2.0, 4.0));
        h.shortcut(Modifiers::COMMAND, Key::A).shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("Run cargo test or see the docs and the guide now."));
    }

    /// The point in `node`'s rect before character `i` of `text` laid out as `ui.label` would
    /// lay it out on one line (a selectable label of plain text at the theme's size).
    fn caret_point(h: &mut Harness<'_, ()>, rect: Rect, text: &str, i: usize) -> Vec2 {
        let size = h.ctx().theme.text_size;
        let g = h.ctx().fonts.layout(text, FontId::DEFAULT, size, None);
        let x = g.rows[0].x[i];
        rect.min + vec2(x, g.rows[0].height * 0.5)
    }

    #[test]
    fn dragging_selects_and_ctrl_c_copies_what_was_dragged_over() {
        let text = "Select some of this text";
        let mut h = Harness::new(move |ui| {
            ui.selectable_label(text);
        });
        let doc = h.get(Role::Document, text).rect;
        let (from, to) = (caret_point(&mut h, doc, text, 7), caret_point(&mut h, doc, text, 15));
        h.drag_at(from, to, 4);
        assert_eq!(h.get(Role::Document, text).text_selection, Some((7, 15)));
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("some of "));
        assert_eq!(h.output().cursor, CursorIcon::Text, "the text cursor over selectable text");
        // Not editable: typing changes nothing and isn't taken
        h.type_text("x");
        assert_eq!(h.get(Role::Document, text).label, text);
        // A click elsewhere ends it
        h.click_at(vec2(700.0, 500.0));
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied(), None);
    }

    #[test]
    fn a_tremor_between_press_and_release_selects_nothing() {
        // Pressed half a point before a character's middle and let go half a point after it:
        // a click, not that character selected
        let text = "Select some of this text";
        for i in 7..11 {
            let mut h = Harness::new(move |ui| {
                ui.selectable_label(text);
            });
            let doc = h.get(Role::Document, text).rect;
            let m = (caret_point(&mut h, doc, text, i) + caret_point(&mut h, doc, text, i + 1)) * 0.5;
            h.drag_at(m - vec2(0.5, 0.0), m + vec2(0.5, 0.0), 1);
            let (a, b) = h.get(Role::Document, text).text_selection.unwrap_or((0, 0));
            assert_eq!(a, b, "character {i}: nothing selected");
        }
    }

    #[test]
    fn keys_pressed_during_a_drag_are_not_undone_by_the_held_button() {
        let text = "Select some of this text";
        let mut h = Harness::new(move |ui| {
            ui.selectable_label(text);
        });
        let doc = h.get(Role::Document, text).rect;
        let (from, to) = (caret_point(&mut h, doc, text, 7), caret_point(&mut h, doc, text, 15));
        // Ctrl+A with the button held, and the pointer moving on after it
        h.drag_hold(from, from);
        h.shortcut(Modifiers::COMMAND, Key::A);
        h.steps(2);
        assert_eq!(h.get(Role::Document, text).text_selection, Some((0, 24)));
        h.release_at(to);
        assert_eq!(h.get(Role::Document, text).text_selection, Some((0, 24)));
        // Shift with an arrow, the button held still
        h.steps(40);
        h.drag_hold(from, from);
        h.shortcut(Modifiers::SHIFT, Key::Right).shortcut(Modifiers::SHIFT, Key::Right);
        h.release_at(from);
        assert_eq!(h.get(Role::Document, text).text_selection, Some((7, 9)));
        // A screen reader setting the selection with the button held, the pointer moving on
        h.steps(40);
        h.drag_hold(from, from);
        h.request(Role::Document, text, AccessAction::SetTextSelection(0, 2));
        h.release_at(to);
        assert_eq!(h.get(Role::Document, text).text_selection, Some((0, 2)));
    }

    #[test]
    fn a_double_click_selects_a_word_and_a_triple_click_its_paragraph() {
        let text = "First line here\nsecond paragraph words";
        let mut h = Harness::new(move |ui| {
            ui.selectable_label(text);
        });
        let doc = h.get(Role::Document, text).rect;
        let on_line = caret_point(&mut h, doc, "First line here", 8);
        h.click_at(on_line).click_at(on_line);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("line"));
        // (Long enough after for the next press to start a new count, as a person's would)
        h.steps(30);
        h.click_at(on_line).click_at(on_line).click_at(on_line);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("First line here"));
    }

    #[test]
    fn shift_click_and_shift_arrows_extend_the_selection_and_ctrl_a_takes_it_all() {
        let text = "alpha beta gamma";
        let mut h = Harness::new(move |ui| {
            ui.selectable_label(text);
        });
        let doc = h.get(Role::Document, text).rect;
        let (start, end) = (caret_point(&mut h, doc, text, 6), caret_point(&mut h, doc, text, 10));
        h.click_at(start);
        h.hold(Modifiers::SHIFT).click_at(end).hold(Modifiers::NONE);
        assert_eq!(h.get(Role::Document, text).text_selection, Some((6, 10)));
        h.shortcut(Modifiers::SHIFT, Key::Right).shortcut(Modifiers::SHIFT, Key::Right);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("beta g"));
        h.shortcut(Modifiers::COMMAND_SHIFT, Key::Right);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("beta gamma"), "Ctrl+Shift+Right to the word's end");
        h.shortcut(Modifiers::SHIFT, Key::Home);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("alpha "), "back past where it started, to the line's start");
        h.shortcut(Modifiers::COMMAND, Key::A).shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some(text));
        h.press(Key::Escape);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied(), None, "Escape cleared it");
    }

    #[test]
    fn rich_text_that_isnt_selectable_takes_no_keys_and_copies_nothing() {
        let mut h = Harness::new(|ui| {
            ui.rich_label(&RichText::new().text("Plain ").bold("words"));
        });
        let p = h.get(Role::Paragraph, "Plain words");
        assert!(!p.focusable && p.text_selection.is_none());
        h.click(Role::Paragraph, "Plain words");
        h.shortcut(Modifiers::COMMAND, Key::A).shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied(), None);
        // (Its text is still the page's, selected by dragging as a browser's page text is, `text_select`: the text
        // cursor over it says so)
        assert!(!h.get(Role::Paragraph, "Plain words").focused, "it never takes focus, nor the keys");
    }

    #[test]
    fn keys_move_the_selection_by_rows_and_leave_others_alone() {
        let text = "one two\nthree four";
        let mut fonts = crate::text::test_fonts();
        fonts.set_system_fonts(false);
        let g = fonts.layout(text, FontId::DEFAULT, 14.0, None);
        let plain = Plain::new(text.to_string());
        let mut st = RichState { anchor: 1, cursor: 1, ..Default::default() };
        let keys = |k: Key| vec![InputEvent::Key(k)];
        let (used, _) = apply_keys(&plain, &g, &mut st, &keys(Key::Down), Modifiers::SHIFT);
        assert_eq!(used, vec![0]);
        assert_eq!((st.anchor, row_of(&g, st.cursor)), (1, 1), "down a row, the anchor kept");
        let (_, copied) = apply_keys(&plain, &g, &mut st, &keys(Key::C), Modifiers::COMMAND);
        assert!(copied.unwrap().starts_with("ne two\n"));
        let (used, _) = apply_keys(&plain, &g, &mut st, &[InputEvent::Key(Key::Tab), InputEvent::Text("x".into()), InputEvent::Key(Key::Enter)], Modifiers::NONE);
        assert!(used.is_empty(), "Tab, typing and Enter are left for others");
        // Moving without Shift collapses the selection at its end
        apply_keys(&plain, &g, &mut st, &keys(Key::Right), Modifiers::NONE);
        assert_eq!(st.anchor, st.cursor);
        assert_eq!(plain.paragraph_at(10), (8, 18));
    }

    #[test]
    fn a_screen_reader_focuses_a_link_and_enter_opens_it() {
        let mut h = Harness::new_state(
            |ui, opened: &mut Option<String>| {
                if let Some(url) = ui.rich_label(&task_proxy_line()).clicked_link {
                    *opened = Some(url);
                }
            },
            None,
        );
        h.focus(Role::Link, "the docs");
        assert_eq!(h.focused().map(|n| n.label).as_deref(), Some("the docs"));
        h.press(Key::Enter);
        assert_eq!(h.state().as_deref(), Some(DOCS));
    }

    #[test]
    fn a_span_size_that_is_not_a_positive_number_is_the_themes() {
        for size in [f32::NAN, f32::INFINITY, 0.0, -3.0] {
            let rich = RichText::new().text("Big").size(size);
            assert_eq!(rich.spans.last().unwrap().size, None, "{size}");
            let mut h = Harness::new(move |ui| {
                ui.rich_label(&rich);
            });
            h.step();
            let r = h.get_label("Big").rect;
            assert!(r.width().is_finite() && r.height().is_finite() && r.height() > 0.0, "{size}: {r:?}");
        }
    }

    /// Whether both ends of `text`'s selection are cluster starts (or its end).
    fn on_cluster_starts(text: &str, (a, b): (usize, usize)) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let starts = crate::text::cluster_starts(&chars);
        [a, b].iter().all(|&i| i == chars.len() || (i < chars.len() && starts[i] == i))
    }

    #[test]
    fn home_and_end_never_put_an_end_between_a_line_break_and_a_mark_joined_to_it() {
        // The second row starts with an accent, which goes with the line break before it
        let text = "a\n\u{301}b";
        let mut fonts = crate::text::test_fonts();
        fonts.set_system_fonts(false);
        let g = fonts.layout(text, FontId::DEFAULT, 14.0, None);
        let plain = Plain::new(text.to_string());
        let mut st = RichState { anchor: 4, cursor: 4, ..Default::default() };
        apply_keys(&plain, &g, &mut st, &[InputEvent::Key(Key::Home)], Modifiers::SHIFT);
        assert_eq!(st.cursor, 3, "after the accent, before the b");
        let (_, copied) = apply_keys(&plain, &g, &mut st, &[InputEvent::Key(Key::C)], Modifiers::COMMAND);
        assert_eq!(copied.as_deref(), Some("b"));
        // With nothing selected, Ctrl+C is left for others
        let mut none = RichState { anchor: 2, cursor: 2, ..Default::default() };
        let (used, copied) = apply_keys(&plain, &g, &mut none, &[InputEvent::Key(Key::C)], Modifiers::COMMAND);
        assert!(used.is_empty() && copied.is_none(), "{used:?}");
        // Up from there and down again keeps to whole clusters
        for k in [Key::Up, Key::Down, Key::End, Key::Up, Key::Home, Key::Down] {
            apply_keys(&plain, &g, &mut st, &[InputEvent::Key(k)], Modifiers::SHIFT);
            assert!(on_cluster_starts(text, (st.anchor, st.cursor)), "{k:?}: {:?}", (st.anchor, st.cursor));
        }
        // A triple click's paragraph starts after the accent too
        assert_eq!(plain.paragraph_at(3), (3, 4));
    }

    #[test]
    fn a_screen_reader_sets_the_selection_in_whole_clusters() {
        let text = "e\u{301}x\u{1F44D}\u{1F3FD} done";
        let mut h = Harness::new(move |ui| {
            ui.selectable_label(text);
        });
        // (Read the frame the request is in: the next would put an end inside a cluster right)
        let target = h.get(Role::Document, text).id;
        let ask = |a, b| UiInput { events: vec![InputEvent::Access(crate::access::AccessRequest { target, action: AccessAction::SetTextSelection(a, b) })], ..Default::default() };
        h.run(ask(1, 4));
        assert_eq!(h.get(Role::Document, text).text_selection, Some((0, 3)), "back to each cluster's start");
        assert_eq!(h.focused().map(|n| n.role), Some(Role::Document));
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("e\u{301}x"));
        h.run(ask(9, 2));
        assert_eq!(h.get(Role::Document, text).text_selection, Some((9, 2)), "the anchor can be after the focus");
    }

    #[test]
    fn a_selection_is_kept_to_whole_clusters_when_the_text_changes_under_it() {
        let mut h = Harness::new_state(
            |ui, text: &mut String| {
                ui.selectable_label(text);
            },
            String::from("ab"),
        );
        h.request(Role::Document, "ab", AccessAction::SetTextSelection(1, 2));
        assert_eq!(h.get(Role::Document, "ab").text_selection, Some((1, 2)));
        // An accent joins the a: the selection starts before the cluster, not inside it
        *h.state_mut() = String::from("a\u{301}b");
        h.step();
        assert_eq!(h.get(Role::Document, "a\u{301}b").text_selection, Some((0, 2)));
    }

    #[test]
    fn random_keys_and_clicks_never_put_a_selection_end_inside_a_cluster() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut r = |k: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % k as u64) as usize
        };
        let pieces = ["a", "e\u{301}", "\u{301}", "\u{1F44D}\u{1F3FD}", " ", "\n", "x\u{302}\u{303}", "\u{1F1FA}\u{1F1F8}", "word", "."];
        let keys = [Key::Left, Key::Right, Key::Home, Key::End, Key::Up, Key::Down, Key::A];
        for round in 0..40 {
            let text: String = (0..r(14) + 1).map(|_| pieces[r(pieces.len())]).collect();
            let label = text.clone();
            let mut h = Harness::new(move |ui| {
                ui.selectable_label(&label);
            });
            h.set_size(vec2(60.0 + r(100) as f32, 400.0));
            let rect = h.get(Role::Document, &text).rect;
            // Each frame on its own, checked as it's drawn (a frame's start would put right
            // what the frame before got wrong)
            for step in 0..25 {
                let mut point = || rect.min + vec2(r(rect.width() as usize + 20) as f32 - 10.0, r(rect.height() as usize + 20) as f32 - 10.0);
                let (p, q) = (point(), point());
                // (Shift with a press extends the selection)
                let held = Modifiers { shift: r(3) == 0, ..Default::default() };
                let button = |pressed, down, released| crate::ButtonState { down, pressed, released };
                let frames: Vec<UiInput> = match r(4) {
                    // One to three presses in quick succession: a caret, a word, a paragraph
                    0 => {
                        let mut f = vec![UiInput { pointer: Some(p), ..Default::default() }];
                        for _ in 0..r(3) + 1 {
                            f.push(UiInput { pointer: Some(p), primary: button(true, true, false), modifiers: held, ..Default::default() });
                            f.push(UiInput { pointer: Some(p), primary: button(false, false, true), ..Default::default() });
                        }
                        f
                    }
                    // A drag
                    1 => vec![
                        UiInput { pointer: Some(p), ..Default::default() },
                        UiInput { pointer: Some(p), primary: button(true, true, false), ..Default::default() },
                        UiInput { pointer: Some(q), primary: button(false, true, false), ..Default::default() },
                        UiInput { pointer: Some(q), primary: button(false, false, true), ..Default::default() },
                    ],
                    _ => {
                        let m = Modifiers { shift: r(2) == 0, command: r(4) == 0, ..Default::default() };
                        vec![UiInput { events: vec![InputEvent::Key(keys[r(keys.len())])], modifiers: m, ..Default::default() }]
                    }
                };
                for (fi, f) in frames.into_iter().enumerate() {
                    h.run(f);
                    let sel = h.get(Role::Document, &text).text_selection.unwrap();
                    assert!(on_cluster_starts(&text, sel), "round {round}, step {step}, frame {fi}: {sel:?} inside a cluster of {text:?}");
                }
                h.steps(30);
            }
        }
    }

    #[test]
    fn an_unchanged_frame_of_long_rich_text_costs_what_is_in_view_not_its_length() {
        let take = |c: &'static std::thread::LocalKey<std::cell::Cell<usize>>| c.with(|n| n.replace(0));
        let mut rich = RichText::new().selectable(true);
        for i in 0..4000 {
            rich = rich.text(format!("Line {i}: the quick ")).bold("brown fox").text(" jumps over ").link("the dog", DOCS).text(".\n");
        }
        let text = rich.plain_text();
        let mut h = Harness::new_state(
            |ui, rich: &mut RichText| {
                ui.scroll_area("doc", 400.0, |ui| {
                    ui.rich_label(rich);
                });
            },
            rich,
        );
        h.step();
        let doc = |h: &Harness<RichText>| h.tree().iter().find(|n| n.role == Role::Document).cloned().unwrap();
        // Everything selected, then copied, wherever it's scrolled
        h.click_at(doc(&h).rect.min + vec2(5.0, 5.0));
        h.shortcut(Modifiers::COMMAND, Key::A);
        for start in ["Line 0:", "Line 3"] {
            take(&RICH_LAID);
            take(&RICH_COPIED);
            take(&RICH_HIGHLIGHTED);
            crate::paint::take_walked();
            let quads = h.step().quads.len();
            assert!(quads > 100, "the rows in view are drawn: {quads}");
            assert!(take(&RICH_HIGHLIGHTED) < 200, "with the selection of those rows only");
            let walked = crate::paint::take_walked();
            assert!(walked < 2_000, "and only those gone through: {walked} of {} characters", text.len());
            assert_eq!(take(&RICH_LAID), 0, "nothing laid out or looked for again");
            assert_eq!(take(&RICH_COPIED), 0, "nor copied");
            // Screen readers are told the part in view, with the selection in it
            let d = doc(&h);
            assert!(d.label.starts_with(start) && d.label.len() < LONG_TEXT && text.contains(&d.label), "{:?}", &d.label[..d.label.len().min(40)]);
            let n = d.label.chars().count();
            assert_eq!(d.text_selection, Some((0, n)), "all of the part");
            h.shortcut(Modifiers::COMMAND, Key::C);
            assert_eq!(h.take_copied().as_deref(), Some(text.as_str()), "all of it copied");
            // ... and a screen reader's selection is in the part it was given
            h.request(Role::Document, &d.label, AccessAction::SetTextSelection(0, 4));
            h.shortcut(Modifiers::COMMAND, Key::C);
            assert_eq!(h.take_copied().as_deref(), Some(&start[..4]));
            h.shortcut(Modifiers::COMMAND, Key::A);
            h.scroll_at(doc(&h).rect.min + vec2(5.0, 5.0), vec2(0.0, -60_000.0));
            h.step();
        }
        h.scroll_at(vec2(100.0, 100.0), vec2(0.0, -1e7));
        h.step();
        let said = doc(&h).label;
        assert!(!said.is_empty() && text.ends_with(&said), "the end is in view: {said:?}");
        // A text changed is laid out and copied once
        take(&RICH_LAID);
        take(&RICH_COPIED);
        h.state_mut().spans.last_mut().unwrap().text.push('!');
        h.step();
        h.step();
        assert_eq!(take(&RICH_LAID), 1);
        assert_eq!(take(&RICH_COPIED), text.len() + 1);
        assert!(doc(&h).label.ends_with(".\n!"));
    }

    #[test]
    fn a_texts_clusters_and_paragraphs_are_found_as_from_each_character() {
        let pieces = ["a", "e\u{301}", "\u{301}", "\u{1F44D}\u{1F3FD}", " ", "\n", "x\u{302}\u{303}", "\u{1F1FA}\u{1F1F8}\u{1F1FA}", "word", "."];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut r = |k: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % k as u64) as usize
        };
        for _ in 0..200 {
            let text: String = (0..r(30) + 1).map(|_| pieces[r(pieces.len())]).collect();
            let chars: Vec<char> = text.chars().collect();
            let starts = crate::text::cluster_starts(&chars);
            let n = chars.len();
            let plain = Plain::new(text.clone());
            let next = |i: usize| (i + 1..n).find(|&j| starts[j] == j).unwrap_or(n);
            for i in 0..n + 2 {
                assert_eq!(plain.snap(i), starts.get(i).copied().unwrap_or(n), "{text:?} {i}");
                let forward = if i >= n || starts[i] == i { i.min(n) } else { next(i) };
                assert_eq!(plain.snap_forward(i), forward, "{text:?} {i}");
                assert_eq!(plain.prev_boundary(i), if i.min(n) == 0 { 0 } else { starts[i.min(n) - 1] }, "{text:?} {i}");
                assert_eq!(plain.next_boundary(i), next(i).max(i.min(n)), "{text:?} {i}");
                let at = i.min(n);
                let a = chars[..at].iter().rposition(|&c| c == '\n').map_or(0, |p| p + 1);
                let b = chars[at..].iter().position(|&c| c == '\n').map_or(n, |p| at + p);
                let a = if a >= n || starts[a] == a { a.min(n) } else { next(a) };
                assert_eq!(plain.paragraph_at(i), (a, starts.get(b).copied().unwrap_or(n).max(a)), "{text:?} {i}");
                for j in i..n + 2 {
                    assert_eq!(plain.chars(i, j), chars[i.min(n)..j.min(n)].iter().collect::<String>());
                }
            }
        }
    }

    /// A long text of `lines` lines, each with a link ("link {i}"), and a heading every 50.
    fn long_with_links(lines: usize) -> RichText {
        let mut rich = RichText::new();
        for i in 0..lines {
            if i % 50 == 0 {
                rich = rich.heading(format!("Part {}", i / 50));
            }
            rich = rich.text(format!("Line {i}: the quick brown fox jumps over ")).link(format!("link {i}"), format!("https://example.com/{i}")).text(".\n");
        }
        rich
    }

    #[test]
    fn a_long_texts_links_and_headings_cost_what_is_in_view_and_tab_still_goes_through_them_all() {
        let take = |c: &'static std::thread::LocalKey<std::cell::Cell<usize>>| c.with(|n| n.replace(0));
        let lines = 3000;
        let mut h = Harness::new_state(
            |ui, opened: &mut Vec<String>| {
                ui.button("Before");
                ui.scroll_area("doc", 300.0, |ui| {
                    opened.extend(ui.rich_label(&long_with_links(3000)).clicked_link);
                });
                ui.button("After");
            },
            Vec::new(),
        );
        h.step();
        // An unchanged frame: nothing laid out or looked for in the layout again, and only the
        // links and headings of the rows in view (and those Tab moves to from there) in the tree
        take(&RICH_LAID);
        take(&RICH_MARKED);
        h.step();
        assert_eq!((take(&RICH_LAID), take(&RICH_MARKED)), (0, 0));
        let links = h.all(Role::Link);
        assert!(links.len() < 40, "{} links in the tree", links.len());
        assert!(h.all(Role::Heading).len() <= 2);
        assert!(h.tree().iter().count() < 60, "{} nodes", h.tree().iter().count());
        // Those in view are there for a screen reader, with where they go, and so are the
        // first and last (Tab reaches them from the buttons)
        assert_eq!(h.get(Role::Link, "link 3").url.as_deref(), Some("https://example.com/3"));
        assert_eq!(h.get(Role::Heading, "Part 0").level, Some(2));
        h.get(Role::Link, &format!("link {}", lines - 1));
        // Tab goes from the button through every link in order, each scrolled into view
        h.press(Key::Tab);
        assert_eq!(h.focused().unwrap().label, "Before");
        let view = h.get(Role::Button, "Before").rect.max.y..h.get(Role::Button, "After").rect.min.y;
        for i in 0..55 {
            h.press(Key::Tab);
            h.step();
            let f = h.focused().expect("a link has focus");
            assert_eq!(f.label, format!("link {i}"));
            assert!(view.contains(&f.rect.center().y), "link {i} in view: {:?} in {view:?}", f.rect);
            assert!(h.all(Role::Link).len() < 40);
        }
        // The heading of the rows scrolled to is in the tree now
        assert_eq!(h.get(Role::Heading, "Part 1").level, Some(2));
        // Back, and Enter opens the one focused
        h.hold(Modifiers::SHIFT).press(Key::Tab).hold(Modifiers::NONE);
        assert_eq!(h.focused().unwrap().label, "link 53");
        h.press(Key::Enter);
        assert_eq!(h.state(), &vec!["https://example.com/53".to_string()]);
        // Shift+Tab from the button after it reaches its last link, scrolled to
        h.request(Role::Button, "After", AccessAction::Focus);
        assert_eq!(h.focused().unwrap().label, "After");
        h.hold(Modifiers::SHIFT).press(Key::Tab).hold(Modifiers::NONE);
        h.step();
        let f = h.focused().unwrap();
        assert_eq!(f.label, format!("link {}", lines - 1));
        assert!(view.contains(&f.rect.center().y), "{:?} in {view:?}", f.rect);
        h.hold(Modifiers::SHIFT).press(Key::Tab).hold(Modifiers::NONE);
        assert_eq!(h.focused().unwrap().label, format!("link {}", lines - 2));
        // A screen reader moves focus to a link it was told of, and opens it
        h.request(Role::Link, &format!("link {}", lines - 4), AccessAction::Click);
        assert_eq!(h.state().last().map(String::as_str), Some("https://example.com/2996"));
    }

    #[test]
    fn a_hovered_link_is_underlined_as_one_laid_out_underlined_without_laying_its_text_out_again() {
        let take = |c: &'static std::thread::LocalKey<std::cell::Cell<usize>>| c.with(|n| n.replace(0));
        let app = |ui: &mut Ui, rich: &mut RichText| {
            ui.scroll_area("doc", 300.0, |ui| {
                ui.rich_label(rich);
            });
        };
        let mut h = Harness::new_state(app, long_with_links(1000));
        h.ctx().theme.underline_links = false;
        h.steps(2);
        let at = |h: &Harness<RichText>, i: usize| h.get(Role::Link, &format!("link {i}")).rect.center();
        let quads = |h: &Harness<RichText>| h.output().quads.len();
        // Away from any link, then over one link after another: none laid out again
        h.hover_at(vec2(790.0, 590.0));
        let bare = quads(&h);
        take(&RICH_LAID);
        for i in [2, 3, 5, 4] {
            h.hover_at(at(&h, i));
            assert_eq!(h.output().cursor, CursorIcon::PointingHand);
            assert_eq!(quads(&h), bare + 1, "link {i} underlined, on its one row");
        }
        assert_eq!(take(&RICH_LAID), 0, "nothing laid out again");
        // What's drawn is what laying that link out underlined draws
        let hovered = h.output().quads.clone();
        let mut lined = long_with_links(1000);
        let span = lined.spans.iter().position(|s| s.text == "link 4").unwrap();
        lined.spans[span].underline = true;
        let p = at(&h, 4);
        let mut u = Harness::new_state(app, lined);
        u.ctx().theme.underline_links = false;
        u.steps(2);
        u.hover_at(p);
        assert_eq!(u.output().quads.len(), hovered.len());
        assert!(u.output().quads.iter().zip(&hovered).all(|(a, b)| bytemuck::bytes_of(a) == bytemuck::bytes_of(b)), "drawn alike");
    }

    #[test]
    fn a_hovered_link_is_underlined_from_its_rows_in_view_without_reading_the_text_after_it() {
        let take = |c: &'static std::thread::LocalKey<std::cell::Cell<usize>>| c.with(|n| n.replace(0));
        let app = |ui: &mut Ui, rich: &mut RichText| {
            ui.scroll_area("doc", 300.0, |ui| {
                ui.rich_label(rich);
            });
        };
        // A link whose row ends in a great many spaces: the hover reads none of them
        let spaces = " ".repeat(50_000);
        let rich = RichText::new().text("Intro. ").link("the link", DOCS).text(spaces).text("\nmore");
        let mut h = Harness::new_state(app, rich);
        h.ctx().theme.underline_links = false;
        h.steps(2);
        let p = h.get(Role::Link, "the link").rect.center();
        h.hover_at(p);
        take(&RICH_STEPPED);
        take(&RICH_UNDERLINED);
        h.hover_at(p + vec2(1.0, 0.0));
        assert_eq!(h.output().cursor, CursorIcon::PointingHand);
        assert_eq!(take(&RICH_UNDERLINED), 1, "underlined");
        let stepped = take(&RICH_STEPPED);
        assert!(stepped < 5_000, "{stepped} characters read to find where the row's spaces start");
        // A link over thousands of rows: the pieces drawn are those of the rows in view
        let rich = RichText::new().text("Intro. ").link(["word "; 5_000].concat(), DOCS).text("\nmore");
        let mut h = Harness::new_state(app, rich);
        h.ctx().theme.underline_links = false;
        h.steps(2);
        let link = h.tree().iter().find(|n| n.role == Role::Link).cloned().unwrap();
        h.hover_at(link.rect.min + vec2(20.0, 20.0));
        take(&RICH_UNDERLINED);
        h.hover_at(link.rect.min + vec2(21.0, 20.0));
        assert_eq!(h.output().cursor, CursorIcon::PointingHand);
        let drawn = take(&RICH_UNDERLINED);
        assert!(drawn > 0 && drawn < 100, "{drawn} pieces of underline drawn");
    }

    #[test]
    fn a_press_after_the_clock_went_back_is_no_double_click() {
        let mut ctx = crate::Context::new();
        let rich = RichText::new().selectable(true).text("alpha beta gamma");
        let screen = Rect::from_min_size(Vec2::ZERO, vec2(800.0, 600.0));
        let frame = |ctx: &mut crate::Context, time: f64, pointer: Vec2, pressed: bool, released: bool| {
            let input = UiInput { time, pointer: Some(pointer), primary: crate::input::ButtonState { down: pressed, pressed, released }, ..Default::default() };
            let out = ctx.run(input, screen, |ui| {
                ui.rich_label(&rich);
            });
            out.access.find(Role::Document, "alpha beta gamma").and_then(|n| n.text_selection).unwrap()
        };
        let out = ctx.run(UiInput::default(), screen, |ui| {
            ui.rich_label(&rich);
        });
        let rect = out.access.find(Role::Document, "alpha beta gamma").unwrap().rect;
        // Over "beta"
        let p = rect.min + vec2(rect.width() * 0.45, rect.height() * 0.5);
        let click = |ctx: &mut crate::Context, time: f64| {
            frame(ctx, time, p, true, false);
            frame(ctx, time, p, false, true)
        };
        let (a, b) = click(&mut ctx, 100.0);
        assert_eq!(a, b, "a caret");
        assert_eq!(click(&mut ctx, 100.1), (6, 10), "a double click selects the word");
        let (a, b) = click(&mut ctx, 50.0);
        assert_eq!(a, b, "a press a minute before the last, by the clock, is a single click");
    }

    /// A press of the other button, or one elsewhere, between two quick clicks makes them two
    /// single clicks, as it does a button's.
    #[test]
    fn a_press_between_two_clicks_is_no_double_click() {
        // (2026-12-03 review: left, right, left selected the word)
        let rich = RichText::new().selectable(true).text("alpha beta gamma");
        let screen = Rect::from_min_size(Vec2::ZERO, vec2(800.0, 600.0));
        let frame = |ctx: &mut crate::Context, input: UiInput| {
            let out = ctx.run(input, screen, |ui| {
                ui.rich_label(&rich);
            });
            out.access.find(Role::Document, "alpha beta gamma").and_then(|n| n.text_selection).unwrap()
        };
        let down = crate::input::ButtonState { down: true, pressed: true, released: false };
        let up = crate::input::ButtonState { down: false, pressed: false, released: true };
        let run = |secondary: bool| {
            let mut ctx = crate::Context::new();
            let out = ctx.run(UiInput::default(), screen, |ui| {
                ui.rich_label(&rich);
            });
            let rect = out.access.find(Role::Document, "alpha beta gamma").unwrap().rect;
            // Over "beta", and well below the label
            let p = Some(rect.min + vec2(rect.width() * 0.45, rect.height() * 0.5));
            let away = Some(rect.min + vec2(rect.width() * 0.45, 300.0));
            let click = |ctx: &mut crate::Context, time: f64| {
                frame(ctx, UiInput { pointer: p, primary: down, time, ..Default::default() });
                frame(ctx, UiInput { pointer: p, primary: up, time: time + 0.01, ..Default::default() })
            };
            click(&mut ctx, 1.0);
            if secondary {
                frame(&mut ctx, UiInput { pointer: p, secondary: down, time: 1.05, ..Default::default() });
                frame(&mut ctx, UiInput { pointer: p, secondary: up, time: 1.06, ..Default::default() });
            } else {
                frame(&mut ctx, UiInput { pointer: away, primary: down, time: 1.05, ..Default::default() });
                frame(&mut ctx, UiInput { pointer: away, primary: up, time: 1.06, ..Default::default() });
            }
            click(&mut ctx, 1.1)
        };
        let (a, b) = run(true);
        assert_eq!(a, b, "a right click between: a caret, not the word");
        let (a, b) = run(false);
        assert_eq!(a, b, "a press elsewhere between: a caret, not the word");
    }

    /// Presses waiting behind keys are counted by when they were made: two a tenth of a second
    /// apart select the word though slow frames take them a second apart.
    #[test]
    fn presses_that_waited_are_counted_by_when_they_were_made() {
        let mut ctx = crate::Context::new();
        let rich = RichText::new().selectable(true).text("alpha beta gamma");
        let screen = Rect::from_min_size(Vec2::ZERO, vec2(800.0, 600.0));
        let frame = |ctx: &mut crate::Context, input: UiInput| {
            let out = ctx.run(input, screen, |ui| {
                ui.rich_label(&rich);
            });
            out.access.find(Role::Document, "alpha beta gamma").and_then(|n| n.text_selection).unwrap()
        };
        let out = ctx.run(UiInput::default(), screen, |ui| {
            ui.rich_label(&rich);
        });
        let rect = out.access.find(Role::Document, "alpha beta gamma").unwrap().rect;
        // Over "beta"
        let p = Some(rect.min + vec2(rect.width() * 0.45, rect.height() * 0.5));
        let click = crate::input::ButtonState { down: false, pressed: true, released: true };
        let keys = vec![crate::input::InputEvent::Key(crate::input::Key::F13); 3];
        frame(&mut ctx, UiInput { pointer: p, events: keys, time: 1.0, ..Default::default() });
        frame(&mut ctx, UiInput { pointer: p, primary: click, time: 1.1, ..Default::default() });
        let mut selected = frame(&mut ctx, UiInput { pointer: p, primary: click, time: 1.2, ..Default::default() });
        let mut t = 1.2;
        while ctx.has_held_input() {
            t += 1.0;
            selected = frame(&mut ctx, UiInput { pointer: p, time: t, ..Default::default() });
        }
        assert!(t > 2.0, "the presses waited");
        assert_eq!(selected, (6, 10), "a double click selects the word");
    }

    /// A drag let go in the frame after its press, where the pointer moved, selects what a
    /// drag with held frames between selects.
    #[test]
    fn a_drag_let_go_in_the_frame_after_its_press_selects() {
        let text = "Select some of this text";
        let mut h = Harness::new(move |ui| {
            ui.selectable_label(text);
        });
        let doc = h.get(Role::Document, text).rect;
        let (p, q) = (caret_point(&mut h, doc, text, 1), caret_point(&mut h, doc, text, 13));
        h.run(UiInput { pointer: Some(p), primary: crate::ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
        h.run(UiInput { pointer: Some(q), primary: crate::ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
        assert_eq!(h.get(Role::Document, text).text_selection, Some((1, 13)));
    }

    /// A drag isn't a click: pressed on a selectable link, dragged across the text (selecting
    /// it) and back, it opens nothing.
    #[test]
    fn a_drag_over_selectable_text_from_a_link_opens_nothing() {
        let mut h = Harness::new_state(
            |ui, s: &mut Vec<String>| {
                let r = ui.rich_label(&RichText::new().link("a link here", "https://x").text(" and more words after it").selectable(true));
                s.extend(r.clicked_link);
            },
            Vec::new(),
        );
        h.step();
        let doc = h.all(Role::Document)[0].rect;
        let p = doc.min + vec2(10.0, doc.height() * 0.5);
        let far = doc.min + vec2(doc.width() * 0.8, doc.height() * 0.5);
        h.drag_hold(p, far);
        h.hover_at(far);
        h.release_at(p);
        assert!(h.state().is_empty(), "opened {:?}", h.state());
        // (A click on it still opens it)
        h.steps(40);
        h.click_at(p);
        assert_eq!(h.state(), &vec!["https://x".to_string()]);
    }

    /// The press after a drag isn't a double click's second: it places a caret.
    #[test]
    fn the_press_after_a_drag_is_no_double_click() {
        let text = "Select some of this text";
        let mut h = Harness::new(move |ui| {
            ui.selectable_label(text);
        });
        let doc = h.get(Role::Document, text).rect;
        let (from, to) = (caret_point(&mut h, doc, text, 8), caret_point(&mut h, doc, text, 15));
        h.drag_at(from, to, 4);
        assert_eq!(h.get(Role::Document, text).text_selection, Some((8, 15)));
        h.click_at(from);
        assert_eq!(h.get(Role::Document, text).text_selection, Some((8, 8)), "a caret, not the word");
    }
}
