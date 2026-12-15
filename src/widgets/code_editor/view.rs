//! Drawing a code editor and taking its keys, mouse and input method: only the rows in view are
//! laid out and drawn, so a million lines scroll as quickly as ten.

use super::text::{self, Change, Pos, Selection, Unit};
use super::{CodeEditor, CodeEditorResponse, Severity, TokenUnits};
use crate::access::{AccessAction, Role};
use crate::context::{CursorIcon, Id, ImeOutput};
use crate::geom::{Rect, Vec2, vec2};
use crate::input::{Ime, InputEvent, Key};
use crate::paint::{Quad, TextureId, kind};
use crate::text::{FontId, Fonts, Galley, PlacedGlyph};
use std::collections::BTreeMap;
use std::sync::Arc;
use crate::ui::{MULTI_CLICK_DISTANCE, MULTI_CLICK_TIME, Response, Sense, Ui};

/// The most columns of a line laid out and drawn at once, and the most bytes of it mapped to
/// columns each frame: of a longer line (a minified file's), only the part around where it's
/// scrolled to.
const MOST_DRAWN: usize = 10_000;
/// How often along a long line its column is kept, in bytes.
pub(crate) const INDEX_STRIDE: usize = 1024;
/// The most long lines whose columns are kept indexed.
const COLUMN_CACHE: usize = 256;
/// Rows beyond those in view the app is asked to highlight, so scrolling a little shows colour.
const TOKEN_MARGIN: usize = 20;

/// The minimap's width in points (at most a fifth of the editor's), the points each of its rows and columns take,
/// and the narrowest editor that shows one (a narrower one shows the scrollbar).
const MINIMAP_WIDTH: f32 = 96.0;
const MINIMAP_ROW: f32 = 2.0;
const MINIMAP_COLUMN: f32 = 1.0;
const MINIMAP_LEAST_EDITOR: f32 = 360.0;

/// The scrollbar or minimap as drawn this frame: its rectangle, its thumb's height and how far the thumb moves,
/// how far the text scrolls, and for a minimap how many rows it scrolls itself (when the text is taller than it).
#[derive(Copy, Clone)]
struct Bar {
    rect: Rect,
    thumb_h: f32,
    thumb_room: f32,
    max_y: f32,
    map: Option<f32>,
}

impl Bar {
    /// Where the marks of errors and warnings are drawn: the bar, or a scrollbar's width at a minimap's right.
    fn marks(&self, scrollbar_w: f32) -> Rect {
        match self.map {
            Some(_) => Rect::from_min_max(vec2((self.rect.max.x - scrollbar_w).max(self.rect.min.x), self.rect.min.y), self.rect.max),
            None => self.rect,
        }
    }
}

/// The fewest pixels a mark beside the scrollbar is tall, so a lone error is seen.
const MARK_PIXELS: usize = 3;

/// A pixel row of the scrollbar holding errors or warnings: the most serious there, and where
/// the first of those starts (a click on the mark goes there).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ScrollMark {
    pub px: usize,
    pub severity: Severity,
    pub at: Pos,
}

/// The marks beside the scrollbar, and how many errors and warnings there are.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ScrollMarks {
    pub marks: Vec<ScrollMark>,
    pub errors: usize,
    pub warnings: usize,
}

/// The errors and warnings put on the scrollbar's `px` pixel rows, a text of `rows` rows over
/// its height: one mark for each pixel row holding any (never one for each), so thousands cost
/// what a few do to draw and to keep. Info and hints aren't marked.
pub(crate) fn scroll_marks(ed: &CodeEditor, rows: usize, px: usize) -> ScrollMarks {
    let mut out = ScrollMarks::default();
    let mut cells: Vec<Option<(Severity, Pos)>> = Vec::new();
    super::count(super::Count::MarksPlaced, ed.diagnostics.len());
    for d in &ed.diagnostics {
        match d.severity {
            Severity::Error => out.errors += 1,
            Severity::Warning => out.warnings += 1,
            Severity::Info | Severity::Hint => continue,
        }
        if px == 0 || rows == 0 {
            continue;
        }
        if cells.is_empty() {
            cells = vec![None; px];
        }
        let row = ed.row_of_pos(d.from).min(rows - 1);
        let k = ((row as u128 * px as u128) / rows as u128) as usize;
        let cell = &mut cells[k.min(px - 1)];
        // (The diagnostics are in order of where they start: the first of the most serious kept)
        match cell {
            Some((Severity::Warning, _)) if d.severity == Severity::Error => *cell = Some((d.severity, d.from)),
            None => *cell = Some((d.severity, d.from)),
            _ => {}
        }
    }
    out.marks = cells.into_iter().enumerate().filter_map(|(px, c)| c.map(|(severity, at)| ScrollMark { px, severity, at })).collect();
    out
}

/// What the scrollbar's marks were found for: the text (its revision), the diagnostics (the
/// times they were set; edits moving them change the revision), the folds (their generation),
/// the wrapping (its columns and tab width, None when not wrapped), and the rows and pixel rows
/// they're spread over. While none changes, each diagnostic is on the row it was, and the marks
/// are as they were.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MarksFor {
    revision: u64,
    diagnostics: u64,
    folds: u64,
    wrap: Option<(usize, usize)>,
    rows: usize,
    px: usize,
}

impl CodeEditor {
    /// `scroll_marks`, kept from the last frame while what they're found for is the same
    /// (`MarksFor`): a frame with nothing changed goes through no diagnostics.
    pub(crate) fn scroll_marks_kept(&mut self, rows: usize, px: usize) -> Arc<ScrollMarks> {
        let wrap = self.wrapping.as_ref().map(|w| (w.cols, w.tab));
        let now = MarksFor { revision: self.revision, diagnostics: self.diagnostics_set, folds: self.folds.generation(), wrap, rows, px };
        if let Some((_, marks)) = self.marks_kept.as_ref().filter(|(was, _)| *was == now) {
            return marks.clone();
        }
        let marks = Arc::new(scroll_marks(self, rows, px));
        self.marks_kept = Some((now, marks.clone()));
        marks
    }
}

/// The part of the scrollbar `bar` marks are drawn in: its right half, so the thumb shows beside them.
fn mark_strip(bar: Rect) -> Rect {
    Rect::from_min_max(vec2(bar.min.x + bar.width() * 0.5, bar.min.y), vec2(bar.max.x - 1.0, bar.max.y))
}

/// The marks' rectangles in `bar` at `ppp` pixels a point: marks next to each other of one
/// severity drawn as one, each at least `MARK_PIXELS` tall.
fn mark_rects(marks: &[ScrollMark], bar: Rect, ppp: f32) -> Vec<(Rect, Severity)> {
    let strip = mark_strip(bar);
    let mut runs: Vec<(usize, usize, Severity)> = Vec::new();
    for m in marks {
        match runs.last_mut() {
            Some((_, end, s)) if *s == m.severity && *end == m.px => *end = m.px + 1,
            _ => runs.push((m.px, m.px + 1, m.severity)),
        }
    }
    runs.into_iter()
        .map(|(a, b, s)| {
            let top = bar.min.y + a as f32 / ppp;
            let h = (b - a).max(MARK_PIXELS) as f32 / ppp;
            // (Kept in the bar at its bottom)
            let top = top.min(bar.max.y - h).max(bar.min.y);
            (Rect::from_min_max(vec2(strip.min.x, top), vec2(strip.max.x, top + h)), s)
        })
        .collect()
}

/// The mark under point `p` in `bar` (`ppp` pixels a point), the nearest when it's between two
/// a point or so apart.
fn mark_at(marks: &[ScrollMark], bar: Rect, ppp: f32, p: Vec2) -> Option<&ScrollMark> {
    let strip = mark_strip(bar).expand(1.0);
    if marks.is_empty() || !strip.contains(p) {
        return None;
    }
    let at = (p.y - bar.min.y) * ppp;
    let near = MARK_PIXELS as f32 + ppp;
    let i = marks.partition_point(|m| (m.px as f32) < at);
    // (A mark's drawn from its pixel row down, kept in the bar at its bottom)
    let last = (bar.height() * ppp - MARK_PIXELS as f32).max(0.0);
    let dist = |m: &ScrollMark| {
        let top = (m.px as f32).min(last);
        if at < top { top - at } else { (at - top - MARK_PIXELS as f32).max(0.0) }
    };
    [i.checked_sub(1), Some(i)].into_iter().flatten().filter_map(|i| marks.get(i)).filter(|m| dist(m) <= near).min_by(|a, b| dist(a).total_cmp(&dist(b)))
}

/// What the scrollbar's marks are, for a screen reader: how many errors and warnings.
pub(crate) fn problems_label(errors: usize, warnings: usize) -> String {
    let count = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    match (errors, warnings) {
        (0, 0) => "No errors or warnings".to_string(),
        (e, 0) => count(e, "error", "errors"),
        (0, w) => count(w, "warning", "warnings"),
        (e, w) => format!("{}, {}", count(e, "error", "errors"), count(w, "warning", "warnings")),
    }
}

/// The first error or warning starting after `after`, else the first of all.
fn next_problem(ed: &CodeEditor, after: Pos) -> Option<Pos> {
    let serious = |d: &&super::Diagnostic| matches!(d.severity, Severity::Error | Severity::Warning);
    let from = ed.diagnostics.partition_point(|d| d.from <= after);
    ed.diagnostics[from..].iter().find(serious).or_else(|| ed.diagnostics[..from].iter().find(serious)).map(|d| d.from)
}

/// Puts the caret at `at`, its row scrolled to the middle of a view `view_h` tall.
fn go_to_problem(ed: &mut CodeEditor, at: Pos, row_h: f32, view_h: f32) {
    ed.set_selections(vec![Selection::caret(at)], None, true);
    let top = ed.row_of_pos(at) as f32 * row_h;
    ed.view.scroll.y = (top + row_h * 0.5 - view_h * 0.5).max(0.0);
}

/// What a press with the pointer started, followed while it's held.
#[derive(Clone, Debug)]
pub(crate) struct Drag {
    /// What the press selected first (a caret, a word, a line).
    anchor: (Pos, Pos),
    /// Whether the first of `anchor` is at the end of a wrapped row (`Selection::up`).
    anchor_up: bool,
    /// Selections kept beside the one being dragged (Ctrl or Alt held).
    keep: Vec<Selection>,
    /// A column selection (Alt+Shift).
    column: bool,
    /// Where the selection was last made to: made again only once the pointer reaches another
    /// place, so keys pressed while it's held (typing, Ctrl+A) aren't undone.
    last: (Pos, bool),
}

/// The most bytes of a line given to screen readers: of a longer line, this much around the
/// caret.
const MOST_SPOKEN: usize = 10_000;

/// Where columns fall along a long line (one of more than `MOST_DRAWN` bytes): the column of a
/// cluster's start about every `INDEX_STRIDE` bytes, so a place's column, or the place at a
/// column, is found by reading that much of the line, not all of it. Columns are counted as
/// `text::column_of` counts them. Built once when the line is first needed, kept until an edit
/// changes it, and then counted again only across the edit.
///
/// What it keeps is always what counting the whole line afresh gives (`check`): each mark a
/// cluster start that `text::each_cluster` from the line's start finds, at the column it finds,
/// the line's columns, and where its last tab and its last long run end. An edit counts again
/// from the mark before it, and joins the old index's marks again (moved) only where that can't
/// differ: at an old mark that's a cluster start here at a column moved by whole tabs (or with no
/// tab after it), past the end of the old line's last long run, and past a sure start at or after
/// the edit (see `text::BLOCK`). From such a place on, both lines' clusters are the whole line's
/// (outside long runs, where blocks fall changes nothing), and the text is the same.
#[derive(Debug)]
pub(crate) struct ColIndex {
    tab: usize,
    /// Cluster starts and their columns, in order, at most `INDEX_STRIDE` bytes and a cluster
    /// apart (an edit can leave two closer).
    marks: Vec<(usize, usize)>,
    len: usize,
    /// The columns the whole line takes.
    cols: usize,
    /// No cluster at or after this byte starts with a tab (a tab joined to the cluster before,
    /// after a joiner, takes no columns of its own).
    tab_end: usize,
    /// No long run (see `text::BLOCK`) reaches past this byte: from here on, clusters are where
    /// they'd be wherever an edit moves the text.
    long_end: usize,
}

/// Hover's or signature help's content: in a scroll area `h` tall when it's taller than the
/// room it was given.
/// Help a language server wrote (hover, a completion's documentation) as markdown, as the
/// protocol sends it: drawn with its code blocks and emphasis, never its marks (2026-12-07: a
/// hover showed "```PowerShell" round its code). Read once by its text, not every frame.
fn help_markdown(ui: &mut Ui, text: &str) -> Option<String> {
    thread_local! {
        static READ: std::cell::RefCell<Vec<(String, Arc<Vec<super::super::MarkdownBlock>>)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let blocks = READ.with(|read| {
        let mut read = read.borrow_mut();
        if let Some((_, blocks)) = read.iter().find(|(t, _)| t == text) {
            return blocks.clone();
        }
        let blocks = Arc::new(super::super::markdown_blocks(text, &super::super::MarkdownOptions::default()));
        if read.len() >= 8 {
            read.remove(0);
        }
        read.push((text.to_string(), blocks.clone()));
        blocks
    });
    ui.markdown_view(&blocks, &super::super::MarkdownStyle::default(), &mut ())
}

/// Help's text as it takes room: its code fences' lines left out.
fn help_measured(text: &str) -> String {
    text.lines().filter(|line| !line.trim_start().starts_with("```") && !line.trim_start().starts_with("~~~")).collect::<Vec<_>>().join("\n")
}

fn help_content(ui: &mut Ui, h: Option<f32>, f: impl FnOnce(&mut Ui)) {
    match h {
        Some(h) => ui.scroll_area("help", h, f),
        None => f(ui),
    }
}

/// Where the completion list is drawn (`completion_place`): its rect, the first of its items
/// drawn and how many, and how tall the chosen one's documentation may be (0: not drawn).
struct CompletionPlace {
    rect: Rect,
    first: usize,
    count: usize,
    doc_h: f32,
}

impl ColIndex {
    fn new(line: &str, tab: usize) -> ColIndex {
        ColIndex { tab: tab.max(1), marks: Vec::with_capacity(line.len() / INDEX_STRIDE + 1), len: 0, cols: 0, tab_end: 0, long_end: 0 }.counted_from(line, 0, 0, None)
    }

    /// This index with the marks from byte `from` (a cluster's start, at column `col`) on
    /// counted afresh from `line`. With `rest`, the index of the line before an edit, how many
    /// bytes longer the line is now, and where the edit ends in it: counting stops at the first
    /// of its marks after the edit that's still a cluster start here and whose columns on are
    /// the same, moved (the column moved by a whole number of tabs, or no tab after it), with no
    /// long run after it and a sure start between the edit and it (see `ColIndex`), and the
    /// marks from there on are moved, not counted.
    fn counted_from(mut self, line: &str, from: usize, col: usize, rest: Option<(&ColIndex, isize, usize)>) -> ColIndex {
        self.marks.truncate(self.marks.partition_point(|m| m.0 < from));
        let tab = self.tab;
        let mut next = from;
        let (mut cols, mut tab_end) = (col, self.tab_end.min(from));
        // Where the run of characters since the last sure start begins (the end of its
        // character), to find long runs; and whether a sure start at or after the edit was met
        let mut gap = match text::sure_start_before(line, from) {
            Some(p) => p + line[p..].chars().next().map_or(0, char::len_utf8),
            None if from < line.len() => 0,
            None => from,
        };
        // (A long run that ended before `from` is kept; one that went on past it is found again)
        let mut long_end = self.long_end.min(from);
        let mut met_sure = false;
        // The old index's marks still to meet, from the first after the edit
        let mut k = rest.map_or(0, |(old, shift, end)| old.marks.partition_point(|m| (m.0 as isize + shift) < end as isize));
        let mut joined = None;
        let mut read = line.len() - from;
        let marks = &mut self.marks;
        text::each_cluster_sure(line, from, col, tab, |b, col, after, sure| {
            if sure {
                if b.saturating_sub(gap) > text::REACH {
                    long_end = b;
                }
                gap = b + line[b..].chars().next().map_or(0, char::len_utf8);
            }
            if let Some((old, shift, end)) = rest {
                met_sure |= sure && b >= end;
                while k < old.marks.len() && ((old.marks[k].0 as isize + shift) as usize) < b {
                    k += 1;
                }
                if let Some(&(ob, oc)) = old.marks.get(k)
                    && (ob as isize + shift) as usize == b
                    && met_sure
                    && old.long_end <= ob
                    && (old.tab_end <= ob || col.abs_diff(oc).is_multiple_of(tab))
                {
                    joined = Some((k, col as isize - oc as isize));
                    read = b - from;
                    return false;
                }
            }
            if b >= next {
                marks.push((b, col));
                next = b + INDEX_STRIDE;
            }
            if line.as_bytes()[b] == b'\t' {
                tab_end = b + 1;
            }
            cols = after;
            true
        });
        super::count(super::Count::Indexed, read);
        if joined.is_none() && line.len() - gap.min(line.len()) > text::REACH {
            long_end = line.len();
        }
        if let (Some((old, shift, _)), Some((k, dc))) = (rest, joined) {
            let mv = |m: &(usize, usize)| ((m.0 as isize + shift) as usize, (m.1 as isize + dc) as usize);
            self.marks.extend(old.marks[k..].iter().map(mv));
            cols = (old.cols as isize + dc) as usize;
            if old.tab_end > old.marks[k].0 {
                tab_end = (old.tab_end as isize + shift) as usize;
            }
        }
        self.len = line.len();
        self.cols = cols;
        self.tab_end = tab_end;
        self.long_end = long_end;
        self
    }

    /// This index after an edit of its line, now `line`, changed nothing before byte `at` nor
    /// after byte `end` (of the line now): what comes before is kept, what comes after moved, and
    /// only between them counted again.
    fn edited(&self, line: &str, at: usize, end: usize) -> ColIndex {
        let keep = self.marks.partition_point(|m| m.0 < at);
        let (from, col) = keep.checked_sub(1).map_or((0, 0), |k| self.marks[k]);
        let shift = line.len() as isize - self.len as isize;
        ColIndex { tab: self.tab, marks: self.marks[..keep].to_vec(), len: 0, cols: 0, tab_end: self.tab_end, long_end: self.long_end }.counted_from(line, from, col, Some((self, shift, end)))
    }

    /// The mark at or before byte `b`, or the line's start.
    fn mark_before(&self, b: usize) -> (usize, usize) {
        self.marks.partition_point(|m| m.0 <= b).checked_sub(1).map_or((0, 0), |k| self.marks[k])
    }

    /// The mark at or before column `c`, or the line's start.
    fn mark_at_col(&self, c: f64) -> (usize, usize) {
        self.marks.partition_point(|m| m.1 as f64 <= c).checked_sub(1).map_or((0, 0), |k| self.marks[k])
    }

    /// The column of byte `b` of `line`.
    pub(crate) fn col_of(&self, line: &str, b: usize) -> usize {
        if b >= self.len {
            return self.cols;
        }
        let (from, col) = self.mark_before(b);
        text::column_from(line, from, col, b, self.tab)
    }

    /// The cluster start of `line` nearest column `d` (a fraction along), as
    /// `text::ch_near_column` finds it.
    pub(crate) fn byte_near(&self, line: &str, d: f64) -> usize {
        let (from, col) = self.mark_at_col(d);
        text::ch_near_column(line, from, col, d, self.tab)
    }

    /// The first cluster start of `line` at column `c` or after.
    fn byte_at_col(&self, line: &str, c: usize) -> usize {
        let (from, col) = self.mark_at_col(c as f64);
        text::ch_from_column(line, from, col, c, self.tab)
    }
}

/// Line `line`'s column index if one is kept for it and still fits it.
fn kept_index(columns: &BTreeMap<usize, Arc<ColIndex>>, line: usize, text: &str, tab: usize) -> Option<Arc<ColIndex>> {
    columns.get(&line).filter(|ix| ix.tab == tab.max(1) && ix.len == text.len()).cloned()
}

/// Line `line`'s column index, from `columns` or built and kept there; None for a line short
/// enough to be mapped whole each frame.
fn column_index(columns: &mut BTreeMap<usize, Arc<ColIndex>>, line: usize, text: &str, tab: usize) -> Option<Arc<ColIndex>> {
    if text.len() <= MOST_DRAWN {
        return None;
    }
    if let Some(index) = kept_index(columns, line, text, tab) {
        return Some(index);
    }
    if columns.len() >= COLUMN_CACHE {
        columns.clear();
    }
    let index = Arc::new(ColIndex::new(text, tab));
    columns.insert(line, index.clone());
    Some(index)
}

impl CodeEditor {
    /// The column of `at` on screen (see `text::column_of`). Of a long line, from its column
    /// index: kept, or built when the place is too far along to count to.
    pub(crate) fn column_at(&mut self, at: Pos) -> usize {
        let tab = self.shown_tab();
        let line = &self.lines[at.line];
        match kept_index(&self.columns, at.line, line, tab) {
            Some(ix) => ix.col_of(line, at.ch),
            None if at.ch <= MOST_DRAWN => text::column_of(line, at.ch, tab),
            None => column_index(&mut self.columns, at.line, line, tab).map_or_else(|| text::column_of(line, at.ch, tab), |ix| ix.col_of(line, at.ch)),
        }
    }

    /// The place on line `line` nearest column `col` (see `text::ch_at_column`), through a long
    /// line's column index as `column_at`.
    pub(crate) fn ch_at_column(&mut self, line: usize, col: usize) -> usize {
        let tab = self.shown_tab();
        let s = &self.lines[line];
        match kept_index(&self.columns, line, s, tab) {
            Some(ix) => ix.byte_near(s, col as f64),
            None if col <= MOST_DRAWN => text::ch_at_column(s, col, tab),
            None => column_index(&mut self.columns, line, s, tab).map_or_else(|| text::ch_at_column(s, col, tab), |ix| ix.byte_near(s, col as f64)),
        }
    }

    /// Long lines' column indexes after lines `first..=last_old` became `first..=last_new`:
    /// those of lines after move with them, those of lines replaced are dropped, except those of
    /// lines changed in place (`in_place`: each as its line before, its line now, and bytes
    /// before which and after which nothing of it changed, of the line now), which move with
    /// them and are counted again only between.
    pub(crate) fn shift_columns(&mut self, first: usize, last_old: usize, last_new: usize, in_place: &[(usize, usize, usize, usize)]) {
        let kept: Vec<_> = in_place.iter().filter_map(|&(old, now, at, end)| self.columns.remove(&old).map(|ix| (now, ix, at, end))).collect();
        for (l, index) in self.columns.split_off(&first) {
            if l > last_old {
                self.columns.insert(l - last_old + last_new, index);
            }
        }
        let tab = self.shown_tab();
        for (now, ix, at, end) in kept {
            if ix.tab == tab && self.lines[now].len() > MOST_DRAWN {
                self.columns.insert(now, Arc::new(ix.edited(&self.lines[now], at, end)));
            }
        }
    }

    /// The columns line `line` takes, from its column index when one is kept.
    pub(crate) fn kept_width(&self, line: usize, tab: usize) -> Option<usize> {
        kept_index(&self.columns, line, &self.lines[line], tab).map(|ix| ix.cols)
    }
}

#[cfg(test)]
impl ColIndex {
    /// Checks this index fits `line`, as `check_indexes`.
    fn check(&self, line: &str) -> Result<(), String> {
        let mut starts: Vec<(usize, usize)> = Vec::new();
        let (mut cols, mut tab_end) = (0, 0);
        text::each_cluster(line, 0, 0, self.tab, |b, col, after| {
            starts.push((b, col));
            if line.as_bytes()[b] == b'\t' {
                tab_end = b + 1;
            }
            cols = after;
            true
        });
        if cols != self.cols {
            return Err(format!("{} columns, not {cols}", self.cols));
        }
        if tab_end > self.tab_end {
            return Err(format!("a tab after byte {}", self.tab_end));
        }
        if let Some(run) = text::long_runs(line).last()
            && run.1 > self.long_end
        {
            return Err(format!("a long run {run:?} past byte {}", self.long_end));
        }
        if self.marks.first() != Some(&(0, 0)) {
            return Err("no mark at the start".into());
        }
        for (k, m) in self.marks.iter().enumerate() {
            if starts.binary_search(m).is_err() {
                return Err(format!("mark {m:?} isn't a cluster's start at its column"));
            }
            // (The next mark no further on than the first cluster a stride on)
            let limit = starts.get(starts.partition_point(|s| s.0 < m.0 + INDEX_STRIDE)).map(|s| s.0);
            let next = self.marks.get(k + 1).map(|n| n.0);
            if let Some(limit) = limit
                && next.is_none_or(|n| n > limit)
            {
                return Err(format!("no mark between {} and {limit}", m.0));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
impl CodeEditor {
    /// Checks the long lines' column indexes kept fit their lines (each mark a cluster's start
    /// at its column, none further apart than one counted afresh puts them, the line's columns
    /// and its last tab), and the widths counted are the lines' as they are. Err says what's
    /// wrong.
    pub(crate) fn check_indexes(&self) -> Result<(), String> {
        for (&l, ix) in &self.columns {
            if let Some(s) = self.lines.get(l)
                && ix.len == s.len()
                && let Err(why) = ix.check(s)
            {
                return Err(format!("line {l}'s column index: {why}"));
            }
        }
        if let Some((t, widths)) = &self.view.widths {
            let mut fresh = BTreeMap::new();
            for l in &self.lines {
                *fresh.entry(text::column_of(l, l.len(), *t)).or_insert(0usize) += 1;
            }
            if *widths != fresh {
                return Err("the lines' widths counted differ from theirs".into());
            }
        }
        Ok(())
    }

    /// Checks line `line` is drawn, scrolled `from_x` across, with each cluster in the column
    /// `text::column_of` counts on the grid, and a click there finding it, and each glyph given
    /// the cluster it's drawn over (in right-to-left text too). In `font`, the one it's drawn in.
    pub(crate) fn check_line_view(&self, fonts: &mut Fonts, line: usize, font: FontId, char_w: f32, size: f32, from_x: f32) -> Result<(), String> {
        let tab = self.shown_tab();
        let s = &self.lines[line];
        let look = Look { font, size, char_w, tab, grid: self.wrapping.is_some() };
        let lv = LineView::new(fonts, s, column_index(&mut BTreeMap::new(), line, s, tab), look, from_x);
        // Each cluster's start and column, read along the line once
        let mut places: Vec<(usize, usize)> = Vec::new();
        let mut end = 0;
        text::each_cluster(s, 0, 0, tab, |b, col, next| {
            places.push((b, col));
            end = next;
            true
        });
        places.push((s.len(), end));
        if end != text::column_of(s, s.len(), tab) {
            return Err(format!("line {line}: {end} columns going along it, {} counted", text::column_of(s, s.len(), tab)));
        }
        check_glyph_clusters(&lv).map_err(|why| format!("line {line}: {why}"))?;
        let step = (places.len() / 200).max(1);
        for &(b, col) in places.iter().step_by(step).chain(places.last()) {
            let x = lv.x_of(b);
            if lv.grid && x != col as f32 * char_w {
                return Err(format!("line {line}, byte {b}: drawn at column {}, not {col}", x / char_w));
            }
            if lv.grid && lv.ch_at(x) != b {
                return Err(format!("line {line}, byte {b}: a click where it's drawn finds {}", lv.ch_at(x)));
            }
        }
        Ok(())
    }
}

/// Each glyph of `lv` is given the cluster it's drawn over (one of whose characters spans the
/// glyph's middle), and on the grid a glyph drawn over its cluster (not a mark hanging off it) is
/// drawn as far into that cluster's place from its column as it's laid out into the cluster.
/// Err says which isn't.
#[cfg(test)]
fn check_glyph_clusters(lv: &LineView) -> Result<(), String> {
    let row = &lv.galley.rows[0];
    let order = lv.span_order();
    let base = lv.at[lv.first];
    for g in &lv.galley.glyphs {
        let (x, i) = lv.place(g, order.as_deref());
        let center = (g.rect.min.x + g.rect.max.x) * 0.5;
        let chars = lv.at[i] - base..lv.at[i + 1] - base;
        if !chars.clone().any(|k| row.spans[k][0] <= center && center <= row.spans[k][1]) {
            // (A glyph over no character, such as a mark the line starts with drawn before it, is
            // given the nearest)
            let over: Vec<usize> = (0..row.spans.len()).filter(|&k| row.spans[k][0] <= center && center < row.spans[k][1]).collect();
            if !over.is_empty() {
                return Err(format!("the glyph over character(s) {over:?} given cluster {i}, characters {chars:?}"));
            }
            continue;
        }
        let (left, right) = row.spans[chars].iter().fold((f32::MAX, f32::MIN), |(l, r), s| (l.min(s[0]), r.max(s[1])));
        let into = x + (g.rect.max.x - g.rect.min.x) * 0.5 - lv.disp[i] as f32 * lv.char_w;
        if lv.grid && !(-0.5..=right - left + 0.5).contains(&into) {
            return Err(format!("cluster {i}'s glyph drawn {into} into its column, outside its {} points", right - left));
        }
    }
    Ok(())
}

/// How lines are drawn this frame: their font and size, a column's width, and a tab's columns.
#[derive(Copy, Clone)]
struct Look {
    font: FontId,
    size: f32,
    char_w: f32,
    tab: usize,
    /// Each cluster placed in its column, as wrapping counts them: on while wrapping, so a row
    /// that fits the columns fits the view (2026-12-03: drawn at their own widths, a row of
    /// letters wider than `M` ran past it, out of reach with nothing scrolling across).
    grid: bool,
}

/// Line `line` of `lines` as drawn, scrolled `from_x` across, its columns indexed in `columns`
/// when it's long.
fn line_view<'a>(fonts: &mut Fonts, columns: &mut BTreeMap<usize, Arc<ColIndex>>, lines: &'a [String], line: usize, look: Look, from_x: f32) -> LineView<'a> {
    let index = column_index(columns, line, &lines[line], look.tab);
    LineView::new(fonts, &lines[line], index, look, from_x)
}

/// Line `line` as drawn on its row starting at byte `start`: wrapped (`wrapped`), laid out around
/// that row, with the x the row starts at; otherwise as `line_view`, scrolled `scroll_x` across,
/// the row starting at 0.
#[allow(clippy::too_many_arguments)]
fn row_view<'a>(fonts: &mut Fonts, columns: &mut BTreeMap<usize, Arc<ColIndex>>, lines: &'a [String], wrapped: bool, line: usize, start: usize, look: Look, scroll_x: f32) -> (LineView<'a>, f32) {
    if !wrapped {
        return (line_view(fonts, columns, lines, line, look, scroll_x), 0.0);
    }
    let col = match column_index(columns, line, &lines[line], look.tab) {
        Some(ix) => ix.col_of(&lines[line], start),
        None => text::column_of(&lines[line], start, look.tab),
    };
    let lv = line_view(fonts, columns, lines, line, look, col as f32 * look.char_w);
    let x = lv.x_of(start);
    (lv, x)
}

/// A line as drawn: tabs expanded to their stops, the map between its clusters and the columns
/// drawn, and the part of it in view laid out (the fonts keep the layout). A line of up to
/// `MOST_DRAWN` bytes is mapped whole, and laid out whole when it takes up to `MOST_DRAWN`
/// columns. A line taking more is laid out from `first` to `last` only, and its places are on a
/// grid of columns, each cluster drawn in its column (`text::column_of`'s, as moving up and
/// down and column selections count them), so where a place is never depends on how far the
/// line is scrolled. Of a line longer than `MOST_DRAWN` bytes, only that many bytes around the
/// part scrolled to are mapped, and places outside them are found from its column index, so
/// drawing it never reads the whole line.
struct LineView<'a> {
    line: &'a str,
    /// The slice laid out, its x from the slice's start.
    galley: Galley,
    /// Where each cluster mapped starts, then where the part mapped ends.
    bytes: Vec<usize>,
    /// The column each cluster mapped starts at (a tab is several), then the column the part
    /// mapped ends at.
    disp: Vec<usize>,
    /// Each cluster's first character in the text laid out (tabs as spaces), counted from the
    /// part mapped's start, then the end.
    at: Vec<usize>,
    /// The clusters laid out: indexes into `bytes` (`last` past the last).
    first: usize,
    last: usize,
    /// A column's width on the grid.
    char_w: f32,
    /// Places are on the grid of columns.
    grid: bool,
    index: Option<Arc<ColIndex>>,
    /// The columns the whole line takes.
    cols: usize,
}

impl<'a> LineView<'a> {
    /// `line` laid out from about `from_x` (how far the text is scrolled across) on.
    fn new(fonts: &mut Fonts, line: &'a str, index: Option<Arc<ColIndex>>, look: Look, from_x: f32) -> LineView<'a> {
        let tab = look.tab.max(1);
        // The column at the view's left edge, less a little, so a glyph partly in view is drawn
        let left = (from_x / look.char_w.max(1.0)).max(0.0) as usize;
        let start = left.saturating_sub(MOST_DRAWN / 8);
        let (from, to, from_col) = match &index {
            None => (0, line.len(), 0),
            Some(ix) => {
                // (Backed off from the left edge by bytes as well as columns: clusters of many
                // bytes left the bytes mapped ending before the edge, and the rows of a wrapped
                // line blank, 2026-12-03)
                let near = text::cluster_start(line, ix.byte_at_col(line, left).saturating_sub(MOST_DRAWN / 8));
                let from = ix.byte_at_col(line, start).max(near).min(text::cluster_start(line, line.len().saturating_sub(MOST_DRAWN)));
                (from, from + MOST_DRAWN, ix.col_of(line, from))
            }
        };
        let (mut bytes, mut disp, mut at) = (Vec::new(), Vec::new(), Vec::new());
        let (mut n, mut chars) = (from_col, 0);
        // The clusters starting before `to`, and where the next starts
        let mut end = line.len();
        text::each_char(line, from, |b, c, first| {
            if first {
                if b >= to {
                    end = b;
                    return false;
                }
                bytes.push(b);
                disp.push(n);
                at.push(chars);
                let next = if c == '\t' { n + tab - n % tab } else { n + 1 };
                chars += if c == '\t' { next - n } else { 1 };
                n = next;
            } else {
                chars += 1;
            }
            true
        });
        bytes.push(end);
        disp.push(n);
        at.push(chars);
        super::count(super::Count::Mapped, bytes.len());
        let clusters = bytes.len() - 1;
        let cols = index.as_ref().map_or(n, |ix| ix.cols);
        let grid = look.grid || index.is_some() || n > MOST_DRAWN;
        let (first, last) = if n - from_col <= MOST_DRAWN {
            (0, clusters)
        } else {
            // (Tabs make it wider than is laid out at once)
            let col = start.clamp(from_col, n - MOST_DRAWN);
            let first = disp.partition_point(|&d| d < col).min(clusters);
            let last = disp.partition_point(|&d| d < col + MOST_DRAWN).clamp(first, clusters);
            (first, last)
        };
        let mut s = String::with_capacity(bytes[last] - bytes[first]);
        for i in first..last {
            let c = &line[bytes[i]..bytes[i + 1]];
            match c.strip_prefix('\t') {
                // A tab as spaces to its stop (and any marks on it after them)
                Some(rest) => {
                    s.extend(std::iter::repeat_n(' ', disp[i + 1] - disp[i]));
                    s.push_str(rest);
                }
                None => s.push_str(c),
            }
        }
        LineView { line, galley: fonts.layout(&s, look.font, look.size, None), bytes, disp, at, first, last, char_w: look.char_w, grid, index, cols }
    }

    /// The x of the caret before cluster `i` (an index into `bytes`).
    fn x_of_index(&self, i: usize) -> f32 {
        if self.grid {
            return self.disp[i] as f32 * self.char_w;
        }
        // (Laid out whole: the slice is the whole line)
        let row = &self.galley.rows[0];
        row.x[self.at[i].min(row.x.len() - 1)]
    }

    /// The x of the caret before byte `ch` (a cluster's start; a place inside one is after it),
    /// from the line's start.
    fn x_of(&self, ch: usize) -> f32 {
        let (start, end) = (self.bytes[0], self.bytes[self.bytes.len() - 1]);
        if let Some(ix) = &self.index
            && (ch < start || ch > end)
        {
            return ix.col_of(self.line, ch) as f32 * self.char_w;
        }
        self.x_of_index(self.bytes.partition_point(|&b| b < ch).min(self.disp.len() - 1))
    }

    fn end_x(&self) -> f32 {
        if self.grid { self.cols as f32 * self.char_w } else { self.x_of(self.line.len()) }
    }

    /// The cluster start of the line nearest `x` (a click): the start of a tab when nearer it
    /// than its end.
    fn ch_at(&self, x: f32) -> usize {
        // The column at x (on the grid), or the character of the slice (laid out whole)
        let (d, places) = if self.grid { ((x / self.char_w).max(0.0) as f64, &self.disp) } else { (self.galley.char_at(vec2(x, 0.0)) as f64, &self.at) };
        let (lo, hi) = (places[0] as f64, places[places.len() - 1] as f64);
        if let Some(ix) = &self.index
            && (d < lo || d > hi)
        {
            return ix.byte_near(self.line, d);
        }
        let d = d.clamp(lo, hi);
        let mut i = places.partition_point(|&v| v as f64 <= d).saturating_sub(1);
        if i + 1 < places.len() && (d - places[i] as f64) * 2.0 >= (places[i + 1] - places[i]) as f64 {
            i += 1;
        }
        self.bytes[i.min(self.bytes.len() - 1)]
    }

    /// The slice's characters in the order they're drawn from the left, for `place`: None when
    /// that's their own order (left-to-right text). Right-to-left text runs right to left.
    fn span_order(&self) -> Option<Vec<usize>> {
        let spans = &self.galley.rows[0].spans;
        if spans.windows(2).all(|w| w[0][0] <= w[1][0]) {
            return None;
        }
        let mut order: Vec<usize> = (0..spans.len()).collect();
        order.sort_by(|&a, &b| spans[a][0].total_cmp(&spans[b][0]));
        Some(order)
    }

    /// Where glyph `g` of the slice is drawn, from the line's start (on the grid, in its
    /// cluster's column), and the cluster it's of (an index into `bytes`, for its colour).
    /// `order` is `span_order`'s.
    fn place(&self, g: &PlacedGlyph, order: Option<&[usize]>) -> (f32, usize) {
        let row = &self.galley.rows[0];
        let center = (g.rect.min.x + g.rect.max.x) * 0.5;
        // The character of the slice drawn there (the last starting left of the glyph's middle),
        // and the cluster it's in
        let k = match order {
            None => row.spans.partition_point(|s| s[0] <= center).saturating_sub(1),
            Some(o) => o.get(o.partition_point(|&i| row.spans[i][0] <= center).saturating_sub(1)).copied().unwrap_or(0),
        };
        let base = self.at[self.first];
        let i = self.at.partition_point(|&v| v <= base + k).saturating_sub(1).clamp(self.first, self.last.saturating_sub(1).max(self.first));
        // (On the grid: as far into its cluster's column as it's drawn from the cluster's left
        // edge, its characters' leftmost whichever way they run)
        let x = if self.grid {
            let chars = row.spans.get(self.at[i] - base..(self.at[i + 1] - base).min(row.spans.len())).unwrap_or(&[]);
            let left = chars.iter().map(|s| s[0]).reduce(f32::min).unwrap_or(0.0);
            self.disp[i] as f32 * self.char_w + g.rect.min.x - left
        } else {
            g.rect.min.x
        };
        (x, i)
    }
}

/// A line's highlighting as runs ending at a byte, `(end, class)`, read from its tokens only as
/// far along the line as has been drawn, and kept: drawing the start of a long line never reads
/// the rest of it, and drawing it again reads nothing.
#[derive(Clone, Debug)]
pub(crate) struct Runs {
    units: TokenUnits,
    out: Vec<(usize, u16)>,
    /// The next token to read, how much of it is left once begun, and the byte read to.
    tok: usize,
    left: Option<usize>,
    at: usize,
}

impl Runs {
    pub(super) fn new(units: TokenUnits) -> Runs {
        Runs { units, out: Vec::new(), tok: 0, left: None, at: 0 }
    }

    /// Reads `tokens` on until the runs reach past byte `until` of `line` (or the tokens end).
    fn extend(&mut self, line: &str, tokens: &[(u32, u16)], until: usize) {
        while let Some(&(len, class)) = tokens.get(self.tok) {
            if self.at > until {
                return;
            }
            let left = self.left.get_or_insert(len as usize);
            while *left > 0 && self.at < line.len() {
                if self.at > until {
                    return;
                }
                let c = line[self.at..].chars().next().unwrap_or(' ');
                let n = match self.units {
                    TokenUnits::Utf16 => c.len_utf16(),
                    TokenUnits::Chars => 1,
                    TokenUnits::Bytes => c.len_utf8(),
                };
                self.at += c.len_utf8();
                *left = left.saturating_sub(n);
                super::count(super::Count::Coloured, 1);
            }
            self.out.push((self.at, class));
            self.tok += 1;
            self.left = None;
        }
    }

    /// The class of byte `b` (one read to by `extend`), None past the last token.
    fn class_at(&self, b: usize, tokens: &[(u32, u16)]) -> Option<u16> {
        let k = self.out.partition_point(|r| r.0 <= b);
        if let Some(r) = self.out.get(k) {
            return Some(r.1);
        }
        // Inside the token being read
        (self.left.is_some() && b < self.at).then(|| tokens[self.tok].1)
    }
}

/// The part of `line` given to screen readers, by bytes: all of it, or of a longer line the
/// `MOST_SPOKEN` bytes around byte `ch`.
fn spoken_part(line: &str, ch: usize) -> (usize, usize) {
    if line.len() <= MOST_SPOKEN {
        return (0, line.len());
    }
    let from = text::floor_char(line, ch.saturating_sub(MOST_SPOKEN / 2).min(line.len() - MOST_SPOKEN));
    (from, text::floor_char(line, from + MOST_SPOKEN))
}

/// The font an editor draws in: its own, or the theme's code font when it was left the default (2026-12-04: code
/// was drawn in the proportional default font on a grid of its `M`s, letters far apart).
fn shown_font(ed: &CodeEditor, theme: &crate::theme::Theme) -> FontId {
    if ed.font == FontId::DEFAULT { theme.code_font } else { ed.font }
}

/// Sizes the view is drawn with this frame.
#[derive(Copy, Clone)]
struct Metrics {
    row_h: f32,
    char_w: f32,
    gutter: Rect,
    text: Rect,
    fold_w: f32,
    look: Look,
}

impl CodeEditor {
    /// The place under point `p` (the row clamped into the text).
    /// The place under point `p`, and whether it's at the end of a wrapped row (past it: where
    /// the next row starts, on this one, `Selection::up`).
    fn pos_at(&mut self, fonts: &mut Fonts, m: &Metrics, p: Vec2) -> (Pos, bool) {
        let rows = self.row_count();
        let row = ((p.y - m.text.min.y + self.view.scroll.y) / m.row_h).floor().clamp(0.0, (rows - 1) as f32) as usize;
        let (line, seg) = self.row_line(row);
        let (start, end, last) = self.segment(line, seg);
        let wrapped = self.wrapping.is_some();
        let (lv, row_x) = row_view(fonts, &mut self.columns, &self.lines, wrapped, line, start, m.look, self.view.scroll.x);
        let s = &self.lines[line];
        let shift = if wrapped { row_x } else { self.view.scroll.x };
        let ch = lv.ch_at(p.x - m.text.min.x + shift);
        // (Onto the start of the cluster it's in: a letter's accent goes with it)
        let ch = if ch >= s.len() { s.len() } else { text::prev_boundary(s, ch + 1).min(ch) };
        // (On its row: where the next row starts is on the next)
        let ch = ch.max(start);
        if !last && ch >= end {
            return (Pos::new(line, end), true);
        }
        (Pos::new(line, ch), false)
    }

    /// Keys, text, pastes and the input method, while focused. Returns the events left for
    /// others, and text copied.
    #[cfg(test)]
    pub(super) fn take_keys(&mut self, events: Vec<InputEvent>, m: crate::input::Modifiers, now: f64) -> (Vec<InputEvent>, Option<String>) {
        self.take_keys_in(events, m, now, None)
    }

    /// `take_keys` going by `keymap` (the app's) for the editor's actions, else by the editor's own.
    pub(super) fn take_keys_in(&mut self, events: Vec<InputEvent>, m: crate::input::Modifiers, now: f64, keymap: Option<&mut crate::keymap::Keymap>) -> (Vec<InputEvent>, Option<String>) {
        let mut own = std::mem::take(&mut self.keys);
        let keys = match keymap {
            Some(keys) => keys,
            None => &mut own,
        };
        let out = self.take_keys_by(events, m, now, keys);
        self.keys = own;
        out
    }

    fn take_keys_by(&mut self, events: Vec<InputEvent>, m: crate::input::Modifiers, now: f64, keys: &mut crate::keymap::Keymap) -> (Vec<InputEvent>, Option<String>) {
        let mut left = Vec::new();
        let mut copied = None;
        let cmd = m.command;
        for e in events {
            let used = match &e {
                InputEvent::Text(t) => {
                    if !t.is_empty() && t.chars().all(|c| !c.is_control()) {
                        self.type_text(t, now);
                    }
                    true
                }
                InputEvent::Paste(t) => {
                    self.paste(t, now);
                    true
                }
                InputEvent::Ime(ime) => {
                    match ime {
                        // (Nothing is composed where nothing can be typed)
                        Ime::Preedit { text: p, .. } => self.view.preedit = (!p.is_empty() && !self.read_only).then(|| p.clone()),
                        Ime::Commit(t) => {
                            self.view.preedit = None;
                            self.type_text(t, now);
                        }
                        Ime::Disabled => self.view.preedit = None,
                        Ime::Enabled => {}
                    }
                    true
                }
                InputEvent::Key(k) => {
                    self.view.blink_start = now;
                    let used = self.key(*k, m, now, &mut copied, keys);
                    self.view.keyed |= used && moves_or_edits(*k, cmd);
                    used
                }
                InputEvent::Access(_) | InputEvent::AltTapped | InputEvent::Dropped { .. } => false,
            };
            // (What the pointer rested on is described until a key is pressed: any key, also one
            // left to the app, and an answer asked for before it opens nothing, 2026-12-03)
            if used || matches!(e, InputEvent::Key(_)) {
                self.close_hover();
            }
            if !used {
                left.push(e);
            }
        }
        self.keep_assist();
        (left, copied)
    }

    /// One key press. Returns whether the editor used it.
    fn key(&mut self, k: Key, m: crate::input::Modifiers, now: f64, copied: &mut Option<String>, keys: &mut crate::keymap::Keymap) -> bool {
        let (cmd, shift, alt) = (m.command, m.shift, m.alt);
        // While an input method composes, Escape cancels what it composes, and Enter, Backspace
        // and Delete are its own (they never reach the text under what's being composed)
        if self.view.preedit.is_some() {
            match k {
                Key::Escape => {
                    self.view.preedit = None;
                    return true;
                }
                Key::Enter | Key::Backspace | Key::Delete => return true,
                _ => {}
            }
        }
        // A popup's keys: the completions', and Escape closing hover or signature help
        if let Some(used) = self.assist_key(k, cmd, shift, alt, now) {
            return used;
        }
        // The editor's actions, by the keymap (chords too: Ctrl+K Ctrl+0 folds everything)
        match keys.press(&["editor"], m, k, now) {
            crate::keymap::Press::Chord => return true,
            crate::keymap::Press::Action(id) => {
                match id.as_str() {
                    // (A read-only editor takes no completions)
                    "editor.complete" if !self.read_only => {
                        let r = self.request_completions();
                        self.events.push(super::EditorEvent::CompletionAsked { id: r.id, at: r.at });
                    }
                    "editor.save" => self.events.push(super::EditorEvent::Save),
                    "editor.selectAll" => self.select_all(),
                    "editor.undo" => {
                        self.undo();
                    }
                    "editor.redo" => {
                        self.redo();
                    }
                    "editor.addNextMatch" => {
                        self.add_next_match();
                    }
                    "editor.selectAllMatches" => {
                        self.select_all_matches();
                    }
                    "editor.fold" => self.fold_at_carets(),
                    "editor.unfold" => self.unfold_at_carets(),
                    "editor.foldAll" => self.fold_all(),
                    "editor.unfoldAll" => self.unfold_all(),
                    "editor.tabMovesFocus" => self.tab_moves_focus = !self.tab_moves_focus,
                    "editor.cursorAbove" => self.add_cursor_vertically(true),
                    "editor.cursorBelow" => self.add_cursor_vertically(false),
                    // (Another screen's, or one this editor can't do now: left to the app)
                    _ => return false,
                }
                return true;
            }
            crate::keymap::Press::None => {}
        }
        let page = self.view.page_rows.max(1) as isize;
        match k {
            Key::C if cmd => *copied = Some(self.copy()),
            Key::X if cmd => *copied = Some(self.cut(now)),
            // Pasting comes as `InputEvent::Paste`, from the app's clipboard
            Key::V if cmd => {}
            // Alt+Left and Alt+Right go back and forward between places: the app's to do
            Key::Left | Key::Right if alt && !cmd && !shift => return false,
            Key::Left | Key::Right => self.move_carets(k == Key::Right, if cmd { Unit::Word } else { Unit::Char }, shift),
            Key::Up | Key::Down if !cmd => self.move_rows(if k == Key::Up { -1 } else { 1 }, shift),
            Key::PageUp | Key::PageDown => self.move_rows(if k == Key::PageUp { -page } else { page }, shift),
            Key::Home | Key::End => self.move_carets(k == Key::End, if cmd { Unit::Doc } else { Unit::Line }, shift),
            Key::Escape => {
                // (What a search found goes too)
                let marked = !self.marks.is_empty();
                self.clear_marks();
                if self.sels.len() > 1 {
                    self.single_selection();
                } else if !self.primary_selection().is_empty() {
                    let head = self.primary_selection().head;
                    self.set_selections(vec![Selection::caret(head)], None, true);
                } else {
                    return marked;
                }
            }
            Key::Backspace | Key::Delete => {
                self.delete(k == Key::Delete, if cmd { Unit::Word } else { Unit::Char }, now);
            }
            Key::Enter if !cmd && !alt => {
                self.new_line(now);
            }
            Key::Tab if !cmd && !alt => {
                if self.tab_moves_focus || self.read_only {
                    return false;
                }
                self.indent(shift, now);
            }
            // Keys that type (their text comes as `InputEvent::Text`) are the editor's, so no
            // single-key shortcut elsewhere acts on them while typing
            _ if !cmd && !alt && !matches!(k, Key::Tab | Key::Enter | Key::ContextMenu) && !is_function(k) => {}
            _ => return false,
        }
        true
    }
}

/// Whether key `k` (with Ctrl when `cmd`) is one that moves carets, selects or edits, whether or
/// not it changes anything: one that ends a drag.
fn moves_or_edits(k: Key, cmd: bool) -> bool {
    use Key::*;
    matches!(k, Up | Down | Left | Right | PageUp | PageDown | Home | End | Escape | Backspace | Delete | Enter | Tab) || (cmd && matches!(k, A | Z | Y | D | L | X))
}

fn is_function(k: Key) -> bool {
    (1..=24).any(|n| Key::function(n) == Some(k))
}

impl Ui<'_> {
    /// A code editor filling the rest of this UI's region (see `code_editor_at`).
    pub fn code_editor(&mut self, editor: &mut CodeEditor) -> CodeEditorResponse {
        // To the bottom of what's seen: in a scroll area or a list row the region reaches far
        // below, and an editor that tall would lay out and draw a row for every line
        let h = self.fill_height().max(self.ctx.theme.row_height * 4.0);
        let rect = self.allocate(vec2(f32::INFINITY, h));
        let id = self.next_id();
        self.code_editor_at(rect, id, editor)
    }

    /// A code editor drawn in `rect` (already allocated) with its own `id`: the rows in view with
    /// their highlighting, selections, carets, squiggles, a gutter of line numbers and fold
    /// markers, and a scrollbar. See the `code_editor` module for its keys and mouse.
    pub fn code_editor_at(&mut self, rect: Rect, id: Id, ed: &mut CodeEditor) -> CodeEditorResponse {
        let theme = self.ctx.theme.clone();
        let fs = ed.font_size.unwrap_or(theme.text_size);
        // The theme's code font unless the editor was given one (2026-12-04: left the default, code was drawn in
        // the proportional default font on a grid of its `M`s, letters far apart)
        let font = shown_font(ed, &theme);
        let ppp = self.ctx.pixels_per_point();
        // Rows are a whole number of pixels, so row k is drawn where k rows down is reckoned to
        // be however far down the text (Task Proxy's editor drifted lines off without this)
        let row_h = ((self.ctx.fonts.line_height(font, fs) * ppp).round() / ppp).max(1.0);
        let char_w = self.ctx.fonts.measure("M", font, fs).x.max(1.0);
        let digits = ed.line_count().to_string().len().max(2);
        let fold_w = (row_h * 0.8).round();
        let minimap = ed.minimap && rect.width() >= MINIMAP_LEAST_EDITOR;
        let bar_w = if minimap { MINIMAP_WIDTH.min(rect.width() / 5.0).round() } else { theme.scrollbar_width };
        let content = Rect::from_min_max(rect.min, vec2((rect.max.x - bar_w).max(rect.min.x), rect.max.y));
        let gutter = Rect::from_min_max(content.min, vec2((content.min.x + digits as f32 * char_w + fold_w + 12.0).min(content.max.x), content.max.y));
        let text_rect = Rect::from_min_max(vec2((gutter.max.x + 6.0).min(content.max.x), content.min.y), content.max);
        // Wrapped, lines break a column short of the view's width (room for the caret after).
        // (Before the look: it draws and takes clicks with the tab width wrapping uses, also the
        // frame wrapping starts, stops or changes width, 2026-12-03)
        ed.set_wrap_columns(ed.wrap.then(|| ((text_rect.width() - char_w) / char_w).floor().max(1.0) as usize));
        let look = Look { font, size: fs, char_w, tab: ed.shown_tab(), grid: ed.wrapping.is_some() };
        let m = Metrics { row_h, char_w, gutter, text: text_rect, fold_w, look };
        ed.view.page_rows = ((text_rect.height() / row_h).floor() as usize).saturating_sub(1).max(1);
        let now = self.ctx.input.time;

        let mut r = self.interact(content, id, Sense::FOCUS);
        let bar = Rect::from_min_max(vec2(rect.max.x - bar_w, rect.min.y), rect.max);
        // (A screen reader's click on the bar's marks, taken first: the bar would take it as a click)
        let asked_next = self.enabled && self.take_access_request(id.with("scrollbar"), |a| matches!(a, AccessAction::Click)).is_some();
        let br = self.interact(bar, id.with("scrollbar"), Sense::DRAG);

        // A disabled editor takes no edits or carets: it lets focus go, and what an input method
        // was composing is dropped
        if !r.enabled {
            self.ctx.surrender_focus(id);
            ed.view.preedit = None;
        }
        // A screen reader's requests (none reach a disabled editor)
        if r.enabled && let Some(a) = self.take_access_request(id, |a| matches!(a, AccessAction::Click | AccessAction::SetValue(_) | AccessAction::SetTextSelection(..) | AccessAction::ScrollIntoView)) {
            let head = ed.primary_selection().head;
            let line = head.line;
            // (The value is the caret's line, or the part of a long one around the caret)
            let (from, to) = spoken_part(&ed.lines[line], head.ch);
            match a {
                AccessAction::SetValue(v) => {
                    // Setting it replaces that line, or that part
                    let v = v.replace(['\r', '\n'], " ");
                    let end = Pos::new(line, from + v.len());
                    ed.apply_edit(vec![Change::new(Pos::new(line, from), Pos::new(line, to), v)], vec![Selection::caret(end)], now);
                }
                AccessAction::SetTextSelection(a, b) => {
                    let s = &ed.lines[line];
                    // Never between a letter and its marks, so an edit after takes them whole
                    let byte = |c: usize| text::cluster_start(s, s[from..to].char_indices().nth(c).map_or(to, |(b, _)| from + b));
                    let sel = Selection::range(Pos::new(line, byte(a)), Pos::new(line, byte(b)));
                    ed.set_selections(vec![sel], None, true);
                }
                AccessAction::ScrollIntoView => ed.view.reveal = true,
                _ => {}
            }
            self.ctx.request_focus(id);
        }
        let focused = self.ctx.has_focus(id);
        // (Or focus left and came back since it was drawn)
        let came_back = ed.view.focus_gen != self.ctx.memory.focus_generation();
        // A chord begun (Ctrl+K) ends with focus leaving: the next key, after it's back, is a key
        // of its own (2026-12-03: Ctrl+0 then folded everything)
        if !focused || came_back {
            ed.keys.cancel_chord();
        }
        // (The app's keymap's too, when its chord began here: only as focus leaves, or comes back, not every frame
        // an editor isn't focused, which would end chords begun anywhere)
        if (!focused && ed.view.had_focus) || (focused && came_back) {
            self.ctx.keymap.cancel_chord();
        }
        if focused && (!ed.view.had_focus || came_back) {
            ed.view.blink_start = now;
        }

        // The wheel, when the pointer reaches the editor (not under a popup or a modal dialog)
        let wheel = vec2(self.take_wheel_x(rect), self.take_wheel_y(rect));
        if wheel.x != 0.0 || wheel.y != 0.0 {
            if self.ctx.input.modifiers.shift && wheel.x == 0.0 {
                ed.view.scroll.x -= wheel.y;
            } else {
                ed.view.scroll.y -= wheel.y;
                ed.view.scroll.x -= wheel.x;
            }
        }

        // The text changed since the last frame (the app's edit: a reload, a formatter): a drag
        // held since was of the text before, and the pointer moving on doesn't make it again.
        // Nor does it replace selections the app set (a find's match, go to line).
        if std::mem::take(&mut ed.view.edited) | std::mem::take(&mut ed.view.selected) {
            ed.view.drag = None;
        }

        // The pointer
        let mods = self.ctx.input.modifiers;
        if r.hovered {
            let in_gutter = self.ctx.input.pointer.is_some_and(|p| gutter.contains(p));
            self.set_cursor_icon(if in_gutter { CursorIcon::PointingHand } else { CursorIcon::Text });
        }
        if r.pressed
            && let Some(p) = self.ctx.input.pointer {
                self.press(ed, &m, p, now, mods);
            }
        // A press of the other button on it ends a drag too (one that ended unseen): only the
        // primary button's drag selects
        if r.hovered && self.ctx.input.secondary.pressed {
            ed.view.drag = None;
        }
        // (A drag only once the pointer is past the threshold from the press: a tremor between
        // press and release keeps a click. Let go too: the pointer can move in the frame it's let
        // go, in whichever frame it went past the threshold: `press_dragged`)
        let dragged = self.press_dragged(&mut r);
        if r.primary_held() && !r.pressed
            && let (Some(p), Some(drag)) = (self.ctx.input.pointer, ed.view.drag.clone())
            && dragged {
                // Dragging past the top or bottom scrolls, a row each frame, held still or not (so
                // the next frame is asked for, even with no caret blinking), until it's let go
                if r.is_pointer_down && p.y < text_rect.min.y {
                    ed.view.scroll.y -= row_h;
                    self.ctx.output.needs_repaint = true;
                } else if r.is_pointer_down && p.y > text_rect.max.y {
                    ed.view.scroll.y += row_h;
                    self.ctx.output.needs_repaint = true;
                }
                let (head, up) = self.point_pos(ed, &m, p);
                if drag.last != (head, up) {
                    if drag.column {
                        ed.select_columns_sided((drag.anchor.0, drag.anchor_up), (head, up));
                    } else {
                        let (a, b) = drag.anchor;
                        let sel = if head >= a { Selection::range(a, head.max(b)).upstream(up && head >= b) } else { Selection::range(b, head).upstream(up) };
                        let mut list = drag.keep.clone();
                        list.push(sel);
                        ed.set_selections(list, None, false);
                    }
                    if let Some(d) = &mut ed.view.drag {
                        d.last = (head, up);
                    }
                }
            }
        if r.drag_released {
            ed.view.drag = None;
            if dragged {
                // (A drag isn't a click: the next press isn't a double click's second)
                ed.view.clicks.2 = 0;
            }
        }
        self.rest_for_hover(ed, &m, r.hovered, now);

        // Keys while focused (the completion list's only while it can be drawn where it is now:
        // an answer that came while the word and the caret were scrolled away took Enter in the
        // frame it came, before drawing found it couldn't be shown, 2026-12-03)
        if focused {
            if ed.assist.completions.is_some() {
                ed.assist.completions_hidden = self.completion_place(ed, &m).is_none();
            }
            let events = self.take_events();
            // A key that changes the text or the selections while the button is held ends the
            // drag: the pointer moving on doesn't undo it (from places the edit moved)
            // (or a key that would have, Ctrl+A with everything selected)
            let before = ed.view.drag.is_some().then(|| (ed.sels.clone(), ed.primary));
            ed.view.keyed = false;
            // (The app's keymap when it has the editor's actions, so changed bindings count here too)
            let app_keys = self.ctx.keymap.actions().iter().any(|a| a.id.starts_with("editor."));
            let (left, copied) = ed.take_keys_in(events, mods, now, if app_keys { Some(&mut self.ctx.keymap) } else { None });
            if before.is_some_and(|b| ed.view.edited || ed.view.keyed || b != (ed.sels.clone(), ed.primary)) {
                ed.view.drag = None;
            }
            self.give_back_events(left);
            if copied.is_some() {
                self.ctx.output.copied_text = copied;
            }
        } else {
            ed.view.preedit = None;
        }

        // Scrolling: the scrollbar, the caret kept in view, and the limits
        let rows = ed.row_count();
        let content_h = rows as f32 * row_h + row_h;
        let max_y = (content_h - text_rect.height()).max(0.0);
        let (thumb_h, thumb_room, map) = if minimap {
            // The minimap draws each row MINIMAP_ROW points tall, its thumb over the rows in view; taller than the
            // map, the text's rows scroll through it as the text scrolls, its last row at its bottom at the end
            let all = content_h / row_h;
            let most = max_y / row_h;
            let map = (all - bar.height() / MINIMAP_ROW).max(0.0).min(most);
            ((text_rect.height() / row_h * MINIMAP_ROW).min(bar.height()), ((most - map) * MINIMAP_ROW).max(1.0), Some(map))
        } else {
            let thumb_h = if content_h > 0.0 { (bar.height() * text_rect.height() / content_h).clamp(20.0_f32.min(bar.height()), bar.height()) } else { bar.height() };
            (thumb_h, (bar.height() - thumb_h).max(1.0), None)
        };
        let shown_bar = Bar { rect: bar, thumb_h, thumb_room, max_y, map };
        let mark_bar = shown_bar.marks(theme.scrollbar_width);
        // The errors and warnings marked beside the scrollbar, a mark for each pixel row holding any
        let marks = ed.scroll_marks_kept(rows, (mark_bar.height() * ppp).floor().max(0.0) as usize);
        let on_mark = self.ctx.input.pointer.and_then(|p| mark_at(&marks.marks, mark_bar, ppp, p)).copied();
        if br.hovered && on_mark.is_some() {
            self.set_cursor_icon(CursorIcon::PointingHand);
        }
        // A screen reader's click on them goes to the next one after the caret
        if asked_next
            && let Some(at) = next_problem(ed, ed.primary_selection().head) {
                go_to_problem(ed, at, row_h, text_rect.height());
                self.ctx.request_focus(id);
            }
        if br.pressed
            && let Some(p) = self.ctx.input.pointer {
                if let Some(mark) = on_mark {
                    // A click on a mark goes to its line
                    go_to_problem(ed, mark.at, row_h, text_rect.height());
                    self.ctx.request_focus(id);
                } else {
                    let top = bar.min.y + ed.view.scroll.y / max_y.max(1.0) * thumb_room;
                    ed.view.thumb_grab = Some(if p.y >= top && p.y <= top + thumb_h { p.y - top } else { thumb_h * 0.5 });
                }
            }
        // (Let go too: the pointer can move in the frame it's let go. Only the primary button's
        // drag moves it: one cut off unseen, the editor not drawn as it was let go, is over, and
        // a secondary drag on the bar after it doesn't go on with it)
        if br.primary_held()
            && let (Some(p), Some(grab)) = (self.ctx.input.pointer, ed.view.thumb_grab) {
                ed.view.scroll.y = ((p.y - grab - bar.min.y) / thumb_room).clamp(0.0, 1.0) * max_y;
            }
        if !br.primary_held() || br.drag_released {
            ed.view.thumb_grab = None;
        }
        ed.view.scroll.y = ed.view.scroll.y.clamp(0.0, max_y);
        // How far across the text goes: the widest any line can be, a column a byte and a tab
        // to its stop, and the lines in view as laid out (wider glyphs)
        let tab = ed.shown_tab();
        if ed.view.widths.as_ref().is_none_or(|w| w.0 != tab) {
            let mut widths = std::collections::BTreeMap::new();
            for l in &ed.lines {
                *widths.entry(super::line_width(l, tab)).or_default() += 1;
            }
            ed.view.widths = Some((tab, widths));
        }
        let columns = ed.view.widths.as_ref().and_then(|w| w.1.keys().next_back().copied()).unwrap_or(0);
        let mut widest = columns as f32 * char_w;
        // The rows seen: those of the text's rect inside the clip, never more however tall the
        // rect is
        let seen = text_rect.intersect(&self.clip);
        let rows_in_view = |scroll_y: f32| {
            let (top, bottom) = if seen.is_positive() { (seen.min.y - text_rect.min.y, seen.max.y - text_rect.min.y) } else { (0.0, 0.0) };
            let first = (((scroll_y + top) / row_h).floor() as usize).min(rows.saturating_sub(1));
            let last = (((scroll_y + bottom) / row_h).ceil() as usize).clamp(first, rows);
            first..last
        };
        // (Wrapped, the text never scrolls across)
        let wrapped = ed.wrapping.is_some();
        if !wrapped {
            for row in rows_in_view(ed.view.scroll.y) {
                let line = ed.row_line(row).0;
                let lv = line_view(&mut self.ctx.fonts, &mut ed.columns, &ed.lines, line, look, ed.view.scroll.x);
                widest = widest.max(lv.end_x());
            }
        }
        let max_x = if wrapped { 0.0 } else { (widest + char_w * 4.0 - text_rect.width()).max(0.0) };
        ed.view.scroll.x = ed.view.scroll.x.clamp(0.0, max_x);
        // (A mark asked to be shown, else the caret)
        let reveal_at = ed.view.reveal_at.take();
        let centered = std::mem::take(&mut ed.view.centered);
        if std::mem::take(&mut ed.view.reveal) || reveal_at.is_some() || centered {
            let at = reveal_at.filter(|_| !centered).map_or(ed.primary_selection(), Selection::caret);
            let head = at.head;
            let top = ed.head_row(&at) as f32 * row_h;
            if centered {
                ed.view.scroll.y = (top - (text_rect.height() - row_h) / 2.0).min(max_y).max(0.0);
            }
            if top < ed.view.scroll.y {
                ed.view.scroll.y = top;
            } else if top + row_h > ed.view.scroll.y + text_rect.height() {
                ed.view.scroll.y = (top + row_h - text_rect.height()).min(max_y.max(top));
            }
            let lv = line_view(&mut self.ctx.fonts, &mut ed.columns, &ed.lines, head.line, look, ed.view.scroll.x);
            let x = lv.x_of(head.ch);
            if wrapped {
                // (Nothing to scroll across)
            } else if x < ed.view.scroll.x {
                ed.view.scroll.x = (x - char_w * 4.0).max(0.0);
            } else if x + char_w * 2.0 > ed.view.scroll.x + text_rect.width() {
                ed.view.scroll.x = x - text_rect.width() + char_w * 8.0;
            }
            // Within the limit the next frame keeps to (with the caret's line in view), so a
            // reveal scrolls once
            ed.view.scroll.x = ed.view.scroll.x.min(max_x.max(lv.end_x() + char_w * 4.0 - text_rect.width()));
        }

        // The rows in view, and those to highlight
        let (first_row, last_row) = {
            let r = rows_in_view(ed.view.scroll.y);
            (r.start, r.end)
        };
        let (wants_tokens, more_wanted) = ed.want_tokens(first_row.saturating_sub(TOKEN_MARGIN)..(last_row + TOKEN_MARGIN).min(rows));
        if more_wanted {
            // The lines after a fold in view are asked for next frame
            self.ctx.output.needs_repaint = true;
        }

        self.draw_code(ed, rect, &m, fs, first_row..last_row, focused, now, &shown_bar);
        // The marks, over the thumb's right half
        {
            let clip = self.clip.intersect(&rect);
            let ct = &theme.code;
            for (mr, s) in mark_rects(&marks.marks, mark_bar, ppp) {
                super::count(super::Count::ScrollMarks, 1);
                self.ctx.painter.rect(self.layer, clip, mr, ct.severity_color(s), 0.0);
            }
        }
        if marks.errors + marks.warnings > 0 {
            let node = self.access(&br, Role::Button, &problems_label(marks.errors, marks.warnings));
            node.description = Some("Go to the next error or warning".to_string());
            // (The message of the one under the pointer, shown once it rests there)
            if let Some(mark) = on_mark
                && let Some(d) = ed.diagnostics.iter().find(|d| d.from == mark.at && d.severity == mark.severity) {
                    let message = d.message.clone();
                    self.tooltip(&br, &message);
                }
        }
        ed.keep_assist();
        // Focus gone elsewhere, or drawn disabled: its list closes, and a request waiting is
        // dropped, so an answer coming after opens nothing (2026-12-03: the list stayed over
        // the field focus went to)
        // (Not while a click on the list itself goes on: it chooses)
        let input = &self.ctx.input;
        let on_list = (input.primary.down || input.primary.released) && input.pointer.is_some_and(|p| ed.assist.list_rect.is_some_and(|l| l.contains(p)));
        if (!self.ctx.has_focus(id) && !on_list) || !r.enabled {
            ed.close_completions();
            // (Signature help is about the call typed at the caret: it goes with the caret,
            // 2026-12-03: it stayed over the field focus went to)
            ed.close_signature();
        }
        self.draw_assist(ed, &m, id, now);

        // For screen readers: the caret's line, and where the caret is in it
        // (Of a long line, the part around the caret, so a frame never copies the whole line)
        let head = ed.primary_selection().head;
        let anchor = ed.primary_selection().anchor;
        let line = &ed.lines[head.line];
        let (from, to) = spoken_part(line, head.ch);
        let line_text = line[from..to].to_string();
        let chars = |ch: usize| line_text[..ch.clamp(from, to) - from].chars().count();
        let a = if anchor.line == head.line { chars(anchor.ch) } else if anchor < head { 0 } else { chars(to) };
        let selection = (a, chars(head.ch));
        let (count, read_only, label) = (ed.line_count(), ed.read_only, ed.label.clone());
        let node = self.access(&r, Role::Code, &label);
        node.value = Some(line_text);
        node.text_selection = Some(selection);
        node.position = Some((head.line as u32 + 1, count as u32));
        node.read_only = read_only;
        // (What hover or signature help shows, read as its description)
        node.description = ed.hover().map(|(_, text)| help_measured(text)).or_else(|| ed.signature().map(|s| s.label.clone()));
        // (It scrolls itself to the caret when asked to be seen, in a scroll area or not)
        node.scrolls_into_view = true;
        ed.view.had_focus = focused;
        ed.view.focus_gen = self.ctx.memory.focus_generation();
        // (Edits and selections after this are the app's, seen next frame)
        ed.view.edited = false;
        ed.view.selected = false;

        let events = ed.take_events();
        let changed = events.iter().any(|e| matches!(e, super::EditorEvent::Changed { .. }));
        CodeEditorResponse { response: Response { changed, has_focus: focused, ..r }, events, wants_tokens, dirty: ed.is_dirty() }
    }

    /// Notices the pointer resting on the text, to ask once for what's there to be described
    /// (`EditorEvent::HoverAsked`), and closes what was shown once it moves away (onto the
    /// popup is not away).
    fn rest_for_hover(&mut self, ed: &mut CodeEditor, m: &Metrics, hovered: bool, now: f64) {
        let delay = self.ctx.theme.tooltip_delay;
        let input = &self.ctx.input;
        let buttons_up = !input.primary.down && !input.secondary.down;
        let pointer = input.pointer;
        let over_popup = pointer.is_some_and(|p| ed.assist.hover_rect.is_some_and(|r| r.contains(p)));
        let resting = pointer.filter(|p| hovered && buttons_up && m.text.contains(*p) && ed.view.drag.is_none());
        let Some(p) = resting else {
            ed.assist.rest = None;
            ed.assist.hover_asked = None;
            if !over_popup {
                ed.close_hover();
            }
            return;
        };
        // (The text under it changing, as it scrolls, is moving on too: 2026-12-03, it kept
        // describing text scrolled away)
        let under = ed.pos_at(&mut self.ctx.fonts, m, p).0;
        if ed.assist.rest.is_none_or(|(q, _)| (q - p).length() > 3.0) || ed.assist.rest_at != Some(under) {
            ed.assist.rest = Some((p, now));
            ed.assist.rest_at = Some(under);
            ed.assist.hover_asked = None;
            ed.close_hover();
        }
        let since = ed.assist.rest.map_or(now, |(_, t)| t);
        if !delay.is_finite() || ed.assist.hover_asked.is_some() {
            return;
        }
        if now - since >= delay {
            let id = ed.request_hover(under);
            ed.events.push(super::EditorEvent::HoverAsked { id, at: under });
        } else {
            let wait = delay - (now - since);
            let out = &mut self.ctx.output.repaint_after;
            *out = Some(out.map_or(wait, |w| w.min(wait)));
        }
    }

    /// Where place `at` is drawn: its row's top left on screen, or None out of view, up and
    /// down or across (2026-12-03: only up and down were checked, so a list was anchored by a
    /// word scrolled aside).
    fn place_point(&mut self, ed: &mut CodeEditor, m: &Metrics, at: Pos) -> Option<Vec2> {
        let y = m.text.min.y + ed.row_of_pos(at) as f32 * m.row_h - ed.view.scroll.y;
        if y + m.row_h < m.text.min.y || y > m.text.max.y {
            return None;
        }
        let start = ed.segment(at.line, ed.segment_of(at)).0;
        let wrapped = ed.wrapping.is_some();
        let (lv, row_x) = row_view(&mut self.ctx.fonts, &mut ed.columns, &ed.lines, wrapped, at.line, start, m.look, ed.view.scroll.x);
        let shift = if wrapped { row_x } else { ed.view.scroll.x };
        let x = m.text.min.x + lv.x_of(at.ch) - shift;
        (x >= m.text.min.x - 0.5 && x <= m.text.max.x + 0.5).then_some(vec2(x, y))
    }

    /// Where the completion list goes: under the word being typed, or by the caret when the
    /// word's start is scrolled out of view (a wrapped word's first row, 2026-12-03). With
    /// neither in view (or no list), None: it isn't drawn, and takes no keys
    /// (`completions_hidden`).
    fn completion_anchor(&mut self, ed: &mut CodeEditor, m: &Metrics) -> Option<Vec2> {
        let start = ed.assist.completions.as_ref()?.start;
        let head = ed.primary_selection().head;
        self.seen_point(ed, m, start).or_else(|| self.seen_point(ed, m, head))
    }

    /// Where place `at` is drawn (`place_point`), when it can be seen: in view of everything
    /// round the editor too, a scroll area it's in and the window. Popups anchored there come
    /// out over everything, so one anchored to a place no one can see would float over the
    /// page (2026-12-03: the completion list, then signature help and hover, did).
    fn seen_point(&mut self, ed: &mut CodeEditor, m: &Metrics, at: Pos) -> Option<Vec2> {
        let mut seen = m.text.intersect(&self.clip_rect());
        if let Some(w) = self.ctx.window_rect() {
            seen = seen.intersect(&w);
        }
        let row_h = m.row_h;
        self.place_point(ed, m, at).filter(|p| {
            let mid = vec2(p.x, p.y + row_h * 0.5);
            mid.x >= seen.min.x - 0.5 && mid.x <= seen.max.x + 0.5 && mid.y >= seen.min.y && mid.y <= seen.max.y
        })
    }

    /// Where the completion list is drawn and which of its items: by its anchor, on the side
    /// with room for it (or more room), only as many items as that room holds (ten at most),
    /// those round the one chosen, and the chosen one's documentation in a few rows of its own
    /// when there's room for them too. None when there's no anchor in view, or no room for an
    /// item: then it isn't drawn and takes no keys (2026-12-03: in a short window it ran off the
    /// window, and Enter took an item no one could see).
    fn completion_place(&mut self, ed: &mut CodeEditor, m: &Metrics) -> Option<CompletionPlace> {
        const SHOWN: usize = 10;
        const DOC_ROWS: f32 = 3.0;
        let p = self.completion_anchor(ed, m)?;
        let (n, selected, has_doc) = ed.completions().map(|(l, s)| (l.len(), s, l.get(s).is_some_and(|i| !i.documentation.is_empty())))?;
        let theme = &self.ctx.theme;
        let item = theme.row_height + theme.item_spacing.y;
        let pad = 16.0 + theme.item_spacing.y * 2.0;
        let w = self.ctx.window_rect().unwrap_or(Rect::from_min_size(vec2(-1e6, -1e6), vec2(2e6, 2e6)));
        let below = p.y + m.row_h;
        let (room_below, room_above) = (w.max.y - below, p.y - w.min.y);
        let want = n.min(SHOWN);
        let mut doc_h = if has_doc { DOC_ROWS * theme.row_height + theme.item_spacing.y * 3.0 } else { 0.0 };
        let full = want as f32 * item + doc_h + pad;
        let (room, above) = if room_below >= full || room_below >= room_above { (room_below, false) } else { (room_above, true) };
        let fits = |doc_h: f32| (((room - pad - doc_h) / item).floor().max(0.0) as usize).min(want);
        let mut count = fits(doc_h);
        if count == 0 {
            doc_h = 0.0;
            count = fits(0.0);
        }
        if count == 0 {
            return None;
        }
        let first = selected.saturating_sub(count - 1).min(n - count);
        let tall = count as f32 * item + doc_h + pad;
        let width = 380.0f32.min(w.width());
        let x = p.x.min(w.max.x - width).max(w.min.x);
        Some(CompletionPlace { rect: Rect::from_min_size(vec2(x, if above { p.y - tall } else { below }), vec2(width, tall)), first, count, doc_h })
    }

    /// The popups the app's help is shown in: completions under the word being typed, signature
    /// help above the caret's line, and hover under the place it's about.
    fn draw_assist(&mut self, ed: &mut CodeEditor, m: &Metrics, id: Id, now: f64) {
        let head = ed.primary_selection().head;
        let place = self.completion_place(ed, m);
        ed.assist.completions_hidden = ed.assist.completions.is_some() && place.is_none();
        // Where the list was drawn: signature help keeps off it
        let mut list_frame: Option<Rect> = None;
        ed.assist.list_rect = None;
        if let Some((items, selected)) = ed.completions().map(|(l, s)| (l.into_iter().cloned().collect::<Vec<_>>(), s))
            && let Some(place) = place
        {
            let doc = items.get(selected).map(|i| i.documentation.clone()).filter(|_| place.doc_h > 0.0).unwrap_or_default();
            let (chosen, frame) = self.popup_ui(id.with("completions"), place.rect, |ui| {
                let mut chosen = None;
                // (Each row cut off at the list's edge: a long label or detail isn't drawn past it,
                // and a screen reader still hears all of it, 2026-12-03)
                let row_h = ui.theme().row_height;
                for (i, item) in items.iter().enumerate().skip(place.first).take(place.count) {
                    let at = Rect::from_min_size(ui.cursor(), vec2(ui.available_width(), row_h));
                    {
                        let mut row = ui.child_ui_clipped(at, crate::ui::Direction::Horizontal { wrap: false });
                        if row.selectable(i == selected, &item.label).clicked() {
                            chosen = Some(i);
                        }
                        for extra in [&item.kind, &item.detail] {
                            if !extra.is_empty() {
                                row.weak(extra);
                            }
                        }
                    }
                    ui.allocate(at.size());
                }
                // (In rows of its own, scrolled within them: never past the room it was given)
                if !doc.is_empty() {
                    ui.separator();
                    if let Some(url) = ui.scroll_area("doc", place.doc_h - ui.theme().item_spacing.y * 2.0, |ui| help_markdown(ui, &doc)) {
                        ed.events.push(super::EditorEvent::LinkClicked(url));
                    }
                }
                chosen
            });
            list_frame = Some(frame.union(&place.rect));
            ed.assist.list_rect = list_frame;
            if let Some(i) = chosen {
                if let Some(c) = &mut ed.assist.completions {
                    c.selected = i;
                }
                ed.accept_completion(now);
                self.ctx.request_focus(id);
            }
        }
        // Above the caret's row (not the line's first: a wrapped line's may be out of view,
        // 2026-12-03), or the line's when the caret is out of view
        ed.assist.signature_hidden = ed.signature().is_some();
        let mut sig_frame: Option<Rect> = None;
        if let Some(sig) = ed.signature().cloned()
            && let Some(p) = self.seen_point(ed, m, head).or_else(|| self.seen_point(ed, m, Pos::new(sig.line, 0)))
            && let Some(place) = self.help_place(p, m.row_h, 520.0, &sig.label, true, &[list_frame])
        {
            let rich = match &sig.active {
                Some(a) => super::super::RichText::new().text(&sig.label[..a.start]).bold(&sig.label[a.clone()]).text(&sig.label[a.end..]),
                None => super::super::RichText::new().text(&sig.label),
            };
            let (_, frame) = self.popup_ui(id.with("signature"), place.0, |ui| help_content(ui, place.1, |ui| {
                ui.rich_label(&rich);
            }));
            sig_frame = Some(frame.union(&place.0));
            ed.assist.signature_hidden = false;
        }
        ed.assist.hover_rect = None;
        ed.assist.hover_hidden = ed.hover().is_some();
        // (Keeping off signature help as well as the list: it covered it, 2026-12-03)
        if let Some((at, text)) = ed.hover().map(|(a, t)| (a, t.to_string()))
            && let Some(p) = self.seen_point(ed, m, at)
            && let Some(place) = self.help_place(p, m.row_h, 440.0, &help_measured(&text), false, &[list_frame, sig_frame])
        {
            let mut clicked = None;
            let (_, frame) = self.popup_ui(id.with("hover"), place.0, |ui| help_content(ui, place.1, |ui| {
                clicked = help_markdown(ui, &text);
            }));
            // (A link in its help: the app's to open)
            if let Some(url) = clicked {
                ed.events.push(super::EditorEvent::LinkClicked(url));
            }
            ed.assist.hover_rect = Some(frame);
            ed.assist.hover_hidden = false;
        }
    }

    /// Where hover or signature help about the row at `p` (`row_h` tall) goes: at most `width`
    /// wide and no wider than the window, kept in it across; on one side of the row (above
    /// first with `above`) where it fits in the window and keeps off the completion list
    /// and whatever else is shown (`keep_off`), which come first; as tall as `text` laid out there, or as the room there,
    /// when it then scrolls. None with no room for a row of it anywhere (2026-12-03: they ran
    /// past the window's right edge and bottom). With its height for its content, when that
    /// scrolls.
    fn help_place(&mut self, p: Vec2, row_h: f32, width: f32, text: &str, above: bool, keep_off: &[Option<Rect>]) -> Option<(Rect, Option<f32>)> {
        let (row, size) = (self.ctx.theme.row_height, self.ctx.theme.text_size);
        let pad = 16.0;
        let win = self.ctx.window_rect().unwrap_or(Rect::from_min_size(vec2(-1e6, -1e6), vec2(2e6, 2e6)));
        let w = width.min(win.width()).max(1.0);
        let x = p.x.min(win.max.x - w).max(win.min.x);
        let tall = self.ctx.fonts.layout(text, FontId::DEFAULT, size, Some((w - pad).max(1.0))).size.y.max(row) + pad;
        let (up, down) = ((p.y - 2.0 - win.min.y).max(0.0), (win.max.y - (p.y + row_h + 2.0)).max(0.0));
        let sides = if above { [true, false] } else { [false, true] };
        let clear = |r: Rect| keep_off.iter().flatten().all(|l| !l.intersect(&r).is_positive());
        sides.into_iter().find_map(|top| {
            let h = tall.min(if top { up } else { down });
            let y = if top { p.y - 2.0 - h } else { p.y + row_h + 2.0 };
            let r = Rect::from_min_size(vec2(x, y), vec2(w, h));
            (h >= row + pad && clear(r)).then_some((r, (h < tall).then_some(h - pad)))
        })
    }

    /// The place under point `p`: on what an input method is composing, drawn over the text after
    /// the caret, the primary caret (never the text hidden under it).
    fn point_pos(&mut self, ed: &mut CodeEditor, m: &Metrics, p: Vec2) -> (Pos, bool) {
        let on_preedit = ed.view.preedit.is_some() && ed.view.preedit_rect.is_some_and(|r| r.contains(p));
        if on_preedit { (ed.primary_selection().head, ed.primary_selection().up) } else { ed.pos_at(&mut self.ctx.fonts, m, p) }
    }

    /// A press in the editor: on the gutter, folding; after a folded line, opening it; in the
    /// text, placing, adding or extending carets, or selecting a word or line.
    fn press(&mut self, ed: &mut CodeEditor, m: &Metrics, p: Vec2, now: f64, mods: crate::input::Modifiers) {
        ed.view.blink_start = now;
        // (A press ends a chord begun, as any key does)
        ed.keys.cancel_chord();
        self.ctx.keymap.cancel_chord();
        // A drag that ended unseen (let go over a modal dialog, or while not drawn) is over
        ed.view.drag = None;
        let rows = ed.row_count();
        let row = ((p.y - m.text.min.y + ed.view.scroll.y) / m.row_h).floor().clamp(0.0, (rows - 1) as f32) as usize;
        let (line, seg) = ed.row_line(row);
        if m.gutter.contains(p) {
            if !ed.unfold(line) {
                ed.fold(line);
            }
            return;
        }
        let (start, _, last) = ed.segment(line, seg);
        if ed.folds.is_folded(line) && last {
            let wrapped = ed.wrapping.is_some();
            let (lv, row_x) = row_view(&mut self.ctx.fonts, &mut ed.columns, &ed.lines, wrapped, line, start, m.look, ed.view.scroll.x);
            let shift = if wrapped { row_x } else { ed.view.scroll.x };
            if p.x - m.text.min.x + shift > lv.end_x() + m.char_w * 0.5 {
                ed.unfold(line);
                return;
            }
        }
        let (at, up) = self.point_pos(ed, m, p);
        // Presses close together in time and on the screen count as a double or triple click,
        // as everywhere else (with no press of either button between, and not after the clock
        // went back): not the same place in the text, which presses far apart past a line's
        // end share and presses either side of a character's middle don't. (By when they were made, which may be before this frame:
        // see `UiInput::button_time`)
        let now = self.ctx.input.click_time();
        let (t, last, n, number) = ed.view.clicks;
        let presses = self.ctx.memory.presses;
        let again = number + 1 == presses && (0.0..MULTI_CLICK_TIME).contains(&(now - t)) && (p - last).length() < MULTI_CLICK_DISTANCE;
        let count = if again { n + 1 } else { 1 };
        ed.view.clicks = (now, p, count, presses);
        let column = mods.alt && mods.shift;
        let add = (mods.alt || mods.command) && !mods.shift;
        // (A press again at the place replaces what the one before it selected there: only what
        // it added, if it's still there on its own: not a selection it joined)
        let added = ed.view.press_added.take();
        let keep: Vec<Selection> = match (add, count) {
            (false, _) => Vec::new(),
            (true, 1) => ed.sels.clone(),
            (true, _) => ed.sels.iter().copied().filter(|s| Some(*s) != added).collect(),
        };
        let mut anchor = (at, at);
        let mut anchor_up = up;
        if count == 2 {
            let w = text::word_at(&ed.lines, at).unwrap_or(Selection::caret(at));
            anchor = (w.from(), w.to());
            let mut list = keep.clone();
            list.push(w);
            ed.set_selections(list, None, false);
        } else if count >= 3 {
            let end = if line + 1 < ed.lines.len() { Pos::new(line + 1, 0) } else { Pos::new(line, ed.lines[line].len()) };
            anchor = (Pos::new(line, 0), end);
            // (With Ctrl or Alt, beside the others, as a word is)
            let mut list = keep.clone();
            list.push(Selection::range(anchor.0, anchor.1));
            ed.set_selections(list, None, false);
        } else if column {
            let p = ed.primary_selection();
            (anchor, anchor_up) = ((p.head, p.head), p.up);
            ed.select_columns_sided((p.head, p.up), (at, up));
        } else if mods.shift {
            let a = ed.primary_selection().anchor;
            anchor = (a, a);
            let mut list = ed.sels.clone();
            list[ed.primary] = Selection::range(a, at).upstream(up);
            ed.set_selections(list, Some(ed.primary), false);
        } else {
            let mut list = keep.clone();
            list.push(Selection::caret(at).upstream(up));
            ed.set_selections(list, None, false);
        }
        // What this press added, when it stayed apart from the others (none joined it)
        if add && ed.sels.len() == keep.len() + 1 {
            ed.view.press_added = Some(ed.sels[ed.primary]);
        }
        // With Ctrl or Alt, or Shift extending one of several, the others stay beside the one
        // dragged
        let shift_extends = mods.shift && !column && count < 2;
        let keep = if add || shift_extends { ed.sels.iter().copied().filter(|s| *s != ed.sels[ed.primary]).collect() } else { Vec::new() };
        ed.view.drag = Some(Drag { anchor, anchor_up: anchor_up && anchor.0 == at, keep, column, last: (at, up) });
    }

    /// The minimap in `bar`: the rows it shows (from `map` rows down at the end of the text's scrolling, `max_y`),
    /// each run of a row's code not spaces as a bar in its class's colour, a column a character and a tab to its stop.
    fn draw_minimap(&mut self, ed: &mut CodeEditor, bar: Rect, map: f32, max_y: f32, clip: Rect) {
        let theme = self.ctx.theme.clone();
        let ct = &theme.code;
        let layer = self.layer;
        let clip = clip.intersect(&bar);
        let top = if max_y > 0.0 { ed.view.scroll.y / max_y * map } else { 0.0 };
        let first = top.floor() as usize;
        let shown = (bar.height() / MINIMAP_ROW).ceil() as usize + 1;
        let columns = (bar.width() / MINIMAP_COLUMN).floor() as usize;
        let tab = ed.shown_tab().max(1);
        let rows = ed.row_count();
        for row in first..(first + shown).min(rows) {
            super::count(super::Count::MinimapRows, 1);
            let y = bar.min.y + (row as f32 - top) * MINIMAP_ROW;
            let (line, seg) = ed.row_line(row);
            let (from, to, _) = ed.segment(line, seg);
            // (Never past the columns the map has: a long line's rest is left unread)
            let text = &ed.lines[line];
            let mut end = from;
            let mut col = 0;
            for (b, c) in text[from..to].char_indices() {
                if col >= columns {
                    break;
                }
                col += if c == '\t' { tab - col % tab } else { 1 };
                end = from + b + c.len_utf8();
            }
            let runs = ed.tokens.get(&line).map(|t| {
                let r = ed.runs.entry(line).or_insert_with(|| Runs::new(ed.token_units));
                if r.units != ed.token_units {
                    *r = Runs::new(ed.token_units);
                }
                r.extend(&ed.lines[line], t, end);
                (&*r, t.as_slice())
            });
            let text = &ed.lines[line];
            let mut col = 0;
            let mut run: Option<(usize, usize, u16)> = None;
            let p = &mut self.ctx.painter;
            let mut flush = |run: &mut Option<(usize, usize, u16)>| {
                if let Some((a, b, class)) = run.take() {
                    let r = Rect::from_min_size(vec2(bar.min.x + a as f32 * MINIMAP_COLUMN, y), vec2((b - a) as f32 * MINIMAP_COLUMN, MINIMAP_ROW * 0.75));
                    p.rect(layer, clip, r, ct.class_color(class).alpha(0.7), 0.0);
                }
            };
            for (b, c) in text[from..end].char_indices() {
                let width = if c == '\t' { tab - col % tab } else { 1 };
                if c.is_whitespace() {
                    flush(&mut run);
                } else {
                    let class = runs.and_then(|(r, t)| r.class_at(from + b, t)).unwrap_or(0);
                    match &mut run {
                        Some((_, b_end, k)) if *k == class && *b_end == col => *b_end = col + width,
                        _ => {
                            flush(&mut run);
                            run = Some((col, col + width, class));
                        }
                    }
                }
                col += width;
            }
            flush(&mut run);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_code(&mut self, ed: &mut CodeEditor, rect: Rect, m: &Metrics, fs: f32, rows: std::ops::Range<usize>, focused: bool, now: f64, shown_bar: &Bar) {
        let Bar { rect: bar, thumb_h, thumb_room, max_y, map } = *shown_bar;
        let theme = self.ctx.theme.clone();
        let ct = &theme.code;
        let layer = self.layer;
        let clip = self.clip.intersect(&rect);
        let text_clip = self.clip.intersect(&m.text.expand(1.0).intersect(&rect));
        let gutter_clip = self.clip.intersect(&m.gutter);
        let p = &mut self.ctx.painter;
        p.rect(layer, clip, rect, ct.bg, 0.0);
        p.rect(layer, gutter_clip, m.gutter, ct.gutter_bg, 0.0);
        let ppp = self.ctx.pixels_per_point();
        let thin = (1.0 / ppp).max(1.0);
        let primary = ed.primary_selection();
        let wrapped = ed.wrapping.is_some();
        let blink_on = theme.reduce_motion || super::caret_on(now, ed.view.blink_start);
        let mut ime_rect = None;
        // Where the blocks starting on the lines in view end, found together
        // (A wrapped line's on each of its rows)
        let placed: Vec<(usize, usize)> = rows.clone().map(|r| ed.row_line(r)).collect();
        let lines: Vec<usize> = placed.iter().map(|&(l, _)| l).collect();
        let ends = ed.fold_ends_of(&lines);
        // The diagnostics on each row: those reaching the lines in view, found by halving (they're
        // in order of where they start), put with the rows showing their lines
        let mut squiggles: Vec<Vec<usize>> = vec![Vec::new(); lines.len()];
        if let (Some(&l0), Some(&l1)) = (lines.first(), lines.last()) {
            for i in ed.diagnostics_reaching(l0, l1) {
                super::count(super::Count::DrawChecks, 1);
                let d = &ed.diagnostics[i];
                for (r, _) in lines.iter().enumerate().skip(lines.partition_point(|&l| l < d.from.line)).take_while(|(_, l)| **l <= d.to.line) {
                    squiggles[r].push(i);
                }
            }
        }
        for (k, row) in rows.enumerate() {
            let (line, seg) = placed[k];
            // The bytes this row shows, and the x along the line it starts at
            let (start, end, last) = ed.segment(line, seg);
            let y = m.text.min.y + row as f32 * m.row_h - ed.view.scroll.y;
            let (lv, row_x) = row_view(&mut self.ctx.fonts, &mut ed.columns, &ed.lines, wrapped, line, start, m.look, ed.view.scroll.x);
            let x0 = m.text.min.x - if wrapped { row_x } else { ed.view.scroll.x };
            // Where the row ends: the next row's start, or the line's end
            let end_x = if last { lv.end_x() } else { lv.x_of(end) };
            let (row_from, row_to) = (Pos::new(line, start), Pos::new(line, end));
            let p = &mut self.ctx.painter;
            // The line's tone across its code, when the app asked for whole lines
            if ed.tone_area == super::ToneArea::Line
                && let Some(tone) = ed.line_tones.get(&line)
            {
                super::count(super::Count::ToneCode, 1);
                p.rect(layer, text_clip, Rect::from_min_size(vec2(m.text.min.x - 6.0, y), vec2(m.text.width() + 6.0, m.row_h)), ct.line_tone_color(*tone), 0.0);
            }
            if line == primary.head.line {
                p.rect(layer, text_clip, Rect::from_min_size(vec2(m.text.min.x, y), vec2(m.text.width(), m.row_h)), ct.current_line, 0.0);
            }
            // The selections reaching the part of this line laid out, found by halving: they're in
            // order and don't overlap, so their ends are in order too
            let (lo, hi) = if wrapped { (row_from, row_to) } else { (Pos::new(line, lv.bytes[lv.first]), Pos::new(line, lv.bytes[lv.last])) };
            let near = {
                let probe = |f: &dyn Fn(&Selection) -> bool| {
                    ed.sels.partition_point(|s| {
                        super::count(super::Count::DrawChecks, 1);
                        f(s)
                    })
                };
                let (a, b) = (probe(&|s| s.to() < lo), probe(&|s| s.from() <= hi));
                &ed.sels[a..b.max(a)]
            };
            super::count(super::Count::DrawChecks, near.len());
            // What a search found on this row, under the selections (in order and apart, found by halving)
            let first_mark = ed.marks.partition_point(|m| m.1 <= lo);
            for &(a, b) in ed.marks[first_mark..].iter().take_while(|m| m.0 <= hi) {
                if (start > 0 && b <= row_from) || (!last && a >= row_to) {
                    continue;
                }
                let x_a = if a > row_from { lv.x_of(a.ch) } else { row_x };
                let x_b = if b <= row_to { lv.x_of(b.ch) } else if last { lv.end_x() + m.char_w * 0.5 } else { end_x };
                p.rect(layer, text_clip, Rect::from_min_max(vec2(x0 + x_a, y), vec2(x0 + x_b, y + m.row_h)), ct.found, 0.0);
            }
            // Selections on this line (past its end when they go on to the next)
            for s in near.iter().filter(|s| !s.is_empty()) {
                // (Wrapped: only the part on this row)
                if (start > 0 && s.to() <= row_from) || (!last && s.from() >= row_to) {
                    continue;
                }
                let a = if s.from() > row_from { lv.x_of(s.from().ch) } else { row_x };
                let b = if s.to() <= row_to { lv.x_of(s.to().ch) } else if last { lv.end_x() + m.char_w * 0.5 } else { end_x };
                p.rect(layer, text_clip, Rect::from_min_max(vec2(x0 + a, y), vec2(x0 + b, y + m.row_h)), ct.selection, 0.0);
            }
            // The text, each glyph in its class's colour
            let tokens = ed.tokens.get(&line);
            let runs = tokens.map(|t| {
                let r = ed.runs.entry(line).or_insert_with(|| Runs::new(ed.token_units));
                if r.units != ed.token_units {
                    *r = Runs::new(ed.token_units);
                }
                r.extend(&ed.lines[line], t, lv.bytes[lv.last]);
                (&*r, t.as_slice())
            });
            // (The line's text from a whole pixel, as the painter places text: see `snap_to_pixels`)
            let ppp = p.ppp;
            let ty = crate::paint::snap_to_pixels(vec2(0.0, y + ((m.row_h - lv.galley.line_height) * 0.5).round()), ppp).y;
            let x0 = crate::paint::snap_to_pixels(vec2(x0, 0.0), ppp).x;
            let order = lv.span_order();
            for g in &lv.galley.glyphs {
                let (gx, i) = lv.place(g, order.as_deref());
                // (Wrapped, the line's other rows draw their own)
                if wrapped && !(start..if last { usize::MAX } else { end }).contains(&lv.bytes[i.min(lv.bytes.len() - 1)]) {
                    continue;
                }
                let color = match runs {
                    None => ct.text,
                    Some((runs, t)) => {
                        let b = lv.bytes[i.min(lv.bytes.len() - 1)];
                        runs.class_at(b, t).map_or(ct.text, |c| ct.class_color(c))
                    }
                };
                let r = g.rect.translate(vec2(x0 + gx - g.rect.min.x, ty));
                p.quad(layer, text_clip, TextureId::FONT, Quad {
                    rect: [r.min.x, r.min.y, r.max.x, r.max.y],
                    uv: [g.atlas[0] as f32, g.atlas[1] as f32, g.atlas[2] as f32, g.atlas[3] as f32],
                    color: if g.color { [1.0, 1.0, 1.0, 1.0] } else { color.0 },
                    kind: if g.color { kind::COLOR_GLYPH } else { kind::GLYPH },
                    ..Default::default()
                });
            }
            // A folded line ends with a box standing for what's hidden
            if ed.folds.is_folded(line) && last {
                let bx = Rect::from_min_size(vec2(x0 + lv.end_x() + m.char_w * 0.5, y + 2.0), vec2(m.char_w * 3.0, m.row_h - 4.0));
                p.rect_stroke(layer, text_clip, bx, ct.fold_marker, 3.0, thin);
                for k in 0..3 {
                    let c = vec2(bx.min.x + m.char_w * (0.5 + k as f32), bx.center().y);
                    p.rect(layer, text_clip, Rect::from_min_max(c - vec2(1.0, 1.0), c + vec2(1.0, 1.0)), ct.fold_marker, 1.0);
                }
            }
            // Squiggles under diagnostics
            for d in squiggles[k].iter().map(|&i| &ed.diagnostics[i]) {
                // (One of no length is on the row a caret there is on: a place where a row starts
                // is on that row. At a wrap, the row before took it as at its end and the row after
                // as at its start, and it wasn't drawn, 2026-12-03)
                let passed = if d.from == d.to { d.from < row_from || (!last && d.from >= row_to) } else { (start > 0 && d.to <= row_from) || (!last && d.from >= row_to) };
                if passed {
                    continue;
                }
                let a = if d.from > row_from { lv.x_of(d.from.ch) } else { row_x };
                let mut b = if d.to <= row_to { lv.x_of(d.to.ch) } else { end_x };
                if b <= a {
                    b = a + m.char_w;
                }
                super::count(super::Count::Squiggles, 1);
                super::super::terminal::wavy_line(p, layer, text_clip, (x0 + a, x0 + b), y + m.row_h - 2.5, thin, ct.severity_color(d.severity));
            }
            // Carets
            if focused {
                let caret = |ch: usize| Rect::from_min_size(vec2(x0 + lv.x_of(ch) - 0.5, y), vec2(thin * 1.5, m.row_h));
                // (A place where a row starts is on that row, unless it's at the end of the row
                // before: `Selection::up`)
                let on_row = |s: &Selection| {
                    let at = s.head;
                    at.line == line && ((at.ch >= start && (last || at.ch < end) && !(s.up && seg > 0 && at.ch == start)) || (s.up && !last && at.ch == end))
                };
                if on_row(&primary) {
                    ime_rect = Some(caret(primary.head.ch));
                }
                for s in near.iter().filter(|s| s.head >= lo && s.head <= hi && on_row(s)) {
                    if blink_on && !(s.head == primary.head && ed.view.preedit.is_some()) {
                        p.rect(layer, text_clip, caret(s.head.ch), ct.caret, 0.0);
                    }
                }
            }
            // The line's tone behind its number (on each of a wrapped line's rows): the number column only, or
            // across the gutter to meet the code when it tints the whole line
            if let Some(tone) = ed.line_tones.get(&line) {
                let whole = ed.tone_area == super::ToneArea::Line;
                super::count(if whole { super::Count::ToneGutter } else { super::Count::ToneNumbers }, 1);
                let width = if whole { m.gutter.width() } else { m.gutter.width() - m.fold_w };
                self.ctx.painter.rect(layer, gutter_clip, Rect::from_min_size(vec2(m.gutter.min.x, y), vec2(width, m.row_h)), ct.line_tone_color(*tone), 0.0);
            }
            // The gutter: the line's number, and a marker where a block folds (on a wrapped line's
            // first row)
            if seg > 0 {
                continue;
            }
            let number = (line + 1).to_string();
            let ng = self.ctx.fonts.layout(&number, m.look.font, fs, None);
            let nx = m.gutter.max.x - m.fold_w - 4.0 - ng.size.x;
            let color = if line == primary.head.line { ct.line_number_active } else { ct.line_number };
            self.ctx.painter.text(layer, gutter_clip, vec2(nx, ty), &ng, color);
            let folded = ed.folds.is_folded(line);
            if folded || ends[k].is_some() {
                let s = (m.fold_w * 0.45).round();
                let c = vec2(m.gutter.max.x - m.fold_w * 0.5 - 2.0, y + m.row_h * 0.5);
                let tri = Rect::from_min_size(c - vec2(s * 0.5, s * 0.5), vec2(s, s));
                // Right: folded; down: open
                self.ctx.painter.triangle_to(layer, gutter_clip, tri, ct.fold_marker, if folded { 0 } else { 1 });
            }
        }
        // What an input method is composing, at the primary caret, underlined (over the text
        // after it, where a press is the caret's place)
        ed.view.preedit_rect = None;
        if let (Some(pre), Some(cr)) = (ed.view.preedit.clone(), ime_rect) {
            let g = self.ctx.fonts.layout(&pre, m.look.font, fs, None);
            let at = vec2(cr.min.x, cr.min.y + ((m.row_h - g.line_height) * 0.5).round());
            let over = Rect::from_min_size(vec2(at.x, cr.min.y), vec2(g.size.x, m.row_h));
            ed.view.preedit_rect = Some(over);
            let p = &mut self.ctx.painter;
            p.rect(layer, text_clip, over, ct.bg, 0.0);
            p.text(layer, text_clip, at, &g, ct.text);
            p.rect(layer, text_clip, Rect::from_min_size(vec2(at.x, cr.max.y - 2.0), vec2(g.size.x, thin)), ct.text, 0.0);
        }
        // The scrollbar, or the minimap with its thumb over the rows in view
        let color = if ed.view.thumb_grab.is_some() { theme.scrollbar_hovered } else { theme.scrollbar };
        if let Some(map) = map {
            let top = bar.min.y + if max_y > 0.0 { ed.view.scroll.y / max_y * thumb_room } else { 0.0 };
            self.draw_minimap(ed, bar, map, max_y, clip);
            self.ctx.painter.rect(layer, clip, Rect::from_min_size(vec2(bar.min.x, top), vec2(bar.width(), thumb_h)), color, 0.0);
        } else if max_y > 0.0 {
            let top = bar.min.y + ed.view.scroll.y / max_y * thumb_room;
            self.ctx.painter.rect(layer, clip, Rect::from_min_size(vec2(bar.min.x + 1.0, top), vec2(bar.width() - 2.0, thumb_h)), color, bar.width() * 0.5);
        }
        if focused {
            // The input method stays on while the caret is scrolled out of view (turning it off
            // would end what's being composed), placed at the text's top meanwhile
            let cr = ime_rect.unwrap_or(Rect::from_min_size(m.text.min, vec2(thin * 1.5, m.row_h)));
            self.ctx.output.ime = Some(ImeOutput { rect: cr });
            if !theme.reduce_motion {
                self.ctx.output.needs_repaint = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The font the theme draws code in (the bundled monospaced font with `mono-font`), as the widget draws in it.
    fn code_font() -> FontId {
        crate::theme::Theme::default().code_font
    }

    /// An editor left on the default font draws in the theme's code font; one given a font keeps it.
    #[test]
    fn an_editor_left_on_the_default_font_uses_the_themes_code_font() {
        let mut fonts = crate::text::Fonts::default();
        let mono = fonts.add_font(include_bytes!("../../../tests/fonts/NotoSansCJK-test.otf")).unwrap();
        let theme = crate::theme::Theme { code_font: mono, ..crate::theme::Theme::dark() };
        let mut ed = CodeEditor::new("let x = 1;");
        assert_eq!(shown_font(&ed, &theme), mono);
        ed.font = mono;
        assert_eq!(shown_font(&ed, &crate::theme::Theme::dark()), mono);
    }
    use crate::harness::Harness;
    use crate::input::Modifiers;
    use super::super::EditorEvent;

    struct App {
        ed: CodeEditor,
        events: Vec<EditorEvent>,
        wanted: Vec<std::ops::Range<usize>>,
        /// Whether the editor is enabled.
        on: bool,
    }

    fn harness<'a>(text: &str) -> Harness<'a, App> {
        let mut ed = CodeEditor::new(text);
        ed.label = "main.rs".into();
        Harness::new_state(
            |ui, a: &mut App| {
                let r = ui.add_enabled(a.on, |ui| ui.code_editor(&mut a.ed));
                a.events.extend(r.events);
                if let Some(w) = r.wants_tokens {
                    a.wanted.push(w);
                }
            },
            App { ed, events: Vec::new(), wanted: Vec::new(), on: true },
        )
    }

    #[test]
    fn ctrl_space_asks_for_completions_and_one_clicked_in_their_popup_is_put_in() {
        let mut h = harness("let x = pri");
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 11))], None, true);
        h.step();
        h.shortcut(Modifiers::COMMAND, Key::Space);
        let Some(&EditorEvent::CompletionAsked { id, at }) = h.state().events.iter().find(|e| matches!(e, EditorEvent::CompletionAsked { .. })) else { panic!("asked") };
        assert_eq!(at, Pos::new(0, 11));
        let items = vec![super::super::Completion { detail: "macro".into(), ..super::super::Completion::new("println") }, super::super::Completion::new("print")];
        assert!(h.state_mut().ed.show_completions(id, items));
        h.step();
        assert!(h.query(Role::ToggleButton, "print").is_some() && h.query(Role::Label, "macro").is_some());
        h.click(Role::ToggleButton, "println").step();
        assert_eq!(h.state().ed.text(), "let x = println");
        assert!(h.query(Role::ToggleButton, "print").is_none(), "closed");
        // Typing goes on in the editor
        h.type_text("!");
        assert_eq!(h.state().ed.text(), "let x = println!");
    }

    /// Completions and signature help show by the caret while the start of its wrapped word
    /// (or line) is scrolled out of view; with the caret out of view too, the list isn't drawn
    /// and Enter and Tab are the editor's (2026-12-03: the popups went once the word's first
    /// row left the view, and the list no one could see still took Enter).
    #[test]
    fn completions_and_signature_help_show_by_the_caret_when_its_word_starts_out_of_view() {
        let word = "w".repeat(600);
        // (Lines after it, so it can be scrolled to the view's top)
        let mut h = harness(&format!("{}{word}{}", "x\n".repeat(40), "\ny".repeat(80)));
        h.state_mut().ed.wrap = true;
        h.click(Role::Code, "main.rs");
        let end = Pos::new(40, word.len());
        h.state_mut().ed.set_selections(vec![Selection::caret(end)], None, true);
        h.steps(2);
        let (caret_row, start_row) = (h.state().ed.row_of_pos(end), h.state().ed.row_of_pos(Pos::new(40, 0)));
        assert!(caret_row > start_row + 1, "the word wraps over several rows");
        let row_h = row_height(&mut h);
        h.state_mut().ed.view.scroll.y = caret_row as f32 * row_h;
        h.step();
        let r = h.state_mut().ed.request_completions();
        let label = format!("{word}s");
        assert!(h.state_mut().ed.show_completions(r.id, vec![super::super::Completion::new(label.clone())]));
        h.state_mut().ed.show_signature("fn wrapped(a: u8)", Some(11..16));
        h.step();
        assert!(h.query(Role::ToggleButton, &label).is_some(), "the list by the caret");
        // (With the caret on the top row there's room for only one of them: the list. Signature
        // help shows once it's closed)
        h.state_mut().ed.close_completions();
        h.step();
        assert!(h.query(Role::Paragraph, "fn wrapped(a: u8)").is_some(), "signature help by the caret");
        let r = h.state_mut().ed.request_completions();
        assert!(h.state_mut().ed.show_completions(r.id, vec![super::super::Completion::new(label.clone())]));
        h.step();
        // The caret out of view too: nothing drawn, and Enter is the editor's
        h.state_mut().ed.view.scroll.y = 0.0;
        h.step();
        assert!(h.query(Role::ToggleButton, &label).is_none());
        h.press(Key::Enter);
        assert!(h.state().ed.text().contains(&format!("{word}\n\n")), "a new line, not the completion");
    }

    /// The text scrolling under a resting pointer closes what was shown about the text that
    /// was there, and asks again about what's there now once the pointer has rested on it
    /// (2026-12-03: it kept describing text scrolled away, the pointer not having moved).
    #[test]
    fn hover_follows_the_text_scrolling_under_a_resting_pointer() {
        let text: String = (0..200).map(|i| format!("line{i}\n")).collect();
        let mut h = harness(&text);
        h.click(Role::Code, "main.rs");
        let at = point_of(&mut h, Pos::new(2, 2));
        h.hover_at(at);
        let delay = h.ctx().theme.tooltip_delay;
        let wait = (delay * 60.0) as usize + 5;
        h.steps(wait);
        let asked = |h: &Harness<App>| h.state().events.iter().filter_map(|e| match e {
            EditorEvent::HoverAsked { id, at } => Some((*id, *at)),
            _ => None,
        }).collect::<Vec<_>>();
        let (id, place) = *asked(&h).last().expect("asked");
        assert_eq!(place.line, 2);
        assert!(h.state_mut().ed.show_hover(id, place, "about line 2"));
        h.step();
        assert!(h.state().ed.hover().is_some());
        // Scrolled ten rows, the pointer still: what was shown goes, and the new line is asked about
        let row_h = row_height(&mut h);
        h.state_mut().ed.view.scroll.y += 10.0 * row_h;
        h.step();
        assert!(h.state().ed.hover().is_none(), "about text scrolled away");
        h.steps(wait);
        let (_, place) = *asked(&h).last().unwrap();
        assert_eq!(place.line, 12, "asked again about the text under it now");
    }

    /// A completion list by a caret near the window's right edge is kept in the window, and one
    /// whose word and caret are scrolled out of view sideways isn't drawn and takes no Enter
    /// (2026-12-03: only up and down were checked, and the list ran past the window).
    #[test]
    fn a_completion_list_is_kept_in_the_window_and_takes_no_keys_scrolled_aside() {
        let line = format!("{}wor", "a ".repeat(300));
        let mut h = harness(&line);
        h.set_size(vec2(800.0, 600.0));
        h.click(Role::Code, "main.rs");
        let end = Pos::new(0, line.len());
        h.state_mut().ed.set_selections(vec![Selection::caret(end)], None, true);
        h.steps(3);
        let r = h.state_mut().ed.request_completions();
        assert!(h.state_mut().ed.show_completions(r.id, vec![super::super::Completion::new("word")]));
        h.step();
        let item = h.get(Role::ToggleButton, "word").rect;
        assert!(item.min.x >= 0.0 && item.max.x <= 800.0, "in the window: {item:?}");
        // Scrolled back to the line's start: the word and the caret are out of view
        h.state_mut().ed.view.scroll.x = 0.0;
        h.step();
        assert!(h.query(Role::ToggleButton, "word").is_none(), "not drawn");
        h.press(Key::Enter);
        assert_eq!(h.state().ed.text(), format!("{line}\n"), "Enter is the editor's");
    }

    /// Completions answered while the word and the caret are scrolled out of view take no
    /// Enter in the frame the answer comes in, before the list could be drawn (2026-12-03: it
    /// was taken as shown until the frame's drawing found it couldn't be).
    #[test]
    fn completions_answered_out_of_view_take_no_enter_before_they_are_drawn() {
        let text: String = std::iter::once("pri".to_string()).chain((0..200).map(|i| format!("line{i}"))).collect::<Vec<_>>().join("\n");
        let mut h = harness(&text);
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, true);
        h.steps(2);
        let r = h.state_mut().ed.request_completions();
        // Scrolled away, then the answer comes
        h.state_mut().ed.view.scroll.y = 100.0 * row_height(&mut h);
        h.step();
        assert!(h.state_mut().ed.show_completions(r.id, vec![super::super::Completion::new("print")]));
        h.press(Key::Enter);
        assert!(h.state().ed.text().starts_with("pri\n\nline0"), "a new line, not the completion: {:?}", &h.state().ed.text()[..12]);
    }

    /// In a short window the completion list is as tall as the room it has, kept in the window
    /// with its documentation, and the chosen item is always among those drawn, so the keys
    /// never choose one no one sees (2026-12-03: it ran off the window's bottom, and Enter took
    /// an item out of sight).
    #[test]
    fn a_completion_list_fits_a_short_window_and_shows_the_one_chosen() {
        let mut h = harness("a\nb\npa\nc\nd");
        h.set_size(vec2(300.0, 160.0));
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(2, 2))], None, true);
        h.steps(2);
        let r = h.state_mut().ed.request_completions();
        let items = (0..30).map(|i| super::super::Completion { documentation: "word ".repeat(200), ..super::super::Completion::new(format!("pa{i:02}")) }).collect();
        assert!(h.state_mut().ed.show_completions(r.id, items));
        h.step();
        let window = Rect::from_min_size(vec2(0.0, 0.0), vec2(300.0, 160.0));
        let inside = |r: Rect| r.min.x >= window.min.x - 0.5 && r.min.y >= window.min.y - 0.5 && r.max.x <= window.max.x + 0.5 && r.max.y <= window.max.y + 0.5;
        for k in 0..25 {
            let chosen = h.state().ed.completions().map(|(l, i)| l[i].label.clone()).unwrap();
            let shown = h.query(Role::ToggleButton, &chosen).unwrap_or_else(|| panic!("{chosen} is drawn ({k} down)"));
            assert!(inside(shown.rect) && !shown.offscreen, "{chosen} in the window: {:?}", shown.rect);
            assert!(h.all(Role::ToggleButton).iter().all(|b| inside(b.rect) || b.offscreen), "every item drawn is in the window");
            h.press(Key::Down);
        }
    }

    /// A completion's long label and detail are cut off at the list's edge: its row ends with "…"
    /// inside the list, nothing past it is drawn or takes the pointer, and a screen reader still
    /// hears the whole label, which is also its tooltip (2026-12-03: a long one ran past the list,
    /// and the window, and a click there chose it).
    #[test]
    fn a_long_completion_is_cut_off_at_the_lists_edge() {
        let mut h = harness("pa");
        h.set_size(vec2(1200.0, 400.0));
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 2))], None, true);
        h.steps(2);
        let label = format!("pa{}", "x".repeat(300));
        let r = h.state_mut().ed.request_completions();
        let item = super::super::Completion { detail: "d".repeat(300), ..super::super::Completion::new(label.clone()) };
        assert!(h.state_mut().ed.show_completions(r.id, vec![item]));
        let out = h.step();
        // Nothing is drawn past the window's right edge (it's drawn only as far as the list)
        for cmd in &out.cmds {
            for q in &out.quads[cmd.quads.start as usize..cmd.quads.end as usize] {
                let seen = Rect::from_min_max(vec2(q.rect[0], q.rect[1]), vec2(q.rect[2], q.rect[3])).intersect(&cmd.clip);
                assert!(!seen.is_positive() || seen.max.x <= 1200.5, "drawn past the window: {seen:?}");
            }
        }
        let node = h.get(Role::ToggleButton, &label);
        assert_eq!(node.label, label, "the whole label for a screen reader");
        assert_eq!(node.description.as_deref(), Some(label.as_str()), "and as its tooltip");
        // The row's button ends inside the list, and past the list a click chooses nothing
        let list = h.state().ed.assist.list_rect.expect("the list is shown");
        assert!(node.rect.max.x <= list.max.x + 0.5, "the label stays inside the list: {:?} in {list:?}", node.rect);
        let beyond = vec2(list.max.x + 100.0, node.rect.center().y);
        assert!(beyond.x < 1200.0, "in the window, past the list");
        h.click_at(beyond);
        h.step();
        assert_eq!(h.state().ed.text(), "pa", "nothing chosen");
    }

    /// An editor scrolled out of a scroll area round it shows no completion list, and its
    /// list takes no Enter, though its own view still has the caret (2026-12-03: only the
    /// editor's own view was checked, and the list came out over the page).
    #[test]
    fn a_completion_list_of_an_editor_scrolled_out_of_its_area_is_neither_drawn_nor_keyed() {
        let mut h = Harness::new_state(
            |ui, ed: &mut CodeEditor| {
                ui.scroll_area("page", 100.0, |ui| {
                    ui.add_space(400.0);
                    let rect = ui.allocate(vec2(300.0, 120.0));
                    let id = ui.make_id("editor");
                    ui.code_editor_at(rect, id, ed);
                });
            },
            {
                let mut ed = CodeEditor::new("pri");
                ed.label = "main.rs".into();
                ed
            },
        );
        h.set_size(vec2(600.0, 400.0));
        h.step();
        let id = h.get(Role::Code, "main.rs").id;
        // (Focused as the app might, without scrolling the page to it)
        h.ctx().request_focus(id);
        h.state_mut().set_selections(vec![Selection::caret(Pos::new(0, 3))], None, false);
        h.step();
        assert!(h.get(Role::Code, "main.rs").offscreen, "the editor is out of the page's view");
        let r = h.state_mut().request_completions();
        assert!(h.state_mut().show_completions(r.id, vec![super::super::Completion::new("print")]));
        h.step();
        assert!(h.query(Role::ToggleButton, "print").is_none(), "not drawn");
        // Nor signature help, nor hover (2026-12-03: they came out over the page)
        h.state_mut().show_signature("fn print(a: u8)", Some(9..14));
        let id = h.state_mut().request_hover(Pos::new(0, 1));
        assert!(h.state_mut().show_hover(id, Pos::new(0, 1), "about pri"));
        h.step();
        assert!(h.query(Role::Paragraph, "fn print(a: u8)").is_none(), "no signature help");
        assert!(h.query(Role::Paragraph, "about pri").is_none(), "no hover");
        h.press(Key::Enter);
        assert_eq!(h.state().text(), "pri\n", "Enter is the editor's");
    }

    /// Signature help never covers the completion list: on the first row, where neither fits
    /// above, the list keeps its place and signature help goes where it doesn't cover it, or
    /// isn't shown (2026-12-03: it was drawn over the list's first item, which Enter took).
    #[test]
    fn signature_help_never_covers_the_completion_list() {
        let mut h = harness("pri");
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, true);
        h.steps(2);
        let r = h.state_mut().ed.request_completions();
        assert!(h.state_mut().ed.show_completions(r.id, vec![super::super::Completion::new("print"), super::super::Completion::new("println")]));
        h.state_mut().ed.show_signature("fn print(a: u8)", Some(9..14));
        h.step();
        let items: Vec<Rect> = h.all(Role::ToggleButton).iter().map(|n| n.rect).collect();
        assert_eq!(items.len(), 2, "the list is shown");
        if let Some(sig) = h.query(Role::Paragraph, "fn print(a: u8)") {
            for item in &items {
                assert!(!sig.rect.intersect(item).is_positive(), "signature {:?} over an item {item:?}", sig.rect);
            }
        }
    }

    /// Hover never covers the completion list: it goes where it doesn't, or isn't shown while
    /// the list is (2026-12-03: it opened under the same row, over the list's items, taking
    /// their clicks).
    #[test]
    fn hover_never_covers_the_completion_list() {
        let mut h = harness("pri");
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, true);
        h.steps(2);
        let r = h.state_mut().ed.request_completions();
        assert!(h.state_mut().ed.show_completions(r.id, vec![super::super::Completion::new("print"), super::super::Completion::new("println")]));
        let id = h.state_mut().ed.request_hover(Pos::new(0, 1));
        assert!(h.state_mut().ed.show_hover(id, Pos::new(0, 1), "about pri"));
        h.step();
        let items: Vec<Rect> = h.all(Role::ToggleButton).iter().map(|n| n.rect).collect();
        assert_eq!(items.len(), 2, "the list is shown");
        if let Some(hover) = h.query(Role::Paragraph, "about pri") {
            for item in &items {
                assert!(!hover.rect.intersect(item).is_positive(), "hover {:?} over an item {item:?}", hover.rect);
            }
        }
    }

    /// A link in hover's help, clicked, is told to the app to open (it did nothing).
    #[test]
    fn a_link_in_hover_is_told_to_the_app() {
        let mut h = harness("print");
        h.click(Role::Code, "main.rs");
        h.steps(2);
        let id = h.state_mut().ed.request_hover(Pos::new(0, 1));
        assert!(h.state_mut().ed.show_hover(id, Pos::new(0, 1), "See [the docs](https://example.com/print)."));
        h.steps(2);
        h.click(Role::Link, "the docs").step();
        assert!(h.state().events.contains(&EditorEvent::LinkClicked(String::from("https://example.com/print"))), "{:?}", h.state().events);
    }

    /// Hover never covers signature help: on the top row both go below it, and hover goes
    /// where signature help isn't, or isn't shown (2026-12-03: it kept off the list only).
    #[test]
    fn hover_never_covers_signature_help() {
        let mut h = harness("f(pri");
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 5))], None, true);
        h.steps(2);
        h.state_mut().ed.show_signature("fn f(a: u8)", Some(5..10));
        let id = h.state_mut().ed.request_hover(Pos::new(0, 3));
        assert!(h.state_mut().ed.show_hover(id, Pos::new(0, 3), "about pri"));
        h.step();
        let sig = h.query(Role::Paragraph, "fn f(a: u8)").expect("signature help shown").rect;
        if let Some(hover) = h.query(Role::Paragraph, "about pri") {
            assert!(!hover.rect.intersect(&sig).is_positive(), "hover {:?} over signature help {sig:?}", hover.rect);
        }
    }

    /// Focus leaving the editor, or the editor drawn disabled, closes its completion list and
    /// drops a request waiting, so an answer coming after opens nothing; a click on its own
    /// list still chooses (2026-12-03: the list stayed over the field focus went to).
    #[test]
    fn completions_close_when_focus_leaves_the_editor() {
        let mut h = Harness::new_state(
            |ui, a: &mut (CodeEditor, String, bool)| {
                ui.add_enabled(a.2, |ui| {
                    let rect = ui.allocate(vec2(300.0, 120.0));
                    let id = ui.make_id("editor");
                    ui.code_editor_at(rect, id, &mut a.0);
                });
                ui.text_edit(&mut a.1, "Other");
            },
            {
                let mut ed = CodeEditor::new("pri");
                ed.label = "main.rs".into();
                (ed, String::new(), true)
            },
        );
        h.click(Role::Code, "main.rs");
        h.state_mut().0.set_selections(vec![Selection::caret(Pos::new(0, 3))], None, true);
        h.step();
        let show = |h: &mut Harness<(CodeEditor, String, bool)>| {
            let r = h.state_mut().0.request_completions();
            assert!(h.state_mut().0.show_completions(r.id, vec![super::super::Completion::new("print")]));
            h.step();
            assert!(h.query(Role::ToggleButton, "print").is_some(), "shown");
        };
        // A click on its own list still chooses
        show(&mut h);
        h.click(Role::ToggleButton, "print");
        assert_eq!(h.state().0.text(), "print");
        h.state_mut().0.set_selections(vec![Selection::caret(Pos::new(0, 5))], None, true);
        // Focus going to another field: signature help goes too (2026-12-03: it stayed)
        show(&mut h);
        h.state_mut().0.show_signature("fn print(a: u8)", Some(9..14));
        h.click(Role::TextInput, "Other");
        assert!(h.query(Role::ToggleButton, "print").is_none(), "closed");
        assert!(h.state().0.completions().is_none());
        assert!(h.state().0.signature().is_none(), "signature help closed");
        // A request waiting as focus leaves: its answer opens nothing
        h.click(Role::Code, "main.rs");
        h.state_mut().0.set_selections(vec![Selection::caret(Pos::new(0, 5))], None, true);
        h.step();
        let r = h.state_mut().0.request_completions();
        h.click(Role::TextInput, "Other");
        assert!(!h.state_mut().0.show_completions(r.id, vec![super::super::Completion::new("print")]));
        // Drawn disabled
        h.click(Role::Code, "main.rs");
        h.state_mut().0.set_selections(vec![Selection::caret(Pos::new(0, 5))], None, true);
        h.step();
        show(&mut h);
        h.state_mut().2 = false;
        h.step();
        assert!(h.query(Role::ToggleButton, "print").is_none(), "closed when disabled");
    }

    /// Hover and signature help by a caret near a narrow, short window's right edge are kept in
    /// the window across, no wider than it, and long ones scroll in the room there is rather
    /// than running past it (2026-12-03: they ran past its right edge and bottom).
    #[test]
    fn hover_and_signature_help_stay_in_a_small_window() {
        let line = format!("{}xy", "a ".repeat(20));
        let mut h = harness(&format!("{line}\n{}", "b\n".repeat(3)));
        h.set_size(vec2(320.0, 150.0));
        h.click(Role::Code, "main.rs");
        let at = Pos::new(0, line.len());
        h.state_mut().ed.set_selections(vec![Selection::caret(at)], None, true);
        h.steps(2);
        let window = Rect::from_min_size(vec2(0.0, 0.0), vec2(320.0, 150.0));
        let inside = |r: Rect| r.min.x >= -0.5 && r.max.x <= window.max.x + 0.5 && r.min.y >= -0.5 && r.max.y <= window.max.y + 0.5;
        let long = "word ".repeat(120);
        h.state_mut().ed.show_signature(format!("fn f({long})"), None);
        h.step();
        let sig = h.all(Role::Paragraph).into_iter().find(|n| n.label.starts_with("fn f(")).expect("signature help shown");
        assert!(sig.rect.min.x >= -0.5 && sig.rect.max.x <= window.max.x + 0.5, "across: {:?}", sig.rect);
        h.state_mut().ed.close_signature();
        // (The pointer resting on the text, as hover needs)
        let code = h.get(Role::Code, "main.rs").rect;
        h.hover_at(vec2(code.max.x - 40.0, code.min.y + 8.0));
        h.steps(2);
        let id = h.state_mut().ed.request_hover(Pos::new(0, line.len() - 1));
        assert!(h.state_mut().ed.show_hover(id, Pos::new(0, line.len() - 1), long.clone()));
        h.step();
        // (Hover help is markdown: a paragraph of its words)
        let hover = h.all(Role::Paragraph).into_iter().find(|n| n.label == long.trim()).expect("hover shown");
        assert!(hover.rect.min.x >= -0.5 && hover.rect.max.x <= window.max.x + 0.5, "across: {:?}", hover.rect);
        // Taller than the room: in a scroll area that is in the window
        let views: Vec<Rect> = h.all(Role::ScrollView).into_iter().map(|n| n.rect).filter(|r| r.intersect(&hover.rect).is_positive()).collect();
        assert!(inside(hover.rect) || views.iter().any(|v| inside(*v)), "down: {:?} in {views:?}", hover.rect);
    }

    #[test]
    fn the_pointer_resting_on_the_text_asks_once_for_a_description_shown_until_a_key() {
        let mut h = harness("fn main() {}");
        h.click(Role::Code, "main.rs");
        let at = point_of(&mut h, Pos::new(0, 4));
        h.hover_at(at);
        let delay = h.ctx().theme.tooltip_delay;
        h.steps((delay * 60.0) as usize + 5);
        let asked: Vec<_> = h.state().events.iter().filter(|e| matches!(e, EditorEvent::HoverAsked { .. })).cloned().collect();
        assert_eq!(asked.len(), 1, "{asked:?}");
        let EditorEvent::HoverAsked { id, at: place } = asked[0] else { unreachable!() };
        assert_eq!(place.line, 0);
        assert!(h.state_mut().ed.show_hover(id, place, "fn main()"));
        h.step();
        let shown = |h: &Harness<'_, _>| h.tree().dump().lines().filter(|l| !l.contains("Code \"main.rs\"")).any(|l| l.contains("fn main()"));
        assert!(shown(&h), "{}", h.tree().dump());
        assert_eq!(h.get(Role::Code, "main.rs").description.as_deref(), Some("fn main()"));
        h.press(Key::End);
        assert!(!shown(&h), "closed by a key");
        // Markdown, as language servers write it: its code shown, never its fences
        let again = point_of(&mut h, Pos::new(0, 5));
        h.hover_at(again);
        h.steps((delay * 60.0) as usize + 5);
        let asked: Vec<_> = h.state().events.iter().filter_map(|e| match e { EditorEvent::HoverAsked { id, at } => Some((*id, *at)), _ => None }).collect();
        let (id, place) = *asked.last().unwrap();
        assert!(h.state_mut().ed.show_hover(id, place, "```rust\nfn main()\n```\n\nThe **start**."));
        h.step();
        let shown = h.tree().dump();
        assert!(shown.contains("fn main()") && shown.contains("start") && !shown.contains("```") && !shown.contains("**"), "{shown}");
        h.press(Key::End);
        // Signature help above the line, closed with Escape
        h.state_mut().ed.show_signature("fn open(path: &str)", Some(8..18));
        h.step();
        assert_eq!(h.get(Role::Code, "main.rs").description.as_deref(), Some("fn open(path: &str)"));
        h.press(Key::Escape);
        assert!(h.state().ed.signature().is_none());
    }

    /// An editor 300 points wide wrapping its lines.
    fn wrapped<'a>(text: &str) -> Harness<'a, CodeEditor> {
        let mut ed = CodeEditor::new(text);
        ed.label = "main.rs".into();
        ed.wrap = true;
        let mut h = Harness::new_state(
            |ui, ed: &mut CodeEditor| {
                let rect = ui.allocate(vec2(300.0, 200.0));
                let id = ui.make_id("editor");
                ui.code_editor_at(rect, id, ed);
            },
            ed,
        );
        h.step();
        h
    }

    /// A tab wider than a wrapped row is drawn only as wide as the row: the caret after a tab
    /// at a row's start, alone, or at its end is never further across than the caret at the end
    /// of a full row, and a click there finds the place after it (2026-12-03: a tab took its
    /// whole width, and with wrapping nothing scrolls across to the caret past the edge).
    #[test]
    fn a_tab_wider_than_a_wrapped_row_keeps_the_caret_in_view() {
        let caret_after = |text: &str, at: usize, tab: usize| {
            let mut h = wrapped(text);
            h.state_mut().tab_width = tab;
            h.click(Role::Code, "main.rs");
            h.state_mut().set_selections(vec![Selection::caret(Pos::new(0, at))], None, true);
            let caret = h.step().ime.expect("the caret's place").rect;
            (h, caret)
        };
        let (h, _) = caret_after("x", 1, 4);
        let cols = h.state().wrapping.as_ref().unwrap().cols;
        let full = "M".repeat(cols);
        let (_, edge) = caret_after(&full, cols, 4);
        for (text, at) in [("\t", 1), ("\tab\t", 4), ("ab\t", 3)] {
            let (mut h, caret) = caret_after(text, at, 64);
            // (Each row's text starts on a whole pixel, as the painter places text, so two rows' ends are up to a pixel
            // apart: the caret is drawn with its row's text)
            assert!(caret.max.x <= edge.max.x + 1.0, "{text:?}: caret at {caret:?}, a full row's end at {edge:?}");
            assert_eq!(h.state().view.scroll.x, 0.0, "nothing scrolls across");
            // A click by the caret finds the place after the tab
            h.click_at(vec2(caret.min.x + 0.5, caret.center().y));
            assert_eq!(h.state().primary_selection().head, Pos::new(0, at), "{text:?}");
        }
    }

    /// The frame wrapping is turned on draws and takes clicks with the tab width it wraps with
    /// (2026-12-03: its drawing and clicks counted tabs as before, for one frame, and a click
    /// then found the wrong place).
    #[test]
    fn the_frame_wrapping_starts_takes_clicks_as_it_draws() {
        // Where the place after a wide tab is, wrapped
        let mut h = wrapped("\t");
        h.state_mut().tab_width = 64;
        h.click(Role::Code, "main.rs");
        h.state_mut().set_selections(vec![Selection::caret(Pos::new(0, 1))], None, true);
        let after_tab = h.step().ime.expect("the caret's place").rect;
        // Not wrapped, then wrapped in the frame a click comes in
        let mut h = wrapped("\t");
        h.state_mut().tab_width = 64;
        h.state_mut().wrap = false;
        h.click(Role::Code, "main.rs");
        h.step();
        // (Just short of the end of the tab, where the caret after it goes)
        let at = vec2(after_tab.min.x - 3.0, after_tab.center().y);
        h.hover_at(at);
        h.state_mut().wrap = true;
        // (The press in the very frame wrapping starts)
        h.run(crate::input::UiInput { pointer: Some(at), primary: crate::input::ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
        h.run(crate::input::UiInput { pointer: Some(at), primary: crate::input::ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
        assert_eq!(h.state().primary_selection().head, Pos::new(0, 1));
    }

    /// A diagnostic of no length where a wrapped line breaks is drawn on the row a caret there
    /// is on, once (2026-12-03: the row before passed it over as at its end, the row after as at
    /// its start, and it wasn't drawn at all). One across the break is drawn on both rows.
    #[test]
    fn a_diagnostic_of_no_length_at_a_wrap_is_drawn_on_the_row_it_starts() {
        use super::super::{Count, Diagnostic, Severity, take_count};
        let mut h = wrapped(WORDS);
        let b = h.state().wrapping.as_ref().unwrap().starts(0)[0];
        let at = Pos::new(0, b);
        let diag = |from: Pos, to: Pos| Diagnostic { from, to, severity: Severity::Error, message: "here".into() };
        h.state_mut().set_diagnostics(vec![diag(at, at)]);
        take_count(Count::Squiggles);
        h.step();
        assert_eq!(take_count(Count::Squiggles), 1, "drawn once");
        h.state_mut().set_diagnostics(vec![diag(Pos::new(0, b - 2), Pos::new(0, b + 2))]);
        take_count(Count::Squiggles);
        h.step();
        assert_eq!(take_count(Count::Squiggles), 2, "across the break: on both rows");
    }

    /// Wrapped, letters wider than the column `M` sets are placed column by column as wrapping
    /// counts them: a row that fits the columns fits the view, its caret in view and a click
    /// finding each place (2026-12-03: drawn at their own widths, a row of wide letters ran past
    /// the view, and with wrapping nothing scrolls across).
    #[test]
    fn wrapped_rows_of_wide_letters_stay_in_view() {
        let caret_after = |text: &str, at: usize| {
            let mut h = wrapped(text);
            h.click(Role::Code, "main.rs");
            h.state_mut().set_selections(vec![Selection::caret(Pos::new(0, at))], None, true);
            let caret = h.step().ime.expect("the caret's place").rect;
            (h, caret)
        };
        let (h, _) = caret_after("x", 1);
        let cols = h.state().wrapping.as_ref().unwrap().cols;
        let full = "M".repeat(cols);
        let (_, edge) = caret_after(&full, cols);
        let wide = "\u{428}".repeat(cols);
        let (mut h, caret) = caret_after(&wide, wide.len());
        assert!(h.state().wrapping.as_ref().unwrap().starts(0).is_empty(), "one row");
        assert!(caret.max.x <= edge.max.x + 0.5, "caret at {caret:?}, a full row's end at {edge:?}");
        // A click on a letter's left half finds the place before it
        let before_last = wide.len() - 2;
        h.state_mut().set_selections(vec![Selection::caret(Pos::new(0, before_last))], None, true);
        let at = h.step().ime.unwrap().rect;
        h.click_at(vec2(at.min.x + 2.0, at.center().y));
        assert_eq!(h.state().primary_selection().head, Pos::new(0, before_last));
    }

    const WORDS: &str = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma";

    #[test]
    fn a_wrapped_line_takes_a_row_for_each_part_and_never_scrolls_across() {
        let mut h = wrapped(&format!("{WORDS}\nshort"));
        let rows = h.state().row_count();
        assert!(rows > 3, "{rows} rows");
        let starts = h.state().wrapping.as_ref().unwrap().starts(0).to_vec();
        assert_eq!(starts, super::super::wrap_breaks(WORDS, 4, h.state().wrapping.as_ref().unwrap().cols));
        // Each row after the first starts with a word
        assert!(starts.iter().all(|&b| WORDS.as_bytes()[b - 1] == b' ' && WORDS.as_bytes()[b] != b' '));
        assert_eq!(h.state().row_line(rows - 1), (1, 0));
        // The caret at the line's end is on its last row, and nothing scrolls across to it
        h.state_mut().set_selections(vec![Selection::caret(Pos::new(0, WORDS.len()))], None, true);
        h.steps(2);
        assert_eq!(h.state().view.scroll.x, 0.0);
        assert_eq!(h.state().row_of_pos(Pos::new(0, WORDS.len())), rows - 2);
        // Typed into, it breaks again; unwrapped, a line is a row
        h.state_mut().apply_edit(vec![Change::insert(Pos::new(1, 5), format!(" {WORDS}"))], Vec::new(), 0.0);
        h.step();
        assert!(h.state().row_count() > rows + 2);
        h.state_mut().wrap = false;
        h.step();
        assert_eq!(h.state().row_count(), 2);
    }

    #[test]
    fn up_and_down_move_by_rows_keeping_the_column_in_the_row_and_a_click_finds_its_row() {
        let mut h = wrapped(WORDS);
        let starts = h.state().wrapping.as_ref().unwrap().starts(0).to_vec();
        h.click(Role::Code, "main.rs");
        h.state_mut().set_selections(vec![Selection::caret(Pos::new(0, 2))], None, true);
        h.step();
        h.press(Key::Down);
        assert_eq!(h.state().primary_selection().head, Pos::new(0, starts[0] + 2), "two columns into the second row");
        h.press(Key::Down);
        assert_eq!(h.state().primary_selection().head, Pos::new(0, starts[1] + 2));
        h.press(Key::Up).press(Key::Up);
        assert_eq!(h.state().primary_selection().head, Pos::new(0, 2));
        // A click at the start of the second row
        let n = h.get(Role::Code, "main.rs");
        let fs = h.ctx().theme.text_size;
        let row_h = ((h.ctx().fonts.line_height(code_font(), fs) * h.ctx().pixels_per_point()).round() / h.ctx().pixels_per_point()).max(1.0);
        let char_w = h.ctx().fonts.measure("M", code_font(), fs).x;
        let text_x = n.rect.min.x + 2.0 * char_w + (row_h * 0.8).round() + 12.0 + 6.0;
        h.click_at(vec2(text_x + 1.0, n.rect.min.y + row_h * 1.5));
        assert_eq!(h.state().primary_selection().head, Pos::new(0, starts[0]));
        // Past the end of the first row, the caret is at its end, on it: where the second row
        // starts, on the first (2026-12-03: it was before the row's last character)
        h.click_at(vec2(n.rect.max.x - 20.0, n.rect.min.y + row_h * 0.5));
        let s = h.state().primary_selection();
        assert_eq!((s.head, s.up), (Pos::new(0, starts[0]), true));
        assert_eq!(h.state().head_row(&s), 0);
        // A drag from the first row's start to past its end selects all of it
        let start = vec2(text_x + 1.0, n.rect.min.y + row_h * 0.5);
        h.drag_at(start, vec2(n.rect.max.x - 20.0, n.rect.min.y + row_h * 0.5), 8);
        let s = h.state().primary_selection();
        assert_eq!((s.from(), s.to()), (Pos::new(0, 0), Pos::new(0, starts[0])), "the row's last character selected");
        // Down from the row's end goes to the next row
        h.click_at(vec2(n.rect.max.x - 20.0, n.rect.min.y + row_h * 0.5));
        h.press(Key::Down);
        let s = h.state().primary_selection();
        assert_eq!(h.state().head_row(&s), 1, "{s:?}");
        // A column drag (Alt+Shift) along the first row to past its end selects that row
        // only, to its end (2026-12-03: the end read as the second row's start, and both rows
        // were selected)
        h.click_at(start);
        h.hold(Modifiers { alt: true, shift: true, ..Default::default() });
        h.drag_at(start, vec2(n.rect.max.x - 20.0, n.rect.min.y + row_h * 0.5), 8);
        h.hold(Modifiers::NONE);
        let sels = h.state().selections().to_vec();
        assert_eq!(sels.iter().map(|s| (s.from(), s.to())).collect::<Vec<_>>(), vec![(Pos::new(0, 0), Pos::new(0, starts[0]))], "{sels:?}");
    }

    /// Focused; a click on a field drawn after it, then a screen reader focusing it again,
    /// before it was drawn without focus (2026-12-03): focus arriving didn't start the caret's
    /// blink afresh.
    #[test]
    fn focus_leaving_and_coming_back_between_draws_starts_the_blink() {
        use crate::access::{AccessAction, AccessRequest};
        use crate::input::{ButtonState, InputEvent, UiInput};
        let mut ed = CodeEditor::new("fn main() {}");
        ed.label = "main.rs".into();
        let mut h = Harness::new_state(
            |ui, s: &mut (CodeEditor, String)| {
                let rect = ui.allocate(crate::geom::vec2(300.0, 100.0));
                let id = ui.make_id("editor");
                ui.code_editor_at(rect, id, &mut s.0);
                ui.text_edit(&mut s.1, "B");
            },
            (ed, String::new()),
        );
        let editor = h.get(Role::Code, "main.rs").id;
        h.click(Role::Code, "main.rs");
        h.steps(3);
        let b = h.get(Role::TextInput, "B").rect.center();
        h.run(UiInput { pointer: Some(b), primary: ButtonState { down: false, pressed: true, released: true }, ..Default::default() });
        h.run(UiInput { events: vec![InputEvent::Access(AccessRequest { target: editor, action: AccessAction::Focus })], ..Default::default() });
        assert_eq!(h.focused().map(|n| n.id), Some(editor));
        let now = h.ctx().input().time;
        assert_eq!(h.state().0.view.blink_start, now, "the blink starts as focus arrives");
    }

    #[test]
    fn typing_into_the_focused_editor_and_reading_it_back() {
        let mut h = harness("fn main() {\n}");
        h.click(Role::Code, "main.rs");
        assert_eq!(h.focused().map(|n| n.role), Some(Role::Code));
        h.shortcut(Modifiers::COMMAND, Key::Home);
        h.press(Key::End);
        h.press(Key::Enter);
        h.type_text("let x = 1;");
        assert_eq!(h.state().ed.text(), "fn main() {\n    let x = 1;\n}");
        let n = h.get(Role::Code, "main.rs");
        assert_eq!(n.value.as_deref(), Some("    let x = 1;"), "the caret's line");
        assert_eq!(n.text_selection, Some((14, 14)));
        assert_eq!(n.position, Some((2, 3)));
        assert!(h.state().events.iter().any(|e| matches!(e, EditorEvent::Changed { .. })));
        h.shortcut(Modifiers::COMMAND, Key::Z);
        assert_eq!(h.state().ed.text(), "fn main() {\n    let x = \n}", "a word typed is a step, as are the spaces between");
        h.shortcut(Modifiers::COMMAND, Key::S);
        assert!(h.state().events.contains(&EditorEvent::Save));
    }

    #[test]
    fn tab_indents_and_ctrl_m_lets_it_move_focus() {
        let mut h = Harness::new_state(
            |ui, s: &mut (CodeEditor, u32)| {
                ui.code_editor_at(Rect::from_min_size(vec2(0.0, 0.0), vec2(400.0, 300.0)), Id::new("ed"), &mut s.0);
                ui.add_space(320.0);
                if ui.button("After").clicked() {
                    s.1 += 1;
                }
            },
            (CodeEditor::new("x"), 0),
        );
        h.click(Role::Code, "Code");
        h.press(Key::Home);
        h.press(Key::Tab);
        assert_eq!(h.state().0.text(), "    x");
        assert_eq!(h.focused().map(|n| n.role), Some(Role::Code), "Tab stayed");
        h.shortcut(Modifiers::COMMAND, Key::M);
        h.press(Key::Tab);
        assert_eq!(h.focused().map(|n| n.label), Some("After".into()));
        assert_eq!(h.state().0.text(), "    x");
    }

    #[test]
    fn ctrl_click_adds_carets_and_typing_goes_to_each() {
        let mut h = harness("aaa\nbbb\nccc");
        let n = h.get(Role::Code, "main.rs");
        h.click(Role::Code, "main.rs");
        // Where each line is: the rows from the top of the text, in the middle of the rect's width
        let row_h = {
            let fs = h.ctx().theme.text_size;
            h.ctx().fonts.line_height(code_font(), fs).round()
        };
        let x = n.rect.max.x - 40.0;
        h.click_at(vec2(x, n.rect.min.y + row_h * 0.5));
        h.hold(Modifiers::COMMAND).click_at(vec2(x, n.rect.min.y + row_h * 2.5));
        h.hold(Modifiers::NONE);
        assert_eq!(h.state().ed.selections().len(), 2);
        h.type_text("!");
        assert_eq!(h.state().ed.text(), "aaa!\nbbb\nccc!");
        // Copy with no selection copies the carets' whole lines
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("aaa!\nccc!\n"));
        h.press(Key::Escape);
        assert_eq!(h.state().ed.selections().len(), 1);
    }

    #[test]
    fn alt_shift_down_adds_a_caret_below_and_a_paste_puts_a_line_at_each() {
        let mut h = harness("a\nb\nc");
        h.click(Role::Code, "main.rs");
        h.shortcut(Modifiers::COMMAND, Key::Home);
        h.events(vec![InputEvent::Key(Key::Down)], Modifiers { alt: true, shift: true, ..Default::default() });
        h.events(vec![InputEvent::Key(Key::Down)], Modifiers { alt: true, shift: true, ..Default::default() });
        assert_eq!(h.state().ed.selections().len(), 3);
        h.paste("1\n2\n3");
        assert_eq!(h.state().ed.text(), "1a\n2b\n3c");
    }

    fn row_height(h: &mut Harness<'_, App>) -> f32 {
        let fs = h.ctx().theme.text_size;
        h.ctx().fonts.line_height(code_font(), fs).round()
    }

    #[test]
    fn typing_with_the_button_held_types_where_the_caret_is() {
        let mut h = harness("xyz\nq");
        h.click(Role::Code, "main.rs");
        let n = h.get(Role::Code, "main.rs");
        let row_h = row_height(&mut h);
        // Past the end of the first line, held still
        let p = vec2(n.rect.max.x - 40.0, n.rect.min.y + row_h * 0.5);
        h.drag_hold(p, p);
        h.type_text("\nab");
        h.release_at(p);
        assert_eq!(h.state().ed.text(), "xyz\nab\nq");
    }

    #[test]
    fn keys_pressed_during_a_drag_are_not_undone_by_the_held_button() {
        let mut h = harness("aaa\nbbb\nccc");
        h.click(Role::Code, "main.rs");
        let n = h.get(Role::Code, "main.rs");
        let row_h = row_height(&mut h);
        let x = n.rect.max.x - 40.0;
        let (line0, line2) = (vec2(x, n.rect.min.y + row_h * 0.5), vec2(x, n.rect.min.y + row_h * 2.5));
        // Typing over what was dragged over
        h.drag_hold(line0, line2);
        h.type_text("ab");
        h.release_at(line2);
        assert_eq!(h.state().ed.text(), "aaaab");
        // Carets kept beside the one pressed with Ctrl each type where they are
        let mut h = harness("aaa\nbbb\nccc");
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 0))], None, false);
        // (Long enough after the click not to make a double click)
        h.steps(40);
        h.hold(Modifiers::COMMAND).drag_hold(line2, line2);
        h.hold(Modifiers::NONE);
        h.type_text("xy");
        h.release_at(line2);
        assert_eq!(h.state().ed.text(), "xyaaa\nbbb\ncccxy");
        // Ctrl+A with the button held, and the pointer moving on after it
        let mut h = harness("aaa\nbbb\nccc");
        h.click(Role::Code, "main.rs");
        h.drag_hold(line0, line0);
        h.shortcut(Modifiers::COMMAND, Key::A);
        h.steps(2);
        h.release_at(line2);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("aaa\nbbb\nccc"));
        // The app selecting with the button held still (a match found, say) isn't undone
        let mut h = harness("aaa\nbbb\nccc");
        h.click(Role::Code, "main.rs");
        h.steps(40);
        h.drag_hold(line0, line0);
        let found = Selection::range(Pos::new(1, 0), Pos::new(1, 3));
        h.state_mut().ed.set_selections(vec![found], None, false);
        h.steps(2);
        assert_eq!(h.state().ed.selections(), &[found]);
        h.release_at(line0);
    }

    #[test]
    fn a_press_after_a_drag_that_ended_unseen_starts_afresh() {
        let mut ed = CodeEditor::new(&"line of text\n".repeat(20));
        ed.label = "main.rs".into();
        let mut h = Harness::new_state(
            |ui, (e, open): &mut (CodeEditor, bool)| {
                ui.code_editor(e);
                if *open {
                    ui.dialog(open, "Saving", |ui| {
                        ui.label("...");
                    });
                }
            },
            (ed, false),
        );
        h.click(Role::Code, "main.rs");
        let n = h.get(Role::Code, "main.rs");
        let fs = h.ctx().theme.text_size;
        let row_h = h.ctx().fonts.line_height(code_font(), fs).round();
        // A drag from line 0 to line 2, let go of over a modal dialog the app opened meanwhile
        let a = vec2(n.rect.max.x - 60.0, n.rect.min.y + row_h * 0.5);
        h.drag_hold(a, a + vec2(0.0, row_h * 2.0));
        h.state_mut().1 = true;
        h.step();
        h.release_at(a);
        h.state_mut().1 = false;
        h.step();
        h.state_mut().0.set_selections(vec![Selection::default()], None, false);
        // A press in the gutter (on a line with nothing to fold), held
        let g = vec2(n.rect.min.x + 3.0, n.rect.min.y + row_h * 10.5);
        h.drag_hold(g, g);
        assert_eq!(h.state().0.selections(), &[Selection::default()]);
        h.release_at(g);
    }

    /// A drag along a long line, quick (let go in the frame after the press, where the pointer
    /// moved) or not: what it selected, and the selection a click where it was pressed leaves.
    fn drag_then_click(quick: bool) -> (Vec<Selection>, Vec<Selection>) {
        use crate::input::{ButtonState, UiInput};
        let mut h = harness(&"x".repeat(200));
        h.click(Role::Code, "main.rs");
        h.steps(40);
        let n = h.get(Role::Code, "main.rs");
        let row_h = row_height(&mut h);
        let p = vec2(n.rect.max.x - 200.0, n.rect.min.y + row_h * 0.5);
        let q = p - vec2(150.0, 0.0);
        if quick {
            h.run(UiInput { pointer: Some(p), primary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
            h.run(UiInput { pointer: Some(q), primary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
            h.step();
        } else {
            h.drag_at(p, q, 3);
        }
        let dragged = h.state().ed.selections().to_vec();
        h.click_at(p);
        (dragged, h.state().ed.selections().to_vec())
    }

    /// The pointer can move in the frame the button is let go, with no held frame since the
    /// press: that drag selects what one with held frames selects.
    #[test]
    fn a_drag_let_go_in_the_frame_after_its_press_selects() {
        let (slow, _) = drag_then_click(false);
        assert!(!slow[0].is_empty(), "{slow:?}");
        assert_eq!(drag_then_click(true).0, slow);
    }

    /// A drag isn't a click: the press after it isn't a double click's second.
    #[test]
    fn the_press_after_a_drag_is_no_double_click() {
        for quick in [false, true] {
            let (_, after) = drag_then_click(quick);
            assert!(after[0].is_empty(), "quick {quick}: a caret, not the word: {after:?}");
        }
    }

    /// Marks of what a search found are kept in order, the first given scrolled into view, and
    /// go with Escape, an edit, the app clearing them, or new text.
    #[test]
    fn marks_show_the_first_given_and_go_with_escape_or_an_edit() {
        let text = (0..400).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        let mut h = harness(&text);
        h.click(Role::Code, "main.rs");
        let mark = |line: usize| (Pos::new(line, 0), Pos::new(line, 4));
        h.state_mut().ed.set_marks(vec![mark(300), mark(5), (Pos::new(7, 2), Pos::new(7, 2))]);
        h.step();
        assert_eq!(h.state().ed.marks(), &[mark(5), mark(300)], "in order, the empty one left out");
        let (row_h, view_h) = (row_height(&mut h), h.get(Role::Code, "main.rs").rect.height());
        let scroll = h.state().ed.view.scroll.y;
        assert!(scroll <= 300.0 * row_h && 301.0 * row_h <= scroll + view_h, "line 300 in view: scrolled {scroll}");
        h.press(Key::Escape);
        assert!(h.state().ed.marks().is_empty(), "Escape clears them");
        h.state_mut().ed.set_marks(vec![mark(300)]);
        h.step();
        h.type_text("x");
        assert!(h.state().ed.marks().is_empty(), "an edit clears them");
        h.state_mut().ed.set_marks(vec![mark(2)]);
        h.state_mut().ed.clear_marks();
        assert!(h.state().ed.marks().is_empty());
        h.state_mut().ed.set_marks(vec![mark(2)]);
        h.state_mut().ed.set_text("other");
        assert!(h.state().ed.marks().is_empty(), "new text has none");
    }

    /// The scrollbar's thumb let go in the frame after its press, where the pointer moved,
    /// scrolls there.
    #[test]
    fn a_thumb_let_go_in_the_frame_after_its_press_scrolls() {
        use crate::input::{ButtonState, UiInput};
        let mut h = harness(&"line\n".repeat(400));
        h.step();
        let n = h.get(Role::Code, "main.rs");
        let bar_w = h.ctx().theme.scrollbar_width;
        // (The bar is right of the text the node gives)
        let p = vec2(n.rect.max.x + bar_w * 0.5, n.rect.min.y + 5.0);
        h.run(UiInput { pointer: Some(p), primary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
        h.run(UiInput { pointer: Some(p + vec2(0.0, 60.0)), primary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
        h.step();
        assert!(h.state().ed.view.scroll.y > 0.0, "{}", h.state().ed.view.scroll.y);
    }

    /// An editor with a minimap at `size`, its text `lines` lines of code, drawn once.
    fn minimap_harness<'a>(lines: usize, size: Vec2) -> Harness<'a, App> {
        let text = (0..lines).map(|i| format!("let value_{i} = {i};")).collect::<Vec<_>>().join("\n");
        let mut h = harness(&text);
        h.state_mut().ed.minimap = true;
        h.set_size(size);
        h.step();
        h
    }

    /// The minimap stands in the scrollbar's place: a click low on it scrolls the text there, and its thumb dragged
    /// down scrolls the text down with it.
    #[test]
    fn a_minimap_clicked_or_its_thumb_dragged_scrolls_the_text() {
        use crate::input::{ButtonState, UiInput};
        let mut h = minimap_harness(2000, vec2(800.0, 400.0));
        let n = h.get(Role::Code, "main.rs");
        let editor_right = 800.0;
        assert!(editor_right - n.rect.max.x > h.ctx().theme.scrollbar_width * 4.0, "the text leaves room for the map");
        let map_x = (n.rect.max.x + editor_right) * 0.5;
        let at = |p: Vec2| UiInput { pointer: Some(p), ..Default::default() };
        let press = ButtonState { down: true, pressed: true, released: false };
        let held = ButtonState { down: true, pressed: false, released: false };
        let up = ButtonState { down: false, pressed: false, released: true };
        // The thumb, at the top, dragged down
        let p = vec2(map_x, n.rect.min.y + 2.0);
        h.run(at(p));
        h.run(UiInput { primary: press, ..at(p) });
        h.run(UiInput { primary: held, ..at(p + vec2(0.0, 100.0)) });
        h.run(UiInput { primary: up, ..at(p + vec2(0.0, 100.0)) });
        h.step();
        let dragged = h.state().ed.view.scroll.y;
        assert!(dragged > 0.0, "dragged: {dragged}");
        // A click near the bottom goes near the end
        let p = vec2(map_x, n.rect.max.y - 2.0);
        h.run(at(p));
        h.run(UiInput { primary: press, ..at(p) });
        h.run(UiInput { primary: up, ..at(p) });
        h.step();
        let clicked = h.state().ed.view.scroll.y;
        assert!(clicked > dragged * 2.0, "clicked {clicked}, dragged {dragged}");
        // The wheel over it scrolls the text too
        h.state_mut().ed.view.scroll.y = 0.0;
        h.step();
        h.run(UiInput { pointer: Some(vec2(map_x, n.rect.center().y)), wheel: vec2(0.0, -120.0), ..Default::default() });
        assert!(h.state().ed.view.scroll.y > 0.0);
    }

    /// The minimap goes through only the rows it has room for, however long the text, and an editor too narrow for
    /// one shows the scrollbar and draws none.
    #[test]
    fn a_minimap_draws_only_the_rows_it_shows_and_none_when_too_narrow() {
        let _ = take_count(Count::MinimapRows);
        let mut h = minimap_harness(50_000, vec2(800.0, 400.0));
        let _ = take_count(Count::MinimapRows);
        h.state_mut().ed.view.scroll.y = 1_000_000.0;
        h.step();
        let drawn = take_count(Count::MinimapRows);
        assert!(drawn > 0 && drawn as f32 <= 400.0 / MINIMAP_ROW + 2.0, "{drawn} rows drawn");
        let mut narrow = minimap_harness(500, vec2(300.0, 400.0));
        let _ = take_count(Count::MinimapRows);
        narrow.step();
        assert_eq!(take_count(Count::MinimapRows), 0);
    }

    #[test]
    fn a_right_button_drag_after_a_drag_that_ended_unseen_selects_nothing() {
        use crate::input::{ButtonState, UiInput};
        let text = (0..30).map(|i| format!("line number {i} with some words")).collect::<Vec<_>>().join("\n");
        let mut ed = CodeEditor::new(&text);
        ed.label = "main.rs".into();
        let mut h = Harness::new_state(
            |ui, (e, shown): &mut (CodeEditor, bool)| {
                if *shown {
                    ui.code_editor(e);
                }
            },
            (ed, true),
        );
        h.set_size(vec2(500.0, 300.0));
        h.step();
        let at = |p: Vec2| UiInput { pointer: Some(p), ..Default::default() };
        let press = ButtonState { down: true, pressed: true, released: false };
        let held = ButtonState { down: true, pressed: false, released: false };
        let up = ButtonState { down: false, pressed: false, released: true };
        // Pressed in the text, let go of while the editor wasn't drawn
        let a = vec2(120.0, 20.0);
        h.run(at(a));
        h.run(UiInput { primary: press, ..at(a) });
        h.state_mut().1 = false;
        h.run(UiInput { primary: up, ..at(a) });
        h.state_mut().1 = true;
        h.step();
        let before = h.state().0.selections().to_vec();
        // Then the right button pressed further on and moved on, held
        let b = vec2(150.0, 100.0);
        h.run(at(b));
        h.run(UiInput { secondary: press, ..at(b) });
        h.run(UiInput { secondary: held, ..at(vec2(300.0, 160.0)) });
        assert_eq!(h.state().0.selections(), before.as_slice());
        h.run(UiInput { secondary: up, ..at(vec2(300.0, 160.0)) });
        assert_eq!(h.state().0.selections(), before.as_slice());
    }

    /// A thumb drag let go of while the editor wasn't drawn is over: a secondary drag on the
    /// bar after it scrolls nothing.
    #[test]
    fn a_secondary_drag_on_the_bar_after_a_thumb_drag_that_ended_unseen_scrolls_nothing() {
        use crate::input::{ButtonState, UiInput};
        let mut ed = CodeEditor::new(&"line\n".repeat(400));
        ed.label = "main.rs".into();
        let mut h = Harness::new_state(
            |ui, (e, shown): &mut (CodeEditor, bool)| {
                if *shown {
                    ui.code_editor(e);
                }
            },
            (ed, true),
        );
        h.step();
        let n = h.get(Role::Code, "main.rs");
        let bar_w = h.ctx().theme.scrollbar_width;
        let p = vec2(n.rect.max.x + bar_w * 0.5, n.rect.min.y + 5.0);
        let at = |p: Vec2| UiInput { pointer: Some(p), ..Default::default() };
        let press = ButtonState { down: true, pressed: true, released: false };
        let held = ButtonState { down: true, pressed: false, released: false };
        let up = ButtonState { down: false, pressed: false, released: true };
        // The thumb pressed, then let go of while the editor wasn't drawn
        h.run(at(p));
        h.run(UiInput { primary: press, ..at(p) });
        h.state_mut().1 = false;
        h.run(UiInput { primary: up, ..at(p) });
        h.state_mut().1 = true;
        h.step();
        assert_eq!(h.state().0.view.scroll.y, 0.0);
        // Then the bar dragged with the secondary button
        h.run(UiInput { secondary: press, ..at(p) });
        h.run(UiInput { secondary: held, ..at(p + vec2(0.0, 80.0)) });
        h.run(UiInput { secondary: up, ..at(p + vec2(0.0, 80.0)) });
        h.step();
        assert_eq!(h.state().0.view.scroll.y, 0.0, "not scrolled");
    }

    #[test]
    fn a_press_after_the_clock_went_back_is_not_a_double_click() {
        let mut h = harness("hello world");
        h.click(Role::Code, "main.rs");
        h.steps(40);
        let n = h.get(Role::Code, "main.rs");
        let row_h = row_height(&mut h);
        let p = vec2(n.rect.max.x - 40.0, n.rect.min.y + row_h * 0.5);
        h.click_at(p);
        // The last press as if 10 s later than the clock now reads
        h.state_mut().ed.view.clicks.0 += 10.0;
        h.click_at(p);
        assert_eq!(h.state().ed.selections(), &[Selection::caret(Pos::new(0, 11))], "a caret, not the word");
    }

    #[test]
    fn a_right_click_between_two_clicks_makes_them_no_double_click() {
        // (2026-12-03 review: left, right, left selected the word, as it did on a button)
        let mut h = harness("hello world");
        h.click(Role::Code, "main.rs");
        h.steps(40);
        let n = h.get(Role::Code, "main.rs");
        let row_h = row_height(&mut h);
        let p = vec2(n.rect.max.x - 40.0, n.rect.min.y + row_h * 0.5);
        h.click_at(p);
        h.right_click(Role::Code, "main.rs");
        h.click_at(p);
        assert_eq!(h.state().ed.selections(), &[Selection::caret(Pos::new(0, 11))], "a caret, not the word");
        // (And two clicks with nothing between are a double click)
        h.steps(40);
        h.click_at(p).click_at(p);
        assert_ne!(h.state().ed.selections(), &[Selection::caret(Pos::new(0, 11))], "the word");
    }

    #[test]
    fn presses_count_as_a_double_click_by_where_the_pointer_was_not_the_place_in_the_text() {
        // (2026-12-03 review: presses far apart past a line's end were a double click, and
        // presses a point either side of a character's middle weren't)
        let mut h = harness("ab");
        h.click(Role::Code, "main.rs");
        h.steps(40);
        let n = h.get(Role::Code, "main.rs");
        let row_h = row_height(&mut h);
        let y = n.rect.min.y + row_h * 0.5;
        h.click_at(vec2(n.rect.max.x - 140.0, y)).click_at(vec2(n.rect.max.x - 40.0, y));
        assert_eq!(h.state().ed.selections(), &[Selection::caret(Pos::new(0, 2))], "two clicks far apart: a caret, not the word");
        // A point either side of the middle of "hello"'s second l
        let mut h = harness("hello world");
        h.click(Role::Code, "main.rs");
        let fs = h.ctx().theme.text_size;
        let (m3, m4, char_w) = {
            let f = &mut h.ctx().fonts;
            (f.measure("hel", code_font(), fs).x, f.measure("hell", code_font(), fs).x, f.measure("M", code_font(), fs).x)
        };
        let text_x = n.rect.min.x + 2.0 * char_w + (row_h * 0.8).round() + 12.0 + 6.0;
        let mid = text_x + (m3 + m4) * 0.5;
        let (a, b) = (vec2(mid - 1.0, y), vec2(mid + 1.0, y));
        // (Each alone puts the caret either side of the letter)
        h.steps(40);
        h.click_at(a);
        assert_eq!(h.state().ed.selections(), &[Selection::caret(Pos::new(0, 3))]);
        h.steps(40);
        h.click_at(b);
        assert_eq!(h.state().ed.selections(), &[Selection::caret(Pos::new(0, 4))]);
        h.steps(40);
        h.click_at(a).click_at(b);
        assert_eq!(h.state().ed.selections(), &[Selection::range(Pos::new(0, 0), Pos::new(0, 5))], "a double click: the word");
    }

    #[test]
    fn a_ctrl_triple_click_keeps_the_other_carets() {
        let mut h = harness("aaa\nbbb\nccc");
        h.click(Role::Code, "main.rs");
        let n = h.get(Role::Code, "main.rs");
        let row_h = row_height(&mut h);
        h.steps(40);
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 1))], None, false);
        let p = vec2(n.rect.max.x - 40.0, n.rect.min.y + row_h * 2.5);
        h.hold(Modifiers::COMMAND).click_at(p).click_at(p);
        assert_eq!(h.state().ed.selections(), &[Selection::caret(Pos::new(0, 1)), Selection::range(Pos::new(2, 0), Pos::new(2, 3))], "the word, in place of the caret the first click put there");
        h.click_at(p);
        h.hold(Modifiers::NONE);
        assert_eq!(h.state().ed.selections(), &[Selection::caret(Pos::new(0, 1)), Selection::range(Pos::new(2, 0), Pos::new(2, 3))], "the line");
        h.type_text("x");
        assert_eq!(h.state().ed.text(), "axaa\nbbb\nx");
    }

    #[test]
    fn a_press_on_what_an_input_method_composes_is_the_carets_place() {
        let mut h = harness("abcdefgh");
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 2))], None, false);
        h.events(vec![InputEvent::Ime(Ime::Preedit { text: "WWWWWW".into(), cursor: Some((6, 6)) })], Modifiers::NONE);
        let over = h.state().ed.view.preedit_rect.expect("drawn");
        h.steps(40);
        h.click_at(over.center());
        h.events(vec![InputEvent::Ime(Ime::Commit("WWWWWW".into()))], Modifiers::NONE);
        assert_eq!(h.state().ed.text(), "abWWWWWWcdefgh");
    }

    /// Where the caret before byte `ch` of line `line` is drawn, half a row down (unscrolled,
    /// nothing folded).
    fn point_of(h: &mut Harness<'_, App>, at: Pos) -> Vec2 {
        let n = h.get(Role::Code, "main.rs");
        let fs = h.ctx().theme.text_size;
        let row_h = row_height(h);
        let char_w = h.ctx().fonts.measure("M", code_font(), fs).x;
        let digits = h.state().ed.line_count().to_string().len().max(2) as f32;
        let text_x = n.rect.min.x + digits * char_w + (row_h * 0.8).round() + 12.0 + 6.0;
        let before = h.state().ed.lines[at.line][..at.ch].to_string();
        let x = h.ctx().fonts.measure(&before, code_font(), fs).x;
        vec2(text_x + x + 1.0, n.rect.min.y + row_h * (at.line as f32 + 0.5))
    }

    #[test]
    fn a_tremor_between_press_and_release_keeps_a_click_and_a_double_click() {
        // Pressed half a point before a character's middle and let go half a point after it: a
        // caret, not that character selected, and the next click there makes a double click
        for i in 0..5 {
            let mut h = harness("hello world");
            h.click(Role::Code, "main.rs");
            h.steps(40);
            // (`point_of` is a point past the caret's place)
            let m = (point_of(&mut h, Pos::new(0, i)) + point_of(&mut h, Pos::new(0, i + 1))) * 0.5 - vec2(1.0, 0.0);
            let (a, b) = (m - vec2(0.5, 0.0), m + vec2(0.5, 0.0));
            h.drag_at(a, b, 1);
            assert!(h.state().ed.selections().iter().all(|s| s.is_empty()), "character {i}: a caret");
            h.click_at(b);
            assert_eq!(h.state().ed.selections(), &[Selection::range(Pos::new(0, 0), Pos::new(0, 5))], "character {i}: the word");
        }
    }

    #[test]
    fn a_drag_on_what_an_input_method_composes_stays_at_the_caret() {
        let mut h = harness("abcdefgh");
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 2))], None, false);
        h.events(vec![InputEvent::Ime(Ime::Preedit { text: "WWWWWW".into(), cursor: Some((6, 6)) })], Modifiers::NONE);
        let over = h.state().ed.view.preedit_rect.expect("drawn");
        h.steps(40);
        // Pressed on it and dragged across it: the text hidden under it isn't selected
        h.drag_at(vec2(over.min.x + 2.0, over.center().y), vec2(over.max.x - 2.0, over.center().y), 4);
        assert_eq!(h.state().ed.selections(), &[Selection::caret(Pos::new(0, 2))]);
        h.events(vec![InputEvent::Ime(Ime::Commit("WWWWWW".into()))], Modifiers::NONE);
        assert_eq!(h.state().ed.text(), "abWWWWWWcdefgh");
    }

    #[test]
    fn an_edit_the_app_makes_while_the_button_is_held_ends_the_drag() {
        let mut h = harness("0123456789\nabcdefghij");
        h.click(Role::Code, "main.rs");
        h.steps(40);
        let a = point_of(&mut h, Pos::new(1, 5));
        h.drag_hold(a, a);
        // A line put at the top (a reload, a formatter), the caret kept on its text
        h.state_mut().ed.apply_edit(vec![Change::new(Pos::new(0, 0), Pos::new(0, 0), "// header\n")], vec![Selection::caret(Pos::new(2, 5))], 0.0);
        // and the pointer moved in the next frame
        let b = point_of(&mut h, Pos::new(2, 8));
        h.hover_at(b);
        h.release_at(b);
        assert_eq!(h.state().ed.selections(), &[Selection::caret(Pos::new(2, 5))], "never from where the press was in the text before");
    }

    #[test]
    fn selections_the_app_sets_while_the_button_is_held_end_the_drag() {
        let mut h = harness("aaaa\nbbbb\ncccc\ndddd");
        h.click(Role::Code, "main.rs");
        h.steps(40);
        let a = point_of(&mut h, Pos::new(0, 1));
        h.drag_hold(a, a);
        // The app selects (a find's match, go to line) between frames, changing no text
        h.state_mut().ed.set_selections(vec![Selection::range(Pos::new(3, 0), Pos::new(3, 4))], None, true);
        h.step();
        // and the pointer moved in the next frame
        let b = point_of(&mut h, Pos::new(0, 2));
        h.hover_at(b);
        h.release_at(b);
        assert_eq!(h.state().ed.selections(), &[Selection::range(Pos::new(3, 0), Pos::new(3, 4))]);
        // The editor's own drag still selects
        let c = point_of(&mut h, Pos::new(1, 3));
        h.steps(40);
        h.drag_at(a, c, 4);
        assert_eq!(h.state().ed.selections(), &[Selection::range(Pos::new(0, 1), Pos::new(1, 3))]);
    }

    #[test]
    fn a_ctrl_double_click_inside_a_selection_keeps_it() {
        let mut h = harness("hello world foo");
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::range(Pos::new(0, 0), Pos::new(0, 13))], None, false);
        h.steps(40);
        let p = point_of(&mut h, Pos::new(0, 7));
        // The first click's caret joins the selection; the second's word is inside it
        h.hold(Modifiers::COMMAND).click_at(p).click_at(p);
        h.hold(Modifiers::NONE);
        let spans: Vec<(Pos, Pos)> = h.state().ed.selections().iter().map(|s| (s.from(), s.to())).collect();
        assert_eq!(spans, [(Pos::new(0, 0), Pos::new(0, 13))]);
    }

    #[test]
    fn a_shift_drag_with_several_carets_keeps_the_others() {
        let mut h = harness("aaaa\nbbbb\ncccc\ndddd");
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 1)), Selection::caret(Pos::new(3, 1))], None, false);
        h.steps(40);
        let (p, q) = (point_of(&mut h, Pos::new(3, 3)), point_of(&mut h, Pos::new(3, 2)));
        h.hold(Modifiers::SHIFT).drag_at(p, q, 1);
        h.hold(Modifiers::NONE);
        assert_eq!(h.state().ed.selections(), &[Selection::caret(Pos::new(0, 1)), Selection::range(Pos::new(3, 1), Pos::new(3, 2))]);
    }

    #[test]
    fn a_drag_held_past_the_bottom_asks_for_frames_to_scroll_with_reduce_motion() {
        let text: String = (0..200).map(|i| format!("line {i}\n")).collect();
        let mut h = harness(&text);
        h.set_size(vec2(600.0, 300.0));
        h.ctx().theme.reduce_motion = true;
        // (No tooltip waiting on the pointer held still)
        h.ctx().theme.tooltip_delay = f64::INFINITY;
        h.click(Role::Code, "main.rs");
        let n = h.get(Role::Code, "main.rs");
        let a = vec2(n.rect.center().x, n.rect.min.y + 10.0);
        h.steps(40);
        h.drag_hold(a, a);
        assert!(!h.step().needs_repaint, "held still in the text");
        let below = vec2(n.rect.center().x, n.rect.max.y + 20.0);
        h.hover_at(below);
        assert!(h.step().needs_repaint, "held below the editor");
        let line = h.state().ed.primary_selection().head.line;
        h.steps(5);
        assert!(h.state().ed.primary_selection().head.line > line, "it went on selecting");
        h.release_at(below);
    }

    #[test]
    fn a_selection_key_changing_nothing_ends_the_drag() {
        let mut h = harness("aaa\nbbb\nccc");
        h.click(Role::Code, "main.rs");
        h.steps(40);
        let (a, b) = (point_of(&mut h, Pos::new(0, 1)), point_of(&mut h, Pos::new(2, 2)));
        h.drag_hold(a, a);
        // Everything selected (by the app, which a held button doesn't undo), then Ctrl+A
        let all = Selection::range(Pos::new(0, 0), Pos::new(2, 3));
        h.state_mut().ed.set_selections(vec![all], None, false);
        h.shortcut(Modifiers::COMMAND, Key::A);
        h.hover_at(b);
        h.release_at(b);
        assert_eq!(h.state().ed.selections(), &[all], "Ctrl+A was kept");
    }

    #[test]
    fn a_double_click_selects_a_word_and_shift_arrows_extend() {
        let mut h = harness("hello world");
        h.click(Role::Code, "main.rs");
        h.press(Key::Home);
        h.shortcut(Modifiers::SHIFT, Key::Right).shortcut(Modifiers::SHIFT, Key::Right);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("he"));
        h.shortcut(Modifiers::COMMAND_SHIFT, Key::Right);
        h.shortcut(Modifiers::COMMAND, Key::X);
        assert_eq!(h.take_copied().as_deref(), Some("hello"));
        assert_eq!(h.state().ed.text(), " world");
        let n = h.get(Role::Code, "main.rs");
        let row_h = {
            let fs = h.ctx().theme.text_size;
            h.ctx().fonts.line_height(code_font(), fs).round()
        };
        // Somewhere in "world": its middle, from the text's start past the gutter
        let fs = h.ctx().theme.text_size;
        let w = h.ctx().fonts.measure(" wor", code_font(), fs).x;
        let gutter_end = {
            let char_w = h.ctx().fonts.measure("M", code_font(), fs).x;
            n.rect.min.x + 2.0 * char_w + (row_h * 0.8).round() + 12.0 + 6.0
        };
        let p = vec2(gutter_end + w, n.rect.min.y + row_h * 0.5);
        h.click_at(p).click_at(p);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("world"));
    }

    #[test]
    fn only_the_rows_in_view_are_drawn_and_asked_to_be_highlighted() {
        let text: String = (0..1_000_000).map(|i| format!("line {i}\n")).collect();
        let mut h = harness(&text);
        let quads = h.output().quads.len();
        // A screen of rows: some tens of glyphs a row, not a million lines' worth
        assert!(quads < 5_000, "{quads} quads");
        let asked = h.state().wanted.clone();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].start == 0 && asked[0].end < 200, "{:?}", asked[0]);
        // Highlighting given is drawn; the rows aren't asked for again
        for l in asked[0].clone() {
            h.state_mut().ed.set_tokens(l, vec![(4, 3)]);
        }
        h.step();
        assert_eq!(h.state().wanted.len(), 1);
        // Scrolled far down: those rows are asked for
        h.click(Role::Code, "main.rs");
        h.shortcut(Modifiers::COMMAND, Key::End);
        let last = h.state().wanted.last().unwrap().clone();
        assert!(last.end >= 999_990 && last.start > 999_000, "{last:?}");
        let n = h.get(Role::Code, "main.rs");
        assert_eq!(n.position, Some((1_000_001, 1_000_001)));
    }

    /// A line's tone (coverage's, say) is drawn behind its number only, on its row: never across the fold
    /// markers' column, nor over its code.
    #[test]
    fn a_lines_tone_is_drawn_behind_its_number_in_the_gutter() {
        let mut h = harness("fn a() {\n    x();\n}");
        h.state_mut().ed.set_line_tones([(1, super::super::LineTone::Danger)]);
        h.step();
        let tones = || (take_count(Count::ToneNumbers), take_count(Count::ToneGutter), take_count(Count::ToneCode));
        tones();
        h.step();
        assert_eq!(tones(), (1, 0, 0), "behind the one line's number, and nowhere else");
        // Each row of a wrapped line has it
        h.state_mut().ed.set_text(&format!("a\n{}\nb", "word ".repeat(60)));
        h.state_mut().ed.set_line_tones([(1, super::super::LineTone::Danger)]);
        h.state_mut().ed.wrap = true;
        h.steps(2);
        let rows = h.state().ed.row_count() - 2;
        assert!(rows > 1, "the line wraps");
        tones();
        h.step();
        assert_eq!(tones(), (rows, 0, 0), "on each of its rows");
        // Taken away, nothing is drawn
        h.state_mut().ed.clear_line_tones();
        h.steps(2);
        tones();
        h.step();
        assert_eq!(tones(), (0, 0, 0));
    }

    /// An app that asks for whole lines (`ToneArea::Line`) has a line's tone behind its code as well as across
    /// the gutter.
    #[test]
    fn a_lines_tone_covers_its_code_when_the_app_asks_for_whole_lines() {
        let mut h = harness("fn a() {\n    x();\n}");
        assert_eq!(h.state().ed.tone_area(), super::super::ToneArea::Gutter, "the number column unless asked");
        h.state_mut().ed.set_tone_area(super::super::ToneArea::Line);
        h.state_mut().ed.set_line_tones([(1, super::super::LineTone::Warning)]);
        h.step();
        let tones = || (take_count(Count::ToneNumbers), take_count(Count::ToneGutter), take_count(Count::ToneCode));
        tones();
        h.step();
        assert_eq!(tones(), (0, 1, 1), "the gutter's and the code's");
    }

    #[test]
    fn a_click_in_the_gutter_folds_the_block_and_another_opens_it() {
        let mut h = harness("fn a() {\n    x();\n    y();\n}\nz");
        let n = h.get(Role::Code, "main.rs");
        let row_h = {
            let fs = h.ctx().theme.text_size;
            h.ctx().fonts.line_height(code_font(), fs).round()
        };
        let gutter = vec2(n.rect.min.x + 4.0, n.rect.min.y + row_h * 0.5);
        h.click_at(gutter);
        assert_eq!(h.state().ed.folds(), &[super::super::FoldRange { start: 0, end: 2 }]);
        assert!(h.state().events.contains(&EditorEvent::Folds));
        h.click_at(gutter);
        assert!(h.state().ed.folds().is_empty());
        // Ctrl+Shift+[ folds where the caret is, a caret moved inside opens it
        h.click(Role::Code, "main.rs");
        h.shortcut(Modifiers::COMMAND, Key::Home);
        h.press(Key::Down);
        h.shortcut(Modifiers::COMMAND_SHIFT, Key::BracketLeft);
        assert_eq!(h.state().ed.folds().len(), 1);
        h.press(Key::Down);
        assert_eq!(h.state().ed.selections()[0].head.line, 3, "down past the folded lines");
    }

    #[test]
    fn the_input_method_composes_at_the_caret_and_commits_at_each() {
        let mut h = harness("a\nb");
        h.click(Role::Code, "main.rs");
        h.shortcut(Modifiers::COMMAND, Key::Home);
        h.events(vec![InputEvent::Key(Key::Down)], Modifiers { alt: true, shift: true, ..Default::default() });
        h.events(vec![InputEvent::Ime(Ime::Preedit { text: "ni".into(), cursor: Some((2, 2)) })], Modifiers::NONE);
        assert!(h.output().ime.is_some(), "the input method is placed at the caret");
        assert_eq!(h.state().ed.text(), "a\nb", "nothing typed while composing");
        h.events(vec![InputEvent::Ime(Ime::Commit("你".into()))], Modifiers::NONE);
        assert_eq!(h.state().ed.text(), "你a\n你b");
    }

    #[test]
    fn the_input_method_stays_on_with_the_caret_scrolled_out_of_view() {
        let text: String = (0..500).map(|i| format!("line {i}\n")).collect();
        let mut h = harness(&text);
        h.click(Role::Code, "main.rs");
        h.shortcut(Modifiers::COMMAND, Key::Home);
        assert!(h.output().ime.is_some());
        h.scroll(Role::Code, "main.rs", vec2(0.0, -4000.0));
        h.step();
        assert_eq!(h.state().ed.selections()[0].head.line, 0, "the caret stays on the first line");
        assert!(h.output().ime.is_some(), "still focused: the input method isn't turned off");
    }

    #[test]
    fn dragging_selects_across_lines_and_ctrl_k_chords_fold_everything() {
        let mut h = harness("abc {\n  def\n}\nghi {\n  jkl\n}");
        let n = h.get(Role::Code, "main.rs");
        let fs = h.ctx().theme.text_size;
        let (row_h, char_w) = {
            let f = &mut h.ctx().fonts;
            (f.line_height(code_font(), fs).round(), f.measure("M", code_font(), fs).x)
        };
        let text_x = n.rect.min.x + 2.0 * char_w + (row_h * 0.8).round() + 12.0 + 6.0;
        h.drag_at(vec2(text_x + 1.0, n.rect.min.y + row_h * 0.5), vec2(n.rect.max.x - 40.0, n.rect.min.y + row_h * 1.5), 4);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("abc {\n  def"));
        h.shortcut(Modifiers::COMMAND, Key::K).shortcut(Modifiers::COMMAND, Key::Num0);
        assert_eq!(h.state().ed.folds().len(), 2);
        h.shortcut(Modifiers::COMMAND, Key::K).shortcut(Modifiers::COMMAND, Key::J);
        assert!(h.state().ed.folds().is_empty());
        // A press, or focus leaving and coming back, ends a chord begun: Ctrl+0 after is a key of
        // its own (2026-12-03: it folded everything)
        h.shortcut(Modifiers::COMMAND, Key::K);
        h.click_at(vec2(text_x + 1.0, n.rect.min.y + row_h * 0.5));
        h.shortcut(Modifiers::COMMAND, Key::Num0);
        assert!(h.state().ed.folds().is_empty(), "after a press");
        h.shortcut(Modifiers::COMMAND, Key::K);
        h.ctx().surrender_focus(n.id);
        h.step();
        h.ctx().request_focus(n.id);
        h.step();
        h.shortcut(Modifiers::COMMAND, Key::Num0);
        assert!(h.state().ed.folds().is_empty(), "after focus left and came back");
    }

    #[test]
    fn highlighting_runs_count_utf16_units() {
        let class_runs = |line: &str, tokens: &[(u32, u16)], units| {
            let mut r = Runs::new(units);
            r.extend(line, tokens, line.len());
            r.out
        };
        let runs = class_runs("a😀bc", &[(1, 1), (2, 2), (5, 3)], TokenUnits::Utf16);
        assert_eq!(runs, vec![(1, 1), (5, 2), (7, 3)]);
        let runs = class_runs("a😀bc", &[(2, 1)], TokenUnits::Chars);
        assert_eq!(runs, vec![(5, 1)]);
    }

    #[test]
    fn a_screen_reader_moves_the_caret_and_replaces_its_line() {
        let mut h = harness("first\nsecond");
        h.request(Role::Code, "main.rs", AccessAction::SetTextSelection(1, 3));
        let n = h.get(Role::Code, "main.rs");
        assert_eq!(n.text_selection, Some((1, 3)));
        assert!(n.focused);
        h.request(Role::Code, "main.rs", AccessAction::SetValue("1st".into()));
        assert_eq!(h.state().ed.text(), "1st\nsecond");
    }

    #[test]
    fn a_screen_readers_caret_never_lands_between_a_letter_and_its_accent() {
        let mut h = harness("ae\u{301}b");
        // Between the e and its accent
        h.request(Role::Code, "main.rs", AccessAction::SetTextSelection(2, 2));
        assert_eq!(h.get(Role::Code, "main.rs").text_selection, Some((1, 1)));
        h.press(Key::Delete);
        assert_eq!(h.state().ed.text(), "ab", "the accent goes with its letter");
    }

    #[test]
    fn a_disabled_editor_takes_no_edits_from_keys_screen_readers_or_input_methods() {
        let mut h = harness("first\nsecond");
        h.click(Role::Code, "main.rs");
        h.events(vec![InputEvent::Ime(Ime::Preedit { text: "ni".into(), cursor: Some((2, 2)) })], Modifiers::NONE);
        // Disabled while it has focus, composing
        h.state_mut().on = false;
        h.step();
        h.type_text("x");
        h.events(vec![InputEvent::Ime(Ime::Commit("你".into()))], Modifiers::NONE);
        h.request(Role::Code, "main.rs", AccessAction::SetValue("1st".into()));
        h.request(Role::Code, "main.rs", AccessAction::SetTextSelection(1, 3));
        assert_eq!(h.state().ed.text(), "first\nsecond");
        assert!(h.state().ed.primary_selection().is_empty(), "the selection stays");
        let n = h.get(Role::Code, "main.rs");
        assert!(!n.focused && n.disabled);
        assert!(h.output().ime.is_none());
    }

    #[test]
    fn a_read_only_editor_composes_nothing() {
        let mut h = harness("a");
        h.state_mut().ed.read_only = true;
        h.click(Role::Code, "main.rs");
        h.events(vec![InputEvent::Ime(Ime::Preedit { text: "ni".into(), cursor: Some((2, 2)) })], Modifiers::NONE);
        assert_eq!(h.state().ed.view.preedit, None);
    }

    #[test]
    fn rows_after_a_fold_in_view_are_asked_for_without_the_lines_it_hides() {
        let body: String = (0..500).map(|i| format!("    x{i}();\n")).collect();
        let mut ed = CodeEditor::new(&format!("fn a() {{\n{body}}}\nz"));
        assert!(ed.fold(0));
        let mut h = harness("");
        h.state_mut().ed = ed;
        h.state_mut().wanted.clear();
        assert!(h.step().needs_repaint, "more are wanted: another frame is asked for");
        h.step();
        let wanted = h.state().wanted.clone();
        assert!(wanted.iter().all(|r| r.end <= 1 || r.start > 500), "nothing hidden is asked for: {wanted:?}");
        assert!(wanted.iter().any(|r| r.contains(&502)), "the line after the fold is: {wanted:?}");
    }

    #[test]
    fn a_read_only_editor_selects_and_copies_but_lets_tab_move_on() {
        let mut h = harness("const A: u8 = 1;");
        h.state_mut().ed.read_only = true;
        h.click(Role::Code, "main.rs");
        h.type_text("x");
        assert_eq!(h.state().ed.text(), "const A: u8 = 1;");
        h.shortcut(Modifiers::COMMAND, Key::A).shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("const A: u8 = 1;"));
        assert!(h.get(Role::Code, "main.rs").read_only);
    }

    #[test]
    fn the_wheel_leaves_an_editor_behind_a_modal_dialog_alone() {
        let text: String = (0..500).map(|i| format!("line {i}\n")).collect();
        let mut h = Harness::new_state(
            |ui, s: &mut (CodeEditor, bool)| {
                ui.code_editor(&mut s.0);
                ui.dialog(&mut s.1, "Settings", |ui| {
                    ui.label("Over the editor");
                });
            },
            (CodeEditor::new(&text), true),
        );
        h.step();
        let p = h.get(Role::Code, "Code").rect.center();
        h.scroll_at(p, vec2(0.0, -200.0));
        assert_eq!(h.state().0.view.scroll.y, 0.0, "the dialog takes the wheel");
        h.state_mut().1 = false;
        h.steps(2);
        h.scroll_at(p, vec2(0.0, -200.0));
        assert!(h.state().0.view.scroll.y > 0.0, "with it closed, the editor scrolls");
    }

    #[test]
    fn the_end_of_a_long_or_tab_filled_line_can_be_scrolled_to_and_clicked() {
        for text in ["\t".repeat(300) + "end", "a".repeat(20_000), "é".repeat(30_000), "a\tbé".repeat(4_000), "字".repeat(12_000)] {
            let mut h = harness(&text);
            h.click(Role::Code, "main.rs");
            h.press(Key::End);
            h.step();
            let n = h.get(Role::Code, "main.rs");
            let y = n.rect.center().y;
            // The text area's right edge is the line's end
            h.click_at(vec2(n.rect.max.x - 2.0, y));
            assert_eq!(h.state().ed.selections()[0].head, Pos::new(0, text.len()));
            // and a place in view is the one clicked, past the first 10,000 characters too
            h.click_at(vec2(n.rect.center().x, y));
            let ch = h.state().ed.selections()[0].head.ch;
            assert!(ch > text.len() / 2 && ch < text.len(), "{ch}");
        }
    }

    /// `line` as drawn scrolled `from_x` across, in the default font at 14 points.
    fn view_at<'a>(fonts: &mut Fonts, line: &'a str, tab: usize, char_w: f32, from_x: f32) -> LineView<'a> {
        let look = Look { font: FontId::DEFAULT, size: 14.0, char_w, tab, grid: false };
        LineView::new(fonts, line, column_index(&mut BTreeMap::new(), 0, line, tab), look, from_x)
    }

    #[test]
    fn a_long_line_maps_places_past_what_is_laid_out() {
        let mut h = Harness::new(|_| {});
        let fonts = &mut h.ctx().fonts;
        let line = "a".repeat(30_000);
        let char_w = fonts.measure("M", FontId::DEFAULT, 14.0).x;
        let lv = view_at(fonts, &line, 4, char_w, 0.0);
        let (a, b) = (lv.x_of(12_000), lv.x_of(25_000));
        assert!(a < b && b < lv.end_x(), "places after what's laid out are further along");
        assert_eq!(lv.ch_at(b), 25_000);
    }

    #[cfg(feature = "bidi")]
    #[test]
    fn right_to_left_glyphs_are_coloured_and_placed_as_the_clusters_they_are_drawn_over() {
        let mut h = Harness::new(|_| {});
        let fonts = &mut h.ctx().fonts;
        let char_w = fonts.measure("M", FontId::DEFAULT, 14.0).x;
        let unit = "x = \"\u{5D0}\u{5D1}\u{5D2}\u{5D3}\u{5D4}\u{5D5}\"; y \u{5D0}\u{5B8}\u{5D1} ";
        // Laid out whole, and a long line on the grid
        let long = unit.repeat(10_000 / unit.len() + 2);
        for line in [unit, long.as_str()] {
            let lv = view_at(fonts, line, 4, char_w, 0.0);
            assert_eq!(lv.grid, line.len() > MOST_DRAWN);
            if let Err(why) = check_glyph_clusters(&lv) {
                panic!("{} bytes: {why}", line.len());
            }
        }
    }

    #[test]
    fn a_tab_width_of_zero_draws_a_tab_as_one_column() {
        let mut h = Harness::new(|_| {});
        let fonts = &mut h.ctx().fonts;
        let char_w = fonts.measure("M", FontId::DEFAULT, 14.0).x;
        let lv = view_at(fonts, "\ta\tb", 0, char_w, 0.0);
        let tabbed = view_at(fonts, "\ta\tb", 1, char_w, 0.0);
        for ch in 0..=4 {
            assert_eq!(lv.x_of(ch), tabbed.x_of(ch), "{ch}");
        }
        assert!(lv.x_of(0) < lv.x_of(1), "the tab takes room");
    }

    use super::super::{Count, take_count};

    #[test]
    fn a_frame_of_a_long_line_reads_only_the_part_drawn() {
        let n = 1_000_000;
        let mut h = harness(&("a".repeat(n) + "\nb"));
        h.state_mut().ed.set_tokens(0, vec![(n as u32, 3)]);
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, n / 2))], None, true);
        h.step();
        for c in [Count::Mapped, Count::Coloured] {
            take_count(c);
        }
        h.step();
        assert!(take_count(Count::Mapped) < 10 * MOST_DRAWN, "mapped");
        assert!(take_count(Count::Coloured) <= n / 2 + 2 * MOST_DRAWN, "coloured as far as drawn");
        h.step();
        assert_eq!(take_count(Count::Coloured), 0, "and kept");
        let value = h.get(Role::Code, "main.rs").value.unwrap_or_default();
        assert_eq!(value.len(), 10_000, "screen readers get the part around the caret");
        assert_eq!(h.get(Role::Code, "main.rs").text_selection, Some((5_000, 5_000)));
        // Its start, coloured from its tokens
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 0))], None, true);
        h.step();
        take_count(Count::Coloured);
        h.state_mut().ed.set_tokens(0, vec![(n as u32, 3)]);
        h.step();
        assert!(take_count(Count::Coloured) <= 2 * MOST_DRAWN);
    }

    #[test]
    fn typing_measures_only_the_lines_it_changed() {
        let mut h = harness(&"abc\n".repeat(10_000));
        h.click(Role::Code, "main.rs");
        h.step();
        take_count(Count::Measured);
        h.type_text("x");
        assert!(take_count(Count::Measured) <= 2);
        // The width scrolled across still follows the widest line, there and back
        // (Fewer keys than a step joins, `JOIN_EDITS`: past it typing starts a step of its own)
        let wide = "w".repeat(200);
        h.type_text(&wide);
        assert_eq!(h.state().ed.view.widths.as_ref().and_then(|w| w.1.keys().next_back().copied()), Some(204));
        // (Typed together with the x: undone together)
        h.shortcut(Modifiers::COMMAND, Key::Z);
        assert_eq!(h.state().ed.view.widths.as_ref().and_then(|w| w.1.keys().next_back().copied()), Some(3));
    }

    /// Long lines of characters of more than a byte, tabs, and wide characters.
    fn long_lines() -> Vec<String> {
        vec!["é".repeat(30_000), "a\tbé".repeat(4_000), "字".repeat(12_000), "\t".repeat(12_000) + "x", "e\u{301}\t字x\u{301}\u{302}👍🏽".repeat(1_500)]
    }

    #[test]
    fn a_place_on_a_long_line_is_where_it_is_however_far_the_line_is_scrolled() {
        let mut h = Harness::new(|_| {});
        let fonts = &mut h.ctx().fonts;
        let char_w = fonts.measure("M", FontId::DEFAULT, 14.0).x;
        for line in long_lines() {
            let views: Vec<LineView> = [0.0, 3_000.0, 40_000.0, 1e9].iter().map(|&x| view_at(fonts, &line, 4, char_w, x * char_w)).collect();
            let places: Vec<usize> = (0..line.len()).step_by(997).map(|b| text::cluster_start(&line, b)).chain([line.len()]).collect();
            for &b in &places {
                let x = views[0].x_of(b);
                assert_eq!(x, text::column_of(&line, b, 4) as f32 * char_w, "{b}: in the column moving up and down counts");
                assert!(views.iter().all(|v| v.x_of(b) == x), "{b}: the same x scrolled anywhere");
                assert!(views.iter().all(|v| v.ch_at(x) == b), "{b}: and back");
            }
            assert!(views.iter().all(|v| v.end_x() == views[0].x_of(line.len())), "the end too");
        }
    }

    #[test]
    fn a_long_lines_letters_with_marks_take_a_column_each_as_moving_up_and_down_counts_them() {
        // Ten letters with an accent each, then X, on a line drawn on the grid; a plain one below
        let line0 = format!("{}X{}", "e\u{301}".repeat(10), "a".repeat(20_000));
        let mut h = harness(&format!("{line0}\n{}", "a".repeat(20_000)));
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 30))], None, true);
        h.step();
        let x0 = h.output().ime.expect("focused").rect.min.x;
        h.press(Key::Down);
        assert_eq!(h.state().ed.primary_selection().head, Pos::new(1, 10), "the eleventh column");
        assert_eq!(h.output().ime.expect("focused").rect.min.x, x0, "straight down on screen");
        // A column selection takes the same columns on both
        h.state_mut().ed.select_columns(Pos::new(0, 30), Pos::new(1, 11));
        let got: Vec<String> = h.state().ed.selections().iter().map(|s| h.state().ed.text_between(s.from(), s.to())).collect();
        assert_eq!(got, vec!["X", "a"]);
    }

    #[test]
    fn a_column_drag_held_still_selects_again_only_once_the_pointer_moves() {
        let mut h = harness(&"abcdef\n".repeat(5_000));
        h.click(Role::Code, "main.rs");
        let n = h.get(Role::Code, "main.rs");
        // The column selection reaches from far down to the top
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(4_000, 4))], None, false);
        let fs = h.ctx().theme.text_size;
        let row_h = h.ctx().fonts.line_height(code_font(), fs).round();
        let p = vec2(n.rect.max.x - 40.0, n.rect.min.y + row_h * 0.5);
        h.hold(Modifiers { alt: true, shift: true, ..Default::default() }).drag_hold(p, p + vec2(0.0, row_h));
        assert_eq!(h.state().ed.selections().len(), 4_000);
        take_count(Count::Scanned);
        h.steps(3);
        assert!(take_count(Count::Scanned) < 5_000, "held still: not made again each frame");
        h.release_at(p);
        assert_eq!(h.state().ed.selections().len(), 4_001, "made again where it moved");
    }

    #[test]
    fn typing_at_carets_on_several_long_lines_counts_each_again_only_around_its_edit() {
        let line = "é".repeat(300_000);
        let mut h = harness(&format!("{line}\n{line}\nab\n{line}"));
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 600_000))], None, true);
        h.step();
        // (Each long line's columns indexed)
        for l in [0, 1, 3] {
            h.state_mut().ed.column_at(Pos::new(l, 600_000));
        }
        h.state_mut().ed.set_selections((0..4).map(|l| Selection::caret(Pos::new(l, 2 * (l % 2) + 10 * (l / 3)))).collect(), None, true);
        h.step();
        for c in [Count::Indexed, Count::Measured] {
            take_count(c);
        }
        h.type_text("x");
        h.state_mut().ed.undo();
        h.state_mut().ed.redo();
        h.step();
        assert_eq!(take_count(Count::Measured), 6, "the short line only, before and after each edit: the long ones' widths from their indexes");
        assert!(take_count(Count::Indexed) <= 3 * 3 * 2 * INDEX_STRIDE, "each counted again around its edit");
        let e = &h.state().ed;
        assert_eq!(e.lines()[2], "xab");
        e.check_indexes().unwrap();
        for l in [0, 1, 3] {
            assert!(e.columns.contains_key(&l), "line {l}'s index kept");
        }
        // A line split or joined drops its index; those after move with their lines
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(1, 4)), Selection::caret(Pos::new(3, 4))], None, true);
        h.type_text("\n");
        let e = &h.state().ed;
        assert!(!e.columns.contains_key(&1) && e.columns.contains_key(&0));
        e.check_indexes().unwrap();
    }

    #[test]
    fn typing_on_a_long_line_counts_its_columns_again_only_from_the_edit_on() {
        let n = 200_000;
        let mut h = harness(&("x".repeat(n) + "\nb"));
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, n))], None, true);
        h.step();
        for c in [Count::Indexed, Count::Measured] {
            take_count(c);
        }
        h.type_text("é");
        assert_eq!(take_count(Count::Measured), 0, "its width from its column index");
        assert!(take_count(Count::Indexed) <= 2 * INDEX_STRIDE, "counted again from the edit");
        // The width scrolled across and the index agree with the line as it is
        let line = h.state().ed.lines()[0].clone();
        assert_eq!(h.state().ed.view.widths.as_ref().and_then(|w| w.1.keys().next_back().copied()), Some(n + 1));
        let ix = h.state().ed.columns.get(&0).cloned().expect("kept");
        for b in [0, 5_000, n - 3, n, line.len()] {
            assert_eq!(ix.col_of(&line, b), text::column_of(&line, b, 4), "{b}");
        }
        // Typed at its start: counted again from there, and right
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, 0))], None, true);
        h.type_text("ab");
        let line = h.state().ed.lines()[0].clone();
        assert!(line.starts_with("abx"));
        let ix = h.state().ed.columns.get(&0).cloned().expect("kept");
        for b in [0, 1, 5_000, line.len()] {
            assert_eq!(ix.col_of(&line, b), text::column_of(&line, b, 4), "{b}");
        }
        assert_eq!(h.state().ed.view.widths.as_ref().and_then(|w| w.1.keys().next_back().copied()), Some(n + 3));
    }

    /// A line asked to the middle is drawn there, marks or not, and one too near the text's start or end to be is
    /// still in view.
    #[test]
    fn a_line_revealed_centered_is_in_the_middle_where_the_text_allows() {
        let text = (0..400).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
        let mut h = harness(&text);
        h.step();
        let line_at_middle = |h: &mut Harness<App>, line: usize| {
            let ed = &mut h.state_mut().ed;
            ed.set_selections(vec![Selection::caret(Pos::new(line, 0))], None, true);
            ed.set_marks(vec![(Pos::new(3, 0), Pos::new(3, 4))]);
            ed.reveal_centered();
            h.step();
            let code = h.get(Role::Code, "main.rs").rect;
            h.click_at(code.center());
            h.state().ed.primary_selection().head.line
        };
        assert!(line_at_middle(&mut h, 200).abs_diff(200) <= 1);
        assert!(line_at_middle(&mut h, 150).abs_diff(150) <= 1, "from where it was already in or out of view");
        // Near the start, the text stays at its top; near the end, at its bottom
        assert!(line_at_middle(&mut h, 2) > 2);
        assert_eq!(h.state().ed.view.scroll.y, 0.0);
        assert!(line_at_middle(&mut h, 399) < 399);
    }

    #[test]
    fn revealing_the_caret_on_a_long_line_scrolls_once_and_reaches_its_end() {
        for line in long_lines() {
            let mut h = harness(&line);
            h.click(Role::Code, "main.rs");
            for at in [line.len() * 2 / 3, line.len(), line.len() / 5] {
                let at = text::floor_char(&line, at);
                h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(0, at))], None, true);
                h.step();
                let scrolled = h.state().ed.view.scroll.x;
                for _ in 0..3 {
                    h.state_mut().ed.view.reveal = true;
                    h.step();
                    assert_eq!(h.state().ed.view.scroll.x, scrolled, "{at}: revealed again, it stays");
                }
                // The caret is in view: a click where it's drawn puts it there
                let n = h.get(Role::Code, "main.rs");
                let ime = h.output().ime.expect("focused").rect;
                assert!(n.rect.contains(ime.center()), "{at}: in view");
            }
            // End, then a click at the right edge, is the line's end
            h.press(Key::End);
            h.step();
            let n = h.get(Role::Code, "main.rs");
            h.click_at(vec2(n.rect.max.x - 2.0, n.rect.center().y));
            assert_eq!(h.state().ed.selections()[0].head, Pos::new(0, line.len()));
        }
    }

    /// The column of byte `at` from `columns` (each cluster start and its column, then the
    /// line's end): that of the first cluster start at or after it.
    fn column_in(columns: &[(usize, usize)], at: usize) -> usize {
        columns[columns.partition_point(|c| c.0 < at)].1
    }

    /// Random long lines of every kind of piece: a column index built for each gives every
    /// place's column as reading each block afresh counts it, and so does `text::column_of`.
    #[test]
    fn a_new_column_index_gives_the_columns_reading_each_block_afresh_counts() {
        for seed in 1..20u64 {
            let mut r = text::TestRng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let tab = [1, 2, 4, 8][r.r(4)];
            let n = 10_001 + r.r(20_000);
            let line = r.line(n);
            let ix = ColIndex::new(&line, tab);
            ix.check(&line).unwrap();
            let columns = text::columns_afresh(&line, tab);
            assert_eq!(ix.cols, columns.last().unwrap().1, "seed {seed}");
            for _ in 0..200 {
                let at = text::floor_char(&line, r.r(line.len() + 1));
                assert_eq!(ix.col_of(&line, at), column_in(&columns, at), "seed {seed} tab {tab}: byte {at}");
            }
            for _ in 0..5 {
                let at = text::floor_char(&line, r.r(line.len() + 1));
                assert_eq!(text::column_of(&line, at, tab), column_in(&columns, at), "seed {seed} tab {tab}: column_of {at}");
            }
        }
    }

    /// Random edits of random long lines: the index counted again across each fits the line
    /// after it, and gives its columns as reading each block afresh counts them.
    #[test]
    fn a_column_index_edited_over_random_edits_fits_its_line() {
        for seed in 1..12u64 {
            let mut r = text::TestRng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let tab = [1, 2, 4, 8][r.r(4)];
            let n = 10_001 + r.r(20_000);
            let mut line = r.line(n);
            let mut ix = ColIndex::new(&line, tab);
            for step in 0..10 {
                let a = text::floor_char(&line, r.r(line.len() + 1));
                let b = if r.r(3) == 0 { a } else { text::floor_char(&line, (a + r.r(3_000)).min(line.len())) };
                let ins = if r.r(4) == 0 { String::new() } else { r.line(1) };
                // (Pieces short enough to type or paste)
                let ins = if ins.len() > 64 { ins[..text::floor_char(&ins, 64)].to_string() } else { ins };
                line.replace_range(a..b, &ins);
                ix = ix.edited(&line, a, a + ins.len());
                ix.check(&line).unwrap_or_else(|e| panic!("seed {seed} step {step} tab {tab}: edit {a}..{b}: {e}"));
                let columns = text::columns_afresh(&line, tab);
                for _ in 0..10 {
                    let at = text::floor_char(&line, r.r(line.len() + 1));
                    assert_eq!(ix.col_of(&line, at), column_in(&columns, at), "seed {seed} step {step} tab {tab}: byte {at}");
                }
            }
        }
    }

    #[test]
    fn a_long_lines_columns_are_indexed_once_and_kept_until_it_changes() {
        let line = "é".repeat(30_000);
        let mut h = harness(&format!("a\n{line}\nb"));
        h.click(Role::Code, "main.rs");
        h.step();
        take_count(Count::Indexed);
        h.step();
        assert_eq!(take_count(Count::Indexed), 0, "kept");
        // An edit above moves it, one on it indexes it again
        h.shortcut(Modifiers::COMMAND, Key::Home);
        h.type_text("\n");
        assert_eq!(take_count(Count::Indexed), 0, "moved with its line");
        assert!(h.state().ed.columns.contains_key(&2));
        h.state_mut().ed.set_selections(vec![Selection::caret(Pos::new(2, 0))], None, true);
        h.type_text("x");
        assert!((1..=2 * line.len()).contains(&take_count(Count::Indexed)), "indexed again");
    }

    #[test]
    fn a_frame_looks_at_the_selections_and_diagnostics_in_view_only() {
        let n = 100_000;
        let mut h = harness(&"ab\n".repeat(n));
        let list = (0..n).map(|l| super::super::Diagnostic { from: Pos::new(l, 0), to: Pos::new(l, 1), ..Default::default() }).collect();
        h.state_mut().ed.set_diagnostics(list);
        h.click(Role::Code, "main.rs");
        h.state_mut().ed.select_columns(Pos::new(0, 0), Pos::new(n - 1, 1));
        let sels = h.state().ed.selections().to_vec();
        h.state_mut().ed.set_selections(sels, Some(0), true);
        h.step();
        take_count(Count::DrawChecks);
        h.step();
        assert!(take_count(Count::DrawChecks) < 5_000, "a screen's worth, not every selection and diagnostic for every row");
        assert_eq!(h.state().ed.selections().len(), n);
    }

    fn problem(line: usize, severity: super::super::Severity) -> super::super::Diagnostic {
        super::super::Diagnostic { from: Pos::new(line, 0), to: Pos::new(line, 1), severity, message: format!("problem on {line}") }
    }

    /// Errors and warnings go on a mark for each pixel row holding any, the most serious there,
    /// whatever their number; info and hints aren't marked.
    #[test]
    fn scroll_marks_are_one_for_each_pixel_row_holding_errors_or_warnings() {
        use super::super::Severity::*;
        let mut ed = CodeEditor::new(&"x\n".repeat(9_999));
        let mut list: Vec<_> = (0..10_000).map(|l| problem(l, if l % 3 == 0 { Warning } else { Info })).collect();
        // (A warning first then an error in one pixel row: the error's marked, at its line)
        list[4_998] = problem(4_998, Warning);
        list[4_999] = problem(4_999, Error);
        ed.set_diagnostics(list);
        let marks = scroll_marks(&ed, ed.row_count(), 200);
        assert_eq!(marks.marks.len(), 200, "a mark for each pixel row, not each of thousands");
        assert_eq!((marks.errors, marks.warnings), (1, 3_334));
        let mid = marks.marks.iter().find(|m| m.severity == Error).expect("the error marked");
        assert_eq!(mid.at, Pos::new(4_999, 0));
        assert_eq!(mid.px, 99);
        // Info alone isn't marked
        ed.set_diagnostics(vec![problem(5, Info), problem(6, Hint)]);
        assert_eq!(scroll_marks(&ed, ed.row_count(), 200), ScrollMarks::default());
        // A folded block's problems are marked at the row it's folded on
        let mut ed = CodeEditor::new("fn a() {\n    x();\n    y();\n}\nz");
        ed.set_diagnostics(vec![problem(2, Error)]);
        ed.set_selections(vec![Selection::caret(Pos::new(4, 0))], None, false);
        ed.fold_all();
        let rows = ed.row_count();
        assert!(rows < 5, "folded");
        assert_eq!(scroll_marks(&ed, rows, rows).marks[0].px, 0);
    }

    #[test]
    fn problems_are_counted_for_a_screen_reader() {
        assert_eq!(problems_label(1, 0), "1 error");
        assert_eq!(problems_label(0, 3), "3 warnings");
        assert_eq!(problems_label(2, 1), "2 errors, 1 warning");
    }

    /// Where the scrollbar's mark for `line` of `lines` is, from the bar's node.
    fn mark_point(h: &Harness<'_, App>, label: &str, line: usize, lines: usize) -> Vec2 {
        let bar = h.get(Role::Button, label).rect;
        vec2(bar.max.x - bar.width() * 0.25, bar.min.y + line as f32 / lines as f32 * bar.height() + 1.0)
    }

    #[test]
    fn errors_and_warnings_are_marked_beside_the_scrollbar_and_a_click_on_one_goes_to_its_line() {
        use super::super::Severity::*;
        let mut h = harness(&"line\n".repeat(399));
        h.state_mut().ed.set_diagnostics(vec![problem(100, Warning), problem(350, Error), problem(360, Info)]);
        h.step();
        take_count(Count::ScrollMarks);
        h.step();
        assert_eq!(take_count(Count::ScrollMarks), 2, "an error and a warning drawn, not the info");
        let p = mark_point(&h, "1 error, 1 warning", 350, 400);
        h.click_at(p);
        h.step();
        let ed = &h.state().ed;
        assert_eq!(ed.primary_selection().head, Pos::new(350, 0));
        assert!(ed.view.scroll.y > 0.0, "scrolled to it");
        assert_eq!(h.focused().map(|n| n.role), Some(Role::Code), "the editor focused, to type there");
        // A click on the bar away from the marks scrolls as before, the caret left where it is
        let thumb_drags = h.get(Role::Button, "1 error, 1 warning").rect;
        h.click_at(vec2(thumb_drags.min.x + 1.0, thumb_drags.max.y - 2.0));
        assert_eq!(h.state().ed.primary_selection().head, Pos::new(350, 0));
    }

    #[test]
    fn a_screen_readers_click_on_the_marks_goes_to_the_next_problem_after_the_caret() {
        use super::super::Severity::*;
        let mut h = harness(&"line\n".repeat(399));
        h.state_mut().ed.set_diagnostics(vec![problem(100, Warning), problem(200, Info), problem(350, Error)]);
        h.step();
        let label = "1 error, 1 warning";
        assert_eq!(h.get(Role::Button, label).description.as_deref(), Some("Go to the next error or warning"));
        h.request(Role::Button, label, AccessAction::Click);
        assert_eq!(h.state().ed.primary_selection().head, Pos::new(100, 0));
        h.request(Role::Button, label, AccessAction::Click);
        assert_eq!(h.state().ed.primary_selection().head, Pos::new(350, 0), "past the info");
        h.request(Role::Button, label, AccessAction::Click);
        assert_eq!(h.state().ed.primary_selection().head, Pos::new(100, 0), "round to the first");
        // With none, nothing is said
        h.state_mut().ed.set_diagnostics(vec![problem(5, Info)]);
        h.step();
        assert!(h.all(Role::Button).is_empty());
    }

    /// Thousands of problems draw as many marks as a few: one for each pixel row at most.
    #[test]
    fn thousands_of_problems_draw_no_more_marks_than_the_bar_has_pixel_rows() {
        use super::super::Severity::*;
        let n = 100_000;
        let mut h = harness(&"ab\n".repeat(n));
        let list = (0..n).map(|l| problem(l, if l % 2 == 0 { Error } else { Warning })).collect();
        h.state_mut().ed.set_diagnostics(list);
        h.step();
        take_count(Count::ScrollMarks);
        h.step();
        let bar = h.query(Role::Button, "10000 errors").expect("the most serious kept, counted").rect;
        let drawn = take_count(Count::ScrollMarks);
        assert!(drawn >= 1 && drawn as f32 <= bar.height() * h.ctx().pixels_per_point(), "{drawn} marks");
    }

    /// The marks beside the scrollbar are kept from frame to frame: found again only when the
    /// text, the problems, the folds, the wrapping or the bar's height changed (every frame went
    /// through every problem, thousands of them, while the caret blinked).
    #[test]
    fn scroll_marks_are_found_again_only_when_what_they_show_changes() {
        use super::super::Severity::*;
        let n = 5_000;
        let mut h = harness(&"fn a() {\n    b();\n}\n".repeat(n));
        h.state_mut().ed.set_diagnostics((0..n).map(|l| problem(l * 3 + 1, Error)).collect());
        h.step();
        assert!(take_count(Count::MarksPlaced) >= n, "found when first drawn");
        h.steps(3);
        assert_eq!(take_count(Count::MarksPlaced), 0, "kept while nothing changes");
        assert!(h.query(Role::Button, "5000 errors").is_some());
        // Other problems
        h.state_mut().ed.set_diagnostics(vec![problem(1, Error), problem(4, Warning)]);
        h.steps(2);
        assert_eq!(take_count(Count::MarksPlaced), 2, "found once for the problems set");
        assert!(h.query(Role::Button, "1 error, 1 warning").is_some());
        // An edit moves them
        h.state_mut().ed.apply_edit(vec![Change::insert(Pos::new(0, 0), "\n")], Vec::new(), 0.0);
        h.steps(2);
        assert_eq!(take_count(Count::MarksPlaced), 2, "once for the edit");
        // A fold moves the rows they're on
        assert!(h.state_mut().ed.fold(7));
        h.steps(2);
        assert_eq!(take_count(Count::MarksPlaced), 2, "once for the fold");
        // And wrapping
        h.state_mut().ed.wrap = true;
        h.steps(2);
        assert_eq!(take_count(Count::MarksPlaced), 2, "once for the wrapping");
        // A shorter bar has other pixel rows
        h.set_size(vec2(400.0, 200.0)).steps(2);
        assert_eq!(take_count(Count::MarksPlaced), 2, "once for the bar's height");
        h.steps(2);
        assert_eq!(take_count(Count::MarksPlaced), 0);
    }

    #[test]
    fn while_composing_escape_cancels_it_and_enter_and_backspace_are_the_input_methods() {
        let mut h = harness("ab");
        h.click(Role::Code, "main.rs");
        h.press(Key::End);
        let pre = || InputEvent::Ime(Ime::Preedit { text: "ni".into(), cursor: Some((2, 2)) });
        h.events(vec![pre(), InputEvent::Key(Key::Enter), InputEvent::Key(Key::Backspace), InputEvent::Key(Key::Delete)], Modifiers::NONE);
        assert_eq!(h.state().ed.text(), "ab", "nothing under what's composed changed");
        assert!(h.state().ed.view.preedit.is_some());
        let mut left = Vec::new();
        let r = h.state_mut().ed.take_keys(vec![InputEvent::Key(Key::Escape)], Modifiers::NONE, 0.0);
        left.extend(r.0);
        assert!(left.is_empty(), "Escape is the editor's while composing");
        assert_eq!(h.state().ed.view.preedit, None);
        h.events(vec![InputEvent::Ime(Ime::Commit("你".into())), InputEvent::Key(Key::Enter)], Modifiers::NONE);
        assert_eq!(h.state().ed.text(), "ab你\n", "composed, then Enter is a line break again");
    }

    #[test]
    fn an_editor_filling_a_scroll_area_is_as_tall_as_what_is_seen_and_draws_only_that() {
        let mut h = Harness::new_state(
            |ui, e: &mut CodeEditor| {
                ui.scroll_area("s", 300.0, |ui| {
                    ui.code_editor(e);
                });
            },
            CodeEditor::new(&"x\n".repeat(200_000)),
        );
        h.step();
        take_count(Count::Mapped);
        h.step();
        let n = h.get(Role::Code, "Code");
        assert!(n.rect.height() <= 400.0, "{}", n.rect.height());
        assert!(take_count(Count::Mapped) < 2_000, "the rows seen");
        // A rect far taller than the window draws only the rows the window shows
        let mut h = Harness::new_state(
            |ui, e: &mut CodeEditor| {
                ui.code_editor_at(Rect::from_min_size(vec2(0.0, 0.0), vec2(400.0, 1e6)), Id::new("tall"), e);
            },
            CodeEditor::new(&"x\n".repeat(200_000)),
        );
        h.step();
        take_count(Count::Mapped);
        h.step();
        assert!(take_count(Count::Mapped) < 2_000);
    }

    /// Presses waiting behind keys are counted by when they were made, not by the frames that
    /// take them: two made 25 frames apart, run in frames one after the other, are two clicks.
    #[test]
    fn presses_that_waited_are_counted_by_when_they_were_made() {
        use crate::input::{ButtonState, InputEvent, Key, UiInput};
        let mut h = harness("hello world");
        h.click(Role::Code, "main.rs");
        h.steps(40);
        let n = h.get(Role::Code, "main.rs");
        let row_h = row_height(&mut h);
        let p = Some(vec2(n.rect.max.x - 40.0, n.rect.min.y + row_h * 0.5));
        let click = ButtonState { down: false, pressed: true, released: true };
        h.run(UiInput { events: vec![InputEvent::Key(Key::F13); 32], pointer: p, ..Default::default() });
        h.run(UiInput { pointer: p, primary: click, ..Default::default() });
        h.steps(25);
        h.run(UiInput { pointer: p, primary: click, ..Default::default() });
        assert!(h.ctx().has_held_input(), "the presses waited");
        while h.ctx().has_held_input() {
            h.step();
        }
        assert_eq!(h.state().ed.selections(), &[Selection::caret(Pos::new(0, 11))], "a caret, not the word");
    }

    /// Every row of a long wrapped line of clusters of many bytes (families, stacked marks,
    /// flags) is mapped and laid out, as is the part of one scrolled across to (2026-12-03:
    /// the bytes mapped ended before the row, and most rows were drawn blank).
    #[test]
    fn rows_of_clusters_of_many_bytes_are_laid_out() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}";
        let marks = format!("e{}", "\u{301}".repeat(24));
        for unit in [family.to_string(), marks, "\u{1F1FA}\u{1F1F8}".to_string()] {
            let line = unit.repeat(2000);
            let lines = vec![line.clone()];
            let mut h = harness("x");
            let fs = h.ctx().theme.text_size;
            let char_w = h.ctx().fonts.measure("M", FontId::DEFAULT, fs).x;
            let look = Look { font: FontId::DEFAULT, size: fs, char_w, tab: 4, grid: true };
            let starts = super::super::wrap_breaks(&line, 4, 80);
            let mut columns = BTreeMap::new();
            for (k, &start) in starts.iter().enumerate() {
                let end = starts.get(k + 1).copied().unwrap_or(line.len());
                let (lv, _) = row_view(&mut h.ctx().fonts, &mut columns, &lines, true, 0, start, look, 0.0);
                assert!(lv.bytes[lv.first] <= start && lv.bytes[lv.last] >= end, "{} bytes a cluster: row {k} ({start}..{end}) not laid out", unit.len());
            }
            // Scrolled across, not wrapped: the part at the view's left edge
            let at = starts[starts.len() / 2];
            let col = text::column_of(&line, at, 4);
            let (lv, _) = row_view(&mut h.ctx().fonts, &mut columns, &lines, false, 0, 0, look, col as f32 * char_w);
            assert!(lv.bytes[lv.first] <= at && lv.bytes[lv.last] > at, "{} bytes a cluster: scrolled to {at}", unit.len());
        }
    }
}
