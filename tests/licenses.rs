//! Every crate that ships a font says so in its licence: fonts here are under the SIL Open Font
//! License 1.1, so its `license` names `OFL-1.1` and the font's folder holds `OFL-1.1.txt`. In
//! the workspace every crate is checked; from this crate's own package, only this one.

use std::path::{Path, PathBuf};

const FONTS: [&str; 5] = ["ttf", "otf", "ttc", "woff", "woff2"];

/// A font's copyright notice (name ID 0, Windows Unicode English, then Mac Roman), or None when
/// it has none (fonts made here for tests) or isn't a plain sfnt.
fn copyright(data: &[u8]) -> Option<String> {
    let u16_at = |o: usize| data.get(o..o + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize);
    let u32_at = |o: usize| data.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let name = (0..u16_at(4)?).find_map(|i| (data.get(12 + i * 16..16 + i * 16)? == b"name").then(|| u32_at(20 + i * 16)).flatten())?;
    let (count, strings) = (u16_at(name + 2)?, name + u16_at(name + 4)?);
    let mut mac = None;
    for i in 0..count {
        let r = name + 6 + i * 12;
        let (platform, encoding, language, id) = (u16_at(r)?, u16_at(r + 2)?, u16_at(r + 4)?, u16_at(r + 6)?);
        let (len, off) = (u16_at(r + 8)?, u16_at(r + 10)?);
        let bytes = data.get(strings + off..strings + off + len)?;
        if id != 0 {
            continue;
        }
        if (platform, encoding, language) == (3, 1, 0x409) {
            return String::from_utf16(&bytes.chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>()).ok();
        }
        if platform == 1 && mac.is_none() {
            mac = Some(bytes.iter().map(|&b| b as char).collect());
        }
    }
    mac
}

/// The `key = "value"` in `[section]` of a Cargo.toml.
fn value(toml: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for line in toml.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == format!("[{section}]");
        } else if inside && let Some(rest) = line.strip_prefix(key) {
            let rest = rest.trim_start();
            if let Some(v) = rest.strip_prefix('=') {
                return Some(v.trim().trim_matches('"').to_string());
            }
            if rest.starts_with(".workspace") {
                return Some("workspace".into());
            }
        }
    }
    None
}

/// Font files in `dir`, leaving out other crates' folders, builds and what the package excludes.
fn fonts(dir: &Path, root: &Path, excluded: &[String], out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if path.is_dir() {
            let other_crate = path.join("Cargo.toml").exists();
            let left_out = dir == root && (excluded.iter().any(|e| e.trim_end_matches('/') == name) || name == "target" || name.starts_with('.'));
            if !other_crate && !left_out {
                fonts(&path, root, excluded, out);
            }
        } else if path.extension().is_some_and(|e| FONTS.contains(&e.to_string_lossy().to_lowercase().as_str())) {
            out.push(path);
        }
    }
}

#[test]
fn every_crate_shipping_a_font_names_its_licence() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = std::fs::read_to_string(here.join("Cargo.toml")).unwrap();
    let workspace_licence = value(&manifest, "workspace.package", "license");
    let members: Vec<PathBuf> = match value(&manifest, "workspace", "members") {
        Some(list) => list.trim_matches(['[', ']']).split(',').map(|m| here.join(m.trim().trim_matches('"'))).collect(),
        None => vec![here.to_path_buf()],
    };
    assert!(!members.is_empty());
    let mut wrong = Vec::new();
    let mut checked = 0;
    for crate_dir in members {
        let toml = std::fs::read_to_string(crate_dir.join("Cargo.toml")).unwrap();
        let name = value(&toml, "package", "name").unwrap();
        let mut licence = value(&toml, "package", "license").unwrap_or_default();
        if licence == "workspace" {
            licence = workspace_licence.clone().unwrap_or_default();
        }
        let excluded: Vec<String> = value(&toml, "package", "exclude").map(|l| l.trim_matches(['[', ']']).split(',').map(|e| e.trim().trim_matches('"').to_string()).collect()).unwrap_or_default();
        let mut found = Vec::new();
        fonts(&crate_dir, &crate_dir, &excluded, &mut found);
        checked += 1;
        if found.is_empty() {
            continue;
        }
        if !licence.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '.')).any(|id| id == "OFL-1.1") {
            wrong.push(format!("{name}: license \"{licence}\" ships {} without OFL-1.1", found[0].strip_prefix(&crate_dir).unwrap().display()));
        }
        for font in &found {
            let shown = font.strip_prefix(&crate_dir).unwrap().display();
            let Ok(ofl) = std::fs::read_to_string(font.parent().unwrap().join("OFL-1.1.txt")) else {
                wrong.push(format!("{name}: no OFL-1.1.txt beside {shown}"));
                continue;
            };
            // (The licence's own header is the notices of the fonts it covers, not its template's)
            if ofl.contains("<Copyright Holder>") || ofl.contains("<dates>") {
                wrong.push(format!("{name}: the OFL-1.1.txt beside {shown} still has the template's notice"));
            }
            if let Some(notice) = copyright(&std::fs::read(font).unwrap())
                && !ofl.contains(notice.trim().trim_end_matches('.'))
            {
                wrong.push(format!("{name}: the OFL-1.1.txt beside {shown} doesn't give its notice \"{notice}\""));
            }
        }
    }
    assert!(checked > 0);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
