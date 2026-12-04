//! Decoding images for file previews: PNG, JPEG, GIF and WebP, each decoded by a crate of our own
//! and each behind its own feature (`png`, `jpeg`, `gif`, `webp`, or all as `images`). The
//! format is told from the file's first bytes, not its name. Decoded pixels go to the GPU with
//! the context (`Context::load_image`), or the app's renderer (`UiRenderer::register_texture`).

/// A decoded image: RGBA, 8 bits a channel, not premultiplied, rows top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// One frame of an animation, the whole canvas, and how long it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedFrame {
    pub image: DecodedImage,
    pub delay_ms: u32,
}

/// The formats told apart by their first bytes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    Gif,
    Webp,
}

/// Why an image couldn't be decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageError {
    /// Not a format known by its first bytes.
    Unknown,
    /// A format this build wasn't made with (its feature is off).
    NotEnabled(ImageKind),
    /// The decoder refused it: damaged, too large, or something it doesn't support.
    Decode(String),
}

impl std::fmt::Display for ImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImageError::Unknown => write!(f, "not an image format Fabric UI knows"),
            ImageError::NotEnabled(k) => write!(f, "{k:?} images need Fabric UI's feature for them"),
            ImageError::Decode(e) => write!(f, "the image can't be decoded: {e}"),
        }
    }
}

impl std::error::Error for ImageError {}

/// The format of `data`, from its first bytes.
pub fn kind_of(data: &[u8]) -> Option<ImageKind> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageKind::Png)
    } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(ImageKind::Jpeg)
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some(ImageKind::Gif)
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some(ImageKind::Webp)
    } else {
        None
    }
}

/// An image file decoded (an animation's first frame).
pub fn decode(data: &[u8]) -> Result<DecodedImage, ImageError> {
    let kind = kind_of(data).ok_or(ImageError::Unknown)?;
    match kind {
        #[cfg(feature = "png")]
        ImageKind::Png => fabric_png::decode_with_limit(data, fabric_png::MAX_PIXELS).map(|i| DecodedImage { width: i.width, height: i.height, rgba: i.rgba }).map_err(|e| ImageError::Decode(format!("{e:?}"))),
        #[cfg(feature = "jpeg")]
        ImageKind::Jpeg => fabric_jpeg::decode(data).map(|i| oriented(DecodedImage { width: i.width, height: i.height, rgba: i.rgba }, i.orientation)).map_err(|e| ImageError::Decode(e.to_string())),
        #[cfg(feature = "gif")]
        ImageKind::Gif => fabric_gif::decode(data).map(|i| DecodedImage { width: i.width, height: i.height, rgba: i.rgba }).map_err(|e| ImageError::Decode(e.to_string())),
        #[cfg(feature = "webp")]
        ImageKind::Webp => fabric_webp::decode(data).map(|i| DecodedImage { width: i.width, height: i.height, rgba: i.rgba }).map_err(|e| ImageError::Decode(e.to_string())),
        #[allow(unreachable_patterns)]
        other => Err(ImageError::NotEnabled(other)),
    }
}

// Turning a picture a quarter turn copies its pixels to a second buffer, once the decoder has freed its own, so at
// most twice the RGBA of the largest picture is held at once: within the decoder's own memory budget.
#[cfg(feature = "jpeg")]
const _: () = assert!(2 * 4 * fabric_jpeg::MAX_PIXELS <= fabric_jpeg::MAX_MEMORY);

/// The image turned as its EXIF orientation (1 to 8) says it should be shown, as browsers show it: 2 mirrored left
/// to right, 3 turned 180°, 4 mirrored top to bottom, 5 mirrored along the diagonal from the top left, 6 turned 90°
/// clockwise, 7 mirrored along the other diagonal, 8 turned 90° anticlockwise. Mirroring and turning 180° are done in
/// place; the others swap the width and height and fill one new buffer.
#[cfg_attr(not(feature = "jpeg"), allow(dead_code))]
fn oriented(mut image: DecodedImage, orientation: u8) -> DecodedImage {
    let (w, h) = (image.width as usize, image.height as usize);
    let (pixels, _) = image.rgba.as_chunks_mut::<4>();
    match orientation {
        2 => pixels.chunks_exact_mut(w.max(1)).for_each(<[[u8; 4]]>::reverse),
        3 => pixels.reverse(),
        4 => {
            for y in 0..h / 2 {
                let (top, bottom) = pixels.split_at_mut((h - 1 - y) * w);
                top[y * w..(y + 1) * w].swap_with_slice(&mut bottom[..w]);
            }
        }
        5..=8 => {
            // Each pixel of the turned picture (x across its h columns, y down its w rows) and where it comes from
            let from = |x: usize, y: usize| match orientation {
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            let mut rgba = Vec::with_capacity(image.rgba.len());
            for y in 0..w {
                for x in 0..h {
                    let (sx, sy) = from(x, y);
                    rgba.extend_from_slice(&image.rgba[(sy * w + sx) * 4..][..4]);
                }
            }
            return DecodedImage { width: image.height, height: image.width, rgba };
        }
        _ => {}
    }
    image
}

/// Every frame of an image file, composited to the whole canvas as browsers draw them: a GIF or
/// WebP animation's frames, or a still image as one frame. Also the animation's loop count
/// (0: forever).
pub fn decode_frames(data: &[u8]) -> Result<(Vec<DecodedFrame>, u16), ImageError> {
    let kind = kind_of(data).ok_or(ImageError::Unknown)?;
    match kind {
        #[cfg(feature = "gif")]
        ImageKind::Gif => {
            let a = fabric_gif::decode_frames(data).map_err(|e| ImageError::Decode(e.to_string()))?;
            let frames = a.frames.into_iter().map(|f| DecodedFrame { image: DecodedImage { width: a.width, height: a.height, rgba: f.rgba }, delay_ms: f.delay_ms }).collect();
            // (No looping extension: shown once, which a loop count of 1 says)
            Ok((frames, a.loop_count.unwrap_or(1)))
        }
        #[cfg(feature = "webp")]
        ImageKind::Webp => {
            let a = fabric_webp::decode_frames(data).map_err(|e| ImageError::Decode(e.to_string()))?;
            let frames = a.frames.into_iter().map(|f| DecodedFrame { image: DecodedImage { width: a.width, height: a.height, rgba: f.rgba }, delay_ms: f.delay_ms }).collect();
            Ok((frames, a.loop_count))
        }
        _ => decode(data).map(|image| (vec![DecodedFrame { image, delay_ms: 0 }], 0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_told_by_their_first_bytes() {
        assert_eq!(kind_of(b"\x89PNG\r\n\x1a\n...."), Some(ImageKind::Png));
        assert_eq!(kind_of(&[0xff, 0xd8, 0xff, 0xe0]), Some(ImageKind::Jpeg));
        assert_eq!(kind_of(b"GIF89a.."), Some(ImageKind::Gif));
        assert_eq!(kind_of(b"RIFF\0\0\0\0WEBPVP8 "), Some(ImageKind::Webp));
        assert_eq!(kind_of(b"RIFF\0\0\0\0WAVEfmt "), None, "a RIFF file that isn't WebP");
        assert_eq!(kind_of(b"hello"), None);
        assert_eq!(decode(b"hello"), Err(ImageError::Unknown));
    }

    /// A 1 by 1 GIF, its one pixel red (a palette of red and black, one LZW-coded pixel). Made
    /// here rather than read from the decoder crates' fixtures, so these tests pass from this
    /// crate's own package.
    #[cfg(feature = "gif")]
    const RED_GIF: &[u8] = &[
        b'G', b'I', b'F', b'8', b'9', b'a', 1, 0, 1, 0, 0x80, 0, 0, // screen: 1x1, a palette of 2
        255, 0, 0, 0, 0, 0, // red, black
        0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, // the image: at 0,0, 1x1
        2, 2, 0x44, 0x01, 0, // LZW: code size 2, clear, 0, end
        0x3b,
    ];

    #[cfg(feature = "gif")]
    #[test]
    fn a_gif_decodes_and_a_still_is_one_frame() {
        let img = decode(RED_GIF).unwrap();
        assert_eq!((img.width, img.height, img.rgba.clone()), (1, 1, vec![255, 0, 0, 255]));
        let (frames, _) = decode_frames(RED_GIF).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].image, img);
        assert!(matches!(decode(&RED_GIF[..20]), Err(ImageError::Decode(_))), "a file cut short is refused");
    }

    /// A PNG's signature and header, `width × height` 16-bit RGBA, and nothing after it.
    #[cfg(feature = "png")]
    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[16, 6, 0, 0, 0, 0, 0, 0, 0]);
        out
    }

    #[cfg(feature = "png")]
    #[test]
    fn a_png_has_the_pixel_limit_of_the_other_formats() {
        // 16,384 a side is 268 million pixels, refused from its header as JPEG, GIF and WebP are
        assert_eq!(decode(&png_header(16384, 16384)), Err(ImageError::Decode("TooLarge".into())));
        assert_eq!(decode(&png_header(8193, 8192)), Err(ImageError::Decode("TooLarge".into())));
        // A long thin one within the limit gets as far as its (missing) data
        assert_eq!(decode(&png_header(20000, 1)), Err(ImageError::Decode("Inflate(Truncated)".into())));
    }

    #[test]
    fn every_exif_orientation_turns_the_picture_upright() {
        // 3 across and 2 down, each pixel told apart by its first byte:
        //   1 2 3
        //   4 5 6
        let image = DecodedImage { width: 3, height: 2, rgba: (1..=6).flat_map(|v| [v, 0, 0, 255]).collect() };
        let shown = |o: u8| {
            let i = oriented(image.clone(), o);
            (i.width, i.height, i.rgba.iter().step_by(4).copied().collect::<Vec<u8>>())
        };
        assert_eq!(shown(1), (3, 2, vec![1, 2, 3, 4, 5, 6]));
        assert_eq!(shown(2), (3, 2, vec![3, 2, 1, 6, 5, 4]), "mirrored left to right");
        assert_eq!(shown(3), (3, 2, vec![6, 5, 4, 3, 2, 1]), "turned 180°");
        assert_eq!(shown(4), (3, 2, vec![4, 5, 6, 1, 2, 3]), "mirrored top to bottom");
        assert_eq!(shown(5), (2, 3, vec![1, 4, 2, 5, 3, 6]), "mirrored along the diagonal from the top left");
        assert_eq!(shown(6), (2, 3, vec![4, 1, 5, 2, 6, 3]), "turned 90° clockwise");
        assert_eq!(shown(7), (2, 3, vec![6, 3, 5, 2, 4, 1]), "mirrored along the other diagonal");
        assert_eq!(shown(8), (2, 3, vec![3, 6, 2, 5, 1, 4]), "turned 90° anticlockwise");
        assert_eq!(shown(0), shown(1), "an orientation that isn't valid leaves the picture as it is");
        assert!(oriented(image.clone(), 3).rgba.iter().skip(3).step_by(4).all(|&a| a == 255), "whole pixels move");
        // One across and three down, for mirroring top to bottom with a middle row that stays
        let tall = DecodedImage { width: 1, height: 3, rgba: (1..=3).flat_map(|v| [v, 0, 0, 255]).collect() };
        assert_eq!(oriented(tall, 4).rgba.iter().step_by(4).copied().collect::<Vec<u8>>(), [3, 2, 1]);
    }

    /// A camera picture whose EXIF says to turn it 90° clockwise (Fabric JPEG's `orientation6` fixture), and the
    /// picture as Pillow shows it upright (`ImageOps.exif_transpose`), both written by `tests/images/make.py`.
    #[cfg(feature = "jpeg")]
    #[test]
    fn a_jpeg_is_shown_turned_as_its_exif_says() {
        let jpeg = include_bytes!("../tests/images/orientation6.jpg");
        let upright = include_bytes!("../tests/images/orientation6_upright.rgba");
        let image = decode(jpeg).unwrap();
        assert_eq!((image.width, image.height), (23, 37), "the width and height are swapped");
        assert_eq!(image.rgba.len(), upright.len());
        let max = image.rgba.iter().zip(upright).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(max <= 2, "max {max}");
        let (frames, _) = decode_frames(jpeg).unwrap();
        assert_eq!(frames[0].image, image, "a still's one frame is turned too");
    }

    /// A picture with two EXIF segments, saying orientation 6 and then 3 (Fabric JPEG's `two_exif` fixture), and the
    /// picture as Pillow shows it upright, which takes the first, both written by `tests/images/make.py`.
    #[cfg(feature = "jpeg")]
    #[test]
    fn a_jpeg_is_turned_as_its_first_exif_segment_says() {
        let image = decode(include_bytes!("../tests/images/two_exif.jpg")).unwrap();
        let upright = include_bytes!("../tests/images/two_exif_upright.rgba");
        assert_eq!((image.width, image.height), (9, 13), "turned a quarter, as the first segment says");
        assert_eq!(image.rgba.len(), upright.len());
        let max = image.rgba.iter().zip(upright).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(max <= 2, "max {max}");
    }

    #[cfg(not(feature = "jpeg"))]
    #[test]
    fn a_format_whose_feature_is_off_says_so() {
        assert_eq!(decode(&[0xff, 0xd8, 0xff, 0xe0, 0, 0]), Err(ImageError::NotEnabled(ImageKind::Jpeg)));
    }
}
