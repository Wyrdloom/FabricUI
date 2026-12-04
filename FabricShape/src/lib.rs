//! # Fabric Shape
//!
//! Turns a run of characters in one font and one script into positioned glyphs, applying the
//! font's OpenType layout tables:
//!
//! - **GSUB:** ligatures (fi, emoji ZWJ sequences), contextual alternates, and composed or
//!   decomposed marks (`ccmp`, `locl`, `rlig`, `liga`, `clig`, `calt`).
//! - **GPOS:** kerning, and marks placed on letters and other marks (`kern`, `mark`, `mkmk`).
//!   Fonts whose GPOS doesn't kern the script are kerned from their `kern` table.
//! - **Default-ignorable characters** (joiners, bidi marks, soft hyphens) are passed over as
//!   HarfBuzz passes them: ligatures and kerning reach across them, ZWNJ stops a ligature, and
//!   Arabic's features don't pass over ZWJ.
//! - **Normalising** first, as HarfBuzz does: characters the font hasn't got taken apart, marks
//!   sorted by combining class, and letters and marks put together where the font has the
//!   composed character (so `e` with a dot below and a circumflex is drawn as `ệ`).
//! - **Arabic** (the `arabic` feature): each letter's joined form (`isol`, `init`, `medi`,
//!   `fina`, and Syriac Alaph's `fin2`, `fin3` and `med2`), with the features applied in
//!   HarfBuzz's stages for the script; Syriac, Mongolian, N'Ko, Sogdian and the other joining
//!   scripts too.
//! - **Indic, Khmer, Myanmar and the Universal Shaping Engine** (`indic`, `khmer`, `universal`),
//!   ported from HarfBuzz 15.0.0's: syllables found by each shaper's grammar, dotted circles for broken
//!   ones, letters and matras put in visual order, reph, half, below-base, post-base and
//!   pre-base forms, and the features applied in HarfBuzz's stages with its reordering between
//!   them, for Devanagari, Bengali, Tamil and the other Indic scripts, Khmer, Myanmar, and
//!   Tibetan, Javanese, Balinese, Sinhala and the rest.
//! - **The shaper HarfBuzz would pick:** Syriac, and the scripts HarfBuzz gives its Indic,
//!   Myanmar and Universal shapers, are shaped as its default shaper shapes Latin when the
//!   font's GSUB has only DFLT or latn for them (Syriac only DFLT): their letters don't join,
//!   they're normalised, and they're kerned from the `kern` table.
//!
//! **Broken fonts:** Fabric matches HarfBuzz on valid fonts, and on the null offsets OpenType
//! defines as empty (a script, feature, lookup, subtable, class table, anchor or record the font
//! leaves out), which HarfBuzz reads as empty. A table HarfBuzz's sanitizer rejects (an offset or
//! a count past its end, an extension pointing nowhere) HarfBuzz drops whole; Fabric instead reads
//! as much of it as it can and reads past nothing: what it can't read applies nothing, and an
//! offset it can't read is never taken for a null one.
//!
//! Glyphs come back in logical order with their advances; ordering right-to-left runs for
//! display is the caller's (the bidi algorithm's). Right to left, characters with a mirrored
//! character the font has (brackets) are drawn as it, and the rest take `rtlm`; every run takes
//! `ltra` and `ltrm`, or `rtla`, as HarfBuzz applies them.
//!
//! Parts are ported from HarfBuzz (the shapers' logic and, through its own generators, their
//! character tables), under HarfBuzz's licence (`tools/harfbuzz/COPYING`, MIT-Modern-Variant);
//! the tables also hold Unicode's character data (Unicode-3.0) and Microsoft's additions to it
//! for the Universal Shaping Engine (`tools/harfbuzz/ms-use/COPYING`, MIT).

#[cfg(feature = "arabic")]
mod arabic;
mod buffer;
mod context;
mod gpos;
mod gsub;
mod indic;
mod khmer;
mod layout;
mod normalize;
mod syllabic;
mod syllabic_tables;
mod universal;

use buffer::Run;
use fabric_font::{Font, Tag};
use layout::{BASE, Feature, Gdef, MARK, Table};
use normalize::{Shaper, ZeroMarks};

/// A run may grow by this many glyphs; past that, substitutions that add glyphs stop (a font
/// can't grow text forever). One-for-one substitutions go on however long the run is.
pub(crate) const MAX_GLYPHS: usize = 1 << 16;

/// The work shaping one run may do, shared by every lookup however deep contextual lookups nest,
/// so a font can't make a run take longer than its length allows. Every step is a unit: each
/// glyph a lookup passes over, each subtable, rule and ligature tried, each glyph stepped over
/// looking for the next one, each glyph the run's buffer moves or writes (the buffer charges
/// these itself), each lookup read, and each script, feature and lookup record read finding a
/// run's lookups. Once it's spent, lookups stop.
pub(crate) struct Work {
    left: std::cell::Cell<usize>,
    units: usize,
    ran_out: std::cell::Cell<bool>,
    /// HarfBuzz's buffer serial, which ligature ids come from.
    serial: std::cell::Cell<u8>,
}

/// The work a run may do for each of its characters (and for 16 more, so a short run has room
/// for a font's many lookups). Ordinary fonts take far less: Noto Sans about 40 units a
/// character, Noto Nastaliq Urdu, with hundreds of lookups, about 1,700.
const WORK_PER_CHAR: usize = 8192;

impl Work {
    pub fn new(units: usize) -> Work {
        Work { left: std::cell::Cell::new(units), units, ran_out: std::cell::Cell::new(false), serial: std::cell::Cell::new(0) }
    }
    /// A new ligature id, 1 to 7 (as HarfBuzz's `_hb_allocate_lig_id` takes the run's next
    /// serial number, skipping 0).
    pub fn lig_id(&self) -> u8 {
        loop {
            let next = self.serial.get().wrapping_add(1);
            let next = if next == 0 { 1 } else { next };
            self.serial.set(next);
            if next & 0x07 != 0 {
                return next & 0x07;
            }
        }
    }
    /// Takes `n` units; false once there are none left.
    pub fn spend(&self, n: usize) -> bool {
        let left = self.left.get();
        if left < n {
            self.left.set(0);
            self.ran_out.set(true);
            return false;
        }
        self.left.set(left - n);
        true
    }
    /// The units taken so far.
    pub fn spent(&self) -> usize {
        self.units - self.left.get()
    }
}

pub(crate) const GLOBAL: u32 = 1;

/// A shaped glyph. Positions are in font units.
#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    pub id: u16,
    /// The index (in the characters shaped) of the first character it draws. Clusters merge as
    /// HarfBuzz's monotone-characters level (`HB_BUFFER_CLUSTER_LEVEL_MONOTONE_CHARACTERS`)
    /// merges them: where characters compose or decompose, marks are put in order, or glyphs
    /// ligate, they take the smallest, so clusters never go backwards; a mark otherwise keeps
    /// its own (checked against HarfBuzz 2026-12-03).
    pub cluster: usize,
    /// How far the pen moves after it.
    pub advance: f32,
    /// Where it's drawn from the pen.
    pub x_offset: f32,
    pub y_offset: f32,
    /// A mark placed on another glyph: that glyph's index here, and where the mark goes from
    /// that glyph's origin, adjustments made to the mark after it was placed included (its own
    /// offsets are then 0). While GPOS runs, the vertical part is the mark's height from the
    /// baseline instead (see `gpos::height`).
    pub attach: Option<(usize, f32, f32)>,
    /// Not drawn and takes no room: a joiner or other format character the font has no use for.
    pub hidden: bool,
    /// What a default-ignorable character is to lookups' matching (`layout::IGNORABLE` and the
    /// rest), 0 for other characters and once a substitution has replaced its glyph.
    pub(crate) ignorable: u8,
    pub(crate) mask: u32,
    pub(crate) class: u8,
    /// Which ligature it's in and where, as HarfBuzz keeps it (`lig_props`): a ligature id in
    /// the top 3 bits; for a ligature, `IS_LIG_BASE` and how many letters it's of in the low 4;
    /// for a mark a ligature formed around, which of its letters (from 1) the mark is on, and
    /// for one of a multiple substitution's glyphs, which (from 0), in the low 4. See the
    /// `lig_*` methods.
    pub(crate) lig_props: u8,
    /// Cursive attachment: the glyph this one's joined to, and how far above that glyph joining
    /// put it (its y offset holds its own moves since). Never set with `attach`.
    pub(crate) cursive: Option<(usize, f32)>,
    /// A space the font hasn't got, drawn with U+0020's glyph: how wide.
    pub(crate) space: Option<normalize::Space>,
    /// The syllable it's in, as the Indic, Khmer, Myanmar and Universal shapers find them
    /// (`syllabic`): a number from 1 to 15 in the high 4 bits, its kind in the low (0: none).
    pub(crate) syllable: u8,
    /// Its character's category and position to those shapers (`syllabic_tables`).
    pub(crate) category: u8,
    pub(crate) position: u8,
    /// What substitutions made of it, as HarfBuzz keeps it: `SUBSTITUTED`, `LIGATED`,
    /// `MULTIPLIED`.
    pub(crate) props: u8,
    /// A word starts after its character (a control, number, punctuation, symbol or space), as
    /// the Indic shaper asks before a left matra.
    pub(crate) word_ends: bool,
    /// Its character is a mark (Unicode's general category M*), as the Universal shaper asks
    /// after a ZWNJ.
    pub(crate) unicode_mark: bool,
}

/// A substitution replaced the glyph (cleared by the Universal shaper between its stages).
pub(crate) const SUBSTITUTED: u8 = 1;
/// A ligature substitution made it.
pub(crate) const LIGATED: u8 = 2;
/// A multiple substitution made it (one of several glyphs in place of one).
pub(crate) const MULTIPLIED: u8 = 4;

/// A ligature's own `lig_props` bit.
pub(crate) const IS_LIG_BASE: u8 = 0x10;

impl Glyph {
    /// Its ligature id: the ligature it is, or that it's a mark formed around (0: none).
    pub(crate) fn lig_id(&self) -> u8 {
        self.lig_props >> 5
    }
    /// Which letter of its ligature it's on (from 1), or which of a multiple substitution's
    /// glyphs it is (from 0); 0 for a ligature itself.
    pub(crate) fn lig_comp(&self) -> u8 {
        if self.lig_props & IS_LIG_BASE != 0 { 0 } else { self.lig_props & 0x0f }
    }
    /// How many letters it's of: a ligature's count (in 4 bits), 1 for any other glyph.
    pub(crate) fn lig_num_comps(&self) -> u8 {
        if self.class == layout::LIGATURE && self.lig_props & IS_LIG_BASE != 0 { self.lig_props & 0x0f } else { 1 }
    }
    /// How many letters it adds to a ligature it becomes part of: none for a multiple
    /// substitution's glyph after its first (HarfBuzz's issue 4969).
    pub(crate) fn lig_num_comps_in_ligation(&self) -> u8 {
        if self.props & MULTIPLIED != 0 && self.lig_comp() != 0 { 0 } else { self.lig_num_comps() }
    }
    pub(crate) fn set_lig_for_ligature(&mut self, id: u8, comps: usize) {
        self.lig_props = id << 5 | IS_LIG_BASE | (comps & 0x0f) as u8;
    }
    pub(crate) fn set_lig_for_mark(&mut self, id: u8, comp: usize) {
        self.lig_props = id << 5 | (comp & 0x0f) as u8;
    }
}

/// The OpenType script tag for an ISO 15924 script code ("Latn" is `latn`, Hiragana and
/// Katakana are `kana`).
pub fn script_tag(iso: &str) -> Tag {
    match iso {
        "Hira" | "Kana" | "Hrkt" => *b"kana",
        "Zyyy" | "Zinh" | "Zzzz" | "" => *b"DFLT",
        "Nkoo" => *b"nko ",
        "Laoo" => *b"lao ",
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
    // (Not U+180F, Mongolian's fourth variation selector, which HarfBuzz draws: 2026-12-03, it
    // was hidden)
    matches!(c as u32, 0x00AD | 0x034F | 0x061C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFEFF | 0xFFF0..=0xFFF8 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

/// The characters HarfBuzz takes for default-ignorable when lookups match: Unicode's
/// Default_Ignorable_Code_Point, without the Hangul fillers and U+180F (as HarfBuzz lists them).
fn is_default_ignorable(c: char) -> bool {
    matches!(c as u32, 0x00AD | 0x034F | 0x061C | 0x17B4 | 0x17B5 | 0x180B..=0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFE00..=0xFE0F | 0xFEFF | 0xFFF0..=0xFFF8 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

/// What character `c` is to lookups' matching (see [`layout::Lookup::skip`]): `passable` says a
/// combining grapheme joiner kept no marks from being sorted.
fn ignorable_flags(c: char, passable: bool) -> u8 {
    use layout::{GSUB_KEEPS, IGNORABLE, ZWJ, ZWNJ};
    if !is_default_ignorable(c) {
        return 0;
    }
    IGNORABLE
        | match c {
            '\u{200C}' => ZWNJ,
            '\u{200D}' => ZWJ,
            '\u{180B}'..='\u{180D}' | '\u{E0020}'..='\u{E007F}' => GSUB_KEEPS,
            '\u{034F}' if !passable => GSUB_KEEPS,
            _ => 0,
        }
}

/// The scripts whose letters join: those HarfBuzz's Arabic shaper and Universal Shaping Engine
/// give joined forms.
fn joining(script: Tag) -> bool {
    matches!(&script, b"arab" | b"syrc" | b"adlm" | b"chrs" | b"mand" | b"mani" | b"mong" | b"nko " | b"ougr" | b"phag" | b"phlp" | b"rohg" | b"sogd")
}

/// Whether the run's letters take their joined forms (with the `arabic` feature): a joining
/// script, unless HarfBuzz shapes it with its default shaper (see [`normalize::shaper`]), which
/// doesn't join letters. Arabic and Syriac are shaped as HarfBuzz's Arabic shaper shapes them,
/// the rest (Mongolian, N'Ko and the others) as its Universal Shaping Engine does
/// (`universal`).
#[cfg(feature = "arabic")]
fn joins(script: Tag, shaper: Shaper) -> bool {
    shaper != Shaper::Default && joining(script)
}

/// The GSUB features shaping `script` applies (with a shaper that doesn't find syllables), in
/// HarfBuzz's stages, and the steps finding out whether the font has `rclt` took. Most scripts'
/// are one stage. HarfBuzz's Arabic shaper applies `ccmp` and `locl`, then each joined form in
/// turn, then `rlig` (alone, for Arabic), then `calt` (with `rclt`, `liga` and the rest when the
/// font has `rclt`), then the rest; all but `rclt` "manual ZWJ", so their input doesn't pass
/// over ZWJ.
fn gsub_features(script: Tag, shaper: Shaper, gsub: &Table, gpos: Option<&Table>, rtl: bool) -> (Vec<Feature>, usize) {
    let f = |tag: &[u8; 4], mask: u32, stage: u8, auto_zwj: bool| Feature { tag: *tag, mask, stage, auto_zwj, auto_zwnj: true, per_syllable: false };
    #[cfg(feature = "arabic")]
    let forms = [(b"isol", arabic::ISOL), (b"fina", arabic::FINA), (b"fin2", arabic::FIN2), (b"fin3", arabic::FIN3), (b"medi", arabic::MEDI), (b"med2", arabic::MED2), (b"init", arabic::INIT)];
    #[cfg(not(feature = "arabic"))]
    let forms: [(&[u8; 4], u32); 0] = [];
    if shaper == Shaper::Arabic {
        let mut v = vec![f(b"ccmp", GLOBAL, 0, false), f(b"locl", GLOBAL, 0, false)];
        // Each form its own stage
        v.extend(forms.iter().enumerate().map(|(k, &(tag, mask))| f(tag, mask, 1 + k as u8, false)));
        let mut stage = 8;
        v.push(f(b"rlig", GLOBAL, stage, false));
        if &script == b"arab" {
            stage += 1;
        }
        v.push(f(b"calt", GLOBAL, stage, false));
        let (in_gsub, mut steps) = gsub.has_feature(script, None, *b"rclt");
        let in_gpos = !in_gsub
            && gpos.is_some_and(|gpos| {
                let (has, more) = gpos.has_feature(script, None, *b"rclt");
                steps += more;
                has
            });
        if !in_gsub && !in_gpos {
            stage += 1;
        }
        v.extend([f(b"liga", GLOBAL, stage, false), f(b"clig", GLOBAL, stage, false), f(b"mset", GLOBAL, stage, false), f(b"rclt", GLOBAL, stage, true)]);
        // (After the direction's features, in a stage of their own: HarfBuzz's Arabic shaper
        // pauses after them)
        for x in &mut v {
            x.stage += 1;
        }
        v.extend(direction_features(rtl));
        return (v, steps);
    }
    let rest = [b"rlig", b"rclt", b"calt", b"liga", b"clig"];
    let mut v = vec![f(b"ccmp", GLOBAL, 0, true), f(b"locl", GLOBAL, 0, true)];
    v.extend(rest.iter().map(|tag| f(tag, GLOBAL, 0, true)));
    v.extend(direction_features(rtl));
    (v, 0)
}

/// Mirrored forms' features, which HarfBuzz applies to every script before the shaper's own:
/// `ltra` and `ltrm` left to right, `rtla` right to left, and `rtlm` to the glyphs whose
/// characters weren't mirrored (`RTLM`, see `normalize::mirror`), all in the first stage (2026-12-03: none
/// were applied, so a Phags-pa font's mirrored forms weren't drawn).
fn direction_features(rtl: bool) -> Vec<Feature> {
    if rtl {
        vec![Feature::global(*b"rtla"), Feature { mask: RTLM, ..Feature::global(*b"rtlm") }]
    } else {
        vec![Feature::global(*b"ltra"), Feature::global(*b"ltrm")]
    }
}

/// The mask of glyphs `rtlm` applies to.
pub(crate) const RTLM: u32 = 1 << 16;

/// The features HarfBuzz adds for every script after the shaper's own (`common_features` and
/// `horizontal_features`), those GSUB has: applied to every glyph, together, in the plan's last
/// stage, but for those the shaper added before (`ccmp` and `locl`), which keep their stage.
/// `liga` too, unless the shaper turns it off (Indic, Khmer).
pub(crate) fn syllabic_common_features(p: &mut syllabic::Plan, liga: bool) {
    for tag in [b"ccmp", b"locl", b"rlig", b"calt", b"clig", b"liga", b"rclt"] {
        if liga || tag != b"liga" {
            p.add(tag, syllabic::GLOBAL_F, 0);
        }
    }
}

/// Whether HarfBuzz's `shaper` kerns from a `kern` table (when GPOS doesn't kern the script):
/// its Thai, Indic, Khmer, Myanmar and Universal shapers don't.
fn kerns_by_table(shaper: Shaper) -> bool {
    shaper != Shaper::Thai && !shaper.syllabic()
}

/// Kerns pairs from the font's `kern` table, as HarfBuzz does when GPOS has no `kern` feature for
/// the script: each glyph with the next one that isn't a mark or a default-ignorable character,
/// left to right on screen, half the kerning on the first glyph's advance and half moving the
/// second. Each glyph stepped over and each pair looked up is a unit of work.
fn kern_by_table(font: &Font, buf: &mut [Glyph], rtl: bool, work: &Work) {
    let n = buf.len();
    // The glyph at place `k` from the left
    let at = |k: usize| if rtl { n - 1 - k } else { k };
    let mut i = 0;
    while i < n {
        let mut j = i + 1;
        while j < n && (buf[at(j)].class == MARK || buf[at(j)].ignorable & layout::IGNORABLE != 0) {
            if !work.spend(1) {
                return;
            }
            layout::op();
            j += 1;
        }
        if j == n {
            break;
        }
        if !work.spend(1) {
            return;
        }
        layout::op();
        let (left, right) = (at(i), at(j));
        let kern = font.kern(buf[left].id, buf[right].id) as i32;
        if kern != 0 {
            let first = kern >> 1;
            let second = (kern - first) as f32;
            buf[left].advance += first as f32;
            buf[right].advance += second;
            buf[right].x_offset += second;
        }
        i = j;
    }
}

/// Takes the advance off every glyph of class mark (by GDEF, or as guessed from its character),
/// whether or not a lookup placed it, as HarfBuzz does; with `hang`, moving it back by its
/// advance so it stays where it was.
fn zero_mark_advances(buf: &mut [Glyph], hang: bool) {
    for g in buf.iter_mut().filter(|g| g.class == MARK) {
        if hang {
            g.x_offset -= g.advance;
        }
        g.advance = 0.0;
    }
}

fn is_variation_selector(c: char) -> bool {
    matches!(c as u32, 0xFE00..=0xFE0F | 0xE0100..=0xE01EF)
}

/// Shapes `chars` (one run: one font, one script, one direction) with `font`. `script` is its
/// OpenType tag (see [`script_tag`]); `rtl` says the run is right to left, which cursive joins
/// (Arabic, Nastaliq) depend on.
///
/// Its time is in step with the run's length, whatever the font: each character (and 16 more)
/// gives the run a fixed amount of work for the font's lookups, and lookups past what the run
/// was given are left out (its glyphs placed as they are). There's no ceiling for the whole run
/// beyond that, as a long run of a font with many lookups (Nastaliq) needs all of it: a caller
/// shaping text of any length (a file, a paste) bounds the runs it shapes or how often, as
/// Fabric UI's editor lays out only the part of a line in view.
pub fn shape(font: &Font, chars: &[char], script: Tag, rtl: bool) -> Vec<Glyph> {
    shape_counted(font, chars, script, rtl).0
}

/// What shaping a run took: units of work, whether they ran out (lookups were cut off), and
/// glyphs moved in the buffer.
#[derive(Debug)]
#[cfg_attr(not(test), allow(dead_code, reason = "read by the tests that check shaping does only the work it's charged"))]
pub(crate) struct Counts {
    pub work: usize,
    pub ran_out: bool,
    pub moves: usize,
}

/// `shape`, and what it took.
pub(crate) fn shape_counted(font: &Font, chars: &[char], script: Tag, rtl: bool) -> (Vec<Glyph>, Counts) {
    let work = Work::new((chars.len() + 16).saturating_mul(WORK_PER_CHAR));
    let gdef = font.table(*b"GDEF").map(Gdef::parse).unwrap_or_default();
    // HarfBuzz's Hebrew shaper (its only one with a GPOS script of its own) applies GPOS only
    // when the script it picks there is `hebr`, not one it falls back to: otherwise the font is
    // positioned as one without GPOS, kerned by its `kern` table
    let gpos = font.table(*b"GPOS").and_then(Table::parse).filter(|gpos| {
        if &script != b"hebr" {
            return true;
        }
        let (chosen, steps) = gpos.chosen_script(script);
        work.spend(steps);
        chosen == Some(*b"hebr")
    });
    let gsub = font.table(*b"GSUB").and_then(Table::parse);
    // Hebrew alone asks whether the font places marks: whether it applies GPOS, and its
    // language system lists a `mark` feature (not as its required one) in GPOS or GSUB, lookups
    // or not, as HarfBuzz asks for the feature's mask
    let has_gpos_mark = &script == b"hebr"
        && gpos.is_some()
        && [gpos.as_ref(), gsub.as_ref()].into_iter().flatten().any(|t| {
            let (has, steps) = t.has_feature(script, None, *b"mark");
            work.spend(steps);
            has
        });
    let (shaper, zero, chosen, steps) = normalize::shaper(script, gsub.as_ref());
    work.spend(steps);
    let mut text = normalize::chars(chars);
    // (Vowels that look like another get a dotted circle between them, before normalising)
    if matches!(shaper, Shaper::Indic | Shaper::Universal) {
        text = syllabic::vowel_constraints(text, script);
    }
    if rtl {
        normalize::mirror(font, &mut text);
    }
    let text = normalize::normalize(font, text, shaper, has_gpos_mark, &work);
    let mut buf: Vec<Glyph> = Vec::with_capacity(text.len());
    // Each glyph's character, after normalising
    let mut glyph_chars: Vec<char> = Vec::with_capacity(text.len());
    for &normalize::Char { c, cluster, space, passable, source, props, rtlm, .. } in &text {
        if is_variation_selector(c) {
            continue;
        }
        let id = font.glyph_index(c);
        // GDEF's class (0 for a glyph it leaves out), or for a font without GDEF classes one
        // guessed from the character's properties as HarfBuzz guesses it: a mark only for a
        // nonspacing mark that isn't default-ignorable
        let class = if gdef.has_classes() {
            gdef.class(id)
        } else if fabric_unicode::is_nonspacing_mark(props) && !is_default_ignorable(props) {
            MARK
        } else {
            BASE
        };
        // Its category and position to the syllabic shapers
        let (category, position) = match shaper {
            Shaper::Indic | Shaper::Khmer | Shaper::Myanmar => syllabic::lookup(syllabic_tables::INDIC, source, (indic::cat::X, indic::pos::END)),
            Shaper::Universal => (syllabic::lookup(syllabic_tables::USE, source, universal::cat::O), 0),
            _ => (0, 0),
        };
        buf.push(Glyph {
            id,
            cluster,
            advance: 0.0,
            x_offset: 0.0,
            y_offset: 0.0,
            attach: None,
            hidden: is_ignorable(c),
            ignorable: ignorable_flags(c, passable),
            mask: if rtlm { GLOBAL | RTLM } else { GLOBAL },
            class,
            lig_props: 0,
            cursive: None,
            space,
            syllable: 0,
            category,
            position,
            props: 0,
            word_ends: syllabic::word_ends(props),
            unicode_mark: fabric_unicode::is_mark(props),
        });
        glyph_chars.push(c);
    }

    #[cfg(feature = "arabic")]
    if joins(script, shaper) {
        arabic::set_forms(&mut buf, &glyph_chars);
    }
    #[cfg(not(feature = "arabic"))]
    let _ = &glyph_chars;

    // GSUB, stage by stage, with the shaper's work between stages
    let has = |tag: &[u8; 4]| {
        [gsub.as_ref(), gpos.as_ref()].into_iter().flatten().any(|t| {
            let (has, steps) = t.has_feature(script, None, *tag);
            work.spend(steps);
            has
        })
    };
    let plan = match shaper {
        Shaper::Indic => Some(indic::plan()),
        Shaper::Khmer => Some(khmer::khmer_plan()),
        Shaper::Myanmar => Some(khmer::myanmar_plan()),
        Shaper::Universal => Some(universal::plan()),
        _ => None,
    };
    let (features, pauses) = match (&plan, &gsub) {
        (Some(plan), _) => (plan.features.iter().copied().chain(direction_features(rtl)).collect(), plan.pauses.clone()),
        (None, Some(gsub)) => {
            let (features, steps) = gsub_features(script, shaper, gsub, gpos.as_ref(), rtl);
            work.spend(steps);
            (features, Vec::new())
        }
        (None, None) => (Vec::new(), Vec::new()),
    };
    let lookups = match &gsub {
        Some(gsub) => {
            let (lookups, steps) = gsub.lookups_counted(script, None, &features);
            work.spend(steps);
            lookups
        }
        None => Vec::new(),
    };
    // What the pauses need to know of the font
    let indic = plan.as_ref().filter(|_| shaper == Shaper::Indic).map(|p| indic::Indic::new(script, chosen, p, has, font));
    let khmer = (shaper == Shaper::Khmer).then(|| khmer::Khmer { masks: [(b"pref", khmer::PREF), (b"blwf", khmer::BLWF), (b"abvf", khmer::ABVF), (b"pstf", khmer::PSTF), (b"cfar", khmer::CFAR)].map(|(t, m)| if has(t) { m } else { 0 }) });
    let use_rphf = shaper == Shaper::Universal && has(b"rphf");
    let use_topographical = shaper == Shaper::Universal && !joining(script);
    let last = lookups.iter().map(|l| l.stage).chain(pauses.iter().map(|p| p.0)).max().unwrap_or(0);
    let mut moves = 0;
    let mut glyphs = buf;
    for stage in 0..=last {
        if let Some(gsub) = &gsub
            && lookups.iter().any(|l| l.stage == stage)
        {
            let mut run = Run::new(glyphs, &work);
            for l in lookups.iter().filter(|l| l.stage == stage) {
                gsub::apply_lookup(gsub, &gdef, &mut run, l, &work);
            }
            moves += run.moves;
            glyphs = run.into_vec();
        }
        let ctx = syllabic::Ctx { font, gsub: gsub.as_ref(), lookups: &lookups, script, work: &work };
        for &(_, pause) in pauses.iter().filter(|p| p.0 == stage) {
            use syllabic::Pause;
            match pause {
                Pause::Syllables => match shaper {
                    Shaper::Indic => indic::setup_syllables(&mut glyphs, &work),
                    Shaper::Khmer => khmer::khmer_syllables(&mut glyphs, &work),
                    Shaper::Myanmar => khmer::myanmar_syllables(&mut glyphs, &work),
                    _ => universal::setup_syllables(&mut glyphs, use_rphf, use_topographical, &work),
                },
                Pause::IndicInitial => {
                    if let Some(ind) = &indic {
                        indic::initial_reordering(ind, &ctx, &mut glyphs);
                    }
                }
                Pause::IndicFinal => {
                    if let Some(ind) = &indic {
                        indic::final_reordering(ind, &ctx, &mut glyphs);
                    }
                }
                Pause::Khmer => {
                    if let Some(k) = &khmer {
                        khmer::khmer_reorder(k, &ctx, &mut glyphs);
                    }
                }
                Pause::Myanmar => khmer::myanmar_reorder(&ctx, &mut glyphs),
                Pause::UseRphf => universal::record_rphf(&mut glyphs, use_rphf),
                Pause::UsePref => universal::record_pref(&mut glyphs),
                Pause::UseReorder => universal::reorder(&ctx, &mut glyphs),
                Pause::ClearSubstituted => universal::clear_substituted(&mut glyphs),
            }
        }
    }
    let mut buf = glyphs;

    for g in buf.iter_mut() {
        g.advance = if g.hidden { 0.0 } else { font.advance(g.id) };
        // A space drawn with U+0020's glyph takes its own width, unless it became part of a
        // ligature
        if let Some(space) = g.space
            && g.props & LIGATED == 0
        {
            g.advance = space.advance(font, g.advance);
        }
    }

    // Marks take no room, before positioning or after it as the shaper does; in a font without
    // GPOS, a left-to-right mark keeps its place, over the glyph before it
    let hang = gpos.is_none() && !rtl;
    if zero == ZeroMarks::Early {
        zero_mark_advances(&mut buf, hang);
    }
    // GPOS, then (when GPOS has no `kern` feature for the script) the `kern` table, as HarfBuzz
    // positions; `mark` and `mkmk` are "manual ZWJ"
    let mut gpos_kerns = false;
    if let Some(gpos) = gpos {
        let features: Vec<Feature> = [*b"kern", *b"mark", *b"mkmk", *b"curs", *b"dist", *b"abvm", *b"blwm"].into_iter().map(|tag| Feature { auto_zwj: !matches!(&tag, b"mark" | b"mkmk"), auto_zwnj: !matches!(&tag, b"mark" | b"mkmk"), ..Feature::global(tag) }).collect();
        let (has, steps) = gpos.has_feature(script, None, *b"kern");
        work.spend(steps);
        gpos_kerns = has;
        let (lookups, steps) = gpos.lookups_counted(script, None, &features);
        work.spend(steps);
        for l in lookups {
            gpos::apply_lookup(&gpos, &gdef, &mut buf, l.index, l.mask, l.auto_zwj, &work, rtl);
        }
        let steps = gpos::resolve_attachments(&mut buf, rtl);
        layout::done(steps);
        work.spend(steps);
    }
    if !gpos_kerns && kerns_by_table(shaper) && font.table(*b"kern").is_some() {
        kern_by_table(font, &mut buf, rtl, &work);
    }
    if zero == ZeroMarks::Late {
        zero_mark_advances(&mut buf, hang);
    }
    // Adjustments made to a glyph placed on another after it was placed move it from where it
    // was placed (as HarfBuzz adds them up). Across the line, a mark keeps the height it was
    // given (its glyph's height then, and its own moves since), whatever moves its glyph up or
    // down afterwards, as HarfBuzz places marks since its issue 5514; along it, it moves with
    // its glyph.
    let mut heights = vec![0f32; buf.len()];
    for i in 0..buf.len() {
        let g = &mut buf[i];
        if let Some((base, dx, height)) = g.attach {
            let height = height + g.y_offset;
            heights[i] = height;
            let from = heights.get(base).copied().filter(|_| base < i).unwrap_or(0.0);
            g.attach = Some((base, dx + g.x_offset, height - from));
            g.x_offset = 0.0;
            g.y_offset = 0.0;
        } else {
            heights[i] = g.y_offset;
        }
        if g.hidden {
            g.advance = 0.0;
        }
    }
    (buf, Counts { work: work.spent(), ran_out: work.ran_out.get(), moves })
}

/// Test helpers: a glyph, and big-endian bytes from 16-bit words (negative ones as i16).
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// The glyphs drawn and their clusters of `text` shaped as `script`, in a font of 40 glyphs mapping
    /// characters by `map`, whose GSUB's one script is `in_font`, with `features` applying
    /// `lookups`.
    pub fn shaped(in_font: &[u8; 4], script: &[u8; 4], map: &[(u16, u16)], text: &str, features: &[(&[u8; 4], &[u16])], lookups: &[(u16, u16, Vec<Vec<u8>>)]) -> Vec<(u16, usize)> {
        shaped_classed(in_font, script, map, &[], text, features, lookups)
    }

    /// A GSUB ligature subtable (format 1) of one ligature: `first` then `rest` become `out`.
    pub fn one_ligature(first: u16, rest: &[u16], out: u16) -> Vec<u8> {
        let mut v = vec![1, 8, 1, 14, 1, 1, first as i32, 1, 4, out as i32, rest.len() as i32 + 1];
        v.extend(rest.iter().map(|&g| g as i32));
        words(&v)
    }

    /// A GSUB single substitution subtable (format 1): `from` becomes `to`.
    pub fn one_for_one(from: u16, to: u16) -> Vec<u8> {
        words(&[1, 6, to as i32 - from as i32, 1, 1, from as i32])
    }

    /// `shaped`, with a GDEF giving each glyph in `classes` its class.
    pub fn shaped_classed(in_font: &[u8; 4], script: &[u8; 4], map: &[(u16, u16)], classes: &[(u16, u16)], text: &str, features: &[(&[u8; 4], &[u16])], lookups: &[(u16, u16, Vec<Vec<u8>>)]) -> Vec<(u16, usize)> {
        let gsub = layout_in(in_font, features, lookup_list(lookups));
        let mut tables = vec![(*b"cmap", cmap(map)), (*b"GSUB", gsub)];
        if !classes.is_empty() {
            // GDEF 1.0: a class definition of format 2, a range per glyph
            let mut gdef = vec![1, 0, 12, 0, 0, 0, 2, classes.len() as i32];
            let mut sorted = classes.to_vec();
            sorted.sort();
            for (g, c) in sorted {
                gdef.extend([g as i32, g as i32, c as i32]);
            }
            tables.push((*b"GDEF", words(&gdef)));
        }
        let f = font(40, tables);
        let text: Vec<char> = text.chars().collect();
        shape(&f, &text, *script, false).iter().filter(|g| !g.hidden).map(|g| (g.id, g.cluster)).collect()
    }

    pub fn glyph(id: u16, class: u8) -> Glyph {
        Glyph { id, cluster: 0, advance: 0.0, x_offset: 0.0, y_offset: 0.0, attach: None, hidden: false, ignorable: 0, mask: GLOBAL, class, lig_props: 0, cursive: None, space: None, syllable: 0, category: 0, position: 0, props: 0, word_ends: false, unicode_mark: false }
    }

    pub fn words(w: &[i32]) -> Vec<u8> {
        w.iter().flat_map(|&v| (v as i16 as u16).to_be_bytes()).collect()
    }

    pub fn be16(v: &mut Vec<u8>, x: u16) {
        v.extend(x.to_be_bytes());
    }

    /// A font of `glyphs` glyphs (no cmap, so every character is glyph 0) with `extra` tables.
    pub fn font(glyphs: u16, extra: Vec<([u8; 4], Vec<u8>)>) -> Font {
        font_of(glyphs, vec![0u8; 36], extra)
    }

    /// `font`, every glyph `advance` wide.
    pub fn font_wide(glyphs: u16, advance: u16, extra: Vec<([u8; 4], Vec<u8>)>) -> Font {
        let mut hhea = vec![0u8; 36];
        hhea[34..36].copy_from_slice(&1u16.to_be_bytes());
        let mut tables = vec![(*b"hmtx", words(&[advance as i32, 0]))];
        tables.extend(extra);
        font_of(glyphs, hhea, tables)
    }

    fn font_of(glyphs: u16, hhea: Vec<u8>, extra: Vec<([u8; 4], Vec<u8>)>) -> Font {
        let mut head = vec![0u8; 54];
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        let mut maxp = vec![0, 0, 0x50, 0];
        be16(&mut maxp, glyphs);
        let mut tables = vec![(*b"head", head), (*b"maxp", maxp), (*b"hhea", hhea)];
        tables.extend(extra);
        let mut out = Vec::new();
        out.extend(0x0001_0000u32.to_be_bytes());
        be16(&mut out, tables.len() as u16);
        out.extend([0; 6]);
        let mut offset = 12 + 16 * tables.len();
        for (tag, data) in &tables {
            out.extend(tag);
            out.extend([0; 4]);
            out.extend((offset as u32).to_be_bytes());
            out.extend((data.len() as u32).to_be_bytes());
            offset += data.len();
        }
        for (_, data) in &tables {
            out.extend(data);
        }
        Font::from_bytes(&out, 0).unwrap()
    }

    /// A cmap table (format 4) mapping each character to its glyph, one segment each, in the
    /// order of their characters (which a format 4 table's segments must be in, so a map given
    /// out of order still maps every character).
    pub fn cmap(map: &[(u16, u16)]) -> Vec<u8> {
        let mut map = map.to_vec();
        map.sort_by_key(|m| m.0);
        let n = map.len() + 1;
        let mut s = Vec::new();
        for v in [4u16, 0, 0, (n * 2) as u16, 0, 0, 0] {
            be16(&mut s, v);
        }
        let ends = map.iter().map(|m| m.0).chain([0xffff]);
        let starts = map.iter().map(|m| m.0).chain([0xffff]);
        let deltas = map.iter().map(|&(c, g)| g.wrapping_sub(c)).chain([1]);
        for v in ends.chain([0]).chain(starts).chain(deltas).chain(std::iter::repeat_n(0, n)) {
            be16(&mut s, v);
        }
        let len = s.len() as u16;
        s[2..4].copy_from_slice(&len.to_be_bytes());
        let mut t = Vec::new();
        for v in [0u16, 1, 3, 1, 0, 12] {
            be16(&mut t, v);
        }
        t.extend(s);
        t
    }

    /// A cmap table (format 12, for characters past U+FFFF too) mapping each character to its
    /// glyph.
    #[cfg(feature = "arabic")]
    pub fn cmap12(map: &[(u32, u16)]) -> Vec<u8> {
        let mut t = Vec::new();
        for v in [0u16, 1, 3, 10, 0, 12, 12, 0] {
            be16(&mut t, v);
        }
        for v in [16 + 12 * map.len() as u32, 0, map.len() as u32] {
            t.extend(v.to_be_bytes());
        }
        for &(c, g) in map {
            for v in [c, c, g as u32] {
                t.extend(v.to_be_bytes());
            }
        }
        t
    }

    /// A GSUB or GPOS with a DFLT script whose one language system lists feature 0 `refs`
    /// times; feature 0 is `tag`, turning on `lookups`; then the lookup list `lookup_list`.
    pub fn layout(tag: &[u8; 4], refs: usize, lookups: &[u16], lookup_list: Vec<u8>) -> Vec<u8> {
        let mut d = Vec::new();
        let langsys = 22usize;
        let feature_list = langsys + 6 + 2 * refs;
        let lookup_list_at = feature_list + 12 + 2 * lookups.len();
        assert!(lookup_list_at < 65536, "too big for 16-bit offsets");
        for v in [1u16, 0, 10, feature_list as u16, lookup_list_at as u16] {
            be16(&mut d, v);
        }
        be16(&mut d, 1);
        d.extend(b"DFLT");
        for v in [8u16, 4, 0, 0, 0xffff, refs as u16] {
            be16(&mut d, v);
        }
        for _ in 0..refs {
            be16(&mut d, 0);
        }
        be16(&mut d, 1);
        d.extend(tag);
        for v in [8u16, 0, lookups.len() as u16] {
            be16(&mut d, v);
        }
        for &l in lookups {
            be16(&mut d, l);
        }
        d.extend(lookup_list);
        d
    }

    /// A GSUB or GPOS with a DFLT script whose language system lists `features`, each a tag and
    /// the lookups it turns on; then the lookup list `lookup_list`.
    pub fn layout_of(features: &[(&[u8; 4], &[u16])], lookup_list: Vec<u8>) -> Vec<u8> {
        layout_in(b"DFLT", features, lookup_list)
    }

    /// `layout_of`, with its one script `script` in place of DFLT.
    pub fn layout_in(script: &[u8; 4], features: &[(&[u8; 4], &[u16])], lookup_list: Vec<u8>) -> Vec<u8> {
        let listed: Vec<u16> = (0..features.len() as u16).collect();
        layout_lang_sys(script, 0xffff, &listed, features, lookup_list)
    }

    /// `layout_in`, its language system's required feature `required` (0xffff for none) and its
    /// features `listed` (indices into `features`).
    pub fn layout_lang_sys(script: &[u8; 4], required: u16, listed: &[u16], features: &[(&[u8; 4], &[u16])], lookup_list: Vec<u8>) -> Vec<u8> {
        let n = features.len();
        let feature_list = 22 + 6 + 2 * listed.len();
        let feature_tables: usize = features.iter().map(|(_, l)| 4 + 2 * l.len()).sum();
        let lookup_list_at = feature_list + 2 + 6 * n + feature_tables;
        assert!(lookup_list_at < 65536, "too big for 16-bit offsets");
        let mut d = Vec::new();
        for v in [1u16, 0, 10, feature_list as u16, lookup_list_at as u16, 1] {
            be16(&mut d, v);
        }
        d.extend(script);
        for v in [8u16, 4, 0, 0, required, listed.len() as u16] {
            be16(&mut d, v);
        }
        for &k in listed {
            be16(&mut d, k);
        }
        be16(&mut d, n as u16);
        let mut at = 2 + 6 * n;
        for (tag, lookups) in features {
            d.extend(*tag);
            be16(&mut d, at as u16);
            at += 4 + 2 * lookups.len();
        }
        for (_, lookups) in features {
            be16(&mut d, 0);
            be16(&mut d, lookups.len() as u16);
            for &l in *lookups {
                be16(&mut d, l);
            }
        }
        d.extend(lookup_list);
        d
    }

    /// A GPOS whose feature list comes last: one DFLT language system listing feature 0, an
    /// empty lookup list, and a feature list (at 32) of one record `tag` with its table at
    /// `offset` (8 is the empty feature table after it, at 40; 44 bytes in all).
    pub fn feature_list_last(tag: &[u8; 4], offset: u16) -> Vec<u8> {
        let mut d = Vec::new();
        for v in [1u16, 0, 10, 32, 30, 1] {
            be16(&mut d, v);
        }
        d.extend(b"DFLT");
        for v in [8u16, 4, 0, 0, 0xffff, 1, 0, 0, 1] {
            be16(&mut d, v);
        }
        d.extend(tag);
        for v in [offset, 0, 0] {
            be16(&mut d, v);
        }
        d
    }

    /// A `kern` table of one horizontal format 0 subtable of `pairs` (left, right, value),
    /// sorted.
    pub fn kern(pairs: &[(u16, u16, i16)]) -> Vec<u8> {
        let mut d = Vec::new();
        for v in [0u16, 1, 0, (14 + 6 * pairs.len()) as u16, 1, pairs.len() as u16, 0, 0, 0] {
            be16(&mut d, v);
        }
        for &(l, r, v) in pairs {
            be16(&mut d, l);
            be16(&mut d, r);
            be16(&mut d, v as u16);
        }
        d
    }

    /// A lookup list of lookups, each of `kind` with `flag` and the given subtables (offsets
    /// from each lookup are worked out).
    pub fn lookup_list(lookups: &[(u16, u16, Vec<Vec<u8>>)]) -> Vec<u8> {
        let mut bodies = Vec::new();
        for (kind, flag, subtables) in lookups {
            let mut l = Vec::new();
            for v in [*kind, *flag, subtables.len() as u16] {
                be16(&mut l, v);
            }
            let mut at = 6 + 2 * subtables.len();
            for s in subtables {
                be16(&mut l, at as u16);
                at += s.len();
            }
            for s in subtables {
                l.extend(s);
            }
            bodies.push(l);
        }
        let mut d = Vec::new();
        be16(&mut d, lookups.len() as u16);
        let mut at = 2 + 2 * lookups.len();
        for b in &bodies {
            be16(&mut d, at as u16);
            at += b.len();
        }
        for b in bodies {
            d.extend(b);
        }
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::words;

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
        // a + combining acute is drawn as the font's own á, as HarfBuzz draws it
        let g = shape(&f, &chars("a\u{0301}"), *b"latn", false);
        assert_eq!(g.iter().map(|g| (g.id, g.cluster)).collect::<Vec<_>>(), vec![(f.glyph_index('á'), 0)]);
        // An accent with no composed character is placed on its letter
        let g = shape(&f, &chars("x\u{0301}"), *b"latn", false);
        assert_eq!(g.len(), 2);
        assert_eq!(g[1].attach.map(|a| a.0), Some(0), "the accent is attached to the x");
        assert_eq!((g[1].advance, g[1].cluster), (0.0, 1));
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

    use crate::layout::{done_so_far, ops};
    use crate::testing::{self, be16, font, layout, lookup_list};

    fn budget(chars: usize) -> usize {
        (chars + 16) * WORK_PER_CHAR
    }

    /// Shapes `n` characters, each glyph 0 in these fonts: the steps its lookups took, and what
    /// was charged.
    fn steps(f: &Font, n: usize) -> (usize, Counts) {
        let before = ops();
        let (_, counts) = shape_counted(f, &vec!['a'; n], *b"latn", false);
        (ops() - before, counts)
    }

    /// One lookup of `kind` whose `count` subtables all point to `subtable`, past them.
    fn same_subtables(kind: u16, count: usize, subtable: &[u8]) -> Vec<u8> {
        let mut l = Vec::new();
        for v in [kind, 0, count as u16] {
            be16(&mut l, v);
        }
        for _ in 0..count {
            be16(&mut l, (6 + 2 * count) as u16);
        }
        l.extend(subtable);
        l
    }

    /// 300 ligatures of 301 glyph 0s, for 300 glyph 0s: each one is followed to the end of the
    /// run and fails, 13 million steps uncharged before (first review).
    fn many_ligatures() -> Font {
        let (count, parts) = (300usize, 301usize);
        let mut s = words(&[1, 8, 1, 14, 1, 1, 0]);
        be16(&mut s, count as u16);
        for _ in 0..count {
            be16(&mut s, (2 + 2 * count) as u16);
        }
        be16(&mut s, 5);
        be16(&mut s, parts as u16);
        s.extend(vec![0; 2 * (parts - 1)]);
        font(10, vec![(*b"GSUB", layout(b"liga", 1, &[0], lookup_list(&[(4, 0, vec![s])])))])
    }

    /// 30,000 single substitutions for a glyph that isn't there, tried at every glyph.
    fn many_subtables() -> Font {
        let subtable = words(&[1, 6, 0, 1, 1, 7]);
        let mut list = words(&[1, 4]);
        list.extend(same_subtables(1, 30_000, &subtable));
        font(10, vec![(*b"GSUB", layout(b"liga", 1, &[0], list))])
    }

    /// A chained context of 1,000 rules, each wanting 101 glyph 0s: on 100, each rule walks to
    /// the end of the run and fails.
    fn many_rules() -> Font {
        let (rules, input) = (1000usize, 101usize);
        let mut s = words(&[1, 8, 1, 14, 1, 1, 0]);
        be16(&mut s, rules as u16);
        for _ in 0..rules {
            be16(&mut s, (2 + 2 * rules) as u16);
        }
        be16(&mut s, 0);
        be16(&mut s, input as u16);
        s.extend(vec![0; 2 * (input - 1)]);
        s.extend(words(&[0, 0]));
        font(10, vec![(*b"GSUB", layout(b"calt", 1, &[0], lookup_list(&[(6, 0, vec![s])])))])
    }

    /// Lookup 0 matches glyph 0 and applies lookup 1 there 100 times; lookup 1 has 30,000
    /// subtables, read and tried for each.
    fn nested_subtables() -> Font {
        let records = 100usize;
        let mut context = words(&[3, 1, records as i32, (8 + 4 * records) as i32]);
        for _ in 0..records {
            context.extend(words(&[0, 1]));
        }
        context.extend(words(&[1, 1, 0]));
        let mut first = Vec::new();
        for v in [5u16, 0, 1, 8] {
            be16(&mut first, v);
        }
        first.extend(context);
        let second = same_subtables(1, 30_000, &words(&[1, 6, 0, 1, 1, 7]));
        let mut list = words(&[2, 6, (6 + first.len()) as i32]);
        list.extend(first);
        list.extend(second);
        font(10, vec![(*b"GSUB", layout(b"ccmp", 1, &[0], list))])
    }

    /// A language system listing one feature 6 times, turning on 5,000 lookups the font hasn't
    /// got (second review).
    fn features_listed_over_and_over() -> Font {
        let lookups: Vec<u16> = (0..5_000).collect();
        font(10, vec![(*b"GSUB", layout(b"liga", 6, &lookups, words(&[0])))])
    }

    /// Lookup 1, a context of `input` glyph 0s, applies lookup 0 at its first glyph and its
    /// `far`th in turn, 65,535 times: lookup 0 (`nested`, of `kind`) edits there, moving the
    /// run's gap from one to the other each time (third review).
    /// A rule matching two a's (glyph 1) whose 65,535 records apply `nested` (a lookup of
    /// `kind`) at the first, then the second, over and over: in [`far_apart`] text, edits
    /// `far` glyphs apart. (2026-12-04: the rule matched `far` glyphs itself, which since
    /// HarfBuzz's limit of 64 a rule is never applied, so the tests checked nothing.)
    fn edits_far_apart(nested: Vec<u8>, kind: u16) -> Font {
        let records = 65_535usize;
        let mut context = words(&[1, 8, 1, 14, 1, 1, 1, 1, 4, 2]);
        be16(&mut context, records as u16);
        be16(&mut context, 1);
        for k in 0..records {
            be16(&mut context, (k % 2) as u16);
            be16(&mut context, 0);
        }
        let cmap = testing::cmap(&[(0x61, 1)]);
        font(10, vec![(*b"cmap", cmap), (*b"GSUB", layout(b"ccmp", 1, &[1], lookup_list(&[(kind, 0, vec![nested]), (5, 0, vec![context])])))])
    }

    /// `n` characters: a, then ZWSP (which matching passes over) to an a at `far`, then ZWSP.
    fn far_apart(n: usize, far: usize) -> Vec<char> {
        (0..n).map(|k| if k == 0 || k == far { 'a' } else { '\u{200B}' }).collect()
    }

    /// Glyph 1 becomes glyph 1 again, by multiple substitution.
    fn one_for_one() -> Vec<u8> {
        words(&[1, 8, 1, 14, 1, 1, 1, 1, 1])
    }

    /// Two glyph 1s become one.
    fn two_into_one() -> Vec<u8> {
        words(&[1, 8, 1, 14, 1, 1, 1, 1, 4, 1, 2, 1])
    }

    /// Every glyph 0 joined to the next by cursive anchors, with the RightToLeft flag: the
    /// first glyph's chain is the whole run (first review).
    fn one_cursive_chain() -> Font {
        let s = words(&[1, 16, 1, 10, 10, 1, 0, 0, 1, 1, 0]);
        font(10, vec![(*b"GPOS", layout(b"curs", 1, &[0], lookup_list(&[(3, 1, vec![s])])))])
    }

    #[test]
    fn ligatures_tried_and_their_parts_are_charged_to_the_run() {
        let (taken, counts) = steps(&many_ligatures(), 300);
        assert!(taken <= 2 * budget(300) && counts.work <= budget(300), "{taken} steps, {counts:?}");
    }

    #[test]
    fn every_subtable_tried_is_charged_to_the_run() {
        let (taken, counts) = steps(&many_subtables(), 300);
        assert!(taken <= 2 * budget(300) && counts.work <= budget(300), "{taken} steps, {counts:?}");
    }

    #[test]
    fn every_rule_tried_is_charged_to_the_run() {
        let (taken, counts) = steps(&many_rules(), 100);
        assert!(taken <= 2 * budget(100) && counts.work <= budget(100), "{taken} steps, {counts:?}");
    }

    #[test]
    fn nested_lookups_are_charged_for_reading_and_trying_their_subtables() {
        let (taken, counts) = steps(&nested_subtables(), 1);
        assert!(taken <= 2 * budget(1) && counts.work <= budget(1), "{taken} steps, {counts:?}");
    }

    #[test]
    fn edits_a_rule_makes_far_apart_are_charged_for_the_glyphs_they_move() {
        // Each edit moved 2,000 glyphs, 130 million in all, charged 6 units each
        let n = 2000;
        let (_, counts) = shape_counted(&edits_far_apart(one_for_one(), 2), &far_apart(n, n - 1), *b"latn", false);
        assert!(counts.ran_out && counts.moves <= budget(n) + 2 * n, "{counts:?}");
    }

    /// The steps lookups may take for each unit of work charged: a coverage or class table
    /// searched (up to 17 probes of up to 3 values each) is one unit.
    const STEPS_PER_UNIT: usize = 64;

    #[test]
    fn no_font_makes_shaping_do_more_than_the_work_it_is_charged() {
        // Every hostile font the reviews found, each shaped to its end or until its work ran out:
        // the work actually done (values read, glyphs stepped over, moved or written) stays in
        // proportion to the work charged, so a path that does uncharged work shows here however
        // a font reaches it
        let f = Font::from_bytes(NOTO, 0).unwrap();
        let mut marks = chars("a");
        marks.extend(std::iter::repeat_n('\u{0301}', 5000));
        let fi: Vec<char> = "office fi ".repeat(2000).chars().collect();
        let cases: Vec<(&str, Font, Vec<char>)> = vec![
            ("ligatures", many_ligatures(), vec!['a'; 300]),
            ("subtables", many_subtables(), vec!['a'; 300]),
            ("rules", many_rules(), vec!['a'; 100]),
            ("nested subtables", nested_subtables(), vec!['a'; 1]),
            ("features", features_listed_over_and_over(), vec!['a'; 1]),
            ("edits far apart", edits_far_apart(one_for_one(), 2), far_apart(2000, 1999)),
            ("ligatures far apart", edits_far_apart(two_into_one(), 4), far_apart(2000, 1000)),
            ("cursive chain", one_cursive_chain(), vec!['a'; 20_000]),
            ("marks", f.clone(), marks.clone()),
            ("kern table past marks", kerned_by_table(None), marks),
            ("ligatures through a line", f, fi),
        ];
        for (name, font, text) in cases {
            let before = done_so_far();
            let (_, counts) = shape_counted(&font, &text, *b"latn", false);
            let taken = done_so_far() - before;
            assert!(counts.work <= budget(text.len()), "{name}: {counts:?}");
            assert!(taken <= STEPS_PER_UNIT * counts.work, "{name}: {taken} steps for {counts:?}");
        }
    }

    #[test]
    fn a_mark_substituted_in_a_font_without_gdef_stays_a_mark() {
        // a is glyph 1, U+0301 glyph 2 (ccmp makes it 4), U+0300 glyph 3; marks 3 and 4 go on 1
        let cmap = testing::cmap(&[(0x61, 1), (0x300, 3), (0x301, 2)]);
        let gsub = layout(b"ccmp", 1, &[0], lookup_list(&[(1, 0, vec![words(&[1, 6, 2, 1, 1, 2])])]));
        let mut mark = words(&[1, 12, 20, 1, 26, 48, 1, 2, 3, 4, 1, 1, 1]);
        mark.extend(words(&[2, 0, 10, 0, 16, 1, 0, 0, 1, 0, 0]));
        mark.extend(words(&[1, 4, 1, 100, 500]));
        let gpos = layout(b"mark", 1, &[0], lookup_list(&[(4, 0, vec![mark])]));
        let f = font(5, vec![(*b"cmap", cmap), (*b"GSUB", gsub), (*b"GPOS", gpos)]);
        for text in ["a\u{301}\u{300}", "a\u{300}\u{300}"] {
            let g = shape(&f, &chars(text), *b"latn", false);
            let attached: Vec<_> = g.iter().map(|g| g.attach.map(|a| a.0)).collect();
            assert_eq!(attached, vec![None, Some(0), Some(0)], "{text}: both marks on the a");
        }
    }

    #[cfg(feature = "arabic")]
    #[test]
    fn syriac_alaph_takes_its_fin2_fin3_and_med2_glyphs() {
        // Alaph is glyph 1, Dalath 2, Beth 3; each feature makes Alaph another glyph
        let cmap = testing::cmap(&[(0x710, 1), (0x712, 3), (0x715, 2)]);
        let with = |tag: &[u8; 4], to: i32| {
            let gsub = testing::layout_in(b"syrc", &[(tag, &[0])], lookup_list(&[(1, 0, vec![words(&[1, 6, to - 1, 1, 1, 1])])]));
            font(40, vec![(*b"cmap", cmap.clone()), (*b"GSUB", gsub)])
        };
        let ids = |f: &Font, text: &str| shape(f, &chars(text), *b"syrc", true).iter().map(|g| g.id).collect::<Vec<_>>();
        assert_eq!(ids(&with(b"fin2", 11), "ܐܐ"), vec![1, 11]);
        assert_eq!(ids(&with(b"fin3", 21), "ܕܐ"), vec![2, 21]);
        assert_eq!(ids(&with(b"med2", 31), "ܒܐܒ"), vec![3, 31, 3]);
        // Each only where Alaph takes that form
        assert_eq!(ids(&with(b"fin2", 11), "ܕܐ"), vec![2, 1]);
        assert_eq!(ids(&with(b"med2", 31), "ܐܐ"), vec![1, 1]);
    }

    #[test]
    fn a_run_longer_than_max_glyphs_is_still_substituted() {
        // ccmp: glyph 0 becomes glyph 1, by multiple substitution, one for one
        let gsub = layout(b"ccmp", 1, &[0], lookup_list(&[(2, 0, vec![words(&[1, 8, 1, 14, 1, 1, 0, 1, 1])])]));
        let f = font(2, vec![(*b"GSUB", gsub)]);
        let g = shape(&f, &vec!['a'; MAX_GLYPHS + 4464], *b"latn", false);
        assert_eq!(g.len(), MAX_GLYPHS + 4464);
        assert!(g.iter().all(|g| g.id == 1));
    }

    #[test]
    fn a_long_line_is_shaped_to_its_end() {
        // Each glyph of a long run is charged for every lookup that passes over it, so a cap on the
        // run's work, not one growing with it, ran out before kerning reached the first A
        let f = Font::from_bytes(NOTO, 0).unwrap();
        let mut text = chars("AV");
        text.extend(std::iter::repeat_n('x', 300_000));
        text.extend(chars("AV"));
        let (g, counts) = shape_counted(&f, &text, *b"latn", false);
        assert!(!counts.ran_out, "{counts:?}");
        let plain = f.advance(f.glyph_index('A'));
        let last = g.len() - 2;
        assert!(g[0].advance < plain && g[last].advance == g[0].advance, "{} {} {plain}", g[0].advance, g[last].advance);
    }

    #[test]
    fn ligatures_through_a_long_line_move_each_glyph_about_once() {
        // A ligature takes glyphs out of the run: done in place in a Vec, each one moved every
        // glyph after it
        let f = Font::from_bytes(NOTO, 0).unwrap();
        let sentence = "lorem ipsum dolor sit amet, consectetur adipiscing elit sed do eiusmod tempor fi aliqua. ";
        let text: Vec<char> = sentence.repeat(500).chars().collect();
        let (g, counts) = shape_counted(&f, &text, *b"latn", false);
        assert_eq!(g.len(), text.len() - 500, "each fi is one glyph");
        assert!(counts.moves <= 4 * text.len(), "{counts:?} for {} characters", text.len());
    }

    #[test]
    fn marks_find_their_letter_without_looking_back_over_every_mark() {
        let f = Font::from_bytes(NOTO, 0).unwrap();
        let mut text = chars("a");
        text.extend(std::iter::repeat_n('\u{0301}', 5000));
        let before = ops();
        let g = shape(&f, &text, *b"latn", false);
        let taken = ops() - before;
        assert!(taken <= 64 * text.len(), "{taken} steps for {} characters", text.len());
        let accents = g.iter().filter(|g| g.id == f.glyph_index('\u{0301}')).count();
        assert!(accents >= 4999 && g.iter().filter(|g| g.attach.is_some()).count() == accents, "every accent is placed");
    }

    #[test]
    fn a_chained_context_checks_its_input_before_looking_back_over_a_run_of_ignorables() {
        // ZWSP is glyph 1, ZWNJ glyph 2, a glyph 3. Looking back passes over every ZWSP and ZWNJ
        // before it, so tried before the input at each glyph of a run of them it took the run's
        // whole work: 80,000 ZWSP took 4 s in Noto Sans, 'a' 57 ms (thirteenth review)
        let cmap = testing::cmap(&[(0x61, 3), (0x200B, 1), (0x200C, 2)]);
        // Format 3: after glyph 5, glyph 7
        let three = words(&[3, 1, 14, 1, 20, 0, 0, 1, 1, 5, 1, 1, 7]);
        // Format 1: after glyph 5, ZWNJ then glyph 9 (GSUB's input stops at a ZWNJ, so fails at
        // the next one)
        let one = words(&[1, 8, 1, 14, 1, 1, 2, 1, 4, 1, 5, 2, 9, 0, 0]);
        let n = 3000;
        for (name, subtable, hidden) in [("format 3", three, '\u{200B}'), ("format 1", one, '\u{200C}')] {
            let f = font(10, vec![(*b"cmap", cmap.clone()), (*b"GSUB", layout(b"calt", 1, &[0], lookup_list(&[(6, 0, vec![subtable])])))]);
            let taken = |c: char| {
                let before = ops();
                shape(&f, &vec![c; n], *b"latn", false);
                ops() - before
            };
            let (run, letters) = (taken(hidden), taken('a'));
            assert!(run <= 4 * letters, "{name}: {run} steps for {n} of {hidden:?}, {letters} for as many letters");
        }
    }

    #[test]
    fn ligatures_and_kerning_pass_over_default_ignorable_characters() {
        // As HarfBuzz: a soft hyphen, word joiner or ZWJ between f and i leaves them a ligature,
        // and kerning reaches past a mark of direction; ZWNJ keeps a ligature from forming
        let f = Font::from_bytes(NOTO, 0).unwrap();
        let fi = shape(&f, &chars("fi"), *b"latn", false)[0].id;
        assert_ne!(fi, f.glyph_index('f'));
        for between in ['\u{00AD}', '\u{2060}', '\u{200D}'] {
            let g = shape(&f, &['f', between, 'i'], *b"latn", false);
            assert_eq!(g.iter().map(|g| (g.id, g.hidden)).collect::<Vec<_>>(), vec![(fi, false), (g[1].id, true)], "{between:?}");
        }
        let g = shape(&f, &chars("f\u{200C}i"), *b"latn", false);
        assert_eq!((g[0].id, g[2].id), (f.glyph_index('f'), f.glyph_index('i')));
        let kerned = shape(&f, &chars("AV"), *b"latn", false)[0].advance;
        for between in ['\u{200E}', '\u{2060}', '\u{200C}'] {
            assert_eq!(shape(&f, &['A', between, 'V'], *b"latn", false)[0].advance, kerned, "{between:?}");
        }
    }

    #[test]
    fn a_mark_goes_on_its_letter_past_default_ignorable_characters() {
        let f = Font::from_bytes(NOTO, 0).unwrap();
        let attached = |text: &str| shape(&f, &chars(text), *b"latn", false).iter().map(|g| g.attach.map(|a| a.0)).collect::<Vec<_>>();
        assert_eq!(attached("x\u{200E}\u{0301}"), vec![None, None, Some(0)]);
        // A mark on a mark, past one
        assert_eq!(attached("x\u{0301}\u{200E}\u{0301}"), vec![None, Some(0), None, Some(1)]);
        // ZWJ is in the way of marks (mark and mkmk are "manual ZWJ")
        assert_eq!(attached("x\u{200D}\u{0301}")[2], None);
        assert_eq!(attached("x\u{0301}\u{200D}\u{0301}")[3], None);
    }

    /// A font with a, b and c (glyphs 1 to 3) whose GSUB has `features` over `lookups`.
    fn letters_with(features: &[(&[u8; 4], &[u16])], lookups: &[(u16, u16, Vec<Vec<u8>>)], more: Vec<([u8; 4], Vec<u8>)>) -> Font {
        letters_in(b"DFLT", features, lookups, more)
    }

    /// `letters_with`, its GSUB's one script `script`.
    fn letters_in(script: &[u8; 4], features: &[(&[u8; 4], &[u16])], lookups: &[(u16, u16, Vec<Vec<u8>>)], more: Vec<([u8; 4], Vec<u8>)>) -> Font {
        let cmap = testing::cmap(&[(0x61, 1), (0x62, 2), (0x63, 3)]);
        let mut tables = vec![(*b"cmap", cmap), (*b"GSUB", testing::layout_in(script, features, lookup_list(lookups)))];
        tables.extend(more);
        font(10, tables)
    }

    /// Glyph `from` becomes `to`, by a single substitution.
    fn single(from: i32, to: i32) -> (u16, u16, Vec<Vec<u8>>) {
        (1, 0, vec![words(&[1, 6, to - from, 1, 1, from])])
    }

    /// Glyphs 1 and 2 become 3, by a ligature.
    fn a_b_ligature() -> (u16, u16, Vec<Vec<u8>>) {
        (4, 0, vec![words(&[1, 8, 1, 14, 1, 1, 1, 1, 4, 3, 2, 2])])
    }

    #[test]
    fn manual_zwj_features_and_the_characters_gsub_keeps_stop_a_ligature() {
        let f = letters_with(&[(b"liga", &[0])], &[a_b_ligature()], vec![]);
        let ids = |text: &str, script: &[u8; 4]| shape(&f, &chars(text), *script, false).iter().map(|g| g.id).collect::<Vec<_>>();
        // Latin's liga passes over ZWJ; Arabic's is "manual ZWJ", so ZWJ keeps the letters apart
        assert_eq!(ids("a\u{200D}b", b"latn"), vec![3, 0]);
        assert_eq!(ids("a\u{200D}b", b"arab"), vec![1, 0, 2]);
        assert_eq!(ids("a\u{2060}b", b"arab"), vec![3, 0]);
        // GSUB doesn't pass over Mongolian free variation selectors or tag characters
        assert_eq!(ids("a\u{180B}b", b"latn"), vec![1, 0, 2]);
        assert_eq!(ids("a\u{E0061}b", b"latn"), vec![1, 0, 2]);
        // A combining grapheme joiner between letters kept no marks apart, so it's passed over
        assert_eq!(ids("a\u{034F}b", b"latn"), vec![3, 0]);
    }

    #[test]
    fn a_default_ignorable_a_substitution_replaced_is_no_longer_passed_over_and_is_drawn() {
        // ccmp makes the joiner (glyph 0) glyph 4, by each kind of substitution, which then keeps
        // a and b apart, as in HarfBuzz
        let one_for_one = words(&[1, 8, 1, 14, 1, 1, 0, 1, 4]);
        let reverse = words(&[1, 12, 0, 0, 1, 4, 1, 1, 0]);
        for ccmp in [single(0, 4), (2, 0, vec![one_for_one.clone()]), (3, 0, vec![one_for_one]), (8, 0, vec![reverse])] {
            let kind = ccmp.0;
            let f = letters_with(&[(b"ccmp", &[0]), (b"liga", &[1])], &[ccmp, a_b_ligature()], vec![]);
            let g = shape(&f, &chars("a\u{200D}b"), *b"latn", false);
            assert_eq!(g.iter().map(|g| g.id).collect::<Vec<_>>(), vec![1, 4, 2], "lookup type {kind}");
            // and is drawn, as HarfBuzz draws a default-ignorable character a lookup replaced
            assert!(!g[1].hidden, "lookup type {kind}");
        }
        // Even replaced with itself (as fonts do with Mongolian variation selectors); a Hangul
        // filler (not default-ignorable to HarfBuzz) stays hidden
        let cmap = testing::cmap(&[(0x61, 1), (0x115F, 3), (0x180B, 2)]);
        let with = |gsub: Vec<u8>| font(4, vec![(*b"cmap", cmap.clone()), (*b"GSUB", gsub)]);
        let f = with(testing::layout_of(&[(b"ccmp", &[0, 1])], lookup_list(&[single(2, 2), single(3, 3)])));
        let g = shape(&f, &chars("a\u{180B}\u{115F}"), *b"mong", false);
        assert_eq!(g.iter().map(|g| (g.id, g.hidden)).collect::<Vec<_>>(), vec![(1, false), (2, false), (3, true)]);
        // Not replaced, it's hidden
        let g = shape(&with(testing::layout_of(&[(b"ccmp", &[])], lookup_list(&[]))), &chars("a\u{180B}"), *b"mong", false);
        assert_eq!(g.iter().map(|g| g.hidden).collect::<Vec<_>>(), vec![false, true]);
        // A ligature starting with the joiner: joiner and b become glyph 5, which keeps a and c
        // (a ligature, glyph 6) apart
        let joiner_b = (4, 0, vec![words(&[1, 8, 1, 14, 1, 1, 0, 1, 4, 5, 2, 2])]);
        let a_c = (4, 0, vec![words(&[1, 8, 1, 14, 1, 1, 1, 1, 4, 6, 2, 3])]);
        let f = letters_with(&[(b"ccmp", &[0]), (b"liga", &[1])], &[joiner_b, a_c], vec![]);
        let g = shape(&f, &chars("a\u{200D}bc"), *b"latn", false);
        assert_eq!(g.iter().map(|g| (g.id, g.hidden)).collect::<Vec<_>>(), vec![(1, false), (5, false), (3, false)]);
    }

    #[cfg(feature = "arabic")]
    #[test]
    fn joining_scripts_apply_their_features_in_harfbuzzs_stages() {
        // Beh (glyph 1) twice: the first takes init (glyph 1 becomes 2), then calt makes 2 glyph
        // 3, though calt's lookup comes first in the font
        for (script, c) in [(b"arab", 0x628), (b"syrc", 0x712), (b"mong", 0x1820)] {
            assert_eq!(beh_twice(script, script, c)[0], 3, "{script:?}");
        }
    }

    /// A letter `c` (glyph 1) twice, shaped as `script` in a font whose GSUB has the one script
    /// `in_gsub`, where init makes glyph 1 glyph 2 and calt (first in the font) 2 glyph 3.
    #[cfg(feature = "arabic")]
    fn beh_twice(script: &[u8; 4], in_gsub: &[u8; 4], c: u32) -> Vec<u16> {
        let gsub = testing::layout_in(in_gsub, &[(b"calt", &[0]), (b"init", &[1])], lookup_list(&[single(2, 3), single(1, 2)]));
        let f = font(10, vec![(*b"cmap", testing::cmap12(&[(c, 1)])), (*b"GSUB", gsub)]);
        let text = [char::from_u32(c).unwrap(); 2];
        shape(&f, &text, *script, false).iter().map(|g| g.id).collect()
    }

    #[cfg(feature = "arabic")]
    #[test]
    fn letters_join_unless_harfbuzz_shapes_the_script_with_its_default_shaper() {
        // HarfBuzz shapes Syriac with its default shaper, which joins no letters, when the
        // font's GSUB has only DFLT for it (not dflt or latn); Arabic always with its Arabic
        // shaper
        assert_eq!(beh_twice(b"syrc", b"DFLT", 0x712), vec![1, 1]);
        assert_eq!(beh_twice(b"syrc", b"dflt", 0x712), vec![3, 1]);
        assert_eq!(beh_twice(b"syrc", b"latn", 0x712), vec![3, 1]);
        assert_eq!(beh_twice(b"arab", b"DFLT", 0x628), vec![3, 1]);
        // The Universal Shaping Engine's joining scripts with DFLT or latn too
        for script in [b"DFLT", b"latn"] {
            assert_eq!(beh_twice(b"mong", script, 0x1820), vec![1, 1], "{script:?}");
            assert_eq!(beh_twice(b"nko ", script, 0x7CA), vec![1, 1], "{script:?}");
        }
        assert_eq!(beh_twice(b"mong", b"dflt", 0x1820), vec![3, 1]);
        // and every one of them joins, Manichaean, Sogdian and the rest too
        for (script, c) in [(b"adlm", 0x1E900), (b"chrs", 0x10FB0), (b"mani", 0x10AC0), (b"nko ", 0x7CA), (b"ougr", 0x10F71), (b"phlp", 0x10B80), (b"rohg", 0x10D01), (b"sogd", 0x10F31)] {
            assert_eq!(beh_twice(script, script, c), vec![3, 1], "{script:?}");
        }
    }

    #[test]
    fn the_required_feature_applies_whatever_its_tag_to_every_glyph() {
        let ids = |f: &Font, text: &str, script: &[u8; 4]| shape(f, &chars(text), *script, false).iter().map(|g| g.id).collect::<Vec<_>>();
        // zzzz, the required feature (listed nowhere else), makes a b, as no shaper asks for it
        let gsub = testing::layout_lang_sys(b"DFLT", 0, &[], &[(b"zzzz", &[0])], lookup_list(&[single(1, 2)]));
        let f = font(10, vec![(*b"cmap", testing::cmap(&[(0x61, 1)])), (*b"GSUB", gsub)]);
        assert_eq!((ids(&f, "aa", b"latn"), ids(&f, "a", b"cyrl")), (vec![2, 2], vec![2]));
        // Arabic's init as the required feature applies to beh on its own too (and init as a
        // feature only to a beh that starts a word)
        #[cfg(feature = "arabic")]
        for (required, beh) in [(0, 2), (0xffff, 1)] {
            let gsub = testing::layout_lang_sys(b"arab", required, &[0], &[(b"init", &[0])], lookup_list(&[single(1, 2)]));
            let f = font(10, vec![(*b"cmap", testing::cmap(&[(0x628, 1)])), (*b"GSUB", gsub)]);
            assert_eq!((ids(&f, "\u{628}", b"arab"), ids(&f, "\u{628}\u{628}", b"arab")), (vec![beh], vec![2, beh]), "{required}");
        }
    }

    #[test]
    fn arabic_applies_rlig_alone_and_calt_before_liga_unless_the_font_has_rclt() {
        let ids = |f: &Font, script: &[u8; 4]| shape(f, &chars("a"), *script, false).iter().map(|g| g.id).collect::<Vec<_>>();
        // rlig makes a b, calt (first in the font) b c: Arabic applies rlig alone, before calt;
        // Syriac together with it, in lookup order
        // (in a font whose GSUB has Syriac, so HarfBuzz shapes it with its Arabic shaper)
        let in_syrc = |features: &[(&[u8; 4], &[u16])]| letters_in(b"syrc", features, &[single(2, 3), single(1, 2)], vec![]);
        let f = letters_with(&[(b"calt", &[0]), (b"rlig", &[1])], &[single(2, 3), single(1, 2)], vec![]);
        assert_eq!((ids(&f, b"arab"), ids(&in_syrc(&[(b"calt", &[0]), (b"rlig", &[1])]), b"syrc"), ids(&f, b"latn")), (vec![3], vec![2], vec![2]));
        // calt makes a b, liga (first) b c: calt before liga, unless the font has rclt
        let f = letters_with(&[(b"liga", &[0]), (b"calt", &[1])], &[single(2, 3), single(1, 2)], vec![]);
        assert_eq!((ids(&f, b"arab"), ids(&in_syrc(&[(b"liga", &[0]), (b"calt", &[1])]), b"syrc"), ids(&f, b"latn")), (vec![3], vec![3], vec![2]));
        // Syriac in a font whose GSUB has only DFLT is shaped by the default shaper: one stage
        assert_eq!(ids(&f, b"syrc"), vec![2]);
        let f = letters_with(&[(b"liga", &[0]), (b"calt", &[1]), (b"rclt", &[])], &[single(2, 3), single(1, 2)], vec![]);
        assert_eq!((ids(&f, b"arab"), ids(&in_syrc(&[(b"liga", &[0]), (b"calt", &[1]), (b"rclt", &[])]), b"syrc")), (vec![2], vec![2]));
    }

    /// A font with A, V, U+0301 and Hebrew alef and bet (glyphs 1 to 5), kerned by its kern
    /// table: A V by -100, bet alef (on screen) by -60; and `gpos`.
    fn kerned_by_table(gpos: Option<Vec<u8>>) -> Font {
        let cmap = testing::cmap(&[(0x41, 1), (0x56, 2), (0x301, 3), (0x5D0, 4), (0x5D1, 5)]);
        let mut tables = vec![(*b"cmap", cmap), (*b"kern", testing::kern(&[(1, 2, -100), (5, 4, -60)]))];
        tables.extend(gpos.map(|g| (*b"GPOS", g)));
        font(10, tables)
    }

    #[test]
    fn the_kern_table_kerns_when_gpos_has_no_kern_feature() {
        // As HarfBuzz: half on the first glyph's advance, half moving the second, past marks and
        // default-ignorable characters
        let positions = |f: &Font, text: &str| shape(f, &chars(text), *b"latn", false).iter().map(|g| (g.advance, g.x_offset)).collect::<Vec<_>>();
        let marks_only = testing::layout_of(&[(b"mark", &[])], lookup_list(&[]));
        for f in [kerned_by_table(None), kerned_by_table(Some(marks_only))] {
            assert_eq!(positions(&f, "AV"), vec![(-50.0, 0.0), (-50.0, -50.0)]);
            assert_eq!(positions(&f, "A\u{301}V"), vec![(-50.0, 0.0), (0.0, 0.0), (-50.0, -50.0)]);
            assert_eq!(positions(&f, "A\u{200E}V"), vec![(-50.0, 0.0), (0.0, 0.0), (-50.0, -50.0)]);
        }
        // Not when GPOS has kern, whatever its lookups do
        let kern = testing::layout_of(&[(b"kern", &[])], lookup_list(&[]));
        assert_eq!(positions(&kerned_by_table(Some(kern)), "AV"), vec![(0.0, 0.0), (0.0, 0.0)]);
        // Nor when GPOS lists kern with no feature table (a null offset), as HarfBuzz; but a kern
        // record cut after its tag, or with its table past the data, isn't kern listed
        let null = testing::feature_list_last(b"kern", 0)[..40].to_vec();
        assert_eq!(positions(&kerned_by_table(Some(null)), "AV"), vec![(0.0, 0.0), (0.0, 0.0)]);
        for broken in [testing::feature_list_last(b"kern", 8)[..38].to_vec(), testing::feature_list_last(b"kern", 0x100)] {
            assert_eq!(positions(&kerned_by_table(Some(broken)), "AV"), vec![(-50.0, 0.0), (-50.0, -50.0)]);
        }
        // Right to left, the pair on screen: bet then alef from the left is alef bet in order
        let g = shape(&kerned_by_table(None), &chars("\u{5D0}\u{5D1}"), *b"hebr", true);
        assert_eq!(g.iter().map(|g| (g.advance, g.x_offset)).collect::<Vec<_>>(), vec![(-30.0, -30.0), (-30.0, 0.0)]);
        // HarfBuzz's Thai shaper doesn't kern from the table
        let g = shape(&kerned_by_table(None), &chars("AV"), *b"thai", false);
        assert_eq!(g.iter().map(|g| g.advance).collect::<Vec<_>>(), vec![0.0, 0.0]);
    }

    #[test]
    fn hebrew_applies_gpos_only_for_hebr() {
        // GPOS kerns alef (4) by 500 as `kern`: HarfBuzz's Hebrew shaper applies it only when
        // GPOS has hebr; under DFLT or latn alone it leaves GPOS out, and the kern table kerns
        let kern = |script: &[u8; 4]| testing::layout_in(script, &[(b"kern", &[0])], lookup_list(&[(1, 0, vec![words(&[1, 8, 4, 500, 1, 1, 4])])]));
        let positions = |script: &[u8; 4]| shape(&kerned_by_table(Some(kern(script))), &chars("\u{5D0}\u{5D1}"), *b"hebr", true).iter().map(|g| (g.advance, g.x_offset)).collect::<Vec<_>>();
        assert_eq!(positions(b"hebr"), vec![(500.0, 0.0), (0.0, 0.0)]);
        for script in [b"DFLT", b"latn"] {
            assert_eq!(positions(script), vec![(-30.0, -30.0), (-30.0, 0.0)], "{script:?}");
        }
        // Other scripts take GPOS's DFLT
        let g = shape(&kerned_by_table(Some(kern(b"DFLT"))), &chars("\u{5D0}"), *b"latn", false);
        assert_eq!(g[0].advance, 500.0);
    }

    #[test]
    fn a_character_is_taken_for_a_mark_only_in_a_font_without_gdef_classes() {
        // The kern table kerns A V past U+0301 when it's a mark; in a font whose GDEF classes
        // only A as a base, its glyph (unclassed) isn't one, as in HarfBuzz, so A and V aren't
        // a pair
        let gdef = words(&[1, 0, 12, 0, 0, 0, 2, 1, 1, 1, 1]);
        let positions = |f: &Font| shape(f, &chars("A\u{301}V"), *b"latn", false).iter().map(|g| g.advance).collect::<Vec<_>>();
        assert_eq!(positions(&kerned_by_table(None)), vec![-50.0, 0.0, -50.0]);
        let mut with_gdef = vec![(*b"cmap", testing::cmap(&[(0x41, 1), (0x56, 2), (0x301, 3)])), (*b"kern", testing::kern(&[(1, 2, -100)]))];
        with_gdef.push((*b"GDEF", gdef));
        assert_eq!(positions(&font(10, with_gdef)), vec![0.0, 0.0, 0.0]);
    }

    #[test]
    fn only_nonspacing_marks_that_are_not_default_ignorable_are_taken_for_marks_without_gdef() {
        // As HarfBuzz guesses: the kern table kerns A V past U+0301 (Mn), not past U+0489 (Me)
        // or U+093E (Mc), which it takes for bases
        let cmap = testing::cmap(&[(0x41, 1), (0x56, 2), (0x301, 3), (0x489, 4), (0x93E, 5)]);
        let f = font(10, vec![(*b"cmap", cmap), (*b"kern", testing::kern(&[(1, 2, -100)]))]);
        let advances = |text: &str| shape(&f, &chars(text), *b"latn", false).iter().map(|g| g.advance).collect::<Vec<_>>();
        assert_eq!(advances("A\u{301}V"), vec![-50.0, 0.0, -50.0]);
        assert_eq!(advances("A\u{489}V"), vec![0.0, 0.0, 0.0]);
        assert_eq!(advances("A\u{93E}V"), vec![0.0, 0.0, 0.0]);
        // Nor the combining grapheme joiner (Mn, but default-ignorable): a lookup that skips
        // marks moves it 100 right, and not U+0301
        let moved = words(&[2, 12, 1, 2, 100, 100, 1, 2, 3, 6]);
        let gpos = testing::layout_of(&[(b"kern", &[0])], lookup_list(&[(1, 0x08, vec![moved])]));
        let f = font(10, vec![(*b"cmap", testing::cmap(&[(0x41, 1), (0x301, 3), (0x34F, 6)])), (*b"GPOS", gpos)]);
        let offsets = shape(&f, &chars("A\u{34F}\u{301}"), *b"latn", false).iter().map(|g| (g.id, g.x_offset)).collect::<Vec<_>>();
        assert_eq!(offsets, vec![(1, 0.0), (6, 100.0), (3, 0.0)]);
    }

    #[test]
    fn a_glyph_gdef_leaves_out_is_neither_a_base_nor_a_ligature_to_lookups() {
        // GDEF classes glyph 9 alone, so a (1) and the ligature ab (3) have no class, and
        // lookups that skip bases or ligatures don't skip them: each gets 100 more advance
        let gdef = words(&[1, 0, 12, 0, 0, 0, 2, 1, 9, 9, 1]);
        let wider = |glyph: i32| words(&[1, 8, 4, 100, 1, 1, glyph]);
        let gpos = testing::layout_of(&[(b"kern", &[0, 1])], lookup_list(&[(1, 0x02, vec![wider(1)]), (1, 0x04, vec![wider(3)])]));
        let f = letters_with(&[(b"liga", &[0])], &[a_b_ligature()], vec![(*b"GDEF", gdef), (*b"GPOS", gpos)]);
        let placed = |text: &str| shape(&f, &chars(text), *b"latn", false).iter().map(|g| (g.id, g.advance)).collect::<Vec<_>>();
        assert_eq!(placed("a"), vec![(1, 100.0)]);
        assert_eq!(placed("ab"), vec![(3, 100.0)]);
    }

    #[test]
    fn a_mark_moved_after_it_was_placed_moves_from_where_it_was_placed() {
        // Mark 9 (U+0301) on x (1): base anchor (250, 500), mark anchor (50, 0); a single
        // adjustment moves 9 down 320, after placing it or before
        let cmap = testing::cmap(&[(0x78, 1), (0x301, 9)]);
        let mark = words(&[1, 12, 18, 1, 24, 36, 1, 1, 9, 1, 1, 1, 1, 0, 6, 1, 50, 0, 1, 4, 1, 250, 500]);
        let down = words(&[1, 8, 2, -320, 1, 1, 9]);
        let placed = |mark_first: bool| {
            let (lookups, kern) = if mark_first { ([(4, 0, vec![mark.clone()]), (1, 0, vec![down.clone()])], 1) } else { ([(1, 0, vec![down.clone()]), (4, 0, vec![mark.clone()])], 0) };
            let gpos = testing::layout_of(&[(b"mark", &[1 - kern]), (b"kern", &[kern])], lookup_list(&lookups));
            let f = font(10, vec![(*b"cmap", cmap.clone()), (*b"GPOS", gpos)]);
            let g = shape(&f, &chars("x\u{301}"), *b"latn", false);
            (g[1].attach, g[1].x_offset, g[1].y_offset)
        };
        // As HarfBuzz adds them up: where it was placed, then 320 down
        assert_eq!(placed(true), (Some((0, 200.0, 180.0)), 0.0, 0.0));
        // Placing it puts it where its anchor says, whatever moved it before
        assert_eq!(placed(false), (Some((0, 200.0, 500.0)), 0.0, 0.0));
    }

    #[test]
    fn a_mark_keeps_its_height_when_its_glyph_moves_up_or_down_after_it_was_placed() {
        // Mark 9 on x (1) as above; a single adjustment moves x right 30 and down 320, after
        // placing the mark or before
        let cmap = testing::cmap(&[(0x78, 1), (0x301, 9)]);
        let (_, _, mark) = mark_on_x();
        let moved = words(&[1, 10, 3, 30, -320, 1, 1, 1]);
        let placed = |mark_first: bool| {
            let lookups = if mark_first { [(4, 0, mark.clone()), (1, 0, vec![moved.clone()])] } else { [(1, 0, vec![moved.clone()]), (4, 0, mark.clone())] };
            let (first, second) = if mark_first { (b"mark", b"kern") } else { (b"kern", b"mark") };
            let gpos = testing::layout_of(&[(first, &[0]), (second, &[1])], lookup_list(&lookups));
            let f = font(10, vec![(*b"cmap", cmap.clone()), (*b"GPOS", gpos)]);
            let g = shape(&f, &chars("x\u{301}"), *b"latn", false);
            ((g[0].x_offset, g[0].y_offset), g[1].attach)
        };
        // Placed first, it moves along with x but stays 500 up, as HarfBuzz places marks since
        // its issue 5514 (2026-12-03: it went down with x)
        assert_eq!(placed(true), ((30.0, -320.0), Some((0, 200.0, 820.0))));
        // Placed after, it goes 500 above where x is then
        assert_eq!(placed(false), ((30.0, -320.0), Some((0, 200.0, 500.0))));
    }

    /// Mark 9 (U+0301) on x (1): base anchor (250, 500), mark anchor (50, 0).
    fn mark_on_x() -> (u16, u16, Vec<Vec<u8>>) {
        (4, 0, vec![words(&[1, 12, 18, 1, 24, 36, 1, 1, 9, 1, 1, 1, 1, 0, 6, 1, 50, 0, 1, 4, 1, 250, 500])])
    }

    /// GDEF putting glyph 9 in `class`.
    fn classed(class: i32) -> ([u8; 4], Vec<u8>) {
        (*b"GDEF", words(&[1, 0, 12, 0, 0, 0, 2, 1, 9, 9, class]))
    }

    #[test]
    fn a_glyph_takes_no_room_for_being_a_mark_not_for_being_placed() {
        // x (1), U+0301 (9) and b (2), each 1000 wide; GPOS's mark feature places 9 on x, or
        // places nothing
        let cmap = testing::cmap(&[(0x62, 2), (0x78, 1), (0x301, 9)]);
        let placing = (*b"GPOS", layout(b"mark", 1, &[0], lookup_list(&[mark_on_x()])));
        let nothing = (*b"GPOS", testing::layout_of(&[(b"mark", &[])], lookup_list(&[])));
        let mark = |tables: Vec<([u8; 4], Vec<u8>)>| {
            let mut all = vec![(*b"cmap", cmap.clone())];
            all.extend(tables);
            let g = shape(&testing::font_wide(10, 1000, all), &chars("x\u{301}b"), *b"latn", false);
            (g[1].advance, g[1].x_offset, g[1].attach.is_some())
        };
        // As HarfBuzz: a mark by GDEF takes no room, placed or not
        assert_eq!(mark(vec![classed(3), placing.clone()]), (0.0, 0.0, true));
        assert_eq!(mark(vec![classed(3), nothing.clone()]), (0.0, 0.0, false));
        // A base or unclassed glyph a mark lookup places keeps its room
        assert_eq!(mark(vec![classed(1), placing.clone()]), (1000.0, 0.0, true));
        assert_eq!(mark(vec![classed(0), placing]), (1000.0, 0.0, true));
        // A class GDEF doesn't define is no class (259 isn't 3, a mark)
        assert_eq!(mark(vec![classed(259), nothing.clone()]), (1000.0, 0.0, false));
        // Without GDEF classes, U+0301 is taken for a mark
        assert_eq!(mark(vec![nothing]), (0.0, 0.0, false));
    }

    #[test]
    fn marks_take_no_room_before_or_after_positioning_or_never_as_harfbuzzs_shaper_does() {
        // Mark 9 (U+0301) on x (1), each 1000 wide; GPOS's kern makes 9 100 wider; GSUB has the
        // one script `in_gsub`
        let gpos = testing::layout_of(&[(b"kern", &[0])], lookup_list(&[(1, 0, vec![words(&[1, 8, 4, 100, 1, 1, 9])])]));
        let advance = |script: &[u8; 4], in_gsub: &[u8; 4]| {
            let gsub = testing::layout_in(in_gsub, &[(b"liga", &[])], lookup_list(&[]));
            let tables = vec![(*b"cmap", testing::cmap(&[(0x78, 1), (0x301, 9)])), classed(3), (*b"GSUB", gsub), (*b"GPOS", gpos.clone())];
            shape(&testing::font_wide(10, 1000, tables), &chars("x\u{301}"), *script, false)[1].advance
        };
        // After positioning: the default, Arabic, Hebrew and Thai shapers
        for script in [b"latn", b"arab", b"hebr", b"thai"] {
            assert_eq!(advance(script, script), 0.0, "{script:?}");
        }
        assert_eq!(advance(b"deva", b"DFLT"), 0.0);
        assert_eq!(advance(b"mymr", b"mymr"), 0.0);
        // Before: the Universal and Myanmar shapers
        for (script, in_gsub) in [(b"tibt", b"tibt"), (b"mymr", b"mym2"), (b"deva", b"dev3")] {
            assert_eq!(advance(script, in_gsub), 100.0, "{script:?} {in_gsub:?}");
        }
        // Never: the Indic, Khmer and Hangul shapers
        for (script, in_gsub) in [(b"deva", b"dev2"), (b"deva", b"deva"), (b"khmr", b"khmr"), (b"hang", b"hang")] {
            assert_eq!(advance(script, in_gsub), 1100.0, "{script:?} {in_gsub:?}");
        }
    }

    #[test]
    fn a_mark_in_a_font_without_gpos_stays_over_the_glyph_before_it() {
        // x (1) and U+0301 (9), each 1000 wide: as HarfBuzz does, left to right the mark moves
        // back by the room it no longer takes; right to left, or with GPOS, it doesn't
        let cmap = (*b"cmap", testing::cmap(&[(0x78, 1), (0x301, 9)]));
        let mark = |tables: Vec<([u8; 4], Vec<u8>)>, script: &[u8; 4], rtl: bool| {
            let g = shape(&testing::font_wide(10, 1000, tables), &chars("x\u{301}"), *script, rtl);
            (g[1].advance, g[1].x_offset)
        };
        assert_eq!(mark(vec![cmap.clone()], b"latn", false), (0.0, -1000.0));
        assert_eq!(mark(vec![cmap.clone()], b"latn", true), (0.0, 0.0));
        let gpos = (*b"GPOS", testing::layout_of(&[(b"mark", &[])], lookup_list(&[])));
        assert_eq!(mark(vec![cmap.clone(), gpos], b"latn", false), (0.0, 0.0));
        // A shaper that leaves marks their room leaves them where they are
        assert_eq!(mark(vec![cmap], b"khmr", false), (1000.0, 0.0));
    }

    #[test]
    fn the_specials_block_s_unassigned_characters_take_no_room() {
        // U+FFF0..U+FFF8 are default-ignorable: hidden, as HarfBuzz hides them, though the font
        // draws them with its 1000-wide .notdef
        let f = testing::font_wide(2, 1000, vec![(*b"cmap", testing::cmap(&[(0x61, 1)]))]);
        for c in ['\u{FFF0}', '\u{FFF8}'] {
            let g = shape(&f, &['a', c, 'a'], *b"latn", false);
            assert_eq!(g.iter().map(|g| (g.id, g.advance, g.hidden)).collect::<Vec<_>>(), vec![(1, 1000.0, false), (0, 0.0, true), (1, 1000.0, false)], "{c:?}");
        }
        // U+FFF9, an interlinear annotation character, is drawn
        assert!(!shape(&f, &['a', '\u{FFF9}'], *b"latn", false)[1].hidden);
    }

    #[test]
    fn a_mark_after_a_multiple_substitution_goes_on_its_first_glyph() {
        // ccmp makes x (1) b and c (2 and 3); mark 9 (U+0301) goes on b: base anchor (300, 700),
        // mark anchor (0, 500)
        let cmap = testing::cmap(&[(0x78, 1), (0x301, 9)]);
        let gsub = layout(b"ccmp", 1, &[0], lookup_list(&[(2, 0, vec![words(&[1, 8, 1, 14, 1, 1, 1, 2, 2, 3])])]));
        let mark = words(&[1, 12, 18, 1, 24, 36, 1, 1, 9, 1, 1, 2, 1, 0, 6, 1, 0, 500, 1, 4, 1, 300, 700]);
        let gpos = layout(b"mark", 1, &[0], lookup_list(&[(4, 0, vec![mark])]));
        let f = font(10, vec![(*b"cmap", cmap), (*b"GSUB", gsub), (*b"GPOS", gpos)]);
        let g = shape(&f, &chars("x\u{301}"), *b"latn", false);
        assert_eq!(g.iter().map(|g| (g.id, g.attach)).collect::<Vec<_>>(), vec![(2, None), (3, None), (9, Some((0, 300.0, 200.0)))]);
    }

    #[test]
    fn the_kern_table_kerns_where_harfbuzz_shapes_with_its_default_shaper() {
        // A in a font kerned by its kern table, and whose GSUB has the one script `in_gsub` (or
        // no GSUB)
        let advances = |script: &[u8; 4], in_gsub: Option<&[u8; 4]>| {
            let mut tables = vec![(*b"cmap", testing::cmap(&[(0x41, 1), (0x56, 2)])), (*b"kern", testing::kern(&[(1, 2, -100)]))];
            tables.extend(in_gsub.map(|s| (*b"GSUB", testing::layout_in(s, &[(b"liga", &[])], lookup_list(&[])))));
            shape(&font(10, tables), &chars("AV"), *script, false).iter().map(|g| g.advance).collect::<Vec<_>>()
        };
        let kerned = vec![-50.0, -50.0];
        let not = vec![0.0, 0.0];
        // HarfBuzz's Indic, Myanmar and Universal shapers don't kern from the table; it shapes
        // their scripts with its default shaper, which does, when GSUB has only DFLT or latn for
        // them (or for Myanmar, its old mymr)
        for script in [b"deva", b"mymr", b"tibt", b"mong"] {
            assert_eq!(advances(script, Some(b"DFLT")), kerned, "{script:?}");
            assert_eq!(advances(script, Some(b"latn")), kerned, "{script:?}");
            assert_eq!(advances(script, Some(b"dflt")), not, "{script:?}");
            assert_eq!(advances(script, None), not, "{script:?}");
        }
        for script in [b"deva", b"tibt", b"mong"] {
            assert_eq!(advances(script, Some(script)), not, "{script:?}");
        }
        assert_eq!(advances(b"mymr", Some(b"mymr")), kerned);
        assert_eq!(advances(b"mymr", Some(b"mym2")), not);
        assert_eq!(advances(b"deva", Some(b"dev2")), not);
        assert_eq!(advances(b"deva", Some(b"dev3")), not);
        // Khmer and Thai have their own shapers whatever the font has
        assert_eq!(advances(b"khmr", Some(b"DFLT")), not);
        assert_eq!(advances(b"thai", Some(b"DFLT")), not);
    }

    #[test]
    fn every_shaper_applies_the_directions_features_and_rtlm_to_characters_not_mirrored() {
        // `feature` makes a (1) and ( (4) one glyph more, in a font whose one script is `in_font`
        // and which has ) (6) when `close`
        let shaped = |feature: &[u8; 4], text: &str, script: &[u8; 4], in_font: &[u8; 4], rtl: bool, close: bool| {
            let cmap = testing::cmap(if close { &[(0x28, 4), (0x29, 6), (0x61, 1)][..] } else { &[(0x28, 4), (0x61, 1)][..] });
            let more = (1, 0, vec![words(&[1, 6, 1, 1, 2, 1, 4])]);
            let gsub = testing::layout_in(in_font, &[(feature, &[0])], lookup_list(&[more]));
            shape(&font(10, vec![(*b"cmap", cmap), (*b"GSUB", gsub)]), &chars(text), *script, rtl).iter().map(|g| g.id).collect::<Vec<_>>()
        };
        let ids = |feature: &[u8; 4], text: &str, script: &[u8; 4], in_font: &[u8; 4], rtl: bool| shaped(feature, text, script, in_font, rtl, false);
        // (2026-12-03: none were applied.) The default, Indic, Khmer, Myanmar and Universal
        // shapers' (Tibetan's)
        for (script, in_font) in [(b"latn", b"latn"), (b"deva", b"dev2"), (b"khmr", b"khmr"), (b"mymr", b"mym2"), (b"tibt", b"tibt")] {
            let name = std::str::from_utf8(script).unwrap();
            assert_eq!(ids(b"ltra", "a(", script, in_font, false), vec![2, 5], "{name}");
            assert_eq!(ids(b"ltrm", "a(", script, in_font, false), vec![2, 5], "{name}");
            assert_eq!(ids(b"rtla", "a(", script, in_font, false), vec![1, 4], "{name}");
            assert_eq!(ids(b"rtlm", "a(", script, in_font, false), vec![1, 4], "{name}");
        }
        // Right to left (Hebrew's shaper)
        assert_eq!(ids(b"rtla", "a", b"hebr", b"hebr", true), vec![2]);
        assert_eq!(ids(b"rtla", "(", b"hebr", b"hebr", true), vec![5]);
        assert_eq!(ids(b"rtlm", "a", b"hebr", b"hebr", true), vec![2]);
        assert_eq!(ids(b"ltra", "a", b"hebr", b"hebr", true), vec![1]);
        // ( becomes ) where the font has it, which `rtlm` then leaves alone; where it hasn't, (
        // stays and `rtlm` gives its mirrored form (2026-12-03: the text was mirrored before
        // shaping, so it was drawn as a ) the font hasn't got)
        assert_eq!(shaped(b"rtlm", "(", b"hebr", b"hebr", true, true), vec![6]);
        assert_eq!(shaped(b"rtlm", "(", b"hebr", b"hebr", true, false), vec![5]);
        assert_eq!(shaped(b"rtla", "(", b"hebr", b"hebr", false, true), vec![4]);
        #[cfg(feature = "arabic")]
        {
            assert_eq!(ids(b"rtla", "a", b"arab", b"arab", true), vec![2]);
            assert_eq!(shaped(b"rtlm", "(", b"arab", b"arab", true, true), vec![6]);
            assert_eq!(ids(b"rtlm", "a", b"arab", b"arab", true), vec![2]);
        }
    }

    #[test]
    fn indic_and_myanmar_runs_take_the_features_of_their_newer_script_tags() {
        // A font whose one script is `in_font`, where calt makes a and b glyph 3 (not liga,
        // which HarfBuzz's Indic shaper turns off)
        let ids = |script: &[u8; 4], in_font: &[u8; 4]| shape(&letters_in(in_font, &[(b"calt", &[0])], &[a_b_ligature()], vec![]), &chars("ab"), *script, false).iter().map(|g| g.id).collect::<Vec<_>>();
        assert_eq!(ids(b"deva", b"dev2"), vec![3]);
        assert_eq!(ids(b"deva", b"dev3"), vec![3]);
        assert_eq!(ids(b"mymr", b"mym2"), vec![3]);
        assert_eq!(ids(b"mymr", b"mymr"), vec![3]);
        assert_eq!(ids(b"latn", b"dev2"), vec![1, 2]);
    }

    #[test]
    fn text_is_normalised_as_the_shaper_harfbuzz_picks_normalises_it() {
        let ids = |text: &str, script: &[u8; 4], in_gsub: &[u8; 4]| {
            let gsub = testing::layout_in(in_gsub, &[(b"liga", &[])], lookup_list(&[]));
            let map = [(0x65, 1), (0xE9, 3), (0x301, 2), (0xD9A, 4), (0xDCF, 6), (0xDD9, 5), (0xDDC, 7)];
            let f = font(10, vec![(*b"cmap", testing::cmap(&map)), (*b"GSUB", gsub)]);
            shape(&f, &chars(text), *script, false).iter().map(|g| g.id).collect::<Vec<_>>()
        };
        // e and a combining acute become é where the font has it, whichever shaper HarfBuzz
        // picks (checked against HarfBuzz 15)
        for (script, in_gsub) in [(b"deva", b"DFLT"), (b"tibt", b"latn"), (b"deva", b"dev2"), (b"tibt", b"tibt"), (b"khmr", b"khmr"), (b"deva", b"dev3"), (b"mymr", b"mym2")] {
            assert_eq!(ids("e\u{301}", script, in_gsub), vec![3], "{:?}", std::str::from_utf8(script));
        }
        // A Sinhala vowel written in two parts becomes one with the default shaper, which the
        // Universal shaper (HarfBuzz's for Sinhala) leaves in its parts, as its Indic shaper
        // does, and puts the first before the consonant
        assert_eq!(ids("\u{D9A}\u{DD9}\u{DCF}", b"sinh", b"DFLT"), vec![4, 7]);
        assert_eq!(ids("\u{D9A}\u{DD9}\u{DCF}", b"sinh", b"sinh"), vec![5, 4, 6]);
    }

    #[test]
    fn script_tags() {
        assert_eq!((script_tag("Latn"), script_tag("Arab"), script_tag("Hira"), script_tag("Zyyy")), (*b"latn", *b"arab", *b"kana", *b"DFLT"));
        // OpenType's tag for Lao isn't its ISO code lowercased
        assert_eq!(script_tag("Laoo"), *b"lao ");
    }

    #[test]
    fn a_space_the_font_has_not_got_is_drawn_as_u_0020_as_wide_as_it_should_be() {
        // The test font has U+0020 (260 units of 1000), digits (572) and the full stop (268),
        // but none of Unicode's other spaces: HarfBuzz draws them with U+0020's glyph
        let f = Font::from_bytes(NOTO, 0).unwrap();
        let space = f.glyph_index(' ');
        for (c, width) in [('\u{2009}', 200.0), ('\u{2003}', 1000.0), ('\u{2001}', 1000.0), ('\u{3000}', 1000.0), ('\u{2002}', 500.0), ('\u{2004}', 333.0), ('\u{2005}', 250.0), ('\u{2006}', 167.0), ('\u{200A}', 63.0), ('\u{205F}', 222.0), ('\u{2007}', 572.0), ('\u{2008}', 268.0), ('\u{202F}', 130.0), ('\u{00A0}', 260.0)] {
            let g = shape(&f, &['a', c, 'b'], *b"latn", false);
            assert_eq!(g.iter().map(|g| (g.id, g.cluster)).collect::<Vec<_>>(), vec![(f.glyph_index('a'), 0), (space, 1), (f.glyph_index('b'), 2)], "{c:?}");
            assert_eq!(g[1].advance, width, "{c:?}");
        }
        // A space the font has keeps its own glyph; with no U+0020, a space it hasn't got stays
        // missing
        assert_eq!(shape(&f, &[' '], *b"latn", false)[0].advance, 260.0);
        #[cfg(feature = "arabic")]
        {
            let arabic = Font::from_bytes(ARABIC, 0).unwrap();
            assert_eq!(shape(&arabic, &['\u{2009}'], *b"arab", true)[0].id, 0);
        }
    }
}
