//! Word wrap: a line wider than the view is broken into rows, after the spaces before a word
//! where it can be, otherwise at the column the view ends. Only the lines that wrap are kept,
//! with where each of their rows starts, in chunks of a few hundred with the rows before each
//! counted: the map between rows and lines is a search of them, and an edit adding or taking
//! away lines moves the chunks after it, never each wrapped line. Each line's width is kept
//! too, so a view made wider or narrower breaks again only the lines wider than it.

use super::fold::Folds;
use super::text;
use super::{CodeEditor, Pos};

/// Where the rows after the first of `line` start (bytes, cluster starts), its clusters laid
/// along columns `cols` wide with tabs `tab` columns to their stops: a row ends before a word
/// that would go past it, after the spaces before that word, or, when no space was passed since
/// the row started, at the cluster that would go past it. Spaces may reach one column past the
/// end of the row they end (where the view leaves room for the caret), and those past that
/// start the next row, so every place in the line is in view. Empty when the line fits in one
/// row.
pub fn wrap_breaks(line: &str, tab: usize, cols: usize) -> Vec<usize> {
    let (mut at, mut at_cols) = (Vec::new(), Vec::new());
    breaks_from(line, tab, cols, (0, 0), &mut at, &mut at_cols, None);
    at
}

/// A line changed in place: its first change's byte, where its last change ended before (in
/// the line as it was), and how many bytes longer it is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InPlace {
    pub from: usize,
    pub old_end: usize,
    pub delta: isize,
}

/// How a line was broken before an edit in place, from the row being broken again on: the
/// rows after it (their starts and columns, in the line as it was), the edit, and the line's
/// width and last tab then.
struct Before<'a> {
    breaks: &'a [usize],
    cols: &'a [usize],
    edit: InPlace,
    width: usize,
    last_tab: Option<usize>,
}

/// `wrap_breaks` from a row's start (`from`: its byte and column) on: the starts of the rows
/// after it pushed onto `breaks`, with their columns onto `break_cols`. Returns the line's
/// width in columns. Only the bytes from that row on are gone through, so a line kept broken
/// is broken again from the row before an edit to its end, not from its start; and with how
/// it was broken `before` an edit, only until a row starts where one did, moved by the edit
/// (2026-12-03: typing near a long line's start went through all the rest of it).
/// Returns the line's width, and where its last tab is.
fn breaks_from(line: &str, tab: usize, cols: usize, from: (usize, usize), breaks: &mut Vec<usize>, break_cols: &mut Vec<usize>, before: Option<Before>) -> (usize, Option<usize>) {
    let cols = cols.max(1);
    let tab_cols = super::text::tab_columns(tab);
    let bytes = line.as_bytes();
    // Where the row being laid out starts, and the place after the last spaces in it (and
    // whether a cluster surely starts there, whatever came before the character before it)
    let (mut row_byte, mut row_col) = from;
    let mut after_space: Option<(usize, usize, bool)> = None;
    let mut prev_space = false;
    let mut width = from.1;
    let mut walked = line.len();
    // (The last tab before the row: the last there was, when that's before it; otherwise
    // looked for, only when a tab was at or after it)
    let mut last_tab = match before.as_ref().map(|o| o.last_tab) {
        Some(Some(t)) if t >= from.0 => bytes[..from.0].iter().rposition(|&c| c == b'\t'),
        Some(t) => t,
        None => None,
    };
    // The rest as it was, once a row starts where one did: (its index in `before`, how many
    // columns further on it now is)
    let mut rejoined: Option<(usize, isize)> = None;
    text::each_cluster_sure(line, from.0, from.1, tab, |b, col, next, sure| {
        width = next;
        let space = matches!(bytes[b], b' ' | b'\t');
        if bytes[b] == b'\t' {
            last_tab = Some(b);
        }
        if !space && prev_space && b > row_byte {
            after_space = Some((b, col, sure));
        }
        // (Spaces hang one column over; a run of them longer than that wraps too)
        // (The row's width so far against the room: never `cols` added up, which overflows)
        let wide = next - row_col;
        let over = if space { wide > cols.saturating_add(1) } else { wide > cols };
        if over && b > row_byte {
            let (at, at_col, at_sure) = if space { (b, col, sure) } else { after_space.filter(|&(at, _, _)| at > row_byte).unwrap_or((b, col, sure)) };
            breaks.push(at);
            break_cols.push(at_col);
            row_byte = at;
            row_col = at_col;
            after_space = None;
            // A row starting where one did, past the edit, on a cluster that starts whatever
            // came before: the rest is laid out as it was, moved by the edit (its columns too,
            // when tabs still reach the same stops)
            if let Some(o) = &before
                && at_sure
                && let Some(was) = at.checked_add_signed(-o.edit.delta).filter(|&w| w > o.edit.old_end)
                && let Ok(k) = o.breaks.binary_search(&was)
            {
                let dc = at_col as isize - o.cols[k] as isize;
                if dc.rem_euclid(tab_cols as isize) == 0 || o.last_tab.is_none_or(|t| t < was) {
                    rejoined = Some((k, dc));
                    walked = at;
                    return false;
                }
            }
        }
        prev_space = space;
        true
    });
    super::count(super::Count::WrapBytes, walked.saturating_sub(from.0));
    if let (Some((k, dc)), Some(o)) = (rejoined, &before) {
        let moved = |v: usize, by: isize| v.saturating_add_signed(by);
        breaks.extend(o.breaks[k + 1..].iter().map(|&b| moved(b, o.edit.delta)));
        break_cols.extend(o.cols[k + 1..].iter().map(|&c| moved(c, dc)));
        let after = o.last_tab.filter(|&t| t > o.edit.old_end).map(|t| moved(t, o.edit.delta));
        return (moved(o.width, dc), after.or(last_tab));
    }
    (width, last_tab)
}

/// A wrapped line's rows' starts and columns, and its last tab (for tests to compare).
#[cfg(test)]
type Broken = (Vec<usize>, Vec<usize>, Option<usize>);

/// Wrapped lines kept together, about this many to a chunk (twice as many before one is split):
/// an edit adding or taking away lines moves the chunks after it, not each wrapped line, and
/// changes the counts of rows of its own chunk only (2026-12-03: each wrapped line after it was
/// moved, and all their rows counted again).
const CHUNK: usize = 256;

/// A line that wraps: where its rows after the first start (bytes, cluster starts), the
/// columns they start at (so it can be broken again from a row on), where its last tab is (a
/// line broken again from an edit until its rows start as they did needs to know whether tabs
/// follow), and whether it's shown (not hidden in a folded block).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Entry {
    breaks: Vec<usize>,
    cols: Vec<usize>,
    last_tab: Option<usize>,
    shown: bool,
}

impl Entry {
    /// The rows it takes past its first, as shown.
    fn rows(&self) -> usize {
        if self.shown { self.breaks.len() } else { 0 }
    }
}

/// Wrapped lines in order, their line numbers counted from `base`.
#[derive(Clone, Debug, Default)]
struct Chunk {
    base: usize,
    keys: Vec<usize>,
    entries: Vec<Entry>,
    /// The rows the shown ones before each take past their first, then all of them.
    cum: Vec<usize>,
}

impl Chunk {
    fn line(&self, j: usize) -> usize {
        self.base + self.keys[j]
    }

    fn first(&self) -> usize {
        self.line(0)
    }

    fn recount(&mut self) {
        super::count(super::Count::WrapSteps, self.entries.len());
        self.cum.clear();
        self.cum.push(0);
        let mut n = 0;
        for e in &self.entries {
            n += e.rows();
            self.cum.push(n);
        }
    }

    fn rows(&self) -> usize {
        self.cum.last().copied().unwrap_or(0)
    }
}

/// The rows the lines take wrapped `cols` columns wide.
#[derive(Clone, Debug, Default)]
pub(crate) struct Wrap {
    pub cols: usize,
    pub tab: usize,
    /// Each line's width in columns.
    widths: Vec<usize>,
    /// The lines that wrap, in order, in chunks.
    chunks: Vec<Chunk>,
    /// The rows the shown wrapped lines of the chunks before each take past their first, then
    /// those of all of them.
    before: Vec<usize>,
    /// The folds' generation which lines are shown was found with (None: not since the lines
    /// changed).
    counted: Option<u64>,
}

impl Wrap {
    /// `lines` wrapped `cols` columns wide.
    pub fn new(lines: &[String], tab: usize, cols: usize) -> Wrap {
        let widths = lines.iter().map(|l| super::line_width(l, tab)).collect();
        let mut w = Wrap { cols: cols.max(1), tab, widths, ..Wrap::default() };
        w.break_all(lines);
        w
    }

    /// Breaks the lines wider than the view again, `cols` columns wide.
    pub fn rewrap(&mut self, lines: &[String], cols: usize) {
        self.cols = cols.max(1);
        self.break_all(lines);
    }

    fn break_all(&mut self, lines: &[String]) {
        self.chunks.clear();
        let mut all = Vec::new();
        for l in 0..self.widths.len() {
            if self.widths[l] > self.cols
                && let Some(e) = self.rebreak(&lines[l], l, None, None, true)
            {
                all.push((l, e));
            }
        }
        self.build(all);
        self.index();
        self.counted = None;
    }

    /// The chunk `line` is in or would go in, and its place there (Err: where it would go).
    fn locate(&self, line: usize) -> (usize, Result<usize, usize>) {
        let c = self.chunks.partition_point(|ch| ch.first() <= line).saturating_sub(1);
        match self.chunks.get(c) {
            None => (0, Err(0)),
            Some(ch) if line < ch.base => (c, Err(0)),
            Some(ch) => (c, ch.keys.binary_search(&(line - ch.base))),
        }
    }

    fn entry(&self, line: usize) -> Option<&Entry> {
        let (c, at) = self.locate(line);
        at.ok().map(|j| &self.chunks[c].entries[j])
    }

    /// Puts in `line`'s entry, in place of one it has.
    fn put(&mut self, line: usize, e: Entry) {
        let (c, at) = self.locate(line);
        let Some(ch) = self.chunks.get_mut(c) else {
            let mut ch = Chunk { base: line, keys: vec![0], entries: vec![e], cum: Vec::new() };
            ch.recount();
            self.chunks.push(ch);
            return;
        };
        match at {
            Ok(j) => ch.entries[j] = e,
            Err(j) => {
                if line < ch.base {
                    let d = ch.base - line;
                    ch.keys.iter_mut().for_each(|k| *k += d);
                    ch.base = line;
                }
                ch.keys.insert(j, line - ch.base);
                ch.entries.insert(j, e);
            }
        }
        if ch.entries.len() > 2 * CHUNK {
            let mut next = Chunk { base: ch.base, keys: ch.keys.split_off(CHUNK), entries: ch.entries.split_off(CHUNK), cum: Vec::new() };
            next.recount();
            self.chunks.insert(c + 1, next);
        }
        self.chunks[c].recount();
    }

    /// Takes out the entries of lines `from..=to`.
    fn remove_lines(&mut self, from: usize, to: usize) {
        let mut c = self.chunks.partition_point(|ch| ch.first() < from).saturating_sub(1);
        while c < self.chunks.len() && self.chunks[c].first() <= to {
            let ch = &mut self.chunks[c];
            let a = ch.keys.partition_point(|&k| ch.base + k < from);
            let b = ch.keys.partition_point(|&k| ch.base + k <= to);
            if a < b {
                super::count(super::Count::WrapLines, b - a);
                ch.keys.drain(a..b);
                ch.entries.drain(a..b);
                if ch.entries.is_empty() {
                    self.chunks.remove(c);
                    continue;
                }
                ch.recount();
            }
            c += 1;
        }
    }

    /// Moves the entries of lines `from` on by `delta` lines (none are where they go).
    fn shift(&mut self, from: usize, delta: isize) {
        if delta == 0 {
            return;
        }
        let c0 = self.chunks.partition_point(|ch| ch.first() < from);
        if let Some(ch) = c0.checked_sub(1).map(|c| &mut self.chunks[c]) {
            let j = ch.keys.partition_point(|&k| ch.base + k < from);
            if j < ch.keys.len() {
                super::count(super::Count::WrapSteps, ch.keys.len());
                // (From its first line, so none goes below it)
                let first = ch.keys[0];
                ch.keys.iter_mut().for_each(|k| *k -= first);
                ch.base += first;
                ch.keys[j..].iter_mut().for_each(|k| *k = k.saturating_add_signed(delta));
            }
        }
        super::count(super::Count::WrapSteps, self.chunks.len() - c0);
        for ch in &mut self.chunks[c0..] {
            match ch.base.checked_add_signed(delta) {
                Some(b) => ch.base = b,
                None => {
                    let first = ch.keys[0];
                    ch.keys.iter_mut().for_each(|k| *k -= first);
                    ch.base = (ch.base + first).saturating_add_signed(delta);
                }
            }
        }
    }

    /// Counts the rows before each chunk again, and evens out chunks left small.
    fn index(&mut self) {
        let entries: usize = self.chunks.iter().map(|c| c.entries.len()).sum();
        if self.chunks.len() > 2 * entries.div_ceil(CHUNK) + 4 {
            self.rechunk();
        }
        super::count(super::Count::WrapSteps, self.chunks.len());
        self.before.clear();
        self.before.push(0);
        let mut n = 0;
        for ch in &self.chunks {
            n += ch.rows();
            self.before.push(n);
        }
    }

    /// Every entry, in order, taken out.
    fn take_all(&mut self) -> Vec<(usize, Entry)> {
        let mut all = Vec::new();
        for ch in std::mem::take(&mut self.chunks) {
            all.extend(ch.keys.iter().map(|k| ch.base + k).zip(ch.entries));
        }
        all
    }

    fn rechunk(&mut self) {
        let all = self.take_all();
        self.build(all);
    }

    /// The chunks of `all` (in order, none there before).
    fn build(&mut self, all: Vec<(usize, Entry)>) {
        super::count(super::Count::WrapSteps, all.len());
        let mut it = all.into_iter().peekable();
        while it.peek().is_some() {
            let part: Vec<(usize, Entry)> = it.by_ref().take(CHUNK).collect();
            let base = part[0].0;
            let (keys, entries) = part.into_iter().map(|(l, e)| (l - base, e)).unzip();
            let mut ch = Chunk { base, keys, entries, cum: Vec::new() };
            ch.recount();
            self.chunks.push(ch);
        }
    }

    /// Puts in `added` (in order, lines with no entry): one at a time when they're few,
    /// otherwise all the chunks made again.
    fn put_all(&mut self, added: Vec<(usize, Entry)>) {
        if added.len() <= CHUNK {
            for (l, e) in added {
                self.put(l, e);
            }
            return;
        }
        let had = self.take_all();
        let mut all = Vec::with_capacity(had.len() + added.len());
        let (mut a, mut b) = (had.into_iter().peekable(), added.into_iter().peekable());
        while let (Some(x), Some(y)) = (a.peek(), b.peek()) {
            all.push(if x.0 < y.0 { a.next() } else { b.next() }.unwrap_or_default());
        }
        all.extend(a.chain(b));
        self.build(all);
    }

    /// Line `l` (`line`) broken again and measured (its width kept): from the row before the
    /// edit on when it was changed in place (`edited`) and broken before (`was`, the bytes
    /// before the edit unchanged), until its rows start as they did; otherwise whole. Shown as
    /// it was, or as `shown` says when it didn't wrap. None when it fits in a row.
    fn rebreak(&mut self, line: &str, l: usize, was: Option<Entry>, edited: Option<InPlace>, shown: bool) -> Option<Entry> {
        let shown = was.as_ref().map_or(shown, |e| e.shown);
        let Entry { breaks: mut at, cols: mut at_cols, last_tab, .. } = was.unwrap_or_default();
        let old = at.len();
        let edited = edited.filter(|_| at_cols.len() == old);
        // (From the row before the one the edit is in: that row's end may hang on what was
        // edited at the next one's start)
        let row = edited.map_or(0, |e| at.partition_point(|&b| b <= e.from).saturating_sub(1));
        let (tail, tail_cols) = (at.split_off(row), at_cols.split_off(row));
        let from = if row == 0 { (0, 0) } else { (at[row - 1], at_cols[row - 1]) };
        let width = self.widths.get(l).copied().unwrap_or(0);
        let before = edited.map(|edit| Before { breaks: &tail, cols: &tail_cols, edit, width, last_tab });
        let (width, last_tab) = breaks_from(line, self.tab, self.cols, from, &mut at, &mut at_cols, before);
        if l < self.widths.len() {
            self.widths[l] = width;
        }
        (!at.is_empty()).then_some(Entry { breaks: at, cols: at_cols, last_tab, shown })
    }

    /// Edits were made: each replaced lines `from..=to` (as they were) with `delta` more
    /// (`edits`, in order), and `touched` are the lines they left changed (as `lines` are now,
    /// in order), each with how it changed when in place. Only those are measured and broken
    /// again, a line changed in place from the row before its edit on, and the lines between
    /// keep theirs, moved (2026-12-03: every line from the first edit's to the last's was broken
    /// again, so two carets far apart went through all the lines between at each keystroke).
    /// `folds` are as the edits left them, `generation` was theirs before, and `opened` says
    /// whether the edits opened one: otherwise which lines are shown is kept as it was, moved.
    pub fn edited(&mut self, lines: &[String], edits: &[(usize, usize, isize)], touched: &[(usize, Option<InPlace>)], folds: &Folds, generation: u64, opened: bool) {
        let fresh = self.counted == Some(generation) && !opened;
        if edits.iter().any(|e| e.2 != 0) {
            // The lines replaced, edits that share a line taken together: (first, last, how
            // many more), and whether a line changed in place, which keeps its rows to break
            // again from
            let mut groups: Vec<(usize, usize, isize, bool)> = Vec::new();
            for &(from, to, delta) in edits {
                match groups.last_mut() {
                    Some(g) if from <= g.1 => {
                        g.1 = g.1.max(to);
                        g.2 += delta;
                        g.3 &= from == to && delta == 0 && to == g.0;
                    }
                    _ => groups.push((from, to, delta, from == to && delta == 0)),
                }
            }
            let old = std::mem::take(&mut self.widths);
            let mut widths = Vec::with_capacity(lines.len());
            let mut l = 0;
            for &(from, to, delta, in_place) in &groups {
                widths.extend_from_slice(&old[l.min(old.len())..from.min(old.len())]);
                if in_place {
                    widths.push(old.get(from).copied().unwrap_or(0));
                } else {
                    widths.resize(widths.len() + (to - from + 1).saturating_add_signed(delta), 0);
                }
                l = to + 1;
            }
            widths.extend_from_slice(&old[l.min(old.len())..]);
            widths.resize(lines.len(), 0);
            self.widths = widths;
            // (From the last: moving the lines after one leaves those before it where they are)
            for &(from, to, delta, in_place) in groups.iter().rev() {
                if !in_place {
                    self.remove_lines(from, to);
                }
                self.shift(to + 1, delta);
            }
        }
        // Each line touched broken again: an entry it had changed where it is (an empty one
        // taken out after), new ones put in after
        let (mut changed, mut added) = (Vec::new(), Vec::new());
        for &(l, at) in touched {
            super::count(super::Count::WrapLines, 1);
            let Some(line) = lines.get(l) else { continue };
            let (c, pos) = self.locate(l);
            let was = pos.ok().map(|j| std::mem::take(&mut self.chunks[c].entries[j]));
            let now = self.rebreak(line, l, was, at, !folds.is_hidden(l));
            match (pos, now) {
                (Ok(j), now) => {
                    self.chunks[c].entries[j] = now.unwrap_or_default();
                    changed.push(c);
                }
                (Err(_), Some(e)) => added.push((l, e)),
                (Err(_), None) => {}
            }
        }
        changed.dedup();
        for &c in changed.iter().rev() {
            let ch = &mut self.chunks[c];
            if ch.entries.iter().any(|e| e.breaks.is_empty()) {
                let (keys, entries) = std::mem::take(&mut ch.keys).into_iter().zip(std::mem::take(&mut ch.entries)).filter(|(_, e)| !e.breaks.is_empty()).unzip();
                (ch.keys, ch.entries) = (keys, entries);
            }
            if ch.entries.is_empty() {
                self.chunks.remove(c);
            } else {
                ch.recount();
            }
        }
        self.put_all(added);
        self.index();
        self.counted = fresh.then(|| folds.generation());
    }

    /// Finds which wrapped lines are shown again, when the folds or the lines changed since.
    pub fn count_shown(&mut self, folds: &Folds) {
        if self.counted == Some(folds.generation()) {
            return;
        }
        for ch in &mut self.chunks {
            super::count(super::Count::WrapLines, ch.entries.len());
            let base = ch.base;
            for (k, e) in ch.keys.iter().zip(&mut ch.entries) {
                e.shown = !folds.is_hidden(base + k);
            }
        }
        self.rechunk();
        self.index();
        self.counted = Some(folds.generation());
    }

    /// Where the rows after the first of `line` start (empty: it takes one row).
    pub fn starts(&self, line: usize) -> &[usize] {
        self.entry(line).map_or(&[], |e| e.breaks.as_slice())
    }

    /// How many rows the `line_count` lines take.
    pub fn row_count(&self, folds: &Folds, line_count: usize) -> usize {
        folds.row_count(line_count) + self.before.last().copied().unwrap_or(0)
    }

    /// The rows the wrapped lines shown before `line` take past their first.
    fn extra_before(&self, line: usize) -> usize {
        if self.chunks.is_empty() {
            return 0;
        }
        let (c, Ok(j) | Err(j)) = self.locate(line);
        self.before[c] + self.chunks[c].cum[j]
    }

    /// The row the `seg`th row of `line` is (a line hidden in a fold: the row folded at).
    pub fn row_of(&self, folds: &Folds, line: usize, seg: usize) -> usize {
        let (line, seg) = match folds.hiding_block(line) {
            Some(f) => (f.start, 0),
            None => (line, seg),
        };
        folds.row_of_line(line) + self.extra_before(line) + seg.min(self.starts(line).len())
    }

    /// The line row `row` shows, and which of its rows it is.
    pub fn at_row(&self, folds: &Folds, row: usize) -> (usize, usize) {
        let count = |n: usize, at: &dyn Fn(usize) -> bool| {
            let (mut lo, mut hi) = (0, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                if at(mid) { lo = mid + 1 } else { hi = mid }
            }
            lo
        };
        // The last shown wrapped line starting at or before the row: in the last chunk whose
        // first line would start there, or before it
        let c = count(self.chunks.len(), &|c| folds.row_of_line(self.chunks[c].first()) + self.before[c] <= row);
        let found = c.checked_sub(1).and_then(|c| {
            let ch = &self.chunks[c];
            let j = count(ch.entries.len(), &|j| folds.row_of_line(ch.line(j)) + self.before[c] + ch.cum[j] <= row);
            (0..j).rev().find(|&j| ch.entries[j].shown).map(|j| (c, j)).or_else(|| {
                let units = self.before[c];
                let p = self.before.partition_point(|&b| b < units).checked_sub(1).filter(|_| units > 0)?;
                let ch = &self.chunks[p];
                (0..ch.entries.len()).rev().find(|&j| ch.entries[j].shown).map(|j| (p, j))
            })
        });
        let Some((c, j)) = found else { return (folds.line_of_row(row), 0) };
        let ch = &self.chunks[c];
        let (line, before) = (ch.line(j), self.before[c] + ch.cum[j]);
        let n = ch.entries[j].breaks.len();
        let s = folds.row_of_line(line) + before;
        if row <= s + n {
            return (line, row - s);
        }
        (folds.line_of_row(row - before - n), 0)
    }

    /// Every wrapped line: its rows' starts and columns, and its last tab.
    #[cfg(test)]
    fn map(&self) -> std::collections::BTreeMap<usize, Broken> {
        self.chunks.iter().flat_map(|ch| ch.keys.iter().zip(&ch.entries).map(|(k, e)| (ch.base + k, (e.breaks.clone(), e.cols.clone(), e.last_tab)))).collect()
    }
}

impl CodeEditor {
    /// Wraps the lines `cols` columns wide (None: no wrapping), breaking them again only when
    /// that or the tab width changed.
    pub(crate) fn set_wrap_columns(&mut self, cols: Option<usize>) {
        // (Tabs no wider than a row: `shown_tab`)
        let tab = cols.map_or(self.tab(), |c| self.tab().min(c.max(1)));
        match (cols, &mut self.wrapping) {
            (None, w) => *w = None,
            (Some(c), Some(w)) if w.tab == tab => {
                if w.cols != c.max(1) {
                    w.rewrap(&self.lines, c);
                }
            }
            (Some(c), w) => *w = Some(Wrap::new(&self.lines, tab, c)),
        }
        self.count_wrapped();
    }

    /// Counts the wrapped lines shown again, after the folds or the lines changed.
    pub(crate) fn count_wrapped(&mut self) {
        if let Some(w) = &mut self.wrapping {
            w.count_shown(&self.folds);
        }
    }

    /// The line row `row` shows, and which of its rows it is (0 when not wrapped).
    pub(crate) fn row_line(&self, row: usize) -> (usize, usize) {
        match &self.wrapping {
            Some(w) => w.at_row(&self.folds, row),
            None => (self.folds.line_of_row(row), 0),
        }
    }

    /// Which of its line's rows `at` is on: a place where a row starts is on that row.
    pub(crate) fn segment_of(&self, at: Pos) -> usize {
        self.wrapping.as_ref().map_or(0, |w| w.starts(at.line).partition_point(|&b| b <= at.ch))
    }

    /// Which of its line's rows `s`'s head is on: the row before when it's at a row's start
    /// with `up`.
    pub(crate) fn head_segment(&self, s: &super::Selection) -> usize {
        let seg = self.segment_of(s.head);
        let at_start = seg > 0 && self.wrapping.as_ref().is_some_and(|w| w.starts(s.head.line).get(seg - 1) == Some(&s.head.ch));
        if s.up && at_start { seg - 1 } else { seg }
    }

    /// The row `s`'s head is on (see `head_segment`).
    pub(crate) fn head_row(&self, s: &super::Selection) -> usize {
        match &self.wrapping {
            Some(w) => w.row_of(&self.folds, s.head.line, self.head_segment(s)),
            None => self.folds.row_of_line(s.head.line),
        }
    }

    /// The row `at` is on.
    pub(crate) fn row_of_pos(&self, at: Pos) -> usize {
        match &self.wrapping {
            Some(w) => w.row_of(&self.folds, at.line, self.segment_of(at)),
            None => self.folds.row_of_line(at.line),
        }
    }

    /// The bytes the `seg`th row of `line` shows, and whether it's the line's last row.
    pub(crate) fn segment(&self, line: usize, seg: usize) -> (usize, usize, bool) {
        let len = self.lines[line].len();
        let starts = self.wrapping.as_ref().map_or(&[][..], |w| w.starts(line));
        let from = if seg == 0 { 0 } else { starts.get(seg - 1).copied().unwrap_or(len) };
        match starts.get(seg) {
            Some(&to) => (from, to, false),
            None => (from, len, true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::FoldRange;

    #[test]
    fn a_line_breaks_after_the_spaces_before_a_word_or_inside_a_word_too_long() {
        assert_eq!(wrap_breaks("short", 4, 10), Vec::<usize>::new());
        // "aaa bbb ccc" 5 wide: "aaa " then "bbb " then "ccc"
        assert_eq!(wrap_breaks("aaa bbb ccc", 4, 5), vec![4, 8]);
        // A space hangs past the end rather than starting a row
        assert_eq!(wrap_breaks("abcde fgh", 4, 5), vec![6]);
        // A run of spaces longer than that wraps (2026-12-03: the caret after trailing spaces
        // was out of view, with nothing to scroll across)
        assert_eq!(wrap_breaks("abcd    efgh", 4, 5), vec![6, 8]);
        assert_eq!(wrap_breaks("ab          ", 4, 4), vec![5, 10]);
        // No space to break at: at the column
        assert_eq!(wrap_breaks("abcdefghij", 4, 4), vec![4, 8]);
        // A tab counts to its stop
        assert_eq!(wrap_breaks("\tab cd", 4, 6), vec![4]);
        // Letters with marks are one column each, and never split
        let accented = "e\u{301}e\u{301}e\u{301}";
        assert_eq!(wrap_breaks(accented, 4, 2), vec![6]);
    }

    fn lines(text: &str) -> Vec<String> {
        text.split('\n').map(String::from).collect()
    }

    #[test]
    fn rows_map_to_lines_and_back_past_wrapped_lines_and_folds() {
        // Line 1 takes three rows, line 5 two
        let l = lines("a\nxx yy zz\nb {\n  c\n}\nlong line\nd");
        let mut folds = Folds::default();
        folds.map_rows(l.len());
        let mut w = Wrap::new(&l, 4, 4);
        w.count_shown(&folds);
        assert_eq!(w.starts(1), &[3, 6]);
        assert_eq!(w.starts(5), &[5]);
        assert_eq!(w.row_count(&folds, l.len()), 10);
        let rows: Vec<(usize, usize)> = (0..10).map(|r| w.at_row(&folds, r)).collect();
        assert_eq!(rows, vec![(0, 0), (1, 0), (1, 1), (1, 2), (2, 0), (3, 0), (4, 0), (5, 0), (5, 1), (6, 0)]);
        for (r, &(line, seg)) in rows.iter().enumerate() {
            assert_eq!(w.row_of(&folds, line, seg), r);
        }
        // Folded from line 0 to 5, the wrapped lines hidden take no rows
        folds.set(vec![FoldRange { start: 0, end: 5 }], l.len());
        w.count_shown(&folds);
        assert_eq!(w.row_count(&folds, l.len()), 2);
        assert_eq!((w.at_row(&folds, 0), w.at_row(&folds, 1)), ((0, 0), (6, 0)));
        assert_eq!(w.row_of(&folds, 5, 1), 0, "a hidden line is on the row folded at");
    }

    #[test]
    fn an_edit_breaks_again_only_the_lines_it_changed_and_moves_those_after() {
        let mut l = lines("aaaa bbbb\nc\ndddd eeee");
        let mut w = Wrap::new(&l, 4, 5);
        assert_eq!((w.starts(0), w.starts(2)), (&[5][..], &[5][..]));
        // Line 1 becomes three lines, one of them wide
        l.splice(1..2, ["c".to_string(), "ffff gggg".to_string(), "h".to_string()]);
        w.edited(&l, &[(1, 1, 2)], &[(1, None), (2, None), (3, None)], &Folds::default(), 0, false);
        let fresh = Wrap::new(&l, 4, 5);
        assert_eq!(w.map(), fresh.map());
        assert_eq!(w.widths, fresh.widths);
        // And joined back
        l.splice(1..4, ["c".to_string()]);
        w.edited(&l, &[(1, 3, -2)], &[(1, None)], &Folds::default(), 0, false);
        assert_eq!(w.map(), Wrap::new(&l, 4, 5).map());
        // Narrower, then wider
        w.rewrap(&l, 3);
        assert_eq!(w.map(), Wrap::new(&l, 4, 3).map());
        w.rewrap(&l, 40);
        assert!(w.map().is_empty());
    }

    /// Any column count, however large, wraps nothing it shouldn't and never overflows
    /// (2026-12-03: `usize::MAX` columns overflowed adding them up).
    #[test]
    fn a_huge_column_count_breaks_nothing_and_never_overflows() {
        for line in [" ", "  ", "a b", "word", "\t\tx"] {
            for cols in [usize::MAX, usize::MAX - 1] {
                assert_eq!(wrap_breaks(line, 4, cols), Vec::<usize>::new(), "{line:?} {cols}");
            }
        }
    }

    /// Typing in a wrapped line near the top of a file of many wrapped lines goes through only
    /// the lines it changed, its row counts kept as a fresh map counts them (2026-12-03: every
    /// wrapped line after the edit was moved and counted again, each keystroke).
    #[test]
    fn typing_in_a_wrapped_file_goes_through_only_the_lines_it_changes() {
        use super::super::{Change, Count, take_count};
        let long = "word ".repeat(12);
        let mut e = CodeEditor::new(&vec![long.as_str(); 10_000].join("\n"));
        e.set_wrap_columns(Some(20));
        let check = |e: &CodeEditor| {
            let mut fresh = Wrap::new(&e.lines, e.tab(), 20);
            fresh.count_shown(&e.folds);
            let w = e.wrapping.as_ref().unwrap();
            let rows = fresh.row_count(&e.folds, e.lines.len());
            assert_eq!(w.row_count(&e.folds, e.lines.len()), rows);
            for row in [0, 1, 2, 3, 4, 5, 7, 100, rows / 2, rows - 1] {
                assert_eq!(w.at_row(&e.folds, row), fresh.at_row(&e.folds, row), "row {row}");
            }
            for line in [0, 1, 2, 5000, 9999] {
                assert_eq!(w.row_of(&e.folds, line, 1), fresh.row_of(&e.folds, line, 1), "line {line}");
            }
        };
        let mut at = 0;
        for (k, typed) in ["x", "yy", " ", &"z".repeat(30), "q"].into_iter().enumerate() {
            take_count(Count::WrapLines);
            e.apply_edit(vec![Change::insert(Pos::new(0, at), typed)], Vec::new(), k as f64);
            at += typed.len();
            e.count_wrapped();
            let n = take_count(Count::WrapLines);
            assert!(n < 100, "{typed:?}: went through {n} wrapped lines");
            check(&e);
        }
        // A line no longer wrapping, and one wrapping again, keep the counts too
        e.apply_edit(vec![Change::new(Pos::new(1, 0), Pos::new(1, e.lines[1].len()), "short")], Vec::new(), 10.0);
        e.count_wrapped();
        check(&e);
        e.apply_edit(vec![Change::new(Pos::new(1, 0), Pos::new(1, 5), long.as_str())], Vec::new(), 11.0);
        e.count_wrapped();
        check(&e);
    }

    /// Typing near the end of a very long wrapped line measures and breaks only from the row
    /// before the edit on, never the whole line again, and leaves the rows as breaking it whole
    /// does (2026-12-03: each keystroke went through the whole line twice).
    #[test]
    fn typing_near_the_end_of_a_long_wrapped_line_goes_through_only_its_end() {
        use super::super::{Change, Count, take_count};
        let line = "word ".repeat(400_000);
        let mut e = CodeEditor::new(&format!("{line}\nafter"));
        e.set_wrap_columns(Some(20));
        let len = e.lines[0].len();
        for (k, (at, typed)) in [(len - 3, "x"), (len - 50, "yy "), (len - 200, "\t"), (len, "zzzz")].into_iter().enumerate() {
            take_count(Count::WrapBytes);
            e.apply_edit(vec![Change::insert(Pos::new(0, at), typed)], Vec::new(), k as f64);
            e.count_wrapped();
            let n = take_count(Count::WrapBytes);
            assert!(n < 2_000, "{typed:?} at {at}: went through {n} bytes");
            let w = e.wrapping.as_ref().unwrap();
            assert_eq!(w.starts(0), wrap_breaks(&e.lines[0], e.tab(), 20).as_slice(), "{typed:?}");
            assert_eq!(w.widths[0], super::super::line_width(&e.lines[0], e.tab()));
        }
    }

    /// Typing near the start of a very long wrapped line breaks it again only until its rows
    /// start where they did, moved by what was typed (2026-12-03: each keystroke went through
    /// all the rest of the line); and typing at two carets far apart goes through only their
    /// lines (2026-12-03: every line between them was broken again).
    #[test]
    fn typing_goes_through_only_the_rows_and_lines_it_changes() {
        use super::super::{Change, Count, take_count};
        // (Words of many lengths, as text has: rows of words all the same length could take
        // one word fewer from an edit on, every row after it changed)
        let mut rng = super::super::text::TestRng(0x9e37_79b9_7f4a_7c15);
        let mut line = String::new();
        while line.len() < 2_000_000 {
            line.push_str(&"w".repeat(1 + rng.r(9)));
            line.push(' ');
        }
        let mut e = CodeEditor::new(&format!("{line}\nafter"));
        e.set_wrap_columns(Some(20));
        for (k, (at, typed)) in [(10, "x"), (3, "yy"), (40, "\t"), (0, "zzzz"), (77, "a\tb"), (12, "\t")].into_iter().enumerate() {
            take_count(Count::WrapBytes);
            e.apply_edit(vec![Change::insert(Pos::new(0, at), typed)], Vec::new(), k as f64);
            let n = take_count(Count::WrapBytes);
            assert!(n < 2_000, "{typed:?} at {at}: went through {n} bytes");
            let w = e.wrapping.as_ref().unwrap();
            assert_eq!(w.starts(0), wrap_breaks(&e.lines[0], e.tab(), 20).as_slice(), "{typed:?}");
            assert_eq!(w.widths[0], super::super::line_width(&e.lines[0], e.tab()));
        }
        let long = "word ".repeat(12);
        let mut e = CodeEditor::new(&vec![long.as_str(); 20_000].join("\n"));
        e.set_wrap_columns(Some(20));
        take_count(Count::WrapLines);
        take_count(Count::WrapBytes);
        e.apply_edit(vec![Change::insert(Pos::new(0, 3), "x"), Change::insert(Pos::new(19_999, 3), "x")], Vec::new(), 0.0);
        let (lines, bytes) = (take_count(Count::WrapLines), take_count(Count::WrapBytes));
        assert!(lines < 10 && bytes < 1_000, "went through {lines} lines, {bytes} bytes");
        assert_eq!(e.wrapping.as_ref().unwrap().map(), Wrap::new(&e.lines, e.tab(), 20).map());
    }

    /// Random edits of several changes, splitting, joining and changing lines in place, of
    /// random text (tabs, marks, joiners, flags), at random widths: the map kept up to date is
    /// always the one made fresh.
    #[test]
    fn random_edits_keep_the_map_a_fresh_one_makes() {
        use super::super::Change;
        use super::super::text::TestRng;
        let mut rng = TestRng(0x2545_f491_4f6c_dd1d);
        let pieces = ["a", "word ", " ", "\t", "\n", "e\u{301}", "\u{301}", "\u{1F1FA}", "\u{1F1FA}\u{1F1F8}", "\u{200d}", "字", "x\ny", ""];
        for seed in 0..120 {
            let text: Vec<String> = (0..1 + rng.r(6)).map(|_| if rng.r(3) == 0 { let n = 1 + rng.r(300); rng.line(n) } else { "word ".repeat(rng.r(20)) }).collect();
            let mut e = CodeEditor::new(&text.join("\n"));
            e.tab_width = 1 + rng.r(8);
            let cols = 1 + rng.r(14);
            e.set_wrap_columns(Some(cols));
            for step in 0..30 {
                // Changes in order, not overlapping, each within a line or across a few
                let mut changes = Vec::new();
                let mut at = Pos::new(0, 0);
                for _ in 0..1 + rng.r(3) {
                    let line = (at.line + rng.r(3)).min(e.lines.len() - 1);
                    let ch = |rng: &mut TestRng, l: &str, from: usize| {
                        let mut c = from + rng.r(l.len().saturating_sub(from) + 1);
                        while !l.is_char_boundary(c) {
                            c -= 1;
                        }
                        c.max(from)
                    };
                    let from_ch = ch(&mut rng, &e.lines[line], if line == at.line { at.ch } else { 0 });
                    let from = Pos::new(line, from_ch);
                    let to_line = (line + rng.r(2) * rng.r(3)).min(e.lines.len() - 1);
                    let to = Pos::new(to_line, ch(&mut rng, &e.lines[to_line], if to_line == line { from_ch } else { 0 }));
                    let typed: String = (0..rng.r(4)).map(|_| pieces[rng.r(pieces.len())]).collect();
                    changes.push(Change::new(from, to, typed));
                    at = to;
                }
                e.apply_edit(changes.clone(), Vec::new(), (seed * 100 + step) as f64);
                let w = e.wrapping.as_ref().unwrap();
                let fresh = Wrap::new(&e.lines, w.tab, cols);
                assert_eq!((w.map(), &w.widths), (fresh.map(), &fresh.widths), "seed {seed} step {step}: {changes:?}");
            }
        }
    }

    /// Many wrapped lines (so chunks split, empty and are made again), blocks folded and
    /// opened, and edits adding, taking away and changing lines: the map, which lines are
    /// shown, and the rows found from it are always those of a fresh map.
    #[test]
    fn random_edits_and_folds_over_many_wrapped_lines_keep_the_rows_a_fresh_map_finds() {
        use super::super::Change;
        use super::super::text::TestRng;
        let mut rng = TestRng(0x6a09_e667_f3bc_c908);
        let block = |rng: &mut TestRng| format!("fn f() {{\n{}\n}}", (0..1 + rng.r(4)).map(|_| format!("    {}", "word ".repeat(rng.r(9)))).collect::<Vec<_>>().join("\n"));
        for seed in 0..6 {
            let text: Vec<String> = (0..300 + rng.r(300)).map(|_| block(&mut rng)).collect();
            let mut e = CodeEditor::new(&text.join("\n"));
            let cols = 8 + rng.r(10);
            e.set_wrap_columns(Some(cols));
            for step in 0..60 {
                let n = e.lines.len();
                match rng.r(6) {
                    0 => {
                        let l = rng.r(n);
                        e.fold(l);
                    }
                    1 => {
                        let l = rng.r(n);
                        e.unfold(l);
                    }
                    _ => {
                        // Changes in order: Enter, joins, pastes of many lines, typing, deleting blocks
                        let mut changes = Vec::new();
                        let mut line = 0;
                        for _ in 0..1 + rng.r(4) {
                            line += rng.r(n / 3 + 1);
                            if line >= n {
                                break;
                            }
                            let to = (line + rng.r(3) * rng.r(40)).min(n - 1);
                            let typed = match rng.r(4) {
                                0 => "\n".to_string(),
                                1 => (0..rng.r(700)).map(|_| block(&mut rng)).collect::<Vec<_>>().join("\n"),
                                2 => "word word ".to_string(),
                                _ => String::new(),
                            };
                            let end = if to == line { rng.r(e.lines[to].len() + 1) } else { e.lines[to].len() };
                            let end = (0..=end).rev().find(|&c| e.lines[to].is_char_boundary(c)).unwrap_or(0);
                            changes.push(Change::new(Pos::new(line, 0), Pos::new(to, end), typed));
                            line = to + 1;
                        }
                        if !changes.is_empty() {
                            e.apply_edit(changes, Vec::new(), (seed * 100 + step) as f64);
                        }
                    }
                }
                e.count_wrapped();
                let w = e.wrapping.as_ref().unwrap();
                let mut fresh = Wrap::new(&e.lines, w.tab, cols);
                fresh.count_shown(&e.folds);
                assert_eq!((w.map(), &w.widths), (fresh.map(), &fresh.widths), "seed {seed} step {step}");
                let rows = fresh.row_count(&e.folds, e.lines.len());
                assert_eq!(w.row_count(&e.folds, e.lines.len()), rows, "seed {seed} step {step}");
                for _ in 0..40 {
                    let row = rng.r(rows);
                    assert_eq!(w.at_row(&e.folds, row), fresh.at_row(&e.folds, row), "seed {seed} step {step} row {row}");
                    let line = rng.r(e.lines.len());
                    assert_eq!(w.row_of(&e.folds, line, 1), fresh.row_of(&e.folds, line, 1), "seed {seed} step {step} line {line}");
                }
            }
        }
    }

    /// Enter and a join at the top of a file of many wrapped lines move the chunks of them
    /// after it, never each one (2026-12-03: every wrapped line after it was moved, and all
    /// their rows counted again).
    #[test]
    fn enter_at_the_top_of_many_wrapped_lines_moves_chunks_not_lines() {
        use super::super::{Change, Count, take_count};
        let long = "word ".repeat(12);
        let mut e = CodeEditor::new(&vec![long.as_str(); 100_000].join("\n"));
        e.set_wrap_columns(Some(20));
        for (k, change) in [Change::insert(Pos::new(0, 3), "\n"), Change::new(Pos::new(0, 3), Pos::new(1, 0), ""), Change::insert(Pos::new(50, 0), "a\nb\n")].into_iter().enumerate() {
            take_count(Count::WrapLines);
            take_count(Count::WrapSteps);
            e.apply_edit(vec![change], Vec::new(), k as f64);
            e.count_wrapped();
            let (lines, steps) = (take_count(Count::WrapLines), take_count(Count::WrapSteps));
            assert!(lines < 10 && steps < 5_000, "edit {k}: {lines} wrapped lines, {steps} steps");
            let w = e.wrapping.as_ref().unwrap();
            assert_eq!(w.map(), Wrap::new(&e.lines, e.tab(), 20).map());
        }
    }
}
