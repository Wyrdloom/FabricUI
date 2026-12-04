//! What GSUB and GPOS share: script, feature and lookup lists, coverage and class tables, and
//! the glyph classes from GDEF that lookup flags skip by.

use crate::Work;
use fabric_font::Tag;

pub(crate) fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    done(1);
    d.get(at..at.checked_add(2)?).map(|b| u16::from_be_bytes([b[0], b[1]]))
}
pub(crate) fn i16_at(d: &[u8], at: usize) -> Option<i16> {
    u16_at(d, at).map(|v| v as i16)
}
pub(crate) fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    done(1);
    d.get(at..at.checked_add(4)?).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}
#[cfg(test)]
thread_local! {
    static OPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static DONE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts work actually done, whatever charged it: every value read from a table, every glyph
/// stepped over and every glyph moved or written. Tests check it against the work charged, so a
/// path that does work without charging for it shows however it's reached.
#[inline]
pub(crate) fn done(n: usize) {
    #[cfg(test)]
    DONE.with(|d| d.set(d.get() + n));
    let _ = n;
}

/// The work this thread's shaping has done.
#[cfg(test)]
pub(crate) fn done_so_far() -> usize {
    DONE.with(|d| d.get())
}

/// Counts a step a lookup takes: a glyph looked up in a coverage or class table, a glyph stepped
/// over, a subtable read. Tests compare the steps taken with the work charged for them.
#[inline]
pub(crate) fn op() {
    #[cfg(test)]
    OPS.with(|o| o.set(o.get() + 1));
    done(1);
}

/// The steps this thread's lookups have taken.
#[cfg(test)]
pub(crate) fn ops() -> usize {
    OPS.with(|o| o.get())
}

/// The table a 16-bit offset at `at` points to, from `base`.
pub(crate) fn sub(d: &[u8], base: usize, at: usize) -> Option<usize> {
    let o = u16_at(d, at)? as usize;
    (o != 0).then_some(base + o)
}

/// A 16-bit offset at `at` from `base`: None when it can't be read, `Some(None)` when it's null
/// (what the font leaves out, as OpenType defines it), else where it points.
pub(crate) fn offset(d: &[u8], base: usize, at: usize) -> Option<Option<usize>> {
    let o = u16_at(d, at)? as usize;
    Some((o != 0).then_some(base + o))
}

/// How many of the `n` records of `size` bytes a table lists from `at` the data holds whole: a
/// search goes no further, so it finds a glyph listed in the part that can be read however
/// large a count the table gives.
pub(crate) fn held(d: &[u8], at: usize, n: usize, size: usize) -> usize {
    n.min(d.len().saturating_sub(at) / size)
}

/// A coverage table's index for `glyph`.
pub(crate) fn coverage(d: &[u8], at: usize, glyph: u16) -> Option<usize> {
    op();
    match u16_at(d, at)? {
        1 => {
            let n = held(d, at + 4, u16_at(d, at + 2)? as usize, 2);
            let (mut lo, mut hi) = (0, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let g = u16_at(d, at + 4 + mid * 2)?;
                match g.cmp(&glyph) {
                    std::cmp::Ordering::Less => lo = mid + 1,
                    std::cmp::Ordering::Greater => hi = mid,
                    std::cmp::Ordering::Equal => return Some(mid),
                }
            }
            None
        }
        2 => {
            let n = held(d, at + 4, u16_at(d, at + 2)? as usize, 6);
            let (mut lo, mut hi) = (0, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let r = at + 4 + mid * 6;
                let (start, end) = (u16_at(d, r)?, u16_at(d, r + 2)?);
                if end < glyph {
                    lo = mid + 1;
                } else if start > glyph {
                    hi = mid;
                } else {
                    return Some(u16_at(d, r + 4)? as usize + (glyph - start) as usize);
                }
            }
            None
        }
        _ => None,
    }
}

/// A class definition table's class for `glyph` (0 when not listed). A table the font leaves
/// out (a null offset) classes every glyph 0, as HarfBuzz reads it, and so does one of a format
/// there isn't; one that can't be read too (see [`class_read`] to tell it apart).
pub(crate) fn class(d: &[u8], at: Option<usize>, glyph: u16) -> u16 {
    class_read(d, at, glyph).unwrap_or(0)
}

/// `class`, None when the table can't be read as far as `glyph`'s class: a table past the data,
/// or its records cut short (which isn't class 0, so applies nothing).
pub(crate) fn class_read(d: &[u8], at: Option<usize>, glyph: u16) -> Option<u16> {
    op();
    let Some(at) = at else { return Some(0) };
    match u16_at(d, at)? {
        1 => {
            let start = u16_at(d, at + 2)?;
            let n = u16_at(d, at + 4)?;
            match glyph.checked_sub(start).filter(|&index| index < n) {
                Some(index) => u16_at(d, at + 6 + index as usize * 2),
                None => Some(0),
            }
        }
        2 => {
            let listed = u16_at(d, at + 2)? as usize;
            let n = held(d, at + 4, listed, 6);
            let (mut lo, mut hi) = (0, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let r = at + 4 + mid * 6;
                let (start, end) = (u16_at(d, r)?, u16_at(d, r + 2)?);
                if end < glyph {
                    lo = mid + 1;
                } else if start > glyph {
                    hi = mid;
                } else {
                    return u16_at(d, r + 4);
                }
            }
            // Not in the records the data holds: class 0 only when it holds them all
            (n == listed).then_some(0)
        }
        _ => Some(0),
    }
}

/// GDEF: each glyph's class (1 base, 2 ligature, 3 mark, 4 component), mark attachment
/// classes, and mark filtering sets.
#[derive(Clone, Copy, Default)]
pub(crate) struct Gdef<'a> {
    data: &'a [u8],
    classes: Option<usize>,
    attach_classes: Option<usize>,
    mark_sets: Option<usize>,
    /// The offset to the mark filtering sets can't be read (a GDEF 1.2 cut short).
    mark_sets_unread: bool,
}

pub(crate) const BASE: u8 = 1;
pub(crate) const LIGATURE: u8 = 2;
pub(crate) const MARK: u8 = 3;

impl<'a> Gdef<'a> {
    /// GDEF from its table; one of a major version other than 1 is none, as HarfBuzz ignores it.
    pub fn parse(data: &'a [u8]) -> Gdef<'a> {
        if u16_at(data, 0) != Some(1) {
            return Gdef::default();
        }
        let minor = u16_at(data, 2).unwrap_or(0);
        let mark_sets = if minor >= 2 { offset(data, 0, 12) } else { Some(None) };
        Gdef {
            data,
            classes: sub(data, 0, 4),
            attach_classes: sub(data, 0, 10),
            mark_sets: mark_sets.flatten(),
            mark_sets_unread: mark_sets.is_none(),
        }
    }
    /// Whether the font classes its glyphs (HarfBuzz otherwise guesses each glyph's class from
    /// its character).
    pub fn has_classes(&self) -> bool {
        self.classes.is_some()
    }
    /// GDEF's class of `glyph`: base, ligature or mark, and 0 for any other (a component, or
    /// a class GDEF doesn't define), as HarfBuzz takes it.
    pub fn class(&self, glyph: u16) -> u8 {
        self.classes.map_or(0, |at| match class(self.data, Some(at), glyph) {
            c @ 1..=3 => c as u8,
            _ => 0,
        })
    }
    /// The class of `glyph`, put in place of a glyph of class `old`: GDEF's, or without GDEF
    /// classes the old glyph's (as guessed from its character), as HarfBuzz keeps it.
    pub fn class_or(&self, glyph: u16, old: u8) -> u8 {
        if self.has_classes() { self.class(glyph) } else { old }
    }
    pub fn attach_class(&self, glyph: u16) -> u16 {
        class(self.data, self.attach_classes, glyph)
    }
    /// How many mark filtering sets the font has: none without them (before GDEF 1.2, a null
    /// offset) or of a format there isn't (only 1), and None when they can't be read (which
    /// isn't taken for none: a lookup filtering by one passes over every mark).
    pub fn mark_set_count(&self) -> Option<u16> {
        if self.mark_sets_unread {
            return None;
        }
        match self.mark_sets {
            Some(at) => match u16_at(self.data, at)? {
                1 => u16_at(self.data, at + 2),
                _ => Some(0),
            },
            None => Some(0),
        }
    }
    pub fn in_mark_set(&self, set: u16, glyph: u16) -> bool {
        let Some(at) = self.mark_sets else { return false };
        // A set past the sets the font has, or of sets that can't be read, covers no glyph
        if self.mark_set_count().is_none_or(|n| set >= n) {
            return false;
        }
        let Some(off) = u32_at(self.data, at + 4 + set as usize * 4) else { return false };
        // A set the font leaves out (a null offset) covers no glyph
        if off == 0 {
            return false;
        }
        let Some(table) = at.checked_add(off as usize) else { return false };
        coverage(self.data, table, glyph).is_some()
    }
}

/// The most records read from a script list, a script's language systems, and a language
/// system's features. Fonts have tens of each (the most among a system's 874 fonts: 20 scripts,
/// 25 languages, 59 features), and they're read for every run shaped.
const MAX_RECORDS: usize = 1024;

/// The most lookup indices read from the features a run turns on, however many features name
/// however large feature tables (the most a system font's language system names is 175).
const MAX_LOOKUP_REFS: usize = 8192;

/// The tags HarfBuzz tries in GSUB and GPOS for `script`, in order: for the Indic scripts their
/// third and second versions' tags (`dev3`, `dev2`), for Myanmar `mym2`, then the script's own
/// tag.
fn script_tags(script: Tag) -> Vec<Tag> {
    let new: Option<&[u8; 3]> = match &script {
        b"beng" => Some(b"bng"),
        b"deva" => Some(b"dev"),
        b"gujr" => Some(b"gjr"),
        b"guru" => Some(b"gur"),
        b"knda" => Some(b"knd"),
        b"mlym" => Some(b"mlm"),
        b"orya" => Some(b"ory"),
        b"taml" => Some(b"tml"),
        b"telu" => Some(b"tel"),
        _ => None,
    };
    let with = |n: &[u8; 3], v: u8| [n[0], n[1], n[2], v];
    match new {
        Some(n) => vec![with(n, b'3'), with(n, b'2'), script],
        None if &script == b"mymr" => vec![*b"mym2", script],
        None => vec![script],
    }
}

/// GSUB or GPOS: its script, feature and lookup lists (None for a list the font leaves out, a
/// null offset, which holds nothing).
#[derive(Clone, Copy)]
pub(crate) struct Table<'a> {
    pub data: &'a [u8],
    scripts: Option<usize>,
    features: Option<usize>,
    lookups: Option<usize>,
}

impl<'a> Table<'a> {
    /// A GSUB or GPOS of major version 1; any other is left out, as HarfBuzz leaves it.
    pub fn parse(data: &'a [u8]) -> Option<Table<'a>> {
        if u16_at(data, 0)? != 1 {
            return None;
        }
        u16_at(data, 8)?;
        Some(Table { data, scripts: sub(data, 0, 4), features: sub(data, 0, 6), lookups: sub(data, 0, 8) })
    }

    /// The language system for `script` (in the script record HarfBuzz picks, see
    /// `script_record`), `language` or its default. A script or language system the font leaves
    /// out (a null offset) is none.
    /// Lists are read only as far as the table holds them, whatever count they give, and no
    /// further than `MAX_RECORDS`.
    /// Each record looked at is a step, added to `steps`.
    fn lang_sys(&self, script: Tag, language: Option<Tag>, steps: &mut usize) -> Option<usize> {
        let d = self.data;
        let (_, i) = self.script_record(script, steps)?;
        let scripts = self.scripts?;
        let s = sub(d, scripts, scripts + 6 + i * 6)?;
        if let Some(lang) = language {
            let count = (u16_at(d, s + 2)? as usize).min(d.len().saturating_sub(s + 4) / 6).min(MAX_RECORDS);
            for i in 0..count {
                op();
                *steps += 1;
                if d.get(s + 4 + i * 6..s + 8 + i * 6) == Some(&lang[..]) {
                    return sub(d, s, s + 8 + i * 6);
                }
            }
        }
        sub(d, s, s)
    }

    /// The script record HarfBuzz picks for a run of `script`: the first of the script's tags
    /// (see `script_tags`) the table has, else DFLT, dflt, then latn. Its tag and index, or None
    /// when the table has none of them. Each record looked at is a step, added to `steps`.
    fn script_record(&self, script: Tag, steps: &mut usize) -> Option<(Tag, usize)> {
        let d = self.data;
        let scripts = self.scripts?;
        let tags = script_tags(script);
        let n = (u16_at(d, scripts)? as usize).min(d.len().saturating_sub(scripts + 2) / 6).min(MAX_RECORDS);
        let mut looked = 0;
        let found = tags.iter().chain([b"DFLT", b"dflt", b"latn"]).find_map(|tag| {
            (0..n)
                .find(|&i| {
                    op();
                    looked += 1;
                    d.get(scripts + 2 + i * 6..scripts + 6 + i * 6) == Some(&tag[..])
                })
                .map(|i| (*tag, i))
        });
        *steps += looked;
        found
    }

    /// The script HarfBuzz picks from the table for a run of `script` (see `script_record`), and
    /// the steps it took.
    pub fn chosen_script(&self, script: Tag) -> (Option<Tag>, usize) {
        let mut steps = 0;
        let found = self.script_record(script, &mut steps).map(|(tag, _)| tag);
        (found, steps)
    }

    /// The lookups features `tags` turn on, each with the mask of the glyphs it applies to,
    /// in lookup order.
    #[cfg(test)]
    pub fn lookups_for(&self, script: Tag, language: Option<Tag>, tags: &[(Tag, u32)]) -> Vec<(u16, u32)> {
        let features: Vec<Feature> = tags.iter().map(|&(tag, mask)| Feature { tag, mask, stage: 0, auto_zwj: true, auto_zwnj: true, per_syllable: false }).collect();
        self.lookups_counted(script, language, &features).0.into_iter().map(|l| (l.index, l.mask)).collect()
    }

    /// Feature record `index`: its tag and its feature table. None for an index past the list
    /// or a record whose offset can't be read (which isn't taken for a null one), and no table
    /// for one the font leaves out (a null offset), which turns on no lookups.
    fn feature(&self, index: u16) -> Option<(&'a [u8], Option<usize>)> {
        let d = self.data;
        let list = self.features?;
        if index >= u16_at(d, list)? {
            return None;
        }
        let rec = list + 2 + index as usize * 6;
        Some((d.get(rec..rec + 4)?, offset(d, list, rec + 4)?))
    }

    /// The lookups `features` turn on, stage by stage and in lookup order within a stage, each
    /// once a stage with the masks of every feature that turns it on there (and passing over ZWJ
    /// only if all of them do); and the steps it took: script and language records looked at,
    /// lookup indices read, and the features listed. As HarfBuzz finds them, each feature is the
    /// first of the language system's with its tag, and the language system's required feature
    /// is applied whatever its tag, to every glyph, in the stage of the feature with its tag (or
    /// the first). Each feature counts once however often a language system lists it, at most
    /// `MAX_RECORDS` are listed, and at most `MAX_LOOKUP_REFS` lookup indices are read, however
    /// large or many the feature tables are. Lookup indices past the lookup list are left out.
    pub fn lookups_counted(&self, script: Tag, language: Option<Tag>, features: &[Feature]) -> (Vec<LookupRef>, usize) {
        let d = self.data;
        let mut steps = 0;
        let Some((required, indices)) = self.feature_indices(script, language, &mut steps) else { return (Vec::new(), steps) };
        let lookup_count = self.lookups.and_then(|l| u16_at(d, l)).unwrap_or(0);
        // Each feature asked for, at the first index with its tag, then the required feature
        let mut chosen: Vec<(u16, Feature)> = Vec::new();
        for &fi in &indices {
            let Some((tag, _)) = self.feature(fi) else { continue };
            if let Some(f) = features.iter().find(|f| &f.tag[..] == tag)
                && !chosen.iter().any(|(_, c)| c.tag == f.tag)
            {
                chosen.push((fi, *f));
            }
        }
        if let Some(fi) = required
            && let Some((tag, _)) = self.feature(fi)
        {
            let stage = features.iter().filter(|f| &f.tag[..] == tag).map(|f| f.stage).min().unwrap_or(0);
            chosen.push((fi, Feature { stage, ..Feature::global([tag[0], tag[1], tag[2], tag[3]]) }));
        }
        let mut refs = 0;
        let mut found: Vec<LookupRef> = Vec::new();
        'features: for (fi, f) in chosen {
            let Some((_, Some(feature))) = self.feature(fi) else { continue };
            let lookups = u16_at(d, feature + 2).unwrap_or(0) as usize;
            for k in 0..lookups {
                if refs == MAX_LOOKUP_REFS {
                    break 'features;
                }
                op();
                refs += 1;
                steps += 1;
                if let Some(index) = u16_at(d, feature + 4 + k * 2).filter(|&i| i < lookup_count) {
                    found.push(LookupRef { index, mask: f.mask, stage: f.stage, auto_zwj: f.auto_zwj, auto_zwnj: f.auto_zwnj, per_syllable: f.per_syllable });
                }
            }
        }
        // Each lookup once a stage, with the masks of every feature that turns it on there
        found.sort_unstable_by_key(|l| (l.stage, l.index));
        let mut out: Vec<LookupRef> = Vec::with_capacity(found.len());
        for l in found {
            match out.last_mut() {
                Some(e) if (e.stage, e.index) == (l.stage, l.index) => {
                    e.mask |= l.mask;
                    e.auto_zwj &= l.auto_zwj;
                    e.auto_zwnj &= l.auto_zwnj;
                }
                _ => out.push(l),
            }
        }
        (out, steps)
    }

    /// Whether the language system for `script` lists a feature `tag` (with lookups or not; its
    /// required feature isn't looked at, as HarfBuzz finds features), and the steps it took, as
    /// `lookups_counted` counts them. A feature the font leaves out (a null offset) is listed,
    /// as HarfBuzz finds it; one whose record or table can't be read (its lookup count) isn't.
    pub fn has_feature(&self, script: Tag, language: Option<Tag>, tag: Tag) -> (bool, usize) {
        let d = self.data;
        let mut steps = 0;
        let Some((_, indices)) = self.feature_indices(script, language, &mut steps) else { return (false, steps) };
        let has = indices.iter().any(|&fi| self.feature(fi).is_some_and(|(t, table)| t == &tag[..] && table.is_none_or(|f| u16_at(d, f + 2).is_some())));
        (has, steps)
    }

    /// The language system for `script`'s required feature, if it has one, and the features it
    /// lists, in its order; the records read are added to `steps`.
    fn feature_indices(&self, script: Tag, language: Option<Tag>, steps: &mut usize) -> Option<(Option<u16>, Vec<u16>)> {
        let d = self.data;
        let ls = self.lang_sys(script, language, steps)?;
        let required = u16_at(d, ls + 2).filter(|&r| r != 0xffff);
        let count = (u16_at(d, ls + 4).unwrap_or(0) as usize).min(d.len().saturating_sub(ls + 6) / 2).min(MAX_RECORDS);
        let indices: Vec<u16> = (0..count)
            .filter_map(|i| {
                op();
                u16_at(d, ls + 6 + i * 2)
            })
            .collect();
        *steps += indices.len() + usize::from(required.is_some());
        Some((required, indices))
    }

    /// Lookup `index`: its type, flag, mark filtering set, and its subtables' offsets
    /// (extension subtables followed to what they hold). Reading it is a unit of work, and one
    /// more for each subtable. An index past the lookup list, or a lookup the font leaves out (a
    /// null offset), is none, as is one with an extension subtable pointing nowhere (a null
    /// offset to what it holds, which is broken); null subtables and extension subtables of a
    /// format there isn't (only 1) are left out.
    /// `extension_type` is the table's (7 for GSUB, 9 for GPOS), which says which it is. The
    /// lookup passes over ZWJ (as HarfBuzz's lookups for all but its "manual ZWJ" features do).
    pub fn lookup(&self, index: u16, extension_type: u16, work: &Work) -> Option<Lookup> {
        let d = self.data;
        let list = self.lookups?;
        if index >= u16_at(d, list)? {
            return None;
        }
        let at = sub(d, list, list + 2 + index as usize * 2)?;
        let outer = u16_at(d, at)?;
        let flag = u16_at(d, at + 2)?;
        let n = u16_at(d, at + 4)? as usize;
        if !work.spend(1 + n) {
            return None;
        }
        let mut kind = outer;
        let mut subtables = Vec::with_capacity(n);
        for i in 0..n {
            op();
            let offset = u16_at(d, at + 6 + i * 2)? as usize;
            let s = (offset != 0).then_some(at + offset);
            if outer != extension_type {
                subtables.extend(s);
                continue;
            }
            // Each extension subtable points to its own subtable; all of a lookup's must be of
            // one type (a null one, or one of a format there isn't, has type 0 and holds
            // nothing, as HarfBuzz reads them)
            let format = match s {
                Some(s) => u16_at(d, s)?,
                None => 0,
            };
            let inner = match s {
                Some(s) if format == 1 => u16_at(d, s + 2)?,
                _ => 0,
            };
            if i > 0 && inner != kind {
                return None;
            }
            kind = inner;
            // An extension pointing nowhere (a null offset to its subtable) is broken: the
            // lookup is left out (HarfBuzz drops the whole table)
            if let Some(s) = s.filter(|_| format == 1) {
                let inner_at = u32_at(d, s + 4)? as usize;
                if inner_at == 0 {
                    return None;
                }
                subtables.push(s.checked_add(inner_at)?);
            }
        }
        let mark_set = if flag & 0x10 != 0 { u16_at(d, at + 6 + n * 2) } else { None };
        Some(Lookup { kind, flag, mark_set, gpos: extension_type == 9, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables })
    }
}

/// A feature a run turns on: its tag, the mask of the glyphs it applies to, the stage it's
/// applied in (a stage's lookups are applied together in lookup order, and the stages one after
/// another, as HarfBuzz applies them), whether its lookups pass over ZWJ when matching
/// (HarfBuzz's "manual ZWJ" features don't) and over ZWNJ in context ("manual ZWNJ" features
/// don't), and whether what they match stays in one syllable (HarfBuzz's "per syllable").
#[derive(Clone, Copy, Debug)]
pub(crate) struct Feature {
    pub tag: Tag,
    pub mask: u32,
    pub stage: u8,
    pub auto_zwj: bool,
    pub auto_zwnj: bool,
    pub per_syllable: bool,
}

impl Feature {
    /// Applied to every glyph, in stage 0, passing over joiners, across syllables.
    pub const fn global(tag: Tag) -> Feature {
        Feature { tag, mask: crate::GLOBAL, stage: 0, auto_zwj: true, auto_zwnj: true, per_syllable: false }
    }
}

/// A lookup a run applies: its index, mask, stage, and how it matches (as its features'
/// `Feature`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LookupRef {
    pub index: u16,
    pub mask: u32,
    pub stage: u8,
    pub auto_zwj: bool,
    pub auto_zwnj: bool,
    pub per_syllable: bool,
}

impl LookupRef {
    /// Lookup `index` for every glyph, in stage 0, passing over joiners, across syllables.
    #[cfg(test)]
    pub const fn plain(index: u16) -> LookupRef {
        LookupRef { index, mask: crate::GLOBAL, stage: 0, auto_zwj: true, auto_zwnj: true, per_syllable: false }
    }
}

pub(crate) struct Lookup {
    pub kind: u16,
    pub flag: u16,
    pub mark_set: Option<u16>,
    /// A GPOS lookup (which passes over every default-ignorable character), else GSUB.
    pub gpos: bool,
    /// Whether it passes over ZWJ matching its input (a nested lookup takes the one it's
    /// applied from's).
    pub auto_zwj: bool,
    /// Whether it passes over ZWNJ matching what comes before or after its input.
    pub auto_zwnj: bool,
    /// Whether what it matches stays in the syllable it starts in (`syllable`, set as it's
    /// applied at each glyph; 0 is none).
    pub per_syllable: bool,
    pub syllable: u8,
    /// The mask its input's glyphs must meet (what comes before or after it needn't).
    pub mask: u32,
    pub subtables: Vec<usize>,
}

/// How a lookup's matching treats a glyph: passes over it, passes over it unless it's the glyph
/// wanted there (a default-ignorable character), or stops at it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Skip {
    Yes,
    Maybe,
    No,
}

/// A default-ignorable character (as HarfBuzz lists them), until a substitution replaces its
/// glyph: lookups pass over it as they match (see [`Lookup::skip`]).
pub(crate) const IGNORABLE: u8 = 1;
/// Zero width non-joiner: blocks GSUB's input (ligatures form only across it in context).
pub(crate) const ZWNJ: u8 = 2;
/// Zero width joiner: blocks the input of "manual ZWJ" features.
pub(crate) const ZWJ: u8 = 4;
/// Mongolian free variation selectors, tag characters and a combining grapheme joiner that kept
/// marks apart: GSUB doesn't pass over them, GPOS does.
pub(crate) const GSUB_KEEPS: u8 = 8;

impl Lookup {
    /// Whether this lookup passes over `glyph` (as its flag asks to skip marks, ligatures...).
    pub fn skips(&self, gdef: &Gdef, glyph: u16, class: u8) -> bool {
        match class {
            BASE if self.flag & 0x02 != 0 => true,
            LIGATURE if self.flag & 0x04 != 0 => true,
            MARK => {
                if self.flag & 0x08 != 0 {
                    return true;
                }
                // A set past the sets the font has is no set: HarfBuzz drops the flag, and the
                // mark attachment class (if any) decides. Sets that can't be read aren't none:
                // the set covers no glyph
                if let Some(set) = self.mark_set.filter(|&set| gdef.mark_set_count().is_none_or(|n| set < n)) {
                    return !gdef.in_mark_set(set, glyph);
                }
                let wanted = self.flag >> 8;
                wanted != 0 && gdef.attach_class(glyph) != wanted
            }
            _ => false,
        }
    }

    /// Whether `g` may be matched (its input with its mask, either in its syllable), as
    /// HarfBuzz's matcher allows: one that may not is passed over if it may be, otherwise it
    /// stops matching.
    pub fn fits(&self, g: &crate::Glyph, context: bool) -> bool {
        (context || g.mask & self.mask != 0) && (!self.per_syllable || self.syllable == 0 || g.syllable == self.syllable)
    }

    /// How matching passes over `g` (looking for a lookup's input, or with `context` for what
    /// comes before or after it), as HarfBuzz's skipping iterator does: glyphs the lookup's flag
    /// skips, then default-ignorable characters, except ZWNJ in GSUB's input, ZWJ in a manual-ZWJ
    /// feature's input, and the characters GSUB keeps.
    pub fn skip(&self, gdef: &Gdef, g: &crate::Glyph, context: bool) -> Skip {
        if self.skips(gdef, g.id, g.class) {
            return Skip::Yes;
        }
        let ig = g.ignorable;
        if ig & IGNORABLE != 0
            && (self.gpos || (context && self.auto_zwnj) || ig & ZWNJ == 0)
            && (context || self.auto_zwj || ig & ZWJ == 0)
            && (self.gpos || ig & GSUB_KEEPS == 0)
        {
            Skip::Maybe
        } else {
            Skip::No
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::words;

    const LIGA: Feature = Feature { tag: *b"liga", mask: 1, stage: 0, auto_zwj: true, auto_zwnj: true, per_syllable: false };

    #[test]
    fn coverage_by_list_and_by_ranges() {
        let list = words(&[1, 3, 3, 7, 9]);
        assert_eq!((coverage(&list, 0, 3), coverage(&list, 0, 9), coverage(&list, 0, 8)), (Some(0), Some(2), None));
        // 10..=12 from index 0, 20..=20 from index 3
        let ranges = words(&[2, 2, 10, 12, 0, 20, 20, 3]);
        assert_eq!((coverage(&ranges, 0, 11), coverage(&ranges, 0, 20), coverage(&ranges, 0, 15)), (Some(1), Some(3), None));
        assert_eq!(coverage(&words(&[9]), 0, 1), None, "an unknown format");
    }

    #[test]
    fn searches_find_a_glyph_listed_in_the_part_of_a_table_that_can_be_read() {
        // A list of 100 glyphs of which the data holds 5, 6 and 7
        let list = words(&[1, 100, 5, 6, 7]);
        assert_eq!((coverage(&list, 0, 5), coverage(&list, 0, 7), coverage(&list, 0, 8)), (Some(0), Some(2), None));
        // 100 ranges, of which the data holds 10..=12 from index 0 and 20..=20 from index 3,
        // then half a range
        let ranges = words(&[2, 100, 10, 12, 0, 20, 20, 3, 30, 40]);
        assert_eq!((coverage(&ranges, 0, 10), coverage(&ranges, 0, 20), coverage(&ranges, 0, 35)), (Some(0), Some(3), None));
        // 100 class ranges, of which the data holds 10..=12 in class 1 and 20..=20 in class 2:
        // a glyph past them may be in one that can't be read, which isn't class 0
        let classes = words(&[2, 100, 10, 12, 1, 20, 20, 2, 30]);
        let read = |g| class_read(&classes, Some(0), g);
        assert_eq!((read(10), read(20), read(15), read(30)), (Some(1), Some(2), None, None));
        // All of them held: a glyph in none is class 0
        assert_eq!(class_read(&words(&[2, 2, 10, 12, 1, 20, 20, 2]), Some(0), 15), Some(0));
    }

    #[test]
    fn reading_at_an_offset_past_what_an_address_holds_is_none() {
        // As an extension subtable's 32-bit offset can make one on a 32-bit system
        let d = words(&[1, 2]);
        assert_eq!((u16_at(&d, usize::MAX - 1), u32_at(&d, usize::MAX - 2), u16_at(&d, 2)), (None, None, Some(2)));
    }

    #[test]
    fn classes_by_array_and_by_ranges() {
        // Glyphs 5, 6, 7 in classes 1, 0, 2
        let array = words(&[1, 5, 3, 1, 0, 2]);
        assert_eq!((class(&array, Some(0), 5), class(&array, Some(0), 6), class(&array, Some(0), 7), class(&array, Some(0), 8)), (1, 0, 2, 0));
        // A range near the top of the glyph ids, which start + count would overflow
        let high = words(&[1, 65530, 10, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        assert_eq!((class(&high, Some(0), 65535), class(&high, Some(0), 5)), (6, 0));
        let ranges = words(&[2, 1, 100, 199, 4]);
        assert_eq!((class(&ranges, Some(0), 150), class(&ranges, Some(0), 200)), (4, 0));
    }

    #[test]
    fn a_class_gdef_does_not_define_is_no_class() {
        // Glyphs 1 to 4 in classes 4 (component), 259, 3 and 1: as HarfBuzz takes them, only
        // 1, 2 and 3 are classes (259 isn't 3 cut to a byte)
        let mut gdef = words(&[1, 0, 12, 0, 0, 0]);
        gdef.extend(words(&[1, 1, 4, 4, 259, 3, 1]));
        let gdef = Gdef::parse(&gdef);
        assert_eq!((1..=4).map(|g| gdef.class(g)).collect::<Vec<_>>(), vec![0, 0, MARK, BASE]);
        assert_eq!(gdef.class_or(2, MARK), 0);
    }

    #[test]
    fn a_mark_glyph_set_the_font_leaves_out_covers_no_glyph() {
        // GDEF 1.2 with mark glyph sets at 14: set 0's offset is 0 (which once read the sets
        // table as a coverage table covering glyph 0), set 1 covers glyph 5
        let mut gdef = words(&[1, 2, 0, 0, 0, 0, 14]);
        gdef.extend(words(&[1, 2, 0, 0, 0, 12, 1, 1, 5]));
        let gdef = Gdef::parse(&gdef);
        assert!(!gdef.in_mark_set(0, 0) && !gdef.in_mark_set(0, 5));
        assert!(gdef.in_mark_set(1, 5) && !gdef.in_mark_set(1, 0));
    }

    #[test]
    fn lookup_flags_skip_marks_ligatures_and_other_mark_classes() {
        // GDEF 1.0: glyph classes at 12 (glyph 1 base, 2 ligature, 3 and 4 marks), mark
        // attachment classes at 26 (glyph 4 in class 2)
        let mut gdef = words(&[1, 0, 12, 0, 0, 26]);
        gdef.extend(words(&[1, 1, 4, 1, 2, 3, 3]));
        gdef.extend(words(&[1, 4, 1, 2]));
        let gdef = Gdef::parse(&gdef);
        assert_eq!((gdef.class(1), gdef.class(2), gdef.class(3)), (BASE, LIGATURE, MARK));
        let lookup = |flag: u16| Lookup { kind: 1, flag, mark_set: None, gpos: false, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: Vec::new() };
        assert!(lookup(0x08).skips(&gdef, 3, MARK) && !lookup(0x08).skips(&gdef, 1, BASE));
        assert!(lookup(0x04).skips(&gdef, 2, LIGATURE));
        // Only marks of attachment class 2: glyph 4 stays, glyph 3 is skipped
        assert!(lookup(0x0200).skips(&gdef, 3, MARK) && !lookup(0x0200).skips(&gdef, 4, MARK));
    }

    #[test]
    fn default_ignorable_characters_are_passed_over_as_harfbuzz_passes_them() {
        let gdef = Gdef::default();
        let with = |ignorable: u8| crate::Glyph { ignorable, ..crate::testing::glyph(1, BASE) };
        let lookup = |gpos: bool, auto_zwj: bool| Lookup { kind: 1, flag: 0, mark_set: None, gpos, auto_zwj, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: Vec::new() };
        // (GPOS, passes over ZWJ, context): what's passed over
        for (gpos, auto_zwj, context) in [(false, true, false), (false, false, false), (false, false, true), (true, true, false), (true, false, false)] {
            let l = lookup(gpos, auto_zwj);
            let skip = |ignorable: u8| l.skip(&gdef, &with(ignorable), context);
            let maybe = |yes: bool| if yes { Skip::Maybe } else { Skip::No };
            let case = (gpos, auto_zwj, context);
            assert_eq!(skip(0), Skip::No, "{case:?}");
            assert_eq!(skip(IGNORABLE), Skip::Maybe, "{case:?}");
            // ZWNJ: only GPOS and GSUB's context pass over it
            assert_eq!(skip(IGNORABLE | ZWNJ), maybe(gpos || context), "{case:?}");
            // ZWJ: only lookups that pass over it, and context
            assert_eq!(skip(IGNORABLE | ZWJ), maybe(auto_zwj || context), "{case:?}");
            // Free variation selectors and the like: only GPOS
            assert_eq!(skip(IGNORABLE | GSUB_KEEPS), maybe(gpos), "{case:?}");
        }
        // A glyph the lookup's flag skips is passed over whatever it is
        let marks = Lookup { kind: 1, flag: 0x08, mark_set: None, gpos: false, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: Vec::new() };
        assert_eq!(marks.skip(&gdef, &crate::Glyph { ignorable: IGNORABLE | ZWNJ, ..crate::testing::glyph(1, MARK) }, false), Skip::Yes);
    }

    #[test]
    fn lookups_are_found_stage_by_stage() {
        // liga turns on lookups 0 and 2, calt 1 and 2
        let d = crate::testing::layout_of(&[(b"liga", &[0, 2]), (b"calt", &[1, 2])], words(&[3]));
        let t = Table::parse(&d).unwrap();
        let feature = |tag: &[u8; 4], mask: u32, stage: u8, auto_zwj: bool| Feature { tag: *tag, mask, stage, auto_zwj, auto_zwnj: true, per_syllable: false };
        let at = |index: u16, mask: u32, stage: u8, auto_zwj: bool| LookupRef { index, mask, stage, auto_zwj, auto_zwnj: true, per_syllable: false };
        // One stage: each lookup once, in order, lookup 2 with both masks and passing over ZWJ
        // only if both features do
        let (one, _) = t.lookups_counted(*b"latn", None, &[feature(b"liga", 1, 0, true), feature(b"calt", 2, 0, false)]);
        assert_eq!(one, vec![at(0, 1, 0, true), at(1, 2, 0, false), at(2, 3, 0, false)]);
        // calt in an earlier stage: its lookups first, and lookup 2 in both stages
        let (two, _) = t.lookups_counted(*b"latn", None, &[feature(b"liga", 1, 1, true), feature(b"calt", 2, 0, false)]);
        assert_eq!(two, vec![at(1, 2, 0, false), at(2, 2, 0, false), at(0, 1, 1, true), at(2, 1, 1, true)]);
        assert_eq!((t.has_feature(*b"latn", None, *b"calt").0, t.has_feature(*b"latn", None, *b"rclt").0), (true, false));
    }

    #[test]
    fn the_script_harfbuzz_picks_is_the_first_of_the_scripts_tags_then_dflt_dflt_or_latn() {
        // A GSUB listing `scripts`, each with no features
        let table = |scripts: &[&[u8; 4]]| {
            let mut d = Vec::new();
            for v in [1u16, 0, 10, 0, 0, scripts.len() as u16] {
                crate::testing::be16(&mut d, v);
            }
            for s in scripts {
                d.extend(*s);
                crate::testing::be16(&mut d, 0);
            }
            d
        };
        let chosen = |scripts: &[&[u8; 4]], script: &[u8; 4]| Table::parse(&table(scripts)).unwrap().chosen_script(*script).0;
        // Devanagari's tags are dev3, dev2 and deva, Myanmar's mym2 and mymr
        assert_eq!(chosen(&[b"DFLT", b"dev2", b"deva"], b"deva"), Some(*b"dev2"));
        assert_eq!(chosen(&[b"dev2", b"dev3", b"deva"], b"deva"), Some(*b"dev3"));
        assert_eq!(chosen(&[b"DFLT", b"mym2", b"mymr"], b"mymr"), Some(*b"mym2"));
        assert_eq!(chosen(&[b"DFLT", b"mymr"], b"mymr"), Some(*b"mymr"));
        assert_eq!(chosen(&[b"DFLT", b"latn"], b"deva"), Some(*b"DFLT"));
        assert_eq!(chosen(&[b"dflt", b"latn"], b"deva"), Some(*b"dflt"));
        assert_eq!(chosen(&[b"cyrl", b"latn"], b"syrc"), Some(*b"latn"));
        assert_eq!(chosen(&[b"cyrl"], b"syrc"), None);
        // Each record looked at is a step: syrc against both, then DFLT, dflt and latn
        assert_eq!(Table::parse(&table(&[b"cyrl", b"latn"])).unwrap().chosen_script(*b"syrc").1, 2 + 2 + 2 + 2);
    }

    #[test]
    fn a_fonts_features_name_their_lookups_in_order() {
        let font = fabric_font::Font::from_bytes(include_bytes!("../tests/fonts/NotoSans-test.ttf"), 0).unwrap();
        let gpos = Table::parse(font.table(*b"GPOS").unwrap()).unwrap();
        let kern = gpos.lookups_for(*b"latn", None, &[(*b"kern", 1)]);
        assert!(!kern.is_empty() && kern.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(gpos.lookups_for(*b"latn", None, &[(*b"zzzz", 1)]).is_empty());
        // A script the font doesn't list falls back to its default
        assert_eq!(gpos.lookups_for(*b"xxxx", None, &[(*b"kern", 1)]).is_empty(), kern.is_empty());
        let lookup = gpos.lookup(kern[0].0, 9, &Work::new(1 << 20)).unwrap();
        assert!(!lookup.subtables.is_empty() && lookup.kind != 9, "extensions are followed");
    }

    #[test]
    fn a_feature_listed_over_and_over_is_read_once() {
        // Feature 0 listed 6 times, turning on 5,000 lookups
        let lookups: Vec<u16> = (0..5_000).collect();
        let d = crate::testing::layout(b"liga", 6, &lookups, words(&[5_000]));
        let (out, steps) = Table::parse(&d).unwrap().lookups_counted(*b"latn", None, &[LIGA]);
        let out: Vec<(u16, u32)> = out.iter().map(|l| (l.index, l.mask)).collect();
        assert_eq!(out, lookups.iter().map(|&l| (l, 1)).collect::<Vec<_>>());
        // Lookups, the features listed, and the two scripts looked at (latn, then DFLT)
        assert!(steps <= 5_000 + 6 + 2, "{steps} steps");
    }

    #[test]
    fn feature_tables_that_overlap_are_read_no_more_than_the_table_holds() {
        // 200 features, each its own record, all pointing at one feature table of 5,000 lookups
        let (features, lookups) = (200usize, 5_000usize);
        let feature_list = 28 + 2 * features;
        // The lookup list is the feature table's count of lookups read as one (only its count
        // is read here), so every lookup it names is in the list
        let lookup_list = feature_list + 2 + 6 * features + 2;
        let mut d = words(&[1, 0, 10, feature_list as i32, lookup_list as i32, 1]);
        d.extend(b"DFLT");
        d.extend(words(&[8, 4, 0, 0, -1, features as i32]));
        d.extend(words(&(0..features as i32).collect::<Vec<_>>()));
        d.extend(words(&[features as i32]));
        for _ in 0..features {
            d.extend(b"liga");
            d.extend(words(&[(2 + 6 * features) as i32]));
        }
        d.extend(words(&[0, lookups as i32]));
        d.extend(words(&(0..lookups as i32).collect::<Vec<_>>()));
        let (out, steps) = Table::parse(&d).unwrap().lookups_counted(*b"latn", None, &[LIGA]);
        let out: Vec<(u16, u32)> = out.iter().map(|l| (l.index, l.mask)).collect();
        assert_eq!(out.len(), lookups);
        assert!(steps <= d.len(), "{steps} steps for {} bytes", d.len());
    }

    #[test]
    fn script_and_feature_counts_are_read_only_as_far_as_the_table_goes() {
        // 65,535 scripts, languages or features, where the table holds one or none
        for (scripts, languages, features) in [(65_535, 0, 1), (1, 65_535, 1), (1, 0, 65_535)] {
            let mut d = words(&[1, 0, 10, 0, 0, scripts]);
            d.extend(b"DFLT");
            d.extend(words(&[8, 4, languages, 0, -1, features, 0]));
            let before = ops();
            let found = Table::parse(&d).unwrap().lookups_for(*b"latn", Some(*b"ENG "), &[(*b"liga", 1)]);
            assert!(found.is_empty());
            assert!(ops() - before <= d.len(), "{} steps for {} bytes", ops() - before, d.len());
        }
    }

    #[test]
    fn a_runs_lookups_are_found_in_steps_no_table_size_can_raise() {
        // 4,000 features, each its own record, all pointing at one feature table of 65,535
        // lookups, in a table padded to over a megabyte
        let (features, lookups) = (4000usize, 65_535usize);
        let feature_list = 28 + 2 * features;
        // The lookup list is the feature table's count of lookups read as one (only its count
        // is read here), so every lookup it names is in the list
        let lookup_list = feature_list + 2 + 6 * features + 2;
        let mut d = words(&[1, 0, 10, feature_list as i32, lookup_list as i32, 1]);
        d.extend(b"DFLT");
        d.extend(words(&[8, 4, 0, 0, -1, features as i32]));
        d.extend(words(&(0..features as i32).collect::<Vec<_>>()));
        d.extend(words(&[features as i32]));
        for _ in 0..features {
            d.extend(b"liga");
            d.extend(words(&[(2 + 6 * features) as i32]));
        }
        d.extend(words(&[0, lookups as i32]));
        d.extend(words(&(0..lookups as i32).collect::<Vec<_>>()));
        d.resize(d.len() + (1 << 20), 0);
        let before = ops();
        let (out, steps) = Table::parse(&d).unwrap().lookups_counted(*b"latn", None, &[LIGA]);
        let out: Vec<(u16, u32)> = out.iter().map(|l| (l.index, l.mask)).collect();
        let taken = ops() - before;
        assert_eq!(out, (0..MAX_LOOKUP_REFS as u16).map(|l| (l, 1)).collect::<Vec<_>>());
        assert!(steps <= MAX_RECORDS + MAX_LOOKUP_REFS + 4 && taken <= MAX_RECORDS + MAX_LOOKUP_REFS + 4, "{steps} steps, {taken} taken");

        // 65,535 scripts, then 65,535 languages, all there, none of them asked for
        let n = 65_535usize;
        let mut d = words(&[1, 0, 10, 0, 0, n as i32]);
        for _ in 0..n {
            d.extend(b"xxxx");
            d.extend(words(&[0]));
        }
        let before = ops();
        assert!(Table::parse(&d).unwrap().lookups_for(*b"latn", None, &[(*b"liga", 1)]).is_empty());
        let taken = ops() - before;
        assert!(taken <= 4 * MAX_RECORDS, "{taken} script records read");
        let mut d = words(&[1, 0, 10, 0, 0, 1]);
        d.extend(b"DFLT");
        d.extend(words(&[8, 0, n as i32]));
        for _ in 0..n {
            d.extend(b"xxxx");
            d.extend(words(&[0]));
        }
        let before = ops();
        assert!(Table::parse(&d).unwrap().lookups_for(*b"latn", Some(*b"ENG "), &[(*b"liga", 1)]).is_empty());
        let taken = ops() - before;
        assert!(taken <= 2 * MAX_RECORDS, "{taken} script and language records read");
    }

    /// A GSUB with one lookup of `kinds.len()` extension subtables, each holding a single
    /// substitution of the given type.
    fn extension_lookup(inner: &[u16]) -> Vec<u8> {
        // Header (10 bytes): no scripts or features, lookup list at 10
        let mut d = words(&[1, 0, 0, 0, 10]);
        // Lookup list: one lookup, at 4 from the list
        d.extend(words(&[1, 4]));
        // The lookup: type 7, no flag, its subtables
        d.extend(words(&[7, 0, inner.len() as i32]));
        let first = 6 + inner.len() * 2;
        for k in 0..inner.len() {
            d.extend(words(&[(first + k * 8) as i32]));
        }
        for (k, &t) in inner.iter().enumerate() {
            // Each extension: format 1, its type, and a 32-bit offset to a subtable past them all
            let target = (first + inner.len() * 8 + k * 2 - (first + k * 8)) as u32;
            d.extend(words(&[1, t as i32]));
            d.extend(target.to_be_bytes());
        }
        d.extend(words(&vec![0; inner.len()]));
        d
    }

    #[test]
    fn every_extension_subtable_is_followed_to_its_own_subtable() {
        let d = extension_lookup(&[1, 1, 1]);
        let t = Table::parse(&d).unwrap();
        let lookup = t.lookup(0, 7, &Work::new(1 << 20)).unwrap();
        assert_eq!(lookup.kind, 1);
        assert_eq!(lookup.subtables.len(), 3);
        // Each subtable is the one its own extension points to, two bytes apart
        assert_eq!(lookup.subtables[1] - lookup.subtables[0], 2);
        assert_eq!(lookup.subtables[2] - lookup.subtables[1], 2);
        // Extension subtables of different types make the lookup unusable
        assert!(Table::parse(&extension_lookup(&[1, 4])).unwrap().lookup(0, 7, &Work::new(1 << 20)).is_none());
    }

    /// A lookup list of `n` lookups, each of no subtables.
    fn empty_lookups(n: usize) -> Vec<u8> {
        crate::testing::lookup_list(&vec![(1, 0, Vec::new()); n])
    }

    #[test]
    fn the_required_feature_is_applied_whatever_its_tag_to_every_glyph_in_its_features_stage() {
        use crate::testing::layout_lang_sys;
        let features: &[(&[u8; 4], &[u16])] = &[(b"zzzz", &[0]), (b"ccmp", &[1]), (b"calt", &[2])];
        let asked = [Feature { tag: *b"ccmp", mask: 2, stage: 0, auto_zwj: true, auto_zwnj: true, per_syllable: false }, Feature { tag: *b"calt", mask: 4, stage: 1, auto_zwj: false, auto_zwnj: true, per_syllable: false }];
        let at = |index: u16, mask: u32, stage: u8, auto_zwj: bool| LookupRef { index, mask, stage, auto_zwj, auto_zwnj: true, per_syllable: false };
        let found = |required: u16, listed: &[u16]| Table::parse(&layout_lang_sys(b"DFLT", required, listed, features, empty_lookups(3))).unwrap().lookups_counted(*b"latn", None, &asked).0;
        // zzzz isn't asked for: its lookups apply all the same, to every glyph (mask 1), in the
        // first stage
        assert_eq!(found(0, &[1, 2]), vec![at(0, 1, 0, true), at(1, 2, 0, true), at(2, 4, 1, false)]);
        // calt is: in calt's stage, to every glyph (with calt's own mask too, as it's listed)
        assert_eq!(found(2, &[1, 2]), vec![at(1, 2, 0, true), at(2, 5, 1, false)]);
        assert_eq!(found(2, &[1]), vec![at(1, 2, 0, true), at(2, 1, 1, true)]);
        // A required feature past the feature list is none
        assert_eq!(found(3, &[1, 2]), vec![at(1, 2, 0, true), at(2, 4, 1, false)]);
        // It isn't a feature the language system has
        let t = layout_lang_sys(b"DFLT", 0, &[1, 2], features, empty_lookups(3));
        let t = Table::parse(&t).unwrap();
        assert_eq!((t.has_feature(*b"latn", None, *b"zzzz").0, t.has_feature(*b"latn", None, *b"calt").0), (false, true));
    }

    #[test]
    fn a_feature_whose_offset_or_table_cannot_be_read_is_not_listed() {
        use crate::testing::feature_list_last;
        let kern = |d: &[u8]| Table::parse(d).unwrap().has_feature(*b"latn", None, *b"kern").0;
        let d = feature_list_last(b"kern", 8);
        assert!(kern(&d), "as it is");
        // Cut after the record's tag, or in its offset
        assert!(!kern(&d[..38]) && !kern(&d[..39]));
        // Its table past the data, or cut before its lookup count
        assert!(!kern(&feature_list_last(b"kern", 0x100)) && !kern(&d[..41]));
        // A table the font leaves out (a null offset) is listed, as HarfBuzz finds it
        assert!(kern(&feature_list_last(b"kern", 0)[..40]));
    }

    #[test]
    fn a_feature_is_the_first_the_language_system_lists_with_its_tag() {
        // Two features tagged liga, the second listed first
        let d = crate::testing::layout_lang_sys(b"DFLT", 0xffff, &[1, 0], &[(b"liga", &[0]), (b"liga", &[1])], empty_lookups(2));
        assert_eq!(Table::parse(&d).unwrap().lookups_for(*b"latn", None, &[(*b"liga", 1)]), vec![(1, 1)]);
    }

    #[test]
    fn feature_and_lookup_indices_past_their_lists_are_left_out() {
        // liga turns on lookups 0 and 1, of a list of one
        let d = crate::testing::layout_of(&[(b"liga", &[0, 1])], empty_lookups(1));
        let t = Table::parse(&d).unwrap();
        assert_eq!(t.lookups_for(*b"latn", None, &[(*b"liga", 1)]), vec![(0, 1)]);
        assert!(t.lookup(0, 7, &Work::new(1 << 20)).is_some() && t.lookup(1, 7, &Work::new(1 << 20)).is_none());
        // Features liga and calt, with the feature list's count cut to 1: calt is past it
        let mut d = crate::testing::layout_of(&[(b"liga", &[0]), (b"calt", &[0])], empty_lookups(1));
        let list = u16_at(&d, 6).unwrap() as usize;
        d[list..list + 2].copy_from_slice(&1u16.to_be_bytes());
        let t = Table::parse(&d).unwrap();
        assert_eq!((t.lookups_for(*b"latn", None, &[(*b"calt", 1)]), t.has_feature(*b"latn", None, *b"calt").0), (vec![], false));
        assert_eq!(t.lookups_for(*b"latn", None, &[(*b"liga", 1)]), vec![(0, 1)]);
    }

    #[test]
    fn records_with_null_offsets_are_scripts_language_systems_features_and_lookups_the_font_leaves_out() {
        use crate::testing::{be16, layout_of};
        let liga = |t: &Table, language: Option<Tag>| t.lookups_for(*b"latn", language, &[(*b"liga", 1)]);
        let set = |d: &mut Vec<u8>, at: usize, v: u16| d[at..at + 2].copy_from_slice(&v.to_be_bytes());
        let d = layout_of(&[(b"liga", &[0])], empty_lookups(1));
        assert_eq!(liga(&Table::parse(&d).unwrap(), None), vec![(0, 1)], "as it is");
        // The script record's offset (at 16)
        let mut no_script = d.clone();
        set(&mut no_script, 16, 0);
        assert_eq!(liga(&Table::parse(&no_script).unwrap(), None), vec![]);
        // The feature record's offset: liga is listed, and turns on no lookups
        let mut no_feature = d.clone();
        let list = u16_at(&d, 6).unwrap() as usize;
        set(&mut no_feature, list + 6, 0);
        let t = Table::parse(&no_feature).unwrap();
        assert_eq!((liga(&t, None), t.has_feature(*b"latn", None, *b"liga").0), (vec![], true));
        // The lookup record's offset, with the lookup list padded after it
        let mut no_lookup = layout_of(&[(b"liga", &[0])], Vec::new());
        for v in [1u16, 0, 1, 0, 1, 6, 1, 6, 0, 1, 1, 5] {
            be16(&mut no_lookup, v);
        }
        assert!(Table::parse(&no_lookup).unwrap().lookup(0, 7, &Work::new(1 << 20)).is_none());
        // A language record's offset: its language system is none, not the script read as one
        // (whose language system count would be read as its required feature, liga's index 1)
        let mut d = Vec::new();
        for v in [1u16, 0, 10, 28, 48, 1] {
            be16(&mut d, v);
        }
        d.extend(b"DFLT");
        for v in [8u16, 0, 1] {
            be16(&mut d, v);
        }
        d.extend(b"ENG ");
        be16(&mut d, 0);
        be16(&mut d, 2);
        for (tag, at) in [(b"calt", 14u16), (b"liga", 14)] {
            d.extend(tag);
            be16(&mut d, at);
        }
        for v in [0u16, 1, 0] {
            be16(&mut d, v);
        }
        d.extend(empty_lookups(1));
        assert_eq!(d.len(), 48 + 10);
        assert_eq!(liga(&Table::parse(&d).unwrap(), Some(*b"ENG ")), vec![]);
        // A list the font leaves out holds nothing
        for at in [4, 6, 8] {
            let mut d = layout_of(&[(b"liga", &[0])], empty_lookups(1));
            set(&mut d, at, 0);
            let t = Table::parse(&d).unwrap();
            assert!(liga(&t, None).is_empty(), "{at}");
            assert_eq!(t.lookup(0, 7, &Work::new(1 << 20)).is_some(), at != 8, "{at}");
        }
    }

    #[test]
    fn only_major_version_1_tables_are_read() {
        let mut d = crate::testing::layout_of(&[(b"liga", &[0])], empty_lookups(1));
        assert!(Table::parse(&d).is_some());
        for major in [0u16, 2, 3] {
            d[0..2].copy_from_slice(&major.to_be_bytes());
            assert!(Table::parse(&d).is_none(), "{major}");
        }
    }

    #[test]
    fn null_subtables_and_extensions_of_a_format_there_isnt_are_left_out() {
        let w = Work::new(1 << 20);
        // Three extensions (at 26, 34 and 42), the first or second of format 2: of a format
        // there isn't, it has no type, which the others' doesn't match, as in HarfBuzz
        for at in [26, 34] {
            let mut d = extension_lookup(&[1, 1, 1]);
            d[at..at + 2].copy_from_slice(&2u16.to_be_bytes());
            assert!(Table::parse(&d).unwrap().lookup(0, 7, &w).is_none(), "{at}");
        }
        // The only one: a lookup of no type, with no subtables
        let mut d = extension_lookup(&[1]);
        d[22..24].copy_from_slice(&2u16.to_be_bytes());
        let lookup = Table::parse(&d).unwrap().lookup(0, 7, &w).unwrap();
        assert_eq!((lookup.kind, lookup.subtables.len()), (0, 0));
        // A null extension subtable has no type either (the second's offset at 22)
        let mut d = extension_lookup(&[1, 1]);
        d[22..24].copy_from_slice(&0u16.to_be_bytes());
        assert!(Table::parse(&d).unwrap().lookup(0, 7, &w).is_none());
        // A null subtable of any other lookup is left out (its offset at 20)
        let mut d = extension_lookup(&[1]);
        d[14..16].copy_from_slice(&1u16.to_be_bytes());
        let lookup = Table::parse(&d).unwrap().lookup(0, 7, &w).unwrap();
        assert_eq!((lookup.kind, lookup.subtables.len()), (1, 1));
        d[20..22].copy_from_slice(&0u16.to_be_bytes());
        let lookup = Table::parse(&d).unwrap().lookup(0, 7, &w).unwrap();
        assert_eq!((lookup.kind, lookup.subtables.len()), (1, 0));
    }

    #[test]
    fn a_mark_glyph_set_past_the_sets_or_of_a_format_there_isnt_covers_no_glyph() {
        // GDEF 1.2 with one mark glyph set (at 14), covering glyph 5; then words read as a
        // second set's offset, to a coverage of glyph 5
        let mut gdef = words(&[1, 2, 0, 0, 0, 0, 14]);
        gdef.extend(words(&[1, 1, 0, 12, 0, 12, 1, 1, 5]));
        assert!(Gdef::parse(&gdef).in_mark_set(0, 5));
        assert!(!Gdef::parse(&gdef).in_mark_set(1, 5));
        gdef[14..16].copy_from_slice(&2u16.to_be_bytes());
        assert!(!Gdef::parse(&gdef).in_mark_set(0, 5));
    }

    #[test]
    fn a_mark_filtering_set_the_font_has_not_got_leaves_the_attachment_class_to_decide() {
        // GDEF 1.2: glyphs 3 and 4 marks (classes at 14), of attachment classes 1 and 2 (at 24),
        // one mark glyph set (at 34) covering glyph 9 alone
        let mut gdef = words(&[1, 2, 14, 0, 0, 24, 34]);
        gdef.extend(words(&[1, 3, 2, 3, 3]));
        gdef.extend(words(&[1, 3, 2, 1, 2]));
        gdef.extend(words(&[1, 1, 0, 8, 1, 1, 9]));
        let lookup = |flag: u16, set: u16| Lookup { kind: 4, flag, mark_set: Some(set), gpos: false, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: Vec::new() };
        let skipped = |gdef: &[u8], flag: u16, set: u16| [3, 4].map(|g| lookup(flag, set).skips(&Gdef::parse(gdef), g, MARK));
        // Set 0 is the font's: it passes over the marks it doesn't cover
        assert_eq!(skipped(&gdef, 0x10, 0), [true, true]);
        // Set 1 is past its sets: as HarfBuzz drops the flag, no mark is passed over, or with an
        // attachment class (1) those of another
        assert_eq!(skipped(&gdef, 0x10, 1), [false, false]);
        assert_eq!(skipped(&gdef, 0x0110, 1), [false, true]);
        // So is set 0 with sets of a format there isn't, a count of 0, or before GDEF 1.2
        for (at, v) in [(34, 2), (36, 0), (2, 0)] {
            let mut g = gdef.clone();
            g[at..at + 2].copy_from_slice(&(v as u16).to_be_bytes());
            assert_eq!(skipped(&g, 0x10, 0), [false, false], "{at}");
            assert_eq!(skipped(&g, 0x0110, 0), [false, true], "{at}");
        }
    }

    #[test]
    fn mark_filtering_sets_or_a_class_table_that_cannot_be_read_are_not_taken_for_none() {
        // GDEF 1.2: glyphs 3 and 4 marks, of attachment class 1 and 2, with the mark glyph sets
        // past the table (at 200), or the offset to them cut off: a lookup filtering by set 0
        // passes over every mark (the set covers none), not as if the font had no sets (where
        // HarfBuzz drops the flag)
        let mut gdef = words(&[1, 2, 14, 0, 0, 24, 200]);
        gdef.extend(words(&[1, 3, 2, 3, 3]));
        gdef.extend(words(&[1, 3, 2, 1, 2]));
        let skipped = |gdef: &[u8], flag: u16| {
            let lookup = Lookup { kind: 4, flag, mark_set: Some(0), gpos: false, auto_zwj: true, auto_zwnj: true, per_syllable: false, syllable: 0, mask: u32::MAX, subtables: Vec::new() };
            [3, 4].map(|g| lookup.skips(&Gdef::parse(gdef), g, MARK))
        };
        assert_eq!(skipped(&gdef, 0x0110), [true, true]);
        let mut null = gdef.clone();
        null[12..14].copy_from_slice(&0u16.to_be_bytes());
        assert_eq!((skipped(&null, 0x0110), skipped(&null, 0x10)), ([false, true], [false, false]));
        assert_eq!(skipped(&gdef[..12], 0x10), [true, true]);
        // A class table cut short: glyph 5 past its records isn't class 0
        let table = words(&[1, 3, 3, 1, 2]);
        assert_eq!([3, 4, 9].map(|g| class_read(&table, Some(0), g)), [Some(1), Some(2), Some(0)]);
        assert_eq!((class_read(&table, Some(0), 5), class(&table, Some(0), 5)), (None, 0));
        assert_eq!((class_read(&table, Some(20), 3), class_read(&table, None, 3)), (None, Some(0)));
    }

    #[test]
    fn a_gdef_of_another_major_version_is_ignored() {
        // Glyph 3 a mark, in GDEF 1.0; HarfBuzz ignores the table at major versions 0 and 2
        let mut gdef = words(&[1, 0, 12, 0, 0, 0, 1, 3, 1, 3]);
        assert_eq!((Gdef::parse(&gdef).has_classes(), Gdef::parse(&gdef).class(3)), (true, MARK));
        for major in [0u16, 2] {
            gdef[0..2].copy_from_slice(&major.to_be_bytes());
            assert_eq!((Gdef::parse(&gdef).has_classes(), Gdef::parse(&gdef).class(3)), (false, 0), "{major}");
        }
    }


    #[test]
    fn a_lookup_with_an_extension_pointing_nowhere_is_left_out() {
        // The second of two extensions has a null offset to its subtable (at 36): the table is
        // broken there (HarfBuzz drops all of it), and Fabric leaves the lookup out, whatever
        // the extension's type, rather than read it as an empty subtable
        let mut d = extension_lookup(&[1, 1]);
        let w = Work::new(1 << 20);
        assert_eq!(Table::parse(&d).unwrap().lookup(0, 7, &w).map(|l| l.subtables.len()), Some(2));
        d[36..40].copy_from_slice(&0u32.to_be_bytes());
        assert!(Table::parse(&d).unwrap().lookup(0, 7, &w).is_none());
        d[34..36].copy_from_slice(&4u16.to_be_bytes());
        assert!(Table::parse(&d).unwrap().lookup(0, 7, &w).is_none());
    }

}
