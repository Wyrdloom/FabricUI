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
    /// Faces whose files couldn't be read or weren't fonts: never read again (2026-12-03: each
    /// character looked for read them again, on the UI's thread).
    failed: std::collections::HashSet<usize>,
    /// The order faces are tried in for a kind of character (`kind_of`), as an emoji or not, and
    /// with colour faces or not: built once each.
    orders: HashMap<(u8, bool, bool), Vec<usize>>,
    /// The face found (and loaded) for a character, as an emoji or not, with colour or not.
    /// Only characters some installed face has are kept, so it holds no more than they cover.
    found: HashMap<(char, bool, bool), usize>,
    /// A bit for each character no face has, without and then with colour faces: looked for
    /// once, however many such characters text has.
    missing: [Vec<u64>; 2],
    /// How many times every face was searched for a character (for tests that it's bounded).
    #[cfg(test)]
    pub(crate) searches: usize,
    /// How many times a face's file was read.
    #[cfg(test)]
    reads: usize,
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

/// What kind of character `c` is, as the families tried first for it are chosen (`preferred`).
fn kind_of(c: char) -> u8 {
    match c as u32 {
        0x0590..=0x05FF | 0xFB1D..=0xFB4F => 1,
        0x0600..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => 2,
        0x0900..=0x097F => 3,
        0x0E00..=0x0E7F => 4,
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => 5,
        0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF => 6,
        0x2000..=0x2BFF | 0x1F000..=0x1FBFF => 7,
        _ => 0,
    }
}

/// Families to try first, by the character's kind (`kind_of`), in order.
fn preferred(kind: u8, emoji: bool) -> Vec<&'static str> {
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
    let mut out: Vec<&'static str> = Vec::new();
    if emoji {
        out.extend(EMOJI);
    }
    match kind {
        1 => out.extend(["Noto Sans Hebrew", "Arial Hebrew", "Segoe UI", "Arial"]),
        2 => out.extend(["Noto Sans Arabic", "Noto Naskh Arabic", "Geeza Pro", "Segoe UI", "Arial"]),
        3 => out.extend(["Noto Sans Devanagari", "Kohinoor Devanagari", "Nirmala UI", "Mangal"]),
        4 => out.extend(["Noto Sans Thai", "Thonburi", "Leelawadee UI", "Tahoma"]),
        5 => {
            out.extend(["Noto Sans CJK KR", "Apple SD Gothic Neo", "Malgun Gothic"]);
            out.extend(cjk_order());
        }
        6 => out.extend(cjk_order()),
        7 => out.extend(["Noto Sans Symbols", "Noto Sans Symbols2", "Noto Sans Math", "Segoe UI Symbol", "Apple Symbols"]),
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
    pub(crate) fn load_from(dirs: &[PathBuf]) -> SystemFonts {
        let mut files = Vec::new();
        for dir in dirs {
            font_files(dir, 0, &mut files);
        }
        files.sort();
        files.dedup();
        let mut faces: Vec<SystemFace> = files.iter().flat_map(|p| faces_of(p)).collect();
        // Regular faces first, so a family's fallback is its plain face
        faces.sort_by_key(|f| (f.info.italic, (f.info.weight as i32 - 400).abs()));
        SystemFonts {
            faces,
            loaded: HashMap::new(),
            failed: Default::default(),
            orders: HashMap::new(),
            found: HashMap::new(),
            missing: [Vec::new(), Vec::new()],
            #[cfg(test)]
            searches: 0,
            #[cfg(test)]
            reads: 0,
        }
    }

    fn covers(&mut self, i: usize, c: char) -> bool {
        let face = &mut self.faces[i];
        if face.cmap.is_none() {
            face.cmap = Some(read_table(&face.path, &face.tables, *b"cmap").and_then(|t| Cmap::parse(&t)));
        }
        face.cmap.as_ref().and_then(|m| m.as_ref()).is_some_and(|m| m.glyph(c) != 0)
    }

    /// What `find` would give for `c` when it's been looked for already (Some(None): no face
    /// has it), without searching; None when it hasn't.
    pub fn known(&self, c: char, emoji: bool, color: bool) -> Option<Option<Arc<Font>>> {
        let bits = &self.missing[usize::from(color)];
        if bits.get(c as usize / 64).is_some_and(|w| w & (1 << (c as usize % 64)) != 0) {
            return Some(None);
        }
        let &i = self.found.get(&(c, emoji, color))?;
        self.loaded.get(&i).cloned().map(Some)
    }

    /// A system font that has `c` (colour emoji fonts first for emoji), loaded. Each character
    /// is searched for once: what was found, or that nothing has it, is kept.
    pub fn find(&mut self, c: char, emoji: bool, color: bool) -> Option<Arc<Font>> {
        if let Some(known) = self.known(c, emoji, color) {
            return known;
        }
        #[cfg(test)]
        {
            self.searches += 1;
        }
        let key = (kind_of(c), emoji, color);
        let order = match self.orders.remove(&key) {
            Some(order) => order,
            None => self.order(key.0, emoji, color),
        };
        // Each tried in turn, so a file that's gone or can't be read leaves the next one to be
        // tried
        let mut font = None;
        for &i in &order {
            if !self.covers(i, c) {
                continue;
            }
            if let Some(f) = self.load_face(i) {
                self.found.insert((c, emoji, color), i);
                font = Some(f);
                break;
            }
        }
        self.orders.insert(key, order);
        if font.is_none() {
            let bits = &mut self.missing[usize::from(color)];
            if bits.is_empty() {
                bits.resize((char::MAX as usize + 1).div_ceil(64), 0);
            }
            bits[c as usize / 64] |= 1 << (c as usize % 64);
        }
        font
    }

    /// The faces that may be used (colour faces only with `color`), in the order they're tried
    /// for a character of `kind`: the families it prefers, then every other face.
    fn order(&self, kind: u8, emoji: bool, color: bool) -> Vec<usize> {
        let usable = |f: &SystemFace| f.outlines || (color && f.color);
        let mut by_family: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, f) in self.faces.iter().enumerate().filter(|(_, f)| usable(f)) {
            by_family.entry(f.info.family.as_str()).or_default().push(i);
        }
        let mut listed = vec![false; self.faces.len()];
        let mut order = Vec::new();
        for family in preferred(kind, emoji) {
            for &i in by_family.get(family).into_iter().flatten() {
                if !std::mem::replace(&mut listed[i], true) {
                    order.push(i);
                }
            }
        }
        order.extend((0..self.faces.len()).filter(|&i| !listed[i] && usable(&self.faces[i])));
        order
    }

    /// The system's face of `family` nearest `weight` and `italic` (as CSS chooses), loaded:
    /// Noto Sans Bold for bold Noto Sans, when it's installed.
    pub fn family_face(&mut self, family: &str, weight: u16, italic: bool) -> Option<Arc<Font>> {
        let mut ours: Vec<usize> = (0..self.faces.len()).filter(|&i| self.faces[i].outlines && self.faces[i].info.family.eq_ignore_ascii_case(family)).collect();
        // Nearest first; a file that's gone or can't be read leaves the next nearest
        while !ours.is_empty() {
            let styles: Vec<(u16, bool)> = ours.iter().map(|&i| (self.faces[i].info.weight, self.faces[i].info.italic)).collect();
            let k = crate::best_style(&styles, weight, italic)?;
            let i = ours.remove(k);
            if let Some(font) = self.load_face(i) {
                return Some(font);
            }
        }
        None
    }

    /// The plain face of family `name` (matched ignoring case), loaded: the regular weight and
    /// upright when the family has it, else the nearest.
    pub fn family(&mut self, name: &str) -> Option<Arc<Font>> {
        self.family_face(name, 400, false)
    }

    /// Face `i`, loaded the first time it's asked for.
    fn load_face(&mut self, i: usize) -> Option<Arc<Font>> {
        if let Some(font) = self.loaded.get(&i) {
            return Some(font.clone());
        }
        if self.failed.contains(&i) {
            return None;
        }
        #[cfg(test)]
        {
            self.reads += 1;
        }
        let face = &self.faces[i];
        let font = std::fs::read(&face.path).ok().and_then(|data| Font::new(data.into(), face.index).ok());
        let Some(font) = font.map(Arc::new) else {
            self.failed.insert(i);
            return None;
        };
        self.loaded.insert(i, font.clone());
        Some(font)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own in the temporary folder, holding the test fonts (one in a folder of
    /// its own, one with an upper-case extension), removed when dropped.
    struct FontFolder(PathBuf);

    impl FontFolder {
        /// A folder of the test fonts of its own: tests run at once in one process, so each
        /// is numbered too, and two tests giving one name never share (or delete) a folder
        /// (2026-12-03: two named "family" did, and failed now and then).
        fn new(name: &str) -> FontFolder {
            static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("fabric-text-{name}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("cjk")).unwrap();
            std::fs::write(dir.join("cjk/NotoSansCJK-test.otf"), include_bytes!("../tests/fonts/NotoSansCJK-test.otf")).unwrap();
            std::fs::write(dir.join("Arabic.TTF"), include_bytes!("../tests/fonts/NotoSansArabic-test.ttf")).unwrap();
            std::fs::write(dir.join("emoji.ttf"), include_bytes!("../tests/fonts/NotoColorEmoji-test.ttf")).unwrap();
            std::fs::write(dir.join("notes.txt"), b"not a font").unwrap();
            std::fs::write(dir.join("NotoSans-Bold.ttf"), include_bytes!("../tests/fonts/NotoSans-Bold-test.ttf")).unwrap();
            std::fs::write(dir.join("NotoSans-Italic.ttf"), include_bytes!("../tests/fonts/NotoSans-Italic-test.ttf")).unwrap();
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
        assert_eq!(names, vec!["Arabic.TTF", "NotoSans-Bold.ttf", "NotoSans-Italic.ttf", "NotoSansCJK-test.otf", "emoji.ttf"]);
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
    fn folders_made_for_tests_are_each_their_own_whatever_their_name() {
        let (a, b) = (FontFolder::new("same"), FontFolder::new("same"));
        assert_ne!(a.0, b.0);
        drop(a);
        assert!(b.0.join("NotoSans-Bold.ttf").exists(), "one going leaves the other");
    }

    #[test]
    fn a_familys_bold_and_italic_faces_are_found_by_weight_and_slant() {
        let folder = FontFolder::new("family-faces");
        let mut fonts = SystemFonts::load_from(std::slice::from_ref(&folder.0));
        let bold = fonts.family_face("Noto Sans", 700, false).unwrap();
        assert_eq!((bold.info().weight, bold.info().italic), (700, false));
        // Semibold has no face of its own: the nearest heavier, bold
        assert_eq!(fonts.family_face("noto sans", 600, false).unwrap().info().weight, 700);
        let italic = fonts.family_face("Noto Sans", 400, true).unwrap();
        assert_eq!((italic.info().weight, italic.info().italic), (400, true));
        // Bold italic: italic comes first, so the italic face, which is thickened when drawn
        assert!(fonts.family_face("Noto Sans", 700, true).unwrap().info().italic);
        assert!(fonts.family_face("Not Installed", 700, false).is_none());
    }

    #[test]
    fn a_family_is_found_by_its_name() {
        let folder = FontFolder::new("family-name");
        let mut fonts = SystemFonts::load_from(std::slice::from_ref(&folder.0));
        let arabic = fonts.family("noto sans arabic").expect("found ignoring case");
        assert_eq!(arabic.info().family, "Noto Sans Arabic");
        assert!(Arc::ptr_eq(&arabic, &fonts.family("Noto Sans Arabic").unwrap()), "loaded once");
        assert!(fonts.family("Noto Color Emoji").is_none(), "a font of colour images only has no outlines to draw a heading with");
        assert!(fonts.family("Palatino Linotype").is_none());
    }

    #[test]
    fn families_are_tried_by_what_the_character_is() {
        let emoji = preferred(kind_of('😀'), true);
        assert_eq!(&emoji[..EMOJI.len()], &EMOJI);
        let han = preferred(kind_of('漢'), false);
        assert!(han.iter().position(|f| f.contains("CJK")) < han.iter().position(|f| *f == "DejaVu Sans"));
        assert_eq!(preferred(kind_of('س'), false)[0], "Noto Sans Arabic");
        assert_eq!(preferred(kind_of('a'), false)[0], "Noto Sans");
        assert_eq!(preferred(kind_of('한'), false)[0], "Noto Sans CJK KR");
        assert_eq!(preferred(kind_of('א'), false)[0], "Noto Sans Hebrew");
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
        // (Its characters known first, so it's the face tried, and loading it is what fails:
        // 2026-12-03, gone before they were read, it was never tried)
        assert!(fonts.covers(0, '漢') && fonts.covers(0, '字'));
        std::fs::remove_file(folder.0.join("broken.otf")).unwrap();
        let found = fonts.find('漢', false, false).unwrap();
        assert_eq!(found.info().family, "Noto Sans CJK JP", "the other copy, which is still there");
        // Never read again for another character (2026-12-03: it was, for each)
        let reads = fonts.reads;
        assert!(fonts.find('字', false, false).is_some());
        assert_eq!(fonts.reads, reads, "neither the broken one nor the one loaded read again");
    }

    #[test]
    fn each_character_is_searched_for_once_and_faces_put_in_order_once_for_each_kind() {
        let folder = FontFolder::new("once");
        let mut fonts = SystemFonts::load_from(std::slice::from_ref(&folder.0));
        // Characters no face has, and some a face has, each asked for twice
        let unknown: Vec<char> = (0xF0000..0xF0000 + 5000).filter_map(char::from_u32).collect();
        for _ in 0..2 {
            for &c in &unknown {
                assert!(fonts.find(c, false, true).is_none());
            }
            assert_eq!(fonts.find('漢', false, true).unwrap().info().family, "Noto Sans CJK JP");
            assert_eq!(fonts.find('س', false, true).unwrap().info().family, "Noto Sans Arabic");
        }
        assert_eq!(fonts.searches, 5002);
        assert_eq!(fonts.orders.len(), 3, "private use, CJK and Arabic");
        assert!(fonts.known('漢', false, true).is_some_and(|f| f.is_some()));
        assert!(fonts.known('\u{F0000}', false, true).is_some_and(|f| f.is_none()));
        // Without colour faces it's looked for again: a colour face may have been the one
        assert!(fonts.known('\u{F0000}', false, false).is_none());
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
