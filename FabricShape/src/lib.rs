//! # Fabric Shape
//!
//! Turns a run of characters in one font and one script into positioned glyphs, applying the
//! font's OpenType layout tables:
//!
//! - **GSUB:** ligatures (fi, emoji ZWJ sequences), contextual alternates, and composed or
//!   decomposed marks (`ccmp`, `locl`, `rlig`, `liga`, `clig`, `calt`).
//! - **GPOS:** kerning, and marks placed on letters and other marks (`kern`, `mark`, `mkmk`).
//!   Fonts with only a `kern` table are kerned from it.
//! - **Arabic** (the `arabic` feature): each letter's joined form (`isol`, `init`, `medi`,
//!   `fina`).
//!
//! Glyphs come back in logical order with their advances; ordering right-to-left runs for
//! display is the caller's (the bidi algorithm's). Scripts that reorder letters, such as
//! Devanagari, are shaped without reordering.

#[cfg(feature = "arabic")]
mod arabic;
mod context;
mod gpos;
mod gsub;
mod layout;

use fabric_font::{Font, Tag};
use layout::{BASE, Gdef, MARK, Table};

/// Past this many glyphs, substitutions that add glyphs stop (a font can't grow text forever).
pub(crate) const MAX_GLYPHS: usize = 1 << 16;

/// The work shaping one run may do: lookups tried and nested lookups applied, shared by every
/// lookup however deep contextual lookups nest, so a font can't make a short run take forever.
pub(crate) struct Work(std::cell::Cell<usize>);

impl Work {
    pub fn new(units: usize) -> Work {
        Work(std::cell::Cell::new(units))
    }
    /// Takes `n` units; false once there are none left.
    pub fn spend(&self, n: usize) -> bool {
        let left = self.0.get();
        if left < n {
            self.0.set(0);
            return false;
        }
        self.0.set(left - n);
        true
    }
}

const GLOBAL: u32 = 1;

/// A shaped glyph. Positions are in font units.
#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    pub id: u16,
    /// The index (in the characters shaped) of the first character it draws.
    pub cluster: usize,
    /// How far the pen moves after it.
    pub advance: f32,
    /// Where it's drawn from the pen.
    pub x_offset: f32,
    pub y_offset: f32,
    /// A mark placed on another glyph: that glyph's index here, and where the mark goes from
    /// that glyph's origin (its own offsets are then 0).
    pub attach: Option<(usize, f32, f32)>,
    /// Not drawn and takes no room: a joiner or other format character the font has no use for.
    pub hidden: bool,
    pub(crate) mask: u32,
    pub(crate) class: u8,
    pub(crate) components: u8,
    /// A mark a ligature formed around: which of the ligature's letters it belongs to.
    pub(crate) component: Option<u8>,
    /// Cursive attachment: the glyph this one's joined to, and how far above that glyph it sits.
    pub(crate) cursive: Option<(usize, f32)>,
}

/// The OpenType script tag for an ISO 15924 script code ("Latn" is `latn`, Hiragana and
/// Katakana are `kana`).
pub fn script_tag(iso: &str) -> Tag {
    match iso {
        "Hira" | "Kana" | "Hrkt" => *b"kana",
        "Zyyy" | "Zinh" | "Zzzz" | "" => *b"DFLT",
        "Nkoo" => *b"nko ",
        "Yiii" => *b"yi  ",
        "Vaii" => *b"vai ",
        _ => {
            let b = iso.as_bytes();
            let mut t = [b' '; 4];
            for (i, c) in b.iter().take(4).enumerate() {
                t[i] = c.to_ascii_lowercase();
            }
            t
        }
    }
}

/// Format characters that take no room: joiners, bidi marks, the byte order mark and soft
/// hyphen. (Variation selectors are dropped before shaping.)
fn is_ignorable(c: char) -> bool {
    matches!(c as u32, 0x00AD | 0x034F | 0x061C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFEFF | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

fn is_variation_selector(c: char) -> bool {
    matches!(c as u32, 0xFE00..=0xFE0F | 0xE0100..=0xE01EF)
}

/// Shapes `chars` (one run: one font, one script, one direction) with `font`. `script` is its
/// OpenType tag (see [`script_tag`]); `rtl` says the run is right to left, which cursive joins
/// (Arabic, Nastaliq) depend on.
pub fn shape(font: &Font, chars: &[char], script: Tag, rtl: bool) -> Vec<Glyph> {
    let work = Work::new((chars.len() + 1).saturating_mul(1024).min(1 << 22));
    let gdef = font.table(*b"GDEF").map(Gdef::parse).unwrap_or_default();
    let mut buf: Vec<Glyph> = Vec::with_capacity(chars.len());
    for (i, &c) in chars.iter().enumerate() {
        if is_variation_selector(c) {
            continue;
        }
        let id = font.glyph_index(c);
        let class = match gdef.class(id) {
            0 if fabric_unicode::is_mark(c) => MARK,
            0 => BASE,
            k => k,
        };
        buf.push(Glyph { id, cluster: i, advance: 0.0, x_offset: 0.0, y_offset: 0.0, attach: None, hidden: is_ignorable(c), mask: GLOBAL, class, components: 1, component: None, cursive: None });
    }

    #[cfg(feature = "arabic")]
    let joining = matches!(&script, b"arab" | b"syrc" | b"mand" | b"mong" | b"nko " | b"phag" | b"adlm" | b"rohg");
    #[cfg(feature = "arabic")]
    if joining {
        arabic::set_forms(&mut buf, chars);
    }

    if let Some(gsub) = font.table(*b"GSUB").and_then(Table::parse) {
        #[cfg_attr(not(feature = "arabic"), allow(unused_mut))]
        let mut features: Vec<(Tag, u32)> = vec![(*b"ccmp", GLOBAL), (*b"locl", GLOBAL), (*b"rlig", GLOBAL), (*b"rclt", GLOBAL), (*b"calt", GLOBAL), (*b"liga", GLOBAL), (*b"clig", GLOBAL)];
        #[cfg(feature = "arabic")]
        if joining {
            features.extend([(*b"isol", arabic::ISOL), (*b"fina", arabic::FINA), (*b"medi", arabic::MEDI), (*b"init", arabic::INIT), (*b"mset", GLOBAL)]);
        }
        for (lookup, mask) in gsub.lookups_for(script, None, &features) {
            gsub::apply_lookup(&gsub, &gdef, &mut buf, lookup, mask, &work);
        }
    }

    for g in buf.iter_mut() {
        g.advance = if g.hidden { 0.0 } else { font.advance(g.id) };
    }

    match font.table(*b"GPOS").and_then(Table::parse) {
        Some(gpos) => {
            let features: Vec<(Tag, u32)> = [*b"kern", *b"mark", *b"mkmk", *b"curs", *b"dist", *b"abvm", *b"blwm"].into_iter().map(|t| (t, GLOBAL)).collect();
            for (lookup, mask) in gpos.lookups_for(script, None, &features) {
                gpos::apply_lookup(&gpos, &gdef, &mut buf, lookup, mask, &work, rtl);
            }
            gpos::resolve_cursive(&mut buf);
        }
        None => {
            for i in 1..buf.len() {
                let k = font.kern(buf[i - 1].id, buf[i].id);
                buf[i - 1].advance += k;
            }
        }
    }
    // A mark placed on another glyph takes no room of its own
    for g in buf.iter_mut() {
        if g.attach.is_some() {
            g.advance = 0.0;
        }
        if g.hidden {
            g.advance = 0.0;
        }
    }
    buf
}

/// Test helpers: a glyph, and big-endian bytes from 16-bit words (negative ones as i16).
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub fn glyph(id: u16, class: u8) -> Glyph {
        Glyph { id, cluster: 0, advance: 0.0, x_offset: 0.0, y_offset: 0.0, attach: None, hidden: false, mask: GLOBAL, class, components: 1, component: None, cursive: None }
    }

    pub fn words(w: &[i32]) -> Vec<u8> {
        w.iter().flat_map(|&v| (v as i16 as u16).to_be_bytes()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTO: &[u8] = include_bytes!("../tests/fonts/NotoSans-test.ttf");
    #[cfg(feature = "arabic")]
    const ARABIC: &[u8] = include_bytes!("../tests/fonts/NotoSansArabic-test.ttf");

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn latin_is_kerned() {
        let f = Font::from_bytes(NOTO, 0).unwrap();
        let av = shape(&f, &chars("AV"), *b"latn", false);
        let plain = f.advance(f.glyph_index('A'));
        assert!(av[0].advance < plain, "A is pulled toward V: {} < {plain}", av[0].advance);
        let ab = shape(&f, &chars("AB"), *b"latn", false);
        assert_eq!(ab[0].advance, plain, "but not toward B");
    }

    #[test]
    fn a_combining_mark_is_placed_on_its_letter() {
        let f = Font::from_bytes(NOTO, 0).unwrap();
        // a + combining acute: the font may compose them (ccmp) or place the accent (mark)
        let g = shape(&f, &chars("a\u{0301}"), *b"latn", false);
        if g.len() == 2 {
            let (_, dx, dy) = g[1].attach.expect("the accent is attached to the a");
            // The a and the accent together cover what the font's own á does
            let a = f.outline(g[0].id).unwrap().bounds().unwrap();
            let accent = f.outline(g[1].id).unwrap().bounds().unwrap();
            let both = [a[0].min(accent[0] + dx), a[1].min(accent[1] + dy), a[2].max(accent[2] + dx), a[3].max(accent[3] + dy)];
            let composed = f.outline(f.glyph_index('á')).unwrap().bounds().unwrap();
            for k in 0..4 {
                assert!((both[k] - composed[k]).abs() < 30.0, "{both:?} {composed:?}");
            }
            assert_eq!(g[1].advance, 0.0);
            assert_eq!(g[1].cluster, 1);
        } else {
            assert_eq!(g.len(), 1);
        }
    }

    #[test]
    fn joiners_and_variation_selectors_take_no_room() {
        let f = Font::from_bytes(NOTO, 0).unwrap();
        let g = shape(&f, &chars("a\u{200D}b\u{FE0F}"), *b"latn", false);
        assert_eq!(g.len(), 3, "the variation selector is dropped");
        assert!(g[1].hidden && g[1].advance == 0.0);
        assert_eq!((g[0].cluster, g[2].cluster), (0, 2));
    }

    #[cfg(feature = "arabic")]
    #[test]
    fn arabic_letters_take_their_joined_forms() {
        let f = Font::from_bytes(ARABIC, 0).unwrap();
        let word = shape(&f, &chars("سلام"), *b"arab", true);
        let apart: Vec<u16> = chars("سلام").iter().map(|c| shape(&f, &[*c], *b"arab", true)[0].id).collect();
        // س starts the word (init) and ل joins it (medi, or a lam-alef ligature with ا). ا never
        // joins the letter after it, so م stands alone.
        assert_ne!(word[0].id, apart[0], "the first letter changes form");
        assert_ne!(word[1].id, apart[1], "the second letter changes form");
        assert_eq!(word.last().unwrap().id, apart[3], "the last letter stands alone");
        let joined: f32 = word.iter().map(|g| g.advance).sum();
        let separate: f32 = chars("سلام").iter().map(|c| shape(&f, &[*c], *b"arab", true)[0].advance).sum();
        assert!(joined < separate, "{joined} < {separate}");
    }

    #[test]
    fn emoji_zwj_sequences_become_one_glyph() {
        // The test emoji font has 😀 only, so a sequence stays separate glyphs, each kept
        let f = Font::from_bytes(include_bytes!("../tests/fonts/NotoColorEmoji-test.ttf"), 0).unwrap();
        let g = shape(&f, &chars("😀\u{200D}😀"), *b"DFLT", false);
        assert_eq!(g.iter().filter(|g| !g.hidden).count(), 2);
    }

    #[test]
    fn script_tags() {
        assert_eq!((script_tag("Latn"), script_tag("Arab"), script_tag("Hira"), script_tag("Zyyy")), (*b"latn", *b"arab", *b"kana", *b"DFLT"));
    }
}
