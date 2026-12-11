//! What the Indic, Khmer, Myanmar and Universal shapers share, as HarfBuzz's do: finding the
//! run's syllables by a grammar of character categories, inserting dotted circles where a
//! syllable is broken, the vowel sequences that get one, sorting a syllable's glyphs as HarfBuzz
//! sorts them, and a plan of GSUB stages with work between them.
//!
//! Syllables are found as HarfBuzz's Ragel machines find them: from each glyph, the longest
//! match of any of the machine's rules (the first rule listed when two match as far), each rule
//! a pattern of categories, matched here by simulating it as a nondeterministic automaton.

use crate::layout::{Feature, LookupRef, Table};
use crate::normalize::Char;
use crate::{GLOBAL, Glyph, Tag, Work, syllabic_tables};
use fabric_font::Font;

/// A pattern of categories, as a syllable machine's grammar writes it.
#[derive(Clone, Debug)]
pub(crate) enum P {
    /// One glyph of any of these categories.
    Is(Vec<u8>),
    /// Any glyph.
    Any,
    Seq(Vec<P>),
    Alt(Vec<P>),
    Star(Box<P>),
    Plus(Box<P>),
    Opt(Box<P>),
}

pub(crate) fn is(cats: &[u8]) -> P {
    P::Is(cats.to_vec())
}
pub(crate) fn seq(v: Vec<P>) -> P {
    P::Seq(v)
}
pub(crate) fn alt(v: Vec<P>) -> P {
    P::Alt(v)
}
pub(crate) fn star(p: P) -> P {
    P::Star(Box::new(p))
}
pub(crate) fn plus(p: P) -> P {
    P::Plus(Box::new(p))
}
pub(crate) fn opt(p: P) -> P {
    P::Opt(Box::new(p))
}

/// A state of the automaton: where it goes without reading, and where it goes reading a glyph
/// of some categories (`None`: any).
#[derive(Clone, Debug, Default)]
struct State {
    eps: Vec<usize>,
    on: Option<(Option<Vec<u8>>, usize)>,
    /// Accepting: the rule it ends.
    accepts: Option<usize>,
}

/// A syllable machine: its rules in order, each with the kind of syllable it finds.
pub(crate) struct Machine {
    states: Vec<State>,
    start: usize,
    /// Each rule's syllable kind.
    kinds: Vec<u8>,
}

impl Machine {
    pub fn new(rules: Vec<(P, u8)>) -> Machine {
        let mut m = Machine { states: vec![State::default()], start: 0, kinds: Vec::new() };
        for (k, (p, kind)) in rules.into_iter().enumerate() {
            let (s, e) = m.build(&p);
            m.states[0].eps.push(s);
            m.states[e].accepts = Some(k);
            m.kinds.push(kind);
        }
        m
    }

    fn state(&mut self) -> usize {
        self.states.push(State::default());
        self.states.len() - 1
    }

    /// Thompson's construction: the fragment's start and end states.
    fn build(&mut self, p: &P) -> (usize, usize) {
        match p {
            P::Is(cats) => {
                let (s, e) = (self.state(), self.state());
                self.states[s].on = Some((Some(cats.clone()), e));
                (s, e)
            }
            P::Any => {
                let (s, e) = (self.state(), self.state());
                self.states[s].on = Some((None, e));
                (s, e)
            }
            P::Seq(v) => {
                let s = self.state();
                let mut at = s;
                for q in v {
                    let (qs, qe) = self.build(q);
                    self.states[at].eps.push(qs);
                    at = qe;
                }
                (s, at)
            }
            P::Alt(v) => {
                let (s, e) = (self.state(), self.state());
                for q in v {
                    let (qs, qe) = self.build(q);
                    self.states[s].eps.push(qs);
                    self.states[qe].eps.push(e);
                }
                (s, e)
            }
            P::Star(q) | P::Plus(q) | P::Opt(q) => {
                let (s, e) = (self.state(), self.state());
                let (qs, qe) = self.build(q);
                self.states[s].eps.push(qs);
                if !matches!(p, P::Plus(_)) {
                    self.states[s].eps.push(e);
                }
                self.states[qe].eps.push(e);
                if !matches!(p, P::Opt(_)) {
                    self.states[qe].eps.push(qs);
                }
                (s, e)
            }
        }
    }

    /// Adds `s` and the states it reaches without reading to `set`.
    fn close(&self, s: usize, set: &mut [bool], list: &mut Vec<usize>) {
        if set[s] {
            return;
        }
        set[s] = true;
        list.push(s);
        for &t in &self.states[s].eps {
            self.close(t, set, list);
        }
    }

    /// A set of states, none in it yet.
    fn set(&self) -> Vec<bool> {
        #[cfg(test)]
        tests::SETS_MADE.with(|n| n.set(n.get() + 1));
        vec![false; self.states.len()]
    }

    /// The longest match of any rule from `cats[from..]` (at least one glyph): its length and
    /// the first rule matching that far. None once the work is spent. The states it's in are kept
    /// in `at`, the run's (see [`At`]), emptied of the syllable before by the states listed, not
    /// by going through the whole set.
    fn longest(&self, cats: &[u8], from: usize, work: &Work, at: &mut At) -> Option<(usize, usize)> {
        for s in at.list.drain(..) {
            at.set[s] = false;
        }
        self.close(self.start, &mut at.set, &mut at.list);
        let mut best: Option<(usize, usize)> = None;
        let mut len = 0;
        while from + len < cats.len() && !at.list.is_empty() {
            if !work.spend(at.list.len()) {
                return None;
            }
            let c = cats[from + len];
            for &s in &at.list {
                if let Some((on, to)) = &self.states[s].on
                    && on.as_ref().is_none_or(|cats| cats.contains(&c))
                {
                    self.close(*to, &mut at.next, &mut at.next_list);
                }
            }
            len += 1;
            if let Some(rule) = at.next_list.iter().filter_map(|&s| self.states[s].accepts).min() {
                best = Some((len, rule));
            }
            // The states after this glyph become the ones it's in, and the others are emptied
            for s in at.list.drain(..) {
                at.set[s] = false;
            }
            std::mem::swap(&mut at.set, &mut at.next);
            std::mem::swap(&mut at.list, &mut at.next_list);
        }
        Some(best.unwrap_or((1, self.kinds.len().saturating_sub(1))))
    }

    /// The syllables of a run of glyphs of categories `cats`: (start, end, kind), one after
    /// another, covering the run.
    pub fn syllables(&self, cats: &[u8], work: &Work) -> Vec<(usize, usize, u8)> {
        let mut out = Vec::new();
        let mut states = At { set: self.set(), list: Vec::new(), next: self.set(), next_list: Vec::new() };
        let mut at = 0;
        while at < cats.len() {
            let (len, rule) = self.longest(cats, at, work, &mut states).unwrap_or((cats.len() - at, self.kinds.len() - 1));
            out.push((at, at + len, self.kinds[rule]));
            at += len;
        }
        out
    }
}

/// The states a machine is in as it reads a run, and those it's in after the next glyph: each a
/// set (whether each state is in it) and a list of the states in it. Made once for a run and used
/// for every glyph of it, as each set is as large as the machine (a set made for each glyph
/// cost more than the steps the run was charged for it).
struct At {
    set: Vec<bool>,
    list: Vec<usize>,
    next: Vec<bool>,
    next_list: Vec<usize>,
}

/// Numbers syllables as HarfBuzz does: (serial << 4) | kind, serials 1 to 15 and round again.
pub(crate) fn number(glyphs: &mut [Glyph], found: &[(usize, usize, u8)]) {
    let mut serial = 1u8;
    for &(start, end, kind) in found {
        for g in &mut glyphs[start..end] {
            g.syllable = (serial << 4) | kind;
        }
        serial = if serial == 15 { 1 } else { serial + 1 };
    }
}

/// The run's syllables: each stretch of glyphs with the same syllable number.
pub(crate) fn syllables(glyphs: &[Glyph]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for i in 1..=glyphs.len() {
        if i == glyphs.len() || glyphs[i].syllable != glyphs[start].syllable {
            out.push((start, i));
            start = i;
        }
    }
    out
}

/// HarfBuzz's merge of the clusters of glyphs `start..end` (see `Run::merge_clusters`).
pub(crate) fn merge_clusters(glyphs: &mut [Glyph], mut start: usize, mut end: usize, work: &Work) {
    end = end.min(glyphs.len());
    if end.saturating_sub(start) < 2 {
        return;
    }
    work.spend(end - start);
    let cluster = glyphs[start..end].iter().map(|g| g.cluster).min().unwrap_or(0);
    if cluster != glyphs[end - 1].cluster {
        while end < glyphs.len() && glyphs[end - 1].cluster == glyphs[end].cluster {
            end += 1;
        }
    }
    if cluster != glyphs[start].cluster {
        while start > 0 && glyphs[start - 1].cluster == glyphs[start].cluster {
            start -= 1;
        }
    }
    for g in &mut glyphs[start..end] {
        g.cluster = cluster;
    }
}

/// HarfBuzz's buffer sort: glyphs `start..end` put in order by `key` (stable), each glyph moved
/// back merging the clusters it passes.
pub(crate) fn sort(glyphs: &mut [Glyph], start: usize, end: usize, key: impl Fn(&Glyph) -> u8, work: &Work) {
    for i in start + 1..end {
        let mut j = i;
        while j > start && key(&glyphs[j - 1]) > key(&glyphs[i]) {
            j -= 1;
        }
        if i == j {
            continue;
        }
        work.spend(i - j);
        merge_clusters(glyphs, j, i + 1, work);
        glyphs[j..=i].rotate_right(1);
    }
}

/// Inserts a dotted circle (the font's U+25CC, when it has one) at the start of each syllable of
/// kind `broken`, after any glyphs of category `repha` there, with the syllable's cluster, mask
/// and number, of category `category` (and position `position`, when given). Whether it inserted
/// any.
pub(crate) fn insert_dotted_circles(glyphs: &mut Vec<Glyph>, font: &Font, broken: u8, category: u8, repha: Option<u8>, position: Option<u8>) -> bool {
    if !glyphs.iter().any(|g| g.syllable & 0x0f == broken && g.syllable != 0) {
        return false;
    }
    let id = font.glyph_index('\u{25CC}');
    if id == 0 {
        return false;
    }
    let mut out = Vec::with_capacity(glyphs.len() + 4);
    let mut last = 0u8;
    let mut i = 0;
    let mut inserted = false;
    while i < glyphs.len() {
        let syllable = glyphs[i].syllable;
        if last != syllable && syllable & 0x0f == broken {
            last = syllable;
            let template = glyphs[i].clone();
            if let Some(r) = repha {
                while i < glyphs.len() && glyphs[i].syllable == last && glyphs[i].category == r {
                    out.push(glyphs[i].clone());
                    i += 1;
                }
            }
            // A glyph of no class, no character properties (so a word starts after it), and
            // nothing substituted yet, as HarfBuzz makes it
            out.push(Glyph {
                id,
                class: 0,
                category,
                position: position.unwrap_or(0),
                props: 0,
                hidden: false,
                ignorable: 0,
                word_ends: true,
                lig_props: 0,
                space: None,
                ..template
            });
            inserted = true;
        } else {
            out.push(glyphs[i].clone());
            i += 1;
        }
    }
    *glyphs = out;
    inserted
}

/// Inserts a dotted circle (U+25CC, whether or not the font has it) before the last character of
/// each of the script's vowel sequences that look like another vowel (`VOWEL_CONSTRAINTS`), as
/// HarfBuzz does before shaping Indic and Universal scripts. As HarfBuzz's `output_glyph`
/// makes it, it's a copy of the character it goes before (its cluster, combining class and
/// Unicode properties) but for what it is (2026-12-04: it had U+25CC's own properties, so in a
/// font without GDEF classes it was a base, not a mark, and sorted as one).
pub(crate) fn vowel_constraints(text: Vec<Char>, script: Tag) -> Vec<Char> {
    let rules: Vec<&[u32; 3]> = syllabic_tables::VOWEL_CONSTRAINTS.iter().filter(|(t, _)| **t == script).map(|(_, s)| s).collect();
    if rules.is_empty() {
        return text;
    }
    let mut out = Vec::with_capacity(text.len() + 4);
    let mut i = 0;
    while i < text.len() {
        if i + 1 < text.len() {
            let at = |k: usize| text.get(i + k).map(|c| c.c as u32);
            // A pair first (as HarfBuzz's generated code takes the shortest), then a triple
            let found = rules.iter().filter(|r| r[2] == 0).find(|r| at(0) == Some(r[0]) && at(1) == Some(r[1])).map(|_| 2).or_else(|| rules.iter().filter(|r| r[2] != 0).find(|r| at(0) == Some(r[0]) && at(1) == Some(r[1]) && at(2) == Some(r[2])).map(|_| 3));
            if let Some(n) = found {
                out.extend_from_slice(&text[i..i + n - 1]);
                let last = text[i + n - 1];
                out.push(Char { c: '\u{25CC}', source: '\u{25CC}', ..last });
                out.push(last);
                i += n;
                continue;
            }
        }
        out.push(text[i]);
        i += 1;
    }
    out
}

/// A table of ranges' value for `c`, or `default`.
pub(crate) fn lookup<T: Copy>(table: &[(u32, u32, T)], c: char, default: T) -> T {
    let u = c as u32;
    let k = table.partition_point(|r| r.1 < u);
    table.get(k).filter(|r| r.0 <= u).map_or(default, |r| r.2)
}

/// Whether a word starts after `c` (see `Glyph::word_ends`).
pub(crate) fn word_ends(c: char) -> bool {
    let u = c as u32;
    let t = syllabic_tables::WORD_STARTS_AFTER;
    let k = t.partition_point(|r| r.1 < u);
    t.get(k).is_some_and(|r| r.0 <= u)
}

/// Work done between GSUB stages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Pause {
    /// Finding syllables (and the Universal shaper's first masks).
    Syllables,
    IndicInitial,
    IndicFinal,
    Khmer,
    Myanmar,
    UseRphf,
    UsePref,
    UseReorder,
    /// The Universal shaper forgets which glyphs were substituted.
    ClearSubstituted,
}

/// A feature's flags, as HarfBuzz's map takes them.
#[derive(Clone, Copy)]
pub(crate) struct Flags {
    pub global: bool,
    pub manual_zwj: bool,
    pub manual_zwnj: bool,
    pub per_syllable: bool,
}

pub(crate) const GLOBAL_F: Flags = Flags { global: true, manual_zwj: false, manual_zwnj: false, per_syllable: false };

impl Flags {
    pub const fn per_syllable(self) -> Flags {
        Flags { per_syllable: true, ..self }
    }
    pub const fn manual_joiners(self) -> Flags {
        Flags { manual_zwj: true, manual_zwnj: true, ..self }
    }
    pub const fn manual_zwj(self) -> Flags {
        Flags { manual_zwj: true, ..self }
    }
    pub const fn local(self) -> Flags {
        Flags { global: false, ..self }
    }
}

/// GSUB's features in their stages and the work between stages, built as HarfBuzz's map
/// builder builds them: a feature added again keeps the stage and flags it was first added with
/// (made global, or no longer global, as the later one is), and each pause ends a stage.
#[derive(Default)]
pub(crate) struct Plan {
    pub features: Vec<Feature>,
    pub pauses: Vec<(u8, Pause)>,
    stage: u8,
}

impl Plan {
    /// Adds feature `tag`, applied to glyphs with `mask` when it isn't global.
    pub fn add(&mut self, tag: &[u8; 4], f: Flags, mask: u32) {
        let mask = if f.global { GLOBAL } else { mask };
        if let Some(e) = self.features.iter_mut().find(|e| &e.tag == tag) {
            e.mask = if f.global { GLOBAL } else if e.mask == GLOBAL { mask } else { e.mask };
            return;
        }
        self.features.push(Feature { tag: *tag, mask, stage: self.stage, auto_zwj: !f.manual_zwj, auto_zwnj: !f.manual_zwnj, per_syllable: f.per_syllable });
    }

    pub fn pause(&mut self, p: Option<Pause>) {
        if let Some(p) = p {
            self.pauses.push((self.stage, p));
        }
        self.stage += 1;
    }

    /// The stage feature `tag` is applied in, if it's in the plan.
    pub fn stage_of(&self, tag: &[u8; 4]) -> Option<u8> {
        self.features.iter().find(|f| &f.tag == tag).map(|f| f.stage)
    }
}

/// What a shaper's pauses need: the font, its GSUB with the lookups the plan applies, and the
/// script.
pub(crate) struct Ctx<'a> {
    pub font: &'a Font,
    pub gsub: Option<&'a Table<'a>>,
    pub lookups: &'a [LookupRef],
    pub script: Tag,
    pub work: &'a Work,
}

impl Ctx<'_> {
    /// Whether the lookups of the stage feature `tag` is applied in would substitute `glyphs`
    /// (`gsub::would_substitute`).
    pub fn would_substitute(&self, stage: Option<u8>, glyphs: &[u16], zero_context: bool) -> bool {
        let (Some(gsub), Some(stage)) = (self.gsub, stage) else { return false };
        self.lookups.iter().filter(|l| l.stage == stage).any(|l| crate::gsub::would_substitute(gsub, l.index, glyphs, zero_context, self.work))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rules match the longest they can, the first listed when two match as far; each glyph is
    /// in one syllable.
    #[test]
    fn syllables_are_the_longest_match_and_the_first_rule_breaks_ties() {
        let work = Work::new(1 << 20);
        // Rule 0: 1 2*; rule 1: 1 2 2 3?; rule 2: any
        let m = Machine::new(vec![(seq(vec![is(&[1]), star(is(&[2]))]), 0), (seq(vec![is(&[1]), is(&[2]), is(&[2]), opt(is(&[3]))]), 1), (P::Any, 2)]);
        assert_eq!(m.syllables(&[1, 2, 2, 3, 1, 2, 9, 1, 2, 2], &work), vec![(0, 4, 1), (4, 6, 0), (6, 7, 2), (7, 10, 0)]);
        // Plus needs one; alternatives either
        let m = Machine::new(vec![(seq(vec![plus(is(&[4])), alt(vec![is(&[5]), is(&[6])])]), 0), (P::Any, 1)]);
        assert_eq!(m.syllables(&[5, 4, 4, 6, 4], &work), vec![(0, 1, 1), (1, 4, 0), (4, 5, 1)]);
    }

    thread_local! {
        /// How many sets of states were made on this test's thread.
        pub(super) static SETS_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// A run's syllables are found in two sets of states, used again for every glyph: a new
    /// set, as large as the machine, was made for each glyph looked at and one more for each
    /// syllable, which the run's work didn't count.
    #[test]
    fn a_runs_syllables_are_found_without_a_set_of_states_for_each_glyph() {
        let work = Work::new(1 << 24);
        // Rule 0: 1 2* 3; rule 1: 1 2*; rule 2: any. Long syllables, short ones, and one that
        // reads to the end of the run for a 3 that isn't there
        let m = Machine::new(vec![(seq(vec![is(&[1]), star(is(&[2])), is(&[3])]), 0), (seq(vec![is(&[1]), star(is(&[2]))]), 1), (P::Any, 2)]);
        let mut cats = Vec::new();
        for k in 0..200 {
            cats.push(1);
            cats.extend(std::iter::repeat_n(2, k % 7));
            cats.extend([3, 9].iter().take(k % 3));
        }
        cats.extend([1, 2, 2, 2]);
        SETS_MADE.with(|n| n.set(0));
        let found = m.syllables(&cats, &work);
        let made = SETS_MADE.with(|n| n.get());
        assert!(made <= 2, "{made} sets of states made for {} glyphs", cats.len());
        // The same syllables as each found on its own, with sets of its own
        assert!(found.windows(2).all(|w| w[0].1 == w[1].0) && found[0].0 == 0 && found.last().unwrap().1 == cats.len());
        for &(start, end, kind) in &found {
            let alone = m.syllables(&cats[start..], &work)[0];
            assert_eq!((alone.1, alone.2), (end - start, kind), "the syllable at {start}");
        }
        assert_eq!(found[..4], [(0, 1, 1), (1, 4, 0), (4, 8, 0), (8, 9, 2)]);
        assert_eq!(found.last(), Some(&(cats.len() - 4, cats.len(), 1)));
    }

    /// `lookup` and `word_ends` binary-search the generated tables, which only works on ranges
    /// in order that don't overlap.
    #[test]
    fn the_generated_tables_are_ranges_in_order_that_dont_overlap() {
        fn in_order(ranges: impl Iterator<Item = (u32, u32)>) -> bool {
            let mut last: Option<u32> = None;
            ranges.into_iter().all(|(a, b)| {
                let fine = a <= b && last.is_none_or(|l| l < a);
                last = Some(b);
                fine
            })
        }
        assert!(in_order(syllabic_tables::INDIC.iter().map(|r| (r.0, r.1))));
        assert!(in_order(syllabic_tables::USE.iter().map(|r| (r.0, r.1))));
        assert!(in_order(syllabic_tables::WORD_STARTS_AFTER.iter().copied()));
        assert!(!in_order([(5, 9), (9, 12)].into_iter()) && !in_order([(5, 9), (1, 2)].into_iter()) && !in_order([(5, 4)].into_iter()));
    }

    #[test]
    fn once_the_work_runs_out_the_rest_of_the_run_is_one_syllable_of_the_last_kind() {
        // Rule 0: 1 2*; rule 1: any. Work for the first syllable's steps only
        let m = Machine::new(vec![(seq(vec![is(&[1]), star(is(&[2]))]), 0), (P::Any, 1)]);
        let cats = [1, 2, 2, 1, 2, 9, 1];
        let plenty = Work::new(1 << 20);
        assert_eq!(m.syllables(&cats, &plenty), vec![(0, 3, 0), (3, 5, 0), (5, 6, 1), (6, 7, 0)]);
        let first = plenty.spent() - Work::new(1 << 20).spent();
        let little = Work::new(4);
        let found = m.syllables(&cats, &little);
        assert!(little.ran_out.get() && first > 4, "{first}");
        assert_eq!(found.last().map(|s| (s.1, s.2)), Some((cats.len(), 1)), "{found:?}");
        assert!(found.windows(2).all(|w| w[0].1 == w[1].0) && found[0].0 == 0, "{found:?}");
    }
}
