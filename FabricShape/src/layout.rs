//! What GSUB and GPOS share: script, feature and lookup lists, coverage and class tables, and
//! the glyph classes from GDEF that lookup flags skip by.

use fabric_font::Tag;

pub(crate) fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    d.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]))
}
pub(crate) fn i16_at(d: &[u8], at: usize) -> Option<i16> {
    u16_at(d, at).map(|v| v as i16)
}
pub(crate) fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    d.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}
/// The table a 16-bit offset at `at` points to, from `base`.
pub(crate) fn sub(d: &[u8], base: usize, at: usize) -> Option<usize> {
    let o = u16_at(d, at)? as usize;
    (o != 0).then_some(base + o)
}

/// A coverage table's index for `glyph`.
pub(crate) fn coverage(d: &[u8], at: usize, glyph: u16) -> Option<usize> {
    match u16_at(d, at)? {
        1 => {
            let n = u16_at(d, at + 2)? as usize;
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
            let n = u16_at(d, at + 2)? as usize;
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

/// A class definition table's class for `glyph` (0 when not listed).
pub(crate) fn class(d: &[u8], at: usize, glyph: u16) -> u16 {
    let inner = || -> Option<u16> {
        match u16_at(d, at)? {
            1 => {
                let start = u16_at(d, at + 2)?;
                let n = u16_at(d, at + 4)?;
                let index = glyph.checked_sub(start)?;
                if index >= n {
                    return None;
                }
                u16_at(d, at + 6 + index as usize * 2)
            }
            2 => {
                let n = u16_at(d, at + 2)? as usize;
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
                None
            }
            _ => None,
        }
    };
    inner().unwrap_or(0)
}

/// GDEF: each glyph's class (1 base, 2 ligature, 3 mark, 4 component), mark attachment
/// classes, and mark filtering sets.
#[derive(Clone, Copy, Default)]
pub(crate) struct Gdef<'a> {
    data: &'a [u8],
    classes: Option<usize>,
    attach_classes: Option<usize>,
    mark_sets: Option<usize>,
}

pub(crate) const BASE: u8 = 1;
pub(crate) const LIGATURE: u8 = 2;
pub(crate) const MARK: u8 = 3;

impl<'a> Gdef<'a> {
    pub fn parse(data: &'a [u8]) -> Gdef<'a> {
        let minor = u16_at(data, 2).unwrap_or(0);
        Gdef {
            data,
            classes: sub(data, 0, 4),
            attach_classes: sub(data, 0, 10),
            mark_sets: if minor >= 2 { sub(data, 0, 12) } else { None },
        }
    }
    pub fn class(&self, glyph: u16) -> u8 {
        self.classes.map_or(0, |at| class(self.data, at, glyph) as u8)
    }
    pub fn attach_class(&self, glyph: u16) -> u16 {
        self.attach_classes.map_or(0, |at| class(self.data, at, glyph))
    }
    pub fn in_mark_set(&self, set: u16, glyph: u16) -> bool {
        let Some(at) = self.mark_sets else { return false };
        let Some(off) = u32_at(self.data, at + 4 + set as usize * 4) else { return false };
        coverage(self.data, at + off as usize, glyph).is_some()
    }
}

/// GSUB or GPOS: its script, feature and lookup lists.
#[derive(Clone, Copy)]
pub(crate) struct Table<'a> {
    pub data: &'a [u8],
    scripts: usize,
    features: usize,
    pub lookups: usize,
}

impl<'a> Table<'a> {
    pub fn parse(data: &'a [u8]) -> Option<Table<'a>> {
        Some(Table { data, scripts: u16_at(data, 4)? as usize, features: u16_at(data, 6)? as usize, lookups: u16_at(data, 8)? as usize })
    }

    /// The language system for `script` (falling back to DFLT, then latn), `language` or its
    /// default.
    fn lang_sys(&self, script: Tag, language: Option<Tag>) -> Option<usize> {
        let d = self.data;
        let n = u16_at(d, self.scripts)? as usize;
        let find = |tag: &Tag| -> Option<usize> {
            (0..n).find(|&i| d.get(self.scripts + 2 + i * 6..self.scripts + 6 + i * 6) == Some(&tag[..])).map(|i| self.scripts + u16_at(d, self.scripts + 6 + i * 6).unwrap_or(0) as usize)
        };
        let s = find(&script).or_else(|| find(b"DFLT")).or_else(|| find(b"dflt")).or_else(|| find(b"latn"))?;
        if let Some(lang) = language {
            let count = u16_at(d, s + 2)? as usize;
            for i in 0..count {
                if d.get(s + 4 + i * 6..s + 8 + i * 6) == Some(&lang[..]) {
                    return Some(s + u16_at(d, s + 8 + i * 6)? as usize);
                }
            }
        }
        sub(d, s, s)
    }

    /// The lookups features `tags` turn on, each with the mask of the glyphs it applies to,
    /// in lookup order.
    pub fn lookups_for(&self, script: Tag, language: Option<Tag>, tags: &[(Tag, u32)]) -> Vec<(u16, u32)> {
        let d = self.data;
        let Some(ls) = self.lang_sys(script, language) else { return Vec::new() };
        let mut indices: Vec<u16> = Vec::new();
        if let Some(required) = u16_at(d, ls + 2).filter(|&r| r != 0xffff) {
            indices.push(required);
        }
        let count = u16_at(d, ls + 4).unwrap_or(0) as usize;
        indices.extend((0..count).filter_map(|i| u16_at(d, ls + 6 + i * 2)));
        let mut out: Vec<(u16, u32)> = Vec::new();
        for fi in indices {
            let rec = self.features + 2 + fi as usize * 6;
            let Some(tag) = d.get(rec..rec + 4) else { continue };
            let Some(&(_, mask)) = tags.iter().find(|(t, _)| &t[..] == tag) else { continue };
            let feature = self.features + u16_at(d, rec + 4).unwrap_or(0) as usize;
            let lookups = u16_at(d, feature + 2).unwrap_or(0) as usize;
            for k in 0..lookups {
                if let Some(l) = u16_at(d, feature + 4 + k * 2) {
                    match out.iter_mut().find(|(i, _)| *i == l) {
                        Some(e) => e.1 |= mask,
                        None => out.push((l, mask)),
                    }
                }
            }
        }
        out.sort_by_key(|(l, _)| *l);
        out
    }

    /// Lookup `index`: its type, flag, mark filtering set, and its subtables' offsets
    /// (extension subtables followed to what they hold).
    pub fn lookup(&self, index: u16, extension_type: u16) -> Option<Lookup> {
        let d = self.data;
        let at = self.lookups + u16_at(d, self.lookups + 2 + index as usize * 2)? as usize;
        let outer = u16_at(d, at)?;
        let flag = u16_at(d, at + 2)?;
        let n = u16_at(d, at + 4)? as usize;
        let mut kind = outer;
        let mut subtables = Vec::with_capacity(n);
        for i in 0..n {
            let mut s = at + u16_at(d, at + 6 + i * 2)? as usize;
            // Each extension subtable points to its own subtable; all of a lookup's must be of
            // one type
            if outer == extension_type {
                let inner = u16_at(d, s + 2)?;
                if i > 0 && inner != kind {
                    return None;
                }
                kind = inner;
                s += u32_at(d, s + 4)? as usize;
            }
            subtables.push(s);
        }
        let mark_set = if flag & 0x10 != 0 { u16_at(d, at + 6 + n * 2) } else { None };
        Some(Lookup { kind, flag, mark_set, subtables })
    }
}

pub(crate) struct Lookup {
    pub kind: u16,
    pub flag: u16,
    pub mark_set: Option<u16>,
    pub subtables: Vec<usize>,
}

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
                if let Some(set) = self.mark_set {
                    return !gdef.in_mark_set(set, glyph);
                }
                let wanted = self.flag >> 8;
                wanted != 0 && gdef.attach_class(glyph) != wanted
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::words;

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
    fn classes_by_array_and_by_ranges() {
        // Glyphs 5, 6, 7 in classes 1, 0, 2
        let array = words(&[1, 5, 3, 1, 0, 2]);
        assert_eq!((class(&array, 0, 5), class(&array, 0, 6), class(&array, 0, 7), class(&array, 0, 8)), (1, 0, 2, 0));
        // A range near the top of the glyph ids, which start + count would overflow
        let high = words(&[1, 65530, 10, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        assert_eq!((class(&high, 0, 65535), class(&high, 0, 5)), (6, 0));
        let ranges = words(&[2, 1, 100, 199, 4]);
        assert_eq!((class(&ranges, 0, 150), class(&ranges, 0, 200)), (4, 0));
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
        let lookup = |flag: u16| Lookup { kind: 1, flag, mark_set: None, subtables: Vec::new() };
        assert!(lookup(0x08).skips(&gdef, 3, MARK) && !lookup(0x08).skips(&gdef, 1, BASE));
        assert!(lookup(0x04).skips(&gdef, 2, LIGATURE));
        // Only marks of attachment class 2: glyph 4 stays, glyph 3 is skipped
        assert!(lookup(0x0200).skips(&gdef, 3, MARK) && !lookup(0x0200).skips(&gdef, 4, MARK));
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
        let lookup = gpos.lookup(kern[0].0, 9).unwrap();
        assert!(!lookup.subtables.is_empty() && lookup.kind != 9, "extensions are followed");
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
        let lookup = t.lookup(0, 7).unwrap();
        assert_eq!(lookup.kind, 1);
        assert_eq!(lookup.subtables.len(), 3);
        // Each subtable is the one its own extension points to, two bytes apart
        assert_eq!(lookup.subtables[1] - lookup.subtables[0], 2);
        assert_eq!(lookup.subtables[2] - lookup.subtables[1], 2);
        // Extension subtables of different types make the lookup unusable
        assert!(Table::parse(&extension_lookup(&[1, 4])).unwrap().lookup(0, 7).is_none());
    }
}
