//! # Fabric Font
//!
//! Reads TrueType and OpenType fonts (one font or a collection) and rasterizes their glyphs,
//! for Fabric UI's text. It has no dependencies: everything from the table directory to the
//! coverage masks is here.
//!
//! - **Outlines:** TrueType (`glyf`, composite glyphs included) and CFF (`CFF `, CID-keyed
//!   CJK fonts included).
//! - **Characters to glyphs:** `cmap` formats 0, 4, 6 and 12.
//! - **Metrics:** `head`, `hhea`, `hmtx`, and kerning pairs from `kern`. Layout tables
//!   (`GSUB`, `GPOS`, `GDEF`) are handed to the shaper with [`Font::table`].
//! - **Rasterizing:** exact-area coverage, at fractions of a pixel across.
//! - **Colour glyphs** (the `color` feature): `CBDT`, `sbix` and `COLR` v0.
//!
//! [`sfnt`] also reads names and styles from tables read on their own, so a list of the
//! system's fonts needs only a few kilobytes of each file.

mod cff;
mod cmap;
#[cfg(feature = "color")]
mod color;
mod outline;
mod raster;
mod reader;
pub mod sfnt;
mod zones;

pub use cmap::Cmap;
#[cfg(feature = "color")]
pub use color::ColorImage;
pub use outline::{Outline, Segment};
pub use raster::{FillRule, Mask, rasterize, rasterize_filled};
pub use sfnt::{FaceInfo, MacStyle, Tag, face_info, font_count, mac_style};

use reader::{i16_at, u16_at, u32_at};
use std::sync::Arc;

/// Why a font couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontError {
    /// Not a TrueType or OpenType font (or no font `index` in the collection).
    NotAFont,
    /// A table the font must have is missing or too short.
    MissingTable(&'static str),
}

impl std::fmt::Display for FontError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FontError::NotAFont => write!(f, "not a TrueType or OpenType font"),
            FontError::MissingTable(t) => write!(f, "the font has no usable {t} table"),
        }
    }
}

/// Where a font's ascent, descent and line gap leave lines, in font units.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct LineMetrics {
    pub ascent: f32,
    /// Below the baseline, as a positive number.
    pub descent: f32,
    pub line_gap: f32,
}

/// A font, read from its file's data (shared, so a collection's faces share one copy).
#[derive(Clone)]
pub struct Font {
    data: Arc<[u8]>,
    /// The table directory sorted by tag, with the first record of each tag only, so a table is
    /// found in as many steps as the count's bits however many records the font lists.
    tables: Vec<sfnt::TableRecord>,
    units_per_em: u16,
    glyph_count: u16,
    metrics: LineMetrics,
    h_metrics: u16,
    long_loca: bool,
    cmap: Option<Cmap>,
    /// Where the CFF table's parts are, read once rather than for each glyph.
    cff: Option<cff::Layout>,
    /// Where the `kern` table's horizontal format 0 subtables are.
    kern: Vec<usize>,
    info: FaceInfo,
    /// Its overshoot zones, read from its letters the first time a glyph is drawn.
    zones: std::sync::OnceLock<zones::Zones>,
}

/// The most `kern` subtables a font is kerned from: fonts have one or a few, and each is looked
/// in for every pair of glyphs.
const MAX_KERN_TABLES: usize = 64;

/// Where `kern`'s horizontal format 0 subtables are (as many as `MAX_KERN_TABLES`).
fn kern_subtables(kern: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    if u16_at(kern, 0) != Some(0) {
        return out;
    }
    let tables = u16_at(kern, 2).unwrap_or(0);
    let mut at = 4;
    for _ in 0..tables {
        let (Some(length), Some(coverage)) = (u16_at(kern, at + 2), u16_at(kern, at + 4)) else { break };
        // Format 0, horizontal, not cross-stream
        if coverage >> 8 == 0 && coverage & 0x05 == 0x01 {
            out.push(at);
        }
        // A length shorter than its header can't lead to the next one
        if out.len() == MAX_KERN_TABLES || length < 14 {
            break;
        }
        at += length as usize;
    }
    out
}

#[cfg(test)]
thread_local! {
    static TABLE_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The table records this thread has compared, looking tables up.
#[cfg(test)]
fn table_steps() -> usize {
    TABLE_STEPS.with(|s| s.get())
}

/// Table `tag`'s record in `tables` (sorted by tag, one record a tag).
fn find_table(tables: &[sfnt::TableRecord], tag: Tag) -> Option<&sfnt::TableRecord> {
    let i = tables
        .binary_search_by(|t| {
            #[cfg(test)]
            TABLE_STEPS.with(|s| s.set(s.get() + 1));
            t.tag.cmp(&tag)
        })
        .ok()?;
    tables.get(i)
}

impl std::fmt::Debug for Font {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Font({} {})", self.info.family, self.info.style)
    }
}

impl Font {
    /// Font `index` of `data` (0 for a file holding one font).
    pub fn new(data: Arc<[u8]>, index: u32) -> Result<Font, FontError> {
        let offset = sfnt::font_offset(&data, index).ok_or(FontError::NotAFont)?;
        let mut tables = sfnt::table_directory(&data, offset).ok_or(FontError::NotAFont)?;
        // A stable sort keeps the first record of a tag first, which is the one a font is read by
        tables.sort_by_key(|t| t.tag);
        tables.dedup_by_key(|t| t.tag);
        let table = |tag: Tag| -> Option<&[u8]> { find_table(&tables, tag)?.bytes(&data) };
        let head = table(*b"head").ok_or(FontError::MissingTable("head"))?;
        let units_per_em = u16_at(head, 18).filter(|&u| u > 0).ok_or(FontError::MissingTable("head"))?;
        let long_loca = i16_at(head, 50) == Some(1);
        let glyph_count = table(*b"maxp").and_then(|m| u16_at(m, 4)).ok_or(FontError::MissingTable("maxp"))?;
        let hhea = table(*b"hhea").ok_or(FontError::MissingTable("hhea"))?;
        let metrics = LineMetrics { ascent: i16_at(hhea, 4).unwrap_or(0) as f32, descent: -(i16_at(hhea, 6).unwrap_or(0) as f32), line_gap: i16_at(hhea, 8).unwrap_or(0) as f32 };
        let h_metrics = u16_at(hhea, 34).unwrap_or(0);
        let cmap = table(*b"cmap").and_then(Cmap::parse);
        let cff = table(*b"CFF ").and_then(cff::Layout::parse);
        let kern = table(*b"kern").map(kern_subtables).unwrap_or_default();
        let mut info = face_info(table(*b"name").unwrap_or(&[]), table(*b"OS/2"));
        if table(*b"OS/2").is_none() {
            // Without OS/2, `head`'s macStyle says bold and italic (its names may not)
            let style = mac_style(head);
            info.italic |= style.italic;
            if style.bold {
                info.weight = info.weight.max(700);
            }
        }
        let font = Font { data: data.clone(), tables: tables.clone(), units_per_em, glyph_count, metrics, h_metrics, long_loca, cmap, cff, kern, info, zones: std::sync::OnceLock::new() };
        Ok(font)
    }

    /// Reads a font from bytes (copied).
    pub fn from_bytes(bytes: &[u8], index: u32) -> Result<Font, FontError> {
        Font::new(Arc::from(bytes), index)
    }

    /// Table `tag`'s bytes.
    pub fn table(&self, tag: Tag) -> Option<&[u8]> {
        find_table(&self.tables, tag)?.bytes(&self.data)
    }

    pub fn info(&self) -> &FaceInfo {
        &self.info
    }
    pub fn units_per_em(&self) -> u16 {
        self.units_per_em
    }
    pub fn glyph_count(&self) -> u16 {
        self.glyph_count
    }
    pub fn line_metrics(&self) -> LineMetrics {
        self.metrics
    }

    /// The glyph drawing `c`, or 0 (the "missing" glyph).
    pub fn glyph_index(&self, c: char) -> u16 {
        self.cmap.as_ref().map_or(0, |m| m.glyph(c))
    }

    /// How far the pen moves after glyph `glyph`, in font units.
    pub fn advance(&self, glyph: u16) -> f32 {
        let Some(hmtx) = self.table(*b"hmtx") else { return 0.0 };
        let i = glyph.min(self.h_metrics.saturating_sub(1)) as usize;
        u16_at(hmtx, i * 4).unwrap_or(0) as f32
    }

    /// The `kern` table's adjustment between two glyphs, in font units (fonts with only `GPOS`
    /// kerning leave it to the shaper).
    pub fn kern(&self, left: u16, right: u16) -> f32 {
        let Some(kern) = self.table(*b"kern") else { return 0.0 };
        let key = ((left as u32) << 16) | right as u32;
        let mut total = 0.0;
        for &at in &self.kern {
            let pairs = u16_at(kern, at + 6).unwrap_or(0) as usize;
            let (mut lo, mut hi) = (0, pairs);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let Some(k) = u32_at(kern, at + 14 + mid * 6) else { break };
                match k.cmp(&key) {
                    std::cmp::Ordering::Less => lo = mid + 1,
                    std::cmp::Ordering::Greater => hi = mid,
                    std::cmp::Ordering::Equal => {
                        total += i16_at(kern, at + 18 + mid * 6).unwrap_or(0) as f32;
                        break;
                    }
                }
            }
        }
        total
    }

    /// Glyph `glyph`'s outline, in font units with y up (empty for a space).
    pub fn outline(&self, glyph: u16) -> Option<Outline> {
        self.outline_within(glyph, &mut { outline::MAX_OPS })
    }

    /// `outline`, each step reading it takes (operators, points, components) taken from
    /// `left`: None, with `left` 0, once there are none left.
    pub(crate) fn outline_within(&self, glyph: u16, left: &mut usize) -> Option<Outline> {
        if glyph >= self.glyph_count {
            return None;
        }
        if let (Some(glyf), Some(loca)) = (self.table(*b"glyf"), self.table(*b"loca")) {
            return outline::Glyf { glyf, loca, long_offsets: self.long_loca }.outline(glyph, left);
        }
        cff::Cff::new(self.table(*b"CFF ")?, self.cff.as_ref()?)?.outline(glyph, left)
    }

    /// Glyph `glyph`'s coverage at `ppem` pixels to the em, moved right by `x_shift` pixels.
    /// Round letters' overshoots under a pixel are drawn on the baseline, x-height and cap
    /// height (`fit_to_pixels`), so every letter of a line of text ends on the same pixel row.
    pub fn rasterize(&self, glyph: u16, ppem: f32, x_shift: f32) -> Option<Mask> {
        let outline = self.fit_to_pixels(&self.outline(glyph)?, ppem);
        Some(rasterize(&outline, ppem / self.units_per_em as f32, x_shift))
    }

    /// `outline` (one of this font's, in font units) as it's drawn at `ppem` pixels to the em:
    /// points where round letters reach past the baseline, the x-height or the cap height are
    /// moved to the flat letters' edge, plus that reach in whole pixels (none under a pixel), so
    /// round and flat letters end on the same pixel row. Rasterize a changed outline (synthetic
    /// bold or italic) from this.
    pub fn fit_to_pixels(&self, outline: &Outline, ppem: f32) -> Outline {
        let upm = self.units_per_em as f32;
        let zones = self.zones.get_or_init(|| zones::Zones::read(upm, |c| self.outline(self.glyph_index(c)).filter(|_| self.glyph_index(c) != 0)));
        zones.apply(outline, ppem / upm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTO: &[u8] = include_bytes!("../tests/fonts/NotoSans-test.ttf");

    #[test]
    fn a_truetype_font_is_read() {
        let f = Font::from_bytes(NOTO, 0).unwrap();
        assert_eq!((f.info().family.as_str(), f.info().style.as_str(), f.info().weight, f.info().italic), ("Noto Sans", "Regular", 400, false));
        assert_eq!(f.units_per_em(), 1000);
        let m = f.line_metrics();
        assert!(m.ascent > 1000.0 && m.descent > 200.0, "{m:?}");
        let a = f.glyph_index('a');
        assert!(a != 0 && f.glyph_index('漢') == 0);
        assert!(f.advance(a) > 400.0 && f.advance(a) < 700.0);
        assert!(f.advance(f.glyph_index(' ')) > 0.0 && f.outline(f.glyph_index(' ')).unwrap().segments.is_empty());
    }

    #[test]
    fn a_glyph_is_rasterized_inside_its_box() {
        let f = Font::from_bytes(NOTO, 0).unwrap();
        let m = f.rasterize(f.glyph_index('H'), 20.0, 0.0).unwrap();
        // H is about 14 pixels tall at 20 pixels to the em, on the baseline
        assert!((13..=16).contains(&m.top) && m.height as i32 - m.top <= 1, "{} {}", m.top, m.height);
        // Its two stems: the middle row has two dark runs
        let mid = &m.data[(m.height as usize / 4) * m.width as usize..][..m.width as usize];
        let runs = mid.windows(2).filter(|w| w[0] < 128 && w[1] >= 128).count() + usize::from(mid[0] >= 128);
        assert_eq!(runs, 2, "{mid:?}");
    }

    #[test]
    fn composite_glyphs_combine_their_parts() {
        let f = Font::from_bytes(NOTO, 0).unwrap();
        let e = f.outline(f.glyph_index('e')).unwrap();
        let accented = f.outline(f.glyph_index('é')).unwrap();
        assert!(accented.segments.len() > e.segments.len());
        assert!(accented.bounds().unwrap()[3] > e.bounds().unwrap()[3], "the accent is above the e");
    }

    #[test]
    fn a_cid_keyed_cff_font_is_read_and_drawn() {
        let f = Font::from_bytes(include_bytes!("../tests/fonts/NotoSansCJK-test.otf"), 0).unwrap();
        let g = f.glyph_index('漢');
        assert!(g != 0 && f.advance(g) == 1000.0);
        let m = f.rasterize(g, 32.0, 0.0).unwrap();
        // An ideograph fills most of its em square, with plenty of ink
        assert!(m.width >= 26 && m.height >= 26, "{}x{}", m.width, m.height);
        let ink = m.data.iter().map(|&v| v as u32).sum::<u32>() / 255;
        assert!(ink > 150 && ink < (m.width * m.height) * 3 / 4, "{ink}");
        assert!(f.rasterize(f.glyph_index('か'), 32.0, 0.0).unwrap().width > 10);
    }

    /// A font of `glyphs` glyphs with `extra` tables.
    pub(crate) fn font_with(glyphs: u16, extra: Vec<([u8; 4], Vec<u8>)>) -> Font {
        let mut head = vec![0u8; 54];
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        let mut maxp = vec![0, 0, 0x50, 0];
        maxp.extend(glyphs.to_be_bytes());
        let mut tables = vec![(*b"head", head), (*b"maxp", maxp), (*b"hhea", vec![0u8; 36])];
        tables.extend(extra);
        Font::from_bytes(&font_bytes(&tables), 0).unwrap()
    }

    /// A font file of these tables, its directory in this order.
    pub(crate) fn font_bytes(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = 0x0001_0000u32.to_be_bytes().to_vec();
        out.extend((tables.len() as u16).to_be_bytes());
        out.extend([0; 6]);
        let mut offset = 12 + 16 * tables.len();
        for (tag, data) in tables {
            out.extend(tag);
            out.extend([0; 4]);
            out.extend((offset as u32).to_be_bytes());
            out.extend((data.len() as u32).to_be_bytes());
            offset += data.len();
        }
        for (_, data) in tables {
            out.extend(data);
        }
        out
    }

    #[test]
    fn a_table_is_found_in_a_few_steps_however_many_the_directory_lists() {
        // 65,000 empty tables listed before the ones read for each glyph, then a second hmtx
        let mut head = vec![0u8; 54];
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        let mut tables: Vec<([u8; 4], Vec<u8>)> = (0..65_000u32).map(|i| ([b'z', (i >> 16) as u8, (i >> 8) as u8, i as u8], Vec::new())).collect();
        tables.extend([(*b"head", head), (*b"maxp", vec![0, 0, 0x50, 0, 0, 2]), (*b"hhea", vec![0u8; 36])]);
        tables.extend([(*b"hmtx", vec![1, 244, 0, 0]), (*b"hmtx", vec![2, 188, 0, 0])]);
        let f = Font::from_bytes(&font_bytes(&tables), 0).unwrap();
        let before = table_steps();
        // The first record of a tag is the one read, as before
        assert_eq!(f.advance(1), 500.0);
        let steps = table_steps() - before;
        assert!(steps <= 17, "{steps} records compared to find hmtx");
    }

    /// A CID-keyed CFF of one glyph (glyph 0, in font dict 0) and `fds` font dicts, each with a
    /// Private DICT `pad` bytes long, all the same bytes.
    fn cid_cff(fds: usize, pad: usize) -> Vec<u8> {
        let mut c = vec![1, 0, 4, 4, 0, 0];
        // Top DICT: CharStrings at 35, FDArray at 43, FDSelect at 41
        let mut top = Vec::new();
        for (v, op) in [(35i32, vec![17u8]), (43, vec![12, 36]), (41, vec![12, 37])] {
            top.push(29);
            top.extend(v.to_be_bytes());
            top.extend(op);
        }
        c.extend([0, 1, 1, 1, 21]);
        c.extend(&top);
        // No strings or global subroutines; one charstring (endchar); FDSelect format 0
        c.extend([0, 0, 0, 0]);
        c.extend([0, 1, 1, 1, 2, 14]);
        c.extend([0, 0]);
        let total = 43 + 3 + (fds + 1) * 4 + fds * 11 + pad;
        c.extend((fds as u16).to_be_bytes());
        c.push(4);
        for k in 0..=fds {
            c.extend((1 + 11 * k as u32).to_be_bytes());
        }
        // Each font dict: Private DICT of `pad` bytes at the end
        for _ in 0..fds {
            c.push(29);
            c.extend((pad as i32).to_be_bytes());
            c.push(29);
            c.extend(((total - pad) as i32).to_be_bytes());
            c.push(18);
        }
        c.extend(vec![139u8; pad]);
        c
    }

    #[test]
    fn a_cid_keyed_glyph_reads_only_its_own_font_dict() {
        // 200 font dicts whose Private DICTs are 20,000 bytes each: reading them all for every
        // glyph is 4 MB
        let f = font_with(1, vec![(*b"CFF ", cid_cff(200, 20_000))]);
        let before = cff::dict_bytes();
        assert_eq!(f.outline(0).map(|o| o.segments.len()), Some(0));
        let read = cff::dict_bytes() - before;
        assert!(read <= 20_000 + 100, "{read} bytes of DICTs read");
        // A Private DICT longer than any font's is passed over, not read for each glyph drawn
        let f = font_with(1, vec![(*b"CFF ", cid_cff(2, 100_000))]);
        let before = cff::dict_bytes();
        assert_eq!(f.outline(0).map(|o| o.segments.len()), Some(0));
        assert!(cff::dict_bytes() - before <= 100);
    }

    /// A TrueType font whose glyph 0 is `copies` components of glyph 1, a simple glyph of one
    /// contour of `points` points (none: a glyph with no outline, as a space has).
    fn composites(copies: usize, points: usize) -> Font {
        let mut simple = Vec::new();
        if points > 0 {
            simple.extend([0, 1, 0, 0, 0, 0, 0, 10, 0, 10]);
            simple.extend((points as u16 - 1).to_be_bytes());
            simple.extend([0, 0]);
            simple.extend(vec![0x01 | 0x02 | 0x04 | 0x10 | 0x20; points]);
            simple.extend(vec![1; 2 * points]);
            simple.resize(simple.len().next_multiple_of(2), 0);
        }
        let mut composite = vec![0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 0];
        for k in 0..copies {
            let flags: u16 = if k + 1 < copies { 0x20 | 0x02 } else { 0x02 };
            composite.extend(flags.to_be_bytes());
            composite.extend([0, 1, 0, 0]);
        }
        let glyf = [composite.clone(), simple.clone()].concat();
        let loca: Vec<u8> = [0, composite.len(), glyf.len()].iter().flat_map(|&v| ((v / 2) as u16).to_be_bytes()).collect();
        font_with(2, vec![(*b"glyf", glyf), (*b"loca", loca)])
    }

    /// A TrueType font whose glyph 0 says it has 30,000 contours, each ending at point 0.
    fn many_contours() -> Font {
        let mut g = 30_000u16.to_be_bytes().to_vec();
        g.extend([0; 8]);
        g.extend(vec![0; 2 * 30_000 + 2]);
        let loca: Vec<u8> = [0, g.len() / 2].iter().flat_map(|&v| (v as u16).to_be_bytes()).collect();
        font_with(1, vec![(*b"glyf", g), (*b"loca", loca)])
    }

    #[test]
    fn no_glyph_reads_more_than_it_is_charged() {
        // Glyphs made to be slow: font dicts read for each glyph, long ones, many components,
        // many points. The values each reads stay in proportion to the steps taken from its
        // budget, so a path that reads without charging shows however a font reaches it
        let cases = [
            ("font dicts", font_with(1, vec![(*b"CFF ", cid_cff(200, 20_000))]), 0),
            ("a long font dict", font_with(1, vec![(*b"CFF ", cid_cff(2, 60_000))]), 0),
            ("components", composites(4000, 4), 0),
            ("components of nothing", composites(4000, 0), 0),
            ("points", composites(1, 20_000), 0),
            ("components of many points", composites(100, 2000), 0),
            ("contours", many_contours(), 0),
        ];
        for (name, font, glyph) in cases {
            let mut left = outline::MAX_OPS;
            let before = reader::reads();
            font.outline_within(glyph, &mut left);
            let (taken, charged) = (reader::reads() - before, outline::MAX_OPS - left);
            assert!(taken <= 16 * charged + 64, "{name}: {taken} values read for {charged} steps");
        }
    }

    /// A `kern` table of `tables` format 0 subtables, each `length` long (as it says) and
    /// kerning glyphs 1 and 2 by `value`.
    fn kern(tables: u16, length: u16, value: i16) -> Vec<u8> {
        let mut k = vec![0, 0];
        k.extend(tables.to_be_bytes());
        for _ in 0..tables {
            for v in [0u16, length, 0x0001, 1, 6, 0, 0, 1, 2, value as u16] {
                k.extend(v.to_be_bytes());
            }
        }
        k
    }

    #[test]
    fn kern_pairs_of_each_subtable_add_up() {
        let f = font_with(3, vec![(*b"kern", kern(2, 20, -10))]);
        assert_eq!((f.kern(1, 2), f.kern(2, 1)), (-20.0, 0.0));
    }

    #[test]
    fn a_kern_table_of_endless_subtables_is_read_once() {
        // Each says it's 0 long: read again and again, its pair would add up 65,535 times
        let f = font_with(3, vec![(*b"kern", kern(65_535, 0, -10))]);
        assert_eq!((f.kern(1, 2), f.kern.len()), (-10.0, 1));
        // And no more than `MAX_KERN_TABLES` are looked in for each pair
        let f = font_with(3, vec![(*b"kern", kern(1000, 20, -1))]);
        assert_eq!((f.kern(1, 2), f.kern.len()), (-(MAX_KERN_TABLES as f32), MAX_KERN_TABLES));
    }

    #[test]
    fn data_that_isnt_a_font_is_refused() {
        assert_eq!(Font::from_bytes(b"not a font at all", 0).unwrap_err(), FontError::NotAFont);
        assert_eq!(Font::from_bytes(NOTO, 1).unwrap_err(), FontError::NotAFont);
    }
}
