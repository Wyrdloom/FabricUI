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
//!
//! Layouts are kept between frames, so text drawn every frame is laid out once.

mod atlas;
#[cfg(feature = "system-fonts")]
mod system;

pub use atlas::{Atlas, AtlasUpdate};
use fabric_font::Font;
use fabric_unicode::LineBreak;
use std::collections::HashMap;
use std::sync::Arc;

pub use fabric_geom::{Rect, Vec2, vec2};

/// Which loaded font to use (in the order they were added). `FontId::DEFAULT` is the bundled
/// Noto Sans.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontId(pub usize);

impl FontId {
    pub const DEFAULT: FontId = FontId(0);
}

/// Noto Sans Regular (SIL Open Font License 1.1, see `fonts/`).
pub const DEFAULT_FONT: &[u8] = include_bytes!("../fonts/NotoSans-Regular.ttf");

/// One glyph of laid-out text.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PlacedGlyph {
    /// Where to draw it, relative to the text's top-left, in points.
    pub rect: Rect,
    /// Atlas pixel rectangle (x0, y0, x1, y1).
    pub atlas: [u32; 4],
    /// A colour glyph (an emoji), drawn as it is rather than in the text's colour.
    pub color: bool,
}

/// One line of laid-out text.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Top of the line, relative to the text's top-left.
    pub y: f32,
    /// Index of the row's first character (in chars, not bytes).
    pub char_start: usize,
    /// x of the caret before every character on the row, from its first character, then the
    /// row's end (`len = chars on the row + 1`). In right-to-left text these run right to left.
    pub x: Vec<f32>,
    /// Where each character on the row is drawn: its left and right x, whatever its direction.
    pub spans: Vec<[f32; 2]>,
}

/// Laid-out text, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct Galley {
    pub glyphs: Vec<PlacedGlyph>,
    pub rows: Vec<Row>,
    pub size: Vec2,
    pub line_height: f32,
}

impl Galley {
    /// The character index nearest to point `p` (relative to the text's top-left).
    pub fn char_at(&self, p: Vec2) -> usize {
        let row = self.rows.iter().rposition(|r| p.y >= r.y).unwrap_or(0);
        let r = &self.rows[row];
        let mut best = 0;
        for (i, x) in r.x.iter().enumerate() {
            if (x - p.x).abs() < (r.x[best] - p.x).abs() {
                best = i;
            }
        }
        r.char_start + best
    }

    /// Where characters `start..end` are drawn, as rectangles to highlight a selection: one or
    /// more per row, since right-to-left text beside left-to-right can split a selection into
    /// separate spans on screen.
    pub fn selection_rects(&self, start: usize, end: usize) -> Vec<Rect> {
        let mut out = Vec::new();
        for row in &self.rows {
            let (rs, re) = (row.char_start, row.char_start + row.spans.len());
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
            out.extend(merged.into_iter().filter(|m| m[1] > m[0]).map(|m| Rect::from_min_max(vec2(m[0], row.y), vec2(m[1], row.y + self.line_height))));
        }
        out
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

struct Face {
    font: Arc<Font>,
    /// Per point of font size.
    ascent: f32,
    line_height: f32,
    scale: f32,
}

impl Face {
    fn new(font: Arc<Font>) -> Face {
        let m = font.line_metrics();
        let em = font.units_per_em() as f32;
        let line_height = (m.ascent + m.descent + m.line_gap) / em;
        Face { ascent: m.ascent / em, line_height: if line_height > 0.0 { line_height } else { 1.2 }, scale: 1.0 / em, font }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct GlyphKey {
    face: usize,
    glyph: u16,
    /// Size in 1/64 pixels.
    px64: u32,
    /// Quarter pixel of horizontal offset, 0 to 3.
    bin: u8,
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

#[derive(Clone, PartialEq, Eq, Hash)]
struct LayoutKey {
    text: String,
    font: usize,
    size: u32,
    wrap: Option<u32>,
}

/// Layouts kept between frames. Two generations: one not used for a whole generation is
/// dropped.
struct LayoutCache {
    recent: HashMap<LayoutKey, Galley>,
    older: HashMap<LayoutKey, Galley>,
    /// Roughly how many bytes `recent` holds.
    recent_bytes: usize,
    /// Roughly how much a generation may hold, and one layout be and still be kept.
    budget: usize,
    one: usize,
}

impl Default for LayoutCache {
    fn default() -> Self {
        LayoutCache { recent: HashMap::new(), older: HashMap::new(), recent_bytes: 0, budget: LAYOUT_CACHE_BYTES, one: LAYOUT_CACHE_ONE }
    }
}

/// Roughly how much a generation of the cache may hold, and the most one layout may be and still
/// be kept (a layout of a long document being edited is made anew each time rather than kept).
const LAYOUT_CACHE_BYTES: usize = 16 << 20;
const LAYOUT_CACHE_ONE: usize = 1 << 20;

/// Roughly how many bytes a layout and its key take.
fn layout_bytes(key: &LayoutKey, g: &Galley) -> usize {
    let rows: usize = g.rows.iter().map(|r| r.x.len() * 4 + r.spans.len() * 8 + 48).sum();
    key.text.len() + g.glyphs.len() * std::mem::size_of::<PlacedGlyph>() + rows + 64
}

impl LayoutCache {
    fn get(&mut self, key: &LayoutKey) -> Option<Galley> {
        if let Some(g) = self.recent.get(key) {
            return Some(g.clone());
        }
        let g = self.older.remove(key)?;
        self.insert(key.clone(), g.clone());
        Some(g)
    }
    fn insert(&mut self, key: LayoutKey, g: Galley) {
        let bytes = layout_bytes(&key, &g);
        if bytes > self.one {
            return;
        }
        if self.recent_bytes + bytes > self.budget {
            self.older = std::mem::take(&mut self.recent);
            self.recent_bytes = 0;
        }
        self.recent_bytes += bytes;
        self.recent.insert(key, g);
    }
    fn clear(&mut self) {
        self.recent.clear();
        self.older.clear();
        self.recent_bytes = 0;
    }
}

/// Loaded fonts, the shared glyph atlas, and laid-out text kept between frames.
pub struct Fonts {
    /// Every font in use: those added (in `ids`), then system fonts loaded for fallback.
    faces: Vec<Face>,
    ids: Vec<usize>,
    glyphs: HashMap<GlyphKey, GlyphInfo>,
    atlas: Atlas,
    pixels_per_point: f32,
    layouts: LayoutCache,
    /// The face each character is drawn from, for each font asked for.
    fallback: HashMap<(usize, String, bool), usize>,
    system_on: bool,
    #[cfg(feature = "system-fonts")]
    system: Option<system::SystemFonts>,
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

fn is_regional_indicator(c: char) -> bool {
    (0x1F1E6..=0x1F1FF).contains(&(c as u32))
}

fn is_space(c: char) -> bool {
    c.is_whitespace() && c != '\u{00A0}' && c != '\u{202F}'
}

/// A run of characters drawn with one face, in one direction (and script).
struct Run {
    start: usize,
    end: usize,
    face: usize,
    level: u8,
    script: fabric_font::Tag,
}

/// A glyph placed in a paragraph: its cluster (a paragraph char index), run and position.
struct Shaped {
    face: usize,
    glyph: fabric_shape::Glyph,
    cluster: usize,
    run: usize,
}

impl Fonts {
    /// The bundled Noto Sans as `FontId::DEFAULT`.
    pub fn new() -> Fonts {
        let mut f = Fonts {
            faces: Vec::new(),
            ids: Vec::new(),
            glyphs: HashMap::new(),
            atlas: Atlas::new(),
            pixels_per_point: 1.0,
            layouts: LayoutCache::default(),
            fallback: HashMap::new(),
            system_on: cfg!(feature = "system-fonts"),
            #[cfg(feature = "system-fonts")]
            system: None,
        };
        f.add_font(DEFAULT_FONT).expect("the bundled font loads");
        f
    }

    /// Whether the system's fonts fill in characters the loaded fonts don't have (on by
    /// default with the `system-fonts` feature, which is needed for it). Off, text is drawn
    /// the same on every machine, with a box for what's missing.
    pub fn set_system_fonts(&mut self, on: bool) {
        self.system_on = on && cfg!(feature = "system-fonts");
        self.fallback.clear();
        self.layouts.clear();
    }

    /// Loads a TTF or OTF font (the first of a collection). It's also used for characters
    /// other fonts don't have.
    pub fn add_font(&mut self, bytes: &[u8]) -> Result<FontId, String> {
        let font = Font::from_bytes(bytes, 0).map_err(|e| e.to_string())?;
        self.faces.push(Face::new(Arc::new(font)));
        self.ids.push(self.faces.len() - 1);
        self.fallback.clear();
        self.layouts.clear();
        Ok(FontId(self.ids.len() - 1))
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
            self.layouts.clear();
        }
    }

    fn face_of(&self, font: FontId) -> usize {
        self.ids[font.0.min(self.ids.len() - 1)]
    }

    /// Height of a line of text at `size` points.
    pub fn line_height(&self, font: FontId, size: f32) -> f32 {
        self.faces[self.face_of(font)].line_height * size
    }

    /// The face to draw a cluster (a letter and the marks, joiners and selectors with it) with
    /// when `primary` is asked for: one that has all of it if one does, else one with its first
    /// character.
    fn face_for(&mut self, primary: usize, cluster: &[char], emoji: bool) -> usize {
        let key = (primary, cluster.iter().collect::<String>(), emoji);
        if let Some(&f) = self.fallback.get(&key) {
            return f;
        }
        // Joiners and selectors needn't be in a font; everything else in the cluster must be
        let needed: Vec<char> = cluster.iter().copied().filter(|&c| !matches!(c as u32, 0x200C | 0x200D | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF)).collect();
        let base = cluster[0];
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
        // were loaded before
        let candidates: Vec<usize> = if self.system_on { (0..self.faces.len()).collect() } else { self.ids.clone() };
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
        if (found.is_none() || (cfg!(feature = "color") && emoji && found.is_some_and(|f| !colour(&self.faces[f])))) && self.system_on {
            let system = self.system.get_or_insert_with(system::SystemFonts::load);
            if let Some(font) = system.find(base, emoji, cfg!(feature = "color")) {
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
        }
        // None has it all: one with its first character, the letter the marks are on
        if found.is_none() && has(&self.faces[primary]) {
            found = Some(primary);
        }
        if found.is_none() {
            found = candidates.iter().copied().find(|&i| has(&self.faces[i]));
        }
        let f = found.unwrap_or(primary);
        self.fallback.insert(key, f);
        f
    }

    /// Lays out `text` at `size` points, wrapping at `wrap_width` when given. `\n` always breaks.
    pub fn layout(&mut self, text: &str, font: FontId, size: f32, wrap_width: Option<f32>) -> Galley {
        let key = LayoutKey { text: text.to_string(), font: font.0, size: size.to_bits(), wrap: wrap_width.map(f32::to_bits) };
        if let Some(g) = self.layouts.get(&key) {
            return g;
        }
        // A full atlas starting again partway through leaves glyphs placed before it pointing
        // at places now drawn over: the text is laid out again, into the fresh atlas
        let generation = self.atlas.generation();
        let mut galley = self.lay_out(text, font, size, wrap_width);
        if self.atlas.generation() != generation {
            let again = self.atlas.generation();
            galley = self.lay_out(text, font, size, wrap_width);
            if self.atlas.generation() != again {
                // Even a fresh atlas can't hold it all: drawn as it is, never kept
                return galley;
            }
        }
        self.layouts.insert(key, galley.clone());
        galley
    }

    /// Width and height of `text` on one line.
    pub fn measure(&mut self, text: &str, font: FontId, size: f32) -> Vec2 {
        self.layout(text, font, size, None).size
    }

    fn lay_out(&mut self, text: &str, font: FontId, size: f32, wrap_width: Option<f32>) -> Galley {
        let primary = self.face_of(font);
        let line_height = self.faces[primary].line_height * size;
        let ascent = self.faces[primary].ascent * size;
        let mut glyphs = Vec::new();
        let mut rows = Vec::new();
        let mut width: f32 = 0.0;
        let mut char_offset = 0;
        for paragraph in text.split('\n') {
            let chars: Vec<char> = paragraph.chars().collect();
            self.paragraph(&chars, char_offset, primary, size, wrap_width, line_height, ascent, &mut glyphs, &mut rows, &mut width);
            char_offset += chars.len() + 1;
        }
        let height = rows.len() as f32 * line_height;
        Galley { glyphs, rows, size: vec2(width, height), line_height }
    }

    #[allow(clippy::too_many_arguments)]
    fn paragraph(&mut self, chars: &[char], char_offset: usize, primary: usize, size: f32, wrap: Option<f32>, line_height: f32, ascent: f32, glyphs_out: &mut Vec<PlacedGlyph>, rows: &mut Vec<Row>, width: &mut f32) {
        let n = chars.len();
        if n == 0 {
            rows.push(Row { y: rows.len() as f32 * line_height, char_start: char_offset, x: vec![0.0], spans: Vec::new() });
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

        // Each cluster's face
        let mut faces = vec![primary; n];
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
            let f = if is_space(c) || c.is_control() { primary } else { self.face_for(primary, &chars[start..end], emoji) };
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

        // Runs: one face, level and script each, never splitting a cluster
        let mut runs: Vec<Run> = Vec::new();
        for k in 0..n {
            let same = runs.last().is_some_and(|r: &Run| cluster_of[k] != k || (r.face == faces[k] && r.level == levels[k] && r.script == scripts[k]));
            if same {
                runs.last_mut().unwrap().end = k + 1;
            } else {
                runs.push(Run { start: k, end: k + 1, face: faces[k], level: levels[k], script: scripts[k] });
            }
        }

        // Shape each run
        let mut shaped: Vec<Shaped> = Vec::new();
        for (r, run) in runs.iter().enumerate() {
            #[cfg(feature = "bidi")]
            let run_chars: Vec<char> = chars[run.start..run.end].iter().map(|&c| if run.level % 2 == 1 { fabric_unicode::mirror(c).unwrap_or(c) } else { c }).collect();
            #[cfg(not(feature = "bidi"))]
            let run_chars: Vec<char> = chars[run.start..run.end].to_vec();
            let face = &self.faces[run.face];
            let scale = face.scale * size;
            // Marks attach to glyphs of their run: their indexes become indexes into `shaped`
            let first = shaped.len();
            for mut g in fabric_shape::shape(&face.font, &run_chars, run.script, run.level % 2 == 1) {
                g.advance *= scale;
                g.x_offset *= scale;
                g.y_offset *= scale;
                g.attach = g.attach.map(|(base, dx, dy)| (first + base, dx * scale, dy * scale));
                let cluster = cluster_of[run.start + g.cluster];
                shaped.push(Shaped { face: run.face, cluster, run: r, glyph: g });
            }
        }

        // Control characters aren't drawn (a font has no glyph for them, so its box would be):
        // a tab takes the room of four spaces, the others none
        let tab = {
            let face = &self.faces[primary];
            face.font.advance(face.font.glyph_index(' ')) * face.scale * size * 4.0
        };
        for s in shaped.iter_mut() {
            let c = chars[s.cluster];
            if c.is_control() {
                s.glyph.hidden = true;
                s.glyph.advance = if c == '\t' { tab } else { 0.0 };
            }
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
            let (a, b) = (chars[i - 1], chars[i]);
            if is_space(a) && !is_space(b) {
                return true;
            }
            let (la, lb) = (fabric_unicode::line_break(a), fabric_unicode::line_break(b));
            (la == LineBreak::Ideographic || lb == LineBreak::Ideographic) && lb != LineBreak::NoStart && !is_space(b)
        };
        let mut lines: Vec<(usize, usize)> = Vec::new();
        let mut start = 0;
        let mut x = 0.0;
        let mut i = 0;
        while i < n {
            if let Some(w) = wrap
                && x + advance[i] > w
                && i > start
                && !is_space(chars[i])
                && cluster_of[i] == i
                && glyph_starts[i]
            {
                let brk = (start + 1..=i).rev().find(|&b| can_break_before(b)).unwrap_or(i);
                lines.push((start, brk));
                start = brk;
                x = advance[start..i].iter().sum();
                continue;
            }
            x += advance[i];
            i += 1;
        }
        lines.push((start, n));

        // Each line in visual order: its runs ordered by level, right-to-left runs reversed.
        // Glyphs come in their characters' order, so each line's are the next ones along: only
        // they are looked at, keeping long paragraphs at narrow widths quick.
        let ppp = self.pixels_per_point;
        let mut next_glyph = 0;
        for &(s, e) in &lines {
            let y = rows.len() as f32 * line_height;
            let baseline = y + ascent;
            let g0 = next_glyph;
            while next_glyph < shaped.len() && shaped[next_glyph].cluster < e {
                next_glyph += 1;
            }
            let line = g0..next_glyph;
            // Each character's level on this line: trailing spaces go back to the paragraph's level
            #[cfg(feature = "bidi")]
            let line_levels: Vec<u8> = match &bidi {
                Some(p) => fabric_bidi::line_levels(chars, p, s..e),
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
            let mut pen = 0.0;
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
            let mut extents: HashMap<usize, (f32, f32, bool)> = HashMap::new();
            for k in line.clone() {
                let g = &shaped[k];
                if g.glyph.attach.is_some() || g.glyph.hidden {
                    continue;
                }
                let rtl = level_of(k) % 2 == 1;
                let (a, b) = (x_of[k - g0], x_of[k - g0] + g.glyph.advance);
                let entry = extents.entry(g.cluster).or_insert((a, b, rtl));
                entry.0 = entry.0.min(a);
                entry.1 = entry.1.max(b);
            }
            let mut last_trailing = 0.0;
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
                let count = (group_end - c) as f32;
                match extents.get(&c) {
                    Some(&(a, b, rtl)) => {
                        let at = |f: f32| if rtl { b - (b - a) * f } else { a + (b - a) * f };
                        for k in 0..group_end - c {
                            let (lead, trail) = (at(k as f32 / count), at((k + 1) as f32 / count));
                            x_caret.push(lead);
                            spans.push([lead.min(trail), lead.max(trail)]);
                        }
                        last_trailing = if rtl { a } else { b };
                    }
                    None => {
                        for _ in c..group_end {
                            x_caret.push(last_trailing);
                            spans.push([last_trailing, last_trailing]);
                        }
                    }
                }
                c = group_end;
            }
            x_caret.push(last_trailing);
            // The line's width, without trailing spaces
            let mut row_width: f32 = 0.0;
            for k in line.clone() {
                let g = &shaped[k];
                if !(s..e).contains(&g.cluster) || is_space(chars[g.cluster]) {
                    continue;
                }
                row_width = row_width.max(x_of[k - g0] + g.glyph.advance);
            }
            *width = width.max(row_width);
            rows.push(Row { y, char_start: char_offset + s, x: x_caret, spans });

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
                let info = self.glyph(GlyphKey { face: g.face, glyph: g.glyph.id, px64: (size * ppp * 64.0).round() as u32, bin });
                if info.width == 0 || info.height == 0 {
                    continue;
                }
                let base_px = (gy * ppp).round();
                let min = vec2((whole + info.left as f32) / ppp, (base_px - info.top as f32) / ppp);
                let rect = Rect::from_min_size(min, vec2(info.width as f32 / ppp, info.height as f32 / ppp));
                glyphs_out.push(PlacedGlyph { rect, atlas: info.atlas, color: info.color });
            }
        }
    }

    fn glyph(&mut self, key: GlyphKey) -> GlyphInfo {
        if let Some(g) = self.glyphs.get(&key) {
            return *g;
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
        if image.is_none()
            && let Some(m) = font.rasterize(key.glyph, ppem, shift)
        {
            let rgba = m.data.iter().flat_map(|&a| [255, 255, 255, a]).collect();
            image = Some((m.left, m.top, m.width, m.height, rgba));
        }
        // A full atlas starts again: every glyph is drawn anew into it as it's next used, and
        // the layouts holding the old places are dropped
        let place = |atlas: &mut Atlas, w: u32, h: u32| atlas.allocate(w, h);
        let mut at = None;
        if let Some((_, _, w, h, _)) = &image
            && *w > 0
            && *h > 0
        {
            at = place(&mut self.atlas, *w, *h);
            if at.is_none() {
                self.atlas.reset();
                self.glyphs.clear();
                self.layouts.clear();
                at = place(&mut self.atlas, *w, *h);
            }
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
        info
    }

    #[cfg(test)]
    fn face_count(&self) -> usize {
        self.faces.len()
    }
}

#[cfg(test)]
mod tests;
