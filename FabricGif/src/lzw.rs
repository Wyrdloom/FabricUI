//! GIF's LZW: codes of 1 to 13 bits, least significant bit first, with a clear code that starts
//! the table again and an end code.

/// The most entries the code table holds: codes are at most 12 bits.
const TABLE: usize = 4096;

/// An entry of the code table: its prefix's entry and one more index, its last, with its first and length kept to
/// write it out from the end without a stack.
#[derive(Clone, Copy)]
struct Entry {
    prefix: u16,
    last: u8,
    first: u8,
    length: u16,
}

/// Reads codes of a given width, least significant bit first.
struct Codes<I> {
    bytes: I,
    bits: u32,
    count: u32,
}

impl<I: Iterator<Item = u8>> Codes<I> {
    /// The next `width`-bit code, or `None` when the data runs out.
    fn next(&mut self, width: u32) -> Option<u16> {
        while self.count < width {
            let byte = self.bytes.next()?;
            self.bits |= (byte as u32) << self.count;
            self.count += 8;
        }
        let code = self.bits & ((1 << width) - 1);
        self.bits >>= width;
        self.count -= width;
        Some(code as u16)
    }
}

/// Decodes `bytes` into at most `limit` colour indexes, with `min_size` bits per index (0 to 12),
/// reading only as many of them as it needs.
///
/// Decoding stops at the end code, when the data runs out, at a code that can't be right yet,
/// or once `limit` indexes are made, keeping what it has: a damaged frame shows as far as it
/// goes, as browsers show it. Once the table is full it keeps going with 12-bit codes and no new
/// entries until a clear code comes ("deferred clear"), which some encoders rely on.
pub(crate) fn decode(bytes: impl Iterator<Item = u8>, min_size: u8, limit: usize) -> Vec<u8> {
    debug_assert!(min_size <= 12);
    let clear = 1u16 << min_size;
    let end = clear + 1;
    // Only the entries codes make are kept, past the end code: the single indexes below the clear code are
    // their own first and last, so a frame's table costs nothing until its data makes entries (a table set up
    // whole, of up to 2,048 single indexes, would cost more than a frame of a few bytes is worth)
    let mut made: Vec<Entry> = Vec::new();
    let entry = |made: &[Entry], code: u16| -> Entry {
        if code < clear { Entry { prefix: 0, last: code as u8, first: code as u8, length: 1 } } else { made[(code - end - 1) as usize] }
    };
    let room = bytes.size_hint().1.unwrap_or(0);
    let mut codes = Codes { bytes, bits: 0, count: 0 };
    // Room for a guess at what the data makes, never past the limit, which is what was charged for: a code can
    // make thousands of indexes, so the output grows as it's made, also never past the limit
    let mut out = Vec::with_capacity(limit.min(room.saturating_mul(8)));
    let mut width = min_size as u32 + 1;
    let mut next = end + 1;
    let mut previous: Option<u16> = None;
    while out.len() < limit {
        let Some(code) = codes.next(width) else { break };
        if code == clear {
            (width, next, previous) = (min_size as u32 + 1, end + 1, None);
            continue;
        }
        if code == end {
            break;
        }
        let Some(p) = previous else {
            // The first code after a clear must be a single index
            if code >= clear {
                break;
            }
            reserve(&mut out, 1, limit);
            out.push(code as u8);
            previous = Some(code);
            continue;
        };
        // A code one past the table is the previous string and its own first index
        let known = code < next && (code < clear || code > end);
        if !known && code != next {
            break;
        }
        let before = entry(&made, p);
        let head = if known { entry(&made, code).first } else { before.first };
        if (next as usize) < TABLE {
            #[cfg(test)]
            tests::ENTRIES_MADE.with(|n| n.set(n.get() + 1));
            made.truncate((next - end - 1) as usize);
            made.push(Entry { prefix: p, last: head, first: before.first, length: before.length + 1 });
            next += 1;
            if next >= 1 << width && width < 12 {
                width += 1;
            }
        } else if !known {
            break;
        }
        // Write the string out from its end, as much of it as fits under the limit: the indexes past it are
        // walked over, never written
        let start = out.len();
        let mut at = entry(&made, code);
        let n = at.length as usize;
        let keep = n.min(limit - start);
        for _ in keep..n {
            at = entry(&made, at.prefix);
        }
        reserve(&mut out, keep, limit);
        out.resize(start + keep, 0);
        for i in (0..keep).rev() {
            out[start + i] = at.last;
            if i > 0 {
                at = entry(&made, at.prefix);
            }
        }
        previous = Some(code);
    }
    out
}

/// Makes room in `out` for `n` more indexes, doubling as it grows but never holding more than `limit`, which
/// `out` never passes.
fn reserve(out: &mut Vec<u8>, n: usize, limit: usize) {
    if out.capacity() - out.len() < n {
        let want = out.capacity().saturating_mul(2).max(out.len() + n).max(1024).min(limit);
        out.reserve_exact(want - out.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// How many entries of the code table were made on this test's thread.
        pub(super) static ENTRIES_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Packs codes of the given widths, least significant bit first.
    fn pack(codes: &[(u16, u32)]) -> Vec<u8> {
        let (mut out, mut bits, mut count) = (Vec::new(), 0u32, 0u32);
        for &(code, width) in codes {
            bits |= (code as u32) << count;
            count += width;
            while count >= 8 {
                out.push(bits as u8);
                bits >>= 8;
                count -= 8;
            }
        }
        if count > 0 {
            out.push(bits as u8);
        }
        out
    }

    #[test]
    fn a_table_costs_only_the_entries_its_codes_make() {
        // 8-bit indexes (clear 256, end 257), so a whole table would start with 256 single indexes: a thousand
        // decodes of two codes each make one entry apiece
        let data = pack(&[(256, 9), (7, 9), (7, 9), (257, 9)]);
        ENTRIES_MADE.with(|n| n.set(0));
        for _ in 0..1000 {
            assert_eq!(decode(data.iter().copied(), 8, 100), vec![7, 7]);
        }
        assert_eq!(ENTRIES_MADE.with(|n| n.get()), 1000);
        // 11-bit indexes, one each: no entries at all
        let data = pack(&[(2048, 12), (5, 12), (2049, 12)]);
        assert_eq!(decode(data.iter().copied(), 11, 100), vec![5]);
        assert_eq!(ENTRIES_MADE.with(|n| n.get()), 1000);
    }

    #[test]
    fn decodes_literals_entries_and_the_code_one_past_the_table() {
        // Indexes of 2 bits: clear 4, end 5, the first new entry 6. "0 0 0 1 1 ..." is
        // 0, then 6 (not yet in the table: 0 0), then 1, then 1 1 (entry 8, made by "1 1")
        let data = pack(&[(4, 3), (0, 3), (6, 3), (1, 3), (8, 4), (5, 4)]);
        assert_eq!(decode(data.iter().copied(), 2, 100), vec![0, 0, 0, 1, 1, 1]);
    }

    #[test]
    fn a_clear_code_starts_the_table_and_widths_again() {
        let data = pack(&[(4, 3), (1, 3), (2, 3), (4, 3), (3, 3), (3, 3), (5, 3)]);
        assert_eq!(decode(data.iter().copied(), 2, 100), vec![1, 2, 3, 3]);
    }

    #[test]
    fn stops_at_the_limit_a_bad_code_or_the_end_of_the_data() {
        let data = pack(&[(4, 3), (0, 3), (6, 3), (1, 3), (8, 4), (5, 4)]);
        assert_eq!(decode(data.iter().copied(), 2, 4), vec![0, 0, 0, 1]);
        // A code past the next entry stops decoding, keeping what came before
        assert_eq!(decode(pack(&[(4, 3), (2, 3), (7, 3), (1, 3)]).iter().copied(), 2, 100), vec![2]);
        // The first code after a clear can't be an entry
        assert_eq!(decode(pack(&[(4, 3), (6, 3)]).iter().copied(), 2, 100), Vec::<u8>::new());
        assert_eq!(decode([0u8; 0].iter().copied(), 2, 100), Vec::<u8>::new());
        assert_eq!(decode(pack(&[(4, 3), (3, 3)]).iter().copied(), 2, 100), vec![3]);
    }

    #[test]
    fn a_string_cut_at_the_limit_keeps_its_start_and_nothing_past_it() {
        // 1, 2, then entries 6 (1 2), 7 (2 1) and 8 (1 2 2): 1 2 1 2 2 1 1 2 2
        let data = pack(&[(4, 3), (1, 3), (2, 3), (6, 3), (7, 4), (8, 4), (5, 4)]);
        assert_eq!(decode(data.iter().copied(), 2, 100), vec![1, 2, 1, 2, 2, 1, 1, 2, 2]);
        let cut = decode(data.iter().copied(), 2, 8);
        assert_eq!(cut, vec![1, 2, 1, 2, 2, 1, 1, 2]);
        assert!(cut.capacity() <= 8, "room for {}", cut.capacity());
        // Thousands of indexes from a few bytes: what's kept grows to the limit and no further
        for limit in [1000, 4097, 6000] {
            let mut codes = vec![(4u16, 3u32), (0, 3)];
            let (mut width, mut next) = (3u32, 6u16);
            while next < 4096 {
                codes.push((next, width));
                next += 1;
                if next >= 1 << width && width < 12 {
                    width += 1;
                }
            }
            let out = decode(pack(&codes).iter().copied(), 2, limit);
            assert_eq!(out, vec![0; limit]);
            assert!(out.capacity() <= limit, "room for {} past {limit}", out.capacity());
        }
    }

    #[test]
    fn a_full_table_keeps_twelve_bit_codes_until_a_clear() {
        // 2-bit indexes: clear 4, end 5. Single indexes make a new entry for every code, so
        // the table fills after 4090 codes; after that, codes are 12 bits and add nothing
        let mut codes = vec![(4u16, 3u32)];
        let (mut width, mut next) = (3u32, 6u16);
        let mut expected = Vec::new();
        for i in 0..5000u16 {
            let index = i % 4;
            codes.push((index, width));
            expected.push(index as u8);
            if i > 0 && next < 4096 {
                next += 1;
                if next >= 1 << width && width < 12 {
                    width += 1;
                }
            }
        }
        codes.push((5, width));
        assert_eq!(width, 12);
        assert_eq!(decode(pack(&codes).iter().copied(), 2, usize::MAX), expected);
    }
}
