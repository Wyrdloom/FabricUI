//! Positions, selections and edits over text kept as lines: pure functions with no UI, which
//! the editor's commands are built from.
//!
//! A position is a line and a byte offset in it (`ch`), always on a character's boundary.
//! Columns on screen count a cluster each (a letter with its marks, an emoji with its modifiers,
//! a wide character all take one) and a tab to the next multiple of the tab width: the one
//! definition the view's grid, its column index, moving up and down and column selections all
//! use.

use super::{Count, MOST_TAB_WIDTH, count};

/// A place in the text: line `line` (from 0), `ch` bytes into it.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    pub line: usize,
    pub ch: usize,
}

impl Pos {
    /// Line `line`, `ch` bytes in.
    pub const fn new(line: usize, ch: usize) -> Pos {
        Pos { line, ch }
    }
}

/// A selection: from `anchor` (where it started) to `head` (where the caret is). A caret is a
/// selection whose anchor and head are the same. `goal` is the column moving up and down keeps
/// to, past shorter lines.
///
/// Make one with `caret` or `range` (and `upstream`), or end a struct literal with
/// `..Default::default()`: a literal naming every field stops building when one is added
/// (`up`, 2026-12-03, needs `up: false`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Selection {
    pub anchor: Pos,
    pub head: Pos,
    pub goal: Option<usize>,
    /// With its head where a wrapped row starts: it's at the end of the row before (where a
    /// click or a drag past that row's end, or moving up or down to a column past it, puts
    /// it), not the start of its own. A place is otherwise on the row it starts (2026-12-03:
    /// past a row's end was before its last character, so a drag past it left that unselected).
    pub up: bool,
}

impl Selection {
    /// A caret at `at`.
    pub fn caret(at: Pos) -> Selection {
        Selection { anchor: at, head: at, goal: None, up: false }
    }
    /// A range from `anchor` to `head`.
    pub fn range(anchor: Pos, head: Pos) -> Selection {
        Selection { anchor, head, goal: None, up: false }
    }
    /// It with its head at the end of the row before when `up` (see `up`).
    pub fn upstream(self, up: bool) -> Selection {
        Selection { up, ..self }
    }
    /// Where it starts, in the text's order.
    pub fn from(&self) -> Pos {
        self.anchor.min(self.head)
    }
    /// Where it ends, in the text's order.
    pub fn to(&self) -> Pos {
        self.anchor.max(self.head)
    }
    /// A caret: nothing selected.
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

/// Text `from..to` replaced by `text`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub from: Pos,
    pub to: Pos,
    pub text: String,
}

impl Change {
    /// `from..to` replaced by `text`.
    pub fn new(from: Pos, to: Pos, text: impl Into<String>) -> Change {
        Change { from, to, text: text.into() }
    }
    /// `text` put in at `at`.
    pub fn insert(at: Pos, text: impl Into<String>) -> Change {
        Change { from: at, to: at, text: text.into() }
    }
}

/// `at` moved inside the text: onto a line there is, no further than its end, and back to the
/// start of the character it falls in.
pub fn clip(lines: &[String], at: Pos) -> Pos {
    let line = at.line.min(lines.len().saturating_sub(1));
    let s = lines.get(line).map(String::as_str).unwrap_or("");
    let mut ch = at.ch.min(s.len());
    while !s.is_char_boundary(ch) {
        ch -= 1;
    }
    Pos { line, ch }
}

/// The text from `a` to `b` (in order), lines joined by `\n`.
pub fn text_between(lines: &[String], a: Pos, b: Pos) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let (a, b) = (clip(lines, a.min(b)), clip(lines, a.max(b)));
    if a.line == b.line {
        return lines[a.line][a.ch..b.ch].to_string();
    }
    let mut s = String::from(&lines[a.line][a.ch..]);
    for l in &lines[a.line + 1..b.line] {
        s.push('\n');
        s.push_str(l);
    }
    s.push('\n');
    s.push_str(&lines[b.line][..b.ch]);
    s
}

/// Where text put in at `start` ends (saturating: never past `usize::MAX`).
pub fn pos_after(start: Pos, text: &str) -> Pos {
    match text.rfind('\n') {
        None => Pos::new(start.line, start.ch.saturating_add(text.len())),
        Some(i) => Pos::new(start.line.saturating_add(text.bytes().filter(|&b| b == b'\n').count()), text.len() - i - 1),
    }
}

/// Where each of `changes` (not overlapping, in any order) is once all are made: its start, and
/// the end of the text it put in, in the order given. Changes at the same place land in the
/// order given.
///
/// It never panics, whatever it's given (a language server's edit, before `apply_edit` takes
/// it). As `apply_edit` does, a change ending before it starts is taken from its start to its
/// end. `apply_edit` clips changes into the text and refuses those that overlap: for where
/// changes past the text land, clip them first (`clip`); a change starting inside the one before
/// (in the text's order) is placed as if it started where that one ends; and places far past a
/// line's end stop at `usize::MAX`.
pub fn final_ranges(changes: &[Change]) -> Vec<(Pos, Pos)> {
    let signed = |n: usize| isize::try_from(n).unwrap_or(isize::MAX);
    // (Each from its start to its end, as `apply_edit` takes them)
    let span = |c: &Change| (c.from.min(c.to), c.from.max(c.to));
    let mut order: Vec<usize> = (0..changes.len()).collect();
    order.sort_by_key(|&i| span(&changes[i]));
    let mut out = vec![(Pos::default(), Pos::default()); changes.len()];
    let mut line_shift: isize = 0;
    // The line the last change ended on (before any changes) and how far along it the text
    // after it moved
    let mut ch_line = usize::MAX;
    let mut ch_shift: isize = 0;
    // Where the last change ended (before any changes)
    let mut reached = Pos::default();
    for i in order {
        let c = &changes[i];
        let (a, b) = span(c);
        let from = a.max(reached);
        let to = b.max(from);
        reached = to;
        let ch = if from.line == ch_line { from.ch.saturating_add_signed(ch_shift) } else { from.ch };
        let start = Pos::new(from.line.saturating_add_signed(line_shift), ch);
        let end = pos_after(start, &c.text);
        out[i] = (start, end);
        line_shift = line_shift.saturating_add(signed(end.line - start.line)).saturating_sub(signed(to.line - from.line));
        ch_shift = signed(end.ch) - signed(to.ch);
        ch_line = to.line;
    }
    out
}

/// Two changes of lines, one after the other, as one: `a` made lines `first..=last_old` of a text
/// `first..=last_new`, then `b` did the same to what `a` left. Returns the lines of the text
/// before `a` that became which lines of the text after `b`.
pub fn join_line_changes(a: (usize, usize, usize), b: (usize, usize, usize)) -> (usize, usize, usize) {
    let first = a.0.min(b.0);
    // The end of both, in the text between them
    let end = a.2.max(b.1);
    let last_old = a.1 + (end - a.2);
    let last_new = (end as isize + b.2 as isize - b.1 as isize).max(first as isize) as usize;
    (first, last_old, last_new)
}

/// Makes one change in `lines` (its places already in the text).
pub fn apply_change(lines: &mut Vec<String>, c: &Change) {
    apply_changes(lines, std::slice::from_ref(c));
}

/// Makes `changes` in `lines` in one pass: in the text's order, not overlapping (one may start
/// where the one before ends), their places already in the text; changes at the same place go
/// in in the order given. Each line they touch is built once and the lines are replaced once,
/// so many changes cost what they touch, not that many times the text. Returns the lines
/// replaced: `first` to `last_old` became `first` to `last_new`.
pub fn apply_changes(lines: &mut Vec<String>, changes: &[Change]) -> (usize, usize, usize) {
    let (Some(head), Some(tail)) = (changes.first(), changes.last()) else { return (0, 0, 0) };
    let (first, last_old) = (head.from.line, tail.to.line);
    if changes.len() == 1 && head.from.line == head.to.line && !head.text.contains('\n') {
        // The usual edit, typing on one line: changed in place
        lines[first].replace_range(head.from.ch..head.to.ch, &head.text);
        return (first, first, first);
    }
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut at = Pos::new(first, 0);
    // The text from `at` to `to` (before any change), onto the lines being built: lines between
    // are moved, not copied
    let copy = |lines: &mut Vec<String>, out: &mut Vec<String>, cur: &mut String, at: Pos, to: Pos| {
        if at.line == to.line {
            cur.push_str(&lines[at.line][at.ch..to.ch]);
            return;
        }
        cur.push_str(&lines[at.line][at.ch..]);
        out.push(std::mem::take(cur));
        out.extend(lines[at.line + 1..to.line].iter_mut().map(std::mem::take));
        cur.push_str(&lines[to.line][..to.ch]);
    };
    for c in changes {
        copy(lines, &mut out, &mut cur, at, c.from);
        let mut parts = c.text.split('\n');
        cur.push_str(parts.next().unwrap_or(""));
        for p in parts {
            out.push(std::mem::take(&mut cur));
            cur.push_str(p);
        }
        at = c.to;
    }
    let end = Pos::new(last_old, lines[last_old].len());
    copy(lines, &mut out, &mut cur, at, end);
    out.push(cur);
    count(Count::Splices, 1);
    let last_new = first + out.len() - 1;
    if out.len() == last_old - first + 1 {
        for (slot, l) in lines[first..=last_old].iter_mut().zip(out) {
            *slot = l;
        }
    } else {
        lines.splice(first..=last_old, out);
    }
    (first, last_old, last_new)
}

/// Where `p` (a place before `changes`, sorted and not overlapping as `apply_changes` takes
/// them, which land at `finals`) is once they're made: after a change, moved with the text
/// after it; inside one, to where its text starts.
pub fn map_through(changes: &[Change], finals: &[(Pos, Pos)], p: Pos) -> Pos {
    // The last change starting at or before `p`, passing over one that starts at `p` and
    // reaches past it (a place where a deletion starts stays)
    let mut k = changes.partition_point(|c| c.from <= p);
    if k > 0 && changes[k - 1].from == p && changes[k - 1].to > p {
        k -= 1;
    }
    let Some(k) = k.checked_sub(1) else { return p };
    let (c, f) = (&changes[k], finals[k]);
    if p >= c.to {
        // (Saturating: a place from outside, far past a line's end, can't overflow)
        if p.line == c.to.line { Pos::new(f.1.line, f.1.ch.saturating_add(p.ch - c.to.ch)) } else { Pos::new(f.1.line.saturating_add(p.line - c.to.line), p.ch) }
    } else if p > c.from {
        f.0
    } else {
        p
    }
}

/// Sorts selections and merges those that overlap (or are carets at the same place). Returns
/// them with the index of `primary`'s (or the selection it was merged into).
pub fn merge_selections(list: &[Selection], primary: usize) -> (Vec<Selection>, usize) {
    let mut indexed: Vec<(usize, Selection)> = list.iter().copied().enumerate().collect();
    indexed.sort_by_key(|(_, s)| (s.from(), s.to()));
    let mut merged: Vec<(bool, Selection)> = Vec::with_capacity(list.len());
    for (i, s) in indexed {
        let is_primary = i == primary;
        if let Some((p, last)) = merged.last_mut()
            && (s.from() < last.to() || (s.is_empty() && last.is_empty() && s.head == last.head))
        {
            let (start, end) = (last.from().min(s.from()), last.to().max(s.to()));
            let forward = last.anchor <= last.head;
            let head = if forward { end } else { start };
            // (Its head's side of a row's start kept from the one it came from)
            let up = (last.head == head && last.up) || (s.head == head && s.up);
            *last = if forward { Selection::range(start, end) } else { Selection::range(end, start) }.upstream(up);
            *p |= is_primary;
            continue;
        }
        merged.push((is_primary, s));
    }
    let primary = merged.iter().position(|(p, _)| *p).unwrap_or(merged.len().saturating_sub(1));
    // (The editor keeps them: into a list of their own size, not the room of every one given)
    let mut out = Vec::with_capacity(merged.len());
    out.extend(merged.into_iter().map(|(_, s)| s));
    (out, primary)
}

/// Bytes of a line whose clusters are found together, each block read from a character before
/// it that surely starts a cluster (see `REACH`), so finding a cluster's edge never reads a whole
/// long line.
///
/// Where clusters are, exactly (every function here, and the view's column index, keep to it):
///
/// - A *sure start* is a character that starts a cluster whatever comes before the one before
///   it: the line's first, or one neither joined to the character before by a rule of theirs (a
///   mark, a joiner, a selector, ...) nor a flag's half after another (`sure_after`). Reading
///   from a sure start finds the whole line's clusters from there on.
/// - Block `k` is the characters starting in bytes `k * BLOCK` to `(k + 1) * BLOCK`. Its
///   *near* character is the one holding byte `k * BLOCK - BLOCK` (the line's first for block
///   0), and the block is read from the last sure start at or before it, when that's less than
///   `REACH` bytes back (`sure_start_before`): then its clusters are the whole line's.
/// - Otherwise (no sure start within `REACH`) the block is read from its near character, as if
///   it started a cluster, and the block's first character also starts one when its cluster read
///   that way began at the near character. Only then do clusters depend on where blocks fall.
///
/// So clusters differ from the whole line's only inside a *long run*: the characters after a
/// sure start `p` and before the next one `q` (or the line's end), when there are more than
/// `REACH` bytes from the end of `p`'s character to `q` (`long_runs`). A block can only go
/// without a sure start when its near character is in one, and what it finds differs only
/// before `q`. Real text has no long runs (they take thousands of marks, joiners or flags in a
/// row). Outside them a cluster's edges never depend on where the line's blocks fall: the same
/// text after a sure start finds the same clusters wherever an edit moves it to.
const BLOCK: usize = 256;
/// How far before a block's near character a sure start is looked for (see `BLOCK`): reading from
/// one, a block's clusters are the whole line's. Reading from anywhere else would get state a
/// cluster carries wrong (which half of a flag a regional indicator in a run is, a letter's
/// marks). Past this (a run of marks or flags longer than any real text has), the block is read
/// from its near character and a cluster reaching back further is split where the block starts:
/// the same way from wherever it's read, so every place agrees where clusters are.
pub(crate) const REACH: usize = 4096;
/// The most characters a word move or a word's selection passes over: a longer run of letters
/// (a minified file's) is crossed in steps of this.
const WORD_REACH: usize = 10_000;

/// The start of the character byte `ch` falls in (or the line's end).
pub(crate) fn floor_char(line: &str, ch: usize) -> usize {
    let mut ch = ch.min(line.len());
    while !line.is_char_boundary(ch) {
        ch -= 1;
    }
    ch
}

/// The start of the first character at byte `ch` or after (or the line's end).
fn ceil_char(line: &str, ch: usize) -> usize {
    let mut ch = ch.min(line.len());
    while !line.is_char_boundary(ch) {
        ch += 1;
    }
    ch
}

fn is_regional_indicator(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

/// Whether `c` after `prev` starts a cluster whatever comes before `prev` (see `BLOCK`).
fn sure_after(prev: char, c: char) -> bool {
    crate::text::cluster_starts(&[prev, c])[1] == 1
}

/// The characters of `line` starting in block `k` (bytes from `k * BLOCK`), each with its byte
/// and whether it starts a cluster.
fn block_starts(line: &str, k: usize) -> Vec<(usize, char, bool)> {
    let mut out = Vec::new();
    Walk::new(line).block(k, &mut out);
    out.into_iter().map(|(b, c, first, _)| (b, c, first)).collect()
}

/// What a walk along a line knows once it has read up to a place: what the next character's
/// cluster depends on.
#[derive(Copy, Clone, Debug)]
struct Carry {
    /// The byte the next character starts at.
    at: usize,
    /// The character before it, and the cluster it's in: how many characters it has so far, and
    /// where it starts.
    prev: char,
    run: usize,
    start: usize,
    /// Read from a sure start, or since past one: the whole line's clusters.
    whole: bool,
}

/// A walk along a line a block at a time, finding each block's clusters as `BLOCK` says. Going
/// on from one block to the next, it carries what it read: the last sure start before the next
/// block's near character, and where its clusters stand, so a block read from the same sure
/// start as the one before (or one since) reads only its own bytes, not again from that start.
/// What it finds is exactly what reading each block afresh finds.
struct Walk<'a> {
    line: &'a str,
    carry: Option<Carry>,
    /// The last sure start read, and its character's length; None when there's none within
    /// `REACH` before what was read (or nothing was read).
    last_sure: Option<(usize, usize)>,
    /// For block `.0`: the last sure start at or before its near character, as `last_sure`.
    next_sure: Option<(usize, Option<(usize, usize)>)>,
}

impl<'a> Walk<'a> {
    fn new(line: &'a str) -> Walk<'a> {
        Walk { line, carry: None, last_sure: None, next_sure: None }
    }

    /// Puts the characters of block `k` in `out` (each with its byte, whether it starts a
    /// cluster, and whether it's a sure start), and readies the walk for block `k + 1`.
    fn block(&mut self, k: usize, out: &mut Vec<(usize, char, bool, bool)>) {
        let line = self.line;
        let (start, end) = (k * BLOCK, ((k + 1) * BLOCK).min(line.len()));
        let near = floor_char(line, start.saturating_sub(BLOCK));
        // The sure start to read from: carried from the block before when it was read, else
        // looked for
        let sure = match self.next_sure.take() {
            Some((kk, found)) if kk == k => found.filter(|&(p, n)| p == near || near - (p + n) < REACH).map(|f| f.0),
            _ => sure_start_before(line, near),
        };
        let first_at = ceil_char(line, start);
        // Where the block's clusters stand at its start: carried when the block before was read
        // up to it with the whole line's clusters (from this sure start or one since), otherwise
        // read from the sure start or the near character
        let carried = self.carry.filter(|c| c.at == first_at && c.whole && sure.is_some());
        let (from, mut carry) = match carried {
            Some(c) => (first_at, Some(c)),
            None => {
                self.last_sure = sure.map(|p| (p, line[p..].chars().next().map_or(1, char::len_utf8)));
                (sure.unwrap_or(near), None)
            }
        };
        let anchor = sure.unwrap_or(near);
        let chars: Vec<(usize, char)> = line[from..].char_indices().map(|(b, c)| (from + b, c)).take_while(|&(b, _)| b < end).collect();
        count(Count::Scanned, chars.len());
        // (Read on from the carried state: the character before, after a joiner when its cluster
        // has an even number of characters so far, so the cluster read has the same parity and
        // flag halves in it pair from the same place whatever the character before is)
        let mut seq: Vec<char> = Vec::with_capacity(chars.len() + 2);
        if let Some(c) = carry {
            if c.run % 2 == 0 {
                seq.push('\u{200D}');
            }
            seq.push(c.prev);
        }
        let lead = seq.len();
        seq.extend(chars.iter().map(|c| c.1));
        let cl = crate::text::cluster_starts(&seq);
        // The next block's near character: the last sure start at or before it is kept for it
        let next_near = floor_char(line, start);
        let mut taken = false;
        for (j, &(b, c)) in chars.iter().enumerate() {
            if !taken && b > next_near {
                self.next_sure = Some((k + 1, self.last_sure));
                taken = true;
            }
            let i = lead + j;
            let starts = cl[i] == i;
            // (A start that isn't a flag's half after another is sure; the first character read
            // is the sure start, or the near character, which isn't one)
            let sure_here = match carry {
                None => sure.is_some(),
                Some(cr) => starts && !(is_regional_indicator(cr.prev) && is_regional_indicator(c)),
            };
            let cr = match carry {
                Some(cr) if !starts => Carry { at: b + c.len_utf8(), prev: c, run: cr.run + 1, whole: cr.whole || sure_here, ..cr },
                _ => Carry { at: b + c.len_utf8(), prev: c, run: 1, start: b, whole: carry.is_some_and(|cr| cr.whole) || sure_here },
            };
            carry = Some(cr);
            if sure_here {
                self.last_sure = Some((b, c.len_utf8()));
            }
            if b >= start {
                // Read from no sure start: the block's first character, in a cluster begun at
                // the near character, is split there
                let first = starts || (sure.is_none() && b == first_at && cr.start == anchor);
                out.push((b, c, first, sure_here));
            }
        }
        if !taken {
            self.next_sure = Some((k + 1, self.last_sure));
        }
        self.carry = carry;
    }

    /// Notes that block `k`, whose bytes from `at` on are all ASCII after an ASCII character
    /// (`plain_run`), was gone through without reading it: each of those characters is a sure
    /// start.
    fn plain_block(&mut self, k: usize, at: usize) {
        let end = ((k + 1) * BLOCK).min(self.line.len());
        let c = self.line.as_bytes()[end - 1] as char;
        self.carry = Some(Carry { at: end, prev: c, run: 1, start: end - 1, whole: true });
        self.last_sure = Some((end - 1, 1));
        // (The next block's near character is this block's first only when it was gone through
        // from there)
        self.next_sure = (at == k * BLOCK).then_some((k + 1, Some((at, 1))));
    }
}

/// The last character of `line` at or before byte `at` (a character's start) that starts a
/// cluster whatever comes before it, looking back at most `REACH` bytes: None past that.
pub(crate) fn sure_start_before(line: &str, at: usize) -> Option<usize> {
    let from = at;
    let mut at = at;
    let mut c = line[at..].chars().next()?;
    while let Some(prev) = line[..at].chars().next_back() {
        // (Neither joined to `prev` by a rule of theirs nor a flag's half after another: then
        // nothing before `prev` changes that `c` starts a cluster)
        if sure_after(prev, c) {
            break;
        }
        if from - at >= REACH {
            count(Count::Scanned, from - at);
            return None;
        }
        at -= prev.len_utf8();
        c = prev;
    }
    count(Count::Scanned, from - at);
    Some(at)
}

/// The long runs of `line` (see `BLOCK`): for each, the byte its sure start's character ends at
/// and the byte of the next sure start (or the line's end). For tests: the column index keeps
/// where they end as it counts.
#[cfg(test)]
pub(crate) fn long_runs(line: &str) -> Vec<(usize, usize)> {
    // (A sure start is one of the whole line's starts that isn't a flag's half after another)
    let chars: Vec<char> = line.chars().collect();
    let cl = crate::text::cluster_starts(&chars);
    let mut out = Vec::new();
    let mut gap = 0;
    for (i, (b, c)) in line.char_indices().enumerate() {
        if cl[i] == i && !(i > 0 && is_regional_indicator(chars[i - 1]) && is_regional_indicator(c)) {
            if b - gap > REACH {
                out.push((gap, b));
            }
            gap = b + c.len_utf8();
        }
    }
    if line.len() - gap > REACH {
        out.push((gap, line.len()));
    }
    out
}

/// Each cluster start of `line` and its column, every block read afresh (`block_starts`): where
/// `BLOCK` says clusters are. For tests.
#[cfg(test)]
pub(crate) fn columns_afresh(line: &str, tab: usize) -> Vec<(usize, usize)> {
    let mut col = 0;
    let mut out = Vec::new();
    for (b, c, first) in (0..line.len().div_ceil(BLOCK)).flat_map(|k| block_starts(line, k)) {
        if first {
            out.push((b, col));
            col = column_after(col, c, tab.max(1));
        }
    }
    out.push((line.len(), col));
    out
}

/// A random generator for tests: xorshift from `seed` (not 0).
#[cfg(test)]
pub(crate) struct TestRng(pub(crate) u64);

#[cfg(test)]
impl TestRng {
    /// A number below `k`.
    pub(crate) fn r(&mut self, k: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % k as u64) as usize
    }

    /// A line of at least `min` bytes of random pieces: ASCII, tabs, marks, joiners, emoji,
    /// flag halves alone and in runs, and runs of marks and flags long and short.
    pub(crate) fn line(&mut self, min: usize) -> String {
        let flags = |n: usize| "\u{1F1FA}\u{1F1F8}\u{1F1EB}".chars().cycle().take(n).collect::<String>();
        let mut pieces: Vec<String> = ["a", "x", " ", "\t", "é", "e\u{301}", "\u{301}", "\u{200d}", "\u{200c}", "a\u{200d}b", "\u{200d}\t", "\u{301}\t", "👍🏽", "\u{FE0F}", "字", "😀", "\u{1F1FA}", "\u{200d}\u{1F1FA}"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        for n in [1, 2, 3, 63, 64, 65, 129, 1_100, 1_101] {
            pieces.push(flags(n));
        }
        for n in [3, 70, 1_500, 2_100] {
            pieces.push(format!("e{}", "\u{301}".repeat(n)));
            pieces.push("\u{301}".repeat(n));
        }
        pieces.push("\u{200d}a".repeat(800));
        pieces.push("abcdefgh".repeat(200));
        let mut s = String::new();
        while s.len() < min {
            s.push_str(&pieces[self.r(pieces.len())]);
        }
        s
    }
}

/// Whether bytes `from..to` of `line` are all ASCII after an ASCII character (or the line's
/// start): then every character there starts a cluster (no ASCII character joins the one
/// before it), as `block_starts` would find, without looking.
fn plain_run(line: &[u8], from: usize, to: usize) -> bool {
    (from == 0 || line[from - 1].is_ascii()) && line[from..to].is_ascii()
}

/// The last cluster start of `line` at or before byte `ch` (`before`: before it), reading back a
/// block at a time; 0 when there's none.
fn start_back(line: &str, ch: usize, before: bool) -> usize {
    let mut k = ch.min(line.len().saturating_sub(1)) / BLOCK + 1;
    while k > 0 {
        k -= 1;
        if let Some(&(b, _, _)) = block_starts(line, k).iter().rev().find(|&&(b, _, first)| first && (b < ch || (!before && b == ch))) {
            return b;
        }
    }
    0
}

/// Calls `f` with each character of `line` from byte `from` on (its byte, the character, and
/// whether it starts a cluster) until it returns false, reading a block at a time.
pub(crate) fn each_char(line: &str, from: usize, mut f: impl FnMut(usize, char, bool) -> bool) {
    each_char_sure(line, from, |b, c, first, _| f(b, c, first));
}

/// `each_char`, also telling `f` whether each character is a sure start (see `BLOCK`).
pub(crate) fn each_char_sure(line: &str, from: usize, mut f: impl FnMut(usize, char, bool, bool) -> bool) {
    let bytes = line.as_bytes();
    let mut at = floor_char(line, from);
    // (One walk along, carrying what each block read to the next)
    let mut walk = Walk::new(line);
    let mut chars = Vec::new();
    while at < line.len() {
        let k = at / BLOCK;
        let end = ((k + 1) * BLOCK).min(line.len());
        if plain_run(bytes, at, end) {
            count(Count::Scanned, end - at);
            for (b, &c) in bytes.iter().enumerate().take(end).skip(at) {
                if !f(b, c as char, true, true) {
                    return;
                }
            }
            walk.plain_block(k, at);
        } else {
            chars.clear();
            walk.block(k, &mut chars);
            for &(b, c, first, sure) in &chars {
                if b >= at && !f(b, c, first, sure) {
                    return;
                }
            }
        }
        at = end;
    }
}

/// Calls `f` with each character of `line` before byte `to`, last first, as `each_char`.
pub(crate) fn each_char_back(line: &str, to: usize, mut f: impl FnMut(usize, char, bool) -> bool) {
    let bytes = line.as_bytes();
    let to = floor_char(line, to);
    let mut k = to.div_ceil(BLOCK);
    while k > 0 {
        k -= 1;
        let (start, end) = (k * BLOCK, ((k + 1) * BLOCK).min(to));
        if plain_run(bytes, start, end) {
            count(Count::Scanned, end - start);
            for b in (start..end).rev() {
                if !f(b, bytes[b] as char, true) {
                    return;
                }
            }
        } else {
            for (b, c, first) in block_starts(line, k).into_iter().rev() {
                if b < to && !f(b, c, first) {
                    return;
                }
            }
        }
    }
}

/// The column after a cluster starting with `c` that starts at column `col` (`tab` from
/// `tab_columns`).
fn column_after(col: usize, c: char, tab: usize) -> usize {
    if c == '\t' { col + tab - col % tab } else { col + 1 }
}

/// Columns a tab takes, as the editor counts them: from one to `MOST_TAB_WIDTH` whatever is
/// given.
pub(crate) fn tab_columns(tab: usize) -> usize {
    tab.clamp(1, MOST_TAB_WIDTH)
}

/// Calls `f` with each cluster of `line` from byte `from` (a cluster's start, at column `col`)
/// on: its start, its column, and the column after it, until `f` returns false.
pub(crate) fn each_cluster(line: &str, from: usize, col: usize, tab: usize, mut f: impl FnMut(usize, usize, usize) -> bool) {
    each_cluster_sure(line, from, col, tab, |b, col, next, _| f(b, col, next));
}

/// `each_cluster`, also telling `f` whether each cluster starts with a sure start (see `BLOCK`).
pub(crate) fn each_cluster_sure(line: &str, from: usize, col: usize, tab: usize, mut f: impl FnMut(usize, usize, usize, bool) -> bool) {
    let tab = tab_columns(tab);
    let mut col = col;
    each_char_sure(line, from, |b, c, first, sure| {
        if !first {
            return true;
        }
        let next = column_after(col, c, tab);
        let go = f(b, col, next, sure);
        col = next;
        go
    });
}

/// The column of byte `ch` of `line`, counting from byte `from` (a cluster's start) at column
/// `col`: the clusters starting before `ch` (so a place inside a cluster is after it). Reads the
/// line from `from` to `ch` only.
pub(crate) fn column_from(line: &str, from: usize, col: usize, ch: usize, tab: usize) -> usize {
    let mut out = col;
    each_cluster(line, from, col, tab, |b, _, next| {
        if b >= ch {
            return false;
        }
        out = next;
        true
    });
    out
}

/// The cluster start of `line` nearest column `d` (a fraction of a column along), counting from
/// byte `from` (a cluster's start) at column `col`: a tab's start when nearer it than its end,
/// its end from halfway on. The line's end past it. Reads the line up to that column only.
pub(crate) fn ch_near_column(line: &str, from: usize, col: usize, d: f64, tab: usize) -> usize {
    // Past the cluster at column `d`: the next cluster's start is the answer
    let (mut found, mut after) = (None, false);
    each_cluster(line, from, col, tab, |b, col, next| {
        if after {
            found = Some(b);
            return false;
        }
        if next as f64 > d {
            if (d - col as f64) * 2.0 < (next - col) as f64 {
                found = Some(b);
                return false;
            }
            after = true;
        }
        true
    });
    found.unwrap_or(line.len())
}

/// The first cluster start of `line` at column `c` or after, counting from byte `from` (a
/// cluster's start) at column `col`; the line's end when there's none.
pub(crate) fn ch_from_column(line: &str, from: usize, col: usize, c: usize, tab: usize) -> usize {
    let mut found = line.len();
    each_cluster(line, from, col, tab, |b, col, _| {
        if col >= c {
            found = b;
            return false;
        }
        true
    });
    found
}

/// The column on screen of byte `ch` of `line` (a cluster a column, a tab at least one). Reads
/// the line up to `ch` only.
pub fn column_of(line: &str, ch: usize, tab: usize) -> usize {
    column_from(line, 0, 0, ch, tab)
}

/// The columns an indent (spaces and tabs) takes.
pub fn indent_columns(indent: &str, tab: usize) -> usize {
    let tab = tab_columns(tab);
    indent.bytes().fold(0, |col, b| column_after(col, b as char, tab))
}

/// The place in `line` nearest column `column`. Reads the line up to that column only.
pub fn ch_at_column(line: &str, column: usize, tab: usize) -> usize {
    ch_near_column(line, 0, 0, column as f64, tab)
}

/// Whether a cluster's edge at byte `ch` of `line` is plain to see: between two ASCII characters
/// (other than a carriage return and a line feed), or at the line's start or end.
fn plain_edge(line: &[u8], ch: usize) -> bool {
    ch == 0 || ch >= line.len() || (line[ch].is_ascii() && line[ch - 1].is_ascii() && !(line[ch - 1] == b'\r' && line[ch] == b'\n'))
}

/// The start of the cluster holding byte `ch` (never between a letter and its marks), or the
/// line's end.
pub fn cluster_start(line: &str, ch: usize) -> usize {
    if ch >= line.len() {
        return line.len();
    }
    if plain_edge(line.as_bytes(), ch) {
        return ch;
    }
    start_back(line, floor_char(line, ch), false)
}

/// The start of the cluster before byte `ch` (a caret moving left: past a letter and its marks).
pub fn prev_boundary(line: &str, ch: usize) -> usize {
    let ch = ch.min(line.len());
    if ch == 0 {
        return 0;
    }
    let bytes = line.as_bytes();
    if bytes[ch - 1].is_ascii() && plain_edge(bytes, ch - 1) {
        return ch - 1;
    }
    start_back(line, ch, true)
}

/// The start of the cluster after the one at byte `ch`.
pub fn next_boundary(line: &str, ch: usize) -> usize {
    if ch >= line.len() {
        return line.len();
    }
    let bytes = line.as_bytes();
    if bytes[ch].is_ascii() && plain_edge(bytes, ch + 1) {
        return ch + 1;
    }
    let mut k = ch / BLOCK;
    while k * BLOCK < line.len() {
        if let Some(&(b, _, _)) = block_starts(line, k).iter().find(|&&(b, _, first)| first && b > ch) {
            return b;
        }
        k += 1;
    }
    line.len()
}

/// A letter, digit, `_` or `$`: what words are made of.
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// How a caret moves.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Unit {
    /// A character (a cluster: a letter with its marks, an emoji with its modifiers).
    Char,
    /// To a word's start or end (Ctrl with the arrows).
    Word,
    /// To the line's indent, then its start (Home); to its end (End).
    Line,
    /// To the text's start or end (Ctrl+Home, Ctrl+End).
    Doc,
}

/// Where moving from `at` by `unit`, back (`forward` false) or on, lands.
pub fn moved(lines: &[String], at: Pos, forward: bool, unit: Unit) -> Pos {
    // (From a place in the text: one past it moves from where it's clipped to)
    if lines.is_empty() {
        return Pos::default();
    }
    let at = clip(lines, at);
    let line = &lines[at.line];
    match unit {
        Unit::Char => {
            if !forward {
                if at.ch > 0 {
                    Pos::new(at.line, prev_boundary(line, at.ch))
                } else if at.line > 0 {
                    Pos::new(at.line - 1, lines[at.line - 1].len())
                } else {
                    at
                }
            } else if at.ch < line.len() {
                Pos::new(at.line, next_boundary(line, at.ch))
            } else if at.line + 1 < lines.len() {
                Pos::new(at.line + 1, 0)
            } else {
                at
            }
        }
        Unit::Word => {
            // By clusters, each told apart by its first character (a letter with its accents
            // is a letter): back or on over spaces, then over a word or a run of punctuation
            if !forward && at.ch == 0 {
                return moved(lines, at, false, Unit::Char);
            }
            if forward && at.ch == line.len() {
                return moved(lines, at, true, Unit::Char);
            }
            let mut kind: Option<bool> = None;
            let mut seen = 0;
            let mut stop = None;
            let mut last = at.ch;
            let mut step = |b: usize, c: char, first: bool| {
                if !first {
                    return true;
                }
                seen += 1;
                if seen > WORD_REACH {
                    stop = Some(if forward { b } else { last });
                    return false;
                }
                let k = match kind {
                    None if c.is_whitespace() => {
                        last = b;
                        return true;
                    }
                    None => *kind.insert(is_word_char(c)),
                    Some(k) => k,
                };
                if c.is_whitespace() || is_word_char(c) != k {
                    stop = Some(if forward { b } else { last });
                    return false;
                }
                last = b;
                true
            };
            if forward {
                each_char(line, at.ch, &mut step);
                Pos::new(at.line, stop.unwrap_or(line.len()))
            } else {
                each_char_back(line, at.ch, &mut step);
                Pos::new(at.line, stop.unwrap_or(last))
            }
        }
        Unit::Line => {
            // (The indent's end where a caret can be: not inside a space carrying a mark)
            let indent = cluster_start(line, indent_of(line).len());
            if forward {
                Pos::new(at.line, line.len())
            } else {
                Pos::new(at.line, if at.ch == indent { 0 } else { indent })
            }
        }
        Unit::Doc => {
            if forward {
                let last = lines.len() - 1;
                Pos::new(last, lines[last].len())
            } else {
                Pos::new(0, 0)
            }
        }
    }
}

/// The spaces and tabs a line starts with.
pub fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// The word at `at` as a selection, or None when `at` isn't in or beside one. Words are whole
/// clusters (a letter with its accents).
pub fn word_at(lines: &[String], at: Pos) -> Option<Selection> {
    let at = clip(lines, at);
    let line = lines.get(at.line)?;
    let (mut start, mut n) = (at.ch, 0);
    each_char_back(line, at.ch, |b, c, first| {
        if !first {
            return true;
        }
        n += 1;
        if n > WORD_REACH || !is_word_char(c) {
            return false;
        }
        start = b;
        true
    });
    let (mut end, mut n) = (None, 0);
    each_char(line, at.ch, |b, c, first| {
        if !first {
            return true;
        }
        n += 1;
        if n > WORD_REACH || !is_word_char(c) {
            end = Some(b);
            return false;
        }
        true
    });
    let end = end.unwrap_or(line.len());
    (start != end).then(|| Selection::range(Pos::new(at.line, start), Pos::new(at.line, end)))
}

/// The indent the text uses: a tab when more lines start with tabs than with spaces, otherwise
/// the commonest step between space indents, or four spaces when it has neither.
pub fn detect_indent(lines: &[String]) -> String {
    let mut tabs = 0;
    let mut widths = std::collections::HashMap::<usize, usize>::new();
    let mut previous = 0usize;
    for line in lines.iter().take(2000) {
        if line.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let spaces = line.len() - line.trim_start_matches(' ').len();
        if spaces == line.len() {
            continue;
        }
        let step = spaces.abs_diff(previous);
        if (2..=8).contains(&step) {
            *widths.entry(step).or_default() += 1;
        }
        previous = spaces;
    }
    let spaced: usize = widths.values().sum();
    if tabs > spaced {
        return "\t".into();
    }
    let width = widths.into_iter().max_by_key(|&(w, n)| (n, std::cmp::Reverse(w))).map(|(w, _)| w).unwrap_or(4);
    " ".repeat(width)
}

/// Byte offset of UTF-16 offset `u` in `line` (an LSP position, Task Proxy's token lengths).
pub fn byte_of_utf16(line: &str, u: usize) -> usize {
    bytes_of_utf16(line, &[u])[0]
}

/// UTF-16 offset of byte `ch` in `line`.
pub fn utf16_of_byte(line: &str, ch: usize) -> usize {
    utf16_of_bytes(line, &[ch])[0]
}

/// The order that sorts `keys`, for converting many places along a line in one pass.
fn sorted_order(keys: &[usize]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..keys.len()).collect();
    order.sort_by_key(|&i| keys[i]);
    order
}

/// Byte offsets of UTF-16 offsets `us` (in any order) in `line`, as `byte_of_utf16` gives each:
/// the line is read once, as far as the furthest of them, however many there are.
pub fn bytes_of_utf16(line: &str, us: &[usize]) -> Vec<usize> {
    let mut out = vec![line.len(); us.len()];
    let mut chars = line.char_indices();
    let (mut n, mut steps) = (0, 0);
    let mut next = chars.next();
    for i in sorted_order(us) {
        while let Some((_, c)) = next
            && n < us[i]
        {
            n += c.len_utf16();
            steps += 1;
            next = chars.next();
        }
        out[i] = next.map_or(line.len(), |(b, _)| b);
    }
    count(Count::Utf16Steps, steps);
    out
}

/// UTF-16 offsets of bytes `chs` (in any order) in `line`, as `utf16_of_byte` gives each, the
/// line read once as far as the furthest of them.
pub fn utf16_of_bytes(line: &str, chs: &[usize]) -> Vec<usize> {
    let mut out = vec![0; chs.len()];
    let mut chars = line.char_indices().peekable();
    let (mut n, mut steps) = (0, 0);
    for i in sorted_order(chs) {
        while let Some(&(b, c)) = chars.peek()
            && b < chs[i]
        {
            n += c.len_utf16();
            steps += 1;
            chars.next();
        }
        out[i] = n;
    }
    count(Count::Utf16Steps, steps);
    out
}

/// The places `needle` is found in `lines` from `start` on, wrapping round to the start, at most
/// `limit` of them: for adding the next match (Ctrl+D) and selecting all of them. Matches
/// inside a cluster (`whole_clusters`) are passed over, counting toward no limit.
pub fn find_all(lines: &[String], needle: &str, limit: usize) -> Vec<(Pos, Pos)> {
    let mut out = Vec::new();
    if limit == 0 {
        return out;
    }
    find_each(lines, needle, false, Pos::default(), |a, b| {
        if whole_clusters(lines, a, b) {
            out.push((a, b));
        }
        out.len() >= limit
    });
    out
}

/// Whether a match from `a` to `b` starts and ends on clusters' edges: one that doesn't (an
/// `e` with an accent after it, matching `e`) would leave a caret between a letter and its
/// marks, where typing goes in.
pub(crate) fn whole_clusters(lines: &[String], a: Pos, b: Pos) -> bool {
    cluster_start(&lines[a.line], a.ch) == a.ch && cluster_start(&lines[b.line], b.ch) == b.ch
}

/// Calls `f` with each place `needle` is found in `lines` starting at `start` or after, in the
/// text's order, until it returns true. With `overlapping`, a match may start inside the one
/// before (`aa` twice in `aaa`).
pub(crate) fn find_each(lines: &[String], needle: &str, overlapping: bool, start: Pos, mut f: impl FnMut(Pos, Pos) -> bool) {
    if needle.is_empty() {
        return;
    }
    let parts: Vec<&str> = needle.split('\n').collect();
    if parts.len() == 1 {
        for (li, line) in lines.iter().enumerate().skip(start.line) {
            let mut from = if li == start.line { floor_char(line, start.ch) } else { 0 };
            while let Some(i) = line[from..].find(needle) {
                let s = from + i;
                if Pos::new(li, s) >= start && f(Pos::new(li, s), Pos::new(li, s + needle.len())) {
                    return;
                }
                from = if overlapping { s + line[s..].chars().next().map_or(1, char::len_utf8) } else { s + needle.len() };
            }
        }
        return;
    }
    // Over several lines: the first part ends a line, the middle ones are whole lines, and the
    // last starts one
    let n = parts.len();
    // Where the last match taken ends: without `overlapping`, one starting before it is passed
    // over (`a\na` in `a\na\na` is found once, not twice sharing the middle line)
    let mut last_end = Pos::default();
    // A match starting on line `li` (its middle lines already found to match): false to stop
    let mut at = |li: usize| -> bool {
        let first = &lines[li];
        let a = Pos::new(li, first.len().saturating_sub(parts[0].len()));
        if a < start || (!overlapping && a < last_end) {
            return true;
        }
        count(Count::MatchLines, 2);
        if !first.ends_with(parts[0]) || !lines[li + n - 1].starts_with(parts[n - 1]) {
            return true;
        }
        let b = Pos::new(li + n - 1, parts[n - 1].len());
        if f(a, b) {
            return false;
        }
        last_end = b;
        true
    };
    let middle = &parts[1..n - 1];
    if middle.is_empty() {
        for li in start.line..(lines.len() + 1).saturating_sub(n) {
            if !at(li) {
                return;
            }
        }
        return;
    }
    // The middle lines found by Knuth, Morris and Pratt's search, with lines as its letters: each
    // line is compared a few times at most, however many lines the needle has
    let m = middle.len();
    let mut fail = vec![0usize; m];
    let mut k = 0;
    for i in 1..m {
        while k > 0 && middle[i] != middle[k] {
            k = fail[k - 1];
        }
        if middle[i] == middle[k] {
            k += 1;
        }
        fail[i] = k;
    }
    let mut k = 0;
    // (The middle's last line is followed by the needle's last: it's before the text's last)
    for (j, line) in lines.iter().enumerate().take(lines.len().saturating_sub(1)).skip(start.line + 1) {
        count(Count::MatchLines, 1);
        while k > 0 && *line != middle[k] {
            count(Count::MatchLines, 1);
            k = fail[k - 1];
        }
        if *line == middle[k] {
            k += 1;
        }
        if k == m {
            k = fail[m - 1];
            if !at(j - m) {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::take_count;
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.split('\n').map(String::from).collect()
    }

    fn apply_all(text: &mut Vec<String>, changes: &[Change]) {
        let mut sorted = changes.to_vec();
        sorted.sort_by_key(|c| std::cmp::Reverse(c.from));
        for c in &sorted {
            apply_change(text, c);
        }
    }

    #[test]
    fn positions_are_clipped_into_the_text_and_onto_characters() {
        let l = lines("héllo\nab");
        assert_eq!(clip(&l, Pos::new(9, 9)), Pos::new(1, 2));
        assert_eq!(clip(&l, Pos::new(0, 2)), Pos::new(0, 1), "inside é: back to its start");
        assert_eq!(text_between(&l, Pos::new(0, 1), Pos::new(1, 1)), "éllo\na");
        assert_eq!(text_between(&l, Pos::new(1, 1), Pos::new(0, 1)), "éllo\na", "either order");
    }

    #[test]
    fn final_ranges_of_changes_apply_edit_would_clip_or_refuse_never_panic() {
        // Far past a line's end: stops at the end of the numbers
        assert_eq!(final_ranges(&[Change::insert(Pos::new(0, usize::MAX), "x")]), vec![(Pos::new(0, usize::MAX), Pos::new(0, usize::MAX))]);
        assert_eq!(final_ranges(&[Change::insert(Pos::new(usize::MAX, 0), "x\ny")]), vec![(Pos::new(usize::MAX, 0), Pos::new(usize::MAX, 1))]);
        let far = final_ranges(&[Change::new(Pos::new(0, 0), Pos::new(usize::MAX, usize::MAX), ""), Change::insert(Pos::new(usize::MAX, usize::MAX), "z")]);
        assert_eq!(far[0], (Pos::new(0, 0), Pos::new(0, 0)));
        // Overlapping: the second as if it started where the first ends
        let o = final_ranges(&[Change::new(Pos::new(0, 0), Pos::new(0, 5), ""), Change::new(Pos::new(0, 2), Pos::new(0, 3), "x")]);
        assert_eq!(o, vec![(Pos::new(0, 0), Pos::new(0, 0)), (Pos::new(0, 0), Pos::new(0, 1))]);
        let o = final_ranges(&[Change::new(Pos::new(0, 0), Pos::new(3, 0), "a"), Change::new(Pos::new(1, 0), Pos::new(2, 0), "b\n")]);
        assert_eq!(o, vec![(Pos::new(0, 0), Pos::new(0, 1)), (Pos::new(0, 1), Pos::new(1, 0))]);
        // Backwards: from its start to its end, as apply_edit takes it
        assert_eq!(final_ranges(&[Change::new(Pos::new(2, 0), Pos::new(0, 0), "x")]), vec![(Pos::new(0, 0), Pos::new(0, 1))]);
    }

    #[test]
    fn changes_land_where_final_ranges_says_whatever_their_order() {
        let mut l = lines("one two\nthree\nfour");
        let changes = vec![
            Change::new(Pos::new(2, 0), Pos::new(2, 4), "4"),
            Change::insert(Pos::new(0, 3), "!\n"),
            Change::new(Pos::new(0, 4), Pos::new(1, 2), "x"),
        ];
        let finals = final_ranges(&changes);
        apply_all(&mut l, &changes);
        assert_eq!(l, lines("one!\n xree\n4"));
        assert_eq!(finals[1], (Pos::new(0, 3), Pos::new(1, 0)));
        assert_eq!(finals[2], (Pos::new(1, 1), Pos::new(1, 2)));
        assert_eq!(finals[0], (Pos::new(2, 0), Pos::new(2, 1)));
        // Several on one line: each moved by those before it
        let mut l = lines("a b c");
        let changes: Vec<Change> = [0, 2, 4].iter().map(|&c| Change::insert(Pos::new(0, c), "xy")).collect();
        let finals = final_ranges(&changes);
        apply_all(&mut l, &changes);
        assert_eq!(l, lines("xya xyb xyc"));
        assert_eq!(finals.iter().map(|f| f.1.ch).collect::<Vec<_>>(), vec![2, 6, 10]);
    }

    #[test]
    fn overlapping_selections_merge_keeping_the_primary() {
        let s = |a: (usize, usize), h: (usize, usize)| Selection::range(Pos::new(a.0, a.1), Pos::new(h.0, h.1));
        let list = [s((0, 5), (0, 8)), s((0, 0), (0, 2)), s((0, 6), (0, 10)), s((1, 0), (1, 0)), s((1, 0), (1, 0))];
        let (merged, primary) = merge_selections(&list, 2);
        assert_eq!(merged, vec![s((0, 0), (0, 2)), s((0, 5), (0, 10)), s((1, 0), (1, 0))]);
        assert_eq!(primary, 1, "merged into the one it overlapped");
        // Touching ranges stay apart; a backwards one stays backwards
        let (merged, _) = merge_selections(&[s((0, 4), (0, 2)), s((0, 4), (0, 6))], 0);
        assert_eq!(merged.len(), 2);
        let (merged, _) = merge_selections(&[s((0, 4), (0, 1)), s((0, 3), (0, 2))], 0);
        assert_eq!(merged, vec![s((0, 4), (0, 1))]);
    }

    #[test]
    fn merged_selections_keep_room_for_only_those_left() {
        // (The editor keeps the list: thousands of carets at one place are one, not room for all)
        let list = vec![Selection::caret(Pos::new(0, 0)); 10_000];
        let (merged, _) = merge_selections(&list, 0);
        assert_eq!(merged.len(), 1);
        assert!(merged.capacity() < 16, "room for {}", merged.capacity());
    }

    #[test]
    fn carets_move_by_cluster_word_line_and_document() {
        let l = lines("  let x_1 = a+b;\ne\u{301}👍🏽!");
        let m = |at: (usize, usize), fwd, u| {
            let p = moved(&l, Pos::new(at.0, at.1), fwd, u);
            (p.line, p.ch)
        };
        assert_eq!(m((0, 6), true, Unit::Word), (0, 9), "over x_1");
        assert_eq!(m((0, 9), true, Unit::Word), (0, 11), "over the space and =");
        assert_eq!(m((0, 15), false, Unit::Word), (0, 14), "back over b only");
        assert_eq!(m((0, 0), false, Unit::Word), (0, 0));
        assert_eq!(m((0, 16), true, Unit::Char), (1, 0), "onto the next line");
        assert_eq!(m((1, 0), true, Unit::Char), (1, 3), "e and its accent together");
        assert_eq!(m((1, 3), true, Unit::Char), (1, 11), "the thumb and its skin tone");
        assert_eq!(m((1, 11), false, Unit::Char), (1, 3));
        assert_eq!(m((0, 9), false, Unit::Line), (0, 2), "to the indent");
        assert_eq!(m((0, 2), false, Unit::Line), (0, 0), "then the start");
        assert_eq!(m((0, 3), true, Unit::Doc), (1, l[1].len()));
    }

    #[test]
    fn columns_count_tabs_to_the_next_stop_and_marks_as_none() {
        let line = "\tab\tc";
        assert_eq!(column_of(line, 1, 4), 4);
        assert_eq!(column_of(line, 4, 4), 8);
        assert_eq!(ch_at_column(line, 1, 4), 0, "nearer the tab's start");
        assert_eq!(ch_at_column(line, 2, 4), 1, "halfway: after it");
        assert_eq!(ch_at_column(line, 99, 4), line.len());
        let accented = "e\u{301}x";
        assert_eq!(column_of(accented, 3, 4), 1);
        assert_eq!(ch_at_column(accented, 1, 4), 3, "after the whole accented letter");
    }

    #[test]
    fn words_indents_and_utf16_offsets() {
        let l = lines("fn add_one(x) {}");
        assert_eq!(word_at(&l, Pos::new(0, 5)), Some(Selection::range(Pos::new(0, 3), Pos::new(0, 10))));
        assert_eq!(word_at(&l, Pos::new(0, 13)), None);
        assert_eq!(detect_indent(&lines("a\n  b\n    c\n  d")), "  ");
        assert_eq!(detect_indent(&lines("a\n\tb\n\t\tc")), "\t");
        assert_eq!(detect_indent(&lines("plain")), "    ");
        let s = "a😀b";
        assert_eq!(byte_of_utf16(s, 3), 5, "the emoji is two UTF-16 units");
        assert_eq!(utf16_of_byte(s, 5), 3);
    }

    #[test]
    fn matches_are_found_on_one_line_and_across_lines() {
        let l = lines("ab ab\nxab\nab");
        assert_eq!(find_all(&l, "ab", 100).len(), 4);
        assert_eq!(find_all(&l, "ab", 2).len(), 2);
        assert_eq!(find_all(&l, "ab\nx", 100), vec![(Pos::new(0, 3), Pos::new(1, 1))]);
    }

    #[test]
    fn matches_across_lines_never_share_a_line_unless_overlapping_is_asked_for() {
        let l = lines("a\na\na");
        assert_eq!(find_all(&l, "a\na", 100), vec![(Pos::new(0, 0), Pos::new(1, 1))]);
        let mut all = Vec::new();
        find_each(&l, "a\na", true, Pos::default(), |a, b| {
            all.push((a, b));
            false
        });
        assert_eq!(all, vec![(Pos::new(0, 0), Pos::new(1, 1)), (Pos::new(1, 0), Pos::new(2, 1))]);
        // A match whose start is past the last one's end on the same line is still found
        let l = lines("x\nab\nab\nc");
        assert_eq!(find_all(&l, "b\na", 100), vec![(Pos::new(1, 1), Pos::new(2, 1))]);
        let l = lines("ab\nab\nab");
        assert_eq!(find_all(&l, "b\na", 100).len(), 2, "the second starts after the first ends");
    }

    #[test]
    fn word_moves_and_words_keep_accents_on_their_letters() {
        // e with a combining accent twice, then another word
        let l = lines("e\u{0301}e\u{0301} x\u{0301}y");
        let len = l[0].len();
        assert_eq!(moved(&l, Pos::new(0, 0), true, Unit::Word), Pos::new(0, 6), "over both letters and accents");
        assert_eq!(moved(&l, Pos::new(0, len), false, Unit::Word), Pos::new(0, 7));
        assert_eq!(moved(&l, Pos::new(0, 6), false, Unit::Word), Pos::new(0, 0));
        assert_eq!(word_at(&l, Pos::new(0, 3)).map(|s| (s.from().ch, s.to().ch)), Some((0, 6)));
        // A mark after punctuation goes with the punctuation
        let l = lines("a.\u{0301}b");
        assert_eq!(moved(&l, Pos::new(0, 1), true, Unit::Word), Pos::new(0, 4));
    }

    /// Every place `needle` (over several lines) is found, as `find_each` gives them, by
    /// comparing every line at every start.
    fn find_naive(lines: &[String], needle: &str, overlapping: bool, start: Pos) -> Vec<(Pos, Pos)> {
        let parts: Vec<&str> = needle.split('\n').collect();
        let n = parts.len();
        let (mut out, mut last_end) = (Vec::new(), Pos::default());
        for li in start.line..lines.len() {
            if li + n > lines.len() {
                break;
            }
            let ok = lines[li].ends_with(parts[0]) && (1..n - 1).all(|k| lines[li + k] == parts[k]) && lines[li + n - 1].starts_with(parts[n - 1]);
            let (a, b) = (Pos::new(li, lines[li].len() - parts[0].len().min(lines[li].len())), Pos::new(li + n - 1, parts[n - 1].len()));
            if ok && a >= start && (overlapping || a >= last_end) {
                out.push((a, b));
                last_end = b;
            }
        }
        out
    }

    #[test]
    fn matches_over_many_lines_are_found_comparing_each_line_a_few_times() {
        // Every match, as comparing every line at every start finds them
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut r = |k: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % k as u64) as usize
        };
        let words = ["a", "b", "ab", "ba", ""];
        for _ in 0..3000 {
            let text: Vec<String> = (0..r(12) + 1).map(|_| words[r(words.len())].to_string()).collect();
            let needle = (0..r(4) + 2).map(|_| words[r(words.len())]).collect::<Vec<_>>().join("\n");
            let start = Pos::new(r(text.len()), r(3));
            for overlapping in [false, true] {
                let mut found = Vec::new();
                find_each(&text, &needle, overlapping, start, |a, b| {
                    found.push((a, b));
                    false
                });
                assert_eq!(found, find_naive(&text, &needle, overlapping, start), "{text:?} {needle:?} {start:?} {overlapping}");
            }
        }
        // Half of many equal lines, found in the rest: each line compared a few times
        let n = 40_000;
        let text = vec!["a".to_string(); n];
        let needle = vec!["a"; n / 2].join("\n");
        take_count(Count::MatchLines);
        assert_eq!(find_all(&text, &needle, 100), vec![(Pos::new(0, 0), Pos::new(n / 2 - 1, 1)), (Pos::new(n / 2, 0), Pos::new(n - 1, 1))]);
        assert!(take_count(Count::MatchLines) < 4 * n, "lines compared");
    }

    /// Each character's byte and whether it starts a cluster, read from the whole line.
    fn whole_line_starts(line: &str) -> Vec<(usize, bool)> {
        let chars: Vec<char> = line.chars().collect();
        let cl = crate::text::cluster_starts(&chars);
        line.char_indices().enumerate().map(|(i, (b, _))| (b, cl[i] == i)).collect()
    }

    #[test]
    fn cluster_edges_and_columns_read_near_the_place_find_what_the_whole_line_says() {
        // Longer than a chunk, with marks, joiners, skin tones, flags and tabs
        let unit = "e\u{301}👍🏽!\u{1F1FA}\u{1F1F8}\u{1F1EB}\u{1F1F7}\u{1F1EA}a\u{200d}b\tx\u{301}\u{302}\u{303}y ";
        let line = unit.repeat(400);
        let st = whole_line_starts(&line);
        let starts: Vec<usize> = st.iter().filter(|s| s.1).map(|s| s.0).collect();
        let mut col = 0;
        let mut cols = Vec::new();
        for &(b, first) in &st {
            if first {
                cols.push((b, col));
                col = if line.as_bytes()[b] == b'\t' { col + 4 - col % 4 } else { col + 1 };
            }
        }
        for (i, &(b, _)) in st.iter().enumerate().step_by(7) {
            let start = *starts.iter().rev().find(|&&s| s <= b).unwrap();
            assert_eq!(cluster_start(&line, b), start, "{i}");
            assert_eq!(prev_boundary(&line, b), starts.iter().rev().find(|&&s| s < b).copied().unwrap_or(0), "{i}");
            assert_eq!(next_boundary(&line, b), starts.iter().find(|&&s| s > b).copied().unwrap_or(line.len()), "{i}");
            let c = cols.iter().rev().find(|c| c.0 < b).map_or(0, |c| if line.as_bytes()[c.0] == b'\t' { c.1 + 4 - c.1 % 4 } else { c.1 + 1 });
            assert_eq!(column_of(&line, b, 4), c, "{i}");
            if starts.contains(&b) {
                assert_eq!(ch_at_column(&line, c, 4), b, "{i}");
            }
        }
    }

    #[test]
    fn moving_a_caret_on_a_long_line_reads_only_around_it() {
        let mut line = "a".repeat(1_000_000);
        line.replace_range(500_000..500_001, " ");
        let l = vec![line];
        let at = Pos::new(0, 400_000);
        take_count(Count::Scanned);
        for fwd in [true, false] {
            moved(&l, at, fwd, Unit::Char);
        }
        cluster_start(&l[0], 400_000);
        assert!(take_count(Count::Scanned) < 2_000, "a character's edges");
        // Words: a long one is crossed in steps
        assert_eq!(moved(&l, Pos::new(0, 499_998), true, Unit::Word), Pos::new(0, 500_000));
        assert_eq!(moved(&l, Pos::new(0, 500_003), false, Unit::Word), Pos::new(0, 500_001));
        assert_eq!(moved(&l, at, true, Unit::Word).ch - at.ch, WORD_REACH);
        assert!(word_at(&l, at).is_some());
        assert!(take_count(Count::Scanned) < 100_000, "words");
        // Columns are counted to the place only
        assert_eq!(column_of(&l[0], 100, 4), 100);
        assert_eq!(ch_at_column(&l[0], 100, 4), 100);
        assert!(take_count(Count::Scanned) < 20_000, "columns");
    }

    /// Changes made one at a time from the end, as before they were made in one pass.
    fn one_at_a_time(lines: &mut Vec<String>, changes: &[Change]) {
        for c in changes.iter().rev() {
            let head = lines[c.from.line][..c.from.ch].to_string();
            let tail = lines[c.to.line][c.to.ch..].to_string();
            let text = format!("{head}{}{tail}", c.text);
            lines.splice(c.from.line..=c.to.line, text.split('\n').map(String::from));
        }
    }

    /// A place moved by changes made one at a time from the end.
    fn moved_one_at_a_time(changes: &[Change], mut p: Pos) -> Pos {
        for c in changes.iter().rev() {
            let added = c.text.split('\n').count();
            let delta = added as isize - 1 - (c.to.line - c.from.line) as isize;
            let end_ch = if added == 1 { c.from.ch } else { 0 } + c.text.rsplit('\n').next().map_or(0, str::len);
            p = if p.line > c.to.line {
                Pos::new((p.line as isize + delta) as usize, p.ch)
            } else if p.line == c.to.line && p.ch >= c.to.ch {
                Pos::new((p.line as isize + delta) as usize, p.ch - c.to.ch + end_ch)
            } else if p > c.from {
                c.from
            } else {
                p
            };
        }
        p
    }

    #[test]
    fn changes_made_in_one_pass_give_the_text_and_places_of_making_them_one_at_a_time() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut r = |k: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % k as u64) as usize
        };
        let texts = ["", "x", "yz", "\n", "a\nb", "\n\n", "é\n"];
        for _ in 0..2000 {
            let lines: Vec<String> = (0..r(5) + 1).map(|_| "abcdef"[..r(7)].to_string()).collect();
            // Places in order, paired off into changes that never overlap
            let mut places: Vec<Pos> = (0..2 * (r(4) + 1)).map(|_| {
                let l = r(lines.len());
                Pos::new(l, r(lines[l].len() + 1))
            }).collect();
            places.sort();
            let changes: Vec<Change> = places.chunks(2).map(|p| Change::new(p[0], p[1], texts[r(texts.len())])).collect();
            let (mut a, mut b) = (lines.clone(), lines.clone());
            let (first, last_old, last_new) = apply_changes(&mut a, &changes);
            one_at_a_time(&mut b, &changes);
            assert_eq!(a, b, "{lines:?} {changes:?}");
            assert_eq!((a.len() as isize - lines.len() as isize), last_new as isize - last_old as isize);
            assert_eq!((&lines[..first], &lines[last_old + 1..]), (&a[..first], &a[last_new + 1..]));
            let finals = final_ranges(&changes);
            for l in 0..lines.len() {
                for ch in 0..=lines[l].len() {
                    let p = Pos::new(l, ch);
                    assert_eq!(map_through(&changes, &finals, p), moved_one_at_a_time(&changes, p), "{p:?} {lines:?} {changes:?}");
                }
            }
        }
    }

    #[test]
    fn places_far_past_a_lines_end_move_through_edits_without_overflowing() {
        let changes = vec![Change::new(Pos::new(0, 1), Pos::new(0, 2), "xyz"), Change::new(Pos::new(1, 0), Pos::new(1, 1), "a\nb")];
        let finals = final_ranges(&changes);
        assert_eq!(map_through(&changes, &finals, Pos::new(0, usize::MAX)), Pos::new(0, usize::MAX));
        assert_eq!(map_through(&changes, &finals, Pos::new(usize::MAX, 3)), Pos::new(usize::MAX, 3));
    }

    /// Random lines of every piece clusters are made of (letters with marks and long runs of
    /// marks, joiners and chains of them, skin tones, selectors, keycaps, tags, Hangul jamo, an
    /// Indic conjunct, CRLF, and runs of flag halves, even and odd, long enough to cross blocks
    /// at any byte), several blocks long: every place reading near itself finds what the whole
    /// line says.
    #[test]
    fn every_place_finds_the_clusters_the_whole_line_has_on_lines_of_every_kind_of_cluster() {
        let ri = |n: usize| "\u{1F1FA}\u{1F1F8}\u{1F1EB}".chars().cycle().take(n).collect::<String>();
        let runs: Vec<String> = [1, 2, 3, 63, 64, 65, 129, 200, 301].iter().map(|&n| ri(n)).collect();
        let marks: Vec<String> = [70, 200].iter().map(|&n| format!("e{}", "\u{301}".repeat(n))).collect();
        let joined = format!("👨{}", "\u{200d}👩".repeat(40));
        let mut pieces: Vec<&str> = vec![
            "a", "x", " ", "\t", "\r\n", "\r", "é", "e\u{301}", "\u{301}", "x\u{301}\u{302}", "\u{200d}", "\u{200c}", "a\u{200d}b", "👨\u{200d}👩\u{200d}👧",
            "👍🏽", "\u{1F3FB}", "\u{FE0F}", "❤\u{FE0F}", "1\u{FE0F}\u{20E3}", "🏴\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}", "\u{1100}\u{1161}\u{11A8}",
            "한", "क\u{94D}ष", "字", "😀", &joined,
        ];
        pieces.extend(runs.iter().map(String::as_str));
        pieces.extend(marks.iter().map(String::as_str));
        let mut seed = 0x51_7CC1_B727_220Au64;
        let mut r = |k: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % k as u64) as usize
        };
        for round in 0..150 {
            let mut line = String::new();
            while line.len() < 1_000 + r(2_500) {
                line.push_str(pieces[r(pieces.len())]);
            }
            assert!(line.len() <= REACH);
            let st = whole_line_starts(&line);
            let starts: Vec<usize> = st.iter().filter(|s| s.1).map(|s| s.0).collect();
            let mut walked = Vec::new();
            each_char(&line, 0, |b, _, first| {
                if first {
                    walked.push(b);
                }
                true
            });
            assert_eq!(walked, starts, "round {round}: going along {line:?}");
            let mut back = Vec::new();
            each_char_back(&line, line.len(), |b, _, first| {
                if first {
                    back.push(b);
                }
                true
            });
            back.reverse();
            assert_eq!(back, starts, "round {round}: going back along {line:?}");
            for &(b, _) in st.iter().skip(r(3)).step_by(3) {
                let at = format!("round {round}, byte {b} of {line:?}");
                assert_eq!(cluster_start(&line, b), *starts.iter().rev().find(|&&s| s <= b).unwrap(), "{at}");
                assert_eq!(prev_boundary(&line, b), starts.iter().rev().find(|&&s| s < b).copied().unwrap_or(0), "{at}");
                assert_eq!(next_boundary(&line, b), starts.iter().find(|&&s| s > b).copied().unwrap_or(line.len()), "{at}");
                let mut from_here = None;
                each_char(&line, b, |b, _, first| {
                    from_here = Some((b, first));
                    false
                });
                assert_eq!(from_here, Some((b, starts.binary_search(&b).is_ok())), "{at}: read from there");
            }
        }
    }

    #[test]
    fn a_run_of_flags_at_an_odd_byte_is_paired_from_its_start_however_long() {
        let line = format!("x{}", "\u{1F1FA}\u{1F1F8}".repeat(100));
        let starts: Vec<usize> = whole_line_starts(&line).into_iter().filter(|s| s.1).map(|s| s.0).collect();
        assert_eq!(starts, std::iter::once(0).chain((0..100).map(|i| 1 + 8 * i)).collect::<Vec<_>>());
        let mut walked = vec![0];
        while let Some(&b) = walked.last().filter(|&&b| b < line.len()) {
            walked.push(next_boundary(&line, b));
        }
        walked.pop();
        assert_eq!(walked, starts, "each caret move right crosses one flag");
        assert_eq!(prev_boundary(&line, 521), 513, "Backspace takes one flag");
        assert_eq!(cluster_start(&line, 517), 513, "a caret put inside a flag goes to its start");
    }

    /// Each character of `line` and whether it starts a cluster, every block read afresh: what
    /// `BLOCK` says clusters are.
    fn blocks_afresh(line: &str) -> Vec<(usize, char, bool)> {
        (0..line.len().div_ceil(BLOCK)).flat_map(|k| block_starts(line, k)).collect()
    }

    /// Random lines with long runs (marks, flag halves and joined emoji, each more than `REACH`
    /// bytes, starting at any byte) between short pieces and ASCII: walking along them, carrying
    /// what each block read to the next, from the start or any place, finds what reading each
    /// block afresh finds; outside long runs, that's the whole line's clusters; and the same
    /// text moved along the line by any number of bytes keeps its clusters outside long runs.
    #[test]
    fn a_walk_along_a_line_finds_what_reading_each_block_afresh_finds() {
        let long: Vec<String> = vec![
            format!("e{}", "\u{301}".repeat(2_100)),
            format!("x{}", "\u{302}\u{303}".repeat(1_300)),
            "\u{1F1FA}\u{1F1F8}".repeat(560),
            "\u{1F1FA}".repeat(1_201),
            format!("👨{}", "\u{200d}👩".repeat(600)),
        ];
        let short = ["a", "bc", " ", "\t", "é", "e\u{301}", "\u{301}", "👍🏽", "\u{1F1FA}\u{1F1F8}", "字", "\r\n", "\u{200d}"];
        let mut seed = 0x6A09_E667_F3BC_C908u64;
        let mut r = |k: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % k as u64) as usize
        };
        for round in 0..40 {
            // (Starting with a sure start, so letters put before it change nothing after)
            let mut line = String::from("a");
            for _ in 0..r(4) + 1 {
                for _ in 0..r(300) {
                    line.push_str(short[r(short.len())]);
                }
                if r(3) == 0 {
                    line.push_str(&"a".repeat(r(2_000)));
                }
                line.push_str(&long[r(long.len())]);
            }
            let afresh = blocks_afresh(&line);
            let mut walked = Vec::new();
            each_char(&line, 0, |b, c, first| {
                walked.push((b, c, first));
                true
            });
            assert_eq!(walked.len(), afresh.len(), "round {round}");
            assert!(walked == afresh, "round {round}: walking along differs from reading each block afresh");
            for _ in 0..20 {
                let from = floor_char(&line, r(line.len()));
                let mut got = Vec::new();
                each_char(&line, from, |b, c, first| {
                    got.push((b, c, first));
                    got.len() < 3 * BLOCK
                });
                let i = afresh.partition_point(|a| a.0 < from);
                assert!(got[..] == afresh[i..i + got.len()], "round {round}: walking from {from}");
            }
            // Outside long runs, the whole line's clusters
            let runs = long_runs(&line);
            let inside = |b: usize| runs.iter().any(|&(a, q)| a <= b && b < q);
            for ((b, _, first), (wb, whole)) in afresh.iter().zip(whole_line_starts(&line)) {
                assert_eq!(*b, wb);
                assert!(inside(*b) || *first == whole, "round {round}: byte {b} outside the long runs {runs:?}");
            }
            // Moved along by bytes that aren't a whole block: the same clusters outside long runs
            let pad = "a".repeat(r(BLOCK - 1) + 1);
            let moved = format!("{pad}{line}");
            let moved_runs = long_runs(&moved);
            let moved_starts = blocks_afresh(&moved);
            for (&(b, _, first), &(mb, _, mfirst)) in afresh.iter().zip(&moved_starts[pad.len()..]) {
                assert_eq!(b + pad.len(), mb);
                if !inside(b) && !moved_runs.iter().any(|&(a, q)| a <= mb && mb < q) {
                    assert_eq!(first, mfirst, "round {round}: byte {b} moved {} bytes", pad.len());
                }
            }
        }
    }

    #[test]
    fn walking_a_whole_line_reads_each_block_once_or_twice_however_long_its_clusters() {
        // Clusters of a letter and 2,047 marks, and a long run of flag halves
        let marks = format!("a{}", "\u{301}".repeat(2_047)).repeat(60);
        let flags = "\u{1F1FA}\u{1F1F8}".repeat(30_000);
        let mixed = "a\u{301}b ".repeat(40_000);
        for line in [marks, flags, mixed] {
            take_count(Count::Scanned);
            let mut n = 0;
            each_char(&line, 0, |_, _, _| {
                n += 1;
                true
            });
            assert_eq!(n, line.chars().count());
            let read = take_count(Count::Scanned);
            assert!(read <= 3 * n + 2 * REACH, "{read} read for {n} characters");
            // Columns, the whole line's
            column_of(&line, line.len(), 4);
            let read = take_count(Count::Scanned);
            assert!(read <= 3 * n + 2 * REACH, "{read} read counting {n} characters' columns");
        }
    }

    #[test]
    fn every_place_agrees_where_clusters_are_in_a_run_of_marks_too_long_to_read_whole() {
        let line = format!("e{}x👍🏽{}é", "\u{301}".repeat(3_000), "\u{302}".repeat(2_500));
        let mut starts = Vec::new();
        each_char(&line, 0, |b, _, first| {
            if first {
                starts.push(b);
            }
            true
        });
        // (Every few characters: each reads back as far as `REACH` for a cluster's start)
        for (b, _) in line.char_indices().step_by(7) {
            assert_eq!(cluster_start(&line, b) == b, starts.contains(&b), "{b}: a start going along the line, and looking there");
            let next = next_boundary(&line, b);
            assert!(next == line.len() || cluster_start(&line, next) == next, "{b}: next {next} is a start");
            let prev = prev_boundary(&line, b);
            assert_eq!(cluster_start(&line, prev), prev, "{b}: previous {prev} is a start");
            assert!(prev < b || b == 0);
        }
        assert!(starts.len() < 40, "the long runs are split only where blocks start, past what's read: {starts:?}");
        assert!(starts.len() > 5, "{starts:?}");
    }

    /// A cluster carried from one block into the next with an even number of characters, ending
    /// with a joiner (not a flag half), then two flag halves: they pair from the cluster's start,
    /// so the second joins it too, read along the line or from anywhere.
    #[test]
    fn flag_halves_after_a_joiner_pair_from_their_clusters_start_across_a_block() {
        // (The joiner ends at byte 256, the first block's end: "a" and 127 more characters)
        let line = format!("a{}\u{200d}\u{1F1FA}\u{1F1FA} next", "\u{301}".repeat(126));
        let whole: Vec<usize> = whole_line_starts(&line).into_iter().filter(|s| s.1).map(|s| s.0).collect();
        assert_eq!(&whole[..2], &[0, 264], "one cluster up to the space");
        let mut walked = Vec::new();
        each_char(&line, 0, |b, _, first| {
            if first {
                walked.push(b);
            }
            true
        });
        assert_eq!(walked, whole, "walking along the line");
        assert_eq!(column_of(&line, 264, 4), 1);
        assert_eq!(next_boundary(&line, 0), 264);
        assert_eq!(cluster_start(&line, 260), 0);
        assert_eq!(moved(std::slice::from_ref(&line), Pos::new(0, 0), true, Unit::Word), Pos::new(0, 264), "Ctrl+Right");
    }

    /// Random lines of every kind of piece (runs of marks, flags and joiners, long and short,
    /// starting at any byte): walking along them finds what reading each block afresh finds.
    #[test]
    fn a_walk_along_random_lines_finds_what_reading_each_block_afresh_finds() {
        for seed in 1..60u64 {
            let mut r = TestRng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) | 1);
            let n = 200 + r.r(30_000);
            let line = r.line(n);
            let afresh = blocks_afresh(&line);
            let mut walked = Vec::new();
            each_char(&line, 0, |b, c, first| {
                walked.push((b, c, first));
                true
            });
            assert!(walked == afresh, "seed {seed}: walking along differs from reading each block afresh");
        }
    }

    /// Places past the text, a tab width of any size and no lines at all are taken as the editor
    /// takes them: clipped into the text, the tab held to `MOST_TAB_WIDTH`.
    #[test]
    fn the_public_functions_clip_what_they_are_given() {
        let l = lines("ab\u{301}c\nx");
        // Past the last line or its end: from the end
        assert_eq!(moved(&l, Pos::new(5, 0), true, Unit::Char), Pos::new(1, 1));
        assert_eq!(moved(&l, Pos::new(5, 0), false, Unit::Char), Pos::new(0, 5));
        assert_eq!(moved(&l, Pos::new(usize::MAX, usize::MAX), false, Unit::Word), Pos::new(1, 0));
        assert_eq!(moved(&l, Pos::new(0, usize::MAX), true, Unit::Char), Pos::new(1, 0));
        assert_eq!(word_at(&l, Pos::new(9, 0)), Some(Selection::range(Pos::new(1, 0), Pos::new(1, 1))));
        assert_eq!(word_at(&l, Pos::new(0, usize::MAX)), Some(Selection::range(Pos::new(0, 0), Pos::new(0, 5))));
        // No lines
        let none: Vec<String> = Vec::new();
        for unit in [Unit::Char, Unit::Word, Unit::Line, Unit::Doc] {
            assert_eq!(moved(&none, Pos::new(1, 1), true, unit), Pos::default());
        }
        assert_eq!(word_at(&none, Pos::default()), None);
        assert_eq!(text_between(&none, Pos::default(), Pos::new(1, 1)), "");
        // The tab width
        assert_eq!(column_of("\t\tx", 3, usize::MAX), 2 * MOST_TAB_WIDTH + 1);
        assert_eq!(indent_columns("\t\t", usize::MAX), 2 * MOST_TAB_WIDTH);
        assert_eq!(indent_columns("\t \t", 0), 3);
        assert_eq!(ch_at_column("a\tb", usize::MAX, usize::MAX), 3);
        assert_eq!(ch_at_column("\t\tx", MOST_TAB_WIDTH, usize::MAX), 1);
    }

    /// A limit of none finds none.
    #[test]
    fn finding_at_most_none_finds_none() {
        let l = lines("a a\na");
        assert!(find_all(&l, "a", 0).is_empty());
        assert!(find_all(&l, "a\na", 0).is_empty());
        assert_eq!(find_all(&l, "a", 2).len(), 2);
    }
}
