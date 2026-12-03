//! Drawing an animation's frames onto its canvas, as libwebp's animation decoder does (and so
//! the browsers and tools built on it): the canvas starts transparent, ignoring the background
//! colour the file suggests; a frame disposed of clears its rectangle to transparent; and a
//! blended frame is drawn over the canvas with libwebp's integer blend of unpremultiplied colours.

/// `src` drawn over `dst`, both unpremultiplied RGBA.
pub fn blend(src: [u8; 4], dst: [u8; 4]) -> [u8; 4] {
    let sa = src[3] as u64;
    if sa == 0 {
        return dst;
    }
    // The part of the destination still showing, approximately dst_a × (255 - src_a) / 255
    let da = (dst[3] as u64 * (256 - sa)) >> 8;
    let a = sa + da;
    let scale = (1u64 << 24) / a;
    let c = |i: usize| (((src[i] as u64 * sa + dst[i] as u64 * da) * scale) >> 24) as u8;
    [c(0), c(1), c(2), a as u8]
}

/// A frame decoded, ready to draw.
pub struct Drawn {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub has_alpha: bool,
    pub blend: bool,
    pub dispose: bool,
}

/// The canvas between frames: what the next frame is drawn over. It's drawn on in place, and the last frame's
/// disposal is left until the next frame comes, so the canvas holds the frame just drawn and can be taken as the
/// last frame, costing no more memory than a frame.
pub struct Canvas {
    width: usize,
    height: usize,
    /// The bytes of the canvas as RGBA, checked against what this platform can allocate.
    len: usize,
    /// The canvas as the last frame left it (before its disposal); empty until the first frame.
    rgba: Vec<u8>,
    /// The last frame's rectangle, whether it was disposed of, and whether it was a key frame.
    previous: Option<(usize, usize, usize, usize, bool, bool)>,
}

impl Canvas {
    /// A canvas of `width` × `height` pixels, `len` bytes as RGBA (from [`crate::rgba_len`]), allocated when the
    /// first frame is drawn.
    pub fn new(width: usize, height: usize, len: usize) -> Canvas {
        Canvas { width, height, len, rgba: Vec::new(), previous: None }
    }

    /// The whole canvas as the last frame drawn left it.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// The canvas, as the last frame drawn left it.
    pub fn into_rgba(self) -> Vec<u8> {
        self.rgba
    }

    /// Draws the next frame.
    pub fn draw(&mut self, f: &Drawn) {
        let full = |w: usize, h: usize| w == self.width && h == self.height;
        // A key frame doesn't depend on what came before, so it's drawn onto a clear canvas
        // without blending, which rounds differently from blending over transparency. Whether a
        // frame has alpha is what its bitstream says (an ALPH chunk, or VP8L's alpha hint), not
        // what its pixels turn out to be, as libwebp decides it: a frame whose hint says opaque
        // but has see-through pixels shows the clear canvas through them in libwebp, Pillow and
        // browsers, so it does here too
        let key = match self.previous {
            None => true,
            Some((_, _, pw, ph, disposed, was_key)) => ((!f.has_alpha || !f.blend) && full(f.width, f.height)) || (disposed && (full(pw, ph) || was_key)),
        };
        if key {
            self.rgba.clear();
            self.rgba.resize(self.len, 0);
        } else if let Some((px, py, pw, ph, true, _)) = self.previous {
            // The last frame's disposal, now that it's been shown
            for y in py..py + ph {
                self.rgba[(y * self.width + px) * 4..(y * self.width + px + pw) * 4].fill(0);
            }
        }
        for y in 0..f.height {
            for x in 0..f.width {
                let (cx, cy) = (f.x + x, f.y + y);
                let at = (cy * self.width + cx) * 4;
                let s = (y * f.width + x) * 4;
                let src = [f.rgba[s], f.rgba[s + 1], f.rgba[s + 2], f.rgba[s + 3]];
                // Pixels the last frame cleared aren't blended: they're over nothing
                let cleared = self.previous.is_some_and(|(px, py, pw, ph, disposed, _)| disposed && (px..px + pw).contains(&cx) && (py..py + ph).contains(&cy));
                let out = if !key && f.blend && src[3] != 255 && !cleared {
                    blend(src, [self.rgba[at], self.rgba[at + 1], self.rgba[at + 2], self.rgba[at + 3]])
                } else {
                    src
                };
                self.rgba[at..at + 4].copy_from_slice(&out);
            }
        }
        self.previous = Some((f.x, f.y, f.width, f.height, f.dispose, key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(x: usize, y: usize, w: usize, h: usize, px: [u8; 4], blend: bool, dispose: bool) -> Drawn {
        Drawn { x, y, width: w, height: h, rgba: px.repeat(w * h), has_alpha: true, blend, dispose }
    }

    #[test]
    fn blending_follows_libwebp() {
        assert_eq!(blend([10, 20, 30, 0], [1, 2, 3, 4]), [1, 2, 3, 4]);
        // Half over opaque white: dst weighs (255 × 128) >> 8 = 127
        assert_eq!(blend([0, 0, 0, 128], [255, 255, 255, 255]), [126, 126, 126, 255]);
    }

    #[test]
    fn frames_blend_and_dispose() {
        let mut c = Canvas::new(2, 1, 8);
        // The first frame covers the left pixel only; the right stays transparent
        c.draw(&frame(0, 0, 1, 1, [255, 0, 0, 255], true, true));
        assert_eq!(c.rgba(), [255, 0, 0, 255, 0, 0, 0, 0]);
        // That frame was disposed of (and was a key frame), so the canvas is clear again
        c.draw(&frame(1, 0, 1, 1, [0, 0, 255, 255], true, false));
        assert_eq!(c.rgba(), [0, 0, 0, 0, 0, 0, 255, 255]);
        // Blended half-transparent green over the blue
        c.draw(&frame(1, 0, 1, 1, [0, 255, 0, 128], true, false));
        assert_eq!(&c.rgba()[4..], &blend([0, 255, 0, 128], [0, 0, 255, 255]));
        // Not blended: replaces the pixel
        c.draw(&frame(1, 0, 1, 1, [0, 255, 0, 128], false, false));
        assert_eq!(&c.rgba()[4..], &[0, 255, 0, 128]);
        // Disposal waits for the next frame: a frame disposed of shows, then the next is drawn
        // over its rectangle cleared, not blended with what was there
        let mut c = Canvas::new(2, 1, 8);
        c.draw(&frame(0, 0, 2, 1, [0, 0, 255, 255], false, false));
        c.draw(&frame(0, 0, 1, 1, [255, 0, 0, 255], false, true));
        assert_eq!(c.rgba(), [255, 0, 0, 255, 0, 0, 255, 255]);
        c.draw(&frame(0, 0, 1, 1, [0, 255, 0, 128], true, false));
        assert_eq!(c.into_rgba(), [0, 255, 0, 128, 0, 0, 255, 255]);
    }

    #[test]
    fn a_whole_canvas_frame_without_alpha_replaces_the_canvas_as_libwebp_draws_it() {
        let mut c = Canvas::new(2, 1, 8);
        c.draw(&frame(0, 0, 2, 1, [255, 0, 0, 255], false, false));
        // Its bitstream says it has no alpha, though a pixel is see-through: as in libwebp, it's a
        // key frame, drawn over a clear canvas rather than blended over the red
        let mut hinted_opaque = frame(0, 0, 2, 1, [0, 0, 255, 255], true, false);
        (hinted_opaque.has_alpha, hinted_opaque.rgba[3]) = (false, 0);
        c.draw(&hinted_opaque);
        assert_eq!(c.rgba(), [0, 0, 255, 0, 0, 0, 255, 255]);
        // Saying it has alpha, it's blended, and the red shows through
        hinted_opaque.has_alpha = true;
        let mut c = Canvas::new(2, 1, 8);
        c.draw(&frame(0, 0, 2, 1, [255, 0, 0, 255], false, false));
        c.draw(&hinted_opaque);
        assert_eq!(c.rgba(), [255, 0, 0, 255, 0, 0, 255, 255]);
    }
}
