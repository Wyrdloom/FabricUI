//! VP8 key frames, the lossy format WebP keeps its pictures in (RFC 6386): the frame header,
//! each macroblock's prediction modes and coefficients, the inverse transforms, intra prediction
//! and the loop filter, decoded to Y, U and V planes.

use crate::WebpError;
use crate::bool_decoder::BoolDecoder;
use crate::tables::{AC_QUANT, BANDS, BMODE_PROBS, BMODE_TREE, CAT3, CAT4, CAT5, CAT6, COEFF_PROBS, COEFF_UPDATE_PROBS, DC_QUANT, ZIGZAG};

/// A decoded frame: full-resolution luma and half-resolution chroma, each plane as wide as the
/// whole macroblocks that cover the picture.
pub struct Yuv {
    pub width: usize,
    pub height: usize,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    pub y_stride: usize,
    pub uv_stride: usize,
}

// Prediction modes, numbered as RFC 6386 numbers the 4 × 4 ones. A whole-macroblock mode uses the
// number of the 4 × 4 mode it stands for in the contexts of the blocks around it.
const B_DC: u8 = 0;
const B_TM: u8 = 1;
const B_VE: u8 = 2;
const B_HE: u8 = 3;
const B_LD: u8 = 4;
const B_RD: u8 = 5;
const B_VR: u8 = 6;
const B_VL: u8 = 7;
const B_HD: u8 = 8;
const B_HU: u8 = 9;

type Probs = [[[[u8; 11]; 3]; 8]; 4];

/// The dequantizing factors of a segment.
#[derive(Clone, Copy, Default)]
struct Quant {
    y: (i32, i32),
    y2: (i32, i32),
    uv: (i32, i32),
}

/// How a macroblock's edges are filtered; a limit of 0 means not at all.
#[derive(Clone, Copy, Default)]
struct Filter {
    limit: i32,
    inner_limit: i32,
    hev: i32,
    inner: bool,
}

/// Whether the blocks along a macroblock's edge had coefficients, the context of the next ones.
#[derive(Clone, Copy, Default)]
struct NonZero {
    y: [bool; 4],
    u: [bool; 2],
    v: [bool; 2],
    dc: bool,
}

fn u24(data: &[u8], at: usize) -> usize {
    data[at] as usize | (data[at + 1] as usize) << 8 | (data[at + 2] as usize) << 16
}

/// The size of a VP8 frame, from its header, without decoding it.
pub fn size(data: &[u8]) -> Result<(u32, u32), WebpError> {
    if data.len() < 10 {
        return Err(WebpError::Truncated);
    }
    if data[0] & 1 != 0 {
        return Err(WebpError::Unsupported("VP8 frame that isn't a key frame"));
    }
    if data[3..6] != [0x9d, 0x01, 0x2a] {
        return Err(WebpError::Invalid("VP8 start code"));
    }
    let w = u16::from_le_bytes([data[6], data[7]]) as u32 & 0x3fff;
    let h = u16::from_le_bytes([data[8], data[9]]) as u32 & 0x3fff;
    if w == 0 || h == 0 {
        return Err(WebpError::Invalid("VP8 frame size"));
    }
    Ok((w, h))
}

/// The bytes [`decode`] holds for a frame of `width` × `height`: its planes, as wide and high as
/// the whole macroblocks that cover it, what's kept a macroblock across and for each macroblock,
/// and its partitions' readers.
pub fn memory(width: u32, height: u32) -> u64 {
    let (mbw, mbh) = ((width as u64).div_ceil(16), (height as u64).div_ceil(16));
    let planes = mbw * mbh * (16 * 16 + 2 * 8 * 8);
    let across = mbw * (std::mem::size_of::<[u8; 4]>() + std::mem::size_of::<NonZero>()) as u64;
    let filters = mbw * mbh * std::mem::size_of::<Filter>() as u64;
    planes + across + filters + 8 * std::mem::size_of::<BoolDecoder>() as u64
}

/// Decodes a VP8 key frame, refusing one of more than `max_pixels` pixels.
pub fn decode(data: &[u8], max_pixels: u64) -> Result<Yuv, WebpError> {
    let (w, h) = size(data)?;
    if w as u64 * h as u64 > max_pixels || crate::rgba_len(w, h).is_none() {
        return Err(WebpError::TooLarge);
    }
    let tag = u24(data, 0);
    if (tag >> 1) & 7 > 3 {
        return Err(WebpError::Unsupported("VP8 version"));
    }
    let first_size = tag >> 5;
    let rest = &data[10..];
    let first = rest.get(..first_size).ok_or(WebpError::Truncated)?;
    let mut hd = BoolDecoder::new(first);
    // Colour space and clamping, which change nothing here
    hd.literal(2);

    // Segments: up to four sets of quantizer and filter strength, chosen per macroblock
    let Segments { segmented, update_map, absolute, quant: seg_quant, filter: seg_filter, probs: seg_probs } = segments(&mut hd);

    // The loop filter
    let simple = hd.flag();
    let level = hd.literal(6) as i32;
    let sharpness = hd.literal(3) as i32;
    let (mut ref_delta, mut mode_delta) = (0, 0);
    let use_deltas = hd.flag();
    if use_deltas && hd.flag() {
        for i in 0..4 {
            let d = hd.optional_signed(6);
            if i == 0 {
                ref_delta = d;
            }
        }
        for i in 0..4 {
            let d = hd.optional_signed(6);
            if i == 0 {
                mode_delta = d;
            }
        }
    }

    // The token partitions, which follow the first partition, their sizes first
    let parts_count = 1usize << hd.literal(2);
    let after = &rest[first_size..];
    let sizes = 3 * (parts_count - 1);
    if after.len() < sizes {
        return Err(WebpError::Truncated);
    }
    let mut parts = Vec::with_capacity(parts_count);
    let mut at = sizes;
    for i in 0..parts_count {
        let end = if i + 1 < parts_count { (at + u24(after, 3 * i)).min(after.len()) } else { after.len() };
        parts.push(BoolDecoder::new(&after[at..end]));
        at = end;
    }

    // Quantizers
    let base_q = hd.literal(7) as i32;
    let deltas: [i32; 5] = std::array::from_fn(|_| hd.optional_signed(4));
    let [y_dc, y2_dc, y2_ac, uv_dc, uv_ac] = deltas;
    let mut quants = [Quant::default(); 4];
    for (s, quant) in quants.iter_mut().enumerate() {
        let q = if segmented { seg_quant[s] + if absolute { 0 } else { base_q } } else { base_q };
        let at = |d: i32, max: i32| (q + d).clamp(0, max) as usize;
        *quant = Quant {
            y: (DC_QUANT[at(y_dc, 127)], AC_QUANT[at(0, 127)]),
            // y2's AC factor is 155/100 of the table's, which (x * 101581) >> 16 is exactly
            y2: (DC_QUANT[at(y2_dc, 127)] * 2, ((AC_QUANT[at(y2_ac, 127)] * 101581) >> 16).max(8)),
            uv: (DC_QUANT[at(uv_dc, 117)], AC_QUANT[at(uv_ac, 127)]),
        };
    }

    // Whether the probabilities persist, which only matters to later frames
    hd.flag();
    let mut probs: Probs = COEFF_PROBS;
    for (t, bands) in probs.iter_mut().enumerate() {
        for (b, contexts) in bands.iter_mut().enumerate() {
            for (c, branch) in contexts.iter_mut().enumerate() {
                for (p, prob) in branch.iter_mut().enumerate() {
                    if hd.bit(COEFF_UPDATE_PROBS[t][b][c][p]) {
                        *prob = hd.literal(8) as u8;
                    }
                }
            }
        }
    }
    let skip_prob = if hd.flag() { Some(hd.literal(8) as u8) } else { None };

    // Each segment's filter strength, for blocks with and without 4 × 4 prediction
    let filter_type = if level == 0 {
        0
    } else if simple {
        1
    } else {
        2
    };
    let mut strengths = [[Filter::default(); 2]; 4];
    for (s, pair) in strengths.iter_mut().enumerate() {
        let base = if segmented { seg_filter[s] + if absolute { 0 } else { level } } else { level };
        for (i4, f) in pair.iter_mut().enumerate() {
            let mut lvl = base;
            if use_deltas {
                lvl += ref_delta;
                if i4 == 1 {
                    lvl += mode_delta;
                }
            }
            let lvl = lvl.clamp(0, 63);
            if lvl > 0 {
                let mut inner = lvl;
                if sharpness > 0 {
                    inner >>= if sharpness > 4 { 2 } else { 1 };
                    inner = inner.min(9 - sharpness);
                }
                let inner = inner.max(1);
                *f = Filter {
                    limit: 2 * lvl + inner,
                    inner_limit: inner,
                    hev: if lvl >= 40 {
                        2
                    } else if lvl >= 15 {
                        1
                    } else {
                        0
                    },
                    inner: i4 == 1,
                };
            } else {
                *f = Filter { inner: i4 == 1, ..Filter::default() };
            }
        }
    }

    let (mbw, mbh) = ((w as usize).div_ceil(16), (h as usize).div_ceil(16));
    let (y_stride, uv_stride) = (mbw * 16, mbw * 8);
    let mut frame = Yuv {
        width: w as usize,
        height: h as usize,
        y: vec![0; y_stride * mbh * 16],
        u: vec![0; uv_stride * mbh * 8],
        v: vec![0; uv_stride * mbh * 8],
        y_stride,
        uv_stride,
    };
    let mut top_modes = vec![[B_DC; 4]; mbw];
    let mut top_nz = vec![NonZero::default(); mbw];
    let mut filters = vec![Filter::default(); mbw * mbh];
    for mby in 0..mbh {
        let mut left_modes = [B_DC; 4];
        let mut left_nz = NonZero::default();
        let tokens = &mut parts[mby & (parts_count - 1)];
        for mbx in 0..mbw {
            let segment = if update_map { if !hd.bit(seg_probs[0]) { hd.bit(seg_probs[1]) as usize } else { 2 + hd.bit(seg_probs[2]) as usize } } else { 0 };
            let skip = skip_prob.is_some_and(|p| hd.bit(p));
            let is4 = !hd.bit(145);
            let mut modes = [B_DC; 16];
            if !is4 {
                let mode = if hd.bit(156) {
                    if hd.bit(128) { B_TM } else { B_HE }
                } else if hd.bit(163) {
                    B_VE
                } else {
                    B_DC
                };
                modes[0] = mode;
                top_modes[mbx] = [mode; 4];
                left_modes = [mode; 4];
            } else {
                for y in 0..4 {
                    let mut left = left_modes[y];
                    for x in 0..4 {
                        let mode = hd.tree(&BMODE_TREE, &BMODE_PROBS[top_modes[mbx][x] as usize][left as usize]);
                        modes[y * 4 + x] = mode;
                        top_modes[mbx][x] = mode;
                        left = mode;
                    }
                    left_modes[y] = left;
                }
            }
            let uv_mode = if !hd.bit(142) {
                B_DC
            } else if !hd.bit(114) {
                B_VE
            } else if hd.bit(183) {
                B_TM
            } else {
                B_HE
            };

            let mut coeffs = [0i32; 384];
            let all_zero = if skip {
                let top = &mut top_nz[mbx];
                (top.y, top.u, top.v, left_nz.y, left_nz.u, left_nz.v) = Default::default();
                if !is4 {
                    top.dc = false;
                    left_nz.dc = false;
                }
                true
            } else {
                residuals(tokens, &probs, &quants[segment], is4, &mut top_nz[mbx], &mut left_nz, &mut coeffs)
            };
            if filter_type > 0 {
                let mut f = strengths[segment][is4 as usize];
                f.inner |= !all_zero;
                filters[mby * mbw + mbx] = f;
            }
            reconstruct(&mut frame, mbx, mby, mbw, is4, &modes, uv_mode, &coeffs);
        }
        if hd.ended() || tokens.ended() {
            return Err(WebpError::Truncated);
        }
    }
    if filter_type > 0 {
        for mby in 0..mbh {
            for mbx in 0..mbw {
                filter_macroblock(&mut frame, mbx, mby, filters[mby * mbw + mbx], filter_type == 1);
            }
        }
    }
    Ok(frame)
}

/// Reads a macroblock's coefficients, dequantized, into `coeffs` (16 luma blocks, then 4 U and 4
/// V, 16 each), updating the contexts. Returns whether every coefficient is 0.
fn residuals(t: &mut BoolDecoder, probs: &Probs, q: &Quant, is4: bool, top: &mut NonZero, left: &mut NonZero, coeffs: &mut [i32; 384]) -> bool {
    let (first, y_type) = if is4 {
        (0, 3)
    } else {
        // The luma blocks' DC coefficients come first, transformed together
        let mut dc = [0i32; 16];
        let nz = block_coeffs(t, &probs[1], top.dc as usize + left.dc as usize, q.y2, 0, &mut dc);
        top.dc = nz > 0;
        left.dc = nz > 0;
        for (i, v) in inverse_wht(&dc).into_iter().enumerate() {
            coeffs[i * 16] = v;
        }
        (1, 0)
    };
    for y in 0..4 {
        for x in 0..4 {
            let block: &mut [i32; 16] = (&mut coeffs[(y * 4 + x) * 16..][..16]).try_into().unwrap();
            let nz = block_coeffs(t, &probs[y_type], top.y[x] as usize + left.y[y] as usize, q.y, first, block);
            top.y[x] = nz > first;
            left.y[y] = nz > first;
        }
    }
    for (plane, base) in [(0, 16), (1, 20)] {
        for y in 0..2 {
            for x in 0..2 {
                let block: &mut [i32; 16] = (&mut coeffs[(base + y * 2 + x) * 16..][..16]).try_into().unwrap();
                let (tc, lc) = if plane == 0 { (&mut top.u[x], &mut left.u[y]) } else { (&mut top.v[x], &mut left.v[y]) };
                let nz = block_coeffs(t, &probs[2], *tc as usize + *lc as usize, q.uv, 0, block);
                *tc = nz > 0;
                *lc = nz > 0;
            }
        }
    }
    coeffs.iter().all(|&c| c == 0)
}

/// Reads one block's tokens from position `first`, storing each coefficient times its factor (DC,
/// AC) in natural order. Returns the position after the last one read.
fn block_coeffs(t: &mut BoolDecoder, probs: &[[[u8; 11]; 3]; 8], ctx: usize, dq: (i32, i32), first: usize, out: &mut [i32; 16]) -> usize {
    let mut n = first;
    let mut p = &probs[BANDS[n]][ctx];
    while n < 16 {
        // End of block, which can't follow a 0
        if !t.bit(p[0]) {
            return n;
        }
        while !t.bit(p[1]) {
            n += 1;
            if n == 16 {
                return 16;
            }
            p = &probs[BANDS[n]][0];
        }
        let (v, next) = if !t.bit(p[2]) { (1, 1) } else { (large_value(t, p), 2) };
        let v = if t.flag() { -v } else { v };
        // Stored as 16 bits, as the reference decoder does
        out[ZIGZAG[n]] = (v * if n > 0 { dq.1 } else { dq.0 }) as i16 as i32;
        n += 1;
        p = &probs[BANDS[n]][next];
    }
    16
}

/// A token of 2 or more and its extra bits.
fn large_value(t: &mut BoolDecoder, p: &[u8; 11]) -> i32 {
    if !t.bit(p[3]) {
        if !t.bit(p[4]) { 2 } else { 3 + t.bit(p[5]) as i32 }
    } else if !t.bit(p[6]) {
        if !t.bit(p[7]) { 5 + t.bit(159) as i32 } else { 7 + 2 * t.bit(165) as i32 + t.bit(145) as i32 }
    } else {
        let high = t.bit(p[8]) as usize;
        let low = t.bit(p[9 + high]) as usize;
        let cat = 2 * high + low;
        let extra: &[u8] = [&CAT3[..], &CAT4, &CAT5, &CAT6][cat];
        let mut v = 0;
        for &prob in extra {
            v = 2 * v + t.bit(prob) as i32;
        }
        v + 3 + (8 << cat)
    }
}

/// The inverse Walsh-Hadamard transform of the luma DC coefficients, giving each block's DC.
fn inverse_wht(input: &[i32; 16]) -> [i32; 16] {
    let mut tmp = [0i32; 16];
    for i in 0..4 {
        let a0 = input[i] + input[12 + i];
        let a1 = input[4 + i] + input[8 + i];
        let a2 = input[4 + i] - input[8 + i];
        let a3 = input[i] - input[12 + i];
        tmp[i] = a0 + a1;
        tmp[8 + i] = a0 - a1;
        tmp[4 + i] = a3 + a2;
        tmp[12 + i] = a3 - a2;
    }
    let mut out = [0i32; 16];
    for i in 0..4 {
        let dc = tmp[i * 4] + 3;
        let a0 = dc + tmp[3 + i * 4];
        let a1 = tmp[1 + i * 4] + tmp[2 + i * 4];
        let a2 = tmp[1 + i * 4] - tmp[2 + i * 4];
        let a3 = dc - tmp[3 + i * 4];
        out[i * 4] = ((a0 + a1) >> 3) as i16 as i32;
        out[i * 4 + 1] = ((a3 + a2) >> 3) as i16 as i32;
        out[i * 4 + 2] = ((a0 - a1) >> 3) as i16 as i32;
        out[i * 4 + 3] = ((a3 - a2) >> 3) as i16 as i32;
    }
    out
}

/// Adds the inverse DCT of a block's coefficients to the 4 × 4 pixels at `at`.
fn add_idct(c: &[i32], plane: &mut [u8], at: usize, stride: usize) {
    if c.iter().all(|&v| v == 0) {
        return;
    }
    let mul1 = |a: i64| ((a * 20091) >> 16) + a;
    let mul2 = |a: i64| (a * 35468) >> 16;
    let mut tmp = [0i64; 16];
    for i in 0..4 {
        let (i0, i4, i8, i12) = (c[i] as i64, c[4 + i] as i64, c[8 + i] as i64, c[12 + i] as i64);
        let a = i0 + i8;
        let b = i0 - i8;
        let cc = mul2(i4) - mul1(i12);
        let d = mul1(i4) + mul2(i12);
        tmp[i * 4] = a + d;
        tmp[i * 4 + 1] = b + cc;
        tmp[i * 4 + 2] = b - cc;
        tmp[i * 4 + 3] = a - d;
    }
    for i in 0..4 {
        let dc = tmp[i] + 4;
        let a = dc + tmp[8 + i];
        let b = dc - tmp[8 + i];
        let cc = mul2(tmp[4 + i]) - mul1(tmp[12 + i]);
        let d = mul1(tmp[4 + i]) + mul2(tmp[12 + i]);
        let row = at + i * stride;
        for (x, v) in [a + d, b + cc, b - cc, a - d].into_iter().enumerate() {
            let px = &mut plane[row + x];
            *px = (*px as i64 + (v >> 3)).clamp(0, 255) as u8;
        }
    }
}

/// A pixel of a plane for prediction: 127 above the picture, 129 left of it.
fn edge(plane: &[u8], stride: usize, x: isize, y: isize) -> u8 {
    if y < 0 {
        127
    } else if x < 0 {
        129
    } else {
        plane[y as usize * stride + x as usize]
    }
}

/// Predicts an `n` × `n` block (16 for luma, 8 for chroma) with a whole-block mode.
fn predict_block(plane: &mut [u8], stride: usize, x0: usize, y0: usize, n: usize, mode: u8) {
    let (xs, ys) = (x0 as isize, y0 as isize);
    let top: Vec<u8> = (0..n).map(|i| edge(plane, stride, xs + i as isize, ys - 1)).collect();
    let left: Vec<u8> = (0..n).map(|i| edge(plane, stride, xs - 1, ys + i as isize)).collect();
    let corner = edge(plane, stride, xs - 1, ys - 1) as i32;
    let shift = n.trailing_zeros();
    let dc = {
        let sum = |v: &[u8]| v.iter().map(|&p| p as u32).sum::<u32>();
        match (y0 > 0, x0 > 0) {
            (true, true) => ((sum(&top) + sum(&left) + n as u32) >> (shift + 1)) as u8,
            (true, false) => ((sum(&top) + n as u32 / 2) >> shift) as u8,
            (false, true) => ((sum(&left) + n as u32 / 2) >> shift) as u8,
            (false, false) => 128,
        }
    };
    for (y, &l) in left.iter().enumerate() {
        let row = &mut plane[(y0 + y) * stride + x0..][..n];
        for (px, &t) in row.iter_mut().zip(&top) {
            *px = match mode {
                B_VE => t,
                B_HE => l,
                B_TM => (t as i32 + l as i32 - corner).clamp(0, 255) as u8,
                _ => dc,
            };
        }
    }
}

fn avg2(a: u8, b: u8) -> u8 {
    ((a as u16 + b as u16 + 1) >> 1) as u8
}

fn avg3(a: u8, b: u8, c: u8) -> u8 {
    ((a as u16 + 2 * b as u16 + c as u16 + 2) >> 2) as u8
}

/// Predicts a 4 × 4 block from the 8 pixels above it (`a`), the 4 to its left (`l`) and the one
/// above and to the left (`x`), as rows of 4.
fn predict4(mode: u8, a: [u8; 8], l: [u8; 4], x: u8) -> [[u8; 4]; 4] {
    let mut d = [[0u8; 4]; 4];
    // d[y][x], as the RFC's B[r][c]
    let [i, j, k, ll] = l;
    match mode {
        B_VE => {
            let row = [avg3(x, a[0], a[1]), avg3(a[0], a[1], a[2]), avg3(a[1], a[2], a[3]), avg3(a[2], a[3], a[4])];
            d = [row; 4];
        }
        B_HE => {
            for (y, v) in [avg3(x, i, j), avg3(i, j, k), avg3(j, k, ll), avg3(k, ll, ll)].into_iter().enumerate() {
                d[y] = [v; 4];
            }
        }
        B_TM => {
            for (row, &left) in d.iter_mut().zip(&l) {
                for (px, &above) in row.iter_mut().zip(&a) {
                    *px = (above as i32 + left as i32 - x as i32).clamp(0, 255) as u8;
                }
            }
        }
        B_LD => {
            for (y, row) in d.iter_mut().enumerate() {
                for (c, px) in row.iter_mut().enumerate() {
                    let s = y + c;
                    *px = if s == 6 { avg3(a[6], a[7], a[7]) } else { avg3(a[s], a[s + 1], a[s + 2]) };
                }
            }
        }
        B_RD => {
            // The edge from bottom left to top right: l, k, j, i, x, a0, a1, a2, a3
            let e = [ll, k, j, i, x, a[0], a[1], a[2], a[3]];
            for (y, row) in d.iter_mut().enumerate() {
                for (c, px) in row.iter_mut().enumerate() {
                    let s = 3 - y + c;
                    *px = avg3(e[s], e[s + 1], e[s + 2]);
                }
            }
        }
        B_VR => {
            d[0][0] = avg2(x, a[0]);
            d[2][1] = d[0][0];
            d[0][1] = avg2(a[0], a[1]);
            d[2][2] = d[0][1];
            d[0][2] = avg2(a[1], a[2]);
            d[2][3] = d[0][2];
            d[0][3] = avg2(a[2], a[3]);
            d[3][0] = avg3(k, j, i);
            d[2][0] = avg3(j, i, x);
            d[1][0] = avg3(i, x, a[0]);
            d[3][1] = d[1][0];
            d[1][1] = avg3(x, a[0], a[1]);
            d[3][2] = d[1][1];
            d[1][2] = avg3(a[0], a[1], a[2]);
            d[3][3] = d[1][2];
            d[1][3] = avg3(a[1], a[2], a[3]);
        }
        B_VL => {
            d[0][0] = avg2(a[0], a[1]);
            d[0][1] = avg2(a[1], a[2]);
            d[2][0] = d[0][1];
            d[0][2] = avg2(a[2], a[3]);
            d[2][1] = d[0][2];
            d[0][3] = avg2(a[3], a[4]);
            d[2][2] = d[0][3];
            d[1][0] = avg3(a[0], a[1], a[2]);
            d[1][1] = avg3(a[1], a[2], a[3]);
            d[3][0] = d[1][1];
            d[1][2] = avg3(a[2], a[3], a[4]);
            d[3][1] = d[1][2];
            d[1][3] = avg3(a[3], a[4], a[5]);
            d[3][2] = d[1][3];
            d[2][3] = avg3(a[4], a[5], a[6]);
            d[3][3] = avg3(a[5], a[6], a[7]);
        }
        B_HD => {
            d[0][0] = avg2(i, x);
            d[1][2] = d[0][0];
            d[1][0] = avg2(j, i);
            d[2][2] = d[1][0];
            d[2][0] = avg2(k, j);
            d[3][2] = d[2][0];
            d[3][0] = avg2(ll, k);
            d[0][3] = avg3(a[0], a[1], a[2]);
            d[0][2] = avg3(x, a[0], a[1]);
            d[0][1] = avg3(i, x, a[0]);
            d[1][3] = d[0][1];
            d[1][1] = avg3(j, i, x);
            d[2][3] = d[1][1];
            d[2][1] = avg3(k, j, i);
            d[3][3] = d[2][1];
            d[3][1] = avg3(ll, k, j);
        }
        B_HU => {
            d[0][0] = avg2(i, j);
            d[0][2] = avg2(j, k);
            d[1][0] = d[0][2];
            d[1][2] = avg2(k, ll);
            d[2][0] = d[1][2];
            d[0][1] = avg3(i, j, k);
            d[0][3] = avg3(j, k, ll);
            d[1][1] = d[0][3];
            d[1][3] = avg3(k, ll, ll);
            d[2][1] = d[1][3];
            for (y, c) in [(2, 2), (2, 3), (3, 0), (3, 1), (3, 2), (3, 3)] {
                d[y][c] = ll;
            }
        }
        _ => {
            let sum: u32 = a[..4].iter().chain(&l).map(|&v| v as u32).sum();
            d = [[((sum + 4) >> 3) as u8; 4]; 4];
        }
    }
    d
}

/// Predicts a macroblock and adds its residuals.
#[allow(clippy::too_many_arguments)]
fn reconstruct(f: &mut Yuv, mbx: usize, mby: usize, mbw: usize, is4: bool, modes: &[u8; 16], uv_mode: u8, coeffs: &[i32; 384]) {
    let (x0, y0, ys) = (mbx * 16, mby * 16, f.y_stride);
    if !is4 {
        predict_block(&mut f.y, ys, x0, y0, 16, modes[0]);
        for b in 0..16 {
            add_idct(&coeffs[b * 16..][..16], &mut f.y, (y0 + b / 4 * 4) * ys + x0 + b % 4 * 4, ys);
        }
    } else {
        // The pixels above and to the right of the macroblock, which the right column of blocks uses
        let top_right: [u8; 4] = if mby == 0 {
            [127; 4]
        } else if mbx == mbw - 1 {
            [f.y[(y0 - 1) * ys + x0 + 15]; 4]
        } else {
            let at = (y0 - 1) * ys + x0 + 16;
            [f.y[at], f.y[at + 1], f.y[at + 2], f.y[at + 3]]
        };
        for b in 0..16 {
            let (bx, by) = (b % 4, b / 4);
            let (x, y) = ((x0 + bx * 4) as isize, (y0 + by * 4) as isize);
            let mut above = [0u8; 8];
            for (n, px) in above.iter_mut().enumerate() {
                *px = if n >= 4 && bx == 3 { top_right[n - 4] } else { edge(&f.y, ys, x + n as isize, y - 1) };
            }
            let left: [u8; 4] = std::array::from_fn(|n| edge(&f.y, ys, x - 1, y + n as isize));
            let corner = edge(&f.y, ys, x - 1, y - 1);
            let pred = predict4(modes[b], above, left, corner);
            let at = y as usize * ys + x as usize;
            for (r, row) in pred.iter().enumerate() {
                f.y[at + r * ys..][..4].copy_from_slice(row);
            }
            add_idct(&coeffs[b * 16..][..16], &mut f.y, at, ys);
        }
    }
    let (cx, cy, cs) = (mbx * 8, mby * 8, f.uv_stride);
    for (plane, base) in [(&mut f.u, 16), (&mut f.v, 20)] {
        predict_block(plane, cs, cx, cy, 8, uv_mode);
        for b in 0..4 {
            add_idct(&coeffs[(base + b) * 16..][..16], plane, (cy + b / 2 * 4) * cs + cx + b % 2 * 4, cs);
        }
    }
}

// The loop filter (RFC 6386 section 15), in the reference decoder's integer form. `p` is the
// index of the first pixel past the edge and `s` the step across it.

fn px(b: &[u8], p: usize, s: usize, k: isize) -> i32 {
    b[(p as isize + k * s as isize) as usize] as i32
}

fn set(b: &mut [u8], p: usize, s: usize, k: isize, v: i32) {
    b[(p as isize + k * s as isize) as usize] = v.clamp(0, 255) as u8;
}

fn needs_filter(b: &[u8], p: usize, s: usize, t: i32) -> bool {
    4 * (px(b, p, s, -1) - px(b, p, s, 0)).abs() + (px(b, p, s, -2) - px(b, p, s, 1)).abs() <= t
}

fn needs_filter2(b: &[u8], p: usize, s: usize, t: i32, it: i32) -> bool {
    let v: [i32; 8] = std::array::from_fn(|i| px(b, p, s, i as isize - 4));
    let [p3, p2, p1, p0, q0, q1, q2, q3] = v;
    if 4 * (p0 - q0).abs() + (p1 - q1).abs() > t {
        return false;
    }
    [(p3, p2), (p2, p1), (p1, p0), (q3, q2), (q2, q1), (q1, q0)].iter().all(|&(a, c)| (a - c).abs() <= it)
}

fn high_variance(b: &[u8], p: usize, s: usize, t: i32) -> bool {
    (px(b, p, s, -2) - px(b, p, s, -1)).abs() > t || (px(b, p, s, 1) - px(b, p, s, 0)).abs() > t
}

fn sclip1(v: i32) -> i32 {
    v.clamp(-128, 127)
}

fn sclip2(v: i32) -> i32 {
    v.clamp(-16, 15)
}

/// Adjusts the two pixels either side of the edge.
fn filter2(b: &mut [u8], p: usize, s: usize) {
    let (p1, p0, q0, q1) = (px(b, p, s, -2), px(b, p, s, -1), px(b, p, s, 0), px(b, p, s, 1));
    let a = 3 * (q0 - p0) + sclip1(p1 - q1);
    let a1 = sclip2((a + 4) >> 3);
    let a2 = sclip2((a + 3) >> 3);
    set(b, p, s, -1, p0 + a2);
    set(b, p, s, 0, q0 - a1);
}

/// Adjusts four pixels across an inner edge.
fn filter4(b: &mut [u8], p: usize, s: usize) {
    let (p1, p0, q0, q1) = (px(b, p, s, -2), px(b, p, s, -1), px(b, p, s, 0), px(b, p, s, 1));
    let a = 3 * (q0 - p0);
    let a1 = sclip2((a + 4) >> 3);
    let a2 = sclip2((a + 3) >> 3);
    let a3 = (a1 + 1) >> 1;
    set(b, p, s, -2, p1 + a3);
    set(b, p, s, -1, p0 + a2);
    set(b, p, s, 0, q0 - a1);
    set(b, p, s, 1, q1 - a3);
}

/// Adjusts six pixels across a macroblock edge.
fn filter6(b: &mut [u8], p: usize, s: usize) {
    let v: [i32; 6] = std::array::from_fn(|i| px(b, p, s, i as isize - 3));
    let [p2, p1, p0, q0, q1, q2] = v;
    let a = sclip1(3 * (q0 - p0) + sclip1(p1 - q1));
    let a1 = (27 * a + 63) >> 7;
    let a2 = (18 * a + 63) >> 7;
    let a3 = (9 * a + 63) >> 7;
    set(b, p, s, -3, p2 + a3);
    set(b, p, s, -2, p1 + a2);
    set(b, p, s, -1, p0 + a1);
    set(b, p, s, 0, q0 - a1);
    set(b, p, s, 1, q1 - a2);
    set(b, p, s, 2, q2 - a3);
}

/// Filters `count` pixels along an edge: `p` the first, `s` the step across the edge and `along`
/// the step along it. `limit` is the edge's limit; a macroblock edge has `outer` set.
#[allow(clippy::too_many_arguments)]
fn filter_edge(b: &mut [u8], p: usize, s: usize, along: usize, count: usize, limit: i32, f: &Filter, simple: bool, outer: bool) {
    let t = 2 * limit + 1;
    for n in 0..count {
        let q = p + n * along;
        if simple {
            if needs_filter(b, q, s, t) {
                filter2(b, q, s);
            }
        } else if needs_filter2(b, q, s, t, f.inner_limit) {
            if high_variance(b, q, s, f.hev) {
                filter2(b, q, s);
            } else if outer {
                filter6(b, q, s);
            } else {
                filter4(b, q, s);
            }
        }
    }
}

/// Filters a macroblock's edges: left, inner vertical, top, inner horizontal.
fn filter_macroblock(fr: &mut Yuv, mbx: usize, mby: usize, f: Filter, simple: bool) {
    if f.limit == 0 {
        return;
    }
    let (ys, cs) = (fr.y_stride, fr.uv_stride);
    let y_at = mby * 16 * ys + mbx * 16;
    let c_at = mby * 8 * cs + mbx * 8;
    let chroma = |fr: &mut Yuv, at: usize, s: usize, along: usize, limit: i32, outer: bool| {
        filter_edge(&mut fr.u, at, s, along, 8, limit, &f, false, outer);
        filter_edge(&mut fr.v, at, s, along, 8, limit, &f, false, outer);
    };
    if mbx > 0 {
        filter_edge(&mut fr.y, y_at, 1, ys, 16, f.limit + 4, &f, simple, true);
        if !simple {
            chroma(fr, c_at, 1, cs, f.limit + 4, true);
        }
    }
    if f.inner {
        for i in [4, 8, 12] {
            filter_edge(&mut fr.y, y_at + i, 1, ys, 16, f.limit, &f, simple, false);
        }
        if !simple {
            chroma(fr, c_at + 4, 1, cs, f.limit, false);
        }
    }
    if mby > 0 {
        filter_edge(&mut fr.y, y_at, ys, 1, 16, f.limit + 4, &f, simple, true);
        if !simple {
            chroma(fr, c_at, cs, 1, f.limit + 4, true);
        }
    }
    if f.inner {
        for i in [4, 8, 12] {
            filter_edge(&mut fr.y, y_at + i * ys, ys, 1, 16, f.limit, &f, simple, false);
        }
        if !simple {
            chroma(fr, c_at + 4 * cs, cs, 1, f.limit, false);
        }
    }
}

/// A frame's segment header: whether macroblocks choose among four segments, whether the map
/// of which is updated, and each segment's quantizer and filter strength, as the whole value
/// (`absolute`) or added to the frame's.
#[derive(Debug, PartialEq)]
struct Segments {
    segmented: bool,
    update_map: bool,
    absolute: bool,
    quant: [i32; 4],
    filter: [i32; 4],
    probs: [u8; 3],
}

/// Reads the segment header. With no segment values given, they're 0 and whole values, as
/// libwebp keeps them (its `absolute_delta` starts at 1: 2026-12-03, they were added to the
/// frame's, so a segmented frame with none decoded at the frame's quantizer, not libwebp's).
fn segments(hd: &mut BoolDecoder) -> Segments {
    let mut s = Segments { segmented: hd.flag(), update_map: false, absolute: true, quant: [0; 4], filter: [0; 4], probs: [255; 3] };
    if s.segmented {
        s.update_map = hd.flag();
        if hd.flag() {
            s.absolute = hd.flag();
            for q in &mut s.quant {
                *q = hd.optional_signed(7);
            }
            for f in &mut s.filter {
                *f = hd.optional_signed(6);
            }
        }
        if s.update_map {
            for p in &mut s.probs {
                *p = if hd.flag() { hd.literal(8) as u8 } else { 255 };
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A segmented frame that gives no segment values has them 0 and whole, as libwebp does
    /// (2026-12-03: they were added to the frame's); one that gives them says which.
    #[test]
    fn segment_values_not_given_are_whole_zeros_as_libwebp_has_them() {
        let read = |flags: &[bool]| {
            let data = crate::bool_decoder::tests::encode(&flags.iter().map(|&f| (f, 128)).collect::<Vec<_>>());
            segments(&mut BoolDecoder::new(&data))
        };
        // Segmented, the map not updated, no values
        let s = read(&[true, false, false]);
        assert!(s.segmented && s.absolute && s.quant == [0; 4] && s.filter == [0; 4], "{s:?}");
        // Values given as deltas: each segment's flag unset (0), then filters likewise
        let mut flags = vec![true, false, true, false];
        flags.extend([false; 8]);
        let s = read(&flags);
        assert!(!s.absolute, "{s:?}");
    }

    #[test]
    fn a_lone_dc_coefficient_spreads_evenly() {
        let mut dc = [0i32; 16];
        dc[0] = 80;
        assert_eq!(inverse_wht(&dc), [(80 + 3) >> 3; 16]);
        let mut plane = [100u8; 16];
        let mut c = [0i32; 16];
        c[0] = 80;
        add_idct(&c, &mut plane, 0, 4);
        assert_eq!(plane, [110; 16]);
    }

    #[test]
    fn the_inverse_dct_matches_its_definition() {
        // One AC coefficient: a cosine across the rows, rounded as the reference decoder does
        let mut plane = [128u8; 16];
        let mut c = [0i32; 16];
        c[1] = 100;
        add_idct(&c, &mut plane, 0, 4);
        let row = [plane[0], plane[1], plane[2], plane[3]];
        assert!(row[0] > row[1] && row[1] > row[2] && row[2] > row[3], "{row:?}");
        assert_eq!(&plane[4..8], &row);
    }

    #[test]
    fn prediction_at_the_picture_edges() {
        let mut plane = vec![0u8; 16 * 16];
        // DC with neither neighbour is 128; V uses 127 above the picture; H 129 left of it
        predict_block(&mut plane, 16, 0, 0, 16, B_DC);
        assert!(plane.iter().all(|&p| p == 128));
        predict_block(&mut plane, 16, 0, 0, 16, B_VE);
        assert!(plane.iter().all(|&p| p == 127));
        predict_block(&mut plane, 16, 0, 0, 16, B_HE);
        assert!(plane.iter().all(|&p| p == 129));
    }

    #[test]
    fn four_by_four_modes_follow_their_directions() {
        let a = [10, 20, 30, 40, 50, 60, 70, 80];
        let l = [15, 25, 35, 45];
        assert_eq!(predict4(B_DC, a, l, 0), [[((100 + 120 + 4) >> 3) as u8; 4]; 4]);
        // Down-left: constant along anti-diagonals
        let ld = predict4(B_LD, a, l, 5);
        assert_eq!(ld[1][0], ld[0][1]);
        assert_eq!(ld[3][3], avg3(70, 80, 80));
        // Down-right: constant along diagonals
        let rd = predict4(B_RD, a, l, 5);
        assert_eq!(rd[0][0], rd[3][3]);
        assert_eq!(rd[0][0], avg3(10, 5, 15));
        assert_eq!(rd[3][0], avg3(25, 35, 45));
        assert_eq!(predict4(B_HU, a, l, 5)[3], [45; 4]);
        assert_eq!(predict4(B_TM, a, l, 10)[0][0], 15);
    }

    #[test]
    fn the_loop_filter_smooths_a_small_step_and_keeps_a_big_one() {
        let f = Filter { limit: 20, inner_limit: 5, hev: 0, inner: true };
        let mut small = [50u8, 50, 50, 50, 54, 54, 54, 54];
        filter_edge(&mut small, 4, 1, 0, 1, f.limit + 4, &f, false, true);
        assert!(small[3] > 50 && small[4] < 54, "{small:?}");
        let mut big = [0u8, 0, 0, 0, 200, 200, 200, 200];
        filter_edge(&mut big, 4, 1, 0, 1, f.limit + 4, &f, false, true);
        assert_eq!(big, [0, 0, 0, 0, 200, 200, 200, 200]);
    }

    #[test]
    fn short_or_wrong_headers_are_refused() {
        assert_eq!(size(&[0; 5]).err(), Some(WebpError::Truncated));
        assert_eq!(size(&[0, 0, 0, 1, 2, 3, 0, 0, 0, 0]).err(), Some(WebpError::Invalid("VP8 start code")));
        let header = [0x10, 0x02, 0x00, 0x9d, 0x01, 0x2a, 4, 0, 4, 0];
        assert_eq!(size(&header), Ok((4, 4)));
        assert_eq!(decode(&header, 15).err(), Some(WebpError::TooLarge));
        assert_eq!(decode(&header, 16).err(), Some(WebpError::Truncated));
    }
}
