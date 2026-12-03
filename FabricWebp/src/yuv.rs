//! Y'CbCr to RGB, the way libwebp does it by default: chroma upsampled with its "fancy"
//! filter (each pixel weighs the four nearest chroma samples 9:3:3:1) and converted with its
//! 14-bit fixed-point formulas, so pictures match what libwebp and the tools built on it show.

use crate::vp8::Yuv;

fn mult_hi(v: i32, coeff: i32) -> i32 {
    (v * coeff) >> 8
}

fn clip8(v: i32) -> u8 {
    if v & !16383 == 0 {
        (v >> 6) as u8
    } else if v < 0 {
        0
    } else {
        255
    }
}

/// One pixel's RGB from its Y, U and V.
pub fn rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let (y, u, v) = (y as i32, u as i32, v as i32);
    [
        clip8(mult_hi(y, 19077) + mult_hi(v, 26149) - 14234),
        clip8(mult_hi(y, 19077) - mult_hi(u, 6419) - mult_hi(v, 13320) + 8708),
        clip8(mult_hi(y, 19077) + mult_hi(u, 33050) - 17685),
    ]
}

/// Upsamples one row of chroma to `len` pixels: `near` is the chroma row nearest the pixel row
/// and `far` the next nearest (weighted 3 to 1), horizontally the same.
fn upsample_row(near: &[u8], far: &[u8], len: usize, out: &mut [u8]) {
    let (n, f) = (|i: usize| near[i] as u32, |i: usize| far[i] as u32);
    out[0] = ((3 * n(0) + f(0) + 2) >> 2) as u8;
    for x in 1..=(len - 1) / 2 {
        let avg = n(x - 1) + n(x) + f(x - 1) + f(x) + 8;
        let diag1 = (avg + 2 * (n(x) + f(x - 1))) >> 3;
        let diag2 = (avg + 2 * (n(x - 1) + f(x))) >> 3;
        out[2 * x - 1] = ((diag1 + n(x - 1)) >> 1) as u8;
        out[2 * x] = ((diag2 + n(x)) >> 1) as u8;
    }
    if len.is_multiple_of(2) {
        let last = (len - 1) / 2;
        out[len - 1] = ((3 * n(last) + f(last) + 2) >> 2) as u8;
    }
}

/// The frame as RGBA, opaque.
pub fn to_rgba(f: &Yuv) -> Vec<u8> {
    let (w, h) = (f.width, f.height);
    let uv_rows = h.div_ceil(2);
    let mut out = vec![255u8; w * h * 4];
    let (mut u_row, mut v_row) = (vec![0u8; w], vec![0u8; w]);
    for y in 0..h {
        // Rows 2k + 1 and 2k + 2 lie between chroma rows k and k + 1
        let near = y >> 1;
        let far = if y & 1 == 1 { (near + 1).min(uv_rows - 1) } else { near.saturating_sub(1) };
        let (n, fa) = (near * f.uv_stride, far * f.uv_stride);
        upsample_row(&f.u[n..], &f.u[fa..], w, &mut u_row);
        upsample_row(&f.v[n..], &f.v[fa..], w, &mut v_row);
        let luma = &f.y[y * f.y_stride..];
        for x in 0..w {
            let [r, g, b] = rgb(luma[x], u_row[x], v_row[x]);
            out[(y * w + x) * 4..][..3].copy_from_slice(&[r, g, b]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greys_and_primaries_convert() {
        // Video-range black, white and grey
        assert_eq!(rgb(16, 128, 128), [0, 0, 0]);
        assert_eq!(rgb(235, 128, 128), [255, 255, 255]);
        let [r, g, b] = rgb(126, 128, 128);
        assert!(r == g && g == b && (127..=129).contains(&r));
        // Pure red is high V
        let [r, g, b] = rgb(82, 90, 240);
        assert!(r > 240 && g < 10 && b < 10, "{r} {g} {b}");
    }

    #[test]
    fn upsampling_flat_chroma_stays_flat_and_steps_are_smoothed() {
        let mut out = [0u8; 7];
        upsample_row(&[50; 4], &[50; 4], 7, &mut out);
        assert_eq!(out, [50; 7]);
        let mut step = [0u8; 4];
        upsample_row(&[0, 100], &[0, 100], 4, &mut step);
        assert_eq!(step, [0, 25, 75, 100]);
    }

    #[test]
    fn a_frame_converts_to_opaque_rgba() {
        let f = Yuv { width: 3, height: 3, y: vec![235; 16 * 16], u: vec![128; 64], v: vec![128; 64], y_stride: 16, uv_stride: 8 };
        assert_eq!(to_rgba(&f), vec![255; 36]);
    }
}
