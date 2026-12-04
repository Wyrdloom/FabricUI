//! Contextual lookups (GSUB 5 and 6, GPOS 7 and 8): a sequence of glyphs, with glyphs before and
//! after it, matched by glyph, class or coverage, then nested lookups applied at its positions.

use crate::Work;
use crate::buffer::Glyphs;
use crate::layout::{Gdef, Lookup, Skip, class_read, coverage, offset, op, sub, u16_at};

/// What matching looks for: with `context`, the glyphs before or after a rule's input (where
/// ZWNJ and ZWJ are passed over too), and the glyph wanted there, when it's known (a
/// default-ignorable character is passed over unless it's that glyph).
#[derive(Clone, Copy)]
pub(crate) struct Want<'a> {
    pub context: bool,
    pub glyph: Option<&'a dyn Fn(u16) -> bool>,
}

impl Want<'_> {
    /// The lookup's input, whatever glyph comes there.
    pub const INPUT: Want<'static> = Want { context: false, glyph: None };
}

/// Whether matching stops at glyph `g` (to match it or fail there), as HarfBuzz's skipping
/// iterator decides.
/// A glyph the lookup may not match there (`Lookup::fits`: not its mask, or in another syllable)
/// stops it unless it may be passed over.
fn stops_at(g: &crate::Glyph, lookup: &Lookup, gdef: &Gdef, want: Want) -> bool {
    match lookup.skip(gdef, g, want.context) {
        Skip::Yes => false,
        Skip::No => true,
        Skip::Maybe => lookup.fits(g, want.context) && want.glyph.is_some_and(|f| f(g.id)),
    }
}

/// The next glyph after `i` matching stops at (see [`Want`]). Each glyph stepped over is a unit
/// of work; None once the run's work is spent.
pub(crate) fn next<B: Glyphs + ?Sized>(buf: &B, mut i: usize, lookup: &Lookup, gdef: &Gdef, work: &Work, want: Want) -> Option<usize> {
    loop {
        i += 1;
        if i >= buf.count() || !work.spend(1) {
            return None;
        }
        op();
        if stops_at(&buf[i], lookup, gdef, want) {
            return Some(i);
        }
    }
}

/// The glyph before `i` matching stops at, as `next` finds it.
pub(crate) fn prev<B: Glyphs + ?Sized>(buf: &B, mut i: usize, lookup: &Lookup, gdef: &Gdef, work: &Work, want: Want) -> Option<usize> {
    loop {
        i = i.checked_sub(1)?;
        if !work.spend(1) {
            return None;
        }
        op();
        if stops_at(&buf[i], lookup, gdef, want) {
            return Some(i);
        }
    }
}

/// How a rule names a glyph: by id, by class, or by coverage table.
#[derive(Clone, Copy)]
enum By {
    Glyph,
    /// A class definition table, or None when the font leaves it out (every glyph class 0)
    Class(Option<usize>),
    Coverage,
}

fn matches(d: &[u8], by: By, base: usize, value: u16, glyph: u16) -> bool {
    match by {
        By::Glyph => value == glyph,
        // A class table that can't be read matches nothing
        By::Class(table) => class_read(d, table, glyph) == Some(value),
        By::Coverage => coverage(d, base + value as usize, glyph).is_some(),
    }
}

/// The most glyphs a rule's input (or a ligature's) matches, positions added by its nested
/// lookups included (HarfBuzz's `HB_MAX_CONTEXT_LENGTH`).
pub(crate) const MAX_CONTEXT: usize = 64;

/// Matches `count` values (read at `values`, 2 bytes each) going forward (or back) from `i`:
/// the rule's input (after its first glyph; no more than `MAX_CONTEXT` in all), or with
/// `context` what comes before or after it.
#[allow(clippy::too_many_arguments, reason = "the table, GDEF, run, lookup and work a lookup step needs, as HarfBuzz's apply context carries them")]
fn sequence<B: Glyphs + ?Sized>(buf: &B, i: usize, d: &[u8], by: By, base: usize, values: usize, count: usize, forward: bool, context: bool, lookup: &Lookup, gdef: &Gdef, work: &Work) -> Option<Vec<usize>> {
    if !context && count + 1 > MAX_CONTEXT {
        return None;
    }
    let mut at = i;
    let mut out = Vec::new();
    let mut ligbase = None;
    for k in 0..count {
        let value = u16_at(d, values + k * 2)?;
        let wanted = |glyph: u16| matches(d, by, base, value, glyph);
        let want = Want { context, glyph: Some(&wanted) };
        at = if forward { next(buf, at, lookup, gdef, work, want)? } else { prev(buf, at, lookup, gdef, work, want)? };
        if !matches(d, by, base, value, buf[at].id) || !lookup.fits(&buf[at], context) {
            return None;
        }
        // (The input, as a ligature's, keeps to HarfBuzz's rule for glyphs in ligatures)
        if !context && !may_ligate(buf, i, at, lookup, gdef, &mut ligbase) {
            return None;
        }
        out.push(at);
    }
    Some(out)
}

/// Whether glyph `at`, matched after glyph `first` in a ligature's or a rule's input, may go
/// with it, as HarfBuzz's `match_input` allows: when the first glyph is a mark on a letter of a
/// ligature, only glyphs on that same letter (unless the lookup passes over that ligature,
/// HarfBuzz's issue 545); otherwise no glyph on another ligature's letter. `ligbase` keeps
/// whether the first glyph's ligature may be passed over, once looked for.
pub(crate) fn may_ligate<B: Glyphs + ?Sized>(buf: &B, first: usize, at: usize, lookup: &Lookup, gdef: &Gdef, ligbase: &mut Option<bool>) -> bool {
    let (first_id, first_comp) = (buf[first].lig_id(), buf[first].lig_comp());
    let (id, comp) = (buf[at].lig_id(), buf[at].lig_comp());
    if first_id == 0 || first_comp == 0 {
        return id == 0 || comp == 0 || id == first_id;
    }
    if first_id == id && first_comp == comp {
        return true;
    }
    *ligbase.get_or_insert_with(|| {
        // The ligature the first glyph is on: back from it, past glyphs with its id
        let mut j = first;
        while j > 0 && buf[j - 1].lig_id() == first_id {
            j -= 1;
            if buf[j].lig_comp() == 0 {
                return lookup.skips(gdef, buf[j].id, buf[j].class);
            }
        }
        false
    })
}

/// A matched rule: its input positions, and the (sequence index, lookup) pairs to apply.
pub(crate) struct Match {
    pub positions: Vec<usize>,
    pub records: Vec<(u16, u16)>,
}

/// A rule's nested lookup records, a unit of work each.
fn records(d: &[u8], at: usize, n: usize, work: &Work) -> Option<Vec<(u16, u16)>> {
    if !work.spend(n) {
        return None;
    }
    Some((0..n).filter_map(|k| Some((u16_at(d, at + k * 4)?, u16_at(d, at + k * 4 + 2)?))).collect())
}

/// Tries a contextual subtable (`chained` for GSUB 6 / GPOS 8) at glyph `i`. Each rule tried and
/// each glyph matched is a unit of work.
#[allow(clippy::too_many_arguments, reason = "the table, GDEF, run, lookup and work a lookup step needs, as HarfBuzz's apply context carries them")]
pub(crate) fn apply<B: Glyphs + ?Sized>(buf: &B, i: usize, d: &[u8], s: usize, chained: bool, lookup: &Lookup, gdef: &Gdef, work: &Work) -> Option<Match> {
    let format = u16_at(d, s)?;
    let first = buf[i].id;
    match (format, chained) {
        (3, false) => {
            let count = u16_at(d, s + 2)? as usize;
            let lookups = u16_at(d, s + 4)? as usize;
            if !matches(d, By::Coverage, s, u16_at(d, s + 6)?, first) {
                return None;
            }
            let rest = sequence(buf, i, d, By::Coverage, s, s + 8, count.saturating_sub(1), true, false, lookup, gdef, work)?;
            let mut positions = vec![i];
            positions.extend(rest);
            Some(Match { positions, records: records(d, s + 6 + count * 2, lookups, work)? })
        }
        (3, true) => {
            // As HarfBuzz: the input first, then what comes after it, then before. Looking before
            // passes back over every default-ignorable glyph, so tried first at each glyph of a
            // long run of them (ZWSP, U+2060) it took the run's whole work
            let back = u16_at(d, s + 2)? as usize;
            let back_at = s + 4;
            let mut at = back_at + back * 2;
            let input = u16_at(d, at)? as usize;
            if input == 0 || !matches(d, By::Coverage, s, u16_at(d, at + 2)?, first) {
                return None;
            }
            let rest = sequence(buf, i, d, By::Coverage, s, at + 4, input - 1, true, false, lookup, gdef, work)?;
            at += 2 + input * 2;
            let ahead = u16_at(d, at)? as usize;
            let last = *rest.last().unwrap_or(&i);
            sequence(buf, last, d, By::Coverage, s, at + 2, ahead, true, true, lookup, gdef, work)?;
            sequence(buf, i, d, By::Coverage, s, back_at, back, false, true, lookup, gdef, work)?;
            at += 2 + ahead * 2;
            let n = u16_at(d, at)? as usize;
            let mut positions = vec![i];
            positions.extend(rest);
            Some(Match { positions, records: records(d, at + 2, n, work)? })
        }
        (1 | 2, _) => {
            let index = coverage(d, sub(d, s, s + 2)?, first)?;
            // Format 2 names glyphs by class: one table for the input, and with chaining one each
            // for backtrack and lookahead
            let (by_back, by_input, by_ahead, sets_at) = if format == 1 {
                (By::Glyph, By::Glyph, By::Glyph, s + 4)
            } else if chained {
                (By::Class(sub(d, s, s + 4)), By::Class(sub(d, s, s + 6)), By::Class(sub(d, s, s + 8)), s + 10)
            } else {
                let c = By::Class(sub(d, s, s + 4));
                (c, c, c, s + 6)
            };
            let set_index = match by_input {
                By::Class(t) => class_read(d, t, first)? as usize,
                _ => index,
            };
            let set_count = u16_at(d, sets_at)? as usize;
            if set_index >= set_count {
                return None;
            }
            let set = sub(d, s, sets_at + 2 + set_index * 2)?;
            let rules = u16_at(d, set)? as usize;
            'rules: for r in 0..rules {
                if !work.spend(1) {
                    return None;
                }
                // A rule the font leaves out (a null offset) is, as HarfBuzz reads it, a rule of
                // zeros: the first glyph alone, with nothing before or after it, applying no
                // lookups, which matches and ends the lookup there. One that can't be read
                // matches nothing
                let Some(rule) = offset(d, set, set + 2 + r * 2)? else { return Some(Match { positions: vec![i], records: Vec::new() }) };
                if chained {
                    // The input, what comes after it, then before, as format 3
                    let back = u16_at(d, rule)? as usize;
                    let at = rule + 2 + back * 2;
                    let input = u16_at(d, at)? as usize;
                    let Some(rest) = sequence(buf, i, d, by_input, s, at + 2, input.saturating_sub(1), true, false, lookup, gdef, work) else { continue 'rules };
                    let at = at + 2 + input.saturating_sub(1) * 2;
                    let ahead = u16_at(d, at)? as usize;
                    let last = *rest.last().unwrap_or(&i);
                    if sequence(buf, last, d, by_ahead, s, at + 2, ahead, true, true, lookup, gdef, work).is_none() {
                        continue 'rules;
                    }
                    if sequence(buf, i, d, by_back, s, rule + 2, back, false, true, lookup, gdef, work).is_none() {
                        continue 'rules;
                    }
                    let at = at + 2 + ahead * 2;
                    let n = u16_at(d, at)? as usize;
                    let mut positions = vec![i];
                    positions.extend(rest);
                    return Some(Match { positions, records: records(d, at + 2, n, work)? });
                } else {
                    let input = u16_at(d, rule)? as usize;
                    let n = u16_at(d, rule + 2)? as usize;
                    let Some(rest) = sequence(buf, i, d, by_input, s, rule + 4, input.saturating_sub(1), true, false, lookup, gdef, work) else { continue 'rules };
                    let mut positions = vec![i];
                    positions.extend(rest);
                    return Some(Match { positions, records: records(d, rule + 4 + input.saturating_sub(1) * 2, n, work)? });
                }
            }
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{BASE, MARK};
    use crate::testing::{glyph, words};

    fn work() -> Work {
        Work::new(1 << 20)
    }

    fn lookup(flag: u16) -> Lookup {
        Lookup { kind: 5, flag, mark_set: None, gpos: false, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: Vec::new() }
    }

    #[test]
    fn next_and_prev_pass_over_what_the_lookup_skips() {
        let buf = [glyph(1, BASE), glyph(2, MARK), glyph(3, BASE)];
        let gdef = Gdef::default();
        assert_eq!((next(&buf[..], 0, &lookup(0x08), &gdef, &work(), Want::INPUT), prev(&buf[..], 2, &lookup(0x08), &gdef, &work(), Want::INPUT)), (Some(2), Some(0)));
        assert_eq!((next(&buf[..], 0, &lookup(0), &gdef, &work(), Want::INPUT), next(&buf[..], 2, &lookup(0), &gdef, &work(), Want::INPUT)), (Some(1), None));
    }

    #[test]
    fn a_sequence_by_coverage_matches_across_skipped_marks() {
        // Format 3: glyph 10 then glyph 20, applying lookup 5 at the first
        let mut d = words(&[3, 2, 1, 14, 20, 0, 5]);
        d.extend(words(&[1, 1, 10, 1, 1, 20]));
        let buf = [glyph(10, BASE), glyph(99, MARK), glyph(20, BASE)];
        let m = apply(&buf[..], 0, &d, 0, false, &lookup(0x08), &Gdef::default(), &work()).unwrap();
        assert_eq!((m.positions, m.records), (vec![0, 2], vec![(0, 5)]));
        assert!(apply(&buf[..], 0, &d, 0, false, &lookup(0), &Gdef::default(), &work()).is_none(), "the mark is in the way");
    }

    #[test]
    fn what_comes_before_and_after_passes_over_zwnj_and_the_input_only_in_gpos() {
        use crate::layout::{IGNORABLE, ZWNJ};
        let zwnj = crate::Glyph { ignorable: IGNORABLE | ZWNJ, ..glyph(99, BASE) };
        let gdef = Gdef::default();
        let gpos = Lookup { gpos: true, ..lookup(0) };
        // Chained format 3: after glyph 1, glyph 10, before glyph 2
        let mut d = words(&[3, 1, 20, 1, 26, 1, 32, 1, 0, 7]);
        d.extend(words(&[1, 1, 1, 1, 1, 10, 1, 1, 2]));
        let around = [glyph(1, BASE), zwnj.clone(), glyph(10, BASE), zwnj.clone(), glyph(2, BASE)];
        assert_eq!(apply(&around[..], 2, &d, 0, true, &lookup(0), &gdef, &work()).map(|m| m.positions), Some(vec![2]));
        // Format 3: glyph 10 then 20; ZWNJ between them stops GSUB, not GPOS
        let mut d = words(&[3, 2, 1, 14, 20, 0, 5]);
        d.extend(words(&[1, 1, 10, 1, 1, 20]));
        let input = [glyph(10, BASE), zwnj, glyph(20, BASE)];
        assert!(apply(&input[..], 0, &d, 0, false, &lookup(0), &gdef, &work()).is_none());
        assert_eq!(apply(&input[..], 0, &d, 0, false, &gpos, &gdef, &work()).map(|m| m.positions), Some(vec![0, 2]));
        // A default-ignorable glyph a rule asks for is matched, not passed over
        let wj = crate::Glyph { ignorable: IGNORABLE, ..glyph(20, BASE) };
        let asked = [glyph(10, BASE), wj];
        assert_eq!(apply(&asked[..], 0, &d, 0, false, &lookup(0), &gdef, &work()).map(|m| m.positions), Some(vec![0, 1]));
    }

    #[test]
    fn a_chained_sequence_checks_what_comes_before_and_after() {
        // Chained format 3: after glyph 1, glyph 10, before glyph 2, applying lookup 7
        let mut d = words(&[3, 1, 20, 1, 26, 1, 32, 1, 0, 7]);
        d.extend(words(&[1, 1, 1, 1, 1, 10, 1, 1, 2]));
        let gdef = Gdef::default();
        let ok = [glyph(1, BASE), glyph(10, BASE), glyph(2, BASE)];
        let m = apply(&ok[..], 1, &d, 0, true, &lookup(0), &gdef, &work()).unwrap();
        assert_eq!((m.positions, m.records), (vec![1], vec![(0, 7)]));
        let wrong_after = [glyph(1, BASE), glyph(10, BASE), glyph(3, BASE)];
        assert!(apply(&wrong_after[..], 1, &d, 0, true, &lookup(0), &gdef, &work()).is_none());
        assert!(apply(&ok[1..], 0, &d, 0, true, &lookup(0), &gdef, &work()).is_none(), "nothing before it");
    }

    #[test]
    fn a_class_table_or_rule_that_cannot_be_read_matches_nothing() {
        let gdef = Gdef::default();
        let set = |d: &[u8], at: usize, v: u16| {
            let mut d = d.to_vec();
            d[at * 2..at * 2 + 2].copy_from_slice(&v.to_be_bytes());
            d
        };
        // As above, with a class table past the subtable (unlike one left out, it isn't every
        // glyph class 0): chained format 2's backtrack (word 2) or input (word 3) table, and
        // format 2's (word 2)
        let chained = words(&[2, 34, 0, 0, 0, 1, 14, 1, 4, 1, 0, 1, 1, 0, 1, 0, 7, 1, 1, 10]);
        let around = [glyph(1, BASE), glyph(10, BASE), glyph(2, BASE)];
        assert!(apply(&around[..], 1, &chained, 0, true, &lookup(0), &gdef, &work()).is_some());
        for at in [2, 3] {
            assert!(apply(&around[..], 1, &set(&chained, at, 200), 0, true, &lookup(0), &gdef, &work()).is_none(), "{at}");
        }
        let plain = words(&[2, 24, 0, 1, 10, 1, 4, 2, 1, 0, 0, 7, 1, 1, 10]);
        let input = [glyph(10, BASE), glyph(20, BASE)];
        assert!(apply(&input[..], 0, &plain, 0, false, &lookup(0), &gdef, &work()).is_some());
        assert!(apply(&input[..], 0, &set(&plain, 2, 200), 0, false, &lookup(0), &gdef, &work()).is_none());
        // Format 1 with a rule set (at 14) counting a rule whose offset is past the subtable:
        // unlike one left out, it doesn't match glyph 10 alone
        let d = words(&[1, 8, 1, 14, 1, 1, 10, 1]);
        for chained in [false, true] {
            assert!(apply(&input[..], 0, &d, 0, chained, &lookup(0), &gdef, &work()).is_none(), "{chained}");
        }
    }

    #[test]
    fn a_class_table_the_font_leaves_out_classes_every_glyph_0() {
        let gdef = Gdef::default();
        // Chained format 2 with no backtrack, input or lookahead class table: glyph 10 with any
        // glyph before and after it (class 0), applying lookup 7
        let d = words(&[2, 34, 0, 0, 0, 1, 14, 1, 4, 1, 0, 1, 1, 0, 1, 0, 7, 1, 1, 10]);
        let around = [glyph(1, BASE), glyph(10, BASE), glyph(2, BASE)];
        let m = apply(&around[..], 1, &d, 0, true, &lookup(0), &gdef, &work()).unwrap();
        assert_eq!((m.positions, m.records), (vec![1], vec![(0, 7)]));
        assert!(apply(&around[1..], 0, &d, 0, true, &lookup(0), &gdef, &work()).is_none(), "nothing before it");
        // Format 2 with no class table: glyph 10 then any glyph
        let d = words(&[2, 24, 0, 1, 10, 1, 4, 2, 1, 0, 0, 7, 1, 1, 10]);
        let input = [glyph(10, BASE), glyph(20, BASE)];
        let m = apply(&input[..], 0, &d, 0, false, &lookup(0), &gdef, &work()).unwrap();
        assert_eq!((m.positions, m.records), (vec![0, 1], vec![(0, 7)]));
    }

    #[test]
    fn a_rule_the_font_leaves_out_matches_the_first_glyph_and_applies_nothing() {
        // Format 1 (and chained): glyph 10 then 20, applying lookup 7, after a rule whose offset
        // is 0. HarfBuzz reads that as a rule of zeros, which matches glyph 10 alone and ends
        // the lookup there
        let buf = [glyph(10, BASE), glyph(20, BASE)];
        let gdef = Gdef::default();
        for (chained, rule) in [(false, words(&[2, 1, 20, 0, 7])), (true, words(&[0, 2, 20, 0, 1, 0, 7]))] {
            let mut real = words(&[1, 8, 1, 14, 1, 1, 10, 1, 4]);
            real.extend(&rule);
            let m = apply(&buf[..], 0, &real, 0, chained, &lookup(0), &gdef, &work()).unwrap();
            assert_eq!((m.positions, m.records), (vec![0, 1], vec![(0, 7)]), "{chained}");
            let mut null_first = words(&[1, 8, 1, 14, 1, 1, 10, 2, 0, 6]);
            null_first.extend(&rule);
            let m = apply(&buf[..], 0, &null_first, 0, chained, &lookup(0), &gdef, &work()).unwrap();
            assert_eq!((m.positions, m.records), (vec![0], vec![]), "{chained}");
        }
    }

}
