//! The RIFF container around a WebP picture: the simple forms (one VP8 or VP8L chunk) and the
//! extended form (VP8X), with its alpha, animation and frame chunks. Metadata (ICCP, EXIF, XMP)
//! and unknown chunks are skipped.

use crate::WebpError;

/// A coded picture: a VP8 frame (`lossy`, with its ALPH chunk if any) or a VP8L image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bitstream<'a> {
    pub lossy: bool,
    pub data: &'a [u8],
    pub alpha: Option<&'a [u8]>,
}

/// An animation frame: where it goes on the canvas, its size (its picture's), how long it shows and how it's
/// drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameInfo<'a> {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub duration: u32,
    /// Blended over the canvas with its alpha, rather than replacing it.
    pub blend: bool,
    /// Its rectangle is cleared to transparent before the next frame.
    pub dispose: bool,
    pub image: Bitstream<'a>,
}

/// What a file holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Contents<'a> {
    /// A picture, with the canvas size the extended format gives it.
    Still(Bitstream<'a>, Option<(u32, u32)>),
    /// An animation, its frames read one at a time.
    Animation(Frames<'a>),
}

fn u24(d: &[u8], at: usize) -> u32 {
    d[at] as u32 | (d[at + 1] as u32) << 8 | (d[at + 2] as u32) << 16
}

/// The limits the container is read under, so a file of many chunks or frames costs no more than the pictures
/// it's allowed to hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most pixels of the canvas the extended format gives.
    pub max_pixels: u64,
    /// The most pixels an animation's frames may have together, each counted as the whole canvas and
    /// [`crate::FRAME_RECORD_PIXELS`] more.
    pub max_animation_pixels: u64,
}

/// A chunk: its four-character code, its payload, and its payload with its pad byte, as far as the data holds
/// it.
type Chunk<'a> = ([u8; 4], &'a [u8], &'a [u8]);

/// The chunks of `data`, read one header at a time; a chunk or chunk header cut short ends them
/// with an error.
///
/// This follows libwebp. Its demuxer, which reads every animation (and every picture, in browsers
/// and Pillow), refuses a chunk header cut short wherever it is, so one is [`WebpError::Truncated`]
/// here; a still picture is never read past, as libwebp's own decoder doesn't read past it. Pad
/// bytes aren't checked, as libwebp doesn't. The pad a file's last chunk leaves out is forgiven
/// everywhere, though libwebp forgives it only in a simple file (its demuxer, never): the pad holds
/// nothing, so a picture that's all there still shows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Chunks<'a> {
    data: &'a [u8],
    at: usize,
}

fn chunks(data: &[u8]) -> Chunks<'_> {
    Chunks { data, at: 0 }
}

impl<'a> Iterator for Chunks<'a> {
    type Item = Result<Chunk<'a>, WebpError>;

    fn next(&mut self) -> Option<Self::Item> {
        let (data, at) = (self.data, self.at);
        // Past the end once a last chunk's pad is left out
        if at >= data.len() {
            return None;
        }
        if data.len() - at < 8 {
            self.at = data.len();
            return Some(Err(WebpError::Truncated));
        }
        let id = [data[at], data[at + 1], data[at + 2], data[at + 3]];
        let size = u32::from_le_bytes([data[at + 4], data[at + 5], data[at + 6], data[at + 7]]) as usize;
        let Some(body) = data.get(at + 8..).and_then(|d| d.get(..size)) else {
            self.at = data.len();
            return Some(Err(WebpError::Truncated));
        };
        // Chunks are padded to an even size
        self.at = at + 8 + size + (size & 1);
        let padded = &data[at + 8..self.at.min(data.len())];
        Some(Ok((id, body, padded)))
    }
}

/// The picture among `chunks`: an optional ALPH chunk, then VP8 or VP8L. The chunks are read no further than the
/// picture, so `chunks` goes on after it.
///
/// A VP8 or VP8L chunk's data is given with its pad byte, as libwebp's demuxer (which Pillow and browsers read every
/// WebP with) gives it to the decoders, while an ALPH chunk's isn't, as libwebp reads alpha: a picture whose coded
/// data runs a few bits past its chunk into the pad still decodes there, so it does here too.
fn bitstream<'a>(chunks: &mut Chunks<'a>) -> Result<Bitstream<'a>, WebpError> {
    let mut alpha = None;
    for chunk in chunks {
        let (id, body, padded) = chunk?;
        match &id {
            b"ALPH" if alpha.is_none() => alpha = Some(body),
            b"VP8 " => {
                return Ok(Bitstream { lossy: true, data: padded, alpha });
            }
            b"VP8L" => {
                return Ok(Bitstream { lossy: false, data: padded, alpha: None });
            }
            _ => {}
        }
    }
    Err(WebpError::Invalid("no image data"))
}

/// Reads the container, refusing a canvas or animation over `limits` as soon as its header says so, and with
/// `first_only`, stopping after an animation's first frame.
pub fn parse(data: &[u8], limits: Limits) -> Result<Contents<'_>, WebpError> {
    if data.len() < 12 {
        return if b"RIFF".starts_with(&data[..data.len().min(4)]) && !data.is_empty() { Err(WebpError::Truncated) } else { Err(WebpError::NotWebp) };
    }
    if &data[..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return Err(WebpError::NotWebp);
    }
    // The RIFF size bounds the chunks; data after it is ignored, and less than it is cut short
    let size = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
    if size < 4 {
        return Err(WebpError::Invalid("RIFF size"));
    }
    let end = size.saturating_add(8);
    if end > data.len() {
        return Err(WebpError::Truncated);
    }
    let mut rest = chunks(&data[12..end]);
    let (id, body, _) = rest.next().ok_or(WebpError::Truncated)??;
    match &id {
        b"VP8 " | b"VP8L" => Ok(Contents::Still(bitstream(&mut chunks(&data[12..end]))?, None)),
        b"VP8X" => {
            if body.len() < 10 {
                return Err(WebpError::Truncated);
            }
            let (cw, ch) = (u24(body, 4) + 1, u24(body, 7) + 1);
            let canvas = cw as u64 * ch as u64;
            // The canvas is drawn as RGBA, which this platform must be able to allocate however
            // high the limit is raised
            if canvas > limits.max_pixels || crate::rgba_len(cw, ch).is_none() {
                return Err(WebpError::TooLarge);
            }
            if body[0] & 0x02 == 0 {
                return Ok(Contents::Still(bitstream(&mut rest)?, Some((cw, ch))));
            }
            Ok(Contents::Animation(Frames { width: cw, height: ch, loop_count: 0, chunks: rest, pixels_left: limits.max_animation_pixels }))
        }
        _ => Err(WebpError::Invalid("first chunk")),
    }
}

/// An animation's canvas and its frames, read from the chunks as they're wanted, so no list of them is kept
/// and each is charged to the animation's budget before it's read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frames<'a> {
    pub width: u32,
    pub height: u32,
    /// The ANIM chunk's loop count, once it has been read: 0 means forever.
    pub loop_count: u16,
    chunks: Chunks<'a>,
    /// Pixels left for frames to come, under the animation's limit.
    pixels_left: u64,
}

impl<'a> Frames<'a> {
    /// The frame in an ANMF chunk's payload (with its pad), charged to the budget first, and where in the payload
    /// its picture ends; or `None` when its chunks don't start with a picture (or its alpha), which libwebp's
    /// demuxer takes as no frame, reading on from there.
    fn frame(&mut self, body: &'a [u8]) -> Result<Option<(FrameInfo<'a>, usize)>, WebpError> {
        if body.len() < 16 {
            return Err(WebpError::Truncated);
        }
        // The frame's size is its picture's, as libwebp's demuxer takes it: the size the ANMF chunk gives is
        // only checked to be under 2^32 pixels, as there
        if (u24(body, 6) as u64 + 1) * (u24(body, 9) as u64 + 1) >= 1 << 32 {
            return Err(WebpError::Invalid("frame size"));
        }
        if !matches!(body.get(16..20), Some(b"ALPH" | b"VP8 " | b"VP8L")) {
            return Ok(None);
        }
        // Every frame is kept as a whole canvas, with its record
        let cost = (self.width as u64 * self.height as u64).saturating_add(crate::FRAME_RECORD_PIXELS);
        self.pixels_left = self.pixels_left.checked_sub(cost).ok_or(WebpError::TooLarge)?;
        let mut inside = chunks(&body[16..]);
        let image = bitstream(&mut inside)?;
        let (width, height) = crate::bitstream_size(&image)?;
        let frame = FrameInfo {
            x: u24(body, 0) * 2,
            y: u24(body, 3) * 2,
            width,
            height,
            duration: u24(body, 12),
            blend: body[15] & 2 == 0,
            dispose: body[15] & 1 == 1,
            image,
        };
        if frame.x + frame.width > self.width || frame.y + frame.height > self.height {
            return Err(WebpError::Invalid("frame outside the canvas"));
        }
        Ok(Some((frame, 16 + inside.at)))
    }
}

impl<'a> Iterator for Frames<'a> {
    type Item = Result<FrameInfo<'a>, WebpError>;

    /// The next frame, reading the ANIM chunk and skipping others on the way; after an error, nothing more.
    ///
    /// The chunk after a frame is read from where the frame's picture ends, as libwebp's demuxer reads it, rather
    /// than where the ANMF chunk's size says it ends: they're the same in a file as written, and where an ANMF size
    /// is wrong, libwebp, and so Pillow and browsers, finds the frames that follow.
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let start = self.chunks.at;
            let chunk = self.chunks.next()?;
            let result = chunk.and_then(|(id, body, padded)| match &id {
                b"ANIM" if body.len() >= 6 => {
                    self.loop_count = u16::from_le_bytes([body[4], body[5]]);
                    Ok(None)
                }
                // An ANMF chunk without a picture is no frame, and the chunks in it are read as if they came after it
                b"ANMF" => self.frame(padded).map(|frame| Some(frame.ok_or(16))),
                _ => Ok(None),
            });
            match result {
                Ok(None) => {}
                Ok(Some(Err(end))) => self.chunks.at = start + 8 + end,
                Ok(Some(Ok((frame, end)))) => {
                    self.chunks.at = start + 8 + end;
                    return Some(Ok(frame));
                }
                Err(e) => {
                    self.chunks.at = self.chunks.data.len();
                    return Some(Err(e));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANY: Limits = Limits { max_pixels: u64::MAX, max_animation_pixels: u64::MAX };

    fn parse(data: &[u8]) -> Result<Contents<'_>, WebpError> {
        super::parse(data, ANY)
    }

    /// An animation's canvas, loop count and every frame, or the first error reading them.
    fn animation_of(contents: Result<Contents<'_>, WebpError>) -> Result<(u32, u32, u16, Vec<FrameInfo<'_>>), WebpError> {
        let Contents::Animation(mut frames) = contents? else { panic!("not an animation") };
        let all = frames.by_ref().collect::<Result<Vec<_>, _>>()?;
        Ok((frames.width, frames.height, frames.loop_count, all))
    }

    /// A VP8L chunk holding only the header of a `width` × `height` picture.
    fn vp8l(width: u32, height: u32) -> Vec<u8> {
        let mut chunk = b"VP8L\x05\x00\x00\x00\x2f".to_vec();
        chunk.extend_from_slice(&((width - 1) | (height - 1) << 14).to_le_bytes());
        chunk.push(0);
        chunk
    }

    fn riff(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = b"WEBP".to_vec();
        for (id, data) in chunks {
            body.extend_from_slice(*id);
            body.extend_from_slice(&(data.len() as u32).to_le_bytes());
            body.extend_from_slice(data);
            if data.len() % 2 == 1 {
                body.push(0);
            }
        }
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend(body);
        out
    }

    #[test]
    fn simple_and_extended_files_are_read() {
        // A picture's data comes with its chunk's pad byte, as libwebp's demuxer gives it, and alpha's without
        let file = riff(&[(b"VP8L", b"abc")]);
        assert_eq!(parse(&file), Ok(Contents::Still(Bitstream { lossy: false, data: b"abc\0", alpha: None }, None)));
        let vp8x = [0x10, 0, 0, 0, 1, 0, 0, 1, 0, 0];
        let file = riff(&[(b"VP8X", &vp8x), (b"ICCP", b"x"), (b"ALPH", b"alp"), (b"VP8 ", b"pict")]);
        assert_eq!(parse(&file), Ok(Contents::Still(Bitstream { lossy: true, data: b"pict", alpha: Some(b"alp") }, Some((2, 2)))));
        // Where the file leaves the last pad out, there's none
        let mut file = riff(&[(b"VP8L", b"abc")]);
        file.pop();
        file[4] -= 1;
        assert_eq!(parse(&file), Ok(Contents::Still(Bitstream { lossy: false, data: b"abc", alpha: None }, None)));
    }

    #[test]
    fn the_chunk_after_a_frame_is_read_where_its_picture_ends() {
        // Two frames, the first ANMF chunk's size taking in the second, as libwebp's demuxer reads past it
        let vp8x = [0x02, 0, 0, 0, 9, 0, 0, 9, 0, 0];
        let mut second = vec![2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 70, 0, 0, 0];
        second.extend_from_slice(&vp8l(1, 1));
        let mut first = vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 50, 0, 0, 0];
        first.extend_from_slice(&vp8l(2, 2));
        let inner = riff(&[(b"ANMF", &second)]);
        first.extend_from_slice(&inner[12..]);
        let file = riff(&[(b"VP8X", &vp8x), (b"ANMF", &first)]);
        let frames = animation_of(parse(&file)).map(|a| a.3.iter().map(|f| (f.x, f.width, f.duration)).collect::<Vec<_>>());
        assert_eq!(frames, Ok(vec![(0, 2, 50), (4, 1, 70)]));
    }

    #[test]
    fn animations_list_their_frames() {
        let vp8x = [0x02, 0, 0, 0, 9, 0, 0, 9, 0, 0];
        let mut anmf = vec![1, 0, 0, 2, 0, 0, 3, 0, 0, 3, 0, 0, 100, 0, 0, 0b11];
        anmf.extend_from_slice(&vp8l(4, 4));
        let file = riff(&[(b"VP8X", &vp8x), (b"ANIM", &[0, 0, 0, 0, 3, 0]), (b"ANMF", &anmf)]);
        let Ok((10, 10, 3, frames)) = animation_of(parse(&file)) else { panic!("{:?}", animation_of(parse(&file))) };
        assert_eq!((frames[0].x, frames[0].y, frames[0].width, frames[0].height, frames[0].duration), (2, 4, 4, 4, 100));
        assert!(!frames[0].blend && frames[0].dispose);
        assert_eq!(&frames[0].image.data[..1], b"\x2f");
        // A frame past the canvas's edge
        anmf[0] = 4;
        assert_eq!(animation_of(parse(&riff(&[(b"VP8X", &vp8x), (b"ANMF", &anmf)]))), Err(WebpError::Invalid("frame outside the canvas")));
    }

    #[test]
    fn a_frames_size_is_its_pictures_as_libwebp_takes_it() {
        let vp8x = [0x02, 0, 0, 0, 9, 0, 0, 9, 0, 0];
        // At (2, 4), the ANMF chunk saying 12 × 3 and the picture 4 × 4
        let mut anmf = vec![1, 0, 0, 2, 0, 0, 11, 0, 0, 2, 0, 0, 100, 0, 0, 0];
        anmf.extend_from_slice(&vp8l(4, 4));
        let file = riff(&[(b"VP8X", &vp8x), (b"ANMF", &anmf)]);
        let frames = animation_of(parse(&file)).map(|a| a.3.iter().map(|f| (f.width, f.height)).collect::<Vec<_>>());
        assert_eq!(frames, Ok(vec![(4, 4)]));
        // Whether it fits on the canvas is the picture's size too: at (8, 4), a picture 4 wide doesn't, though the
        // ANMF chunk says 1
        let mut outside = anmf.clone();
        outside[0] = 4;
        outside[6] = 0;
        assert_eq!(animation_of(parse(&riff(&[(b"VP8X", &vp8x), (b"ANMF", &outside)]))), Err(WebpError::Invalid("frame outside the canvas")));
        // The ANMF chunk's own size is only checked to be under 2^32 pixels: 2^24 × 255 is, 2^24 × 256 isn't
        let mut huge = anmf.clone();
        huge[6..9].copy_from_slice(&[0xff; 3]);
        huge[9..12].copy_from_slice(&[0xfe, 0, 0]);
        assert_eq!(animation_of(parse(&riff(&[(b"VP8X", &vp8x), (b"ANMF", &huge)]))).map(|a| a.3.len()), Ok(1));
        huge[9] = 0xff;
        assert_eq!(animation_of(parse(&riff(&[(b"VP8X", &vp8x), (b"ANMF", &huge)]))), Err(WebpError::Invalid("frame size")));
    }

    /// An animated file of a 10 × 10 canvas and `frames` frames, then a chunk cut short.
    fn animation(frames: usize) -> Vec<u8> {
        let vp8x = [0x02, 0, 0, 0, 9, 0, 0, 9, 0, 0];
        let mut anmf = vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 100, 0, 0, 0];
        anmf.extend_from_slice(&vp8l(1, 1));
        let mut chunks: Vec<(&[u8; 4], &[u8])> = vec![(b"VP8X", &vp8x)];
        chunks.extend((0..frames).map(|_| (b"ANMF", &anmf[..])));
        let mut file = riff(&chunks);
        // A chunk header that says more than the file holds
        file.extend_from_slice(b"ANMF\xff\x00\x00\x00");
        let size = (file.len() - 8) as u32;
        file[4..8].copy_from_slice(&size.to_le_bytes());
        file
    }

    #[test]
    fn limits_are_kept_while_reading() {
        let file = animation(3);
        assert_eq!(animation_of(parse(&file)), Err(WebpError::Truncated));
        // A canvas over the limit is refused at its header, before any frame is read
        let small = Limits { max_pixels: 99, ..ANY };
        assert_eq!(super::parse(&file, small), Err(WebpError::TooLarge));
        // Frames over the budget, canvas and record each, are refused as they're read, before the chunk cut short
        let three = 3 * (100 + crate::FRAME_RECORD_PIXELS);
        let budget = Limits { max_animation_pixels: three - 1, ..ANY };
        assert_eq!(animation_of(super::parse(&file, budget)), Err(WebpError::TooLarge));
        let budget = Limits { max_animation_pixels: three, ..ANY };
        assert_eq!(animation_of(super::parse(&file, budget)), Err(WebpError::Truncated));
        // Frames are read one at a time, so a first frame's preview reads no further
        let first = Limits { max_animation_pixels: 100 + crate::FRAME_RECORD_PIXELS, ..ANY };
        let Ok(Contents::Animation(mut frames)) = super::parse(&file, first) else { panic!("{:?}", super::parse(&file, first)) };
        assert_eq!((frames.width, frames.height), (10, 10));
        assert!(matches!(frames.next(), Some(Ok(FrameInfo { duration: 100, .. }))));
        assert_eq!(frames.next(), Some(Err(WebpError::TooLarge)));
        assert_eq!(frames.next(), None);
        // A still picture's canvas is checked too
        let vp8x = [0x10, 0, 0, 0, 9, 0, 0, 9, 0, 0];
        let still = riff(&[(b"VP8X", &vp8x), (b"VP8L", b"pic")]);
        assert_eq!(super::parse(&still, small), Err(WebpError::TooLarge));
        assert!(matches!(super::parse(&still, Limits { max_pixels: 100, ..ANY }), Ok(Contents::Still(..))));
    }

    #[test]
    fn chunk_headers_cut_short_are_refused_and_a_last_pad_left_out_is_forgiven() {
        let vp8x = [0x02, 0, 0, 0, 9, 0, 0, 9, 0, 0];
        let mut anmf = vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 100, 0, 0, 0];
        // A picture of 1 × 1 that leaves the ANMF chunk an odd size
        anmf.extend_from_slice(&vp8l(1, 1)[..13]);
        let mut file = riff(&[(b"VP8X", &vp8x), (b"ANMF", &anmf)]);
        assert_eq!(animation_of(parse(&file)).map(|a| a.3.len()), Ok(1));
        // The frame's pad left out, with the RIFF size saying so
        file.pop();
        file[4] -= 1;
        assert_eq!(animation_of(parse(&file)).map(|a| a.3.len()), Ok(1));
        // A pad that isn't zero is still a pad
        let mut padded = riff(&[(b"VP8X", &vp8x), (b"ANMF", &anmf)]);
        *padded.last_mut().unwrap() = 7;
        assert_eq!(animation_of(parse(&padded)).map(|a| a.3.len()), Ok(1));
        // A chunk header cut short after the frame, of 1 to 7 bytes
        for n in 1..8 {
            let mut file = riff(&[(b"VP8X", &vp8x), (b"ANMF", &anmf)]);
            file.extend_from_slice(&b"EXIF\x02\x00\x00"[..n]);
            file[4] += n as u8;
            assert_eq!(animation_of(parse(&file)), Err(WebpError::Truncated), "{n} bytes");
        }
        // A still picture isn't read past
        let mut still = riff(&[(b"VP8L", b"abc")]);
        still.extend_from_slice(b"EXIF");
        still[4] += 4;
        assert!(matches!(parse(&still), Ok(Contents::Still(..))));
    }

    #[test]
    fn other_files_and_short_ones_are_refused() {
        assert_eq!(parse(b"GIF89a......"), Err(WebpError::NotWebp));
        assert_eq!(parse(b"RIFF"), Err(WebpError::Truncated));
        let mut file = riff(&[(b"VP8L", b"abcdef")]);
        file.truncate(file.len() - 2);
        assert_eq!(parse(&file), Err(WebpError::Truncated));
    }
}
