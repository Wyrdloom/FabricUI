//! Glyph outlines, in font units (y up), from TrueType `glyf` or CFF charstrings.

use crate::reader::{Reader, i16_at, u16_at, u32_at};

/// The most segments one glyph's outline may have, and so the most work drawing it may take:
/// a font that nests components or subroutines to make more is refused.
pub const MAX_SEGMENTS: usize = 1 << 16;

/// The most steps reading one glyph's outline may take: CFF operators and numbers (subroutines
/// included) and DICT bytes, or TrueType components, contours and points. A glyph past it is
/// refused; ordinary glyphs take a few thousand.
pub(crate) const MAX_OPS: usize = 1 << 20;

/// Takes `n` steps from the `left` an outline may still take: None, with none left, once they
/// would pass it.
pub(crate) fn take(left: &mut usize, n: usize) -> Option<()> {
    match left.checked_sub(n) {
        Some(l) => {
            *left = l;
            Some(())
        }
        None => {
            *left = 0;
            None
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Segment {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    QuadTo(f32, f32, f32, f32),
    CubicTo(f32, f32, f32, f32, f32, f32),
    Close,
}

/// A glyph's outline: closed contours of lines and curves, in font units with y up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outline {
    pub segments: Vec<Segment>,
}

impl Outline {
    /// The bounds of its points (curve control points included): min x, min y, max x, max y.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let mut add = |x: f32, y: f32| {
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        };
        for s in &self.segments {
            match *s {
                Segment::MoveTo(x, y) | Segment::LineTo(x, y) => add(x, y),
                Segment::QuadTo(a, b2, x, y) => {
                    add(a, b2);
                    add(x, y);
                }
                Segment::CubicTo(a, b2, c, d, x, y) => {
                    add(a, b2);
                    add(c, d);
                    add(x, y);
                }
                Segment::Close => {}
            }
        }
        (b[0] <= b[2]).then_some(b)
    }

    /// Its points moved by `transform` (a, b, c, d, e, f: x' = a·x + c·y + e, y' = b·x + d·y + f).
    pub fn transformed(&self, t: [f32; 6]) -> Outline {
        let p = |x: f32, y: f32| (t[0] * x + t[2] * y + t[4], t[1] * x + t[3] * y + t[5]);
        let segments = self
            .segments
            .iter()
            .map(|s| match *s {
                Segment::MoveTo(x, y) => {
                    let (x, y) = p(x, y);
                    Segment::MoveTo(x, y)
                }
                Segment::LineTo(x, y) => {
                    let (x, y) = p(x, y);
                    Segment::LineTo(x, y)
                }
                Segment::QuadTo(a, b, x, y) => {
                    let ((a, b), (x, y)) = (p(a, b), p(x, y));
                    Segment::QuadTo(a, b, x, y)
                }
                Segment::CubicTo(a, b, c, d, x, y) => {
                    let ((a, b), (c, d), (x, y)) = (p(a, b), p(c, d), p(x, y));
                    Segment::CubicTo(a, b, c, d, x, y)
                }
                Segment::Close => Segment::Close,
            })
            .collect();
        Outline { segments }
    }
}

/// TrueType outlines: `glyf` with its `loca` index.
pub(crate) struct Glyf<'a> {
    pub glyf: &'a [u8],
    pub loca: &'a [u8],
    /// `head`'s indexToLocFormat: 0 for 16-bit offsets (halved), 1 for 32-bit.
    pub long_offsets: bool,
}

impl Glyf<'_> {
    fn range(&self, glyph: u16) -> Option<(usize, usize)> {
        let g = glyph as usize;
        let (a, b) = if self.long_offsets {
            (u32_at(self.loca, g * 4)? as usize, u32_at(self.loca, g * 4 + 4)? as usize)
        } else {
            (u16_at(self.loca, g * 2)? as usize * 2, u16_at(self.loca, g * 2 + 2)? as usize * 2)
        };
        (b > a && b <= self.glyf.len()).then_some((a, b))
    }

    /// Glyph `glyph`'s outline, each component, contour and point read taken from `left`.
    pub fn outline(&self, glyph: u16, left: &mut usize) -> Option<Outline> {
        let mut out = Outline::default();
        let mut points = Vec::new();
        // Components read, shared across the whole glyph however deep they nest
        let mut components = 0usize;
        let mut read = Read { components: &mut components, left };
        self.add(glyph, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0, &mut out, &mut points, &mut read)?;
        Some(out)
    }

    /// Adds glyph `glyph`'s outline, moved by `t`, to `out`, and its points to `points`.
    fn add(&self, glyph: u16, t: [f32; 6], depth: u8, out: &mut Outline, points: &mut Vec<(f32, f32)>, read: &mut Read) -> Option<()> {
        *read.components += 1;
        if depth > 8 || *read.components > 4096 || out.segments.len() > MAX_SEGMENTS {
            return None;
        }
        take(read.left, 1)?;
        // A glyph with no data (a space) has no outline
        let Some((start, end)) = self.range(glyph) else { return Some(()) };
        let data = &self.glyf[start..end];
        let contours = i16_at(data, 0)?;
        if contours >= 0 {
            let (simple, own) = simple_glyph(data, contours as usize, read.left)?;
            if out.segments.len() + simple.segments.len() > MAX_SEGMENTS {
                return None;
            }
            out.segments.extend(if t == [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] { simple } else { simple.transformed(t) }.segments);
            points.extend(own.into_iter().map(|(x, y)| (t[0] * x + t[2] * y + t[4], t[1] * x + t[3] * y + t[5])));
            return Some(());
        }
        // A composite: other glyphs, each moved and maybe scaled. Its points are its components'
        // in order, which a component placed by matching points refers to.
        let first_point = points.len();
        let mut r = Reader::at(data, 10);
        loop {
            let flags = r.u16()?;
            let component = r.u16()?;
            let by_offset = flags & 0x02 != 0;
            let (arg1, arg2) = match (flags & 1 != 0, by_offset) {
                (true, true) => (r.i16()? as i32, r.i16()? as i32),
                (false, true) => (r.i8()? as i32, r.i8()? as i32),
                (true, false) => (r.u16()? as i32, r.u16()? as i32),
                (false, false) => (r.u8()? as i32, r.u8()? as i32),
            };
            let f2dot14 = |v: i16| v as f32 / 16384.0;
            let (mut a, mut b, mut c, mut d) = (1.0, 0.0, 0.0, 1.0);
            if flags & 0x08 != 0 {
                a = f2dot14(r.i16()?);
                d = a;
            } else if flags & 0x40 != 0 {
                a = f2dot14(r.i16()?);
                d = f2dot14(r.i16()?);
            } else if flags & 0x80 != 0 {
                a = f2dot14(r.i16()?);
                b = f2dot14(r.i16()?);
                c = f2dot14(r.i16()?);
                d = f2dot14(r.i16()?);
            }
            let (dx, dy) = if by_offset { (arg1 as f32, arg2 as f32) } else { (0.0, 0.0) };
            // This component's transform, then the parent's
            let local = [a, b, c, d, dx, dy];
            let combined = [
                t[0] * local[0] + t[2] * local[1],
                t[1] * local[0] + t[3] * local[1],
                t[0] * local[2] + t[2] * local[3],
                t[1] * local[2] + t[3] * local[3],
                t[0] * local[4] + t[2] * local[5] + t[4],
                t[1] * local[4] + t[3] * local[5] + t[5],
            ];
            if by_offset {
                self.add(component, combined, depth + 1, out, points, read)?;
            } else {
                // Placed so its point arg2 lands on the composite's point arg1 (from the
                // components before it)
                let mut part = Outline::default();
                let mut part_points = Vec::new();
                self.add(component, combined, depth + 1, &mut part, &mut part_points, read)?;
                let target = *points.get(first_point + arg1 as usize)?;
                let own = *part_points.get(arg2 as usize)?;
                let (mx, my) = (target.0 - own.0, target.1 - own.1);
                if out.segments.len() + part.segments.len() > MAX_SEGMENTS {
                    return None;
                }
                out.segments.extend(part.transformed([1.0, 0.0, 0.0, 1.0, mx, my]).segments);
                points.extend(part_points.into_iter().map(|(x, y)| (x + mx, y + my)));
            }
            if flags & 0x20 == 0 {
                return Some(());
            }
        }
    }
}

/// What reading a glyph has taken: its components, and the steps it may still take.
struct Read<'a> {
    components: &'a mut usize,
    left: &'a mut usize,
}

/// A simple glyph's outline and points, each contour and point taken from `left`.
fn simple_glyph(data: &[u8], contours: usize, left: &mut usize) -> Option<(Outline, Vec<(f32, f32)>)> {
    let mut r = Reader::at(data, 10);
    take(left, contours)?;
    let mut ends = Vec::with_capacity(contours);
    for _ in 0..contours {
        ends.push(r.u16()? as usize);
    }
    let points = ends.last().map_or(0, |e| e + 1);
    take(left, points)?;
    let instructions = r.u16()? as usize;
    r.skip(instructions);
    let mut flags = Vec::with_capacity(points);
    while flags.len() < points {
        let f = r.u8()?;
        flags.push(f);
        if f & 0x08 != 0 {
            for _ in 0..r.u8()? {
                flags.push(f);
            }
        }
    }
    flags.truncate(points);
    let mut coords = |short: u8, same: u8| -> Option<Vec<f32>> {
        let mut v = 0i32;
        let mut out = Vec::with_capacity(points);
        for &f in &flags {
            if f & short != 0 {
                let d = r.u8()? as i32;
                v += if f & same != 0 { d } else { -d };
            } else if f & same == 0 {
                v += r.i16()? as i32;
            }
            out.push(v as f32);
        }
        Some(out)
    };
    let xs = coords(0x02, 0x10)?;
    let ys = coords(0x04, 0x20)?;
    let mut out = Outline::default();
    let mut start = 0;
    for &end in &ends {
        if end < start || end >= points {
            return None;
        }
        contour(&xs[start..=end], &ys[start..=end], &flags[start..=end], &mut out);
        start = end + 1;
    }
    Some((out, xs.into_iter().zip(ys).collect()))
}

/// One TrueType contour: on-curve points joined by lines, off-curve points as quadratic
/// control points, with the implied on-curve point between two off-curve ones.
fn contour(xs: &[f32], ys: &[f32], flags: &[u8], out: &mut Outline) {
    let n = xs.len();
    if n == 0 {
        return;
    }
    let on = |i: usize| flags[i % n] & 1 != 0;
    let pt = |i: usize| (xs[i % n], ys[i % n]);
    let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    // Start on an on-curve point, or the midpoint of the first two off-curve ones
    let (first, start) = match (0..n).find(|&i| on(i)) {
        Some(i) => (pt(i), i),
        None => (mid(pt(0), pt(1)), 0),
    };
    out.segments.push(Segment::MoveTo(first.0, first.1));
    let mut control: Option<(f32, f32)> = None;
    for k in 1..=n {
        let i = start + k;
        let p = pt(i);
        if on(i) {
            match control.take() {
                Some(c) => out.segments.push(Segment::QuadTo(c.0, c.1, p.0, p.1)),
                None => out.segments.push(Segment::LineTo(p.0, p.1)),
            }
        } else {
            if let Some(c) = control {
                let m = mid(c, p);
                out.segments.push(Segment::QuadTo(c.0, c.1, m.0, m.1));
            }
            control = Some(p);
        }
    }
    if let Some(c) = control {
        out.segments.push(Segment::QuadTo(c.0, c.1, first.0, first.1));
    }
    out.segments.push(Segment::Close);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The steps one glyph may take.
    fn ops() -> usize {
        MAX_OPS
    }

    fn traced(xs: &[f32], ys: &[f32], on: &[bool]) -> Vec<Segment> {
        let flags: Vec<u8> = on.iter().map(|&o| o as u8).collect();
        let mut out = Outline::default();
        contour(xs, ys, &flags, &mut out);
        out.segments
    }

    #[test]
    fn on_curve_points_join_by_lines_and_close() {
        let s = traced(&[0.0, 10.0, 10.0], &[0.0, 0.0, 10.0], &[true, true, true]);
        assert_eq!(s, vec![Segment::MoveTo(0.0, 0.0), Segment::LineTo(10.0, 0.0), Segment::LineTo(10.0, 10.0), Segment::LineTo(0.0, 0.0), Segment::Close]);
    }

    #[test]
    fn two_off_curve_points_imply_one_on_curve_between_them() {
        let s = traced(&[0.0, 10.0, 20.0, 30.0], &[0.0, 10.0, 10.0, 0.0], &[true, false, false, true]);
        assert_eq!(s[1], Segment::QuadTo(10.0, 10.0, 15.0, 10.0));
        assert_eq!(s[2], Segment::QuadTo(20.0, 10.0, 30.0, 0.0));
    }

    #[test]
    fn a_contour_of_only_off_curve_points_starts_between_its_first_two() {
        let s = traced(&[0.0, 10.0, 10.0, 0.0], &[0.0, 0.0, 10.0, 10.0], &[false, false, false, false]);
        assert_eq!(s[0], Segment::MoveTo(5.0, 0.0));
        assert_eq!(s.iter().filter(|x| matches!(x, Segment::QuadTo(..))).count(), 4);
        assert_eq!(s[s.len() - 2], Segment::QuadTo(0.0, 0.0, 5.0, 0.0), "back where it began");
    }

    #[test]
    fn bounds_and_transforms() {
        let o = Outline { segments: vec![Segment::MoveTo(0.0, 0.0), Segment::QuadTo(5.0, 20.0, 10.0, 0.0), Segment::Close] };
        assert_eq!(o.bounds(), Some([0.0, 0.0, 10.0, 20.0]));
        // Scaled by 2 and moved right by 1
        let t = o.transformed([2.0, 0.0, 0.0, 2.0, 1.0, 0.0]);
        assert_eq!(t.bounds(), Some([1.0, 0.0, 21.0, 40.0]));
        assert_eq!(Outline::default().bounds(), None);
    }

    #[test]
    fn a_simple_glyph_is_read_from_glyf_data() {
        // One contour: 3 points, flags all on-curve with short positive x/y deltas
        let mut g = vec![0, 1, 0, 0, 0, 0, 0, 10, 0, 10];
        g.extend([0, 2]); // end point of the contour
        g.extend([0, 0]); // no instructions
        g.extend([0x01 | 0x02 | 0x04 | 0x10 | 0x20; 3]); // on, x and y short and positive
        g.extend([0, 10, 0]); // x: 0, +10, +0
        g.extend([0, 0, 10]); // y: 0, +0, +10
        let (o, points) = simple_glyph(&g, 1, &mut ops()).unwrap();
        assert_eq!(o.bounds(), Some([0.0, 0.0, 10.0, 10.0]));
        assert_eq!(points, vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]);
        assert!(simple_glyph(&g[..14], 1, &mut ops()).is_none(), "cut short");
    }

    /// glyf data for glyph 0 that is a composite of glyph 0's own outline, `copies` times over:
    /// a loop a font could use to make work without end.
    fn self_composite(copies: usize) -> (Vec<u8>, Vec<u8>) {
        let mut g = vec![0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 0];
        for k in 0..copies {
            // MORE_COMPONENTS on all but the last; glyph 0; byte offsets 0, 0
            let flags: u16 = if k + 1 < copies { 0x20 | 0x02 } else { 0x02 };
            g.extend(flags.to_be_bytes());
            g.extend([0, 0, 0, 0]);
        }
        let loca = [0u16, (g.len() / 2) as u16].iter().flat_map(|v| v.to_be_bytes()).collect();
        (g, loca)
    }

    #[test]
    fn a_glyph_that_nests_or_repeats_without_end_is_refused() {
        let (glyf, loca) = self_composite(3);
        assert!(Glyf { glyf: &glyf, loca: &loca, long_offsets: false }.outline(0, &mut ops()).is_none(), "it nests forever");
        // Each component of a long list counts toward the same limit
        let (glyf, loca) = self_composite(5000);
        assert!(Glyf { glyf: &glyf, loca: &loca, long_offsets: false }.outline(0, &mut ops()).is_none());
    }

    #[test]
    fn a_component_placed_by_matching_points_lands_on_them() {
        // Glyph 1: a triangle with points (0, 0), (10, 0), (10, 10)
        let mut tri = vec![0, 1, 0, 0, 0, 0, 0, 10, 0, 10, 0, 2, 0, 0];
        tri.extend([0x01 | 0x02 | 0x04 | 0x10 | 0x20; 3]);
        tri.extend([0, 10, 0, 0, 0, 10]);
        // Glyph 2: glyph 1, then glyph 1 again with its point 0 on the first one's point 2
        // (byte arguments, not offsets: no ARGS_ARE_XY_VALUES)
        let mut comp = vec![0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 0];
        comp.extend([0x00, 0x22, 0, 1, 0, 0]); // MORE_COMPONENTS | XY offsets (0, 0)
        comp.extend([0x00, 0x00, 0, 1, 2, 0]); // points: composite's 2, component's 0
        let mut glyf = vec![0, 0];
        glyf.extend(&tri);
        if glyf.len() % 2 == 1 {
            glyf.push(0);
        }
        let comp_at = glyf.len();
        glyf.extend(&comp);
        let loca: Vec<u8> = [0usize, 2, comp_at, glyf.len()].iter().flat_map(|&v| ((v / 2) as u16).to_be_bytes()).collect();
        let o = Glyf { glyf: &glyf, loca: &loca, long_offsets: false }.outline(2, &mut ops()).unwrap();
        // The second triangle starts at (10, 10): together they reach (20, 20)
        assert_eq!(o.bounds(), Some([0.0, 0.0, 20.0, 20.0]));
    }
}
