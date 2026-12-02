//! Colour glyphs (with the `color` feature): PNG images in `CBDT`/`CBLC` (Noto Color Emoji) or
//! `sbix` (Apple Color Emoji), and layers of outlines in `COLR`/`CPAL` (Segoe UI Emoji).

use crate::Font;
use crate::raster::rasterize;
use crate::reader::{i16_at, u16_at, u32_at};

use crate::raster::MAX_PIXELS;
/// The most layers a COLR glyph is drawn from.
const MAX_LAYERS: usize = 256;

/// A colour glyph's image: `width × height` RGBA pixels (not premultiplied), placed as a
/// `Mask` is: its top-left pixel `left` right of the pen and `top` above the baseline.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColorImage {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Font {
    /// Glyph `glyph` in colour, drawn `ppem` pixels to the em, if the font has it in colour.
    pub fn color_glyph(&self, glyph: u16, ppem: f32, x_shift: f32) -> Option<ColorImage> {
        if let Some(image) = self.bitmap_glyph(glyph, ppem) {
            return Some(image);
        }
        self.layered_glyph(glyph, ppem, x_shift)
    }

    /// Whether glyph `glyph` is drawn in colour.
    pub fn has_color_glyph(&self, glyph: u16) -> bool {
        self.cbdt_location(glyph, 0.0).is_some() || self.sbix_png(glyph, 0.0).is_some() || self.colr_layers(glyph).is_some()
    }

    fn bitmap_glyph(&self, glyph: u16, ppem: f32) -> Option<ColorImage> {
        if let Some((png, strike, bearing)) = self.cbdt_location(glyph, ppem) {
            let image = fabric_png::decode(png, 4096).ok()?;
            return scale_image(&image, ppem / strike, bearing);
        }
        let (png, strike, (x, y)) = self.sbix_png(glyph, ppem)?;
        let image = fabric_png::decode(png, 4096).ok()?;
        // sbix places the image's bottom-left corner at the offsets from the origin
        scale_image(&image, ppem / strike, (x as f32, y as f32 + image.height as f32))
    }

    /// A CBDT glyph's PNG, its strike's size, and its bearings (left, top) at that size.
    fn cbdt_location(&self, glyph: u16, ppem: f32) -> Option<(&[u8], f32, (f32, f32))> {
        let cblc = self.table(*b"CBLC")?;
        let cbdt = self.table(*b"CBDT")?;
        let sizes = u32_at(cblc, 4)? as usize;
        // The strike nearest at or above the size asked for, else the largest
        let mut best: Option<(usize, u8)> = None;
        for i in 0..sizes {
            let at = 8 + i * 48;
            let (start, end) = (u16_at(cblc, at + 40)?, u16_at(cblc, at + 42)?);
            if glyph < start || glyph > end {
                continue;
            }
            let size = *cblc.get(at + 44)?;
            let better = match best {
                None => true,
                Some((_, b)) => {
                    let (s, b) = (size as f32, b as f32);
                    if b >= ppem { s >= ppem && s < b } else { s > b }
                }
            };
            if better {
                best = Some((at, size));
            }
        }
        let (at, ppem_strike) = best?;
        let array = u32_at(cblc, at)? as usize;
        let count = u32_at(cblc, at + 8)? as usize;
        for k in 0..count {
            let e = array + k * 8;
            let (first, last) = (u16_at(cblc, e)?, u16_at(cblc, e + 2)?);
            if glyph < first || glyph > last {
                continue;
            }
            let sub = array + u32_at(cblc, e + 4)? as usize;
            let (index_format, image_format) = (u16_at(cblc, sub)?, u16_at(cblc, sub + 2)?);
            let image_data = u32_at(cblc, sub + 4)? as usize;
            let g = (glyph - first) as usize;
            // Where the glyph's data is in CBDT, and the big metrics some formats share
            let (offset, shared) = index_entry(cblc, sub, index_format, g, glyph)?;
            let data = image_data.checked_add(offset)?;
            let bearing = |m: usize, src: &[u8]| -> Option<(f32, f32)> { Some((*src.get(m + 2)? as i8 as f32, *src.get(m + 3)? as i8 as f32)) };
            return match image_format {
                17 => {
                    // Small metrics (5 bytes), then the PNG's length and the PNG
                    let len = u32_at(cbdt, data + 5)? as usize;
                    Some((cbdt.get(data + 9..data + 9 + len)?, ppem_strike as f32, bearing(data, cbdt)?))
                }
                18 => {
                    let len = u32_at(cbdt, data + 8)? as usize;
                    Some((cbdt.get(data + 12..data + 12 + len)?, ppem_strike as f32, bearing(data, cbdt)?))
                }
                19 => {
                    let len = u32_at(cbdt, data)? as usize;
                    let m = shared?;
                    Some((cbdt.get(data + 4..data + 4 + len)?, ppem_strike as f32, bearing(m, cblc)?))
                }
                _ => None,
            };
        }
        None
    }

    /// An sbix glyph's PNG, its strike's size, and the image's offset from the origin.
    fn sbix_png(&self, glyph: u16, ppem: f32) -> Option<(&[u8], f32, (i16, i16))> {
        let sbix = self.table(*b"sbix")?;
        let strikes = u32_at(sbix, 4)? as usize;
        let mut best: Option<(usize, u16)> = None;
        for i in 0..strikes {
            let at = u32_at(sbix, 8 + i * 4)? as usize;
            let size = u16_at(sbix, at)?;
            let better = match best {
                None => true,
                Some((_, b)) => {
                    let (s, b) = (size as f32, b as f32);
                    if b >= ppem { s >= ppem && s < b } else { s > b }
                }
            };
            if better {
                best = Some((at, size));
            }
        }
        let (strike, size) = best?;
        let g = glyph as usize;
        let (a, b) = (u32_at(sbix, strike + 4 + g * 4)? as usize, u32_at(sbix, strike + 8 + g * 4)? as usize);
        if b <= a + 8 {
            return None;
        }
        let data = sbix.get(strike + a..strike + b)?;
        if data.get(4..8)? != b"png " {
            return None;
        }
        Some((&data[8..], size as f32, (i16_at(data, 0)?, i16_at(data, 2)?)))
    }

    fn colr_layers(&self, glyph: u16) -> Option<(usize, usize)> {
        let colr = self.table(*b"COLR")?;
        let count = u16_at(colr, 2)? as usize;
        let base = u32_at(colr, 4)? as usize;
        let (mut lo, mut hi) = (0, count);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let g = u16_at(colr, base + mid * 6)?;
            match g.cmp(&glyph) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let first = u16_at(colr, base + mid * 6 + 2)? as usize;
                    let n = u16_at(colr, base + mid * 6 + 4)? as usize;
                    return (n > 0).then_some((first, n));
                }
            }
        }
        None
    }

    /// A COLR glyph: its layers' outlines filled in their palette colours, bottom first.
    fn layered_glyph(&self, glyph: u16, ppem: f32, x_shift: f32) -> Option<ColorImage> {
        let (first, n) = self.colr_layers(glyph)?;
        if n > MAX_LAYERS || !ppem.is_finite() || ppem <= 0.0 {
            return None;
        }
        let colr = self.table(*b"COLR")?;
        let cpal = self.table(*b"CPAL")?;
        let layers = u32_at(colr, 8)? as usize;
        let colors = u32_at(cpal, 8)? as usize;
        let palette0 = u16_at(cpal, 12)? as usize;
        let scale = ppem / self.units_per_em() as f32;
        let layer = |k: usize| -> Option<(u16, [u8; 4])> {
            let (g, index) = (u16_at(colr, layers + k * 4)?, u16_at(colr, layers + k * 4 + 2)?);
            let color = if index == 0xffff {
                [0, 0, 0, 255]
            } else {
                let c = colors + (palette0 + index as usize) * 4;
                let b = cpal.get(c..c + 4)?;
                [b[2], b[1], b[0], b[3]]
            };
            Some((g, color))
        };
        // First the bounds of every layer, from its outline alone, so the whole glyph is checked
        // against the limit before any layer is drawn
        let mut bounds: Option<(i64, i64, i64, i64)> = None;
        for k in first..first + n {
            let (g, _) = layer(k)?;
            let Some((l, t, w, h)) = self.outline(g).and_then(|o| crate::raster::mask_bounds(&o, scale, x_shift)) else { continue };
            let (l, t) = (l as i64, t as i64);
            let (r, b) = (l + w as i64, t - h as i64);
            bounds = Some(match bounds {
                Some((bl, bt, br, bb)) => (bl.min(l), bt.max(t), br.max(r), bb.min(b)),
                None => (l, t, r, b),
            });
        }
        let (left, top, right, bottom) = bounds?;
        let (w, h) = (u32::try_from(right - left).ok()?, u32::try_from(top - bottom).ok()?);
        if w as u64 * h as u64 > MAX_PIXELS {
            return None;
        }
        let (left, top) = (left as i32, top as i32);
        let mut acc = vec![[0f32; 4]; w as usize * h as usize];
        // Then each layer drawn and laid on the others, one at a time
        for k in first..first + n {
            let (g, color) = layer(k)?;
            let Some(m) = self.outline(g).map(|o| rasterize(&o, scale, x_shift)) else { continue };
            if m.width == 0 || m.height == 0 {
                continue;
            }
            for y in 0..m.height {
                for x in 0..m.width {
                    let cov = m.data[(y * m.width + x) as usize] as f32 / 255.0 * color[3] as f32 / 255.0;
                    if cov <= 0.0 {
                        continue;
                    }
                    let (px, py) = ((m.left - left) as u32 + x, (top - m.top) as u32 + y);
                    let Some(d) = acc.get_mut((py * w + px) as usize) else { continue };
                    // Premultiplied "over"
                    for (i, ch) in d.iter_mut().enumerate().take(3) {
                        *ch = color[i] as f32 / 255.0 * cov + *ch * (1.0 - cov);
                    }
                    d[3] = cov + d[3] * (1.0 - cov);
                }
            }
        }
        let rgba = acc
            .iter()
            .flat_map(|p| {
                let a = p[3];
                let un = |v: f32| if a > 0.0 { (v / a * 255.0 + 0.5).min(255.0) as u8 } else { 0 };
                [un(p[0]), un(p[1]), un(p[2]), (a * 255.0 + 0.5) as u8]
            })
            .collect();
        Some(ColorImage { left, top, width: w, height: h, rgba })
    }
}

/// Where glyph `glyph` (the `g`th of its index subtable at `sub`) is in CBDT, from the subtable's
/// start, and the big metrics some formats share. None when the font's table is cut short.
fn index_entry(cblc: &[u8], sub: usize, index_format: u16, g: usize, glyph: u16) -> Option<(usize, Option<usize>)> {
    Some(match index_format {
        1 => (u32_at(cblc, sub + 8 + g * 4)? as usize, None),
        3 => (u16_at(cblc, sub + 8 + g * 2)? as usize, None),
        2 => {
            let size = u32_at(cblc, sub + 8)? as usize;
            (g.checked_mul(size)?, Some(sub + 12))
        }
        4 => {
            let n = u32_at(cblc, sub + 8)? as usize;
            // The whole record array must be in the table, or the font is cut short
            if sub + 12 + n.checked_mul(4)? > cblc.len() {
                return None;
            }
            let found = (0..n).find(|&i| u16_at(cblc, sub + 12 + i * 4) == Some(glyph))?;
            (u16_at(cblc, sub + 14 + found * 4)? as usize, None)
        }
        5 => {
            let size = u32_at(cblc, sub + 8)? as usize;
            let n = u32_at(cblc, sub + 20)? as usize;
            if sub + 24 + n.checked_mul(2)? > cblc.len() {
                return None;
            }
            let found = (0..n).find(|&i| u16_at(cblc, sub + 24 + i * 2) == Some(glyph))?;
            (found.checked_mul(size)?, Some(sub + 12))
        }
        _ => return None,
    })
}

/// An image from a strike, scaled by `factor` (averaging the source pixels each one covers),
/// placed by its bearings at the strike's size. None for a size that isn't one, or that would
/// pass `MAX_PIXELS`.
fn scale_image(image: &fabric_png::Image, factor: f32, bearing: (f32, f32)) -> Option<ColorImage> {
    if !factor.is_finite() || factor <= 0.0 {
        return None;
    }
    let (fw, fh) = ((image.width as f32 * factor).round().max(1.0), (image.height as f32 * factor).round().max(1.0));
    if fw as f64 * fh as f64 > MAX_PIXELS as f64 {
        return None;
    }
    let (w, h) = (fw as u32, fh as u32);
    let mut rgba = vec![0u8; w as usize * h as usize * 4];
    let (sw, sh) = (image.width as f32 / w as f32, image.height as f32 / h as f32);
    for y in 0..h {
        for x in 0..w {
            // Average the source pixels this one covers (a box filter), premultiplied
            let (x0, x1) = (x as f32 * sw, (x + 1) as f32 * sw);
            let (y0, y1) = (y as f32 * sh, (y + 1) as f32 * sh);
            let mut sum = [0f32; 4];
            let mut weight = 0.0;
            let mut sy = y0.floor() as u32;
            while (sy as f32) < y1 && sy < image.height {
                let wy = (y1.min(sy as f32 + 1.0) - y0.max(sy as f32)).max(0.0);
                let mut sx = x0.floor() as u32;
                while (sx as f32) < x1 && sx < image.width {
                    let wx = (x1.min(sx as f32 + 1.0) - x0.max(sx as f32)).max(0.0);
                    let i = ((sy * image.width + sx) * 4) as usize;
                    let a = image.rgba[i + 3] as f32;
                    let k = wx * wy;
                    for (c, s) in sum.iter_mut().enumerate().take(3) {
                        *s += image.rgba[i + c] as f32 * a * k;
                    }
                    sum[3] += a * k;
                    weight += k;
                    sx += 1;
                }
                sy += 1;
            }
            let o = ((y * w + x) * 4) as usize;
            if sum[3] > 0.0 {
                for c in 0..3 {
                    rgba[o + c] = (sum[c] / sum[3]).round().min(255.0) as u8;
                }
                rgba[o + 3] = (sum[3] / weight.max(1e-6)).round().min(255.0) as u8;
            }
        }
    }
    Some(ColorImage { left: (bearing.0 * factor).round() as i32, top: (bearing.1 * factor).round() as i32, width: w, height: h, rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_glyphs_come_from_cbdt_sbix_and_colr() {
        // Noto Color Emoji's 😀: a PNG at 109 pixels, scaled to the size asked for
        let emoji = Font::from_bytes(include_bytes!("../tests/fonts/NotoColorEmoji-test.ttf"), 0).unwrap();
        let g = emoji.glyph_index('😀');
        assert!(emoji.has_color_glyph(g));
        let image = emoji.color_glyph(g, 32.0, 0.0).unwrap();
        assert!((30..=40).contains(&image.width) && image.top > 20, "{} {}", image.width, image.top);
        let yellow = image.rgba.chunks(4).filter(|p| p[0] > 200 && p[1] > 150 && p[2] < 100 && p[3] > 200).count();
        assert!(yellow > 200, "a yellow face: {yellow}");

        let sbix = Font::from_bytes(include_bytes!("../tests/fonts/SbixTest.ttf"), 0).unwrap();
        let image = sbix.color_glyph(sbix.glyph_index('★'), 64.0, 0.0).unwrap();
        // 16 pixels at 32 to the em, drawn at 64: 32 across, its bottom 4 pixels above the baseline
        assert_eq!((image.width, image.height, image.left, image.top), (32, 32, 8, 36));
        assert_eq!(&image.rgba[..4], &[0, 200, 0, 255]);

        let colr = Font::from_bytes(include_bytes!("../tests/fonts/ColrTest.ttf"), 0).unwrap();
        let image = colr.color_glyph(colr.glyph_index('★'), 20.0, 0.0).unwrap();
        let at = |x: u32, y: u32| &image.rgba[((y * image.width + x) * 4) as usize..][..4];
        assert_eq!((at(1, 1), at(10, 10)), (&[255, 0, 0, 255][..], &[0, 0, 255, 255][..]), "red under blue");
        assert!(!colr.has_color_glyph(colr.glyph_index('a')));
    }

    #[test]
    fn an_image_is_scaled_by_area_and_placed_by_its_bearings() {
        // 4 x 2: the left half red, the right half see-through
        let mut rgba = Vec::new();
        for _ in 0..2 {
            rgba.extend([255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0]);
        }
        let image = fabric_png::Image { width: 4, height: 2, rgba };
        let half = scale_image(&image, 0.5, (2.0, 8.0)).unwrap();
        assert_eq!((half.width, half.height, half.left, half.top), (2, 1, 1, 4));
        assert_eq!(&half.rgba[..4], &[255, 0, 0, 255], "red keeps its colour");
        assert_eq!(half.rgba[7], 0, "see-through stays see-through");
        // Halfway between, a pixel covering both is red at half its strength
        let one = scale_image(&image, 0.25, (0.0, 0.0)).unwrap();
        assert_eq!(&one.rgba[..4], &[255, 0, 0, 128]);
    }

    #[test]
    fn a_size_that_isnt_one_or_is_too_large_draws_nothing() {
        let image = fabric_png::Image { width: 4, height: 4, rgba: vec![255; 64] };
        // A strike of size 0 makes the scale infinite
        assert!(scale_image(&image, f32::INFINITY, (0.0, 0.0)).is_none());
        assert!(scale_image(&image, f32::NAN, (0.0, 0.0)).is_none());
        assert!(scale_image(&image, 0.0, (0.0, 0.0)).is_none());
        // 4 pixels scaled 1000 times is 4000 x 4000, past the limit
        assert!(scale_image(&image, 1000.0, (0.0, 0.0)).is_none());
        assert!(scale_image(&image, 500.0, (0.0, 0.0)).is_some(), "2000 x 2000 is drawn");
        let colr = Font::from_bytes(include_bytes!("../tests/fonts/ColrTest.ttf"), 0).unwrap();
        assert!(colr.color_glyph(colr.glyph_index('★'), 100_000.0, 0.0).is_none());
        assert!(colr.color_glyph(colr.glyph_index('★'), f32::INFINITY, 0.0).is_none());
    }

    #[test]
    fn a_cut_short_index_is_refused_rather_than_searched() {
        // Format 4: two records (glyph 7 at 100, glyph 9 at 200)
        let mut sub = vec![0, 4, 0, 17, 0, 0, 0, 0, 0, 0, 0, 2];
        sub.extend([0, 7, 0, 100, 0, 9, 0, 200]);
        assert_eq!(index_entry(&sub, 0, 4, 0, 9), Some((200, None)));
        assert_eq!(index_entry(&sub, 0, 4, 0, 8), None);
        // It says it holds four billion records, but the table ends after two
        let mut lying = sub.clone();
        lying[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(index_entry(&lying, 0, 4, 0, 9), None);
        // Format 5 the same: glyph ids after the shared metrics, each image 50 bytes
        let mut five = vec![0, 5, 0, 17, 0, 0, 0, 0, 0, 0, 0, 50];
        five.extend([0; 8]);
        five.extend([0, 0, 0, 2, 0, 7, 0, 9]);
        assert_eq!(index_entry(&five, 0, 5, 0, 9), Some((50, Some(12))));
        five[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(index_entry(&five, 0, 5, 0, 9), None);
    }
}
