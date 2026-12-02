//! Fonts, the glyph atlas and text layout.
//!
//! Glyphs are rasterized on first use (with fontdue) at the size they're drawn and packed into
//! one alpha atlas, which the renderer uploads as it changes. Sizes are in UI points; glyphs
//! are rasterized at points × pixels-per-point so text stays sharp on high-DPI screens.

use crate::geom::{Rect, Vec2, vec2};
use std::collections::HashMap;

/// Which loaded font to use (index into `Fonts`). `FontId::DEFAULT` is the bundled Noto Sans.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontId(pub usize);

impl FontId {
    pub const DEFAULT: FontId = FontId(0);
}

/// Noto Sans Regular (SIL Open Font License 1.1, see `fonts/`).
pub const DEFAULT_FONT: &[u8] = include_bytes!("../fonts/NotoSans-Regular.ttf");

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct GlyphKey {
    font: usize,
    ch: char,
    /// Rasterized size in quarter physical pixels.
    px4: u32,
}

#[derive(Copy, Clone, Debug, Default)]
struct GlyphInfo {
    /// Atlas pixel rectangle: x0, y0, x1, y1 (empty for blank glyphs such as space).
    atlas: [u32; 4],
    /// Top-left of the bitmap relative to the pen on the baseline, in points.
    offset: Vec2,
    /// Bitmap size in points.
    size: Vec2,
}

/// The glyph atlas: an alpha bitmap with shelf packing. It doubles in size when full.
pub struct Atlas {
    size: u32,
    pixels: Vec<u8>,
    shelf_x: u32,
    shelf_y: u32,
    shelf_h: u32,
    /// Changed area since the renderer last uploaded: x0, y0, x1, y1.
    dirty: Option<[u32; 4]>,
    /// Bumped when the atlas grows (the texture must be recreated).
    generation: u32,
}

const ATLAS_START: u32 = 512;
const ATLAS_MAX: u32 = 4096;

impl Atlas {
    fn new() -> Atlas {
        // A single opaque texel at (0, 0) for solid fills that sample the atlas
        let mut pixels = vec![0u8; (ATLAS_START * ATLAS_START) as usize];
        pixels[0] = 255;
        Atlas { size: ATLAS_START, pixels, shelf_x: 2, shelf_y: 0, shelf_h: 2, dirty: Some([0, 0, ATLAS_START, ATLAS_START]), generation: 0 }
    }

    pub fn size(&self) -> u32 {
        self.size
    }
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
    pub fn generation(&self) -> u32 {
        self.generation
    }
    /// The area changed since the last call (x0, y0, x1, y1), clearing it.
    pub fn take_dirty(&mut self) -> Option<[u32; 4]> {
        self.dirty.take()
    }

    fn grow(&mut self) -> bool {
        if self.size >= ATLAS_MAX {
            return false;
        }
        let old = self.size;
        let new = old * 2;
        let mut pixels = vec![0u8; (new * new) as usize];
        for y in 0..old {
            let src = (y * old) as usize;
            let dst = (y * new) as usize;
            pixels[dst..dst + old as usize].copy_from_slice(&self.pixels[src..src + old as usize]);
        }
        self.pixels = pixels;
        self.size = new;
        self.generation += 1;
        self.dirty = Some([0, 0, new, new]);
        true
    }

    /// Room for a w × h bitmap (with a 1 px gap), or None when the atlas can't grow further.
    fn allocate(&mut self, w: u32, h: u32) -> Option<[u32; 2]> {
        loop {
            if self.shelf_x + w + 1 > self.size {
                self.shelf_y += self.shelf_h + 1;
                self.shelf_x = 0;
                self.shelf_h = 0;
            }
            if self.shelf_y + h + 1 <= self.size && w + 1 <= self.size {
                let at = [self.shelf_x, self.shelf_y];
                self.shelf_x += w + 1;
                self.shelf_h = self.shelf_h.max(h);
                return Some(at);
            }
            if !self.grow() {
                return None;
            }
        }
    }

    fn write(&mut self, at: [u32; 2], w: u32, h: u32, data: &[u8]) {
        for row in 0..h {
            let dst = ((at[1] + row) * self.size + at[0]) as usize;
            let src = (row * w) as usize;
            self.pixels[dst..dst + w as usize].copy_from_slice(&data[src..src + w as usize]);
        }
        let r = [at[0], at[1], at[0] + w, at[1] + h];
        self.dirty = Some(match self.dirty {
            Some(d) => [d[0].min(r[0]), d[1].min(r[1]), d[2].max(r[2]), d[3].max(r[3])],
            None => r,
        });
    }
}

/// Atlas changes for a renderer on another thread: the pixels of `region` (row by row), and
/// the atlas size and generation they belong to (a new generation means a new, larger atlas,
/// sent whole).
#[derive(Clone, Debug)]
pub struct AtlasUpdate {
    pub size: u32,
    pub generation: u32,
    pub region: [u32; 4],
    pub data: Vec<u8>,
}

impl Atlas {
    /// The changes since the last call, copied out (for a renderer on another thread).
    pub fn take_update(&mut self) -> Option<AtlasUpdate> {
        let r = self.take_dirty()?;
        let (w, h) = (r[2] - r[0], r[3] - r[1]);
        let mut data = Vec::with_capacity((w * h) as usize);
        for y in r[1]..r[3] {
            let s = (y * self.size + r[0]) as usize;
            data.extend_from_slice(&self.pixels[s..s + w as usize]);
        }
        Some(AtlasUpdate { size: self.size, generation: self.generation, region: r, data })
    }
}

/// One glyph of laid-out text.
#[derive(Copy, Clone, Debug)]
pub struct PlacedGlyph {
    /// Where to draw it, relative to the text's top-left, in points.
    pub rect: Rect,
    /// Atlas pixel rectangle (x0, y0, x1, y1).
    pub atlas: [u32; 4],
}

/// One line of laid-out text.
#[derive(Clone, Debug)]
pub struct Row {
    /// Top of the line, relative to the text's top-left.
    pub y: f32,
    /// Index of the row's first character (in chars, not bytes).
    pub char_start: usize,
    /// x of every character boundary on the row, from its first character to past its last
    /// (`len = chars on the row + 1`).
    pub x: Vec<f32>,
}

/// Laid-out text, ready to draw.
#[derive(Clone, Debug)]
pub struct Galley {
    pub glyphs: Vec<PlacedGlyph>,
    pub rows: Vec<Row>,
    pub size: Vec2,
    pub line_height: f32,
}

impl Galley {
    /// The character index nearest to point `p` (relative to the text's top-left).
    pub fn char_at(&self, p: Vec2) -> usize {
        let row = self
            .rows
            .iter()
            .rposition(|r| p.y >= r.y)
            .unwrap_or(0);
        let r = &self.rows[row];
        let mut best = 0;
        for (i, x) in r.x.iter().enumerate() {
            if (x - p.x).abs() < (r.x[best] - p.x).abs() {
                best = i;
            }
        }
        r.char_start + best
    }

    /// Top-left of the caret before character `index`.
    pub fn caret_pos(&self, index: usize) -> Vec2 {
        for r in self.rows.iter().rev() {
            if index >= r.char_start {
                let i = (index - r.char_start).min(r.x.len() - 1);
                return vec2(r.x[i], r.y);
            }
        }
        Vec2::ZERO
    }
}

/// Loaded fonts and the shared glyph atlas.
pub struct Fonts {
    fonts: Vec<fontdue::Font>,
    glyphs: HashMap<GlyphKey, GlyphInfo>,
    atlas: Atlas,
    pixels_per_point: f32,
}

impl Fonts {
    /// The bundled Noto Sans as `FontId::DEFAULT`.
    pub fn new() -> Fonts {
        let mut f = Fonts { fonts: Vec::new(), glyphs: HashMap::new(), atlas: Atlas::new(), pixels_per_point: 1.0 };
        f.add_font(DEFAULT_FONT).expect("the bundled font loads");
        f
    }

    /// Loads a TTF or OTF font.
    pub fn add_font(&mut self, bytes: &[u8]) -> Result<FontId, String> {
        let font = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).map_err(|e| e.to_string())?;
        self.fonts.push(font);
        Ok(FontId(self.fonts.len() - 1))
    }

    pub fn atlas(&self) -> &Atlas {
        &self.atlas
    }
    pub fn atlas_mut(&mut self) -> &mut Atlas {
        &mut self.atlas
    }

    /// Screen pixels per UI point. Changing it re-rasterizes glyphs as they're next used.
    pub fn set_pixels_per_point(&mut self, ppp: f32) {
        if (ppp - self.pixels_per_point).abs() > 1e-4 {
            self.pixels_per_point = ppp;
            self.glyphs.clear();
        }
    }

    /// Height of a line of text at `size` points.
    pub fn line_height(&self, font: FontId, size: f32) -> f32 {
        let f = &self.fonts[font.0.min(self.fonts.len() - 1)];
        f.horizontal_line_metrics(size).map(|m| m.new_line_size).unwrap_or(size * 1.2)
    }

    fn glyph(&mut self, font: usize, ch: char, size: f32) -> GlyphInfo {
        let px = size * self.pixels_per_point;
        let key = GlyphKey { font, ch, px4: (px * 4.0).round() as u32 };
        if let Some(g) = self.glyphs.get(&key) {
            return *g;
        }
        let (m, bitmap) = self.fonts[font].rasterize(ch, key.px4 as f32 / 4.0);
        let ppp = self.pixels_per_point;
        let mut info = GlyphInfo {
            atlas: [0; 4],
            offset: vec2(m.xmin as f32 / ppp, -(m.ymin as f32 + m.height as f32) / ppp),
            size: vec2(m.width as f32 / ppp, m.height as f32 / ppp),
        };
        if m.width > 0 && m.height > 0 {
            match self.atlas.allocate(m.width as u32, m.height as u32) {
                Some(at) => {
                    self.atlas.write(at, m.width as u32, m.height as u32, &bitmap);
                    info.atlas = [at[0], at[1], at[0] + m.width as u32, at[1] + m.height as u32];
                }
                None => info.size = Vec2::ZERO,
            }
        }
        self.glyphs.insert(key, info);
        info
    }

    /// Lays out `text` at `size` points, wrapping at `wrap_width` when given. `\n` always breaks.
    pub fn layout(&mut self, text: &str, font: FontId, size: f32, wrap_width: Option<f32>) -> Galley {
        let fi = font.0.min(self.fonts.len() - 1);
        let (ascent, line_height) = self.fonts[fi]
            .horizontal_line_metrics(size)
            .map(|m| (m.ascent, m.new_line_size))
            .unwrap_or((size * 0.8, size * 1.2));
        let chars: Vec<char> = text.chars().collect();
        // Advances first, so wrapping can measure words
        // (kerning with the previous character is part of each advance; `kern` keeps it apart so
        // a row's first character can drop it)
        let mut advance = Vec::with_capacity(chars.len());
        let mut kern = Vec::with_capacity(chars.len());
        for (i, &c) in chars.iter().enumerate() {
            let a = if c == '\n' { 0.0 } else { self.fonts[fi].metrics(c, size).advance_width };
            let k = if i > 0 { self.fonts[fi].horizontal_kern(chars[i - 1], c, size).unwrap_or(0.0) } else { 0.0 };
            advance.push(a + k);
            kern.push(k);
        }
        // Row breaks: hard at '\n', soft before a word that would overflow
        let mut rows: Vec<(usize, usize)> = Vec::new(); // [start, end) in chars, end excludes '\n'
        let mut start = 0;
        let mut x = 0.0;
        let mut last_space: Option<usize> = None;
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '\n' {
                rows.push((start, i));
                start = i + 1;
                x = 0.0;
                last_space = None;
                i += 1;
                continue;
            }
            if let Some(w) = wrap_width {
                if x + advance[i] > w && i > start && c != ' ' {
                    let brk = match last_space {
                        Some(s) if s > start => s + 1,
                        _ => i,
                    };
                    rows.push((start, brk));
                    start = brk;
                    x = advance[start..i].iter().sum();
                    last_space = None;
                    // re-check this char on the new row
                    if x + advance[i] > w && i > start {
                        continue;
                    }
                }
            }
            if c == ' ' {
                last_space = Some(i);
            }
            x += advance[i];
            i += 1;
        }
        rows.push((start, chars.len()));

        let mut glyphs = Vec::new();
        let mut out_rows = Vec::new();
        let mut width: f32 = 0.0;
        for (ri, &(s, e)) in rows.iter().enumerate() {
            let y = ri as f32 * line_height;
            let mut xs = Vec::with_capacity(e - s + 1);
            let mut x = 0.0;
            for (j, c) in chars.iter().enumerate().take(e).skip(s) {
                xs.push(x);
                let adv = if j == s { advance[j] - kern[j] } else { advance[j] };
                if !c.is_whitespace() {
                    let g = self.glyph(fi, *c, size);
                    if g.size.x > 0.0 {
                        let min = vec2(x + g.offset.x, y + ascent + g.offset.y);
                        glyphs.push(PlacedGlyph { rect: Rect::from_min_size(min, g.size), atlas: g.atlas });
                    }
                }
                x += adv;
            }
            xs.push(x);
            // Trailing spaces at a soft break don't count toward the width
            let mut w = x;
            let mut k = e;
            while k > s && chars[k - 1] == ' ' {
                k -= 1;
                w = xs[k - s];
            }
            width = width.max(w);
            out_rows.push(Row { y, char_start: s, x: xs });
        }
        Galley { glyphs, size: vec2(width, rows.len() as f32 * line_height), rows: out_rows, line_height }
    }

    /// Width and height of `text` on one line.
    pub fn measure(&mut self, text: &str, font: FontId, size: f32) -> Vec2 {
        self.layout(text, font, size, None).size
    }
}

impl Default for Fonts {
    fn default() -> Self {
        Fonts::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_out_and_wraps() {
        let mut f = Fonts::new();
        let one = f.layout("hello world", FontId::DEFAULT, 14.0, None);
        assert_eq!(one.rows.len(), 1);
        assert!(one.size.x > 40.0 && one.size.x < 120.0, "{}", one.size.x);
        let wrapped = f.layout("hello world", FontId::DEFAULT, 14.0, Some(one.size.x * 0.7));
        assert_eq!(wrapped.rows.len(), 2);
        assert_eq!(wrapped.rows[1].char_start, 6, "breaks after the space");
        let lines = f.layout("a\nbc", FontId::DEFAULT, 14.0, None);
        assert_eq!(lines.rows.len(), 2);
        assert_eq!(lines.rows[1].char_start, 2);
    }

    #[test]
    fn carets_follow_characters() {
        let mut f = Fonts::new();
        let g = f.layout("abc", FontId::DEFAULT, 14.0, None);
        let x: Vec<f32> = (0..=3).map(|i| g.caret_pos(i).x).collect();
        assert!(x.windows(2).all(|w| w[1] > w[0]));
        assert_eq!(g.char_at(vec2(x[2] + 0.4, 5.0)), 2);
        assert_eq!(g.char_at(vec2(1000.0, 5.0)), 3);
    }

    #[test]
    fn glyphs_are_packed_once() {
        let mut f = Fonts::new();
        let a = f.layout("aaaa", FontId::DEFAULT, 20.0, None);
        assert_eq!(a.glyphs.len(), 4);
        assert!(a.glyphs.windows(2).all(|w| w[0].atlas == w[1].atlas));
        assert!(f.glyphs.len() == 1);
    }

    #[test]
    fn atlas_grows_when_full() {
        let mut a = Atlas::new();
        let g0 = a.generation();
        for _ in 0..300 {
            a.allocate(40, 40).expect("room");
        }
        assert!(a.generation() > g0 && a.size() > ATLAS_START);
    }
}
