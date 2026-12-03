//! CFF outlines (Type 2 charstrings), as OpenType fonts with `CFF ` tables have, CID-keyed ones
//! (most CJK fonts) included.

use crate::outline::{MAX_SEGMENTS, Outline, Segment, take};
#[cfg(test)]
use crate::outline::MAX_OPS;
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
        let offsets = at.checked_add(3)?;
        let base = offsets.checked_add((count + 1) * off_size - 1)?;
        let index = Index { data, count, off_size, offsets, base };
        let end = base.checked_add(index.offset(count)?)?;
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
        self.data.get(self.base.checked_add(a)?..self.base.checked_add(b)?)
    }
}

#[cfg(test)]
thread_local! {
    static DICT_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    static FD_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The DICT bytes this thread has read.
#[cfg(test)]
pub(crate) fn dict_bytes() -> usize {
    DICT_BYTES.with(|b| b.get())
}

/// The longest DICT read. A font's DICTs hold a few hundred bytes at most (each operator once,
/// with no more than 48 operands), and a glyph's Private DICT is read each time it's drawn, so
/// a longer one, which only a font made to be slow has, is taken as empty.
const MAX_DICT: usize = 1 << 16;

/// A DICT's operators and their operands.
fn dict(data: &[u8]) -> Vec<(u16, Vec<f64>)> {
    let mut out = Vec::new();
    if data.len() > MAX_DICT {
        return out;
    }
    #[cfg(test)]
    DICT_BYTES.with(|b| b.set(b.get() + data.len()));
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

/// Where a font dict's Private DICT says its local subroutines are, if it has them, and the
/// DICT bytes read for it.
fn private_subrs(cff: &[u8], top: &[(u16, Vec<f64>)]) -> (Option<usize>, usize) {
    let mut read = 0;
    let found = (|| {
        let &[size, offset] = op(top, 18)? else { return None };
        let (size, offset) = (size as usize, offset as usize);
        let data = cff.get(offset..offset.checked_add(size)?)?;
        read = dict_len(data);
        let subrs = *op(&dict(data), 19)?.first()?;
        offset.checked_add(subrs as usize)
    })();
    (found, read)
}

/// The bytes `dict` reads of `data`.
fn dict_len(data: &[u8]) -> usize {
    if data.len() > MAX_DICT { 0 } else { data.len() }
}

/// Where a CFF table's parts are, from its start: read once with the font, so drawing a glyph
/// reads only what that glyph uses.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    charstrings: usize,
    globals: usize,
    /// The local subroutines (of the top DICT's Private DICT).
    subrs: Option<usize>,
    /// For CID-keyed fonts: the font dicts, and which one each glyph uses.
    fd_array: Option<usize>,
    fd_select: Option<usize>,
}

impl Layout {
    pub fn parse(cff: &[u8]) -> Option<Layout> {
        let header = *cff.get(2)? as usize;
        let (_names, at) = Index::parse(cff, header)?;
        let (tops, at) = Index::parse(cff, at)?;
        let (_strings, globals) = Index::parse(cff, at)?;
        Index::parse(cff, globals)?;
        let top = dict(tops.get(0)?);
        let charstrings = *op(&top, 17)?.first()? as usize;
        Index::parse(cff, charstrings)?;
        let mut layout = Layout { charstrings, globals, subrs: private_subrs(cff, &top).0, fd_array: None, fd_select: None };
        if let (Some(fd_array), Some(fd_select)) = (op(&top, 1236), op(&top, 1237)) {
            layout.fd_array = Some(*fd_array.first()? as usize);
            layout.fd_select = Some(*fd_select.first()? as usize);
        }
        Some(layout)
    }
}

pub(crate) struct Cff<'a> {
    cff: &'a [u8],
    charstrings: Index<'a>,
    globals: Index<'a>,
    subrs: Index<'a>,
    /// For CID-keyed fonts: the font dicts, and which one each glyph uses.
    fds: Option<(Index<'a>, &'a [u8], u8)>,
}

impl<'a> Cff<'a> {
    /// The table `cff`, laid out as `layout` (from the same table) says.
    pub fn new(cff: &'a [u8], layout: &Layout) -> Option<Cff<'a>> {
        let index = |at: usize| Index::parse(cff, at).map(|(i, _)| i);
        let subrs = layout.subrs.and_then(index).unwrap_or_default();
        let mut font = Cff { cff, charstrings: index(layout.charstrings)?, globals: index(layout.globals)?, subrs, fds: None };
        if let (Some(fd_array), Some(at)) = (layout.fd_array, layout.fd_select) {
            font.fds = Some((index(fd_array)?, cff.get(at..)?, *cff.get(at)?));
        }
        Some(font)
    }

    /// The font dict glyph `g` uses (CID-keyed fonts).
    fn fd(&self, g: u16) -> Option<usize> {
        let (_, data, format) = self.fds?;
        match format {
            0 => data.get(1 + g as usize).map(|&f| f as usize),
            3 => {
                // Ranges in order of their first glyph, as the format has them, so the one
                // holding `g` is found by binary search however many the font lists
                let ranges = u16_at(data, 1)? as usize;
                let (mut lo, mut hi) = (0, ranges);
                while lo < hi {
                    #[cfg(test)]
                    FD_STEPS.with(|s| s.set(s.get() + 1));
                    let mid = (lo + hi) / 2;
                    if u16_at(data, 3 + mid * 3)? <= g {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                // The last range starting at or before `g`, ending (where the next starts, or the
                // sentinel) after it
                let i = lo.checked_sub(1)?;
                let next = u16_at(data, 6 + i * 3)?;
                if g < next { data.get(5 + i * 3).map(|&fd| fd as usize) } else { None }
            }
            _ => None,
        }
    }

    /// Glyph `glyph`'s outline, each operator, number and DICT byte read taken from `left`.
    pub fn outline(&self, glyph: u16, left: &mut usize) -> Option<Outline> {
        let code = self.charstrings.get(glyph as usize)?;
        // A CID-keyed font's glyph has the local subroutines of its own font dict's Private DICT,
        // read for it alone
        let locals = match (self.fds, self.fd(glyph)) {
            (Some((fds, _, _)), Some(fd)) => {
                let font_dict = fds.get(fd).unwrap_or_default();
                take(left, dict_len(font_dict))?;
                let (subrs, read) = private_subrs(self.cff, &dict(font_dict));
                take(left, read)?;
                subrs.and_then(|at| Index::parse(self.cff, at)).map(|(i, _)| i).unwrap_or_default()
            }
            _ => self.subrs,
        };
        let mut run = Charstring { globals: self.globals, locals, stack: Vec::with_capacity(48), outline: Outline::default(), x: 0.0, y: 0.0, open: false, stems: 0, width_done: false, depth: 0, left: *left };
        let done = run.run(code);
        *left = run.left;
        done?;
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
    /// The operators and numbers it may still read, across every subroutine called: a glyph
    /// that would read more (at most `MAX_OPS`), or makes more than `MAX_SEGMENTS` segments, is
    /// refused.
    left: usize,
}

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
            take(&mut self.left, 1)?;
            if self.outline.segments.len() > MAX_SEGMENTS {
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
        let mut c = Charstring { globals: Index::default(), locals, stack: Vec::new(), outline: Outline::default(), x: 0.0, y: 0.0, open: false, stems: 0, width_done: false, depth: 0, left: MAX_OPS };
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
    fn a_glyphs_font_dict_is_found_in_a_few_steps_however_many_ranges() {
        // FDSelect format 3: 65,535 ranges of one glyph each, glyph k in font dict k % 256, then
        // the sentinel
        let ranges = 65_535usize;
        let mut data = vec![3];
        data.extend((ranges as u16).to_be_bytes());
        for k in 0..ranges {
            data.extend((k as u16).to_be_bytes());
            data.push(k as u8);
        }
        data.extend(0xffffu16.to_be_bytes());
        let before = FD_STEPS.with(|s| s.get());
        assert_eq!((cff_fd(&data, 0), cff_fd(&data, 300), cff_fd(&data, 65_534), cff_fd(&data, 65_535)), (Some(0), Some(44), Some(254), None));
        let steps = FD_STEPS.with(|s| s.get()) - before;
        assert!(steps <= 4 * 17, "{steps} ranges read for four glyphs");
        // A glyph before the first range has no font dict
        let mut late = vec![3, 0, 1, 0, 10, 7, 0, 20];
        assert_eq!((cff_fd(&late, 5), cff_fd(&late, 10), cff_fd(&late, 19), cff_fd(&late, 20)), (None, Some(7), Some(7), None));
        late.truncate(7);
        assert_eq!(cff_fd(&late, 10), None, "no sentinel");
    }

    fn cff_fd(data: &[u8], g: u16) -> Option<usize> {
        Cff { cff: &[], charstrings: Index::default(), globals: Index::default(), subrs: Index::default(), fds: Some((Index::default(), data, 3)) }.fd(g)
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
        let mut c = Charstring { globals: Index::default(), locals, stack: Vec::new(), outline: Outline::default(), x: 0.0, y: 0.0, open: false, stems: 0, width_done: false, depth: 0, left: MAX_OPS };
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
        let mut c = Charstring { globals: Index::default(), locals, stack: Vec::new(), outline: Outline::default(), x: 0.0, y: 0.0, open: false, stems: 0, width_done: false, depth: 0, left: MAX_OPS };
        assert!(c.run(&[n(0), n(0), 21, n(6 - 107), 10, 14]).is_none(), "stopped by the budget");
        assert!(c.outline.segments.len() <= MAX_SEGMENTS + 1);
        // A charstring that only draws: a million lines is past the segment limit
        let mut code = vec![n(0), n(0), 21];
        for _ in 0..70_000 {
            code.extend([n(1), n(1), 5]);
        }
        let mut c = Charstring { globals: Index::default(), locals: Index::default(), stack: Vec::new(), outline: Outline::default(), x: 0.0, y: 0.0, open: false, stems: 0, width_done: false, depth: 0, left: MAX_OPS };
        assert!(c.run(&code).is_none());
    }
}
