//! The font file: its table directory (one font, or one of a collection), and the small tables
//! read from it (head, hhea, maxp, OS/2, name). These also work on tables read on their own,
//! so a list of the system's fonts needs only a few kilobytes from each file.

use crate::reader::{Reader, u16_at, u32_at};

pub type Tag = [u8; 4];

/// Where a table is in the file.
#[derive(Copy, Clone, Debug)]
pub struct TableRecord {
    pub tag: Tag,
    pub offset: u32,
    pub length: u32,
}

/// How many fonts the file holds: a collection's count, or 1.
pub fn font_count(data: &[u8]) -> u32 {
    if data.get(..4) == Some(b"ttcf") { u32_at(data, 8).unwrap_or(0) } else { 1 }
}

/// Where font `index`'s table directory starts: 0, or its offset in a collection.
pub fn font_offset(data: &[u8], index: u32) -> Option<usize> {
    if data.get(..4) == Some(b"ttcf") {
        if index >= font_count(data) {
            return None;
        }
        Some(u32_at(data, 12 + 4 * index as usize)? as usize)
    } else if index == 0 {
        Some(0)
    } else {
        None
    }
}

/// The table directory starting at `offset` (from `font_offset`). Only TrueType and CFF fonts
/// are read.
pub fn table_directory(data: &[u8], offset: usize) -> Option<Vec<TableRecord>> {
    let mut r = Reader::at(data, offset);
    let version = r.u32()?;
    if version != 0x0001_0000 && &version.to_be_bytes() != b"OTTO" && &version.to_be_bytes() != b"true" {
        return None;
    }
    let count = r.u16()?;
    r.skip(6);
    let mut tables = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let tag: Tag = r.bytes(4)?.try_into().ok()?;
        r.skip(4);
        let (offset, length) = (r.u32()?, r.u32()?);
        tables.push(TableRecord { tag, offset, length });
    }
    Some(tables)
}

/// A face's names and style, from its `name` and `OS/2` tables.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FaceInfo {
    /// The family, as fonts in it share ("Noto Sans").
    pub family: String,
    /// The style within it ("Bold Italic").
    pub style: String,
    /// 100 to 900; 400 is regular.
    pub weight: u16,
    pub italic: bool,
    /// OS/2's Unicode range bits, which say roughly which scripts it covers.
    pub unicode_ranges: [u32; 4],
}

/// The best string for name `id`: Windows Unicode English first, then any Windows Unicode, then
/// Mac Roman.
pub fn name(table: &[u8], id: u16) -> Option<String> {
    let mut r = Reader::new(table);
    r.skip(2);
    let count = r.u16()?;
    let strings = r.u16()? as usize;
    let mut best: Option<(u8, String)> = None;
    for _ in 0..count {
        let (platform, encoding, language, name_id) = (r.u16()?, r.u16()?, r.u16()?, r.u16()?);
        let (length, offset) = (r.u16()? as usize, r.u16()? as usize);
        if name_id != id {
            continue;
        }
        let Some(bytes) = table.get(strings + offset..strings + offset + length) else { continue };
        let (rank, text) = match (platform, encoding) {
            (3, 1) | (3, 10) | (0, _) => {
                let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                (if platform == 3 && language == 0x409 { 3 } else { 2 }, String::from_utf16_lossy(&units))
            }
            (1, 0) => (1, bytes.iter().map(|&b| if b < 128 { b as char } else { '?' }).collect()),
            _ => continue,
        };
        if best.as_ref().is_none_or(|(r, _)| rank > *r) {
            best = Some((rank, text));
        }
    }
    best.map(|(_, t)| t)
}

/// Family and style from `name` (the typographic names when there are, which group a family's
/// weights), weight, italics and Unicode ranges from `OS/2`.
pub fn face_info(name_table: &[u8], os2: Option<&[u8]>) -> FaceInfo {
    let family = name(name_table, 16).or_else(|| name(name_table, 1)).unwrap_or_default();
    let style = name(name_table, 17).or_else(|| name(name_table, 2)).unwrap_or_default();
    let mut info = FaceInfo { family, style, weight: 400, ..Default::default() };
    if let Some(os2) = os2 {
        info.weight = u16_at(os2, 4).filter(|w| (1..=1000).contains(w)).unwrap_or(400);
        info.italic = u16_at(os2, 62).is_some_and(|s| s & 1 != 0);
        for (i, range) in info.unicode_ranges.iter_mut().enumerate() {
            *range = u32_at(os2, 42 + 4 * i).unwrap_or(0);
        }
    } else {
        let style = info.style.to_lowercase();
        info.italic = style.contains("italic") || style.contains("oblique");
        if style.contains("bold") {
            info.weight = 700;
        }
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTO: &[u8] = include_bytes!("../tests/fonts/NotoSans-test.ttf");

    /// A collection of two fonts, both the same Noto Sans.
    fn collection() -> Vec<u8> {
        let mut data = b"ttcf".to_vec();
        data.extend([0, 1, 0, 0, 0, 0, 0, 2]);
        data.extend(20u32.to_be_bytes());
        data.extend(20u32.to_be_bytes());
        // Each table offset in the font's directory is from the start of the file: moved by 20
        let mut font = NOTO.to_vec();
        let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
        for t in 0..tables {
            let at = 12 + t * 16 + 8;
            let offset = u32::from_be_bytes(font[at..at + 4].try_into().unwrap()) + 20;
            font[at..at + 4].copy_from_slice(&offset.to_be_bytes());
        }
        data.extend(font);
        data
    }

    #[test]
    fn one_font_or_a_collection_has_its_count_and_offsets() {
        assert_eq!((font_count(NOTO), font_offset(NOTO, 0), font_offset(NOTO, 1)), (1, Some(0), None));
        let ttc = collection();
        assert_eq!((font_count(&ttc), font_offset(&ttc, 1), font_offset(&ttc, 2)), (2, Some(20), None));
        let tables = table_directory(&ttc, 20).unwrap();
        assert!(tables.iter().any(|t| &t.tag == b"glyf"));
        assert!(crate::Font::new(ttc.into(), 1).is_ok());
    }

    #[test]
    fn the_directory_lists_tables_and_refuses_what_isnt_a_font() {
        let tables = table_directory(NOTO, 0).unwrap();
        for tag in [b"head", b"name", b"cmap", b"OS/2"] {
            assert!(tables.iter().any(|t| &t.tag == tag), "{tag:?}");
        }
        assert!(table_directory(b"wOFFnotreally", 0).is_none());
        assert!(table_directory(&NOTO[..20], 0).is_none(), "cut short");
    }

    #[test]
    fn names_and_style_come_from_name_and_os2() {
        let tables = table_directory(NOTO, 0).unwrap();
        let get = |tag: &Tag| tables.iter().find(|t| &t.tag == tag).map(|t| &NOTO[t.offset as usize..(t.offset + t.length) as usize]);
        let name_table = get(b"name").unwrap();
        assert_eq!(name(name_table, 1).as_deref(), Some("Noto Sans"));
        assert_eq!(name(name_table, 999), None);
        let info = face_info(name_table, get(b"OS/2"));
        assert_eq!((info.family.as_str(), info.style.as_str(), info.weight, info.italic), ("Noto Sans", "Regular", 400, false));
        assert!(info.unicode_ranges[0] & 1 != 0, "Basic Latin");
        // Without OS/2, the style's own words decide: "Regular" is 400 and upright
        let plain = face_info(name_table, None);
        assert_eq!((plain.weight, plain.italic, plain.unicode_ranges), (400, false, [0; 4]));
    }
}
