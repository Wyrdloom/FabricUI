//! Upsampling components stored at less than full resolution, and turning samples into RGB, both as
//! libjpeg-turbo does by default so pictures come out as they do there.

/// One component's decoded samples, at its own resolution.
pub struct Plane {
    pub data: Vec<u8>,
    /// Bytes per row: whole blocks, so wider than `width`.
    pub stride: usize,
    /// Samples across and down that are in the picture: the image's size scaled by the component's sampling
    /// factors, rounded up.
    pub width: usize,
    pub height: usize,
    /// The component's sampling factors.
    pub h: usize,
    pub v: usize,
}

impl Plane {
    fn at(&self, x: usize, y: usize) -> i32 {
        self.data[y.min(self.height - 1) * self.stride + x.min(self.width - 1)] as i32
    }
}

/// Fills `out` (the image's width) with row `y` of the plane brought up to the image's resolution, given the
/// largest sampling factors of the frame. A plane at half resolution across, down or both is upsampled with
/// libjpeg's "fancy" triangle filter, each sample weighted 3 : 1 with its nearest neighbour; other whole ratios
/// repeat samples, as libjpeg does, and ratios that aren't whole take the nearest sample.
pub fn upsample_row(p: &Plane, hmax: usize, vmax: usize, y: usize, out: &mut [u8]) {
    if !hmax.is_multiple_of(p.h) || !vmax.is_multiple_of(p.v) {
        for (x, o) in out.iter_mut().enumerate() {
            *o = p.at(x * p.h / hmax, y * p.v / vmax) as u8;
        }
        return;
    }
    let (hr, vr) = (hmax / p.h, vmax / p.v);
    // libjpeg only filters half-width planes more than 2 samples wide (jdsample.c); half height alone is filtered
    // at any width
    let fancy = p.width > 2;
    // For half resolution down: the nearest row and the next nearest, above for even rows and below for odd
    let near = y / 2;
    let far = if y.is_multiple_of(2) { near.saturating_sub(1) } else { (near + 1).min(p.height - 1) };
    match (hr, vr) {
        (1, 1) => {
            for (x, o) in out.iter_mut().enumerate() {
                *o = p.at(x, y) as u8;
            }
        }
        (2, 1) if fancy => {
            for (x, o) in out.iter_mut().enumerate() {
                let c = x / 2;
                let other = if x % 2 == 0 { c.saturating_sub(1) } else { c + 1 };
                *o = ((3 * p.at(c, y) + p.at(other, y) + 1 + (x % 2) as i32) >> 2) as u8;
            }
        }
        (1, 2) => {
            let bias = 1 + (y % 2) as i32;
            for (x, o) in out.iter_mut().enumerate() {
                *o = ((3 * p.at(x, near) + p.at(x, far) + bias) >> 2) as u8;
            }
        }
        (2, 2) if fancy => {
            let sum = |c: usize| 3 * p.at(c, near) + p.at(c, far);
            for (x, o) in out.iter_mut().enumerate() {
                let c = x / 2;
                *o = if x % 2 == 0 { (3 * sum(c) + sum(c.saturating_sub(1)) + 8) >> 4 } else { (3 * sum(c) + sum(c + 1) + 7) >> 4 } as u8;
            }
        }
        _ => {
            for (x, o) in out.iter_mut().enumerate() {
                *o = p.at(x / hr, y / vr) as u8;
            }
        }
    }
}

fn clamp(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// YCbCr to RGB with libjpeg's 16-bit fixed-point coefficients (jdcolor.c).
pub fn ycc_to_rgb(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    let (y, cb, cr) = (y as i32, cb as i32 - 128, cr as i32 - 128);
    // FIX(1.402), FIX(1.772), FIX(0.71414) and FIX(0.34414), each × 65536 and rounded
    let r = y + ((91881 * cr + 32768) >> 16);
    let g = y + ((-22554 * cb - 46802 * cr + 32768) >> 16);
    let b = y + ((116130 * cb + 32768) >> 16);
    [clamp(r), clamp(g), clamp(b)]
}

/// YCCK to CMYK as libjpeg gives it: the YCbCr part turned to RGB and inverted, and K kept.
pub fn ycck_to_cmyk(y: u8, cb: u8, cr: u8, k: u8) -> [u8; 4] {
    let [r, g, b] = ycc_to_rgb(y, cb, cr);
    [255 - r, 255 - g, 255 - b, k]
}

/// CMYK as stored by Adobe (inverted: 255 is no ink) to RGB, as Pillow does for JPEGs.
pub fn cmyk_to_rgb(c: u8, m: u8, y: u8, k: u8) -> [u8; 3] {
    // Pillow's cmyk2rgb on the inverted values: channel = nk - nk × ink / 255, where nk is 255 - K
    let nk = k as i32;
    let one = |stored: u8| {
        let ink = 255 - stored as i32;
        let t = ink * nk + 128;
        clamp(nk - (((t >> 8) + t) >> 8))
    };
    [one(c), one(m), one(y)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plane(data: &[u8], width: usize, height: usize, h: usize, v: usize) -> Plane {
        Plane { data: data.to_vec(), stride: width, width, height, h, v }
    }

    #[test]
    fn grey_stays_grey_and_primaries_come_out() {
        assert_eq!(ycc_to_rgb(100, 128, 128), [100, 100, 100]);
        // JPEG's YCbCr of pure red is about (76, 85, 255)
        let [r, g, b] = ycc_to_rgb(76, 85, 255);
        assert!(r >= 253 && g <= 2 && b <= 2, "{r} {g} {b}");
    }

    #[test]
    fn inverted_cmyk_turns_to_rgb() {
        // Stored 255 is no ink: white; stored K of 0 is full black
        assert_eq!(cmyk_to_rgb(255, 255, 255, 255), [255, 255, 255]);
        assert_eq!(cmyk_to_rgb(255, 255, 255, 0), [0, 0, 0]);
        // Full cyan only: no red
        assert_eq!(cmyk_to_rgb(0, 255, 255, 255), [0, 255, 255]);
        assert_eq!(ycck_to_cmyk(255, 128, 128, 9), [0, 0, 0, 9]);
    }

    #[test]
    fn half_height_planes_are_filtered_however_narrow() {
        // One sample wide, two down: each row is 3/4 its nearest sample and 1/4 the next nearest, as djpeg gives
        let p = plane(&[0, 80], 1, 2, 1, 1);
        let rows: Vec<u8> = (0..4)
            .map(|y| {
                let mut out = [0u8; 1];
                upsample_row(&p, 1, 2, y, &mut out);
                out[0]
            })
            .collect();
        assert_eq!(rows, [0, 20, 60, 80]);
        // Half-width planes this narrow are still only repeated
        let p = plane(&[0, 80], 2, 1, 1, 1);
        let mut out = [0u8; 4];
        upsample_row(&p, 2, 1, 0, &mut out);
        assert_eq!(out, [0, 0, 80, 80]);
    }

    #[test]
    fn half_width_planes_are_filtered_3_to_1() {
        let p = plane(&[0, 40, 80, 120], 4, 1, 1, 1);
        let mut out = [0u8; 8];
        upsample_row(&p, 2, 1, 0, &mut out);
        // The ends repeat, and each sample between is 3/4 its own and 1/4 its neighbour's
        assert_eq!(out, [0, 10, 30, 50, 70, 90, 110, 120]);
    }

    #[test]
    fn half_height_planes_lean_on_the_row_above_or_below() {
        let p = plane(&[0, 0, 0, 80, 80, 80], 3, 2, 1, 1);
        let rows: Vec<u8> = (0..4)
            .map(|y| {
                let mut out = [0u8; 3];
                upsample_row(&p, 1, 2, y, &mut out);
                out[0]
            })
            .collect();
        assert_eq!(rows, vec![0, 20, 60, 80]);
    }

    #[test]
    fn quarter_planes_mix_both_ways_and_narrow_ones_repeat() {
        let p = plane(&[0, 64, 128, 64, 128, 192], 3, 2, 1, 1);
        let mut out = [0u8; 6];
        upsample_row(&p, 2, 2, 1, &mut out);
        // Row 1: 3/4 of row 0 and 1/4 of row 1 down, then the same across
        assert_eq!(out, [16, 32, 64, 96, 128, 144]);
        // Two samples wide: libjpeg repeats rather than filters
        let narrow = plane(&[10, 20], 2, 1, 1, 1);
        let mut out = [0u8; 4];
        upsample_row(&narrow, 2, 1, 0, &mut out);
        assert_eq!(out, [10, 10, 20, 20]);
        // A third of the width repeats each sample three times
        let third = plane(&[1, 2, 3], 3, 1, 1, 1);
        let mut out = [0u8; 7];
        upsample_row(&third, 3, 1, 0, &mut out);
        assert_eq!(out, [1, 1, 1, 2, 2, 2, 3]);
    }
}
