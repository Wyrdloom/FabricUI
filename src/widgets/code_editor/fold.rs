//! Folding: blocks of lines hidden behind their first line, found from brackets or indentation
//! (or given by a language server), and the map from rows on screen to lines that skips them.

use super::text::indent_columns;
use super::{Count, count};
use std::collections::VecDeque;

/// Lines `start` to `end`: folded, `start` stays in view and the lines after it to `end` hide.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct FoldRange {
    pub start: usize,
    pub end: usize,
}

/// How many lines from a block's first its end is looked for: a block reaching further doesn't
/// fold.
pub(crate) const FOLD_LINES: usize = 20_000;
/// How many bytes from a block's first line its end is looked for, so lines of a minified file
/// don't take as long to read as millions of short ones.
pub(crate) const FOLD_BYTES: usize = 2_000_000;
/// The most blocks folded at once, and the most fold ranges a language server's kept, so an
/// edit moving them stays quick (as VS Code's 5,000 regions).
pub const MOST_FOLDS: usize = 5_000;
/// The most spaces read at a line's start or end: a line with more is taken as indented that
/// far, and as not ending with a bracket.
const MOST_SPACES: usize = 10_000;

const OPENERS: [char; 3] = ['(', '[', '{'];
const CLOSERS: [char; 3] = [')', ']', '}'];

/// Where a block starting at `line` ends, or None when nothing folds there. A line ending with
/// an opening bracket folds to the line with its partner (or the line before, when that line
/// starts with the closing bracket, which stays in view); otherwise the lines after it indented
/// further fold, leaving out blank lines at the end. An end further than `FOLD_LINES` lines or
/// `FOLD_BYTES` bytes on isn't looked for.
#[cfg(test)]
pub fn find_fold_end(lines: &[String], line: usize, tab: usize) -> Option<usize> {
    find_fold_ends(lines, &[line], tab)[0].0
}

/// A block waiting for its end while the lines after it are read.
struct Open {
    /// Its index in what was asked for.
    i: usize,
    start: usize,
    /// For a bracket, the bytes read for brackets before its first line (less what its first
    /// line took beyond its end, which a look at it alone doesn't read); for indentation, the
    /// indents read before it.
    bytes: usize,
    /// For a bracket, how deep its type's brackets are inside it; for indentation, its column.
    level: usize,
}

/// Where the blocks starting at `wanted` (lines in order, each once) end, as `find_fold_end`,
/// found in one pass over the lines from the first of them: each with the last line read for it,
/// so an edit after that line can't change it. Each block's `FOLD_BYTES` counts what a look at
/// it alone reads, whatever else is looked for: for a bracket, its lines whole; for
/// indentation, their indents only.
pub fn find_fold_ends(lines: &[String], wanted: &[usize], tab: usize) -> Vec<(Option<usize>, usize)> {
    let mut out: Vec<(Option<usize>, usize)> = wanted.iter().map(|&l| (None, l)).collect();
    let Some(&first) = wanted.first() else { return out };
    // Each bracket type's depth (from the first block of its type waiting), and the blocks of
    // each type and by indentation waiting for their ends, oldest first
    let mut depth = [0usize; 3];
    let mut brackets: [VecDeque<Open>; 3] = Default::default();
    let mut indents: VecDeque<Open> = VecDeque::new();
    // Bytes read for brackets (whole lines while any waits) and indents read
    let (mut next, mut bytes, mut indent_bytes) = (0, 0usize, 0usize);
    // The last line with text before the one being read
    let mut last_text: Option<usize> = None;
    let mut line = first;
    while line < lines.len() {
        // Blocks begun too far back are given up
        let expired = |o: &Open, read: usize| line - o.start >= FOLD_LINES || read - o.bytes >= FOLD_BYTES;
        for (list, read) in brackets.iter_mut().map(|b| (b, bytes)).chain(std::iter::once((&mut indents, indent_bytes))) {
            while list.front().is_some_and(|o| expired(o, read)) {
                let o = list.pop_front().unwrap();
                out[o.i] = (None, line - 1);
            }
        }
        let waiting = brackets.iter().any(|b| !b.is_empty()) || !indents.is_empty();
        if !waiting {
            if next == wanted.len() {
                break;
            }
            // Nothing between here and the next line asked for matters
            if wanted[next] > line {
                line = wanted[next];
                last_text = None;
                continue;
            }
        }
        let is_wanted = next < wanted.len() && wanted[next] == line;
        let row = &lines[line];
        let indent = &row[..row.bytes().take(MOST_SPACES).take_while(|&b| b == b' ' || b == b'\t').count()];
        let blank = indent.len() == row.len();
        let mut read = indent.len() + 1;
        // A line with text ends the blocks indented as far as it or further
        if !blank {
            let col = indent_columns(indent, tab);
            while indents.back().is_some_and(|o| o.level >= col) {
                let o = indents.pop_back().unwrap();
                out[o.i] = (last_text.filter(|&e| e > o.start), line);
            }
        }
        // Brackets closing blocks waiting, read only until the oldest of them runs out of bytes
        // (a long line isn't read whole for a block given up partway along it)
        if brackets.iter().any(|b| !b.is_empty()) {
            let deadline = |brackets: &[VecDeque<Open>; 3]| brackets.iter().filter_map(VecDeque::front).map(|o| o.bytes + FOLD_BYTES).min();
            let mut until = deadline(&brackets);
            read = row.len() + 1;
            for (bi, c) in row.char_indices() {
                if until.is_some_and(|d| bytes + bi >= d) {
                    for list in brackets.iter_mut() {
                        while list.front().is_some_and(|o| bytes + bi >= o.bytes + FOLD_BYTES) {
                            let o = list.pop_front().unwrap();
                            out[o.i] = (None, line);
                        }
                    }
                    until = deadline(&brackets);
                    if until.is_none() {
                        read = bi + 1;
                        break;
                    }
                }
                if let Some(t) = OPENERS.iter().position(|&o| o == c) {
                    depth[t] += 1;
                } else if let Some(t) = CLOSERS.iter().position(|&o| o == c)
                    && depth[t] > 0
                {
                    depth[t] -= 1;
                    if let Some(o) = brackets[t].pop_back_if(|o| o.level > depth[t]) {
                        let end = if row[indent.len()..].starts_with(c) { line - 1 } else { line };
                        out[o.i] = ((end > o.start).then_some(end), line);
                    }
                }
            }
        }
        if is_wanted {
            // The last character that isn't a space, and the spaces after it
            let (mut last, mut tail) = (None, 0);
            for (b, c) in row.char_indices().rev().take(MOST_SPACES + 1) {
                if !c.is_whitespace() {
                    last = Some(c);
                    break;
                }
                tail = row.len() - b;
            }
            let own = tail + indent.len() + 1;
            read = read.max(own);
            if let Some(t) = last.and_then(|c| OPENERS.iter().position(|&o| o == c)) {
                // (With none of its type waiting, the brackets before it on its line don't count)
                if brackets[t].is_empty() {
                    depth[t] = 1;
                }
                // (Its own line counted as alone: read whole only for the blocks waiting)
                brackets[t].push_back(Open { i: next, start: line, bytes: bytes + read - own, level: depth[t] });
            } else if !blank {
                indents.push_back(Open { i: next, start: line, bytes: indent_bytes, level: indent_columns(indent, tab) });
            }
            next += 1;
        }
        if !blank {
            last_text = Some(line);
        }
        bytes += read;
        indent_bytes += indent.len() + 1;
        count(Count::FoldBytes, read);
        line += 1;
    }
    // The text ended: blocks by indentation end at its last line with text
    let last = lines.len().saturating_sub(1);
    for o in indents {
        out[o.i] = (last_text.filter(|&e| e > o.start), last);
    }
    for o in brackets.into_iter().flatten() {
        out[o.i] = (None, last);
    }
    out
}

/// The folded blocks, in order, and the lines they hide.
#[derive(Clone, Debug, Default)]
pub struct Folds {
    folds: Vec<FoldRange>,
    /// The lines hidden by the blocks before each, then by all of them.
    hidden: Vec<usize>,
    line_count: usize,
    /// Moves on each time the rows are counted again, so what's kept from them (word wrap's
    /// rows) can tell they changed.
    generation: u64,
}

impl Folds {
    /// The folded blocks, in order.
    pub fn list(&self) -> &[FoldRange] {
        &self.folds
    }

    /// Sets the folded blocks (nested ones inside another are dropped) and maps the rows again.
    pub fn set(&mut self, mut folds: Vec<FoldRange>, line_count: usize) {
        folds.retain(|f| f.end > f.start && f.end < line_count);
        folds.sort_by_key(|f| (f.start, std::cmp::Reverse(f.end)));
        let mut kept: Vec<FoldRange> = Vec::with_capacity(folds.len().min(MOST_FOLDS));
        for f in folds {
            if kept.last().is_some_and(|k| f.start <= k.end) {
                continue;
            }
            if kept.len() == MOST_FOLDS {
                break;
            }
            kept.push(f);
        }
        self.folds = kept;
        self.map_rows(line_count);
    }

    /// Folds `range` (blocks starting inside it are folded with it). False, changing nothing,
    /// when it's folded already, its first line is hidden, a block folded starts inside it and
    /// ends past it (folding it would open part of that one), or `MOST_FOLDS` would be folded
    /// with it.
    pub fn fold(&mut self, range: FoldRange, line_count: usize) -> bool {
        if range.end <= range.start || range.end >= line_count || self.is_folded(range.start) || self.hiding(range.start).is_some() || self.crosses(range) {
            return false;
        }
        let mut list: Vec<FoldRange> = self.folds.iter().copied().filter(|f| f.start < range.start || f.start > range.end).collect();
        if list.len() >= MOST_FOLDS {
            return false;
        }
        list.push(range);
        self.set(list, line_count);
        true
    }

    /// Opens the blocks hiding any of `lines` (in any order), and with `at_start`, those starting
    /// at one, mapping the rows once. True when one was.
    pub fn unfold_lines(&mut self, lines: &[usize], at_start: bool, line_count: usize) -> bool {
        if self.folds.is_empty() {
            return false;
        }
        let mut open = vec![false; self.folds.len()];
        let mut any = false;
        for &line in lines {
            let k = self.hiding(line).or_else(|| at_start.then(|| self.folds.binary_search_by_key(&line, |f| f.start).ok()).flatten());
            if let Some(k) = k {
                open[k] = true;
                any = true;
            }
        }
        if any {
            let mut k = 0;
            self.folds.retain(|_| {
                k += 1;
                !open[k - 1]
            });
            self.map_rows(line_count);
        }
        any
    }

    /// Opens the block starting at `line`. False when none does.
    pub fn unfold(&mut self, line: usize, line_count: usize) -> bool {
        let Ok(k) = self.folds.binary_search_by_key(&line, |f| f.start) else { return false };
        self.folds.remove(k);
        self.map_rows(line_count);
        true
    }

    /// Whether a block folded starts inside `range` (after its first line) and ends past it.
    pub fn crosses(&self, range: FoldRange) -> bool {
        // (In order and apart: of those starting inside, the last reaches furthest)
        let k = self.folds.partition_point(|f| f.start <= range.end);
        k.checked_sub(1).is_some_and(|k| self.folds[k].start > range.start && self.folds[k].end > range.end)
    }

    /// The index of the block hiding `line`, if one does.
    fn hiding(&self, line: usize) -> Option<usize> {
        let k = self.folds.partition_point(|f| f.start < line).checked_sub(1)?;
        (line <= self.folds[k].end).then_some(k)
    }

    /// The block hiding `line`, if one does.
    pub fn hiding_block(&self, line: usize) -> Option<FoldRange> {
        self.hiding(line).map(|k| self.folds[k])
    }

    /// Edits made together, `edits` (their lines before any, in order, not overlapping but for
    /// sharing a line) as `(first, last, delta)`: lines `first` to `last` were replaced by lines
    /// ending `delta` lines further on. Blocks after them move, blocks they touch open. Returns
    /// whether a block opened.
    pub fn shift_all(&mut self, edits: &[(usize, usize, isize)], line_count: usize) -> bool {
        self.line_count = line_count;
        if self.folds.is_empty() || edits.is_empty() {
            return false;
        }
        let shifts = LineShifts::new(edits);
        let before = self.folds.len();
        self.folds.retain(|f| !shifts.touches(f.start, f.end));
        let opened = self.folds.len() != before;
        let mut changed = opened;
        for f in self.folds.iter_mut() {
            let d = shifts.delta_before(f.start);
            if d != 0 {
                (f.start, f.end) = ((f.start as isize + d) as usize, (f.end as isize + d) as usize);
                changed = true;
            }
        }
        if changed {
            self.map_rows(line_count);
        }
        opened
    }

    /// Whether `line` is inside a folded block (not its first line).
    pub fn is_hidden(&self, line: usize) -> bool {
        self.hiding(line).is_some()
    }

    /// Whether a folded block starts at `line`.
    pub fn is_folded(&self, line: usize) -> bool {
        self.folds.binary_search_by_key(&line, |f| f.start).is_ok()
    }

    /// Counts the lines hidden again (after the folds or the text changed): as many steps as
    /// there are folds, not lines.
    pub fn map_rows(&mut self, line_count: usize) {
        self.line_count = line_count;
        self.generation = self.generation.wrapping_add(1);
        self.hidden.clear();
        if self.folds.is_empty() {
            return;
        }
        count(Count::FoldRows, self.folds.len());
        let mut n = 0;
        self.hidden.push(0);
        for f in &self.folds {
            n += f.end - f.start;
            self.hidden.push(n);
        }
    }

    /// Moves on each time the rows are counted again (the folds or the lines changed).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// How many rows the text's `line_count` lines take on screen.
    pub fn row_count(&self, line_count: usize) -> usize {
        line_count.saturating_sub(self.hidden.last().copied().unwrap_or(0))
    }

    /// The row block `k`'s first line is on.
    fn start_row(&self, k: usize) -> usize {
        self.folds[k].start - self.hidden[k]
    }

    /// The line row `row` shows.
    pub fn line_of_row(&self, row: usize) -> usize {
        if self.folds.is_empty() {
            return row;
        }
        let row = row.min(self.row_count(self.line_count).saturating_sub(1));
        let n = partition(self.folds.len(), |k| self.start_row(k) <= row);
        match n.checked_sub(1) {
            None => row,
            Some(k) if row == self.start_row(k) => self.folds[k].start,
            Some(k) => row + self.hidden[k + 1],
        }
    }

    /// The row line `line` is on (a hidden line: the row of the block hiding it).
    pub fn row_of_line(&self, line: usize) -> usize {
        let Some(k) = self.folds.partition_point(|f| f.start < line).checked_sub(1) else { return line };
        if line <= self.folds[k].end { self.start_row(k) } else { line - self.hidden[k + 1] }
    }
}

/// How many of `0..n` hold for `f`, which holds for a first run of them and no more.
fn partition(n: usize, f: impl Fn(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if f(mid) { lo = mid + 1 } else { hi = mid }
    }
    lo
}

/// Edits made together, as `(first, last, delta)` (their lines before any, in order): which
/// lines they touch, and how far lines after them move.
pub(crate) struct LineShifts<'a> {
    edits: &'a [(usize, usize, isize)],
    /// How far lines after each edit move: the deltas of it and those before it.
    sums: Vec<isize>,
}

impl<'a> LineShifts<'a> {
    pub fn new(edits: &'a [(usize, usize, isize)]) -> LineShifts<'a> {
        let mut sum = 0;
        let sums = edits.iter().map(|e| { sum += e.2; sum }).collect();
        LineShifts { edits, sums }
    }

    /// Whether an edit touches a line from `a` to `b`.
    pub fn touches(&self, a: usize, b: usize) -> bool {
        let k = self.edits.partition_point(|e| e.1 < a);
        k < self.edits.len() && self.edits[k].0 <= b
    }

    /// How far line `line` (not touched) moves: the deltas of the edits before it.
    pub fn delta_before(&self, line: usize) -> isize {
        let k = self.edits.partition_point(|e| e.1 < line);
        if k == 0 { 0 } else { self.sums[k - 1] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.split('\n').map(String::from).collect()
    }

    #[test]
    fn blocks_fold_by_brackets_or_indentation() {
        let l = lines("fn a() {\n    x();\n}\nlet v = [\n  1,\n  2];\nif x:\n    y\n\n    z\n\nw\n(a)");
        assert_eq!(find_fold_end(&l, 0, 4), Some(1), "the closing line stays in view");
        assert_eq!(find_fold_end(&l, 3, 4), Some(5), "the closing bracket ends a line: it folds too");
        assert_eq!(find_fold_end(&l, 6, 4), Some(9), "by indentation, past the blank line, not the blank after");
        assert_eq!(find_fold_end(&l, 1, 4), None);
        assert_eq!(find_fold_end(&l, 12, 4), None);
        assert_eq!(find_fold_end(&l, 8, 4), None, "a blank line");
    }

    #[test]
    fn folded_lines_are_skipped_by_the_rows() {
        let mut f = Folds::default();
        assert!(f.fold(FoldRange { start: 2, end: 5 }, 10));
        assert!(!f.fold(FoldRange { start: 2, end: 5 }, 10));
        assert_eq!(f.row_count(10), 7);
        assert_eq!((f.line_of_row(2), f.line_of_row(3)), (2, 6));
        assert_eq!((f.row_of_line(4), f.row_of_line(6)), (2, 3));
        assert!(f.is_hidden(3) && !f.is_hidden(2));
        // A block inside goes with the one around it; a caret inside opens it
        f.fold(FoldRange { start: 0, end: 7 }, 10);
        assert_eq!(f.list(), &[FoldRange { start: 0, end: 7 }]);
        assert!(f.unfold_lines(&[4], false, 10));
        assert_eq!(f.row_count(10), 10);
    }

    #[test]
    fn edits_move_the_blocks_after_them_and_open_those_they_touch() {
        let mut f = Folds::default();
        f.set(vec![FoldRange { start: 1, end: 2 }, FoldRange { start: 5, end: 7 }], 10);
        assert!(!f.shift_all(&[(3, 3, 2)], 12), "moved, none opened");
        assert_eq!(f.list(), &[FoldRange { start: 1, end: 2 }, FoldRange { start: 7, end: 9 }]);
        assert!(f.shift_all(&[(2, 2, 0)], 12), "one opened");
        assert_eq!(f.list(), &[FoldRange { start: 7, end: 9 }]);
    }

    /// Where a block ends is the same looked for alone or with others: each block's bytes count
    /// what it reads alone, not what another waiting makes the pass read.
    #[test]
    fn a_batch_finds_the_ends_looking_alone_finds() {
        let long = format!("  {}", "y".repeat(1_000_000));
        // An indentation block beside a bracket block
        let mut l = vec!["(".to_string(), "x".to_string()];
        l.extend(std::iter::repeat_n(long.clone(), 4));
        l.push("z".to_string());
        assert_eq!(find_fold_end(&l, 1, 4), Some(5));
        assert_eq!(find_fold_ends(&l, &[0, 1], 4)[1].0, Some(5));
        // A bracket block on a long line, with another bracket block waiting
        let mut l = vec!["{".to_string(), format!("{}[", "w".repeat(1_500_000)), format!("  {}", "a".repeat(600_000)), "]".to_string(), "}".to_string()];
        assert_eq!(find_fold_end(&l, 1, 4), Some(2));
        assert_eq!(find_fold_ends(&l, &[0, 1], 4)[1].0, Some(2));
        // Every line of a long generated text, alone and all at once
        l.clear();
        for i in 0..60 {
            let pad = " ".repeat((i * 7) % 9);
            match i % 6 {
                0 => l.push(format!("{pad}f{}{{", "q".repeat(300_000))),
                1 => l.push(format!("{pad}  {}", "r".repeat(250_000))),
                2 => l.push(format!("{pad}(")),
                3 => l.push(format!("{pad}){}", "s".repeat(200_000))),
                4 => l.push(String::new()),
                _ => l.push(format!("{pad}}}")),
            }
        }
        assert!(l.iter().map(|s| s.len()).sum::<usize>() > 3 * FOLD_BYTES);
        let all: Vec<usize> = (0..l.len()).collect();
        let batch = find_fold_ends(&l, &all, 4);
        for line in all {
            assert_eq!(batch[line].0, find_fold_end(&l, line, 4), "line {line}");
        }
    }

    /// A block that can't be folded changes nothing: the blocks inside it stay folded.
    #[test]
    fn a_block_not_folded_leaves_the_blocks_inside_it_folded() {
        // Its first line hidden by a block before it
        let mut f = Folds::default();
        f.set(vec![FoldRange { start: 0, end: 1 }, FoldRange { start: 2, end: 4 }], 7);
        assert!(!f.fold(FoldRange { start: 1, end: 5 }, 7));
        assert_eq!(f.list(), &[FoldRange { start: 0, end: 1 }, FoldRange { start: 2, end: 4 }]);
        assert_eq!(f.row_count(7), 4);
        // Ending past the text, or before it starts
        assert!(!f.fold(FoldRange { start: 1, end: 7 }, 7));
        assert!(!f.fold(FoldRange { start: 5, end: 5 }, 7));
        let mut g = Folds::default();
        g.set(vec![FoldRange { start: 2, end: 4 }], 7);
        assert!(!g.fold(FoldRange { start: 1, end: 7 }, 7));
        assert_eq!(g.list(), &[FoldRange { start: 2, end: 4 }]);
        // With as many folded as are kept, none inside it
        let n = 3 * MOST_FOLDS;
        let mut list: Vec<FoldRange> = (0..MOST_FOLDS - 1).map(|i| FoldRange { start: 3 * i, end: 3 * i + 1 }).collect();
        list.push(FoldRange { start: n + 4, end: n + 5 });
        let mut f = Folds::default();
        f.set(list.clone(), n + 7);
        assert_eq!(f.list(), &list[..]);
        assert!(!f.fold(FoldRange { start: n, end: n + 2 }, n + 7));
        assert_eq!(f.list(), &list[..], "the last isn't dropped for it");
        // One inside it makes room
        assert!(f.fold(FoldRange { start: n + 3, end: n + 6 }, n + 7));
        assert_eq!(f.list().len(), MOST_FOLDS);
        assert_eq!(f.list().last(), Some(&FoldRange { start: n + 3, end: n + 6 }));
    }

    /// Folding a block that a folded one starts inside and ends past is refused: it would open
    /// that one's last lines.
    #[test]
    fn folding_never_opens_part_of_a_block_folded() {
        let mut f = Folds::default();
        assert!(f.fold(FoldRange { start: 4, end: 9 }, 12));
        assert!(!f.fold(FoldRange { start: 3, end: 7 }, 12));
        assert_eq!(f.list(), &[FoldRange { start: 4, end: 9 }]);
        // (One it holds whole folds with it)
        assert!(f.fold(FoldRange { start: 3, end: 9 }, 12));
        assert_eq!(f.list(), &[FoldRange { start: 3, end: 9 }]);
    }
}
