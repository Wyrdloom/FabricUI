//! Glyph substitution (GSUB): single, multiple, alternate, ligature, contextual and reverse
//! chaining lookups.

use crate::context::{self, next};
use crate::layout::{Gdef, Lookup, Table, coverage, i16_at, sub, u16_at};
use crate::{Glyph, MAX_GLYPHS, Work};

const EXTENSION: u16 = 7;

/// Applies lookup `index` to the glyphs whose mask meets `mask`.
pub(crate) fn apply_lookup(t: &Table, gdef: &Gdef, buf: &mut Vec<Glyph>, index: u16, mask: u32, work: &Work) {
    let Some(lookup) = t.lookup(index, EXTENSION) else { return };
    if lookup.kind == 8 {
        // Reverse chaining: from the end, one glyph at a time
        for i in (0..buf.len()).rev() {
            if buf[i].mask & mask != 0 && !lookup.skips(gdef, buf[i].id, buf[i].class) {
                for &s in &lookup.subtables {
                    if reverse(t.data, s, buf, i, &lookup, gdef) {
                        break;
                    }
                }
            }
        }
        return;
    }
    let mut i = 0;
    while i < buf.len() {
        if buf[i].mask & mask != 0 && !lookup.skips(gdef, buf[i].id, buf[i].class)
            && let Some(after) = apply_at(t, gdef, buf, i, &lookup, 0, work) {
                i = after;
                continue;
            }
        i += 1;
    }
}

/// Applies `lookup` at glyph `i`: where to carry on after it, when it applied.
fn apply_at(t: &Table, gdef: &Gdef, buf: &mut Vec<Glyph>, i: usize, lookup: &Lookup, depth: u8, work: &Work) -> Option<usize> {
    if !work.spend(1) {
        return None;
    }
    let d = t.data;
    for &s in &lookup.subtables {
        let glyph = buf[i].id;
        let applied = match lookup.kind {
            1 => single(d, s, glyph).map(|g| {
                buf[i].id = g;
                buf[i].class = gdef.class(g);
                i + 1
            }),
            2 | 3 => {
                let Some(k) = coverage(d, sub(d, s, s + 2).unwrap_or(0), glyph) else { continue };
                let Some(seq) = sub(d, s, s + 6 + k * 2) else { continue };
                let n = u16_at(d, seq).unwrap_or(0) as usize;
                let glyphs: Vec<u16> = if lookup.kind == 3 {
                    // An alternate: the first
                    u16_at(d, seq + 2).into_iter().take(n.min(1)).collect()
                } else {
                    (0..n).filter_map(|j| u16_at(d, seq + 2 + j * 2)).collect()
                };
                if glyphs.is_empty() || buf.len() + glyphs.len() > MAX_GLYPHS {
                    continue;
                }
                let template = buf[i].clone();
                buf.splice(i..=i, glyphs.iter().map(|&g| Glyph { id: g, class: gdef.class(g), ..template.clone() }));
                Some(i + glyphs.len())
            }
            4 => ligature(d, s, buf, i, lookup, gdef),
            5 | 6 => {
                let Some(m) = context::apply(buf, i, d, s, lookup.kind == 6, lookup, gdef) else { continue };
                Some(nested(t, gdef, buf, m, depth, work))
            }
            _ => None,
        };
        if applied.is_some() {
            return applied;
        }
    }
    None
}

/// Applies a contextual match's nested lookups at its positions; where to carry on.
fn nested(t: &Table, gdef: &Gdef, buf: &mut Vec<Glyph>, m: context::Match, depth: u8, work: &Work) -> usize {
    let mut positions = m.positions;
    let mut end = positions.last().map_or(0, |p| p + 1);
    if depth < 6 {
        for (seq, lookup_index) in m.records {
            if !work.spend(1) {
                break;
            }
            let Some(&at) = positions.get(seq as usize) else { continue };
            let Some(lookup) = t.lookup(lookup_index, EXTENSION) else { continue };
            if at >= buf.len() {
                continue;
            }
            let before = buf.len();
            apply_at(t, gdef, buf, at, &lookup, depth + 1, work);
            // Glyphs added or taken out move the positions after this one
            let delta = buf.len() as isize - before as isize;
            if delta != 0 {
                for p in positions.iter_mut().filter(|p| **p > at) {
                    *p = (*p as isize + delta).max(at as isize) as usize;
                }
                end = (end as isize + delta).max(at as isize + 1) as usize;
            }
        }
    }
    end.min(buf.len()).max(1)
}

fn single(d: &[u8], s: usize, glyph: u16) -> Option<u16> {
    let k = coverage(d, sub(d, s, s + 2)?, glyph)?;
    match u16_at(d, s)? {
        1 => Some((glyph as i32 + i16_at(d, s + 4)? as i32) as u16),
        2 => u16_at(d, s + 6 + k * 2),
        _ => None,
    }
}

fn ligature(d: &[u8], s: usize, buf: &mut Vec<Glyph>, i: usize, lookup: &Lookup, gdef: &Gdef) -> Option<usize> {
    let k = coverage(d, sub(d, s, s + 2)?, buf[i].id)?;
    let set = sub(d, s, s + 6 + k * 2)?;
    let count = u16_at(d, set)? as usize;
    for l in 0..count {
        let Some(lig) = sub(d, set, set + 2 + l * 2) else { continue };
        let glyph = u16_at(d, lig)?;
        let parts = u16_at(d, lig + 2)? as usize;
        let mut at = i;
        let mut matched = Vec::with_capacity(parts);
        let mut ok = true;
        for c in 1..parts {
            match next(buf, at, lookup, gdef) {
                Some(n) if Some(buf[n].id) == u16_at(d, lig + 4 + (c - 1) * 2) => {
                    matched.push(n);
                    at = n;
                }
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            continue;
        }
        // The ligature takes the first glyph's place; the others go, and marks skipped between
        // them stay, after it, each remembering the letter it was on
        let last = *matched.last().unwrap_or(&i);
        for (j, g) in buf.iter_mut().enumerate().take(last).skip(i + 1) {
            if !matched.contains(&j) && g.class == crate::layout::MARK {
                g.component = Some(matched.iter().filter(|&&m| m < j).count() as u8);
            }
        }
        let cluster = buf[i].cluster.min(matched.iter().map(|&m| buf[m].cluster).min().unwrap_or(usize::MAX));
        buf[i].id = glyph;
        buf[i].class = match gdef.class(glyph) {
            0 => crate::layout::LIGATURE,
            c => c,
        };
        buf[i].cluster = cluster;
        buf[i].components = parts as u8;
        for &m in matched.iter().rev() {
            buf.remove(m);
        }
        return Some(i + 1);
    }
    None
}

/// Reverse chaining single substitution, at glyph `i`.
fn reverse(d: &[u8], s: usize, buf: &mut [Glyph], i: usize, lookup: &Lookup, gdef: &Gdef) -> bool {
    let inner = || -> Option<u16> {
        let k = coverage(d, sub(d, s, s + 2)?, buf[i].id)?;
        let back = u16_at(d, s + 4)? as usize;
        let mut at = i;
        for b in 0..back {
            at = context::prev(buf, at, lookup, gdef)?;
            coverage(d, sub(d, s, s + 6 + b * 2)?, buf[at].id)?;
        }
        let ahead_at = s + 6 + back * 2;
        let ahead = u16_at(d, ahead_at)? as usize;
        let mut at = i;
        for a in 0..ahead {
            at = next(buf, at, lookup, gdef)?;
            coverage(d, sub(d, s, ahead_at + 2 + a * 2)?, buf[at].id)?;
        }
        let subs_at = ahead_at + 2 + ahead * 2;
        u16_at(d, subs_at + 2 + k * 2)
    };
    match inner() {
        Some(g) => {
            buf[i].id = g;
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{BASE, LIGATURE};
    use crate::testing::{glyph, words};

    #[test]
    fn single_substitution_by_delta_and_by_list() {
        // Format 1: glyph 5 moves by +3
        let delta = words(&[1, 6, 3, 1, 1, 5]);
        assert_eq!((single(&delta, 0, 5), single(&delta, 0, 6)), (Some(8), None));
        // Format 2: glyphs 4 and 9 become 40 and 90
        let list = words(&[2, 10, 2, 40, 90, 1, 2, 4, 9]);
        assert_eq!((single(&list, 0, 9), single(&list, 0, 4)), (Some(90), Some(40)));
    }

    #[test]
    fn a_ligature_replaces_its_parts_and_keeps_the_first_cluster() {
        // f (1) + i (2) becomes fi (50)
        let d = words(&[1, 8, 1, 14, 1, 1, 1, 1, 4, 50, 2, 2]);
        let lookup = Lookup { kind: 4, flag: 0, mark_set: None, subtables: vec![0] };
        let mut buf = vec![glyph(1, BASE), glyph(2, BASE), glyph(3, BASE)];
        buf[1].cluster = 1;
        buf[2].cluster = 2;
        assert_eq!(ligature(&d, 0, &mut buf, 0, &lookup, &Gdef::default()), Some(1));
        assert_eq!(buf.iter().map(|g| (g.id, g.cluster)).collect::<Vec<_>>(), vec![(50, 0), (3, 2)]);
        assert_eq!((buf[0].class, buf[0].components), (LIGATURE, 2));
        // A mark between the parts stays, and remembers it was on the first letter
        let marks_skipped = Lookup { kind: 4, flag: 0x08, mark_set: None, subtables: vec![0] };
        let mut with_mark = vec![glyph(1, BASE), glyph(9, crate::layout::MARK), glyph(2, BASE)];
        ligature(&d, 0, &mut with_mark, 0, &marks_skipped, &Gdef::default()).unwrap();
        assert_eq!(with_mark.iter().map(|g| (g.id, g.component)).collect::<Vec<_>>(), vec![(50, None), (9, Some(0))]);
        // f followed by something else stays as it is
        let mut other = vec![glyph(1, BASE), glyph(3, BASE)];
        assert_eq!(ligature(&d, 0, &mut other, 0, &lookup, &Gdef::default()), None);
        assert_eq!(other[0].id, 1);
    }

    #[test]
    fn reverse_chaining_looks_at_its_neighbours() {
        // Glyph 7 becomes 70 when glyph 8 follows (no glyphs checked before)
        let mut d = words(&[1, 14, 0, 1, 20, 1, 70]);
        d.extend(words(&[1, 1, 7, 1, 1, 8]));
        let lookup = Lookup { kind: 8, flag: 0, mark_set: None, subtables: vec![0] };
        let mut buf = vec![glyph(7, BASE), glyph(8, BASE)];
        assert!(reverse(&d, 0, &mut buf, 0, &lookup, &Gdef::default()));
        assert_eq!(buf[0].id, 70);
        let mut alone = vec![glyph(7, BASE)];
        assert!(!reverse(&d, 0, &mut alone, 0, &lookup, &Gdef::default()));
    }

    #[test]
    fn a_lookup_that_calls_itself_over_and_over_stops_when_the_runs_work_is_spent() {
        // Lookup 0: a contextual lookup on glyph 5 whose 20 records each apply lookup 0 again,
        // which nested 6 deep would be 64 million calls
        const K: i32 = 20;
        let mut d = words(&[1, 0, 0, 0, 10, 1, 4, 5, 0, 1, 8, 3, 1, K, 8 + 4 * K]);
        for _ in 0..K {
            d.extend(words(&[0, 0]));
        }
        d.extend(words(&[1, 1, 5]));
        let t = Table::parse(&d).unwrap();
        let work = Work::new(10_000);
        let mut buf = vec![glyph(5, BASE)];
        apply_lookup(&t, &Gdef::default(), &mut buf, 0, 1, &work);
        assert!(!work.spend(1), "it ran until the work was spent, then stopped");
        assert_eq!(buf[0].id, 5);
    }
}
