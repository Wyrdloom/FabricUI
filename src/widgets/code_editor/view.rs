//! Drawing a code editor and taking its keys, mouse and input method: only the rows in view are
//! laid out and drawn, so a million lines scroll as quickly as ten.

use super::text::{self, Change, Pos, Selection, Unit};
use super::{CodeEditor, CodeEditorResponse, TokenUnits};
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

/// What a press with the pointer started, followed while it's held.
#[derive(Clone, Debug)]
pub(crate) struct Drag {
    /// What the press selected first (a caret, a word, a line).
    anchor: (Pos, Pos),
    /// Selections kept beside the one being dragged (Ctrl or Alt held).
    keep: Vec<Selection>,
    /// A column selection (Alt+Shift).
    column: bool,
    /// Where the selection was last made to: made again only once the pointer reaches another
    /// place, so keys pressed while it's held (typing, Ctrl+A) aren't undone.
    last: Pos,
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
        let tab = self.tab();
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
        let tab = self.tab();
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
        let tab = self.tab();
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
    /// the cluster it's drawn over (in right-to-left text too).
    pub(crate) fn check_line_view(&self, fonts: &mut Fonts, line: usize, char_w: f32, size: f32, from_x: f32) -> Result<(), String> {
        let tab = self.tab();
        let s = &self.lines[line];
        let look = Look { font: FontId::DEFAULT, size, char_w, tab };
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
}

/// Line `line` of `lines` as drawn, scrolled `from_x` across, its columns indexed in `columns`
/// when it's long.
fn line_view<'a>(fonts: &mut Fonts, columns: &mut BTreeMap<usize, Arc<ColIndex>>, lines: &'a [String], line: usize, look: Look, from_x: f32) -> LineView<'a> {
    let index = column_index(columns, line, &lines[line], look.tab);
    LineView::new(fonts, &lines[line], index, look, from_x)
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
        let start = ((from_x / look.char_w.max(1.0)).max(0.0) as usize).saturating_sub(MOST_DRAWN / 8);
        let (from, to, from_col) = match &index {
            None => (0, line.len(), 0),
            Some(ix) => {
                let from = ix.byte_at_col(line, start).min(text::cluster_start(line, line.len().saturating_sub(MOST_DRAWN)));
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
        let grid = index.is_some() || n > MOST_DRAWN;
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
    fn pos_at(&mut self, fonts: &mut Fonts, m: &Metrics, p: Vec2) -> Pos {
        let rows = self.row_count();
        let row = ((p.y - m.text.min.y + self.view.scroll.y) / m.row_h).floor().clamp(0.0, (rows - 1) as f32) as usize;
        let line = self.folds.line_of_row(row);
        let lv = line_view(fonts, &mut self.columns, &self.lines, line, m.look, self.view.scroll.x);
        let s = &self.lines[line];
        let ch = lv.ch_at(p.x - m.text.min.x + self.view.scroll.x);
        // (Onto the start of the cluster it's in: a letter's accent goes with it)
        let ch = if ch >= s.len() { s.len() } else { text::prev_boundary(s, ch + 1).min(ch) };
        Pos::new(line, ch)
    }

    /// Keys, text, pastes and the input method, while focused. Returns the events left for
    /// others, and text copied.
    pub(super) fn take_keys(&mut self, events: Vec<InputEvent>, m: crate::input::Modifiers, now: f64) -> (Vec<InputEvent>, Option<String>) {
        let mut left = Vec::new();
        let mut copied = None;
        let (cmd, shift, alt) = (m.command, m.shift, m.alt);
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
                    let used = self.key(*k, cmd, shift, alt, now, &mut copied);
                    self.view.keyed |= used && moves_or_edits(*k, cmd);
                    used
                }
                InputEvent::Access(_) | InputEvent::AltTapped => false,
            };
            if !used {
                left.push(e);
            }
        }
        (left, copied)
    }

    /// One key press. Returns whether the editor used it.
    fn key(&mut self, k: Key, cmd: bool, shift: bool, alt: bool, now: f64, copied: &mut Option<String>) -> bool {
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
        // Ctrl+K starts a chord: Ctrl+K Ctrl+0 folds everything, Ctrl+K Ctrl+J opens it
        if std::mem::take(&mut self.view.chord) {
            match k {
                Key::Num0 if cmd => {
                    self.fold_all();
                    return true;
                }
                Key::J if cmd => {
                    self.unfold_all();
                    return true;
                }
                _ => {}
            }
        }
        let page = self.view.page_rows.max(1) as isize;
        match k {
            Key::K if cmd && !shift => self.view.chord = true,
            Key::S if cmd && !shift => self.events.push(super::EditorEvent::Save),
            Key::A if cmd && !shift => self.select_all(),
            Key::Z if cmd && !shift => {
                self.undo();
            }
            Key::Z | Key::Y if cmd => {
                self.redo();
            }
            Key::D if cmd && !shift => {
                self.add_next_match();
            }
            Key::L if cmd && shift => {
                self.select_all_matches();
            }
            Key::BracketLeft if cmd && shift => self.fold_at_carets(),
            Key::BracketRight if cmd && shift => self.unfold_at_carets(),
            Key::M if cmd && !shift => self.tab_moves_focus = !self.tab_moves_focus,
            Key::C if cmd => *copied = Some(self.copy()),
            Key::X if cmd => *copied = Some(self.cut(now)),
            // Pasting comes as `InputEvent::Paste`, from the app's clipboard
            Key::V if cmd => {}
            Key::Up | Key::Down if (cmd && alt) || (alt && shift) => self.add_cursor_vertically(k == Key::Up),
            // Alt+Left and Alt+Right go back and forward between places: the app's to do
            Key::Left | Key::Right if alt && !cmd && !shift => return false,
            Key::Left | Key::Right => self.move_carets(k == Key::Right, if cmd { Unit::Word } else { Unit::Char }, shift),
            Key::Up | Key::Down if !cmd => self.move_rows(if k == Key::Up { -1 } else { 1 }, shift),
            Key::PageUp | Key::PageDown => self.move_rows(if k == Key::PageUp { -page } else { page }, shift),
            Key::Home | Key::End => self.move_carets(k == Key::End, if cmd { Unit::Doc } else { Unit::Line }, shift),
            Key::Escape => {
                if self.sels.len() > 1 {
                    self.single_selection();
                } else if !self.primary_selection().is_empty() {
                    let head = self.primary_selection().head;
                    self.set_selections(vec![Selection::caret(head)], None, true);
                } else {
                    return false;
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
        let ppp = self.ctx.pixels_per_point();
        // Rows are a whole number of pixels, so row k is drawn where k rows down is reckoned to
        // be however far down the text (Task Proxy's editor drifted lines off without this)
        let row_h = ((self.ctx.fonts.line_height(ed.font, fs) * ppp).round() / ppp).max(1.0);
        let char_w = self.ctx.fonts.measure("M", ed.font, fs).x.max(1.0);
        let digits = ed.line_count().to_string().len().max(2);
        let fold_w = (row_h * 0.8).round();
        let bar_w = theme.scrollbar_width;
        let content = Rect::from_min_max(rect.min, vec2((rect.max.x - bar_w).max(rect.min.x), rect.max.y));
        let gutter = Rect::from_min_max(content.min, vec2((content.min.x + digits as f32 * char_w + fold_w + 12.0).min(content.max.x), content.max.y));
        let text_rect = Rect::from_min_max(vec2((gutter.max.x + 6.0).min(content.max.x), content.min.y), content.max);
        let look = Look { font: ed.font, size: fs, char_w, tab: ed.tab() };
        let m = Metrics { row_h, char_w, gutter, text: text_rect, fold_w, look };
        ed.view.page_rows = ((text_rect.height() / row_h).floor() as usize).saturating_sub(1).max(1);
        let now = self.ctx.input.time;

        let mut r = self.interact(content, id, Sense::FOCUS);
        let bar = Rect::from_min_max(vec2(rect.max.x - bar_w, rect.min.y), rect.max);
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
                let head = self.point_pos(ed, &m, p);
                if drag.last != head {
                    if drag.column {
                        ed.select_columns(drag.anchor.0, head);
                    } else {
                        let (a, b) = drag.anchor;
                        let sel = if head >= a { Selection::range(a, head.max(b)) } else { Selection::range(b, head) };
                        let mut list = drag.keep.clone();
                        list.push(sel);
                        ed.set_selections(list, None, false);
                    }
                    if let Some(d) = &mut ed.view.drag {
                        d.last = head;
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

        // Keys while focused
        if focused {
            let events = self.take_events();
            // A key that changes the text or the selections while the button is held ends the
            // drag: the pointer moving on doesn't undo it (from places the edit moved)
            // (or a key that would have, Ctrl+A with everything selected)
            let before = ed.view.drag.is_some().then(|| (ed.sels.clone(), ed.primary));
            ed.view.keyed = false;
            let (left, copied) = ed.take_keys(events, mods, now);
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
        let thumb_h = if content_h > 0.0 { (bar.height() * text_rect.height() / content_h).clamp(20.0_f32.min(bar.height()), bar.height()) } else { bar.height() };
        let thumb_room = (bar.height() - thumb_h).max(1.0);
        if br.pressed
            && let Some(p) = self.ctx.input.pointer {
                let top = bar.min.y + ed.view.scroll.y / max_y.max(1.0) * thumb_room;
                ed.view.thumb_grab = Some(if p.y >= top && p.y <= top + thumb_h { p.y - top } else { thumb_h * 0.5 });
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
        let tab = ed.tab();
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
        for row in rows_in_view(ed.view.scroll.y) {
            let line = ed.folds.line_of_row(row);
            let lv = line_view(&mut self.ctx.fonts, &mut ed.columns, &ed.lines, line, look, ed.view.scroll.x);
            widest = widest.max(lv.end_x());
        }
        let max_x = (widest + char_w * 4.0 - text_rect.width()).max(0.0);
        ed.view.scroll.x = ed.view.scroll.x.clamp(0.0, max_x);
        if std::mem::take(&mut ed.view.reveal) {
            let head = ed.primary_selection().head;
            let top = ed.folds.row_of_line(head.line) as f32 * row_h;
            if top < ed.view.scroll.y {
                ed.view.scroll.y = top;
            } else if top + row_h > ed.view.scroll.y + text_rect.height() {
                ed.view.scroll.y = (top + row_h - text_rect.height()).min(max_y.max(top));
            }
            let lv = line_view(&mut self.ctx.fonts, &mut ed.columns, &ed.lines, head.line, look, ed.view.scroll.x);
            let x = lv.x_of(head.ch);
            if x < ed.view.scroll.x {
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

        self.draw_code(ed, rect, &m, fs, first_row..last_row, focused, now, bar, thumb_h, thumb_room, max_y);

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

    /// The place under point `p`: on what an input method is composing, drawn over the text after
    /// the caret, the primary caret (never the text hidden under it).
    fn point_pos(&mut self, ed: &mut CodeEditor, m: &Metrics, p: Vec2) -> Pos {
        let on_preedit = ed.view.preedit.is_some() && ed.view.preedit_rect.is_some_and(|r| r.contains(p));
        if on_preedit { ed.primary_selection().head } else { ed.pos_at(&mut self.ctx.fonts, m, p) }
    }

    /// A press in the editor: on the gutter, folding; after a folded line, opening it; in the
    /// text, placing, adding or extending carets, or selecting a word or line.
    fn press(&mut self, ed: &mut CodeEditor, m: &Metrics, p: Vec2, now: f64, mods: crate::input::Modifiers) {
        ed.view.blink_start = now;
        // A drag that ended unseen (let go over a modal dialog, or while not drawn) is over
        ed.view.drag = None;
        let rows = ed.row_count();
        let row = ((p.y - m.text.min.y + ed.view.scroll.y) / m.row_h).floor().clamp(0.0, (rows - 1) as f32) as usize;
        let line = ed.folds.line_of_row(row);
        if m.gutter.contains(p) {
            if !ed.unfold(line) {
                ed.fold(line);
            }
            return;
        }
        if ed.folds.is_folded(line) {
            let lv = line_view(&mut self.ctx.fonts, &mut ed.columns, &ed.lines, line, m.look, ed.view.scroll.x);
            if p.x - m.text.min.x + ed.view.scroll.x > lv.end_x() + m.char_w * 0.5 {
                ed.unfold(line);
                return;
            }
        }
        let at = self.point_pos(ed, m, p);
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
            let head = ed.primary_selection().head;
            anchor = (head, head);
            ed.select_columns(head, at);
        } else if mods.shift {
            let a = ed.primary_selection().anchor;
            anchor = (a, a);
            let mut list = ed.sels.clone();
            list[ed.primary] = Selection::range(a, at);
            ed.set_selections(list, Some(ed.primary), false);
        } else {
            let mut list = keep.clone();
            list.push(Selection::caret(at));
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
        ed.view.drag = Some(Drag { anchor, keep, column, last: at });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_code(&mut self, ed: &mut CodeEditor, rect: Rect, m: &Metrics, fs: f32, rows: std::ops::Range<usize>, focused: bool, now: f64, bar: Rect, thumb_h: f32, thumb_room: f32, max_y: f32) {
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
        let x0 = m.text.min.x - ed.view.scroll.x;
        let blink_on = theme.reduce_motion || super::caret_on(now, ed.view.blink_start);
        let mut ime_rect = None;
        // Where the blocks starting on the lines in view end, found together
        let lines: Vec<usize> = rows.clone().map(|r| ed.folds.line_of_row(r)).collect();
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
            let line = lines[k];
            let y = m.text.min.y + row as f32 * m.row_h - ed.view.scroll.y;
            let lv = line_view(&mut self.ctx.fonts, &mut ed.columns, &ed.lines, line, m.look, ed.view.scroll.x);
            let p = &mut self.ctx.painter;
            if line == primary.head.line {
                p.rect(layer, text_clip, Rect::from_min_size(vec2(m.text.min.x, y), vec2(m.text.width(), m.row_h)), ct.current_line, 0.0);
            }
            // The selections reaching the part of this line laid out, found by halving: they're in
            // order and don't overlap, so their ends are in order too
            let (lo, hi) = (Pos::new(line, lv.bytes[lv.first]), Pos::new(line, lv.bytes[lv.last]));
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
            // Selections on this line (past its end when they go on to the next)
            for s in near.iter().filter(|s| !s.is_empty()) {
                let a = if s.from().line == line { lv.x_of(s.from().ch) } else { 0.0 };
                let b = if s.to().line == line { lv.x_of(s.to().ch) } else { lv.end_x() + m.char_w * 0.5 };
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
            let ty = y + ((m.row_h - lv.galley.line_height) * 0.5).round();
            let order = lv.span_order();
            for g in &lv.galley.glyphs {
                let (gx, i) = lv.place(g, order.as_deref());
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
            if ed.folds.is_folded(line) {
                let bx = Rect::from_min_size(vec2(x0 + lv.end_x() + m.char_w * 0.5, y + 2.0), vec2(m.char_w * 3.0, m.row_h - 4.0));
                p.rect_stroke(layer, text_clip, bx, ct.fold_marker, 3.0, thin);
                for k in 0..3 {
                    let c = vec2(bx.min.x + m.char_w * (0.5 + k as f32), bx.center().y);
                    p.rect(layer, text_clip, Rect::from_min_max(c - vec2(1.0, 1.0), c + vec2(1.0, 1.0)), ct.fold_marker, 1.0);
                }
            }
            // Squiggles under diagnostics
            for d in squiggles[k].iter().map(|&i| &ed.diagnostics[i]) {
                let a = if d.from.line == line { lv.x_of(d.from.ch) } else { 0.0 };
                let mut b = if d.to.line == line { lv.x_of(d.to.ch) } else { lv.end_x() };
                if b <= a {
                    b = a + m.char_w;
                }
                super::super::terminal::wavy_line(p, layer, text_clip, (x0 + a, x0 + b), y + m.row_h - 2.5, thin, ct.severity_color(d.severity));
            }
            // Carets
            if focused {
                let caret = |ch: usize| Rect::from_min_size(vec2(x0 + lv.x_of(ch) - 0.5, y), vec2(thin * 1.5, m.row_h));
                if primary.head.line == line {
                    ime_rect = Some(caret(primary.head.ch));
                }
                for s in near.iter().filter(|s| s.head >= lo && s.head <= hi) {
                    if blink_on && !(s.head == primary.head && ed.view.preedit.is_some()) {
                        p.rect(layer, text_clip, caret(s.head.ch), ct.caret, 0.0);
                    }
                }
            }
            // The gutter: the line's number, and a marker where a block folds
            let number = (line + 1).to_string();
            let ng = self.ctx.fonts.layout(&number, ed.font, fs, None);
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
            let g = self.ctx.fonts.layout(&pre, ed.font, fs, None);
            let at = vec2(cr.min.x, cr.min.y + ((m.row_h - g.line_height) * 0.5).round());
            let over = Rect::from_min_size(vec2(at.x, cr.min.y), vec2(g.size.x, m.row_h));
            ed.view.preedit_rect = Some(over);
            let p = &mut self.ctx.painter;
            p.rect(layer, text_clip, over, ct.bg, 0.0);
            p.text(layer, text_clip, at, &g, ct.text);
            p.rect(layer, text_clip, Rect::from_min_size(vec2(at.x, cr.max.y - 2.0), vec2(g.size.x, thin)), ct.text, 0.0);
        }
        // The scrollbar
        if max_y > 0.0 {
            let top = bar.min.y + ed.view.scroll.y / max_y * thumb_room;
            let color = if ed.view.thumb_grab.is_some() { theme.scrollbar_hovered } else { theme.scrollbar };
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
            h.ctx().fonts.line_height(FontId::DEFAULT, fs).round()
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
        h.ctx().fonts.line_height(FontId::DEFAULT, fs).round()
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
        let row_h = h.ctx().fonts.line_height(FontId::DEFAULT, fs).round();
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
            (f.measure("hel", FontId::DEFAULT, fs).x, f.measure("hell", FontId::DEFAULT, fs).x, f.measure("M", FontId::DEFAULT, fs).x)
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
        let char_w = h.ctx().fonts.measure("M", FontId::DEFAULT, fs).x;
        let digits = h.state().ed.line_count().to_string().len().max(2) as f32;
        let text_x = n.rect.min.x + digits * char_w + (row_h * 0.8).round() + 12.0 + 6.0;
        let before = h.state().ed.lines[at.line][..at.ch].to_string();
        let x = h.ctx().fonts.measure(&before, FontId::DEFAULT, fs).x;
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
            h.ctx().fonts.line_height(FontId::DEFAULT, fs).round()
        };
        // Somewhere in "world": its middle, from the text's start past the gutter
        let fs = h.ctx().theme.text_size;
        let w = h.ctx().fonts.measure(" wor", FontId::DEFAULT, fs).x;
        let gutter_end = {
            let char_w = h.ctx().fonts.measure("M", FontId::DEFAULT, fs).x;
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

    #[test]
    fn a_click_in_the_gutter_folds_the_block_and_another_opens_it() {
        let mut h = harness("fn a() {\n    x();\n    y();\n}\nz");
        let n = h.get(Role::Code, "main.rs");
        let row_h = {
            let fs = h.ctx().theme.text_size;
            h.ctx().fonts.line_height(FontId::DEFAULT, fs).round()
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
            (f.line_height(FontId::DEFAULT, fs).round(), f.measure("M", FontId::DEFAULT, fs).x)
        };
        let text_x = n.rect.min.x + 2.0 * char_w + (row_h * 0.8).round() + 12.0 + 6.0;
        h.drag_at(vec2(text_x + 1.0, n.rect.min.y + row_h * 0.5), vec2(n.rect.max.x - 40.0, n.rect.min.y + row_h * 1.5), 4);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("abc {\n  def"));
        h.shortcut(Modifiers::COMMAND, Key::K).shortcut(Modifiers::COMMAND, Key::Num0);
        assert_eq!(h.state().ed.folds().len(), 2);
        h.shortcut(Modifiers::COMMAND, Key::K).shortcut(Modifiers::COMMAND, Key::J);
        assert!(h.state().ed.folds().is_empty());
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
        let look = Look { font: FontId::DEFAULT, size: 14.0, char_w, tab };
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
        let row_h = h.ctx().fonts.line_height(FontId::DEFAULT, fs).round();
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
}
