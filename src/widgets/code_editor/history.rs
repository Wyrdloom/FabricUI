//! Undo and redo: each step is a list of edits, each with the changes that undo it, and the
//! selections before and after. Typing of one kind soon after the last step, at the carets it
//! left, joins that step, so a word typed at many carets is undone at once.

use super::text::{Change, Pos, Selection};

/// Typing within this many seconds of the last step, at the carets it left, joins it.
pub const GROUP_SECONDS: f64 = 0.6;
/// The most steps kept.
const LIMIT: usize = 500;
/// The most bytes the steps kept to undo may hold (their changes' text, the changes and the
/// selections): past it the oldest are dropped, keeping the last step whatever its size, so a
/// few whole-file pastes of a large file don't keep many times its size.
const BYTES: usize = 128 << 20;
/// A step past this many edits or bytes takes no more: typing on starts a new one, so a held
/// key at many carets never grows one step without bound (the last step is always kept).
const JOIN_EDITS: usize = 256;
const JOIN_BYTES: usize = BYTES / 8;

/// What kind of edit a step is, for joining: only edits of the same kind join.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Group {
    /// Never joins (a paste, a cut, an indent).
    None,
    Type,
    Space,
    Delete,
    DeleteBack,
    Newline,
}

/// One edit: the changes made, and those that undo them.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub changes: Vec<Change>,
    pub inverse: Vec<Change>,
}

/// One step for undo.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub edits: Vec<Edit>,
    pub before: Vec<Selection>,
    pub after: Vec<Selection>,
    /// Which of `before` and of `after` is the primary selection, so undo and redo put it back.
    pub before_primary: usize,
    pub after_primary: usize,
    group: Group,
    at: f64,
    /// Nothing more joins it (it was saved).
    sealed: bool,
    /// The bytes it holds, as `BYTES` counts them: kept as edits join, never counted again.
    size: usize,
    /// Tells steps apart, for knowing whether the text is as saved.
    pub id: u64,
}

/// The bytes `edit` holds, as `BYTES` counts them.
fn edit_bytes(edit: &Edit) -> usize {
    super::count(super::Count::HistoryChanges, edit.changes.len() + edit.inverse.len());
    // (What the lists and texts hold room for, not only what they use: room left over is held too)
    std::mem::size_of::<Edit>()
        + (edit.changes.capacity() + edit.inverse.capacity()) * std::mem::size_of::<Change>()
        + edit.changes.iter().chain(&edit.inverse).map(|c| c.text.capacity()).sum::<usize>()
}

fn selections_bytes(list: &[Selection]) -> usize {
    std::mem::size_of_val(list)
}

impl Step {
    /// The bytes it holds, counted again from every edit (to check `size`).
    #[cfg(test)]
    fn bytes(&self) -> usize {
        self.edits.iter().map(edit_bytes).sum::<usize>() + selections_bytes(&self.before) + selections_bytes(&self.after)
    }
}

#[derive(Clone, Debug, Default)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    next_id: u64,
    /// The step done before the oldest kept (0: none, the text as loaded): what `top` is once
    /// every kept step is undone, so dropping old steps never makes changed text read as saved.
    base: u64,
    /// The bytes the steps to undo hold (`Step::bytes`).
    bytes: usize,
}

fn heads(list: &[Selection]) -> Vec<Pos> {
    list.iter().map(|s| s.head).collect()
}

impl History {
    /// Records `edit`, made at time `now` with the selections `before` it and `after`, each with
    /// the index of its primary selection.
    pub fn record(&mut self, edit: Edit, (before, before_primary): (Vec<Selection>, usize), (after, after_primary): (Vec<Selection>, usize), group: Group, now: f64) {
        self.redo.clear();
        if let Some(prev) = self.undo.last_mut()
            && group != Group::None
            && !prev.sealed
            && prev.group == group
            && (0.0..GROUP_SECONDS).contains(&(now - prev.at))
            && prev.edits.len() < JOIN_EDITS
            && prev.size < JOIN_BYTES
            && heads(&prev.after) == heads(&before)
        {
            // Only what the edit adds is counted, never the whole step again
            let added = edit_bytes(&edit) + selections_bytes(&after);
            let gone = selections_bytes(&prev.after);
            prev.edits.push(edit);
            prev.after = after;
            prev.after_primary = after_primary;
            prev.at = now;
            prev.size = prev.size + added - gone;
            self.bytes = self.bytes + added - gone;
        } else {
            self.next_id += 1;
            let size = edit_bytes(&edit) + selections_bytes(&before) + selections_bytes(&after);
            let step = Step { edits: vec![edit], before, after, before_primary, after_primary, group, at: now, sealed: false, size, id: self.next_id };
            self.bytes += size;
            self.undo.push(step);
        }
        while self.undo.len() > LIMIT || (self.bytes > BYTES && self.undo.len() > 1) {
            let old = self.undo.remove(0);
            self.bytes -= old.size;
            self.base = old.id;
        }
    }

    /// The step to undo, moved to the redo list. The step left last takes no more: typing just
    /// after, at the carets it left, would join it, and the next undo take both back.
    pub fn undo(&mut self) -> Option<&Step> {
        let s = self.undo.pop()?;
        self.bytes -= s.size;
        self.seal();
        self.redo.push(s);
        self.redo.last()
    }

    /// The step to redo, moved back to the undo list, taking no more (as `undo`).
    pub fn redo(&mut self) -> Option<&Step> {
        let s = self.redo.pop()?;
        self.bytes += s.size;
        self.undo.push(s);
        self.seal();
        self.undo.last()
    }

    /// The last step done (0 with none since the text was loaded): the text is as it was when
    /// this was last this.
    pub fn top(&self) -> u64 {
        self.undo.last().map(|s| s.id).unwrap_or(self.base)
    }

    /// Nothing more joins the last step (the text was saved as it is).
    pub fn seal(&mut self) {
        if let Some(s) = self.undo.last_mut() {
            s.sealed = true;
        }
    }

    /// Forgets every step (new text).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.base = 0;
        self.bytes = 0;
    }

    /// The bytes the steps to undo hold, as `BYTES` counts them.
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// There's a step to undo.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// There's a step undone to do again.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caret(ch: usize) -> (Vec<Selection>, usize) {
        (vec![Selection::caret(Pos::new(0, ch))], 0)
    }

    fn typed(ch: usize, c: &str) -> Edit {
        Edit { changes: vec![Change::insert(Pos::new(0, ch), c)], inverse: vec![Change::new(Pos::new(0, ch), Pos::new(0, ch + c.len()), "")] }
    }

    #[test]
    fn typing_soon_after_at_the_same_carets_joins_the_step() {
        let mut h = History::default();
        h.record(typed(0, "a"), caret(0), caret(1), Group::Type, 0.0);
        h.record(typed(1, "b"), caret(1), caret(2), Group::Type, 0.3);
        assert_eq!(h.undo.len(), 1);
        // Too late, another kind, or somewhere else: a step of its own
        h.record(typed(2, "c"), caret(2), caret(3), Group::Type, 1.5);
        h.record(typed(3, " "), caret(3), caret(4), Group::Space, 1.6);
        h.record(typed(9, "d"), caret(9), caret(10), Group::Type, 1.7);
        h.record(typed(10, "e"), caret(10), caret(11), Group::None, 1.8);
        assert_eq!(h.undo.len(), 5);
        let s = h.undo().unwrap();
        assert_eq!((s.before.clone(), s.before_primary), caret(10));
        assert!(h.can_redo());
        h.redo();
        assert!(!h.can_redo());
    }

    /// Typing just after an undo or a redo is a step of its own: it never joins the step the
    /// undo left last, nor the one redone, which the next undo would then take back with it
    /// (2026-12-03).
    #[test]
    fn typing_after_an_undo_or_a_redo_is_a_step_of_its_own() {
        let mut h = History::default();
        h.record(typed(0, "a"), caret(0), caret(1), Group::Type, 0.0);
        h.record(typed(1, " "), caret(1), caret(2), Group::Space, 0.1);
        h.undo();
        // (At the caret the first step left, soon after it)
        h.record(typed(1, "b"), caret(1), caret(2), Group::Type, 0.2);
        assert_eq!(h.undo.len(), 2, "after an undo");
        assert_eq!(h.undo().unwrap().edits, vec![typed(1, "b")], "undo takes back only what was typed");
        h.redo();
        h.record(typed(2, "c"), caret(2), caret(3), Group::Type, 0.3);
        assert_eq!(h.undo.len(), 3, "after a redo");
        assert_eq!(h.undo().unwrap().edits, vec![typed(2, "c")]);
    }

    #[test]
    fn typing_after_the_clock_went_back_is_a_step_of_its_own() {
        let mut h = History::default();
        h.record(typed(0, "a"), caret(0), caret(1), Group::Type, 10.0);
        h.record(typed(1, "b"), caret(1), caret(2), Group::Type, 4.0);
        assert_eq!(h.undo.len(), 2);
    }

    #[test]
    fn a_sealed_step_takes_nothing_more_and_a_new_edit_drops_the_redos() {
        let mut h = History::default();
        h.record(typed(0, "a"), caret(0), caret(1), Group::Type, 0.0);
        let saved = h.top();
        h.seal();
        h.record(typed(1, "b"), caret(1), caret(2), Group::Type, 0.1);
        assert_ne!(h.top(), saved, "the text changed since it was saved");
        h.undo();
        assert_eq!(h.top(), saved, "back as saved");
        h.record(typed(1, "z"), caret(1), caret(2), Group::None, 0.2);
        assert!(!h.can_redo());
        h.undo();
        h.undo();
        assert_eq!(h.top(), 0);
        assert!(!h.can_undo());
    }

    #[test]
    fn undoing_every_kept_step_after_old_ones_were_dropped_is_not_as_saved() {
        let mut h = History::default();
        let saved = h.top();
        for i in 0..=LIMIT {
            h.record(typed(i, "a"), caret(i), caret(i + 1), Group::None, i as f64);
        }
        while h.undo().is_some() {}
        assert_ne!(h.top(), saved, "the first edit is still in the text");
        h.redo();
        h.undo();
        assert_ne!(h.top(), saved);
        h.clear();
        assert_eq!(h.top(), 0, "new text is as loaded");
    }

    /// The whole of a large file pasted over itself again and again: the oldest steps are
    /// dropped past `BYTES`, the last is kept whatever its size, and undoing every kept step
    /// isn't as saved.
    #[test]
    fn room_a_steps_lists_hold_beyond_their_changes_is_counted() {
        // (An edit with most of its changes dropped as doing nothing kept their room unseen: the
        // byte limit then held nothing back)
        let mut h = History::default();
        let mut changes = Vec::with_capacity(100_000);
        changes.push(Change::insert(Pos::new(0, 0), "a"));
        let inverse = vec![Change::new(Pos::new(0, 0), Pos::new(0, 1), "")];
        h.record(Edit { changes, inverse }, caret(0), caret(1), Group::None, 0.0);
        assert!(h.bytes >= 100_000 * std::mem::size_of::<Change>(), "{}", h.bytes);
        assert_eq!(h.bytes, h.undo.iter().map(|s| s.size).sum::<usize>());
    }

    #[test]
    fn steps_past_the_byte_limit_are_dropped_oldest_first() {
        let mut h = History::default();
        let saved = h.top();
        let file = "x".repeat(20 << 20);
        let whole = |t: &str| Change::new(Pos::new(0, 0), Pos::new(0, file.len()), t);
        for i in 0..20 {
            h.record(Edit { changes: vec![whole(&file)], inverse: vec![whole(&file)] }, caret(0), caret(file.len()), Group::None, i as f64);
            assert!(h.bytes <= BYTES || h.undo.len() == 1, "{} bytes in {} steps", h.bytes, h.undo.len());
            assert_eq!(h.bytes, h.undo.iter().map(Step::bytes).sum::<usize>());
        }
        assert_eq!(h.undo.len(), BYTES / (2 * file.len()), "as many as fit");
        while h.undo().is_some() {}
        assert_ne!(h.top(), saved, "the first pastes are still in the text");
        // One step larger than the limit is kept, alone
        let big = "y".repeat(BYTES);
        h.record(Edit { changes: vec![whole(&big)], inverse: vec![whole(&file)] }, caret(0), caret(big.len()), Group::None, 30.0);
        assert_eq!(h.undo.len(), 1);
        assert!(!h.can_redo());
        // Typing joined to a step counts too
        h.clear();
        for i in 0..JOIN_EDITS {
            h.record(typed(i, "a"), caret(i), caret(i + 1), Group::Type, i as f64 * 0.1);
        }
        assert_eq!(h.undo.len(), 1);
        assert_eq!(h.bytes, h.undo[0].bytes());
        h.undo();
        assert_eq!(h.bytes, 0);
        h.redo();
        assert_eq!(h.bytes, h.undo[0].bytes());
    }

    /// A key held at many carets: each edit joining the step is counted once (never the whole
    /// step again), the step stops taking edits past `JOIN_EDITS` or `JOIN_BYTES`, and the
    /// bytes counted stay exact.
    #[test]
    fn a_held_key_at_many_carets_is_counted_once_and_splits_into_steps() {
        let carets = 200;
        let at = |ch: usize| ((0..carets).map(|l| Selection::caret(Pos::new(l, ch))).collect::<Vec<_>>(), carets - 1);
        let key = |ch: usize| Edit {
            changes: (0..carets).map(|l| Change::insert(Pos::new(l, ch), "a")).collect(),
            inverse: (0..carets).map(|l| Change::new(Pos::new(l, ch), Pos::new(l, ch + 1), "")).collect(),
        };
        let mut h = History::default();
        let keys = 1_000;
        super::super::take_count(super::super::Count::HistoryChanges);
        for i in 0..keys {
            h.record(key(i), at(i), at(i + 1), Group::Type, i as f64 * 0.03);
        }
        // Each key's changes and their inverses, once
        assert_eq!(super::super::take_count(super::super::Count::HistoryChanges), keys * 2 * carets);
        // Undo and redo count nothing again
        h.undo();
        h.redo();
        assert_eq!(super::super::take_count(super::super::Count::HistoryChanges), 0);
        assert!(h.undo.len() > 1, "split into steps");
        assert_eq!(h.undo.iter().map(|s| s.edits.len()).sum::<usize>(), keys, "every key kept");
        for s in &h.undo {
            assert!(s.edits.len() <= JOIN_EDITS);
            assert!(s.size - edit_bytes(s.edits.last().unwrap()) < JOIN_BYTES);
            assert_eq!(s.size, s.bytes());
        }
        assert_eq!(h.bytes, h.undo.iter().map(Step::bytes).sum::<usize>());
        // Large edits stop joining past the bytes, before the edits
        h.clear();
        let big = "a".repeat(4 << 20);
        for i in 0..20 {
            let ch = i * big.len();
            h.record(Edit { changes: vec![Change::insert(Pos::new(0, ch), big.clone())], inverse: vec![Change::new(Pos::new(0, ch), Pos::new(0, ch + big.len()), "")] }, caret(ch), caret(ch + big.len()), Group::Type, i as f64 * 0.03);
        }
        assert!(h.undo.len() > 1, "split into steps");
        assert!(h.undo.iter().all(|s| s.size - edit_bytes(s.edits.last().unwrap()) < JOIN_BYTES));
        assert_eq!(h.bytes, h.undo.iter().map(Step::bytes).sum::<usize>());
    }
}
