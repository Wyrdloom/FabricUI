//! The system's fonts (with the `system-fonts` feature): found in the usual folders on Linux,
//! macOS and Windows, listed by reading only each file's table directory, `name` and `OS/2`, and
//! each one's character map read only when it's asked about.

use fabric_font::sfnt::{TableRecord, Tag, face_info, font_offset, table_directory};
use fabric_font::{Cmap, FaceInfo, Font};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// One face of a font file.
struct SystemFace {
    path: PathBuf,
    index: u32,
    info: FaceInfo,
    tables: Vec<TableRecord>,
    /// Whether it has outlines (a font of colour images only can't be drawn without colour).
    outlines: bool,
    color: bool,
    /// Read when first asked about; None inside when it can't be read.
    cmap: Option<Option<Cmap>>,
}

/// The system's fonts, listed once.
pub(crate) struct SystemFonts {
    faces: Vec<SystemFace>,
    /// Faces already loaded, by their index in `faces`.
    loaded: HashMap<usize, Arc<Font>>,
}

fn font_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let mut dirs = Vec::new();
    if cfg!(target_os = "windows") {
        let windir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        dirs.push(windir.join("Fonts"));
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(local).join("Microsoft\\Windows\\Fonts"));
        }
    } else if cfg!(target_os = "macos") {
        dirs.extend(["/System/Library/Fonts", "/Library/Fonts", "/System/Library/Fonts/Supplemental"].map(PathBuf::from));
        if let Some(h) = &home {
            dirs.push(h.join("Library/Fonts"));
        }
    } else {
        let data_dirs = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
        dirs.extend(data_dirs.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join("fonts")));
        let data_home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home.as_ref().map(|h| h.join(".local/share")));
        if let Some(d) = data_home {
            dirs.push(d.join("fonts"));
        }
        if let Some(h) = &home {
            dirs.push(h.join(".fonts"));
        }
    }
    dirs
}

fn font_files(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        // Followed through links: font folders are often links into a package or profile
        let Ok(kind) = std::fs::metadata(&path).map(|m| m.file_type()) else { continue };
        if kind.is_dir() && depth < 6 {
            font_files(&path, depth + 1, out);
        } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["ttf", "otf", "ttc", "otc"].contains(&e.to_ascii_lowercase().as_str())) {
            out.push(path);
        }
    }
}

fn read_at(file: &mut File, offset: u64, len: usize) -> Option<Vec<u8>> {
    if len > 64 << 20 {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn read_table(path: &Path, tables: &[TableRecord], tag: Tag) -> Option<Vec<u8>> {
    let t = tables.iter().find(|t| t.tag == tag)?;
    read_at(&mut File::open(path).ok()?, t.offset as u64, t.length as usize)
}

/// The faces in a font file, read from its first bytes and its small tables.
fn faces_of(path: &Path) -> Vec<SystemFace> {
    let Ok(mut file) = File::open(path) else { return Vec::new() };
    let Some(head) = read_at(&mut file, 0, 12) else { return Vec::new() };
    let count = if &head[..4] == b"ttcf" { u32::from_be_bytes([head[8], head[9], head[10], head[11]]).min(64) } else { 1 };
    let header = if count > 1 || &head[..4] == b"ttcf" { read_at(&mut file, 0, 12 + 4 * count as usize) } else { Some(head) };
    let Some(header) = header else { return Vec::new() };
    let mut out = Vec::new();
    for index in 0..count {
        let Some(offset) = font_offset(&header, index) else { continue };
        // The directory: 12 bytes, then 16 per table
        let Some(start) = read_at(&mut file, offset as u64, 12) else { continue };
        let tables = u16::from_be_bytes([start[4], start[5]]) as usize;
        let Some(dir) = read_at(&mut file, offset as u64, 12 + tables * 16) else { continue };
        let Some(tables) = table_directory(&dir, 0) else { continue };
        let Some(name) = read_table(path, &tables, *b"name") else { continue };
        let os2 = read_table(path, &tables, *b"OS/2");
        let info = face_info(&name, os2.as_deref());
        let has = |t: &Tag| tables.iter().any(|r| &r.tag == t);
        let outlines = has(b"glyf") || has(b"CFF ");
        let color = has(b"CBDT") || has(b"sbix") || has(b"COLR");
        if info.family.is_empty() {
            continue;
        }
        out.push(SystemFace { path: path.to_path_buf(), index, info, tables, outlines, color, cmap: None });
    }
    out
}

/// Colour emoji fonts on Linux, macOS and Windows, tried first for emoji.
const EMOJI: [&str; 5] = ["Noto Color Emoji", "Apple Color Emoji", "Segoe UI Emoji", "Twemoji", "JoyPixels"];

/// Families to try first, by the character's kind, in order.
fn preferred(c: char, emoji: bool) -> Vec<&'static str> {
    let cjk_order = || -> Vec<&'static str> {
        let lang = ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(|v| std::env::var(v).ok()).unwrap_or_default().to_lowercase();
        let sc = ["Noto Sans CJK SC", "Source Han Sans SC", "PingFang SC", "Microsoft YaHei", "SimSun"];
        let tc = ["Noto Sans CJK TC", "Source Han Sans TC", "PingFang TC", "Microsoft JhengHei"];
        let jp = ["Noto Sans CJK JP", "Source Han Sans", "Hiragino Sans", "Yu Gothic", "Meiryo", "MS Gothic"];
        let kr = ["Noto Sans CJK KR", "Source Han Sans K", "Apple SD Gothic Neo", "Malgun Gothic"];
        let order: [&[&'static str]; 4] = if lang.starts_with("ja") {
            [&jp, &sc, &tc, &kr]
        } else if lang.starts_with("ko") {
            [&kr, &sc, &jp, &tc]
        } else if lang.starts_with("zh_tw") || lang.starts_with("zh_hk") || lang.starts_with("zh-tw") || lang.starts_with("zh-hk") {
            [&tc, &sc, &jp, &kr]
        } else {
            [&sc, &jp, &tc, &kr]
        };
        order.concat()
    };
    let cp = c as u32;
    let mut out: Vec<&'static str> = Vec::new();
    if emoji {
        out.extend(EMOJI);
    }
    match cp {
        0x0590..=0x05FF | 0xFB1D..=0xFB4F => out.extend(["Noto Sans Hebrew", "Arial Hebrew", "Segoe UI", "Arial"]),
        0x0600..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => out.extend(["Noto Sans Arabic", "Noto Naskh Arabic", "Geeza Pro", "Segoe UI", "Arial"]),
        0x0900..=0x097F => out.extend(["Noto Sans Devanagari", "Kohinoor Devanagari", "Nirmala UI", "Mangal"]),
        0x0E00..=0x0E7F => out.extend(["Noto Sans Thai", "Thonburi", "Leelawadee UI", "Tahoma"]),
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => {
            out.extend(["Noto Sans CJK KR", "Apple SD Gothic Neo", "Malgun Gothic"]);
            out.extend(cjk_order());
        }
        0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF => out.extend(cjk_order()),
        0x2000..=0x2BFF | 0x1F000..=0x1FBFF => out.extend(["Noto Sans Symbols", "Noto Sans Symbols2", "Noto Sans Math", "Segoe UI Symbol", "Apple Symbols"]),
        _ => {}
    }
    out.extend(["Noto Sans", "DejaVu Sans", "Segoe UI", "Helvetica Neue", "Arial", "Arial Unicode MS"]);
    out
}

impl SystemFonts {
    pub fn load() -> SystemFonts {
        SystemFonts::load_from(&font_dirs())
    }

    /// The fonts in `dirs` (and the folders in them).
    fn load_from(dirs: &[PathBuf]) -> SystemFonts {
        let mut files = Vec::new();
        for dir in dirs {
            font_files(dir, 0, &mut files);
        }
        files.sort();
        files.dedup();
        let mut faces: Vec<SystemFace> = files.iter().flat_map(|p| faces_of(p)).collect();
        // Regular faces first, so a family's fallback is its plain face
        faces.sort_by_key(|f| (f.info.italic, (f.info.weight as i32 - 400).abs()));
        SystemFonts { faces, loaded: HashMap::new() }
    }

    fn covers(&mut self, i: usize, c: char) -> bool {
        let face = &mut self.faces[i];
        if face.cmap.is_none() {
            face.cmap = Some(read_table(&face.path, &face.tables, *b"cmap").and_then(|t| Cmap::parse(&t)));
        }
        face.cmap.as_ref().and_then(|m| m.as_ref()).is_some_and(|m| m.glyph(c) != 0)
    }

    /// A system font that has `c` (colour emoji fonts first for emoji), loaded.
    pub fn find(&mut self, c: char, emoji: bool, color: bool) -> Option<Arc<Font>> {
        let usable = |f: &SystemFace| f.outlines || (color && f.color);
        let mut order: Vec<usize> = Vec::new();
        for family in preferred(c, emoji) {
            let matching: Vec<usize> = self.faces.iter().enumerate().filter(|(_, f)| f.info.family == family && usable(f)).map(|(i, _)| i).collect();
            for i in matching {
                if !order.contains(&i) {
                    order.push(i);
                }
            }
        }
        // Then any face that has it, after those: each tried in turn, so a file that's gone or
        // can't be read leaves the next one to be tried
        let mut listed = vec![false; self.faces.len()];
        for &i in &order {
            listed[i] = true;
        }
        let rest: Vec<usize> = (0..self.faces.len()).filter(|&i| !listed[i]).collect();
        for i in order.into_iter().chain(rest) {
            if !usable(&self.faces[i]) || !self.covers(i, c) {
                continue;
            }
            if let Some(font) = self.loaded.get(&i) {
                return Some(font.clone());
            }
            let face = &self.faces[i];
            let Ok(data) = std::fs::read(&face.path) else { continue };
            let Ok(font) = Font::new(data.into(), face.index) else { continue };
            let font = Arc::new(font);
            self.loaded.insert(i, font.clone());
            return Some(font);
        }
        None
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own in the temporary folder, holding the test fonts (one in a folder of
    /// its own, one with an upper-case extension), removed when dropped.
    struct FontFolder(PathBuf);

    impl FontFolder {
        fn new(name: &str) -> FontFolder {
            let dir = std::env::temp_dir().join(format!("fabric-text-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("cjk")).unwrap();
            std::fs::write(dir.join("cjk/NotoSansCJK-test.otf"), include_bytes!("../tests/fonts/NotoSansCJK-test.otf")).unwrap();
            std::fs::write(dir.join("Arabic.TTF"), include_bytes!("../tests/fonts/NotoSansArabic-test.ttf")).unwrap();
            std::fs::write(dir.join("emoji.ttf"), include_bytes!("../tests/fonts/NotoColorEmoji-test.ttf")).unwrap();
            std::fs::write(dir.join("notes.txt"), b"not a font").unwrap();
            FontFolder(dir)
        }
    }

    impl Drop for FontFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn font_files_are_found_in_folders_within_folders() {
        let folder = FontFolder::new("files");
        let mut files = Vec::new();
        font_files(&folder.0, 0, &mut files);
        let mut names: Vec<String> = files.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, vec!["Arabic.TTF", "NotoSansCJK-test.otf", "emoji.ttf"]);
    }

    #[test]
    fn faces_are_listed_from_their_small_tables_and_maps_read_when_asked() {
        let folder = FontFolder::new("faces");
        let mut fonts = SystemFonts::load_from(std::slice::from_ref(&folder.0));
        let families: Vec<&str> = fonts.faces.iter().map(|f| f.info.family.as_str()).collect();
        assert!(families.contains(&"Noto Sans CJK JP") && families.contains(&"Noto Sans Arabic") && families.contains(&"Noto Color Emoji"), "{families:?}");
        assert!(fonts.faces.iter().all(|f| f.cmap.is_none()), "no character map read yet");
        let emoji = fonts.faces.iter().position(|f| f.info.family == "Noto Color Emoji").unwrap();
        assert!(fonts.faces[emoji].color && !fonts.faces[emoji].outlines);
        let cjk = fonts.faces.iter().position(|f| f.info.family == "Noto Sans CJK JP").unwrap();
        assert!(fonts.covers(cjk, '漢') && !fonts.covers(cjk, 'a'));
        assert!(fonts.faces[cjk].cmap.is_some());
    }

    #[test]
    fn a_character_is_found_in_the_font_that_has_it() {
        let folder = FontFolder::new("find");
        let mut fonts = SystemFonts::load_from(std::slice::from_ref(&folder.0));
        let cjk = fonts.find('漢', false, false).unwrap();
        assert_eq!(cjk.info().family, "Noto Sans CJK JP");
        assert_eq!(fonts.find('س', false, false).unwrap().info().family, "Noto Sans Arabic");
        // The same font comes back loaded once
        assert!(Arc::ptr_eq(&cjk, &fonts.find('字', false, false).unwrap()));
        // A colour-only font is only used when colour can be drawn
        assert!(fonts.find('😀', true, false).is_none());
        assert_eq!(fonts.find('😀', true, true).unwrap().info().family, "Noto Color Emoji");
        assert!(fonts.find('\u{10FFFD}', false, true).is_none(), "a character no font has");
    }

    #[test]
    fn families_are_tried_by_what_the_character_is() {
        let emoji = preferred('😀', true);
        assert_eq!(&emoji[..EMOJI.len()], &EMOJI);
        assert!(preferred('漢', false).iter().position(|f| f.contains("CJK")) < preferred('漢', false).iter().position(|f| *f == "DejaVu Sans"));
        assert_eq!(preferred('س', false)[0], "Noto Sans Arabic");
        assert_eq!(preferred('a', false)[0], "Noto Sans");
        assert!(font_dirs().iter().all(|d| d.is_absolute()));
    }

    #[test]
    fn a_font_that_cant_be_read_leaves_the_next_one_to_be_tried() {
        let folder = FontFolder::new("unreadable");
        // A second CJK font, listed first by its family, whose file then goes
        std::fs::write(folder.0.join("broken.otf"), include_bytes!("../tests/fonts/NotoSansCJK-test.otf")).unwrap();
        let mut fonts = SystemFonts::load_from(std::slice::from_ref(&folder.0));
        let broken = fonts.faces.iter().position(|f| f.path.ends_with("broken.otf")).unwrap();
        fonts.faces.swap(0, broken);
        std::fs::remove_file(folder.0.join("broken.otf")).unwrap();
        let found = fonts.find('漢', false, false).unwrap();
        assert_eq!(found.info().family, "Noto Sans CJK JP", "the other copy, which is still there");
    }

    #[cfg(unix)]
    #[test]
    fn fonts_in_a_linked_folder_are_found() {
        let folder = FontFolder::new("links");
        let elsewhere = std::env::temp_dir().join(format!("fabric-text-linked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&elsewhere);
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("linked.otf"), include_bytes!("../tests/fonts/NotoSansCJK-test.otf")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, folder.0.join("link")).unwrap();
        let mut files = Vec::new();
        font_files(&folder.0, 0, &mut files);
        let found = files.iter().any(|p| p.ends_with("link/linked.otf"));
        let _ = std::fs::remove_dir_all(&elsewhere);
        assert!(found, "{files:?}");
    }
}
