//! Glyph substitution (GSUB): single, multiple, alternate, ligature, contextual and reverse
//! chaining lookups.

use crate::buffer::Run;
use crate::context::{self, Want, next};
use crate::layout::{BASE, Gdef, LIGATURE, Lookup, Table, coverage, i16_at, offset, sub, u16_at};
use crate::{Formed, Glyph, Work};

const EXTENSION: u16 = 7;

/// Applies lookup `index` to the glyphs whose mask meets `mask`. Each glyph passed over is a unit
/// of work, as is each subtable tried and each step `apply_at` takes.
/// `auto_zwj` says whether its input passes over ZWJ (its features aren't "manual ZWJ").
pub(crate) fn apply_lookup(t: &Table, gdef: &Gdef, buf: &mut Run<'_>, index: u16, mask: u32, auto_zwj: bool, work: &Work) {
    let Some(mut lookup) = t.lookup(index, EXTENSION, work) else { return };
    lookup.auto_zwj = auto_zwj;
    if lookup.kind == 8 {
        // Reverse chaining: from the end, one glyph at a time
        for i in (0..buf.len()).rev() {
            if !work.spend(1) {
                return;
            }
            if buf[i].mask & mask != 0 && !lookup.skips(gdef, buf[i].id, buf[i].class) {
                for &s in &lookup.subtables {
                    if !work.spend(1) {
                        return;
                    }
                    if reverse(t.data, s, buf, i, &lookup, gdef, work) {
                        break;
                    }
                }
            }
        }
        return;
    }
    let mut i = 0;
    while i < buf.len() {
        if !work.spend(1) {
            return;
        }
        if buf[i].mask & mask != 0 && !lookup.skips(gdef, buf[i].id, buf[i].class)
            && let Some(after) = apply_at(t, gdef, buf, i, &lookup, 0, work) {
                i = after;
                continue;
            }
        i += 1;
    }
}

/// Marks glyph `g` as one a substitution put in place: no longer a default-ignorable character,
/// to lookups or to drawing, so it's drawn and takes its advance, as in HarfBuzz (a Mongolian
/// variation selector a lookup replaced with itself, say). Other characters Fabric Shape hides
/// (Hangul fillers) stay hidden.
fn substituted(g: &mut Glyph) {
    if g.ignorable != 0 {
        g.hidden = false;
    }
    g.ignorable = 0;
}

/// Applies `lookup` at glyph `i`: where to carry on after it, when it applied.
fn apply_at(t: &Table, gdef: &Gdef, buf: &mut Run<'_>, i: usize, lookup: &Lookup, depth: u8, work: &Work) -> Option<usize> {
    let d = t.data;
    for &s in &lookup.subtables {
        if !work.spend(1) {
            return None;
        }
        let glyph = buf[i].id;
        let applied = match lookup.kind {
            1 => single(d, s, glyph).map(|g| {
                buf[i].id = g;
                buf[i].class = gdef.class_or(g, buf[i].class);
                substituted(&mut buf[i]);
                i + 1
            }),
            2 | 3 => {
                // Format 1 alone. A coverage index past the sequences or alternate sets, or one
                // the font leaves out (a null offset), is an empty one, as HarfBuzz reads them
                if u16_at(d, s) != Some(1) {
                    continue;
                }
                let Some(k) = sub(d, s, s + 2).and_then(|c| coverage(d, c, glyph)) else { continue };
                // What can't be read applies nothing
                let Some(listed) = within(d, s + 4, k) else { continue };
                let seq = if listed {
                    let Some(seq) = offset(d, s, s + 6 + k * 2) else { continue };
                    seq
                } else {
                    None
                };
                let (seq, n) = match seq {
                    Some(seq) => {
                        let Some(n) = u16_at(d, seq) else { continue };
                        (seq, n as usize)
                    }
                    None => (0, 0),
                };
                if !work.spend(n) {
                    return None;
                }
                let read: Option<Vec<u16>> = if lookup.kind == 3 {
                    // An alternate: the first
                    (0..n.min(1)).map(|_| u16_at(d, seq + 2)).collect()
                } else {
                    (0..n).map(|j| u16_at(d, seq + 2 + j * 2)).collect()
                };
                let Some(glyphs) = read else { continue };
                if glyphs.is_empty() {
                    // A sequence of no glyphs deletes the glyph (an alternate set of none does
                    // nothing)
                    if lookup.kind == 3 {
                        continue;
                    }
                    delete(buf, i, work);
                    return Some(i);
                }
                if !buf.may_become(glyphs.len()) {
                    continue;
                }
                let mut template = buf[i].clone();
                substituted(&mut template);
                if glyphs.len() == 1 {
                    // One for one, as a single substitution (HarfBuzz doesn't count it a multiple)
                    template.id = glyphs[0];
                    template.class = gdef.class_or(glyphs[0], template.class);
                    buf.replace(i, [template]);
                    return Some(i + 1);
                }
                // As HarfBuzz: without GDEF classes the glyphs of a ligature are taken for bases;
                // each is numbered in the sequence unless the glyph had a ligature id (a ligature
                // of letters, or a mark on one of its letters), which they keep
                let guess = if template.class == LIGATURE { BASE } else { template.class };
                let numbered = template.formed != Formed::Ligature && template.component.is_none();
                buf.replace(i, glyphs.iter().enumerate().map(|(k, &g)| Glyph {
                    id: g,
                    class: gdef.class_or(g, guess),
                    formed: if numbered { Formed::Part((k & 0x0f) as u8) } else { template.formed },
                    ..template.clone()
                }));
                Some(i + glyphs.len())
            }
            4 => ligature(d, s, buf, i, lookup, gdef, work),
            5 | 6 => {
                let Some(m) = context::apply(&*buf, i, d, s, lookup.kind == 6, lookup, gdef, work) else { continue };
                Some(nested(t, gdef, buf, m, depth, lookup.auto_zwj, work))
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
/// Nested lookups pass over ZWJ as the lookup they're applied from does (`auto_zwj`).
fn nested(t: &Table, gdef: &Gdef, buf: &mut Run<'_>, m: context::Match, depth: u8, auto_zwj: bool, work: &Work) -> usize {
    let mut positions = m.positions;
    let mut end = positions.last().map_or(0, |p| p + 1);
    if depth < 6 {
        for (seq, lookup_index) in m.records {
            if !work.spend(1) {
                break;
            }
            let Some(&at) = positions.get(seq as usize) else { continue };
            let Some(mut lookup) = t.lookup(lookup_index, EXTENSION, work) else { continue };
            lookup.auto_zwj = auto_zwj;
            if at >= buf.len() {
                continue;
            }
            let before = buf.len();
            apply_at(t, gdef, buf, at, &lookup, depth + 1, work);
            // Glyphs added or taken out move the positions after this one
            let delta = buf.len() as isize - before as isize;
            if delta != 0 {
                if !work.spend(positions.len()) {
                    break;
                }
                for p in positions.iter_mut().filter(|p| **p > at) {
                    *p = (*p as isize + delta).max(at as isize) as usize;
                }
                end = (end as isize + delta).max(at as isize + 1) as usize;
            }
        }
    }
    end.min(buf.len()).max(1)
}

/// Takes glyph `i` out, as a multiple substitution of no glyphs does. Its characters join a
/// neighbour's cluster, as HarfBuzz's do: the glyphs before it (or, first in the run, after it)
/// that share one cluster take the lower of the two, so no character is left without a glyph.
fn delete(buf: &mut Run<'_>, i: usize, work: &Work) {
    let cluster = buf[i].cluster;
    let shared = (i > 0 && buf[i - 1].cluster == cluster) || (i + 1 < buf.len() && buf[i + 1].cluster == cluster);
    if !shared {
        let len = buf.len();
        let next = |j: usize| if i > 0 { j.checked_sub(1) } else { Some(j + 1).filter(|&j| j < len) };
        if let Some(first) = next(i) {
            let other = buf[first].cluster;
            if cluster < other {
                let mut j = Some(first);
                while let Some(k) = j.filter(|&k| buf[k].cluster == other) {
                    if !work.spend(1) {
                        break;
                    }
                    buf[k].cluster = cluster;
                    j = next(k);
                }
            }
        }
    }
    buf.remove(i);
}

/// Whether `index` is within the array whose count is at `count` (past it, HarfBuzz reads a
/// record or offset of zeros: most often applying nothing).
pub(crate) fn in_array(d: &[u8], count: usize, index: usize) -> bool {
    within(d, count, index) == Some(true)
}

/// `in_array`, None when the count can't be read: where past the array is an empty record that
/// does something, a count that can't be read must apply nothing instead.
pub(crate) fn within(d: &[u8], count: usize, index: usize) -> Option<bool> {
    u16_at(d, count).map(|n| index < n as usize)
}

fn single(d: &[u8], s: usize, glyph: u16) -> Option<u16> {
    let k = coverage(d, sub(d, s, s + 2)?, glyph)?;
    match u16_at(d, s)? {
        1 => Some((glyph as i32 + i16_at(d, s + 4)? as i32) as u16),
        2 if in_array(d, s + 4, k) => u16_at(d, s + 6 + k * 2),
        _ => None,
    }
}

/// A ligature at glyph `i`: each ligature tried is a unit of work, as is each glyph its
/// components are looked for in.
fn ligature(d: &[u8], s: usize, buf: &mut Run<'_>, i: usize, lookup: &Lookup, gdef: &Gdef, work: &Work) -> Option<usize> {
    if u16_at(d, s)? != 1 {
        return None;
    }
    let k = coverage(d, sub(d, s, s + 2)?, buf[i].id).filter(|&k| in_array(d, s + 4, k))?;
    let set = sub(d, s, s + 6 + k * 2)?;
    let count = u16_at(d, set)? as usize;
    for l in 0..count {
        if !work.spend(1) {
            return None;
        }
        let Some(lig) = sub(d, set, set + 2 + l * 2) else { continue };
        let glyph = u16_at(d, lig)?;
        let parts = u16_at(d, lig + 2)? as usize;
        // A ligature of no parts is never formed (HarfBuzz tries the next)
        if parts == 0 {
            continue;
        }
        let mut at = i;
        let mut matched = Vec::new();
        let mut ok = true;
        for c in 1..parts {
            let part = u16_at(d, lig + 4 + (c - 1) * 2);
            let wanted = |g: u16| Some(g) == part;
            match next(&*buf, at, lookup, gdef, work, Want { context: false, glyph: Some(&wanted) }) {
                Some(n) if Some(buf[n].id) == part => {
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
        // them stay, after it, each remembering the letter it was on (how many parts came
        // before it; `matched` is in order)
        let last = *matched.last().unwrap_or(&i);
        // Only a ligature of letters, not of marks or of a letter and its marks, keeps which of
        // its letters a mark was on (as HarfBuzz gives only those a ligature id)
        let mark = |k: usize| buf[k].class == crate::layout::MARK;
        let of_letters = !matched.iter().all(|&m| mark(m)) || (buf[i].class != crate::layout::BASE && !mark(i));
        let mut before = 0;
        for j in (i + 1..last).filter(|_| of_letters) {
            while matched.get(before).is_some_and(|&m| m < j) {
                before += 1;
            }
            if matched.get(before) != Some(&j) && buf[j].class == crate::layout::MARK {
                buf[j].component = Some(before as u8);
            }
        }
        // Every glyph from the first part to the last, marks skipped between them too, takes
        // the smallest of their clusters, as HarfBuzz merges them
        buf.merge_clusters(i, last + 1);
        buf[i].id = glyph;
        // GDEF's class (0 when it leaves the glyph out); without GDEF classes a ligature of
        // letters is a ligature, and one of marks or of a letter and its marks keeps the first
        // part's class, a mark or a base (as HarfBuzz's ligate_input guesses no class for them)
        buf[i].class = if gdef.has_classes() {
            gdef.class(glyph)
        } else if of_letters {
            LIGATURE
        } else {
            buf[i].class
        };
        // A ligature of letters has a ligature id in HarfBuzz; any ligature stops being one of a
        // multiple substitution's glyphs
        buf[i].formed = if of_letters { Formed::Ligature } else { Formed::Other };
        buf[i].components = parts as u8;
        substituted(&mut buf[i]);
        for &m in matched.iter().rev() {
            buf.remove(m);
        }
        return Some(i + 1);
    }
    None
}

/// Reverse chaining single substitution, at glyph `i`.
fn reverse(d: &[u8], s: usize, buf: &mut Run<'_>, i: usize, lookup: &Lookup, gdef: &Gdef, work: &Work) -> bool {
    let inner = || -> Option<u16> {
        if u16_at(d, s)? != 1 {
            return None;
        }
        let k = coverage(d, sub(d, s, s + 2)?, buf[i].id)?;
        let back = u16_at(d, s + 4)? as usize;
        let mut at = i;
        for b in 0..back {
            let table = sub(d, s, s + 6 + b * 2)?;
            let wanted = |g: u16| coverage(d, table, g).is_some();
            at = context::prev(&*buf, at, lookup, gdef, work, Want { context: true, glyph: Some(&wanted) })?;
            coverage(d, table, buf[at].id)?;
        }
        let ahead_at = s + 6 + back * 2;
        let ahead = u16_at(d, ahead_at)? as usize;
        let mut at = i;
        for a in 0..ahead {
            let table = sub(d, s, ahead_at + 2 + a * 2)?;
            let wanted = |g: u16| coverage(d, table, g).is_some();
            at = next(&*buf, at, lookup, gdef, work, Want { context: true, glyph: Some(&wanted) })?;
            coverage(d, table, buf[at].id)?;
        }
        let subs_at = ahead_at + 2 + ahead * 2;
        if !in_array(d, subs_at, k) {
            return None;
        }
        u16_at(d, subs_at + 2 + k * 2)
    };
    match inner() {
        Some(g) => {
            buf[i].id = g;
            buf[i].class = gdef.class_or(g, buf[i].class);
            substituted(&mut buf[i]);
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{glyph, words};

    fn work() -> Work {
        Work::new(1 << 20)
    }

    fn ids(run: Run) -> Vec<(u16, usize)> {
        run.into_vec().iter().map(|g| (g.id, g.cluster)).collect()
    }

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
    fn a_ligature_replaces_its_parts_and_merges_their_clusters() {
        // f (1) + i (2) becomes fi (50)
        let d = words(&[1, 8, 1, 14, 1, 1, 1, 1, 4, 50, 2, 2]);
        let lookup = Lookup { kind: 4, flag: 0, mark_set: None, gpos: false, auto_zwj: true, subtables: vec![0] };
        let mut parts = vec![glyph(1, BASE), glyph(2, BASE), glyph(3, BASE)];
        parts[1].cluster = 1;
        parts[2].cluster = 2;
        let w = work();
        let mut buf = Run::new(parts, &w);
        assert_eq!(ligature(&d, 0, &mut buf, 0, &lookup, &Gdef::default(), &w), Some(1));
        assert_eq!((buf[0].class, buf[0].components), (LIGATURE, 2));
        assert_eq!(ids(buf), vec![(50, 0), (3, 2)]);
        // A mark between the parts stays, and remembers it was on the first letter
        let marks_skipped = Lookup { kind: 4, flag: 0x08, mark_set: None, gpos: false, auto_zwj: true, subtables: vec![0] };
        let mut with_mark = Run::new(vec![glyph(1, BASE), glyph(9, crate::layout::MARK), glyph(2, BASE)], &w);
        ligature(&d, 0, &mut with_mark, 0, &marks_skipped, &Gdef::default(), &w).unwrap();
        assert_eq!(with_mark.into_vec().iter().map(|g| (g.id, g.component)).collect::<Vec<_>>(), vec![(50, None), (9, Some(0))]);
        // Every glyph the ligature spans takes its cluster, the mark too, and so does a glyph
        // after it that drew the same character as its last part (as HarfBuzz merges them)
        let mut spanned = vec![glyph(1, BASE), glyph(9, crate::layout::MARK), glyph(2, BASE), glyph(8, crate::layout::MARK), glyph(3, BASE)];
        for (k, c) in [0, 1, 2, 2, 3].into_iter().enumerate() {
            spanned[k].cluster = c;
        }
        let mut spanned = Run::new(spanned, &w);
        ligature(&d, 0, &mut spanned, 0, &marks_skipped, &Gdef::default(), &w).unwrap();
        assert_eq!(ids(spanned), vec![(50, 0), (9, 0), (8, 0), (3, 3)]);
        // f followed by something else stays as it is
        let mut other = Run::new(vec![glyph(1, BASE), glyph(3, BASE)], &w);
        assert_eq!(ligature(&d, 0, &mut other, 0, &lookup, &Gdef::default(), &w), None);
        assert_eq!(other[0].id, 1);
    }

    #[test]
    fn only_a_ligature_of_letters_keeps_which_letter_a_mark_was_on() {
        use crate::layout::MARK;
        // Glyph 1 + 2 becomes 50, over marks of attachment class 1 only: mark 9 (class 2) is
        // passed over between them
        let d = words(&[1, 8, 1, 14, 1, 1, 1, 1, 4, 50, 2, 2]);
        let gdef = words(&[1, 0, 0, 0, 0, 12, 1, 2, 8, 1, 0, 0, 0, 0, 0, 0, 2]);
        let gdef = Gdef::parse(&gdef);
        let lookup = Lookup { kind: 4, flag: 0x0100, mark_set: None, gpos: false, auto_zwj: true, subtables: vec![0] };
        let w = work();
        let component = |first: u8, second: u8| {
            let mut buf = Run::new(vec![glyph(1, first), glyph(9, MARK), glyph(2, second)], &w);
            ligature(&d, 0, &mut buf, 0, &lookup, &gdef, &w).unwrap();
            buf.into_vec()[1].component
        };
        // Two letters: the mark was on the first
        assert_eq!(component(BASE, BASE), Some(0));
        // A letter and its mark, or marks: HarfBuzz gives these no ligature id
        assert_eq!(component(BASE, MARK), None);
        assert_eq!(component(MARK, MARK), None);
        // A ligature and a mark is a ligature of letters
        assert_eq!(component(LIGATURE, MARK), Some(0));
    }

    #[test]
    fn without_gdef_classes_a_ligature_of_marks_or_of_a_letter_and_its_marks_keeps_its_class() {
        use crate::layout::MARK;
        // Glyph 1 + 2 becomes 50
        let d = words(&[1, 8, 1, 14, 1, 1, 1, 1, 4, 50, 2, 2]);
        let lookup = Lookup { kind: 4, flag: 0, mark_set: None, gpos: false, auto_zwj: true, subtables: vec![0] };
        let w = work();
        let class = |first: u8, second: u8| {
            let mut buf = Run::new(vec![glyph(1, first), glyph(2, second)], &w);
            ligature(&d, 0, &mut buf, 0, &lookup, &Gdef::default(), &w).unwrap();
            buf[0].class
        };
        // Marks make a mark, and a letter and its marks a base (HarfBuzz's mark and base
        // ligatures), so marks after it still attach to it and lookups that skip marks skip it
        assert_eq!(class(MARK, MARK), MARK);
        assert_eq!(class(BASE, MARK), BASE);
        // Anything else is a ligature
        assert_eq!(class(BASE, BASE), LIGATURE);
        assert_eq!(class(MARK, BASE), LIGATURE);
        assert_eq!(class(LIGATURE, MARK), LIGATURE);
    }

    #[test]
    fn a_ligature_of_no_parts_is_passed_over() {
        // Glyph 1's set: a ligature (60) of no parts, then f + i (50)
        let d = words(&[1, 8, 1, 14, 1, 1, 1, 2, 6, 10, 60, 0, 50, 2, 2]);
        let lookup = Lookup { kind: 4, flag: 0, mark_set: None, gpos: false, auto_zwj: true, subtables: vec![0] };
        let w = work();
        let mut buf = Run::new(vec![glyph(1, BASE), Glyph { cluster: 1, ..glyph(2, BASE) }], &w);
        assert_eq!(ligature(&d, 0, &mut buf, 0, &lookup, &Gdef::default(), &w), Some(1));
        assert_eq!(ids(buf), vec![(50, 0)]);
        let mut alone = Run::new(vec![glyph(1, BASE)], &w);
        assert_eq!(ligature(&d, 0, &mut alone, 0, &lookup, &Gdef::default(), &w), None);
        assert_eq!(ids(alone), vec![(1, 0)]);
    }

    #[test]
    fn reverse_chaining_looks_at_its_neighbours() {
        // Glyph 7 becomes 70 when glyph 8 follows (no glyphs checked before)
        let mut d = words(&[1, 14, 0, 1, 20, 1, 70]);
        d.extend(words(&[1, 1, 7, 1, 1, 8]));
        let lookup = Lookup { kind: 8, flag: 0, mark_set: None, gpos: false, auto_zwj: true, subtables: vec![0] };
        let w = work();
        let mut buf = Run::new(vec![glyph(7, BASE), glyph(8, BASE)], &w);
        assert!(reverse(&d, 0, &mut buf, 0, &lookup, &Gdef::default(), &w));
        assert_eq!(buf[0].id, 70);
        let mut alone = Run::new(vec![glyph(7, BASE)], &w);
        assert!(!reverse(&d, 0, &mut alone, 0, &lookup, &Gdef::default(), &w));
        // What comes after passes over ZWNJ, unless the rule asks for it
        let zwnj = Glyph { ignorable: crate::layout::IGNORABLE | crate::layout::ZWNJ, ..glyph(9, BASE) };
        let mut past = Run::new(vec![glyph(7, BASE), zwnj.clone(), glyph(8, BASE)], &w);
        assert!(reverse(&d, 0, &mut past, 0, &lookup, &Gdef::default(), &w));
        let mut asked = Run::new(vec![glyph(7, BASE), Glyph { id: 8, ..zwnj }], &w);
        assert!(reverse(&d, 0, &mut asked, 0, &lookup, &Gdef::default(), &w));
        // The new glyph takes its class from GDEF, as any substitution's does (70 is a mark)
        let gdef = words(&[1, 0, 12, 0, 0, 0, 1, 70, 1, 3]);
        let mut buf = Run::new(vec![glyph(7, BASE), glyph(8, BASE)], &w);
        assert!(reverse(&d, 0, &mut buf, 0, &lookup, &Gdef::parse(&gdef), &w));
        assert_eq!((buf[0].id, buf[0].class), (70, crate::layout::MARK));
    }

    #[test]
    fn a_substituted_glyph_keeps_its_class_unless_gdef_classes_glyphs() {
        use crate::layout::MARK;
        use crate::testing::{layout, lookup_list};
        // Lookup 0: glyph 2 becomes 4; lookup 1: glyph 5 becomes 6 and 7
        let list = lookup_list(&[(1, 0, vec![words(&[1, 6, 2, 1, 1, 2])]), (2, 0, vec![words(&[1, 8, 1, 14, 1, 1, 5, 2, 6, 7])])]);
        let d = layout(b"ccmp", 1, &[0, 1], list);
        let t = Table::parse(&d).unwrap();
        let w = work();
        let classes = |gdef: &Gdef| {
            let mut buf = Run::new(vec![glyph(2, MARK), glyph(5, MARK)], &w);
            apply_lookup(&t, gdef, &mut buf, 0, 1, true, &w);
            apply_lookup(&t, gdef, &mut buf, 1, 1, true, &w);
            buf.into_vec().iter().map(|g| (g.id, g.class)).collect::<Vec<_>>()
        };
        // Without GDEF classes, marks (as their characters said) stay marks
        assert_eq!(classes(&Gdef::default()), vec![(4, MARK), (6, MARK), (7, MARK)]);
        // With them, GDEF's: glyph 4 a base, 6 and 7 unclassed
        let gdef = words(&[1, 0, 12, 0, 0, 0, 1, 4, 4, 1, 0, 0, 0]);
        assert_eq!(classes(&Gdef::parse(&gdef)), vec![(4, BASE), (6, 0), (7, 0)]);
    }

    #[test]
    fn a_multiple_substitutions_glyphs_are_numbered_as_harfbuzz_numbers_them() {
        use crate::testing::{layout, lookup_list};
        // Glyph 5 becomes 6 and 7, or 6 alone
        let two = words(&[1, 8, 1, 14, 1, 1, 5, 2, 6, 7]);
        let one = words(&[1, 8, 1, 14, 1, 1, 5, 1, 6]);
        let w = work();
        let out = |subtable: &[u8], g: Glyph, gdef: &Gdef| {
            let d = layout(b"ccmp", 1, &[0], lookup_list(&[(2, 0, vec![subtable.to_vec()])]));
            let t = Table::parse(&d).unwrap();
            let mut buf = Run::new(vec![g], &w);
            apply_lookup(&t, gdef, &mut buf, 0, 1, true, &w);
            buf.into_vec().iter().map(|g| (g.id, g.class, g.formed)).collect::<Vec<_>>()
        };
        let none = Gdef::default();
        assert_eq!(out(&two, glyph(5, BASE), &none), vec![(6, BASE, Formed::Part(0)), (7, BASE, Formed::Part(1))]);
        // One glyph for one is a single substitution
        assert_eq!(out(&one, glyph(5, BASE), &none), vec![(6, BASE, Formed::Other)]);
        // A ligature of letters keeps its ligature id, and without GDEF classes its glyphs are
        // taken for bases; a ligature of a letter and its marks has no id, so they're numbered
        let letters = Glyph { formed: Formed::Ligature, ..glyph(5, LIGATURE) };
        assert_eq!(out(&two, letters, &none), vec![(6, BASE, Formed::Ligature), (7, BASE, Formed::Ligature)]);
        assert_eq!(out(&two, glyph(5, LIGATURE), &none), vec![(6, BASE, Formed::Part(0)), (7, BASE, Formed::Part(1))]);
        // A mark on one of a ligature's letters keeps its place
        let on_letter = Glyph { component: Some(1), ..glyph(5, crate::layout::MARK) };
        assert_eq!(out(&two, on_letter, &none).iter().map(|g| g.2).collect::<Vec<_>>(), vec![Formed::Other; 2]);
    }

    #[test]
    fn a_ligature_takes_gdefs_class_even_when_gdef_leaves_it_out() {
        // f (1) + i (2) becomes fi (50); GDEF classes glyph 9 alone
        let d = words(&[1, 8, 1, 14, 1, 1, 1, 1, 4, 50, 2, 2]);
        let lookup = Lookup { kind: 4, flag: 0, mark_set: None, gpos: false, auto_zwj: true, subtables: vec![0] };
        let w = work();
        let formed = |gdef: &Gdef| {
            let mut buf = Run::new(vec![glyph(1, BASE), glyph(2, BASE)], &w);
            ligature(&d, 0, &mut buf, 0, &lookup, gdef, &w).unwrap();
            (buf[0].id, buf[0].class, buf[0].formed)
        };
        assert_eq!(formed(&Gdef::default()), (50, LIGATURE, Formed::Ligature));
        let gdef = words(&[1, 0, 12, 0, 0, 0, 2, 1, 9, 9, 1]);
        assert_eq!(formed(&Gdef::parse(&gdef)), (50, 0, Formed::Ligature));
        // A letter and its mark make a ligature with no ligature id, which stops being one of
        // a multiple substitution's glyphs
        let mut buf = Run::new(vec![Glyph { formed: Formed::Part(1), ..glyph(1, BASE) }, glyph(2, crate::layout::MARK)], &w);
        ligature(&d, 0, &mut buf, 0, &lookup, &Gdef::default(), &w).unwrap();
        assert_eq!(buf[0].formed, Formed::Other);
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
        let mut buf = Run::new(vec![glyph(5, BASE)], &work);
        apply_lookup(&t, &Gdef::default(), &mut buf, 0, 1, true, &work);
        assert!(!work.spend(1), "it ran until the work was spent, then stopped");
        assert_eq!(buf[0].id, 5);
    }

    #[test]
    fn a_multiple_substitution_with_no_coverage_table_covers_no_glyph() {
        use crate::testing::{layout, lookup_list};
        // A glyph becomes 6 and 7, with the coverage offset 0. GSUB 1.1's header, read as a
        // coverage table, once covered glyph 10 (its script list's offset)
        let mut d = layout(b"ccmp", 1, &[0], lookup_list(&[(2, 0, vec![words(&[1, 0, 1, 8, 2, 6, 7])])]));
        d[3] = 1;
        let t = Table::parse(&d).unwrap();
        let w = work();
        let mut buf = Run::new(vec![glyph(10, BASE)], &w);
        apply_lookup(&t, &Gdef::default(), &mut buf, 0, 1, true, &w);
        assert_eq!(ids(buf), vec![(10, 0)]);
    }

    #[test]
    fn a_sequence_of_no_glyphs_deletes_the_glyph_and_its_cluster_joins_a_neighbour() {
        use crate::testing::{layout, lookup_list};
        // Lookup 0: glyph 5 becomes no glyphs; lookup 1: an alternate set of none for glyph 5
        let none = words(&[1, 8, 1, 14, 1, 1, 5, 0]);
        let list = lookup_list(&[(2, 0, vec![none.clone()]), (3, 0, vec![none])]);
        let d = layout(b"ccmp", 1, &[0, 1], list);
        let t = Table::parse(&d).unwrap();
        let w = work();
        let run = |lookup: u16, glyphs: &[(u16, usize)]| {
            let glyphs = glyphs.iter().map(|&(id, cluster)| Glyph { cluster, ..glyph(id, BASE) }).collect();
            let mut buf = Run::new(glyphs, &w);
            apply_lookup(&t, &Gdef::default(), &mut buf, lookup, 1, true, &w);
            ids(buf)
        };
        // Its character joins the cluster before it
        assert_eq!(run(0, &[(3, 0), (5, 1), (4, 2)]), vec![(3, 0), (4, 2)]);
        // First in the run, the cluster after it, every glyph of that cluster
        assert_eq!(run(0, &[(5, 0), (4, 1), (6, 1), (7, 2)]), vec![(4, 0), (6, 0), (7, 2)]);
        // A cluster another glyph shares stays as it is
        assert_eq!(run(0, &[(3, 0), (5, 0), (4, 1)]), vec![(3, 0), (4, 1)]);
        // Every glyph may go, one after another
        assert_eq!(run(0, &[(5, 0), (5, 1), (3, 2), (5, 3), (5, 4)]), vec![(3, 0)]);
        assert_eq!(run(0, &[(5, 0)]), vec![]);
        // An alternate set of none leaves the glyph
        assert_eq!(run(1, &[(3, 0), (5, 1)]), vec![(3, 0), (5, 1)]);
    }

    /// What lookup `kind` of the one `subtable` makes of `glyphs`.
    fn applied(kind: u16, subtable: &[u8], glyphs: &[u16]) -> Vec<u16> {
        use crate::testing::{layout, lookup_list};
        let d = layout(b"ccmp", 1, &[0], lookup_list(&[(kind, 0, vec![subtable.to_vec()])]));
        let t = Table::parse(&d).unwrap();
        let w = work();
        let mut buf = Run::new(glyphs.iter().map(|&g| glyph(g, BASE)).collect(), &w);
        apply_lookup(&t, &Gdef::default(), &mut buf, 0, 1, true, &w);
        buf.into_vec().iter().map(|g| g.id).collect()
    }

    /// `d` with word `at` set to `v`.
    fn with(d: &[u8], at: usize, v: u16) -> Vec<u8> {
        let mut d = d.to_vec();
        d[at * 2..at * 2 + 2].copy_from_slice(&v.to_be_bytes());
        d
    }

    #[test]
    fn a_sequence_or_alternate_set_whose_offset_cannot_be_read_substitutes_nothing() {
        // Glyph 5's coverage index is 100 (a range from 100), within the 200 sequences or sets
        // counted, but the subtable ends before its offset: unlike one left out (a null
        // offset), it isn't an empty sequence, and doesn't delete the glyph
        let d = words(&[1, 6, 200, 2, 1, 5, 5, 100]);
        assert_eq!((applied(2, &d, &[4, 5]), applied(3, &d, &[4, 5])), (vec![4, 5], vec![4, 5]));
        // Glyph 5 to 6 and 7 (the sequence at 14), then with the sequence past the subtable, or
        // counting 3 glyphs where 2 are left: none is substituted, and the glyph isn't deleted
        let multiple = words(&[1, 8, 1, 14, 1, 1, 5, 2, 6, 7]);
        assert_eq!(applied(2, &multiple, &[4, 5]), vec![4, 6, 7]);
        let set = |at: usize, v: u16| {
            let mut d = multiple.clone();
            d[at * 2..at * 2 + 2].copy_from_slice(&v.to_be_bytes());
            d
        };
        for kind in [2, 3] {
            assert_eq!(applied(kind, &set(3, 4000), &[4, 5]), vec![4, 5], "{kind}");
        }
        assert_eq!(applied(2, &set(7, 3), &[4, 5]), vec![4, 5]);
    }

    #[test]
    fn a_coverage_index_past_the_array_it_indexes_is_an_empty_record() {
        // Each subtable as it is, then with the count of the array its coverage indexes cut to 0
        // (the array still there after it): glyph 9 becomes 90 (single, format 2), glyph 5 6
        // and 7 (multiple), 6 (alternate), glyphs 1 and 2 50 (ligature), glyph 7 70 before 8
        // (reverse chaining). Past the array, HarfBuzz reads an empty sequence, set or record:
        // substituting nothing, except that a multiple substitution's empty sequence deletes
        // the glyph
        let single = words(&[2, 8, 1, 90, 1, 1, 9]);
        let multiple = words(&[1, 8, 1, 14, 1, 1, 5, 2, 6, 7]);
        let ligature = words(&[1, 8, 1, 14, 1, 1, 1, 1, 4, 50, 2, 2]);
        let mut reverse = words(&[1, 14, 0, 1, 20, 1, 70]);
        reverse.extend(words(&[1, 1, 7, 1, 1, 8]));
        let cases: [(u16, &[u8], usize, &[u16]); 5] = [(1, &single, 2, &[9]), (2, &multiple, 2, &[5]), (3, &multiple, 2, &[5]), (4, &ligature, 2, &[1, 2]), (8, &reverse, 5, &[7, 8])];
        let made: Vec<(Vec<u16>, Vec<u16>)> = cases.iter().map(|&(kind, d, count, glyphs)| (applied(kind, d, glyphs), applied(kind, &with(d, count, 0), glyphs))).collect();
        let v = |g: &[u16]| g.to_vec();
        assert_eq!(made, vec![(v(&[90]), v(&[9])), (v(&[6, 7]), v(&[])), (v(&[6]), v(&[5])), (v(&[50]), v(&[1, 2])), (v(&[70, 8]), v(&[7, 8]))]);
        // So is a sequence or alternate set the font leaves out (a null offset)
        assert_eq!((applied(2, &with(&multiple, 3, 0), &[4, 5]), applied(3, &with(&multiple, 3, 0), &[4, 5])), (v(&[4]), v(&[4, 5])));
    }

    #[test]
    fn subtables_of_a_format_there_isnt_substitute_nothing() {
        // As above, each of format 2 (single substitution's format 3)
        let single = words(&[1, 6, 85, 1, 1, 5]);
        let multiple = words(&[1, 8, 1, 14, 1, 1, 5, 2, 6, 7]);
        let ligature = words(&[1, 8, 1, 14, 1, 1, 1, 1, 4, 50, 2, 2]);
        let mut reverse = words(&[1, 14, 0, 1, 20, 1, 70]);
        reverse.extend(words(&[1, 1, 7, 1, 1, 8]));
        let cases: [(u16, &[u8], u16, &[u16]); 5] = [(1, &single, 3, &[5]), (2, &multiple, 2, &[5]), (3, &multiple, 2, &[5]), (4, &ligature, 2, &[1, 2]), (8, &reverse, 2, &[7, 8])];
        let made: Vec<(Vec<u16>, Vec<u16>)> = cases.iter().map(|&(kind, d, format, glyphs)| (applied(kind, d, glyphs), applied(kind, &with(d, 0, format), glyphs))).collect();
        let v = |g: &[u16]| g.to_vec();
        assert_eq!(made, vec![(v(&[90]), v(&[5])), (v(&[6, 7]), v(&[5])), (v(&[6]), v(&[5])), (v(&[50]), v(&[1, 2])), (v(&[70, 8]), v(&[7, 8]))]);
    }
}
