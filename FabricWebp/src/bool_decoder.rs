//! VP8's boolean entropy decoder (RFC 6386 section 7): each bit is decoded with the probability,
//! out of 256, that it is 0.

pub struct BoolDecoder<'a> {
    data: &'a [u8],
    at: usize,
    /// The bits read but not used yet, the top 8 of them lined up with `range`.
    value: u64,
    /// How many bits of `value` are below the 8 compared with `range` (negative: more needed).
    bits: i32,
    /// The size of the interval, less one: 127..=254 between bits.
    range: u32,
    /// How many zero bytes have been made up past the end of the data.
    past_end: u32,
}

impl<'a> BoolDecoder<'a> {
    pub fn new(data: &'a [u8]) -> BoolDecoder<'a> {
        BoolDecoder { data, at: 0, value: 0, bits: -8, range: 254, past_end: 0 }
    }

    fn load(&mut self) {
        while self.bits < 0 {
            let byte = match self.data.get(self.at) {
                Some(&b) => {
                    self.at += 1;
                    b
                }
                None => {
                    // Past the end, as libwebp does, zeros are read; more than a couple means the
                    // data was cut short, which `ended` tells
                    self.past_end = self.past_end.saturating_add(1);
                    0
                }
            };
            self.value = (self.value << 8) | byte as u64;
            self.bits += 8;
        }
    }

    /// Whether more than the zeros a whole stream may need were made up past the end.
    pub fn ended(&self) -> bool {
        self.past_end > 2
    }

    /// One bit, 0 with probability `prob / 256`.
    pub fn bit(&mut self, prob: u8) -> bool {
        self.load();
        let split = (self.range * prob as u32) >> 8;
        let value = (self.value >> self.bits) as u32;
        let one = value > split;
        let mut range = if one {
            self.value -= ((split + 1) as u64) << self.bits;
            self.range - split
        } else {
            split + 1
        };
        // Doubled until it is at least 128 again
        let shift = range.leading_zeros() as i32 - 24;
        range <<= shift;
        self.bits -= shift;
        self.range = range - 1;
        one
    }

    /// An unsigned value of `n` bits, highest first, each with even odds.
    pub fn literal(&mut self, n: u32) -> u32 {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | self.bit(128) as u32;
        }
        v
    }

    /// A flag: one bit with even odds.
    pub fn flag(&mut self) -> bool {
        self.bit(128)
    }

    /// A value of `n` bits followed by its sign.
    pub fn signed(&mut self, n: u32) -> i32 {
        let v = self.literal(n) as i32;
        if self.flag() { -v } else { v }
    }

    /// A flag, then if it is set a signed value of `n` bits, else 0.
    pub fn optional_signed(&mut self, n: u32) -> i32 {
        if self.flag() { self.signed(n) } else { 0 }
    }

    /// A value read with a tree: a positive entry is the index of the next pair, the others are
    /// minus the value, and the probability of each pair is `probs[index / 2]`.
    pub fn tree(&mut self, tree: &[i8], probs: &[u8]) -> u8 {
        let mut i = 0usize;
        loop {
            let next = tree[i + self.bit(probs[i >> 1]) as usize];
            if next <= 0 {
                return (-next) as u8;
            }
            i = next as usize;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Encodes bits the way RFC 6386 section 7.3 does, to check the decoder against.
    pub(crate) fn encode(bits: &[(bool, u8)]) -> Vec<u8> {
        let (mut out, mut range, mut bottom, mut bit_count) = (Vec::new(), 255u32, 0u32, 24i32);
        fn add_one(out: &mut [u8]) {
            let mut i = out.len();
            while i > 0 {
                i -= 1;
                if out[i] == 255 {
                    out[i] = 0;
                } else {
                    out[i] += 1;
                    break;
                }
            }
        }
        for &(bit, prob) in bits {
            let split = 1 + (((range - 1) * prob as u32) >> 8);
            if bit {
                bottom = bottom.wrapping_add(split);
                range -= split;
            } else {
                range = split;
            }
            while range < 128 {
                range <<= 1;
                if bottom & (1 << 31) != 0 {
                    add_one(&mut out);
                }
                bottom <<= 1;
                bit_count -= 1;
                if bit_count == 0 {
                    out.push((bottom >> 24) as u8);
                    bottom &= (1 << 24) - 1;
                    bit_count = 8;
                }
            }
        }
        for _ in 0..32 {
            if bottom & (1 << 31) != 0 {
                add_one(&mut out);
            }
            bottom <<= 1;
            bit_count -= 1;
            if bit_count == 0 {
                out.push((bottom >> 24) as u8);
                bottom &= (1 << 24) - 1;
                bit_count = 8;
            }
        }
        out
    }

    #[test]
    fn bits_come_back_as_encoded() {
        let mut seed = 7u32;
        let bits: Vec<(bool, u8)> = (0..2000)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                ((seed & 3) == 0, (seed >> 8) as u8 | 1)
            })
            .collect();
        let data = encode(&bits);
        let mut d = BoolDecoder::new(&data);
        for (i, &(bit, prob)) in bits.iter().enumerate() {
            assert_eq!(d.bit(prob), bit, "bit {i}");
        }
        assert!(!d.ended());
    }

    #[test]
    fn literals_trees_and_the_end() {
        let bits: Vec<(bool, u8)> = [true, false, true, true, false].iter().map(|&b| (b, 128)).collect();
        let data = encode(&bits);
        let mut d = BoolDecoder::new(&data);
        assert_eq!(d.literal(3), 0b101);
        // Tree: 1 leads to the pair at 2, where 0 is the leaf 3
        assert_eq!(d.tree(&[-1, 2, -3, -2], &[128, 128]), 3);
        let mut empty = BoolDecoder::new(&[]);
        for _ in 0..100 {
            empty.bit(1);
        }
        assert!(empty.ended());
    }
}
