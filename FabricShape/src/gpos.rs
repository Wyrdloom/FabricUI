//! Glyph positioning (GPOS): single and pair adjustments (kerning), cursive attachment, marks on
//! bases, ligatures and other marks, and contextual positioning.

use crate::context::{self, next};
use crate::layout::{Gdef, Lookup, MARK, Table, class, coverage, i16_at, sub, u16_at};
use crate::{Glyph, Work};

const EXTENSION: u16 = 9;

pub(crate) fn apply_lookup(t: &Table, gdef: &Gdef, buf: &mut [Glyph], index: u16, mask: u32, work: &Work, rtl: bool) {
    let Some(lookup) = t.lookup(index, EXTENSION) else { return };
    let mut i = 0;
    while i < buf.len() {
        if buf[i].mask & mask != 0 && !lookup.skips(gdef, buf[i].id, buf[i].class)
            && let Some(after) = apply_at(t, gdef, buf, i, &lookup, 0, work, rtl) {
                i = after.max(i + 1);
                continue;
            }
        i += 1;
    }
}

/// A value record's fields, by its format's bits.
fn value(d: &[u8], at: usize, format: u16) -> ([f32; 4], usize) {
    let mut v = [0f32; 4];
    let mut o = at;
    for (bit, slot) in [(1, 0), (2, 1), (4, 2), (8, 3)] {
        if format & bit != 0 {
            v[slot] = i16_at(d, o).unwrap_or(0) as f32;
            o += 2;
        }
    }
    // Device tables (4 more fields) are skipped
    o += (format & 0xf0).count_ones() as usize * 2;
    (v, o - at)
}

fn adjust(g: &mut Glyph, v: [f32; 4]) {
    g.x_offset += v[0];
    g.y_offset += v[1];
    g.advance += v[2];
}

fn anchor(d: &[u8], at: usize) -> Option<(f32, f32)> {
    Some((i16_at(d, at + 2)? as f32, i16_at(d, at + 4)? as f32))
}

#[allow(clippy::too_many_arguments)]
fn apply_at(t: &Table, gdef: &Gdef, buf: &mut [Glyph], i: usize, lookup: &Lookup, depth: u8, work: &Work, rtl: bool) -> Option<usize> {
    if !work.spend(1) {
        return None;
    }
    let d = t.data;
    for &s in &lookup.subtables {
        let glyph = buf[i].id;
        let done = match lookup.kind {
            1 => (|| {
                let k = coverage(d, sub(d, s, s + 2)?, glyph)?;
                let format = u16_at(d, s + 4)?;
                let at = match u16_at(d, s)? {
                    1 => s + 6,
                    _ => s + 8 + k * value_size(format),
                };
                adjust(&mut buf[i], value(d, at, format).0);
                Some(i + 1)
            })(),
            2 => pair(d, s, buf, i, lookup, gdef),
            3 => cursive(d, s, buf, i, lookup, gdef, rtl),
            4..=6 => mark(d, s, buf, i, lookup, gdef),
            7 | 8 => {
                let Some(m) = context::apply(buf, i, d, s, lookup.kind == 8, lookup, gdef) else { continue };
                let end = m.positions.last().map_or(i + 1, |p| p + 1);
                if depth < 6 {
                    for (seq, l) in m.records {
                        if !work.spend(1) {
                            break;
                        }
                        let (Some(&at), Some(inner)) = (m.positions.get(seq as usize), t.lookup(l, EXTENSION)) else { continue };
                        apply_at(t, gdef, buf, at, &inner, depth + 1, work, rtl);
                    }
                }
                Some(end)
            }
            _ => None,
        };
        if done.is_some() {
            return done;
        }
    }
    None
}

fn value_size(format: u16) -> usize {
    format.count_ones() as usize * 2
}

/// A point in font units.
pub(crate) type Anchor = (f32, f32);

/// A glyph's cursive entry and exit anchors, if the subtable covers it.
pub(crate) fn entry_exit(d: &[u8], s: usize, glyph: u16) -> Option<(Option<Anchor>, Option<Anchor>)> {
    let k = coverage(d, sub(d, s, s + 2)?, glyph)?;
    let rec = s + 6 + k * 4;
    let entry = sub(d, s, rec).and_then(|a| anchor(d, a));
    let exit = sub(d, s, rec + 2).and_then(|a| anchor(d, a));
    Some((entry, exit))
}

/// Cursive attachment: glyph `i`'s entry anchor meets the exit anchor of the glyph before it
/// (the one it joins, in logical order). Advances and offsets are set so the two points meet
/// when the run is laid out left to right in visual order; the vertical move is kept, to add up
/// along the joined glyphs once every lookup has run.
fn cursive(d: &[u8], s: usize, buf: &mut [Glyph], i: usize, lookup: &Lookup, gdef: &Gdef, rtl: bool) -> Option<usize> {
    let (Some(entry), _) = entry_exit(d, s, buf[i].id)? else { return None };
    let p = context::prev(buf, i, lookup, gdef)?;
    let (_, Some(exit)) = entry_exit(d, s, buf[p].id)? else { return None };
    if rtl {
        let shift = exit.0 + buf[p].x_offset;
        buf[p].advance -= shift;
        buf[p].x_offset -= shift;
        buf[i].advance = entry.0 + buf[i].x_offset;
    } else {
        buf[p].advance = exit.0 + buf[p].x_offset;
        let shift = entry.0 + buf[i].x_offset;
        buf[i].advance -= shift;
        buf[i].x_offset -= shift;
    }
    // Which glyph moves up or down to meet the other: the lookup's RightToLeft flag says the
    // later one (logically) stays put
    if lookup.flag & 0x01 != 0 {
        buf[p].cursive = Some((i, entry.1 - exit.1));
    } else {
        buf[i].cursive = Some((p, exit.1 - entry.1));
    }
    Some(i + 1)
}

/// Adds each cursively joined glyph's vertical move to the glyph it's joined to's, along the
/// chain, into its y offset.
pub(crate) fn resolve_cursive(buf: &mut [Glyph]) {
    let n = buf.len();
    let mut total: Vec<Option<f32>> = vec![None; n];
    for start in 0..n {
        // Follow the chain to a glyph already worked out (or its end), then come back down it
        let mut chain = Vec::new();
        let mut k = start;
        while total[k].is_none() {
            match buf[k].cursive {
                Some((parent, _)) if parent < n && !chain.contains(&k) && chain.len() < n => {
                    chain.push(k);
                    k = parent;
                }
                _ => {
                    total[k] = Some(0.0);
                    break;
                }
            }
        }
        while let Some(c) = chain.pop() {
            let (parent, dy) = buf[c].cursive.unwrap();
            total[c] = Some(total[parent].unwrap_or(0.0) + dy);
        }
    }
    for (g, t) in buf.iter_mut().zip(total) {
        g.y_offset += t.unwrap_or(0.0);
    }
}

/// Pair adjustment (kerning): the glyph and the next one the lookup doesn't skip.
fn pair(d: &[u8], s: usize, buf: &mut [Glyph], i: usize, lookup: &Lookup, gdef: &Gdef) -> Option<usize> {
    let k = coverage(d, sub(d, s, s + 2)?, buf[i].id)?;
    let j = next(buf, i, lookup, gdef)?;
    let (f1, f2) = (u16_at(d, s + 4)?, u16_at(d, s + 6)?);
    let (s1, s2) = (value_size(f1), value_size(f2));
    let record = match u16_at(d, s)? {
        1 => {
            let set = sub(d, s, s + 10 + k * 2)?;
            let n = u16_at(d, set)? as usize;
            let size = 2 + s1 + s2;
            let (mut lo, mut hi) = (0, n);
            let mut found = None;
            while lo < hi {
                let mid = (lo + hi) / 2;
                let r = set + 2 + mid * size;
                let g = u16_at(d, r)?;
                match g.cmp(&buf[j].id) {
                    std::cmp::Ordering::Less => lo = mid + 1,
                    std::cmp::Ordering::Greater => hi = mid,
                    std::cmp::Ordering::Equal => {
                        found = Some(r + 2);
                        break;
                    }
                }
            }
            found?
        }
        2 => {
            let c1 = class(d, sub(d, s, s + 8)?, buf[i].id) as usize;
            let c2 = class(d, sub(d, s, s + 10)?, buf[j].id) as usize;
            let (n1, n2) = (u16_at(d, s + 12)? as usize, u16_at(d, s + 14)? as usize);
            if c1 >= n1 || c2 >= n2 {
                return None;
            }
            s + 16 + (c1 * n2 + c2) * (s1 + s2)
        }
        _ => return None,
    };
    adjust(&mut buf[i], value(d, record, f1).0);
    adjust(&mut buf[j], value(d, record + s1, f2).0);
    // With a second value the pair is done; otherwise the second glyph starts the next pair
    Some(if f2 != 0 { j + 1 } else { j })
}

/// Mark attachment: a mark (glyph `i`) on the base, ligature or mark before it.
fn mark(d: &[u8], s: usize, buf: &mut [Glyph], i: usize, lookup: &Lookup, gdef: &Gdef) -> Option<usize> {
    let kind = lookup.kind;
    let mark_index = coverage(d, sub(d, s, s + 2)?, buf[i].id)?;
    // The glyph it attaches to: before it, passing over marks (except for mark-to-mark)
    let mut j = i;
    let target = loop {
        j = j.checked_sub(1)?;
        let g = &buf[j];
        if kind == 6 {
            if g.class == MARK && !lookup.skips(gdef, g.id, g.class) {
                break j;
            }
            if g.class != MARK {
                return None;
            }
        } else if g.class != MARK {
            break j;
        }
    };
    let base_index = coverage(d, sub(d, s, s + 4)?, buf[target].id)?;
    let classes = u16_at(d, s + 6)? as usize;
    let marks = sub(d, s, s + 8)?;
    let bases = sub(d, s, s + 10)?;
    let rec = marks + 2 + mark_index * 4;
    let mark_class = u16_at(d, rec)? as usize;
    let mark_anchor = anchor(d, marks + u16_at(d, rec + 2)? as usize)?;
    let base_anchor_at = if kind == 5 {
        // A ligature: the anchor on its last component
        let lig = sub(d, bases, bases + 2 + base_index * 2)?;
        let comps = u16_at(d, lig)? as usize;
        // The letter the mark was on when the ligature formed, else (a mark after it) its last
        let comp = buf[i].component.map(|c| c as usize).filter(|&c| c < comps).or(comps.checked_sub(1))?;
        sub(d, lig, lig + 2 + (comp * classes + mark_class) * 2)?
    } else {
        sub(d, bases, bases + 2 + (base_index * classes + mark_class) * 2)?
    };
    let base_anchor = anchor(d, base_anchor_at)?;
    let g = &mut buf[i];
    g.attach = Some((target, base_anchor.0 - mark_anchor.0, base_anchor.1 - mark_anchor.1));
    g.x_offset = 0.0;
    g.y_offset = 0.0;
    Some(i + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::BASE;
    use crate::testing::{glyph, words};

    #[test]
    fn value_records_read_only_the_fields_their_format_names() {
        // x placement and x advance (bits 1 and 4), then a device table offset (bit 0x10)
        let d = words(&[5, -20, 99]);
        assert_eq!(value(&d, 0, 0x01 | 0x04 | 0x10), ([5.0, 0.0, -20.0, 0.0], 6));
        assert_eq!(value(&d, 0, 0), ([0.0; 4], 0));
    }

    #[test]
    fn a_kerning_pair_moves_the_first_glyphs_advance() {
        // Format 1: A (1) before V (2) has its advance cut by 80
        let d = words(&[1, 12, 4, 0, 1, 18, 1, 1, 1, 1, 2, -80]);
        let lookup = Lookup { kind: 2, flag: 0, mark_set: None, subtables: vec![0] };
        let mut buf = vec![glyph(1, BASE), glyph(2, BASE)];
        buf[0].advance = 600.0;
        assert_eq!(pair(&d, 0, &mut buf, 0, &lookup, &Gdef::default()), Some(1));
        assert_eq!(buf[0].advance, 520.0);
        let mut other = vec![glyph(1, BASE), glyph(3, BASE)];
        assert_eq!(pair(&d, 0, &mut other, 0, &lookup, &Gdef::default()), None);
    }

    #[test]
    fn a_kerning_pair_by_classes() {
        // Format 2: classes 1 and 1 (glyphs 1 and 2) adjust by -50
        // The header, the 2 x 2 records (only classes 1 and 1 adjust), coverage, then the classes
        let mut d = words(&[2, 24, 4, 0, 30, 38, 2, 2, 0, 0, 0, -50]);
        d.extend(words(&[1, 1, 1, 1, 1, 1, 1, 1, 2, 1, 1]));
        let lookup = Lookup { kind: 2, flag: 0, mark_set: None, subtables: vec![0] };
        let mut buf = vec![glyph(1, BASE), glyph(2, BASE)];
        pair(&d, 0, &mut buf, 0, &lookup, &Gdef::default()).unwrap();
        assert_eq!(buf[0].advance, -50.0);
    }

    #[test]
    fn a_mark_is_attached_where_its_anchor_meets_the_bases() {
        // Mark 9 on base 1: base anchor (250, 500), mark anchor (50, 0)
        let d = words(&[1, 12, 18, 1, 24, 36, 1, 1, 9, 1, 1, 1, 1, 0, 6, 1, 50, 0, 1, 4, 1, 250, 500]);
        let lookup = Lookup { kind: 4, flag: 0, mark_set: None, subtables: vec![0] };
        let mut buf = vec![glyph(1, BASE), glyph(9, MARK)];
        assert_eq!(mark(&d, 0, &mut buf, 1, &lookup, &Gdef::default()), Some(2));
        assert_eq!(buf[1].attach, Some((0, 200.0, 500.0)));
        // A mark with no base before it stays loose
        let mut alone = vec![glyph(9, MARK)];
        assert_eq!(mark(&d, 0, &mut alone, 0, &lookup, &Gdef::default()), None);
    }

    #[test]
    fn a_mark_on_a_ligature_goes_on_the_letter_it_was_on() {
        // Mark 9 on ligature 50 of two letters: anchors at x 100 and 400; the mark's at x 50
        let d = words(&[1, 12, 18, 1, 24, 36, 1, 1, 9, 1, 1, 50, 1, 0, 6, 1, 50, 0, 1, 4, 2, 6, 12, 1, 100, 500, 1, 400, 500]);
        let lookup = Lookup { kind: 5, flag: 0, mark_set: None, subtables: vec![0] };
        let mut first = vec![glyph(50, crate::layout::LIGATURE), glyph(9, MARK)];
        first[1].component = Some(0);
        mark(&d, 0, &mut first, 1, &lookup, &Gdef::default()).unwrap();
        assert_eq!(first[1].attach, Some((0, 50.0, 500.0)), "over the first letter");
        let mut after = vec![glyph(50, crate::layout::LIGATURE), glyph(9, MARK)];
        mark(&d, 0, &mut after, 1, &lookup, &Gdef::default()).unwrap();
        assert_eq!(after[1].attach, Some((0, 350.0, 500.0)), "a mark after it goes on the last letter");
    }

    /// Nastaliq joins its letters by cursive anchors: shaped right to left and laid out in
    /// visual order, each letter's exit anchor meets the entry anchor of the letter after it.
    #[cfg(feature = "arabic")]
    #[test]
    fn cursively_joined_letters_meet_at_their_anchors() {
        let font = fabric_font::Font::from_bytes(include_bytes!("../tests/fonts/NotoNastaliqUrdu-test.ttf"), 0).unwrap();
        let chars: Vec<char> = "کتاب".chars().collect();
        let glyphs = crate::shape(&font, &chars, *b"arab", true);
        // Laid out as fabric_text does: right to left reversed, the pen moving right
        let mut origin = vec![(0f32, 0f32); glyphs.len()];
        let mut pen = 0.0;
        for k in (0..glyphs.len()).rev() {
            origin[k] = (pen + glyphs[k].x_offset, glyphs[k].y_offset);
            pen += glyphs[k].advance;
        }
        // The font's cursive anchors
        let table = Table::parse(font.table(*b"GPOS").unwrap()).unwrap();
        let subtables: Vec<usize> = table.lookups_for(*b"arab", None, &[(*b"curs", 1)]).into_iter().filter_map(|(l, _)| table.lookup(l, EXTENSION)).filter(|l| l.kind == 3).flat_map(|l| l.subtables).collect();
        let anchors = |g: u16| subtables.iter().find_map(|&s| entry_exit(table.data, s, g));
        let mut joins = 0;
        for c in 0..glyphs.len() {
            let Some((parent, _)) = glyphs[c].cursive else { continue };
            let (p, i) = (c.min(parent), c.max(parent));
            let exit = anchors(glyphs[p].id).and_then(|a| a.1).unwrap();
            let entry = anchors(glyphs[i].id).and_then(|a| a.0).unwrap();
            let (a, b) = ((origin[p].0 + exit.0, origin[p].1 + exit.1), (origin[i].0 + entry.0, origin[i].1 + entry.1));
            assert!((a.0 - b.0).abs() < 0.5 && (a.1 - b.1).abs() < 0.5, "glyphs {p} and {i} meet: {a:?} {b:?}");
            joins += 1;
        }
        assert!(joins >= 2, "{joins} joins");
        assert!(glyphs.iter().any(|g| g.y_offset != 0.0), "Nastaliq's letters step down the line");
    }

}
