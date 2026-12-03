//! # Fabric PNG
//!
//! Decodes PNG images to RGBA, with its own DEFLATE, for Fabric UI's colour emoji (fonts such as
//! Noto Color Emoji and Apple Color Emoji keep their glyphs as PNG images). It reads every
//! colour type and bit depth, and interlaced images, which is all a font's PNGs use; it skips
//! colour profiles and gamma, and doesn't check checksums. As libpng and browsers show them, a
//! palette index past the palette is opaque black, and compressed data that makes more than the
//! rows need is read only as far as the rows. A tRNS chunk libpng ignores (of the wrong length,
//! before the palette, after the compressed data, or after another), or a bad palette in an image
//! that isn't a palette image, is ignored as libpng ignores it. A grey or RGB tRNS key is masked
//! to the bit depth, as libpng masks it, and a second palette is ignored. A palette image with no
//! palette before its compressed data is refused, as libpng refuses it.
//!
//! Files are untrusted: images over [`MAX_PIXELS`] (or the limit given to [`decode_with_limit`]),
//! or that would need more than [`MAX_MEMORY`] bytes at once to decode (the inflated rows, and the
//! compressed data or the RGBA, whichever is larger), are refused before anything their size is
//! allocated.
//!
//! The rule every Fabric image decoder keeps (JPEG, PNG, GIF and WebP): the work decoding does is
//! at most a constant times the bytes of input and the pixels of output, and the memory it holds
//! at once is at most a budget worked out before anything is allocated. Here the budget is
//! [`MAX_MEMORY`] (or `max_bytes`), checked against the inflated rows the header says the picture
//! has and the compressed data the chunks hold, which are counted before they're gathered, so the
//! data is copied once into a buffer of exactly its size.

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
    /// Wider or taller than the limit given, more pixels than the limit, or more memory to
    /// decode than the budget.
    TooLarge,
    Inflate(InflateError),
}

impl From<InflateError> for PngError {
    fn from(e: InflateError) -> PngError {
        PngError::Inflate(e)
    }
}

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// The most pixels [`decode`] and [`decode_with_limit`] accept: 64 million, 256 MB as RGBA, as
/// Fabric UI's other decoders.
pub const MAX_PIXELS: u64 = 1 << 26;

/// The most bytes decoding may need at once: 1 GiB, enough for any picture of [`MAX_PIXELS`] at
/// any depth (16-bit RGBA's inflated rows are 512 MiB, and its RGBA 256 MiB).
pub const MAX_MEMORY: u64 = 1 << 30;

/// Each pass of an interlaced image (Adam7): its first column and row, and its steps across and
/// down. An image that isn't interlaced is one pass of every pixel.
const ADAM7: [(u32, u32, u32, u32); 7] = [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)];
const SINGLE_PASS: [(u32, u32, u32, u32); 1] = [(0, 0, 1, 1)];

/// Where a chunk whose body is `len` bytes, starting at `at`, ends (after its body, before its
/// checksum), or `None` when that's past what this platform can count.
fn chunk_end(at: usize, len: u32) -> Option<usize> {
    at.checked_add(8)?.checked_add(usize::try_from(len).ok()?)
}

/// The chunk at `at`: its kind, its body, and where its body ends.
fn chunk(data: &[u8], at: usize) -> Result<(&[u8], &[u8], usize), PngError> {
    let len = be32(data, at)?;
    let kind = data.get(at + 4..at + 8).ok_or(PngError::Truncated)?;
    let end = chunk_end(at, len).ok_or(PngError::Truncated)?;
    let body = data.get(at + 8..end).ok_or(PngError::Truncated)?;
    Ok((kind, body, end))
}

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
    fn row_bytes(&self, width: u32) -> u64 {
        (width as u64 * self.channels() as u64 * self.depth as u64).div_ceil(8)
    }
    /// The passes the image is stored in.
    fn passes(&self) -> &'static [(u32, u32, u32, u32)] {
        if self.interlaced { &ADAM7 } else { &SINGLE_PASS }
    }
    /// The width and height of a pass, or `None` when it has no pixels (and takes no bytes): an
    /// image smaller than 5 × 5 leaves some of the seven passes empty.
    fn pass_size(&self, (x0, y0, dx, dy): (u32, u32, u32, u32)) -> Option<(u32, u32)> {
        if x0 >= self.width || y0 >= self.height {
            return None;
        }
        Some(((self.width - x0).div_ceil(dx), (self.height - y0).div_ceil(dy)))
    }
    /// The inflated bytes of every pass: each row's filter byte and its samples.
    fn raw_bytes(&self) -> Option<u64> {
        self.passes().iter().filter_map(|&pass| self.pass_size(pass)).try_fold(0u64, |total, (w, rows)| {
            total.checked_add((rows as u64).checked_mul(self.row_bytes(w).checked_add(1)?)?)
        })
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

/// Undoes the filters of `rows` rows of `row` bytes each, in place: `data` holds each row after
/// its filter type byte, and each row's bytes are replaced by the bytes it stands for.
fn unfilter(data: &mut [u8], rows: usize, row: usize, step: usize) -> Result<(), PngError> {
    for y in 0..rows {
        let (done, rest) = data.split_at_mut(y * (row + 1));
        let prev = if y > 0 { &done[(y - 1) * (row + 1) + 1..] } else { &[][..] };
        let (filter, cur) = rest.split_first_mut().ok_or(PngError::Truncated)?;
        let cur = cur.get_mut(..row).ok_or(PngError::Truncated)?;
        if *filter > 4 {
            return Err(PngError::Invalid("filter type"));
        }
        for x in 0..row {
            let a = if x >= step { cur[x - step] } else { 0 };
            let b = if y > 0 { prev[x] } else { 0 };
            let c = if x >= step && y > 0 { prev[x - step] } else { 0 };
            cur[x] = match *filter {
                0 => cur[x],
                1 => cur[x].wrapping_add(a),
                2 => cur[x].wrapping_add(b),
                3 => cur[x].wrapping_add(((a as u16 + b as u16) / 2) as u8),
                _ => cur[x].wrapping_add(paeth(a, b, c)),
            };
        }
    }
    Ok(())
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

/// Decodes a PNG, refusing one wider or taller than `max_side` pixels, of more than
/// [`MAX_PIXELS`] pixels, or that would need more than [`MAX_MEMORY`] bytes to decode.
pub fn decode(data: &[u8], max_side: u32) -> Result<Image, PngError> {
    decode_within(data, max_side, MAX_PIXELS, MAX_MEMORY)
}

/// Decodes a PNG, refusing one of more than `max_pixels` pixels.
pub fn decode_with_limit(data: &[u8], max_pixels: u64) -> Result<Image, PngError> {
    decode_with_limits(data, max_pixels, MAX_MEMORY)
}

/// Decodes a PNG, refusing one of more than `max_pixels` pixels or that would need more than
/// `max_bytes` bytes at once to decode.
pub fn decode_with_limits(data: &[u8], max_pixels: u64, max_bytes: u64) -> Result<Image, PngError> {
    decode_within(data, u32::MAX, max_pixels, max_bytes)
}

fn decode_within(data: &[u8], max_side: u32, max_pixels: u64, max_bytes: u64) -> Result<Image, PngError> {
    if data.len() < 8 || data[..8] != SIGNATURE {
        return Err(PngError::NotPng);
    }
    let mut at = 8;
    let mut header: Option<Header> = None;
    let mut palette: Vec<[u8; 4]> = Vec::new();
    let mut transparent: Option<[u16; 3]> = None;
    // The compressed data's bytes, counted here and gathered once the budget allows them
    let mut idat_len = 0u64;
    let mut idat_end = at;
    // Whether a valid tRNS chunk was read, which, as libpng takes it, a later one doesn't replace
    let mut has_trns = false;
    let mut after_idat = false;
    while at + 8 <= data.len() {
        let (kind, body, end) = chunk(data, at)?;
        // The header comes first, once: every other chunk is read by it
        if (kind == b"IHDR") != header.is_none() {
            return Err(PngError::Invalid("IHDR not first, or twice"));
        }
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
                if body[10] != 0 || body[11] != 0 || body[12] > 1 {
                    return Err(PngError::Invalid("compression, filter or interlace method"));
                }
                if h.width == 0 || h.height == 0 {
                    return Err(PngError::Invalid("image size"));
                }
                if h.width > max_side || h.height > max_side || h.width as u64 * h.height as u64 > max_pixels {
                    return Err(PngError::TooLarge);
                }
                header = Some(h);
            }
            // Chunks after the compressed data starts don't change the picture, as libpng has read
            // the rows by then
            b"PLTE" | b"tRNS" if after_idat => {}
            // Only a palette image's palette is used, and only its own refuses a bad one, as libpng
            // ignores a bad one elsewhere. Entries past what the bit depth can index are dropped, as
            // libpng drops them. A second palette is ignored, keeping the first and the alphas a tRNS
            // chunk gave it (libpng refuses the file, and Pillow puts those alphas on the second).
            b"PLTE" => {
                if let Some(h) = header.as_ref().filter(|h| h.color == 3 && palette.is_empty()) {
                    if body.is_empty() || !body.len().is_multiple_of(3) || body.len() > 256 * 3 {
                        return Err(PngError::Invalid("palette length"));
                    }
                    palette = body.as_chunks::<3>().0.iter().take(1 << h.depth).map(|c| [c[0], c[1], c[2], 255]).collect();
                }
            }
            // A tRNS chunk that isn't the length its colour type needs (for a palette image, at
            // most an alpha for each palette entry, after the palette) is ignored, as libpng
            // ignores it
            b"tRNS" if has_trns => {}
            // A grey or RGB key is a sample of the image's bit depth: bits above it are dropped, as
            // libpng drops them, so at 8 bits 0x0105 is 5
            b"tRNS" => match header.as_ref().map(|h| (h.color, if h.depth < 16 { (1u16 << h.depth) - 1 } else { u16::MAX })) {
                Some((3, _)) if !body.is_empty() && body.len() <= palette.len() => {
                    for (entry, &alpha) in palette.iter_mut().zip(body) {
                        entry[3] = alpha;
                    }
                    has_trns = true;
                }
                Some((0, mask)) if body.len() == 2 => {
                    transparent = Some([u16::from_be_bytes([body[0], body[1]]) & mask; 3]);
                    has_trns = true;
                }
                Some((2, mask)) if body.len() == 6 => {
                    let v = |i: usize| u16::from_be_bytes([body[i], body[i + 1]]) & mask;
                    transparent = Some([v(0), v(2), v(4)]);
                    has_trns = true;
                }
                _ => {}
            },
            b"IDAT" => {
                after_idat = true;
                idat_len += body.len() as u64;
                idat_end = end;
            }
            b"IEND" => break,
            _ => {}
        }
        // The chunk's checksum, which isn't checked, may be missing from the last
        at = end.saturating_add(4);
    }
    let h = header.ok_or(PngError::Invalid("no IHDR"))?;
    // A palette image needs its palette before its data (one after it is ignored), as libpng
    // refuses one without: it was decoded as solid black (2026-12-03)
    if h.color == 3 && palette.is_empty() {
        return Err(PngError::Invalid("no palette"));
    }
    // What decoding holds at once: the compressed data and the rows inflated from it, then those
    // rows (unfiltered where they are) and the RGBA made from them
    let raw_len = h.raw_bytes().ok_or(PngError::TooLarge)?;
    let rgba_len = (h.width as u64 * h.height as u64).checked_mul(4).ok_or(PngError::TooLarge)?;
    let need = raw_len.checked_add(rgba_len.max(idat_len)).ok_or(PngError::TooLarge)?;
    if need > max_bytes || need > isize::MAX as u64 {
        return Err(PngError::TooLarge);
    }
    let (raw_len, rgba_len) = (raw_len as usize, rgba_len as usize);
    // The chunks again, which were all read once, up to the last of the compressed data
    let mut idat = Vec::with_capacity(idat_len as usize);
    let mut at = 8;
    while at < idat_end {
        let (kind, body, end) = chunk(data, at)?;
        if kind == b"IDAT" {
            idat.extend_from_slice(body);
        }
        at = end.saturating_add(4);
    }
    let mut raw = Vec::with_capacity(raw_len);
    inflate::inflate_zlib_into(&idat, &mut raw, raw_len)?;
    drop(idat);
    let mut rgba = vec![0u8; rgba_len];
    let mut offset = 0;
    let c = h.channels();
    for &pass in h.passes() {
        let Some((w, rows)) = h.pass_size(pass) else { continue };
        let (x0, y0, dx, dy) = pass;
        // Within the budget, so these fit in a usize
        let row = h.row_bytes(w) as usize;
        let size = rows as usize * (row + 1);
        let pixels = raw.get_mut(offset..offset + size).ok_or(PngError::Truncated)?;
        offset += size;
        unfilter(pixels, rows as usize, row, h.pixel_bytes())?;
        for (py, line) in pixels.chunks_exact(row + 1).enumerate() {
            let line = &line[1..];
            for px in 0..w as usize {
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
                    // An index past the palette is opaque black, as libpng's palette of 256 entries leaves it
                    3 => palette.get(s(0) as usize).copied().unwrap_or([0, 0, 0, 255]),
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

    /// Counts the bytes this thread holds, and the most it has held, so tests can see what
    /// decoding needs at once.
    struct Counting;

    thread_local! {
        static HELD: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
    }

    fn hold(more: usize, less: usize) {
        let _ = HELD.try_with(|held| {
            let (now, peak) = held.get();
            let now = (now + more).saturating_sub(less);
            held.set((now, peak.max(now)));
        });
    }

    unsafe impl std::alloc::GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
            hold(layout.size(), 0);
            unsafe { std::alloc::System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
            hold(0, layout.size());
            unsafe { std::alloc::System.dealloc(ptr, layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
            // Both are held while the bytes move
            hold(new_size, 0);
            hold(0, layout.size());
            unsafe { std::alloc::System.realloc(ptr, layout, new_size) }
        }
    }

    #[global_allocator]
    static COUNTING: Counting = Counting;

    /// The most bytes held at once while `f` runs, beyond what was held before it.
    fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
        let before = HELD.with(|held| {
            let (now, _) = held.get();
            held.set((now, now));
            now
        });
        let value = f();
        (value, HELD.with(|held| held.get().1) - before)
    }

    /// A PNG of `width × height` with the colour type, depth and interlacing given, its inflated
    /// rows `raw` in stored blocks (checksums are left zero, as they aren't checked), and `extra`
    /// chunks after the header.
    fn png(width: u32, height: u32, depth: u8, color: u8, interlace: u8, raw: &[u8], extra: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut out = SIGNATURE.to_vec();
        let mut chunk = |kind: &[u8], body: &[u8]| {
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(body);
            out.extend_from_slice(&[0; 4]);
        };
        let mut ihdr = width.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[depth, color, 0, 0, interlace]);
        chunk(b"IHDR", &ihdr);
        for (kind, body) in extra {
            chunk(&kind[..], body);
        }
        let mut z = vec![0x78, 0x01];
        let blocks: Vec<&[u8]> = if raw.is_empty() { vec![&[][..]] } else { raw.chunks(65535).collect() };
        for (i, block) in blocks.iter().enumerate() {
            z.push((i + 1 == blocks.len()) as u8);
            z.extend_from_slice(&(block.len() as u16).to_le_bytes());
            z.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
            z.extend_from_slice(block);
        }
        z.extend_from_slice(&[0; 4]);
        chunk(b"IDAT", &z);
        chunk(b"IEND", &[]);
        out
    }

    #[test]
    fn images_over_the_pixel_limit_are_refused_from_their_header() {
        // 16,384 a side (268 million pixels) is refused before its data is inflated
        let huge = png(16384, 16384, 16, 6, 0, &[], &[]);
        assert_eq!(decode(&huge, 16384), Err(PngError::TooLarge));
        assert_eq!(decode_with_limit(&huge, MAX_PIXELS), Err(PngError::TooLarge));
        // A limit of its own: 3 × 3 is 9 pixels
        let small = png(3, 3, 8, 0, 0, &[0, 1, 2, 3, 0, 4, 5, 6, 0, 7, 8, 9], &[]);
        assert_eq!(decode_with_limit(&small, 8), Err(PngError::TooLarge));
        assert_eq!(decode_with_limit(&small, 9).unwrap().rgba.chunks(4).map(|c| c[0]).collect::<Vec<_>>(), (1..=9).collect::<Vec<u8>>());
    }

    #[test]
    fn working_memory_is_counted_before_it_is_allocated() {
        // 4 × 2 RGBA: 2 rows of 1 + 16 bytes inflated (34), 32 bytes of RGBA, and the zlib data
        // of 2 + 5 + 34 + 4 bytes; decoding holds the inflated rows and the larger of the others
        let raw: Vec<u8> = (0..2).flat_map(|_| std::iter::once(0).chain([9u8; 16])).collect();
        let data = png(4, 2, 8, 6, 0, &raw, &[]);
        let need = 34 + 45;
        assert_eq!(decode_with_limits(&data, 64, need - 1), Err(PngError::TooLarge));
        assert_eq!(decode_with_limits(&data, 64, need).unwrap().rgba, vec![9; 32]);
        // Under the pixel limit, 8,192 a side of 16-bit RGBA needs 768 MiB, and 11,585 1 GiB
        assert_eq!(decode_with_limits(&png(8192, 8192, 16, 6, 0, &[], &[]), MAX_PIXELS, 1 << 29), Err(PngError::TooLarge));
        assert_eq!(decode_with_limits(&png(11585, 11585, 16, 6, 0, &[], &[]), u64::MAX, MAX_MEMORY), Err(PngError::TooLarge));
    }

    #[test]
    fn decoding_holds_the_inflated_rows_and_the_rgba_and_no_more() {
        // 64 × 64 16-bit RGBA, every row with the Up filter: 64 rows of 1 + 512 bytes inflated,
        // 16,384 bytes of RGBA, the zlib data a little larger than the rows
        let raw: Vec<u8> = (0..64).flat_map(|_| std::iter::once(2).chain([1u8; 512])).collect();
        let data = png(64, 64, 16, 6, 0, &raw, &[]);
        let need = raw.len() + raw.len() + 2 + 5 + 4;
        let (image, peak) = peak_of(|| decode(&data, 64).unwrap());
        // Row y's samples are y + 1 (each 0x0101 more than the row above), 8 bits their high byte
        assert_eq!(&image.rgba[63 * 256..63 * 256 + 4], &[64, 64, 64, 64]);
        // The rows unfiltered in place, and the compressed data let go before the RGBA is made;
        // a little more for the chunks' bookkeeping
        assert!(peak <= need + 1024, "{peak} bytes held at once, for {need}");
    }

    #[test]
    fn compressed_data_in_many_chunks_is_held_once_at_its_size() {
        // 32 × 32 16-bit RGBA, 8,224 bytes inflated in a stored block, its zlib data (8,235 bytes, more than the
        // RGBA) split into chunks of 100: gathered as they came, the copy grew to 12,800 bytes before the budget
        // was checked
        let raw: Vec<u8> = (0..32).flat_map(|y| std::iter::once(0).chain([y as u8; 256])).collect();
        let whole = png(32, 32, 16, 6, 0, &raw, &[]);
        // The IDAT chunk's body is after the signature, the header (25 bytes) and its own length and kind
        let start = 8 + 25 + 8;
        let len = u32::from_be_bytes(whole[33..37].try_into().unwrap()) as usize;
        let z = &whole[start..start + len];
        let mut data = whole[..33].to_vec();
        for part in z.chunks(100) {
            data.extend_from_slice(&(part.len() as u32).to_be_bytes());
            data.extend_from_slice(b"IDAT");
            data.extend_from_slice(part);
            data.extend_from_slice(&[0; 4]);
        }
        data.extend_from_slice(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0, 0, 0, 0]);
        let need = raw.len() + len.max(32 * 32 * 4);
        assert_eq!(len, 8235);
        let (image, peak) = peak_of(|| decode_with_limits(&data, MAX_PIXELS, need as u64).unwrap());
        assert_eq!(&image.rgba[31 * 128..31 * 128 + 4], &[31, 31, 31, 31]);
        assert!(peak <= need + 1024, "{peak} bytes held at once, for {need}");
        assert_eq!(decode_with_limits(&data, MAX_PIXELS, need as u64 - 1), Err(PngError::TooLarge));
    }

    #[test]
    fn chunk_lengths_past_what_can_be_counted_are_refused() {
        assert_eq!(chunk_end(13, 5), Some(26));
        assert_eq!(chunk_end(usize::MAX - 8, 1), None);
        assert_eq!(chunk_end(usize::MAX - 20, u32::MAX), None);
        // A chunk whose length runs past the file
        let mut data = png(1, 1, 8, 0, 0, &[0, 0], &[]);
        data[33..37].copy_from_slice(&0xffff_fff8u32.to_be_bytes());
        assert_eq!(decode(&data, 64), Err(PngError::Truncated));
    }

    #[test]
    fn sizes_too_large_to_count_are_refused() {
        let h = Header { width: u32::MAX, height: u32::MAX, depth: 16, color: 6, interlaced: true };
        assert_eq!(h.raw_bytes(), None);
        let data = png(u32::MAX, u32::MAX, 16, 6, 1, &[], &[]);
        assert_eq!(decode_with_limits(&data, u64::MAX, u64::MAX), Err(PngError::TooLarge));
    }

    #[test]
    fn tiny_interlaced_images_skip_their_empty_passes() {
        // 1 × 1 has only the first pass; 3 × 2 has passes 1, 4 (x 2), 6 (x 1) and 7 (row 1)
        let one = png(1, 1, 8, 0, 1, &[0, 77], &[]);
        assert_eq!(decode(&one, 64).unwrap().rgba, vec![77, 77, 77, 255]);
        let raw = [0, 1, 0, 3, 0, 2, 0, 4, 5, 6];
        let image = decode(&png(3, 2, 8, 0, 1, &raw, &[]), 64).unwrap();
        assert_eq!(image.rgba.chunks(4).map(|c| c[0]).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn the_header_comes_first_and_once_with_methods_png_has() {
        let ok = png(1, 1, 8, 0, 0, &[0, 0], &[]);
        assert!(decode(&ok, 64).is_ok());
        let mut ihdr = 1u32.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&1u32.to_be_bytes());
        ihdr.extend_from_slice(&[16, 6, 0, 0, 0]);
        assert_eq!(decode(&png(1, 1, 8, 0, 0, &[0, 0], &[(b"IHDR", &ihdr)]), 64), Err(PngError::Invalid("IHDR not first, or twice")));
        // A chunk before the header
        let mut before = ok.clone();
        before.splice(8..8, [0, 0, 0, 0, b't', b'E', b'X', b't', 0, 0, 0, 0]);
        assert_eq!(decode(&before, 64), Err(PngError::Invalid("IHDR not first, or twice")));
        // Interlace method 2, filter method 1, compression method 1
        for at in [28, 27, 26] {
            let mut bad = ok.clone();
            bad[at] += if at == 28 { 2 } else { 1 };
            assert_eq!(decode(&bad, 64), Err(PngError::Invalid("compression, filter or interlace method")), "byte {at}");
        }
    }

    #[test]
    fn data_making_more_than_the_rows_need_shows_as_pillow_shows_it() {
        // 4 × 4 RGB, every pixel (200, 10, 10), its data inflating to 20 bytes more than its rows
        let image = decode(&fixture("extra.png"), 64).unwrap();
        assert_eq!(image.rgba, [200, 10, 10, 255].repeat(16));
        // In stored blocks too, with a block wholly past the rows, and within the budget of its rows
        let raw: Vec<u8> = [&[0, 1, 2, 3][..], &[0, 4, 5, 6], &[9; 70_000]].concat();
        let data = png(3, 2, 8, 0, 0, &raw, &[]);
        assert_eq!(decode(&data, 64).unwrap().rgba.chunks(4).map(|c| c[0]).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5, 6]);
        // Too little data is still cut off
        assert_eq!(decode(&png(3, 2, 8, 0, 0, &raw[..7], &[]), 64), Err(PngError::Truncated));
    }

    #[test]
    fn palette_indexes_past_the_palette_are_black_as_in_pillow() {
        // 2 × 1, a palette of red alone, indexes 0 and 5
        assert_eq!(decode(&fixture("palette_index.png"), 64).unwrap().rgba, vec![255, 0, 0, 255, 0, 0, 0, 255]);
        // At 2 bits, indexes 0 to 3 with 2 entries
        let image = decode(&png(4, 1, 2, 3, 0, &[0, 0b00_01_10_11], &[(b"PLTE", &[1, 2, 3, 4, 5, 6])]), 64).unwrap();
        assert_eq!(image.rgba, [[1, 2, 3, 255], [4, 5, 6, 255], [0, 0, 0, 255], [0, 0, 0, 255]].concat());
    }

    /// A palette image with no palette, or with its palette only after the compressed data,
    /// is refused, as libpng refuses it: it was decoded as solid black (2026-12-03).
    #[test]
    fn a_palette_image_without_a_palette_before_its_data_is_refused() {
        let none = png(1, 1, 8, 3, 0, &[0, 0], &[]);
        assert_eq!(decode(&none, 64), Err(PngError::Invalid("no palette")));
        let late = with_after_idat(png(1, 1, 8, 3, 0, &[0, 0], &[]), b"PLTE", &[255, 0, 0]);
        assert_eq!(decode(&late, 64), Err(PngError::Invalid("no palette")));
        // (Other colour types need none)
        assert!(decode(&png(1, 1, 8, 0, 0, &[0, 9], &[]), 64).is_ok());
    }

    #[test]
    fn palettes_of_a_wrong_length_are_refused() {
        let indexed = |plte: &[u8]| decode(&png(1, 1, 8, 3, 0, &[0, 0], &[(b"PLTE", plte)]), 64);
        assert_eq!(indexed(&[1, 2, 3]).unwrap().rgba, vec![1, 2, 3, 255]);
        assert_eq!(indexed(&[1, 2, 3, 4]), Err(PngError::Invalid("palette length")));
        assert_eq!(indexed(&[]), Err(PngError::Invalid("palette length")));
        assert_eq!(indexed(&[0; 257 * 3]), Err(PngError::Invalid("palette length")));
    }

    /// `png` with `after` put after its compressed data, before IEND.
    fn with_after_idat(file: Vec<u8>, kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let (head, iend) = file.split_at(file.len() - 12);
        let mut out = head.to_vec();
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(iend);
        out
    }

    #[test]
    fn trns_chunks_libpng_ignores_are_ignored() {
        const RED: [u8; 4] = [255, 0, 0, 255];
        const GREEN: [u8; 4] = [0, 255, 0, 255];
        let plte: (&[u8; 4], &[u8]) = (b"PLTE", &[255, 0, 0, 0, 255, 0]);
        let indexed = |chunks: &[(&[u8; 4], &[u8])]| decode(&png(2, 1, 8, 3, 0, &[0, 0, 1], chunks), 64).unwrap().rgba;
        let grey = |chunks: &[(&[u8; 4], &[u8])]| decode(&png(2, 1, 8, 0, 0, &[0, 5, 6], chunks), 64).unwrap().rgba;
        let rgb = |chunks: &[(&[u8; 4], &[u8])]| decode(&png(2, 1, 8, 2, 0, &[0, 5, 6, 7, 1, 2, 3], chunks), 64).unwrap().rgba;
        // An alpha for each palette entry or fewer, 2 bytes for grey and 6 for RGB, are used
        assert_eq!(indexed(&[plte, (b"tRNS", &[0])]), [[255, 0, 0, 0], GREEN].concat());
        assert_eq!(grey(&[(b"tRNS", &[0, 5])]), [[5, 5, 5, 0], [6, 6, 6, 255]].concat());
        assert_eq!(rgb(&[(b"tRNS", &[0, 5, 0, 6, 0, 7])]), [[5, 6, 7, 0], [1, 2, 3, 255]].concat());
        // More alphas than the palette has, before the palette, or other lengths are ignored, as
        // libpng ignores them
        let opaque = [RED, GREEN].concat();
        assert_eq!(indexed(&[plte, (b"tRNS", &[0, 128, 7])]), opaque);
        assert_eq!(indexed(&[(b"tRNS", &[0]), plte]), opaque);
        assert_eq!(grey(&[(b"tRNS", &[0, 5, 0, 0])]), [[5, 5, 5, 255], [6, 6, 6, 255]].concat());
        assert_eq!(rgb(&[(b"tRNS", &[0, 5, 0, 6, 0, 7, 0, 0])]), [[5, 6, 7, 255], [1, 2, 3, 255]].concat());
        // A palette of 3 at 1 bit has the 2 entries the depth can index, so 3 alphas are too many
        let one_bit = png(2, 1, 1, 3, 0, &[0, 0b0100_0000], &[(b"PLTE", &[255, 0, 0, 0, 255, 0, 0, 0, 255]), (b"tRNS", &[0, 0, 0])]);
        assert_eq!(decode(&one_bit, 64).unwrap().rgba, opaque);
        // The first valid one is kept; one ignored doesn't stop a later one
        assert_eq!(grey(&[(b"tRNS", &[0, 5]), (b"tRNS", &[0, 6])]), [[5, 5, 5, 0], [6, 6, 6, 255]].concat());
        assert_eq!(grey(&[(b"tRNS", &[0, 5, 0]), (b"tRNS", &[0, 6])]), [[5, 5, 5, 255], [6, 6, 6, 0]].concat());
        // After the compressed data, neither a tRNS chunk nor a palette changes the picture
        let after = with_after_idat(png(2, 1, 8, 3, 0, &[0, 0, 1], &[plte]), b"tRNS", &[0]);
        assert_eq!(decode(&after, 64).unwrap().rgba, opaque);
        let after = with_after_idat(png(2, 1, 8, 3, 0, &[0, 0, 1], &[plte]), b"PLTE", &[1, 2, 3, 4, 5, 6]);
        assert_eq!(decode(&after, 64).unwrap().rgba, opaque);
    }

    #[test]
    fn transparent_keys_are_masked_to_the_bit_depth_as_libpng_masks_them() {
        // The files of the review: a grey key of 0x0105 at 8 bits is 5, an RGB key's samples likewise, and a
        // 2-bit key of 0x0101 is 1, which libpng (and Pillow, but at 2 bits) shows transparent
        let grey = decode(&png(2, 1, 8, 0, 0, &[0, 5, 6], &[(b"tRNS", &[1, 5])]), 64).unwrap();
        assert_eq!(grey.rgba, [[5, 5, 5, 0], [6, 6, 6, 255]].concat());
        let rgb = decode(&png(2, 1, 8, 2, 0, &[0, 5, 6, 7, 1, 2, 3], &[(b"tRNS", &[1, 5, 0, 6, 0x80, 7])]), 64).unwrap();
        assert_eq!(rgb.rgba, [[5, 6, 7, 0], [1, 2, 3, 255]].concat());
        let grey2 = decode(&png(2, 1, 2, 0, 0, &[0, 0b0100_0000], &[(b"tRNS", &[1, 1])]), 64).unwrap();
        assert_eq!(grey2.rgba, [[85, 85, 85, 0], [0, 0, 0, 255]].concat());
        // At 16 bits, every bit counts
        let grey16 = decode(&png(2, 1, 16, 0, 0, &[0, 0, 5, 1, 5], &[(b"tRNS", &[1, 5])]), 64).unwrap();
        assert_eq!(grey16.rgba, [[0, 0, 0, 255], [1, 1, 1, 0]].concat());
    }

    #[test]
    fn a_second_palette_is_ignored() {
        // The first palette, with the alpha a tRNS chunk gave it, is kept: neither the second palette's colours
        // nor its being opaque replace it
        let file = png(2, 1, 8, 3, 0, &[0, 0, 1], &[(b"PLTE", &[255, 0, 0, 0, 255, 0]), (b"tRNS", &[0]), (b"PLTE", &[0, 0, 255, 255, 255, 255])]);
        assert_eq!(decode(&file, 64).unwrap().rgba, [[255, 0, 0, 0], [0, 255, 0, 255]].concat());
    }

    #[test]
    fn a_bad_palette_in_an_image_that_has_none_is_ignored() {
        // As libpng ignores it, warning that it's "ignored in grayscale PNG"
        let file = png(2, 1, 8, 0, 0, &[0, 5, 6], &[(b"PLTE", &[1, 2, 3, 4])]);
        assert_eq!(decode(&file, 64).unwrap().rgba, [[5, 5, 5, 255], [6, 6, 6, 255]].concat());
    }

    #[test]
    fn too_large_or_not_a_png_is_refused() {
        assert_eq!(decode(&fixture("rgba.png"), 2), Err(PngError::TooLarge));
        assert_eq!(decode(b"GIF89a....", 64), Err(PngError::NotPng));
    }
}
