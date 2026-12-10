//! SVG path data (`d="M0 0L10 0..."`): read into lines and curves, flattened into polygons, and
//! stroked with round joins and caps, for icons (`widgets::icon`).

use crate::geom::{Vec2, vec2};

/// One piece of a path, in absolute coordinates.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) enum Seg {
    Move(Vec2),
    Line(Vec2),
    Quad(Vec2, Vec2),
    Cubic(Vec2, Vec2, Vec2),
    Close,
}

/// Why path data couldn't be read: what's wrong and where (a byte offset).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathError {
    pub at: usize,
    pub reason: &'static str,
}

/// Reads numbers and commands from path data.
struct Lexer<'a> {
    s: &'a [u8],
    i: usize,
}

impl Lexer<'_> {
    fn skip(&mut self) {
        while self.i < self.s.len() && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',') {
            self.i += 1;
        }
    }

    fn done(&mut self) -> bool {
        self.skip();
        self.i >= self.s.len()
    }

    /// Whether a number comes next (not a command).
    fn number_next(&mut self) -> bool {
        self.skip();
        self.s.get(self.i).is_some_and(|c| c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.'))
    }

    fn number(&mut self) -> Result<f32, PathError> {
        self.skip();
        let start = self.i;
        let s = self.s;
        let mut j = self.i;
        if j < s.len() && matches!(s[j], b'-' | b'+') {
            j += 1;
        }
        let digits = |j: &mut usize| {
            let from = *j;
            while *j < s.len() && s[*j].is_ascii_digit() {
                *j += 1;
            }
            *j > from
        };
        let mut any = digits(&mut j);
        // (A second point starts another number: "1.5.5" is 1.5 and .5)
        if j < s.len() && s[j] == b'.' {
            j += 1;
            any |= digits(&mut j);
        }
        if !any {
            return Err(PathError { at: start, reason: "expected a number" });
        }
        if j < s.len() && matches!(s[j], b'e' | b'E') {
            let mut k = j + 1;
            if k < s.len() && matches!(s[k], b'-' | b'+') {
                k += 1;
            }
            if digits(&mut k) {
                j = k;
            }
        }
        self.i = j;
        let text = std::str::from_utf8(&s[start..j]).unwrap_or("");
        text.parse::<f32>().ok().filter(|v| v.is_finite()).ok_or(PathError { at: start, reason: "not a number" })
    }

    /// An arc's flag: 0 or 1, which may run into what follows ("a1 1 0 01 5 5").
    fn flag(&mut self) -> Result<bool, PathError> {
        self.skip();
        match self.s.get(self.i) {
            Some(b'0') => {
                self.i += 1;
                Ok(false)
            }
            Some(b'1') => {
                self.i += 1;
                Ok(true)
            }
            _ => Err(PathError { at: self.i, reason: "expected an arc flag (0 or 1)" }),
        }
    }

    fn point(&mut self) -> Result<Vec2, PathError> {
        Ok(vec2(self.number()?, self.number()?))
    }
}

/// Reads SVG path data: every command (M L H V C S Q T A Z, absolute in capitals, relative in
/// small letters), into absolute lines and curves (arcs as cubic curves).
pub(crate) fn parse(d: &str) -> Result<Vec<Seg>, PathError> {
    let mut lx = Lexer { s: d.as_bytes(), i: 0 };
    let mut out = Vec::new();
    let (mut cur, mut start) = (Vec2::ZERO, Vec2::ZERO);
    // The last curve's second control point, to reflect for S and T
    let (mut last_cubic, mut last_quad): (Option<Vec2>, Option<Vec2>) = (None, None);
    let mut cmd: Option<u8> = None;
    while !lx.done() {
        let at = lx.i;
        let c = lx.s[lx.i];
        if c.is_ascii_alphabetic() {
            lx.i += 1;
            cmd = Some(c);
        } else if cmd.is_none() {
            let reason = if out.is_empty() { "path data must start with a command" } else { "expected a command" };
            return Err(PathError { at: lx.i, reason });
        }
        let c = cmd.unwrap_or(b'M');
        let rel = c.is_ascii_lowercase();
        let base = if rel { cur } else { Vec2::ZERO };
        let (mut cubic, mut quad) = (None, None);
        match c.to_ascii_uppercase() {
            b'M' => {
                cur = base + lx.point()?;
                start = cur;
                out.push(Seg::Move(cur));
                // (Pairs after a move are lines)
                cmd = Some(if rel { b'l' } else { b'L' });
            }
            b'L' => {
                cur = base + lx.point()?;
                out.push(Seg::Line(cur));
            }
            b'H' => {
                let x = lx.number()?;
                cur = vec2(if rel { cur.x + x } else { x }, cur.y);
                out.push(Seg::Line(cur));
            }
            b'V' => {
                let y = lx.number()?;
                cur = vec2(cur.x, if rel { cur.y + y } else { y });
                out.push(Seg::Line(cur));
            }
            b'C' => {
                let (a, b, e) = (base + lx.point()?, base + lx.point()?, base + lx.point()?);
                out.push(Seg::Cubic(a, b, e));
                cubic = Some(b);
                cur = e;
            }
            b'S' => {
                let a = last_cubic.map_or(cur, |p| cur * 2.0 - p);
                let (b, e) = (base + lx.point()?, base + lx.point()?);
                out.push(Seg::Cubic(a, b, e));
                cubic = Some(b);
                cur = e;
            }
            b'Q' => {
                let (a, e) = (base + lx.point()?, base + lx.point()?);
                out.push(Seg::Quad(a, e));
                quad = Some(a);
                cur = e;
            }
            b'T' => {
                let a = last_quad.map_or(cur, |p| cur * 2.0 - p);
                let e = base + lx.point()?;
                out.push(Seg::Quad(a, e));
                quad = Some(a);
                cur = e;
            }
            b'A' => {
                let (rx, ry, rot) = (lx.number()?, lx.number()?, lx.number()?);
                let (large, sweep) = (lx.flag()?, lx.flag()?);
                let e = base + lx.point()?;
                arc(&mut out, cur, rx, ry, rot, large, sweep, e);
                cur = e;
            }
            b'Z' => {
                out.push(Seg::Close);
                cur = start;
                // (A number after Z is an error, unless another command comes)
                if lx.number_next() {
                    return Err(PathError { at: lx.i, reason: "a number after Z" });
                }
                // Z reads nothing, so it never repeats: what follows must be a command
                cmd = None;
            }
            _ => return Err(PathError { at: lx.i.saturating_sub(1), reason: "unknown command" }),
        }
        last_cubic = cubic;
        last_quad = quad;
        // (Every command reads something: one that didn't would go round forever)
        if lx.i == at {
            return Err(PathError { at, reason: "expected a command" });
        }
    }
    Ok(out)
}

/// An elliptical arc from `from` to `to` (SVG's endpoint form) as cubic curves, a quarter turn
/// at most each. Worked out in `f64`, as squares of radii far larger or smaller than the ends'
/// distance leave `f32`'s range (2026-12-03: they made points that weren't numbers); a line
/// to `to` when it still can't be.
#[allow(clippy::too_many_arguments)]
fn arc(out: &mut Vec<Seg>, from: Vec2, rx: f32, ry: f32, rot_deg: f32, large: bool, sweep: bool, to: Vec2) {
    if from == to {
        return;
    }
    let (mut rx, mut ry) = ((rx as f64).abs(), (ry as f64).abs());
    if rx == 0.0 || ry == 0.0 || !(rx.is_finite() && ry.is_finite() && rot_deg.is_finite()) {
        out.push(Seg::Line(to));
        return;
    }
    let (sin, cos) = (rot_deg as f64).to_radians().sin_cos();
    let (fx, fy, tx, ty) = (from.x as f64, from.y as f64, to.x as f64, to.y as f64);
    // The ends in the ellipse's own axes, from their middle
    let (dx, dy) = ((fx - tx) * 0.5, (fy - ty) * 0.5);
    let (px, py) = (cos * dx + sin * dy, -sin * dx + cos * dy);
    // Radii too small to reach are scaled up until they just do (as ratios: squares of radii
    // past `f64`'s range are never made)
    let l = (px / rx).powi(2) + (py / ry).powi(2);
    if l > 1.0 {
        rx *= l.sqrt();
        ry *= l.sqrt();
    }
    // (The centre's distance from the middle, from 1/l less one: the radii's ratio to what
    // they'd have to be just to reach)
    let (qx, qy) = (px / rx, py / ry);
    let ll = qx * qx + qy * qy;
    let mut k = if ll > 0.0 { ((1.0 - ll) / ll).max(0.0).sqrt() } else { 0.0 };
    if large == sweep {
        k = -k;
    }
    let (cx, cy) = (k * rx * qy, -k * ry * qx);
    let (mx, my) = ((fx + tx) * 0.5, (fy + ty) * 0.5);
    let center = (cos * cx - sin * cy + mx, sin * cx + cos * cy + my);
    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| {
        let a = (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
        if a.is_finite() { a } else { 0.0 }
    };
    let (ux, uy) = ((px - cx) / rx, (py - cy) / ry);
    let (vx, vy) = ((-px - cx) / rx, (-py - cy) / ry);
    let theta = angle(1.0, 0.0, ux, uy);
    let mut delta = angle(ux, uy, vx, vy);
    if !sweep && delta > 0.0 {
        delta -= std::f64::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f64::consts::TAU;
    }
    let n = (delta.abs() / std::f64::consts::FRAC_PI_2).ceil().clamp(1.0, 4.0) as usize;
    let step = delta / n as f64;
    // A cubic's handles for an arc of `step`, on a unit circle
    let t = 4.0 / 3.0 * (step / 4.0).tan();
    let point = |x: f64, y: f64| vec2(x as f32, y as f32);
    let on = |a: f64| {
        let (s, c) = a.sin_cos();
        let (qx, qy) = (rx * c, ry * s);
        (cos * qx - sin * qy + center.0, sin * qx + cos * qy + center.1)
    };
    let tangent = |a: f64| {
        let (s, c) = a.sin_cos();
        let (qx, qy) = (-rx * s, ry * c);
        (cos * qx - sin * qy, sin * qx + cos * qy)
    };
    let mut made = Vec::with_capacity(n);
    for i in 0..n {
        let (a0, a1) = (theta + step * i as f64, theta + step * (i + 1) as f64);
        let (p0, p1) = (on(a0), if i + 1 == n { (tx, ty) } else { on(a1) });
        let (t0, t1) = (tangent(a0), tangent(a1));
        made.push(Seg::Cubic(point(p0.0 + t0.0 * t, p0.1 + t0.1 * t), point(p1.0 - t1.0 * t, p1.1 - t1.1 * t), point(p1.0, p1.1)));
    }
    let finite = |v: &Vec2| v.x.is_finite() && v.y.is_finite();
    if made.iter().all(|s| matches!(s, Seg::Cubic(a, b, c) if finite(a) && finite(b) && finite(c))) {
        out.extend(made);
    } else {
        out.push(Seg::Line(to));
    }
}

/// A flattened subpath: its points, and whether it was closed (Z).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Polyline {
    pub points: Vec<Vec2>,
    pub closed: bool,
}

/// `segs` (moved through `map`) as polylines, curves split so no point strays more than about
/// `tolerance` from them (in `map`'s units). Each point made is taken from `budget`: None, having
/// made no more than it allowed, when they need more.
pub(crate) fn flatten(segs: &[Seg], map: impl Fn(Vec2) -> Vec2, tolerance: f32, budget: &mut usize) -> Option<Vec<Polyline>> {
    let mut out: Vec<Polyline> = Vec::new();
    let mut take = |n: usize| -> Option<()> {
        *budget = budget.checked_sub(n)?;
        Some(())
    };
    let mut cur = Vec2::ZERO;
    let mut start = Vec2::ZERO;
    let pieces = |len: f32| ((len / tolerance.max(0.01)).sqrt().ceil() as usize).clamp(1, 200);
    let open = |out: &mut Vec<Polyline>, at: Vec2| {
        if out.last().is_none_or(|p| p.closed) {
            out.push(Polyline { points: vec![at], closed: false });
        }
    };
    for s in segs {
        match *s {
            Seg::Move(p) => {
                take(1)?;
                let p = map(p);
                out.push(Polyline { points: vec![p], closed: false });
                cur = p;
                start = p;
            }
            Seg::Line(p) => {
                take(2)?;
                open(&mut out, cur);
                let p = map(p);
                out.last_mut().unwrap().points.push(p);
                cur = p;
            }
            Seg::Quad(a, e) => {
                open(&mut out, cur);
                let (a, e) = (map(a), map(e));
                let n = pieces((a - cur).length() + (e - a).length());
                take(n + 1)?;
                let line = &mut out.last_mut().unwrap().points;
                for k in 1..=n {
                    let t = k as f32 / n as f32;
                    let u = 1.0 - t;
                    line.push(cur * (u * u) + a * (2.0 * u * t) + e * (t * t));
                }
                cur = e;
            }
            Seg::Cubic(a, b, e) => {
                open(&mut out, cur);
                let (a, b, e) = (map(a), map(b), map(e));
                let n = pieces((a - cur).length() + (b - a).length() + (e - b).length());
                take(n + 1)?;
                let line = &mut out.last_mut().unwrap().points;
                for k in 1..=n {
                    let t = k as f32 / n as f32;
                    let u = 1.0 - t;
                    line.push(cur * (u * u * u) + a * (3.0 * u * u * t) + b * (3.0 * u * t * t) + e * (t * t * t));
                }
                cur = e;
            }
            Seg::Close => {
                if let Some(l) = out.last_mut()
                    && !l.closed
                {
                    l.closed = true;
                }
                cur = start;
            }
        }
    }
    // (Points that repeat add nothing; a closed line ending where it began doesn't need it again)
    for l in &mut out {
        l.points.dedup_by(|a, b| (*a - *b).length() < 1e-4);
        if l.closed && l.points.len() > 1 && (l.points[0] - *l.points.last().unwrap()).length() < 1e-4 {
            l.points.pop();
        }
    }
    Some(out)
}

/// Twice a polygon's signed area (positive turning counterclockwise with y up).
fn signed_area(p: &[Vec2]) -> f32 {
    let mut a = 0.0;
    for i in 0..p.len() {
        let (u, v) = (p[i], p[(i + 1) % p.len()]);
        a += u.x * v.y - v.x * u.y;
    }
    a
}

/// `p` turning counterclockwise, so overlapping pieces of a stroke add up rather than cancel.
pub(crate) fn ccw(mut p: Vec<Vec2>) -> Vec<Vec2> {
    if signed_area(&p) < 0.0 {
        p.reverse();
    }
    p
}

/// The outline of `lines` stroked `width` wide with round joins and caps: polygons, all turning
/// the same way, whose union (non-zero) is the stroke. `tolerance` sets how round the circles are,
/// as far as `budget` allows: each point made is taken from it, circles with fewer sides when
/// there are many, and None, having made nothing, when even the fewest is too many.
pub(crate) fn stroke(lines: &[Polyline], width: f32, tolerance: f32, budget: &mut usize) -> Option<Vec<Vec<Vec2>>> {
    let r = width * 0.5;
    if r <= 0.0 || !r.is_finite() {
        return Some(Vec::new());
    }
    // A circle on every point and a quad on every piece between them
    let points: usize = lines.iter().map(|l| l.points.len()).sum();
    let quads = points * 4;
    // Enough sides that a side strays no more than `tolerance` from the circle
    let round = ((std::f32::consts::PI / (1.0 - tolerance.min(r * 0.9) / r).acos()).ceil() as usize).clamp(8, 96);
    let sides = round.min(budget.saturating_sub(quads) / points.max(1));
    if sides < 8 {
        return None;
    }
    *budget -= points * sides + quads;
    let circle = |c: Vec2| ccw((0..sides).map(|i| {
        let (s, co) = (i as f32 / sides as f32 * std::f32::consts::TAU).sin_cos();
        c + vec2(co, s) * r
    }).collect());
    let mut out = Vec::new();
    for l in lines {
        let p = &l.points;
        for &q in p {
            out.push(circle(q));
        }
        let n = if l.closed && p.len() > 2 { p.len() } else { p.len().saturating_sub(1) };
        for i in 0..n {
            let (a, b) = (p[i], p[(i + 1) % p.len()]);
            let d = b - a;
            let len = d.length();
            if len < 1e-6 {
                continue;
            }
            let side = vec2(-d.y, d.x) * (r / len);
            out.push(ccw(vec![a + side, b + side, b - side, a - side]));
        }
    }
    Some(out)
}

/// How far a miter join may reach past its corner, in stroke widths, before it's cut off flat
/// (a bevel): SVG's `stroke-miterlimit` as it starts.
pub(crate) const MITER_LIMIT: f32 = 4.0;

/// The outline of `lines` stroked `width` wide with sharp corners: square ends cut off at each
/// end (butt caps) and pointed joins (miters, beveled past `MITER_LIMIT`), as Web UI's `sharp`
/// icons are stroked. Polygons all turning the same way, whose union (non-zero) is the stroke;
/// each point made is taken from `budget`, and None, having made nothing, when it's too small.
pub(crate) fn stroke_sharp(lines: &[Polyline], width: f32, budget: &mut usize) -> Option<Vec<Vec<Vec2>>> {
    let r = width * 0.5;
    if r <= 0.0 || !r.is_finite() {
        return Some(Vec::new());
    }
    // A quad on every piece and at most four points at every corner
    let points: usize = lines.iter().map(|l| l.points.len()).sum();
    let need = points * 8;
    if need > *budget {
        return None;
    }
    *budget -= need;
    let mut out = Vec::new();
    for l in lines {
        // (Points on top of the one before make no piece, nor a corner)
        let mut p: Vec<Vec2> = Vec::with_capacity(l.points.len());
        for &q in &l.points {
            if p.last().is_none_or(|&last: &Vec2| (q - last).length() > 1e-6) {
                p.push(q);
            }
        }
        let closed = l.closed && p.len() > 2;
        if closed && (p[0] - p[p.len() - 1]).length() <= 1e-6 {
            p.pop();
        }
        if p.len() < 2 {
            continue;
        }
        let n = if closed { p.len() } else { p.len() - 1 };
        let unit = |i: usize| {
            let d = p[(i + 1) % p.len()] - p[i];
            d * (1.0 / d.length())
        };
        for i in 0..n {
            let (a, b) = (p[i], p[(i + 1) % p.len()]);
            let side = {
                let u = unit(i);
                vec2(-u.y, u.x) * r
            };
            out.push(ccw(vec![a + side, b + side, b - side, a - side]));
        }
        // The corners: on the outside of each turn, a point where the sides meet (or cut off)
        let corners = if closed { 0..p.len() } else { 1..p.len() - 1 };
        for k in corners {
            let (u1, u2) = (unit((k + p.len() - 1) % p.len()), unit(k));
            let cross = u1.x * u2.y - u1.y * u2.x;
            let dot = u1.x * u2.x + u1.y * u2.y;
            if cross.abs() < 1e-6 && dot > 0.0 {
                continue;
            }
            let s = if cross > 0.0 { -1.0 } else { 1.0 };
            let (n1, n2) = (vec2(-u1.y, u1.x) * (r * s), vec2(-u2.y, u2.x) * (r * s));
            let b = p[k];
            // (The miter's length over the stroke's width is 1 / sin(half the angle between the pieces))
            let reach = (2.0 / (1.0 + dot).max(1e-9)).sqrt();
            if reach <= MITER_LIMIT {
                let tip = b + (n1 + n2) * (1.0 / (1.0 + dot));
                out.push(ccw(vec![b, b + n1, tip, b + n2]));
            } else {
                out.push(ccw(vec![b, b + n1, b + n2]));
            }
        }
    }
    Some(out)
}

/// `poly` cut to the box `[x0, y0, x1, y1]` (one side at a time, Sutherland and Hodgman's way).
/// Inside the box it winds as `poly` does, so a non-zero fill there is the same; outside, it's
/// along the box's edges at most, however far `poly` reached.
pub(crate) fn clip_polygon(poly: &[Vec2], b: [f32; 4]) -> Vec<Vec2> {
    let mut cur: Vec<Vec2> = poly.to_vec();
    // Each side: how far inside a point is (positive inside), and where a piece crosses it
    let sides: [(usize, f32, f32); 4] = [(0, b[0], 1.0), (0, b[2], -1.0), (1, b[1], 1.0), (1, b[3], -1.0)];
    for (axis, at, sign) in sides {
        if cur.is_empty() {
            break;
        }
        let inside = |p: Vec2| (if axis == 0 { p.x } else { p.y } - at) * sign;
        let mut next = Vec::with_capacity(cur.len() + 4);
        for i in 0..cur.len() {
            let (a, e) = (cur[i], cur[(i + 1) % cur.len()]);
            let (da, de) = (inside(a), inside(e));
            if da >= 0.0 {
                next.push(a);
            }
            if (da >= 0.0) != (de >= 0.0) {
                // (Worked out wide, as the far end may be very far, and put on the side exactly)
                let t = da as f64 / (da as f64 - de as f64);
                let along = |u: f32, v: f32| (u as f64 + (v as f64 - u as f64) * t) as f32;
                next.push(if axis == 0 { vec2(at, along(a.y, e.y)) } else { vec2(along(a.x, e.x), at) });
            }
        }
        cur = next;
    }
    cur
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ends(segs: &[Seg]) -> Vec<Vec2> {
        segs.iter().filter_map(|s| match *s {
            Seg::Move(p) | Seg::Line(p) | Seg::Quad(_, p) | Seg::Cubic(_, _, p) => Some(p),
            Seg::Close => None,
        }).collect()
    }

    #[test]
    fn every_command_absolute_and_relative_ends_where_it_should() {
        let segs = parse("M10 10 L20 10 h5 v5 H10 V30 l5 5 m1 1 2 2 z").unwrap();
        assert_eq!(ends(&segs), vec![vec2(10.0, 10.0), vec2(20.0, 10.0), vec2(25.0, 10.0), vec2(25.0, 15.0), vec2(10.0, 15.0), vec2(10.0, 30.0), vec2(15.0, 35.0), vec2(16.0, 36.0), vec2(18.0, 38.0)]);
        assert_eq!(segs.last(), Some(&Seg::Close));
        // Pairs after a move are lines
        assert!(matches!(segs[8], Seg::Line(_)));
        let curves = parse("M0 0 C1 1 2 1 3 0 S5 -1 6 0 Q7 1 8 0 T10 0 q1 1 2 0 t2 0 c1 1 2 1 3 0 s2 -1 3 0").unwrap();
        assert_eq!(ends(&curves).last(), Some(&vec2(20.0, 0.0)));
        // S reflects the last cubic's handle; T the last quadratic's
        assert_eq!(curves[2], Seg::Cubic(vec2(4.0, -1.0), vec2(5.0, -1.0), vec2(6.0, 0.0)));
        assert_eq!(curves[4], Seg::Quad(vec2(9.0, -1.0), vec2(10.0, 0.0)));
    }

    #[test]
    fn numbers_run_together_as_minified_paths_write_them() {
        let segs = parse("M-30-26Q-22-26-15-26.5L.5 1e1-2e-1.3z").unwrap();
        assert_eq!(ends(&segs), vec![vec2(-30.0, -26.0), vec2(-15.0, -26.5), vec2(0.5, 10.0), vec2(-0.2, 0.3)]);
        assert_eq!(segs[1], Seg::Quad(vec2(-22.0, -26.0), vec2(-15.0, -26.5)));
    }

    #[test]
    fn an_arc_reaches_its_end_and_bulges_the_way_its_flags_say() {
        // A half circle of radius 10 from (0,0) to (20,0), one way then the other
        let up = parse("M0 0 A10 10 0 0 1 20 0").unwrap();
        let down = parse("M0 0 a10 10 0 0 0 20 0").unwrap();
        for (segs, sign) in [(up, -1.0f32), (down, 1.0)] {
            assert_eq!(*ends(&segs).last().unwrap(), vec2(20.0, 0.0));
            let lines = flatten(&segs, |p| p, 0.05, &mut { usize::MAX }).unwrap();
            let far = lines[0].points.iter().map(|p| p.y * sign).fold(f32::MIN, f32::max);
            assert!((far - 10.0).abs() < 0.2, "{far}");
        }
        // Flags written together, and radii too small scaled up to reach
        let tight = parse("M0 0a1 1 0 0120 0").unwrap();
        assert_eq!(*ends(&tight).last().unwrap(), vec2(20.0, 0.0));
    }

    #[test]
    fn bad_path_data_says_where() {
        assert_eq!(parse("10 10").unwrap_err().reason, "path data must start with a command");
        assert_eq!(parse("M10").unwrap_err().at, 3);
        assert_eq!(parse("M0 0 X5").unwrap_err().reason, "unknown command");
        assert_eq!(parse("M0 0 A5 5 0 2 0 9 9").unwrap_err().reason, "expected an arc flag (0 or 1)");
        assert!(parse("").unwrap().is_empty());
    }

    #[test]
    fn punctuation_after_z_is_an_error_not_a_hang() {
        assert_eq!(parse("M0 0Z@").unwrap_err(), PathError { at: 5, reason: "expected a command" });
        assert_eq!(parse("M0 0z;").unwrap_err().reason, "expected a command");
        assert_eq!(parse("M0 0 L1 1 Z Z").unwrap().iter().filter(|s| **s == Seg::Close).count(), 2);
        assert!(parse("M0 0Z M1 1Z").is_ok());
    }

    #[test]
    fn short_random_path_data_always_returns() {
        // (Bytes from path data and the punctuation that can break it, from a fixed seed)
        let alphabet = b"MmLlHhVvCcSsQqTtAaZzX0123456789.-+eE ,@#;!";
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..20_000 {
            let len = (next() % 12) as usize;
            let d: String = (0..len).map(|_| alphabet[(next() % alphabet.len() as u64) as usize] as char).collect();
            // Each command reads at least a byte, so nothing makes more pieces than bytes
            if let Ok(segs) = parse(&d) {
                assert!(segs.len() <= d.len() * 4, "{d:?}");
            }
        }
    }

    #[test]
    fn a_stroke_covers_its_line_and_a_round_cap_beyond_it() {
        let lines = flatten(&parse("M0 0 L10 0").unwrap(), |p| p, 0.1, &mut { usize::MAX }).unwrap();
        let polys = stroke(&lines, 2.0, 0.05, &mut { usize::MAX }).unwrap();
        // Every piece turns the same way, so they add up
        assert!(polys.iter().all(|p| signed_area(p) > 0.0));
        let xs: Vec<f32> = polys.iter().flatten().map(|p| p.x).collect();
        let (lo, hi) = (xs.iter().cloned().fold(f32::MAX, f32::min), xs.iter().cloned().fold(f32::MIN, f32::max));
        assert!((lo + 1.0).abs() < 0.01 && (hi - 11.0).abs() < 0.01, "{lo} {hi}");
    }

    /// Whether point `q` is inside polygon `poly` (crossings).
    fn inside(poly: &[Vec2], q: Vec2) -> bool {
        let mut c = false;
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            if (a.y > q.y) != (b.y > q.y) && q.x < a.x + (q.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                c = !c;
            }
        }
        c
    }

    #[test]
    fn a_sharp_stroke_ends_flat_and_meets_in_a_point_at_its_corners() {
        let covered = |polys: &[Vec<Vec2>], q: Vec2| polys.iter().any(|p| inside(p, q));
        let lines = flatten(&parse("M0 0 L10 0 L10 10").unwrap(), |p| p, 0.1, &mut { usize::MAX }).unwrap();
        let polys = stroke_sharp(&lines, 2.0, &mut { usize::MAX }).unwrap();
        assert!(polys.iter().all(|p| signed_area(p) > 0.0), "every piece turns the same way");
        // Flat ends: nothing past the start
        assert!(covered(&polys, vec2(0.5, 0.5)) && !covered(&polys, vec2(-0.5, 0.0)));
        // A pointed corner: the outside corner covered, as round joins don't
        assert!(covered(&polys, vec2(10.9, -0.9)), "the miter's point");
        let round = stroke(&lines, 2.0, 0.05, &mut { usize::MAX }).unwrap();
        assert!(!covered(&round, vec2(10.9, -0.9)) && covered(&round, vec2(-0.5, 0.0)));
        // A corner too sharp for a miter is cut off flat
        let spike = flatten(&parse("M0 0 L10 0 L0 0.5").unwrap(), |p| p, 0.1, &mut { usize::MAX }).unwrap();
        let polys = stroke_sharp(&spike, 2.0, &mut { usize::MAX }).unwrap();
        assert!(!covered(&polys, vec2(14.0, 0.0)), "no spike far past its corner");
        // Too little room: nothing made, nothing taken
        let mut budget = 4;
        assert_eq!(stroke_sharp(&lines, 2.0, &mut budget), None);
        assert_eq!(budget, 4);
    }

    #[test]
    fn flattening_makes_no_more_points_than_its_budget() {
        // Curves with handles far away each want the most pieces
        let mut d = String::from("M0 0Q");
        for _ in 0..1000 {
            d.push_str("0 99999 0 0 ");
        }
        let segs = parse(&d).unwrap();
        let mut budget = 5000;
        assert_eq!(flatten(&segs, |p| p, 0.2, &mut budget), None, "more than it may make");
        let mut budget = 1_000_000;
        let made: usize = flatten(&segs, |p| p, 0.2, &mut budget).unwrap().iter().map(|l| l.points.len()).sum();
        assert!(made <= 1_000_000 - budget, "{made} points, {} taken", 1_000_000 - budget);
        assert!(1_000_000 - budget > 5000, "so the smaller budget was too small");
    }

    #[test]
    fn a_stroke_fits_its_budget_with_fewer_sides_or_not_at_all() {
        let lines = flatten(&parse("M0 0 L10 0 L10 10 L0 10").unwrap(), |p| p, 0.1, &mut { usize::MAX }).unwrap();
        let count = |polys: &[Vec<Vec2>]| polys.iter().map(Vec::len).sum::<usize>();
        // Wide enough for the most sides a circle has
        let mut all = usize::MAX;
        let round = stroke(&lines, 200.0, 0.01, &mut all).unwrap();
        assert!(count(&round) <= usize::MAX - all);
        let mut budget = 200;
        let fewer = stroke(&lines, 200.0, 0.01, &mut budget).unwrap();
        assert!(count(&fewer) <= 200 && count(&fewer) < count(&round), "{} of 200", count(&fewer));
        let mut budget = 40;
        assert_eq!(stroke(&lines, 200.0, 0.01, &mut budget), None, "not even eight sides a circle fit");
        assert_eq!(budget, 40, "nothing taken");
    }

    #[test]
    fn a_polygon_cut_to_a_box_stays_inside_it_and_keeps_what_was_in_it() {
        let b = [0.0, 0.0, 10.0, 10.0];
        // A triangle reaching far out on every side
        let big = [vec2(-1e9, -1e9), vec2(1e9, -1e9), vec2(0.0, 1e9)];
        let cut = clip_polygon(&big, b);
        assert!(cut.iter().all(|p| (0.0..=10.0).contains(&p.x) && (0.0..=10.0).contains(&p.y)), "{cut:?}");
        assert!((signed_area(&cut).abs() * 0.5 - 100.0).abs() < 1e-3, "it covered the whole box");
        // Wholly inside: as it was; wholly outside: nothing
        let small = [vec2(1.0, 1.0), vec2(2.0, 1.0), vec2(2.0, 2.0)];
        assert_eq!(clip_polygon(&small, b), small.to_vec());
        assert!(clip_polygon(&[vec2(20.0, 20.0), vec2(30.0, 20.0), vec2(30.0, 30.0)], b).is_empty());
        // Wound either way, it keeps its turning
        let rev: Vec<Vec2> = big.iter().rev().copied().collect();
        assert!(signed_area(&clip_polygon(&rev, b)) * signed_area(&cut) < 0.0);
    }

    /// Arcs of radii far larger or far smaller than their ends' distance, or not numbers, make
    /// only points that are numbers, and end where they should (2026-12-03: squares of the
    /// radii left `f32`'s range, and the points weren't numbers).
    #[test]
    fn arcs_of_extreme_radii_make_only_numbers_and_reach_their_end() {
        for r in ["1e-30", "1e-20", "1e19", "1e30", "3e38"] {
            for d in [format!("M0 0A{r} {r} 0 0 1 10 0"), format!("M0 0A{r} 1 30 1 0 10 5"), format!("M1e30 0A{r} {r} 0 0 1 -1e30 0")] {
                let segs = parse(&d).unwrap();
                for s in &segs {
                    let pts: Vec<Vec2> = match *s {
                        Seg::Move(a) | Seg::Line(a) => vec![a],
                        Seg::Cubic(a, b, c) => vec![a, b, c],
                        _ => Vec::new(),
                    };
                    assert!(pts.iter().all(|p| p.x.is_finite() && p.y.is_finite()), "{d}: {segs:?}");
                }
                let end = match segs.last().unwrap() {
                    Seg::Line(e) | Seg::Cubic(_, _, e) => *e,
                    s => panic!("{d}: ends with {s:?}"),
                };
                let want = if d.ends_with("10 0") { vec2(10.0, 0.0) } else if d.ends_with("10 5") { vec2(10.0, 5.0) } else { vec2(-1e30, 0.0) };
                assert_eq!(end, want, "{d}");
            }
        }
        // A half circle still bulges as its flags say
        let segs = parse("M0 0A5 5 0 0 1 10 0").unwrap();
        assert!(segs.iter().any(|s| matches!(s, Seg::Cubic(_, _, p) if p.y.abs() > 4.0)));
    }
}
