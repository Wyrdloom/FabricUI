//! VP8L, WebP's lossless format: prefix-coded ARGB pixels with backward references and a colour
//! cache, under up to four transforms (predictor, cross-colour, subtract green, colour indexing),
//! decoded to RGBA. Pixels are kept as RGBA bytes from the start, each read as an ARGB word (alpha
//! in the top byte) where the format works on them, so the picture decoded is the RGBA it gives,
//! without a second buffer to turn it into.

use crate::WebpError;
use crate::tables::{CODE_LENGTH_ORDER, DISTANCE_MAP};

/// Reads bits lowest first, as VP8L stores them. Past the end it reads zeros, and `ended` tells.
pub struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    buf: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Bits<'a> {
        Bits { data, at: 0, buf: 0, count: 0 }
    }

    fn fill(&mut self) {
        while self.count <= 56 {
            let byte = self.data.get(self.at).copied().unwrap_or(0);
            self.at += 1;
            self.buf |= (byte as u64) << self.count;
            self.count += 8;
        }
    }

    /// The next `n` bits (at most 32) without using them.
    fn peek(&mut self, n: u32) -> u32 {
        if self.count < n {
            self.fill();
        }
        (self.buf & ((1u64 << n) - 1)) as u32
    }

    fn skip(&mut self, n: u32) {
        self.buf >>= n;
        self.count -= n;
    }

    pub fn read(&mut self, n: u32) -> u32 {
        let v = self.peek(n);
        self.skip(n);
        v
    }

    /// Whether more bits were used than the data holds.
    pub fn ended(&self) -> bool {
        self.at as u64 * 8 - self.count as u64 > self.data.len() as u64 * 8
    }
}

/// A canonical prefix code, looked up 8 bits at a time with longer codes read bit by bit.
struct Code {
    /// The symbol of a code with only one, which takes no bits.
    single: Option<u16>,
    table_bits: u32,
    /// Symbol << 8 | length, by the next `table_bits` bits; 0 where the code is longer.
    table: Vec<u32>,
    counts: [u16; 16],
    /// The symbols in code order.
    symbols: Vec<u16>,
}

impl Code {
    fn new(lengths: &[u8]) -> Result<Code, WebpError> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize] += 1;
        }
        counts[0] = 0;
        let used: Vec<u16> = (0..lengths.len() as u16).filter(|&s| lengths[s as usize] != 0).collect();
        match used.len() {
            0 => return Err(WebpError::Invalid("empty prefix code")),
            1 => {
                return Ok(Code { single: Some(used[0]), table_bits: 0, table: Vec::new(), counts, symbols: used });
            }
            _ => {}
        }
        // Every code must be complete: neither too many nor too few codes of each length
        let mut left = 1i32;
        for &count in &counts[1..] {
            left = 2 * left - count as i32;
            if left < 0 {
                return Err(WebpError::Invalid("over-subscribed prefix code"));
            }
        }
        if left != 0 {
            return Err(WebpError::Invalid("incomplete prefix code"));
        }
        let mut offsets = [0u16; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len];
        }
        let mut symbols = vec![0u16; used.len()];
        for &s in &used {
            let l = lengths[s as usize] as usize;
            symbols[offsets[l] as usize] = s;
            offsets[l] += 1;
        }
        let max_len = (1..16).rev().find(|&l| counts[l] > 0).unwrap_or(1) as u32;
        let table_bits = max_len.min(8);
        let mut table = vec![0u32; 1 << table_bits];
        let (mut code, mut index) = (0u32, 0usize);
        for len in 1..=table_bits {
            for _ in 0..counts[len as usize] {
                let reversed = code.reverse_bits() >> (32 - len);
                let entry = (symbols[index] as u32) << 8 | len;
                for slot in (reversed as usize..table.len()).step_by(1 << len) {
                    table[slot] = entry;
                }
                code += 1;
                index += 1;
            }
            code <<= 1;
        }
        Ok(Code { single: None, table_bits, table, counts, symbols })
    }

    /// A simple code's: one symbol, which takes no bits, or two, each one bit, the lower symbol
    /// coded 0. Made from its symbols, without going over the whole alphabet.
    fn simple(first: u16, second: Option<u16>) -> Code {
        let mut counts = [0u16; 16];
        match second {
            Some(second) if second != first => {
                counts[1] = 2;
                let (low, high) = (first.min(second), first.max(second));
                Code { single: None, table_bits: 1, table: vec![(low as u32) << 8 | 1, (high as u32) << 8 | 1], counts, symbols: vec![low, high] }
            }
            _ => {
                counts[1] = 1;
                Code { single: Some(first), table_bits: 0, table: Vec::new(), counts, symbols: vec![first] }
            }
        }
    }

    /// The bytes it holds.
    fn bytes(&self) -> u64 {
        (std::mem::size_of::<Code>() + self.table.len() * 4 + self.symbols.len() * 2) as u64
    }

    fn read(&self, bits: &mut Bits) -> u16 {
        if let Some(s) = self.single {
            return s;
        }
        let entry = self.table[bits.peek(self.table_bits) as usize];
        if entry != 0 {
            bits.skip(entry & 0xff);
            return (entry >> 8) as u16;
        }
        // Longer than the table: a bit at a time, first bit highest
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= bits.read(1) as i32;
            let count = self.counts[len] as i32;
            if code - first < count {
                return self.symbols[(index + code - first) as usize];
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        // A complete code always ends within 15 bits
        0
    }
}

/// Reads a prefix code for an alphabet of `size` symbols, charging `size` bytes to `budget` for
/// it, kept or not: a code of a few bits can make its lengths go over the whole alphabet, and a
/// file may hold thousands of groups of codes its entropy image never uses.
fn read_code(bits: &mut Bits, size: usize, budget: &mut Budget) -> Result<Code, WebpError> {
    budget.charge(size as u64)?;
    if bits.read(1) == 1 {
        // A simple code: one or two symbols
        let two = bits.read(1) == 1;
        let first_bits = if bits.read(1) == 1 { 8 } else { 1 };
        let first = bits.read(first_bits) as usize;
        let second = if two { Some(bits.read(8) as usize) } else { None };
        if bits.ended() {
            return Err(WebpError::Truncated);
        }
        // A symbol past the alphabet is left out, as libwebp leaves it out; only a code with none left is refused
        let mut symbols = std::iter::once(first).chain(second).filter(|&s| s < size).map(|s| s as u16);
        let first = symbols.next().ok_or(WebpError::Invalid("prefix code symbol"))?;
        return Ok(Code::simple(first, symbols.next()));
    }
    let mut lengths = vec![0u8; size];
    let mut cl_lengths = [0u8; 19];
    let n = 4 + bits.read(4) as usize;
    for &at in &CODE_LENGTH_ORDER[..n] {
        cl_lengths[at] = bits.read(3) as u8;
    }
    let cl = Code::new(&cl_lengths)?;
    let mut max = if bits.read(1) == 1 {
        let n = 2 + 2 * bits.read(3);
        let m = 2 + bits.read(n) as usize;
        if m > size {
            return Err(WebpError::Invalid("prefix code length count"));
        }
        m
    } else {
        size
    };
    let (mut prev, mut s) = (8u8, 0usize);
    while s < size && max > 0 {
        max -= 1;
        let c = cl.read(bits);
        if c < 16 {
            lengths[s] = c as u8;
            s += 1;
            if c != 0 {
                prev = c as u8;
            }
        } else {
            let (extra, base, value) = match c {
                16 => (2, 3, prev),
                17 => (3, 3, 0),
                _ => (7, 11, 0),
            };
            let repeat = base + bits.read(extra) as usize;
            if s + repeat > size {
                return Err(WebpError::Invalid("prefix code lengths"));
            }
            lengths[s..s + repeat].fill(value);
            s += repeat;
        }
        if bits.ended() {
            return Err(WebpError::Truncated);
        }
    }
    if bits.ended() {
        return Err(WebpError::Truncated);
    }
    Code::new(&lengths)
}

/// A length or distance from its prefix symbol and extra bits.
fn prefix_value(symbol: u16, bits: &mut Bits) -> usize {
    let symbol = symbol as u32;
    if symbol < 4 {
        return symbol as usize + 1;
    }
    let extra = (symbol - 2) >> 1;
    let offset = (2 + (symbol & 1)) << extra;
    (offset + bits.read(extra)) as usize + 1
}

/// A pixel as RGBA bytes.
pub type Px = [u8; 4];

/// The ARGB word of a pixel: alpha in the top byte, then red, green and blue.
fn argb(p: Px) -> u32 {
    u32::from_be_bytes([p[3], p[0], p[1], p[2]])
}

/// The pixel of an ARGB word.
fn px(v: u32) -> Px {
    let [a, r, g, b] = v.to_be_bytes();
    [r, g, b, a]
}

/// Memory a lossless image may use while it's decoded: its prefix codes, its colour cache, and its
/// pixels, the transforms' and the entropy image's, charged as each is kept, so a file can't use
/// more than a real picture of its size would, however many groups of codes it names. What it
/// charges is never given back, so it's at least what's held at once.
pub struct Budget {
    left: u64,
}

impl Budget {
    /// What tables of codes may use beyond the pixels: more than an encoder ever makes (libwebp's
    /// at most 2,600 groups, with the largest colour cache).
    const TABLES: u64 = 32 << 20;

    /// The budget for a picture of `width` × `height`: four bytes a pixel for its coded pixels and
    /// four more for colour indexing's unpacked ones, one for the transforms' and entropy image's
    /// (each at most a quarter of the picture), and the tables' allowance.
    pub fn for_image(width: usize, height: usize) -> Budget {
        Budget { left: (width as u64).saturating_mul(height as u64).saturating_mul(9).saturating_add(Budget::TABLES) }
    }

    /// The budget for a picture of `width` × `height`, but no more than `bytes`: what's left of
    /// the memory decoding may hold.
    pub fn within(width: usize, height: usize, bytes: u64) -> Budget {
        Budget { left: Budget::for_image(width, height).left.min(bytes) }
    }

    /// Takes `bytes` from the budget, or refuses with `TooLarge` when they're more than is left.
    fn charge(&mut self, bytes: u64) -> Result<(), WebpError> {
        self.left = self.left.checked_sub(bytes).ok_or(WebpError::TooLarge)?;
        Ok(())
    }

    /// Takes `count` pixels' worth from the budget.
    fn pixels(&mut self, count: usize) -> Result<(), WebpError> {
        self.charge((count as u64).saturating_mul(4))
    }
}

fn div_up(v: usize, bits: u32) -> usize {
    v.div_ceil(1 << bits)
}

enum Transform {
    Predictor {
        bits: u32,
        data: Vec<Px>,
        width: usize,
    },
    Color {
        bits: u32,
        data: Vec<Px>,
        width: usize,
    },
    SubtractGreen,
    /// `width` is the width before packing.
    Indexing {
        table: Vec<u32>,
        bits: u32,
        width: usize,
    },
}

/// Adds two ARGB pixels channel by channel, wrapping.
fn add(a: u32, b: u32) -> u32 {
    let ag = (a & 0xff00ff00).wrapping_add(b & 0xff00ff00) & 0xff00ff00;
    let rb = (a & 0x00ff00ff).wrapping_add(b & 0x00ff00ff) & 0x00ff00ff;
    ag | rb
}

fn channels(p: u32) -> [i32; 4] {
    [(p >> 24) as i32, (p >> 16 & 0xff) as i32, (p >> 8 & 0xff) as i32, (p & 0xff) as i32]
}

fn pack(c: [i32; 4]) -> u32 {
    (c[0] as u32) << 24 | (c[1] as u32) << 16 | (c[2] as u32) << 8 | c[3] as u32
}

fn average(a: u32, b: u32) -> u32 {
    (((a ^ b) & 0xfefefefe) >> 1) + (a & b)
}

fn select(l: u32, t: u32, tl: u32) -> u32 {
    let (l, t, tl) = (channels(l), channels(t), channels(tl));
    // How far the gradient's guess is from each of left and top
    let (mut to_l, mut to_t) = (0, 0);
    for i in 0..4 {
        to_l += (t[i] - tl[i]).abs();
        to_t += (l[i] - tl[i]).abs();
    }
    if to_l < to_t { pack(l) } else { pack(t) }
}

fn clamp_add_subtract_full(a: u32, b: u32, c: u32) -> u32 {
    let (a, b, c) = (channels(a), channels(b), channels(c));
    pack(std::array::from_fn(|i| (a[i] + b[i] - c[i]).clamp(0, 255)))
}

fn clamp_add_subtract_half(a: u32, b: u32) -> u32 {
    let (a, b) = (channels(a), channels(b));
    pack(std::array::from_fn(|i| (a[i] + (a[i] - b[i]) / 2).clamp(0, 255)))
}

fn predict(mode: u32, l: u32, t: u32, tl: u32, tr: u32) -> u32 {
    match mode {
        1 => l,
        2 => t,
        3 => tr,
        4 => tl,
        5 => average(average(l, tr), t),
        6 => average(l, tl),
        7 => average(l, t),
        8 => average(tl, t),
        9 => average(t, tr),
        10 => average(average(l, tl), average(t, tr)),
        11 => select(l, t, tl),
        12 => clamp_add_subtract_full(l, t, tl),
        13 => clamp_add_subtract_half(average(l, t), tl),
        _ => 0xff000000,
    }
}

fn color_delta(t: u32, c: u32) -> u32 {
    (((t as u8 as i8 as i32) * (c as u8 as i8 as i32)) >> 5) as u32
}

impl Transform {
    /// Undoes the transform of `pixels`, `height` rows of the width it left.
    fn undo(&self, pixels: Vec<Px>, height: usize, budget: &mut Budget) -> Result<Vec<Px>, WebpError> {
        match self {
            Transform::Predictor { bits, data, width } => {
                let (mut p, w, bw) = (pixels, *width, div_up(*width, *bits));
                for y in 0..height {
                    for x in 0..w {
                        let i = y * w + x;
                        let pred = match (x, y) {
                            (0, 0) => 0xff000000,
                            (_, 0) => argb(p[i - 1]),
                            (0, _) => argb(p[i - w]),
                            _ => {
                                let mode = data[(y >> bits) * bw + (x >> bits)][1] as u32 & 0xf;
                                predict(mode, argb(p[i - 1]), argb(p[i - w]), argb(p[i - w - 1]), argb(p[i - w + 1]))
                            }
                        };
                        p[i] = px(add(argb(p[i]), pred));
                    }
                }
                Ok(p)
            }
            Transform::Color { bits, data, width } => {
                let (mut p, w, bw) = (pixels, *width, div_up(*width, *bits));
                for y in 0..height {
                    for x in 0..w {
                        let e = argb(data[(y >> bits) * bw + (x >> bits)]);
                        let (g2r, g2b, r2b) = (e & 0xff, e >> 8 & 0xff, e >> 16 & 0xff);
                        let [r, g, b, a] = p[y * w + x];
                        let red = (r as u32).wrapping_add(color_delta(g2r, g as u32)) as u8;
                        let blue = (b as u32).wrapping_add(color_delta(g2b, g as u32)).wrapping_add(color_delta(r2b, red as u32)) as u8;
                        p[y * w + x] = [red, g, blue, a];
                    }
                }
                Ok(p)
            }
            Transform::SubtractGreen => {
                let mut p = pixels;
                for [r, g, b, _] in &mut p {
                    *r = r.wrapping_add(*g);
                    *b = b.wrapping_add(*g);
                }
                Ok(p)
            }
            Transform::Indexing { table, bits: 0, .. } => {
                // A byte a pixel: each is its own colour's index, so it's looked up in place
                let mut p = pixels;
                for pixel in &mut p {
                    *pixel = px(table.get(pixel[1] as usize).copied().unwrap_or(0));
                }
                Ok(p)
            }
            Transform::Indexing { .. } => {
                // Packed several to a pixel: the unpacked pixels are new, beside the packed ones
                let mut out = Vec::new();
                self.unpack(&pixels, height, budget, 4, &mut out, px)?;
                Ok(out)
            }
        }
    }

    /// Colour indexing's pixels unpacked from `pixels`, each colour of the table given to `colour`,
    /// with `bytes` a pixel charged to the budget for `out`.
    fn unpack<T>(&self, pixels: &[Px], height: usize, budget: &mut Budget, bytes: u64, out: &mut Vec<T>, colour: impl Fn(u32) -> T) -> Result<(), WebpError> {
        let Transform::Indexing { table, bits, width } = self else { unreachable!("only colour indexing unpacks") };
        let (w, packed) = (*width, div_up(*width, *bits));
        let per = 8 >> bits;
        let mask = (1u32 << per) - 1;
        budget.charge((w as u64).saturating_mul(height as u64).saturating_mul(bytes))?;
        out.reserve_exact(w * height);
        for y in 0..height {
            for x in 0..w {
                let green = pixels[y * packed + (x >> bits)][1] as u32;
                let index = green >> ((x & ((1 << bits) - 1)) as u32 * per) & mask;
                // An index past the table is transparent black
                out.push(colour(table.get(index as usize).copied().unwrap_or(0)));
            }
        }
        Ok(())
    }
}

/// Decodes a whole image stream (transforms, then the coded pixels) of `width` × `height` pixels,
/// within `budget`.
pub fn decode_stream(bits: &mut Bits, width: usize, height: usize, budget: &mut Budget) -> Result<Vec<Px>, WebpError> {
    let (transforms, mut pixels) = read_stream(bits, width, height, budget)?;
    for t in transforms.iter().rev() {
        pixels = t.undo(pixels, height, budget)?;
    }
    Ok(pixels)
}

/// Decodes an image stream's green channel alone, as an ALPH chunk keeps alpha: a byte a pixel,
/// charged to `budget`. Colour indexing, which an encoder uses for alpha of 256 levels or fewer, is
/// unpacked straight to the bytes when it's the last transform to undo, so its pixels are never
/// held unpacked.
pub fn decode_green(bits: &mut Bits, width: usize, height: usize, budget: &mut Budget) -> Result<Vec<u8>, WebpError> {
    let (transforms, mut pixels) = read_stream(bits, width, height, budget)?;
    let indexed = matches!(transforms.first(), Some(Transform::Indexing { .. }));
    for t in transforms[indexed as usize..].iter().rev() {
        pixels = t.undo(pixels, height, budget)?;
    }
    let mut out = Vec::new();
    if indexed {
        transforms[0].unpack(&pixels, height, budget, 1, &mut out, |colour| (colour >> 8) as u8)?;
    } else {
        budget.charge((width as u64).saturating_mul(height as u64))?;
        out = pixels.iter().map(|p| p[1]).collect();
    }
    Ok(out)
}

/// Reads an image stream's transforms, in the order they're stored, and its coded pixels.
fn read_stream(bits: &mut Bits, width: usize, height: usize, budget: &mut Budget) -> Result<(Vec<Transform>, Vec<Px>), WebpError> {
    let mut transforms = Vec::new();
    let mut seen = [false; 4];
    let mut w = width;
    while bits.read(1) == 1 {
        let kind = bits.read(2) as usize;
        if std::mem::replace(&mut seen[kind], true) {
            return Err(WebpError::Invalid("repeated transform"));
        }
        transforms.push(match kind {
            0 | 1 => {
                let b = bits.read(3) + 2;
                let data = decode_coded(bits, div_up(w, b), div_up(height, b), false, budget)?;
                if kind == 0 { Transform::Predictor { bits: b, data, width: w } } else { Transform::Color { bits: b, data, width: w } }
            }
            2 => Transform::SubtractGreen,
            _ => {
                let n = bits.read(8) as usize + 1;
                let mut table: Vec<u32> = decode_coded(bits, n, 1, false, budget)?.into_iter().map(argb).collect();
                for i in 1..n {
                    table[i] = add(table[i], table[i - 1]);
                }
                let b = if n > 16 {
                    0
                } else if n > 4 {
                    1
                } else if n > 2 {
                    2
                } else {
                    3
                };
                let t = Transform::Indexing { table, bits: b, width: w };
                w = div_up(w, b);
                t
            }
        });
    }
    let pixels = decode_coded(bits, w, height, true, budget)?;
    Ok((transforms, pixels))
}

/// Decodes prefix-coded pixels: the main image's (`main`, which may have meta prefix codes) or a
/// transform's or the entropy image's. The codes kept, the cache and the pixels are charged to
/// `budget` as they're made, before the pixels are allocated.
fn decode_coded(bits: &mut Bits, w: usize, h: usize, main: bool, budget: &mut Budget) -> Result<Vec<Px>, WebpError> {
    let cache_bits = if bits.read(1) == 1 {
        let b = bits.read(4);
        if !(1..=11).contains(&b) {
            return Err(WebpError::Invalid("colour cache size"));
        }
        b
    } else {
        0
    };
    let (meta_bits, meta) = if main && bits.read(1) == 1 {
        let b = bits.read(3) + 2;
        (b, Some(decode_coded(bits, div_up(w, b), div_up(h, b), false, budget)?))
    } else {
        (0, None)
    };
    if bits.ended() {
        return Err(WebpError::Truncated);
    }
    // Only the groups of codes the entropy image uses are kept; the others are read and dropped.
    // Groups are stored in the order of their numbers, so each used one's place counts the used
    // ones before it, whatever order the entropy image names them in
    // A group's number is in the entropy image's red and green
    let group_of = |p: Px| (p[0] as usize) << 8 | p[1] as usize;
    let group_count = meta.as_ref().map_or(1, |m| m.iter().map(|&p| group_of(p)).max().unwrap_or(0) + 1);
    budget.charge((group_count * std::mem::size_of::<usize>()) as u64)?;
    let mut map = vec![usize::MAX; group_count];
    match &meta {
        Some(m) => {
            for &p in m {
                map[group_of(p)] = 0;
            }
            for (used, slot) in map.iter_mut().filter(|s| **s != usize::MAX).enumerate() {
                *slot = used;
            }
        }
        None => map[0] = 0,
    }
    let cache_size = if cache_bits > 0 { 1usize << cache_bits } else { 0 };
    budget.pixels(cache_size)?;
    let sizes = [256 + 24 + cache_size, 256, 256, 256, 40];
    let mut groups: Vec<[Code; 5]> = Vec::new();
    for &slot in &map {
        let codes =
            [read_code(bits, sizes[0], budget)?, read_code(bits, sizes[1], budget)?, read_code(bits, sizes[2], budget)?, read_code(bits, sizes[3], budget)?, read_code(bits, sizes[4], budget)?];
        if slot != usize::MAX {
            // Kept codes are charged as they're read, so many groups can't use more than the budget
            budget.charge(codes.iter().map(Code::bytes).sum::<u64>() + std::mem::size_of::<usize>() as u64)?;
            groups.push(codes);
        }
    }

    let total = w * h;
    budget.pixels(total)?;
    let mut out: Vec<Px> = Vec::with_capacity(total);
    let mut cache = vec![0u32; cache_size];
    let mut cached = 0;
    let meta_w = div_up(w, meta_bits);
    let (mut x, mut y) = (0usize, 0usize);
    while out.len() < total {
        let group = match &meta {
            Some(m) => &groups[map[group_of(m[(y >> meta_bits) * meta_w + (x >> meta_bits)])]],
            None => &groups[0],
        };
        let g = group[0].read(bits) as usize;
        let advance = if g < 256 {
            let r = group[1].read(bits) as u8;
            let b = group[2].read(bits) as u8;
            let a = group[3].read(bits) as u8;
            out.push([r, g as u8, b, a]);
            1
        } else if g < 280 {
            let length = prefix_value(g as u16 - 256, bits);
            let code = prefix_value(group[4].read(bits), bits);
            let dist = if code > 120 {
                code - 120
            } else {
                let (dx, dy) = DISTANCE_MAP[code - 1];
                (dy as isize * w as isize + dx as isize).max(1) as usize
            };
            if dist > out.len() || length > total - out.len() {
                return Err(WebpError::Invalid("backward reference"));
            }
            for _ in 0..length {
                out.push(out[out.len() - dist]);
            }
            length
        } else {
            let index = g - 280;
            while cached < out.len() {
                let p = argb(out[cached]);
                cache[(0x1e35a7bdu32.wrapping_mul(p) >> (32 - cache_bits)) as usize] = p;
                cached += 1;
            }
            out.push(px(*cache.get(index).ok_or(WebpError::Invalid("colour cache index"))?));
            1
        };
        if bits.ended() {
            return Err(WebpError::Truncated);
        }
        x += advance;
        while x >= w {
            x -= w;
            y += 1;
        }
    }
    Ok(out)
}

/// The size and whether alpha is used, from a VP8L header.
pub fn header(data: &[u8]) -> Result<(u32, u32, bool), WebpError> {
    if data.len() < 5 {
        return Err(WebpError::Truncated);
    }
    if data[0] != 0x2f {
        return Err(WebpError::Invalid("VP8L signature"));
    }
    let v = u32::from_le_bytes([data[1], data[2], data[3], data[4]]);
    if v >> 29 != 0 {
        return Err(WebpError::Unsupported("VP8L version"));
    }
    Ok(((v & 0x3fff) + 1, (v >> 14 & 0x3fff) + 1, v >> 28 & 1 == 1))
}

/// Decodes a VP8L image to RGBA, refusing one of more than `max_pixels` pixels or that would hold
/// more than `max_bytes` at once.
pub fn decode(data: &[u8], max_pixels: u64, max_bytes: u64) -> Result<(u32, u32, Vec<u8>), WebpError> {
    let (w, h, _) = header(data)?;
    if w as u64 * h as u64 > max_pixels || crate::rgba_len(w, h).is_none() {
        return Err(WebpError::TooLarge);
    }
    let mut bits = Bits::new(&data[5..]);
    let pixels = decode_stream(&mut bits, w as usize, h as usize, &mut Budget::within(w as usize, h as usize, max_bytes))?;
    Ok((w, h, pixels.into_flattened()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes bits lowest first, as VP8L reads them.
    struct Writer {
        out: Vec<u8>,
        bit: u32,
    }

    impl Writer {
        fn put(&mut self, v: u32, n: u32) {
            for i in 0..n {
                if self.bit == 0 {
                    self.out.push(0);
                }
                *self.out.last_mut().unwrap() |= ((v >> i & 1) as u8) << self.bit;
                self.bit = (self.bit + 1) % 8;
            }
        }
        /// A simple code of one 8-bit symbol.
        fn one_symbol(&mut self, s: u32) {
            self.put(1, 1);
            self.put(0, 1);
            self.put(1, 1);
            self.put(s, 8);
        }
    }

    #[test]
    fn codes_decode_short_and_long_symbols() {
        // Lengths 1, 2, 3 ... 11, 11 make a complete code with codes longer than the table
        let mut lengths: Vec<u8> = (1..=11).collect();
        lengths.push(11);
        let code = Code::new(&lengths).unwrap();
        // Symbol 0 is "0", symbol 1 "10", symbol 11 is eleven 1s; bits go in highest first
        let mut w = Writer { out: Vec::new(), bit: 0 };
        w.put(0, 1);
        w.put(1, 1);
        w.put(0, 1);
        for _ in 0..11 {
            w.put(1, 1);
        }
        let mut bits = Bits::new(&w.out);
        assert_eq!(code.read(&mut bits), 0);
        assert_eq!(code.read(&mut bits), 1);
        assert_eq!(code.read(&mut bits), 11);
        assert!(Code::new(&[1, 1, 1]).is_err());
        assert!(Code::new(&[2, 2, 2]).is_err());
        assert!(Code::new(&[0, 0]).is_err());
    }

    #[test]
    fn simple_codes_leave_out_symbols_past_their_alphabet() {
        // A simple code of two 8-bit symbols for the 40 distance codes: libwebp leaves out a symbol past them, so
        // {3, 200} is the code of 3 alone, which takes no bits, and only {200, 201} is refused
        let simple = |first: u32, second: u32| {
            let mut w = Writer { out: Vec::new(), bit: 0 };
            w.put(1, 1);
            w.put(1, 1);
            w.put(1, 1);
            w.put(first, 8);
            w.put(second, 8);
            w.put(0b1010_1010, 8);
            w.out
        };
        let budget = || Budget { left: u64::MAX };
        for (first, second) in [(3, 200), (200, 3)] {
            let data = simple(first, second);
            let mut bits = Bits::new(&data);
            let code = read_code(&mut bits, 40, &mut budget()).unwrap();
            assert_eq!((code.read(&mut bits), code.read(&mut bits)), (3, 3));
            assert_eq!(bits.read(8), 0b1010_1010);
        }
        let data = simple(200, 201);
        assert_eq!(read_code(&mut Bits::new(&data), 40, &mut budget()).err(), Some(WebpError::Invalid("prefix code symbol")));
        // Two symbols within it are each a bit, the lower one 0
        let data = simple(9, 3);
        let mut bits = Bits::new(&data);
        let code = read_code(&mut bits, 40, &mut budget()).unwrap();
        assert_eq!((code.read(&mut bits), code.read(&mut bits)), (3, 9));
    }

    #[test]
    fn a_picture_whose_distance_code_names_a_symbol_past_its_alphabet_decodes() {
        // 1 × 1, every code a single symbol, the distance code {0, 200}: Pillow (libwebp) shows its pixel
        let mut w = Writer { out: vec![0x2f], bit: 0 };
        w.put(0, 14);
        w.put(0, 14);
        w.put(1, 1);
        w.put(0, 3);
        w.put(0, 1); // no transform
        w.put(0, 1); // no cache
        w.put(0, 1); // no meta codes
        for s in [0x80, 0x10, 0x20, 0xff] {
            w.one_symbol(s);
        }
        w.put(1, 1);
        w.put(1, 1);
        w.put(0, 1);
        w.put(0, 1);
        w.put(200, 8);
        assert_eq!(decode(&w.out, 100, u64::MAX), Ok((1, 1, vec![0x10, 0x80, 0x20, 0xff])));
    }

    #[test]
    fn a_one_colour_image_decodes() {
        // 3 × 2, no transforms, no cache, no meta codes, every code a single symbol
        let mut w = Writer { out: vec![0x2f], bit: 0 };
        w.put(2, 14);
        w.put(1, 14);
        w.put(1, 1);
        w.put(0, 3);
        w.put(0, 1); // no transform
        w.put(0, 1); // no cache
        w.put(0, 1); // no meta codes
        for s in [0x40, 0x80, 0xc0, 0xff, 0] {
            w.one_symbol(s);
        }
        let (width, height, rgba) = decode(&w.out, 100, u64::MAX).unwrap();
        assert_eq!((width, height), (3, 2));
        assert_eq!(rgba, [0x80, 0x40, 0xc0, 0xff].repeat(6));
        assert_eq!(decode(&w.out, 5, u64::MAX).err(), Some(WebpError::TooLarge));
        // The memory it may hold bounds its budget, which reading its codes alone takes more than 1,000 of
        assert!(decode(&w.out, 100, 100_000).is_ok());
        assert_eq!(decode(&w.out, 100, 1000).err(), Some(WebpError::TooLarge));
    }

    /// A 5 × 1 image with meta prefix codes in 4 × 4 tiles: the entropy image (2 × 1) names group 1
    /// for the first tile and group 0 for the second.
    fn two_groups() -> Vec<u8> {
        let mut w = Writer { out: vec![0x2f], bit: 0 };
        w.put(4, 14);
        w.put(0, 14);
        w.put(0, 1);
        w.put(0, 3);
        w.put(0, 1); // no transform
        w.put(0, 1); // no cache
        w.put(1, 1); // meta codes
        w.put(0, 3); // 4 × 4 tiles
        // The entropy image: no cache, green a code of two symbols (0 is bit 0, 1 is bit 1)
        w.put(0, 1);
        w.put(1, 1);
        w.put(1, 1);
        w.put(0, 1);
        w.put(0, 1);
        w.put(1, 8);
        for s in [0, 0, 0, 0] {
            w.one_symbol(s);
        }
        w.put(1, 1); // group 1
        w.put(0, 1); // group 0
        // Group 0's codes, then group 1's: each one colour
        for green in [0x10, 0x20] {
            for s in [green, 0, 0, 0xff, 0] {
                w.one_symbol(s);
            }
        }
        w.out
    }

    #[test]
    fn groups_named_out_of_order_get_their_own_codes() {
        let (_, _, rgba) = decode(&two_groups(), 100, u64::MAX).unwrap();
        assert_eq!(rgba, [[0, 0x20, 0, 0xff]; 4].into_iter().chain([[0, 0x10, 0, 0xff]]).flatten().collect::<Vec<u8>>());
    }

    #[test]
    fn kept_codes_are_charged_to_the_budget() {
        let data = two_groups();
        let decode_within = |bytes: u64| decode_stream(&mut Bits::new(&data[5..]), 5, 1, &mut Budget { left: bytes });
        // The pixels (the entropy image's 2 and the picture's 5) and the map of 2 groups take under
        // 100 bytes; the ten codes kept take more than the rest of 300
        let pixels = (2 + 5) * 4 + 2 * std::mem::size_of::<usize>() as u64;
        assert!(pixels < 100);
        assert_eq!(decode_within(300), Err(WebpError::TooLarge));
        assert!(decode_within(100_000).is_ok());
        // Each kept code is counted, beyond what reading every code costs (its alphabet's size)
        let reads = 3 * (280 + 256 * 3 + 40);
        let codes = 10 * std::mem::size_of::<Code>() as u64;
        assert_eq!(decode_within(pixels + reads + codes), Err(WebpError::TooLarge));
        // A real picture's budget covers its pixels and far more codes than encoders write
        assert_eq!(Budget::for_image(1000, 1000).left, 9_000_000 + (32 << 20));
    }

    #[test]
    fn codes_never_used_are_charged_as_they_are_read() {
        // A 1 × 1 image whose entropy image names group 999, so groups 0 to 998 are read and
        // dropped: 5,000 codes of four bits each, which mustn't cost nothing however many there are
        let mut w = Writer { out: vec![0x2f], bit: 0 };
        w.put(0, 14);
        w.put(0, 14);
        w.put(0, 1);
        w.put(0, 3);
        w.put(0, 1); // no transform
        w.put(0, 1); // no cache
        w.put(1, 1); // meta codes
        w.put(0, 3); // 4 × 4 tiles
        w.put(0, 1); // the entropy image: no cache, one pixel of group 3 << 8 | 0xe7
        for s in [0xe7, 3, 0, 0, 0] {
            w.one_symbol(s);
        }
        for group in 0..1000 {
            let green = if group == 999 { 0x42 } else { 0 };
            for s in [green, 0, 0, 0xff, 0] {
                w.one_symbol(s);
            }
        }
        let decode_within = |bytes: u64| decode_stream(&mut Bits::new(&w.out[5..]), 1, 1, &mut Budget { left: bytes });
        // The pixels, the map of 1,000 groups and the ten codes kept fit in 100,000 bytes; reading
        // 1,001 groups of codes (1,088 symbols each) doesn't
        assert_eq!(decode_within(100_000), Err(WebpError::TooLarge));
        assert_eq!(decode_within(1001 * 1088 + 100_000), Ok(vec![[0, 0x42, 0, 0xff]]));
    }

    #[test]
    fn simple_codes_are_made_from_their_symbols() {
        // Two symbols: the lower is 0, the higher 1, whichever order they're stored in
        let code = Code::simple(200, Some(7));
        let mut bits = Bits::new(&[0b10]);
        assert_eq!((code.read(&mut bits), code.read(&mut bits)), (7, 200));
        assert_eq!(Code::simple(9, Some(9)).single, Some(9));
        // A symbol past the alphabet is refused
        let mut w = Writer { out: Vec::new(), bit: 0 };
        w.one_symbol(40);
        assert_eq!(read_code(&mut Bits::new(&w.out), 40, &mut Budget { left: 1 << 20 }).err(), Some(WebpError::Invalid("prefix code symbol")));
    }

    #[test]
    fn transforms_undo() {
        let budget = &mut Budget::for_image(4, 1);
        let pixels = |words: &[u32]| words.iter().map(|&w| px(w)).collect::<Vec<Px>>();
        assert_eq!(Transform::SubtractGreen.undo(pixels(&[0x01102030]), 1, budget), Ok(pixels(&[0x01302050])));
        // Two colours, 1 bit each, eight to a byte
        let t = Transform::Indexing { table: vec![0xff000000, 0xffffffff], bits: 3, width: 4 };
        assert_eq!(t.undo(pixels(&[0b1010 << 8]), 1, budget), Ok(pixels(&[0xff000000, 0xffffffff, 0xff000000, 0xffffffff])));
        // Left prediction along the top row, black first
        let p = Transform::Predictor { bits: 2, data: vec![[0; 4]], width: 3 };
        assert_eq!(p.undo(pixels(&[0x00010203, 0x00010101, 0x00010101]), 1, budget), Ok(pixels(&[0xff010203, 0xff020304, 0xff030405])));
        // Cross-colour: red gets green × 2 / 32 = 4, blue green × 1 / 32 and the new red × -1 / 32
        let c = Transform::Color { bits: 2, data: vec![px(0x00ff0102)], width: 1 };
        assert_eq!(c.undo(pixels(&[0xff104040]), 1, budget), Ok(pixels(&[0xff144041])));
        assert_eq!((argb(px(0x12345678)), px(0x12345678)), (0x12345678, [0x34, 0x56, 0x78, 0x12]));
        assert_eq!(select(0x10, 0x20, 0x1c), 0x10);
        assert_eq!(select(0x10, 0x20, 0x14), 0x20);
        assert_eq!(clamp_add_subtract_half(0x00ff0010, 0x00000020), 0x00ff0008);
    }

    #[test]
    fn bad_headers_are_refused() {
        assert_eq!(header(&[0x2f, 0, 0]).err(), Some(WebpError::Truncated));
        assert_eq!(header(&[0x2e, 0, 0, 0, 0]).err(), Some(WebpError::Invalid("VP8L signature")));
        assert_eq!(header(&[0x2f, 0, 0, 0, 0x20]).err(), Some(WebpError::Unsupported("VP8L version")));
    }
}
