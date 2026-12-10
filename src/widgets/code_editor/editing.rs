//! The editor's commands, with no UI: setting selections, making edits and undoing them, typing,
//! deleting, indenting, the clipboard, moving carets, adding carets and matches, and folding.
//! Keys and the mouse call these (view.rs); apps can call them too.

use super::fold::FoldRange;
use super::history::{Edit, Group};
use super::text::{self, Change, Pos, Selection, Unit};
use super::{CodeEditor, EditorEvent, LineTone, line_width};
use std::collections::BTreeMap;

/// The most matches Ctrl+Shift+L selects, so a common letter in a large file stays quick.
const MOST_MATCHES: usize = 10_000;
/// The most bytes one command puts in by copying text at many carets or lines (typing, pasting,
/// Enter, indenting), beyond the text it was given once: past it the command changes nothing,
/// so a small file with many carets can't grow by hundreds of megabytes in one key press (an
/// indent copied at each of 10,000 carets). As the history's `JOIN_BYTES`.
pub const MOST_INSERTED: usize = 16 << 20;

/// Whether a command putting in `inserted` bytes, from `given` bytes of text it was given
/// (each once), stays within `MOST_INSERTED`.
fn within_budget(inserted: usize, given: usize) -> bool {
    inserted <= MOST_INSERTED.max(given)
}

fn closer(c: &str) -> bool {
    matches!(c, ")" | "]" | "}")
}

/// The lines `changes` (sorted, landing at `finals`) change in place, neither splitting nor
/// joining them: each as its line before, its line after, and where its changes start and end
/// (of the line after): nothing of it changed before the one nor after the other.
fn lines_changed_in_place(changes: &[Change], finals: &[(Pos, Pos)]) -> Vec<(usize, usize, usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < changes.len() {
        let line = changes[i].from.line;
        // The changes starting on this line
        let mut j = i;
        while j < changes.len() && changes[j].from.line == line {
            j += 1;
        }
        let within = changes[i..j].iter().all(|c| c.to.line == line && !c.text.contains('\n'));
        // (Nor reached by a change from a line before)
        let reached = i > 0 && changes[i - 1].to.line == line;
        if within && !reached {
            out.push((line, finals[i].0.line, changes[i].from.ch, finals[j - 1].1.ch));
        }
        i = j;
    }
    out
}

impl CodeEditor {
    // --- Selections ---------------------------------------------------------------------

    /// Sets the selections (clipped into the text, onto clusters' starts, and merged where they
    /// overlap), `primary` the one keys act from (None: the last). A caret inside a folded block
    /// opens it. With `reveal`, the primary caret is scrolled into view.
    pub fn set_selections(&mut self, list: Vec<Selection>, primary: Option<usize>, reveal: bool) {
        let list: Vec<Selection> = if list.is_empty() { vec![Selection::default()] } else { list };
        // Never between a letter and its marks, so an edit there takes the cluster whole
        let snap = |p: Pos| {
            let p = self.clip(p);
            Pos::new(p.line, text::cluster_start(&self.lines[p.line], p.ch))
        };
        let clipped: Vec<Selection> = list.iter().map(|s| Selection { anchor: snap(s.anchor), head: snap(s.head), goal: s.goal, up: s.up }).collect();
        let p = primary.unwrap_or(clipped.len() - 1).min(clipped.len() - 1);
        let (merged, p) = text::merge_selections(&clipped, p);
        let heads: Vec<usize> = merged.iter().map(|s| s.head.line).collect();
        if self.folds.unfold_lines(&heads, false, self.lines.len()) {
            self.events.push(EditorEvent::Folds);
            self.count_wrapped();
        }
        self.put_selections(merged, p);
        // (Checked against the carets as they're set, never the ones an edit left before its
        // own are set: Backspace in the word closed what it still matched, 2026-12-03)
        self.assist_selection_moved();
        self.view.reveal |= reveal;
    }

    /// Makes `sels` (in the text, in order, merged) the selections, `primary` the primary one,
    /// telling the app when they moved: every caret change goes through here.
    fn put_selections(&mut self, sels: Vec<Selection>, primary: usize) {
        if sels != self.sels || primary != self.primary {
            self.view.selected = true;
            if !self.events.contains(&EditorEvent::Selection) {
                self.events.push(EditorEvent::Selection);
            }
        }
        self.sels = sels;
        self.primary = primary;
    }

    /// One caret, at the primary one's head.
    pub fn single_selection(&mut self) {
        let head = self.primary_selection().head;
        self.set_selections(vec![Selection::caret(head)], None, true);
    }

    /// One selection holding the whole text (Ctrl+A).
    pub fn select_all(&mut self) {
        let last = self.lines.len() - 1;
        self.set_selections(vec![Selection::range(Pos::new(0, 0), Pos::new(last, self.lines[last].len()))], None, false);
    }

    // --- Edits ----------------------------------------------------------------------------

    /// `changes` clipped into the text, each from its start to its end, in the text's order (at
    /// one place, in the order given, as `final_ranges` places them: so the changes that undo
    /// adjacent deletions, which all put text in at one place, put it back in the order it was).
    /// None when two overlap.
    fn sorted_changes(&self, changes: &[Change]) -> Option<Vec<Change>> {
        let mut clipped: Vec<Change> = changes
            .iter()
            .map(|c| {
                // (Ordered once clipped: a place past the last line can land before the other)
                let (a, b) = (self.clip(c.from), self.clip(c.to));
                Change { from: a.min(b), to: a.max(b), text: c.text.replace("\r\n", "\n").replace('\r', "\n") }
            })
            .collect();
        clipped.sort_by_key(|c| (c.from, c.to));
        clipped.windows(2).all(|w| w[1].from >= w[0].to).then_some(clipped)
    }

    /// Whether `c` (clipped into the text) puts back the text it replaces.
    fn changes_nothing(&self, c: &Change) -> bool {
        if c.from.line == c.to.line {
            return self.lines[c.from.line][c.from.ch..c.to.ch] == c.text;
        }
        // (Read only when it has as many lines)
        c.text.matches('\n').count() == c.to.line - c.from.line && text::text_between(&self.lines, c.from, c.to) == c.text
    }

    /// Makes `changes` (from `sorted_changes`) in one pass and returns those that undo them, and
    /// the lines replaced: `first` to `last_old` became `first` to `last_new`.
    fn make_changes(&mut self, changes: &[Change]) -> (Vec<Change>, usize, usize, usize) {
        let finals = text::final_ranges(changes);
        let inverse: Vec<Change> = changes.iter().zip(&finals).map(|(c, f)| Change { from: f.0, to: f.1, text: text::text_between(&self.lines, c.from, c.to) }).collect();
        // The lines each change replaces, and how far the lines after it move
        let edits: Vec<(usize, usize, isize)> = changes.iter().map(|c| (c.from.line, c.to.line, c.text.matches('\n').count() as isize - (c.to.line - c.from.line) as isize)).collect();
        let in_place = lines_changed_in_place(changes, &finals);
        // (Each line changed in place's length before, for breaking it again from its edit on)
        let old_lens: Vec<usize> = if self.wrapping.is_some() { in_place.iter().map(|&(old, ..)| self.lines[old].len()).collect() } else { Vec::new() };
        self.count_widths(changes, false);
        // (The text of each toned line an edit reaches, to tell after it whether that line was kept)
        let toned = self.toned_lines_reached(&edits);
        let (first, last_old, last_new) = text::apply_changes(&mut self.lines, changes);
        self.shift_line_tones(&edits, toned);
        self.revised();
        self.shift_columns(first, last_old, last_new, &in_place);
        self.count_widths(&inverse, true);
        super::count(super::Count::DiagnosticMoves, self.diagnostics.len() * 2);
        // (Moving places through edits keeps their order: the diagnostics stay sorted)
        let mut span = 0;
        for d in self.diagnostics.iter_mut() {
            d.from = text::map_through(changes, &finals, d.from);
            d.to = text::map_through(changes, &finals, d.to);
            span = span.max(d.to.line - d.from.line);
        }
        self.diagnostic_span = span;
        let generation = self.folds.generation();
        let opened = self.folds.shift_all(&edits, self.lines.len());
        if opened && !self.events.contains(&EditorEvent::Folds) {
            self.events.push(EditorEvent::Folds);
            self.count_wrapped();
        }
        self.shift_server_folds(&edits);
        self.assist_edited(changes, &finals);
        if self.wrapping.is_some() {
            // The lines left changed: those changed in place from their first change on (the
            // bytes before it unchanged), the others whole
            let mut touched: Vec<(usize, Option<super::wrap::InPlace>)> = in_place
                .iter()
                .zip(&old_lens)
                .map(|(&(_, now, from, end), &was)| {
                    let delta = self.lines[now].len() as isize - was as isize;
                    (now, Some(super::wrap::InPlace { from, old_end: end.saturating_add_signed(-delta), delta }))
                })
                .collect();
            for (c, f) in changes.iter().zip(&finals) {
                if !in_place.iter().any(|&(old, ..)| old == c.from.line) {
                    touched.extend((f.0.line..=f.1.line).map(|l| (l, None)));
                }
            }
            // (In order, a line once: whole wins over in place)
            touched.sort_by_key(|&(l, at)| (l, at.is_some()));
            touched.dedup_by_key(|t| t.0);
            if let Some(w) = &mut self.wrapping {
                w.edited(&self.lines, &edits, &touched, &self.folds, generation, opened);
            }
        }
        self.count_wrapped();
        self.forget_fold_ends(first);
        (inverse, first, last_old, last_new)
    }

    /// Takes the lines `changes` touch out of the count of lines by width (`added` false, before
    /// they're made) or puts them back in (`added`, `changes` then the ranges they left), when
    /// it's kept: only those lines are measured.
    fn count_widths(&mut self, changes: &[Change], added: bool) {
        let Some((tab, mut widths)) = self.view.widths.take() else { return };
        let mut last = None;
        for c in changes {
            let from = last.map_or(c.from.line, |x: usize| c.from.line.max(x + 1));
            for l in from..=c.to.line {
                last = Some(l);
                // (A long line's width from its column index, kept up to date by the edit)
                let w = self.kept_width(l, tab).unwrap_or_else(|| line_width(&self.lines[l], tab));
                if added {
                    *widths.entry(w).or_default() += 1;
                } else if let Some(n) = widths.get_mut(&w) {
                    *n -= 1;
                    if *n == 0 {
                        widths.remove(&w);
                    }
                }
            }
        }
        self.view.widths = Some((tab, widths));
    }

    /// The toned lines `edits` (as `make_changes` has them) reach, with their text before them.
    fn toned_lines_reached(&self, edits: &[(usize, usize, isize)]) -> Vec<(usize, LineTone, String)> {
        if self.line_tones.is_empty() {
            return Vec::new();
        }
        let shifts = super::fold::LineShifts::new(edits);
        let mut out: Vec<(usize, LineTone, String)> = Vec::new();
        for &(first, last, _) in edits {
            for (&line, &tone) in self.line_tones.range(first..=last) {
                if shifts.touches(line, line) && !out.iter().any(|(l, ..)| *l == line) {
                    out.push((line, tone, self.lines[line].clone()));
                }
            }
        }
        out
    }

    /// The lines' tones after `edits` (as `(first, last, delta)`), `toned` being those the edits
    /// reached with their text before: those after an edit move with it; one an edit reached
    /// keeps its tone where its text is still whole (a line put in above or below it), and loses
    /// it where its text changed.
    fn shift_line_tones(&mut self, edits: &[(usize, usize, isize)], toned: Vec<(usize, LineTone, String)>) {
        if self.line_tones.is_empty() {
            return;
        }
        let shifts = super::fold::LineShifts::new(edits);
        let count = self.lines.len();
        let mut moved = BTreeMap::new();
        for (&line, &tone) in &self.line_tones {
            if shifts.touches(line, line) {
                continue;
            }
            if let Some(now) = line.checked_add_signed(shifts.delta_before(line)).filter(|l| *l < count) {
                moved.insert(now, tone);
            }
        }
        for (line, tone, was) in toned {
            // (Where it starts the edit's new lines, or where it ends them)
            let before = shifts.delta_before(line);
            let reaching: isize = edits.iter().filter(|e| e.0 <= line && line <= e.1).map(|e| e.2).sum();
            let kept = [before, before + reaching].into_iter().filter_map(|d| line.checked_add_signed(d)).find(|l| self.lines.get(*l) == Some(&was));
            if let Some(now) = kept {
                moved.insert(now, tone);
            }
        }
        self.line_tones = moved;
    }

    /// A language server's ranges after `edits` (as `(first, last, delta)`: lines `first..=last`
    /// replaced by lines ending `delta` lines further on): those after move, those around
    /// stretch, and those starting or ending on a line replaced are dropped until the server
    /// sends its ranges again.
    fn shift_server_folds(&mut self, edits: &[(usize, usize, isize)]) {
        let Some(ranges) = &mut self.server_folds else { return };
        let shifts = super::fold::LineShifts::new(edits);
        // (None for a line that would move before the first or past the largest number)
        let mv = |l: usize| l.checked_add_signed(shifts.delta_before(l));
        ranges.retain_mut(|f| {
            if shifts.touches(f.start, f.start) || shifts.touches(f.end, f.end) {
                return false;
            }
            let (Some(start), Some(end)) = (mv(f.start), mv(f.end)) else { return false };
            (f.start, f.end) = (start, end);
            f.end > f.start
        });
    }

    /// After lines `first..=last_old` became `first..=last_new`: highlighting from `first` on is
    /// dropped (a line's colours can depend on those before it), and the app is told.
    fn after_edit(&mut self, first: usize, last_old: usize, last_new: usize) {
        let clipped = self.sels.iter().map(|s| Selection { anchor: self.clip(s.anchor), head: self.clip(s.head), goal: s.goal, up: s.up }).collect();
        self.put_selections(clipped, self.primary);
        self.tokens.split_off(&first);
        self.asked.split_off(&first);
        super::count(super::Count::CacheVisits, self.runs.split_off(&first).len());
        self.push_changed(first, last_old, last_new);
    }

    /// Tells the app lines `first..=last_old` became `first..=last_new`, joined with the change
    /// not yet taken (`take_events`), if any: the app only has the text as it was when it last
    /// took them and the text now, so one change between those two is all it can apply.
    fn push_changed(&mut self, first: usize, last_old: usize, last_new: usize) {
        self.view.edited = true;
        // (What a search found was in the text before)
        self.marks.clear();
        let mut change = (first, last_old, last_new);
        if let Some(i) = self.events.iter().position(|e| matches!(e, EditorEvent::Changed { .. })) {
            let EditorEvent::Changed { first, last_old, last_new } = self.events.remove(i) else { unreachable!() };
            change = text::join_line_changes((first, last_old, last_new), change);
        }
        let (first, last_old, last_new) = change;
        self.events.push(EditorEvent::Changed { first, last_old, last_new });
    }

    /// `at` moved into the text and on to the end of the cluster it's inside (never between a
    /// letter and the accent an edit just joined to it).
    fn settle(&self, at: Pos) -> Pos {
        let at = self.clip(at);
        let line = &self.lines[at.line];
        if text::cluster_start(line, at.ch) == at.ch {
            return at;
        }
        Pos::new(at.line, text::next_boundary(line, at.ch))
    }

    /// Makes `changes` and sets `after` as the selections: one step for undo,
    /// joined with the step before when `group` is the same kind of typing soon after (`now`, in
    /// seconds), at the carets it left. Nothing happens, and false is returned, when the editor
    /// is read-only or two of `changes` overlap once clipped into the text (changes that only
    /// touch are made). The last of `after` becomes the primary selection; with `after` empty,
    /// the selections stay on their text, moved by the changes, the primary one kept.
    pub fn apply_edit(&mut self, changes: Vec<Change>, after: Vec<Selection>, now: f64) -> bool {
        self.apply_edit_grouped(changes, after, None, Group::None, now)
    }

    /// As `apply_edit`, `primary` the index in `after` of the primary selection (None: the
    /// last), kept with the step so undo and redo put it back.
    pub(crate) fn apply_edit_grouped(&mut self, changes: Vec<Change>, after: Vec<Selection>, primary: Option<usize>, group: Group, now: f64) -> bool {
        if self.read_only || changes.is_empty() {
            return false;
        }
        let Some(changes) = self.sorted_changes(&changes) else { return false };
        let after_primary = primary.unwrap_or(after.len().saturating_sub(1)).min(after.len().saturating_sub(1));
        // Changes that leave the text as it is are no edit: with none other, no step for undo
        // (the redo steps kept, the text not changed), only the selections set
        // (Into a list of its own size: the history keeps it, and counts what it holds. Collected
        // in place, it would keep the room of every change given)
        let mut changes: Vec<Change> = changes.into_iter().filter(|c| !self.changes_nothing(c)).collect();
        changes.shrink_to_fit();
        // No selections given: those there are stay on their text, moved by the changes, and
        // the primary one stays primary (they went to the text's start, and redo put them
        // there too, 2026-12-03)
        let (after, after_primary) = if after.is_empty() {
            let finals = text::final_ranges(&changes);
            let moved = |p: Pos| text::map_through(&changes, &finals, p);
            (self.sels.iter().map(|s| Selection { anchor: moved(s.anchor), head: moved(s.head), goal: None, up: false }).collect(), self.primary)
        } else {
            (after, after_primary)
        };
        // Carets the text after an edit put inside a cluster go to its end
        let settled = |e: &Self, list: &[Selection]| -> Vec<Selection> {
            list.iter().map(|s| Selection { anchor: e.settle(s.anchor), head: e.settle(s.head), goal: s.goal, up: s.up }).collect()
        };
        if changes.is_empty() {
            let after = settled(self, &after);
            self.set_selections(after, Some(after_primary), true);
            return false;
        }
        let before = (self.sels.clone(), self.primary);
        let (inverse, first, last_old, last_new) = self.make_changes(&changes);
        let after = settled(self, &after);
        self.history.record(Edit { changes, inverse }, before, (after.clone(), after_primary), group, now);
        self.after_edit(first, last_old, last_new);
        self.set_selections(after, Some(after_primary), true);
        true
    }

    /// Makes the changes of an undo or redo step, one edit at a time, as they were made (the app
    /// is told of them as one change, `push_changed`).
    fn replay(&mut self, list: Vec<Vec<Change>>) {
        for changes in list {
            // (Recorded sorted and not overlapping, so always taken)
            let Some(changes) = self.sorted_changes(&changes) else { continue };
            let (_, first, last_old, last_new) = self.make_changes(&changes);
            self.after_edit(first, last_old, last_new);
        }
    }

    /// Undoes the last step. False when there's none (or the editor is read-only).
    pub fn undo(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        let Some(step) = self.history.undo() else { return false };
        let (list, before, primary) = (step.edits.iter().rev().map(|e| e.inverse.clone()).collect(), step.before.clone(), step.before_primary);
        self.replay(list);
        self.set_selections(before, Some(primary), true);
        true
    }

    /// Does again the last step undone.
    pub fn redo(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        let Some(step) = self.history.redo() else { return false };
        let (list, after, primary) = (step.edits.iter().map(|e| e.changes.clone()).collect(), step.after.clone(), step.after_primary);
        self.replay(list);
        self.set_selections(after, Some(primary), true);
        true
    }

    /// Replaces each selection with its text in `texts` (one for all when it holds one), each
    /// caret ending after what it put in. Refused, changing nothing, past `MOST_INSERTED`.
    pub(crate) fn replace_selections(&mut self, texts: &[String], group: Group, now: f64) -> bool {
        let one = texts.len() == 1;
        let inserted = (0..self.sels.len()).fold(0usize, |n, i| n.saturating_add(texts.get(if one { 0 } else { i }).map_or(0, String::len)));
        if !within_budget(inserted, texts.iter().map(String::len).sum()) {
            return false;
        }
        let changes: Vec<Change> = self.sels.iter().enumerate().map(|(i, s)| Change { from: s.from(), to: s.to(), text: texts.get(if texts.len() == 1 { 0 } else { i }).cloned().unwrap_or_default() }).collect();
        let finals = text::final_ranges(&changes);
        let after = finals.iter().map(|f| Selection::caret(f.1)).collect();
        self.apply_edit_grouped(changes, after, Some(self.primary), group, now)
    }

    /// Types `text` at every caret, over the selections. A closing bracket typed just before the
    /// same one steps over it. Refused, changing nothing, past `MOST_INSERTED`.
    pub fn type_text(&mut self, text: &str, now: f64) -> bool {
        if text.is_empty() || self.read_only {
            return false;
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if closer(&text) && self.sels.iter().all(|s| s.is_empty() && self.lines[s.head.line][s.head.ch..].starts_with(&text)) {
            // (Past the bracket and any marks on it)
            let moved = self.sels.iter().map(|s| Selection::caret(Pos::new(s.head.line, text::next_boundary(&self.lines[s.head.line], s.head.ch)))).collect();
            self.set_selections(moved, Some(self.primary), true);
            return false;
        }
        let group = if text.chars().all(char::is_whitespace) { Group::Space } else { Group::Type };
        self.replace_selections(&[text], group, now)
    }

    /// Deletes the selections, or at carets, what `unit` reaches back (Backspace) or on
    /// (Delete). Ranges that reach into each other are deleted as one.
    pub fn delete(&mut self, forward: bool, unit: Unit, now: f64) -> bool {
        let mut ranges: Vec<(Pos, Pos)> = self
            .sels
            .iter()
            .map(|s| {
                if !s.is_empty() {
                    return (s.from(), s.to());
                }
                // Never past the caret the other way: Home's place inside the indent is after
                // it, so deleting back to the line's start from there goes to its very start
                let target = match text::moved(&self.lines, s.head, forward, unit) {
                    t if forward => t.max(s.head),
                    t if t > s.head => Pos::new(s.head.line, 0),
                    t => t,
                };
                (target.min(s.head), target.max(s.head))
            })
            .collect();
        ranges.sort();
        let mut merged: Vec<(Pos, Pos)> = Vec::new();
        for r in ranges {
            match merged.last_mut() {
                Some(last) if r.0 < last.1 => last.1 = last.1.max(r.1),
                _ => merged.push(r),
            }
        }
        if merged.iter().all(|r| r.0 == r.1) {
            return false;
        }
        // The primary caret ends where the range holding what it deleted does
        let p = self.primary_selection();
        let reach = if !p.is_empty() || forward { p.from() } else { text::moved(&self.lines, p.head, false, unit).min(p.head) };
        let primary = merged.iter().position(|r| r.0 <= reach && reach <= r.1);
        let changes: Vec<Change> = merged.into_iter().map(|(a, b)| Change::new(a, b, "")).collect();
        let after = text::final_ranges(&changes).into_iter().map(|f| Selection::caret(f.0)).collect();
        self.apply_edit_grouped(changes, after, primary, if forward { Group::Delete } else { Group::DeleteBack }, now)
    }

    /// A new line at each caret, keeping its line's indent, with one more after an opening
    /// bracket. Carets after another on the same line keep the indent before the first, and only
    /// where text lands on the new line or is left before it: Enter at each of many carets in a
    /// run of spaces adds lines, not the spaces before each again, and the text after the last
    /// keeps its indent. Refused, changing nothing, when it would put in more than
    /// `MOST_INSERTED` bytes.
    pub fn new_line(&mut self, now: f64) -> bool {
        // (The selections are in order: where the change before ends, and the indent its line
        // started with)
        let mut prev: Option<(Pos, &str)> = None;
        let mut texts: Vec<String> = Vec::with_capacity(self.sels.len());
        let mut inserted = 0usize;
        let blank = |t: &str| t.trim_start_matches([' ', '\t']).is_empty();
        for (i, s) in self.sels.iter().enumerate() {
            let (start, line) = (s.from(), &self.lines[s.from().line]);
            let (base, indent, before) = match prev {
                Some((end, base)) if end.line == start.line => {
                    // (Only what is left before it on its line once the change before is made,
                    // and what lands after it: to the next selection on its line, or the end)
                    let before = &line[end.ch.min(start.ch)..start.ch];
                    let (to, rest) = (s.to(), &self.lines[s.to().line]);
                    let next = self.sels.get(i + 1).map(Selection::from).filter(|n| n.line == to.line).map_or(rest.len(), |n| n.ch.max(to.ch));
                    (base, if blank(before) && blank(&rest[to.ch..next]) { "" } else { base }, before)
                }
                _ => {
                    let before = &line[..start.ch];
                    let indent = text::indent_of(before);
                    (indent, indent, before)
                }
            };
            let mut t = format!("\n{indent}");
            if before.trim_end().ends_with(['{', '[', '(']) {
                t.push_str(&self.indent);
            }
            inserted = inserted.saturating_add(t.len());
            if inserted > MOST_INSERTED {
                return false;
            }
            texts.push(t);
            prev = Some((s.to(), base));
        }
        self.replace_each(texts, 0, Group::Newline, now)
    }

    /// Replaces selection `i` with `texts[i]`, made from `given` bytes the command was given.
    /// Refused, changing nothing, past `MOST_INSERTED`.
    fn replace_each(&mut self, texts: Vec<String>, given: usize, group: Group, now: f64) -> bool {
        if !within_budget(texts.iter().map(String::len).fold(0, usize::saturating_add), given) {
            return false;
        }
        let changes: Vec<Change> = self.sels.iter().zip(texts).map(|(s, t)| Change { from: s.from(), to: s.to(), text: t }).collect();
        let after = text::final_ranges(&changes).into_iter().map(|f| Selection::caret(f.1)).collect();
        self.apply_edit_grouped(changes, after, Some(self.primary), group, now)
    }

    /// Indents (`out` false) or outdents the lines the selections touch, keeping the same text
    /// selected. With only carets, indenting puts an indent at each. Refused, changing nothing,
    /// past `MOST_INSERTED`.
    pub fn indent(&mut self, out: bool, now: f64) -> bool {
        if !out && self.sels.iter().all(Selection::is_empty) {
            let unit = self.indent.clone();
            return self.replace_selections(&[unit], Group::None, now);
        }
        let mut lines: Vec<usize> = Vec::new();
        for s in &self.sels {
            let end = if s.to().ch == 0 && s.to().line > s.from().line { s.to().line - 1 } else { s.to().line };
            lines.extend(s.from().line..=end);
        }
        lines.sort_unstable();
        lines.dedup();
        let mut changes = Vec::new();
        let mut shift = std::collections::HashMap::new();
        for line in lines {
            let t = &self.lines[line];
            if !out {
                if t.is_empty() {
                    continue;
                }
                changes.push(Change::insert(Pos::new(line, 0), self.indent.clone()));
                shift.insert(line, self.indent.len() as isize);
            } else {
                // (Never past the start of a cluster: a tab or space carrying a mark stays whole)
                let n = if t.starts_with('\t') {
                    text::cluster_start(t, 1)
                } else {
                    let spaces = text::indent_of(t).bytes().take_while(|&b| b == b' ').count();
                    // (Never past the start of a cluster: a space carrying a mark stays whole)
                    text::cluster_start(t, spaces.min(if self.indent == "\t" { self.tab() } else { self.indent.len() }))
                };
                if n == 0 {
                    continue;
                }
                changes.push(Change::new(Pos::new(line, 0), Pos::new(line, n), ""));
                shift.insert(line, -(n as isize));
            }
        }
        if changes.is_empty() || (!out && !within_budget(changes.len().saturating_mul(self.indent.len()), self.indent.len())) {
            return false;
        }
        let mv = |p: Pos| {
            let d = shift.get(&p.line).copied().unwrap_or(0);
            if p.ch > 0 || !out { Pos::new(p.line, (p.ch as isize + d).max(0) as usize) } else { p }
        };
        let after = self.sels.iter().map(|s| Selection::range(mv(s.anchor), mv(s.head))).collect();
        self.apply_edit_grouped(changes, after, Some(self.primary), Group::None, now)
    }

    // --- The clipboard --------------------------------------------------------------------

    /// The text Ctrl+C copies: each selection's text, one a line; with only carets, their whole
    /// lines. Remembered, so pasting it back knows it was whole lines.
    pub fn copy(&mut self) -> String {
        let (t, whole) = if self.sels.iter().all(Selection::is_empty) {
            let mut lines: Vec<usize> = self.sels.iter().map(|s| s.head.line).collect();
            lines.dedup();
            (lines.iter().map(|&l| self.lines[l].as_str()).collect::<Vec<_>>().join("\n") + "\n", true)
        } else {
            (self.sels.iter().map(|s| self.text_between(s.from(), s.to())).collect::<Vec<_>>().join("\n"), false)
        };
        self.copied = Some((t.clone(), whole));
        t
    }

    /// Copies (as `copy`) and deletes what was copied: the selections, or the carets' whole lines.
    pub fn cut(&mut self, now: f64) -> String {
        let t = self.copy();
        if self.read_only {
            return t;
        }
        if self.sels.iter().all(Selection::is_empty) {
            let mut lines: Vec<usize> = self.sels.iter().map(|s| s.head.line).collect();
            lines.dedup();
            let last = self.lines.len() - 1;
            let mut changes: Vec<Change> = Vec::new();
            for line in lines {
                let c = if line < last {
                    Change::new(Pos::new(line, 0), Pos::new(line + 1, 0), "")
                } else if line > 0 {
                    // The last line takes the line break before it
                    Change::new(Pos::new(line - 1, self.lines[line - 1].len()), Pos::new(line, self.lines[line].len()), "")
                } else {
                    Change::new(Pos::new(0, 0), Pos::new(0, self.lines[0].len()), "")
                };
                // (Lines next to each other are one cut)
                match changes.last_mut() {
                    Some(prev) if c.from <= prev.to => prev.to = prev.to.max(c.to),
                    _ => changes.push(c),
                }
            }
            // Lines cut to the end of the text take the line break before them, as the last line
            // alone does, so no empty line is left where they were
            if let Some(c) = changes.last_mut()
                && c.from.line > 0
                && c.from.ch == 0
                && c.to == Pos::new(last, self.lines[last].len())
            {
                c.from = Pos::new(c.from.line - 1, self.lines[c.from.line - 1].len());
            }
            let after = text::final_ranges(&changes).into_iter().map(|f| Selection::caret(Pos::new(f.0.line, 0))).collect();
            // The primary caret ends where its line's cut does
            let line = self.primary_selection().head.line;
            let primary = changes.iter().position(|c| c.from.line <= line && line <= c.to.line);
            self.apply_edit_grouped(changes, after, primary, Group::None, now);
        } else {
            self.replace_selections(&[String::new()], Group::None, now);
        }
        t
    }

    /// Pastes `text`: a line of it at each caret when it has as many lines as there are carets;
    /// whole lines copied here with no selection go in above each caret's line. Refused,
    /// changing nothing, when copying it at each caret would put in more than `MOST_INSERTED`
    /// bytes.
    pub fn paste(&mut self, text: &str, now: f64) -> bool {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if text.is_empty() {
            return false;
        }
        let parts: Vec<String> = text.split('\n').map(String::from).collect();
        let whole = self.copied.as_ref().is_some_and(|(t, w)| *w && *t == text);
        if self.sels.len() > 1 && parts.len() == self.sels.len() && !whole {
            return self.replace_each(parts, text.len(), Group::None, now);
        }
        if whole && self.sels.iter().all(Selection::is_empty) {
            let mut lines: Vec<usize> = self.sels.iter().map(|s| s.head.line).collect();
            lines.dedup();
            if !within_budget(lines.len().saturating_mul(text.len()), text.len()) {
                return false;
            }
            let changes: Vec<Change> = lines.iter().map(|&l| Change::insert(Pos::new(l, 0), text.clone())).collect();
            let finals = text::final_ranges(&changes);
            let moved: std::collections::HashMap<usize, usize> = lines.iter().zip(&finals).map(|(&l, f)| (l, f.1.line)).collect();
            let after = self.sels.iter().map(|s| Selection::caret(Pos::new(moved[&s.head.line], s.head.ch))).collect();
            return self.apply_edit_grouped(changes, after, Some(self.primary), Group::None, now);
        }
        self.replace_selections(&[text], Group::None, now)
    }

    // --- Moving -------------------------------------------------------------------------------

    /// The place `rows` rows up (negative) or down from `s`'s head, keeping its column (its
    /// goal), past folded blocks; and that column. Past the first row is the text's start, past
    /// the last the end of the last line shown (never into a block folded at the end).
    /// Wrapped, the column is counted from the start of the row the place is on, and a column
    /// past a row's end is its end (`Selection::up` then true).
    pub(crate) fn moved_vertically(&mut self, s: &Selection, rows: isize) -> (Pos, usize, bool) {
        let goal = match s.goal {
            Some(g) => g,
            None => self.column_at(s.head) - self.row_start_column(s.head.line, self.head_segment(s)),
        };
        // (An app's count may be any: past the first or last row is there)
        let from = self.head_row(s);
        let row = if rows < 0 { from.checked_sub(rows.unsigned_abs()) } else { Some(from.saturating_add(rows as usize)) };
        let Some(row) = row else { return (Pos::new(0, 0), goal, false) };
        if row >= self.row_count() {
            let last = self.row_line(self.row_count() - 1).0;
            return (Pos::new(last, self.lines[last].len()), goal, false);
        }
        let (line, seg) = self.row_line(row);
        let (start, end, last) = self.segment(line, seg);
        let col = self.row_start_column(line, seg) + goal;
        let ch = self.ch_at_column(line, col).max(start);
        // (Past the row's end: at its end, on it)
        if !last && ch >= end {
            return (Pos::new(line, end), goal, true);
        }
        (Pos::new(line, ch), goal, false)
    }

    /// The column the `seg`th row of `line` starts at.
    fn row_start_column(&mut self, line: usize, seg: usize) -> usize {
        if seg == 0 {
            return 0;
        }
        let start = self.segment(line, seg).0;
        self.column_at(Pos::new(line, start))
    }

    /// Moves each caret by `unit`, back or on, extending its selection with `extend`.
    pub fn move_carets(&mut self, forward: bool, unit: Unit, extend: bool) {
        let next = self
            .sels
            .iter()
            .map(|s| {
                if !extend && !s.is_empty() && unit == Unit::Char {
                    return Selection::caret(if forward { s.to() } else { s.from() });
                }
                let at = text::moved(&self.lines, s.head, forward, unit);
                Selection { anchor: if extend { s.anchor } else { at }, head: at, goal: None, up: false }
            })
            .collect();
        self.set_selections(next, Some(self.primary), true);
    }

    /// Moves each caret `rows` rows up (negative) or down, keeping its column.
    pub fn move_rows(&mut self, rows: isize, extend: bool) {
        let next = self
            .sels
            .clone()
            .iter()
            .map(|s| {
                let (at, goal, up) = self.moved_vertically(s, rows);
                Selection { anchor: if extend { s.anchor } else { at }, head: at, goal: Some(goal), up }
            })
            .collect();
        self.set_selections(next, Some(self.primary), true);
    }

    /// Ctrl+D: selects the word at the primary caret, or adds a selection at the next match of
    /// the primary selection not yet selected, wrapping round to the start.
    pub fn add_next_match(&mut self) -> bool {
        let p = self.primary_selection();
        if p.is_empty() {
            let Some(word) = text::word_at(&self.lines, p.head) else { return false };
            let mut list = self.sels.clone();
            list[self.primary] = word;
            self.set_selections(list, Some(self.primary), true);
            return true;
        }
        let needle = self.text_between(p.from(), p.to());
        // Matches overlapping a selection are passed over: added, they'd merge with it into more
        // than the match (the first `aa` of `aaa` with the last selected). The selections are in
        // order and don't overlap, so their ends are in order too: the only one a match could
        // overlap first is found by halving
        // Nor are matches inside a cluster (`text::whole_clusters`)
        let (sels, lines) = (&self.sels, &self.lines);
        let free = |a: Pos, b: Pos| {
            let k = sels.partition_point(|s| {
                super::count(super::Count::MatchChecks, 1);
                s.to() <= a
            });
            sels.get(k).is_none_or(|s| s.from() >= b) && text::whole_clusters(lines, a, b)
        };
        // The first free after the primary selection, or wrapping round, the first before it
        let mut found = None;
        text::find_each(&self.lines, &needle, true, p.to(), |a, b| {
            found = free(a, b).then_some((a, b));
            found.is_some()
        });
        if found.is_none() {
            text::find_each(&self.lines, &needle, true, Pos::default(), |a, b| {
                found = (a < p.to() && free(a, b)).then_some((a, b));
                found.is_some() || a >= p.to()
            });
        }
        let Some((a, b)) = found else { return false };
        let mut list = self.sels.clone();
        list.push(Selection::range(a, b));
        self.set_selections(list, None, true);
        true
    }

    /// Ctrl+Shift+L: a selection at every match of the primary selection, or of the word at the
    /// caret.
    pub fn select_all_matches(&mut self) -> bool {
        let mut p = self.primary_selection();
        if p.is_empty() {
            match text::word_at(&self.lines, p.head) {
                Some(w) => p = w,
                None => return false,
            }
        }
        let needle = self.text_between(p.from(), p.to());
        let list: Vec<Selection> = text::find_all(&self.lines, &needle, MOST_MATCHES).into_iter().map(|(a, b)| Selection::range(a, b)).collect();
        if list.is_empty() {
            return false;
        }
        self.set_selections(list, None, false);
        true
    }

    /// A caret added on the row above (`up`) or below each, at the same column. The new caret
    /// furthest that way becomes the primary one, so pressing again keeps going.
    pub fn add_cursor_vertically(&mut self, up: bool) {
        let added: Vec<Selection> = self
            .sels
            .clone()
            .iter()
            .map(|s| {
                // A caret on the first or last row has nowhere to go: the new one merges with it
                let row = self.head_row(s) as isize + if up { -1 } else { 1 };
                if row < 0 || row as usize >= self.row_count() {
                    return Selection::caret(s.head).upstream(s.up);
                }
                let (at, goal, after) = self.moved_vertically(&Selection { anchor: s.head, ..*s }, if up { -1 } else { 1 });
                Selection { anchor: at, head: at, goal: Some(goal), up: after }
            })
            .collect();
        let edge = if up { 0 } else { added.len() - 1 };
        let mut list = self.sels.clone();
        list.extend(added.iter().enumerate().filter(|(i, _)| *i != edge).map(|(_, s)| *s));
        list.push(added[edge]);
        self.set_selections(list, None, true);
    }

    /// A column selection from `anchor` to `head`: a range on each line between them shown, at
    /// the same columns.
    pub fn select_columns(&mut self, anchor: Pos, head: Pos) {
        self.select_columns_sided((anchor, false), (head, false));
    }

    /// `select_columns`, either end at the end of the row before when it's where a wrapped row
    /// starts with its flag (as `Selection::up`): a drag past a row's end is on that row
    /// (2026-12-03: it read as the next row's start, so the rows and columns were wrong).
    pub(crate) fn select_columns_sided(&mut self, (anchor, anchor_up): (Pos, bool), (head, head_up): (Pos, bool)) {
        // (Either may be from before an edit, past the text's end)
        let (anchor, head) = (self.clip(anchor), self.clip(head));
        // Wrapped: a range on each row between, at the same columns from each row's start, kept
        // on its row (2026-12-03: lines were taken, so two rows of one line were one range)
        if self.wrapping.is_some() {
            let row_col = |e: &mut Self, s: &Selection| {
                let start = e.segment(s.head.line, e.head_segment(s)).0;
                e.column_at(s.head) - e.column_at(Pos::new(s.head.line, start))
            };
            let (sa, sh) = (Selection::caret(anchor).upstream(anchor_up), Selection::caret(head).upstream(head_up));
            let (c0, c1) = (row_col(self, &sa), row_col(self, &sh));
            let (r0, r1) = (self.head_row(&sa), self.head_row(&sh));
            let rows: Vec<usize> = if r1 >= r0 { (r0..=r1).collect() } else { (r1..=r0).rev().collect() };
            let mut list = Vec::with_capacity(rows.len());
            for r in rows {
                let (line, seg) = self.row_line(r);
                let (from, to, last) = self.segment(line, seg);
                let base = self.column_at(Pos::new(line, from));
                // (Kept on the row: no further than where it ends, the next row's start, its
                // head then at the row's end)
                let place = |e: &mut Self, c: usize| Pos::new(line, e.ch_at_column(line, base + c).clamp(from, to));
                let (a, b) = (place(self, c0), place(self, c1));
                list.push(Selection::range(a, b).upstream(!last && b.ch == to && to > from));
            }
            self.set_selections(list, None, true);
            return;
        }
        let (c0, c1) = (self.column_at(anchor), self.column_at(head));
        let lines: Vec<usize> = if head.line >= anchor.line { (anchor.line..=head.line).collect() } else { (head.line..=anchor.line).rev().collect() };
        let mut list = Vec::with_capacity(lines.len());
        for l in lines {
            if !self.folds.is_hidden(l) {
                list.push(Selection::range(Pos::new(l, self.ch_at_column(l, c0)), Pos::new(l, self.ch_at_column(l, c1))));
            }
        }
        self.set_selections(list, None, true);
    }

    // --- Folding --------------------------------------------------------------------------

    /// Folds the block starting at `line`. False when none starts there or it's folded already.
    pub fn fold(&mut self, line: usize) -> bool {
        let Some(end) = self.fold_end(line) else { return false };
        if !self.folds.fold(FoldRange { start: line, end }, self.lines.len()) {
            return false;
        }
        // Carets inside go to the line that stays
        self.after_folding();
        true
    }

    /// Opens the block folded at `line`.
    pub fn unfold(&mut self, line: usize) -> bool {
        let done = self.folds.unfold(line, self.lines.len());
        if done {
            self.events.push(EditorEvent::Folds);
            self.count_wrapped();
        }
        done
    }

    /// Folds the innermost block holding each caret, as `fold` would: those folded already,
    /// starting on a hidden line, or crossing a block folded are passed over, and none past
    /// `MOST_FOLDS`. Changes nothing, and tells the app nothing, when none folds.
    pub fn fold_at_carets(&mut self) {
        let heads: Vec<usize> = self.sels.iter().map(|s| s.head.line).collect();
        // The blocks that could hold a caret: those starting no further back than a block's end
        // is looked for, in order
        let blocks: Vec<FoldRange> = match &self.server_folds {
            Some(ranges) => {
                let count = self.lines.len();
                let mut list: Vec<FoldRange> = Vec::new();
                for f in ranges.iter().filter(|f| f.start < count) {
                    if list.last().is_none_or(|l| l.start != f.start) {
                        list.push(FoldRange { start: f.start, end: f.end.min(count - 1) });
                    }
                }
                list.retain(|f| f.end > f.start);
                list
            }
            None => {
                let mut lines: Vec<usize> = Vec::new();
                for &h in &heads {
                    let from = h.saturating_sub(super::fold::FOLD_LINES).max(lines.last().map_or(0, |l| l + 1));
                    lines.extend(from..=h);
                }
                let ends = super::fold::find_fold_ends(&self.lines, &lines, self.tab());
                lines.iter().zip(ends).filter_map(|(&start, (e, _))| e.map(|end| FoldRange { start, end })).collect()
            }
        };
        // With the carets in order, each takes the block holding it that starts last, of those
        // that can fold: blocks that end before a caret can hold none after it
        let folds = &self.folds;
        let unusable = |start: usize, end: usize| folds.is_folded(start) || folds.is_hidden(start) || folds.crosses(FoldRange { start, end });
        let mut open: std::collections::BinaryHeap<(usize, usize)> = std::collections::BinaryHeap::new();
        let mut chosen: Vec<FoldRange> = Vec::new();
        let mut k = 0;
        let mut sorted = heads;
        sorted.sort_unstable();
        for head in sorted {
            while k < blocks.len() && blocks[k].start <= head {
                open.push((blocks[k].start, blocks[k].end));
                k += 1;
            }
            while let Some(&(start, end)) = open.peek() {
                if end < head || unusable(start, end) {
                    open.pop();
                    continue;
                }
                if chosen.last().is_none_or(|c| c.start != start) {
                    chosen.push(FoldRange { start, end });
                }
                break;
            }
        }
        // Blocks inside another chosen fold with it, and one crossing another isn't folded; each
        // folds the blocks folded inside it with it, and none folds past `MOST_FOLDS`
        chosen.sort_by_key(|c| (c.start, std::cmp::Reverse(c.end)));
        let list = self.folds.list();
        let mut total = list.len();
        let mut added: Vec<FoldRange> = Vec::new();
        for c in chosen {
            if added.last().is_some_and(|a| c.start <= a.end) {
                continue;
            }
            let inside = list.partition_point(|f| f.start <= c.end) - list.partition_point(|f| f.start <= c.start);
            if total + 1 - inside > super::fold::MOST_FOLDS {
                continue;
            }
            total = total + 1 - inside;
            added.push(c);
        }
        if added.is_empty() {
            return;
        }
        let mut list = list.to_vec();
        list.extend(added);
        self.folds.set(list, self.lines.len());
        self.after_folding();
    }

    /// Carets hidden by a block just folded go to the end of its first line, which stays.
    fn after_folding(&mut self) {
        let sels: Vec<Selection> = self
            .sels
            .iter()
            .map(|s| match self.folds.hiding_block(s.head.line) {
                Some(f) => Selection::caret(Pos::new(f.start, self.lines[f.start].len())),
                None => *s,
            })
            .collect();
        let (merged, p) = text::merge_selections(&sels, self.primary);
        self.put_selections(merged, p);
        self.assist_selection_moved();
        self.events.push(EditorEvent::Folds);
        self.count_wrapped();
    }

    /// Opens the blocks holding each caret.
    pub fn unfold_at_carets(&mut self) {
        let heads: Vec<usize> = self.sels.iter().map(|s| s.head.line).collect();
        if self.folds.unfold_lines(&heads, true, self.lines.len()) {
            self.events.push(EditorEvent::Folds);
            self.count_wrapped();
        }
    }

    /// Folds every outermost block.
    pub fn fold_all(&mut self) {
        let count = self.lines.len();
        let mut list: Vec<FoldRange> = Vec::new();
        match &self.server_folds {
            Some(ranges) => {
                let mut line = 0;
                for (k, f) in ranges.iter().enumerate() {
                    // (Of ranges starting on one line, the first given is the one used)
                    if (k > 0 && ranges[k - 1].start == f.start) || f.start < line || f.start >= count {
                        continue;
                    }
                    let end = f.end.min(count - 1);
                    if end > f.start {
                        list.push(FoldRange { start: f.start, end });
                        line = end + 1;
                    }
                }
            }
            None => {
                let all: Vec<usize> = (0..count).collect();
                let ends = super::fold::find_fold_ends(&self.lines, &all, self.tab());
                let mut line = 0;
                while line < count {
                    match ends[line].0 {
                        Some(end) => {
                            list.push(FoldRange { start: line, end });
                            line = end + 1;
                        }
                        None => line += 1,
                    }
                }
            }
        }
        self.folds.set(list, count);
        self.after_folding();
    }

    /// Opens every folded block.
    pub fn unfold_all(&mut self) {
        self.folds.set(Vec::new(), self.lines.len());
        self.events.push(EditorEvent::Folds);
        self.count_wrapped();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(s: &str) -> CodeEditor {
        CodeEditor::new(s)
    }

    fn carets(e: &mut CodeEditor, at: &[(usize, usize)]) {
        e.set_selections(at.iter().map(|&(l, c)| Selection::caret(Pos::new(l, c))).collect(), None, false);
    }

    fn heads(e: &CodeEditor) -> Vec<(usize, usize)> {
        e.selections().iter().map(|s| (s.head.line, s.head.ch)).collect()
    }

    /// An app keeps what it reads from the text (matches found) until the revision changes: it changes with every
    /// edit, undo, redo and new text, never with the carets, and two editors never share one.
    #[test]
    fn the_revision_changes_with_the_text_only() {
        let mut e = ed("ab\ncd");
        let mut seen = vec![e.revision()];
        let changed = |seen: &mut Vec<u64>, e: &CodeEditor, what: &str| {
            assert!(!seen.contains(&e.revision()), "{what} gives a new revision");
            seen.push(e.revision());
        };
        carets(&mut e, &[(1, 1)]);
        assert_eq!(Some(&e.revision()), seen.last(), "carets moving leave it");
        e.type_text("x", 0.0);
        changed(&mut seen, &e, "typing");
        e.undo();
        changed(&mut seen, &e, "undo");
        e.redo();
        changed(&mut seen, &e, "redo");
        e.set_text("ab\ncd");
        changed(&mut seen, &e, "new text, even the same");
        assert_ne!(ed("ab\ncd").revision(), ed("ab\ncd").revision(), "two editors never share one");
    }

    #[test]
    fn typing_at_every_caret_and_undoing_it_as_one_step() {
        let mut e = ed("ab\ncd\nef");
        carets(&mut e, &[(0, 1), (1, 1), (2, 2)]);
        for (i, c) in ["x", "y"].iter().enumerate() {
            e.type_text(c, i as f64 * 0.1);
        }
        assert_eq!(e.text(), "axyb\ncxyd\nefxy");
        assert_eq!(heads(&e), vec![(0, 3), (1, 3), (2, 4)]);
        assert!(e.is_dirty());
        e.undo();
        assert_eq!(e.text(), "ab\ncd\nef", "typed together: undone together");
        assert_eq!(heads(&e), vec![(0, 1), (1, 1), (2, 2)]);
        assert!(!e.is_dirty());
        e.redo();
        assert_eq!(e.text(), "axyb\ncxyd\nefxy");
        // Typing after a pause is a step of its own
        e.type_text("z", 5.0);
        e.undo();
        assert_eq!(e.text(), "axyb\ncxyd\nefxy");
    }

    #[test]
    fn several_carets_on_one_line_each_type_in_their_place() {
        let mut e = ed("a b c");
        carets(&mut e, &[(0, 0), (0, 2), (0, 4)]);
        e.type_text("(", 0.0);
        assert_eq!(e.text(), "(a (b (c");
        assert_eq!(heads(&e), vec![(0, 1), (0, 4), (0, 7)]);
        // Typed over selections
        e.set_selections(vec![Selection::range(Pos::new(0, 1), Pos::new(0, 2)), Selection::range(Pos::new(0, 4), Pos::new(0, 5))], None, false);
        e.type_text("Z", 1.0);
        assert_eq!(e.text(), "(Z (Z (c");
    }

    #[test]
    fn a_closing_bracket_before_the_same_one_steps_over_it() {
        let mut e = ed("f()");
        carets(&mut e, &[(0, 2)]);
        e.type_text(")", 0.0);
        assert_eq!((e.text().as_str(), heads(&e)), ("f()", vec![(0, 3)]));
    }

    #[test]
    fn backspace_and_delete_by_character_and_word_merge_what_overlaps() {
        let mut e = ed("hello world");
        carets(&mut e, &[(0, 5), (0, 11)]);
        e.delete(false, Unit::Word, 0.0);
        assert_eq!(e.text(), " ");
        let mut e = ed("ab\ncd");
        carets(&mut e, &[(1, 0)]);
        e.delete(false, Unit::Char, 0.0);
        assert_eq!((e.text().as_str(), heads(&e)), ("abcd", vec![(0, 2)]));
        e.delete(true, Unit::Char, 0.0);
        assert_eq!(e.text(), "abd");
        // Two carets in one word deleting the word on: the ranges merge
        let mut e = ed("abcdef gh");
        carets(&mut e, &[(0, 1), (0, 3)]);
        e.delete(true, Unit::Word, 0.0);
        assert_eq!(e.text(), "a gh");
    }

    #[test]
    fn a_new_line_keeps_the_indent_and_adds_one_after_a_bracket() {
        let mut e = ed("    if x {");
        carets(&mut e, &[(0, 10)]);
        e.new_line(0.0);
        assert_eq!(e.text(), "    if x {\n        ");
        assert_eq!(heads(&e), vec![(1, 8)]);
    }

    #[test]
    fn tab_indents_carets_and_lines_and_shift_tab_outdents_them() {
        let mut e = ed("a\nb\n\nc");
        carets(&mut e, &[(0, 0)]);
        e.indent(false, 0.0);
        assert_eq!(e.text(), "    a\nb\n\nc");
        e.set_selections(vec![Selection::range(Pos::new(0, 4), Pos::new(3, 1))], None, false);
        e.indent(false, 1.0);
        assert_eq!(e.text(), "        a\n    b\n\n    c", "a blank line stays blank");
        assert_eq!(e.text_between(e.primary_selection().from(), e.primary_selection().to()), "a\n    b\n\n    c", "the same text stays selected");
        e.indent(true, 2.0);
        e.indent(true, 3.0);
        assert_eq!(e.text(), "a\nb\n\nc");
    }

    #[test]
    fn outdenting_never_splits_a_space_from_the_mark_on_it() {
        let mut e = ed("  \u{301}x");
        carets(&mut e, &[(0, 4)]);
        e.indent(true, 0.0);
        assert_eq!(e.text(), " \u{301}x", "the first space goes; the second keeps its mark");
        e.indent(true, 1.0);
        assert_eq!(e.text(), " \u{301}x", "a space with a mark on it is a cluster, not indent to take away");
        // A tab with a mark on it likewise, with either indent unit
        for unit in ["\t", "    "] {
            let mut e = ed("\t\u{301}x");
            e.indent = unit.to_string();
            carets(&mut e, &[(0, 4)]);
            e.indent(true, 0.0);
            assert_eq!(e.text(), "\t\u{301}x", "indent {unit:?}");
        }
    }

    #[test]
    fn copy_with_no_selection_copies_whole_lines_which_paste_above() {
        let mut e = ed("one\ntwo\nthree");
        carets(&mut e, &[(1, 1)]);
        assert_eq!(e.copy(), "two\n");
        carets(&mut e, &[(2, 2)]);
        e.paste("two\n", 0.0);
        assert_eq!(e.text(), "one\ntwo\ntwo\nthree");
        assert_eq!(heads(&e), vec![(3, 2)], "the caret stays on its line");
        // Cut takes the whole line, the last one with the line break before it
        carets(&mut e, &[(3, 0)]);
        assert_eq!(e.cut(1.0), "three\n");
        assert_eq!(e.text(), "one\ntwo\ntwo");
    }

    /// Cutting the last lines whole with carets on each leaves no empty line where they were:
    /// the cut takes the line break before them, as cutting the last line alone does
    /// (2026-12-03: "a\nb\nc" with carets on b and c left "a\n").
    #[test]
    fn cutting_the_last_lines_whole_takes_the_line_break_before_them() {
        let mut e = ed("a\nb\nc");
        carets(&mut e, &[(1, 0), (2, 0)]);
        assert_eq!(e.cut(0.0), "b\nc\n");
        assert_eq!(e.text(), "a");
        assert_eq!(heads(&e), vec![(0, 0)]);
        e.undo();
        assert_eq!(e.text(), "a\nb\nc");
        // Every line: nothing left
        carets(&mut e, &[(0, 0), (1, 0), (2, 0)]);
        e.cut(1.0);
        assert_eq!(e.text(), "");
        // Lines apart: each goes, with nothing left between
        let mut e = ed("a\nb\nc\nd");
        carets(&mut e, &[(0, 0), (2, 1), (3, 0)]);
        e.cut(0.0);
        assert_eq!(e.text(), "b");
        // The last three of four
        let mut e = ed("a\nb\nc\nd");
        carets(&mut e, &[(1, 0), (2, 0), (3, 0)]);
        e.cut(0.0);
        assert_eq!(e.text(), "a");
    }

    #[test]
    fn a_paste_of_as_many_lines_as_carets_puts_one_at_each() {
        let mut e = ed("a\nb\nc");
        carets(&mut e, &[(0, 1), (1, 1), (2, 1)]);
        e.paste("1\n2\n3", 0.0);
        assert_eq!(e.text(), "a1\nb2\nc3");
        e.paste("x\ny", 1.0);
        assert_eq!(e.text(), "a1x\ny\nb2x\ny\nc3x\ny", "other counts paste whole at each");
        // Selections copy one a line
        let mut e = ed("ab cd");
        e.set_selections(vec![Selection::range(Pos::new(0, 0), Pos::new(0, 2)), Selection::range(Pos::new(0, 3), Pos::new(0, 5))], None, false);
        assert_eq!(e.copy(), "ab\ncd");
    }

    #[test]
    fn moving_carets_keeps_the_column_past_short_lines_and_folds() {
        let mut e = ed("abcdef\nab\nabcdef");
        carets(&mut e, &[(0, 5)]);
        e.move_rows(1, false);
        assert_eq!(heads(&e), vec![(1, 2)]);
        e.move_rows(1, false);
        assert_eq!(heads(&e), vec![(2, 5)], "back to its column");
        e.move_carets(false, Unit::Char, true);
        let s = e.primary_selection();
        assert_eq!((s.anchor, s.head), (Pos::new(2, 5), Pos::new(2, 4)));
        e.move_carets(true, Unit::Char, false);
        assert_eq!(heads(&e), vec![(2, 5)], "a selection collapses to its end");
        let mut e = ed("x {\n  a\n  b\n}\ny");
        e.fold(0);
        carets(&mut e, &[(0, 1)]);
        e.move_rows(1, false);
        assert_eq!(heads(&e), vec![(3, 1)], "over the folded lines");
    }

    #[test]
    fn ctrl_d_adds_the_next_match_and_ctrl_shift_l_all_of_them() {
        let mut e = ed("foo bar foo\nfoo");
        carets(&mut e, &[(0, 1)]);
        e.add_next_match();
        assert_eq!(e.text_between(e.primary_selection().from(), e.primary_selection().to()), "foo");
        e.add_next_match();
        e.add_next_match();
        assert_eq!(e.selections().len(), 3);
        assert!(!e.add_next_match(), "every match is selected");
        e.type_text("x", 0.0);
        assert_eq!(e.text(), "x bar x\nx");
        let mut e = ed("ab ab ab");
        carets(&mut e, &[(0, 0)]);
        e.select_all_matches();
        assert_eq!(e.selections().len(), 3);
    }

    /// Ctrl+D and Ctrl+Shift+L pass over a match inside a cluster (`e` in an `e` with an accent
    /// after it): selected, it would leave a caret between the letter and its accent, and typing
    /// would go in there (2026-12-03). Matches passed over count toward no limit.
    #[test]
    fn matches_inside_a_cluster_are_never_selected() {
        let text = "e e\u{301} e";
        let mut e = ed(text);
        carets(&mut e, &[(0, 0)]);
        assert!(e.add_next_match(), "the word at the caret");
        assert!(e.add_next_match(), "the last e");
        assert!(!e.add_next_match(), "the e under the accent isn't a match");
        let ranges = |e: &CodeEditor| e.selections().iter().map(|s| (s.from().ch, s.to().ch)).collect::<Vec<_>>();
        assert_eq!(ranges(&e), [(0, 1), (6, 7)]);
        e.type_text("x", 0.0);
        assert_eq!(e.text(), "x e\u{301} x");
        let mut e = ed(text);
        carets(&mut e, &[(0, 0)]);
        e.select_all_matches();
        assert_eq!(ranges(&e), [(0, 1), (6, 7)]);
        // (The one inside a cluster takes none of the limit's places)
        let lines = vec!["e\u{301} e".to_string()];
        assert_eq!(text::find_all(&lines, "e", 1), [(Pos::new(0, 4), Pos::new(0, 5))]);
    }

    #[test]
    fn ctrl_d_passes_over_matches_overlapping_a_selection() {
        let mut e = ed("aaa");
        e.set_selections(vec![Selection::range(Pos::new(0, 1), Pos::new(0, 3))], None, false);
        assert!(!e.add_next_match(), "the only other `aa` overlaps it");
        assert_eq!(e.selections(), &[Selection::range(Pos::new(0, 1), Pos::new(0, 3))], "the selection stays");
        // A match starting inside one passed over is still found
        let mut e = ed("aaaaa");
        e.set_selections(vec![Selection::range(Pos::new(0, 1), Pos::new(0, 3))], None, false);
        assert!(e.add_next_match());
        let got: Vec<(usize, usize)> = e.selections().iter().map(|s| (s.from().ch, s.to().ch)).collect();
        assert_eq!(got, vec![(1, 3), (3, 5)]);
    }

    #[test]
    fn edits_and_undo_keep_the_primary_caret() {
        let primary = |e: &CodeEditor| (e.primary_selection().head.line, e.primary_selection().head.ch);
        // The first caret in the text is the primary one
        let mut e = ed("ab\ncd\nef");
        e.set_selections(vec![Selection::caret(Pos::new(0, 1)), Selection::caret(Pos::new(1, 1)), Selection::caret(Pos::new(2, 1))], Some(0), false);
        e.type_text("x", 0.0);
        assert_eq!(primary(&e), (0, 2), "typing");
        e.delete(false, Unit::Char, 5.0);
        assert_eq!(primary(&e), (0, 1), "deleting");
        e.new_line(10.0);
        assert_eq!(primary(&e), (1, 0), "a new line");
        e.indent(false, 15.0);
        assert_eq!(primary(&e), (1, 4), "indenting");
        e.paste("p", 20.0);
        assert_eq!(primary(&e), (1, 5), "pasting");
        e.undo();
        assert_eq!(primary(&e), (1, 4), "undone");
        e.undo();
        e.undo();
        assert_eq!(primary(&e), (0, 1), "undone to before the new line");
        e.redo();
        assert_eq!(primary(&e), (1, 0), "redone");
        // A cut of whole lines with the primary caret on the first
        let mut e = ed("ab\ncd\nef");
        e.set_selections(vec![Selection::caret(Pos::new(0, 1)), Selection::caret(Pos::new(2, 1))], Some(0), false);
        e.cut(0.0);
        assert_eq!((e.text().as_str(), primary(&e)), ("cd", (0, 0)));
        e.undo();
        assert_eq!(primary(&e), (0, 1));
    }

    #[test]
    fn carets_are_added_above_and_below_and_merge_when_they_meet() {
        let mut e = ed("abc\nabc\nabc");
        carets(&mut e, &[(1, 2)]);
        e.add_cursor_vertically(false);
        e.add_cursor_vertically(true);
        assert_eq!(heads(&e), vec![(0, 2), (1, 2), (2, 2)]);
        e.add_cursor_vertically(true);
        assert_eq!(e.selections().len(), 3, "at the top: merged with the one there");
        e.single_selection();
        assert_eq!(e.selections().len(), 1);
    }

    #[test]
    fn a_column_selection_takes_the_same_columns_on_each_line() {
        let mut e = ed("abcd\nab\nabcd");
        e.select_columns(Pos::new(0, 1), Pos::new(2, 3));
        let got: Vec<String> = e.selections().iter().map(|s| e.text_between(s.from(), s.to())).collect();
        assert_eq!(got, vec!["bc", "b", "bc"]);
    }

    #[test]
    fn a_tab_width_of_zero_counts_tabs_as_one_column() {
        let mut e = ed("\ta\tb\n\t\tcd\n\tx {\n\t\ty\n}");
        e.tab_width = 0;
        carets(&mut e, &[(0, 2)]);
        e.move_rows(1, false);
        assert_eq!(heads(&e), vec![(1, 2)], "the same column, a tab taking one");
        e.add_cursor_vertically(false);
        e.select_columns(Pos::new(0, 1), Pos::new(1, 3));
        let got: Vec<String> = e.selections().iter().map(|s| e.text_between(s.from(), s.to())).collect();
        assert_eq!(got, vec!["a\t", "\tc"]);
        assert_eq!(e.fold_end(2), Some(3));
    }

    #[test]
    fn folds_hide_lines_and_open_when_a_caret_or_an_edit_reaches_in() {
        let mut e = ed("a {\n  b\n  c\n}\nd {\n  e\n}");
        carets(&mut e, &[(1, 1)]);
        assert!(e.fold(0));
        assert_eq!(heads(&e), vec![(0, 3)], "the caret inside moved to the line that stays");
        assert!(e.is_hidden(1) && e.is_hidden(2) && !e.is_hidden(3));
        assert_eq!(e.row_count(), 5);
        carets(&mut e, &[(2, 0)]);
        assert!(!e.is_hidden(2), "a caret moved inside opened it");
        e.fold_all();
        assert_eq!(e.folds().len(), 2);
        // An edit touching a folded block opens it
        e.set_selections(vec![Selection::caret(Pos::new(4, 3))], None, false);
        e.apply_edit(vec![Change::new(Pos::new(5, 0), Pos::new(5, 1), "")], vec![Selection::caret(Pos::new(4, 3))], 0.0);
        assert_eq!(e.folds().len(), 1);
        e.unfold_all();
        assert!(e.folds().is_empty());
        // A language server's ranges replace the ones found
        e.set_fold_ranges(Some(vec![FoldRange { start: 1, end: 2 }]));
        assert_eq!((e.fold_end(0), e.fold_end(1)), (None, Some(2)));
    }

    /// Lines' tones move with lines put in or taken out above them; a line kept whole (a line
    /// put in above or below it) keeps its tone; a line whose text changed loses it; undo moves
    /// them back; lines past the end aren't toned; new text has none.
    #[test]
    fn line_tones_move_with_their_lines_and_go_from_lines_changed() {
        use super::super::LineTone::{Danger, Success, Warning};
        let mut e = ed("fn a() {\n    one();\n    two();\n}");
        e.set_line_tones([(0, Success), (1, Danger), (2, Warning), (9, Success)]);
        let tones = |e: &CodeEditor| e.line_tones().iter().map(|(l, t)| (*l, *t)).collect::<Vec<_>>();
        assert_eq!(tones(&e), vec![(0, Success), (1, Danger), (2, Warning)], "line 9 isn't in the text");
        // A line put in above moves those after it
        carets(&mut e, &[(0, 0)]);
        e.type_text("// a\n", 0.0);
        assert_eq!(tones(&e), vec![(1, Success), (2, Danger), (3, Warning)]);
        // Enter at a line's end and at its start: the line itself is still whole, where it went
        carets(&mut e, &[(2, 10)]);
        e.new_line(1.0);
        assert_eq!(tones(&e), vec![(1, Success), (2, Danger), (4, Warning)]);
        carets(&mut e, &[(4, 0)]);
        e.new_line(2.0);
        assert_eq!(tones(&e), vec![(1, Success), (2, Danger), (5, Warning)]);
        // Its own text changed: what the tone said was of the text before
        carets(&mut e, &[(2, 4)]);
        e.type_text("x", 3.0);
        assert_eq!(tones(&e), vec![(1, Success), (5, Warning)]);
        // A line taken out above moves those after it back up
        e.set_selections(vec![Selection::range(Pos::new(0, 0), Pos::new(1, 0))], None, false);
        e.delete(false, Unit::Char, 4.0);
        assert_eq!(tones(&e), vec![(0, Success), (4, Warning)]);
        e.undo();
        assert_eq!(tones(&e), vec![(1, Success), (5, Warning)], "undone, they're where they were");
        e.set_text("other");
        assert!(e.line_tones().is_empty(), "new text has none");
        e.set_line_tones([(0, Success)]);
        assert_eq!(e.line_tone(0), Some(Success));
        e.clear_line_tones();
        assert_eq!(e.line_tone(0), None);
    }

    #[test]
    fn diagnostics_move_with_the_text() {
        let mut e = ed("let x = 1;\nlet y = z;");
        e.set_diagnostics(vec![super::super::Diagnostic { from: Pos::new(1, 8), to: Pos::new(1, 9), ..Default::default() }]);
        carets(&mut e, &[(0, 0)]);
        e.type_text("// a\n", 0.0);
        assert_eq!((e.diagnostics()[0].from, e.diagnostics()[0].to), (Pos::new(2, 8), Pos::new(2, 9)));
        carets(&mut e, &[(2, 0)]);
        e.type_text("  ", 1.0);
        assert_eq!(e.diagnostics()[0].from, Pos::new(2, 10));
    }

    #[test]
    fn edits_report_the_lines_they_replaced_and_drop_highlighting_after() {
        let mut e = ed("a\nb\nc\nd");
        for l in 0..4 {
            e.set_tokens(l, vec![(1, 1)]);
        }
        e.take_events();
        e.apply_edit(vec![Change::new(Pos::new(1, 0), Pos::new(2, 1), "x\ny\nz")], vec![Selection::caret(Pos::new(3, 1))], 0.0);
        assert!(e.take_events().contains(&EditorEvent::Changed { first: 1, last_old: 2, last_new: 3 }));
        assert!(e.tokens(0).is_some() && e.tokens(1).is_none() && e.tokens(4).is_none());
        assert_eq!(e.text(), "a\nx\ny\nz\nd");
    }

    #[test]
    fn a_read_only_editor_changes_nothing() {
        let mut e = ed("abc");
        e.read_only = true;
        assert!(!e.type_text("x", 0.0));
        assert!(!e.paste("y", 0.0));
        e.select_all();
        assert_eq!(e.cut(0.0), "abc");
        assert_eq!(e.text(), "abc");
    }

    #[test]
    fn a_million_lines_can_be_edited() {
        let text = "x\n".repeat(1_000_000);
        let mut e = ed(&text);
        carets(&mut e, &[(999_999, 1)]);
        e.type_text("y", 0.0);
        assert_eq!(e.line(999_999), Some("xy"));
        assert_eq!(e.line_count(), 1_000_001);
    }

    #[test]
    fn undoing_adjacent_deletions_puts_the_text_back_in_order_and_as_saved() {
        // Forward deletes at carets side by side
        let mut e = ed("abcd");
        e.mark_saved();
        carets(&mut e, &[(0, 0), (0, 1)]);
        e.delete(true, Unit::Char, 0.0);
        assert_eq!(e.text(), "cd");
        e.undo();
        assert_eq!(e.text(), "abcd");
        assert!(!e.is_dirty());
        e.redo();
        assert_eq!(e.text(), "cd");
        // Selections that touch, deleted with Backspace
        let mut e = ed("abcd");
        e.set_selections(vec![Selection::range(Pos::new(0, 0), Pos::new(0, 1)), Selection::range(Pos::new(0, 1), Pos::new(0, 2))], None, false);
        e.delete(false, Unit::Char, 0.0);
        assert_eq!(e.text(), "cd");
        e.undo();
        assert_eq!(e.text(), "abcd");
        assert!(!e.is_dirty());
        // Whole lines cut from carets on lines side by side
        let mut e = ed("one\ntwo\nthree");
        carets(&mut e, &[(0, 1), (1, 1)]);
        assert_eq!(e.cut(0.0), "one\ntwo\n");
        assert_eq!(e.text(), "three");
        e.undo();
        assert_eq!(e.text(), "one\ntwo\nthree");
        assert!(!e.is_dirty());
    }

    /// Applies `Changed` events to `old` as an app does, reading the lines from `e`'s text now.
    fn replay_events(old: &str, e: &mut CodeEditor) -> String {
        let mut lines: Vec<String> = old.split('\n').map(String::from).collect();
        for ev in e.take_events() {
            if let EditorEvent::Changed { first, last_old, last_new } = ev {
                assert!(last_old < lines.len() && last_new < e.line_count(), "{ev:?} fits both texts");
                lines.splice(first..=last_old, e.lines()[first..=last_new].iter().cloned());
            }
        }
        lines.join("\n")
    }

    #[test]
    fn selecting_every_match_across_lines_never_takes_a_line_twice() {
        let mut e = ed("a\na\na");
        e.set_selections(vec![Selection::range(Pos::new(0, 0), Pos::new(1, 1))], None, false);
        assert!(e.select_all_matches());
        assert_eq!(e.selections(), &[Selection::range(Pos::new(0, 0), Pos::new(1, 1))]);
        e.type_text("X", 0.0);
        assert_eq!(e.text(), "X\na", "only the match is replaced");
    }

    #[test]
    fn the_app_can_apply_every_change_an_undo_redo_or_frame_of_edits_reports() {
        // Two Enters grouped into one step, then undone and redone
        let mut e = ed("ab");
        carets(&mut e, &[(0, 1)]);
        e.new_line(0.0);
        e.new_line(0.1);
        e.take_events();
        let before = e.text();
        assert!(e.undo());
        assert_eq!(replay_events(&before, &mut e), "ab");
        assert!(e.redo());
        assert_eq!(replay_events("ab", &mut e), e.text());
        // Several edits before the app takes the events, some before others' lines
        let mut e = ed("one\ntwo\nthree\nfour");
        let before = e.text();
        carets(&mut e, &[(3, 4)]);
        e.type_text("\nfive\nsix", 0.0);
        carets(&mut e, &[(0, 0)]);
        e.type_text("zero\n", 5.0);
        carets(&mut e, &[(2, 0), (3, 0)]);
        e.delete(true, Unit::Line, 10.0);
        e.undo();
        e.undo();
        e.redo();
        let changes = e.events.iter().filter(|ev| matches!(ev, EditorEvent::Changed { .. })).count();
        assert_eq!(changes, 1, "one change since the events were last taken");
        assert_eq!(replay_events(&before, &mut e), e.text());
        // Carets on many lines
        let mut e = ed("a\nb\nc\nd");
        e.take_events();
        carets(&mut e, &[(0, 1), (2, 1), (3, 0)]);
        e.type_text("\n", 0.0);
        assert_eq!(replay_events("a\nb\nc\nd", &mut e), e.text());
    }

    #[test]
    fn a_language_servers_fold_ranges_move_with_edits_until_it_sends_them_again() {
        let mut e = ed("a\nf {\n  x\n}\ng {\n  y\n}\nz");
        e.set_fold_ranges(Some(vec![FoldRange { start: 1, end: 3 }, FoldRange { start: 4, end: 6 }, FoldRange { start: 0, end: 7 }]));
        // A line put in inside the first block
        carets(&mut e, &[(2, 3)]);
        e.type_text("\n  q", 0.0);
        assert_eq!((e.fold_end(4), e.fold_end(5)), (None, Some(7)), "the block after moved with its lines");
        assert_eq!((e.fold_end(0), e.fold_end(1)), (Some(8), Some(4)), "those around the edit stretch");
        // An edit on a block's first line drops it until the server sends it again
        carets(&mut e, &[(5, 1)]);
        e.type_text("n", 1.0);
        assert_eq!((e.fold_end(5), e.fold_end(1)), (None, Some(4)));
        assert!(e.fold(1), "a block left still folds");
        e.set_fold_ranges(Some(vec![FoldRange { start: 5, end: 7 }]));
        assert_eq!(e.fold_end(5), Some(7));
    }

    /// Wrapped, a column selection takes the same columns on each row between its ends, each
    /// counted from its row's start and kept on its row (2026-12-03: across two rows of one
    /// line it was one range from end to end).
    #[test]
    fn a_column_selection_while_wrapped_takes_the_same_columns_on_each_row() {
        let mut e = ed("aaaa bbbb cccc dddd\nshort\nxxxx yyyy");
        e.set_wrap_columns(Some(10));
        let starts = e.wrapping.as_ref().unwrap().starts(0).to_vec();
        assert!(!starts.is_empty(), "line 0 wraps");
        let r1 = starts[0];
        e.select_columns(Pos::new(0, 1), Pos::new(0, r1 + 3));
        let got: Vec<(Pos, Pos)> = e.selections().iter().map(|s| (s.from(), s.to())).collect();
        assert_eq!(got, [(Pos::new(0, 1), Pos::new(0, 3)), (Pos::new(0, r1 + 1), Pos::new(0, r1 + 3))]);
        // Down to the next line's row, past the end of a short one: clipped to it
        e.select_columns(Pos::new(0, 2), Pos::new(2, 4));
        let rows = e.selections().len();
        assert_eq!(rows, starts.len() + 1 + 1 + 1, "a range on each row between");
        assert!(e.selections().iter().any(|s| s.from() == Pos::new(1, 2) && s.to() == Pos::new(1, 4)));
    }

    #[test]
    fn a_column_selection_from_places_past_the_end_is_clipped_into_the_text() {
        let mut e = ed("abcd\nab");
        e.select_columns(Pos::new(9, 1), Pos::new(0, 3));
        let got: Vec<String> = e.selections().iter().map(|s| e.text_between(s.from(), s.to())).collect();
        assert_eq!(got, vec!["bc", "b"]);
        e.select_columns(Pos::new(0, 1), Pos::new(40, 99));
        assert_eq!(e.selections().len(), 2);
    }

    #[test]
    fn an_edit_never_leaves_a_caret_inside_a_cluster_it_made() {
        // An e typed before an accent standing alone makes é: the caret goes after the accent
        let mut e = ed("\u{301}");
        carets(&mut e, &[(0, 0)]);
        e.type_text("e", 0.0);
        assert_eq!(heads(&e), vec![(0, 3)]);
        e.type_text("x", 0.1);
        assert_eq!(e.text(), "e\u{301}x");
        // Deleting a space between flag halves joins them into one flag
        let mut e = ed("\u{1F1FA} \u{1F1F8}\u{1F1EB}");
        carets(&mut e, &[(0, 5)]);
        e.delete(false, Unit::Char, 0.0);
        assert_eq!(e.text(), "\u{1F1FA}\u{1F1F8}\u{1F1EB}");
        assert_eq!(heads(&e), vec![(0, 8)], "after the flag, not between its halves");
        // Undone and redone, it's where it was
        e.undo();
        e.redo();
        assert_eq!(heads(&e), vec![(0, 8)]);
    }

    #[test]
    fn inserts_at_one_place_go_in_in_the_order_given() {
        let mut e = ed("x");
        let changes = vec![Change::insert(Pos::new(0, 0), "a"), Change::insert(Pos::new(0, 0), "b")];
        let finals = text::final_ranges(&changes);
        e.apply_edit(changes, vec![Selection::caret(finals[1].1)], 0.0);
        assert_eq!(e.text(), "abx");
        assert_eq!(heads(&e), vec![(0, 2)]);
        e.undo();
        assert_eq!(e.text(), "x");
    }

    #[test]
    fn deleting_to_the_line_start_from_inside_the_indent_deletes_back_to_the_start() {
        for (t, at, after, undone) in [
            ("  ab", vec![(0, 1), (0, 2)], "ab", "  ab"),
            ("    abcd", vec![(0, 1), (0, 4)], "abcd", "    abcd"),
            ("  é", vec![(0, 1)], " é", "  é"),
            ("\t é", vec![(0, 1)], " é", "\t é"),
        ] {
            let mut e = ed(t);
            carets(&mut e, &at);
            assert!(e.delete(false, Unit::Line, 0.0));
            assert_eq!(e.text(), after, "{t:?} at {at:?}: only what's before each caret goes");
            e.undo();
            assert_eq!(e.text(), undone);
        }
    }

    #[test]
    fn an_edit_whose_changes_overlap_is_refused() {
        let mut e = ed("abc");
        e.take_events();
        let changes = vec![Change::new(Pos::new(0, 0), Pos::new(0, 2), "x"), Change::insert(Pos::new(0, 1), "é")];
        assert!(!e.apply_edit(changes, vec![], 0.0));
        assert_eq!(e.text(), "abc");
        assert!(!e.can_undo() && e.take_events().is_empty());
        // Overlapping only once clipped into the text: past the last line is on it
        let mut e = ed("abc\nde");
        let changes = vec![Change::new(Pos::new(0, 0), Pos::new(1, 9), "x"), Change::new(Pos::new(5, 0), Pos::new(5, 1), "y")];
        assert!(!e.apply_edit(changes, vec![], 0.0));
        assert_eq!(e.text(), "abc\nde");
        let mut e = ed("abc");
        // A change whose ends are given the wrong way round once clipped (line 3 is past the
        // last, so on it) goes in as the range between them
        assert!(e.apply_edit(vec![Change::new(Pos::new(3, 1), Pos::new(0, 9), "x")], vec![], 0.0));
        assert_eq!(e.text(), "ax");
        let mut e = ed("abc");
        // Changes that only touch still go in
        let changes = vec![Change::new(Pos::new(0, 0), Pos::new(0, 1), "x"), Change::new(Pos::new(0, 1), Pos::new(0, 2), "y")];
        assert!(e.apply_edit(changes, vec![], 0.0));
        assert_eq!(e.text(), "xyc");
    }

    /// An edit that leaves the text as it is (Ctrl+X on an empty document, the same text put
    /// back, changes of nothing) makes no undo step: what can be redone is kept, the text isn't
    /// dirty, the app isn't told of a change, and the next undo takes back the edit before.
    #[test]
    fn carets_an_edit_of_nothing_puts_inside_a_cluster_go_to_its_end_as_any_edits_do() {
        // (Put straight in, they went to the cluster's start; a real edit takes them to its end)
        let mut e = ed("xe\u{301}y");
        assert!(!e.apply_edit(vec![Change::new(Pos::new(0, 1), Pos::new(0, 1), "")], vec![Selection::caret(Pos::new(0, 2))], 0.0));
        assert_eq!(heads(&e), vec![(0, 4)]);
        assert!(e.apply_edit(vec![Change::new(Pos::new(0, 4), Pos::new(0, 5), "z")], vec![Selection::caret(Pos::new(0, 2))], 1.0));
        assert_eq!(heads(&e), vec![(0, 4)]);
    }

    /// A formatter's answer: every line given back as it is, one really changed. The step keeps
    /// that one change, not room for all of them, so the steps kept aren't cut short by room
    /// holding nothing.
    #[test]
    fn an_edit_of_many_changes_doing_nothing_keeps_room_for_only_those_made() {
        let n = 10_000;
        let mut e = ed(&vec!["x"; n].join("\n"));
        let answer = |i: usize| {
            let mut cs: Vec<Change> = (0..n).map(|l| Change::new(Pos::new(l, 0), Pos::new(l, 1), "x")).collect();
            cs[0].text = if i.is_multiple_of(2) { "y" } else { "x" }.into();
            cs
        };
        assert!(e.apply_edit(answer(0), vec![Selection::caret(Pos::new(0, 0))], 0.0));
        assert!(e.history.bytes() < 1024, "one change's step holds {} bytes", e.history.bytes());
        let edits = 500;
        for i in 1..edits {
            assert!(e.apply_edit(answer(i), vec![Selection::caret(Pos::new(0, 0))], i as f64 * 10.0));
        }
        let mut undone = 0;
        while e.undo() {
            undone += 1;
        }
        assert_eq!(undone, edits, "every step kept");
        assert_eq!(e.text(), vec!["x"; n].join("\n"));
    }

    #[test]
    fn an_edit_that_changes_nothing_makes_no_step() {
        let undone = |text: &str| {
            let mut e = ed(text);
            e.type_text("abc", 0.0);
            e.undo();
            e.take_events();
            e
        };
        let kept = |e: &mut CodeEditor, text: &str, what: &str| {
            assert_eq!(e.text(), text, "{what}");
            assert!(!e.is_dirty(), "{what}");
            assert!(e.can_redo(), "{what}: the step undone is kept");
            assert!(!e.take_events().iter().any(|ev| matches!(ev, EditorEvent::Changed { .. })), "{what}");
        };
        let mut e = undone("");
        assert_eq!(e.cut(10.0), "\n");
        kept(&mut e, "", "Ctrl+X on an empty document");
        assert!(!e.undo(), "nothing to undo");
        assert!(e.redo());
        assert_eq!(e.text(), "abc");
        // Carets on an empty last line, and an empty line between
        let mut e = undone("x\n");
        carets(&mut e, &[(1, 0)]);
        e.cut(10.0);
        assert_eq!(e.text(), "x", "the line break before it goes");
        let mut e = undone("");
        assert!(!e.apply_edit(vec![Change::insert(Pos::new(0, 0), ""), Change::new(Pos::new(4, 0), Pos::new(9, 9), "")], vec![], 10.0));
        kept(&mut e, "", "changes of nothing");
        let mut e = undone("ab\ncd");
        assert!(!e.apply_edit(vec![Change::new(Pos::new(0, 1), Pos::new(1, 1), "b\nc"), Change::new(Pos::new(1, 2), Pos::new(1, 2), "")], vec![Selection::caret(Pos::new(1, 1))], 10.0));
        kept(&mut e, "ab\ncd", "the same text put back");
        assert_eq!(heads(&e), vec![(1, 1)], "the selections are still set");
        // Typed or pasted over the same text selected
        let mut e = undone("ab");
        e.select_all();
        e.take_events();
        assert!(!e.paste("ab", 10.0));
        kept(&mut e, "ab", "pasted over itself");
        assert_eq!(heads(&e), vec![(0, 2)]);
        // Delete at the end, Backspace at the start, indenting only empty lines
        let mut e = undone("");
        assert!(!e.delete(true, Unit::Char, 10.0));
        assert!(!e.delete(false, Unit::Char, 10.0));
        let mut e = undone("\n\n");
        e.select_all();
        e.take_events();
        assert!(!e.indent(false, 10.0));
        assert!(!e.indent(true, 10.0));
        kept(&mut e, "\n\n", "indent of empty lines");
        // A change that does something with one that doesn't is a step of the first only
        let mut e = ed("ab");
        assert!(e.apply_edit(vec![Change::insert(Pos::new(0, 0), ""), Change::new(Pos::new(0, 1), Pos::new(0, 2), "x")], vec![], 0.0));
        assert_eq!(e.text(), "ax");
        assert!(e.undo());
        assert_eq!(e.text(), "ab");
        assert!(!e.can_undo());
    }

    struct Rng(u64);
    impl Rng {
        fn r(&mut self, k: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % k.max(1) as u64) as usize
        }
    }

    /// Random edits, moves, folds, undos, keys and input method events (through the view's
    /// `take_keys`) on short texts of clusters, tabs, brackets, right-to-left letters and line
    /// breaks, with some long lines (a run of marks longer than a cluster is read, runs of flags,
    /// lines drawn on the grid and indexed, with runs of marks, flags or joined emoji longer than
    /// `text::REACH` in them that edits move by any number of bytes) and many selections,
    /// highlighting given, tab widths changed, empty pastes, and the view drawn scrolled
    /// anywhere: carets stay on clusters' starts (those the whole line has), diagnostics inside
    /// the text in order, folds valid and every one folded or opened said, the blocks found where
    /// a fresh look finds them, the app applying each `Changed` keeps the same text, long lines'
    /// column indexes and the widths counted fit the lines, typing at carets on several long
    /// lines counts each again only around its edit and measures none of them, each cluster is
    /// drawn in the column moving up and down counts and each glyph coloured as the cluster it's
    /// drawn over, a frame drawn again reads nothing again, an empty paste changes nothing, a
    /// redo gives back the text before the undo, and undoing everything gives back the text as
    /// loaded (and redoing it all the text before). (About 15 s unoptimized; run with
    /// `--features bidi` for right-to-left text laid out as it is.)
    #[test]
    fn random_edits_keep_carets_on_characters_replay_and_undo_back_to_the_start() {
        use crate::input::{Ime, InputEvent, Key, Modifiers};
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let long_marks = "\u{301}".repeat(140);
        let long_word = "ab".repeat(2_100);
        // Longer than the view maps at once: drawn on the grid, its columns indexed (clusters of
        // many bytes, so it's quick to lay out)
        let long_line = "😀".repeat(2_400) + &"e\u{301}\t字👍🏽".repeat(40);
        // Runs of flag halves, odd and even, one longer than a block (paired from its start
        // wherever it's read)
        let flags = "\u{1F1FA}\u{1F1F8}".repeat(3) + "\u{1F1EB}";
        let many_flags = "\u{1F1FA}\u{1F1F8}".repeat(40) + "\u{1F1EB}";
        let pieces = [
            "a", "é", "e\u{301}", "\u{301}", "👍🏽", "\n", "\r\n", "\t", "{", "}", ")", "(", "  ", "😀", "\u{200d}", "x\u{301}\u{302}", "\u{1F1FA}", &flags, &many_flags,
            "👨\u{200d}👩\u{200d}👧", "1\u{FE0F}\u{20E3}", "\u{1F3FB}", "\u{1100}\u{1161}\u{11A8}", "क\u{94D}ष", "\u{5D0}\u{5D1}\u{5B8}\u{5D2}", "\u{627}\u{644}\u{639}",
            &long_marks, &long_word, &long_line,
        ];
        // Runs longer than `text::REACH` with no sure start in them (their clusters split where
        // blocks fall), put in the long lines
        let huge_runs = [format!("e{}", "\u{301}".repeat(2_200)), "\u{1F1FA}".repeat(1_100), format!("👨{}", "\u{200d}👩".repeat(600))];
        // A line many times longer than what an edit on it counts again (with right-to-left words;
        // mostly ASCII, so it's quick to go through)
        let very_long = ("ab ".repeat(400) + "\u{5D0}\u{5D1} ").repeat(25);
        let units = [Unit::Char, Unit::Word, Unit::Line, Unit::Doc];
        let keys = [
            Key::Left, Key::Right, Key::Up, Key::Down, Key::Home, Key::End, Key::PageUp, Key::PageDown, Key::Backspace, Key::Delete, Key::Enter, Key::Tab,
            Key::Escape, Key::A, Key::C, Key::D, Key::K, Key::J, Key::L, Key::M, Key::X, Key::Y, Key::Z, Key::Num0, Key::BracketLeft, Key::BracketRight,
        ];
        // The view, drawing the editor each round is moved into
        let mut h = crate::harness::Harness::new_state(
            |ui, e: &mut CodeEditor| {
                ui.code_editor_at(crate::geom::Rect::from_min_size(crate::geom::Vec2::ZERO, crate::geom::vec2(400.0, 300.0)), crate::context::Id::new("fuzz"), e);
            },
            CodeEditor::new("x"),
        );
        h.click_at(crate::geom::vec2(200.0, 150.0));
        let size = h.ctx().theme.text_size;
        // (In the font the editor draws in: the theme's code font)
        let font = h.ctx().theme.code_font;
        let char_w = h.ctx().fonts.measure("M", font, size).x.max(1.0);
        for round in 0..1200 {
            let mut s = String::new();
            for _ in 0..rng.r(30) {
                // (The long pieces seldom)
                let kinds = pieces.len() - if rng.r(8) == 0 { 0 } else { 3 };
                s.push_str(pieces[rng.r(kinds)]);
            }
            // The rounds drawn have lines drawn on the grid and indexed, somewhere, with runs too
            // long to read whole in them
            let indexed = round % 75 == 1;
            if indexed {
                let with_run = |line: &str, rng: &mut Rng| {
                    let mut line = line.to_string();
                    if rng.r(4) != 0 {
                        let at = text::floor_char(&line, rng.r(line.len() + 1));
                        line.insert_str(at, &huge_runs[rng.r(huge_runs.len())]);
                    }
                    line
                };
                // (The very long one every other time: it's slow to lay out unoptimized)
                let mut lines = with_run(&long_line, &mut rng);
                if round % 150 == 1 {
                    lines = format!("{lines}\n{}", with_run(&very_long, &mut rng));
                }
                let at = text::floor_char(&s, rng.r(s.len() + 1));
                s.insert_str(at, &lines);
            }
            let mut e = ed(&s);
            let orig = e.text();
            let mut mirror: Vec<String> = e.lines().to_vec();
            let (mut last_sels, mut last_primary) = (e.selections().to_vec(), e.primary);
            let mut last_folds = e.folds().to_vec();
            for step in 0..40 {
                let now = step as f64 * 10.0;
                let lc = e.line_count();
                let rp = |rng: &mut Rng| Pos::new(rng.r(lc + 1), rng.r(12));
                let piece = |rng: &mut Rng| pieces[rng.r(pieces.len() - 3)];
                let op = rng.r(if indexed { 23 } else { 22 });
                match op {
                    0 => {
                        let k = rng.r(4) + 1;
                        let v = (0..k).map(|_| Selection::range(rp(&mut rng), rp(&mut rng))).collect();
                        e.set_selections(v, None, false);
                    }
                    1 => {
                        e.type_text(piece(&mut rng), now);
                    }
                    2 => {
                        e.delete(rng.r(2) == 0, units[rng.r(4)], now);
                    }
                    3 => {
                        e.new_line(now);
                    }
                    4 => {
                        e.indent(rng.r(2) == 0, now);
                    }
                    5 => {
                        // (Not when it would make the text huge: what many carets copied, pasted
                        // at each of them)
                        let t = e.copy();
                        if t.len() * e.selections().len() < 200_000 {
                            e.paste(&t, now);
                        }
                    }
                    6 => {
                        e.cut(now);
                    }
                    7 => {
                        e.paste(&format!("{}\n{}", piece(&mut rng), piece(&mut rng)), now);
                    }
                    8 => e.move_carets(rng.r(2) == 0, units[rng.r(4)], rng.r(2) == 0),
                    9 => e.move_rows(rng.r(5) as isize - 2, rng.r(2) == 0),
                    10 => {
                        e.add_next_match();
                    }
                    11 => e.add_cursor_vertically(rng.r(2) == 0),
                    12 => e.fold_at_carets(),
                    13 => {
                        // (A language server's, lines far past the text now and then)
                        let far = |rng: &mut Rng| [rng.r(lc + 1), usize::MAX, 1 << 63][rng.r(3).min(rng.r(3))];
                        let v = (0..rng.r(5)).map(|_| super::super::Diagnostic { from: Pos::new(far(&mut rng), rng.r(12)), to: Pos::new(far(&mut rng), [0, 3, usize::MAX][rng.r(3)]), ..Default::default() }).collect();
                        e.set_diagnostics(v);
                    }
                    14 => {
                        // (A language server's, some far past the text)
                        let big = isize::MAX as usize;
                        let far = [(big - 1, big), (big, big + 1), (1 << 63, usize::MAX), (usize::MAX - 1, usize::MAX)];
                        let v = (0..rng.r(3) + 1)
                            .map(|_| match rng.r(3) {
                                0 => far.map(|(start, end)| FoldRange { start, end })[rng.r(far.len())],
                                1 => FoldRange { start: rng.r(lc + 2), end: [big, usize::MAX][rng.r(2)] },
                                _ => FoldRange { start: rng.r(lc + 2), end: rng.r(lc + 5) },
                            })
                            .collect();
                        e.set_fold_ranges(Some(v));
                        if rng.r(2) == 0 {
                            e.fold_all();
                        }
                    }
                    15 => {
                        // Changes from outside (a language server's), overlapping or not
                        let k = rng.r(3) + 1;
                        let v = (0..k).map(|_| Change::new(rp(&mut rng), rp(&mut rng), piece(&mut rng))).collect();
                        e.apply_edit(v, vec![Selection::caret(rp(&mut rng))], now);
                    }
                    16 => {
                        // Keys, text and an input method's composing, as the view takes them
                        let events: Vec<InputEvent> = (0..rng.r(4) + 1)
                            .map(|_| match rng.r(6) {
                                0 => InputEvent::Text(piece(&mut rng).into()),
                                1 => InputEvent::Ime(Ime::Preedit { text: ["", "ni", "é"][rng.r(3)].into(), cursor: None }),
                                2 => InputEvent::Ime(Ime::Commit(piece(&mut rng).into())),
                                3 => InputEvent::Paste(if rng.r(4) == 0 { String::new() } else { piece(&mut rng).into() }),
                                _ => InputEvent::Key(keys[rng.r(keys.len())]),
                            })
                            .collect();
                        let m = Modifiers { shift: rng.r(3) == 0, command: rng.r(3) == 0, alt: rng.r(5) == 0, ctrl: false };
                        e.take_keys(events, m, now);
                    }
                    17 => {
                        // Many selections: a column down every line, or carets everywhere
                        if rng.r(2) == 0 {
                            e.select_columns(Pos::new(0, rng.r(3)), Pos::new(lc - 1, rng.r(6)));
                        } else {
                            let v = (0..rng.r(60) + 10).map(|_| Selection::caret(rp(&mut rng))).collect();
                            e.set_selections(v, Some(0), false);
                        }
                    }
                    18 => e.unfold_at_carets(),
                    21 => {
                        // An empty paste changes nothing: no step to undo, what can be redone kept
                        let before = (e.text(), e.selections().to_vec(), e.history.can_redo(), e.history.top());
                        assert!(!e.paste("", now), "round {round}, step {step}: an empty paste");
                        assert_eq!((e.text(), e.selections().to_vec(), e.history.can_redo(), e.history.top()), before, "round {round}, step {step}: an empty paste");
                    }
                    22 => {
                        // Typing at carets on several long lines (and a short one), at any byte:
                        // each long line's index counted again only around its edits, to past any
                        // long run or tab after them, and none of them measured
                        // (Lines longer than the view maps at once, so indexed)
                        let long: Vec<usize> = (0..lc).filter(|&l| e.lines()[l].len() > 10_000).collect();
                        // (Each line's carets near each other)
                        let mut at = Vec::new();
                        for &l in &long {
                            let near = rng.r(e.lines()[l].len());
                            for _ in 0..rng.r(3) + 1 {
                                at.push(Selection::caret(Pos::new(l, near + rng.r(1_500))));
                            }
                        }
                        at.extend((0..lc).find(|l| !long.contains(l)).map(|l| Selection::caret(Pos::new(l, 0))));
                        // (Each indexed, walking the line once: its clusters found a block at a
                        // time, each block read once or twice however long its clusters)
                        for &l in &long {
                            for c in [Count::Indexed, Count::Scanned] {
                                take_count(c);
                            }
                            e.column_at(Pos::new(l, e.lines()[l].len()));
                            let chars = e.lines()[l].chars().count();
                            if take_count(Count::Indexed) > 0 {
                                let read = take_count(Count::Scanned);
                                assert!(read <= 3 * chars + 2 * text::REACH, "round {round}, step {step}: {read} read indexing {chars} characters");
                            }
                        }
                        e.set_selections(at, None, false);
                        let typed = ["a", "é", "😀", "x\u{301}", "\u{5D0}", "\u{1F1FA}"][rng.r(6)];
                        // What each line's edits may count again: from its first caret to its
                        // last, or past the last tab or long run (before the edit or after it)
                        let far = |line: &str| line.rfind('\t').map_or(0, |t| t + 1).max(text::long_runs(line).last().map_or(0, |r| r.1));
                        let carets_on = |e: &CodeEditor, l: usize| e.selections().iter().filter(|s| s.head.line == l).map(|s| s.head.ch).collect::<Vec<_>>();
                        let before: Vec<(usize, usize, usize)> = long.iter().map(|&l| {
                            let c = carets_on(&e, l);
                            (c.first().copied().unwrap_or(0), c.last().copied().unwrap_or(0), far(&e.lines()[l]))
                        }).collect();
                        for c in [Count::Indexed, Count::Measured] {
                            take_count(c);
                        }
                        let widths = e.view.widths.is_some();
                        if e.type_text(typed, now) {
                            // (And from the mark before the first, to the mark after the last: a
                            // stride and a cluster, which in a run too long to read whole can be
                            // as long as the run)
                            let slack = 2 * super::super::view::INDEX_STRIDE + 2 * huge_runs.iter().map(String::len).max().unwrap_or(0);
                            let bound: usize = long.iter().zip(&before).map(|(&l, &(first, last, far_before))| {
                                let last = last + 16 * typed.len();
                                far_before.max(far(&e.lines()[l])).max(last) - first + slack
                            }).sum();
                            let counted = take_count(Count::Indexed);
                            assert!(counted <= bound, "round {round}, step {step}: {counted} bytes of {} long lines counted again, more than {bound}", long.len());
                            if widths {
                                assert!(take_count(Count::Measured) <= 2, "round {round}, step {step}: long lines measured");
                            }
                        }
                    }
                    _ => e.select_columns(rp(&mut rng), rp(&mut rng)),
                }
                let at = format!("round {round}, step {step}, op {op}");
                if rng.r(6) == 0 {
                    let before = e.text();
                    if e.undo() {
                        assert!(e.redo(), "{at}: an undo can be redone");
                        assert_eq!(e.text(), before, "{at}: redone, the text before the undo");
                        if rng.r(2) == 0 {
                            e.undo();
                        }
                    }
                } else if rng.r(12) == 0 {
                    e.redo();
                }
                let events = e.take_events();
                // Every caret change is said
                if (e.selections(), e.primary) != (&last_sels[..], last_primary) {
                    assert!(events.contains(&EditorEvent::Selection), "{at}: the carets moved, nothing said: {events:?}");
                }
                (last_sels, last_primary) = (e.selections().to_vec(), e.primary);
                // Every block folded or opened is said (an edit only moving them says it changed)
                let sizes = |f: &[FoldRange]| f.iter().map(|f| f.end - f.start).collect::<Vec<_>>();
                if sizes(e.folds()) != sizes(&last_folds) {
                    assert!(events.contains(&EditorEvent::Folds), "{at}: the folds went from {last_folds:?} to {:?}, nothing said: {events:?}", e.folds());
                }
                last_folds = e.folds().to_vec();
                for ev in events {
                    if let EditorEvent::Changed { first, last_old, last_new } = ev {
                        mirror.splice(first..=last_old, e.lines()[first..=last_new].iter().cloned());
                    }
                }
                assert_eq!(mirror, e.lines(), "{at}: the app's copy");
                let lc = e.line_count();
                for s in e.selections() {
                    for p in [s.head, s.anchor] {
                        let l = &e.lines()[p.line];
                        assert!(l.is_char_boundary(p.ch) && text::cluster_start(l, p.ch) == p.ch, "{at}: {p:?} inside a cluster of {l:?}");
                        // As the whole line has them, where nothing reaches back past what's read
                        if l.len() <= text::REACH && p.ch < l.len() {
                            let k = l[..p.ch].chars().count();
                            let chars: Vec<char> = l.chars().collect();
                            assert_eq!(crate::text::cluster_starts(&chars)[k], k, "{at}: {p:?} inside a cluster of {l:?}");
                        }
                    }
                }
                assert!(e.selections().windows(2).all(|w| w[0].to() <= w[1].from()), "{at}: selections in order, apart");
                for d in e.diagnostics() {
                    for p in [d.from, d.to] {
                        assert!(p.line < lc && e.lines()[p.line].is_char_boundary(p.ch), "{at}: diagnostic at {p:?}");
                    }
                    assert!(d.from <= d.to, "{at}");
                }
                assert!(e.diagnostics().windows(2).all(|w| w[0].from <= w[1].from), "{at}: diagnostics in order");
                for f in e.folds() {
                    assert!(f.start < f.end && f.end < lc, "{at}: {f:?} of {lc} lines");
                }
                assert!(e.folds().windows(2).all(|w| w[0].end < w[1].start), "{at}: folds apart");
                for f in e.server_folds.iter().flatten() {
                    assert!(f.start < f.end && f.end < lc, "{at}: a language server's {f:?} of {lc} lines");
                }
                if e.server_folds.is_none() {
                    let l = rng.r(lc);
                    assert_eq!(e.fold_end(l), super::super::fold::find_fold_end(e.lines(), l, e.tab()), "{at}: where line {l}'s block ends");
                }
                if round % 75 == 1
                    && let Err(why) = e.check_indexes()
                {
                    panic!("{at}: {why}");
                }
                // Drawn now and then, scrolled anywhere: then drawn again, nothing is read again
                if round % 75 == 1 && step % 20 == 0 {
                    if rng.r(2) == 0 {
                        e.view.scroll = crate::geom::vec2(rng.r(20_000) as f32 * char_w, rng.r(lc) as f32 * 20.0);
                    }
                    std::mem::swap(h.state_mut(), &mut e);
                    h.step();
                    for c in [Count::Indexed, Count::Measured, Count::Coloured] {
                        take_count(c);
                    }
                    h.step();
                    for c in [Count::Indexed, Count::Measured, Count::Coloured] {
                        assert_eq!(take_count(c), 0, "{at}: {c:?} again drawing the same");
                    }
                    std::mem::swap(h.state_mut(), &mut e);
                    // The caret's line, and the longest
                    let head = e.primary_selection().head.line;
                    let longest = (0..e.line_count()).max_by_key(|&l| e.lines()[l].len()).unwrap_or(0);
                    let scroll = e.view.scroll.x;
                    for line in [head, longest] {
                        if let Err(why) = e.check_line_view(&mut h.ctx().fonts, line, font, char_w, size, scroll) {
                            panic!("{at}: {why}");
                        }
                    }
                    e.take_events();
                }
            }
            // (Steps undone are done again first: redoing everything ends there)
            while e.redo() {}
            let last = e.text();
            while e.undo() {}
            assert_eq!(e.text(), orig, "round {round}: everything undone");
            while e.redo() {}
            assert_eq!(e.text(), last, "round {round}: everything redone");
        }
    }

    use super::super::{Count, take_count};

    #[test]
    fn moving_up_and_down_and_column_selections_on_long_lines_read_their_columns_near_the_place() {
        let line = "ab ".repeat(400_000);
        let len = line.len();
        let mut e = ed(&format!("{line}\n{line}"));
        carets(&mut e, &[(0, len)]);
        e.move_rows(1, false);
        assert_eq!(heads(&e), vec![(1, len)]);
        // With the lines' columns indexed, moves read only near the places
        take_count(Count::Scanned);
        e.move_rows(-1, false);
        e.move_rows(1, true);
        assert_eq!(e.primary_selection(), Selection { anchor: Pos::new(0, len), head: Pos::new(1, len), goal: Some(len), up: false });
        e.select_columns(Pos::new(0, len - 6), Pos::new(1, len - 3));
        let got: Vec<String> = e.selections().iter().map(|s| e.text_between(s.from(), s.to())).collect();
        assert_eq!(got, vec!["ab ", "ab "]);
        e.add_cursor_vertically(true);
        assert!(take_count(Count::Scanned) < 20_000, "near the places, not the lines from their starts");
    }

    #[test]
    fn an_edit_at_many_carets_replaces_the_lines_once_and_moves_each_diagnostic_once() {
        let mut e = ed(&"a\n".repeat(10_000));
        e.set_diagnostics((0..100).map(|l| super::super::Diagnostic { from: Pos::new(l * 100, 0), to: Pos::new(l * 100, 1), ..Default::default() }).collect());
        carets(&mut e, &[(0, 0)]);
        assert!(e.select_all_matches());
        assert_eq!(e.selections().len(), 10_000);
        take_count(Count::Splices);
        take_count(Count::DiagnosticMoves);
        assert!(e.new_line(0.0));
        assert_eq!(take_count(Count::Splices), 1);
        assert_eq!(take_count(Count::DiagnosticMoves), 200);
        assert_eq!(e.line_count(), 20_001);
        assert_eq!(e.diagnostics()[1].from, Pos::new(200, 0), "to the start of what replaced it");
        e.undo();
        assert_eq!(e.text(), "a\n".repeat(10_000));
        // Many on one long line
        let mut e = ed(&"ab".repeat(10_000));
        carets(&mut e, &[(0, 0)]);
        e.set_selections(vec![Selection::range(Pos::new(0, 0), Pos::new(0, 1))], None, false);
        assert!(e.select_all_matches());
        take_count(Count::Splices);
        e.type_text("xy", 0.0);
        assert_eq!(take_count(Count::Splices), 1);
        assert_eq!(e.text(), "xyb".repeat(10_000));
    }

    #[test]
    fn where_blocks_in_view_end_is_found_in_one_bounded_pass() {
        // Opening brackets with no partner, then long lines
        let text = "{\n".repeat(50) + &("x".repeat(1000) + "\n").repeat(5000);
        let mut e = ed(&text);
        let lines: Vec<usize> = (0..50).collect();
        take_count(Count::FoldBytes);
        assert!(e.fold_ends_of(&lines).iter().all(Option::is_none));
        assert!(take_count(Count::FoldBytes) < 4_100_000, "not each line reading on, nor every line after");
        // Blocks that end before an edit are known still after it
        let mut e = ed(&"fn a() {\n  x\n}\n".repeat(10_000));
        let lines: Vec<usize> = (0..60).collect();
        let ends = e.fold_ends_of(&lines);
        carets(&mut e, &[(29_000, 0)]);
        e.type_text("y", 0.0);
        take_count(Count::FoldBytes);
        assert_eq!(e.fold_ends_of(&lines), ends);
        assert_eq!(take_count(Count::FoldBytes), 0, "nothing read again");
        // Indentation is measured from the indent only, not the rest of the line
        let mut e = ed(&(0..200).map(|i| format!("{}x{}\n", " ".repeat(i % 20), "y".repeat(5000))).collect::<String>());
        take_count(Count::Scanned);
        let lines: Vec<usize> = (0..50).collect();
        assert_eq!(e.fold_ends_of(&lines)[1], Some(19));
        assert_eq!(take_count(Count::Scanned), 0);
    }

    #[test]
    fn folding_everything_or_at_carets_reads_the_text_once() {
        let text = "{\n".repeat(5000);
        let mut e = ed(&text);
        take_count(Count::FoldBytes);
        e.fold_all();
        assert!(e.folds().is_empty());
        assert!(take_count(Count::FoldBytes) <= 2 * text.len(), "every line looked at once");
        carets(&mut e, &[(4999, 0)]);
        e.fold_at_carets();
        assert!(take_count(Count::FoldBytes) <= 2 * text.len());
        // The same blocks as found one at a time
        let mut e = ed("a {\n  b {\n    c\n  }\n}\nd\n  e\nf");
        carets(&mut e, &[(2, 1), (6, 0)]);
        e.fold_at_carets();
        assert_eq!(e.folds(), &[FoldRange { start: 1, end: 2 }, FoldRange { start: 5, end: 6 }]);
        e.unfold_all();
        e.fold_all();
        assert_eq!(e.folds(), &[FoldRange { start: 0, end: 3 }, FoldRange { start: 5, end: 6 }]);
    }

    #[test]
    fn a_language_servers_ranges_are_looked_up_not_read_through() {
        let n = 50_000;
        let mut e = ed(&"x\n".repeat(n));
        e.set_fold_ranges(Some((0..n).map(|i| FoldRange { start: n - 1 - i, end: n - i }).collect()));
        take_count(Count::RangesRead);
        // (Each starts on the last line of the one before, so every other one is kept)
        let kept = super::super::fold::MOST_FOLDS;
        assert_eq!(e.fold_end(kept / 2), Some(kept / 2 + 1));
        assert!(take_count(Count::RangesRead) < 40);
        assert_eq!(e.fold_end(kept / 2 + 1), None);
        assert_eq!(e.fold_end(2 * kept + 10), None, "only the first ranges are kept");
        take_count(Count::RangesRead);
        e.fold_all();
        assert_eq!(e.folds().len(), kept);
        assert_eq!(take_count(Count::RangesRead), 0);
    }

    #[test]
    fn an_edit_while_folded_counts_folds_not_lines() {
        let mut e = ed(&format!("{}f {{\n  x\n}}", "y\n".repeat(200_000)));
        assert!(e.fold(200_000));
        carets(&mut e, &[(5, 0)]);
        take_count(Count::FoldRows);
        e.new_line(0.0);
        assert!(take_count(Count::FoldRows) <= 1, "the block after moved: one block counted");
        assert_eq!((e.row_count(), e.folds(), e.line_count()), (200_003, &[FoldRange { start: 200_001, end: 200_002 }][..], 200_004));
        assert!(e.is_hidden(200_002) && !e.is_hidden(200_001));
        assert_eq!((e.folds.line_of_row(200_002), e.folds.row_of_line(200_003)), (200_003, 200_002));
    }

    #[test]
    fn ctrl_d_checks_each_match_against_many_selections_by_halving() {
        let n = 2_000;
        let mut e = ed(&"ab\n".repeat(n));
        e.select_columns(Pos::new(0, 0), Pos::new(n - 1, 1));
        assert_eq!(e.selections().len(), n);
        take_count(Count::MatchChecks);
        assert!(!e.add_next_match(), "every match is selected already");
        assert_eq!(e.selections().len(), n);
        assert!(take_count(Count::MatchChecks) < 20 * n, "not every selection for every match");
        // The next free one after the primary, then wrapping round to the start
        let mut e = ed("ab ab ab ab");
        e.set_selections(vec![Selection::range(Pos::new(0, 3), Pos::new(0, 5)), Selection::range(Pos::new(0, 9), Pos::new(0, 11))], Some(0), false);
        assert!(e.add_next_match());
        assert!(e.add_next_match());
        let got: Vec<usize> = e.selections().iter().map(|s| s.from().ch).collect();
        assert_eq!(got, vec![0, 3, 6, 9]);
    }

    #[test]
    fn a_closing_bracket_steps_over_the_marks_on_the_one_after_it() {
        let mut e = ed("f()\u{301}");
        carets(&mut e, &[(0, 2)]);
        e.type_text(")", 0.0);
        assert_eq!((e.text().as_str(), heads(&e)), ("f()\u{301}", vec![(0, 5)]));
    }

    #[test]
    fn a_block_waiting_on_a_long_line_reads_only_its_bytes_of_it_each_edit() {
        let big = "a".repeat(5_000_000);
        let mut e = ed(&format!("f {{\n{big}\n}}"));
        let most = super::super::fold::FOLD_BYTES + 16;
        take_count(Count::FoldBytes);
        assert_eq!(e.fold_end(0), None, "given up partway along the long line");
        assert!(take_count(Count::FoldBytes) <= most);
        carets(&mut e, &[(0, 0)]);
        e.type_text("x", 0.0);
        assert_eq!(e.fold_end(0), None);
        assert!(take_count(Count::FoldBytes) <= most, "an edit above reads it again only as far");
        // Lines of millions of spaces at their start or end read only so many of them
        let spaces = " ".repeat(3_000_000);
        let mut e = ed(&format!("{spaces}x\ny{spaces}\nz"));
        take_count(Count::FoldBytes);
        e.fold_ends_of(&[0, 1]);
        assert!(take_count(Count::FoldBytes) < 100_000);
    }

    #[test]
    fn selections_set_inside_a_cluster_go_to_its_start() {
        let mut e = ed("ae\u{301}b\n  \u{301}x");
        e.set_selections(vec![Selection::caret(Pos::new(0, 2)), Selection::range(Pos::new(1, 2), Pos::new(1, 5))], None, false);
        assert_eq!(heads(&e), vec![(0, 1), (1, 5)]);
        assert_eq!(e.selections()[1].anchor, Pos::new(1, 1), "the space and the mark on it are one cluster");
        // Home goes to the indent, which ends inside that cluster: before it
        carets(&mut e, &[(1, 6)]);
        e.move_carets(false, Unit::Line, false);
        assert_eq!(heads(&e), vec![(1, 1)]);
    }

    #[test]
    fn carets_in_many_folded_blocks_open_them_mapping_the_rows_once() {
        let n = 2_000;
        let mut e = ed(&"f {\n  x\n}\n".repeat(n));
        e.fold_all();
        assert_eq!(e.folds().len(), n);
        take_count(Count::FoldRows);
        // Ctrl+Shift+L puts a caret in every block
        e.set_selections(vec![Selection::range(Pos::new(1, 2), Pos::new(1, 3))], None, false);
        assert!(e.select_all_matches());
        assert!(e.folds().is_empty());
        assert!(take_count(Count::FoldRows) <= 2 * n, "not a mapping for each block opened");
        e.fold_all();
        carets(&mut e, &(0..n).map(|i| (i * 3, 0)).collect::<Vec<_>>());
        take_count(Count::FoldRows);
        e.unfold_at_carets();
        assert!(e.folds().is_empty());
        assert!(take_count(Count::FoldRows) <= 2 * n);
    }

    #[test]
    fn as_many_blocks_as_can_be_kept_fold() {
        let most = super::super::fold::MOST_FOLDS;
        let mut e = ed(&"f {\n  x\n}\n".repeat(most + 100));
        e.fold_all();
        assert_eq!(e.folds().len(), most, "the first ones");
        assert!(!e.fold(3 * (most + 50)), "no more fold");
        assert!(!e.is_hidden(3 * (most + 50) + 1));
        assert!(e.fold(3) || e.is_hidden(4), "those folded already stay");
    }

    #[test]
    fn diagnostics_are_kept_inside_the_text_in_order_and_the_most_serious_first() {
        use super::super::{Diagnostic, MOST_DIAGNOSTICS, Severity};
        let mut e = ed("let x = 1;\nlet é = 2;");
        e.set_diagnostics(vec![
            Diagnostic { from: Pos::new(1, 5), to: Pos::new(9, usize::MAX), ..Default::default() },
            Diagnostic { from: Pos::new(0, 9), to: Pos::new(0, 4), ..Default::default() },
        ]);
        let got: Vec<(Pos, Pos)> = e.diagnostics().iter().map(|d| (d.from, d.to)).collect();
        assert_eq!(got, vec![(Pos::new(0, 4), Pos::new(0, 9)), (Pos::new(1, 4), Pos::new(1, 11))], "clipped, onto characters, and in order");
        // Edits after places far past a line's end move them safely
        carets(&mut e, &[(1, 11)]);
        e.type_text("!", 0.0);
        assert_eq!(e.diagnostics()[1].to, Pos::new(1, 12));
        assert_eq!(e.diagnostics_at(Pos::new(0, 5)).len(), 1);
        // Too many: the errors are kept over the hints
        let mut e = ed(&"x\n".repeat(100));
        let list = (0..MOST_DIAGNOSTICS + 500).map(|i| Diagnostic { from: Pos::new(i % 100, 0), to: Pos::new(i % 100, 1), severity: if i < 500 { Severity::Error } else { Severity::Hint }, ..Default::default() }).collect();
        e.set_diagnostics(list);
        assert_eq!(e.diagnostics().len(), MOST_DIAGNOSTICS);
        assert_eq!(e.diagnostics().iter().filter(|d| d.severity == Severity::Error).count(), 500);
        assert!(e.diagnostics().windows(2).all(|w| w[0].from <= w[1].from));
    }

    #[test]
    fn an_edit_drops_highlighting_after_it_reading_only_what_it_drops() {
        let mut e = ed(&"x\n".repeat(20_000));
        for l in 0..20_000 {
            e.runs.insert(l, super::super::view::Runs::new(super::super::TokenUnits::Utf16));
        }
        take_count(Count::CacheVisits);
        carets(&mut e, &[(19_990, 0)]);
        e.type_text("y", 0.0);
        assert!(take_count(Count::CacheVisits) <= 20);
        assert_eq!(e.runs.len(), 19_990);
    }

    #[test]
    fn many_language_server_places_on_a_long_line_read_it_once() {
        let line = "é😀a".repeat(5_000);
        let e = ed(&format!("{line}\nb"));
        let us: Vec<(usize, usize)> = (0..2_000).rev().map(|i| (0, i * 10)).chain([(1, 1), (7, 0)]).collect();
        take_count(Count::Utf16Steps);
        let got = e.positions_from_utf16(&us);
        assert!(take_count(Count::Utf16Steps) < 2 * 20_000, "the line once, not once a place");
        for (&(l, u), p) in us.iter().zip(&got) {
            assert_eq!(*p, e.pos_from_utf16(l, u));
        }
        take_count(Count::Utf16Steps);
        let back = e.utf16_of_positions(&got);
        assert!(take_count(Count::Utf16Steps) < 2 * 20_000);
        for (p, u) in got.iter().zip(back) {
            assert_eq!(u, e.utf16_of(*p));
        }
    }

    /// A language server's fold ranges far past the text are dropped or end at its last line,
    /// so an edit moving them never overflows.
    #[test]
    fn server_fold_ranges_far_past_the_text_are_kept_in_it() {
        let big = isize::MAX as usize;
        let mut e = ed("a\nb\nc");
        e.set_fold_ranges(Some(vec![FoldRange { start: 0, end: usize::MAX }, FoldRange { start: big - 1, end: big }, FoldRange { start: 1 << 63, end: usize::MAX }]));
        assert_eq!(e.server_folds, Some(vec![FoldRange { start: 0, end: 2 }]));
        carets(&mut e, &[(0, 1)]);
        e.type_text("\n", 0.0);
        assert_eq!(e.text(), "a\n\nb\nc");
        // A line deleted before them
        let mut e = ed("a\nb\nc\nd");
        e.set_fold_ranges(Some(vec![FoldRange { start: 2, end: 3 }, FoldRange { start: 1 << 63, end: usize::MAX }]));
        e.apply_edit(vec![Change::new(Pos::new(0, 1), Pos::new(1, 1), "")], vec![], 0.0);
        assert_eq!(e.server_folds, Some(vec![FoldRange { start: 1, end: 2 }]));
        assert_eq!(e.fold_end(1), Some(2));
    }

    /// Moving the ranges never wraps: one that would move before the first line is dropped.
    #[test]
    fn server_fold_ranges_moved_out_of_range_are_dropped() {
        let mut e = ed("a\nb\nc");
        e.server_folds = Some(vec![FoldRange { start: isize::MAX as usize, end: usize::MAX }]);
        carets(&mut e, &[(0, 1)]);
        e.type_text("\n", 0.0);
        assert_eq!(e.server_folds, Some(vec![]));
    }

    /// Home goes to the indent's end and then the line's start, also when the indent's last space
    /// carries a mark.
    #[test]
    fn home_reaches_the_line_start_past_a_space_with_a_mark() {
        let mut e = ed("  \u{301}x");
        carets(&mut e, &[(0, 4)]);
        e.move_carets(false, Unit::Line, false);
        assert_eq!(heads(&e), vec![(0, 1)]);
        e.move_carets(false, Unit::Line, false);
        assert_eq!(heads(&e), vec![(0, 0)]);
        e.move_carets(false, Unit::Line, false);
        assert_eq!(heads(&e), vec![(0, 1)]);
    }

    /// Folding moves carets hidden by the block, and says so.
    #[test]
    fn folding_over_carets_tells_of_the_selection() {
        let mut e = ed("a {\n  b\n}\nc\nd {\n  e\n}");
        carets(&mut e, &[(1, 1)]);
        e.take_events();
        assert!(e.fold(0));
        assert_eq!(heads(&e), vec![(0, 3)]);
        assert_eq!(e.take_events(), vec![EditorEvent::Selection, EditorEvent::Folds]);
        // Folding where no caret is: the carets stay, nothing said of them
        assert!(e.fold(4));
        assert_eq!(e.take_events(), vec![EditorEvent::Folds]);
        e.unfold_all();
        carets(&mut e, &[(1, 1), (5, 1)]);
        e.take_events();
        e.fold_all();
        assert_eq!(heads(&e), vec![(0, 3), (4, 3)]);
        assert_eq!(e.take_events(), vec![EditorEvent::Selection, EditorEvent::Folds]);
        e.unfold_all();
        carets(&mut e, &[(5, 2)]);
        e.take_events();
        e.fold_at_carets();
        assert_eq!(heads(&e), vec![(4, 3)]);
        assert_eq!(e.take_events(), vec![EditorEvent::Selection, EditorEvent::Folds]);
    }

    /// An edit inside a folded block opens it and says so: made, typed, undone and redone.
    #[test]
    fn an_edit_opening_a_folded_block_tells_of_the_folds() {
        let folded = || {
            let mut e = ed("a {\n  b\n}\nc");
            carets(&mut e, &[(3, 0)]);
            assert!(e.fold(0));
            e.take_events();
            e
        };
        let mut e = folded();
        e.apply_edit(vec![Change::new(Pos::new(1, 2), Pos::new(1, 3), "q")], vec![Selection::caret(Pos::new(3, 0))], 0.0);
        assert!(e.folds().is_empty());
        assert_eq!(e.take_events(), vec![EditorEvent::Folds, EditorEvent::Changed { first: 1, last_old: 1, last_new: 1 }]);
        // An edit after it moves it, opening none
        let mut e = folded();
        e.apply_edit(vec![Change::new(Pos::new(3, 0), Pos::new(3, 0), "x")], vec![Selection::caret(Pos::new(3, 1))], 0.0);
        assert_eq!(e.folds().len(), 1);
        assert!(!e.take_events().contains(&EditorEvent::Folds));
        // Typing at a caret on its first line's end, then undoing and redoing over it
        let mut e = folded();
        carets(&mut e, &[(0, 3)]);
        e.type_text("\n", 0.0);
        assert!(e.folds().is_empty());
        assert!(e.take_events().contains(&EditorEvent::Folds));
        assert!(e.undo());
        assert!(e.fold(0));
        e.take_events();
        assert!(e.redo());
        assert!(e.folds().is_empty());
        assert!(e.take_events().contains(&EditorEvent::Folds), "redone");
    }

    /// Where blocks by indentation end is found again for a new tab width.
    #[test]
    fn where_blocks_end_follows_the_tab_width() {
        let mut e = ed("\tif x:\n        y\nz");
        assert_eq!(e.fold_end(0), Some(1), "a tab of 4 is less indented than 8 spaces");
        e.tab_width = 8;
        assert_eq!(e.fold_end(0), None, "a tab of 8 is as indented");
        e.tab_width = 4;
        assert_eq!(e.fold_end(0), Some(1));
    }

    /// An edit given no selections leaves those there on their text, moved by it, the primary
    /// one still primary, and redo puts them back there (2026-12-03: they went to the start).
    #[test]
    fn an_edit_given_no_selections_keeps_them_on_their_text() {
        let mut e = ed("abc\ndef");
        e.set_selections(vec![Selection::caret(Pos::new(1, 2)), Selection::range(Pos::new(0, 1), Pos::new(0, 3))], Some(0), false);
        let state = |e: &CodeEditor| (e.selections().to_vec(), e.primary_selection());
        assert!(e.apply_edit(vec![Change::insert(Pos::new(0, 0), "xy"), Change::new(Pos::new(1, 0), Pos::new(1, 1), "")], vec![], 0.0));
        assert_eq!(e.text(), "xyabc\nef");
        let moved = (vec![Selection::range(Pos::new(0, 3), Pos::new(0, 5)), Selection::caret(Pos::new(1, 1))], Selection::caret(Pos::new(1, 1)));
        assert_eq!(state(&e), moved);
        e.undo();
        assert_eq!(e.text(), "abc\ndef");
        e.redo();
        assert_eq!(state(&e), moved, "redo puts them where the edit left them");
        // A caret inside a deletion goes to where it was
        let mut e = ed("abcdef");
        carets(&mut e, &[(0, 3)]);
        e.apply_edit(vec![Change::new(Pos::new(0, 1), Pos::new(0, 5), "")], vec![], 0.0);
        assert_eq!(heads(&e), vec![(0, 1)]);
    }

    /// A caret an edit moves into the text is said to move, also when the edit's selections
    /// are where it went.
    #[test]
    fn a_caret_moved_by_an_edit_tells_of_the_selection() {
        let mut e = ed("ab");
        carets(&mut e, &[(0, 2)]);
        e.take_events();
        e.apply_edit(vec![Change::new(Pos::new(0, 1), Pos::new(0, 2), "")], vec![Selection::caret(Pos::new(0, 1))], 0.0);
        assert_eq!(heads(&e), vec![(0, 1)]);
        let ev = e.take_events();
        assert!(ev.contains(&EditorEvent::Selection), "{ev:?}");
        assert_eq!(ev.iter().filter(|v| **v == EditorEvent::Selection).count(), 1, "said once: {ev:?}");
    }

    /// A tab width far too large (an app's, from a file) counts as `MOST_TAB_WIDTH`.
    #[test]
    fn a_huge_tab_width_is_held_to_the_most() {
        let mut e = ed("\t\tx\nabc");
        e.tab_width = usize::MAX;
        assert_eq!(e.tab(), super::super::MOST_TAB_WIDTH);
        carets(&mut e, &[(0, 3)]);
        e.move_rows(1, false);
        assert_eq!(heads(&e), vec![(1, 3)]);
        e.tab_width = 8;
        assert_eq!(e.tab(), 8);
    }

    /// Typing near the start of a long line indexed counts its columns again only across the
    /// edit, not to the line's end.
    #[test]
    fn typing_at_a_long_lines_start_counts_little_again() {
        let mut e = ed(&"a".repeat(5_000_000));
        carets(&mut e, &[(0, 20_000)]);
        // (Builds the line's column index: the caret is past `MOST_DRAWN`)
        e.move_rows(0, false);
        carets(&mut e, &[(0, 0)]);
        take_count(Count::Indexed);
        e.type_text("x", 0.0);
        e.type_text("\t", 0.1);
        e.delete(false, Unit::Char, 0.2);
        e.type_text("yz", 0.3);
        assert!(take_count(Count::Indexed) < 4 * super::super::view::INDEX_STRIDE);
        assert_eq!(e.column_at(Pos::new(0, 4_000_000)), 4_000_000);
        e.check_indexes().unwrap();
        // A tab before text with tabs: the columns after move by less than a tab, so counted
        let mut e = ed(&format!("{}\t{}", "a".repeat(3_000_000), "b".repeat(3_000_000)));
        carets(&mut e, &[(0, 3_000_010)]);
        e.move_rows(0, false);
        carets(&mut e, &[(0, 0)]);
        e.type_text("x", 0.0);
        e.check_indexes().unwrap();
        assert_eq!(e.column_at(Pos::new(0, 3_000_002)), 3_000_004);
        e.type_text("yzw", 1.0);
        e.check_indexes().unwrap();
        assert_eq!(e.column_at(Pos::new(0, 3_000_005)), 3_000_008);
    }

    /// A long line's column index after an edit moves a run of marks too long to read whole by
    /// bytes that aren't a whole block: where its clusters split moves, so the index is counted
    /// again across it, and its columns are those counted afresh.
    #[test]
    fn an_edit_before_a_run_of_marks_too_long_to_read_whole_counts_its_columns_again_across_it() {
        let line = "a".repeat(20_000) + &"\u{301}".repeat(5_104) + &"b".repeat(30_000);
        let mut e = ed(&line);
        carets(&mut e, &[(0, line.len())]);
        e.move_rows(0, false);
        let run_end = 20_000 + 2 * 5_104;
        for (step, typed) in ["xy", "z", "\t", "é", "abc"].iter().enumerate() {
            carets(&mut e, &[(0, step)]);
            take_count(Count::Indexed);
            e.type_text(typed, step as f64 * 10.0);
            // (Counted from the edit to past the run, not the whole line)
            assert!(take_count(Count::Indexed) < run_end + 3 * super::super::view::INDEX_STRIDE, "{typed:?}");
            e.check_indexes().unwrap_or_else(|why| panic!("{typed:?}: {why}"));
            let l = e.lines()[0].clone();
            carets(&mut e, &[(0, l.len())]);
            e.move_rows(0, false);
            assert_eq!(e.primary_selection().goal, Some(text::column_of(&l, l.len(), 4)), "{typed:?}: the line's columns");
            for b in [20_100, 25_000, 30_300, 40_000] {
                let b = text::cluster_start(&l, b);
                assert_eq!(e.column_at(Pos::new(0, b)), text::column_of(&l, b, 4), "{typed:?}: byte {b}");
            }
        }
        // Typed after the run: the index joins its old marks at once
        carets(&mut e, &[(0, 40_000)]);
        take_count(Count::Indexed);
        e.type_text("q", 100.0);
        assert!(take_count(Count::Indexed) < 3 * super::super::view::INDEX_STRIDE);
        e.check_indexes().unwrap();
        // A run of flags too short to be long, made long by flags put in at its start: none of
        // the old marks in it (pairs as they were) is joined, as blocks read past where none is
        // sure pair the rest differently
        let line = "a".repeat(20_002) + &"\u{1F1FA}".repeat(1_020) + &"b".repeat(30_000);
        let mut e = ed(&line);
        carets(&mut e, &[(0, line.len())]);
        e.move_rows(0, false);
        carets(&mut e, &[(0, 20_002)]);
        e.type_text(&"\u{1F1FA}".repeat(160), 0.0);
        // (Then letters at the start, moving the run that's long now to where a block read
        // without a sure start pairs its flags differently)
        for typed in ["", "ab"] {
            carets(&mut e, &[(0, 0)]);
            e.type_text(typed, 10.0);
            e.check_indexes().unwrap();
            let l = e.lines()[0].clone();
            carets(&mut e, &[(0, l.len())]);
            e.move_rows(0, false);
            assert_eq!(e.primary_selection().goal, Some(text::column_of(&l, l.len(), 4)), "{typed:?}");
        }
    }

    /// Where a block ends doesn't change once the lines around it are drawn (their ends found
    /// together).
    #[test]
    fn a_blocks_end_is_the_same_after_drawing() {
        let long = format!("  {}", "y".repeat(1_000_000));
        let text = format!("(\nx\n{long}\n{long}\n{long}\n{long}\nz");
        let mut e = ed(&text);
        assert_eq!(e.fold_end(1), Some(5));
        let mut e = ed(&text);
        e.fold_ends_of(&[0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(e.fold_end(1), Some(5));
    }

    /// A block whose first line is hidden isn't folded, and the blocks inside it stay folded.
    #[test]
    fn folding_a_block_starting_on_a_hidden_line_changes_nothing() {
        let mut e = ed("a (\n  b) {\n  c [\n    d\n  e]\n  f\n}");
        assert!(e.fold(2) && e.fold(0));
        assert_eq!(e.folds(), &[FoldRange { start: 0, end: 1 }, FoldRange { start: 2, end: 4 }]);
        e.take_events();
        assert!(!e.fold(1));
        assert_eq!(e.folds(), &[FoldRange { start: 0, end: 1 }, FoldRange { start: 2, end: 4 }]);
        assert!(e.is_hidden(3));
        assert!(e.take_events().is_empty());
    }

    /// Enter at many carets in a run of spaces adds about a byte a caret, not the spaces before
    /// each caret again; carets on a line with text keep its indent.
    #[test]
    fn enter_at_many_carets_on_a_line_copies_its_indent_only_where_text_follows() {
        let n = 2_000;
        let mut e = ed(&format!("{}\nx", " ".repeat(n)));
        e.set_selections(vec![Selection::range(Pos::new(0, 0), Pos::new(0, 2))], None, false);
        assert!(e.select_all_matches());
        assert_eq!(e.selections().len(), n / 2);
        let before = e.text().len();
        assert!(e.new_line(0.0));
        assert_eq!(e.line_count(), n / 2 + 2);
        assert!(e.text().len() <= before + n / 2, "{} bytes from {before}", e.text().len());
        // Text between carets: each new line keeps the indent, and one more after a bracket
        let mut e = ed("    a, f(b, c");
        carets(&mut e, &[(0, 6), (0, 9), (0, 11)]);
        e.new_line(0.0);
        assert_eq!(e.text(), "    a,\n     f(\n        b,\n     c");
        // Carets in the indent: the first keeps what is before it, the next nothing more where
        // only spaces land after it, and the indent where text does
        let mut e = ed("        x");
        carets(&mut e, &[(0, 2), (0, 4), (0, 6)]);
        e.new_line(0.0);
        assert_eq!(e.text(), "  \n    \n  \n    x");
    }

    /// Enter at a caret after another on its line, with only spaces between them, keeps the
    /// indent of the text that lands after it, as Enter there alone does.
    #[test]
    fn enter_at_a_later_caret_keeps_the_indent_for_the_text_after_it() {
        let enter = |text: &str, sels: Vec<Selection>| {
            let mut e = ed(text);
            e.set_selections(sels, None, false);
            assert!(e.new_line(0.0));
            e.text()
        };
        let c = |l: usize, ch: usize| Selection::caret(Pos::new(l, ch));
        assert_eq!(enter("    a  b", vec![c(0, 5), c(0, 6)]), "    a\n     \n     b");
        assert_eq!(enter("    a  b", vec![c(0, 6)]), "    a \n     b");
        assert_eq!(enter("    f(  x", vec![c(0, 6), c(0, 7)]), "    f(\n         \n     x");
        assert_eq!(enter("  a{\n      b c", vec![Selection::range(Pos::new(0, 3), Pos::new(1, 7)), c(1, 8)]), "  a\n   \n  c");
        // (A caret with text before it and nothing after keeps the indent too)
        assert_eq!(enter("  a b", vec![c(0, 3), c(0, 5)]), "  a\n   b\n  ");
    }

    /// One key press can't put in more than `MOST_INSERTED` bytes by copying text at many
    /// carets or lines: the command is refused, changing nothing. Text given once (a paste of a
    /// line at each caret) isn't copied, so isn't limited.
    #[test]
    fn copying_text_at_many_carets_past_the_most_inserted_is_refused() {
        // 20,000 spaces then 1,000 `ab`: an indent of 20,000 copied at 1,000 carets is 20 MB
        let (n, k) = (20_000, 1_000);
        let text = format!("{}{}", " ".repeat(n), "ab".repeat(k));
        let at_each_a = || {
            let mut e = ed(&text);
            e.set_selections(vec![Selection::range(Pos::new(0, n), Pos::new(0, n + 1))], None, false);
            assert!(e.select_all_matches());
            assert_eq!(e.selections().len(), k);
            e.take_events();
            e
        };
        let unchanged = |e: &mut CodeEditor| {
            assert_eq!(e.text(), text);
            assert!(!e.take_events().iter().any(|ev| matches!(ev, EditorEvent::Changed { .. })));
            assert!(!e.undo());
        };
        let mut e = at_each_a();
        assert!(!e.new_line(0.0));
        unchanged(&mut e);
        let long = "x".repeat(n);
        let mut e = at_each_a();
        assert!(!e.type_text(&long, 0.0));
        unchanged(&mut e);
        let mut e = at_each_a();
        assert!(!e.paste(&long, 0.0));
        unchanged(&mut e);
        // (Indenting with only carets puts an indent at each)
        let mut e = at_each_a();
        let at: Vec<Selection> = e.selections().iter().map(|s| Selection::caret(s.head)).collect();
        e.set_selections(at, None, false);
        e.take_events();
        e.set_indent_unit(&long);
        assert!(!e.indent(false, 0.0));
        unchanged(&mut e);
        // A line of the paste at each caret puts in no more than it was given
        let mut e = at_each_a();
        let lines = vec![long.as_str(); k].join("\n");
        assert!(e.paste(&lines, 0.0));
        assert_eq!(e.text().len(), text.len() + k * (n - 1));
        // Whole lines copied, at each caret's line; and indenting each line
        let many = vec!["y"; k].join("\n");
        let mut e = ed(&format!("{long}\n{many}"));
        let copied = e.copy();
        carets(&mut e, &(1..=k).map(|l| (l, 0)).collect::<Vec<_>>());
        e.take_events();
        assert!(!e.paste(&copied, 0.0));
        assert_eq!(e.text(), format!("{long}\n{many}"));
        e.set_indent_unit(&long);
        e.select_all();
        assert!(!e.indent(false, 0.0));
        assert_eq!(e.text(), format!("{long}\n{many}"));
        // Within it, the same commands are made
        let mut e = ed(&many);
        e.set_indent_unit("    ");
        e.select_all();
        assert!(e.indent(false, 0.0));
        let mut e = ed("ab ab");
        e.set_selections(vec![Selection::range(Pos::new(0, 0), Pos::new(0, 1))], None, false);
        assert!(e.select_all_matches());
        assert!(e.type_text(&long, 0.0) && e.undo());
        assert!(e.paste(&long, 0.0));
    }

    /// Fold at the carets folds as `fold` does: it never opens a block folded, whether to stay
    /// within the most folds or for a range crossing it, and tells the app nothing when nothing
    /// folds.
    #[test]
    fn folding_at_carets_never_opens_a_fold_nor_tells_of_none() {
        let fr = |start, end| FoldRange { start, end };
        let text = (0..12).map(|i| format!("l{i}")).collect::<Vec<_>>().join("\n");
        // A block starting on its last line (a crossing range given before the fix): its first
        // line is folded already, so nothing folds
        let mut e = ed(&text);
        e.set_fold_ranges(Some(vec![fr(4, 6)]));
        assert!(e.fold(4));
        e.set_fold_ranges(Some(vec![fr(3, 4)]));
        carets(&mut e, &[(4, 0)]);
        e.take_events();
        e.fold_at_carets();
        assert_eq!(e.folds(), &[fr(4, 6)]);
        assert!(e.is_hidden(5));
        assert!(e.take_events().is_empty());
        // A block crossing one folded isn't folded, and a caret in a block starting on a hidden
        // line folds nothing and says nothing
        let mut e = ed(&text);
        e.set_fold_ranges(Some(vec![fr(4, 9)]));
        assert!(e.fold(4));
        e.set_fold_ranges(Some(vec![fr(3, 7)]));
        carets(&mut e, &[(3, 0)]);
        e.take_events();
        e.fold_at_carets();
        assert_eq!(e.folds(), &[fr(4, 9)]);
        assert!(e.take_events().is_empty());
        let mut e = ed(&text);
        e.set_fold_ranges(Some(vec![fr(1, 3)]));
        assert!(e.fold(1));
        e.set_fold_ranges(Some(vec![fr(2, 6)]));
        carets(&mut e, &[(5, 0)]);
        e.take_events();
        e.fold_at_carets();
        assert_eq!(e.folds(), &[fr(1, 3)]);
        assert!(e.take_events().is_empty());
        // With the most folded, no fold is dropped to make room
        let most = super::super::fold::MOST_FOLDS;
        let text = "x{\ny\n}\n".repeat(most + 1);
        let mut e = ed(&text);
        let blocks: Vec<FoldRange> = (1..=most).map(|i| fr(3 * i, 3 * i + 1)).collect();
        for b in &blocks {
            assert!(e.fold(b.start));
        }
        carets(&mut e, &[(1, 0)]);
        e.take_events();
        e.fold_at_carets();
        assert_eq!(e.folds(), &blocks[..]);
        assert!(e.take_events().is_empty());
        // (The blocks folded inside one make room for it)
        let mut e = ed(&format!("a{{\n{text}}}"));
        for i in 0..most {
            assert!(e.fold(1 + 3 * i));
        }
        carets(&mut e, &[(0, 0)]);
        e.fold_at_carets();
        assert_eq!(e.folds(), &[fr(0, 3 * (most + 1))]);
    }

    /// Down past the last row goes to the end of the last line shown, never into a block folded
    /// at the end of the text.
    #[test]
    fn moving_down_past_the_last_row_keeps_a_fold_at_the_end_folded() {
        let mut e = ed("a\nif x:\n    y\n    z");
        assert!(e.fold(1));
        carets(&mut e, &[(1, 2)]);
        e.take_events();
        e.move_rows(1, false);
        assert_eq!(heads(&e), vec![(1, 5)]);
        assert_eq!(e.folds(), &[FoldRange { start: 1, end: 3 }]);
        assert!(!e.take_events().contains(&EditorEvent::Folds));
        carets(&mut e, &[(0, 0)]);
        e.move_rows(isize::MAX, true);
        assert_eq!(heads(&e), vec![(1, 5)]);
        assert_eq!(e.folds(), &[FoldRange { start: 1, end: 3 }]);
    }

    /// Moving by any number of rows, however large, ends on the first or last line.
    #[test]
    fn moving_by_the_most_rows_either_way_ends_at_the_texts_ends() {
        let mut e = ed("ab\ncd\nef");
        carets(&mut e, &[(1, 1)]);
        e.move_rows(isize::MAX, false);
        assert_eq!(heads(&e), vec![(2, 2)]);
        e.move_rows(isize::MIN, false);
        assert_eq!(heads(&e), vec![(0, 0)]);
        e.move_rows(isize::MAX, true);
        assert_eq!(heads(&e), vec![(2, 2)]);
        assert_eq!(e.selections()[0].anchor, Pos::new(0, 0));
    }
}
