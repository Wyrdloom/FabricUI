//! The inverse DCT: libjpeg's accurate integer method ("islow", jidctint.c), which libjpeg-turbo uses by
//! default, so blocks come out as they do there. It works in 64-bit integers, so no coefficient overflows it.

const CONST_BITS: i64 = 13;
const PASS1_BITS: i64 = 2;

const FIX_0_298631336: i64 = 2446;
const FIX_0_390180644: i64 = 3196;
const FIX_0_541196100: i64 = 4433;
const FIX_0_765366865: i64 = 6270;
const FIX_0_899976223: i64 = 7373;
const FIX_1_175875602: i64 = 9633;
const FIX_1_501321110: i64 = 12299;
const FIX_1_847759065: i64 = 15137;
const FIX_1_961570560: i64 = 16069;
const FIX_2_053119869: i64 = 16819;
const FIX_2_562915447: i64 = 20995;
const FIX_3_072711026: i64 = 25172;

fn descale(x: i64, n: i64) -> i64 {
    (x + (1 << (n - 1))) >> n
}

/// One 8-point pass over `v` (the 8 values of a column or row), giving its outputs scaled up by `CONST_BITS`,
/// for the caller to descale.
fn pass(v: [i64; 8]) -> [i64; 8] {
    // Even part
    let z1 = (v[2] + v[6]) * FIX_0_541196100;
    let tmp2 = z1 - v[6] * FIX_1_847759065;
    let tmp3 = z1 + v[2] * FIX_0_765366865;
    let tmp0 = (v[0] + v[4]) << CONST_BITS;
    let tmp1 = (v[0] - v[4]) << CONST_BITS;
    let (tmp10, tmp13, tmp11, tmp12) = (tmp0 + tmp3, tmp0 - tmp3, tmp1 + tmp2, tmp1 - tmp2);
    // Odd part
    let (t0, t1, t2, t3) = (v[7], v[5], v[3], v[1]);
    let (z1, z2, z3, z4) = (t0 + t3, t1 + t2, t0 + t2, t1 + t3);
    let z5 = (z3 + z4) * FIX_1_175875602;
    let t0 = t0 * FIX_0_298631336;
    let t1 = t1 * FIX_2_053119869;
    let t2 = t2 * FIX_3_072711026;
    let t3 = t3 * FIX_1_501321110;
    let z1 = -z1 * FIX_0_899976223;
    let z2 = -z2 * FIX_2_562915447;
    let z3 = -z3 * FIX_1_961570560 + z5;
    let z4 = -z4 * FIX_0_390180644 + z5;
    let (t0, t1, t2, t3) = (t0 + z1 + z3, t1 + z2 + z4, t2 + z2 + z3, t3 + z1 + z4);
    [tmp10 + t3, tmp11 + t2, tmp12 + t1, tmp13 + t0, tmp13 - t0, tmp12 - t1, tmp11 - t2, tmp10 - t3]
}

/// Turns a block's dequantized coefficients (in natural order, row by row) into 8 × 8 samples, written to `out`
/// at `stride` bytes per row.
pub fn idct(coefs: &[i32; 64], out: &mut [u8], stride: usize) {
    let mut work = [0i64; 64];
    for x in 0..8 {
        let column: [i64; 8] = std::array::from_fn(|y| coefs[y * 8 + x] as i64);
        if column[1..].iter().all(|&c| c == 0) {
            // Only the DC term: the column is flat
            for y in 0..8 {
                work[y * 8 + x] = column[0] << PASS1_BITS;
            }
            continue;
        }
        let r = pass(column);
        for y in 0..8 {
            work[y * 8 + x] = descale(r[y], CONST_BITS - PASS1_BITS);
        }
    }
    for y in 0..8 {
        let row: [i64; 8] = std::array::from_fn(|x| work[y * 8 + x]);
        let r = pass(row);
        let line = &mut out[y * stride..y * stride + 8];
        for x in 0..8 {
            line[x] = (descale(r[x], CONST_BITS + PASS1_BITS + 3) + 128).clamp(0, 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dc_only_block_is_flat() {
        let mut coefs = [0i32; 64];
        // DC of 80 is a level of 80 / 8 = 10 above the middle
        coefs[0] = 80;
        let mut out = [0u8; 64];
        idct(&coefs, &mut out, 8);
        assert!(out.iter().all(|&v| v == 138));
    }

    #[test]
    fn it_matches_the_definition_of_the_dct() {
        let mut coefs = [0i32; 64];
        for (i, c) in coefs.iter_mut().enumerate() {
            *c = ((i as i32 * 37) % 23 - 11) * 4;
        }
        let mut out = [0u8; 64];
        idct(&coefs, &mut out, 8);
        for y in 0..8 {
            for x in 0..8 {
                let mut sum = 0.0;
                for v in 0..8 {
                    for u in 0..8 {
                        let cu = if u == 0 { std::f64::consts::FRAC_1_SQRT_2 } else { 1.0 };
                        let cv = if v == 0 { std::f64::consts::FRAC_1_SQRT_2 } else { 1.0 };
                        let angle = |p: usize, f: usize| ((2 * p + 1) as f64 * f as f64 * std::f64::consts::PI / 16.0).cos();
                        sum += cu * cv * coefs[v * 8 + u] as f64 * angle(x, u) * angle(y, v);
                    }
                }
                let exact = (sum / 4.0 + 128.0).round().clamp(0.0, 255.0);
                assert!((out[y * 8 + x] as f64 - exact).abs() <= 1.0, "{x},{y}: {} vs {exact}", out[y * 8 + x]);
            }
        }
    }

    #[test]
    fn huge_coefficients_clamp_instead_of_overflowing() {
        let coefs = [i32::MAX; 64];
        let mut out = [0u8; 64];
        idct(&coefs, &mut out, 8);
        let coefs = [i32::MIN; 64];
        idct(&coefs, &mut out, 8);
    }
}
