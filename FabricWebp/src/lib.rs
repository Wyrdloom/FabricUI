//! # Fabric WebP
//!
//! Decodes WebP images to RGBA, with no dependencies, for Fabric UI's file previews. It reads:
//!
//! - **Lossy** pictures (VP8 key frames): the boolean entropy decoder, segments, every intra
//!   prediction mode, the DCT and Walsh-Hadamard transforms, both loop filters and up to eight
//!   token partitions. Colours are converted as libwebp converts them by default (its "fancy"
//!   chroma upsampling and fixed-point formulas), so pictures match what libwebp shows.
//! - **Lossless** pictures (VP8L): every transform (predictor, cross-colour, subtract green,
//!   colour indexing with packed pixels), the colour cache, meta prefix codes and backward
//!   references.
//! - **Alpha** (the extended format's ALPH chunk), raw or compressed, with each of its filters.
//! - **Animations** (ANIM and ANMF), every frame drawn onto the full canvas with its blending
//!   and disposal, as libwebp's animation decoder draws them. Like it, the canvas starts
//!   transparent and disposal clears to transparent: the background colour in the file is only a
//!   suggestion, and is ignored. A frame whose picture can't be decoded ends the animation, the
//!   frames before it kept, as libwebp's animation decoder (and so Pillow and browsers) shows them.
//!
//! Colour profiles (ICCP), EXIF and XMP metadata are skipped; VP8 inter frames, which WebP never
//! uses, are refused. Pictures larger than a limit, or than this platform can allocate as RGBA, are
//! refused before anything is allocated; a lossless picture whose prefix codes would need more
//! memory than a real picture of its size is refused as too large too; and corrupt data gives an
//! error rather than a panic.
//!
//! The rule every Fabric image decoder keeps (JPEG, PNG, GIF and WebP): the work decoding does is
//! at most a constant times the bytes of input and the pixels of output, and the memory it holds at
//! once is at most a budget worked out before anything is allocated. Here the budget is
//! [`MAX_MEMORY`] (or `max_bytes`), and what's held is charged to it before it's allocated: an
//! animation's frames kept and its canvas; then, for the picture being decoded, a lossy one's
//! alpha (decoded first, its lossless pixels let go before anything else is made), and its planes
//! and RGBA, worked out from its size; or a lossless one's pixels, transforms, colour cache and
//! codes, each as it's read. A lossless picture's pixels are kept as RGBA from the start, so the
//! picture decoded is the RGBA returned, and an alpha channel stored with colour indexing is
//! unpacked straight to its bytes.
//!
//! ```no_run
//! let image = fabric_webp::decode(&std::fs::read("picture.webp").unwrap()).unwrap();
//! assert_eq!(image.rgba.len(), image.width as usize * image.height as usize * 4);
//! ```

mod alpha;
mod anim;
mod bool_decoder;
mod riff;
mod tables;
mod vp8;
mod vp8l;
mod yuv;

use riff::{Bitstream, Contents, Limits};

/// The most pixels a picture (an animation's canvas) may have: 64 million, 256 MB as RGBA.
pub const MAX_PIXELS: u64 = 1 << 26;

/// The most pixels an animation's frames may have together, each a whole canvas and
/// [`FRAME_RECORD_PIXELS`] more: 128 million, 512 MB as RGBA. The canvas frames are drawn on is
/// the last frame, so it costs nothing more.
pub const MAX_ANIMATION_PIXELS: u64 = 1 << 27;

/// The most bytes decoding may hold at once: 1 GiB, as Fabric PNG's. That is enough for any picture
/// of [`MAX_PIXELS`] (a lossless one holds at most 9 bytes a pixel, its coded pixels and colour
/// indexing's unpacked ones, and 32 MiB of codes; a lossy one with alpha about 6.5) and for an
/// animation's frames within [`MAX_ANIMATION_PIXELS`] with the frame being decoded, so only a
/// raised pixel limit or a smaller budget given to [`decode_with_limits`] or
/// [`decode_frames_with_limits`] makes it refuse a picture.
pub const MAX_MEMORY: u64 = 1 << 30;

/// What each frame of an animation costs of its budget beyond its canvas: 128 bytes, as pixels of
/// 4 bytes, for its [`Frame`], room in the list of frames, and the allocator's own bookkeeping, so
/// millions of frames of a tiny canvas can't take more memory than the budget says.
pub const FRAME_RECORD_PIXELS: u64 = 32;

/// A decoded image: `width × height` RGBA pixels, row by row, not premultiplied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// A frame of an animation: the whole canvas as RGBA, and how long it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub rgba: Vec<u8>,
    pub delay_ms: u32,
}

/// An animation's frames, each the whole canvas of `width × height` pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Animation {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<Frame>,
    /// How many times it plays: 0 means forever.
    pub loop_count: u16,
}

/// Why an image couldn't be decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebpError {
    /// Not a WebP file at all.
    NotWebp,
    /// The data ends before the picture does.
    Truncated,
    /// Something WebP doesn't allow.
    Invalid(&'static str),
    /// Valid, but not something this decoder reads.
    Unsupported(&'static str),
    /// More pixels than the limit given.
    TooLarge,
}

impl std::fmt::Display for WebpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WebpError::NotWebp => write!(f, "not a WebP image"),
            WebpError::Truncated => write!(f, "the WebP image is cut short"),
            WebpError::Invalid(what) => write!(f, "invalid WebP image: {what}"),
            WebpError::Unsupported(what) => write!(f, "unsupported WebP image: {what}"),
            WebpError::TooLarge => write!(f, "the WebP image is too large"),
        }
    }
}

impl std::error::Error for WebpError {}

/// The bytes of `width × height` RGBA pixels, or `None` when a buffer that size can't be allocated
/// on this platform (more than `isize::MAX` bytes, 2 GiB on a 32-bit one).
fn rgba_len(width: u32, height: u32) -> Option<usize> {
    rgba_len_within(width as u64, height as u64, isize::MAX as u64)
}

/// The bytes of `width × height` RGBA pixels, if no more than `max`.
fn rgba_len_within(width: u64, height: u64, max: u64) -> Option<usize> {
    let bytes = width.checked_mul(height)?.checked_mul(4)?;
    if bytes > max { None } else { usize::try_from(bytes).ok() }
}

/// Decodes a picture to RGBA, with whether it has alpha, holding no more than `max_bytes` at once.
fn decode_bitstream(b: &Bitstream, max_pixels: u64, max_bytes: u64) -> Result<(u32, u32, Vec<u8>, bool), WebpError> {
    if b.lossy {
        let (w, h) = vp8::size(b.data)?;
        let len = rgba_len(w, h).filter(|_| w as u64 * h as u64 <= max_pixels).ok_or(WebpError::TooLarge)?;
        // The alpha first, while nothing else is held, so a lossless alpha's pixels are let go
        // before the planes are made
        let alpha = b.alpha.map(|data| alpha::decode(data, w as usize, h as usize, max_bytes)).transpose()?;
        let held = alpha.as_ref().map_or(0, |a| a.len() as u64);
        // Then the planes, and the RGBA made from them with a row of each chroma channel
        let need = vp8::memory(w, h) + len as u64 + 2 * w as u64;
        if held.saturating_add(need) > max_bytes {
            return Err(WebpError::TooLarge);
        }
        let frame = vp8::decode(b.data, max_pixels)?;
        let mut rgba = yuv::to_rgba(&frame);
        drop(frame);
        if let Some(alpha) = alpha {
            for (px, a) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(alpha) {
                px[3] = a;
            }
        }
        Ok((w, h, rgba, b.alpha.is_some()))
    } else {
        let (_, _, has_alpha) = vp8l::header(b.data)?;
        let (w, h, rgba) = vp8l::decode(b.data, max_pixels, max_bytes)?;
        Ok((w, h, rgba, has_alpha))
    }
}

/// The size a picture says it has, without decoding it.
fn bitstream_size(b: &Bitstream) -> Result<(u32, u32), WebpError> {
    if b.lossy { vp8::size(b.data) } else { vp8l::header(b.data).map(|(w, h, _)| (w, h)) }
}

/// Decodes the frames, or with `first_only` just the first, holding no more than `max_bytes` at once.
fn frames(data: &[u8], max_pixels: u64, max_animation_pixels: u64, max_bytes: u64, first_only: bool) -> Result<Animation, WebpError> {
    match riff::parse(data, Limits { max_pixels, max_animation_pixels })? {
        Contents::Still(b, canvas) => {
            if canvas.is_some_and(|c| c != bitstream_size(&b).unwrap_or(c)) {
                return Err(WebpError::Invalid("picture and canvas sizes differ"));
            }
            // A still picture is one frame of the animation's budget too
            let (width, height, rgba, _) = decode_bitstream(&b, max_pixels.min(max_animation_pixels), max_bytes)?;
            Ok(Animation { width, height, frames: vec![Frame { rgba, delay_ms: 0 }], loop_count: 0 })
        }
        Contents::Animation(mut infos) => {
            // The parser refuses a canvas over the limit, and each frame over the budget as it comes to it
            let (width, height) = (infos.width, infos.height);
            let len = rgba_len(width, height).ok_or(WebpError::TooLarge)?;
            let mut canvas = anim::Canvas::new(width as usize, height as usize, len);
            let mut frames = Vec::new();
            // The delay of the frame on the canvas, which becomes a frame of its own when the next is drawn
            let mut shown = None;
            // What's held between frames: the frames kept, each with its record, and the canvas once
            // the first frame is drawn on it
            let mut held = 0u64;
            for info in infos.by_ref() {
                let info = info?;
                let (w, h, rgba, has_alpha) = match decode_bitstream(&info.image, max_pixels, max_bytes - held) {
                    Ok(decoded) => decoded,
                    // A frame whose picture can't be decoded ends the animation once a frame is drawn, as libwebp's
                    // animation decoder, and so Pillow and browsers, shows the frames before it; one too large to
                    // hold is still refused
                    Err(e) if shown.is_some() && e != WebpError::TooLarge => break,
                    Err(e) => return Err(e),
                };
                // Beside the frame decoded, the canvas as the last frame left it becomes a frame of its
                // own; or, at the first frame, the canvas is made
                let more = if shown.is_some() { len as u64 + FRAME_RECORD_PIXELS * 4 } else { len as u64 };
                if held + rgba.len() as u64 + more > max_bytes {
                    return Err(WebpError::TooLarge);
                }
                held += more;
                let drawn = anim::Drawn {
                    x: info.x as usize,
                    y: info.y as usize,
                    width: w as usize,
                    height: h as usize,
                    rgba,
                    has_alpha,
                    blend: info.blend,
                    dispose: info.dispose,
                };
                if let Some(delay_ms) = shown.take() {
                    frames.push(Frame { rgba: canvas.rgba().to_vec(), delay_ms });
                }
                canvas.draw(&drawn);
                shown = Some(info.duration);
                if first_only {
                    break;
                }
            }
            let Some(delay_ms) = shown else { return Err(WebpError::Invalid("animation without frames")) };
            frames.push(Frame { rgba: canvas.into_rgba(), delay_ms });
            Ok(Animation { width, height, frames, loop_count: infos.loop_count })
        }
    }
}

/// Decodes a WebP image to RGBA; an animation gives its first frame. Refuses more than
/// [`MAX_PIXELS`] pixels.
pub fn decode(data: &[u8]) -> Result<Image, WebpError> {
    decode_with_limit(data, MAX_PIXELS)
}

/// Decodes a WebP image to RGBA, refusing one of more than `max_pixels` pixels.
pub fn decode_with_limit(data: &[u8], max_pixels: u64) -> Result<Image, WebpError> {
    decode_with_limits(data, max_pixels, MAX_MEMORY)
}

/// Decodes a WebP image to RGBA, refusing one of more than `max_pixels` pixels or that would hold
/// more than `max_bytes` at once.
pub fn decode_with_limits(data: &[u8], max_pixels: u64, max_bytes: u64) -> Result<Image, WebpError> {
    let mut a = frames(data, max_pixels, u64::MAX, max_bytes, true)?;
    let frame = a.frames.swap_remove(0);
    Ok(Image { width: a.width, height: a.height, rgba: frame.rgba })
}

/// Decodes every frame of a WebP image; a still image is one frame with no delay. Refuses a
/// canvas of more than [`MAX_PIXELS`] pixels, or frames of more than [`MAX_ANIMATION_PIXELS`]
/// together.
pub fn decode_frames(data: &[u8]) -> Result<Animation, WebpError> {
    decode_frames_with_limit(data, MAX_PIXELS, MAX_ANIMATION_PIXELS)
}

/// Decodes every frame of a WebP image, refusing a canvas of more than `max_pixels` pixels, or
/// frames of more than `max_animation_pixels` together (each counted as the whole canvas and
/// [`FRAME_RECORD_PIXELS`] more, and a still image as one frame of its pixels).
pub fn decode_frames_with_limit(data: &[u8], max_pixels: u64, max_animation_pixels: u64) -> Result<Animation, WebpError> {
    decode_frames_with_limits(data, max_pixels, max_animation_pixels, MAX_MEMORY)
}

/// Decodes every frame of a WebP image as [`decode_frames_with_limit`] does, refusing too one that
/// would hold more than `max_bytes` at once.
pub fn decode_frames_with_limits(data: &[u8], max_pixels: u64, max_animation_pixels: u64, max_bytes: u64) -> Result<Animation, WebpError> {
    frames(data, max_pixels, max_animation_pixels, max_bytes, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_describe_themselves() {
        assert_eq!(WebpError::Invalid("frame size").to_string(), "invalid WebP image: frame size");
        assert_eq!(decode(b"not a webp file").err(), Some(WebpError::NotWebp));
    }

    #[test]
    fn rgba_sizes_are_checked_against_what_can_be_allocated() {
        assert_eq!(rgba_len_within(3, 2, 24), Some(24));
        // On a 32-bit platform, a raised limit can let through a canvas of 2^24 × 2^24 pixels,
        // whose bytes don't fit
        assert_eq!(rgba_len_within(3, 2, 23), None);
        assert_eq!(rgba_len_within(1 << 24, 1 << 24, u32::MAX as u64), None);
        assert_eq!(rgba_len_within(u64::MAX, 2, u64::MAX), None);
        // `then_some` would make its argument on a 32-bit platform too, where 1 << 50 overflows
        assert_eq!(rgba_len(1 << 24, 1 << 24), usize::try_from(1u64 << 50).ok());
    }
}
