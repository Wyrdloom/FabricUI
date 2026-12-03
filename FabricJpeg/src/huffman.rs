//! Huffman tables and the bit reader of a scan's entropy-coded data.

use crate::JpegError;

/// How many bits the quick lookup table covers; longer codes are found a length at a time.
const QUICK_BITS: u32 = 9;

/// A Huffman table from a DHT segment: up to 256 symbols with codes 1 to 16 bits long.
#[derive(Clone)]
pub struct Huffman {
    /// For each `QUICK_BITS`-bit prefix: the code's length in the high byte and its symbol in the low one, or 0
    /// when the code is longer.
    quick: Vec<u16>,
    /// The largest code of each length (1..=16), or -1 when there are none.
    max_code: [i32; 17],
    /// What to add to a code of each length to get its symbol's place in `values`.
    offset: [i32; 17],
    values: Vec<u8>,
}

impl Huffman {
    /// Builds a table from its 16 counts (codes of each length) and its symbols in code order.
    pub fn new(counts: &[u8; 16], values: &[u8]) -> Result<Huffman, JpegError> {
        let total: usize = counts.iter().map(|&c| c as usize).sum();
        if total > 256 || total != values.len() {
            return Err(JpegError::Invalid("Huffman table"));
        }
        let mut quick = vec![0u16; 1 << QUICK_BITS];
        let mut max_code = [-1i32; 17];
        let mut offset = [0i32; 17];
        let mut code = 0u32;
        let mut k = 0usize;
        for len in 1..=16u32 {
            let n = counts[len as usize - 1] as u32;
            offset[len as usize] = k as i32 - code as i32;
            for _ in 0..n {
                // Too many codes for their lengths
                if code >= 1 << len {
                    return Err(JpegError::Invalid("Huffman table"));
                }
                if len <= QUICK_BITS {
                    let shift = QUICK_BITS - len;
                    let first = (code << shift) as usize;
                    for entry in &mut quick[first..first + (1 << shift)] {
                        *entry = ((len as u16) << 8) | values[k] as u16;
                    }
                }
                code += 1;
                k += 1;
            }
            if n > 0 {
                max_code[len as usize] = code as i32 - 1;
            }
            code <<= 1;
        }
        Ok(Huffman { quick, max_code, offset, values: values.to_vec() })
    }
}

/// The standard tables of the JPEG standard's Annex K (K.3 to K.6), which libjpeg uses for a table 0 or 1 a scan
/// names but no DHT segment gave, as Motion-JPEG frames and some cameras' pictures leave them out: luminance for 0,
/// chrominance for 1. `None` for any other table.
pub fn standard(dc: bool, id: usize) -> Option<Huffman> {
    let (counts, values): (&[u8; 16], &[u8]) = match (dc, id) {
        (true, 0) => (&[0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0], &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]),
        (true, 1) => (&[0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0], &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]),
        (false, 0) => (&[0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7D], &AC_LUMINANCE),
        (false, 1) => (&[0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77], &AC_CHROMINANCE),
        _ => return None,
    };
    Huffman::new(counts, values).ok()
}

const AC_LUMINANCE: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08,
    0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59,
    0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6,
    0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2,
    0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA,
];

const AC_CHROMINANCE: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91,
    0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33, 0x52, 0xF0, 0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1, 0x17, 0x18, 0x19, 0x1A, 0x26,
    0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58,
    0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4,
    0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA,
    0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA,
];

/// Reads bits, most significant first, from entropy-coded data: it removes the zero stuffed after each 0xFF and
/// stops at a marker, giving zero bits from then on, as libjpeg does.
pub struct Bits<'a> {
    data: &'a [u8],
    /// The next byte to read; at a marker once `at_marker` is set.
    pub pos: usize,
    acc: u64,
    count: u32,
    at_marker: bool,
    /// Zero bits added to `acc` after the data ran out.
    padding: u32,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8], pos: usize) -> Bits<'a> {
        Bits { data, pos, acc: 0, count: 0, at_marker: false, padding: 0 }
    }

    fn fill(&mut self) {
        while self.count <= 56 {
            let mut byte = 0u8;
            if !self.at_marker {
                match self.data.get(self.pos) {
                    None => self.at_marker = true,
                    Some(&0xFF) => {
                        // Fill bytes of 0xFF may come before the stuffed zero as before a marker, and it's still a
                        // data byte of 0xFF, as libjpeg reads it
                        let fill = self.data[self.pos..].iter().take_while(|&&b| b == 0xFF).count();
                        if self.data.get(self.pos + fill) == Some(&0x00) {
                            byte = 0xFF;
                            self.pos += fill + 1;
                        } else {
                            self.at_marker = true;
                        }
                    }
                    Some(&b) => {
                        byte = b;
                        self.pos += 1;
                    }
                }
            }
            if self.at_marker {
                self.padding += 8;
            }
            self.acc |= (byte as u64) << (56 - self.count);
            self.count += 8;
        }
    }

    /// Whether more bits were taken than the data had: what follows is made up.
    pub fn exhausted(&self) -> bool {
        self.padding > self.count
    }

    fn peek(&mut self, n: u32) -> u32 {
        if self.count < n {
            self.fill();
        }
        (self.acc >> (64 - n)) as u32
    }

    fn skip(&mut self, n: u32) {
        self.acc <<= n;
        self.count -= n;
    }

    /// The next `n` bits (0 to 17) as a number.
    pub fn bits(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let v = self.peek(n);
        self.skip(n);
        v
    }

    pub fn bit(&mut self) -> bool {
        self.bits(1) == 1
    }

    /// The `n`-bit value that follows a Huffman symbol, extended to its sign (F.2.2.1's EXTEND).
    pub fn value(&mut self, n: u32) -> i32 {
        if n == 0 {
            return 0;
        }
        let v = self.bits(n) as i32;
        if v < 1 << (n - 1) { v - (1 << n) + 1 } else { v }
    }

    /// The next symbol of `table`. Bits that are no code of it (damaged data) are taken as libjpeg takes them:
    /// 17 bits are read, and the symbol is 0, so decoding goes on.
    pub fn symbol(&mut self, table: &Huffman) -> u8 {
        let quick = table.quick[self.peek(QUICK_BITS) as usize];
        if quick != 0 {
            self.skip((quick >> 8) as u32);
            return quick as u8;
        }
        let all = self.peek(16) as i32;
        for len in QUICK_BITS + 1..=16 {
            let code = all >> (16 - len);
            if code <= table.max_code[len as usize] {
                self.skip(len);
                return table.values.get((code + table.offset[len as usize]) as usize).copied().unwrap_or(0);
            }
        }
        self.bits(17);
        0
    }

    /// Finds its place again at a restart, as libjpeg's `jpeg_resync_to_restart` does, `desired` being the number
    /// (0 to 7) of the restart marker expected: the bits left are dropped, and the next marker decides. The one
    /// expected (or one too far off to tell) is passed, and the interval's data follows. One of the next two means
    /// this interval's marker was lost, so the interval is left out and the marker is kept for its own; an earlier
    /// one, or a byte that isn't a marker's, is passed over. Returns false when the interval has no data (any other
    /// marker, or the end of the data, leaves every interval to come without).
    pub fn restart(&mut self, desired: u8) -> bool {
        self.acc = 0;
        self.count = 0;
        self.padding = 0;
        self.at_marker = false;
        loop {
            let Some(at) = self.next_marker() else {
                self.pos = self.data.len();
                self.at_marker = true;
                return false;
            };
            let code = self.data[at + 1];
            // Whether it's the restart `n` after the one expected
            let after = |n: u8| code == 0xD0 + (desired.wrapping_add(n) & 7);
            if code < 0xC0 || after(7) || after(6) {
                // Not a marker, or an earlier restart: look further
                self.pos = at + 2;
            } else if !(0xD0..=0xD7).contains(&code) || after(1) || after(2) {
                self.pos = at;
                self.at_marker = true;
                return false;
            } else {
                self.pos = at + 2;
                return true;
            }
        }
    }

    /// Where the next marker from `pos` starts (its last 0xFF), passing over anything before it.
    fn next_marker(&self) -> Option<usize> {
        let mut i = self.pos;
        while i + 1 < self.data.len() {
            if self.data[i] == 0xFF && !matches!(self.data[i + 1], 0x00 | 0xFF) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// Where the scan's data ends: the next marker that isn't a restart.
    pub fn end(&self) -> usize {
        let mut i = self.pos;
        while i + 1 < self.data.len() {
            if self.data[i] == 0xFF && !matches!(self.data[i + 1], 0x00 | 0xFF | 0xD0..=0xD7) {
                return i;
            }
            i += 1;
        }
        self.data.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Symbols 0, 1 and 2 with codes 0, 10 and 11.
    fn small() -> Huffman {
        let mut counts = [0u8; 16];
        counts[0] = 1;
        counts[1] = 2;
        Huffman::new(&counts, &[0, 1, 2]).unwrap()
    }

    #[test]
    fn symbols_are_read_by_their_codes() {
        let table = small();
        // 0 10 11 0 then padding 1s: 0b0101_1011, 0b1111_1111 with a stuffed zero
        let data = [0b0101_1011, 0xFF, 0x00];
        let mut bits = Bits::new(&data, 0);
        let got: Vec<u8> = (0..4).map(|_| bits.symbol(&table)).collect();
        assert_eq!(got, vec![0, 1, 2, 0]);
        assert!(!bits.exhausted());
    }

    #[test]
    fn long_codes_are_found_past_the_quick_table() {
        // One code of each length 1..=12: the last is 1111_1111_1110
        let mut counts = [0u8; 16];
        counts[..12].fill(1);
        let table = Huffman::new(&counts, &(0..12).collect::<Vec<u8>>()).unwrap();
        let data = [0xFF, 0x00, 0xE0];
        let mut bits = Bits::new(&data, 0);
        assert_eq!(bits.symbol(&table), 11);
    }

    #[test]
    fn values_extend_to_their_sign() {
        // 3 bits 011 is -4, 3 bits 100 is 4
        let data = [0b0111_0000];
        let mut bits = Bits::new(&data, 0);
        assert_eq!(bits.value(3), -4);
        assert_eq!(bits.value(3), 4);
    }

    #[test]
    fn a_marker_ends_the_data_and_a_restart_moves_past_it() {
        let data = [0xAA, 0xFF, 0xD0, 0x55, 0xFF, 0xD9];
        let mut bits = Bits::new(&data, 0);
        assert_eq!(bits.bits(8), 0xAA);
        assert!(!bits.exhausted());
        assert_eq!(bits.bits(8), 0);
        assert!(bits.exhausted());
        assert!(bits.restart(0));
        assert_eq!(bits.bits(8), 0x55);
        assert_eq!(bits.end(), 4);
        assert!(!bits.restart(1));
    }

    #[test]
    fn restarts_resync_as_libjpeg_does() {
        // Expecting RST1: RST1 itself, or one too far off to tell (RST4, RST5), is passed and its data read
        for code in [0xD1, 0xD4, 0xD5] {
            let data = [0x12, 0xFF, code, 0x55];
            let mut bits = Bits::new(&data, 0);
            assert!(bits.restart(1), "{code:x}");
            assert_eq!(bits.bits(8), 0x55);
        }
        // RST2 or RST3: RST1 was lost, so this interval has no data, and the marker is kept for the next
        for code in [0xD2, 0xD3] {
            let data = [0xFF, code, 0x55];
            let mut bits = Bits::new(&data, 0);
            assert!(!bits.restart(1), "{code:x}");
            assert!(bits.restart(code - 0xD0));
            assert_eq!(bits.bits(8), 0x55);
        }
        // An earlier one (RST0, RST7), or a byte that is no marker's, is passed over for the next marker
        for code in [0xD0, 0xD7, 0x12] {
            let data = [0xFF, code, 0x66, 0xFF, 0xD1, 0x55];
            let mut bits = Bits::new(&data, 0);
            assert!(bits.restart(1), "{code:x}");
            assert_eq!(bits.bits(8), 0x55);
        }
        // Any other marker, or the end of the data, leaves the interval and every one after it without data
        let data = [0xFF, 0xD9];
        let mut bits = Bits::new(&data, 0);
        assert!(!bits.restart(1));
        assert!(!bits.restart(2));
        assert_eq!(bits.end(), 0);
        assert!(!Bits::new(&[0x12, 0x34], 0).restart(0));
    }

    #[test]
    fn fill_bytes_before_a_stuffed_zero_are_a_data_byte() {
        // 0xFF 0xFF 0x00 is a data byte of 0xFF, as libjpeg reads it; 0xFF 0xFF 0xD9 a marker
        let mut bits = Bits::new(&[0xFF, 0xFF, 0xFF, 0x00, 0x34], 0);
        assert_eq!(bits.bits(16), 0xFF34);
        assert!(!bits.exhausted());
        let mut bits = Bits::new(&[0x12, 0xFF, 0xFF, 0xD9], 0);
        assert_eq!(bits.bits(16), 0x1200);
        assert!(bits.exhausted());
    }

    #[test]
    fn bits_that_are_no_code_read_17_bits_as_symbol_0() {
        // One code of each length 1 to 12 (0, 10, 110, ...): more than eleven 1 bits are no code
        let mut counts = [0u8; 16];
        counts[..12].fill(1);
        let table = Huffman::new(&counts, &(1..13).collect::<Vec<u8>>()).unwrap();
        // 17 ones, then 0 (symbol 1)
        let data = [0xFF, 0x00, 0xFF, 0x00, 0b1000_0000];
        let mut bits = Bits::new(&data, 0);
        assert_eq!(bits.symbol(&table), 0);
        assert_eq!(bits.symbol(&table), 1);
        assert!(!bits.exhausted());
        // With 16 bits left, the 17th is made up (where taking 17 bits from fewer must not fail)
        let mut bits = Bits::new(&[0xFF, 0x00, 0xFF, 0x00], 0);
        assert_eq!(bits.symbol(&table), 0);
        assert!(bits.exhausted());
    }

    #[test]
    fn too_many_codes_are_refused() {
        let mut counts = [0u8; 16];
        counts[0] = 3;
        assert!(Huffman::new(&counts, &[0, 1, 2]).is_err());
    }
}
