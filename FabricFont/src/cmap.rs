//! The character map: which glyph draws each character (formats 0, 4, 6 and 12).

use crate::reader::{Reader, u16_at, u32_at};

/// A character map subtable, read from the `cmap` table (or a copy of it).
#[derive(Clone, Debug)]
pub struct Cmap {
    table: Vec<u8>,
    subtable: usize,
    format: u16,
}

impl Cmap {
    /// Picks the subtable covering the most: full Unicode (format 12) first, then the Basic
    /// Multilingual Plane, then a symbol font's.
    pub fn parse(table: &[u8]) -> Option<Cmap> {
        let mut r = Reader::new(table);
        r.skip(2);
        let count = r.u16()?;
        let mut best: Option<(u8, usize, u16)> = None;
        for _ in 0..count {
            let (platform, encoding, offset) = (r.u16()?, r.u16()?, r.u32()? as usize);
            let Some(format) = u16_at(table, offset) else { continue };
            if ![0, 4, 6, 12].contains(&format) {
                continue;
            }
            let rank = match (platform, encoding, format) {
                (3, 10, 12) | (0, 4, 12) | (0, 6, 12) => 5,
                (0, _, 12) => 4,
                (3, 1, _) | (0, 3, _) => 3,
                (0, _, _) => 2,
                (3, 0, _) => 1,
                _ => 0,
            };
            if best.is_none_or(|(b, _, _)| rank > b) {
                best = Some((rank, offset, format));
            }
        }
        let (_, subtable, format) = best?;
        Some(Cmap { table: table.to_vec(), subtable, format })
    }

    /// The glyph for `c`, or 0 (the font's "missing" glyph) when it has none.
    pub fn glyph(&self, c: char) -> u16 {
        self.lookup(c as u32).unwrap_or(0)
    }

    fn lookup(&self, c: u32) -> Option<u16> {
        let t = &self.table[..];
        let s = self.subtable;
        match self.format {
            0 => {
                if c > 255 {
                    return None;
                }
                t.get(s + 6 + c as usize).map(|&g| g as u16)
            }
            6 => {
                let first = u16_at(t, s + 6)? as u32;
                let count = u16_at(t, s + 8)? as u32;
                if c < first || c >= first + count {
                    return None;
                }
                u16_at(t, s + 10 + 2 * (c - first) as usize)
            }
            4 => {
                if c > 0xffff {
                    return None;
                }
                let segments = u16_at(t, s + 6)? as usize / 2;
                let ends = s + 14;
                let starts = ends + segments * 2 + 2;
                let deltas = starts + segments * 2;
                let ranges = deltas + segments * 2;
                // Binary search on the end codes
                let (mut lo, mut hi) = (0, segments);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    if (u16_at(t, ends + mid * 2)? as u32) < c {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                let i = lo;
                if i >= segments {
                    return None;
                }
                let start = u16_at(t, starts + i * 2)? as u32;
                if c < start {
                    return None;
                }
                let delta = u16_at(t, deltas + i * 2)?;
                let range = u16_at(t, ranges + i * 2)? as usize;
                if range == 0 {
                    return Some((c as u16).wrapping_add(delta));
                }
                let at = ranges + i * 2 + range + 2 * (c - start) as usize;
                let g = u16_at(t, at)?;
                if g == 0 { None } else { Some(g.wrapping_add(delta)) }
            }
            12 => {
                let groups = u32_at(t, s + 12)? as usize;
                let base = s + 16;
                let (mut lo, mut hi) = (0, groups);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let end = u32_at(t, base.checked_add(mid.checked_mul(12)?)? + 4)?;
                    if end < c {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                if lo >= groups {
                    return None;
                }
                let group = base.checked_add(lo.checked_mul(12)?)?;
                let start = u32_at(t, group)?;
                if c < start {
                    return None;
                }
                let glyph = u32_at(t, group + 8)?.checked_add(c - start)?;
                u16::try_from(glyph).ok()
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cmap table holding the given subtables, each (platform, encoding, bytes).
    fn table(subtables: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
        let mut t = vec![0, 0];
        t.extend((subtables.len() as u16).to_be_bytes());
        let mut offset = 4 + 8 * subtables.len() as u32;
        let mut bodies: Vec<u8> = Vec::new();
        for (p, e, body) in subtables {
            t.extend(p.to_be_bytes());
            t.extend(e.to_be_bytes());
            t.extend(offset.to_be_bytes());
            offset += body.len() as u32;
            bodies.extend(body.iter().copied());
        }
        t.extend(bodies);
        t
    }

    /// Format 4: 'A'..'C' to glyphs 10..12 by delta, 'x' to glyph 30 through the glyph array.
    fn format4() -> Vec<u8> {
        let seg = |v: [u16; 3]| v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        let mut b = Vec::new();
        b.extend(4u16.to_be_bytes());
        b.extend(0u16.to_be_bytes());
        b.extend(0u16.to_be_bytes());
        b.extend(6u16.to_be_bytes()); // 3 segments
        b.extend([0; 6]);
        b.extend(seg([0x43, 0x78, 0xffff])); // ends
        b.extend([0, 0]);
        b.extend(seg([0x41, 0x78, 0xffff])); // starts
        b.extend(seg([(10u16).wrapping_sub(0x41), 0, 1])); // deltas
        b.extend(seg([0, 4, 0])); // range offsets: x's points 4 bytes on, past the last offset
        b.extend(30u16.to_be_bytes());
        b
    }

    /// Format 12: U+1F600..U+1F601 to glyphs 5..6.
    fn format12() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(12u16.to_be_bytes());
        b.extend([0, 0]);
        b.extend(28u32.to_be_bytes());
        b.extend(0u32.to_be_bytes());
        b.extend(1u32.to_be_bytes());
        for v in [0x1F600u32, 0x1F601, 5] {
            b.extend(v.to_be_bytes());
        }
        b
    }

    #[test]
    fn format_4_maps_by_delta_and_by_glyph_array() {
        let m = Cmap::parse(&table(&[(3, 1, format4())])).unwrap();
        assert_eq!((m.glyph('A'), m.glyph('C'), m.glyph('x')), (10, 12, 30));
        assert_eq!((m.glyph('D'), m.glyph('w'), m.glyph('😀')), (0, 0, 0));
    }

    #[test]
    fn format_12_reaches_past_the_basic_plane_and_is_preferred() {
        let m = Cmap::parse(&table(&[(3, 1, format4()), (3, 10, format12())])).unwrap();
        assert_eq!((m.glyph('😀'), m.glyph('😁'), m.glyph('😂')), (5, 6, 0));
        assert_eq!(m.glyph('A'), 0, "the format 12 subtable is the one used");
    }

    #[test]
    fn a_table_with_nothing_usable_is_none() {
        assert!(Cmap::parse(&table(&[])).is_none());
        assert!(Cmap::parse(&table(&[(3, 1, vec![0, 99, 0, 0])])).is_none(), "an unknown format");
        assert!(Cmap::parse(&[0, 0]).is_none());
    }

    #[test]
    fn a_group_starting_near_the_top_never_wraps_round() {
        // U+1F600.. from glyph u32::MAX: past the end of what a glyph id can be
        let mut b = Vec::new();
        b.extend(12u16.to_be_bytes());
        b.extend([0, 0]);
        b.extend(28u32.to_be_bytes());
        b.extend(0u32.to_be_bytes());
        b.extend(1u32.to_be_bytes());
        for v in [0x1F600u32, 0x1F601, u32::MAX] {
            b.extend(v.to_be_bytes());
        }
        let m = Cmap::parse(&table(&[(3, 10, b)])).unwrap();
        assert_eq!((m.glyph('😀'), m.glyph('😁')), (0, 0));
    }
}
