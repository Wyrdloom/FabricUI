//! Glyph positioning (GPOS): single and pair adjustments (kerning), cursive attachment, marks on
//! bases, ligatures and other marks, and contextual positioning.

use crate::context::{self, Want, next};
use crate::gsub::{in_array, within};
use crate::layout::{Gdef, IGNORABLE, Lookup, MARK, Table, ZWJ, class_read, coverage, held, i16_at, offset, op, sub, u16_at};
use crate::{Glyph, MULTIPLIED, Work};

const EXTENSION: u16 = 9;

/// Applies lookup `index` to the glyphs whose mask meets `mask`. Each glyph passed over is a unit
/// of work, as is each subtable tried and each step `apply_at` takes.
/// `auto_zwj` says whether its input passes over ZWJ (its features aren't "manual ZWJ").
#[allow(clippy::too_many_arguments, reason = "the table, GDEF, run, lookup and work a lookup step needs, as HarfBuzz's apply context carries them")]
pub(crate) fn apply_lookup(t: &Table, gdef: &Gdef, buf: &mut [Glyph], index: u16, mask: u32, auto_zwj: bool, work: &Work, rtl: bool) {
    let Some(mut lookup) = t.lookup(index, EXTENSION, work) else { return };
    lookup.auto_zwj = auto_zwj;
    let mut targets = Targets { seen: 0, base: None, mark: None };
    let mut i = 0;
    while i < buf.len() {
        if !work.spend(1) {
            return;
        }
        if buf[i].mask & mask != 0 && !lookup.skips(gdef, buf[i].id, buf[i].class)
            && let target = (4..=6).contains(&lookup.kind).then(|| targets.before(t.data, buf, i, &lookup, gdef, work))
            && let Some(after) = apply_at(t, gdef, buf, i, &lookup, 0, work, rtl, target) {
                i = after.max(i + 1);
                continue;
            }
        i += 1;
    }
}

/// Where each mark goes, found as a mark lookup passes over the run once: the last glyph that
/// isn't a mark (marks go on bases and ligatures past the marks between) and the last mark since
/// it the lookup doesn't skip (for marks on marks), so no mark looks back over the marks before it.
/// Default-ignorable characters are passed over, as HarfBuzz passes over them (ZWJ only where
/// the lookup passes over ZWJ). A mark on a base passes over a multiple substitution's glyphs
/// after its first that the subtable doesn't place marks on, by the first subtable that covers
/// the mark, as HarfBuzz's search (which the subtables after it reuse) does.
struct Targets {
    seen: usize,
    base: Option<usize>,
    mark: Option<usize>,
}

impl Targets {
    /// The glyph a mark at `i` goes on, for `lookup`'s kind (4 and 5 bases and ligatures, 6 marks).
    fn before(&mut self, d: &[u8], buf: &[Glyph], i: usize, lookup: &Lookup, gdef: &Gdef, work: &Work) -> Option<usize> {
        // The bases the first subtable covering the mark places marks on (when none covers it,
        // nothing is placed, and the glyphs before it are left for the next mark), each subtable
        // tried a unit of work. Its base coverage left out (a null offset) covers no glyph, so
        // every later glyph is passed over, as HarfBuzz reads it; one that can't be read places
        // nothing, never moving on to a later subtable's.
        let bases = if matches!(lookup.kind, 4 | 5) {
            let mut found = None;
            for &s in &lookup.subtables {
                if !work.spend(1) {
                    return None;
                }
                if u16_at(d, s) == Some(1) && sub(d, s, s + 2).and_then(|c| coverage(d, c, buf[i].id)).is_some() {
                    found = Some(offset(d, s, s + 4)?);
                    break;
                }
            }
            Some(found?)
        } else {
            None
        };
        while self.seen < i {
            op();
            let g = &buf[self.seen];
            if passed_over(g, lookup) {
                // Neither a base nor a mark
            } else if bases.is_some_and(|b| later_part(buf, self.seen) && b.and_then(|b| coverage(d, b, g.id)).is_none()) {
                // A multiple substitution's glyph the mark doesn't go on
            } else if g.class != MARK {
                self.base = Some(self.seen);
                self.mark = None;
            } else if !lookup.skips(gdef, g.id, g.class) {
                self.mark = Some(self.seen);
            }
            self.seen += 1;
        }
        if lookup.kind == 6 { self.mark } else { self.base }
    }
}

/// How far above the baseline glyph `j` is now, as HarfBuzz reads it placing a mark on it: its
/// own move ([`own_y`]) with those of the glyphs it's cursively joined to, along the chain to a
/// glyph that isn't (a mark's chain is the mark alone).
///
/// Each glyph along the chain is a unit of work: a chain can be as long as the run, and every
/// mark placed on a glyph of it follows it again. None once the run's work is spent.
pub(crate) fn height(buf: &[Glyph], j: usize, work: &Work) -> Option<f32> {
    let mut y = own_y(&buf[j]);
    let mut k = j;
    // (A chain joined in a circle, which HarfBuzz would follow for ever, ends where it comes
    // back round)
    for _ in 0..buf.len() {
        if buf[k].attach.is_some() {
            break;
        }
        let Some((parent, _)) = buf[k].cursive else { break };
        if parent >= buf.len() || parent == j {
            break;
        }
        if !work.spend(1) {
            return None;
        }
        op();
        k = parent;
        y += own_y(&buf[k]);
    }
    Some(y)
}

/// A glyph's move across the line as HarfBuzz keeps it while positioning: a mark's height when
/// placed, a cursively joined glyph's move to meet the glyph it's joined to, and its own moves
/// since (a glyph is placed on one other glyph at most, as a mark or cursively).
fn own_y(g: &Glyph) -> f32 {
    match (g.attach, g.cursive) {
        (Some((_, _, height)), _) => height + g.y_offset,
        (None, Some((_, dy))) => dy + g.y_offset,
        (None, None) => g.y_offset,
    }
}

/// A glyph's move along the line as HarfBuzz keeps it while positioning: a mark's from where
/// its anchor meets its glyph's, with its own moves since.
fn own_x(g: &Glyph) -> f32 {
    g.attach.map_or(0.0, |a| a.1) + g.x_offset
}

/// Takes glyph `g` off the glyph it's placed on, keeping its moves as HarfBuzz keeps them.
fn detach(g: &mut Glyph) {
    let (x, y) = (own_x(g), own_y(g));
    g.attach = None;
    g.cursive = None;
    g.x_offset = x;
    g.y_offset = y;
}

/// Whether HarfBuzz can keep glyph `from`'s link to glyph `to`: it keeps the distance as a
/// 16-bit number.
fn linkable(from: usize, to: usize) -> bool {
    i16::try_from(to as i64 - from as i64).is_ok()
}

/// HarfBuzz's limit on how far it follows a chain of glyphs placed on each other.
const MAX_NESTING: usize = 64;

/// Whether glyph `j` is one of a multiple substitution's glyphs after its first (with the one
/// before it right before it), which a mark looking for its base or ligature passes over unless
/// the subtable places marks on it (as HarfBuzz does, its issues 740, 1020 and 4124).
fn later_part(buf: &[Glyph], j: usize) -> bool {
    let (g, multiplied) = (&buf[j], |g: &Glyph| g.props & MULTIPLIED != 0);
    multiplied(g) && g.lig_comp() != 0 && j > 0 && {
        let before = &buf[j - 1];
        before.class != MARK && multiplied(before) && g.lig_id() == before.lig_id() && g.lig_comp() == before.lig_comp() + 1
    }
}

/// A default-ignorable character a mark lookup passes over looking for the glyph a mark goes on
/// (whatever its class: HarfBuzz looks for bases by the lookup's input matching).
fn passed_over(g: &Glyph, lookup: &Lookup) -> bool {
    g.ignorable & IGNORABLE != 0 && (lookup.auto_zwj || g.ignorable & ZWJ == 0)
}

/// A value record's fields, by its format's bits; None when a field can't be read.
fn value(d: &[u8], at: usize, format: u16) -> Option<([f32; 4], usize)> {
    let mut v = [0f32; 4];
    let mut o = at;
    for (bit, slot) in [(1, 0), (2, 1), (4, 2), (8, 3)] {
        if format & bit != 0 {
            v[slot] = i16_at(d, o)? as f32;
            o += 2;
        }
    }
    // Device tables (4 more fields) are skipped
    o += (format & 0xf0).count_ones() as usize * 2;
    Some((v, o - at))
}

fn adjust(g: &mut Glyph, v: [f32; 4]) {
    g.x_offset += v[0];
    g.y_offset += v[1];
    g.advance += v[2];
}

/// An anchor's point. An anchor of a format there isn't (1 to 3) is at (0, 0), as HarfBuzz
/// reads it.
fn anchor(d: &[u8], at: usize) -> Option<(f32, f32)> {
    if !(1..=3).contains(&u16_at(d, at)?) {
        return Some((0.0, 0.0));
    }
    Some((i16_at(d, at + 2)? as f32, i16_at(d, at + 4)? as f32))
}

/// Applies `lookup` at glyph `i`: where to carry on after it, when it applied. `target` is the
/// glyph a mark there goes on, when the caller knows it (Some(None): there's none).
#[allow(clippy::too_many_arguments, reason = "the table, GDEF, run, lookup and work a lookup step needs, as HarfBuzz's apply context carries them")]
fn apply_at(t: &Table, gdef: &Gdef, buf: &mut [Glyph], i: usize, lookup: &Lookup, depth: u8, work: &Work, rtl: bool, target: Option<Option<usize>>) -> Option<usize> {
    let d = t.data;
    for &s in &lookup.subtables {
        if !work.spend(1) {
            return None;
        }
        let glyph = buf[i].id;
        let done = match lookup.kind {
            1 => (|| {
                let k = coverage(d, sub(d, s, s + 2)?, glyph)?;
                let format = u16_at(d, s + 4)?;
                let at = match u16_at(d, s)? {
                    1 => s + 6,
                    2 if in_array(d, s + 6, k) => s + 8 + k * value_size(format),
                    _ => return None,
                };
                adjust(&mut buf[i], value(d, at, format)?.0);
                Some(i + 1)
            })(),
            2 => pair(d, s, buf, i, lookup, gdef, work),
            3 => cursive(d, s, buf, i, lookup, gdef, rtl, work),
            4..=6 => mark(d, s, buf, i, lookup, gdef, target, work),
            7 | 8 => {
                let Some(m) = context::apply(&*buf, i, d, s, lookup.kind == 8, lookup, gdef, work) else { continue };
                let end = m.positions.last().map_or(i + 1, |p| p + 1);
                if depth < 6 {
                    for (seq, l) in m.records {
                        if !work.spend(1) {
                            break;
                        }
                        let Some(&at) = m.positions.get(seq as usize) else { continue };
                        let Some(mut inner) = t.lookup(l, EXTENSION, work) else { continue };
                        inner.auto_zwj = lookup.auto_zwj;
                        apply_at(t, gdef, buf, at, &inner, depth + 1, work, rtl, None);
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

/// Where record `index` of records `size` bytes long from `base` is. A font's counts multiplied
/// (65,535 classes of 65,535, by 32 bytes) pass what a 32-bit address holds: None then.
fn record_at(base: usize, index: usize, size: usize) -> Option<usize> {
    base.checked_add(index.checked_mul(size)?)
}

fn value_size(format: u16) -> usize {
    format.count_ones() as usize * 2
}

/// A point in font units.
pub(crate) type Anchor = (f32, f32);

/// A glyph's cursive entry and exit anchors, if the subtable covers it.
pub(crate) fn entry_exit(d: &[u8], s: usize, glyph: u16) -> Option<(Option<Anchor>, Option<Anchor>)> {
    if u16_at(d, s)? != 1 {
        return None;
    }
    let k = coverage(d, sub(d, s, s + 2)?, glyph).filter(|&k| in_array(d, s + 4, k))?;
    let rec = s + 6 + k * 4;
    // An anchor left out (a null offset) is none; one that can't be read applies nothing
    let entry = match offset(d, s, rec)? {
        Some(a) => Some(anchor(d, a)?),
        None => None,
    };
    let exit = match offset(d, s, rec + 2)? {
        Some(a) => Some(anchor(d, a)?),
        None => None,
    };
    Some((entry, exit))
}

/// Cursive attachment: glyph `i`'s entry anchor meets the exit anchor of the glyph before it
/// (the one it joins, in logical order). Advances and offsets are set so the two points meet
/// when the run is laid out left to right in visual order; the vertical move is kept, to add up
/// along the joined glyphs once every lookup has run ([`resolve_attachments`]). As HarfBuzz
/// joins them, the glyph that moves (the child) is taken off what it was on: a chain it was
/// joined to the end of is turned round to hang from it, and its own moves up or down before
/// are replaced by the move that joins it.
#[allow(clippy::too_many_arguments, reason = "the table, GDEF, run, lookup and work a lookup step needs, as HarfBuzz's apply context carries them")]
fn cursive(d: &[u8], s: usize, buf: &mut [Glyph], i: usize, lookup: &Lookup, gdef: &Gdef, rtl: bool, work: &Work) -> Option<usize> {
    let (Some(entry), _) = entry_exit(d, s, buf[i].id)? else { return None };
    let p = context::prev(&*buf, i, lookup, gdef, work, Want::INPUT)?;
    let (_, Some(exit)) = entry_exit(d, s, buf[p].id)? else { return None };
    if rtl {
        let shift = exit.0 + own_x(&buf[p]);
        buf[p].advance -= shift;
        buf[p].x_offset -= shift;
        buf[i].advance = entry.0 + own_x(&buf[i]);
    } else {
        buf[p].advance = exit.0 + own_x(&buf[p]);
        let shift = entry.0 + own_x(&buf[i]);
        buf[i].advance -= shift;
        buf[i].x_offset -= shift;
    }
    // Which glyph moves up or down to meet the other: the lookup's RightToLeft flag says the
    // later one (logically) stays put
    let (child, parent, dy) = if lookup.flag & 0x01 != 0 { (p, i, entry.1 - exit.1) } else { (i, p, exit.1 - entry.1) };
    reverse_chain(buf, child, parent, 0);
    detach(&mut buf[child]);
    if linkable(child, parent) {
        buf[child].cursive = Some((parent, dy));
        buf[child].y_offset = 0.0;
    }
    Some(i + 1)
}

/// Turns round the chain glyph `i` is cursively joined to the end of, so each glyph along it
/// hangs from the one that hung from it, as far below it as that one was above, up to
/// `new_parent` (HarfBuzz's `reverse_cursive_minor_offset`).
fn reverse_chain(buf: &mut [Glyph], i: usize, new_parent: usize, depth: usize) {
    if depth > MAX_NESTING || buf[i].attach.is_some() {
        return;
    }
    let Some((j, _)) = buf[i].cursive else { return };
    detach(&mut buf[i]);
    if j >= buf.len() || j == new_parent || !linkable(j, i) {
        return;
    }
    reverse_chain(buf, j, new_parent, depth + 1);
    let below = -buf[i].y_offset;
    let g = &mut buf[j];
    detach(g);
    g.cursive = Some((i, below));
    g.y_offset = 0.0;
}

/// Adds up the moves across the line of glyphs placed on others, once every lookup has run, as
/// HarfBuzz does: each cursively joined glyph's to the glyph it's joined to's (into its y offset),
/// following each chain from its first glyph in the run's direction at most 64 glyphs deep. A
/// glyph past that stays where it is, and a mark there is no longer placed on its glyph. A mark
/// keeps the height it was placed at. Each glyph is followed once; it returns the steps taken.
pub(crate) fn resolve_attachments(buf: &mut [Glyph], rtl: bool) -> usize {
    let n = buf.len();
    let mut y: Vec<f32> = buf.iter().map(own_y).collect();
    let mut open: Vec<bool> = buf.iter().map(|g| g.attach.is_some() || g.cursive.is_some()).collect();
    let mut cut = vec![false; n];
    let mut steps = 0;
    let mut chain = Vec::new();
    for at in 0..n {
        let start = if rtl { n - 1 - at } else { at };
        let mut k = start;
        let mut left = MAX_NESTING;
        while open[k] {
            steps += 1;
            open[k] = false;
            let j = match (buf[k].attach, buf[k].cursive) {
                (Some((base, ..)), _) => base,
                (None, Some((parent, _))) => parent,
                (None, None) => break,
            };
            if j >= n || left == 0 {
                cut[k] = true;
                break;
            }
            chain.push((k, j));
            left -= 1;
            k = j;
        }
        while let Some((k, j)) = chain.pop() {
            steps += 1;
            if buf[k].attach.is_none() {
                y[k] += y[j];
            }
        }
    }
    // (Links followed are kept, saying what was joined to what)
    for (k, g) in buf.iter_mut().enumerate() {
        if g.attach.is_none() || cut[k] {
            g.x_offset = own_x(g);
            g.y_offset = y[k];
            g.attach = None;
        }
        if cut[k] {
            g.cursive = None;
        }
    }
    steps
}

/// Pair adjustment (kerning): the glyph and the next one the lookup doesn't skip.
fn pair(d: &[u8], s: usize, buf: &mut [Glyph], i: usize, lookup: &Lookup, gdef: &Gdef, work: &Work) -> Option<usize> {
    let k = coverage(d, sub(d, s, s + 2)?, buf[i].id)?;
    let j = next(&*buf, i, lookup, gdef, work, Want::INPUT)?;
    let (f1, f2) = (u16_at(d, s + 4)?, u16_at(d, s + 6)?);
    let (s1, s2) = (value_size(f1), value_size(f2));
    let record = match u16_at(d, s)? {
        1 => {
            if !in_array(d, s + 8, k) {
                return None;
            }
            let set = sub(d, s, s + 10 + k * 2)?;
            let size = 2 + s1 + s2;
            let n = held(d, set + 2, u16_at(d, set)? as usize, size);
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
            // Class tables that can't be read position nothing
            let c1 = class_read(d, offset(d, s, s + 8)?, buf[i].id)? as usize;
            let c2 = class_read(d, offset(d, s, s + 10)?, buf[j].id)? as usize;
            let (n1, n2) = (u16_at(d, s + 12)? as usize, u16_at(d, s + 14)? as usize);
            if c1 >= n1 || c2 >= n2 {
                return None;
            }
            record_at(s + 16, c1.checked_mul(n2)?.checked_add(c2)?, s1 + s2)?
        }
        _ => return None,
    };
    // A value that can't be read positions neither glyph
    let (first, second) = (value(d, record, f1)?.0, value(d, record + s1, f2)?.0);
    adjust(&mut buf[i], first);
    adjust(&mut buf[j], second);
    // With a second value the pair is done; otherwise the second glyph starts the next pair
    Some(if f2 != 0 { j + 1 } else { j })
}

/// Mark attachment: a mark (glyph `i`) on the base, ligature or mark before it (`target`, when
/// the caller knows it).
#[allow(clippy::too_many_arguments, reason = "the table, GDEF, run, lookup and work a lookup step needs, as HarfBuzz's apply context carries them")]
fn mark(d: &[u8], s: usize, buf: &mut [Glyph], i: usize, lookup: &Lookup, gdef: &Gdef, target: Option<Option<usize>>, work: &Work) -> Option<usize> {
    let kind = lookup.kind;
    if u16_at(d, s)? != 1 {
        return None;
    }
    let mark_index = coverage(d, sub(d, s, s + 2)?, buf[i].id)?;
    // The glyph it attaches to: before it, passing over marks (except for mark-to-mark), each
    // a unit of work
    let mut j = i;
    let target = if let Some(known) = target { known? } else { loop {
        j = j.checked_sub(1)?;
        if !work.spend(1) {
            return None;
        }
        op();
        let g = &buf[j];
        if passed_over(g, lookup) {
            continue;
        }
        if kind == 6 {
            if g.class == MARK && !lookup.skips(gdef, g.id, g.class) {
                break j;
            }
            if g.class != MARK {
                return None;
            }
        } else if g.class != MARK {
            if kind != 6 && later_part(buf, j) && coverage(d, sub(d, s, s + 4)?, g.id).is_none() {
                continue;
            }
            break j;
        }
    } };
    // A mark goes on a mark only on the same letter: both outside a ligature, or on the same
    // letter of one, or when either is itself a ligature of marks with its own id (as HarfBuzz
    // checks)
    if kind == 6 {
        let (id1, comp1, id2, comp2) = (buf[i].lig_id(), buf[i].lig_comp(), buf[target].lig_id(), buf[target].lig_comp());
        let same = if id1 == id2 { id1 == 0 || comp1 == comp2 } else { (id1 > 0 && comp1 == 0) || (id2 > 0 && comp2 == 0) };
        if !same {
            return None;
        }
    }
    let base_index = coverage(d, sub(d, s, s + 4)?, buf[target].id)?;
    let classes = u16_at(d, s + 6)? as usize;
    let bases = sub(d, s, s + 10)?;
    // An index past the base, ligature or mark array, and a mark class past the classes the
    // matrices hold, place nothing, as in HarfBuzz
    if !in_array(d, bases, base_index) {
        return None;
    }
    // A mark index past the mark array (or no array, a null offset), as HarfBuzz reads it, is a
    // record of zeros: class 0, and no anchor, which is a point at (0, 0) as a mark's anchor is.
    // An array, record or anchor that can't be read places nothing
    let marks = offset(d, s, s + 8)?;
    let listed = match marks {
        Some(marks) => within(d, marks, mark_index)?,
        None => false,
    };
    let (mark_class, mark_anchor) = match marks.filter(|_| listed) {
        Some(marks) => {
            let rec = marks + 2 + mark_index * 4;
            let class = u16_at(d, rec)? as usize;
            (class, match offset(d, marks, rec + 2)? {
                Some(at) => anchor(d, at)?,
                None => (0.0, 0.0),
            })
        }
        None => (0, (0.0, 0.0)),
    };
    if mark_class >= classes {
        return None;
    }
    let base_anchor_at = if kind == 5 {
        // A ligature: the anchor on its last component
        let lig = sub(d, bases, bases + 2 + base_index * 2)?;
        let comps = u16_at(d, lig)? as usize;
        // The letter the mark was on when the ligature formed (when it has the ligature's id),
        // else (a mark after it) its last
        let (id, comp) = (buf[target].lig_id(), buf[i].lig_comp() as usize);
        let comp = if id != 0 && id == buf[i].lig_id() && comp > 0 { comp.min(comps) } else { comps }.checked_sub(1)?;
        sub(d, lig, record_at(lig + 2, comp.checked_mul(classes)?.checked_add(mark_class)?, 2)?)?
    } else {
        sub(d, bases, record_at(bases + 2, base_index.checked_mul(classes)?.checked_add(mark_class)?, 2)?)?
    };
    let base_anchor = anchor(d, base_anchor_at)?;
    let from = height(buf, target, work)?;
    // (Too far from its glyph for HarfBuzz to keep the link, it's left as it was)
    if !linkable(i, target) {
        return Some(i + 1);
    }
    let g = &mut buf[i];
    g.attach = Some((target, base_anchor.0 - mark_anchor.0, from + base_anchor.1 - mark_anchor.1));
    g.cursive = None;
    g.x_offset = 0.0;
    g.y_offset = 0.0;
    Some(i + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::BASE;
    use crate::testing::{glyph, words};

    fn work() -> Work {
        Work::new(1 << 20)
    }

    /// Glyph `id`, the `k`th (from 0) a multiple substitution put in place of one.
    fn part(id: u16, k: usize) -> Glyph {
        let mut g = glyph(id, BASE);
        g.props |= crate::MULTIPLIED;
        g.set_lig_for_mark(0, k);
        g
    }

    #[test]
    fn value_records_read_only_the_fields_their_format_names() {
        // x placement and x advance (bits 1 and 4), then a device table offset (bit 0x10)
        let d = words(&[5, -20, 99]);
        assert_eq!(value(&d, 0, 0x01 | 0x04 | 0x10), Some(([5.0, 0.0, -20.0, 0.0], 6)));
        assert_eq!(value(&d, 0, 0), Some(([0.0; 4], 0)));
    }

    #[test]
    fn a_kerning_pair_moves_the_first_glyphs_advance() {
        // Format 1: A (1) before V (2) has its advance cut by 80
        let d = words(&[1, 12, 4, 0, 1, 18, 1, 1, 1, 1, 2, -80]);
        let lookup = Lookup { kind: 2, flag: 0, mark_set: None, gpos: true, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: vec![0] };
        let mut buf = vec![glyph(1, BASE), glyph(2, BASE)];
        buf[0].advance = 600.0;
        assert_eq!(pair(&d, 0, &mut buf, 0, &lookup, &Gdef::default(), &work()), Some(1));
        assert_eq!(buf[0].advance, 520.0);
        let mut other = vec![glyph(1, BASE), glyph(3, BASE)];
        assert_eq!(pair(&d, 0, &mut other, 0, &lookup, &Gdef::default(), &work()), None);
    }

    #[test]
    fn a_kerning_pair_is_found_in_the_part_of_its_pair_set_that_can_be_read() {
        // As a_kerning_pair_moves_the_first_glyphs_advance, the pair set's count 100 for its one
        // pair the data holds
        let d = words(&[1, 12, 4, 0, 1, 18, 1, 1, 1, 100, 2, -80]);
        let lookup = Lookup { kind: 2, flag: 0, mark_set: None, gpos: true, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: vec![0] };
        let mut buf = vec![glyph(1, BASE), glyph(2, BASE)];
        assert_eq!(pair(&d, 0, &mut buf, 0, &lookup, &Gdef::default(), &work()), Some(1));
        assert_eq!(buf[0].advance, -80.0);
    }

    #[test]
    fn a_kerning_pair_by_classes() {
        // Format 2: classes 1 and 1 (glyphs 1 and 2) adjust by -50
        // The header, the 2 x 2 records (only classes 1 and 1 adjust), coverage, then the classes
        let mut d = words(&[2, 24, 4, 0, 30, 38, 2, 2, 0, 0, 0, -50]);
        d.extend(words(&[1, 1, 1, 1, 1, 1, 1, 1, 2, 1, 1]));
        let lookup = Lookup { kind: 2, flag: 0, mark_set: None, gpos: true, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: vec![0] };
        let mut buf = vec![glyph(1, BASE), glyph(2, BASE)];
        pair(&d, 0, &mut buf, 0, &lookup, &Gdef::default(), &work()).unwrap();
        assert_eq!(buf[0].advance, -50.0);
    }

    #[test]
    fn a_kerning_pairs_class_table_the_font_leaves_out_classes_every_glyph_0() {
        let lookup = Lookup { kind: 2, flag: 0, mark_set: None, gpos: true, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: vec![0] };
        // No first class table: class 0 (glyph 1) before class 1 (glyph 2) adjusts by -50
        let d = words(&[2, 20, 4, 0, 0, 26, 1, 2, 0, -50, 1, 1, 1, 1, 2, 1, 1]);
        let mut buf = vec![glyph(1, BASE), glyph(2, BASE)];
        assert_eq!(pair(&d, 0, &mut buf, 0, &lookup, &Gdef::default(), &work()), Some(1));
        assert_eq!(buf[0].advance, -50.0);
        // Neither class table: every pair after glyph 1 adjusts
        let d = words(&[2, 18, 4, 0, 0, 0, 1, 1, -50, 1, 1, 1]);
        let mut buf = vec![glyph(1, BASE), glyph(5, BASE)];
        assert_eq!(pair(&d, 0, &mut buf, 0, &lookup, &Gdef::default(), &work()), Some(1));
        assert_eq!(buf[0].advance, -50.0);
    }

    #[test]
    fn a_mark_is_attached_where_its_anchor_meets_the_bases() {
        // Mark 9 on base 1: base anchor (250, 500), mark anchor (50, 0)
        let d = words(&[1, 12, 18, 1, 24, 36, 1, 1, 9, 1, 1, 1, 1, 0, 6, 1, 50, 0, 1, 4, 1, 250, 500]);
        let lookup = Lookup { kind: 4, flag: 0, mark_set: None, gpos: true, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: vec![0] };
        let mut buf = vec![glyph(1, BASE), glyph(9, MARK)];
        assert_eq!(mark(&d, 0, &mut buf, 1, &lookup, &Gdef::default(), None, &work()), Some(2));
        assert_eq!(buf[1].attach, Some((0, 200.0, 500.0)));
        // A mark with no base before it stays loose
        let mut alone = vec![glyph(9, MARK)];
        assert_eq!(mark(&d, 0, &mut alone, 0, &lookup, &Gdef::default(), None, &work()), None);
    }

    #[test]
    fn an_anchor_left_out_or_of_no_format_is_as_harfbuzz_reads_it() {
        // As above, with the mark's anchor offset 0 (which once read the mark array, whose count
        // of 1 looked like an anchor's format), then with anchors of formats 0 and 4: as in
        // HarfBuzz, a mark's anchor left out, and any anchor of a format there isn't, is at
        // (0, 0); a base's anchor left out places nothing
        let lookup = Lookup { kind: 4, flag: 0, mark_set: None, gpos: true, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: vec![0] };
        let placed = |at: usize, v: i32| {
            let mut d = words(&MARK_ON_BASE);
            d[at * 2..at * 2 + 2].copy_from_slice(&(v as u16).to_be_bytes());
            let mut buf = vec![glyph(1, BASE), glyph(9, MARK)];
            mark(&d, 0, &mut buf, 1, &lookup, &Gdef::default(), None, &work());
            buf[1].attach
        };
        assert_eq!(placed(15, 1), Some((0, 200.0, 500.0)), "as it is");
        assert_eq!(placed(14, 0), Some((0, 250.0, 500.0)));
        assert_eq!(placed(15, 0), Some((0, 250.0, 500.0)));
        assert_eq!(placed(20, 4), Some((0, -50.0, 0.0)));
        assert_eq!(placed(19, 0), None);
        // A cursive entry anchor of format 0 is at (0, 0) too
        let cursive = words(&[1, 16, 1, 10, 0, 1, 100, 0, 1, 1, 1]);
        assert_eq!(entry_exit(&with(&cursive, 5, 0), 0, 1), Some((Some((0.0, 0.0)), None)));
    }

    #[test]
    fn a_mark_passes_over_a_multiple_substitutions_later_glyphs_its_subtable_has_no_anchor_on() {
        use crate::testing::{layout, lookup_list};
        // Mark 9 on base 1: base anchor (250, 500), mark anchor (50, 0)
        let d = words(&[1, 12, 18, 1, 24, 36, 1, 1, 9, 1, 1, 1, 1, 0, 6, 1, 50, 0, 1, 4, 1, 250, 500]);
        let lookup = Lookup { kind: 4, flag: 0, mark_set: None, gpos: true, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: vec![0] };
        let gpos = layout(b"mark", 1, &[0], lookup_list(&[(4, 0, vec![d.clone()])]));
        let t = Table::parse(&gpos).unwrap();
        let run = |before: &[(u16, Option<usize>)]| {
            let mut buf: Vec<Glyph> = before.iter().map(|&(id, k)| k.map_or(glyph(id, BASE), |k| part(id, k))).collect();
            buf.push(glyph(9, MARK));
            buf
        };
        // Looking back for it as a mark lookup passes over the run, and from a contextual lookup
        let placed = |before: &[(u16, Option<usize>)]| {
            let mut buf = run(before);
            apply_lookup(&t, &Gdef::default(), &mut buf, 0, 1, true, &work(), false);
            let mut alone = run(before);
            let at = alone.len() - 1;
            mark(&d, 0, &mut alone, at, &lookup, &Gdef::default(), None, &work());
            assert_eq!(buf[at].attach, alone[at].attach, "{before:?}");
            buf[at].attach
        };
        // 1 and 2 put in place of one glyph: the mark goes on 1, the first
        assert_eq!(placed(&[(1, Some(0)), (2, Some(1))]), Some((0, 200.0, 500.0)));
        assert_eq!(placed(&[(1, Some(0)), (2, Some(1)), (2, Some(2))]), Some((0, 200.0, 500.0)));
        // Not past a glyph the subtable places marks on, nor past one not of the same sequence
        assert_eq!(placed(&[(1, Some(0)), (1, Some(1))]), Some((1, 200.0, 500.0)));
        assert_eq!(placed(&[(1, None), (2, None)]), None);
        assert_eq!(placed(&[(1, Some(0)), (2, Some(0))]), None);
        assert_eq!(placed(&[(1, None), (2, Some(1))]), None);
    }

    #[test]
    fn a_mark_on_a_ligature_goes_on_the_letter_it_was_on() {
        // Mark 9 on ligature 50 of two letters: anchors at x 100 and 400; the mark's at x 50
        let d = words(&[1, 12, 18, 1, 24, 36, 1, 1, 9, 1, 1, 50, 1, 0, 6, 1, 50, 0, 1, 4, 2, 6, 12, 1, 100, 500, 1, 400, 500]);
        let lookup = Lookup { kind: 5, flag: 0, mark_set: None, gpos: true, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: vec![0] };
        // The ligature's id 3; the mark's id and letter (from 1)
        let on = |id: u8, comp: usize| {
            let mut buf = vec![glyph(50, crate::layout::LIGATURE), glyph(9, MARK)];
            buf[0].set_lig_for_ligature(3, 2);
            buf[1].set_lig_for_mark(id, comp);
            mark(&d, 0, &mut buf, 1, &lookup, &Gdef::default(), None, &work()).unwrap();
            buf[1].attach.map(|a| a.1)
        };
        assert_eq!(on(3, 1), Some(50.0), "over the first letter");
        assert_eq!(on(3, 2), Some(350.0), "over the second");
        assert_eq!(on(3, 5), Some(350.0), "a letter past its last is its last");
        assert_eq!(on(0, 0), Some(350.0), "a mark after it goes on the last letter");
        assert_eq!(on(4, 1), Some(350.0), "as does a mark on another ligature's letter");
    }

    #[test]
    fn a_mark_goes_on_a_mark_only_on_the_same_letter() {
        // Mark 9 on mark 8: mark 8's anchor (250, 500), 9's (50, 0)
        let d = words(&[1, 12, 18, 1, 24, 36, 1, 1, 9, 1, 1, 8, 1, 0, 6, 1, 50, 0, 1, 4, 1, 250, 500]);
        let lookup = Lookup { kind: 6, flag: 0, mark_set: None, gpos: true, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: vec![0] };
        // Each mark's ligature id and letter (from 1), or (with 0) a ligature of marks it is
        let on = |under: (u8, usize), over: (u8, usize)| {
            let mut buf = vec![glyph(50, crate::layout::LIGATURE), glyph(8, MARK), glyph(9, MARK)];
            buf[0].set_lig_for_ligature(1, 2);
            for (g, (id, comp)) in [(1, under), (2, over)] {
                if comp == 0 { buf[g].set_lig_for_ligature(id, 2) } else { buf[g].set_lig_for_mark(id, comp) }
            }
            mark(&d, 0, &mut buf, 2, &lookup, &Gdef::default(), None, &work()).map(|_| buf[2].attach)
        };
        let placed = Some(Some((1, 200.0, 500.0)));
        assert_eq!(on((0, 0), (0, 0)), placed, "both on no ligature");
        assert_eq!(on((1, 1), (1, 1)), placed, "both on its first letter");
        // A mark after a ligature doesn't go on a mark of one of its letters (it goes on the
        // ligature's last letter instead), nor do marks of two letters stack
        assert_eq!(on((1, 1), (0, 0)), None);
        assert_eq!(on((1, 1), (1, 2)), None);
        // Unless one of them is a ligature of marks with its own id
        assert_eq!(on((1, 1), (2, 0)), placed);
        assert_eq!(on((2, 0), (1, 1)), placed);
    }

    #[test]
    fn a_record_past_what_an_address_holds_is_none() {
        assert_eq!(record_at(16, 3, 32), Some(112));
        assert_eq!(record_at(16, usize::MAX / 16, 32), None, "the index times its size overflows");
        assert_eq!(record_at(usize::MAX - 8, 1, 16), None, "the base plus it overflows");
    }

    #[test]
    fn cursive_chains_are_followed_once_and_at_most_64_glyphs_deep_as_harfbuzz_follows_them() {
        // Each glyph joined to the next 1 below it, the first glyph's chain the whole run.
        // Left to right, HarfBuzz follows each chain from its first glyph 64 glyphs deep: the
        // glyph past that stays at its own move, and the next chain starts after it
        let n = 10_000;
        let chain = |rtl: bool| {
            let mut buf: Vec<Glyph> = (0..n).map(|_| glyph(1, BASE)).collect();
            for (k, g) in buf.iter_mut().enumerate().take(n - 1) {
                g.cursive = Some((k + 1, 1.0));
            }
            let steps = resolve_attachments(&mut buf, rtl);
            assert!(steps <= 3 * n, "{steps} steps");
            buf.iter().map(|g| g.y_offset).collect::<Vec<_>>()
        };
        let y = chain(false);
        assert_eq!((y[0], y[63], y[64], y[65], y[n - 2], y[n - 1]), (65.0, 2.0, 1.0, 65.0, 1.0, 0.0));
        // Right to left, from the run's end: each glyph's chain is already added up
        let y = chain(true);
        assert_eq!((y[0], y[n - 2], y[n - 1]), ((n - 1) as f32, 1.0, 0.0));
        // Two glyphs joined to each other end where the chain meets itself
        let mut circle = vec![glyph(1, BASE), glyph(1, BASE)];
        circle[0].cursive = Some((1, 1.0));
        circle[1].cursive = Some((0, 2.0));
        resolve_attachments(&mut circle, false);
        assert_eq!((circle[0].y_offset, circle[1].y_offset), (4.0, 3.0));
    }

    #[test]
    fn a_mark_past_how_deep_harfbuzz_follows_a_chain_is_no_longer_placed_on_its_glyph() {
        // Right to left, a chain from the run's end down to mark 1 on base 0: 64 glyphs joined
        // before it, and the mark is past the limit; one fewer, and it's placed
        let placed = |joined: usize| {
            let mut buf: Vec<Glyph> = (0..joined + 2).map(|_| glyph(1, BASE)).collect();
            buf[1] = glyph(9, MARK);
            buf[1].attach = Some((0, 40.0, 500.0));
            buf[1].x_offset = 5.0;
            for (k, g) in buf.iter_mut().enumerate().skip(2) {
                g.cursive = Some((k - 1, 1.0));
            }
            resolve_attachments(&mut buf, true);
            (buf[1].attach, buf[1].x_offset, buf[1].y_offset)
        };
        assert_eq!(placed(63), (Some((0, 40.0, 500.0)), 5.0, 0.0));
        assert_eq!(placed(64), (None, 45.0, 500.0));
    }

    /// Letters each joined to the one before, a mark on each: placing a mark reads its letter's
    /// height along the whole chain behind it, a step for each glyph of it, which the run wasn't
    /// charged for, so a long run took the square of its letters in steps whatever its work.
    #[test]
    fn following_a_cursive_chain_to_place_a_mark_is_charged_to_the_run() {
        use crate::layout::ops;
        use crate::testing::{layout, lookup_list};
        // Mark 9 on base 1: base anchor (250, 500), mark anchor (50, 0)
        let d = words(&MARK_ON_BASE);
        let gpos = layout(b"mark", 1, &[0], lookup_list(&[(4, 0, vec![d])]));
        let t = Table::parse(&gpos).unwrap();
        let letters = 2000;
        let run = || {
            let mut buf: Vec<Glyph> = (0..2 * letters).map(|k| if k % 2 == 0 { glyph(1, BASE) } else { glyph(9, MARK) }).collect();
            for k in (2..buf.len()).step_by(2) {
                buf[k].cursive = Some((k - 2, 1.0));
            }
            buf
        };
        let mut buf = run();
        let work = Work::new(usize::MAX);
        let before = ops();
        apply_lookup(&t, &Gdef::default(), &mut buf, 0, 1, true, &work, false);
        let taken = ops() - before;
        // The last mark is on the last letter, as high as every letter before it put it
        assert_eq!(buf[2 * letters - 1].attach, Some((2 * letters - 2, 200.0, 500.0 + (letters - 1) as f32)));
        assert!(taken <= 2 * work.spent(), "{taken} steps for {} units of work", work.spent());
        // With the work a short run has, the marks past it are left where they are
        let mut buf = run();
        let work = Work::new(100_000);
        let before = ops();
        apply_lookup(&t, &Gdef::default(), &mut buf, 0, 1, true, &work, false);
        let taken = ops() - before;
        assert!(taken <= 200_000, "{taken} steps for 100,000 units of work");
        assert_eq!((buf[1].attach, buf[2 * letters - 1].attach), (Some((0, 200.0, 500.0)), None));
    }

    /// Glyph 1's exit anchor at (500, 100), glyph 2's entry anchor at (0, 0) and its exit
    /// anchor glyph 1's.
    const CURSIVE: [i32; 17] = [1, 14, 2, 0, 22, 28, 22, 1, 2, 1, 2, 1, 500, 100, 1, 0, 0];

    fn join(buf: &mut [Glyph], i: usize, flag: u16) {
        let lookup = Lookup { kind: 3, flag, mark_set: None, gpos: true, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: vec![0] };
        assert_eq!(cursive(&words(&CURSIVE), 0, buf, i, &lookup, &Gdef::default(), false, &work()), Some(i + 1));
    }

    #[test]
    fn a_cursively_joined_glyph_drops_its_earlier_moves_and_moves_with_its_glyphs_later_ones() {
        // Glyph 2 moved up 30, then joined to glyph 1, 100 above it: HarfBuzz replaces the 30.
        // Moves made after (glyph 1 up 50, glyph 2 up 7) all count, for a mark placed on glyph
        // 2 and in the end
        let mut buf = vec![glyph(1, BASE), glyph(2, BASE)];
        buf[1].y_offset = 30.0;
        join(&mut buf, 1, 0);
        buf[0].y_offset += 50.0;
        buf[1].y_offset += 7.0;
        assert_eq!(height(&buf, 1, &work()), Some(157.0));
        resolve_attachments(&mut buf, false);
        assert_eq!((buf[0].y_offset, buf[1].y_offset), (50.0, 157.0));
    }

    #[test]
    fn a_glyph_joined_again_turns_its_old_chain_round_to_hang_from_it() {
        // Glyph 1 (the run's second) hangs from glyph 0, 100 above it; then a lookup with the
        // RightToLeft flag hangs it from glyph 2, 100 below that: glyph 0 now hangs from it,
        // 100 below, as HarfBuzz turns the chain round
        let mut buf = vec![glyph(1, BASE), glyph(2, BASE), glyph(2, BASE)];
        join(&mut buf, 1, 0);
        join(&mut buf, 2, 0x01);
        resolve_attachments(&mut buf, false);
        assert_eq!(buf.iter().map(|g| g.y_offset).collect::<Vec<_>>(), vec![-200.0, -100.0, 0.0]);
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
        let subtables: Vec<usize> = table.lookups_for(*b"arab", None, &[(*b"curs", 1)]).into_iter().filter_map(|(l, _)| table.lookup(l, EXTENSION, &work())).filter(|l| l.kind == 3).flat_map(|l| l.subtables).collect();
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


    /// `d` with word `at` set to `v`.
    fn with(d: &[u8], at: usize, v: u16) -> Vec<u8> {
        let mut d = d.to_vec();
        d[at * 2..at * 2 + 2].copy_from_slice(&v.to_be_bytes());
        d
    }

    /// Mark 9 on base, ligature or mark 1 (by `kind`): the mark array's count is word 12, the
    /// mark's class word 13, the base, ligature or mark array's count word 18.
    fn mark_on(kind: u16, d: &[u8]) -> Option<(usize, f32, f32)> {
        let lookup = Lookup { kind, flag: 0, mark_set: None, gpos: true, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: vec![0] };
        let under = if kind == 5 { crate::layout::LIGATURE } else if kind == 6 { MARK } else { BASE };
        let mut buf = vec![glyph(1, under), glyph(9, MARK)];
        mark(d, 0, &mut buf, 1, &lookup, &Gdef::default(), Some(Some(0)), &work());
        buf[1].attach
    }

    /// What lookup `kind` of the one `subtable` does to glyphs 1 and 2: their advances and
    /// offsets.
    fn positioned(kind: u16, subtable: &[u8]) -> Vec<(f32, f32)> {
        use crate::testing::{layout, lookup_list};
        let d = layout(b"kern", 1, &[0], lookup_list(&[(kind, 0, vec![subtable.to_vec()])]));
        let t = Table::parse(&d).unwrap();
        let mut buf = vec![glyph(1, BASE), glyph(2, BASE)];
        apply_lookup(&t, &Gdef::default(), &mut buf, 0, 1, true, &work(), false);
        buf.iter().map(|g| (g.advance, g.x_offset)).collect()
    }

    const MARK_ON_BASE: [i32; 23] = [1, 12, 18, 1, 24, 36, 1, 1, 9, 1, 1, 1, 1, 0, 6, 1, 50, 0, 1, 4, 1, 250, 500];
    const MARK_ON_LIGATURE: [i32; 25] = [1, 12, 18, 1, 24, 36, 1, 1, 9, 1, 1, 1, 1, 0, 6, 1, 50, 0, 1, 4, 1, 4, 1, 250, 500];

    #[test]
    fn a_value_record_that_cannot_be_read_positions_nothing() {
        // A single adjustment of all four fields, the last past the subtable (its first three
        // the coverage's words); a pair 1 2 by -80 for the first glyph, with a second value
        // (word 3) past the subtable: neither moves a glyph by what could be read
        assert_eq!(positioned(1, &words(&[1, 6, 0x0f, 1, 1, 1])), vec![(0.0, 0.0); 2]);
        let pair = words(&[1, 12, 4, 0, 1, 18, 1, 1, 1, 1, 2, -80]);
        assert_eq!(positioned(2, &pair), vec![(-80.0, 0.0), (0.0, 0.0)]);
        assert_eq!(positioned(2, &with(&pair, 3, 4)), vec![(0.0, 0.0); 2]);
    }

    #[test]
    fn an_array_anchor_or_class_table_that_cannot_be_read_positions_nothing() {
        // Unlike one left out (a null offset), which HarfBuzz reads as empty, what can't be read
        // applies nothing. A mark on a base, ligature and mark: with the mark array (word 4)
        // past the subtable, its count then unreadable; then with a mark array (word 23, a
        // count of 1 and class 0) whose anchor's offset is past the subtable
        let base = words(&MARK_ON_BASE);
        let ligature = words(&MARK_ON_LIGATURE);
        for (kind, d) in [(4, &base), (5, &ligature), (6, &base)] {
            assert_eq!(mark_on(kind, d), Some((0, 200.0, 500.0)), "{kind}");
            assert_eq!(mark_on(kind, &with(d, 4, 200)), None, "{kind}");
            let mut cut = d.clone();
            cut.extend(words(&[1, 0]));
            let end = (cut.len() - 4) as u16;
            assert_eq!(mark_on(kind, &with(&cut, 4, end)), None, "{kind}");
        }
        // A cursive exit anchor (word 4) past the subtable: not a glyph without one
        let cursive = words(&[1, 16, 1, 10, 0, 1, 100, 0, 1, 1, 1]);
        assert_eq!(entry_exit(&with(&cursive, 4, 200), 0, 1), None);
        // A pair adjustment by class (format 2) of 1 2 by -80, then with its first class table
        // (word 4) past the subtable
        let pair = words(&[2, 18, 4, 0, 24, 0, 1, 1, -80, 1, 1, 1, 1, 1, 1, 0]);
        assert_eq!(positioned(2, &pair), vec![(-80.0, 0.0), (0.0, 0.0)]);
        assert_eq!(positioned(2, &with(&pair, 4, 200)), vec![(0.0, 0.0); 2]);
    }

    #[test]
    fn a_coverage_index_or_mark_class_past_the_array_it_indexes_is_as_harfbuzz_reads_it() {
        // A single adjustment (format 2) of glyph 1's advance by -50; a pair (format 1) 1 2 by
        // -80; as they are, then with the count of the values or pair sets cut to 0
        let single = words(&[2, 10, 4, 1, -50, 1, 1, 1]);
        let pair = words(&[1, 12, 4, 0, 1, 18, 1, 1, 1, 1, 2, -80]);
        let made = [positioned(1, &single), positioned(1, &with(&single, 3, 0)), positioned(2, &pair), positioned(2, &with(&pair, 4, 0))];
        let (moved, left) = (vec![(-50.0, 0.0), (0.0, 0.0)], vec![(0.0, 0.0); 2]);
        assert_eq!(made, [moved.clone(), left.clone(), vec![(-80.0, 0.0), (0.0, 0.0)], left]);
        // Glyph 1's cursive entry anchor (100, 0), then with no entry and exit records
        let cursive = words(&[1, 16, 1, 10, 0, 1, 100, 0, 1, 1, 1]);
        assert_eq!((entry_exit(&cursive, 0, 1), entry_exit(&with(&cursive, 2, 0), 0, 1)), (Some((Some((100.0, 0.0)), None)), None));
        // A mark on a base, ligature and mark, as it is, then with no marks (the count cut to 0,
        // or the mark array left out), then no bases, ligatures or marks under it. Past the mark
        // array HarfBuzz reads a record of zeros: class 0 with its anchor at (0, 0)
        let base = words(&MARK_ON_BASE);
        let ligature = words(&MARK_ON_LIGATURE);
        let placed: Vec<Vec<Option<(usize, f32, f32)>>> = [(4, &base), (5, &ligature), (6, &base)].into_iter().map(|(kind, d)| [d.clone(), with(d, 12, 0), with(d, 4, 0), with(d, 18, 0)].iter().map(|d| mark_on(kind, d)).collect()).collect();
        let on = Some((0, 200.0, 500.0));
        let at_origin = Some((0, 250.0, 500.0));
        assert_eq!(placed, vec![vec![on, at_origin, at_origin, None]; 3]);
        // Of class 1, past the one class the anchors have, with the anchor's offset there again
        // after them (as HarfBuzz's anchor matrix checks the class against its columns)
        let base = words(&[1, 12, 18, 1, 24, 36, 1, 1, 9, 1, 1, 1, 1, 0, 6, 1, 50, 0, 1, 6, 6, 1, 250, 500]);
        let ligature = words(&[1, 12, 18, 1, 24, 36, 1, 1, 9, 1, 1, 1, 1, 0, 6, 1, 50, 0, 1, 4, 1, 6, 6, 1, 250, 500]);
        let placed: Vec<_> = [(4, &base), (5, &ligature), (6, &base)].into_iter().map(|(kind, d)| (mark_on(kind, d), mark_on(kind, &with(d, 13, 1)))).collect();
        assert_eq!(placed, vec![(on, None); 3]);
    }

    #[test]
    fn subtables_of_a_format_there_isnt_position_nothing() {
        // Single adjustment format 3 (once read as format 2): glyph 1's advance by -50 as format 1
        let single = words(&[1, 8, 4, -50, 1, 1, 1]);
        assert_eq!((positioned(1, &single), positioned(1, &with(&single, 0, 3))), (vec![(-50.0, 0.0), (0.0, 0.0)], vec![(0.0, 0.0); 2]));
        // Cursive and mark attachment of format 2
        let cursive = words(&[1, 16, 1, 10, 0, 1, 100, 0, 1, 1, 1]);
        assert_eq!(entry_exit(&with(&cursive, 0, 2), 0, 1), None);
        let base = words(&MARK_ON_BASE);
        let ligature = words(&MARK_ON_LIGATURE);
        let placed: Vec<_> = [(4, &base), (5, &ligature), (6, &base)].into_iter().map(|(kind, d)| (mark_on(kind, d), mark_on(kind, &with(d, 0, 2)))).collect();
        assert_eq!(placed, vec![(Some((0, 200.0, 500.0)), None); 3]);
    }

    #[test]
    fn a_mark_looks_for_its_base_by_the_first_subtable_of_format_1_that_covers_it() {
        use crate::testing::{layout, lookup_list};
        // Mark 9 on base 1 or 2, anchors as above; the same subtable of format 2 before it,
        // with anchors on base 1 only (which as format 1 would pass over glyph 2, a multiple
        // substitution's second glyph, to glyph 1)
        let both = words(&[1, 12, 18, 1, 26, 38, 1, 1, 9, 1, 2, 1, 2, 1, 0, 6, 1, 50, 0, 2, 6, 6, 1, 250, 500]);
        let one = with(&words(&MARK_ON_BASE), 0, 2);
        let gpos = layout(b"mark", 1, &[0], lookup_list(&[(4, 0, vec![one, both])]));
        let t = Table::parse(&gpos).unwrap();
        let mut buf = vec![part(1, 0), part(2, 1), glyph(9, MARK)];
        apply_lookup(&t, &Gdef::default(), &mut buf, 0, 1, true, &work(), false);
        assert_eq!(buf[2].attach, Some((1, 200.0, 500.0)));
    }

    #[test]
    fn a_mark_passes_over_every_later_glyph_when_its_first_subtable_has_no_base_coverage() {
        use crate::testing::{layout, lookup_list};
        // The first subtable covering mark 9 leaves its base coverage out (a null offset), so it
        // places marks on no base: the mark passes over glyph 2, a multiple substitution's second
        // glyph, to glyph 1, which the second subtable (with anchors on 1 and 2) places it on
        let none = with(&words(&MARK_ON_BASE), 2, 0);
        let both = words(&[1, 12, 18, 1, 26, 38, 1, 1, 9, 1, 2, 1, 2, 1, 0, 6, 1, 50, 0, 2, 6, 6, 1, 250, 500]);
        let gpos = layout(b"mark", 1, &[0], lookup_list(&[(4, 0, vec![none, both])]));
        let t = Table::parse(&gpos).unwrap();
        let mut buf = vec![part(1, 0), part(2, 1), glyph(9, MARK)];
        apply_lookup(&t, &Gdef::default(), &mut buf, 0, 1, true, &work(), false);
        assert_eq!(buf[2].attach, Some((0, 200.0, 500.0)));
    }
}
