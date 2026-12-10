//! # Fabric Text
//!
//! Fabric UI's text: fonts, laying out text into lines of positioned glyphs, and the glyph
//! atlas they're drawn from.
//!
//! - **Fonts** ([`Fonts`]): Noto Sans is bundled as [`FontId::DEFAULT`]; more are added with
//!   [`Fonts::add_font`]. A character a font lacks is drawn from another loaded font, or (with
//!   the `system-fonts` feature) from the system's fonts, read the first time one is needed.
//! - **Shaping** with [`fabric_shape`]: kerning, ligatures, marks, emoji sequences, and (with
//!   `arabic`) Arabic letter forms.
//! - **Direction** (with `bidi`): right-to-left and mixed text in visual order, with carets
//!   and clicks following the characters.
//! - **Wrapping** at spaces, and between ideographs.
//! - **Colour emoji** (with `color`).
//! - **Rich text** ([`Fonts::layout_spans`]): spans of their own font, size, weight, slant and
//!   decoration laid out as one paragraph, sharing its wrapping and direction. A family's bold
//!   and italic faces are added with [`Fonts::add_face`] and chosen by weight and slant as CSS
//!   chooses them; without one, bold and italic are drawn from the regular face, thickened or
//!   slanted.
//!
//! Layouts are kept between frames, so text drawn every frame is laid out once, and shared
//! rather than copied ([`Fonts::layout_shared`]), so drawing what's in view of a long text
//! ([`Galley::glyphs_between`]) costs what's in view.
//!
//! **Call [`Fonts::begin_frame`] (or [`Fonts::begin_frame_at`]) as each frame starts**, before
//! its text is laid out (`fabric_ui`'s `Context` does). A full glyph atlas starts again only
//! then, so the places a frame's text was given stay its own until it's drawn, and the limits a
//! frame has start over then too. `Fonts` used without it degrades for good: once the atlas
//! fills, new glyphs are drawn as nothing; once a frame's system font searches are spent, no
//! more characters are looked for in the installed fonts; and large layouts are kept without
//! end.

mod atlas;
#[cfg(feature = "system-fonts")]
mod system;

pub use atlas::{Atlas, AtlasHeld, AtlasUpdate};
#[cfg(feature = "system-fonts")]
pub use system::{DiskFontFiles, FontFile, FontFiles, MemoryFontFiles, SystemFontSource};
use fabric_font::Font;
use fabric_unicode::LineBreak;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub use fabric_geom::{Rect, Vec2, vec2};

/// Which loaded font to use (in the order they were added). `FontId::DEFAULT` is the bundled
/// Noto Sans.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontId(pub usize);

impl FontId {
    pub const DEFAULT: FontId = FontId(0);
    /// The bundled Noto Sans Mono (the `mono` feature): its Regular and Bold faces, loaded by
    /// `Fonts::new` after Noto Sans.
    #[cfg(feature = "mono")]
    pub const MONO: FontId = FontId(1);
}

/// Families that stand for CSS's generic `serif`, `monospace` and `cursive`: those that usually
/// ship with Linux, macOS and Windows.
const GENERIC_SERIF: [&str; 6] = ["DejaVu Serif", "Noto Serif", "Liberation Serif", "Times New Roman", "Times", "Georgia"];
const GENERIC_MONO: [&str; 7] = ["DejaVu Sans Mono", "Noto Sans Mono", "Liberation Mono", "Cascadia Mono", "Consolas", "Menlo", "Courier New"];
const GENERIC_CURSIVE: [&str; 4] = ["Comic Sans MS", "Comic Neue", "Segoe Print", "Chalkboard SE"];

/// Noto Sans Regular (SIL Open Font License 1.1, see `fonts/`).
pub const DEFAULT_FONT: &[u8] = include_bytes!("../fonts/NotoSans-Regular.ttf");

/// Noto Sans Mono Regular and Bold (SIL Open Font License 1.1), each a subset of the whole font:
/// Basic Latin, Latin-1, Latin Extended-A, punctuation, the euro and trade mark signs, the four
/// arrows, box drawing, blocks and geometric shapes (`fonts/README.md` says how they were made). `Fonts::new`
/// loads them as `FontId::MONO` (the `mono` feature).
#[cfg(feature = "mono")]
pub const MONO_FONTS: [&[u8]; 2] = [include_bytes!("../fonts/NotoSansMono-Regular.ttf"), include_bytes!("../fonts/NotoSansMono-Bold.ttf")];

/// One glyph of laid-out text.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PlacedGlyph {
    /// Where to draw it, relative to the text's top-left, in points.
    pub rect: Rect,
    /// Atlas pixel rectangle (x0, y0, x1, y1).
    pub atlas: [u32; 4],
    /// A colour glyph (an emoji), drawn as it is rather than in the text's colour.
    pub color: bool,
    /// The span it belongs to (its index in what `Fonts::layout_spans` was given; 0 for plain
    /// text), so it's drawn in that span's colour.
    pub span: u32,
}

/// How a span of rich text is drawn (see `Fonts::layout_spans`). Colours are the drawer's: a
/// galley's glyphs and decorations say which span they're from.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SpanStyle {
    pub font: FontId,
    /// In points.
    pub size: f32,
    /// 100 to 900, as CSS: 400 is regular, 700 bold.
    pub weight: u16,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    /// A box behind the text (inline code), from its top to its bottom.
    pub background: bool,
    /// Room added after each character (a cluster: a letter and its marks), in points, as CSS's
    /// `letter-spacing`: headings in capitals spaced out. 0 for none.
    pub letter_spacing: f32,
}

impl SpanStyle {
    /// Regular text in `font` at `size` points, undecorated.
    pub fn new(font: FontId, size: f32) -> SpanStyle {
        SpanStyle { font, size, weight: 400, italic: false, underline: false, strikethrough: false, background: false, letter_spacing: 0.0 }
    }

    /// Whether text in the two styles is shaped alike: they differ in decoration at most, so a
    /// word across them is shaped as one (Arabic letters keep joining across an underline).
    fn shapes_as(&self, other: &SpanStyle) -> bool {
        self.font == other.font && self.size.to_bits() == other.size.to_bits() && self.weight == other.weight && self.italic == other.italic
    }

    fn key(&self) -> SpanKey {
        let deco = u8::from(self.underline) | u8::from(self.strikethrough) << 1 | u8::from(self.background) << 2;
        SpanKey { font: self.font.0, size: self.size.to_bits(), weight: self.weight, italic: self.italic, deco, spacing: self.letter_spacing.to_bits() }
    }
}

/// What a decoration is.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DecorationKind {
    Underline,
    Strikethrough,
    /// The box behind a span with `background`.
    Background,
}

/// A line or box drawn with a span's text, relative to the text's top-left: one per piece of
/// the span on each row.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Decoration {
    pub span: u32,
    pub kind: DecorationKind,
    pub rect: Rect,
}

/// One line of laid-out text.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Top of the line, relative to the text's top-left.
    pub y: f32,
    /// How tall the line is: its tallest span's line height (the font's, for plain text).
    pub height: f32,
    /// Its baseline, from the text's top: one for every span on the line.
    pub baseline: f32,
    /// Index of the row's first character (in chars, not bytes).
    pub char_start: usize,
    /// x of the caret before every character on the row, from its first character, then the
    /// row's end (`len = chars on the row + 1`). In right-to-left text these run right to left.
    pub x: Vec<f32>,
    /// Where each character on the row is drawn: its left and right x, whatever its direction.
    pub spans: Vec<[f32; 2]>,
}

/// Laid-out text, ready to draw.
///
/// Its glyphs, decorations and rows are the app's to change (to draw only part of it, say).
/// Drawing finds what's in view by where they were laid out, while the glyphs and decorations are
/// as many as they were and the first and last of each reach as far up and down as they did;
/// otherwise it goes through all of them. (A glyph moved up or down by itself, all else as it was,
/// may be missed: move them all, or lay the text out again.) Asking where characters are
/// (`char_at`, `caret_pos`, ...) never fails however rows are changed, emptied or removed.
///
/// What a layout keeps to, whatever the text and width (and font):
///
/// - What hangs at a row's end (its spaces, and the isolate and embedding controls among and
///   after them, as bidi's rule L1 has them) takes no room: it isn't underlined, and isn't in
///   `size.x`.
/// - Each row starts at 0: its text's left edge is at 0. Only hanging spaces of a right-to-left
///   paragraph, at the left of its rows, are left of 0; a row of nothing but spaces is laid out
///   from 0, as is every row of a left-to-right paragraph.
/// - `size.x` is the widest row's text, and no wider than the wrap width unless a row holds one
///   glyph (a cluster or ligature) wider.
/// - Decorations, and `underline_rects`, are within `0..size.x`, as are the characters and
///   carets of each row's text.
/// - Carets are in logical order within a run of one direction: rising left to right, falling
///   right to left.
/// - A character drawn as nothing (a control, a mark of direction, a joiner) takes no width, in
///   a cluster or ligature too, and sits at a neighbour's edge: where the character before it
///   ends, or, before anything drawn on its row, where the one after it starts. One a font
///   draws as something (its ccmp making ZWSP a letter) takes that room, alone in its cluster.
/// - The pen never goes back: a font's positioning taking more than a glyph's advance off it
///   leaves it none, so characters and carets never go back within a run.
/// - A wrapped row always has something drawn on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Galley {
    pub glyphs: Vec<PlacedGlyph>,
    pub rows: Vec<Row>,
    pub size: Vec2,
    /// The line height of the text's font (its first span's); each row has its own `height`,
    /// which is this for plain text.
    pub line_height: f32,
    /// Underlines, strikethroughs and backgrounds of rich text's spans.
    pub decorations: Vec<Decoration>,
    /// The font it was laid out in (its first span's; characters that font lacks may come
    /// from others).
    pub font: FontId,
    /// Each row's glyphs and decorations and how far up and down they reach, to find what's
    /// drawn between two heights (`glyphs_between`). Empty in a galley made otherwise, which
    /// then goes through all of them.
    ink: Vec<RowInk>,
    /// What the glyphs and decorations were as `ink` was made: it's used only while they still
    /// are.
    ink_of: InkOf,
    /// Each row's first character and end, and where its text ends before the spaces it ends
    /// with, as laid out: an underline found on the layout stops there (`underline_rects`).
    /// Used for a row while it still starts and ends where it did.
    text_ends: Vec<[usize; 3]>,
}

/// How many glyphs and decorations a galley has, and how far up and down the first and last of
/// each reach: cheap to compare each time it's drawn, so a galley the app has cut short, added
/// to, or moved isn't drawn from `ink` made for what it was.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
struct InkOf {
    glyphs: usize,
    decorations: usize,
    /// The top and bottom of the first and last glyph, then of the first and last decoration.
    ends: [[f32; 2]; 4],
}

impl InkOf {
    fn of(glyphs: &[PlacedGlyph], decorations: &[Decoration]) -> InkOf {
        let y = |r: Option<Rect>| r.map_or([0.0; 2], |r| [r.min.y, r.max.y]);
        InkOf {
            glyphs: glyphs.len(),
            decorations: decorations.len(),
            ends: [
                y(glyphs.first().map(|g| g.rect)),
                y(glyphs.last().map(|g| g.rect)),
                y(decorations.first().map(|d| d.rect)),
                y(decorations.last().map(|d| d.rect)),
            ],
        }
    }
}

/// Where a row's glyphs and decorations end in a galley's (they come row by row), and how far
/// up and down what's drawn reaches: the highest anything of this row and those after it
/// reaches, and the lowest anything of this row and those before it does. Both only grow from
/// row to row, so the rows reaching into a view are found by halving, wherever a font puts a
/// mark.
#[derive(Copy, Clone, Debug, PartialEq)]
struct RowInk {
    glyph_end: usize,
    decoration_end: usize,
    top: f32,
    bottom: f32,
}

/// A layout shared with the one `Fonts` keeps (`Fonts::layout_shared`): cloned without copying
/// its glyphs or rows.
#[derive(Clone, Debug)]
pub struct SharedGalley {
    pub galley: Arc<Galley>,
    /// `Fonts::kept_generation` as the layout was given, when it's kept: it stays what laying out
    /// its text again gives while that's the same. None when it isn't (glyphs left out, or
    /// characters still to search for): it's laid out again in a later frame.
    pub kept: Option<u64>,
}

impl SharedGalley {
    /// Whether it's still what laying out its text with `fonts` gives.
    pub fn is_current(&self, fonts: &Fonts) -> bool {
        self.kept == Some(fonts.kept_generation())
    }
}

impl std::ops::Deref for SharedGalley {
    type Target = Galley;
    fn deref(&self) -> &Galley {
        &self.galley
    }
}

impl Galley {
    /// The glyphs drawn between `top` and `bottom` (relative to the text's top-left), and others
    /// of their rows: found by halving, as glyphs come row by row, so drawing what's in view of
    /// a long text goes through only those. A glyph a font puts far from its row is found too.
    /// All of them when the glyphs or decorations were changed since (see `Galley`).
    pub fn glyphs_between(&self, top: f32, bottom: f32) -> &[PlacedGlyph] {
        match self.rows_between(top, bottom) {
            Some(_) if !self.ink_fits() => &self.glyphs,
            Some((a, b)) => &self.glyphs[self.ink_start(a, |k| k.glyph_end)..self.ink[b - 1].glyph_end],
            None if self.ink.is_empty() || !self.ink_fits() => &self.glyphs,
            None => &[],
        }
    }

    /// The decorations between `top` and `bottom`, as `glyphs_between` finds glyphs.
    pub fn decorations_between(&self, top: f32, bottom: f32) -> &[Decoration] {
        match self.rows_between(top, bottom) {
            Some(_) if !self.ink_fits() => &self.decorations,
            Some((a, b)) => &self.decorations[self.ink_start(a, |k| k.decoration_end)..self.ink[b - 1].decoration_end],
            None if self.ink.is_empty() || !self.ink_fits() => &self.decorations,
            None => &[],
        }
    }

    /// Whether `ink` is still of the glyphs and decorations it was made for (see `Galley`).
    fn ink_fits(&self) -> bool {
        InkOf::of(&self.glyphs, &self.decorations) == self.ink_of
    }

    /// The rows `a..b` whose glyphs and decorations may reach between `top` and `bottom`: none
    /// before `a` or from `b` do. None when no row does, or the galley has no `ink`.
    fn rows_between(&self, top: f32, bottom: f32) -> Option<(usize, usize)> {
        let a = self.ink.partition_point(|k| k.bottom < top);
        let b = self.ink.partition_point(|k| k.top <= bottom);
        (a < b).then_some((a, b))
    }

    /// Where row `a`'s glyphs (or decorations, by `end`) start.
    fn ink_start(&self, a: usize, end: impl Fn(&RowInk) -> usize) -> usize {
        if a == 0 { 0 } else { end(&self.ink[a - 1]) }
    }

    /// Fills in `ink`, from where each row's glyphs and decorations end (`ends`).
    fn index_ink(&mut self, ends: &[[usize; 2]]) {
        let mut ink: Vec<RowInk> = Vec::with_capacity(self.rows.len());
        let (mut g0, mut d0, mut lowest) = (0, 0, f32::NEG_INFINITY);
        for (row, &[g1, d1]) in self.rows.iter().zip(ends) {
            let (mut top, mut bottom) = (row.y, row.y + row.height);
            for r in self.glyphs[g0..g1].iter().map(|g| g.rect).chain(self.decorations[d0..d1].iter().map(|d| d.rect)) {
                (top, bottom) = (top.min(r.min.y), bottom.max(r.max.y));
            }
            lowest = lowest.max(bottom);
            ink.push(RowInk { glyph_end: g1, decoration_end: d1, top, bottom: lowest });
            (g0, d0) = (g1, d1);
        }
        let mut highest = f32::INFINITY;
        for k in ink.iter_mut().rev() {
            highest = highest.min(k.top);
            k.top = highest;
        }
        self.ink = if ink.len() == self.rows.len() { ink } else { Vec::new() };
        self.ink_of = InkOf::of(&self.glyphs, &self.decorations);
    }

    /// The character index nearest to point `p` (relative to the text's top-left). Its row is
    /// found by halving, as are those of `char_under` and `selection_rects`, so a long text costs
    /// no more than a short one. 0 with no rows, and a row's first character when it has no
    /// carets (rows are the app's to change).
    pub fn char_at(&self, p: Vec2) -> usize {
        let row = self.rows.partition_point(|r| r.y <= p.y).saturating_sub(1);
        let Some(r) = self.rows.get(row) else { return 0 };
        let mut best = 0;
        for (i, x) in r.x.iter().enumerate() {
            if (x - p.x).abs() < (r.x[best] - p.x).abs() {
                best = i;
            }
        }
        r.char_start.saturating_add(best)
    }

    /// Where characters `start..end` are drawn, as rectangles to highlight a selection: one or
    /// more per row, since right-to-left text beside left-to-right can split a selection into
    /// separate spans on screen.
    pub fn selection_rects(&self, start: usize, end: usize) -> Vec<Rect> {
        let mut out = Vec::new();
        let first = self.rows.partition_point(|r| r.char_start.saturating_add(r.spans.len()) <= start);
        for row in self.rows[first..].iter().take_while(|r| r.char_start < end) {
            let (rs, re) = (row.char_start, row.char_start.saturating_add(row.spans.len()));
            let (a, b) = (start.max(rs), end.min(re));
            if a >= b {
                continue;
            }
            let mut spans: Vec<[f32; 2]> = row.spans[a - rs..b - rs].to_vec();
            spans.sort_by(|x, y| x[0].total_cmp(&y[0]));
            let mut merged: Vec<[f32; 2]> = Vec::new();
            for sp in spans {
                match merged.last_mut() {
                    Some(m) if sp[0] <= m[1] + 0.5 => m[1] = m[1].max(sp[1]),
                    _ => merged.push(sp),
                }
            }
            out.extend(merged.into_iter().filter(|m| m[1] > m[0]).map(|m| Rect::from_min_max(vec2(m[0], row.y), vec2(m[1], row.y + row.height))));
        }
        out
    }

    /// Where an underline under characters `start..end` goes, as one laid out with
    /// `SpanStyle::underline` at `size` points is drawn: a piece per stretch side by side on each
    /// row, none under the spaces a wrapped row ends with. Where those start was noted as the
    /// text was laid out; `char_at` gives the text's character at an index, to tell them on a
    /// row the app has changed since. So a link can be underlined while hovered without laying its
    /// text out again.
    pub fn underline_rects(&self, start: usize, end: usize, size: f32, char_at: impl Fn(usize) -> Option<char>) -> Vec<Rect> {
        let mut out = Vec::new();
        let first = self.rows.partition_point(|r| r.char_start.saturating_add(r.spans.len()) <= start);
        for (k, row) in self.rows.iter().enumerate().skip(first).take_while(|(_, r)| r.char_start < end) {
            let rs = row.char_start;
            // (As far as an index reaches, on a row the app moved to the end of them)
            let mut e = row.spans.len().min(usize::MAX - rs);
            match self.text_ends.get(k) {
                Some(&[a, b, te]) if [a, b] == [rs, rs + e] => e = te - rs,
                _ => {
                    // A character not known is no space
                    let chars: Vec<char> = (rs..rs + e).map(|c| char_at(c).unwrap_or('\u{FFFD}')).collect();
                    e = text_end(&chars);
                }
            }
            let mut pieces: Vec<[f32; 2]> = Vec::new();
            for c in start.max(rs)..end.min(rs + e) {
                join_piece(&mut pieces, row.spans[c - rs]);
            }
            out.extend(pieces.into_iter().map(|[a, b]| underline_line(a, b, row.baseline, size)));
        }
        out
    }

    /// The character drawn at point `p` (relative to the text's top-left), if one is: unlike
    /// `char_at`, nothing past a line's end or between lines (a click on a link must be on it).
    pub fn char_under(&self, p: Vec2) -> Option<usize> {
        let row = self.rows.get(self.rows.partition_point(|r| r.y + r.height <= p.y)).filter(|r| p.y >= r.y && p.y < r.y + r.height)?;
        row.spans.iter().position(|s| p.x >= s[0] && p.x < s[1]).map(|i| row.char_start.saturating_add(i))
    }

    /// Top-left of the caret before character `index`: at the row's left when it has no carets.
    pub fn caret_pos(&self, index: usize) -> Vec2 {
        for r in self.rows.iter().rev() {
            if index >= r.char_start {
                let i = (index - r.char_start).min(r.x.len().saturating_sub(1));
                return vec2(r.x.get(i).copied().unwrap_or(0.0), r.y);
            }
        }
        Vec2::ZERO
    }
}

struct Face {
    font: Arc<Font>,
    /// Per point of font size.
    ascent: f32,
    line_height: f32,
    scale: f32,
    /// 100 to 900, and whether it's italic (or oblique), from the font.
    weight: u16,
    italic: bool,
    /// Added by the app (`add_font`, `add_face`), not loaded from the system's fonts: only these
    /// are used while the system's fonts are off.
    added: bool,
}

impl Face {
    /// A face loaded from the system's fonts (see `added`).
    fn new(font: Arc<Font>) -> Face {
        let m = font.line_metrics();
        let em = font.units_per_em() as f32;
        let line_height = (m.ascent + m.descent + m.line_gap) / em;
        let (weight, italic) = (font.info().weight, font.info().italic);
        Face { ascent: m.ascent / em, line_height: if line_height > 0.0 { line_height } else { 1.2 }, scale: 1.0 / em, font, weight, italic, added: false }
    }

    /// A face the app added.
    fn added(font: Font) -> Face {
        Face { added: true, ..Face::new(Arc::new(font)) }
    }
}

/// A family of faces, as `FontId`s name them: one face for a font added with `add_font`, or a
/// family's faces added with `add_face`.
struct Family {
    /// Its name, as its fonts give it ("Noto Sans").
    name: String,
    /// Indexes into `Fonts::faces`, in the order added.
    faces: Vec<usize>,
}

/// How far weight `have` is from `want`, as CSS ranks it (smaller is better): for 400 to 500,
/// heavier up to 500 first, then lighter, then heavier still; below 400, lighter first; above
/// 500, heavier first.
fn weight_rank(want: u16, have: u16) -> (u8, u16) {
    let up = have.abs_diff(want);
    if (400..=500).contains(&want) {
        if (want..=500).contains(&have) {
            (0, up)
        } else if have < want {
            (1, up)
        } else {
            (2, up)
        }
    } else if want < 400 {
        if have <= want { (0, up) } else { (1, up) }
    } else if have >= want {
        (0, up)
    } else {
        (1, up)
    }
}

/// Of faces with these weights and slants, the one CSS would choose for `weight` and `italic`:
/// the slant asked for first, then the nearest weight by `weight_rank`.
pub(crate) fn best_style(faces: &[(u16, bool)], weight: u16, italic: bool) -> Option<usize> {
    (0..faces.len()).min_by_key(|&i| (faces[i].1 != italic, weight_rank(weight, faces[i].0)))
}

/// Bold drawn from a lighter face thickens each glyph by this much of the size, and italic
/// from an upright one slants it by this much across per unit up (about 11 degrees).
const SYNTHETIC_BOLD: f32 = 0.04;
const SYNTHETIC_SLANT: f32 = 0.2;
const SYNTH_BOLD: u8 = 1;
const SYNTH_ITALIC: u8 = 2;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct GlyphKey {
    face: usize,
    glyph: u16,
    /// Size in 1/64 pixels.
    px64: u32,
    /// Quarter pixel of horizontal offset, 0 to 3.
    bin: u8,
    /// Drawn thickened (`SYNTH_BOLD`) or slanted (`SYNTH_ITALIC`): a face lacking the weight or
    /// slant asked for.
    synth: u8,
}

#[derive(Copy, Clone, Debug, Default)]
struct GlyphInfo {
    atlas: [u32; 4],
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    color: bool,
}

/// A span's style, as a layout is kept by.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct SpanKey {
    font: usize,
    size: u32,
    weight: u16,
    italic: bool,
    deco: u8,
    spacing: u32,
}

/// What a layout is kept by: its text, each span's length in bytes and style (one span for plain
/// text), and the wrap width, with a hash of them all it's found by. Found without being built:
/// only a layout that's kept copies its text.
#[derive(Clone, PartialEq, Eq)]
struct LayoutKey {
    hash: u64,
    text: String,
    spans: Vec<(usize, SpanKey)>,
    wrap: Option<u32>,
}

/// How far past its wrap width a row may reach before it wraps: rounding error, not room.
const WRAP_SLACK: f32 = 0.01;

/// What a layout is asked for with, as `LayoutKey` would hold it, borrowed.
struct Asked<'a> {
    hash: u64,
    spans: &'a [(&'a str, SpanStyle)],
    wrap: Option<u32>,
}

impl<'a> Asked<'a> {
    fn new(spans: &'a [(&'a str, SpanStyle)], wrap: Option<f32>) -> Asked<'a> {
        let wrap = wrap.map(f32::to_bits);
        let mut h = TextHasher::default();
        for (t, st) in spans {
            h.write(t.as_bytes());
            let k = st.key();
            h.write_u64(t.len() as u64);
            h.write_u64(k.font as u64 ^ (k.size as u64) << 32);
            h.write_u64(k.weight as u64 | (k.italic as u64) << 16 | (k.deco as u64) << 24);
        }
        h.write_u64(wrap.map_or(u64::MAX, u64::from));
        Asked { hash: h.finish(), spans, wrap }
    }

    /// Whether `key` is what's asked for (the text compared where it was kept, not copied).
    fn is(&self, key: &LayoutKey) -> bool {
        if key.hash != self.hash || key.wrap != self.wrap || key.spans.len() != self.spans.len() {
            return false;
        }
        let mut at = 0;
        self.spans.iter().zip(&key.spans).all(|((t, st), (len, k))| {
            let same = t.len() == *len && st.key() == *k && key.text.as_bytes().get(at..at + len) == Some(t.as_bytes());
            at += len;
            same
        })
    }

    fn key(&self) -> LayoutKey {
        LayoutKey { hash: self.hash, text: self.spans.iter().map(|s| s.0).collect(), spans: self.spans.iter().map(|(t, st)| (t.len(), st.key())).collect(), wrap: self.wrap }
    }
}

/// A quick hash of text, eight bytes at a step (FxHash's): a layout's text is hashed each time
/// it's asked for, and a long one shouldn't take long. Two texts with one hash are told apart
/// by their text (`Asked::is`), so a hash shared by chance or on purpose costs only a layout.
#[derive(Default)]
struct TextHasher(u64);

impl TextHasher {
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for w in words {
            self.write_u64(u64::from_le_bytes(*w));
        }
        let mut last = [0u8; 8];
        last[..rest.len()].copy_from_slice(rest);
        self.write_u64(u64::from_le_bytes(last) ^ (rest.len() as u64) << 59);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

/// Layouts kept between frames, shared with those they're given to (`Arc`), so one drawn every
/// frame is never copied. Two generations: one not used for a whole generation is dropped. A
/// layout larger than a generation should hold is kept apart, only while it's drawn every frame
/// (a long document shown unchanged isn't laid out again each frame; one being edited is
/// replaced as it changes). A layout drawn before every character in it was searched for in the
/// system's fonts is kept apart too, with the characters still to search for. Each is found by
/// its key's hash; of two with one hash, the newer is kept.
struct LayoutCache {
    recent: HashMap<u64, (LayoutKey, Arc<Galley>)>,
    older: HashMap<u64, (LayoutKey, Arc<Galley>)>,
    /// Roughly how many bytes `recent` holds.
    recent_bytes: usize,
    /// Roughly how much a generation may hold, and one layout be and still be kept in it.
    budget: usize,
    one: usize,
    /// The large layouts, the one used longest ago first, and whether each was used this frame.
    large: Vec<(LayoutKey, Arc<Galley>, bool)>,
    /// Layouts waiting on searches of the system's fonts.
    pending: HashMap<u64, Pending>,
}

/// A layout drawn with the loaded fonts while characters in it are still to be searched for in
/// the system's fonts: drawn as it is until they all have been, then laid out again once.
/// (Only made with `system-fonts`.)
#[cfg_attr(not(feature = "system-fonts"), allow(dead_code))]
struct Pending {
    key: LayoutKey,
    galley: Arc<Galley>,
    /// Each character still to search for (as an emoji or not), once.
    chars: std::collections::VecDeque<(char, bool)>,
    /// Drawn this frame.
    used: bool,
}

impl Default for LayoutCache {
    fn default() -> Self {
        LayoutCache { recent: HashMap::new(), older: HashMap::new(), recent_bytes: 0, budget: LAYOUT_CACHE_BYTES, one: LAYOUT_CACHE_ONE, large: Vec::new(), pending: HashMap::new() }
    }
}

/// Roughly how much a generation of the cache may hold, and the most one layout may be and still
/// be kept in it.
const LAYOUT_CACHE_BYTES: usize = 16 << 20;
const LAYOUT_CACHE_ONE: usize = 1 << 20;
/// How many larger layouts are kept, each while it's drawn every frame: more while one frame
/// draws more (none it drew makes room for another).
const LAYOUT_CACHE_LARGE: usize = 4;
/// The most glyphs kept: those that take room in the atlas are held to what it holds, and this
/// holds the rest (spaces and the like, which take none) too.
const GLYPH_CACHE_ENTRIES: usize = 1 << 17;
/// Glyphs an atlas started again had no room for are drawn as nothing; the atlas starts again to
/// try them after this many frames, then twice as many each time it still has no room for them,
/// up to the most (`Fonts::begin_frame`).
const RETRY_FIRST: u32 = 16;
const RETRY_MOST: u32 = 1024;
/// With the frame's time given (`Fonts::begin_frame_at`), the wait is counted in time too, this
/// long a frame, so an app that draws only when something happens tries them again all the same
/// (`Fonts::retry_due`): from about a quarter of a second up to about 17.
const RETRY_FRAME_SECS: f64 = 1.0 / 60.0;

/// Roughly how many bytes a layout and its key take.
fn layout_bytes(key: &LayoutKey, g: &Galley) -> usize {
    let rows: usize = g.rows.iter().map(|r| r.x.len() * 4 + r.spans.len() * 8 + 48).sum();
    key.text.len() + key.spans.len() * 24 + g.glyphs.len() * std::mem::size_of::<PlacedGlyph>() + g.decorations.len() * std::mem::size_of::<Decoration>() + rows + 64
}

impl LayoutCache {
    fn get(&mut self, asked: &Asked) -> Option<Arc<Galley>> {
        if let Some((k, g)) = self.recent.get(&asked.hash)
            && asked.is(k)
        {
            return Some(g.clone());
        }
        if let Some(i) = self.large.iter().position(|(k, _, _)| asked.is(k)) {
            // Last, as the one used most recently
            let mut large = self.large.remove(i);
            large.2 = true;
            let g = large.1.clone();
            self.large.push(large);
            return Some(g);
        }
        if !self.older.get(&asked.hash).is_some_and(|(k, _)| asked.is(k)) {
            return None;
        }
        let (k, g) = self.older.remove(&asked.hash)?;
        self.insert(k, g.clone());
        Some(g)
    }
    fn insert(&mut self, key: LayoutKey, g: Arc<Galley>) {
        let bytes = layout_bytes(&key, &g);
        if bytes > self.one {
            // The one used longest ago makes room, unless this frame drew it: a frame drawing
            // more than a few large texts keeps them all, rather than laying each out every frame
            if self.large.len() >= LAYOUT_CACHE_LARGE
                && let Some(i) = self.large.iter().position(|(_, _, used)| !used)
            {
                self.large.remove(i);
            }
            self.large.push((key, g, true));
            return;
        }
        if self.recent_bytes + bytes > self.budget {
            self.older = std::mem::take(&mut self.recent);
            self.recent_bytes = 0;
        }
        self.recent_bytes += bytes;
        self.recent.insert(key.hash, (key, g));
    }
    fn clear(&mut self) {
        self.recent.clear();
        self.older.clear();
        self.recent_bytes = 0;
        self.large.clear();
        self.pending.clear();
    }

    /// A frame ends: large and pending layouts it didn't use are dropped.
    fn end_frame(&mut self) {
        self.large.retain(|(_, _, used)| *used);
        for (_, _, used) in &mut self.large {
            *used = false;
        }
        self.pending.retain(|_, p| std::mem::replace(&mut p.used, false));
    }
}

/// A cache of two generations, as `LayoutCache` is: once the newer holds `budget` bytes it becomes
/// the older, and the older is dropped, so what isn't used for a generation goes.
struct Bounded<K, V> {
    recent: HashMap<K, V>,
    older: HashMap<K, V>,
    recent_bytes: usize,
    budget: usize,
}

impl<K: std::hash::Hash + Eq, V: Clone> Bounded<K, V> {
    fn new(budget: usize) -> Self {
        Bounded { recent: HashMap::new(), older: HashMap::new(), recent_bytes: 0, budget }
    }
    fn get(&mut self, key: &K, bytes: impl Fn(&K) -> usize) -> Option<V>
    where
        K: Clone,
    {
        if let Some(v) = self.recent.get(key) {
            return Some(v.clone());
        }
        let v = self.older.remove(key)?;
        self.insert(key.clone(), v.clone(), bytes(key));
        Some(v)
    }
    fn insert(&mut self, key: K, v: V, bytes: usize) {
        if self.recent_bytes + bytes > self.budget {
            self.older = std::mem::take(&mut self.recent);
            self.recent_bytes = 0;
        }
        self.recent_bytes += bytes;
        self.recent.insert(key, v);
    }
    fn clear(&mut self) {
        self.recent.clear();
        self.older.clear();
        self.recent_bytes = 0;
    }
    #[cfg(test)]
    fn len(&self) -> usize {
        self.recent.len() + self.older.len()
    }
}

/// What a cluster's face is chosen by: the face asked for, whether it's an emoji, its first
/// character, and every character it needs a face to have, each once and in order (so a letter
/// with many marks is one key, however many there are of each).
#[derive(Clone, PartialEq, Eq, Hash)]
struct FallbackKey {
    primary: usize,
    emoji: bool,
    base: char,
    needed: Box<[char]>,
}

impl FallbackKey {
    fn bytes(&self) -> usize {
        self.needed.len() * 4 + 48
    }
}

/// Roughly how much a generation of the fallback cache may hold.
const FALLBACK_CACHE_BYTES: usize = 1 << 20;
/// How many characters the system's fonts are searched for in a frame (each search asks every
/// installed face): text with more new ones has the rest drawn over the next frames.
#[cfg(feature = "system-fonts")]
const SYSTEM_SEARCHES_PER_FRAME: usize = 256;

/// Loaded fonts, the shared glyph atlas, and laid-out text kept between frames.
///
/// # What's kept, and for how long
///
/// Each of these holds what it says and no more than its bound, and is emptied by whatever would
/// make what it holds wrong:
///
/// - **Layouts** (`LayoutCache`'s two generations): galleys by text, spans and wrap width, found
///   by a hash of them without copying the text, and shared with what they're given to (`Arc`),
///   never copied for it (`layout` gives a copy; `layout_shared` doesn't). Held to about
///   `LAYOUT_CACHE_BYTES` a generation, two generations, each layout at most
///   `LAYOUT_CACHE_ONE`; one unused for a generation goes. Emptied when fonts are added or
///   loaded (`add_font`, `add_face`, a family `load_family` loads), the system's fonts are turned
///   on or off, the scale changes, or the atlas starts again (the glyphs' places change), which
///   `kept_generation` says. A layout with glyphs the atlas had no room for, or characters still
///   to search for, is never put here.
/// - **Large layouts**: those over `LAYOUT_CACHE_ONE`, kept while drawn every frame: one a frame
///   didn't draw goes as the next begins. At most `LAYOUT_CACHE_LARGE`, or as many as one frame
///   drew if more (none drawn this frame makes room for another). Emptied with the layouts.
/// - **Pending layouts**: layouts drawn before the system's fonts were searched for every
///   character in them (a frame searches for at most `SYSTEM_SEARCHES_PER_FRAME`), with the
///   characters left. Each later frame spends its searches on those characters without laying
///   anything out, and the text is laid out again once, when none is left. Kept while drawn every
///   frame, so as many as one frame drew. Emptied with the layouts.
/// - **Glyphs**: each glyph's place in the atlas, by face, glyph, size, quarter pixel and what's
///   drawn by hand. Emptied when the atlas starts again; at most what the atlas holds, and
///   `GLYPH_CACHE_ENTRIES` in all (those that take no room count too): one more fills it as a
///   full atlas does, starting again at the next frame (past it only in a frame that started
///   again, by what that frame draws). A glyph a just-emptied atlas still has no room for is
///   kept as nothing, and so are the layouts it's in, until the atlas starts again to try it:
///   `RETRY_FIRST` frames later, then twice as long each time it still doesn't fit, up to
///   `RETRY_MOST` (`begin_frame`).
/// - **Atlas changes** (`Atlas::changed_since`): the areas written, by change number, so each
///   renderer of the atlas uploads what changed since its own last upload, however many share
///   it, on the UI's thread (`UiRenderer::prepare`) or another (`Atlas::update_since` with what
///   that renderer holds). At most `LOG_MAX` areas: past that the oldest two are joined, so one
///   far behind uploads more than changed, never less. Never emptied: a texture of nothing yet,
///   of another atlas, or of this one grown or started again, goes up whole. `take_update` keeps
///   one place for a single renderer, which is given nothing whole when it is made again.
/// - **Fallback**: the face each cluster is drawn from, for the face asked for. Two generations
///   of `FALLBACK_CACHE_BYTES`. Emptied with the layouts, except when only the scale or the atlas
///   changes (faces don't). A cluster whose search was put off isn't kept.
/// - **System font search** (`system::SystemFonts`, with `system-fonts`): the installed fonts,
///   listed once; the face found for a character, or a bit that none has it, each searched for
///   once; and the faces loaded. Never emptied: the installed fonts are read once, so fonts
///   installed while the app runs aren't seen. Bounded by what's installed (the bits are a fixed
///   map of every character). `system_styles`, the system's face for a family's weight and
///   slant, is emptied when faces are added or the system's fonts are turned on or off.
/// - **Heading font** (kept by `fabric_ui`'s `Context`): the font a theme's heading stack found,
///   or that none was, with `Fonts::generation` as it was then: looked for again once it changes
///   (found or not, unless the app has set a heading font of its own).
pub struct Fonts {
    /// Every font in use: those added (in `families`), then system fonts loaded for fallback or
    /// for a family's other faces.
    faces: Vec<Face>,
    /// What each `FontId` names.
    families: Vec<Family>,
    /// The system's face for a family, weight and slant its own faces lack (with the system's
    /// fonts on), looked for once.
    system_styles: HashMap<(usize, u16, bool), Option<usize>>,
    glyphs: HashMap<GlyphKey, GlyphInfo>,
    atlas: Atlas,
    pixels_per_point: f32,
    layouts: LayoutCache,
    /// The face each cluster is drawn from, for each font asked for.
    fallback: Bounded<FallbackKey, usize>,
    /// How many more characters the system's fonts may be searched for this frame.
    #[cfg(feature = "system-fonts")]
    system_searches_left: usize,
    /// How many a frame may search for (`SYSTEM_SEARCHES_PER_FRAME`; tests change it).
    #[cfg(feature = "system-fonts")]
    system_searches_per_frame: usize,
    /// Characters whose search was put off to a later frame while laying out (as emoji or not):
    /// the layout is kept as pending, and another frame is needed.
    put_off: Vec<(char, bool)>,
    /// How many glyphs may be kept (`GLYPH_CACHE_ENTRIES`; tests change it).
    glyph_limit: usize,
    /// Changed whenever the fonts a family name finds may change (see `generation`).
    generation: u64,
    /// Searches were put off this frame, so another frame is needed.
    searches_more: bool,
    /// The atlas has no room for glyphs this frame wants: they're left out, and it starts again
    /// at the next frame (`begin_frame`).
    atlas_full: bool,
    /// The atlas started again as this frame began: a glyph it has no room for now doesn't fit
    /// beside the rest of what the frame draws, and is drawn as nothing until it next starts
    /// again (in `RETRY_FIRST` frames or more), rather than starting again every frame.
    emptied_this_frame: bool,
    system_on: bool,
    #[cfg(feature = "system-fonts")]
    system: Option<system::SystemFonts>,
    /// Where the system's fonts are read from (`set_system_font_source`); None for this
    /// computer's.
    #[cfg(feature = "system-fonts")]
    system_source: Option<SystemFontSource>,
    /// Changes whenever a layout given out before may no longer be what laying out its text
    /// again gives (see `layout_generation`).
    layout_gen: u64,
    /// Changes whenever the layouts kept are dropped (see `kept_generation`).
    kept_gen: u64,
    /// Glyphs the atlas had no room for were drawn as nothing this frame, which it started
    /// again for (`emptied_this_frame`).
    dropped: bool,
    /// Frames until the atlas starts again to try glyphs drawn as nothing, and how many it waits
    /// the next time they still don't fit (`RETRY_FIRST` to `RETRY_MOST`).
    retry_in: Option<u32>,
    retry_every: u32,
    /// When that is in time, with the frame's time given (`begin_frame_at`): the time they were
    /// left out at and how long it waits from then (`retry_due`). Kept apart rather than added,
    /// so a large time loses no wait to rounding, and a clock gone back before it tries them at
    /// once rather than after the time it went back by.
    retry_from: Option<(f64, f64)>,
    /// The time the frame began at, when given.
    now: Option<f64>,
    /// A layout given out this frame wasn't kept as final: glyphs were left out, or it waits on
    /// searches of the system's fonts (it's laid out again in a later frame).
    gave_unkept: bool,
    /// How many times a span's tab was measured (for tests that the work stays bounded).
    #[cfg(test)]
    tabs_measured: usize,
    /// How many characters were looked at again finding where rows break.
    #[cfg(test)]
    wrap_scanned: usize,
    /// How many times text was laid out, rather than its layout found kept.
    #[cfg(test)]
    laid_out: usize,
    /// How many times a layout's key was made, which copies its text: only as it's laid out.
    #[cfg(test)]
    keys_made: usize,
}

/// The next number `Fonts::generation` and `Fonts::layout_generation` take: each change takes a
/// new one, so no two `Fonts` in the process ever give the same number, and a widget keeping
/// something of one is never fooled by another put in its place (`Context::fonts` is the app's).
static NEXT_STAMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn stamp() -> u64 {
    NEXT_STAMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Default for Fonts {
    fn default() -> Self {
        Fonts::new()
    }
}

/// Characters that belong with the one before them: marks, joiners, selectors, skin tones,
/// keycaps and tags.
fn continues_cluster(prev: char, c: char) -> bool {
    let cp = c as u32;
    fabric_unicode::is_mark(c)
        || prev == '\u{200D}'
        || matches!(cp, 0x200C | 0x200D | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F | 0x20E3)
}

/// Where each character's cluster starts: the index of the character it's drawn with (itself,
/// for a cluster's first). A cluster is a character and the marks, joiners, selectors, skin tones
/// and flag halves drawn with it, which a caret moves past and deletion removes as one.
pub fn cluster_starts(chars: &[char]) -> Vec<usize> {
    let mut cluster_of: Vec<usize> = (0..chars.len()).collect();
    for i in 1..chars.len() {
        let joins = continues_cluster(chars[i - 1], chars[i]) || (is_regional_indicator(chars[i]) && is_regional_indicator(chars[i - 1]) && (i - cluster_of[i - 1]) % 2 == 1);
        if joins {
            cluster_of[i] = cluster_of[i - 1];
        }
    }
    cluster_of
}

/// `items` with each kept once, in the order first seen. Found in a set, not by looking through
/// what's kept: a cluster joined by ZWJs can be as long as the text, with every character in it
/// different.
fn each_once<T: Copy + Eq + std::hash::Hash>(items: impl Iterator<Item = T>) -> Vec<T> {
    let mut seen = HashSet::new();
    items.filter(|&c| seen.insert(c)).collect()
}

fn is_regional_indicator(c: char) -> bool {
    (0x1F1E6..=0x1F1FF).contains(&(c as u32))
}

/// Outline `o` (in font units, `em` to the em) slanted for italic and thickened for bold, as
/// `synth` asks. Thickened by drawing it again a little to the right: the two overlap, and their
/// coverage is the union of both.
fn synthesized(o: &fabric_font::Outline, synth: u8, em: f32) -> fabric_font::Outline {
    let mut out = if synth & SYNTH_ITALIC != 0 { o.transformed([1.0, 0.0, SYNTHETIC_SLANT, 1.0, 0.0, 0.0]) } else { o.clone() };
    if synth & SYNTH_BOLD != 0 {
        let moved = out.transformed([1.0, 0.0, 0.0, 1.0, em * SYNTHETIC_BOLD, 0.0]);
        out.segments.extend(moved.segments);
    }
    out
}

/// Adds what a character is drawn across (`[a, b]`) to a row's pieces of decoration: to the
/// last when they're side by side, otherwise as a piece of its own. A mark has no width of its
/// own: it's under its letter's.
fn join_piece(pieces: &mut Vec<[f32; 2]>, [a, b]: [f32; 2]) {
    if b <= a {
        return;
    }
    match pieces.last_mut() {
        Some(p) if a <= p[1] + 0.5 && b >= p[0] - 0.5 => {
            p[0] = p[0].min(a);
            p[1] = p[1].max(b);
        }
        _ => pieces.push([a, b]),
    }
}

/// How thick an underline or strikethrough of text `size` points tall is.
fn decoration_thickness(size: f32) -> f32 {
    (size / 14.0).max(1.0)
}

/// An underline from `a` to `b` under text `size` points tall on `baseline`.
fn underline_line(a: f32, b: f32, baseline: f32, size: f32) -> Rect {
    let y = baseline + size * 0.1;
    Rect::from_min_max(vec2(a, y), vec2(b, y + decoration_thickness(size)))
}

fn is_space(c: char) -> bool {
    c.is_whitespace() && c != '\u{00A0}' && c != '\u{202F}'
}

/// Joiners, selectors and tags: drawn as nothing, whatever they're with.
fn is_invisible(c: char) -> bool {
    matches!(c as u32, 0x200C | 0x200D | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF | 0xE0020..=0xE007F)
}

/// Characters drawn as nothing and taking no room, wherever they are: controls but the tab,
/// joiners and selectors, and the format characters the shaper hides (marks of direction,
/// embeddings and isolates, the soft hyphen...). In a ligature, or a cluster, they take none of its width.
fn takes_no_room(c: char) -> bool {
    (c.is_control() && c != '\t')
        || is_invisible(c)
        || matches!(c as u32, 0x00AD | 0x034F | 0x061C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFEFF | 0xFFF0..=0xFFF8 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

/// Whether a cluster is a space: one with nothing drawn but space (joiners and selectors aside).
/// A space carrying a mark is drawn, so it's content: it takes room at a line's end, and is
/// underlined there.
fn is_space_cluster(cluster: &[char]) -> bool {
    cluster.first().is_some_and(|&c| is_space(c)) && cluster[1..].iter().all(|&c| is_space(c) || is_invisible(c))
}

/// Isolate and embedding controls (LRE, RLE, PDF, LRO, RLO, LRI, RLI, FSI, PDI).
fn is_bidi_control(c: char) -> bool {
    matches!(c as u32, 0x202A..=0x202E | 0x2066..=0x2069)
}

/// Where the text of a row (`chars`, starting with a cluster) ends: before the spaces it ends
/// with, whole clusters of them, and the isolate and embedding controls among and after them
/// (as bidi's rule L1 takes them back to the paragraph's level with the spaces).
fn text_end(chars: &[char]) -> usize {
    let mut e = chars.len();
    while e > 0 {
        let mut s = e - 1;
        while s > 0 && continues_cluster(chars[s - 1], chars[s]) {
            s -= 1;
        }
        let cluster = &chars[s..e];
        if !is_space_cluster(cluster) && !(is_bidi_control(cluster[0]) && cluster[1..].iter().all(|&c| is_invisible(c))) {
            break;
        }
        e = s;
    }
    e
}

/// A run of characters drawn with one face, in one direction (and script), shaped together. Its
/// spans differ in decoration at most, so `span` (its first) gives the size and weight of all.
struct Run {
    start: usize,
    end: usize,
    face: usize,
    level: u8,
    script: fabric_font::Tag,
    span: usize,
}

/// A glyph placed in a paragraph: its cluster (a paragraph char index), the character it draws
/// (its own, where its cluster may start with another: a mark after a tab), run, span and
/// position, and what of it is drawn by hand (`SYNTH_BOLD`, `SYNTH_ITALIC`).
struct Shaped {
    face: usize,
    glyph: fabric_shape::Glyph,
    cluster: usize,
    ch: usize,
    run: usize,
    span: usize,
    synth: u8,
}

/// A span's style as it's laid out: the face asked for and its size and metrics, in points.
struct Resolved {
    style: SpanStyle,
    face: usize,
    ascent: f32,
    line_height: f32,
}

/// What a layout's paragraphs add to as they're laid out.
#[derive(Default)]
struct Out {
    glyphs: Vec<PlacedGlyph>,
    rows: Vec<Row>,
    decorations: Vec<Decoration>,
    width: f32,
    /// The next row's top.
    y: f32,
    /// A glyph was left out for want of room in the atlas this frame (so it isn't kept).
    left_out: bool,
    /// Where each row's glyphs and decorations end (`Galley::ink`).
    ends: Vec<[usize; 2]>,
}

impl Fonts {
    /// The bundled Noto Sans as `FontId::DEFAULT`, and with the `mono` feature the bundled Noto
    /// Sans Mono as `FontId::MONO`.
    pub fn new() -> Fonts {
        let mut f = Fonts {
            faces: Vec::new(),
            families: Vec::new(),
            system_styles: HashMap::new(),
            glyphs: HashMap::new(),
            atlas: Atlas::new(),
            pixels_per_point: 1.0,
            layouts: LayoutCache::default(),
            fallback: Bounded::new(FALLBACK_CACHE_BYTES),
            #[cfg(feature = "system-fonts")]
            system_searches_left: SYSTEM_SEARCHES_PER_FRAME,
            #[cfg(feature = "system-fonts")]
            system_searches_per_frame: SYSTEM_SEARCHES_PER_FRAME,
            put_off: Vec::new(),
            glyph_limit: GLYPH_CACHE_ENTRIES,
            generation: stamp(),
            searches_more: false,
            atlas_full: false,
            emptied_this_frame: false,
            system_on: cfg!(feature = "system-fonts"),
            #[cfg(feature = "system-fonts")]
            system: None,
            #[cfg(feature = "system-fonts")]
            system_source: None,
            layout_gen: stamp(),
            kept_gen: stamp(),
            dropped: false,
            retry_in: None,
            retry_every: RETRY_FIRST,
            retry_from: None,
            now: None,
            gave_unkept: false,
            #[cfg(test)]
            tabs_measured: 0,
            #[cfg(test)]
            wrap_scanned: 0,
            #[cfg(test)]
            laid_out: 0,
            #[cfg(test)]
            keys_made: 0,
        };
        f.add_font(DEFAULT_FONT).expect("the bundled font loads");
        #[cfg(feature = "mono")]
        for face in MONO_FONTS {
            let id = f.add_face(face).expect("the bundled monospaced font loads");
            debug_assert_eq!(id, FontId::MONO);
        }
        f
    }

    /// Whether the system's fonts fill in characters the loaded fonts don't have (on by
    /// default with the `system-fonts` feature, which is needed for it). Off, text is drawn
    /// the same on every machine, with a box for what's missing.
    pub fn set_system_fonts(&mut self, on: bool) {
        self.system_on = on && cfg!(feature = "system-fonts");
        self.generation = stamp();
        self.fallback.clear();
        self.system_styles.clear();
        self.forget_layouts();
    }

    /// Where the system's fonts are read from, in place of this computer's installed fonts
    /// (`SystemFontSource::installed`, the default): such as fonts held in memory, so tests
    /// draw the same everywhere. Those read before are dropped, and read again from `source`
    /// when next needed.
    #[cfg(feature = "system-fonts")]
    pub fn set_system_font_source(&mut self, source: SystemFontSource) {
        self.system_source = Some(source);
        self.system = None;
        let on = self.system_on;
        self.set_system_fonts(on);
    }

    /// Loads a TTF or OTF font (the first of a collection) as a font of its own. It's also used
    /// for characters other fonts don't have.
    pub fn add_font(&mut self, bytes: &[u8]) -> Result<FontId, String> {
        let font = Font::from_bytes(bytes, 0).map_err(|e| e.to_string())?;
        let name = font.info().family.clone();
        self.faces.push(Face::added(font));
        self.families.push(Family { name, faces: vec![self.faces.len() - 1] });
        self.generation = stamp();
        self.fallback.clear();
        self.forget_layouts();
        Ok(FontId(self.families.len() - 1))
    }

    /// Loads a face of a family (Noto Sans Bold, say): its weight and slant are read from the
    /// font, and it joins the loaded family of the same name (the bundled Noto Sans is
    /// `FontId::DEFAULT`), or starts one. Returns the family's `FontId`; text in it is drawn
    /// from the face nearest the weight and slant asked for (`SpanStyle`).
    pub fn add_face(&mut self, bytes: &[u8]) -> Result<FontId, String> {
        let font = Font::from_bytes(bytes, 0).map_err(|e| e.to_string())?;
        let name = font.info().family.clone();
        let family = self.families.iter().position(|f| !name.is_empty() && f.name.eq_ignore_ascii_case(&name));
        self.faces.push(Face::added(font));
        let face = self.faces.len() - 1;
        let id = match family {
            Some(i) => {
                self.families[i].faces.push(face);
                i
            }
            None => {
                self.families.push(Family { name, faces: vec![face] });
                self.families.len() - 1
            }
        };
        self.generation = stamp();
        self.fallback.clear();
        self.system_styles.clear();
        self.forget_layouts();
        Ok(FontId(id))
    }

    /// A number that changes whenever what `load_family` finds may change: fonts are added or
    /// loaded, or the system's fonts are turned on or off. A font stack looked for when it was
    /// the same needn't be looked for again. No other `Fonts` ever gives the same number.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn atlas(&self) -> &Atlas {
        &self.atlas
    }
    pub fn atlas_mut(&mut self) -> &mut Atlas {
        &mut self.atlas
    }

    /// Screen pixels per UI point. Text is laid out again for it; glyphs already drawn at a size
    /// in pixels are kept (moving a window back to a screen it was on reuses them).
    pub fn set_pixels_per_point(&mut self, ppp: f32) {
        if (ppp - self.pixels_per_point).abs() > 1e-4 {
            self.pixels_per_point = ppp;
            self.forget_layouts();
        }
    }

    /// The first family of `families` that is loaded, or that the system has (with the
    /// `system-fonts` feature, while the system's fonts are on), as CSS picks from a font stack.
    /// Its faces are loaded and given a `FontId`; asking again gives the same one. A generic
    /// family (`sans-serif`, `system-ui`, `ui-sans-serif`) ends the search with None: the default
    /// font is the generic sans serif. `serif`, `monospace` and `cursive` stand for the fonts
    /// that usually ship for them on Linux, macOS and Windows. Names are matched ignoring case.
    pub fn load_family(&mut self, families: &[&str]) -> Option<FontId> {
        for &family in families {
            let names: &[&str] = match family.trim().to_ascii_lowercase().as_str() {
                "sans-serif" | "system-ui" | "ui-sans-serif" | "-apple-system" => return None,
                "serif" | "ui-serif" => &GENERIC_SERIF,
                "monospace" | "ui-monospace" => &GENERIC_MONO,
                "cursive" => &GENERIC_CURSIVE,
                _ => std::slice::from_ref(&family),
            };
            for name in names {
                if let Some(id) = self.family_font(name.trim()) {
                    return Some(id);
                }
            }
        }
        None
    }

    /// A font of family `name`: one added already, else the system's (its other faces are found
    /// as bold and italic text asks for them). A family loaded from the system before is used
    /// only while the system's fonts are on.
    fn family_font(&mut self, name: &str) -> Option<FontId> {
        let faces = &self.faces;
        let usable = |f: &Family| self.system_on || f.faces.iter().any(|&i| faces[i].added);
        if let Some(id) = self.families.iter().position(|f| f.name.eq_ignore_ascii_case(name) && usable(f)) {
            return Some(FontId(id));
        }
        #[cfg(feature = "system-fonts")]
        if self.system_on {
            let system = system::loaded(&mut self.system, &self.system_source);
            if let Some(font) = system.family(name) {
                // A face loaded already for fallback is given an id, not loaded twice
                let face = match self.faces.iter().position(|f| Arc::ptr_eq(&f.font, &font)) {
                    Some(i) => i,
                    None => {
                        self.faces.push(Face::new(font));
                        self.faces.len() - 1
                    }
                };
                let name = self.faces[face].font.info().family.clone();
                self.families.push(Family { name, faces: vec![face] });
                self.generation = stamp();
                self.fallback.clear();
                self.forget_layouts();
                return Some(FontId(self.families.len() - 1));
            }
        }
        None
    }

    fn family(&self, font: FontId) -> usize {
        font.0.min(self.families.len() - 1)
    }

    /// The family of `font` and those of its faces that may be used: all of them while the
    /// system's fonts are on, else only those the app added. A family with none (one loaded from
    /// the system, its `FontId` kept after they were turned off) is drawn in the bundled default.
    fn usable_faces(&self, font: FontId) -> (usize, Vec<usize>) {
        let usable = |fam: usize| -> Vec<usize> { self.families[fam].faces.iter().copied().filter(|&i| self.system_on || self.faces[i].added).collect() };
        let fam = self.family(font);
        let faces = usable(fam);
        if faces.is_empty() { (0, usable(0)) } else { (fam, faces) }
    }

    /// The face for regular text in `font`.
    fn face_of(&self, font: FontId) -> usize {
        let (_, faces) = self.usable_faces(font);
        let styles: Vec<(u16, bool)> = faces.iter().map(|&f| (self.faces[f].weight, self.faces[f].italic)).collect();
        faces[best_style(&styles, 400, false).unwrap_or(0)]
    }

    /// The face for text in `font` at `weight` and `italic`: the family's nearest (as CSS
    /// chooses), or with the system's fonts on, the system's face of the family when it's
    /// nearer still.
    fn face_of_style(&mut self, font: FontId, weight: u16, italic: bool) -> usize {
        let (fam, faces) = self.usable_faces(font);
        let styles: Vec<(u16, bool)> = faces.iter().map(|&f| (self.faces[f].weight, self.faces[f].italic)).collect();
        let best = faces[best_style(&styles, weight, italic).unwrap_or(0)];
        // Only the very weight and slant asked for can't be bettered by an installed face
        let exact = self.faces[best].italic == italic && self.faces[best].weight == weight;
        if exact || !self.system_on {
            return best;
        }
        #[cfg(not(feature = "system-fonts"))]
        let _ = fam;
        #[cfg(feature = "system-fonts")]
        {
            let key = (fam, weight, italic);
            let found = match self.system_styles.get(&key) {
                Some(&f) => f,
                None => {
                    let name = self.families[fam].name.clone();
                    let system = system::loaded(&mut self.system, &self.system_source);
                    let f = system.family_face(&name, weight, italic).map(|font| {
                        let existing = self.faces.iter().position(|f| Arc::ptr_eq(&f.font, &font));
                        existing.unwrap_or_else(|| {
                            self.faces.push(Face::new(font));
                            self.faces.len() - 1
                        })
                    });
                    self.system_styles.insert(key, f);
                    f
                }
            };
            if let Some(f) = found {
                let pick = best_style(&[(self.faces[best].weight, self.faces[best].italic), (self.faces[f].weight, self.faces[f].italic)], weight, italic);
                if pick == Some(1) {
                    return f;
                }
            }
        }
        best
    }

    /// What must be drawn by hand for text asked for at `weight` and `italic` from `face`:
    /// thickened when the face is lighter than bold asked for, slanted when it's upright.
    fn synthetic(&self, face: usize, weight: u16, italic: bool) -> u8 {
        let f = &self.faces[face];
        let mut s = 0;
        if weight >= 600 && f.weight < 600 {
            s |= SYNTH_BOLD;
        }
        if italic && !f.italic {
            s |= SYNTH_ITALIC;
        }
        s
    }

    /// Height of a line of text at `size` points.
    pub fn line_height(&self, font: FontId, size: f32) -> f32 {
        self.faces[self.face_of(font)].line_height * size
    }

    /// The face to draw a cluster (a letter and the marks, joiners and selectors with it) with
    /// when `primary` is asked for: one that has all of it if one does, else one with its first
    /// character.
    fn face_for(&mut self, primary: usize, cluster: &[char], emoji: bool) -> usize {
        // Joiners and selectors needn't be in a font; everything else in the cluster must be
        let needed = each_once(cluster.iter().copied().filter(|&c| !matches!(c as u32, 0x200C | 0x200D | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF)));
        let base = cluster[0];
        let key = FallbackKey { primary, emoji, base, needed: needed.into_boxed_slice() };
        if let Some(f) = self.fallback.get(&key, FallbackKey::bytes) {
            return f;
        }
        let needed = &key.needed;
        let has_all = |face: &Face| needed.iter().all(|&c| face.font.glyph_index(c) != 0);
        let has = |face: &Face| face.font.glyph_index(base) != 0;
        #[cfg(feature = "color")]
        let colour = |face: &Face| {
            let g = face.font.glyph_index(base);
            g != 0 && face.font.has_color_glyph(g)
        };
        #[cfg(not(feature = "color"))]
        let colour = |_: &Face| false;
        // With the system's fonts turned off, only fonts added are used, even when system fonts
        // were loaded before (for fallback, or as a family `load_family` found)
        let candidates: Vec<usize> = if self.system_on {
            (0..self.faces.len()).collect()
        } else {
            self.families.iter().flat_map(|f| f.faces.iter().copied()).filter(|&i| self.faces[i].added).collect()
        };
        let mut found = None;
        if emoji {
            found = candidates.iter().copied().find(|&i| colour(&self.faces[i]));
        }
        if found.is_none() && has_all(&self.faces[primary]) {
            found = Some(primary);
        }
        if found.is_none() {
            found = candidates.iter().copied().find(|&i| has_all(&self.faces[i]));
        }
        // A colour face is only looked for when colour can be drawn
        #[cfg(feature = "system-fonts")]
        let put_off = if (found.is_none() || (cfg!(feature = "color") && emoji && found.is_some_and(|f| !colour(&self.faces[f])))) && self.system_on {
            let system = system::loaded(&mut self.system, &self.system_source);
            let color = cfg!(feature = "color");
            // A character not looked for yet is searched for while this frame has searches left
            let font = match system.known(base, emoji, color) {
                Some(font) => Some(font),
                None if self.system_searches_left > 0 => {
                    self.system_searches_left -= 1;
                    Some(system.find(base, emoji, color))
                }
                None => None,
            };
            let put_off = font.is_none();
            if let Some(Some(font)) = font {
                let candidate = Face::new(font);
                if found.is_none() || colour(&candidate) {
                    // Kept only when it's the one used
                    let existing = self.faces.iter().position(|f| Arc::ptr_eq(&f.font, &candidate.font));
                    found = Some(existing.unwrap_or_else(|| {
                        self.faces.push(candidate);
                        self.faces.len() - 1
                    }));
                }
            }
            put_off
        } else {
            false
        };
        #[cfg(not(feature = "system-fonts"))]
        let put_off = false;
        // None has it all: one with its first character, the letter the marks are on
        if found.is_none() && has(&self.faces[primary]) {
            found = Some(primary);
        }
        if found.is_none() {
            found = candidates.iter().copied().find(|&i| has(&self.faces[i]));
        }
        let f = found.unwrap_or(primary);
        // Drawn from the loaded fonts for now, and not kept: it's looked for in a later frame
        if put_off {
            self.put_off.push((base, emoji));
            self.searches_more = true;
            return f;
        }
        let bytes = key.bytes();
        self.fallback.insert(key, f, bytes);
        f
    }

    /// Lays out `text` at `size` points, wrapping at `wrap_width` when given. `\n` always breaks.
    /// A copy of the layout kept: `layout_shared` gives it without copying.
    ///
    /// Lay out a frame's text between calls of `begin_frame`, one as each frame starts: without
    /// them, once the atlas fills new glyphs are drawn as nothing, a frame's system font
    /// searches run out for good, and large layouts are kept without end (see the crate docs).
    pub fn layout(&mut self, text: &str, font: FontId, size: f32, wrap_width: Option<f32>) -> Galley {
        Arc::unwrap_or_clone(self.layout_shared(text, font, size, wrap_width).galley)
    }

    /// `layout`, shared with the layout kept rather than copied, so drawing a long text already
    /// laid out costs no more than what of it is drawn (`Galley::glyphs_between`).
    pub fn layout_shared(&mut self, text: &str, font: FontId, size: f32, wrap_width: Option<f32>) -> SharedGalley {
        self.layout_spans_shared(&[(text, SpanStyle::new(font, size))], wrap_width)
    }

    /// Lays out rich text: `spans` one after another as one text, each in its own style,
    /// wrapping at `wrap_width` when given (`\n` always breaks). Spans of different fonts and
    /// sizes share each line, which is as tall as its tallest span, on one baseline. Each glyph
    /// and decoration says which span it's from (its index in `spans`), and character indexes
    /// (rows, carets) count through all of them. A copy of the layout kept: `layout_spans_shared`
    /// gives it without copying.
    pub fn layout_spans(&mut self, spans: &[(&str, SpanStyle)], wrap_width: Option<f32>) -> Galley {
        Arc::unwrap_or_clone(self.layout_spans_shared(spans, wrap_width).galley)
    }

    /// `layout_spans`, shared with the layout kept rather than copied. Finding a kept layout
    /// hashes and compares its text, but copies nothing.
    pub fn layout_spans_shared(&mut self, spans: &[(&str, SpanStyle)], wrap_width: Option<f32>) -> SharedGalley {
        let asked = Asked::new(spans, wrap_width);
        #[cfg(feature = "system-fonts")]
        if let Some(galley) = self.pending_layout(&asked) {
            return SharedGalley { galley, kept: None };
        }
        if let Some(galley) = self.layouts.get(&asked) {
            return SharedGalley { galley, kept: Some(self.kept_gen) };
        }
        #[cfg(test)]
        {
            self.laid_out += 1;
        }
        // Glyphs the atlas had no room for this frame are left out: it's laid out again, with
        // them, in a later frame. Characters the system's fonts weren't searched for are drawn
        // from the loaded fonts, and searched for over the next frames (`pending_layout`)
        self.put_off.clear();
        let (galley, left_out) = self.lay_out(spans, wrap_width);
        let galley = Arc::new(galley);
        let mut kept = None;
        #[cfg(test)]
        {
            self.keys_made += 1;
        }
        if !left_out {
            if self.put_off.is_empty() {
                self.layouts.insert(asked.key(), galley.clone());
                kept = Some(self.kept_gen);
            } else {
                let mut chars = std::mem::take(&mut self.put_off);
                chars.sort_unstable();
                chars.dedup();
                self.layouts.pending.insert(asked.hash, Pending { key: asked.key(), galley: galley.clone(), chars: chars.into(), used: true });
                self.gave_unkept = true;
            }
        } else {
            self.gave_unkept = true;
        }
        SharedGalley { galley, kept }
    }

    /// A layout waiting on searches of the system's fonts, drawn as it is: this frame's searches
    /// go to its characters still to search for, without laying anything out. None when it isn't
    /// waiting, or when nothing is left to search for (it's laid out again, once).
    #[cfg(feature = "system-fonts")]
    fn pending_layout(&mut self, asked: &Asked) -> Option<Arc<Galley>> {
        let p = self.layouts.pending.get_mut(&asked.hash).filter(|p| asked.is(&p.key))?;
        p.used = true;
        let color = cfg!(feature = "color");
        if let Some(system) = self.system.as_mut() {
            while let Some(&(c, emoji)) = p.chars.front() {
                if system.known(c, emoji, color).is_none() {
                    if self.system_searches_left == 0 {
                        break;
                    }
                    self.system_searches_left -= 1;
                    system.find(c, emoji, color);
                }
                p.chars.pop_front();
            }
        } else {
            p.chars.clear();
        }
        if p.chars.is_empty() {
            self.layouts.pending.remove(&asked.hash);
            return None;
        }
        self.searches_more = true;
        self.gave_unkept = true;
        Some(p.galley.clone())
    }

    /// Width and height of `text` on one line.
    pub fn measure(&mut self, text: &str, font: FontId, size: f32) -> Vec2 {
        self.layout_shared(text, font, size, None).galley.size
    }

    /// Lays out `spans`, and says whether glyphs were left out for want of room in the atlas.
    fn lay_out(&mut self, spans: &[(&str, SpanStyle)], wrap_width: Option<f32>) -> (Galley, bool) {
        if spans.is_empty() {
            let row = Row { y: 0.0, height: 0.0, baseline: 0.0, char_start: 0, x: vec![0.0], spans: Vec::new() };
            return (Galley { glyphs: Vec::new(), rows: vec![row], size: Vec2::ZERO, line_height: 0.0, decorations: Vec::new(), font: FontId::DEFAULT, ink: Vec::new(), ink_of: InkOf::default(), text_ends: vec![[0; 3]] }, false);
        }
        let resolved: Vec<Resolved> = spans
            .iter()
            .map(|&(_, style)| {
                let face = self.face_of_style(style.font, style.weight, style.italic);
                let f = &self.faces[face];
                Resolved { style, face, ascent: f.ascent * style.size, line_height: f.line_height * style.size }
            })
            .collect();
        let chars: Vec<char> = spans.iter().flat_map(|(t, _)| t.chars()).collect();
        let mut span_of: Vec<u32> = Vec::with_capacity(chars.len());
        for (i, (t, _)) in spans.iter().enumerate() {
            span_of.extend(std::iter::repeat_n(i as u32, t.chars().count()));
        }
        let mut out = Out::default();
        let mut start = 0;
        loop {
            let end = chars[start..].iter().position(|&c| c == '\n').map_or(chars.len(), |p| start + p);
            // An empty line is as tall as the span its line break is in
            let empty_span = span_of.get(start).or(span_of.last()).map_or(0, |&s| s as usize);
            self.paragraph(&chars[start..end], start, &span_of[start..end], empty_span, &resolved, wrap_width, &mut out);
            if end == chars.len() {
                break;
            }
            start = end + 1;
        }
        let mut galley = Galley { glyphs: out.glyphs, rows: out.rows, size: vec2(out.width, out.y), line_height: resolved[0].line_height, decorations: out.decorations, font: spans[0].1.font, ink: Vec::new(), ink_of: InkOf::default(), text_ends: Vec::new() };
        galley.index_ink(&out.ends);
        galley.text_ends = galley
            .rows
            .iter()
            .map(|r| {
                let end = r.char_start + r.spans.len();
                [r.char_start, end, r.char_start + text_end(&chars[r.char_start..end])]
            })
            .collect();
        (galley, out.left_out)
    }

    /// Lays out one paragraph (no `\n` in it): `chars`, starting at character `char_offset` of
    /// the text, each from span `span_of`.
    #[allow(clippy::too_many_arguments)]
    fn paragraph(&mut self, chars: &[char], char_offset: usize, span_of: &[u32], empty_span: usize, res: &[Resolved], wrap: Option<f32>, out: &mut Out) {
        let n = chars.len();
        if n == 0 {
            let r = &res[empty_span];
            out.rows.push(Row { y: out.y, height: r.line_height, baseline: out.y + r.ascent, char_start: char_offset, x: vec![0.0], spans: Vec::new() });
            out.ends.push([out.glyphs.len(), out.decorations.len()]);
            out.y += r.line_height;
            return;
        }
        let cluster_of = cluster_starts(chars);

        // Levels
        #[cfg(feature = "bidi")]
        let bidi: Option<fabric_bidi::Paragraph> = {
            let needs = chars.iter().any(|&c| matches!(fabric_unicode::bidi_class(c), fabric_unicode::BidiClass::R | fabric_unicode::BidiClass::AL | fabric_unicode::BidiClass::AN | fabric_unicode::BidiClass::RLE | fabric_unicode::BidiClass::RLO | fabric_unicode::BidiClass::RLI));
            needs.then(|| fabric_bidi::paragraph(chars, None))
        };
        #[cfg(feature = "bidi")]
        let levels: Vec<u8> = bidi.as_ref().map_or_else(|| vec![0; n], |p| p.levels.clone());
        #[cfg(not(feature = "bidi"))]
        let levels: Vec<u8> = vec![0; n];

        // Each cluster's face: its span's, or another loaded font's that has it. A space or a control
        // character is its span's, but a mark on one is looked for as a letter's would be. And
        // whether each cluster is a space, on its first character
        let mut faces: Vec<usize> = span_of.iter().map(|&sp| res[sp as usize].face).collect();
        let mut space_cluster = vec![false; n];
        let mut i = 0;
        while i < n {
            let start = i;
            let mut end = i + 1;
            while end < n && cluster_of[end] == start {
                end += 1;
            }
            let c = chars[start];
            let emoji_data = fabric_unicode::emoji(c);
            let emoji = (emoji_data.is_presentation() && !chars[start..end].contains(&'\u{FE0E}')) || (emoji_data.is_emoji() && chars[start..end].contains(&'\u{FE0F}'));
            let primary = res[span_of[start] as usize].face;
            space_cluster[start] = is_space_cluster(&chars[start..end]);
            let drawn = chars[start..end].iter().position(|c| !c.is_control()).map_or(end, |p| start + p);
            let f = if space_cluster[start] || drawn == end { primary } else { self.face_for(primary, &chars[drawn..end], emoji) };
            faces[start..end].fill(f);
            i = end;
        }

        // Scripts (for shaping): shared characters take the script around them
        #[cfg(feature = "arabic")]
        let scripts: Vec<fabric_font::Tag> = {
            let raw: Vec<fabric_unicode::Script> = chars.iter().map(|&c| fabric_unicode::script(c)).collect();
            let mut out = vec![*b"DFLT"; n];
            let mut last = raw.iter().copied().find(|s| !s.is_shared());
            for k in 0..n {
                if !raw[k].is_shared() {
                    last = Some(raw[k]);
                }
                out[k] = last.map_or(*b"DFLT", |s| fabric_shape::script_tag(s.code()));
            }
            out
        };
        #[cfg(not(feature = "arabic"))]
        let scripts: Vec<fabric_font::Tag> = vec![*b"DFLT"; n];

        // Runs: one face, level, script and shaping style each, never splitting a cluster (a mark
        // in another span is drawn with its letter's). Spans differing only in decoration share a
        // run, so letters join across them; each glyph still belongs to its cluster's span.
        let mut runs: Vec<Run> = Vec::new();
        for k in 0..n {
            let span = span_of[k] as usize;
            let same = runs.last().is_some_and(|r: &Run| cluster_of[k] != k || (r.face == faces[k] && r.level == levels[k] && r.script == scripts[k] && res[r.span].style.shapes_as(&res[span].style)));
            if same {
                runs.last_mut().unwrap().end = k + 1;
            } else {
                runs.push(Run { start: k, end: k + 1, face: faces[k], level: levels[k], script: scripts[k], span });
            }
        }

        // Shape each run
        let mut shaped: Vec<Shaped> = Vec::new();
        for (r, run) in runs.iter().enumerate() {
            // (Right-to-left runs' brackets are mirrored by shaping, where the font has the
            // mirrored glyph, as HarfBuzz mirrors them)
            let run_chars: Vec<char> = chars[run.start..run.end].to_vec();
            let style = res[run.span].style;
            let synth = self.synthetic(run.face, style.weight, style.italic);
            // Thickened glyphs take that much more room: every glyph with an advance, one placed on
            // another too (as HarfBuzz emboldens them)
            let bolder = if synth & SYNTH_BOLD != 0 { style.size * SYNTHETIC_BOLD } else { 0.0 };
            let face = &self.faces[run.face];
            let scale = face.scale * style.size;
            // Marks attach to glyphs of their run: their indexes become indexes into `shaped`
            let first = shaped.len();
            for mut g in fabric_shape::shape(&face.font, &run_chars, run.script, run.level % 2 == 1) {
                // A font's positioning can take more than a glyph's advance off it (a kern, a
                // cursive join): the pen never goes back, or later characters would be drawn
                // before earlier ones and left of the row's start (as HarfBuzz leaves it to its
                // callers; ordinary fonts never do this)
                g.advance = (g.advance * scale).max(0.0);
                if g.advance > 0.0 {
                    g.advance += bolder;
                }
                g.x_offset *= scale;
                g.y_offset *= scale;
                g.attach = g.attach.map(|(base, dx, dy)| (first + base, dx * scale, dy * scale));
                let ch = run.start + g.cluster;
                let cluster = cluster_of[ch];
                shaped.push(Shaped { face: run.face, cluster, ch, run: r, span: span_of[cluster] as usize, synth, glyph: g });
            }
        }

        // Control characters aren't drawn (a font has no glyph for them, so its box would be):
        // a tab takes the room of four spaces, the others none. A span's tab is measured at its
        // first tab, so a paragraph with none measures nothing, however many spans the text has.
        // Each glyph's own character counts, not its cluster's first: a mark after a tab is drawn
        let mut tabs: HashMap<usize, f32> = HashMap::new();
        for s in shaped.iter_mut() {
            let c = chars[s.ch];
            if c.is_control() {
                s.glyph.hidden = true;
                s.glyph.advance = if c == '\t' {
                    *tabs.entry(s.span).or_insert_with(|| {
                        #[cfg(test)]
                        {
                            self.tabs_measured += 1;
                        }
                        let r = &res[s.span];
                        let face = &self.faces[r.face];
                        face.font.advance(face.font.glyph_index(' ')) * face.scale * r.style.size * 4.0
                    })
                } else {
                    0.0
                };
            }
        }

        // Letter spacing: room after each cluster drawn, on the last of its glyphs taking room (what's
        // drawn as nothing, a control or a mark of direction, gets none)
        let mut spaced: HashMap<usize, usize> = HashMap::new();
        for (k, s) in shaped.iter().enumerate() {
            if res[s.span].style.letter_spacing != 0.0 && s.glyph.advance > 0.0 && !s.glyph.hidden && !takes_no_room(chars[s.ch]) {
                spaced.insert(s.cluster, k);
            }
        }
        for (_, k) in spaced {
            let s = &mut shaped[k];
            s.glyph.advance = (s.glyph.advance + res[s.span].style.letter_spacing).max(0.0);
        }

        // Each character's advance (its cluster's glyphs on its first character)
        let mut advance = vec![0f32; n];
        for s in &shaped {
            advance[s.cluster] += s.glyph.advance;
        }

        // Where a line may break: only where a glyph starts, so a ligature (fi) stays whole with
        // all its characters on one line
        let mut glyph_starts = vec![false; n];
        for s in &shaped {
            glyph_starts[s.cluster] = true;
        }
        let can_break_before = |i: usize| -> bool {
            if i == 0 || i >= n || cluster_of[i] != i || !glyph_starts[i] {
                return false;
            }
            // After a cluster on a space (one carrying a mark too), never before one; and by what
            // the cluster before is, not its last mark
            let (a, b) = (chars[cluster_of[i - 1]], chars[i]);
            if is_space(a) && !is_space(b) {
                return true;
            }
            let (la, lb) = (fabric_unicode::line_break(a), fabric_unicode::line_break(b));
            (la == LineBreak::Ideographic || lb == LineBreak::Ideographic) && lb != LineBreak::NoStart && !is_space(b)
        };
        let mut lines: Vec<(usize, usize)> = Vec::new();
        let mut start = 0;
        let mut x = 0.0;
        // The row's first character with width, from `start` (n while there's none): a break
        // must come after it, so it's kept rather than looked for again at each break tried,
        // which took time growing with the square of a row's characters drawn as nothing
        let mut first_wide = n;
        // Characters looked at again finding breaks (for tests that the work stays bounded)
        #[cfg(test)]
        let mut scanned = 0;
        let mut i = 0;
        while i < n {
            // (Never a row of nothing but what's drawn as nothing: it would make the next no narrower)
            // (Text measured to fit its room exactly fits it: a room worked out from that width can come back a
            // rounding error narrower, which would wrap it, and only now and then)
            if let Some(w) = wrap
                && x + advance[i] > w + WRAP_SLACK
                && x > 0.0
                && cluster_of[i] == i
                && !space_cluster[i]
                && glyph_starts[i]
            {
                // (x > 0, so a character before i has width)
                let brk = (first_wide + 1..=i)
                    .rev()
                    .find(|&b| {
                        #[cfg(test)]
                        {
                            scanned += 1;
                        }
                        can_break_before(b)
                    })
                    .unwrap_or(i);
                lines.push((start, brk));
                start = brk;
                x = 0.0;
                first_wide = n;
                for (k, &a) in advance.iter().enumerate().take(i).skip(start) {
                    #[cfg(test)]
                    {
                        scanned += 1;
                    }
                    x += a;
                    if a > 0.0 && first_wide == n {
                        first_wide = k;
                    }
                }
                continue;
            }
            if advance[i] > 0.0 && first_wide == n {
                first_wide = i;
            }
            x += advance[i];
            i += 1;
        }
        lines.push((start, n));
        #[cfg(test)]
        {
            self.wrap_scanned += scanned;
        }

        // Each line in visual order: its runs ordered by level, right-to-left runs reversed.
        // Glyphs come in their characters' order, so each line's are the next ones along: only
        // they are looked at, keeping long paragraphs at narrow widths quick.
        let ppp = self.pixels_per_point;
        let mut next_glyph = 0;
        for &(s, e) in &lines {
            // As tall as its tallest span, above and below one baseline
            let (mut above, mut below) = (0f32, 0f32);
            for &sp in &span_of[s..e] {
                let r = &res[sp as usize];
                above = above.max(r.ascent);
                below = below.max(r.line_height - r.ascent);
            }
            let y = out.y;
            let baseline = y + above;
            out.y += above + below;
            let g0 = next_glyph;
            while next_glyph < shaped.len() && shaped[next_glyph].cluster < e {
                next_glyph += 1;
            }
            let line = g0..next_glyph;
            // Where the line's text ends: the space clusters after it hang
            let hung = s + text_end(&chars[s..e]);
            // Each character's level on this line: trailing spaces go back to the paragraph's
            // level, every one that hangs (a space with a selector too, which bidi alone keeps)
            #[cfg(feature = "bidi")]
            let line_levels: Vec<u8> = match &bidi {
                Some(p) => {
                    let mut l = fabric_bidi::line_levels(chars, p, s..e);
                    l[hung - s..].fill(p.level);
                    l
                }
                None => vec![0; e - s],
            };
            #[cfg(not(feature = "bidi"))]
            let line_levels: Vec<u8> = vec![0; e - s];
            let level_of = |k: usize| line_levels.get(shaped[k].cluster.wrapping_sub(s)).copied().unwrap_or(0);
            // Pieces of runs on this line, logical order, split where a level changes
            let mut pieces: Vec<(u8, Vec<usize>)> = Vec::new();
            let mut piece_run = usize::MAX;
            for k in line.clone() {
                let level = level_of(k);
                match pieces.last_mut() {
                    Some((l, ks)) if piece_run == shaped[k].run && *l == level => ks.push(k),
                    _ => {
                        pieces.push((level, vec![k]));
                        piece_run = shaped[k].run;
                    }
                }
            }
            #[cfg(feature = "bidi")]
            let order: Vec<usize> = {
                let piece_levels: Vec<u8> = pieces.iter().map(|(l, _)| *l).collect();
                fabric_bidi::visual_order(&piece_levels, 0..pieces.len())
            };
            #[cfg(not(feature = "bidi"))]
            let order: Vec<usize> = (0..pieces.len()).collect();
            // Positions of this line's glyphs, by their index less `g0`
            let mut x_of = vec![0f32; line.len()];
            // Spaces that hang and come first (a right-to-left paragraph's, at its left) hang off
            // the left edge, so the text starts at 0 however many there are. A row of nothing but
            // spaces has no text to start: it's laid out from 0
            #[cfg(feature = "bidi")]
            let rtl_paragraph = bidi.as_ref().is_some_and(|p| p.level % 2 == 1);
            #[cfg(not(feature = "bidi"))]
            let rtl_paragraph = false;
            let mut pen = 0.0;
            'hang: for &p in order.iter().filter(|_| rtl_paragraph && hung > s) {
                let (level, ks) = &pieces[p];
                for j in 0..ks.len() {
                    let k = if level % 2 == 1 { ks[ks.len() - 1 - j] } else { ks[j] };
                    if shaped[k].cluster < hung {
                        break 'hang;
                    }
                    pen -= shaped[k].glyph.advance;
                }
            }
            for &p in &order {
                let (level, ks) = &pieces[p];
                let visual: Vec<usize> = if level % 2 == 1 { ks.iter().rev().copied().collect() } else { ks.clone() };
                for k in visual {
                    x_of[k - g0] = pen;
                    pen += shaped[k].glyph.advance;
                }
            }
            // Carets: each character's leading edge, sharing its cluster's width; and each
            // character's span, for selections
            let mut x_caret = Vec::with_capacity(e - s + 1);
            let mut spans = Vec::with_capacity(e - s);
            // Each cluster's left and right, direction, and its first character with a glyph
            // taking room (n when none has)
            let mut extents: HashMap<usize, (f32, f32, bool, usize)> = HashMap::new();
            for k in line.clone() {
                let g = &shaped[k];
                // A glyph placed on another or not drawn takes room only when it keeps an advance
                // (one GDEF doesn't call a mark, a tab), and that room is its cluster's too
                if g.glyph.advance == 0.0 && (g.glyph.hidden || g.glyph.attach.is_some()) {
                    continue;
                }
                let rtl = level_of(k) % 2 == 1;
                let (a, b) = (x_of[k - g0], x_of[k - g0] + g.glyph.advance);
                let entry = extents.entry(g.cluster).or_insert((a, b, rtl, n));
                entry.0 = entry.0.min(a);
                entry.1 = entry.1.max(b);
                if b > a {
                    entry.3 = entry.3.min(g.ch);
                }
            }
            let mut last_trailing = 0.0;
            // Characters drawn as nothing before any drawn on the row: they sit where the first
            // drawn one starts (a right-to-left row's right), not at 0
            let mut leading_hidden = Some(0);
            let mut c = s;
            while c < e {
                let mut end = c + 1;
                while end < e && cluster_of[end] == c {
                    end += 1;
                }
                // A ligature's characters each have their own cluster in it; spread them
                let mut group_end = end;
                while group_end < e && !extents.contains_key(&group_end) && cluster_of[group_end] == group_end && advance[group_end] == 0.0 && !is_space(chars[group_end]) {
                    let mut ge = group_end + 1;
                    while ge < e && cluster_of[ge] == group_end {
                        ge += 1;
                    }
                    group_end = ge;
                }
                // Shared by the characters that take room: a hidden control after a letter, or in
                // a ligature, takes none of it. When none does, the one a font draws as something
                // takes it all (a ZWSP its ccmp makes a letter), or the first
                let taking = (c..group_end).filter(|&j| !takes_no_room(chars[j])).count();
                let drawn = extents.get(&c).map_or(c, |x| if (c..group_end).contains(&x.3) { x.3 } else { c });
                let room = |j: usize| !takes_no_room(chars[j]) || (taking == 0 && j == drawn);
                let count = taking.max(1) as f32;
                match extents.get(&c) {
                    Some(&(a, b, rtl, _)) => {
                        let at = |f: f32| if rtl { b - (b - a) * f } else { a + (b - a) * f };
                        let mut k = 0;
                        for j in c..group_end {
                            let lead = at(k as f32 / count);
                            let trail = if room(j) {
                                k += 1;
                                at(k as f32 / count)
                            } else {
                                lead
                            };
                            x_caret.push(lead);
                            spans.push([lead.min(trail), lead.max(trail)]);
                        }
                        if let Some(first) = leading_hidden.take() {
                            let lead = x_caret[first];
                            x_caret[..first].fill(lead);
                            spans[..first].fill([lead, lead]);
                        }
                        last_trailing = if rtl { a } else { b };
                    }
                    None => {
                        for _ in c..group_end {
                            x_caret.push(last_trailing);
                            spans.push([last_trailing, last_trailing]);
                        }
                        if let Some(first) = &mut leading_hidden {
                            *first = x_caret.len();
                        }
                    }
                }
                c = group_end;
            }
            x_caret.push(last_trailing);
            // The line's width, without the spaces that hang (a space carrying a mark is drawn, so
            // counts; and so does one that doesn't hang, as one first in a right-to-left line)
            let mut row_width: f32 = 0.0;
            for k in line.clone() {
                let g = &shaped[k];
                if !(s..hung).contains(&g.cluster) {
                    continue;
                }
                row_width = row_width.max(x_of[k - g0] + g.glyph.advance);
            }
            out.width = out.width.max(row_width);
            self.decorate(&chars[s..e], &span_of[s..e], &spans, baseline, res, &mut out.decorations);
            out.rows.push(Row { y, height: above + below, baseline, char_start: char_offset + s, x: x_caret, spans });

            // Glyphs: attached marks placed from their base, when it's on this line
            let mut pos = vec![(0f32, 0f32); line.len()];
            for k in line.clone() {
                let g = &shaped[k].glyph;
                pos[k - g0] = match g.attach {
                    Some((base, dx, dy)) if line.contains(&base) => (pos[base - g0].0 + dx, pos[base - g0].1 - dy),
                    _ => (x_of[k - g0] + g.x_offset, baseline - g.y_offset),
                };
            }
            for k in line.clone() {
                let g = &shaped[k];
                if g.glyph.hidden {
                    continue;
                }
                let (gx, gy) = pos[k - g0];
                let px = gx * ppp;
                let whole = px.floor();
                let bin = ((px - whole) * 4.0).floor().min(3.0) as u8;
                let size = res[g.span].style.size;
                let Some(info) = self.glyph(GlyphKey { face: g.face, glyph: g.glyph.id, px64: (size * ppp * 64.0).round() as u32, bin, synth: g.synth }) else {
                    out.left_out = true;
                    continue;
                };
                if info.width == 0 || info.height == 0 {
                    continue;
                }
                let base_px = (gy * ppp).round();
                let min = vec2((whole + info.left as f32) / ppp, (base_px - info.top as f32) / ppp);
                let rect = Rect::from_min_size(min, vec2(info.width as f32 / ppp, info.height as f32 / ppp));
                out.glyphs.push(PlacedGlyph { rect, atlas: info.atlas, color: info.color, span: g.span as u32 });
            }
            out.ends.push([out.glyphs.len(), out.decorations.len()]);
        }
    }

    /// A row's decorations: its characters `chars`, from spans `span_of`, drawn at `spans`, on
    /// `baseline`. One piece per stretch of a span side by side on screen; none under the
    /// spaces a wrapped row ends with.
    fn decorate(&self, chars: &[char], span_of: &[u32], spans: &[[f32; 2]], baseline: f32, res: &[Resolved], out: &mut Vec<Decoration>) {
        let end = text_end(chars);
        let mut pieces: Vec<(usize, f32, f32)> = Vec::new();
        for c in 0..end {
            let sp = span_of[c] as usize;
            let st = &res[sp].style;
            let [a, b] = spans[c];
            // (A mark has no width of its own: it's under its letter's)
            if !(st.underline || st.strikethrough || st.background) || b <= a {
                continue;
            }
            match pieces.last_mut() {
                Some(p) if p.0 == sp && a <= p.2 + 0.5 && b >= p.1 - 0.5 => {
                    p.1 = p.1.min(a);
                    p.2 = p.2.max(b);
                }
                _ => pieces.push((sp, a, b)),
            }
        }
        for (sp, a, b) in pieces {
            let r = &res[sp];
            let st = r.style;
            let thick = decoration_thickness(st.size);
            let line = |y: f32| Rect::from_min_max(vec2(a, y), vec2(b, y + thick));
            let span = sp as u32;
            if st.background {
                let rect = Rect::from_min_max(vec2(a, baseline - r.ascent), vec2(b, baseline - r.ascent + r.line_height));
                out.push(Decoration { span, kind: DecorationKind::Background, rect });
            }
            if st.underline {
                out.push(Decoration { span, kind: DecorationKind::Underline, rect: underline_line(a, b, baseline, st.size) });
            }
            if st.strikethrough {
                out.push(Decoration { span, kind: DecorationKind::Strikethrough, rect: line(baseline - st.size * 0.28 - thick * 0.5) });
            }
        }
    }

    /// Glyph `key`, rasterized into the atlas the first time. None when the atlas has no room
    /// for it this frame (see `Fonts::begin_frame`).
    fn glyph(&mut self, key: GlyphKey) -> Option<GlyphInfo> {
        if let Some(g) = self.glyphs.get(&key) {
            return Some(*g);
        }
        // (Once the atlas is full, nothing new is drawn until it starts again)
        if self.atlas_full {
            return None;
        }
        // Holding as many glyphs as may be kept is being full, unless the atlas started again as
        // this frame began (the frame's own glyphs are kept, as `make_room` does)
        if self.glyphs.len() >= self.glyph_limit && !self.emptied_this_frame {
            self.atlas_full = true;
            return None;
        }
        let font = self.faces[key.face].font.clone();
        let ppem = key.px64 as f32 / 64.0;
        let shift = key.bin as f32 / 4.0;
        let mut info = GlyphInfo::default();
        let mut image: Option<(i32, i32, u32, u32, Vec<u8>)> = None;
        #[cfg(feature = "color")]
        if font.has_color_glyph(key.glyph)
            && let Some(c) = font.color_glyph(key.glyph, ppem, shift)
        {
            info.color = true;
            image = Some((c.left, c.top, c.width, c.height, c.rgba));
        }
        if image.is_none() {
            let mask = if key.synth == 0 {
                font.rasterize(key.glyph, ppem, shift)
            } else {
                font.outline(key.glyph).map(|o| fabric_font::rasterize(&synthesized(&font.fit_to_pixels(&o, ppem), key.synth, font.units_per_em() as f32), ppem / font.units_per_em() as f32, shift))
            };
            if let Some(m) = mask {
                let rgba = m.data.iter().flat_map(|&a| [255, 255, 255, a]).collect();
                image = Some((m.left, m.top, m.width, m.height, rgba));
            }
        }
        // A glyph no atlas can hold is drawn as nothing. One a full atlas has no room for is left
        // out until it starts again (never while this frame's text is drawn, whose places must
        // stay its own)
        let mut at = None;
        if let Some((_, _, w, h, _)) = &image
            && *w > 0
            && *h > 0
            && Atlas::can_hold(*w, *h)
        {
            at = self.make_room(*w, *h).ok()?;
        }
        if let Some((left, top, w, h, rgba)) = image
            && let Some(at) = at
        {
            self.atlas.write(at, w, h, &rgba);
            info.atlas = [at[0], at[1], at[0] + w, at[1] + h];
            info.left = left;
            info.top = top;
            info.width = w;
            info.height = h;
        }
        self.glyphs.insert(key, info);
        Some(info)
    }

    /// Room in the atlas for a w × h bitmap it can hold. Ok(None) when it's full and started
    /// again as this frame began (what the frame draws needs more than it holds: this is drawn
    /// as nothing until the atlas is tried again, see `begin_frame`); Err when it's full, so it
    /// starts again at the next frame and this is left out until then.
    fn make_room(&mut self, w: u32, h: u32) -> Result<Option<[u32; 2]>, ()> {
        if self.atlas_full {
            return Err(());
        }
        match self.atlas.allocate(w, h) {
            Some(at) => Ok(Some(at)),
            None if self.emptied_this_frame => {
                self.dropped = true;
                Ok(None)
            }
            None => {
                self.atlas_full = true;
                Err(())
            }
        }
    }

    /// Starts a frame: an atlas that filled last frame starts again now, before anything of this
    /// frame is placed in it, so every place given out in a frame stays good through it. Call it
    /// before each frame's text is laid out (`Context` does). It's required, not a tuning: the
    /// atlas starting again, a frame's system font searches, and the large layouts kept all
    /// start over only here, so `Fonts` used without it degrades for good (new glyphs drawn as
    /// nothing once the atlas fills, no more system font searches, large layouts kept without
    /// end).
    ///
    /// A frame just after the atlas started again that still had no room for some glyphs drew
    /// them as nothing. The atlas starts again to try them `RETRY_FIRST` frames later, by when
    /// the screen may need less; if they still don't fit, twice as many frames later each time,
    /// up to `RETRY_MOST`; once a fresh atlas holds everything, the wait is `RETRY_FIRST` again.
    /// So text is never left out for good, and a screen needing more than an atlas holds starts
    /// it again only now and then, never every frame. Frames are counted as they're drawn, which
    /// an app drawing only when something happens doesn't do: give it each frame's time with
    /// `begin_frame_at`, and draw a frame when `retry_due` says.
    pub fn begin_frame(&mut self) {
        self.begin_frame_at(f64::NAN);
    }

    /// Starts a frame (`begin_frame`) at `now`, in seconds from any start that stays the same
    /// (`UiInput::time`; not a number: none given). Glyphs drawn as nothing are tried again
    /// once that many frames have been drawn, or that long has passed (`retry_due`), whichever
    /// comes first.
    pub fn begin_frame_at(&mut self, now: f64) {
        // (From the frame they were left out of, as `retry_due` said then)
        let left_at = self.now.map(|t| (t, self.retry_secs()));
        if std::mem::take(&mut self.emptied_this_frame) {
            if std::mem::take(&mut self.dropped) {
                self.retry_in = Some(self.retry_every);
                self.retry_from = left_at;
                self.retry_every = (self.retry_every * 2).min(RETRY_MOST);
            } else {
                self.retry_in = None;
                self.retry_every = RETRY_FIRST;
            }
        }
        self.now = now.is_finite().then_some(now);
        // (At the time `retry_due` gave, too, which may round to just past what's waited: unless
        // the time is too large to add a wait to at all)
        let due = matches!((self.retry_from, self.now), (Some((from, wait)), Some(t)) if t - from >= wait || t < from || (from + wait > from && t >= from + wait));
        let retry = match &mut self.retry_in {
            Some(0) => true,
            Some(_) if due => true,
            Some(n) => {
                *n -= 1;
                false
            }
            None => false,
        };
        #[cfg(feature = "system-fonts")]
        {
            self.system_searches_left = self.system_searches_per_frame;
        }
        self.searches_more = false;
        if std::mem::take(&mut self.gave_unkept) {
            self.layout_gen = stamp();
        }
        self.layouts.end_frame();
        if std::mem::take(&mut self.atlas_full) || retry {
            self.retry_in = None;
            self.retry_from = None;
            self.atlas.reset();
            self.glyphs.clear();
            self.forget_layouts();
            self.emptied_this_frame = true;
        }
    }

    /// Drops every layout kept: they may no longer be what laying out their texts gives.
    fn forget_layouts(&mut self) {
        self.layouts.clear();
        self.layout_gen = stamp();
        self.kept_gen = stamp();
    }

    /// A number that changes whenever a layout given out before may no longer be what laying out
    /// its text again gives: the atlas started again, fonts or the scale changed, or a layout
    /// was put off for a later frame (glyphs left out, a system font search to come). A widget
    /// keeping a layout of its own uses it while this stays the same, without laying out (or
    /// hashing) its text each frame. No other `Fonts` ever gives the same number, so a layout
    /// kept from fonts since replaced is never taken for one of these.
    pub fn layout_generation(&self) -> u64 {
        self.layout_gen
    }

    /// A number that changes whenever the layouts kept are dropped: the atlas started again, or
    /// fonts or the scale changed. A layout given as kept (`SharedGalley::kept`) stays good while
    /// it's the same, whatever else is laid out, so a widget keeping one needn't lay out its text
    /// again when other text is put off (as `layout_generation` would have it).
    pub fn kept_generation(&self) -> u64 {
        self.kept_gen
    }

    /// Whether glyphs or images were left out this frame for want of room in the atlas: they're
    /// drawn next frame, once it starts again, so another frame is needed.
    pub fn atlas_full(&self) -> bool {
        self.atlas_full
    }

    /// When glyphs or images drawn as nothing for want of room are tried again, in the time given
    /// to `begin_frame_at`: draw a frame then, even with nothing else to draw it for, or they
    /// stay left out of a screen that doesn't change. Later each time they still don't fit, so a
    /// screen needing more than the atlas holds is drawn again only now and then. None when
    /// nothing waits, or no time was given.
    pub fn retry_due(&self) -> Option<f64> {
        let (from, wait) = self.retry_wait_from()?;
        Some(from + wait)
    }

    /// How long after the frame's time (`begin_frame_at`) that is (`retry_due`), in seconds:
    /// exact however large the time, where `retry_due` may round to the time itself. None as
    /// there.
    pub fn retry_wait(&self) -> Option<f64> {
        let (from, wait) = self.retry_wait_from()?;
        Some((wait - (self.now? - from)).max(0.0))
    }

    /// The time the wait for glyphs left out started at, and how long it is (`retry_due`).
    fn retry_wait_from(&self) -> Option<(f64, f64)> {
        let t = self.now?;
        if self.dropped {
            // (Left out this frame: the wait starts now)
            return Some((t, self.retry_secs()));
        }
        let (from, wait) = self.retry_from.filter(|_| self.retry_in.is_some())?;
        // (A clock gone back before they were left out: at once)
        Some(if t < from { (t, 0.0) } else { (from, wait) })
    }

    /// How long glyphs left out now wait to be tried again, in time.
    fn retry_secs(&self) -> f64 {
        f64::from(self.retry_every) * RETRY_FRAME_SECS
    }

    /// Whether text this frame wants another frame to be drawn in full: glyphs the atlas had no
    /// room for, or characters the system's fonts are still to be searched for.
    pub fn needs_another_frame(&self) -> bool {
        self.atlas_full || self.searches_more
    }

    #[cfg(test)]
    fn face_count(&self) -> usize {
        self.faces.len()
    }
}

#[cfg(test)]
mod tests;
