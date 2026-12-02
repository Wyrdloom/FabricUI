//! CFF outlines (Type 2 charstrings), as OpenType fonts with `CFF ` tables have, CID-keyed ones
//! (most CJK fonts) included.

use crate::outline::{MAX_SEGMENTS, Outline, Segment};
use crate::reader::{Reader, u16_at};

/// An INDEX: a count of items and their offsets.
#[derive(Clone, Copy, Default)]
struct Index<'a> {
    data: &'a [u8],
    count: usize,
    off_size: usize,
    offsets: usize,
    base: usize,
}

impl<'a> Index<'a> {
    /// The INDEX at `at`, and where the data after it starts.
    fn parse(data: &'a [u8], at: usize) -> Option<(Index<'a>, usize)> {
        let count = u16_at(data, at)? as usize;
        if count == 0 {
            return Some((Index { data, ..Default::default() }, at + 2));
        }
        let off_size = *data.get(at + 2)? as usize;
        if !(1..=4).contains(&off_size) {
            return None;
        }
        let offsets = at + 3;
        let base = offsets + (count + 1) * off_size - 1;
        let index = Index { data, count, off_size, offsets, base };
        let end = base + index.offset(count)?;
        Some((index, end))
    }

    fn offset(&self, i: usize) -> Option<usize> {
        let b = self.data.get(self.offsets + i * self.off_size..self.offsets + (i + 1) * self.off_size)?;
        Some(b.iter().fold(0usize, |v, &x| (v << 8) | x as usize))
    }

    fn get(&self, i: usize) -> Option<&'a [u8]> {
        if i >= self.count {
            return None;
        }
        let (a, b) = (self.offset(i)?, self.offset(i + 1)?);
        self.data.get(self.base + a..self.base + b)
    }
}

/// A DICT's operators and their operands.
fn dict(data: &[u8]) -> Vec<(u16, Vec<f64>)> {
    let mut out = Vec::new();
    let mut operands = Vec::new();
    let mut r = Reader::new(data);
    while let Some(b0) = r.u8() {
        match b0 {
            0..=21 => {
                let op = if b0 == 12 { 1200 + r.u8().unwrap_or(0) as u16 } else { b0 as u16 };
                out.push((op, std::mem::take(&mut operands)));
            }
            28 => operands.push(r.i16().unwrap_or(0) as f64),
            29 => operands.push(r.i32().unwrap_or(0) as f64),
            30 => {
                // A real number in nibbles: skipped to its end (no real is needed here)
                while let Some(b) = r.u8() {
                    if b & 0x0f == 0x0f || b >> 4 == 0x0f {
                        break;
                    }
                }
                operands.push(0.0);
            }
            32..=246 => operands.push(b0 as f64 - 139.0),
            247..=250 => operands.push(((b0 as f64 - 247.0) * 256.0) + r.u8().unwrap_or(0) as f64 + 108.0),
            251..=254 => operands.push(-((b0 as f64 - 251.0) * 256.0) - r.u8().unwrap_or(0) as f64 - 108.0),
            _ => {}
        }
    }
    out
}

fn op(dict: &[(u16, Vec<f64>)], code: u16) -> Option<&[f64]> {
    dict.iter().find(|(o, _)| *o == code).map(|(_, v)| v.as_slice())
}

/// A font's private data: its local subroutines.
#[derive(Clone, Copy, Default)]
struct Private<'a> {
    subrs: Index<'a>,
}

fn private<'a>(cff: &'a [u8], top: &[(u16, Vec<f64>)]) -> Private<'a> {
    let Some(&[size, offset]) = op(top, 18) else { return Private::default() };
    let (size, offset) = (size as usize, offset as usize);
    let Some(data) = cff.get(offset..offset + size) else { return Private::default() };
    let subrs = op(&dict(data), 19).and_then(|v| v.first().copied()).and_then(|o| Index::parse(cff, offset + o as usize)).map(|(i, _)| i).unwrap_or_default();
    Private { subrs }
}

pub(crate) struct Cff<'a> {
    charstrings: Index<'a>,
    globals: Index<'a>,
    private: Private<'a>,
    /// For CID-keyed fonts: each font dict's private data, and which one each glyph uses.
    fd_privates: Vec<Private<'a>>,
    fd_select: Option<(&'a [u8], u8)>,
}

impl<'a> Cff<'a> {
    pub fn parse(cff: &'a [u8]) -> Option<Cff<'a>> {
        let header = *cff.get(2)? as usize;
        let (_names, at) = Index::parse(cff, header)?;
        let (tops, at) = Index::parse(cff, at)?;
        let (_strings, at) = Index::parse(cff, at)?;
        let (globals, _) = Index::parse(cff, at)?;
        let top = dict(tops.get(0)?);
        let charstrings = Index::parse(cff, *op(&top, 17)?.first()? as usize)?.0;
        let mut font = Cff { charstrings, globals, private: private(cff, &top), fd_privates: Vec::new(), fd_select: None };
        if let (Some(fd_array), Some(fd_select)) = (op(&top, 1236), op(&top, 1237)) {
            let (fds, _) = Index::parse(cff, *fd_array.first()? as usize)?;
            font.fd_privates = (0..fds.count).map(|i| fds.get(i).map(|d| private(cff, &dict(d))).unwrap_or_default()).collect();
            let at = *fd_select.first()? as usize;
            font.fd_select = Some((cff.get(at..)?, *cff.get(at)?));
        }
        Some(font)
    }

    /// The font dict glyph `g` uses (CID-keyed fonts).
    fn fd(&self, g: u16) -> Option<usize> {
        let (data, format) = self.fd_select?;
        match format {
            0 => data.get(1 + g as usize).map(|&f| f as usize),
            3 => {
                let ranges = u16_at(data, 1)? as usize;
                let mut found = None;
                for i in 0..ranges {
                    let first = u16_at(data, 3 + i * 3)?;
                    let fd = *data.get(5 + i * 3)?;
                    let next = u16_at(data, 6 + i * 3)?;
                    if g >= first && g < next {
                        found = Some(fd as usize);
                        break;
                    }
                }
                found
            }
            _ => None,
        }
    }

    pub fn outline(&self, glyph: u16) -> Option<Outline> {
        let code = self.charstrings.get(glyph as usize)?;
        let private = match self.fd(glyph) {
            Some(fd) => self.fd_privates.get(fd).copied().unwrap_or_default(),
            None => self.private,
        };
        let mut run = Charstring { globals: self.globals, locals: private.subrs, stack: Vec::with_capacity(48), outline: Outline::default(), x: 0.0, y: 0.0, open: false, stems: 0, width_done: false, depth: 0, ops: 0 };
        run.run(code)?;
        if run.open {
            run.outline.segments.push(Segment::Close);
        }
        Some(run.outline)
    }
}

fn bias(count: usize) -> i32 {
    if count < 1240 {
        107
    } else if count < 33900 {
        1131
    } else {
        32768
    }
}

struct Charstring<'a> {
    globals: Index<'a>,
    locals: Index<'a>,
    stack: Vec<f32>,
    outline: Outline,
    x: f32,
    y: f32,
    open: bool,
    stems: usize,
    width_done: bool,
    depth: u8,
    /// Operators and numbers read, across every subroutine called: a glyph past `MAX_OPS`, or
    /// past `MAX_SEGMENTS` segments, is refused.
    ops: usize,
}

/// The most operators and numbers one glyph's charstring may run, subroutines included.
const MAX_OPS: usize = 1 << 20;

impl Charstring<'_> {
    fn move_to(&mut self, dx: f32, dy: f32) {
        if self.open {
            self.outline.segments.push(Segment::Close);
        }
        self.x += dx;
        self.y += dy;
        self.outline.segments.push(Segment::MoveTo(self.x, self.y));
        self.open = true;
    }
    fn line_to(&mut self, dx: f32, dy: f32) {
        self.x += dx;
        self.y += dy;
        self.outline.segments.push(Segment::LineTo(self.x, self.y));
    }
    fn curve_to(&mut self, d: [f32; 6]) {
        let (x1, y1) = (self.x + d[0], self.y + d[1]);
        let (x2, y2) = (x1 + d[2], y1 + d[3]);
        self.x = x2 + d[4];
        self.y = y2 + d[5];
        self.outline.segments.push(Segment::CubicTo(x1, y1, x2, y2, self.x, self.y));
    }

    /// The first stack-clearing operator may carry the glyph's width first: dropped.
    fn width(&mut self, expected_odd: bool) {
        if !self.width_done {
            self.width_done = true;
            if (self.stack.len() % 2 == 1) == expected_odd && !self.stack.is_empty() {
                self.stack.remove(0);
            }
        }
    }

    fn run(&mut self, code: &[u8]) -> Option<bool> {
        self.depth += 1;
        if self.depth > 10 {
            return None;
        }
        let mut r = Reader::new(code);
        while let Some(b0) = r.u8() {
            self.ops += 1;
            if self.ops > MAX_OPS || self.outline.segments.len() > MAX_SEGMENTS {
                return None;
            }
            match b0 {
                // Stems: only counted, for the hint masks' size
                1 | 3 | 18 | 23 => {
                    self.width(true);
                    self.stems += self.stack.len() / 2;
                    self.stack.clear();
                }
                19 | 20 => {
                    self.width(true);
                    self.stems += self.stack.len() / 2;
                    self.stack.clear();
                    r.skip(self.stems.div_ceil(8));
                }
                21 => {
                    self.width(true);
                    let (dx, dy) = (*self.stack.first()?, *self.stack.get(1)?);
                    self.move_to(dx, dy);
                    self.stack.clear();
                }
                22 => {
                    self.width(false);
                    let dx = *self.stack.first()?;
                    self.move_to(dx, 0.0);
                    self.stack.clear();
                }
                4 => {
                    self.width(false);
                    let dy = *self.stack.first()?;
                    self.move_to(0.0, dy);
                    self.stack.clear();
                }
                5 => {
                    let s = std::mem::take(&mut self.stack);
                    for p in s.as_chunks::<2>().0 {
                        self.line_to(p[0], p[1]);
                    }
                }
                6 | 7 => {
                    let s = std::mem::take(&mut self.stack);
                    let mut horizontal = b0 == 6;
                    for &d in &s {
                        if horizontal { self.line_to(d, 0.0) } else { self.line_to(0.0, d) }
                        horizontal = !horizontal;
                    }
                }
                8 => {
                    let s = std::mem::take(&mut self.stack);
                    for c in s.as_chunks::<6>().0 {
                        self.curve_to([c[0], c[1], c[2], c[3], c[4], c[5]]);
                    }
                }
                24 => {
                    let s = std::mem::take(&mut self.stack);
                    let curves = (s.len().saturating_sub(2)) / 6;
                    for c in s.as_chunks::<6>().0.iter().take(curves) {
                        self.curve_to([c[0], c[1], c[2], c[3], c[4], c[5]]);
                    }
                    if s.len() >= 2 {
                        self.line_to(s[s.len() - 2], s[s.len() - 1]);
                    }
                }
                25 => {
                    let s = std::mem::take(&mut self.stack);
                    let lines = (s.len().saturating_sub(6)) / 2;
                    for p in s.as_chunks::<2>().0.iter().take(lines) {
                        self.line_to(p[0], p[1]);
                    }
                    if let Some(c) = s.get(lines * 2..lines * 2 + 6) {
                        self.curve_to([c[0], c[1], c[2], c[3], c[4], c[5]]);
                    }
                }
                26 => {
                    // vvcurveto: dx1? {dya dxb dyb dyc}+
                    let mut s = std::mem::take(&mut self.stack);
                    let mut dx1 = 0.0;
                    if s.len() % 4 == 1 {
                        dx1 = s.remove(0);
                    }
                    for c in s.as_chunks::<4>().0 {
                        self.curve_to([dx1, c[0], c[1], c[2], 0.0, c[3]]);
                        dx1 = 0.0;
                    }
                }
                27 => {
                    // hhcurveto: dy1? {dxa dxb dyb dxc}+
                    let mut s = std::mem::take(&mut self.stack);
                    let mut dy1 = 0.0;
                    if s.len() % 4 == 1 {
                        dy1 = s.remove(0);
                    }
                    for c in s.as_chunks::<4>().0 {
                        self.curve_to([c[0], dy1, c[1], c[2], c[3], 0.0]);
                        dy1 = 0.0;
                    }
                }
                30 | 31 => {
                    // vhcurveto / hvcurveto: alternating, with a last extra delta
                    let s = std::mem::take(&mut self.stack);
                    let mut horizontal = b0 == 31;
                    let mut i = 0;
                    while i + 4 <= s.len() {
                        let last = s.len() - i == 5;
                        let extra = if last { s[i + 4] } else { 0.0 };
                        if horizontal {
                            self.curve_to([s[i], 0.0, s[i + 1], s[i + 2], extra, s[i + 3]]);
                        } else {
                            self.curve_to([0.0, s[i], s[i + 1], s[i + 2], s[i + 3], extra]);
                        }
                        horizontal = !horizontal;
                        i += if last { 5 } else { 4 };
                    }
                }
                10 | 29 => {
                    let index = if b0 == 10 { self.locals } else { self.globals };
                    let n = self.stack.pop()? as i32 + bias(index.count);
                    let sub = index.get(usize::try_from(n).ok()?)?;
                    if self.run(sub)? {
                        return Some(true);
                    }
                }
                11 => {
                    self.depth -= 1;
                    return Some(false);
                }
                14 => {
                    self.width(true);
                    self.depth -= 1;
                    return Some(true);
                }
                12 => {
                    let b1 = r.u8()?;
                    let s = std::mem::take(&mut self.stack);
                    match b1 {
                        34 if s.len() >= 7 => {
                            // hflex
                            let y = self.y;
                            self.curve_to([s[0], 0.0, s[1], s[2], s[3], 0.0]);
                            self.curve_to([s[4], 0.0, s[5], y - self.y, s[6], 0.0]);
                        }
                        35 if s.len() >= 12 => {
                            self.curve_to([s[0], s[1], s[2], s[3], s[4], s[5]]);
                            self.curve_to([s[6], s[7], s[8], s[9], s[10], s[11]]);
                        }
                        36 if s.len() >= 9 => {
                            // hflex1
                            let y = self.y;
                            self.curve_to([s[0], s[1], s[2], s[3], s[4], 0.0]);
                            let dy = y - (self.y + s[7]);
                            self.curve_to([s[5], 0.0, s[6], s[7], s[8], dy]);
                        }
                        37 if s.len() >= 11 => {
                            // flex1: the last point moves along whichever axis moved most
                            let (sx, sy) = (self.x, self.y);
                            self.curve_to([s[0], s[1], s[2], s[3], s[4], s[5]]);
                            let (x2, y2) = (self.x + s[6] + s[8], self.y + s[7] + s[9]);
                            let (dx, dy) = (x2 - sx, y2 - sy);
                            let (ex, ey) = if dx.abs() > dy.abs() { (s[10], sy - y2) } else { (sx - x2, s[10]) };
                            self.curve_to([s[6], s[7], s[8], s[9], ex, ey]);
                        }
                        _ => {}
                    }
                }
                28 => self.stack.push(r.i16()? as f32),
                32..=246 => self.stack.push(b0 as f32 - 139.0),
                247..=250 => self.stack.push((b0 as f32 - 247.0) * 256.0 + r.u8()? as f32 + 108.0),
                251..=254 => self.stack.push(-(b0 as f32 - 251.0) * 256.0 - r.u8()? as f32 - 108.0),
                255 => self.stack.push(r.i32()? as f32 / 65536.0),
                _ => self.stack.clear(),
            }
            if self.stack.len() > 513 {
                return None;
            }
        }
        self.depth -= 1;
        Some(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An operand as a charstring writes a small number.
    fn n(v: i32) -> u8 {
        (v + 139) as u8
    }

    fn run(code: &[u8], locals: Index<'_>) -> Outline {
        let mut c = Charstring { globals: Index::default(), locals, stack: Vec::new(), outline: Outline::default(), x: 0.0, y: 0.0, open: false, stems: 0, width_done: false, depth: 0, ops: 0 };
        c.run(code).unwrap();
        c.outline
    }

    #[test]
    fn moves_lines_and_curves_are_relative() {
        // rmoveto 10 20, rlineto 30 0 0 40, rrcurveto 1 2 3 4 5 6, endchar
        let o = run(&[n(10), n(20), 21, n(30), n(0), n(0), n(40), 5, n(1), n(2), n(3), n(4), n(5), n(6), 8, 14], Index::default());
        assert_eq!(o.segments[0], Segment::MoveTo(10.0, 20.0));
        assert_eq!(o.segments[2], Segment::LineTo(40.0, 60.0));
        assert_eq!(o.segments[3], Segment::CubicTo(41.0, 62.0, 44.0, 66.0, 49.0, 72.0));
    }

    #[test]
    fn a_width_before_the_first_move_is_dropped() {
        // width 500 (as a two-byte number), then rmoveto 1 2
        let o = run(&[28, 0x01, 0xf4, n(1), n(2), 21, 14], Index::default());
        assert_eq!(o.segments[0], Segment::MoveTo(1.0, 2.0));
    }

    #[test]
    fn hint_masks_are_skipped_by_the_stems_counted() {
        // hstem with two stems (4 args), hintmask with one byte, then hmoveto 7
        let o = run(&[n(0), n(10), n(20), n(10), 1, 19, 0b1100_0000, n(7), 22, 14], Index::default());
        assert_eq!(o.segments[0], Segment::MoveTo(7.0, 0.0));
    }

    #[test]
    fn local_subroutines_are_called_with_their_bias() {
        // An INDEX of one subroutine: rlineto 5 5, return
        let sub = [n(5), n(5), 5, 11];
        let mut data = vec![0, 1, 1, 1, 1 + sub.len() as u8];
        data.extend(sub);
        let (locals, end) = Index::parse(&data, 0).unwrap();
        assert_eq!((locals.count, end), (1, data.len()));
        // rmoveto 0 0, callsubr -107 (subroutine 0 with the bias of 107), endchar
        let o = run(&[n(0), n(0), 21, n(-107), 10, 14], locals);
        assert_eq!(o.segments[1], Segment::LineTo(5.0, 5.0));
    }

    #[test]
    fn dicts_read_their_operators_and_operands() {
        // 17 (CharStrings) at 1000, then 12 36 (FDArray) at 2000
        let mut d = vec![28, 0x03, 0xe8, 17];
        d.extend([28, 0x07, 0xd0, 12, 36]);
        let parsed = dict(&d);
        assert_eq!(op(&parsed, 17), Some(&[1000.0][..]));
        assert_eq!(op(&parsed, 1236), Some(&[2000.0][..]));
        assert_eq!(bias(100), 107);
        assert_eq!(bias(2000), 1131);
        assert_eq!(bias(40000), 32768);
    }

    #[test]
    fn subroutines_that_multiply_work_are_stopped() {
        // Subroutine 0 calls itself: it would nest without end
        let sub0 = [n(1), n(1), 5, n(-107), 10, 11];
        let mut data = vec![0, 1, 1, 1, 1 + sub0.len() as u8];
        data.extend(sub0);
        let (locals, _) = Index::parse(&data, 0).unwrap();
        let mut c = Charstring { globals: Index::default(), locals, stack: Vec::new(), outline: Outline::default(), x: 0.0, y: 0.0, open: false, stems: 0, width_done: false, depth: 0, ops: 0 };
        assert!(c.run(&[n(0), n(0), 21, n(-107), 10, 14]).is_none(), "it nests too deep");
        // Subroutine 0 draws a line, and each one after it calls the one before ten times: six
        // levels deep is a million lines, from a few bytes
        let mut subs: Vec<Vec<u8>> = vec![vec![n(1), n(1), 5, 11]];
        for k in 1..7 {
            let mut sub = Vec::new();
            for _ in 0..10 {
                sub.extend([n(k - 1 - 107), 10]);
            }
            sub.push(11);
            subs.push(sub);
        }
        let mut data = vec![0, subs.len() as u8, 2];
        let mut offset = 1u16;
        data.extend(offset.to_be_bytes());
        for sub in &subs {
            offset += sub.len() as u16;
            data.extend(offset.to_be_bytes());
        }
        data.extend(subs.concat());
        let (locals, _) = Index::parse(&data, 0).unwrap();
        let mut c = Charstring { globals: Index::default(), locals, stack: Vec::new(), outline: Outline::default(), x: 0.0, y: 0.0, open: false, stems: 0, width_done: false, depth: 0, ops: 0 };
        assert!(c.run(&[n(0), n(0), 21, n(6 - 107), 10, 14]).is_none(), "stopped by the budget");
        assert!(c.outline.segments.len() <= MAX_SEGMENTS + 1);
        // A charstring that only draws: a million lines is past the segment limit
        let mut code = vec![n(0), n(0), 21];
        for _ in 0..70_000 {
            code.extend([n(1), n(1), 5]);
        }
        let mut c = Charstring { globals: Index::default(), locals: Index::default(), stack: Vec::new(), outline: Outline::default(), x: 0.0, y: 0.0, open: false, stems: 0, width_done: false, depth: 0, ops: 0 };
        assert!(c.run(&code).is_none());
    }
}
