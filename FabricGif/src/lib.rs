//! # Fabric GIF
//!
//! Decodes GIF images to RGBA, with its own LZW and no dependencies, for Fabric UI's file
//! previews. [`decode`] gives a GIF's first frame, and [`decode_frames`] every frame of an
//! animation, each drawn onto the whole canvas, with its delay.
//!
//! It reads:
//!
//! - GIF87a and GIF89a, with global and local colour tables, interlaced frames, and frames
//!   smaller than the canvas, anywhere on it. The canvas takes in the first frame, as browsers
//!   and Pillow make it, so a first frame past the logical screen (or a screen of 0 × 0) shows
//!   whole; later frames are clipped to it.
//! - Transparency, and animation: each frame's delay, what happens to it before the next one
//!   (left, cleared to transparent, or put back as it was), and the loop count of a
//!   `NETSCAPE2.0` (or `ANIMEXTS1.0`) extension.
//! - LZW at every code size (0 to 12, as Pillow reads them), including a full table with no
//!   clear code after it.
//!
//! Frames are drawn as browsers draw them, rather than as GIF89a's text describes: the canvas
//! starts transparent, and a frame cleared "to the background" is cleared to transparent, not
//! to the background colour, which browsers ignore and [`Animation`] doesn't keep. Delays are
//! as the file gives them (browsers show a delay under 20 ms as 100 ms, which is left to the
//! caller). Comments, plain text extensions and other application extensions are skipped, and
//! the pixel aspect ratio is ignored.
//!
//! Damaged files decode as far as they can, as browsers show them: a frame whose compressed
//! data stops early or goes wrong keeps what it decoded, leaving the rest as it was, and once
//! one frame is complete, a file that's cut off or has a block GIF doesn't have ends the
//! animation there. An index past the end of the colour table (or with no colour table) is
//! opaque black.
//!
//! Input is untrusted: a canvas or frame over [`MAX_PIXELS`] pixels, and animations whose
//! frames come to more than [`MAX_ANIMATION_PIXELS`] (each counted as the whole canvas and
//! [`FRAME_RECORD_PIXELS`] more), or that would make LZW decode more pixels than that, are
//! refused before anything is allocated or decoded for them. Only the pixels of a frame that
//! can reach the canvas are decoded, and decoding never reads past the data or loops without
//! moving through it.
//!
//! The rule every Fabric image decoder keeps (JPEG, PNG, GIF and WebP): the work decoding does is
//! at most a constant times the bytes of input and the pixels of output, and the memory it holds at
//! once is at most a budget worked out before anything is allocated. Here the memory is the frames
//! returned and the canvas, each charged as the whole canvas and [`FRAME_RECORD_PIXELS`] more
//! before the frame is read, under [`MAX_ANIMATION_PIXELS`]; the area a frame disposed of with
//! "restore" keeps, charged there too; and one frame's colour indexes at a time, charged to the
//! LZW budget before they're decoded. The work of a frame is its data, the pixels it draws and its
//! copy of the canvas: it shares the global colour table rather than copying it, and its LZW table
//! holds only the entries its codes make.

mod lzw;

use std::fmt;

/// A decoded image: `width × height` RGBA pixels, row by row, not premultiplied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// One frame of an animation: the whole canvas, as it shows while the frame does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// `width × height` RGBA pixels of the [`Animation`], not premultiplied.
    pub rgba: Vec<u8>,
    /// How long the frame shows, in milliseconds, as the file gives it (in hundredths of a
    /// second); 0 when it gives none.
    pub delay_ms: u32,
}

/// Every frame of a GIF, each drawn onto the canvas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Animation {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<Frame>,
    /// The `NETSCAPE2.0` extension's loop count: `Some(0)` to loop forever, `Some(n)` to repeat
    /// `n` times, and `None` when there's no such extension, so the animation plays once.
    pub loop_count: Option<u16>,
}

/// Why a GIF couldn't be decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GifError {
    /// The data doesn't start with `GIF87a` or `GIF89a`.
    NotGif,
    /// The data ended before the first frame did.
    Truncated,
    /// Something GIF doesn't allow, before the first frame was complete.
    Invalid(&'static str),
    /// The canvas or a frame is over the pixel limit, or the frames together are.
    TooLarge,
}

impl fmt::Display for GifError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GifError::NotGif => write!(f, "not a GIF image"),
            GifError::Truncated => write!(f, "the GIF image ends too soon"),
            GifError::Invalid(what) => write!(f, "invalid GIF image: {what}"),
            GifError::TooLarge => write!(f, "the GIF image is too large"),
        }
    }
}

impl std::error::Error for GifError {}

/// The most pixels [`decode`] and [`decode_frames`] accept in the canvas or in a frame: 64
/// megapixels, 256 MB as RGBA.
pub const MAX_PIXELS: u64 = 1 << 26;

/// The most pixels [`decode_frames`] returns over all of an animation's frames together, each
/// a whole canvas and [`FRAME_RECORD_PIXELS`] more: 128 megapixels, 512 MB as RGBA. It is also
/// the most pixels LZW decodes over all the frames, since a frame may be much larger than the
/// canvas.
pub const MAX_ANIMATION_PIXELS: u64 = 1 << 27;

/// What each frame costs of the animation's budget beyond its canvas: 128 bytes, as pixels of
/// 4 bytes, for its [`Frame`], room in the list of frames, and the allocator's own bookkeeping,
/// so millions of frames of a tiny canvas can't take more memory than the budget says.
pub const FRAME_RECORD_PIXELS: u64 = 32;

/// Decodes a GIF's first frame (the whole image, for one that isn't animated).
pub fn decode(data: &[u8]) -> Result<Image, GifError> {
    decode_with_limit(data, MAX_PIXELS)
}

/// Decodes a GIF's first frame, refusing a canvas or frame of more than `max_pixels` pixels.
pub fn decode_with_limit(data: &[u8], max_pixels: u64) -> Result<Image, GifError> {
    let mut animation = read(data, max_pixels, u64::MAX, 1)?;
    let frame = animation.frames.swap_remove(0);
    Ok(Image { width: animation.width, height: animation.height, rgba: frame.rgba })
}

/// Decodes every frame of a GIF (one, for a GIF that isn't animated).
pub fn decode_frames(data: &[u8]) -> Result<Animation, GifError> {
    decode_frames_with_limit(data, MAX_PIXELS, MAX_ANIMATION_PIXELS)
}

/// Decodes every frame of a GIF, refusing a canvas or frame of more than `max_pixels` pixels,
/// or frames of more than `max_animation_pixels` pixels together (each the canvas and
/// [`FRAME_RECORD_PIXELS`] more), or LZW data that would decode more pixels than that.
pub fn decode_frames_with_limit(data: &[u8], max_pixels: u64, max_animation_pixels: u64) -> Result<Animation, GifError> {
    read(data, max_pixels, max_animation_pixels, usize::MAX)
}

/// Reads through the data, never past its end.
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], GifError> {
        let bytes = self.data.get(self.at..self.at.saturating_add(n)).ok_or(GifError::Truncated)?;
        self.at += n;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8, GifError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, GifError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    /// The next sub-block's bytes, or `None` at the empty block that ends them.
    fn sub_block(&mut self) -> Result<Option<&'a [u8]>, GifError> {
        let n = self.u8()? as usize;
        if n == 0 { Ok(None) } else { self.take(n).map(Some) }
    }

    /// The bytes of the sub-blocks that come next, read where they are rather than joined.
    fn data_blocks(&mut self) -> DataBlocks<'_, 'a> {
        DataBlocks { reader: self, left: 0, end: None, any: false }
    }

    fn skip_sub_blocks(&mut self) -> Result<(), GifError> {
        while self.sub_block()?.is_some() {}
        Ok(())
    }

    /// A colour table of `2^(bits + 1)` entries, as RGBA.
    fn palette(&mut self, bits: u8) -> Result<Vec<[u8; 4]>, GifError> {
        let n = 2usize << bits;
        Ok(self.take(n * 3)?.as_chunks::<3>().0.iter().map(|&[r, g, b]| [r, g, b, 255]).collect())
    }
}

/// The bytes of a run of sub-blocks, up to the empty one that ends them, read in place, so what
/// a frame or an extension costs doesn't grow with how much data it has.
struct DataBlocks<'r, 'a> {
    reader: &'r mut Reader<'a>,
    /// Bytes left in the sub-block being read.
    left: usize,
    /// Once the run is over: true when the empty block ended it, false when the data ran out.
    end: Option<bool>,
    /// Whether any of its bytes were there.
    any: bool,
}

impl DataBlocks<'_, '_> {
    /// Reads the next sub-block's size, or gives `None` once the run is over.
    fn start_block(&mut self) -> Option<()> {
        if self.end.is_some() {
            return None;
        }
        match self.reader.u8() {
            Ok(0) => self.end = Some(true),
            Ok(n) => self.left = n as usize,
            Err(_) => self.end = Some(false),
        }
        self.end.is_none().then_some(())
    }

    /// Moves past the rest of the run without reading it, returning whether it was all there.
    fn finish(&mut self) -> bool {
        loop {
            let available = self.left.min(self.reader.data.len().saturating_sub(self.reader.at));
            self.reader.at += available;
            self.any |= available > 0;
            if available < self.left {
                self.end = Some(false);
            }
            self.left = 0;
            if self.start_block().is_none() {
                return self.end == Some(true);
            }
        }
    }
}

impl Iterator for DataBlocks<'_, '_> {
    type Item = u8;

    fn next(&mut self) -> Option<u8> {
        while self.left == 0 {
            self.start_block()?;
        }
        match self.reader.u8() {
            Ok(byte) => {
                self.left -= 1;
                self.any = true;
                Some(byte)
            }
            Err(_) => {
                (self.left, self.end) = (0, Some(false));
                None
            }
        }
    }

    /// At most what's left of the data.
    fn size_hint(&self) -> (usize, Option<usize>) {
        let rest = if self.end.is_some() { 0 } else { self.reader.data.len().saturating_sub(self.reader.at) };
        (0, Some(rest))
    }
}

/// What the graphic control extension says about the frame after it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Control {
    /// 2 clears the frame's area to transparent before the next frame, 3 puts back what was
    /// there; any other value leaves it.
    disposal: u8,
    transparent: Option<u8>,
    /// In hundredths of a second.
    delay: u16,
}

impl Control {
    fn parse(body: &[u8]) -> Option<Control> {
        let &[flags, lo, hi, index, ..] = body else {
            return None;
        };
        Some(Control { disposal: (flags >> 2) & 7, transparent: (flags & 1 == 1).then_some(index), delay: u16::from_le_bytes([lo, hi]) })
    }
}

/// The order an interlaced frame's rows come in: rows 0, 8, 16, ... first, then 4, 12, ...,
/// then 2, 6, ..., then the odd rows.
fn interlaced_rows(height: usize) -> impl Iterator<Item = usize> {
    INTERLACE_PASSES.iter().flat_map(move |&(start, step)| (start..height).step_by(step))
}

/// Where each pass of an interlaced frame starts, and its step.
const INTERLACE_PASSES: [(usize, usize); 4] = [(0, 8), (4, 8), (2, 4), (1, 2)];

/// How many rows of a frame `height` rows high come up to and including the last of its first
/// `below` rows, in the order they're stored: worked out from the passes, without going through
/// rows that won't be decoded.
fn rows_to_decode(height: usize, below: usize, interlaced: bool) -> usize {
    let below = below.min(height);
    if !interlaced {
        return below;
    }
    let (mut before, mut count) = (0, 0);
    for &(start, step) in &INTERLACE_PASSES {
        // A later pass with a row above `below` ends after every row of the passes before it
        if start < below {
            count = before + (below - 1 - start) / step + 1;
        }
        before += height.saturating_sub(start).div_ceil(step);
    }
    count
}

/// A rectangle on the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Area {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

/// One frame read from the file, before it's drawn.
struct Picture<'p> {
    width: usize,
    /// One colour index per pixel, in the order the rows come, up to the last pixel on the
    /// canvas (fewer when the data ended early).
    indexes: Vec<u8>,
    /// The frame row each row of `indexes` is.
    rows: Vec<usize>,
    /// Its own colour table, or the global one, which isn't copied for each frame.
    palette: &'p [[u8; 4]],
    control: Control,
}

/// Draws frames onto the canvas in turn.
struct Canvas {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
    /// What happens before the next frame: the last frame's disposal and area on the canvas,
    /// and for disposal 3 that area's pixels from before it, row by row.
    pending: Option<(u8, Area, Option<Vec<u8>>)>,
}

impl Canvas {
    /// A frame's area, clipped to the canvas: empty when none of it is on the canvas.
    fn area(&self, left: usize, top: usize, width: usize, height: usize) -> Area {
        let (x, y) = (left.min(self.width), top.min(self.height));
        Area { x, y, width: width.min(self.width - x), height: height.min(self.height - y) }
    }

    /// The byte range of row `y` of `area` in the canvas.
    fn row(&self, area: Area, y: usize) -> std::ops::Range<usize> {
        let at = ((area.y + y) * self.width + area.x) * 4;
        at..at + area.width * 4
    }

    fn draw(&mut self, picture: &Picture, area: Area) {
        match self.pending.take() {
            Some((2, last, _)) => {
                for y in 0..last.height {
                    let row = self.row(last, y);
                    self.rgba[row].fill(0);
                }
            }
            Some((3, last, Some(before))) => {
                for (y, line) in before.chunks_exact(last.width * 4).enumerate() {
                    let row = self.row(last, y);
                    self.rgba[row].copy_from_slice(line);
                }
            }
            _ => {}
        }
        let (x0, y0) = (area.x, area.y);
        let before = (picture.control.disposal == 3 && area.width > 0).then(|| {
            let mut kept = Vec::with_capacity(area.width * area.height * 4);
            for y in 0..area.height {
                kept.extend_from_slice(&self.rgba[self.row(area, y)]);
            }
            kept
        });
        if picture.width > 0 {
            for (line, &py) in picture.indexes.chunks(picture.width).zip(&picture.rows) {
                if py >= area.height {
                    continue;
                }
                for (px, &index) in line.iter().enumerate().take(area.width) {
                    if picture.control.transparent == Some(index) {
                        continue;
                    }
                    let colour = picture.palette.get(index as usize).copied().unwrap_or([0, 0, 0, 255]);
                    let at = ((y0 + py) * self.width + x0 + px) * 4;
                    self.rgba[at..at + 4].copy_from_slice(&colour);
                }
            }
        }
        self.pending = Some((picture.control.disposal, area, before));
    }
}

/// Reads a GIF block by block, drawing frames as they come.
struct Decoder<'a> {
    reader: Reader<'a>,
    global: Vec<[u8; 4]>,
    canvas: Canvas,
    /// Every frame drawn before the last, which is the canvas itself until the next is drawn, so
    /// the canvas costs no more than a frame.
    frames: Vec<Frame>,
    /// The delay of the frame on the canvas, once one is drawn.
    shown: Option<u32>,
    loop_count: Option<u16>,
    /// The graphic control extension waiting for the next frame.
    control: Control,
    max_pixels: u64,
    /// Pixels left for frames to come, under the animation's limit.
    pixels_left: u64,
    /// Pixels LZW may still decode, under the animation's limit.
    decode_left: u64,
}

impl Decoder<'_> {
    /// Reads the next block, returning false at the trailer.
    fn block(&mut self) -> Result<bool, GifError> {
        match self.reader.u8()? {
            0x21 => self.extension()?,
            0x2c => self.frame()?,
            0x3b => return Ok(false),
            _ => return Err(GifError::Invalid("block type")),
        }
        Ok(true)
    }

    fn extension(&mut self) -> Result<(), GifError> {
        match self.reader.u8()? {
            0xf9 => {
                // Its four bytes are read where they are, and anything after them skipped
                let mut blocks = self.reader.data_blocks();
                let mut body = [0u8; 4];
                let n = body.iter_mut().zip(blocks.by_ref()).map(|(b, v)| *b = v).count();
                if !blocks.finish() {
                    return Err(GifError::Truncated);
                }
                self.control = Control::parse(&body[..n]).unwrap_or_default();
            }
            0xff => {
                // An empty first block ends the extension: there's nothing after it to read
                let Some(id) = self.reader.sub_block()? else { return Ok(()) };
                let looping = matches!(id, b"NETSCAPE2.0" | b"ANIMEXTS1.0");
                while let Some(block) = self.reader.sub_block()? {
                    if let (true, &[1, lo, hi, ..]) = (looping, block) {
                        self.loop_count = Some(u16::from_le_bytes([lo, hi]));
                    }
                }
            }
            _ => self.reader.skip_sub_blocks()?,
        }
        Ok(())
    }

    /// Reads the frame after an image descriptor, its colour table and its LZW data, and draws it.
    fn frame(&mut self) -> Result<(), GifError> {
        let canvas_pixels = self.canvas.width as u64 * self.canvas.height as u64;
        self.pixels_left = charge(self.pixels_left, canvas_pixels + FRAME_RECORD_PIXELS)?;
        let reader = &mut self.reader;
        let (left, top) = (reader.u16()? as usize, reader.u16()? as usize);
        let (width, height) = (reader.u16()? as usize, reader.u16()? as usize);
        let flags = reader.u8()?;
        if width as u64 * height as u64 > self.max_pixels {
            return Err(GifError::TooLarge);
        }
        let local = if flags & 0x80 != 0 { Some(reader.palette(flags & 7)?) } else { None };
        let min_size = reader.u8()?;
        // 0 and 12 are as Pillow (and giflib for 0, and browsers for 0) read them
        if min_size > 12 {
            return Err(GifError::Invalid("LZW code size"));
        }
        // Data cut off within its sub-blocks still draws what it holds, and then ends the
        // animation: with nothing at all, the frame is lost
        let rest = &reader.data[reader.at..];
        if rest.first().is_none_or(|&n| n > 0 && rest.len() < 2) {
            return Err(GifError::Truncated);
        }
        // Only the rows that reach the canvas are decoded, up to the last of them to come, and
        // a frame entirely off the canvas isn't decoded at all, yet still shows for its delay
        let area = self.canvas.area(left, top, width, height);
        let interlaced = flags & 0x40 != 0;
        let count = if area.width == 0 { 0 } else { rows_to_decode(height, area.height, interlaced) };
        let needed = (count as u64).checked_sub(1).map_or(0, |before| before * width as u64 + area.width as u64);
        // Charged before the rows are listed, so their list is never longer than what's charged
        self.decode_left = charge(self.decode_left, needed)?;
        let needed = needed as usize;
        let rows: Vec<usize> = if interlaced { interlaced_rows(height).take(count).collect() } else { (0..count).collect() };
        #[cfg(test)]
        tests::ROWS_LISTED.with(|listed| listed.set(listed.get() + rows.len()));
        let control = std::mem::take(&mut self.control);
        // Disposal 3 keeps the area's pixels from before the frame until the next one
        if control.disposal == 3 {
            self.pixels_left = charge(self.pixels_left, area.width as u64 * area.height as u64)?;
        }
        // LZW reads its codes across the sub-blocks where they are, and what it doesn't need,
        // all of it for a frame off the canvas, is skipped without being read
        let mut blocks = reader.data_blocks();
        let indexes = lzw::decode(&mut blocks, min_size, needed);
        let complete = blocks.finish();
        let picture = Picture { width, indexes, rows, palette: local.as_deref().unwrap_or(&self.global), control };
        if let Some(delay_ms) = self.shown.take() {
            self.frames.push(Frame { rgba: self.canvas.rgba.clone(), delay_ms });
        }
        self.canvas.draw(&picture, area);
        self.shown = Some(control.delay as u32 * 10);
        if complete { Ok(()) } else { Err(GifError::Truncated) }
    }
}

/// What's left of `budget` once `cost` is taken from it, or [`GifError::TooLarge`] when it
/// doesn't cover it.
fn charge(budget: u64, cost: u64) -> Result<u64, GifError> {
    budget.checked_sub(cost).ok_or(GifError::TooLarge)
}

/// The bytes of `width × height` RGBA pixels, if no more than `max` (`isize::MAX`, the most this
/// platform can allocate, 2 GiB on a 32-bit one).
fn rgba_len(width: u64, height: u64, max: u64) -> Option<usize> {
    let bytes = width.checked_mul(height)?.checked_mul(4)?;
    if bytes > max { None } else { usize::try_from(bytes).ok() }
}

/// Reads a GIF, drawing at most `max_frames` frames.
fn read(data: &[u8], max_pixels: u64, max_animation_pixels: u64, max_frames: usize) -> Result<Animation, GifError> {
    if data.len() < 6 || &data[..3] != b"GIF" || !matches!(&data[3..6], b"87a" | b"89a") {
        return Err(GifError::NotGif);
    }
    let mut reader = Reader { data, at: 6 };
    let (screen_width, screen_height) = (reader.u16()?, reader.u16()?);
    let flags = reader.u8()?;
    reader.take(2)?; // the background colour and pixel aspect ratio, which aren't used
    let global = if flags & 0x80 != 0 { reader.palette(flags & 7)? } else { Vec::new() };
    // The canvas takes in the first frame, as browsers and Pillow make it: a file whose screen is
    // smaller than its first frame (or 0 × 0) shows all of that frame
    let (width, height) = match first_frame_extent(reader.data, reader.at) {
        Some((right, bottom)) => (right.max(screen_width as u32), bottom.max(screen_height as u32)),
        None => (screen_width as u32, screen_height as u32),
    };
    if width == 0 || height == 0 {
        return Err(GifError::Invalid("canvas size"));
    }
    let pixels = width as u64 * height as u64;
    // Every frame is the whole canvas, so one over the animation's budget can't show even once
    if pixels > max_pixels || pixels.saturating_add(FRAME_RECORD_PIXELS) > max_animation_pixels {
        return Err(GifError::TooLarge);
    }
    let len = rgba_len(width as u64, height as u64, isize::MAX as u64).ok_or(GifError::TooLarge)?;
    let canvas = Canvas { width: width as usize, height: height as usize, rgba: vec![0; len], pending: None };
    let mut decoder = Decoder {
        reader,
        global,
        canvas,
        frames: Vec::new(),
        shown: None,
        loop_count: None,
        control: Control::default(),
        max_pixels,
        pixels_left: max_animation_pixels,
        decode_left: max_animation_pixels,
    };
    let mut result = Ok(());
    while decoder.frames.len() + usize::from(decoder.shown.is_some()) < max_frames {
        match decoder.block() {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => {
                result = Err(e);
                break;
            }
        }
    }
    let Decoder { mut frames, shown, canvas, loop_count, .. } = decoder;
    if let Some(delay_ms) = shown {
        frames.push(Frame { rgba: canvas.rgba, delay_ms });
    }
    match result {
        // A file cut off or damaged after its first frame ends the animation there, unless
        // its frames are over the limit
        Err(e) if frames.is_empty() || e == GifError::TooLarge => Err(e),
        _ if frames.is_empty() => Err(GifError::Invalid("no image")),
        _ => Ok(Animation { width, height, frames, loop_count }),
    }
}

/// Where the first frame's right and bottom edges are, from its image descriptor, reading the
/// blocks from `at` without drawing anything: `None` when there's no image descriptor to read.
fn first_frame_extent(data: &[u8], at: usize) -> Option<(u32, u32)> {
    let mut reader = Reader { data, at };
    loop {
        match reader.u8().ok()? {
            0x21 => {
                reader.u8().ok()?;
                reader.skip_sub_blocks().ok()?;
            }
            0x2c => {
                let (left, top) = (reader.u16().ok()? as u32, reader.u16().ok()? as u32);
                let (width, height) = (reader.u16().ok()? as u32, reader.u16().ok()? as u32);
                return Some((left + width, top + height));
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GIF of `width × height` with a 4-colour global table (black, red, green, blue), then
    /// `body`, then the trailer.
    fn gif(width: u16, height: u16, body: &[u8]) -> Vec<u8> {
        let mut out = b"GIF89a".to_vec();
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out.extend_from_slice(&[0x81, 0, 0, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255]);
        out.extend_from_slice(body);
        out.push(0x3b);
        out
    }

    /// A frame of 2-bit indexes, each written as a clear code and itself, so codes stay 3 bits.
    fn frame(x: u16, y: u16, w: u16, h: u16, flags: u8, indexes: &[u8]) -> Vec<u8> {
        let mut out = vec![0x2c];
        for v in [x, y, w, h] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&[flags, 2]);
        let (mut bytes, mut bits, mut count) = (Vec::new(), 0u32, 0);
        for code in indexes.iter().flat_map(|&i| [4, i as u32]).chain([5]) {
            bits |= code << count;
            count += 3;
            while count >= 8 {
                bytes.push(bits as u8);
                bits >>= 8;
                count -= 8;
            }
        }
        if count > 0 {
            bytes.push(bits as u8);
        }
        for block in bytes.chunks(255) {
            out.push(block.len() as u8);
            out.extend_from_slice(block);
        }
        out.push(0);
        out
    }

    fn control(disposal: u8, transparent: Option<u8>, delay: u16) -> Vec<u8> {
        let flags = (disposal << 2) | transparent.is_some() as u8;
        let [lo, hi] = delay.to_le_bytes();
        vec![0x21, 0xf9, 4, flags, lo, hi, transparent.unwrap_or(0), 0]
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const CLEAR: [u8; 4] = [0; 4];

    fn pixels(rgba: &[u8]) -> Vec<[u8; 4]> {
        rgba.chunks(4).map(|c| [c[0], c[1], c[2], c[3]]).collect()
    }

    #[test]
    fn interlaced_rows_come_in_four_passes() {
        assert_eq!(interlaced_rows(10).collect::<Vec<_>>(), vec![0, 8, 4, 2, 6, 1, 3, 5, 7, 9]);
        assert_eq!(interlaced_rows(1).collect::<Vec<_>>(), vec![0]);
    }

    #[test]
    fn only_the_rows_up_to_the_last_on_the_canvas_are_listed() {
        // As many as the full order holds up to its last row above `below`, for every size
        for height in 0..40 {
            for below in 0..=height + 2 {
                let all: Vec<usize> = interlaced_rows(height).collect();
                let expected = all.iter().rposition(|&y| y < below).map_or(0, |last| last + 1);
                assert_eq!(rows_to_decode(height, below, true), expected, "{height} rows, {below} on the canvas");
                assert_eq!(rows_to_decode(height, below, false), below.min(height));
            }
        }
        // A 65,535-row interlaced frame on a canvas one row high decodes its first row alone
        assert_eq!(rows_to_decode(65535, 1, true), 1);
        // and on one two rows high, the first pass to its row 1, the last pass's first
        assert_eq!(rows_to_decode(65535, 2, true), 8192 + 8192 + 16384 + 1);
    }

    thread_local! {
        /// How many rows frames have listed to be decoded, on this test's thread.
        pub(super) static ROWS_LISTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[test]
    fn a_tall_interlaced_frame_on_a_short_canvas_lists_only_the_rows_it_draws() {
        // After a first frame of 1 × 1, which the canvas is, 65,535 rows a frame: one row drawn,
        // so one listed, frame after frame
        let mut body = frame(0, 0, 1, 1, 0, &[2]);
        for _ in 0..3 {
            body.extend(frame(0, 0, 1, 65535, 0x40, &[1]));
        }
        ROWS_LISTED.with(|listed| listed.set(0));
        let animation = decode_frames(&gif(1, 1, &body)).unwrap();
        assert_eq!((animation.width, animation.height, animation.frames.len()), (1, 1, 4));
        assert_eq!(pixels(&animation.frames[3].rgba), vec![RED]);
        assert_eq!(ROWS_LISTED.with(|listed| listed.get()), 4);
    }

    #[test]
    fn a_frame_is_drawn_where_it_says_with_transparency() {
        let mut body = control(0, Some(0), 7);
        body.extend(frame(1, 0, 2, 2, 0, &[1, 0, 2, 3]));
        let image = decode(&gif(3, 2, &body)).unwrap();
        assert_eq!((image.width, image.height), (3, 2));
        assert_eq!(pixels(&image.rgba), vec![CLEAR, RED, CLEAR, CLEAR, GREEN, BLUE]);
        let animation = decode_frames(&gif(3, 2, &body)).unwrap();
        assert_eq!(animation.frames[0].delay_ms, 70);
        assert_eq!(animation.loop_count, None);
    }

    #[test]
    fn disposal_leaves_clears_or_puts_back_the_frame() {
        for (disposal, expected) in [(1, RED), (2, CLEAR), (3, BLUE)] {
            let mut body = frame(0, 0, 2, 1, 0, &[3, 3]);
            body.extend(control(disposal, None, 0));
            body.extend(frame(0, 0, 1, 1, 0, &[1]));
            body.extend(frame(1, 0, 1, 1, 0, &[2]));
            let animation = decode_frames(&gif(2, 1, &body)).unwrap();
            let shown: Vec<_> = animation.frames.iter().map(|f| pixels(&f.rgba)).collect();
            assert_eq!(shown, vec![vec![BLUE, BLUE], vec![RED, BLUE], vec![expected, GREEN]], "disposal {disposal}");
        }
    }

    #[test]
    fn the_netscape_extension_gives_the_loop_count() {
        let mut body = b"\x21\xff\x0bNETSCAPE2.0\x03\x01\x05\x00\x00".to_vec();
        body.extend(frame(0, 0, 1, 1, 0, &[1]));
        assert_eq!(decode_frames(&gif(1, 1, &body)).unwrap().loop_count, Some(5));
        // Another application's extension is skipped
        let mut body = b"\x21\xff\x0bXMP DataXMP\x03\x01\x05\x00\x00".to_vec();
        body.extend(frame(0, 0, 1, 1, 0, &[1]));
        assert_eq!(decode_frames(&gif(1, 1, &body)).unwrap().loop_count, None);
    }

    #[test]
    fn frames_off_the_canvas_are_clipped_and_short_data_keeps_what_it_has() {
        // Frames after the first, which the canvas takes in
        let first = frame(0, 0, 2, 1, 0, &[3, 3]);
        let body = [first.clone(), frame(1, 0, 2, 1, 0, &[1, 2])].concat();
        assert_eq!(pixels(&decode_frames(&gif(2, 1, &body)).unwrap().frames[1].rgba), vec![BLUE, RED]);
        let body = [first, frame(5, 5, 1, 1, 0, &[1])].concat();
        assert_eq!(pixels(&decode_frames(&gif(2, 1, &body)).unwrap().frames[1].rgba), vec![BLUE, BLUE]);
        // Data for one pixel of two
        let body = frame(0, 0, 2, 1, 0, &[3]);
        assert_eq!(pixels(&decode(&gif(2, 1, &body)).unwrap().rgba), vec![BLUE, CLEAR]);
        // Interlaced, three rows with only the first two passes' rows (0, then 2)
        let body = frame(0, 0, 1, 3, 0x40, &[2, 3]);
        assert_eq!(pixels(&decode(&gif(1, 3, &body)).unwrap().rgba), vec![GREEN, CLEAR, BLUE]);
    }

    #[test]
    fn a_damaged_file_after_a_frame_ends_the_animation() {
        let mut body = frame(0, 0, 1, 1, 0, &[1]);
        body.extend([0x99, 1, 2, 3]);
        assert_eq!(decode_frames(&gif(1, 1, &body)).unwrap().frames.len(), 1);
        let mut cut = gif(1, 1, &frame(0, 0, 1, 1, 0, &[1]));
        cut.pop();
        assert_eq!(decode_frames(&cut).unwrap().frames.len(), 1);
        cut.truncate(cut.len() - 3);
        assert_eq!(decode_frames(&cut), Err(GifError::Truncated));
    }

    #[test]
    fn data_cut_off_within_its_sub_blocks_keeps_the_pixels_it_has() {
        // Two pixels in one sub-block of two bytes: the first byte holds the first pixel
        let whole = gif(2, 1, &frame(0, 0, 2, 1, 0, &[1, 2]));
        // Cut off before the empty block that ends the data, then within the sub-block
        let before_end = &whole[..whole.len() - 2];
        assert_eq!(pixels(&decode(before_end).unwrap().rgba), vec![RED, GREEN]);
        let within = &whole[..whole.len() - 3];
        assert_eq!(pixels(&decode(within).unwrap().rgba), vec![RED, CLEAR]);
        // The animation ends with that frame
        let mut two = frame(0, 0, 2, 1, 0, &[3, 3]);
        two.extend(frame(0, 0, 2, 1, 0, &[1, 2]));
        let two = gif(2, 1, &two);
        let animation = decode_frames(&two[..two.len() - 3]).unwrap();
        let shown: Vec<_> = animation.frames.iter().map(|f| pixels(&f.rgba)).collect();
        assert_eq!(shown, vec![vec![BLUE, BLUE], vec![RED, BLUE]]);
    }

    #[test]
    fn canvas_sizes_are_checked_before_the_canvas_is_made() {
        // A canvas over the animation's budget is refused at the header, before any frame
        let one = 4 + FRAME_RECORD_PIXELS;
        assert_eq!(decode_frames_with_limit(&gif(2, 2, &[]), 4, one - 1), Err(GifError::TooLarge));
        assert_eq!(decode_frames_with_limit(&gif(2, 2, &[]), 4, one), Err(GifError::Invalid("no image")));
        // The canvas's bytes must fit what the platform can allocate, which on a 32-bit one a
        // raised limit could pass: 65,535 × 65,535 × 4 is over 2^32
        assert_eq!(rgba_len(3, 2, 24), Some(24));
        assert_eq!(rgba_len(3, 2, 23), None);
        assert_eq!(rgba_len(65_535, 65_535, u32::MAX as u64), None);
        assert_eq!(rgba_len(u64::MAX, 2, u64::MAX), None);
    }

    #[test]
    fn every_frame_is_charged_for_its_record() {
        // Frames of a 1-pixel canvas with no pixels of their own still cost their records, so
        // millions of them can't pass a budget their pixels alone would
        let body: Vec<u8> = (0..10).flat_map(|_| frame(0, 0, 0, 0, 0, &[])).collect();
        let ten = 10 * (1 + FRAME_RECORD_PIXELS);
        assert_eq!(decode_frames_with_limit(&gif(1, 1, &body), 1, ten - 1), Err(GifError::TooLarge));
        assert_eq!(decode_frames_with_limit(&gif(1, 1, &body), 100, ten).unwrap().frames.len(), 10);
    }

    #[test]
    fn frames_are_charged_for_the_pixels_lzw_decodes() {
        // A canvas 1 pixel wide (its first frame's 2 pixels) and a frame 100 wide: its second
        // row's pixel on the canvas is the 101st decoded, which a budget for the canvas alone
        // would let through again and again
        let first = frame(0, 0, 1, 2, 0, &[3, 3]);
        let wide = frame(0, 0, 100, 2, 0, &[[1; 100], [2; 100]].concat());
        let animation = gif(1, 2, &[first.clone(), wide.clone()].concat());
        assert_eq!(decode_frames_with_limit(&animation, 200, 102), Err(GifError::TooLarge));
        let shown = decode_frames_with_limit(&animation, 200, 103).unwrap();
        assert_eq!(pixels(&shown.frames[1].rgba), vec![RED, GREEN]);
        let three = gif(1, 2, &[first, wide.clone(), wide.clone(), wide].concat());
        assert_eq!(decode_frames_with_limit(&three, 200, 304), Err(GifError::TooLarge));
        assert_eq!(decode_frames_with_limit(&three, 200, 305).unwrap().frames.len(), 4);
    }

    #[test]
    fn frames_off_the_canvas_are_not_decoded_but_keep_their_timing_and_disposal() {
        // A red frame cleared after it, a large frame wholly off the canvas, then a green one
        let mut body = control(2, None, 10);
        body.extend(frame(0, 0, 1, 1, 0, &[1]));
        body.extend(control(3, None, 30));
        body.extend(frame(2, 2, 300, 300, 0, &[3; 90_000]));
        body.extend(control(0, None, 50));
        body.extend(frame(0, 0, 1, 1, 0, &[2]));
        // Three frames' canvases and records, and 2 pixels decoded: none of the large frame's
        let budget = 3 * (1 + FRAME_RECORD_PIXELS);
        let animation = decode_frames_with_limit(&gif(1, 1, &body), MAX_PIXELS, budget).unwrap();
        let shown: Vec<_> = animation.frames.iter().map(|f| (pixels(&f.rgba), f.delay_ms)).collect();
        assert_eq!(shown, vec![(vec![RED], 100), (vec![CLEAR], 300), (vec![GREEN], 500)]);
    }

    /// `frame`'s data again, one byte to a sub-block.
    fn in_one_byte_blocks(frame: &[u8]) -> Vec<u8> {
        let (header, mut blocks) = frame.split_at(11);
        let mut out = header.to_vec();
        while let Some((&n, rest)) = blocks.split_first() {
            for &b in &rest[..n as usize] {
                out.extend([1, b]);
            }
            blocks = &rest[n as usize..];
        }
        out.push(0);
        out
    }

    #[test]
    fn lzw_codes_are_read_across_sub_blocks() {
        // Codes of 3 bits cross byte and so sub-block boundaries
        let indexes = [1, 2, 3, 0, 3, 2, 1, 1];
        let whole = decode(&gif(4, 2, &frame(0, 0, 4, 2, 0, &indexes))).unwrap();
        let split = decode(&gif(4, 2, &in_one_byte_blocks(&frame(0, 0, 4, 2, 0, &indexes)))).unwrap();
        assert_eq!(split, whole);
        assert_eq!(pixels(&split.rgba)[..3], [RED, GREEN, BLUE]);
        // Cut off within the sub-blocks, it keeps the pixels before the cut
        let mut cut = gif(4, 2, &in_one_byte_blocks(&frame(0, 0, 4, 2, 0, &indexes)));
        cut.truncate(cut.len() - 9);
        assert_eq!(pixels(&decode(&cut).unwrap().rgba)[..3], [RED, GREEN, BLUE]);
        // A frame with no data at all is lost
        let mut none = gif(4, 2, &frame(0, 0, 4, 2, 0, &indexes));
        none.truncate(13 + 12 + 11);
        assert_eq!(decode(&none), Err(GifError::Truncated));
        none.push(5);
        assert_eq!(decode(&none), Err(GifError::Truncated));
    }

    #[test]
    fn a_graphic_control_is_read_from_its_first_four_bytes() {
        // Blocks after the four bytes are skipped, and four bytes split over blocks still count
        let mut body = b"\x21\xf9\x04\x01\x07\x00\x00\x03xyz\x00".to_vec();
        body.extend(frame(0, 0, 2, 1, 0, &[0, 1]));
        let animation = decode_frames(&gif(2, 1, &body)).unwrap();
        assert_eq!((pixels(&animation.frames[0].rgba), animation.frames[0].delay_ms), (vec![CLEAR, RED], 70));
        let mut body = b"\x21\xf9\x02\x01\x07\x02\x00\x00\x00".to_vec();
        body.extend(frame(0, 0, 2, 1, 0, &[0, 1]));
        let animation = decode_frames(&gif(2, 1, &body)).unwrap();
        assert_eq!((pixels(&animation.frames[0].rgba), animation.frames[0].delay_ms), (vec![CLEAR, RED], 70));
        // Cut off before its blocks end, before any frame
        assert_eq!(decode(&gif(2, 1, b"\x21\xf9\x04\x01\x07\x00\x00\x03x")[..28]), Err(GifError::Truncated));
    }

    #[test]
    fn an_application_extension_with_an_empty_first_block_ends_there() {
        // What follows the empty block is the next block, not more of the extension
        let mut body = b"\x21\xff\x00".to_vec();
        body.extend(frame(0, 0, 1, 1, 0, &[1]));
        let animation = decode_frames(&gif(1, 1, &body)).unwrap();
        assert_eq!((pixels(&animation.frames[0].rgba), animation.loop_count), (vec![RED], None));
    }

    #[test]
    fn a_graphic_control_before_a_plain_text_extension_applies_to_the_next_image() {
        // Plain text isn't drawn, by browsers or here, and like browsers, the control waiting for
        // it carries on to the image after it
        let mut body = control(0, Some(1), 4);
        body.extend(b"\x21\x01\x0c\x00\x00\x00\x00\x08\x00\x08\x00\x08\x08\x01\x00\x02hi\x00");
        body.extend(frame(0, 0, 2, 1, 0, &[1, 2]));
        let animation = decode_frames(&gif(2, 1, &body)).unwrap();
        assert_eq!(animation.frames.len(), 1);
        assert_eq!((pixels(&animation.frames[0].rgba), animation.frames[0].delay_ms), (vec![CLEAR, GREEN], 40));
    }

    #[test]
    fn the_canvas_takes_in_the_first_frame() {
        // As browsers and Pillow make it: a first frame larger than the screen, one past its
        // edge, and one on a screen of 0 × 0 are shown whole, the canvas growing to hold them
        let indexes = [1, 2, 3, 1].repeat(4);
        let rows = [RED, GREEN, BLUE, RED];
        for (screen, at, size) in [((2, 2), (0, 0), (4, 4)), ((4, 4), (2, 2), (6, 6)), ((0, 0), (0, 0), (4, 4))] {
            let file = gif(screen.0, screen.1, &frame(at.0, at.1, 4, 4, 0, &indexes));
            let image = decode(&file).unwrap();
            assert_eq!((image.width, image.height), size, "{screen:?}");
            let shown = pixels(&image.rgba);
            for y in 0..size.1 as usize {
                for x in 0..size.0 as usize {
                    let inside = (at.0 as usize..at.0 as usize + 4).contains(&x) && (at.1 as usize..at.1 as usize + 4).contains(&y);
                    let expected = if inside { rows[x - at.0 as usize] } else { CLEAR };
                    assert_eq!(shown[y * size.0 as usize + x], expected, "{screen:?} at {x},{y}");
                }
            }
        }
        // Only the first frame: a later one larger than the canvas is clipped to it
        let body = [frame(0, 0, 1, 1, 0, &[1]), frame(0, 0, 2, 2, 0, &[2, 2, 2, 2])].concat();
        let animation = decode_frames(&gif(1, 1, &body)).unwrap();
        assert_eq!((animation.width, animation.height), (1, 1));
        assert_eq!(pixels(&animation.frames[1].rgba), vec![GREEN]);
        // The canvas it makes is held to the limits before it's made
        assert_eq!(decode_with_limit(&gif(2, 2, &frame(0, 0, 4, 4, 0, &indexes)), 15), Err(GifError::TooLarge));
        assert_eq!(decode_frames_with_limit(&gif(2, 2, &frame(0, 0, 4, 4, 0, &indexes)), 16, 16 + FRAME_RECORD_PIXELS - 1), Err(GifError::TooLarge));
        // A screen of 0 × 0 with no frame is refused
        assert_eq!(decode(&gif(0, 0, &[])), Err(GifError::Invalid("canvas size")));
    }

    #[test]
    fn lzw_code_sizes_of_0_and_12_decode_as_pillow_decodes_them() {
        // A 2 × 1 frame whose codes are clear, index 0, clear, index 1 (code size 12) or index 0
        // (code size 0, where the clear code is 1)
        let file = |min_size: u8, codes: &[(u32, u32)]| {
            let (mut bytes, mut bits, mut count) = (Vec::new(), 0u64, 0);
            for &(code, width) in codes {
                bits |= (code as u64) << count;
                count += width;
                while count >= 8 {
                    bytes.push(bits as u8);
                    bits >>= 8;
                    count -= 8;
                }
            }
            if count > 0 {
                bytes.push(bits as u8);
            }
            let mut body = vec![0x2c, 0, 0, 0, 0, 2, 0, 1, 0, 0, min_size, bytes.len() as u8];
            body.extend(bytes);
            body.push(0);
            gif(2, 1, &body)
        };
        let twelve = file(12, &[(4096, 13), (2, 13), (4096, 13), (1, 13), (4097, 13)]);
        assert_eq!(pixels(&decode(&twelve).unwrap().rgba), vec![GREEN, RED]);
        let zero = file(0, &[(1, 1), (0, 1), (1, 1), (0, 1)]);
        assert_eq!(pixels(&decode(&zero).unwrap().rgba), vec![[0, 0, 0, 255]; 2]);
        // Past 12, there's no such code
        let thirteen = file(13, &[(8192, 14), (2, 14)]);
        assert_eq!(decode(&thirteen), Err(GifError::Invalid("LZW code size")));
    }

    #[test]
    fn bad_files_and_large_ones_are_refused() {
        assert_eq!(decode(b"GIF90a"), Err(GifError::NotGif));
        assert_eq!(decode(b"\x89PNG\r\n"), Err(GifError::NotGif));
        assert_eq!(decode(b"GIF89a\x01"), Err(GifError::Truncated));
        assert_eq!(decode(&gif(1, 1, &[])), Err(GifError::Invalid("no image")));
        assert_eq!(decode(&gif(0, 1, &[])), Err(GifError::Invalid("canvas size")));
        let one = gif(2, 2, &frame(0, 0, 1, 1, 0, &[1]));
        assert_eq!(decode_with_limit(&one, 3), Err(GifError::TooLarge));
        assert!(decode_with_limit(&one, 4).is_ok());
        // A frame bigger than the canvas is held to the limit too: the first, as the canvas takes
        // it in, and a later one, as itself
        assert_eq!(decode_with_limit(&gif(1, 1, &frame(0, 0, 100, 100, 0, &[1])), 50), Err(GifError::TooLarge));
        let later = [frame(0, 0, 1, 1, 0, &[1]), frame(0, 0, 100, 100, 0, &[1])].concat();
        assert_eq!(decode_frames_with_limit(&gif(1, 1, &later), 50, u64::MAX), Err(GifError::TooLarge));
        // Two frames of a 4-pixel canvas are 8 pixels, and their records
        let mut two = frame(0, 0, 1, 1, 0, &[1]);
        two.extend(frame(0, 0, 1, 1, 0, &[2]));
        let both = 2 * (4 + FRAME_RECORD_PIXELS);
        assert_eq!(decode_frames_with_limit(&gif(2, 2, &two), 4, both - 1), Err(GifError::TooLarge));
        assert_eq!(decode_frames_with_limit(&gif(2, 2, &two), 4, both).unwrap().frames.len(), 2);
        assert_eq!(GifError::Invalid("block type").to_string(), "invalid GIF image: block type");
    }
}
