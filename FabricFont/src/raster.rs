//! Rasterizing outlines into coverage masks: each pixel's exact covered area, summed from the
//! signed area each edge leaves in it (the accumulation method font-rs made known).

use crate::outline::{Outline, Segment};

/// A glyph's coverage: `width × height` bytes, 0 to 255, row by row from the top. `left` and
/// `top` place it: its top-left pixel is `left` right of the pen and `top` above the baseline.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mask {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// A line from one point to another, in pixels.
type Line = ((f32, f32), (f32, f32));

struct Accumulator {
    w: usize,
    h: usize,
    a: Vec<f32>,
    /// Steps taken: one for each line, and for each row a line crosses, one for each pixel it
    /// crosses there. Past `budget`, lines are no longer drawn.
    steps: usize,
    budget: usize,
    /// The edges as lines, when they're kept for filling even-odd (`even_odd_cover`) rather
    /// than accumulated.
    lines: Option<Vec<Line>>,
}

impl Accumulator {
    fn over(&self) -> bool {
        self.steps > self.budget
    }

    fn line(&mut self, p0: (f32, f32), p1: (f32, f32)) {
        self.steps += 1;
        if self.over() || (p0.1 - p1.1).abs() <= f32::EPSILON {
            return;
        }
        if let Some(lines) = &mut self.lines {
            lines.push((p0, p1));
            return;
        }
        let (dir, p0, p1) = if p0.1 < p1.1 { (1.0, p0, p1) } else { (-1.0, p1, p0) };
        let dxdy = (p1.0 - p0.0) / (p1.1 - p0.1);
        let mut x = p0.0;
        if p0.1 < 0.0 {
            x -= p0.1 * dxdy;
        }
        let y_start = p0.1.max(0.0) as usize;
        let y_end = (self.h as f32).min(p1.1.ceil()) as usize;
        for y in y_start..y_end {
            let row = y * self.w;
            let dy = ((y + 1) as f32).min(p1.1) - (y as f32).max(p0.1);
            let x_next = x + dxdy * dy;
            let d = dy * dir;
            let (x0, x1) = if x < x_next { (x, x_next) } else { (x_next, x) };
            let x0_floor = x0.floor().max(0.0);
            let x0i = x0_floor as usize;
            let x1_ceil = x1.ceil();
            let x1i = (x1_ceil as usize).min(self.w);
            self.steps += 1 + x1i.saturating_sub(x0i);
            if self.over() {
                return;
            }
            if x1i <= x0i + 1 {
                let xmf = 0.5 * (x + x_next) - x0_floor;
                self.add(row + x0i, d - d * xmf);
                self.add(row + x0i + 1, d * xmf);
            } else {
                let s = (x1 - x0).recip();
                let x0f = x0 - x0_floor;
                let a0 = 0.5 * s * (1.0 - x0f) * (1.0 - x0f);
                let x1f = x1 - x1_ceil + 1.0;
                let am = 0.5 * s * x1f * x1f;
                self.add(row + x0i, d * a0);
                if x1i == x0i + 2 {
                    self.add(row + x0i + 1, d * (1.0 - a0 - am));
                } else {
                    let a1 = s * (1.5 - x0f);
                    self.add(row + x0i + 1, d * (a1 - a0));
                    for xi in x0i + 2..x1i - 1 {
                        self.add(row + xi, d * s);
                    }
                    let a2 = a1 + (x1i - x0i - 3) as f32 * s;
                    self.add(row + x1i - 1, d * (1.0 - a2 - am));
                }
                self.add(row + x1i, d * am);
            }
            x = x_next;
        }
    }

    fn add(&mut self, i: usize, v: f32) {
        if let Some(a) = self.a.get_mut(i) {
            *a += v;
        }
    }

    fn quad(&mut self, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32)) {
        let dev = ((p0.0 - 2.0 * p1.0 + p2.0).powi(2) + (p0.1 - 2.0 * p1.1 + p2.1).powi(2)).sqrt();
        let n = 1 + (dev * 3.0).sqrt().floor() as usize;
        let mut prev = p0;
        for i in 1..=n {
            if self.over() {
                return;
            }
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            let p = (u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0, u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1);
            self.line(prev, p);
            prev = p;
        }
    }

    fn cubic(&mut self, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), p3: (f32, f32)) {
        let dev = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| ((a.0 - 2.0 * b.0 + c.0).powi(2) + (a.1 - 2.0 * b.1 + c.1).powi(2)).sqrt();
        let d = dev(p0, p1, p2).max(dev(p1, p2, p3));
        let n = 1 + (d * 4.0).sqrt().floor() as usize;
        let mut prev = p0;
        for i in 1..=n {
            if self.over() {
                return;
            }
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            let (a, b, c, e) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            let p = (a * p0.0 + b * p1.0 + c * p2.0 + e * p3.0, a * p0.1 + b * p1.1 + c * p2.1 + e * p3.1);
            self.line(prev, p);
            prev = p;
        }
    }
}

/// The most pixels a glyph is rasterized with (as 2048 x 2048), whatever its font or size asks.
pub const MAX_PIXELS: u64 = 1 << 22;

/// The steps drawing a glyph's edges may take: four for each pixel of its mask, and 65,536 more
/// for a small glyph's many short edges. An ordinary glyph's edges take far fewer, as each
/// crosses a row about once per pixel across; a font's edges zigzagging across a wide mask,
/// thousands of pixels each, are cut off, and the glyph draws nothing.
fn edge_budget(w: usize, h: usize) -> usize {
    4 * w * h + (1 << 16)
}

/// Where `outline`'s mask would go, as `rasterize` makes it: its left and top (as a `Mask`'s), width
/// and height. None when it would be empty, or past `MAX_PIXELS`.
pub fn mask_bounds(outline: &Outline, scale: f32, x_shift: f32) -> Option<(i32, i32, u32, u32)> {
    let b = outline.bounds()?;
    // Worked out wide, so a scale or outline that isn't sensible draws nothing rather than
    // overflowing
    let edges = [(b[0] as f64 * scale as f64 + x_shift as f64).floor(), (b[2] as f64 * scale as f64 + x_shift as f64).ceil(), (b[3] as f64 * scale as f64).ceil(), (b[1] as f64 * scale as f64).floor()];
    if edges.iter().any(|e| !e.is_finite() || e.abs() > 1e6) {
        return None;
    }
    let (w, h) = ((edges[1] - edges[0]).max(0.0) + 1.0, (edges[2] - edges[3]).max(0.0));
    if w <= 1.0 || h == 0.0 || w * h > MAX_PIXELS as f64 {
        return None;
    }
    Some((edges[0] as i32, edges[2] as i32, w as u32, h as u32))
}

/// Which parts of an outline are inside, where its contours cross or nest: as SVG's
/// `fill-rule`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FillRule {
    /// Where the contours wind round some number of times other than none (fonts' rule).
    #[default]
    NonZero,
    /// Where they wind round an odd number of times: a contour inside another is a hole
    /// whichever way it goes.
    EvenOdd,
}

/// Rasterizes `outline` at `scale` pixels per font unit, its origin moved right by `x_shift`
/// pixels (a fraction, for text placed between pixels).
pub fn rasterize(outline: &Outline, scale: f32, x_shift: f32) -> Mask {
    rasterize_counted(outline, scale, x_shift, FillRule::NonZero).0
}

/// `rasterize`, filled by `rule`.
pub fn rasterize_filled(outline: &Outline, scale: f32, x_shift: f32, rule: FillRule) -> Mask {
    rasterize_counted(outline, scale, x_shift, rule).0
}

/// `rasterize`, and the steps its edges took.
fn rasterize_counted(outline: &Outline, scale: f32, x_shift: f32, rule: FillRule) -> (Mask, usize) {
    let Some((left, top, w, h)) = mask_bounds(outline, scale, x_shift) else { return (Mask::default(), 0) };
    let (w, h) = (w as usize, h as usize);
    let even_odd = rule == FillRule::EvenOdd;
    let a = vec![0.0; w * h + w + 2];
    let mut acc = Accumulator { w, h, a, steps: 0, budget: edge_budget(w, h), lines: even_odd.then(Vec::new) };
    // Font units (y up) to pixels from the mask's top-left (y down)
    let p = |x: f32, y: f32| (x * scale + x_shift - left as f32, top as f32 - y * scale);
    let (mut start, mut cur) = ((0.0, 0.0), (0.0, 0.0));
    for s in &outline.segments {
        match *s {
            Segment::MoveTo(x, y) => {
                if cur != start {
                    acc.line(cur, start);
                }
                start = p(x, y);
                cur = start;
            }
            Segment::LineTo(x, y) => {
                let n = p(x, y);
                acc.line(cur, n);
                cur = n;
            }
            Segment::QuadTo(a, b, x, y) => {
                let n = p(x, y);
                acc.quad(cur, p(a, b), n);
                cur = n;
            }
            Segment::CubicTo(a, b, c, d, x, y) => {
                let n = p(x, y);
                acc.cubic(cur, p(a, b), p(c, d), n);
                cur = n;
            }
            Segment::Close => {
                if cur != start {
                    acc.line(cur, start);
                }
                cur = start;
            }
        }
    }
    if cur != start {
        acc.line(cur, start);
    }
    if acc.over() {
        return (Mask::default(), acc.steps);
    }
    if let Some(lines) = acc.lines.take()
        && !even_odd_bands(&lines, h, &mut acc)
    {
        return (Mask::default(), acc.steps);
    }
    let mut data = Vec::with_capacity(w * h);
    let mut sum = 0.0;
    for v in &acc.a[..w * h] {
        sum += v;
        data.push((sum.abs().min(1.0) * 255.0 + 0.5) as u8);
    }
    (Mask { left, top, width: w as u32, height: h as u32, data }, acc.steps)
}

/// How many times a band of the even-odd fill is halved, at most, to find where lines cross.
const MOST_SPLITS: u32 = 12;

/// `lines` (pixels from the mask's top-left, y down) filled even-odd, drawn into `acc` as an
/// outline it fills exactly. Cut into bands at every line's ends, where the same lines cross
/// each band in the same order (halved where lines cross each other), each band's crossings
/// are paired, left and right, and each pair's stretch drawn as a region of its own, wound
/// once: so a contour inside another, or drawn twice, is a hole, and every pixel's cover is
/// its exact area, however thin what covers it (2026-12-03: sampled along sixteen rows a
/// pixel, the rule was right but a line thinner than a sample's gap was missed, and a tall
/// mask's samples took up the edges' budget). The bands' work has a budget of its own, as
/// many lines open together across many bands is work the edges' budget doesn't count; past
/// it, false (nothing drawn).
fn even_odd_bands(lines: &[Line], h: usize, acc: &mut Accumulator) -> bool {
    // Each line top to bottom (top, bottom, x at the top, x per y), in order of its top
    let mut edges: Vec<(f32, f32, f32, f32)> = lines.iter().map(|&(a, b)| if a.1 < b.1 { (a.1, b.1, a.0, (b.0 - a.0) / (b.1 - a.1)) } else { (b.1, a.1, b.0, (a.0 - b.0) / (a.1 - b.1)) }).collect();
    edges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut ys: Vec<f32> = edges.iter().flat_map(|e| [e.0, e.1]).collect();
    ys.sort_by(f32::total_cmp);
    ys.dedup();
    let budget = 256 * edges.len() + (1 << 16);
    let mut work = 0usize;
    let (mut next, mut active): (usize, Vec<usize>) = (0, Vec::new());
    for band in ys.windows(2) {
        let (y0, y1) = (band[0], band[1]);
        while next < edges.len() && edges[next].0 <= y0 {
            active.push(next);
            next += 1;
        }
        active.retain(|&i| edges[i].1 > y0);
        if y1 <= 0.0 || y0 >= h as f32 || active.len() < 2 {
            continue;
        }
        work += active.len();
        if work > budget || !even_odd_band(&edges, &active, y0, y1, 0, &mut work, budget, acc) || acc.over() {
            return false;
        }
    }
    true
}

/// One band of `even_odd_bands`, `y0..y1`, `active` the lines crossing it: halved while the
/// lines' order at its top or bottom differs from its middle's (they cross in it).
#[allow(clippy::too_many_arguments)]
fn even_odd_band(edges: &[(f32, f32, f32, f32)], active: &[usize], y0: f32, y1: f32, depth: u32, work: &mut usize, budget: usize, acc: &mut Accumulator) -> bool {
    let x = |i: usize, y: f32| edges[i].2 + (y - edges[i].0) * edges[i].3;
    let mid = 0.5 * (y0 + y1);
    let mut order: Vec<usize> = active.to_vec();
    order.sort_by(|&a, &b| x(a, mid).total_cmp(&x(b, mid)));
    *work += order.len();
    if *work > budget {
        return false;
    }
    let kept = |y: f32| order.windows(2).all(|p| x(p[0], y) <= x(p[1], y) + 1e-4);
    if depth < MOST_SPLITS && !(kept(y0) && kept(y1)) {
        return even_odd_band(edges, active, y0, mid, depth + 1, work, budget, acc) && even_odd_band(edges, active, mid, y1, depth + 1, work, budget, acc);
    }
    // Each pair's stretch, wound once: down its left line, up its right
    for pair in order.as_chunks::<2>().0 {
        let [l, r] = *pair;
        acc.line((x(l, y0), y0), (x(l, y1), y1));
        acc.line((x(r, y1), y1), (x(r, y0), y0));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x0: f32, y0: f32, x1: f32, y1: f32) -> Outline {
        Outline { segments: vec![Segment::MoveTo(x0, y0), Segment::LineTo(x1, y0), Segment::LineTo(x1, y1), Segment::LineTo(x0, y1), Segment::Close] }
    }

    #[test]
    fn a_square_on_whole_pixels_fills_them_exactly() {
        let m = rasterize(&square(0.0, 0.0, 4.0, 2.0), 1.0, 0.0);
        assert_eq!((m.left, m.top, m.height), (0, 2, 2));
        for row in m.data.chunks(m.width as usize) {
            assert_eq!(&row[..4], &[255, 255, 255, 255]);
            assert!(row[4..].iter().all(|&v| v == 0));
        }
    }

    #[test]
    fn half_covered_pixels_are_half_dark_whichever_way_the_contour_turns() {
        let cw = rasterize(&square(0.0, 0.0, 2.0, 1.0), 1.0, 0.5);
        assert_eq!(&cw.data[..3], &[128, 255, 128]);
        let ccw = Outline { segments: vec![Segment::MoveTo(0.0, 0.0), Segment::LineTo(0.0, 1.0), Segment::LineTo(2.0, 1.0), Segment::LineTo(2.0, 0.0), Segment::Close] };
        assert_eq!(rasterize(&ccw, 1.0, 0.5).data, cw.data);
    }

    #[test]
    fn a_hole_is_left_empty() {
        let mut o = square(0.0, 0.0, 6.0, 6.0);
        // Wound the other way: a hole
        o.segments.extend([Segment::MoveTo(2.0, 2.0), Segment::LineTo(2.0, 4.0), Segment::LineTo(4.0, 4.0), Segment::LineTo(4.0, 2.0), Segment::Close]);
        let m = rasterize(&o, 1.0, 0.0);
        let at = |x: usize, y: usize| m.data[y * m.width as usize + x];
        assert_eq!((at(0, 0), at(2, 2), at(3, 3), at(5, 5)), (255, 0, 0, 255));
    }

    #[test]
    fn a_curve_covers_about_its_area() {
        // A quarter circle of radius 10 from quadratic curves covers about 78.5 pixels
        let k = 10.0 * (std::f32::consts::FRAC_PI_8).tan();
        let o = Outline {
            segments: vec![
                Segment::MoveTo(0.0, 0.0),
                Segment::LineTo(10.0, 0.0),
                Segment::QuadTo(10.0, k, 7.0711, 7.0711),
                Segment::QuadTo(k, 10.0, 0.0, 10.0),
                Segment::Close,
            ],
        };
        let area: f32 = rasterize(&o, 1.0, 0.0).data.iter().map(|&v| v as f32 / 255.0).sum();
        assert!((area - 78.5).abs() < 1.0, "{area}");
    }

    #[test]
    fn a_size_too_large_or_not_a_number_draws_nothing() {
        let o = square(0.0, 0.0, 1000.0, 1000.0);
        assert_eq!(rasterize(&o, 3.0, 0.0), Mask::default(), "3000 x 3000 is past the limit");
        assert_eq!(rasterize(&o, f32::INFINITY, 0.0), Mask::default());
        assert_eq!(rasterize(&o, f32::NAN, 0.0), Mask::default());
        assert!(rasterize(&o, 2.0, 0.0).width > 0, "2000 x 2000 is drawn");
    }

    #[test]
    fn edges_zigzagging_across_a_wide_mask_are_cut_off() {
        // A mask 1,000,000 pixels wide and 2 high is within the pixel limit, but each of these
        // edges crosses all of it
        let mut segments = vec![Segment::MoveTo(0.0, 0.0)];
        for k in 0..400 {
            segments.push(if k % 2 == 0 { Segment::LineTo(1.0e6, 2.0) } else { Segment::LineTo(0.0, 0.0) });
        }
        segments.push(Segment::Close);
        let o = Outline { segments };
        let (mask, steps) = rasterize_counted(&o, 1.0, 0.0, FillRule::NonZero);
        let (_, _, w, h) = mask_bounds(&o, 1.0, 0.0).unwrap();
        assert!(steps <= edge_budget(w as usize, h as usize) + 2 * w as usize, "{steps} steps");
        assert_eq!(mask, Mask::default());
    }

    #[test]
    fn an_ordinary_glyph_is_drawn_well_within_its_steps() {
        // A glyph of many curves, large: its edges take a small part of what it may
        let mut o = square(0.0, 0.0, 1000.0, 1000.0);
        for k in 0..100 {
            let x = k as f32 * 10.0;
            o.segments.extend([Segment::MoveTo(x, 0.0), Segment::QuadTo(x + 5.0, 2000.0, x + 9.0, 0.0), Segment::Close]);
        }
        let (mask, steps) = rasterize_counted(&o, 1.0, 0.0, FillRule::NonZero);
        assert!(mask.width > 0 && steps < edge_budget(mask.width as usize, mask.height as usize) / 4, "{steps} steps");
    }

    /// Even-odd leaves a contour inside another empty; non-zero fills it. A contour drawn
    /// twice covers nothing, wherever it falls across pixels (2026-12-03: windings were
    /// averaged over a pixel before the rule, so a pixel half covered twice was full).
    #[test]
    fn even_odd_leaves_a_contour_inside_another_and_one_drawn_twice_empty() {
        let mut o = square(0.0, 0.0, 10.0, 10.0);
        o.segments.extend(square(3.0, 3.0, 7.0, 7.0).segments);
        let at = |m: &Mask, x: usize, y: usize| m.data[y * m.width as usize + x];
        let (nz, eo) = (rasterize(&o, 1.0, 0.0), rasterize_filled(&o, 1.0, 0.0, FillRule::EvenOdd));
        assert_eq!((at(&nz, 5, 5), at(&eo, 5, 5)), (255, 0), "the middle");
        assert_eq!((at(&nz, 1, 1), at(&eo, 1, 1)), (255, 255), "the ring");
        // Half a pixel's edge inside, twice
        let mut twice = square(0.5, 0.5, 6.5, 6.25);
        twice.segments.extend(square(0.5, 0.5, 6.5, 6.25).segments);
        let m = rasterize_filled(&twice, 1.0, 0.0, FillRule::EvenOdd);
        assert!(m.data.iter().all(|&v| v == 0), "{:?}", m.data);
        // And one drawn once covers its edge pixels by the share inside
        let once = rasterize_filled(&square(0.5, 0.0, 4.0, 4.0), 1.0, 0.0, FillRule::EvenOdd);
        let nz = rasterize(&square(0.5, 0.0, 4.0, 4.0), 1.0, 0.0);
        assert_eq!(once.data, nz.data, "the same as non-zero for one contour");
    }

    /// Even-odd covers each pixel by its exact area, as non-zero does for one contour: thin
    /// shapes between where rows were sampled are covered (2026-12-03: a stripe 0.02 pixels
    /// tall drew nothing), and a tall, narrow one isn't cut off by the work it takes (2026-12-03:
    /// a 1 x 2,000 pixel one drew nothing).
    #[test]
    fn even_odd_covers_by_exact_area_thin_or_tall() {
        let thin = square(0.0, 9.94, 10.0, 9.96);
        let mut both = square(0.0, 0.0, 10.0, 10.0);
        both.segments.extend(thin.segments.clone());
        for o in [thin, square(0.0, 0.0, 1.0, 2_000.0), square(0.3, 0.2, 7.7, 5.1)] {
            let (nz, eo) = (rasterize(&o, 1.0, 0.0), rasterize_filled(&o, 1.0, 0.0, FillRule::EvenOdd));
            assert!(nz.data.iter().any(|&v| v > 0));
            assert_eq!(eo.data, nz.data, "even-odd is non-zero for one contour");
        }
        // A triangle and a star (crossing itself: its middle is a hole even-odd)
        let star = Outline { segments: vec![Segment::MoveTo(5.0, 0.0), Segment::LineTo(8.0, 10.0), Segment::LineTo(0.0, 3.5), Segment::LineTo(10.0, 3.5), Segment::LineTo(2.0, 10.0), Segment::Close] };
        let (nz, eo) = (rasterize(&star, 1.0, 0.0), rasterize_filled(&star, 1.0, 0.0, FillRule::EvenOdd));
        let at = |m: &Mask, x: usize, y: usize| m.data[y * m.width as usize + x];
        assert_eq!((at(&nz, 5, 4), at(&eo, 5, 4)), (255, 0), "the star's middle");
        assert!(eo.data.iter().zip(&nz.data).all(|(e, n)| e <= n), "never more than non-zero");
        let (e, n): (u32, u32) = (eo.data.iter().map(|&v| v as u32).sum(), nz.data.iter().map(|&v| v as u32).sum());
        assert!(e > n / 2 && e < n * 9 / 10, "its points drawn, its middle not: {e} of {n}");
        let tri = Outline { segments: vec![Segment::MoveTo(0.0, 0.0), Segment::LineTo(9.0, 1.0), Segment::LineTo(4.0, 8.0), Segment::Close] };
        let (nz, eo) = (rasterize(&tri, 1.0, 0.0), rasterize_filled(&tri, 1.0, 0.0, FillRule::EvenOdd));
        assert!(nz.data.iter().zip(&eo.data).all(|(a, b)| a.abs_diff(*b) <= 1), "{:?}\n{:?}", nz.data, eo.data);
    }
}
