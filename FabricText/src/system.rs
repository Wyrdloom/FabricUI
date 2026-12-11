//! The system's fonts (with the `system-fonts` feature): found in the usual folders on Linux,
//! macOS and Windows, listed by reading only each file's table directory, `name` and `OS/2`, and
//! each one's character map read only when it's asked about.

use fabric_font::sfnt::{TableRecord, Tag, face_info, font_offset, table_directory};
use fabric_font::{Cmap, FaceInfo, Font};
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Where the system's fonts are read from: the folders they're in, the files there, and the
/// locale that orders Chinese, Japanese and Korean faces. `installed()` is this computer's;
/// `new` is any other, such as fonts held in memory (`MemoryFontFiles`) for tests, which then
/// never depend on what's installed or on the environment.
#[derive(Clone)]
pub struct SystemFontSource {
    files: Arc<dyn FontFiles>,
    folders: Vec<PathBuf>,
    locale: String,
}

impl SystemFontSource {
    /// This computer's fonts: the usual folders on Linux (the XDG data folders), macOS and
    /// Windows, read from disk, ordered by the locale in `LC_ALL`, `LC_CTYPE` or `LANG`.
    pub fn installed() -> SystemFontSource {
        let var = |name: &str| std::env::var_os(name);
        SystemFontSource { files: Arc::new(DiskFontFiles), folders: font_dirs_from(&var), locale: locale_from(&var) }
    }

    /// The fonts `files` has in `folders` (and the folders in them), with `locale` (such as
    /// `ja_JP.UTF-8`; empty for none) ordering Chinese, Japanese and Korean faces.
    pub fn new(files: impl FontFiles + 'static, folders: Vec<PathBuf>, locale: &str) -> SystemFontSource {
        SystemFontSource { files: Arc::new(files), folders, locale: locale.to_string() }
    }

    /// The folders searched.
    pub fn folders(&self) -> &[PathBuf] {
        &self.folders
    }
}

/// A font file opened for reading.
pub trait FontFile: Read + Seek {}
impl<T: Read + Seek> FontFile for T {}

/// The files the system's fonts are read from: the disk (`DiskFontFiles`), or a stand-in.
pub trait FontFiles: Send + Sync {
    /// The entries of folder `dir`: each one's path (in `dir`) and whether it's a folder, links
    /// followed. Empty when it can't be read.
    fn list(&self, dir: &Path) -> Vec<(PathBuf, bool)>;
    /// File `path`, opened; None when it can't be.
    fn open(&self, path: &Path) -> Option<Box<dyn FontFile>>;
}

/// The files on disk.
pub struct DiskFontFiles;

impl FontFiles for DiskFontFiles {
    fn list(&self, dir: &Path) -> Vec<(PathBuf, bool)> {
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                // Followed through links: font folders are often links into a package or profile
                let kind = std::fs::metadata(&path).ok()?.file_type();
                Some((path, kind.is_dir()))
            })
            .collect()
    }

    fn open(&self, path: &Path) -> Option<Box<dyn FontFile>> {
        Some(Box::new(std::fs::File::open(path).ok()?))
    }
}

/// Files held in memory: fonts given as bytes at paths, and links from a path to a folder. Its
/// clones share them, so one kept by a test can still add or remove files after it's given to
/// `SystemFontSource::new`.
#[derive(Clone, Default)]
pub struct MemoryFontFiles {
    entries: Arc<Mutex<BTreeMap<PathBuf, MemoryEntry>>>,
}

#[derive(Clone)]
enum MemoryEntry {
    File(Arc<[u8]>),
    Link(PathBuf),
}

impl MemoryFontFiles {
    pub fn new() -> MemoryFontFiles {
        MemoryFontFiles::default()
    }

    /// A file at `path` holding `bytes` (its folders are made as needed).
    pub fn add(&self, path: impl Into<PathBuf>, bytes: impl Into<Arc<[u8]>>) {
        self.entries.lock().unwrap().insert(path.into(), MemoryEntry::File(bytes.into()));
    }

    /// A link at `path` to the folder `target`.
    pub fn link(&self, path: impl Into<PathBuf>, target: impl Into<PathBuf>) {
        self.entries.lock().unwrap().insert(path.into(), MemoryEntry::Link(target.into()));
    }

    /// Removes the file or link at `path`.
    pub fn remove(&self, path: &Path) {
        self.entries.lock().unwrap().remove(path);
    }

    /// `path` with the links it goes through followed (at most 8 deep, as a loop of links
    /// leads nowhere).
    fn resolve(entries: &BTreeMap<PathBuf, MemoryEntry>, path: &Path) -> PathBuf {
        let mut path = path.to_path_buf();
        for _ in 0..8 {
            let link = entries.iter().find_map(|(at, e)| match e {
                MemoryEntry::Link(target) => path.strip_prefix(at).ok().map(|rest| target.join(rest)),
                MemoryEntry::File(_) => None,
            });
            match link {
                Some(next) => path = next,
                None => break,
            }
        }
        path
    }
}

impl FontFiles for MemoryFontFiles {
    fn list(&self, dir: &Path) -> Vec<(PathBuf, bool)> {
        let entries = self.entries.lock().unwrap();
        let real = MemoryFontFiles::resolve(&entries, dir);
        let mut out: BTreeMap<PathBuf, bool> = BTreeMap::new();
        for (path, entry) in entries.iter() {
            let Ok(rest) = path.strip_prefix(&real) else { continue };
            let mut parts = rest.components();
            let Some(first) = parts.next() else { continue };
            let child = dir.join(first);
            let folder = parts.next().is_some()
                || match entry {
                    MemoryEntry::Link(target) => {
                        let target = MemoryFontFiles::resolve(&entries, target);
                        entries.keys().any(|p| p != &target && p.starts_with(&target))
                    }
                    MemoryEntry::File(_) => false,
                };
            *out.entry(child).or_default() |= folder;
        }
        out.into_iter().collect()
    }

    fn open(&self, path: &Path) -> Option<Box<dyn FontFile>> {
        let entries = self.entries.lock().unwrap();
        match entries.get(&MemoryFontFiles::resolve(&entries, path))? {
            MemoryEntry::File(bytes) => Some(Box::new(Cursor::new(bytes.clone()))),
            MemoryEntry::Link(_) => None,
        }
    }
}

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
    /// The bytes of each file a loaded face was read from, while a face still holds them: the
    /// faces of a collection share one copy, read once (each face used read the whole file again
    /// and kept its own copy, tens of megabytes apiece for a collection of Chinese, Japanese and
    /// Korean faces).
    files_read: HashMap<PathBuf, std::sync::Weak<[u8]>>,
    /// The order faces are tried in for a kind of character (`kind_of`), as an emoji or not, and
    /// with colour faces or not: built once each.
    orders: HashMap<(u8, bool, bool), Vec<usize>>,
    /// The face found (and loaded) for a character, as an emoji or not, with colour or not.
    /// Only characters some installed face has are kept, so it holds no more than they cover.
    found: HashMap<(char, bool, bool), usize>,
    /// Where the faces are read from.
    files: Arc<dyn FontFiles>,
    /// The locale (`LANG`'s form) that orders Chinese, Japanese and Korean faces.
    locale: String,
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

/// The folders the system's fonts are in, with `var` the environment's variables.
fn font_dirs_from(var: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let home = var("HOME").or_else(|| var("USERPROFILE")).map(PathBuf::from);
    let mut dirs = Vec::new();
    if cfg!(target_os = "windows") {
        let windir = var("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        dirs.push(windir.join("Fonts"));
        if let Some(local) = var("LOCALAPPDATA") {
            dirs.push(PathBuf::from(local).join("Microsoft\\Windows\\Fonts"));
        }
    } else if cfg!(target_os = "macos") {
        dirs.extend(["/System/Library/Fonts", "/Library/Fonts", "/System/Library/Fonts/Supplemental"].map(PathBuf::from));
        if let Some(h) = &home {
            dirs.push(h.join("Library/Fonts"));
        }
    } else {
        let data_dirs = var("XDG_DATA_DIRS").and_then(|d| d.into_string().ok()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        dirs.extend(data_dirs.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join("fonts")));
        let data_home = var("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home.as_ref().map(|h| h.join(".local/share")));
        if let Some(d) = data_home {
            dirs.push(d.join("fonts"));
        }
        if let Some(h) = &home {
            dirs.push(h.join(".fonts"));
        }
    }
    dirs
}

/// The locale from the environment's variables (`var`), lower case: the first of `LC_ALL`,
/// `LC_CTYPE` and `LANG` that's set.
fn locale_from(var: &dyn Fn(&str) -> Option<OsString>) -> String {
    ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(|v| var(v).and_then(|l| l.into_string().ok())).unwrap_or_default().to_lowercase()
}

fn font_files(files: &dyn FontFiles, dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    for (path, folder) in files.list(dir) {
        if folder {
            if depth < 6 {
                font_files(files, &path, depth + 1, out);
            }
        } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["ttf", "otf", "ttc", "otc"].contains(&e.to_ascii_lowercase().as_str())) {
            out.push(path);
        }
    }
}

fn read_at(file: &mut dyn FontFile, offset: u64, len: usize) -> Option<Vec<u8>> {
    if len > 64 << 20 {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn read_table(files: &dyn FontFiles, path: &Path, tables: &[TableRecord], tag: Tag) -> Option<Vec<u8>> {
    let t = tables.iter().find(|t| t.tag == tag)?;
    read_at(&mut *files.open(path)?, t.offset as u64, t.length as usize)
}

/// The faces in a font file, read from its first bytes and its small tables.
fn faces_of(files: &dyn FontFiles, path: &Path) -> Vec<SystemFace> {
    let Some(mut file) = files.open(path) else { return Vec::new() };
    let file = &mut *file;
    let Some(head) = read_at(file, 0, 12) else { return Vec::new() };
    let count = if &head[..4] == b"ttcf" { u32::from_be_bytes([head[8], head[9], head[10], head[11]]).min(64) } else { 1 };
    let header = if count > 1 || &head[..4] == b"ttcf" { read_at(file, 0, 12 + 4 * count as usize) } else { Some(head) };
    let Some(header) = header else { return Vec::new() };
    let mut out = Vec::new();
    for index in 0..count {
        let Some(offset) = font_offset(&header, index) else { continue };
        // The directory: 12 bytes, then 16 per table
        let Some(start) = read_at(file, offset as u64, 12) else { continue };
        let tables = u16::from_be_bytes([start[4], start[5]]) as usize;
        let Some(dir) = read_at(file, offset as u64, 12 + tables * 16) else { continue };
        let Some(tables) = table_directory(&dir, 0) else { continue };
        let Some(name) = read_table(files, path, &tables, *b"name") else { continue };
        let os2 = read_table(files, path, &tables, *b"OS/2");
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

/// Families to try first, by the character's kind (`kind_of`), in order, with Chinese,
/// Japanese and Korean faces ordered by `locale` (`locale_from`'s, lower case).
fn preferred(kind: u8, emoji: bool, locale: &str) -> Vec<&'static str> {
    let cjk_order = || -> Vec<&'static str> {
        let lang = locale;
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

/// The system's fonts, loaded the first time they're needed into `system`: from `source`, else
/// this computer's (`SystemFontSource::installed`). A unit test of this crate never reads this
/// computer's: without a source of its own, its system has no fonts.
pub(crate) fn loaded<'a>(system: &'a mut Option<SystemFonts>, source: &Option<SystemFontSource>) -> &'a mut SystemFonts {
    system.get_or_insert_with(|| {
        let source = match source {
            Some(source) => source.clone(),
            #[cfg(test)]
            None => SystemFontSource::new(MemoryFontFiles::new(), Vec::new(), ""),
            #[cfg(not(test))]
            None => SystemFontSource::installed(),
        };
        SystemFonts::load(&source)
    })
}

impl SystemFonts {
    /// The fonts `source` has in its folders (and the folders in them).
    pub(crate) fn load(source: &SystemFontSource) -> SystemFonts {
        let files_in = &*source.files;
        let mut files = Vec::new();
        for dir in &source.folders {
            font_files(files_in, dir, 0, &mut files);
        }
        files.sort();
        files.dedup();
        let mut faces: Vec<SystemFace> = files.iter().flat_map(|p| faces_of(files_in, p)).collect();
        // Regular faces first, so a family's fallback is its plain face
        faces.sort_by_key(|f| (f.info.italic, (f.info.weight as i32 - 400).abs()));
        SystemFonts {
            faces,
            loaded: HashMap::new(),
            failed: Default::default(),
            files_read: HashMap::new(),
            orders: HashMap::new(),
            found: HashMap::new(),
            missing: [Vec::new(), Vec::new()],
            files: source.files.clone(),
            locale: source.locale.clone(),
            #[cfg(test)]
            searches: 0,
            #[cfg(test)]
            reads: 0,
        }
    }

    fn covers(&mut self, i: usize, c: char) -> bool {
        let face = &mut self.faces[i];
        if face.cmap.is_none() {
            face.cmap = Some(read_table(&*self.files, &face.path, &face.tables, *b"cmap").and_then(|t| Cmap::parse(&t)));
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
        for family in preferred(kind, emoji, &self.locale) {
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
        let face = &self.faces[i];
        let data: Option<Arc<[u8]>> = match self.files_read.get(&face.path).and_then(|kept| kept.upgrade()) {
            Some(data) => Some(data),
            None => {
                #[cfg(test)]
                {
                    self.reads += 1;
                }
                let data = self.files.open(&face.path).and_then(|mut file| {
                    let mut data = Vec::new();
                    file.read_to_end(&mut data).ok().map(|_| Arc::<[u8]>::from(data))
                });
                match &data {
                    Some(data) => self.files_read.insert(face.path.clone(), Arc::downgrade(data)),
                    None => self.files_read.remove(&face.path),
                };
                data
            }
        };
        let font = data.and_then(|data| Font::new(data, face.index).ok());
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

    /// The test fonts held in memory in folder `/fonts` (one in a folder of its own, one with
    /// an upper-case extension, and a file that isn't a font), so no test reads the disk.
    struct FontFolder(PathBuf, MemoryFontFiles);

    impl FontFolder {
        fn new() -> FontFolder {
            let dir = PathBuf::from("/fonts");
            let files = MemoryFontFiles::new();
            files.add(dir.join("cjk/NotoSansCJK-test.otf"), &include_bytes!("../tests/fonts/NotoSansCJK-test.otf")[..]);
            files.add(dir.join("Arabic.TTF"), &include_bytes!("../tests/fonts/NotoSansArabic-test.ttf")[..]);
            files.add(dir.join("emoji.ttf"), &include_bytes!("../tests/fonts/NotoColorEmoji-test.ttf")[..]);
            files.add(dir.join("notes.txt"), &b"not a font"[..]);
            files.add(dir.join("NotoSans-Bold.ttf"), &include_bytes!("../tests/fonts/NotoSans-Bold-test.ttf")[..]);
            files.add(dir.join("NotoSans-Italic.ttf"), &include_bytes!("../tests/fonts/NotoSans-Italic-test.ttf")[..]);
            FontFolder(dir, files)
        }

        /// The system's fonts as these.
        fn fonts(&self) -> SystemFonts {
            SystemFonts::load(&self.source(""))
        }

        fn source(&self, locale: &str) -> SystemFontSource {
            SystemFontSource::new(self.1.clone(), vec![self.0.clone()], locale)
        }

        fn files(&self) -> Vec<PathBuf> {
            let mut files = Vec::new();
            font_files(&self.1, &self.0, 0, &mut files);
            files
        }
    }

    #[test]
    fn font_files_are_found_in_folders_within_folders() {
        let folder = FontFolder::new();
        let files = folder.files();
        let mut names: Vec<String> = files.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, vec!["Arabic.TTF", "NotoSans-Bold.ttf", "NotoSans-Italic.ttf", "NotoSansCJK-test.otf", "emoji.ttf"]);
    }

    #[test]
    fn faces_are_listed_from_their_small_tables_and_maps_read_when_asked() {
        let folder = FontFolder::new();
        let mut fonts = folder.fonts();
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
        let folder = FontFolder::new();
        let mut fonts = folder.fonts();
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
    fn a_familys_bold_and_italic_faces_are_found_by_weight_and_slant() {
        let folder = FontFolder::new();
        let mut fonts = folder.fonts();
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
        let folder = FontFolder::new();
        let mut fonts = folder.fonts();
        let arabic = fonts.family("noto sans arabic").expect("found ignoring case");
        assert_eq!(arabic.info().family, "Noto Sans Arabic");
        assert!(Arc::ptr_eq(&arabic, &fonts.family("Noto Sans Arabic").unwrap()), "loaded once");
        assert!(fonts.family("Noto Color Emoji").is_none(), "a font of colour images only has no outlines to draw a heading with");
        assert!(fonts.family("Palatino Linotype").is_none());
    }

    #[test]
    fn families_are_tried_by_what_the_character_is() {
        let emoji = preferred(kind_of('😀'), true, "");
        assert_eq!(&emoji[..EMOJI.len()], &EMOJI);
        let han = preferred(kind_of('漢'), false, "");
        assert!(han.iter().position(|f| f.contains("CJK")) < han.iter().position(|f| *f == "DejaVu Sans"));
        assert_eq!(preferred(kind_of('س'), false, "")[0], "Noto Sans Arabic");
        assert_eq!(preferred(kind_of('a'), false, "")[0], "Noto Sans");
        assert_eq!(preferred(kind_of('한'), false, "")[0], "Noto Sans CJK KR");
        assert_eq!(preferred(kind_of('א'), false, "")[0], "Noto Sans Hebrew");
    }

    /// Chinese, Japanese and Korean faces are tried in the locale's order: Japanese first for
    /// Japanese, traditional Chinese for Taiwan and Hong Kong, simplified Chinese otherwise.
    #[test]
    fn the_locale_orders_chinese_japanese_and_korean_faces() {
        let first = |locale: &str| preferred(kind_of('漢'), false, locale)[0];
        assert_eq!(first("ja_jp.utf-8"), "Noto Sans CJK JP");
        assert_eq!(first("ko_kr.utf-8"), "Noto Sans CJK KR");
        assert_eq!(first("zh_tw.utf-8"), "Noto Sans CJK TC");
        assert_eq!(first("zh-hk"), "Noto Sans CJK TC");
        assert_eq!(first("en_us.utf-8"), "Noto Sans CJK SC");
        assert_eq!(first(""), "Noto Sans CJK SC");
        // Read from the first of LC_ALL, LC_CTYPE and LANG set, in lower case
        let env = |vars: &'static [(&'static str, &'static str)]| move |name: &str| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| OsString::from(v));
        assert_eq!(locale_from(&env(&[("LANG", "ja_JP.UTF-8"), ("LC_CTYPE", "ko_KR.UTF-8")])), "ko_kr.utf-8");
        assert_eq!(locale_from(&env(&[("LANG", "ja_JP.UTF-8"), ("LC_ALL", "zh_TW")])), "zh_tw");
        assert_eq!(locale_from(&env(&[("LANG", "ja_JP.UTF-8")])), "ja_jp.utf-8");
        assert_eq!(locale_from(&env(&[])), "");
        // And used for the faces found
        let folder = FontFolder::new();
        assert_eq!(SystemFonts::load(&folder.source("ja_JP.UTF-8")).locale, "ja_JP.UTF-8");
    }

    /// The folders searched come from the environment's variables, as each system keeps them.
    #[test]
    fn the_font_folders_are_the_systems_own() {
        let env = |name: &str| match name {
            "HOME" => Some(OsString::from("/home/someone")),
            "XDG_DATA_DIRS" => Some(OsString::from("/opt/share::/usr/share")),
            "WINDIR" => Some(OsString::from("D:\\Windows")),
            "LOCALAPPDATA" => Some(OsString::from("D:\\Local")),
            _ => None,
        };
        let dirs = font_dirs_from(&env);
        if cfg!(target_os = "windows") {
            assert_eq!(dirs, [PathBuf::from("D:\\Windows").join("Fonts"), PathBuf::from("D:\\Local").join("Microsoft\\Windows\\Fonts")]);
        } else if cfg!(target_os = "macos") {
            assert_eq!(dirs.last(), Some(&PathBuf::from("/home/someone/Library/Fonts")));
            assert!(dirs.contains(&PathBuf::from("/Library/Fonts")));
        } else {
            let expected = ["/opt/share/fonts", "/usr/share/fonts", "/home/someone/.local/share/fonts", "/home/someone/.fonts"].map(PathBuf::from);
            assert_eq!(dirs, expected);
            // XDG_DATA_HOME in place of ~/.local/share, and the usual data folders when none are set
            let set = |name: &str| (name == "XDG_DATA_HOME").then(|| OsString::from("/data"));
            assert_eq!(font_dirs_from(&set), ["/usr/local/share/fonts", "/usr/share/fonts", "/data/fonts"].map(PathBuf::from));
        }
    }

    #[test]
    fn a_font_that_cant_be_read_leaves_the_next_one_to_be_tried() {
        let folder = FontFolder::new();
        // A second CJK font, listed first by its family, whose file then goes
        folder.1.add(folder.0.join("broken.otf"), &include_bytes!("../tests/fonts/NotoSansCJK-test.otf")[..]);
        let mut fonts = folder.fonts();
        let broken = fonts.faces.iter().position(|f| f.path.ends_with("broken.otf")).unwrap();
        fonts.faces.swap(0, broken);
        // (Its characters known first, so it's the face tried, and loading it is what fails:
        // 2026-12-03, gone before they were read, it was never tried)
        assert!(fonts.covers(0, '漢') && fonts.covers(0, '字'));
        folder.1.remove(&folder.0.join("broken.otf"));
        let found = fonts.find('漢', false, false).unwrap();
        assert_eq!(found.info().family, "Noto Sans CJK JP", "the other copy, which is still there");
        // Never read again for another character (2026-12-03: it was, for each)
        let reads = fonts.reads;
        assert!(fonts.find('字', false, false).is_some());
        assert_eq!(fonts.reads, reads, "neither the broken one nor the one loaded read again");
    }

    #[test]
    fn each_character_is_searched_for_once_and_faces_put_in_order_once_for_each_kind() {
        let folder = FontFolder::new();
        let mut fonts = folder.fonts();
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

    /// A collection of `faces` fonts, each the font `font` (its tables shared, as a collection
    /// shares them).
    fn collection(font: &[u8], faces: u32) -> Vec<u8> {
        let start = 12 + 4 * faces;
        let mut data = b"ttcf".to_vec();
        data.extend([0, 1, 0, 0]);
        data.extend(faces.to_be_bytes());
        for _ in 0..faces {
            data.extend(start.to_be_bytes());
        }
        // A table's offset in the font's directory is from the start of the file
        let mut font = font.to_vec();
        let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
        for t in 0..tables {
            let at = 12 + t * 16 + 8;
            let offset = u32::from_be_bytes([font[at], font[at + 1], font[at + 2], font[at + 3]]) + start;
            font[at..at + 4].copy_from_slice(&offset.to_be_bytes());
        }
        data.extend(font);
        data
    }

    /// A collection's faces share one copy of its file, read once: each face loaded read the
    /// whole file again and kept a copy of its own.
    #[test]
    fn the_faces_of_a_collection_are_read_from_one_copy_of_its_file() {
        let folder = FontFolder::new();
        folder.1.add(folder.0.join("three.ttc"), collection(include_bytes!("../tests/fonts/NotoSansCJK-test.otf"), 3));
        let mut fonts = folder.fonts();
        let faces: Vec<usize> = (0..fonts.faces.len()).filter(|&i| fonts.faces[i].path.ends_with("three.ttc")).collect();
        assert_eq!(faces.len(), 3);
        let reads = fonts.reads;
        let loaded: Vec<Arc<Font>> = faces.iter().map(|&i| fonts.load_face(i).expect("a face of the collection")).collect();
        assert_eq!(fonts.reads - reads, 1, "the file is read for its first face alone");
        assert!(loaded.iter().all(|f| f.glyph_index('漢') != 0) && !Arc::ptr_eq(&loaded[0], &loaded[1]));
        // Once no face holds the file, it isn't kept: a face loaded later reads it again
        let weak = fonts.files_read[&folder.0.join("three.ttc")].clone();
        fonts.loaded.clear();
        drop(loaded);
        assert!(weak.upgrade().is_none(), "nothing keeps the file's bytes but its faces");
        assert!(fonts.load_face(faces[2]).is_some());
        assert_eq!(fonts.reads - reads, 2);
    }

    /// Folders are followed through links (font folders are often links into a package or a
    /// profile): those in memory here, the disk's in the end-to-end tests.
    #[test]
    fn fonts_in_a_linked_folder_are_found() {
        let folder = FontFolder::new();
        folder.1.add("/elsewhere/linked.otf", &include_bytes!("../tests/fonts/NotoSansCJK-test.otf")[..]);
        folder.1.link(folder.0.join("link"), "/elsewhere");
        let files = folder.files();
        assert!(files.iter().any(|p| p.ends_with("link/linked.otf")), "{files:?}");
        let mut fonts = folder.fonts();
        assert!(fonts.faces.iter().any(|f| f.path.ends_with("link/linked.otf")));
        assert!(fonts.find('漢', false, false).is_some(), "read through the link");
    }

    /// Files held in memory list as a folder's would, links followed, and read as they were
    /// given until removed.
    #[test]
    fn memory_font_files_list_and_read_like_a_folders() {
        let files = MemoryFontFiles::new();
        files.add("/a/one.ttf", &b"one"[..]);
        files.add("/a/b/two.ttf", &b"two"[..]);
        files.add("/c/three.ttf", &b"three"[..]);
        files.link("/a/to-c", "/c");
        files.link("/a/nowhere", "/missing");
        let listed = files.list(Path::new("/a"));
        let expected = [("/a/b", true), ("/a/nowhere", false), ("/a/one.ttf", false), ("/a/to-c", true)].map(|(p, f)| (PathBuf::from(p), f));
        assert_eq!(listed, expected);
        assert_eq!(files.list(Path::new("/a/to-c")), [(PathBuf::from("/a/to-c/three.ttf"), false)]);
        assert!(files.list(Path::new("/none")).is_empty());
        let mut read = String::new();
        files.open(Path::new("/a/to-c/three.ttf")).unwrap().read_to_string(&mut read).unwrap();
        assert_eq!(read, "three");
        files.clone().remove(Path::new("/c/three.ttf"));
        assert!(files.open(Path::new("/a/to-c/three.ttf")).is_none(), "a clone shares its files");
        assert!(files.open(Path::new("/a/to-c")).is_none(), "a link isn't a file");
    }
}
