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

pub use cmap::Cmap;
#[cfg(feature = "color")]
pub use color::ColorImage;
pub use outline::{Outline, Segment};
pub use raster::{Mask, rasterize};
pub use sfnt::{FaceInfo, Tag, face_info, font_count};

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
    tables: Vec<sfnt::TableRecord>,
    units_per_em: u16,
    glyph_count: u16,
    metrics: LineMetrics,
    h_metrics: u16,
    long_loca: bool,
    cmap: Option<Cmap>,
    info: FaceInfo,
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
        let tables = sfnt::table_directory(&data, offset).ok_or(FontError::NotAFont)?;
        let table = |tag: Tag| -> Option<&[u8]> {
            let t = tables.iter().find(|t| t.tag == tag)?;
            data.get(t.offset as usize..t.offset as usize + t.length as usize)
        };
        let head = table(*b"head").ok_or(FontError::MissingTable("head"))?;
        let units_per_em = u16_at(head, 18).filter(|&u| u > 0).ok_or(FontError::MissingTable("head"))?;
        let long_loca = i16_at(head, 50) == Some(1);
        let glyph_count = table(*b"maxp").and_then(|m| u16_at(m, 4)).ok_or(FontError::MissingTable("maxp"))?;
        let hhea = table(*b"hhea").ok_or(FontError::MissingTable("hhea"))?;
        let metrics = LineMetrics { ascent: i16_at(hhea, 4).unwrap_or(0) as f32, descent: -(i16_at(hhea, 6).unwrap_or(0) as f32), line_gap: i16_at(hhea, 8).unwrap_or(0) as f32 };
        let h_metrics = u16_at(hhea, 34).unwrap_or(0);
        let cmap = table(*b"cmap").and_then(Cmap::parse);
        let info = face_info(table(*b"name").unwrap_or(&[]), table(*b"OS/2"));
        let font = Font { data: data.clone(), tables: tables.clone(), units_per_em, glyph_count, metrics, h_metrics, long_loca, cmap, info };
        Ok(font)
    }

    /// Reads a font from bytes (copied).
    pub fn from_bytes(bytes: &[u8], index: u32) -> Result<Font, FontError> {
        Font::new(Arc::from(bytes), index)
    }

    /// Table `tag`'s bytes.
    pub fn table(&self, tag: Tag) -> Option<&[u8]> {
        let t = self.tables.iter().find(|t| t.tag == tag)?;
        self.data.get(t.offset as usize..t.offset as usize + t.length as usize)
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
        if u16_at(kern, 0) != Some(0) {
            return 0.0;
        }
        let tables = u16_at(kern, 2).unwrap_or(0);
        let mut at = 4;
        let mut total = 0.0;
        for _ in 0..tables {
            let (Some(length), Some(coverage)) = (u16_at(kern, at + 2), u16_at(kern, at + 4)) else { break };
            // Format 0, horizontal, not cross-stream
            if coverage >> 8 == 0 && coverage & 0x05 == 0x01 {
                let pairs = u16_at(kern, at + 6).unwrap_or(0) as usize;
                let key = ((left as u32) << 16) | right as u32;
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
            at += length as usize;
        }
        total
    }

    /// Glyph `glyph`'s outline, in font units with y up (empty for a space).
    pub fn outline(&self, glyph: u16) -> Option<Outline> {
        if glyph >= self.glyph_count {
            return None;
        }
        if let (Some(glyf), Some(loca)) = (self.table(*b"glyf"), self.table(*b"loca")) {
            return outline::Glyf { glyf, loca, long_offsets: self.long_loca }.outline(glyph);
        }
        cff::Cff::parse(self.table(*b"CFF ")?)?.outline(glyph)
    }

    /// Glyph `glyph`'s coverage at `ppem` pixels to the em, moved right by `x_shift` pixels.
    pub fn rasterize(&self, glyph: u16, ppem: f32, x_shift: f32) -> Option<Mask> {
        let outline = self.outline(glyph)?;
        Some(rasterize(&outline, ppem / self.units_per_em as f32, x_shift))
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

    #[test]
    fn data_that_isnt_a_font_is_refused() {
        assert_eq!(Font::from_bytes(b"not a font at all", 0).unwrap_err(), FontError::NotAFont);
        assert_eq!(Font::from_bytes(NOTO, 1).unwrap_err(), FontError::NotAFont);
    }
}
