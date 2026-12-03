//! The glyph buffer GSUB edits: a gap buffer, so a ligature or a multiple substitution moves
//! only the glyphs between it and the last edit, not every glyph after it. Lookups pass over the
//! run from start to end, so a whole pass moves each glyph about once, however many edits it
//! makes.
//!
//! The run holds the shaping's [`Work`] and charges it for every glyph it moves or writes, so no
//! edit, however its caller reaches it, does work the run's budget doesn't count. Lookups may
//! edit in any order (a contextual rule's records name positions as they like), so moving the
//! gap is charged as it's done rather than assumed to be about once per glyph.

use crate::layout::done;
use crate::{Glyph, MAX_GLYPHS, Work};
use std::ops::{Index, IndexMut};

/// Glyphs in order, read by index: a slice, or a [`Run`].
pub(crate) trait Glyphs: Index<usize, Output = Glyph> {
    fn count(&self) -> usize;
}

impl Glyphs for [Glyph] {
    fn count(&self) -> usize {
        self.len()
    }
}

/// A run's glyphs, with a gap where the last edit was: the glyphs before the gap in order, and
/// the ones after it in reverse, so edits at the gap are pushes and pops.
pub(crate) struct Run<'w> {
    front: Vec<Glyph>,
    back: Vec<Glyph>,
    /// Glyphs moved across the gap, and written by edits.
    pub moves: usize,
    /// The most glyphs the run may grow to: as many as it started with and `MAX_GLYPHS` more.
    limit: usize,
    work: &'w Work,
}

impl<'w> Run<'w> {
    pub fn new(mut glyphs: Vec<Glyph>, work: &'w Work) -> Run<'w> {
        glyphs.reverse();
        let limit = glyphs.len().saturating_add(MAX_GLYPHS);
        Run { front: Vec::with_capacity(glyphs.len()), back: glyphs, moves: 0, limit, work }
    }

    /// Whether glyph `at` may become `n` glyphs: a substitution that adds glyphs stops once the
    /// run has grown by `MAX_GLYPHS`, however long it was to begin with.
    pub fn may_become(&self, n: usize) -> bool {
        n <= 1 || self.len().saturating_add(n - 1) <= self.limit
    }

    /// Charges the run's work for `n` glyphs moved or written. The edit is made either way, so
    /// the run stays whole; once the work is spent, every lookup stops at its next step.
    fn charge(&mut self, n: usize) {
        self.moves += n;
        done(n);
        self.work.spend(n);
    }

    pub fn into_vec(mut self) -> Vec<Glyph> {
        self.back.reverse();
        self.front.append(&mut self.back);
        self.front
    }

    pub fn len(&self) -> usize {
        self.front.len() + self.back.len()
    }

    /// Moves the gap to before glyph `at`.
    fn gap_to(&mut self, at: usize) {
        let at = at.min(self.len());
        self.charge(self.front.len().abs_diff(at));
        while self.front.len() > at {
            let Some(g) = self.front.pop() else { break };
            self.back.push(g);
        }
        while self.front.len() < at {
            let Some(g) = self.back.pop() else { break };
            self.front.push(g);
        }
    }

    /// Puts `glyphs` in glyph `at`'s place.
    pub fn replace(&mut self, at: usize, glyphs: impl IntoIterator<Item = Glyph>) {
        self.gap_to(at + 1);
        self.front.pop();
        let before = self.front.len();
        self.front.extend(glyphs);
        self.charge(self.front.len() - before);
    }

    pub fn remove(&mut self, at: usize) {
        self.gap_to(at + 1);
        self.front.pop();
    }

    /// HarfBuzz's merge of the clusters of glyphs `start..end`: each takes the smallest, and so
    /// do the glyphs next to them that drew the same characters as the ends. Each glyph looked
    /// at is charged.
    pub fn merge_clusters(&mut self, mut start: usize, mut end: usize) {
        end = end.min(self.len());
        if end.saturating_sub(start) < 2 {
            return;
        }
        self.charge(end - start);
        let cluster = (start..end).map(|i| self[i].cluster).min().unwrap_or(0);
        if cluster != self[end - 1].cluster {
            while end < self.len() && self[end - 1].cluster == self[end].cluster {
                self.charge(1);
                end += 1;
            }
        }
        if cluster != self[start].cluster {
            while start > 0 && self[start - 1].cluster == self[start].cluster {
                self.charge(1);
                start -= 1;
            }
        }
        for i in start..end {
            self[i].cluster = cluster;
        }
    }
}

impl Glyphs for Run<'_> {
    fn count(&self) -> usize {
        self.len()
    }
}

impl Index<usize> for Run<'_> {
    type Output = Glyph;
    fn index(&self, i: usize) -> &Glyph {
        match i.checked_sub(self.front.len()) {
            None => &self.front[i],
            Some(k) => &self.back[self.back.len() - 1 - k],
        }
    }
}

impl IndexMut<usize> for Run<'_> {
    fn index_mut(&mut self, i: usize) -> &mut Glyph {
        match i.checked_sub(self.front.len()) {
            None => &mut self.front[i],
            Some(k) => {
                let n = self.back.len();
                &mut self.back[n - 1 - k]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::BASE;
    use crate::testing::glyph;

    fn ids(r: &Run) -> Vec<u16> {
        (0..r.len()).map(|i| r[i].id).collect()
    }

    #[test]
    fn edits_land_where_they_are_asked_for() {
        let work = Work::new(1 << 20);
        let mut r = Run::new((0..6).map(|i| glyph(i, BASE)).collect(), &work);
        r.replace(2, [glyph(20, BASE), glyph(21, BASE)]);
        assert_eq!(ids(&r), vec![0, 1, 20, 21, 3, 4, 5]);
        r.remove(5);
        r.remove(0);
        r[3].id = 30;
        assert_eq!(ids(&r), vec![1, 20, 21, 30, 5]);
        assert_eq!(r.into_vec().iter().map(|g| g.id).collect::<Vec<_>>(), vec![1, 20, 21, 30, 5]);
    }

    #[test]
    fn edits_from_start_to_end_move_each_glyph_about_once() {
        // A ligature every 10 glyphs over 100,000: a Vec would move the tail for each
        let n = 100_000;
        let work = Work::new(1 << 20);
        let mut r = Run::new((0..n).map(|i| glyph(i as u16, BASE)).collect(), &work);
        let (mut i, mut removed) = (0, 0);
        while i + 1 < r.len() {
            if i % 10 == 0 {
                r.remove(i + 1);
                removed += 1;
            }
            i += 1;
        }
        assert!(removed > n / 20 && r.len() == n - removed);
        assert!(r.moves <= 2 * n, "{} moves", r.moves);
    }

    #[test]
    fn edits_far_apart_charge_the_run_for_every_glyph_they_move() {
        // Edits at either end in turn move the whole run each time: charged as they're made,
        // so a font naming positions out of order spends its run's work, not more
        let n = 1000;
        let work = Work::new(1 << 20);
        let mut r = Run::new((0..n).map(|i| glyph(i as u16, BASE)).collect(), &work);
        for k in 0..100 {
            let at = if k % 2 == 0 { 0 } else { n - 1 };
            r.replace(at, [glyph(7, BASE)]);
        }
        assert!(r.moves >= 99 * (n - 1), "{} moves", r.moves);
        assert_eq!(work.spent(), r.moves);
        // Once the work is spent, an edit is still made whole
        let little = Work::new(10);
        let mut r = Run::new((0..n).map(|i| glyph(i as u16, BASE)).collect(), &little);
        r.replace(n - 1, [glyph(7, BASE), glyph(8, BASE)]);
        assert!(!little.spend(1));
        assert_eq!((r.len(), r[n - 1].id, r[n].id, r[0].id), (n + 1, 7, 8, 0));
    }

    #[test]
    fn merging_clusters_takes_the_smallest_and_the_neighbours_sharing_the_ends() {
        let work = Work::new(1 << 20);
        let run = |clusters: &[usize], start: usize, end: usize| {
            let glyphs = clusters.iter().map(|&cluster| Glyph { cluster, ..glyph(1, BASE) }).collect();
            let mut r = Run::new(glyphs, &work);
            r.merge_clusters(start, end);
            r.into_vec().iter().map(|g| g.cluster).collect::<Vec<_>>()
        };
        assert_eq!(run(&[0, 1, 2, 3], 1, 3), vec![0, 1, 1, 3]);
        // The glyph after the end drew the same character as the last, so it merges too
        assert_eq!(run(&[0, 1, 2, 2, 3], 1, 3), vec![0, 1, 1, 1, 3]);
        // And so does the glyph before the start, when the smallest isn't the first's
        assert_eq!(run(&[0, 2, 2, 1, 3], 2, 4), vec![0, 1, 1, 1, 3]);
        // One glyph, or none, is left as it is
        assert_eq!(run(&[2, 1], 0, 1), vec![2, 1]);
        assert_eq!(run(&[2, 1], 2, 5), vec![2, 1]);
    }

    #[test]
    fn a_run_may_grow_by_max_glyphs_however_long_it_starts() {
        let work = Work::new(1);
        let long = Run::new(vec![glyph(1, BASE); MAX_GLYPHS + 10], &work);
        assert!(long.may_become(1) && long.may_become(2) && long.may_become(MAX_GLYPHS + 1));
        assert!(!long.may_become(MAX_GLYPHS + 2));
    }
}
