//! # Fabric PNG
//!
//! Decodes PNG images to RGBA, with its own DEFLATE, for Fabric UI's colour emoji (fonts such as
//! Noto Color Emoji and Apple Color Emoji keep their glyphs as PNG images). It reads every
//! colour type and bit depth, and interlaced images, which is all a font's PNGs use; it skips
//! colour profiles and gamma, and doesn't check checksums.

mod inflate;

pub use inflate::{InflateError, inflate, inflate_zlib};

/// A decoded image: `width × height` RGBA pixels, row by row, not premultiplied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Why an image couldn't be decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PngError {
    NotPng,
    Truncated,
    Invalid(&'static str),
    /// Wider or taller than the limit given.
    TooLarge,
    Inflate(InflateError),
}

impl From<InflateError> for PngError {
    fn from(e: InflateError) -> PngError {
        PngError::Inflate(e)
    }
}

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

fn be32(data: &[u8], at: usize) -> Result<u32, PngError> {
    let b = data.get(at..at + 4).ok_or(PngError::Truncated)?;
    Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

struct Header {
    width: u32,
    height: u32,
    depth: u8,
    color: u8,
    interlaced: bool,
}

impl Header {
    /// Samples per pixel.
    fn channels(&self) -> usize {
        match self.color {
            0 | 3 => 1,
            2 => 3,
            4 => 2,
            _ => 4,
        }
    }
    /// Bytes per row of a pass `width` pixels wide (without its filter byte).
    fn row_bytes(&self, width: u32) -> usize {
        (width as usize * self.channels() * self.depth as usize).div_ceil(8)
    }
    /// Bytes per complete pixel, at least 1 (the filters' step back).
    fn pixel_bytes(&self) -> usize {
        (self.channels() * self.depth as usize).div_ceil(8).max(1)
    }
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let (pa, pb, pc) = ((p - a as i16).abs(), (p - b as i16).abs(), (p - c as i16).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Undoes the filters of `rows` rows of `row` bytes each (each after its filter type byte).
fn unfilter(data: &[u8], rows: usize, row: usize, step: usize) -> Result<Vec<u8>, PngError> {
    let mut out = vec![0u8; rows * row];
    for y in 0..rows {
        let src = data.get(y * (row + 1)..(y + 1) * (row + 1)).ok_or(PngError::Truncated)?;
        let filter = src[0];
        let (done, rest) = out.split_at_mut(y * row);
        let prev = if y > 0 { &done[(y - 1) * row..] } else { &[][..] };
        let cur = &mut rest[..row];
        for x in 0..row {
            let raw = src[1 + x];
            let a = if x >= step { cur[x - step] } else { 0 };
            let b = if y > 0 { prev[x] } else { 0 };
            let c = if x >= step && y > 0 { prev[x - step] } else { 0 };
            cur[x] = match filter {
                0 => raw,
                1 => raw.wrapping_add(a),
                2 => raw.wrapping_add(b),
                3 => raw.wrapping_add(((a as u16 + b as u16) / 2) as u8),
                4 => raw.wrapping_add(paeth(a, b, c)),
                _ => return Err(PngError::Invalid("filter type")),
            };
        }
    }
    Ok(out)
}

/// Sample `i` of a row, scaled to 8 bits (palette indexes aren't scaled).
fn sample(row: &[u8], i: usize, depth: u8, scale: bool) -> u16 {
    match depth {
        16 => u16::from_be_bytes([row[i * 2], row[i * 2 + 1]]),
        8 => row[i] as u16,
        _ => {
            let per = 8 / depth as usize;
            let byte = row[i / per];
            let shift = 8 - depth as usize * (i % per + 1);
            let v = ((byte >> shift) & ((1u8 << depth) - 1)) as u16;
            if scale { v * 255 / ((1u16 << depth) - 1) } else { v }
        }
    }
}

fn to8(v: u16, depth: u8) -> u8 {
    if depth == 16 { (v >> 8) as u8 } else { v as u8 }
}

/// Decodes a PNG, refusing one wider or taller than `max_side` pixels.
pub fn decode(data: &[u8], max_side: u32) -> Result<Image, PngError> {
    if data.len() < 8 || data[..8] != SIGNATURE {
        return Err(PngError::NotPng);
    }
    let mut at = 8;
    let mut header = None;
    let mut palette: Vec<[u8; 4]> = Vec::new();
    let mut transparent: Option<[u16; 3]> = None;
    let mut idat = Vec::new();
    while at + 8 <= data.len() {
        let len = be32(data, at)? as usize;
        let kind = data.get(at + 4..at + 8).ok_or(PngError::Truncated)?;
        let body = data.get(at + 8..at + 8 + len).ok_or(PngError::Truncated)?;
        match kind {
            b"IHDR" => {
                if body.len() < 13 {
                    return Err(PngError::Truncated);
                }
                let h = Header { width: be32(body, 0)?, height: be32(body, 4)?, depth: body[8], color: body[9], interlaced: body[12] == 1 };
                let ok = match h.color {
                    0 => [1, 2, 4, 8, 16].contains(&h.depth),
                    3 => [1, 2, 4, 8].contains(&h.depth),
                    2 | 4 | 6 => [8, 16].contains(&h.depth),
                    _ => false,
                };
                if !ok {
                    return Err(PngError::Invalid("colour type and bit depth"));
                }
                if h.width == 0 || h.height == 0 || h.width > max_side || h.height > max_side {
                    return Err(PngError::TooLarge);
                }
                header = Some(h);
            }
            b"PLTE" => palette = body.as_chunks::<3>().0.iter().map(|c| [c[0], c[1], c[2], 255]).collect(),
            b"tRNS" => match header.as_ref().map(|h| h.color) {
                Some(3) => {
                    for (entry, &alpha) in palette.iter_mut().zip(body) {
                        entry[3] = alpha;
                    }
                }
                Some(0) if body.len() >= 2 => transparent = Some([u16::from_be_bytes([body[0], body[1]]); 3]),
                Some(2) if body.len() >= 6 => {
                    let v = |i: usize| u16::from_be_bytes([body[i], body[i + 1]]);
                    transparent = Some([v(0), v(2), v(4)]);
                }
                _ => {}
            },
            b"IDAT" => idat.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        at += 12 + len;
    }
    let h = header.ok_or(PngError::Invalid("no IHDR"))?;
    // Interlaced images are seven passes, each a smaller image
    let passes: Vec<(u32, u32, u32, u32)> = if h.interlaced {
        vec![(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]
    } else {
        vec![(0, 0, 1, 1)]
    };
    let mut limit = 0usize;
    for &(x0, y0, dx, dy) in &passes {
        let (w, rows) = ((h.width + dx - 1 - x0) / dx, (h.height + dy - 1 - y0) / dy);
        if w > 0 && rows > 0 {
            limit += rows as usize * (h.row_bytes(w) + 1);
        }
    }
    let raw = inflate_zlib(&idat, limit)?;
    let mut rgba = vec![0u8; h.width as usize * h.height as usize * 4];
    let mut offset = 0;
    for &(x0, y0, dx, dy) in &passes {
        if x0 >= h.width || y0 >= h.height {
            continue;
        }
        let (w, rows) = ((h.width - x0).div_ceil(dx), (h.height - y0).div_ceil(dy));
        let row = h.row_bytes(w);
        let size = rows as usize * (row + 1);
        let pixels = unfilter(raw.get(offset..offset + size).ok_or(PngError::Truncated)?, rows as usize, row, h.pixel_bytes())?;
        offset += size;
        for py in 0..rows as usize {
            let line = &pixels[py * row..(py + 1) * row];
            for px in 0..w as usize {
                let c = h.channels();
                let s = |k: usize| sample(line, px * c + k, h.depth, h.color != 3);
                let out = match h.color {
                    0 => {
                        // The transparent key is a raw sample: compared before scaling to 8 bits
                        let raw = sample(line, px * c, h.depth, false);
                        let a = if transparent.is_some_and(|t| t[0] == raw) { 0 } else { 255 };
                        let g = if h.depth < 8 { (raw * 255 / ((1u16 << h.depth) - 1)) as u8 } else { to8(raw, h.depth) };
                        [g, g, g, a]
                    }
                    2 => {
                        let (r, g, b) = (s(0), s(1), s(2));
                        let a = if transparent == Some([r, g, b]) { 0 } else { 255 };
                        [to8(r, h.depth), to8(g, h.depth), to8(b, h.depth), a]
                    }
                    3 => *palette.get(s(0) as usize).ok_or(PngError::Invalid("palette index"))?,
                    4 => {
                        let g = to8(s(0), h.depth);
                        [g, g, g, to8(s(1), h.depth)]
                    }
                    _ => [to8(s(0), h.depth), to8(s(1), h.depth), to8(s(2), h.depth), to8(s(3), h.depth)],
                };
                let (x, y) = (x0 as usize + px * dx as usize, y0 as usize + py * dy as usize);
                let i = (y * h.width as usize + x) * 4;
                rgba[i..i + 4].copy_from_slice(&out);
            }
        }
    }
    Ok(Image { width: h.width, height: h.height, rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/tests/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    /// The 3 × 2 picture every fixture holds: red, green, blue over white, half-see-through
    /// grey, nothing.
    const PICTURE: [[u8; 4]; 6] = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 255, 255], [128, 128, 128, 128], [0, 0, 0, 0]];

    #[test]
    fn rgba_images_decode_with_every_filter() {
        let image = decode(&fixture("rgba.png"), 64).unwrap();
        assert_eq!((image.width, image.height), (3, 2));
        assert_eq!(image.rgba.chunks(4).map(|c| [c[0], c[1], c[2], c[3]]).collect::<Vec<_>>(), PICTURE);
    }

    #[test]
    fn palette_interlaced_and_16_bit_images_decode_the_same() {
        for name in ["palette.png", "interlaced.png", "rgba16.png"] {
            let image = decode(&fixture(name), 64).unwrap();
            assert_eq!(image.rgba.chunks(4).map(|c| [c[0], c[1], c[2], c[3]]).collect::<Vec<_>>(), PICTURE, "{name}");
        }
    }

    #[test]
    fn grey_images_decode() {
        let image = decode(&fixture("grey2.png"), 64).unwrap();
        // 2-bit grey: 0, 1, 2, 3 scale to 0, 85, 170, 255
        assert_eq!(image.rgba.chunks(4).map(|c| c[0]).collect::<Vec<_>>(), vec![0, 85, 170, 255]);
        // With 1 marked transparent, the second pixel is see-through and the others aren't
        let keyed = decode(&fixture("grey2trns.png"), 64).unwrap();
        assert_eq!(keyed.rgba.chunks(4).map(|c| c[3]).collect::<Vec<_>>(), vec![255, 0, 255, 255]);
    }

    #[test]
    fn too_large_or_not_a_png_is_refused() {
        assert_eq!(decode(&fixture("rgba.png"), 2), Err(PngError::TooLarge));
        assert_eq!(decode(b"GIF89a....", 64), Err(PngError::NotPng));
    }
}
