//! libjpeg-turbo's block smoothing (jdcoefct.c, `smoothing_ok` and `decompress_smooth_data`, as in 3.2), which it
//! does by default for a progressive JPEG whose first nine AC coefficients aren't all known to the last bit, such as
//! one cut short: the coefficients still zero that aren't known exactly are estimated from the DC values of the
//! block and its 24 neighbours, and when no AC coefficient has been read at all, the DC value is smoothed too. It
//! goes through each block once, looking at no more than its neighbours' DC values, and needs no memory but a block.

use crate::idct;

/// How many coefficients (in zigzag order, the DC value first) the progression is followed for: libjpeg's
/// `SAVED_COEFS`.
pub const SAVED: usize = 10;

/// The places in a block (row by row) of the AC coefficients 1 to 9 of zigzag order, which smoothing estimates.
const Q01: usize = 1;
const Q10: usize = 8;
const Q20: usize = 16;
const Q11: usize = 9;
const Q02: usize = 2;
const Q03: usize = 3;
const Q12: usize = 10;
const Q21: usize = 17;
const Q30: usize = 24;

/// Where each component stands in the progression: for each of coefficients 0 to 9 (zigzag order), the bit the
/// scans have read it down to, 0 once it's known exactly, -1 before any scan of it (libjpeg's `coef_bits`); and
/// the same as it was before the component's latest scan began, which libjpeg takes for the block rows after the
/// data ran out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub now: [i8; SAVED],
    pub before: [i8; SAVED],
}

impl Default for Progress {
    fn default() -> Self {
        Progress { now: [-1; SAVED], before: [0; SAVED] }
    }
}

impl Progress {
    /// A scan of coefficients `ss..=se` to bit `al` begins, the `number`th scan of the file (from 1), as libjpeg's
    /// `start_pass_phuff_decoder` notes it.
    pub fn start_scan(&mut self, number: usize, ss: usize, se: usize, al: u32) {
        for k in ss.min(1)..SAVED {
            self.before[k] = if number > 1 { self.now[k] } else { 0 };
        }
        if ss < SAVED {
            self.now[ss..=se.min(SAVED - 1)].fill(al as i8);
        }
    }

    /// As smoothing takes it once `scans` scans have begun (libjpeg's `coef_bits_latch`): with only one, nothing
    /// is known of the AC coefficients before it.
    pub fn latched(mut self, scans: usize) -> Progress {
        if scans <= 1 {
            self.before[1..].fill(-1);
        }
        self
    }
}

/// A component's coefficients as the scans left them, with what smoothing needs to know about it.
pub struct Coefficients<'a> {
    /// 64 a block, row by row of blocks, not dequantized.
    pub coefs: &'a [i16],
    pub quant: &'a [u16; 64],
    /// Blocks across in `coefs`, filling whole MCUs.
    pub blocks_w: usize,
    /// Blocks across and down holding some of the picture (libjpeg's `width_in_blocks` and `height_in_blocks`).
    pub used_w: usize,
    pub used_h: usize,
    /// Its vertical sampling factor: block rows in an MCU row (an iMCU row).
    pub v: usize,
    pub progress: Progress,
}

/// Whether libjpeg would smooth a progressive picture whose components are these (`smoothing_ok`): each has had its
/// DC value read in part at least, has no 0 among the quantization values smoothing divides by, and some of their
/// first nine AC coefficients aren't known exactly.
pub fn wanted<'a>(components: impl IntoIterator<Item = (Option<&'a [u16; 64]>, &'a Progress)>) -> bool {
    let mut useful = false;
    for (quant, progress) in components {
        let Some(q) = quant else { return false };
        if [0, Q01, Q10, Q20, Q11, Q02, Q03, Q12, Q21, Q30].iter().any(|&p| q[p] == 0) || progress.now[0] < 0 {
            return false;
        }
        useful |= progress.now[1..].iter().any(|&bits| bits != 0);
    }
    useful
}

/// One estimated coefficient: `num` over 256 times its quantization value `q`, rounded, and kept under the bit
/// `al` it's known down to, when it's known to some bit.
fn estimate(num: i64, q: i64, al: i8) -> i16 {
    let mut pred = ((q << 7) + num.abs()) / (q << 8);
    if al > 0 && pred >= 1 << al {
        pred = (1 << al) - 1;
    }
    // Coefficients are 16 bits in libjpeg, wrapping as they do there
    (if num < 0 { -pred } else { pred }) as i16
}

/// Turns component `c`'s blocks that hold some of the picture into samples in `plane` (`stride` samples a row),
/// smoothing them as libjpeg does. The picture is `imcu_rows` MCU rows high; `last_good` is the last MCU row any
/// scan read before its data ran out (libjpeg's `last_good_iMCU_row`), after which a block takes its component's
/// progress as it was before its latest scan.
pub fn idct_smoothed(c: &Coefficients, imcu_rows: usize, last_good: usize, plane: &mut [u8], stride: usize) {
    let dc = |row: usize, col: usize| c.coefs[(row * c.blocks_w + col) * 64] as i64;
    let q = |at: usize| c.quant[at] as i64;
    let (q00, q01, q10, q20, q11, q02) = (q(0), q(Q01), q(Q10), q(Q20), q(Q11), q(Q02));
    let (q03, q12, q21, q30) = (q(Q03), q(Q12), q(Q21), q(Q30));
    let last_col = c.used_w - 1;
    for imcu in 0..imcu_rows {
        // The last MCU row has only the block rows holding some of the picture
        let block_rows = if imcu + 1 < imcu_rows {
            c.v
        } else {
            match c.used_h % c.v {
                0 => c.v,
                n => n,
            }
        };
        let bits = if imcu > last_good { &c.progress.before } else { &c.progress.now };
        // The DC value is smoothed only when no AC coefficient has been read
        let change_dc = bits[1..].iter().all(|&b| b == -1);
        // As libjpeg counts them, in rows of `block_rows`, so in the last MCU row of a component with fewer rows
        // there than in the others, a row's place and the number of rows are both counted short
        let image_block_rows = block_rows * imcu_rows;
        for block_row in 0..block_rows {
            let row = imcu * c.v + block_row;
            let image_block_row = imcu * block_rows + block_row;
            let prev = if image_block_row > 0 { row - 1 } else { row };
            let prev_prev = if image_block_row > 1 { row - 2 } else { prev };
            let next = if image_block_row + 1 < image_block_rows { row + 1 } else { row };
            let next_next = if image_block_row + 2 < image_block_rows { row + 2 } else { next };
            let rows = [prev_prev, prev, row, next, next_next];
            // The DC values of the 5 × 5 blocks around this one, the middle column this block's; at the
            // picture's edges, the nearest block's stand in
            let mut around = [[0i64; 5]; 5];
            for (values, &r) in around.iter_mut().zip(&rows) {
                *values = [dc(r, 0); 5];
            }
            for col in 0..c.used_w {
                if col == 0 && col < last_col {
                    for (values, &r) in around.iter_mut().zip(&rows) {
                        values[3] = dc(r, 1);
                        values[4] = dc(r, 1);
                    }
                }
                if col + 1 < last_col {
                    for (values, &r) in around.iter_mut().zip(&rows) {
                        values[4] = dc(r, col + 2);
                    }
                }
                let at = (row * c.blocks_w + col) * 64;
                let mut block: [i16; 64] = c.coefs[at..at + 64].try_into().unwrap();
                smooth_block(&mut block, &around, bits, change_dc, [q00, q01, q10, q20, q11, q02, q03, q12, q21, q30]);
                let coefs: [i32; 64] = std::array::from_fn(|i| block[i] as i32 * c.quant[i] as i32);
                idct::idct(&coefs, &mut plane[row * 8 * stride + col * 8..], stride);
                for values in &mut around {
                    values.copy_within(1.., 0);
                }
            }
        }
    }
}

/// Estimates a block's coefficients from the DC values `around` it (libjpeg's DC01 to DC25, row by row) with the
/// quantization values `q` of coefficients 0 to 9 (zigzag order).
fn smooth_block(block: &mut [i16; 64], around: &[[i64; 5]; 5], bits: &[i8; SAVED], change_dc: bool, q: [i64; 10]) {
    // libjpeg's DC01 to DC25
    let d = |n: usize| around[(n - 1) / 5][(n - 1) % 5];
    let [q00, q01, q10, q20, q11, q02, q03, q12, q21, q30] = q;
    // A coefficient is estimated only while it's still 0 and not known exactly
    let mut put = |place: usize, al: i8, q: i64, sum: i64| {
        if al != 0 && block[place] == 0 {
            block[place] = estimate(q00 * sum, q, al);
        }
    };
    let sum = if change_dc {
        -d(1) - d(2) + d(4) + d(5) - 3 * d(6) + 13 * d(7) - 13 * d(9) + 3 * d(10) - 3 * d(11) + 38 * d(12) - 38 * d(14) + 3 * d(15) - 3 * d(16)
            + 13 * d(17)
            - 13 * d(19)
            + 3 * d(20)
            - d(21)
            - d(22)
            + d(24)
            + d(25)
    } else {
        -7 * d(11) + 50 * d(12) - 50 * d(14) + 7 * d(15)
    };
    put(Q01, bits[1], q01, sum);
    let sum = if change_dc {
        -d(1) - 3 * d(2) - 3 * d(3) - 3 * d(4) - d(5) - d(6) + 13 * d(7) + 38 * d(8) + 13 * d(9) - d(10) + d(16) - 13 * d(17) - 38 * d(18) - 13 * d(19)
            + d(20)
            + d(21)
            + 3 * d(22)
            + 3 * d(23)
            + 3 * d(24)
            + d(25)
    } else {
        -7 * d(3) + 50 * d(8) - 50 * d(18) + 7 * d(23)
    };
    put(Q10, bits[2], q10, sum);
    let sum = if change_dc {
        d(3) + 2 * d(7) + 7 * d(8) + 2 * d(9) - 5 * d(12) - 14 * d(13) - 5 * d(14) + 2 * d(17) + 7 * d(18) + 2 * d(19) + d(23)
    } else {
        -d(3) + 13 * d(8) - 24 * d(13) + 13 * d(18) - d(23)
    };
    put(Q20, bits[3], q20, sum);
    let sum = if change_dc {
        -d(1) + d(5) + 9 * d(7) - 9 * d(9) - 9 * d(17) + 9 * d(19) + d(21) - d(25)
    } else {
        d(10) + d(16) - 10 * d(17) + 10 * d(19) - d(2) - d(20) + d(22) - d(24) + d(4) - d(6) + 10 * d(7) - 10 * d(9)
    };
    put(Q11, bits[4], q11, sum);
    let sum = if change_dc {
        2 * d(7) - 5 * d(8) + 2 * d(9) + d(11) + 7 * d(12) - 14 * d(13) + 7 * d(14) + d(15) + 2 * d(17) - 5 * d(18) + 2 * d(19)
    } else {
        -d(11) + 13 * d(12) - 24 * d(13) + 13 * d(14) - d(15)
    };
    put(Q02, bits[5], q02, sum);
    if change_dc {
        put(Q03, bits[6], q03, d(7) - d(9) + 2 * d(12) - 2 * d(14) + d(17) - d(19));
        put(Q12, bits[7], q12, d(7) - 3 * d(8) + d(9) - d(17) + 3 * d(18) - d(19));
        put(Q21, bits[8], q21, d(7) - d(9) - 3 * d(12) + 3 * d(14) + d(17) - d(19));
        put(Q30, bits[9], q30, d(7) + 2 * d(8) + d(9) - d(17) - 2 * d(18) - d(19));
        // The DC value itself, which is always known in part here, with nothing to keep it under
        let sum = -2 * d(1) - 6 * d(2) - 8 * d(3) - 6 * d(4) - 2 * d(5) - 6 * d(6) + 6 * d(7) + 42 * d(8) + 6 * d(9) - 6 * d(10) - 8 * d(11)
            + 42 * d(12)
            + 152 * d(13)
            + 42 * d(14)
            - 8 * d(15)
            - 6 * d(16)
            + 6 * d(17)
            + 42 * d(18)
            + 6 * d(19)
            - 6 * d(20)
            - 2 * d(21)
            - 6 * d(22)
            - 8 * d(23)
            - 6 * d(24)
            - 2 * d(25);
        block[0] = estimate(q00 * sum, q00, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_follows_libjpegs_coef_bits() {
        let mut p = Progress::default();
        // Scan 1: every DC value to bit 1. Before it, nothing is noted as known (libjpeg notes 0)
        p.start_scan(1, 0, 0, 1);
        assert_eq!(p.now, [1, -1, -1, -1, -1, -1, -1, -1, -1, -1]);
        assert_eq!(p.before, [0; SAVED]);
        // Scan 2: AC 1 to 5 to bit 2
        p.start_scan(2, 1, 5, 2);
        assert_eq!(p.now, [1, 2, 2, 2, 2, 2, -1, -1, -1, -1]);
        assert_eq!(p.before, [0, -1, -1, -1, -1, -1, -1, -1, -1, -1]);
        // Scan 5: AC 6 to 63 to bit 2
        p.start_scan(5, 6, 63, 2);
        assert_eq!(p.now, [1, 2, 2, 2, 2, 2, 2, 2, 2, 2]);
        assert_eq!(p.before[1..], [2, 2, 2, 2, 2, -1, -1, -1, -1]);
        assert_eq!(p.latched(5), p);
        // After one scan, smoothing takes nothing as known before it, where scan 1 noted 0
        let mut first = Progress::default();
        first.start_scan(1, 0, 0, 1);
        assert_eq!(first.latched(1).before[1..], [-1; SAVED - 1]);
    }

    #[test]
    fn smoothing_is_wanted_only_as_libjpeg_wants_it() {
        let q = [1u16; 64];
        let mut dc_only = Progress::default();
        dc_only.start_scan(1, 0, 0, 0);
        let mut exact = dc_only;
        exact.start_scan(2, 1, 63, 0);
        assert!(wanted([(Some(&q), &dc_only)]));
        assert!(!wanted([(Some(&q), &exact)]));
        // One component with AC coefficients not known exactly is enough
        assert!(wanted([(Some(&q), &exact), (Some(&q), &dc_only)]));
        // Every component needs its DC value and a quantization table
        assert!(!wanted([(Some(&q), &dc_only), (Some(&q), &Progress::default())]));
        assert!(!wanted([(None, &dc_only)]));
        // and none of the values smoothing divides by may be 0
        let mut zero = q;
        zero[Q30] = 0;
        assert!(!wanted([(Some(&zero), &dc_only)]));
        zero = q;
        zero[4] = 0;
        assert!(wanted([(Some(&zero), &dc_only)]));
    }

    #[test]
    fn every_shape_of_component_stays_within_its_blocks() {
        // Neighbours are found as libjpeg finds them, which in the last MCU row of a component with fewer block
        // rows there counts rows short; whatever the shape, every block looked at is one of the component's
        let quant = [1u16; 64];
        for v in 1..=4 {
            for imcu_rows in 1..=4 {
                for used_h in (imcu_rows - 1) * v + 1..=imcu_rows * v {
                    for (used_w, blocks_w) in [(1, 1), (1, 4), (2, 2), (3, 4), (5, 8)] {
                        let blocks = blocks_w * imcu_rows * v;
                        let coefs: Vec<i16> = (0..blocks * 64).map(|i| (i % 64 * 7 + i / 64 * 13) as i16 - 200).collect();
                        let mut progress = Progress::default();
                        progress.start_scan(1, 0, 0, 0);
                        for last_good in 0..imcu_rows {
                            let c = Coefficients { coefs: &coefs, quant: &quant, blocks_w, used_w, used_h, v, progress };
                            let mut plane = vec![0u8; blocks * 64];
                            idct_smoothed(&c, imcu_rows, last_good, &mut plane, blocks_w * 8);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn estimates_round_and_stay_under_the_bit_still_unknown() {
        // 1000 / 256 rounds to 4; known down to bit 2, it stays under 4
        assert_eq!(estimate(1000, 1, -1), 4);
        assert_eq!(estimate(-1000, 1, -1), -4);
        assert_eq!(estimate(1000, 1, 2), 3);
        assert_eq!(estimate(-1000, 1, 2), -3);
        // Halves round away from 0
        assert_eq!(estimate(128, 1, -1), 1);
        assert_eq!(estimate(-128, 1, -1), -1);
        assert_eq!(estimate(127, 1, -1), 0);
    }

    #[test]
    fn only_coefficients_still_zero_and_not_known_exactly_are_estimated() {
        // A step in DC values from left to right: AC01 (across) is estimated, AC10 (down) is 0 by symmetry
        let around = [[0, 0, 0, 100, 100]; 5];
        let mut bits = [-1i8; SAVED];
        bits[0] = 0;
        let q = [1i64; 10];
        let mut block = [0i16; 64];
        smooth_block(&mut block, &around, &bits, false, q);
        // -50 * 100 + 7 * 100 = -4300, over 256: -17
        assert_eq!(block[Q01], -17);
        assert_eq!(block[Q10], 0);
        // Known exactly, or already read, it's left
        bits[1] = 0;
        let mut block = [0i16; 64];
        smooth_block(&mut block, &around, &bits, false, q);
        assert_eq!(block[Q01], 0);
        bits[1] = 1;
        let mut block = [0i16; 64];
        block[Q01] = 5;
        smooth_block(&mut block, &around, &bits, false, q);
        assert_eq!(block[Q01], 5);
        // The DC value is changed only when no AC coefficient has been read
        let mut block = [0i16; 64];
        smooth_block(&mut block, &[[256; 5]; 5], &[0, 0, -1, -1, -1, -1, -1, -1, -1, -1], false, q);
        assert_eq!(block[0], 0);
        smooth_block(&mut block, &[[256; 5]; 5], &[0, -1, -1, -1, -1, -1, -1, -1, -1, -1], true, q);
        // The DC kernel's weights add up to 256, so an even field keeps its value
        assert_eq!(block[0], 256);
    }
}
