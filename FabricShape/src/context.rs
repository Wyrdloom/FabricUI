//! Contextual lookups (GSUB 5 and 6, GPOS 7 and 8): a sequence of glyphs, with glyphs before and
//! after it, matched by glyph, class or coverage, then nested lookups applied at its positions.

use crate::Glyph;
use crate::layout::{Gdef, Lookup, class, coverage, sub, u16_at};

/// The next glyph after `i` the lookup doesn't skip.
pub(crate) fn next(buf: &[Glyph], mut i: usize, lookup: &Lookup, gdef: &Gdef) -> Option<usize> {
    loop {
        i += 1;
        let g = buf.get(i)?;
        if !lookup.skips(gdef, g.id, g.class) {
            return Some(i);
        }
    }
}

/// The glyph before `i` the lookup doesn't skip.
pub(crate) fn prev(buf: &[Glyph], mut i: usize, lookup: &Lookup, gdef: &Gdef) -> Option<usize> {
    loop {
        i = i.checked_sub(1)?;
        let g = &buf[i];
        if !lookup.skips(gdef, g.id, g.class) {
            return Some(i);
        }
    }
}

/// How a rule names a glyph: by id, by class, or by coverage table.
#[derive(Clone, Copy)]
enum By {
    Glyph,
    Class(usize),
    Coverage,
}

fn matches(d: &[u8], by: By, base: usize, value: u16, glyph: u16) -> bool {
    match by {
        By::Glyph => value == glyph,
        By::Class(table) => class(d, table, glyph) == value,
        By::Coverage => coverage(d, base + value as usize, glyph).is_some(),
    }
}

/// Matches `count` values (read at `values`, 2 bytes each) going forward (or back) from `i`.
#[allow(clippy::too_many_arguments)]
fn sequence(buf: &[Glyph], i: usize, d: &[u8], by: By, base: usize, values: usize, count: usize, forward: bool, lookup: &Lookup, gdef: &Gdef) -> Option<Vec<usize>> {
    let mut at = i;
    let mut out = Vec::with_capacity(count);
    for k in 0..count {
        at = if forward { next(buf, at, lookup, gdef)? } else { prev(buf, at, lookup, gdef)? };
        if !matches(d, by, base, u16_at(d, values + k * 2)?, buf[at].id) {
            return None;
        }
        out.push(at);
    }
    Some(out)
}

/// A matched rule: its input positions, and the (sequence index, lookup) pairs to apply.
pub(crate) struct Match {
    pub positions: Vec<usize>,
    pub records: Vec<(u16, u16)>,
}

fn records(d: &[u8], at: usize, n: usize) -> Vec<(u16, u16)> {
    (0..n).filter_map(|k| Some((u16_at(d, at + k * 4)?, u16_at(d, at + k * 4 + 2)?))).collect()
}

/// Tries a contextual subtable (`chained` for GSUB 6 / GPOS 8) at glyph `i`.
pub(crate) fn apply(buf: &[Glyph], i: usize, d: &[u8], s: usize, chained: bool, lookup: &Lookup, gdef: &Gdef) -> Option<Match> {
    let format = u16_at(d, s)?;
    let first = buf[i].id;
    match (format, chained) {
        (3, false) => {
            let count = u16_at(d, s + 2)? as usize;
            let lookups = u16_at(d, s + 4)? as usize;
            if !matches(d, By::Coverage, s, u16_at(d, s + 6)?, first) {
                return None;
            }
            let rest = sequence(buf, i, d, By::Coverage, s, s + 8, count.saturating_sub(1), true, lookup, gdef)?;
            let mut positions = vec![i];
            positions.extend(rest);
            Some(Match { positions, records: records(d, s + 6 + count * 2, lookups) })
        }
        (3, true) => {
            let back = u16_at(d, s + 2)? as usize;
            let mut at = s + 4;
            sequence(buf, i, d, By::Coverage, s, at, back, false, lookup, gdef)?;
            at += back * 2;
            let input = u16_at(d, at)? as usize;
            if input == 0 || !matches(d, By::Coverage, s, u16_at(d, at + 2)?, first) {
                return None;
            }
            let rest = sequence(buf, i, d, By::Coverage, s, at + 4, input - 1, true, lookup, gdef)?;
            at += 2 + input * 2;
            let ahead = u16_at(d, at)? as usize;
            let last = *rest.last().unwrap_or(&i);
            sequence(buf, last, d, By::Coverage, s, at + 2, ahead, true, lookup, gdef)?;
            at += 2 + ahead * 2;
            let n = u16_at(d, at)? as usize;
            let mut positions = vec![i];
            positions.extend(rest);
            Some(Match { positions, records: records(d, at + 2, n) })
        }
        (1 | 2, _) => {
            let index = coverage(d, sub(d, s, s + 2)?, first)?;
            // Format 2 names glyphs by class: one table for the input, and with chaining one each
            // for backtrack and lookahead
            let (by_back, by_input, by_ahead, sets_at) = if format == 1 {
                (By::Glyph, By::Glyph, By::Glyph, s + 4)
            } else if chained {
                (By::Class(sub(d, s, s + 4)?), By::Class(sub(d, s, s + 6)?), By::Class(sub(d, s, s + 8)?), s + 10)
            } else {
                let c = By::Class(sub(d, s, s + 4)?);
                (c, c, c, s + 6)
            };
            let set_index = match by_input {
                By::Class(t) => class(d, t, first) as usize,
                _ => index,
            };
            let set_count = u16_at(d, sets_at)? as usize;
            if set_index >= set_count {
                return None;
            }
            let set = sub(d, s, sets_at + 2 + set_index * 2)?;
            let rules = u16_at(d, set)? as usize;
            'rules: for r in 0..rules {
                let Some(rule) = sub(d, set, set + 2 + r * 2) else { continue };
                if chained {
                    let back = u16_at(d, rule)? as usize;
                    if sequence(buf, i, d, by_back, s, rule + 2, back, false, lookup, gdef).is_none() {
                        continue 'rules;
                    }
                    let at = rule + 2 + back * 2;
                    let input = u16_at(d, at)? as usize;
                    let Some(rest) = sequence(buf, i, d, by_input, s, at + 2, input.saturating_sub(1), true, lookup, gdef) else { continue 'rules };
                    let at = at + 2 + input.saturating_sub(1) * 2;
                    let ahead = u16_at(d, at)? as usize;
                    let last = *rest.last().unwrap_or(&i);
                    if sequence(buf, last, d, by_ahead, s, at + 2, ahead, true, lookup, gdef).is_none() {
                        continue 'rules;
                    }
                    let at = at + 2 + ahead * 2;
                    let n = u16_at(d, at)? as usize;
                    let mut positions = vec![i];
                    positions.extend(rest);
                    return Some(Match { positions, records: records(d, at + 2, n) });
                } else {
                    let input = u16_at(d, rule)? as usize;
                    let n = u16_at(d, rule + 2)? as usize;
                    let Some(rest) = sequence(buf, i, d, by_input, s, rule + 4, input.saturating_sub(1), true, lookup, gdef) else { continue 'rules };
                    let mut positions = vec![i];
                    positions.extend(rest);
                    return Some(Match { positions, records: records(d, rule + 4 + input.saturating_sub(1) * 2, n) });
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

    fn lookup(flag: u16) -> Lookup {
        Lookup { kind: 5, flag, mark_set: None, subtables: Vec::new() }
    }

    #[test]
    fn next_and_prev_pass_over_what_the_lookup_skips() {
        let buf = vec![glyph(1, BASE), glyph(2, MARK), glyph(3, BASE)];
        let gdef = Gdef::default();
        assert_eq!((next(&buf, 0, &lookup(0x08), &gdef), prev(&buf, 2, &lookup(0x08), &gdef)), (Some(2), Some(0)));
        assert_eq!((next(&buf, 0, &lookup(0), &gdef), next(&buf, 2, &lookup(0), &gdef)), (Some(1), None));
    }

    #[test]
    fn a_sequence_by_coverage_matches_across_skipped_marks() {
        // Format 3: glyph 10 then glyph 20, applying lookup 5 at the first
        let mut d = words(&[3, 2, 1, 14, 20, 0, 5]);
        d.extend(words(&[1, 1, 10, 1, 1, 20]));
        let buf = vec![glyph(10, BASE), glyph(99, MARK), glyph(20, BASE)];
        let m = apply(&buf, 0, &d, 0, false, &lookup(0x08), &Gdef::default()).unwrap();
        assert_eq!((m.positions, m.records), (vec![0, 2], vec![(0, 5)]));
        assert!(apply(&buf, 0, &d, 0, false, &lookup(0), &Gdef::default()).is_none(), "the mark is in the way");
    }

    #[test]
    fn a_chained_sequence_checks_what_comes_before_and_after() {
        // Chained format 3: after glyph 1, glyph 10, before glyph 2, applying lookup 7
        let mut d = words(&[3, 1, 20, 1, 26, 1, 32, 1, 0, 7]);
        d.extend(words(&[1, 1, 1, 1, 1, 10, 1, 1, 2]));
        let gdef = Gdef::default();
        let ok = vec![glyph(1, BASE), glyph(10, BASE), glyph(2, BASE)];
        let m = apply(&ok, 1, &d, 0, true, &lookup(0), &gdef).unwrap();
        assert_eq!((m.positions, m.records), (vec![1], vec![(0, 7)]));
        let wrong_after = vec![glyph(1, BASE), glyph(10, BASE), glyph(3, BASE)];
        assert!(apply(&wrong_after, 1, &d, 0, true, &lookup(0), &gdef).is_none());
        assert!(apply(&ok[1..], 0, &d, 0, true, &lookup(0), &gdef).is_none(), "nothing before it");
    }
}
