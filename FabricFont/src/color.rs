//! Colour glyphs (with the `color` feature): PNG images in `CBDT`/`CBLC` (Noto Color Emoji) or
//! `sbix` (Apple Color Emoji), and layers of outlines in `COLR`/`CPAL` (Segoe UI Emoji).

use crate::outline::{MAX_OPS, MAX_SEGMENTS, Outline};
use crate::raster::{MAX_PIXELS, mask_bounds, rasterize};
use crate::reader::{i16_at, slice, u16_at, u32_at};
use crate::Font;

/// The most layers a COLR glyph is drawn from.
const MAX_LAYERS: usize = 256;

/// The most pixels a COLR glyph's layers may cover added up, each drawn on its own and laid on
/// the others, and the most segments their outlines may have together: four times one glyph's
/// most. A font's layers are mostly small parts of the glyph; many layers each as large as the
/// glyph only make it slow, and it is drawn without them.
const MAX_LAYER_PIXELS: u64 = 4 * MAX_PIXELS;
const MAX_LAYER_SEGMENTS: usize = 4 * MAX_SEGMENTS;

/// The most steps reading a COLR glyph's layers' outlines may take together (CFF operators,
/// TrueType points): four times one glyph's most, as for segments. Each layer may still take
/// no more than one glyph may.
const MAX_LAYER_OPS: usize = 4 * MAX_OPS;

/// The most strikes (sizes) of CBLC or sbix looked at, and the most index subtables of a CBLC
/// strike: fonts have a few of each, and they're looked through for every glyph asked about.
const MAX_STRIKES: usize = 64;
const MAX_INDEX_SUBTABLES: usize = 256;

#[cfg(test)]
thread_local! {
    /// Strikes, index subtables and index entries looked at; layer outlines read, and the pixels
    /// their masks cover.
    static STEPS: std::cell::Cell<(usize, usize, u64)> = const { std::cell::Cell::new((0, 0, 0)) };
}

/// Counts what finding and drawing colour glyphs takes (in tests).
#[inline]
fn count(steps: usize, outlines: usize, pixels: u64) {
    #[cfg(test)]
    STEPS.with(|s| {
        let (a, b, c) = s.get();
        s.set((a + steps, b + outlines, c + pixels));
    });
    let _ = (steps, outlines, pixels);
}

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
            let image = strike_image(png, ppem, strike)?;
            return scale_image(&image, ppem / strike, bearing);
        }
        let (png, strike, (x, y)) = self.sbix_png(glyph, ppem)?;
        let image = strike_image(png, ppem, strike)?;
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
        for i in 0..sizes.min(MAX_STRIKES) {
            count(1, 0, 0);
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
        for k in 0..count.min(MAX_INDEX_SUBTABLES) {
            self::count(1, 0, 0);
            let e = array + k * 8;
            let (first, last) = (u16_at(cblc, e)?, u16_at(cblc, e + 2)?);
            if glyph < first || glyph > last {
                continue;
            }
            let sub = array.checked_add(u32_at(cblc, e + 4)? as usize)?;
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
                    let len = u32_at(cbdt, data.checked_add(5)?)? as usize;
                    Some((slice(cbdt, data + 9, len)?, ppem_strike as f32, bearing(data, cbdt)?))
                }
                18 => {
                    let len = u32_at(cbdt, data.checked_add(8)?)? as usize;
                    Some((slice(cbdt, data + 12, len)?, ppem_strike as f32, bearing(data, cbdt)?))
                }
                19 => {
                    let len = u32_at(cbdt, data)? as usize;
                    let m = shared?;
                    Some((slice(cbdt, data + 4, len)?, ppem_strike as f32, bearing(m, cblc)?))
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
        for i in 0..strikes.min(MAX_STRIKES) {
            count(1, 0, 0);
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
        if b <= a.saturating_add(8) {
            return None;
        }
        let data = sbix.get(strike.checked_add(a)?..strike.checked_add(b)?)?;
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
            let g = u16_at(colr, base.checked_add(mid * 6)?)?;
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
            let at = layers.checked_add(k * 4)?;
            let (g, index) = (u16_at(colr, at)?, u16_at(colr, at + 2)?);
            let color = if index == 0xffff {
                [0, 0, 0, 255]
            } else {
                let c = colors.checked_add((palette0 + index as usize) * 4)?;
                let b = slice(cpal, c, 4)?;
                [b[2], b[1], b[0], b[3]]
            };
            Some((g, color))
        };
        // First the bounds of every layer, from its outline alone, so the whole glyph is checked
        // against the limits before any layer is drawn; the outlines are kept to draw
        let mut bounds: Option<(i64, i64, i64, i64)> = None;
        let mut drawn: Vec<(Outline, [u8; 4])> = Vec::new();
        let (mut pixels, mut segments, mut ops) = (0u64, 0usize, MAX_LAYER_OPS);
        for k in first..first + n {
            let (g, color) = layer(k)?;
            // Every layer's reading counts toward the glyph's, read or refused; one refused for
            // the work it would take refuses the glyph (a layer the font hasn't got is left out)
            let mut own = ops.min(MAX_OPS);
            let before = own;
            let outline = self.outline_within(g, &mut own);
            ops -= before - own;
            let Some(o) = outline else {
                if own == 0 {
                    return None;
                }
                continue;
            };
            count(0, 1, 0);
            segments += o.segments.len();
            if segments > MAX_LAYER_SEGMENTS {
                return None;
            }
            let Some((l, t, w, h)) = mask_bounds(&o, scale, x_shift) else { continue };
            pixels += w as u64 * h as u64;
            if pixels > MAX_LAYER_PIXELS {
                return None;
            }
            let (l, t) = (l as i64, t as i64);
            let (r, b) = (l + w as i64, t - h as i64);
            bounds = Some(match bounds {
                Some((bl, bt, br, bb)) => (bl.min(l), bt.max(t), br.max(r), bb.min(b)),
                None => (l, t, r, b),
            });
            drawn.push((o, color));
        }
        let (left, top, right, bottom) = bounds?;
        let (w, h) = (u32::try_from(right - left).ok()?, u32::try_from(top - bottom).ok()?);
        if w as u64 * h as u64 > MAX_PIXELS {
            return None;
        }
        let (left, top) = (left as i32, top as i32);
        let mut acc = vec![[0f32; 4]; w as usize * h as usize];
        // Then each layer drawn and laid on the others, one at a time
        for (o, color) in &drawn {
            let m = rasterize(o, scale, x_shift);
            if m.width == 0 || m.height == 0 {
                continue;
            }
            count(0, 0, m.width as u64 * m.height as u64);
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

/// The widest or tallest a strike's image may be, as times the strike's size: an emoji's image
/// is about as wide as the strike's em, and one far larger only makes the font slow.
const MAX_STRIKE_SIDE: f32 = 4.0;
/// The most pixels across or down any strike's image may be, whatever its size says.
const MAX_IMAGE_SIDE: u32 = 1024;

/// A PNG's width and height, from its header, which comes first (the decoder refuses one
/// where it doesn't).
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.get(12..16)? != b"IHDR" {
        return None;
    }
    Some((u32_at(png, 16)?, u32_at(png, 20)?))
}

/// A strike's PNG for drawing at `ppem`, decoded only when its header says it is no more than
/// `MAX_STRIKE_SIDE` times the strike's size (and `MAX_IMAGE_SIDE`) across and down, and
/// scaled to `ppem` it would pass no limit of `scale_image`.
fn strike_image(png: &[u8], ppem: f32, strike: f32) -> Option<fabric_png::Image> {
    let factor = ppem / strike;
    if !factor.is_finite() || factor <= 0.0 {
        return None;
    }
    let (w, h) = png_size(png)?;
    let side = ((strike * MAX_STRIKE_SIDE).ceil() as u32).min(MAX_IMAGE_SIDE);
    if w > side || h > side {
        return None;
    }
    let (fw, fh) = ((w as f32 * factor).round().max(1.0), (h as f32 * factor).round().max(1.0));
    if fw as f64 * fh as f64 > MAX_PIXELS as f64 {
        return None;
    }
    #[cfg(test)]
    DECODED.with(|d| d.set(d.get() + w as u64 * h as u64));
    fabric_png::decode(png, side).ok()
}

#[cfg(test)]
thread_local! {
    /// The pixels of the strike images decoded, as their headers say.
    static DECODED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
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
            if (sub + 12).checked_add(n.checked_mul(4)?)? > cblc.len() {
                return None;
            }
            let found = sorted_find(n, |i| u16_at(cblc, sub + 12 + i * 4), glyph)?;
            (u16_at(cblc, sub + 14 + found * 4)? as usize, None)
        }
        5 => {
            let size = u32_at(cblc, sub + 8)? as usize;
            let n = u32_at(cblc, sub + 20)? as usize;
            if (sub + 24).checked_add(n.checked_mul(2)?)? > cblc.len() {
                return None;
            }
            let found = sorted_find(n, |i| u16_at(cblc, sub + 24 + i * 2), glyph)?;
            (found.checked_mul(size)?, Some(sub + 12))
        }
        _ => return None,
    })
}

/// Which of `n` glyph ids, in increasing order as CBLC's index formats 4 and 5 list them (`id`
/// reads the `i`th), is `glyph`: found by binary search, however many the font lists.
fn sorted_find(n: usize, id: impl Fn(usize) -> Option<u16>, glyph: u16) -> Option<usize> {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        count(1, 0, 0);
        let mid = (lo + hi) / 2;
        match id(mid)?.cmp(&glyph) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => return Some(mid),
        }
    }
    None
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

    fn steps() -> (usize, usize, u64) {
        STEPS.with(|s| s.get())
    }

    fn be(words: &[u32], sizes: &[usize]) -> Vec<u8> {
        words.iter().zip(sizes).flat_map(|(&w, &n)| w.to_be_bytes()[4 - n..].to_vec()).collect()
    }

    /// A font of two glyphs at 16 units to the em: glyph 0 drawn by COLR in `layers` layers, each
    /// glyph 1, a 2000-unit square in red.
    fn layered(layers: u16) -> Font {
        // One contour of four on-curve points, (0, 0) (2000, 0) (2000, 2000) (0, 2000)
        layered_of(layers, &[(0, 0), (2000, 0), (0, 2000), (-2000, 0)])
    }

    /// `layered`, glyph 1 one contour of on-curve points `moves` apart.
    fn layered_of(layers: u16, moves: &[(i16, i16)]) -> Font {
        let mut head = vec![0u8; 54];
        head[18..20].copy_from_slice(&16u16.to_be_bytes());
        let mut glyf = be(&[1, 0, 0, 2000, 2000, moves.len() as u32 - 1, 0], &[2; 7]);
        glyf.extend(vec![1; moves.len()]);
        glyf.extend(moves.iter().flat_map(|m| m.0.to_be_bytes()));
        glyf.extend(moves.iter().flat_map(|m| m.1.to_be_bytes()));
        glyf.resize(glyf.len().next_multiple_of(2), 0);
        let loca = be(&[0, 0, glyf.len() as u32 / 2], &[2; 3]);
        let mut colr = be(&[0, 1, 14, 20, layers as u32, 0, 0, layers as u32], &[2, 2, 4, 4, 2, 2, 2, 2]);
        for _ in 0..layers {
            colr.extend(be(&[1, 0], &[2, 2]));
        }
        let mut cpal = be(&[0, 1, 1, 1, 14, 0], &[2, 2, 2, 2, 4, 2]);
        cpal.extend([0, 0, 255, 255]);
        let tables = vec![(*b"head", head), (*b"maxp", vec![0, 0, 0x50, 0, 0, 2]), (*b"hhea", vec![0u8; 36]), (*b"glyf", glyf), (*b"loca", loca), (*b"COLR", colr), (*b"CPAL", cpal)];
        Font::from_bytes(&crate::tests::font_bytes(&tables), 0).unwrap()
    }

    #[test]
    fn many_large_layers_are_refused_before_any_is_drawn() {
        // Three layers of about 300 x 300 pixels are drawn in red, each outline read once
        let before = steps();
        let image = layered(3).color_glyph(0, 2.4, 0.0).unwrap();
        let after = steps();
        assert!(image.rgba.chunks(4).filter(|p| p == &[255, 0, 0, 255]).count() > 80_000);
        let area = image.width as u64 * image.height as u64;
        assert_eq!((after.1 - before.1, after.2 - before.2), (3, 3 * area));
        // 256 of them cover 23 million pixels together, past the limit, though the glyph is no
        // larger: refused with nothing drawn
        let before = steps();
        assert!(layered(256).color_glyph(0, 2.4, 0.0).is_none());
        let after = steps();
        assert_eq!(after.2 - before.2, 0, "pixels drawn");
        assert!(after.1 - before.1 <= 256);
        // A glyph of 2,000 segments, small: 256 layers of it are half a million segments
        let zigzag: Vec<(i16, i16)> = (0..2000).map(|k| (1, if k % 2 == 0 { 10 } else { -10 })).collect();
        assert!(layered_of(4, &zigzag).color_glyph(0, 1.6, 0.0).is_some());
        let before = steps();
        assert!(layered_of(256, &zigzag).color_glyph(0, 1.6, 0.0).is_none());
        assert_eq!(steps().2 - before.2, 0, "pixels drawn");
    }

    /// A CFF font of two glyphs whose glyph 0 draws a triangle, then runs subroutine 0, which
    /// runs subroutine 1 16 times, which is `leaf` numbers each cleared by an unknown operator;
    /// glyph 1 is drawn by COLR in `layers` layers of glyph 0, in red.
    fn cff_layered(layers: u16, leaf: usize) -> Font {
        let index = |items: &[&[u8]]| -> Vec<u8> {
            let mut v = (items.len() as u16).to_be_bytes().to_vec();
            if items.is_empty() {
                return v;
            }
            v.push(4);
            let mut o = 1u32;
            v.extend(o.to_be_bytes());
            for it in items {
                o += it.len() as u32;
                v.extend(o.to_be_bytes());
            }
            items.iter().for_each(|it| v.extend(*it));
            v
        };
        // Subroutine numbers are biased by 107: 32 calls 0, 33 calls 1
        let sub0: Vec<u8> = (0..16).flat_map(|_| [33u8, 29]).chain([11]).collect();
        let sub1: Vec<u8> = (0..leaf).flat_map(|_| [139u8, 15]).chain([11]).collect();
        let glyph = [139u8, 139, 21, 239, 139, 5, 139, 239, 5, 32, 29, 14];
        let mut cff = vec![1, 0, 4, 4];
        cff.extend(index(&[b"a"]));
        // The top DICT names the CharStrings, after it, the strings and the subroutines
        let (strings, globals) = (index(&[]), index(&[&sub0, &sub1]));
        let charstrings = cff.len() + 2 + 1 + 8 + 6 + strings.len() + globals.len();
        let mut top = vec![29];
        top.extend((charstrings as i32).to_be_bytes());
        top.push(17);
        cff.extend(index(&[&top]));
        cff.extend(strings);
        cff.extend(globals);
        cff.extend(index(&[&glyph, &glyph]));
        let mut colr = be(&[0, 1, 14, 20, layers as u32, 1, 0, layers as u32], &[2, 2, 4, 4, 2, 2, 2, 2]);
        for _ in 0..layers {
            colr.extend(be(&[0, 0], &[2, 2]));
        }
        let mut cpal = be(&[0, 1, 1, 1, 14, 0], &[2, 2, 2, 2, 4, 2]);
        cpal.extend([0, 0, 255, 255]);
        crate::tests::font_with(2, vec![(*b"CFF ", cff), (*b"COLR", colr), (*b"CPAL", cpal)])
    }

    #[test]
    fn a_colour_glyphs_layers_share_one_budget_of_operators() {
        use crate::reader::reads;
        // Four layers of 600,000 operators each are drawn
        let image = cff_layered(4, 18_750).color_glyph(1, 32.0, 0.0).unwrap();
        assert!(image.rgba.chunks(4).any(|p| p == [255, 0, 0, 255]));
        // 32 of them would read 19 million: refused once the glyph's 4 million are read
        let f = cff_layered(32, 18_750);
        let before = reads();
        assert!(f.color_glyph(1, 32.0, 0.0).is_none());
        let taken = reads() - before;
        assert!(taken <= 2 * MAX_LAYER_OPS, "{taken} values read");
        // A layer refused for the work it would take (a million operators) refuses the glyph,
        // and the layers after it aren't read
        let f = cff_layered(32, 33_000);
        assert!(f.outline(0).is_none());
        let before = reads();
        assert!(f.color_glyph(1, 32.0, 0.0).is_none());
        let taken = reads() - before;
        assert!(taken <= 2 * MAX_OPS, "{taken} values read");
    }

    #[test]
    fn strikes_and_index_subtables_looked_at_are_capped() {
        // sbix: 100,000 strikes, every one the same strike of 32 pixels, where glyph 0 is a PNG
        // (its data only begins one: it's never decoded here)
        let strikes = 100_000u32;
        let strike = 8 + 4 * strikes;
        let mut sbix = be(&[1, 0, strikes], &[2, 2, 4]);
        for _ in 0..strikes {
            sbix.extend(strike.to_be_bytes());
        }
        sbix.extend(be(&[32, 72, 12, 32], &[2, 2, 4, 4]));
        sbix.extend(be(&[0, 0], &[2, 2]));
        sbix.extend(b"png ");
        sbix.extend([0; 12]);
        let f = crate::tests::font_with(1, vec![(*b"sbix", sbix)]);
        let before = steps().0;
        assert!(f.has_color_glyph(0));
        let taken = steps().0 - before;
        assert!(taken <= MAX_STRIKES, "{taken} strikes looked at");

        // CBLC: 20,000 strikes, then one strike of 100,000 index subtables, none covering glyph 0
        let sizes = 20_000u32;
        let array = 8 + 48 * sizes;
        let mut cblc = be(&[3, 0, sizes], &[2, 2, 4]);
        for _ in 0..sizes {
            cblc.extend(be(&[array, 0, 100_000, 0], &[4; 4]));
            cblc.extend([0; 24]);
            cblc.extend(be(&[0, 10, 109 << 8 | 109, 32 << 8 | 1], &[2; 4]));
        }
        for _ in 0..100_000 {
            cblc.extend(be(&[5, 5, 0], &[2, 2, 4]));
        }
        let f = crate::tests::font_with(1, vec![(*b"CBLC", cblc), (*b"CBDT", vec![0; 4])]);
        let before = steps().0;
        assert!(!f.has_color_glyph(0));
        let taken = steps().0 - before;
        assert!(taken <= MAX_STRIKES + MAX_INDEX_SUBTABLES, "{taken} strikes and subtables looked at");
    }

    #[test]
    fn an_index_of_glyph_ids_is_searched_in_a_few_steps() {
        // Format 4: 30,000 records, glyph 2k at 10k
        let n = 30_000usize;
        let mut sub = be(&[4, 17, 0, n as u32], &[2, 2, 4, 4]);
        for k in 0..n {
            sub.extend(be(&[2 * k as u32, (10 * k as u32) & 0xffff], &[2, 2]));
        }
        let before = steps().0;
        assert_eq!(index_entry(&sub, 0, 4, 0, 2000), Some((10_000, None)));
        assert_eq!(index_entry(&sub, 0, 4, 0, 2001), None);
        let taken = steps().0 - before;
        assert!(taken <= 2 * 16, "{taken} entries looked at");
        // Format 5: the same, glyph ids only
        let mut five = be(&[5, 17, 0, 50], &[2, 2, 4, 4]);
        five.extend([0; 8]);
        five.extend((n as u32).to_be_bytes());
        for k in 0..n {
            five.extend((2 * k as u16).to_be_bytes());
        }
        let before = steps().0;
        assert_eq!(index_entry(&five, 0, 5, 0, 2000), Some((50_000, Some(12))));
        let taken = steps().0 - before;
        assert!(taken <= 16, "{taken} entries looked at");
    }

    /// A font whose glyph 0 is, in an sbix strike of `strike` pixels to the em, a PNG whose
    /// header says it is `side` pixels square (its data is none: it can't be decoded).
    fn sbix_of(strike: u32, side: u32) -> Font {
        let mut png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
        png.extend(be(&[13], &[4]));
        png.extend(b"IHDR");
        png.extend(be(&[side, side, 8, 6, 0, 0, 0, 0], &[4, 4, 1, 1, 1, 1, 1, 4]));
        png.extend(be(&[0], &[4]));
        png.extend(b"IEND");
        png.extend([0; 4]);
        let mut sbix = be(&[1, 0, 1, 12], &[2, 2, 4, 4]);
        sbix.extend(be(&[strike, 72, 12, 12 + 8 + png.len() as u32], &[2, 2, 4, 4]));
        sbix.extend(be(&[0, 0], &[2, 2]));
        sbix.extend(b"png ");
        sbix.extend(png);
        crate::tests::font_with(1, vec![(*b"sbix", sbix)])
    }

    #[test]
    fn a_strike_image_far_larger_than_its_strike_is_never_decoded() {
        let decoded = || DECODED.with(|d| d.get());
        // A strike of 20 pixels whose image says it is 4096 square: refused at any size, with
        // nothing decoded
        let f = sbix_of(20, 4096);
        assert!(f.has_color_glyph(0));
        let before = decoded();
        for ppem in [8.0, 16.0, 20.0, 64.0] {
            assert_eq!(f.color_glyph(0, ppem, 0.0), None);
        }
        assert_eq!(decoded() - before, 0);
        // Four times the strike is the most decoded
        let before = decoded();
        assert_eq!(sbix_of(20, 81).color_glyph(0, 16.0, 0.0), None);
        assert_eq!(decoded() - before, 0, "81 pixels for a strike of 20");
        assert_eq!(sbix_of(20, 80).color_glyph(0, 16.0, 0.0), None, "its data isn't a PNG's");
        assert_eq!(decoded() - before, 80 * 80, "80 pixels is tried");
        // However large the strike, no more than 1024 across
        let before = decoded();
        assert_eq!(sbix_of(1000, 1025).color_glyph(0, 16.0, 0.0), None);
        assert_eq!(decoded() - before, 0);
        // An image that scaled up would pass the limit isn't decoded either
        assert_eq!(sbix_of(20, 80).color_glyph(0, 1000.0, 0.0), None);
        assert_eq!(decoded() - before, 0);
    }
}

