//! Overshoot zones: round letters (o, e, c, S, O) reach a little past the baseline, the x-height
//! and the cap height so they look as tall as flat ones (x, n, H). Drawn as they are at a few
//! pixels to the em, that reach is a fraction of a pixel, which leaves a faint extra row under
//! (or over) round letters only: on a line of text, letters seem to jump up and down a pixel.
//! So, as FreeType's light hinting does, points in an overshoot zone are moved to the flat
//! height, plus the overshoot rounded to whole pixels (none until it's a pixel or more).

use crate::outline::{Outline, Segment};

/// One overshoot zone, in font units: points from `flat` to `reach` (and a little past it) are
/// overshoot.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct Zone {
    /// The flat letters' edge: 0 for the baseline, the top of x or H.
    flat: f32,
    /// How far the round letters' edge is past it: below it for the baseline (negative), above
    /// for the tops.
    over: f32,
}

/// A font's overshoot zones (none when it has no Latin letters to read them from).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Zones(Vec<Zone>);

impl Zones {
    /// The zones of a font whose outlines `outline_of` gives for characters, `upm` units to the em:
    /// the baseline (under o, against x), the x-height (o against x) and the cap height (O
    /// against H). An overshoot over 5% of the em, or the wrong way, isn't one.
    pub(crate) fn read(upm: f32, outline_of: impl Fn(char) -> Option<Outline>) -> Zones {
        let bounds = |c: char| outline_of(c).and_then(|o| o.bounds());
        let most = upm * 0.05;
        let mut zones = Vec::new();
        let mut add = |flat: f32, over: f32, below: bool| {
            let d = if below { flat - over } else { over - flat };
            if d > 0.0 && d <= most {
                zones.push(Zone { flat, over: over - flat });
            }
        };
        if let (Some(x), Some(o)) = (bounds('x'), bounds('o')) {
            add(0.0, o[1], true);
            add(x[3], o[3], false);
        }
        if let (Some(h), Some(o)) = (bounds('H'), bounds('O')) {
            add(h[3], o[3], false);
        }
        Zones(zones)
    }

    /// `outline` drawn at `scale` pixels per font unit: points in a zone moved to its flat edge
    /// plus its overshoot in whole pixels.
    pub(crate) fn apply(&self, outline: &Outline, scale: f32) -> Outline {
        if self.0.is_empty() || !(scale.is_finite() && scale > 0.0) {
            return outline.clone();
        }
        // Where each zone's points go: the overshoot under a pixel is dropped, a longer one kept
        // as whole pixels. Points on the flat edge stay
        let moves: Vec<(&Zone, f32)> = self
            .0
            .iter()
            .map(|z| {
                let px = (z.over * scale).abs();
                let kept = if px < 1.0 { 0.0 } else { px.round() / scale };
                (z, z.flat + kept * z.over.signum())
            })
            .collect();
        // (Round letters differ a little: a quarter further is still the zone)
        let y = |y: f32| moves.iter().find(|(z, _)| y != z.flat && (y - z.flat) / z.over > 0.0 && (y - z.flat) / z.over <= 1.25).map_or(y, |m| m.1);
        let segments = outline
            .segments
            .iter()
            .map(|s| match *s {
                Segment::MoveTo(a, b) => Segment::MoveTo(a, y(b)),
                Segment::LineTo(a, b) => Segment::LineTo(a, y(b)),
                Segment::QuadTo(a, b, c, d) => Segment::QuadTo(a, y(b), c, y(d)),
                Segment::CubicTo(a, b, c, d, e, f) => Segment::CubicTo(a, y(b), c, y(d), e, y(f)),
                Segment::Close => Segment::Close,
            })
            .collect();
        Outline { segments }
    }
}

#[cfg(test)]
mod tests {
    use crate::Font;

    const NOTO: &[u8] = include_bytes!("../tests/fonts/NotoSans-test.ttf");

    /// The last row of `c`'s mask with ink, from the baseline (0 is the row just above it).
    fn ink_bottom(f: &Font, c: char, ppem: f32) -> i32 {
        let m = f.rasterize(f.glyph_index(c), ppem, 0.0).unwrap();
        let w = m.width as usize;
        let last = (0..m.height as usize).rev().find(|&r| m.data[r * w..(r + 1) * w].iter().any(|&a| a > 0)).unwrap();
        m.top - last as i32 - 1
    }

    #[test]
    fn round_letters_end_on_the_baseline_row_until_their_overshoot_is_a_pixel() {
        let f = Font::from_bytes(NOTO, 0).unwrap();
        for ppem in [12.0, 13.0, 16.0, 19.5, 24.0, 32.0] {
            for c in ['o', 'c', 'e', 'a', 'u', 'S', 'C', 'O'] {
                assert_eq!(ink_bottom(&f, c, ppem), ink_bottom(&f, 'x', ppem), "{c} at {ppem} px");
            }
        }
        // Large, the overshoot is kept, as whole pixels
        assert_eq!(ink_bottom(&f, 'o', 200.0), ink_bottom(&f, 'x', 200.0) - 2);
    }

    #[test]
    fn round_letters_reach_the_x_height_and_cap_height_as_flat_ones_do() {
        let f = Font::from_bytes(NOTO, 0).unwrap();
        let top = |c: char, ppem: f32| f.rasterize(f.glyph_index(c), ppem, 0.0).unwrap().top;
        for ppem in [13.0, 16.0, 21.0] {
            assert_eq!(top('o', ppem), top('x', ppem), "x-height at {ppem} px");
            assert_eq!(top('O', ppem), top('H', ppem), "cap height at {ppem} px");
        }
    }
}
