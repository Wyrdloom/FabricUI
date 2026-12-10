//! A terminal's screen: a monospace grid of cells drawn a whole screen each frame, with the
//! cursor, a selection that copies, the links under the pointer, and the keys typed while it has
//! focus handed back for the app to send to the program running in it.
//!
//! Fabric UI doesn't run programs or parse their output: the app keeps a terminal emulator
//! (`alacritty_terminal`, say), copies the part in view into a [`TerminalGrid`] each frame it
//! changes, and draws it with [`Ui::terminal`]. Colours are RGB here; the app maps the 16 ANSI
//! colours and the 256-colour palette to RGB as it converts, so a theme of its own applies. It
//! also marks the rows that wrapped (`TerminalGrid::wrapped`), so a line longer than the
//! terminal is wide copies, and is selected by a double or triple click, as one line.
//!
//! Drawing is quick for a full screen: glyphs are kept per character and font, backgrounds are
//! drawn as one rectangle per run of cells sharing a colour, and cells on the default
//! background draw no background at all.

use crate::access::{AccessAction, Role};
use crate::context::{CursorIcon, ImeOutput};
use crate::geom::{Color, Rect, Vec2, vec2};
use crate::input::{Ime, InputEvent, Key, Modifiers, is_paste_shortcut};
use crate::paint::{Quad, TextureId, kind};
use crate::text::{FontId, PlacedGlyph};
use crate::ui::{Response, Sense, Ui};
use std::collections::HashMap;

/// The most of a cell's combining marks kept, drawn and copied, in bytes (16 or more marks):
/// what a program prints past it on one character is dropped.
const MAX_MARK_BYTES: usize = 64;

/// The most glyphs a terminal keeps between frames besides those it drew last frame: past it,
/// those not drawn last frame go, so a program printing ever new characters can't make it grow,
/// and a screen of more never lays its glyphs out again.
const GLYPH_CACHE_LIMIT: usize = 4096;

/// The largest font size a terminal is drawn at.
const MAX_FONT_SIZE: f32 = 512.0;

/// The most columns, and the most rows, a terminal asks for or a grid holds: more than any
/// screen shows, so an infinite rect (or a grid sized by mistake) never asks for more cells
/// than can be kept.
pub const MAX_TERMINAL_CELLS: usize = 2048;

/// A cell's marks as they're kept: at most `MAX_MARK_BYTES`, ending on a character.
fn marks(extra: &str) -> &str {
    if extra.len() <= MAX_MARK_BYTES {
        return extra;
    }
    let mut end = MAX_MARK_BYTES;
    while !extra.is_char_boundary(end) {
        end -= 1;
    }
    &extra[..end]
}

/// A cell's colour: the terminal's default (its theme's foreground or background), or RGB.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum TermColor {
    #[default]
    Default,
    Rgb(u8, u8, u8),
}

impl TermColor {
    fn resolve(self, default: Color) -> Color {
        match self {
            TermColor::Default => default,
            TermColor::Rgb(r, g, b) => Color::rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0),
        }
    }
}

/// How a cell's text is drawn: a set of the flags below, combined with `|`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellFlags(pub u16);

impl CellFlags {
    /// Plain text.
    pub const NONE: CellFlags = CellFlags(0);
    /// Heavier: drawn in `bold_font`, or the font's own bold (thickened when it has none).
    pub const BOLD: CellFlags = CellFlags(1);
    /// Slanted: drawn in `italic_font`, or the font's own italic (slanted when it has none).
    pub const ITALIC: CellFlags = CellFlags(1 << 1);
    /// A line under the text.
    pub const UNDERLINE: CellFlags = CellFlags(1 << 2);
    /// Two lines under the text.
    pub const DOUBLE_UNDERLINE: CellFlags = CellFlags(1 << 3);
    /// A wavy underline (spelling, or a program's own errors).
    pub const CURLY_UNDERLINE: CellFlags = CellFlags(1 << 4);
    /// A line through the text.
    pub const STRIKETHROUGH: CellFlags = CellFlags(1 << 5);
    /// Foreground and background swapped.
    pub const INVERSE: CellFlags = CellFlags(1 << 6);
    /// Drawn fainter.
    pub const DIM: CellFlags = CellFlags(1 << 7);
    /// Not drawn (concealed text), though it is still copied.
    pub const HIDDEN: CellFlags = CellFlags(1 << 8);
    /// A character two cells wide (CJK, most emoji): drawn from this cell over the next.
    pub const WIDE: CellFlags = CellFlags(1 << 9);
    /// The second cell of a wide character, drawn by the one before it.
    pub const WIDE_SPACER: CellFlags = CellFlags(1 << 10);
    /// The last cell of a row that wrapped, left blank because the wide character printed next
    /// didn't fit and went on to the next row: no part of the line's text, so copying and a
    /// double click's word pass over it. Set by the app from its emulator (alacritty's
    /// `LEADING_WIDE_CHAR_SPACER`); a cell with the character `'\0'` there counts too (xterm.js's
    /// null cell). A space the program printed in the last column is text, and never counts.
    pub const WIDE_PAD: CellFlags = CellFlags(1 << 11);

    /// Whether every flag in `other` is set.
    pub fn contains(self, other: CellFlags) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for CellFlags {
    type Output = CellFlags;
    fn bitor(self, o: CellFlags) -> CellFlags {
        CellFlags(self.0 | o.0)
    }
}

impl std::ops::BitOrAssign for CellFlags {
    fn bitor_assign(&mut self, o: CellFlags) {
        self.0 |= o.0;
    }
}

/// One cell of the grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    /// Combining marks and joiners drawn with `ch` (an accent, an emoji's skin tone), if any.
    pub extra: Option<Box<str>>,
    pub fg: TermColor,
    pub bg: TermColor,
    pub flags: CellFlags,
    /// The hyperlink the cell is part of (an index into `TerminalGrid::links`, from 1), or 0.
    pub link: u32,
}

impl Default for Cell {
    fn default() -> Self {
        Cell { ch: ' ', extra: None, fg: TermColor::Default, bg: TermColor::Default, flags: CellFlags::NONE, link: 0 }
    }
}

/// How the cursor is drawn.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    /// A thin bar before the cell.
    Bar,
    /// Not drawn (a program hid it).
    Hidden,
}

/// The cursor: its cell, shape, and whether it blinks (it never does with `theme.reduce_motion`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalCursor {
    pub col: usize,
    pub row: usize,
    pub shape: CursorShape,
    pub blinking: bool,
}

/// What a terminal shows: `rows` rows of `cols` cells, row by row, filled by the app from its
/// terminal emulator.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerminalGrid {
    pub cols: usize,
    pub rows: usize,
    /// `cols * rows` cells, the first row first.
    pub cells: Vec<Cell>,
    pub cursor: TerminalCursor,
    /// The hyperlinks cells point to (`Cell::link` 1 is the first).
    pub links: Vec<String>,
    /// The rows that wrapped: `wrapped[r]` is true when row `r`'s text goes on in row `r + 1`
    /// (the program wrote past the last column), set by the app from its emulator (alacritty's
    /// `WRAPLINE` on a row's last cell, or xterm.js's `isWrapped` on the row after). Copying
    /// joins such rows with no new line, and a double click's word and a triple click's line
    /// go on across them. Rows it doesn't reach aren't wrapped.
    pub wrapped: Vec<bool>,
}

impl TerminalGrid {
    /// A grid of blank cells (at most `MAX_TERMINAL_CELLS` columns and rows).
    pub fn new(cols: usize, rows: usize) -> TerminalGrid {
        let (cols, rows) = (cols.min(MAX_TERMINAL_CELLS), rows.min(MAX_TERMINAL_CELLS));
        TerminalGrid { cols, rows, cells: vec![Cell::default(); cols * rows], cursor: TerminalCursor::default(), links: Vec::new(), wrapped: Vec::new() }
    }

    /// Changes the size (at most `MAX_TERMINAL_CELLS` columns and rows), keeping what fits in
    /// the top left.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.min(MAX_TERMINAL_CELLS), rows.min(MAX_TERMINAL_CELLS));
        let mut cells = vec![Cell::default(); cols * rows];
        for r in 0..rows.min(self.rows_held()) {
            for c in 0..cols.min(self.cols) {
                if let Some(cell) = self.cell_mut(c, r) {
                    cells[r * cols + c] = std::mem::take(cell);
                }
            }
        }
        (self.cols, self.rows, self.cells) = (cols, rows, cells);
        self.wrapped.truncate(rows);
    }

    /// Whether row `row`'s text goes on in the next row (`wrapped`, for a row with one after it).
    pub fn is_wrapped(&self, row: usize) -> bool {
        self.wrapped.get(row).copied().unwrap_or(false) && row.saturating_add(1) < self.rows_held()
    }

    /// Whether row `row`'s last cell is only the room a wide character didn't fit in: the row
    /// wrapped, and that cell is marked `WIDE_PAD`, or is a `'\0'` cell before a row starting
    /// with a wide character (the emulator moved it on, as xterm.js and alacritty do). It's no
    /// part of the line's text. (A space is never taken for it: the program may have printed
    /// one in the last column, which is the line's)
    fn wide_pad(&self, row: usize) -> bool {
        let last = self.cols.saturating_sub(1);
        self.is_wrapped(row)
            && self.cell(last, row).is_some_and(|c| {
                c.flags.contains(CellFlags::WIDE_PAD)
                    || (c.ch == '\0' && c.extra.is_none() && !c.flags.contains(CellFlags::WIDE_SPACER)
                        && self.cell(0, row + 1).is_some_and(|n| n.flags.contains(CellFlags::WIDE)))
            })
    }

    /// The rows of the line row `row` is part of: back to the row after one that didn't wrap,
    /// on to one that doesn't.
    fn line_rows(&self, row: usize) -> (usize, usize) {
        let (mut first, mut last) = (row, row);
        while first > 0 && self.is_wrapped(first - 1) {
            first -= 1;
        }
        while self.is_wrapped(last) {
            last += 1;
        }
        (first, last)
    }

    /// The text of rows `rows` (those on the grid), each made by `row`, joined with new lines,
    /// but none after a row that wrapped.
    fn join_rows(&self, rows: std::ops::Range<usize>, mut row: impl FnMut(usize) -> String) -> String {
        let mut s = String::new();
        for r in rows.start..rows.end.min(self.rows_held()) {
            if r > rows.start && !self.is_wrapped(r - 1) {
                s.push('\n');
            }
            s.push_str(&row(r));
        }
        s
    }

    /// Where cell (`col`, `row`) is in `cells`, if it's on the grid and there.
    fn index(&self, col: usize, row: usize) -> Option<usize> {
        let i = row.checked_mul(self.cols)?.checked_add(col)?;
        (col < self.cols && row < self.rows && i < self.cells.len()).then_some(i)
    }

    /// The rows `cells` holds: `rows`, or fewer when the app changed `rows` or `cols` without
    /// the cells to match (`resize` keeps them matched).
    fn rows_held(&self) -> usize {
        self.cells.len().checked_div(self.cols).map_or(0, |n| self.rows.min(n))
    }

    /// The cell at (`col`, `row`), if it's on the grid.
    pub fn cell(&self, col: usize, row: usize) -> Option<&Cell> {
        self.index(col, row).map(|i| &self.cells[i])
    }

    /// The cell at (`col`, `row`) to change, if it's on the grid.
    pub fn cell_mut(&mut self, col: usize, row: usize) -> Option<&mut Cell> {
        self.index(col, row).map(|i| &mut self.cells[i])
    }

    /// Writes `text` from (`col`, `row`) on, in the default colours, a cell per character (two
    /// for a wide one), with combining marks joining the character before; stops at the row's
    /// end. Handy for tests, and for apps showing plain text. Returns the column after what was
    /// written (where the next text goes).
    pub fn write(&mut self, col: usize, row: usize, text: &str) -> usize {
        let mut c = col;
        for ch in text.chars() {
            if is_combining(ch) && c > 0 {
                // (The mark joins the character before, back over a wide one's spacer, written
                // now or before)
                let mut at = c - 1;
                if at > 0 && self.cell(at, row).is_some_and(|x| x.flags.contains(CellFlags::WIDE_SPACER)) {
                    at -= 1;
                }
                // (Marks past `MAX_MARK_BYTES` are dropped)
                if let Some(cell) = self.cell_mut(at, row)
                    && cell.extra.as_deref().map_or(0, str::len) + ch.len_utf8() <= MAX_MARK_BYTES {
                        let mut s = cell.extra.take().map(String::from).unwrap_or_default();
                        s.push(ch);
                        cell.extra = Some(s.into());
                    }
                continue;
            }
            let wide = is_wide(ch);
            if c >= self.cols || (wide && c + 1 >= self.cols) {
                break;
            }
            // (Writing over half of a wide character blanks its other half: 2026-12-03, half a
            // character was left)
            self.split_wide(c, row);
            if wide {
                self.split_wide(c + 1, row);
            }
            if let Some(cell) = self.cell_mut(c, row) {
                *cell = Cell { ch, flags: if wide { CellFlags::WIDE } else { CellFlags::NONE }, ..Default::default() };
            }
            c += 1;
            if wide {
                if let Some(cell) = self.cell_mut(c, row) {
                    *cell = Cell { flags: CellFlags::WIDE_SPACER, ..Default::default() };
                }
                c += 1;
            }
        }
        c
    }

    /// Blanks the other half of the wide character cell `col` of `row` is half of, if any.
    fn split_wide(&mut self, col: usize, row: usize) {
        let flags = self.cell(col, row).map_or(CellFlags::NONE, |c| c.flags);
        let other = if flags.contains(CellFlags::WIDE_SPACER) {
            col.checked_sub(1)
        } else if flags.contains(CellFlags::WIDE) {
            Some(col + 1)
        } else {
            None
        };
        if let Some(cell) = other.and_then(|o| self.cell_mut(o, row)) {
            *cell = Cell::default();
        }
    }

    /// The text of row `row` from column `from` to `to` (exclusive), wide characters once and
    /// with their marks, trailing spaces left off. Concealed text is included, as it is copied.
    pub fn row_text(&self, row: usize, from: usize, to: usize) -> String {
        self.row_text_as(row, from, to, false, true)
    }

    /// The row's text as `row_text`, with concealed cells (`HIDDEN`) as spaces when `shown`: a
    /// space for each cell they take, so the text after them stays in its column; trailing
    /// spaces left off when `trim` (not those of a row that wrapped, which are the line's).
    fn row_text_as(&self, row: usize, from: usize, to: usize, shown: bool, trim: bool) -> String {
        let mut s = String::new();
        // (Less the room a wide character moved on from left at a wrapped row's end)
        let end = if self.wide_pad(row) { self.cols - 1 } else { self.cols };
        for c in from.min(end)..to.min(end) {
            let Some(cell) = self.cell(c, row) else { break };
            if cell.flags.contains(CellFlags::WIDE_SPACER) {
                continue;
            }
            if shown && cell.flags.contains(CellFlags::HIDDEN) {
                s.push_str(if cell.flags.contains(CellFlags::WIDE) { "  " } else { " " });
                continue;
            }
            s.push(if cell.ch == '\0' { ' ' } else { cell.ch });
            if let Some(e) = &cell.extra {
                s.push_str(marks(e));
            }
        }
        if trim {
            s.truncate(s.trim_end_matches(' ').len());
        }
        s
    }

    /// Every line's text, joined with new lines (concealed text included; rows that wrapped
    /// joined as one line).
    pub fn text(&self) -> String {
        self.join_rows(0..self.rows_held(), |r| self.row_text_as(r, 0, self.cols, false, !self.is_wrapped(r)))
    }

    /// Every line's text as it is shown, joined with new lines: concealed text (a password a
    /// program echoes hidden, say) is spaces. What a screen reader is given.
    pub fn shown_text(&self) -> String {
        self.shown_rows(0..self.rows_held())
    }

    /// `shown_text` of rows `rows` only (those on the grid).
    fn shown_rows(&self, rows: std::ops::Range<usize>) -> String {
        self.join_rows(rows, |r| self.row_text_as(r, 0, self.cols, true, !self.is_wrapped(r)))
    }

    /// The text from cell `a` to cell `b` (both included, in either order), in reading order:
    /// the rest of the first row, the rows between, and the last row up to `b`, rows that
    /// wrapped joined with no new line.
    pub fn text_between(&self, a: GridPoint, b: GridPoint) -> String {
        let (a, b) = if (a.row, a.col) <= (b.row, b.col) { (a, b) } else { (b, a) };
        let last = b.row.min(self.rows_held().saturating_sub(1));
        self.join_rows(a.row..last.saturating_add(1), |row| {
            let from = if row == a.row { a.col } else { 0 };
            let to = if row == b.row { b.col.saturating_add(1) } else { self.cols };
            // A wide character's second half selects the whole character
            let to = if row == b.row && self.cell(b.col, row).is_some_and(|c| c.flags.contains(CellFlags::WIDE)) { to.saturating_add(1) } else { to };
            let from = if from > 0 && self.cell(from, row).is_some_and(|c| c.flags.contains(CellFlags::WIDE_SPACER)) { from - 1 } else { from };
            // (A row that wrapped, selected to its end, keeps its trailing spaces: the line's)
            self.row_text_as(row, from, to, false, row == b.row || !self.is_wrapped(row))
        })
    }

    /// The url of link `id` (from `Cell::link`), if there is one.
    pub fn link(&self, id: u32) -> Option<&str> {
        (id as usize).checked_sub(1).and_then(|i| self.links.get(i)).map(String::as_str)
    }
}

/// Whether a character joins the one before it in its cell (a combining mark, a joiner, a
/// variation selector or a skin tone).
fn is_combining(c: char) -> bool {
    crate::text::cluster_starts(&['a', c])[1] == 0
}

/// Whether a character takes two cells: East Asian wide and full-width characters, and emoji
/// shown as emoji. The app's emulator decides this for its own grid; this is for `write`.
pub fn is_wide(c: char) -> bool {
    let u = c as u32;
    matches!(u,
        0x1100..=0x115F | 0x231A..=0x231B | 0x2329..=0x232A | 0x23E9..=0x23EC | 0x23F0 | 0x23F3 | 0x25FD..=0x25FE
        | 0x2614..=0x2615 | 0x2648..=0x2653 | 0x267F | 0x2693 | 0x26A1 | 0x26AA..=0x26AB | 0x26BD..=0x26BE
        | 0x26C4..=0x26C5 | 0x26CE | 0x26D4 | 0x26EA | 0x26F2..=0x26F3 | 0x26F5 | 0x26FA | 0x26FD | 0x2705
        | 0x270A..=0x270B | 0x2728 | 0x274C | 0x274E | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27B0
        | 0x27BF | 0x2B1B..=0x2B1C | 0x2B50 | 0x2B55 | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF | 0xA000..=0xA4CF | 0xA960..=0xA97F | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
        | 0xFE10..=0xFE19 | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F004 | 0x1F0CF | 0x1F18E
        | 0x1F191..=0x1F19A | 0x1F200..=0x1F251 | 0x1F300..=0x1F64F | 0x1F680..=0x1F6FF | 0x1F7E0..=0x1F7EB
        | 0x1F900..=0x1F9FF | 0x1FA70..=0x1FAFF | 0x20000..=0x3FFFD)
}

/// A cell on the grid: its column and row.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct GridPoint {
    pub col: usize,
    pub row: usize,
}

/// A terminal's colours: its default text and background, the cursor, the selection, and links.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalTheme {
    pub bg: Color,
    pub fg: Color,
    pub cursor: Color,
    /// The character under a block cursor.
    pub cursor_text: Color,
    pub selection: Color,
    /// A link under the pointer is underlined in this colour.
    pub link: Color,
}

impl TerminalTheme {
    /// Light text on a near-black background, to go with `Theme::dark`.
    pub fn dark() -> TerminalTheme {
        TerminalTheme {
            bg: Color::rgb(0.07, 0.07, 0.085),
            fg: Color::rgb(0.86, 0.86, 0.89),
            cursor: Color::rgb(0.86, 0.86, 0.89),
            cursor_text: Color::rgb(0.07, 0.07, 0.085),
            selection: Color::rgba(0.30, 0.52, 0.90, 0.45),
            link: Color::rgb(0.45, 0.68, 1.0),
        }
    }
}

impl TerminalTheme {
    /// Dark text on a near-white background, to go with light themes.
    pub fn light() -> TerminalTheme {
        TerminalTheme {
            bg: Color::rgb(0.98, 0.98, 0.985),
            fg: Color::rgb(0.12, 0.12, 0.15),
            cursor: Color::rgb(0.12, 0.12, 0.15),
            cursor_text: Color::rgb(0.98, 0.98, 0.985),
            selection: Color::rgba(0.30, 0.52, 0.90, 0.30),
            link: Color::rgb(0.10, 0.35, 0.80),
        }
    }
}

impl Default for TerminalTheme {
    fn default() -> Self {
        TerminalTheme::dark()
    }
}

/// A cell's glyphs, and the frame they were last drawn in.
type KeptGlyphs = (Box<[PlacedGlyph]>, u64);

/// Glyphs kept per character and font, so a full screen is drawn without laying out text.
#[derive(Default)]
struct GlyphCache {
    /// The atlas generation and scale the glyphs were placed for, and the fonts' layout
    /// generation they were laid out in (a font added or system fonts turned on or off changes
    /// which face a character falls back to): any of them changing empties it.
    generation: u32,
    ppp: f32,
    layouts: u64,
    /// Counts frames drawn, each glyph kept with the last one it was drawn in.
    frame: u64,
    plain: HashMap<(char, usize, u32, Style), KeptGlyphs>,
    /// Characters with marks joined to them.
    joined: HashMap<(String, usize, u32, Style), KeptGlyphs>,
    /// Cells laid out (not found kept), counted for tests.
    #[cfg(test)]
    laid_out: usize,
}

impl GlyphCache {
    fn len(&self) -> usize {
        self.plain.len() + self.joined.len()
    }

    /// Past the limit, only the glyphs drawn this frame are kept.
    fn trim(&mut self) {
        if self.len() > GLYPH_CACHE_LIMIT {
            let frame = self.frame;
            self.plain.retain(|_, g| g.1 == frame);
            self.joined.retain(|_, g| g.1 == frame);
        }
    }
}

/// What a terminal keeps between frames, owned by the app (one per terminal): its fonts, the
/// selection, the cursor's blink, and the glyphs it has drawn.
pub struct TerminalViewState {
    /// What screen readers call it.
    pub label: String,
    /// A monospace font added to the context's fonts (`Fonts::add_font`), and its size (None:
    /// the theme's text size). Left the default, the theme's `code_font` (the bundled Noto Sans
    /// Mono with the `mono-font` feature). Cells are as wide as its `M`.
    pub font: FontId,
    pub font_size: Option<f32>,
    /// Faces for bold and italic text, when the app has them apart from its font. Without them,
    /// bold and italic text are drawn in the font's own bold and italic faces (a family's faces
    /// added with `Fonts::add_face`, as the bundled Noto Sans Mono's Regular and Bold are), or
    /// thickened and slanted from its regular face where it has none.
    pub bold_font: Option<FontId>,
    pub italic_font: Option<FontId>,
    pub bold_italic_font: Option<FontId>,
    /// The selection: where it started and where it reaches (both cells included).
    pub selection: Option<(GridPoint, GridPoint)>,
    selecting: Option<GridPoint>,
    blink_start: f64,
    had_focus: bool,
    /// The focus generation (`Memory::focus_gen`) as it was last drawn: moved on while it had
    /// focus, focus left it and came back meanwhile.
    focus_gen: u64,
    /// Wheel movement not yet a whole line.
    wheel_rest: f32,
    glyphs: GlyphCache,
    /// The IME's text being composed, drawn at the cursor.
    preedit: Option<String>,
}

impl Default for TerminalViewState {
    fn default() -> Self {
        TerminalViewState {
            label: "Terminal".into(),
            font: FontId::DEFAULT,
            font_size: None,
            bold_font: None,
            italic_font: None,
            bold_italic_font: None,
            selection: None,
            selecting: None,
            blink_start: 0.0,
            had_focus: false,
            focus_gen: 0,
            wheel_rest: 0.0,
            glyphs: GlyphCache::default(),
            preedit: None,
        }
    }
}

impl TerminalViewState {
    /// The selected text, if anything is selected.
    pub fn selected_text(&self, grid: &TerminalGrid) -> Option<String> {
        self.selection.map(|(a, b)| grid.text_between(a, b))
    }

    /// Moves the selection with the text when the grid's view scrolled `lines` (positive: back
    /// into the scrollback, the text moving down), as the app's emulator did. Call it with the
    /// lines it actually moved, which at the scrollback's ends is less than `scroll_lines`
    /// asked for, so the selection stays on the text it was on.
    ///
    /// A selection moved wholly off the grid is dropped; one partly off keeps the part still
    /// on it (from the first cell, or to the last), so copying never gives text it wasn't on.
    pub fn scrolled(&mut self, lines: i32, grid: &TerminalGrid) {
        let rows = i64::try_from(grid.rows).unwrap_or(i64::MAX);
        let row_of = |p: GridPoint| i64::try_from(p.row).unwrap_or(i64::MAX).saturating_add(lines as i64);
        // A cell moved by `lines`, cut to the grid: above it is its first cell, below its last
        let clip = |p: GridPoint| match row_of(p) {
            r if r < 0 => GridPoint { col: 0, row: 0 },
            r if r >= rows => GridPoint { col: grid.cols.saturating_sub(1), row: (rows - 1) as usize },
            r => GridPoint { col: p.col, row: r as usize },
        };
        if rows == 0 {
            (self.selection, self.selecting) = (None, None);
            return;
        }
        self.selection = self.selection.and_then(|(a, b)| {
            let (ra, rb) = (row_of(a), row_of(b));
            let gone = (ra < 0 && rb < 0) || (ra >= rows && rb >= rows);
            (!gone).then(|| (clip(a), clip(b)))
        });
        self.selecting = self.selecting.map(clip);
    }

    /// Whether cell (`col`, `row`) is selected.
    pub fn is_selected(&self, col: usize, row: usize) -> bool {
        let Some((a, b)) = self.selection else { return false };
        let (a, b) = if (a.row, a.col) <= (b.row, b.col) { (a, b) } else { (b, a) };
        (row, col) >= (a.row, a.col) && (row, col) <= (b.row, b.col)
    }
}

/// Input for the program in the terminal, as the user gave it while the terminal had focus.
/// The app turns it into bytes for its pty: text as it is, keys into their escape sequences
/// (arrows, Home, F keys, Ctrl with a letter...).
#[derive(Clone, Debug, PartialEq)]
pub enum TerminalInput {
    /// Typed text (a key that types a character comes as both its `Key` and this: send the text,
    /// and only keys that type nothing as sequences).
    Text(String),
    /// A key pressed, with the modifiers held.
    Key(Key, Modifiers),
    /// Text pasted from the clipboard (bracketed paste is the app's to add).
    Paste(String),
}

/// Whether the paste shortcut pressed with `modifiers` is a key for a terminal's program:
/// plain Ctrl+V (^V, quoted insert in a shell, visual block in vim), where Ctrl is the command
/// key (Linux and Windows). Ctrl+Shift+V there, and Command+V on macOS, paste.
fn paste_shortcut_is_key(modifiers: Modifiers) -> bool {
    modifiers.ctrl && !modifiers.shift
}

/// What happened to a terminal this frame.
#[derive(Clone, Debug, Default)]
pub struct TerminalResponse {
    pub response: Response,
    /// Keys, text and pastes for the program, in order.
    pub input: Vec<TerminalInput>,
    /// How many cells fit, columns and rows: resize the pty and grid when it isn't the grid's.
    pub size: (usize, usize),
    /// Lines the wheel scrolled: positive back into the scrollback (up), negative down. The
    /// selection stays where it is: when the emulator moves, `TerminalViewState::scrolled`
    /// moves it by as much.
    pub scroll_lines: i32,
    /// Text copied (Ctrl+Shift+C, or Ctrl+C with a selection), also put in `FrameOutput::copied_text`.
    pub copied: Option<String>,
    /// The link under the pointer (`Cell::link`), and one clicked with Ctrl held, to open.
    pub hovered_link: Option<u32>,
    pub clicked_link: Option<u32>,
}

/// The size `state`'s text is drawn at: its own, a sane one (the theme's when it isn't a size
/// at all, and at most `MAX_FONT_SIZE`).
fn font_size(state: &TerminalViewState, theme_size: f32) -> f32 {
    match state.font_size {
        Some(s) if s.is_finite() && s > 0.0 => s.min(MAX_FONT_SIZE),
        _ => theme_size,
    }
}

/// The size of a cell and the font's ascent offset, for `font` at `size`.
/// The font a terminal draws in: its own, or the theme's code font when it was left the default (2026-12-04: the
/// proportional default font was drawn in cells of its `M`, letters far apart).
fn font_of(state: &TerminalViewState, code: FontId) -> FontId {
    if state.font == FontId::DEFAULT { code } else { state.font }
}

fn cell_size(ui: &mut Ui, font: FontId, size: f32) -> Vec2 {
    let ppp = ui.ctx.pixels_per_point();
    let w = ui.ctx.fonts.measure("M", font, size).x;
    let h = ui.ctx.fonts.line_height(font, size);
    // Whole pixels, so columns and rows stay on the pixel grid however far along
    vec2(((w * ppp).round() / ppp).max(1.0 / ppp), ((h * ppp).round() / ppp).max(1.0 / ppp))
}

impl Ui<'_> {
    /// How many cells of `state`'s font fit in `size` points: columns and rows.
    pub fn terminal_cells_in(&mut self, state: &TerminalViewState, size: Vec2) -> (usize, usize) {
        let fs = font_size(state, self.ctx.theme.text_size);
        let cell = cell_size(self, font_of(state, self.ctx.theme.code_font), fs);
        cells_in(size, cell)
    }

    /// A terminal filling the rest of this UI's region, no taller than can be seen of it (see
    /// `terminal_at`).
    pub fn terminal(&mut self, grid: &TerminalGrid, state: &mut TerminalViewState) -> TerminalResponse {
        let h = self.fill_height().max(self.ctx.theme.row_height * 4.0);
        let rect = self.allocate(vec2(f32::INFINITY, h));
        let id = self.next_id();
        self.terminal_at(rect, id, grid, state)
    }

    /// A terminal drawn in `rect` (already allocated) with its own `id`: `grid`'s cells, the
    /// cursor, the selection and the link under the pointer. While it has focus it takes every
    /// key (Tab included, which completes in a shell), and reports them in `input` for the app
    /// to send on; Ctrl+Shift+C, or Ctrl+C with a selection, copies. Ctrl+Shift+V (Command+V on
    /// macOS) pastes, and plain Ctrl+V is the program's (`FrameOutput::paste_is_key` tells the
    /// host not to paste after it). Dragging selects cells, a double click a word, a triple
    /// click a line (its row, and the rows it wrapped across: `TerminalGrid::wrapped`). `size`
    /// says how many cells fit, for the app to resize the pty.
    pub fn terminal_at(&mut self, rect: Rect, id: crate::context::Id, grid: &TerminalGrid, state: &mut TerminalViewState) -> TerminalResponse {
        let fs = font_size(state, self.ctx.theme.text_size);
        let cell = cell_size(self, font_of(state, self.ctx.theme.code_font), fs);
        let mut out = TerminalResponse { size: cells_in(rect.size(), cell), ..Default::default() };
        let mut r = self.interact(rect, id, Sense::FOCUS);
        let now = self.ctx.input.time;
        let origin = rect.min;
        let to_cell = |p: Vec2| -> GridPoint {
            let c = ((p.x - origin.x) / cell.x).floor().max(0.0) as usize;
            let row = ((p.y - origin.y) / cell.y).floor().max(0.0) as usize;
            GridPoint { col: c.min(grid.cols.saturating_sub(1)), row: row.min(grid.rows.saturating_sub(1)) }
        };

        // A screen reader asking for focus or a click (a disabled terminal takes no focus)
        if self.take_access_request(id, |a| matches!(a, AccessAction::Click | AccessAction::ScrollIntoView)).is_some() && r.enabled {
            self.ctx.request_focus(id);
        }
        let focused = self.ctx.has_focus(id) && r.enabled;
        // Focus arriving (or leaving and coming back since it was drawn) starts the blink. (Or
        // after a clock gone back, which would leave the cursor on until a key)
        let came_back = state.focus_gen != self.ctx.memory.focus_generation();
        if (focused && (!state.had_focus || came_back)) || now < state.blink_start {
            state.blink_start = now;
        }

        // The pointer: selecting, and the link under it
        let pointer = self.ctx.input.pointer.filter(|_| self.pointer_over(rect));
        let modifiers = self.ctx.input.modifiers;
        if let Some(p) = pointer.filter(|_| grid.cols > 0 && grid.rows > 0) {
            let at = to_cell(p);
            let link = grid.cell(at.col, at.row).map(|c| c.link).unwrap_or(0);
            if link != 0 {
                out.hovered_link = Some(link);
                if modifiers.command {
                    self.set_cursor_icon(CursorIcon::PointingHand);
                }
            } else if r.hovered {
                self.set_cursor_icon(CursorIcon::Text);
            }
        }
        if r.pressed && grid.cols > 0 && grid.rows > 0
            && let Some(p) = self.ctx.input.pointer {
                let at = to_cell(p);
                state.selection = None;
                state.selecting = Some(at);
            }
        // Held, or let go (the press and the release can come in one frame, with no held frame
        // between): the cells from the press to the pointer, only once the pointer is past the
        // threshold from the press: a tremor across a cell's edge keeps a click, and a double
        // click, whole. Past it, it's not a click when it's let go, wherever that is, in
        // whichever frame it went past (`press_dragged`). Brought back to the cell it was
        // pressed in, it selects nothing, as a field's drag brought back does. Only the primary
        // button's drag selects: one cut off unseen (a modal dialog opened while it was held, or
        // the terminal not drawn as it was let go) is over, and a secondary drag after it
        // doesn't go on with it
        let dragged = self.press_dragged(&mut r);
        if r.primary_held() && !r.pressed && dragged
            && let (Some(anchor), Some(p)) = (state.selecting, self.ctx.input.pointer) {
                let head = to_cell(p);
                state.selection = (head != anchor).then_some((anchor, head));
            }
        if !r.primary_held() || r.drag_released {
            state.selecting = None;
        }
        if r.clicked && modifiers.command && state.selection.is_none() {
            out.clicked_link = out.hovered_link;
        }
        if r.double_clicked
            && let Some(p) = self.ctx.input.pointer {
                let at = to_cell(p);
                state.selection = word_cells(grid, at);
            }
        // A triple click: its line (its row, and the rows it wrapped onto and from)
        if r.triple_clicked && grid.cols > 0
            && let Some(p) = self.ctx.input.pointer {
                let (first, last) = grid.line_rows(to_cell(p).row);
                state.selection = Some((GridPoint { col: 0, row: first }, GridPoint { col: grid.cols - 1, row: last }));
            }

        // The wheel: scrollback lines for the app (left for what's around a disabled terminal)
        let dy = if r.enabled { self.take_wheel_y(rect) } else { 0.0 };
        if dy != 0.0 && dy.is_finite() {
            // (A rest that isn't a number starts again, or it would stay one)
            if !state.wheel_rest.is_finite() {
                state.wheel_rest = 0.0;
            }
            state.wheel_rest += dy / cell.y;
            let whole = state.wheel_rest.trunc();
            state.wheel_rest -= whole;
            // (The selection stays: the app moves it by what its emulator scrolled, `scrolled`)
            out.scroll_lines = whole as i32;
        }

        // Keys, text and pastes while focused: all of it is the program's, but copying (none
        // behind a dialog or out of sight)
        if focused && self.keys_reach(rect) {
            let events = self.take_events();
            let mut left = Vec::new();
            for e in events {
                match e {
                    // (A selection of nothing but blanks is none: copying it emptied the clipboard,
                    // 2026-12-03, and Ctrl+C then goes to the program)
                    InputEvent::Key(Key::C) if modifiers.command && (modifiers.shift || state.selected_text(grid).is_some_and(|t| !t.is_empty())) => {
                        if let Some(t) = state.selected_text(grid).filter(|t| !t.is_empty()) {
                            out.copied = Some(t);
                        }
                        if !modifiers.shift {
                            // (Ctrl+C copies once; the next one interrupts the program)
                            state.selection = None;
                        }
                    }
                    // As desktop terminals do: plain Ctrl+V is the program's key (^V), and the
                    // clipboard isn't pasted after it; Ctrl+Shift+V (Command+V on macOS) pastes,
                    // and the app's clipboard sends the paste
                    InputEvent::Key(Key::V) if is_paste_shortcut(Key::V, modifiers) => {
                        if paste_shortcut_is_key(modifiers) {
                            state.blink_start = now;
                            out.input.push(TerminalInput::Key(Key::V, modifiers));
                            self.ctx.output.paste_is_key = true;
                        }
                    }
                    InputEvent::Key(k) => {
                        state.blink_start = now;
                        out.input.push(TerminalInput::Key(k, modifiers));
                    }
                    InputEvent::Text(t) => {
                        if !t.is_empty() {
                            state.selection = None;
                            out.input.push(TerminalInput::Text(t));
                        }
                    }
                    InputEvent::Paste(t) => out.input.push(TerminalInput::Paste(t)),
                    InputEvent::Ime(Ime::Preedit { text, .. }) => state.preedit = (!text.is_empty()).then_some(text),
                    InputEvent::Ime(Ime::Commit(t)) => {
                        state.preedit = None;
                        if !t.is_empty() {
                            out.input.push(TerminalInput::Text(t));
                        }
                    }
                    InputEvent::Ime(Ime::Disabled) => state.preedit = None,
                    other => left.push(other),
                }
            }
            self.give_back_events(left);
            if let Some(t) = &out.copied {
                self.ctx.output.copied_text = Some(t.clone());
            }
        } else {
            state.preedit = None;
        }
        state.had_focus = focused;
        state.focus_gen = self.ctx.memory.focus_generation();

        let seen = self.draw_terminal(rect, cell, fs, grid, state, focused, out.hovered_link, now);

        // (What's shown: concealed text is read by no one, though a selection of it is copied;
        // only the rows that can be seen)
        let value = grid.shown_rows(seen);
        let node = self.access(&r, Role::Terminal, &state.label.clone());
        // (Asked to be seen, it takes focus, which scrolls any area it's in to it)
        node.scrolls_into_view = true;
        node.value = Some(value);
        out.response = Response { has_focus: focused, ..r };
        out
    }

    /// Draws the grid's cells that can be seen, and returns the rows drawn.
    #[allow(clippy::too_many_arguments)]
    fn draw_terminal(&mut self, rect: Rect, cell: Vec2, fs: f32, grid: &TerminalGrid, state: &mut TerminalViewState, focused: bool, hovered_link: Option<u32>, now: f64) -> std::ops::Range<usize> {
        let theme = self.ctx.theme.clone();
        let tt = &theme.terminal;
        let ppp = self.ctx.pixels_per_point();
        let generation = self.ctx.fonts.atlas().generation();
        // (Past its limit it keeps only what was drawn last frame, so it never holds more than
        // the limit and a screen's cells, and a screen of more is drawn without laying it out)
        let layouts = self.ctx.fonts.layout_generation();
        if state.glyphs.generation != generation || state.glyphs.ppp != ppp || state.glyphs.layouts != layouts {
            state.glyphs = GlyphCache { generation, ppp, layouts, ..Default::default() };
        }
        state.glyphs.trim();
        state.glyphs.frame += 1;
        let (layer, clip) = (self.layer, self.seen_clip().intersect(&rect));
        self.ctx.painter.rect(layer, clip, rect, tt.bg, 0.0);
        let origin = rect.min;
        let cols = grid.cols;
        let rows_shown = grid.rows_held().min(((rect.height() / cell.y).ceil() as usize).max(1));
        // Only the rows and columns in sight: a grid taller or wider than its rect, or a rect
        // partly scrolled out of view, costs only what's seen
        let (seen_rows, seen_cols) = seen_cells(clip, origin, cell, rows_shown, cols);
        let colors = |c: &Cell| -> (Color, Color) {
            let (mut fg, mut bg) = (c.fg.resolve(tt.fg), c.bg.resolve(tt.bg));
            if c.flags.contains(CellFlags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if c.flags.contains(CellFlags::DIM) {
                fg = fg.lerp(bg, 0.4);
            }
            (fg, bg)
        };
        let has_bg = |c: &Cell| c.flags.contains(CellFlags::INVERSE) || c.bg != TermColor::Default;
        let solid = |r: Rect, color: Color| Quad { rect: [r.min.x, r.min.y, r.max.x, r.max.y], color: color.0, kind: kind::SOLID, ..Default::default() };

        // Backgrounds: a rectangle per run of cells sharing a colour that isn't the default
        for row in seen_rows.clone() {
            let y = origin.y + row as f32 * cell.y;
            let line = &grid.cells[row * cols..(row + 1) * cols];
            let mut c = seen_cols.start;
            while c < seen_cols.end {
                if !has_bg(&line[c]) {
                    c += 1;
                    continue;
                }
                let bg = colors(&line[c]).1;
                let start = c;
                while c < seen_cols.end && has_bg(&line[c]) && colors(&line[c]).1 == bg {
                    c += 1;
                }
                let r = Rect::from_min_max(vec2(origin.x + start as f32 * cell.x, y), vec2(origin.x + c as f32 * cell.x, y + cell.y));
                self.ctx.painter.quad(layer, clip, TextureId::FONT, solid(r, bg));
            }
        }
        // The selection, a rectangle per row
        if let Some((a, b)) = state.selection.filter(|_| !seen_rows.is_empty()) {
            let (a, b) = if (a.row, a.col) <= (b.row, b.col) { (a, b) } else { (b, a) };
            for row in a.row.max(seen_rows.start)..=b.row.min(seen_rows.end.saturating_sub(1)) {
                let from = if row == a.row { a.col.min(cols) } else { 0 }.max(seen_cols.start);
                let to = if row == b.row { b.col.saturating_add(1).min(cols) } else { cols }.min(seen_cols.end);
                if from >= to {
                    continue;
                }
                let y = origin.y + row as f32 * cell.y;
                let r = Rect::from_min_max(vec2(origin.x + from as f32 * cell.x, y), vec2(origin.x + to as f32 * cell.x, y + cell.y));
                self.ctx.painter.quad(layer, clip, TextureId::FONT, solid(r, tt.selection));
            }
        }

        // Text, and the lines under and through it
        let cursor = grid.cursor;
        let blink_on = !cursor.blinking || theme.reduce_motion || !focused || ((now - state.blink_start) % 1.0) < 0.5;
        let cursor_drawn = cursor.shape != CursorShape::Hidden && cursor.col < cols && cursor.row < rows_shown && blink_on;
        let block_cursor = cursor_drawn && focused && cursor.shape == CursorShape::Block;
        let thin = (1.0 / ppp).max(1.0);
        for row in seen_rows.clone() {
            let y = origin.y + row as f32 * cell.y;
            let line = &grid.cells[row * cols..(row + 1) * cols];
            for (c, x_cell) in line.iter().enumerate().take(seen_cols.end).skip(seen_cols.start) {
                let f = x_cell.flags;
                let x = origin.x + c as f32 * cell.x;
                let linked = x_cell.link != 0 && Some(x_cell.link) == hovered_link;
                let lines = f.0 & (CellFlags::UNDERLINE.0 | CellFlags::DOUBLE_UNDERLINE.0 | CellFlags::CURLY_UNDERLINE.0 | CellFlags::STRIKETHROUGH.0) != 0;
                if f.contains(CellFlags::WIDE_SPACER) || (is_blank(x_cell) && !lines && !linked) {
                    continue;
                }
                let (mut fg, _) = colors(x_cell);
                if block_cursor && cursor.row == row && cursor.col == c {
                    fg = tt.cursor_text;
                }
                let width = if f.contains(CellFlags::WIDE) { 2.0 } else { 1.0 } * cell.x;
                self.draw_cell_text(x_cell, state, vec2(x, y), fs, fg, clip);
                let base = y + cell.y - thin * 2.0;
                if f.contains(CellFlags::UNDERLINE) || (linked && !f.contains(CellFlags::DOUBLE_UNDERLINE) && !f.contains(CellFlags::CURLY_UNDERLINE)) {
                    let color = if linked { tt.link } else { fg };
                    self.ctx.painter.quad(layer, clip, TextureId::FONT, solid(Rect::from_min_size(vec2(x, base), vec2(width, thin)), color));
                }
                if f.contains(CellFlags::DOUBLE_UNDERLINE) {
                    for dy in [-thin * 2.0, 0.0] {
                        self.ctx.painter.quad(layer, clip, TextureId::FONT, solid(Rect::from_min_size(vec2(x, base + dy), vec2(width, thin)), fg));
                    }
                }
                if f.contains(CellFlags::CURLY_UNDERLINE) {
                    wavy_line(&mut self.ctx.painter, layer, clip, (x, x + width), base, thin, fg);
                }
                if f.contains(CellFlags::STRIKETHROUGH) {
                    let mid = y + cell.y * 0.55;
                    self.ctx.painter.quad(layer, clip, TextureId::FONT, solid(Rect::from_min_size(vec2(x, mid), vec2(width, thin)), fg));
                }
            }
        }

        // The cursor: filled when focused (with its character drawn over it above), hollow when not
        let cursor_rect = (cursor.col < cols && cursor.row < rows_shown).then(|| {
            let wide = grid.cell(cursor.col, cursor.row).is_some_and(|c| c.flags.contains(CellFlags::WIDE));
            let w = if wide { cell.x * 2.0 } else { cell.x };
            let at = vec2(origin.x + cursor.col as f32 * cell.x, origin.y + cursor.row as f32 * cell.y);
            match cursor.shape {
                CursorShape::Bar => Rect::from_min_size(at, vec2(thin * 2.0, cell.y)),
                CursorShape::Underline => Rect::from_min_size(vec2(at.x, at.y + cell.y - thin * 2.0), vec2(w, thin * 2.0)),
                _ => Rect::from_min_size(at, vec2(w, cell.y)),
            }
        });
        // An input method stays on while focused, the cursor hidden or blinked off or not: it's
        // placed at the cursor's cell
        if focused && let Some(cr) = cursor_rect {
            self.ctx.output.ime = Some(ImeOutput { rect: cr });
        }
        if let Some(cr) = cursor_rect.filter(|_| cursor_drawn) {
            if !focused && cursor.shape == CursorShape::Block {
                self.ctx.painter.rect_stroke(layer, clip, cr, tt.cursor, 0.0, thin);
            } else if block_cursor {
                // Behind the character: the text drawn this frame is moved over it
                self.ctx.painter.rect(layer, clip, cr, tt.cursor, 0.0);
                if let Some(c) = grid.cell(cursor.col, cursor.row) {
                    self.draw_cell_text(c, state, cr.min, fs, tt.cursor_text, clip);
                }
            } else {
                self.ctx.painter.rect(layer, clip, cr, tt.cursor, 0.0);
            }
        }
        // What an input method is composing, over the cursor, underlined
        if let Some(p) = state.preedit.clone() {
            let at = vec2(origin.x + cursor.col as f32 * cell.x, origin.y + cursor.row as f32 * cell.y);
            let g = self.ctx.fonts.layout(&p, font_of(state, self.ctx.theme.code_font), fs, None);
            self.ctx.painter.rect(layer, clip, Rect::from_min_size(at, vec2(g.size.x, cell.y)), tt.bg, 0.0);
            self.ctx.painter.text(layer, clip, at, &g, tt.fg);
            self.ctx.painter.rect(layer, clip, Rect::from_min_size(vec2(at.x, at.y + cell.y - thin), vec2(g.size.x, thin)), tt.fg, 0.0);
        }
        // Frames for the blink only while a cursor that blinks can be seen: not a hidden one, one
        // off the grid or the rows shown, or one scrolled out of sight
        let cursor_seen = cursor.shape != CursorShape::Hidden && cursor_rect.is_some_and(|cr| clip.intersect(&cr).is_positive());
        if focused && cursor.blinking && !theme.reduce_motion && cursor_seen {
            self.ctx.output.needs_repaint = true;
        }
        if self.ctx.fonts.atlas().generation() != generation {
            // The atlas filled and started again while drawing: glyphs placed before it are stale
            state.glyphs = GlyphCache::default();
            self.ctx.output.needs_repaint = true;
        }
        seen_rows
    }

    /// A cell's character (and its marks) at `at` in `fg`, in its face, weight and slant;
    /// nothing for a blank or concealed cell. The text
    /// pass and the block cursor (drawing the character over itself) both draw cells with it.
    fn draw_cell_text(&mut self, c: &Cell, state: &mut TerminalViewState, at: Vec2, fs: f32, fg: Color, clip: Rect) {
        let f = c.flags;
        if is_blank(c) || f.contains(CellFlags::HIDDEN) || f.contains(CellFlags::WIDE_SPACER) {
            return;
        }
        let bold = f.contains(CellFlags::BOLD);
        let italic = f.contains(CellFlags::ITALIC);
        let face = match (bold, italic) {
            (true, true) => state.bold_italic_font.or(state.bold_font).or(state.italic_font),
            (true, false) => state.bold_font,
            (false, true) => state.italic_font,
            _ => None,
        }
        .unwrap_or_else(|| font_of(state, self.ctx.theme.code_font));
        // (In the weight and slant asked for: the face's own, or drawn heavier or slanted by the fonts, never twice a
        // pixel apart)
        let style = (if bold { 700 } else { 400 }, italic);
        let glyphs = cached_glyphs(&mut state.glyphs, &mut self.ctx.fonts, c, face, fs, style);
        // (A cell's text on a whole pixel row, as the painter places text, so a row's letters
        // all end on the same pixel: see `snap_to_pixels`. Across, cells stay where the grid puts
        // them)
        let at = vec2(at.x, crate::paint::snap_to_pixels(at, self.ctx.pixels_per_point()).y);
        for g in glyphs.iter() {
            let r = g.rect.translate(at);
            let q = Quad {
                rect: [r.min.x, r.min.y, r.max.x, r.max.y],
                uv: [g.atlas[0] as f32, g.atlas[1] as f32, g.atlas[2] as f32, g.atlas[3] as f32],
                color: if g.color { [1.0, 1.0, 1.0, fg.0[3]] } else { fg.0 },
                kind: if g.color { kind::COLOR_GLYPH } else { kind::GLYPH },
                ..Default::default()
            };
            self.ctx.painter.quad(self.layer, clip, TextureId::FONT, q);
        }
    }
}

/// A cell with nothing to draw in it: a space or nothing, with no marks.
fn is_blank(c: &Cell) -> bool {
    (c.ch == ' ' || c.ch == '\0') && c.extra.is_none()
}

/// How many whole cells fit in `size`: at least one, and at most `MAX_TERMINAL_CELLS` (a size
/// that isn't a number is one cell).
fn cells_in(size: Vec2, cell: Vec2) -> (usize, usize) {
    let fit = |n: f32| if n.is_nan() { 1 } else { (n.floor().max(1.0) as usize).min(MAX_TERMINAL_CELLS) };
    (fit(size.x / cell.x), fit(size.y / cell.y))
}

/// The rows (of the first `rows`) and columns (of `cols`) of cells `cell` big from `origin`
/// that are at least partly inside `clip`. A wide character starting a column to the left
/// reaches into view, so the column before the first in view is included.
fn seen_cells(clip: Rect, origin: Vec2, cell: Vec2, rows: usize, cols: usize) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
    if !(clip.max.x > clip.min.x && clip.max.y > clip.min.y) {
        return (0..0, 0..0);
    }
    // (Cells from `origin` to `at`, kept to 0..=n; f32 to usize saturates)
    let span = |lo: f32, hi: f32, o: f32, size: f32, n: usize| {
        let a = (((lo - o) / size).floor().max(0.0) as usize).min(n);
        let b = (((hi - o) / size).ceil().max(0.0) as usize).min(n);
        a..b.max(a)
    };
    let r = span(clip.min.y, clip.max.y, origin.y, cell.y, rows);
    let c = span(clip.min.x, clip.max.x, origin.x, cell.x, cols);
    (r, c.start.saturating_sub(1)..c.end)
}

/// A cell's weight (400 or 700) and whether it's italic.
type Style = (u16, bool);

/// `text` laid out in `font` at `size`, in `style`'s weight and slant.
fn layout_styled(fonts: &mut crate::text::Fonts, text: &str, font: FontId, size: f32, (weight, italic): Style) -> Box<[PlacedGlyph]> {
    let style = crate::text::SpanStyle { weight, italic, ..crate::text::SpanStyle::new(font, size) };
    fonts.layout_spans(&[(text, style)], None).glyphs.into()
}

/// A cell's glyphs, laid out once and kept (marked drawn this frame).
fn cached_glyphs(cache: &mut GlyphCache, fonts: &mut crate::text::Fonts, c: &Cell, font: FontId, size: f32, style: Style) -> Box<[PlacedGlyph]> {
    let (size_bits, frame) = (size.to_bits(), cache.frame);
    match &c.extra {
        None => {
            if let Some(g) = cache.plain.get_mut(&(c.ch, font.0, size_bits, style)) {
                g.1 = frame;
                return g.0.clone();
            }
            #[cfg(test)]
            {
                cache.laid_out += 1;
            }
            let g = layout_styled(fonts, c.ch.encode_utf8(&mut [0; 4]), font, size, style);
            cache.plain.insert((c.ch, font.0, size_bits, style), (g.clone(), frame));
            g
        }
        Some(extra) => {
            let extra = marks(extra);
            let mut s = String::with_capacity(4 + extra.len());
            s.push(c.ch);
            s.push_str(extra);
            let key = (s, font.0, size_bits, style);
            if let Some(g) = cache.joined.get_mut(&key) {
                g.1 = frame;
                return g.0.clone();
            }
            #[cfg(test)]
            {
                cache.laid_out += 1;
            }
            let g = layout_styled(fonts, &key.0, font, size, style);
            cache.joined.insert(key, (g.clone(), frame));
            g
        }
    }
}

/// A wavy line from `x0` to `x1` along `y` (a curly underline, a squiggle): a zigzag of short
/// slanted strokes. Only the part inside `clip` is drawn, keeping the zigzag where it would be
/// were it all drawn.
pub(crate) fn wavy_line(p: &mut crate::paint::Painter, layer: crate::paint::LayerId, clip: Rect, (x0, x1): (f32, f32), y: f32, thick: f32, color: Color) {
    let step = (thick * 2.0).max(2.0);
    let amp = step * 0.5;
    let x1 = x1.min(clip.max.x + step);
    // Start at the last whole step before the clip, so the strokes line up as they scroll
    let skip = ((clip.min.x - step - x0) / step).floor().max(0.0);
    let mut x = if skip > 0.0 { x0 + skip * step } else { x0 };
    let mut up = skip % 2.0 == 0.0;
    while x < x1 {
        let nx = (x + step).min(x1);
        // Far from zero a step can be too small to move x on
        if nx <= x {
            break;
        }
        let (ya, yb) = if up { (y + amp, y - amp) } else { (y - amp, y + amp) };
        // A slanted stroke as a four-cornered shape, `thick` tall
        p.corners(layer, clip, [vec2(x, ya - thick * 0.5), vec2(nx, yb - thick * 0.5), vec2(nx, yb + thick * 0.5), vec2(x, ya + thick * 0.5)], color);
        x = nx;
        up = !up;
    }
}

/// The cells of the word at `at` (letters, digits and the characters paths and urls use), or
/// None on a blank.
fn word_cells(grid: &TerminalGrid, at: GridPoint) -> Option<(GridPoint, GridPoint)> {
    let is_word = |c: &Cell| c.ch.is_alphanumeric() || "_-./~:@%+".contains(c.ch);
    let row = at.row;
    // (A wide character's second half is the character)
    let col = if at.col > 0 && grid.cell(at.col, row).is_some_and(|c| c.flags.contains(CellFlags::WIDE_SPACER)) { at.col - 1 } else { at.col };
    let at = GridPoint { col, row };
    if !grid.cell(at.col, row).is_some_and(|c| is_word(c) && c.ch != ' ') {
        return None;
    }
    // The cell before and after `p`, going on across a row that wrapped (past the room a wide
    // character moved on from left at its end)
    let before = |p: GridPoint| {
        if p.col > 0 {
            Some(GridPoint { col: p.col - 1, row: p.row })
        } else {
            (p.row > 0 && grid.is_wrapped(p.row - 1)).then(|| {
                let pad = usize::from(grid.wide_pad(p.row - 1));
                GridPoint { col: grid.cols.saturating_sub(1 + pad), row: p.row - 1 }
            })
        }
    };
    let after = |p: GridPoint| {
        let end = if grid.wide_pad(p.row) { grid.cols - 1 } else { grid.cols };
        if p.col + 1 < end {
            Some(GridPoint { col: p.col + 1, row: p.row })
        } else {
            grid.is_wrapped(p.row).then(|| GridPoint { col: 0, row: p.row + 1 })
        }
    };
    // (A wide character's second half is a word's when the character is)
    let word = |p: GridPoint| {
        grid.cell(p.col, p.row).is_some_and(|c| {
            if c.flags.contains(CellFlags::WIDE_SPACER) {
                p.col > 0 && grid.cell(p.col - 1, p.row).is_some_and(|w| w.flags.contains(CellFlags::WIDE) && is_word(w))
            } else {
                is_word(c)
            }
        })
    };
    let (mut a, mut b) = (at, at);
    while let Some(p) = before(a).filter(|&p| word(p)) {
        a = p;
    }
    while let Some(p) = after(b).filter(|&p| word(p)) {
        b = p;
    }
    Some((a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The font the theme draws code in (the bundled monospaced font with `mono-font`), as the widget draws in it.
    fn code_font() -> FontId {
        crate::theme::Theme::default().code_font
    }

    /// A terminal left on the default font draws in the theme's code font, as if given it (2026-12-04: the
    /// proportional default font was drawn in cells of its `M`, letters far apart); one given a font keeps it.
    #[test]
    fn a_terminal_left_on_the_default_font_uses_the_themes_code_font() {
        let mut fonts = crate::text::Fonts::default();
        let mono = fonts.add_font(include_bytes!("../../tests/fonts/NotoSansCJK-test.otf")).unwrap();
        let left = TerminalViewState::default();
        assert_eq!(font_of(&left, mono), mono);
        let given = TerminalViewState { font: mono, ..TerminalViewState::default() };
        assert_eq!(font_of(&given, FontId::DEFAULT), mono);
    }
    use crate::harness::Harness;

    struct App {
        grid: TerminalGrid,
        view: TerminalViewState,
        got: Vec<TerminalInput>,
        size: (usize, usize),
        scrolled: i32,
    }

    fn app(grid: TerminalGrid) -> App {
        App { grid, view: TerminalViewState::default(), got: Vec::new(), size: (0, 0), scrolled: 0 }
    }

    fn harness<'a>(grid: TerminalGrid) -> Harness<'a, App> {
        Harness::new_state(
            |ui, a: &mut App| {
                let r = ui.terminal(&a.grid, &mut a.view);
                a.got.extend(r.input);
                a.size = r.size;
                a.scrolled += r.scroll_lines;
            },
            app(grid),
        )
    }

    #[test]
    fn the_grids_text_is_its_access_value() {
        let mut g = TerminalGrid::new(10, 3);
        g.write(0, 0, "$ ls");
        g.write(0, 1, "a.txt  b");
        let h = harness(g);
        let n = h.get(Role::Terminal, "Terminal");
        assert_eq!(n.value.as_deref(), Some("$ ls\na.txt  b\n"));
        assert!(n.focusable);
    }

    #[test]
    fn concealed_text_is_spaces_in_the_access_value_and_still_copied() {
        let mut g = TerminalGrid::new(16, 1);
        g.write(0, 0, "pw: s漢t ok");
        for cell in &mut g.cells[4..8] {
            cell.flags |= CellFlags::HIDDEN;
        }
        let mut h = harness(g);
        let n = h.get(Role::Terminal, "Terminal");
        assert_eq!(n.value.as_deref(), Some("pw:      ok"), "a space for each cell, the rest in its column");
        assert!(!n.value.unwrap().contains('s'));
        // A selection the user makes of it copies what's there, as other terminals do
        h.state_mut().view.selection = Some((GridPoint { col: 0, row: 0 }, GridPoint { col: 10, row: 0 }));
        assert_eq!(h.state().view.selected_text(&h.state().grid).as_deref(), Some("pw: s漢t ok"));
    }

    #[test]
    fn wide_characters_and_marks_take_their_cells() {
        let mut g = TerminalGrid::new(8, 1);
        g.write(0, 0, "a漢e\u{301}🙂z");
        assert_eq!(g.cells[1].ch, '漢');
        assert!(g.cells[1].flags.contains(CellFlags::WIDE) && g.cells[2].flags.contains(CellFlags::WIDE_SPACER));
        assert_eq!((g.cells[3].ch, g.cells[3].extra.as_deref()), ('e', Some("\u{301}")));
        assert!(g.cells[4].flags.contains(CellFlags::WIDE));
        assert_eq!(g.cells[6].ch, 'z');
        assert_eq!(g.row_text(0, 0, 8), "a漢e\u{301}🙂z");
        // Written over half of a wide character, its other half goes blank (2026-12-03: half was
        // left)
        let mut g = TerminalGrid::new(8, 1);
        g.write(0, 0, "漢字");
        g.write(1, 0, "x");
        assert_eq!(g.row_text(0, 0, 8), " x字");
        assert!(!g.cells[0].flags.contains(CellFlags::WIDE));
        g.write(2, 0, "y");
        assert!(!g.cells[3].flags.contains(CellFlags::WIDE_SPACER));
        assert_eq!(g.row_text(0, 0, 8), " xy");
        g.write(0, 0, "漢字");
        g.write(1, 0, "文");
        assert_eq!(g.row_text(0, 0, 8), " 文");
        assert!(g.cells[3].flags == CellFlags::NONE, "the second's spacer went with it");
        // A wide character that would cross the row's end isn't written
        let mut g = TerminalGrid::new(3, 1);
        g.write(0, 0, "ab漢");
        assert_eq!(g.row_text(0, 0, 3), "ab");
    }

    #[test]
    fn a_selection_copies_its_text_across_rows_with_wide_characters_once() {
        let mut g = TerminalGrid::new(6, 3);
        g.write(0, 0, "one");
        g.write(0, 1, "漢字ab");
        g.write(0, 2, "three");
        let text = g.text_between(GridPoint { col: 1, row: 0 }, GridPoint { col: 2, row: 2 });
        assert_eq!(text, "ne\n漢字ab\nthr");
        // Backwards, and starting on a wide character's second half
        let text = g.text_between(GridPoint { col: 3, row: 1 }, GridPoint { col: 1, row: 1 });
        assert_eq!(text, "漢字");

        // Dragging across the cells selects them; Ctrl+Shift+C copies
        let mut h = harness(g);
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let fs = h.ctx().theme.text_size;
        let cell = {
            let fonts = &mut h.ctx().fonts;
            vec2(fonts.measure("M", code_font(), fs).x, fonts.line_height(code_font(), fs))
        };
        let at = |col: f32, row: f32| rect.min + vec2((col + 0.5) * cell.x, (row + 0.5) * cell.y);
        h.drag_at(at(1.0, 0.0), at(2.0, 2.0), 4);
        h.shortcut(Modifiers::COMMAND_SHIFT, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("ne\n漢字ab\nthr"));
        // Ctrl+C with a selection copies, and the next one goes to the program
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied().as_deref(), Some("ne\n漢字ab\nthr"));
        assert!(h.state().got.is_empty(), "{:?}", h.state().got);
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied(), None);
        assert_eq!(h.state().got, vec![TerminalInput::Key(Key::C, Modifiers::COMMAND)]);
        // A selection of only blanks copies nothing, and Ctrl+C goes to the program (2026-12-03:
        // it emptied the clipboard)
        h.state_mut().got.clear();
        // (Past "one", where the row is blank)
        h.state_mut().view.selection = Some((GridPoint { col: 4, row: 0 }, GridPoint { col: 5, row: 0 }));
        h.shortcut(Modifiers::COMMAND, Key::C);
        assert_eq!(h.take_copied(), None);
        assert_eq!(h.state().got, vec![TerminalInput::Key(Key::C, Modifiers::COMMAND)]);
    }

    #[test]
    fn keys_text_and_pastes_typed_while_focused_go_to_the_program() {
        let mut h = harness(TerminalGrid::new(20, 4));
        h.type_text("x");
        assert!(h.state().got.is_empty(), "not focused yet");
        h.click(Role::Terminal, "Terminal");
        h.type_text("ls");
        h.press(Key::Tab).press(Key::Up).press(Key::Enter);
        h.paste("echo hi");
        let got = &h.state().got;
        assert_eq!(got, &vec![
            TerminalInput::Key(Key::L, Modifiers::NONE),
            TerminalInput::Text("l".into()),
            TerminalInput::Key(Key::S, Modifiers::NONE),
            TerminalInput::Text("s".into()),
            TerminalInput::Key(Key::Tab, Modifiers::NONE),
            TerminalInput::Key(Key::Up, Modifiers::NONE),
            TerminalInput::Key(Key::Enter, Modifiers::NONE),
            TerminalInput::Paste("echo hi".into()),
        ]);
        assert_eq!(h.focused().map(|n| n.role), Some(Role::Terminal), "Tab stays in the terminal");
    }

    /// As desktop terminals do: plain Ctrl+V (Linux, Windows) is the program's ^V and the
    /// clipboard isn't pasted after it; Ctrl+Shift+V there, and Command+V (and with Shift) on
    /// macOS, paste and aren't the program's. (Plain Ctrl+V went to the program and pasted too:
    /// vim took the paste as commands after starting a visual block.)
    #[test]
    fn plain_ctrl_v_is_the_programs_key_and_the_paste_shortcuts_paste() {
        let ctrl = Modifiers { ctrl: true, ..Modifiers::COMMAND };
        let ctrl_shift = Modifiers { ctrl: true, ..Modifiers::COMMAND_SHIFT };
        let mac_ctrl = Modifiers { ctrl: true, ..Modifiers::NONE };
        let mut h = harness(TerminalGrid::new(20, 4));
        h.click(Role::Terminal, "Terminal");
        // V pressed with `m`: whether that frame says the clipboard isn't pasted after it, and
        // what the program got
        let v = |h: &mut Harness<App>, m: Modifiers| {
            h.state_mut().got.clear();
            let key = h.run(crate::input::UiInput { events: vec![InputEvent::Key(Key::V)], modifiers: m, ..Default::default() }).paste_is_key;
            (key, std::mem::take(&mut h.state_mut().got))
        };
        assert_eq!(v(&mut h, ctrl), (true, vec![TerminalInput::Key(Key::V, ctrl)]), "^V for the program, and no paste after it");
        assert!(!h.step().paste_is_key, "only that frame's");
        for (m, what) in [(ctrl_shift, "Ctrl+Shift+V"), (Modifiers::COMMAND, "Command+V"), (Modifiers::COMMAND_SHIFT, "Command+Shift+V")] {
            assert_eq!(v(&mut h, m), (false, vec![]), "{what} pastes, and isn't the program's");
        }
        // Ctrl+V on macOS isn't the paste shortcut: the program's, as any key
        assert_eq!(v(&mut h, mac_ctrl), (false, vec![TerminalInput::Key(Key::V, mac_ctrl)]));
        // Not focused, the terminal leaves the shortcut to paste where focus is
        h.press(Key::Escape);
        h.click_at(vec2(-10.0, -10.0));
        assert_eq!(v(&mut h, ctrl), (false, vec![]), "not focused");
    }

    #[test]
    fn the_size_in_cells_comes_from_the_rect_and_the_wheel_scrolls_lines() {
        let mut h = harness(TerminalGrid::new(20, 4));
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let fs = h.ctx().theme.text_size;
        let (cw, ch) = {
            let fonts = &mut h.ctx().fonts;
            (fonts.measure("M", code_font(), fs).x.round(), fonts.line_height(code_font(), fs).round())
        };
        let want = ((rect.width() / cw).floor() as usize, (rect.height() / ch).floor() as usize);
        assert_eq!(h.state().size, want);
        h.set_size(vec2(400.0, 300.0));
        let rect = h.get(Role::Terminal, "Terminal").rect;
        assert_eq!(h.state().size, ((rect.width() / cw).floor() as usize, (rect.height() / ch).floor() as usize));
        h.scroll_at(rect.center(), vec2(0.0, ch * 3.0));
        assert_eq!(h.state().scrolled, 3, "up into the scrollback");
        h.scroll_at(rect.center(), vec2(0.0, -ch * 5.0));
        assert_eq!(h.state().scrolled, -2);
    }

    #[test]
    fn a_full_screen_of_plain_text_draws_a_quad_per_character_and_no_backgrounds() {
        let (cols, rows) = (200, 60);
        let mut g = TerminalGrid::new(cols, rows);
        let line: String = "abcdefghij".repeat(20);
        for r in 0..rows {
            g.write(0, r, &line);
        }
        let mut h = Harness::new_state(
            |ui, a: &mut App| {
                let rect = Rect::from_min_size(vec2(0.0, 0.0), vec2(4000.0, 2000.0));
                let id = ui.make_id("term");
                ui.terminal_at(rect, id, &a.grid, &mut a.view);
            },
            app(g),
        );
        h.set_size(vec2(4000.0, 2000.0));
        let quads = h.output().quads.len();
        let cells = cols * rows;
        // A glyph a character, the background, the cursor and the window's own
        assert!(quads <= cells + 8, "{quads} quads for {cells} cells");
        assert!(quads >= cells, "every character is drawn: {quads}");
        // Coloured backgrounds come as one rectangle a run
        for r in 0..rows {
            for c in 0..cols {
                h.state_mut().grid.cells[r * cols + c].bg = TermColor::Rgb(0, 0, 200);
            }
        }
        h.step();
        let quads = h.output().quads.len();
        assert!(quads <= cells + rows + 8, "{quads} quads with a run of background a row");
    }

    #[test]
    fn the_link_under_the_pointer_is_reported_and_ctrl_click_opens_it() {
        let mut g = TerminalGrid::new(20, 2);
        g.write(0, 0, "see example.com");
        g.links.push("https://example.com".into());
        for cell in &mut g.cells[4..15] {
            cell.link = 1;
        }
        let mut h = Harness::new_state(
            |ui, s: &mut (TerminalGrid, TerminalViewState, Option<u32>, Option<u32>)| {
                let r = ui.terminal(&s.0, &mut s.1);
                s.2 = r.hovered_link;
                if r.clicked_link.is_some() {
                    s.3 = r.clicked_link;
                }
            },
            (g, TerminalViewState::default(), None, None),
        );
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let fs = h.ctx().theme.text_size;
        let (cw, ch) = {
            let fonts = &mut h.ctx().fonts;
            (fonts.measure("M", code_font(), fs).x.round(), fonts.line_height(code_font(), fs).round())
        };
        let on_link = rect.min + vec2(cw * 6.5, ch * 0.5);
        h.hover_at(on_link);
        assert_eq!(h.state().2, Some(1));
        assert_eq!(h.state().0.link(1), Some("https://example.com"));
        h.hover_at(rect.min + vec2(cw * 1.5, ch * 0.5));
        assert_eq!(h.state().2, None);
        h.click_at(on_link);
        assert_eq!(h.state().3, None, "a plain click doesn't open it");
        h.hold(Modifiers::COMMAND).click_at(on_link);
        assert_eq!(h.state().3, Some(1));
    }

    #[test]
    fn a_double_click_selects_a_word() {
        let mut g = TerminalGrid::new(30, 1);
        g.write(0, 0, "cat ./src/main.rs now");
        let mut h = harness(g);
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let fs = h.ctx().theme.text_size;
        let (cw, ch) = {
            let fonts = &mut h.ctx().fonts;
            (fonts.measure("M", code_font(), fs).x.round(), fonts.line_height(code_font(), fs).round())
        };
        let p = rect.min + vec2(cw * 7.5, ch * 0.5);
        h.click_at(p).click_at(p);
        let s = h.state();
        assert_eq!(s.view.selected_text(&s.grid).as_deref(), Some("./src/main.rs"));
    }

    #[test]
    fn write_says_the_column_after_wide_characters_and_marks() {
        let mut g = TerminalGrid::new(10, 1);
        assert_eq!(g.write(0, 0, "a漢e\u{301}"), 4);
        assert_eq!(g.write(4, 0, "\u{301}z"), 5, "a mark joins the cell before");
        assert_eq!(g.row_text(0, 0, 10), "a漢e\u{301}\u{301}z");
        assert_eq!(g.write(9, 0, "漢"), 9, "nothing written past the end");
    }

    #[test]
    fn the_selection_stays_on_its_text_until_the_emulator_scrolls() {
        let mut g = TerminalGrid::new(20, 4);
        for (i, t) in ["one", "two", "three", "four"].iter().enumerate() {
            g.write(0, i, t);
        }
        let mut h = harness(g);
        h.state_mut().view.selection = Some((GridPoint { col: 0, row: 1 }, GridPoint { col: 2, row: 1 }));
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let fs = h.ctx().theme.text_size;
        let ch = h.ctx().fonts.line_height(code_font(), fs);
        // At the scrollback's top: the wheel asks, but nothing moves
        h.scroll_at(rect.center(), vec2(0.0, ch * 2.0));
        assert_eq!(h.state().scrolled, 2);
        let a = h.state_mut();
        assert_eq!(a.view.selected_text(&a.grid).as_deref(), Some("two"));
        // The emulator moved a line: the selection moves with its text
        let mut g = a.grid.clone();
        for (i, t) in ["zero", "one", "two", "three"].iter().enumerate() {
            g.write(0, i, &format!("{t:<5}"));
        }
        a.view.scrolled(1, &g);
        a.grid = g;
        assert_eq!(a.view.selected_text(&a.grid).as_deref(), Some("two"));
    }

    #[test]
    fn a_selection_scrolled_off_the_grid_never_copies_other_text() {
        let lines = |first: usize| -> TerminalGrid {
            let mut g = TerminalGrid::new(10, 3);
            for r in 0..3 {
                g.write(0, r, &format!("line{}", first + r));
            }
            g
        };
        // "line0" to "line1" selected; the view moves down three lines: both are gone
        let mut v = TerminalViewState { selection: Some((GridPoint { col: 0, row: 0 }, GridPoint { col: 4, row: 1 })), ..Default::default() };
        v.scrolled(-3, &lines(3));
        assert_eq!(v.selected_text(&lines(3)), None, "wholly off the top");
        let mut v = TerminalViewState { selection: Some((GridPoint { col: 4, row: 2 }, GridPoint { col: 2, row: 1 })), ..Default::default() };
        v.scrolled(5, &lines(0));
        assert_eq!(v.selected_text(&lines(0)), None, "wholly off the bottom, either way round");
        // Partly off: the part left on the grid, from its first cell or to its last
        let mut v = TerminalViewState { selection: Some((GridPoint { col: 2, row: 0 }, GridPoint { col: 4, row: 1 })), ..Default::default() };
        v.scrolled(-1, &lines(1));
        assert_eq!(v.selected_text(&lines(1)).as_deref(), Some("line1"));
        let mut v = TerminalViewState { selection: Some((GridPoint { col: 2, row: 1 }, GridPoint { col: 1, row: 2 })), ..Default::default() };
        v.scrolled(1, &lines(0));
        assert_eq!(v.selected_text(&lines(0)).as_deref(), Some("ne2"), "to the grid's end");
    }

    #[test]
    fn an_input_method_stays_on_while_the_cursor_is_hidden_or_blinks_off() {
        let mut g = TerminalGrid::new(20, 4);
        g.cursor = TerminalCursor { col: 3, row: 1, shape: CursorShape::Block, blinking: true };
        let mut h = harness(g);
        h.step();
        assert!(h.output().ime.is_none(), "not until focused");
        h.click(Role::Terminal, "Terminal");
        for frame in 0..90 {
            assert!(h.step().ime.is_some(), "frame {frame}: on through the blink");
        }
        h.state_mut().grid.cursor.shape = CursorShape::Hidden;
        assert!(h.step().ime.is_some(), "and with the cursor hidden");
        h.state_mut().grid.cursor.row = 40;
        assert!(h.step().ime.is_none(), "but not for a cursor off the grid");
    }

    /// Focused; a click on a field drawn after it, then a screen reader focusing it again,
    /// before it was drawn without focus (2026-12-03): focus arriving didn't start the
    /// cursor's blink afresh.
    #[test]
    fn focus_leaving_and_coming_back_between_draws_starts_the_blink() {
        use crate::access::{AccessAction, AccessRequest};
        use crate::input::{ButtonState, UiInput};
        let mut h = Harness::new_state(
            |ui, s: &mut (App, String)| {
                let rect = ui.allocate(vec2(300.0, 100.0));
                let id = ui.make_id("term");
                ui.terminal_at(rect, id, &s.0.grid, &mut s.0.view);
                ui.text_edit(&mut s.1, "B");
            },
            (app(TerminalGrid::new(20, 4)), String::new()),
        );
        let term = h.get(Role::Terminal, "Terminal").id;
        h.click(Role::Terminal, "Terminal");
        h.steps(3);
        let b = h.get(Role::TextInput, "B").rect.center();
        h.run(UiInput { pointer: Some(b), primary: ButtonState { down: false, pressed: true, released: true }, ..Default::default() });
        h.run(UiInput { events: vec![InputEvent::Access(AccessRequest { target: term, action: AccessAction::Focus })], ..Default::default() });
        assert_eq!(h.focused().map(|n| n.id), Some(term));
        let now = h.ctx().input().time;
        assert_eq!(h.state().0.view.blink_start, now, "the blink starts as focus arrives");
    }

    /// A focused terminal asks for frames for its cursor's blink only while a blinking cursor
    /// can be seen: hidden (a program's `\e[?25l` after `\e[1 q`), off the rows shown, or
    /// scrolled out of sight, it asked for a frame every frame.
    #[test]
    fn a_blink_asks_for_frames_only_while_the_cursor_can_be_seen() {
        let blinking = |col, row, shape| TerminalCursor { col, row, shape, blinking: true };
        let cases = [
            ("a block on the grid", blinking(3, 1, CursorShape::Block), true),
            ("a bar on the grid", blinking(3, 1, CursorShape::Bar), true),
            ("hidden", blinking(3, 1, CursorShape::Hidden), false),
            ("below the rows shown", blinking(0, 100, CursorShape::Block), false),
            ("past the columns", blinking(30, 1, CursorShape::Block), false),
            ("not blinking", TerminalCursor { col: 3, row: 1, shape: CursorShape::Block, blinking: false }, false),
        ];
        let mut h = harness(TerminalGrid::new(20, 4));
        h.click(Role::Terminal, "Terminal");
        h.hover_at(vec2(-50.0, -50.0));
        for (name, cursor, asks) in cases {
            h.state_mut().grid.cursor = cursor;
            for frame in 0..5 {
                assert_eq!(h.step().needs_repaint, asks, "{name}, frame {frame}");
            }
        }
        // Scrolled out of sight in a scroll area, a cursor on the grid isn't seen either
        let mut g = TerminalGrid::new(20, 4);
        g.cursor = blinking(0, 0, CursorShape::Block);
        let mut h = Harness::new_state(
            |ui, a: &mut App| {
                ui.scroll_area("page", 200.0, |ui| {
                    let rect = ui.allocate(vec2(300.0, 150.0));
                    let id = ui.make_id("term");
                    ui.terminal_at(rect, id, &a.grid, &mut a.view);
                    ui.allocate(vec2(10.0, 2000.0));
                });
            },
            app(g),
        );
        h.click(Role::Terminal, "Terminal");
        h.hover_at(vec2(-50.0, -50.0));
        assert!(h.step().needs_repaint, "in sight");
        let view = h.get(Role::ScrollView, "").rect;
        // (The wheel over the area's scrollbar, not the terminal)
        h.scroll_at(vec2(view.max.x - 2.0, view.center().y), vec2(0.0, -1500.0));
        h.hover_at(vec2(-50.0, -50.0));
        assert!(h.focused().is_some_and(|n| n.role == Role::Terminal));
        assert!(h.get(Role::Terminal, "Terminal").rect.max.y < view.min.y, "scrolled past it");
        for frame in 0..5 {
            assert!(!h.step().needs_repaint, "scrolled out of sight, frame {frame}");
        }
    }

    /// A font added after a character was drawn is used for it from the next frame (the glyphs
    /// kept went only by the atlas and the scale, so it kept the missing-glyph box).
    #[test]
    fn a_font_added_later_draws_characters_it_has() {
        let mut g = TerminalGrid::new(20, 4);
        g.write(0, 0, "漢");
        let mut h = harness(g);
        h.ctx().fonts.set_system_fonts(false);
        h.steps(2);
        // The glyphs drawn for 漢, against what laying it out now gives
        let drawn_vs_now = |h: &mut Harness<App>| {
            let (key, kept) = h.state().view.glyphs.plain.iter().find(|(k, _)| k.0 == '漢').map(|(k, g)| (*k, g.0.clone())).expect("drawn");
            let now: Box<[PlacedGlyph]> = h.ctx().fonts.layout("漢", FontId(key.1), f32::from_bits(key.2), None).glyphs.into();
            (kept, now)
        };
        let (kept, now) = drawn_vs_now(&mut h);
        assert_eq!(kept, now);
        h.ctx().fonts.add_font(include_bytes!("../../tests/fonts/NotoSansCJK-test.otf")).unwrap();
        h.steps(3);
        let (kept, now) = drawn_vs_now(&mut h);
        assert_eq!(kept, now, "drawn from the font added");
    }

    #[test]
    fn the_wheel_behind_a_dialog_doesnt_scroll_the_terminal() {
        let mut h = Harness::new_state(
            |ui, a: &mut App| {
                let r = ui.terminal(&a.grid, &mut a.view);
                a.scrolled += r.scroll_lines;
                let mut open = true;
                ui.dialog(&mut open, "Pick", |ui| ui.label("Sure?"));
            },
            app(TerminalGrid::new(20, 4)),
        );
        h.step();
        let rect = h.get(Role::Terminal, "Terminal").rect;
        h.scroll_at(vec2(rect.min.x + 4.0, rect.min.y + 4.0), vec2(0.0, 200.0));
        assert_eq!(h.state().scrolled, 0);
    }

    /// The size of a cell in the harness's terminal.
    fn cell_of<S>(h: &mut Harness<S>) -> Vec2 {
        let fs = h.ctx().theme.text_size;
        let fonts = &mut h.ctx().fonts;
        vec2(fonts.measure("M", code_font(), fs).x.round(), fonts.line_height(code_font(), fs).round())
    }

    #[test]
    fn a_drag_let_go_with_no_held_frame_between_still_selects() {
        use crate::input::{ButtonState, UiInput};
        let mut g = TerminalGrid::new(20, 1);
        g.write(0, 0, "see example.com");
        g.links.push("https://example.com".into());
        for cell in &mut g.cells[4..15] {
            cell.link = 1;
        }
        let mut h = Harness::new_state(
            |ui, s: &mut (App, Option<u32>)| {
                let r = ui.terminal(&s.0.grid, &mut s.0.view);
                s.1 = s.1.or(r.clicked_link);
            },
            (app(g), None),
        );
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let cell = cell_of(&mut h);
        let at = |col: f32| rect.min + vec2((col + 0.5) * cell.x, cell.y * 0.5);
        // Pressed on the link with Ctrl held, let go further along it the next frame
        h.hold(Modifiers::COMMAND).hover_at(at(5.0));
        h.run(UiInput { pointer: Some(at(5.0)), primary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
        h.run(UiInput { pointer: Some(at(10.0)), primary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
        h.hold(Modifiers::NONE).step();
        let s = h.state();
        assert_eq!(s.0.view.selected_text(&s.0.grid).as_deref(), Some("xample"));
        assert_eq!(s.1, None, "selecting text doesn't open the link");
    }

    /// A drag cut off by a modal dialog opened while it was held is over: a drag with the
    /// secondary button afterwards doesn't go on selecting from it.
    #[test]
    fn a_secondary_drag_after_a_drag_cut_off_selects_nothing() {
        use crate::input::{ButtonState, UiInput};
        let mut g = TerminalGrid::new(30, 3);
        g.write(0, 0, "hello wonderful world");
        g.write(0, 2, "second row of text");
        let mut h = Harness::new_state(
            |ui, s: &mut (App, bool)| {
                ui.terminal(&s.0.grid, &mut s.0.view);
                let mut open = s.1;
                crate::widgets::Dialog::new("Wait").modal(true).show(ui, &mut open, |ui| {
                    ui.label("in the dialog");
                });
            },
            (app(g), false),
        );
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let cell = cell_of(&mut h);
        let at = |col: f32, row: f32| rect.min + vec2((col + 0.5) * cell.x, (row + 0.5) * cell.y);
        h.drag_hold(at(1.0, 0.0), at(8.0, 0.0));
        let picked = h.state().0.view.selection;
        assert!(picked.is_some(), "selecting");
        // A modal dialog opens while it's held, and it's let go under it
        h.state_mut().1 = true;
        h.step();
        h.release_at(at(10.0, 0.0));
        h.state_mut().1 = false;
        h.step();
        assert_eq!(h.state().0.view.selection, picked, "the drag ended where it was");
        // A secondary press and drag on another row
        let sec = |b: ButtonState, p| UiInput { pointer: Some(p), secondary: b, ..Default::default() };
        h.hover_at(at(2.0, 2.0));
        h.run(sec(ButtonState { down: true, pressed: true, released: false }, at(2.0, 2.0)));
        h.run(sec(ButtonState { down: true, pressed: false, released: false }, at(12.0, 2.0)));
        h.run(sec(ButtonState { down: false, pressed: false, released: true }, at(12.0, 2.0)));
        h.step();
        assert_eq!(h.state().0.view.selection, picked, "not extended by the secondary drag");
    }

    /// A drag brought back to the cell it was pressed in selects nothing, as a field's does.
    #[test]
    fn a_drag_brought_back_to_where_it_started_selects_nothing() {
        let mut g = TerminalGrid::new(30, 1);
        g.write(0, 0, "hello wonderful world");
        let mut h = harness(g);
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let cell = cell_of(&mut h);
        let at = |col: f32| rect.min + vec2((col + 0.5) * cell.x, cell.y * 0.5);
        h.drag_hold(at(2.0), at(9.0));
        assert!(h.state().view.selection.is_some(), "selecting");
        h.release_at(at(2.0));
        assert_eq!(h.state().view.selection, None);
        assert_eq!(h.state().view.selected_text(&h.state().grid), None);
    }

    #[test]
    fn a_disabled_terminal_takes_no_focus_keys_or_wheel() {
        let mut h = Harness::new_state(
            |ui, s: &mut (App, bool)| {
                ui.add_enabled(s.1, |ui| {
                    let r = ui.terminal(&s.0.grid, &mut s.0.view);
                    s.0.got.extend(r.input);
                    s.0.scrolled += r.scroll_lines;
                });
            },
            (app(TerminalGrid::new(20, 4)), false),
        );
        let rect = h.get(Role::Terminal, "Terminal").rect;
        // A screen reader's click, and text typed the same frame
        let target = h.get(Role::Terminal, "Terminal").id;
        // (A frame takes every key it's given, not one: the widget's own order)
        h.ctx().whole_input = true;
        h.events(vec![InputEvent::Access(crate::access::AccessRequest { target, action: AccessAction::Click }), InputEvent::Text("ls".into())], Modifiers::NONE);
        assert!(h.state().0.got.is_empty(), "{:?}", h.state().0.got);
        assert!(h.focused().is_none(), "a screen reader can't focus it");
        let ch = cell_of(&mut h).y;
        h.scroll_at(rect.center(), vec2(0.0, ch * 3.0));
        assert_eq!(h.state().0.scrolled, 0, "the wheel isn't taken");
        // Enabled, it is
        h.state_mut().1 = true;
        h.scroll_at(rect.center(), vec2(0.0, ch * 3.0));
        assert_eq!(h.state().0.scrolled, 3);
    }

    #[test]
    fn a_focused_terminal_behind_a_dialog_takes_no_keys() {
        let mut h = Harness::new_state(
            |ui, a: &mut App| {
                let r = ui.terminal(&a.grid, &mut a.view);
                a.got.extend(r.input);
                let mut open = true;
                ui.dialog(&mut open, "Pick", |ui| ui.label("Sure?"));
            },
            app(TerminalGrid::new(20, 4)),
        );
        h.step();
        // Focus given to it behind the dialog, and keys in the same frame
        let id = h.get(Role::Terminal, "Terminal").id;
        h.ctx().request_focus(id);
        h.type_text("x");
        assert!(h.state().got.is_empty(), "{:?}", h.state().got);
    }

    #[test]
    fn a_double_click_on_a_wide_characters_second_half_selects_its_word() {
        let mut g = TerminalGrid::new(20, 1);
        g.write(0, 0, "ab漢字cd ef");
        let mut h = harness(g);
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let cell = cell_of(&mut h);
        // Column 3 is 漢's second half
        let p = rect.min + vec2(cell.x * 3.5, cell.y * 0.5);
        h.click_at(p).click_at(p);
        let s = h.state();
        assert_eq!(s.view.selected_text(&s.grid).as_deref(), Some("ab漢字cd"));
    }

    #[test]
    fn a_long_wavy_line_draws_only_what_is_in_view_and_always_ends() {
        use crate::paint::{LayerId, Painter};
        let mut p = Painter::default();
        let clip = Rect::from_min_max(vec2(0.0, 0.0), vec2(100.0, 20.0));
        // Millions of steps long, starting far to the left: only the strokes near the view
        wavy_line(&mut p, LayerId::Background, clip, (-1.0e7, 1.0e7), 10.0, 1.0, Color::WHITE);
        let (quads, _) = p.finish();
        assert!(!quads.is_empty() && quads.len() < 60, "{} strokes", quads.len());
        // Where a step no longer moves x on, it stops
        let far = Rect::from_min_max(vec2(1.0e9, 0.0), vec2(1.0e9 + 100.0, 20.0));
        wavy_line(&mut p, LayerId::Background, far, (0.0, 2.0e9), 10.0, 1.0, Color::WHITE);
        let (quads, _) = p.finish();
        assert!(quads.len() < 60, "{} strokes", quads.len());
    }

    /// Glyphs kept between frames, of either kind.
    fn kept_glyphs(v: &TerminalViewState) -> usize {
        v.glyphs.len()
    }

    #[test]
    fn the_glyphs_kept_stay_few_whatever_the_program_prints() {
        let (cols, rows) = (80, 4);
        let mut h = harness(TerminalGrid::new(cols, rows));
        let marks: Vec<char> = (0x300u32..0x370).filter_map(char::from_u32).collect();
        let mut most = 0;
        // A screen of characters with marks never seen before, frame after frame
        for frame in 0..40 {
            for (i, cell) in h.state_mut().grid.cells.iter_mut().enumerate() {
                let k = frame * cols * rows + i;
                let extra: String = [marks[k % 112], marks[(k / 112) % 112]].into_iter().collect();
                *cell = Cell { ch: 'a', extra: Some(extra.into()), ..Default::default() };
            }
            h.step();
            most = most.max(kept_glyphs(&h.state().view));
        }
        // And characters never seen before (from a private use plane, which no font draws, so
        // the atlas never fills and starts again)
        for frame in 0..40 {
            for (i, cell) in h.state_mut().grid.cells.iter_mut().enumerate() {
                let ch = char::from_u32(0xF0000 + (frame * cols * rows + i) as u32).unwrap();
                *cell = Cell { ch, ..Default::default() };
            }
            h.step();
            most = most.max(kept_glyphs(&h.state().view));
        }
        assert!(most <= 4096 + cols * rows + 1, "{most} glyphs kept");
    }

    /// A focused blinking cursor draws every frame: a screen showing more glyphs than the
    /// limit is drawn from those kept, not laid out again each frame (the whole cache was
    /// emptied past its limit, so every frame laid out every cell).
    #[test]
    fn a_screen_of_more_glyphs_than_the_limit_is_laid_out_once() {
        let (cols, rows) = (100, 50);
        let marks: Vec<char> = (0x300u32..0x370).filter_map(char::from_u32).collect();
        for joined in [false, true] {
            let mut g = TerminalGrid::new(cols, rows);
            for (i, cell) in g.cells.iter_mut().enumerate() {
                *cell = if joined {
                    let extra: String = [marks[i % 112], marks[(i / 112) % 112]].into_iter().collect();
                    Cell { ch: 'a', extra: Some(extra.into()), ..Default::default() }
                } else {
                    // (A private use plane, which no font draws, so the atlas never fills)
                    Cell { ch: char::from_u32(0xF0000 + i as u32).unwrap(), ..Default::default() }
                };
            }
            g.cursor = TerminalCursor { col: 0, row: 0, shape: CursorShape::Block, blinking: true };
            let mut h = Harness::new_state(
                |ui, a: &mut App| {
                    a.view.font_size = Some(6.0);
                    ui.terminal(&a.grid, &mut a.view);
                },
                app(g),
            );
            h.set_size(vec2(4000.0, 2000.0));
            h.focus(Role::Terminal, "Terminal");
            h.steps(3);
            assert_eq!(h.get(Role::Terminal, "Terminal").value.map(|v| v.lines().count()), Some(rows), "every row in sight");
            let kept = kept_glyphs(&h.state().view);
            assert!(kept > GLYPH_CACHE_LIMIT && kept <= GLYPH_CACHE_LIMIT + cols * rows + 1, "joined {joined}: {kept} glyphs kept");
            h.state_mut().view.glyphs.laid_out = 0;
            for frame in 0..10 {
                assert!(h.step().needs_repaint, "the cursor blinks");
                assert_eq!(h.state().view.glyphs.laid_out, 0, "joined {joined}: cells laid out again, frame {frame}");
                assert_eq!(kept_glyphs(&h.state().view), kept);
            }
        }
    }

    /// The glyph quads a frame draws, in order.
    fn glyph_quads(h: &Harness<App>) -> Vec<Quad> {
        h.output().quads.iter().filter(|q| q.kind == kind::GLYPH || q.kind == kind::COLOR_GLYPH).copied().collect()
    }

    /// A focused block cursor draws its cell's character again over itself, as the text pass
    /// drew it: the same glyphs in the same face, a space's marks too, bold drawn heavier when
    /// there's no bold face (it skipped a space with marks and always used the regular face).
    #[test]
    fn a_block_cursor_draws_its_cell_as_the_text_does() {
        let bold = CellFlags::BOLD;
        let cases: [(&str, Cell, bool); 4] = [
            ("bold, no bold face", Cell { ch: 'B', flags: bold, ..Default::default() }, false),
            ("a space with a mark", Cell { ch: ' ', extra: Some("\u{301}".into()), ..Default::default() }, false),
            ("bold in a bold face", Cell { ch: '漢', flags: bold, ..Default::default() }, true),
            ("italic and bold in a bold face", Cell { ch: '漢', flags: bold | CellFlags::ITALIC, ..Default::default() }, true),
        ];
        for (name, c, with_bold_face) in cases {
            let mut g = TerminalGrid::new(4, 1);
            g.cells[0] = c;
            g.cursor = TerminalCursor { col: 0, row: 0, shape: CursorShape::Block, blinking: false };
            let mut h = harness(g);
            if with_bold_face {
                // (A regular face without 漢 and a bold one with it)
                h.ctx().fonts.set_system_fonts(false);
                let f = h.ctx().fonts.add_font(include_bytes!("../../tests/fonts/NotoSansCJK-test.otf")).unwrap();
                h.state_mut().view.bold_font = Some(f);
            }
            h.steps(2);
            let unfocused = glyph_quads(&h);
            assert!(!unfocused.is_empty(), "{name}: drawn");
            h.focus(Role::Terminal, "Terminal");
            h.steps(2);
            let focused = glyph_quads(&h);
            assert_eq!(focused.len(), unfocused.len() * 2, "{name}: drawn again under the cursor");
            let (text, over) = focused.split_at(unfocused.len());
            for (a, b) in text.iter().zip(over) {
                assert_eq!((a.uv, a.rect, a.kind), (b.uv, b.rect, b.kind), "{name}: the same glyphs");
            }
            assert_eq!(text.iter().map(|q| (q.uv, q.rect)).collect::<Vec<_>>(), unfocused.iter().map(|q| (q.uv, q.rect)).collect::<Vec<_>>(), "{name}");
        }
    }

    /// Bold and italic text in a font with no bold or italic face of its own is drawn heavier and slanted, each
    /// glyph once (2026-12-09: bold was drawn twice a pixel apart, and italic upright).
    #[test]
    fn bold_and_italic_cells_are_drawn_heavier_and_slanted_each_glyph_once() {
        let styles = [CellFlags::NONE, CellFlags::BOLD, CellFlags::ITALIC, CellFlags::BOLD | CellFlags::ITALIC];
        let mut g = TerminalGrid::new(4, 1);
        for (cell, flags) in g.cells.iter_mut().zip(styles) {
            *cell = Cell { ch: 'B', flags, ..Default::default() };
        }
        let mut h = harness(g);
        h.steps(2);
        let drawn = glyph_quads(&h);
        // One glyph for each cell, each its own
        assert_eq!(drawn.len(), styles.len());
        for (i, a) in drawn.iter().enumerate() {
            assert!(drawn[i + 1..].iter().all(|b| b.uv != a.uv), "{:?}: a glyph of its own", styles[i]);
        }
    }

    /// With the bundled monospaced font, a terminal left on the default font draws in it, and bold in its own bold
    /// face, not thickened.
    #[cfg(feature = "mono-font")]
    #[test]
    fn a_terminal_draws_in_the_bundled_monospaced_font_and_its_bold() {
        let mut g = TerminalGrid::new(2, 1);
        g.cells[0] = Cell { ch: 'B', flags: CellFlags::BOLD, ..Default::default() };
        let mut h = harness(g);
        h.steps(2);
        assert_eq!(h.ctx().theme.code_font, FontId::MONO);
        let drawn = glyph_quads(&h);
        let fs = h.ctx().theme.text_size;
        let bold = crate::text::SpanStyle { weight: 700, ..crate::text::SpanStyle::new(FontId::MONO, fs) };
        let laid = h.ctx().fonts.layout_spans(&[("B", bold)], None);
        assert_eq!(drawn[0].uv, laid.glyphs[0].atlas.map(|v| v as f32));
    }

    /// A clock gone back (a host's clock reset) starts the cursor's blink again: it stayed on
    /// until a key was pressed, the time since the blink began being less than none.
    #[test]
    fn a_cursor_still_blinks_after_the_clock_goes_back() {
        use crate::testing::Driver;
        let mut g = TerminalGrid::new(10, 2);
        g.cursor = TerminalCursor { col: 0, row: 0, shape: CursorShape::Bar, blinking: true };
        let mut view = TerminalViewState::default();
        let mut d = Driver::new();
        // The quads drawn at `at`, the blink begun in the first frame
        let mut at = |d: &mut Driver, at: f64| {
            d.time = at - 0.05;
            let draw = |ui: &mut crate::Ui| {
                let id = ui.make_id("term");
                ui.ctx().request_focus(id);
                ui.terminal_at(Rect::from_min_size(Vec2::ZERO, vec2(200.0, 60.0)), id, &g, &mut view);
            };
            d.frame(Default::default(), draw).1.quads.len()
        };
        at(&mut d, 100.0);
        at(&mut d, 100.05);
        let (on, off) = (at(&mut d, 100.1), at(&mut d, 100.7));
        assert!(on > off, "it blinks");
        assert_eq!(at(&mut d, 1.0), on, "on as the clock goes back");
        assert_eq!(at(&mut d, 1.6), off, "and blinks off after");
        assert_eq!(at(&mut d, 2.1), on, "and on again");
    }

    #[test]
    fn a_character_keeps_only_so_many_marks() {
        // Printed: the marks past the limit are dropped as they come
        let mut g = TerminalGrid::new(4, 1);
        let text: String = std::iter::once('a').chain(std::iter::repeat_n('\u{301}', 100_000)).chain(['b']).collect();
        assert_eq!(g.write(0, 0, &text), 2);
        let kept = g.cells[0].extra.as_deref().unwrap();
        assert!(kept.chars().all(|c| c == '\u{301}') && kept.chars().count() >= 16 && kept.len() <= 64, "{} bytes kept", kept.len());
        assert_eq!(g.cells[1].ch, 'b');
        // Set by the app: drawn, copied and read with as many as `write` keeps
        let mut g = TerminalGrid::new(4, 1);
        g.cells[0] = Cell { ch: 'a', extra: Some("\u{301}".repeat(50_000).into()), ..Default::default() };
        assert!(g.row_text(0, 0, 4).len() <= 1 + 64);
        assert!(g.text().len() <= 1 + 64 && g.shown_text().len() <= 1 + 64);
        let h = harness(g);
        assert!(h.get(Role::Terminal, "Terminal").value.unwrap().len() <= 1 + 64);
        let longest = h.state().view.glyphs.joined.keys().map(|k| k.0.len()).max();
        assert!(longest.is_some_and(|l| l <= 1 + 64), "{longest:?}");
    }

    #[test]
    fn a_grid_whose_cells_dont_match_its_size_draws_what_it_holds() {
        // Rows and columns changed without `resize`: four rows said, two held
        let mut g = TerminalGrid::new(10, 2);
        g.write(0, 0, "top");
        g.write(0, 1, "next");
        g.rows = 4;
        assert!(g.cell(0, 3).is_none() && g.cell_mut(0, 2).is_none());
        assert_eq!(g.cell(0, 1).map(|c| c.ch), Some('n'));
        assert_eq!(g.row_text(3, 0, 10), "");
        assert_eq!(g.text(), "top\nnext");
        assert_eq!(g.text_between(GridPoint { col: 0, row: 0 }, GridPoint { col: 9, row: 3 }), "top\nnext");
        g.cursor = TerminalCursor { col: 0, row: 3, ..Default::default() };
        let mut h = harness(g.clone());
        assert_eq!(h.get(Role::Terminal, "Terminal").value.as_deref(), Some("top\nnext"));
        h.click(Role::Terminal, "Terminal");
        h.state_mut().grid.cols = 50;
        h.step();
        assert_eq!(h.get(Role::Terminal, "Terminal").value.as_deref(), Some(""), "fewer cells than a row");
        // Resized, what it held is kept
        g.resize(12, 3);
        assert_eq!(g.text(), "top\nnext\n");
    }

    #[test]
    fn a_selection_set_anywhere_copies_and_draws_only_the_grid() {
        let mut g = TerminalGrid::new(10, 2);
        g.write(0, 0, "one");
        g.write(0, 1, "two");
        let far = GridPoint { col: usize::MAX, row: usize::MAX };
        assert_eq!(g.text_between(GridPoint { col: 0, row: 1 }, far), "two");
        let mut h = harness(g);
        h.state_mut().view.selection = Some((GridPoint { col: 1, row: 0 }, far));
        h.step();
        let s = h.state();
        assert_eq!(s.view.selected_text(&s.grid).as_deref(), Some("ne\ntwo"));
        // Its last row on the grid, its last column far past it
        h.state_mut().view.selection = Some((GridPoint { col: 1, row: 0 }, GridPoint { col: usize::MAX, row: 1 }));
        h.step();
        let s = h.state();
        assert_eq!(s.view.selected_text(&s.grid).as_deref(), Some("ne\ntwo"));
        // Moved with the text, the far end stays past the grid's end
        let mut v = TerminalViewState { selection: Some((GridPoint { col: 1, row: 0 }, far)), ..Default::default() };
        v.scrolled(1, &h.state().grid);
        assert_eq!(v.selected_text(&h.state().grid).as_deref(), Some("wo"));
    }

    #[test]
    fn a_font_size_that_isnt_a_size_draws_at_the_themes() {
        let size_with = |font_size: Option<f32>| {
            let mut h = harness(TerminalGrid::new(20, 4));
            h.state_mut().view.font_size = font_size;
            h.step();
            h.state().size
        };
        let normal = size_with(None);
        assert_eq!(size_with(Some(f32::NAN)), normal);
        assert_eq!(size_with(Some(f32::INFINITY)), normal);
        assert_eq!(size_with(Some(-3.0)), normal);
        assert_eq!(size_with(Some(f32::MAX)), size_with(Some(512.0)), "no larger than the largest");
    }

    /// A cell's height at the theme's text size.
    fn row_height<S>(h: &mut Harness<S>) -> f32 {
        let fs = h.ctx().theme.text_size;
        h.ctx().fonts.line_height(code_font(), fs).round()
    }

    /// A terminal filling a 400 point scroll area asks for the rows it shows, not the million
    /// points the area's content goes down (it asked for 52,631).
    #[test]
    fn a_terminal_in_a_scroll_area_asks_for_the_rows_it_shows() {
        let mut h = Harness::new_state(
            |ui, a: &mut App| {
                ui.scroll_area("page", 400.0, |ui| {
                    let r = ui.terminal(&a.grid, &mut a.view);
                    a.size = r.size;
                });
            },
            app(TerminalGrid::new(20, 4)),
        );
        h.step();
        let ch = row_height(&mut h);
        let rows = h.state().size.1;
        assert!(rows >= 1 && rows as f32 <= 400.0 / ch, "{rows} rows");
    }

    /// A grid far taller than the view it's drawn in gives a screen reader (and draws) only the
    /// rows in sight, wherever the view is scrolled to.
    #[test]
    fn a_terminal_taller_than_its_view_draws_only_the_rows_in_sight() {
        let mut g = TerminalGrid::new(20, 2000);
        for r in 0..2000 {
            g.write(0, r, &format!("line {r}"));
        }
        let mut h = Harness::new_state(
            |ui, a: &mut App| {
                ui.scroll_area("page", 400.0, |ui| {
                    // (Taller than the grid's 2,000 rows)
                    let rect = ui.allocate(vec2(f32::INFINITY, 100_000.0));
                    let id = ui.make_id("term");
                    ui.terminal_at(rect, id, &a.grid, &mut a.view);
                });
            },
            app(g),
        );
        h.step();
        let ch = row_height(&mut h);
        let most = (400.0 / ch).ceil() as usize + 1;
        let value = h.get(Role::Terminal, "Terminal").value.unwrap();
        let lines: Vec<&str> = value.split('\n').collect();
        assert!(lines.len() <= most, "{} rows given", lines.len());
        assert_eq!(lines[0], "line 0");
        // Scrolled halfway down (the wheel over the area's scrollbar, not the terminal)
        let view = h.get(Role::ScrollView, "").rect;
        h.scroll_at(vec2(view.max.x - 2.0, view.center().y), vec2(0.0, -1000.0 * ch));
        let value = h.get(Role::Terminal, "Terminal").value.unwrap();
        let lines: Vec<&str> = value.split('\n').collect();
        assert!(lines.len() <= most, "{} rows given", lines.len());
        assert!(lines.contains(&"line 1000"), "the rows in sight: {:?}", &lines[..2]);
    }

    /// The rows and columns drawn are those in the clip, with the column before the first (a
    /// wide character there reaches into view), however many the grid holds.
    #[test]
    fn only_the_cells_in_the_clip_are_drawn() {
        let cell = vec2(10.0, 20.0);
        let clip = Rect::from_min_max(vec2(105.0, 200.0), vec2(300.0, 400.0));
        assert_eq!(seen_cells(clip, Vec2::ZERO, cell, 1_000_000, 1_000_000), (10..20, 9..30));
        assert_eq!(seen_cells(clip, Vec2::ZERO, cell, 15, 12), (10..15, 9..12), "no more than the grid holds");
        assert_eq!(seen_cells(clip, vec2(0.0, 1000.0), cell, 50, 50).0, 0..0, "none above the grid");
        assert_eq!(seen_cells(Rect::NOTHING, Vec2::ZERO, cell, 50, 50), (0..0, 0..0), "nothing in an empty clip");
        assert_eq!(seen_cells(Rect::EVERYTHING, Vec2::ZERO, cell, 50, 60), (0..50, 0..60));
    }

    /// A size with no end asks for at most `MAX_TERMINAL_CELLS` each way (it asked for
    /// usize::MAX), one that isn't a number for one cell, and a grid made or resized past it
    /// holds that many (cols * rows overflowed).
    #[test]
    fn sizes_past_the_most_cells_are_held_at_it() {
        let mut h = Harness::new(|_| {});
        h.step();
        let size = {
            let state = TerminalViewState::default();
            let ctx = h.ctx();
            ctx.begin_frame(Default::default());
            let mut ui = ctx.ui(Rect::from_min_size(Vec2::ZERO, vec2(400.0, 300.0)), "t");
            let size = ui.terminal_cells_in(&state, vec2(f32::INFINITY, f32::NAN));
            drop(ui);
            ctx.end_frame();
            size
        };
        assert_eq!(size, (MAX_TERMINAL_CELLS, 1));
        let g = TerminalGrid::new(usize::MAX, usize::MAX);
        assert_eq!((g.cols, g.rows, g.cells.len()), (MAX_TERMINAL_CELLS, MAX_TERMINAL_CELLS, MAX_TERMINAL_CELLS * MAX_TERMINAL_CELLS));
        let mut g = TerminalGrid::new(4, 2);
        g.write(0, 0, "ab");
        g.resize(usize::MAX, 3);
        assert_eq!((g.cols, g.rows, g.cells.len()), (MAX_TERMINAL_CELLS, 3, MAX_TERMINAL_CELLS * 3));
        assert_eq!(g.row_text(0, 0, 4), "ab", "what fits is kept");
    }

    /// A wheel turn that isn't a number scrolls no lines, and the wheel scrolls lines after it
    /// (it said i32::MAX lines, and every scroll after it none).
    #[test]
    fn a_wheel_that_isnt_a_number_leaves_the_wheel_working() {
        let mut h = harness(TerminalGrid::new(20, 5));
        let ch = row_height(&mut h);
        let rect = h.get(Role::Terminal, "Terminal").rect;
        h.scroll_at(rect.center(), vec2(0.0, f32::INFINITY));
        h.scroll_at(rect.center(), vec2(0.0, f32::NAN));
        assert_eq!(h.state().scrolled, 0);
        h.scroll_at(rect.center(), vec2(0.0, ch * 2.0));
        assert_eq!(h.state().scrolled, 2);
        // A rest left as no number (however it got there) starts again
        h.state_mut().view.wheel_rest = f32::NAN;
        h.scroll_at(rect.center(), vec2(0.0, ch * 3.0));
        assert_eq!(h.state().scrolled, 5);
    }

    #[test]
    fn a_triple_click_selects_a_row() {
        let mut g = TerminalGrid::new(30, 2);
        g.write(0, 0, "cat ./src/main.rs now");
        g.write(0, 1, "next");
        let mut h = harness(g);
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let fs = h.ctx().theme.text_size;
        let (cw, ch) = {
            let fonts = &mut h.ctx().fonts;
            (fonts.measure("M", code_font(), fs).x.round(), fonts.line_height(code_font(), fs).round())
        };
        let p = rect.min + vec2(cw * 7.5, ch * 0.5);
        h.click_at(p).click_at(p).click_at(p);
        let s = h.state();
        assert_eq!(s.view.selected_text(&s.grid).as_deref().map(str::trim_end), Some("cat ./src/main.rs now"), "the row, not the word again");
    }

    /// A terminal filling a dialog, whose clip is everything: as tall as the window lets it be,
    /// so the app sizes its pty to rows that can be seen (not the most cells there can be).
    #[test]
    fn a_terminal_filling_a_dialog_is_no_taller_than_the_window() {
        let mut h = Harness::new_state(
            |ui, s: &mut App| {
                let mut open = true;
                ui.dialog(&mut open, "Run", |ui| {
                    let r = ui.terminal(&s.grid, &mut s.view);
                    s.size = r.size;
                });
            },
            app(TerminalGrid::new(80, 24)),
        );
        h.steps(3);
        let rect = h.get(Role::Terminal, "Terminal").rect;
        assert!(rect.max.y <= 600.5, "in the window, not {rect:?}");
        assert!(h.state().size.1 < 60, "rows that fit the window, not {:?}", h.state().size);
    }

    /// A drag let go in the frame it moved in selects, and isn't counted as a click: the click
    /// after it is one click, not a triple click's third.
    #[test]
    fn a_click_after_a_quick_drag_is_one_click() {
        use crate::input::{ButtonState, UiInput};
        let mut g = TerminalGrid::new(30, 2);
        g.write(0, 0, "cat ./src/main.rs now");
        let mut h = harness(g);
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let Vec2 { x: cw, y: ch } = cell_of(&mut h);
        let p = rect.min + vec2(cw * 0.5, ch * 0.5);
        let q = rect.min + vec2(cw * 3.5, ch * 0.5);
        h.click_at(p);
        h.run(UiInput { pointer: Some(p), primary: ButtonState { down: true, pressed: true, released: false }, ..Default::default() });
        h.run(UiInput { pointer: Some(q), primary: ButtonState { down: false, pressed: false, released: true }, ..Default::default() });
        let s = h.state();
        assert_eq!(s.view.selected_text(&s.grid).as_deref(), Some("cat"), "the drag selects");
        h.click_at(p);
        let s = h.state();
        assert_eq!(s.view.selected_text(&s.grid), None, "a click after a drag is a click");
    }

    #[test]
    fn a_tremor_across_a_cells_edge_keeps_a_click_and_a_double_click() {
        // Pressed half a point before a cell's edge and let go half a point after it: no drag,
        // so nothing selected, and the next click there makes a double click
        for col in 1..5 {
            let mut g = TerminalGrid::new(20, 3);
            g.write(0, 0, "hello world");
            let mut h = harness(g);
            let rect = h.get(Role::Terminal, "Terminal").rect;
            let Vec2 { x: cw, y: ch } = cell_of(&mut h);
            let edge = rect.min + vec2(cw * col as f32, ch * 0.5);
            let (a, b) = (edge - vec2(0.5, 0.0), edge + vec2(0.5, 0.0));
            h.drag_at(a, b, 1);
            let s = h.state();
            assert_eq!(s.view.selected_text(&s.grid), None, "column {col}: nothing selected");
            h.click_at(b);
            let s = h.state();
            assert_eq!(s.view.selected_text(&s.grid).as_deref(), Some("hello"), "column {col}: the word");
        }
        // Past the drag threshold it selects
        let mut g = TerminalGrid::new(20, 3);
        g.write(0, 0, "hello world");
        let mut h = harness(g);
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let Vec2 { x: cw, y: ch } = cell_of(&mut h);
        h.drag_at(rect.min + vec2(cw * 0.5, ch * 0.5), rect.min + vec2(cw * 2.5, ch * 0.5), 2);
        let s = h.state();
        assert_eq!(s.view.selected_text(&s.grid).as_deref(), Some("hel"));
    }

    /// A url longer than the terminal is wide, written across two rows by a program.
    fn wrapped_url() -> TerminalGrid {
        let mut g = TerminalGrid::new(12, 3);
        g.write(0, 0, "see https://");
        g.write(0, 1, "example.com/");
        g.write(0, 2, "a b");
        g.wrapped = vec![true];
        g
    }

    #[test]
    fn rows_that_wrapped_are_copied_and_read_as_one_line() {
        let g = wrapped_url();
        let at = |col, row| GridPoint { col, row };
        assert_eq!(g.text_between(at(4, 0), at(11, 1)), "https://example.com/");
        assert_eq!(g.text(), "see https://example.com/\na b");
        assert_eq!(g.shown_text(), "see https://example.com/\na b");
        let mut plain = wrapped_url();
        plain.wrapped.clear();
        assert_eq!(plain.text_between(at(4, 0), at(11, 1)), "https://\nexample.com/");
        assert_eq!(plain.shown_text(), "see https://\nexample.com/\na b");
        // (A wrapped row's trailing spaces are the line's)
        let mut g = TerminalGrid::new(6, 2);
        g.write(0, 0, "hello ");
        g.write(0, 1, "world");
        g.wrapped = vec![true];
        assert_eq!(g.text(), "hello world");
    }

    #[test]
    fn a_double_click_selects_a_word_wrapped_across_rows() {
        let mut h = harness(wrapped_url());
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let Vec2 { x: cw, y: ch } = cell_of(&mut h);
        let p = rect.min + vec2(cw * 2.5, ch * 1.5);
        h.click_at(p).click_at(p);
        let s = h.state();
        assert_eq!(s.view.selected_text(&s.grid).as_deref(), Some("https://example.com/"));
    }

    /// The text a double click at column `col` of row `row` selects.
    fn double_clicked(grid: TerminalGrid, col: f32, row: f32) -> Option<String> {
        let mut h = harness(grid);
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let Vec2 { x: cw, y: ch } = cell_of(&mut h);
        let p = rect.min + vec2(cw * col, ch * row);
        h.click_at(p).click_at(p);
        let s = h.state();
        s.view.selected_text(&s.grid)
    }

    #[test]
    fn a_double_click_leaves_out_a_wide_character_that_isnt_a_words() {
        // (Clicked on the letter after the wide character)
        for (text, col, want) in [("😀abc", 3.5, "abc"), ("漢字\u{3000}仮名", 6.5, "仮名"), ("x 漢字 y", 3.5, "漢字")] {
            let mut g = TerminalGrid::new(20, 1);
            g.write(0, 0, text);
            assert_eq!(double_clicked(g, col, 0.5).as_deref(), Some(want), "{text:?}");
        }
        // Nor across a wrapped row's end
        let mut g = TerminalGrid::new(4, 2);
        g.write(0, 0, "ab😀");
        g.write(0, 1, "cd");
        g.wrapped = vec![true];
        assert_eq!(double_clicked(g, 0.5, 1.5).as_deref(), Some("cd"));
    }

    /// "ab中文" printed in a 5-column terminal: 文 didn't fit in the last column, so the
    /// emulator left it blank, marked as the room it moved on from, and wrapped.
    fn wide_wrapped() -> TerminalGrid {
        let mut g = TerminalGrid::new(5, 2);
        g.write(0, 0, "ab中");
        g.write(0, 1, "文");
        g.cell_mut(4, 0).unwrap().flags = CellFlags::WIDE_PAD;
        g.wrapped = vec![true];
        g
    }

    #[test]
    fn the_room_a_wide_character_moved_on_from_isnt_text() {
        let g = wide_wrapped();
        let at = |col, row| GridPoint { col, row };
        assert_eq!(g.text(), "ab中文");
        assert_eq!(g.shown_text(), "ab中文");
        assert_eq!(g.text_between(at(0, 0), at(1, 1)), "ab中文");
        assert_eq!(double_clicked(wide_wrapped(), 1.5, 0.5).as_deref(), Some("ab中文"));
        assert_eq!(double_clicked(wide_wrapped(), 0.5, 1.5).as_deref(), Some("ab中文"));
        // A space before what isn't wide is the line's
        let mut g = TerminalGrid::new(5, 2);
        g.write(0, 0, "ab中");
        g.write(0, 1, "x");
        g.wrapped = vec![true];
        assert_eq!(g.text(), "ab中 x");
        // xterm.js leaves a null cell there
        let mut g = TerminalGrid::new(5, 2);
        g.write(0, 0, "ab中\0");
        g.write(0, 1, "文");
        g.wrapped = vec![true];
        assert_eq!(g.text(), "ab中文");
    }

    #[test]
    fn a_space_printed_in_the_last_column_before_a_wide_character_is_text() {
        // "abcd 文" in 5 columns: the space fit in the last column, and 文 started the next row
        let mut g = TerminalGrid::new(5, 2);
        g.write(0, 0, "abcd ");
        g.write(0, 1, "文");
        g.wrapped = vec![true];
        let at = |col, row| GridPoint { col, row };
        assert_eq!(g.text(), "abcd 文");
        assert_eq!(g.text_between(at(0, 0), at(1, 1)), "abcd 文");
        // A double click on 文 is its word only, not on past the space
        assert_eq!(double_clicked(g.clone(), 0.5, 1.5).as_deref(), Some("文"));
        assert_eq!(double_clicked(g, 2.5, 0.5).as_deref(), Some("abcd"));
    }

    #[test]
    fn a_triple_click_selects_a_line_wrapped_across_rows() {
        let mut h = harness(wrapped_url());
        let rect = h.get(Role::Terminal, "Terminal").rect;
        let Vec2 { x: cw, y: ch } = cell_of(&mut h);
        let p = rect.min + vec2(cw * 1.5, ch * 0.5);
        h.click_at(p).click_at(p).click_at(p);
        let s = h.state();
        assert_eq!(s.view.selected_text(&s.grid).as_deref(), Some("see https://example.com/"), "not the row after it");
    }

    /// A press that goes past the threshold within one cell is a drag whichever frame it went
    /// past in: let go in the frame after the press, or after a held frame, it's no click, so
    /// the next click there isn't a double click's second (nor does Ctrl open a link).
    #[test]
    fn a_press_past_the_threshold_in_one_cell_is_no_click_however_its_frames_fall() {
        use crate::input::{ButtonState, UiInput};
        let press = ButtonState { down: true, pressed: true, released: false };
        let held = ButtonState { down: true, pressed: false, released: false };
        let release = ButtonState { down: false, pressed: false, released: true };
        for with_held_frame in [false, true] {
            let mut g = TerminalGrid::new(20, 3);
            g.write(0, 0, "hello world");
            let mut h = harness(g);
            let rect = h.get(Role::Terminal, "Terminal").rect;
            let Vec2 { x: cw, y: ch } = cell_of(&mut h);
            assert!(ch > 8.0);
            let p = rect.min + vec2(cw * 1.5, 2.0);
            let q = p + vec2(0.0, 5.0);
            h.run(UiInput { pointer: Some(p), primary: press, ..Default::default() });
            if with_held_frame {
                h.run(UiInput { pointer: Some(q), primary: held, ..Default::default() });
            }
            h.run(UiInput { pointer: Some(q), primary: release, ..Default::default() });
            h.click_at(p);
            let s = h.state();
            assert_eq!(s.view.selected_text(&s.grid), None, "held frame {with_held_frame}: a click, not a double click");
        }
    }

    /// Ctrl held on a link: a press past the threshold within its cell opens nothing,
    /// however its frames fall.
    #[test]
    fn ctrl_on_a_link_past_the_threshold_in_one_cell_opens_nothing_however_its_frames_fall() {
        use crate::input::{ButtonState, UiInput};
        let press = ButtonState { down: true, pressed: true, released: false };
        let held = ButtonState { down: true, pressed: false, released: false };
        let release = ButtonState { down: false, pressed: false, released: true };
        for with_held_frame in [false, true] {
            let mut g = TerminalGrid::new(20, 2);
            g.write(0, 0, "see example.com");
            g.links.push("https://example.com".into());
            for cell in &mut g.cells[4..15] {
                cell.link = 1;
            }
            let mut h = Harness::new_state(
                |ui, s: &mut (TerminalGrid, TerminalViewState, Option<u32>)| {
                    let r = ui.terminal(&s.0, &mut s.1);
                    s.2 = s.2.or(r.clicked_link);
                },
                (g, TerminalViewState::default(), None),
            );
            let rect = h.get(Role::Terminal, "Terminal").rect;
            let Vec2 { x: cw, .. } = cell_of(&mut h);
            let p = rect.min + vec2(cw * 6.5, 2.0);
            let q = p + vec2(0.0, 5.0);
            let ctrl = Modifiers::COMMAND;
            h.run(UiInput { pointer: Some(p), primary: press, modifiers: ctrl, ..Default::default() });
            if with_held_frame {
                h.run(UiInput { pointer: Some(q), primary: held, modifiers: ctrl, ..Default::default() });
            }
            h.run(UiInput { pointer: Some(q), primary: release, modifiers: ctrl, ..Default::default() });
            assert_eq!(h.state().2, None, "held frame {with_held_frame}: a drag opens no link");
        }
    }
}
