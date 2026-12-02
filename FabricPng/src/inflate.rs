//! DEFLATE (RFC 1951) and the zlib wrapper around it (RFC 1950): stored, fixed and dynamic
//! Huffman blocks.

/// Why data couldn't be inflated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InflateError {
    /// The data ended in the middle of a block.
    Truncated,
    /// A block type, code or length that DEFLATE doesn't allow.
    Invalid(&'static str),
    /// The output would pass the limit given.
    TooLarge,
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    bit: u32,
    bits: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Bits<'a> {
        Bits { data, at: 0, bit: 0, bits: 0 }
    }

    fn need(&mut self, n: u32) -> Result<(), InflateError> {
        while self.bits < n {
            let byte = *self.data.get(self.at).ok_or(InflateError::Truncated)?;
            self.at += 1;
            self.bit |= (byte as u32) << self.bits;
            self.bits += 8;
        }
        Ok(())
    }

    fn take(&mut self, n: u32) -> Result<u32, InflateError> {
        if n == 0 {
            return Ok(0);
        }
        self.need(n)?;
        let v = self.bit & ((1u32 << n) - 1);
        self.bit >>= n;
        self.bits -= n;
        Ok(v)
    }

    /// Drops the bits left in the current byte (before a stored block).
    fn align(&mut self) {
        let drop = self.bits % 8;
        self.bit >>= drop;
        self.bits -= drop;
    }
}

/// A canonical Huffman code, decoded a bit at a time by code length.
struct Huffman {
    /// How many codes there are of each length (1..=15).
    counts: [u16; 16],
    /// Symbols ordered by code.
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Huffman, InflateError> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize] += 1;
        }
        counts[0] = 0;
        // Over-subscribed codes are invalid; incomplete ones are allowed (a single code).
        let mut left: i32 = 1;
        for &count in &counts[1..] {
            left = left * 2 - count as i32;
            if left < 0 {
                return Err(InflateError::Invalid("over-subscribed Huffman code"));
            }
        }
        let mut offsets = [0u16; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (symbol, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbols[offsets[l as usize] as usize] = symbol as u16;
                offsets[l as usize] += 1;
            }
        }
        Ok(Huffman { counts, symbols })
    }

    fn decode(&self, bits: &mut Bits) -> Result<u16, InflateError> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= bits.take(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(InflateError::Invalid("no such Huffman code"))
    }
}

const LENGTH_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LENGTH_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

fn fixed() -> (Huffman, Huffman) {
    let mut lengths = [0u8; 288];
    lengths[..144].fill(8);
    lengths[144..256].fill(9);
    lengths[256..280].fill(7);
    lengths[280..].fill(8);
    (Huffman::new(&lengths).unwrap(), Huffman::new(&[5u8; 30]).unwrap())
}

fn dynamic(bits: &mut Bits) -> Result<(Huffman, Huffman), InflateError> {
    let literals = bits.take(5)? as usize + 257;
    let distances = bits.take(5)? as usize + 1;
    let code_lengths = bits.take(4)? as usize + 4;
    if literals > 286 || distances > 30 {
        return Err(InflateError::Invalid("too many codes"));
    }
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let mut cl = [0u8; 19];
    for &i in ORDER.iter().take(code_lengths) {
        cl[i] = bits.take(3)? as u8;
    }
    let cl = Huffman::new(&cl)?;
    let mut lengths = vec![0u8; literals + distances];
    let mut i = 0;
    while i < lengths.len() {
        let symbol = cl.decode(bits)?;
        let (value, repeat) = match symbol {
            0..=15 => (symbol as u8, 1),
            16 => {
                let prev = *lengths[..i].last().ok_or(InflateError::Invalid("repeat with nothing before it"))?;
                (prev, 3 + bits.take(2)? as usize)
            }
            17 => (0, 3 + bits.take(3)? as usize),
            _ => (0, 11 + bits.take(7)? as usize),
        };
        if i + repeat > lengths.len() {
            return Err(InflateError::Invalid("lengths repeat past the end"));
        }
        lengths[i..i + repeat].fill(value);
        i += repeat;
    }
    if lengths[256] == 0 {
        return Err(InflateError::Invalid("no end-of-block code"));
    }
    Ok((Huffman::new(&lengths[..literals])?, Huffman::new(&lengths[literals..])?))
}

/// Inflates raw DEFLATE data, giving up past `limit` bytes of output.
pub fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>, InflateError> {
    let mut bits = Bits::new(data);
    let mut out: Vec<u8> = Vec::new();
    loop {
        let last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => {
                bits.align();
                let len = bits.take(16)? as usize;
                let nlen = bits.take(16)? as usize;
                if len != !nlen & 0xffff {
                    return Err(InflateError::Invalid("stored block length"));
                }
                // The bit buffer is empty after aligning and two 16-bit reads.
                let start = bits.at;
                let block = data.get(start..start + len).ok_or(InflateError::Truncated)?;
                if out.len() + len > limit {
                    return Err(InflateError::TooLarge);
                }
                out.extend_from_slice(block);
                bits.at += len;
            }
            kind @ (1 | 2) => {
                let (lit, dist) = if kind == 1 { fixed() } else { dynamic(&mut bits)? };
                loop {
                    let symbol = lit.decode(&mut bits)?;
                    if symbol < 256 {
                        if out.len() >= limit {
                            return Err(InflateError::TooLarge);
                        }
                        out.push(symbol as u8);
                    } else if symbol == 256 {
                        break;
                    } else {
                        let at = (symbol - 257) as usize;
                        if at >= 29 {
                            return Err(InflateError::Invalid("length code"));
                        }
                        let len = LENGTH_BASE[at] as usize + bits.take(LENGTH_EXTRA[at] as u32)? as usize;
                        let d = dist.decode(&mut bits)? as usize;
                        if d >= 30 {
                            return Err(InflateError::Invalid("distance code"));
                        }
                        let back = DIST_BASE[d] as usize + bits.take(DIST_EXTRA[d] as u32)? as usize;
                        if back > out.len() {
                            return Err(InflateError::Invalid("distance before the start"));
                        }
                        if out.len() + len > limit {
                            return Err(InflateError::TooLarge);
                        }
                        let from = out.len() - back;
                        for k in 0..len {
                            out.push(out[from + k]);
                        }
                    }
                }
            }
            _ => return Err(InflateError::Invalid("block type 3")),
        }
        if last {
            return Ok(out);
        }
    }
}

/// Inflates zlib data (a two-byte header, DEFLATE, then a checksum, which isn't checked).
pub fn inflate_zlib(data: &[u8], limit: usize) -> Result<Vec<u8>, InflateError> {
    if data.len() < 2 {
        return Err(InflateError::Truncated);
    }
    let (cmf, flg) = (data[0], data[1]);
    if cmf & 0x0f != 8 || !(((cmf as u16) << 8) | flg as u16).is_multiple_of(31) {
        return Err(InflateError::Invalid("zlib header"));
    }
    if flg & 0x20 != 0 {
        return Err(InflateError::Invalid("zlib preset dictionary"));
    }
    inflate(&data[2..], limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made with Python's zlib: zlib.compress(b"hello hello hello hello", 9)
    const HELLO: [u8; 16] = [120, 218, 203, 72, 205, 201, 201, 87, 200, 64, 39, 1, 104, 3, 8, 177];

    #[test]
    fn fixed_huffman_with_back_references() {
        assert_eq!(inflate_zlib(&HELLO, 1 << 20).unwrap(), b"hello hello hello hello");
    }

    #[test]
    fn stored_blocks() {
        // A final stored block of "abc"
        let data = [0x01, 0x03, 0x00, 0xfc, 0xff, b'a', b'b', b'c'];
        assert_eq!(inflate(&data, 100).unwrap(), b"abc");
    }

    #[test]
    fn dynamic_huffman() {
        let data = include_bytes!("../tests/dynamic.zlib");
        let expected: Vec<u8> = (0..4000u32).map(|i| b"the quick brown fox jumps over the lazy dog "[(i as usize * 7) % 44]).collect();
        assert_eq!(inflate_zlib(data, 1 << 20).unwrap(), expected);
    }

    #[test]
    fn broken_or_oversized_data_is_refused() {
        assert_eq!(inflate_zlib(&HELLO[..8], 1 << 20), Err(InflateError::Truncated));
        assert_eq!(inflate_zlib(&HELLO, 5), Err(InflateError::TooLarge));
        assert_eq!(inflate(&[0x07], 100), Err(InflateError::Invalid("block type 3")));
    }
}
