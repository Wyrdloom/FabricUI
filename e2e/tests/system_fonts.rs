//! The system's fonts read from disk and this computer's environment, which the unit tests
//! (`fabric_text`'s `system` module) stand in for with fonts held in memory: folders within
//! folders and folders reached through links are searched, files that aren't fonts are passed
//! over, and this computer's font folders are found.

use fabric_text::{DiskFontFiles, Fonts, SystemFontSource};
use std::path::{Path, PathBuf};

const CJK: &[u8] = include_bytes!("../../FabricText/tests/fonts/NotoSansCJK-test.otf");
const ARABIC: &[u8] = include_bytes!("../../FabricText/tests/fonts/NotoSansArabic-test.ttf");

/// A folder of its own in the temporary folder, removed when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("fabric-ui-e2e-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fonts_from(folders: Vec<PathBuf>) -> Fonts {
    let mut fonts = Fonts::new();
    fonts.set_system_font_source(SystemFontSource::new(DiskFontFiles, folders, ""));
    fonts.set_system_fonts(true);
    fonts
}

#[test]
fn fonts_on_disk_are_found_in_folders_within_folders_and_through_links() {
    let fonts_dir = Folder::new("fonts");
    let elsewhere = Folder::new("elsewhere");
    std::fs::create_dir_all(fonts_dir.0.join("deeper/still")).unwrap();
    std::fs::write(fonts_dir.0.join("deeper/still/Arabic.TTF"), ARABIC).unwrap();
    std::fs::write(fonts_dir.0.join("notes.txt"), b"not a font").unwrap();
    std::fs::write(elsewhere.0.join("linked.otf"), CJK).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&elsewhere.0, fonts_dir.0.join("link")).unwrap();
    #[cfg(windows)]
    std::fs::copy(elsewhere.0.join("linked.otf"), fonts_dir.0.join("linked.otf")).unwrap();
    let mut fonts = fonts_from(vec![fonts_dir.0.clone()]);
    assert!(fonts.load_family(&["Noto Sans Arabic"]).is_some(), "found two folders down");
    assert!(fonts.load_family(&["Noto Sans CJK JP"]).is_some(), "found through the link");
}

#[test]
fn this_computers_font_folders_are_found_and_hold_fonts() {
    let source = SystemFontSource::installed();
    assert!(!source.folders().is_empty());
    assert!(source.folders().iter().all(|d| d.is_absolute()), "{:?}", source.folders());
    let any_font = source.folders().iter().any(|d| has_font(d, 0));
    assert!(any_font, "a font installed in one of {:?}", source.folders());
}

fn has_font(dir: &Path, depth: u8) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.flatten().any(|e| {
        let path = e.path();
        if path.is_dir() {
            depth < 6 && has_font(&path, depth + 1)
        } else {
            path.extension().and_then(|x| x.to_str()).is_some_and(|x| ["ttf", "otf", "ttc", "otc"].contains(&x.to_ascii_lowercase().as_str()))
        }
    })
}
