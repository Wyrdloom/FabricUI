//! The ALPH chunk: a lossy picture's alpha, raw or compressed as a lossless image's green
//! channel, and filtered by predicting each value from its neighbours.

use crate::WebpError;
use crate::vp8l::{Bits, Budget, decode_green};

/// Decodes `width` × `height` alpha values from an ALPH chunk's payload, holding no more than
/// `max_bytes` at once.
pub fn decode(data: &[u8], width: usize, height: usize, max_bytes: u64) -> Result<Vec<u8>, WebpError> {
    let (&header, body) = data.split_first().ok_or(WebpError::Truncated)?;
    let method = header & 3;
    let filter = (header >> 2) & 3;
    // Bits 4 and 5 say how the encoder pre-processed the values (0 or 1), which needs nothing
    // here, and 6 and 7 are reserved, 0: anything else is refused, as libwebp refuses it
    // (2026-12-03: taken)
    if (header >> 4) & 3 > 1 || header >> 6 != 0 {
        return Err(WebpError::Invalid("alpha header"));
    }
    let mut alpha = match method {
        0 => {
            if (width * height) as u64 > max_bytes {
                return Err(WebpError::TooLarge);
            }
            body.get(..width * height).ok_or(WebpError::Truncated)?.to_vec()
        }
        1 => decode_green(&mut Bits::new(body), width, height, &mut Budget::within(width, height, max_bytes))?,
        _ => return Err(WebpError::Invalid("alpha compression")),
    };
    unfilter(&mut alpha, width, height, filter);
    Ok(alpha)
}

/// Undoes the horizontal (1), vertical (2) or gradient (3) filter. The first value is predicted
/// from 0, the rest of the top row from the left and the rest of the left column from above.
fn unfilter(a: &mut [u8], w: usize, h: usize, filter: u8) {
    if filter == 0 {
        return;
    }
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let pred = match (x, y) {
                (0, 0) => 0,
                (_, 0) => a[i - 1],
                (0, _) => a[i - w],
                _ => match filter {
                    1 => a[i - 1],
                    2 => a[i - w],
                    _ => (a[i - 1] as i32 + a[i - w] as i32 - a[i - w - 1] as i32).clamp(0, 255) as u8,
                },
            };
            a[i] = a[i].wrapping_add(pred);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_alpha_is_copied_and_filters_undone() {
        // Raw values are charged before they're copied
        assert_eq!(decode(&[0, 1, 2, 3, 4], 2, 2, 3), Err(WebpError::TooLarge));
        let decode = |data: &[u8], w, h| decode(data, w, h, u64::MAX);
        assert_eq!(decode(&[0, 1, 2, 3, 4], 2, 2), Ok(vec![1, 2, 3, 4]));
        assert_eq!(decode(&[0, 1, 2], 2, 2), Err(WebpError::Truncated));
        // Horizontal: running sums along each row, the first of a row from above
        assert_eq!(decode(&[1 << 2, 10, 1, 2, 1], 2, 2), Ok(vec![10, 11, 12, 13]));
        // Vertical: running sums down each column, the top row from the left
        assert_eq!(decode(&[2 << 2, 10, 1, 2, 1], 2, 2), Ok(vec![10, 11, 12, 12]));
        // Gradient: left + above - above-left
        assert_eq!(decode(&[3 << 2, 10, 5, 2, 0], 2, 2), Ok(vec![10, 15, 12, 17]));
        assert_eq!(decode(&[2, 0], 1, 1), Err(WebpError::Invalid("alpha compression")));
        // Pre-processing past 1, or reserved bits set, are refused as libwebp refuses them
        assert_eq!(decode(&[1 << 4, 7], 1, 1), Ok(vec![7]), "pre-processed: levels");
        for header in [2 << 4, 3 << 4, 1 << 6, 2 << 6] {
            assert_eq!(decode(&[header, 7], 1, 1), Err(WebpError::Invalid("alpha header")), "{header:#x}");
        }
    }
}
