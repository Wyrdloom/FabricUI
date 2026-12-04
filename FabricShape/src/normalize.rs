//! Normalising a run's characters before it's shaped, as HarfBuzz does, so text that's written
//! differently but means the same is drawn the same, in the forms the font has: a character the
//! font hasn't got becomes the characters it's made of; a letter with marks is taken apart where
//! the font has the parts; marks are sorted by their combining classes; and a letter and a mark
//! become one character again where the font has that one. Thai and Lao sara am becomes nikhahit
//! and sara aa first, the nikhahit moved before any marks above the letter.
//!
//! Scripts HarfBuzz gives its Indic, Khmer, Myanmar and Universal shapers are left as they are:
//! those normalise differently (they never put split vowels back together), and Fabric Shape
//! doesn't reorder their syllables either.

use crate::layout::{Table, done};
use crate::{Tag, Work};
use fabric_font::Font;
use fabric_unicode::{combining_class, is_mark};

/// A character of the run, and the index of the first character (as given) it stands for.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct Char {
    pub c: char,
    pub cluster: usize,
    /// Its combining class as sorting uses it (0 for anything not a mark).
    pub cc: u8,
    /// A space the font hasn't got, drawn as U+0020 (`c`) with this width.
    pub space: Option<Space>,
    /// A combining grapheme joiner that kept no marks from being sorted: lookups pass over it
    /// as over other default-ignorable characters (see [`free_joiners`]).
    pub passable: bool,
    /// The character it stands for, whose properties it keeps: a space or no-break hyphen the
    /// font hasn't got is drawn as U+0020 or U+2010 (`c`) but is still what it is, as HarfBuzz
    /// keeps its codepoint (2026-12-03: a no-break space drawn as a space was no longer a
    /// placeholder to the Indic shaper, which put a dotted circle after it).
    pub source: char,
    /// The character whose Unicode properties it has (general category, default-ignorable):
    /// its own, or `source`'s, or for a dotted circle put between two vowels, the vowel's after
    /// it, as HarfBuzz's `output_glyph` copies them (see `syllabic::vowel_constraints`).
    pub props: char,
    /// Right to left, a character with no mirrored character the font has, which `rtlm`
    /// applies to (see [`mirror`]); the characters it's taken apart into, or put together into
    /// as the first, keep it.
    pub rtlm: bool,
}

impl Char {
    pub(crate) fn new(c: char, cluster: usize) -> Char {
        Char { c, cluster, cc: modified_class(c), space: None, passable: false, source: c, props: c, rtlm: false }
    }
}

/// Right-to-left text's characters with a mirrored character the font has, such as `(`, become
/// it; the others are marked for `rtlm`, as HarfBuzz mirrors them (2026-12-03: the text was
/// mirrored before shaping whether or not the font had the mirrored character, and `rtlm`
/// wasn't applied).
pub(crate) fn mirror(font: &Font, text: &mut [Char]) {
    for ch in text {
        match fabric_unicode::mirror(ch.c).filter(|&m| font.glyph_index(m) != 0) {
            Some(m) => *ch = Char::new(m, ch.cluster),
            None => ch.rtlm = true,
        }
    }
}

/// How wide a space the font hasn't got is drawn, as HarfBuzz draws it with the font's U+0020.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) enum Space {
    /// As wide as U+0020 (the no-break space).
    Plain,
    /// A part of the em: 1 for an em, 2 for half an em, and so on.
    Em(u16),
    /// 4/18 of an em (the medium mathematical space).
    FourEighteenths,
    /// As wide as a digit.
    Figure,
    /// As wide as a full stop or comma.
    Punctuation,
    /// Half of U+0020 (the narrow no-break space).
    Narrow,
}

impl Space {
    /// HarfBuzz's fallback width for the space `c`, None for characters that aren't such spaces.
    fn of(c: char) -> Option<Space> {
        Some(match c {
            '\u{00A0}' => Space::Plain,
            '\u{2001}' | '\u{2003}' | '\u{3000}' => Space::Em(1),
            '\u{2000}' | '\u{2002}' => Space::Em(2),
            '\u{2004}' => Space::Em(3),
            '\u{2005}' => Space::Em(4),
            '\u{2009}' => Space::Em(5),
            '\u{2006}' => Space::Em(6),
            '\u{200A}' => Space::Em(16),
            '\u{205F}' => Space::FourEighteenths,
            '\u{2007}' => Space::Figure,
            '\u{2008}' => Space::Punctuation,
            '\u{202F}' => Space::Narrow,
            _ => return None,
        })
    }

    /// The width in font units, given the width `space` of U+0020's glyph; rounded as HarfBuzz
    /// rounds it.
    pub fn advance(self, font: &Font, space: f32) -> f32 {
        let em = font.units_per_em() as i64;
        let of = |c: char| Some(font.glyph_index(c)).filter(|&g| g != 0).map(|g| font.advance(g));
        match self {
            Space::Plain => space,
            Space::Em(n) => ((em + n as i64 / 2) / n as i64) as f32,
            Space::FourEighteenths => (em * 4 / 18) as f32,
            Space::Figure => ('0'..='9').find_map(of).unwrap_or(space),
            Space::Punctuation => of('.').or_else(|| of(',')).unwrap_or(space),
            Space::Narrow => (space / 2.0).trunc(),
        }
    }
}

/// The longest run of marks sorted; longer ones are left in their order, as HarfBuzz leaves them.
const MAX_COMBINING_MARKS: usize = 32;

/// What HarfBuzz's shaper for the run's script changes about normalising.
#[derive(Copy, Clone, PartialEq, Debug)]
pub(crate) enum Shaper {
    Default,
    /// Arabic and Syriac: marks that modify other marks (hamza, small high letters) go first.
    Arabic,
    /// Hebrew: patah or qamats before sheva or hiriq before meteg keep that order, and fonts
    /// without mark positioning get the presentation forms.
    Hebrew,
    /// Thai and Lao: sara am is taken apart.
    Thai,
    /// Hangul: characters are only taken apart where the font hasn't got them.
    Hangul,
    /// The nine Indic scripts (with old or new-spec tags): split matras taken apart and never
    /// put back together, a few letters kept whole, Bengali Yya put together.
    Indic,
    /// Khmer: its split vowels taken apart, never put back together.
    Khmer,
    /// Myanmar (with its `mym2` tag).
    Myanmar,
    /// The Universal Shaping Engine's scripts: split vowels never put back together.
    Universal,
}

impl Shaper {
    /// One of the shapers that finds syllables (`syllabic`).
    pub(crate) fn syllabic(self) -> bool {
        matches!(self, Shaper::Indic | Shaper::Khmer | Shaper::Myanmar | Shaper::Universal)
    }
}

/// The scripts (as Fabric Shape names them, see [`crate::script_tag`]) HarfBuzz shapes with its
/// Indic (the first nine), Khmer, Myanmar and Universal shapers.
const SYLLABIC: &[&[u8; 4]] = &[
    b"deva", b"beng", b"gujr", b"guru", b"knda", b"mlym", b"orya", b"taml", b"telu", b"khmr", b"mymr",
    b"tibt", b"mong", b"sinh", b"buhd", b"hano", b"tglg", b"tagb", b"limb", b"tale", b"bugi", b"khar",
    b"sylo", b"tfng", b"bali", b"nko ", b"phag", b"cham", b"kali", b"lepc", b"rjng", b"saur", b"sund",
    b"egyp", b"java", b"kthi", b"mtei", b"lana", b"tavt", b"batk", b"brah", b"mand", b"cakm", b"plrd",
    b"shrd", b"takr", b"dupl", b"gran", b"khoj", b"sind", b"mahj", b"mani", b"modi", b"hmng", b"phlp",
    b"sidd", b"tirh", b"ahom", b"mult", b"adlm", b"bhks", b"marc", b"newa", b"gonm", b"soyo", b"zanb",
    b"dogr", b"gong", b"rohg", b"maka", b"medf", b"sogo", b"sogd", b"elym", b"nand", b"hmnp", b"wcho",
    b"chrs", b"diak", b"kits", b"yezi", b"cpmn", b"ougr", b"tnsa", b"toto", b"vith", b"kawi", b"nagm",
    b"gara", b"gukh", b"krai", b"onao", b"sunu", b"todr", b"tutg", b"berf", b"sidt", b"tayo", b"tols",
];

/// The shaper HarfBuzz gives `script`, whatever the font has.
fn script_shaper(script: Tag) -> Shaper {
    match &script {
        b"arab" | b"syrc" => Shaper::Arabic,
        b"hebr" => Shaper::Hebrew,
        b"thai" | b"lao " => Shaper::Thai,
        b"hang" => Shaper::Hangul,
        b"khmr" => Shaper::Khmer,
        b"mymr" => Shaper::Myanmar,
        t if SYLLABIC[..9].contains(&t) => Shaper::Indic,
        t if SYLLABIC.contains(&t) => Shaper::Universal,
        _ => Shaper::Default,
    }
}

/// The shaper HarfBuzz shapes `script` with in a font whose GSUB is `gsub`, the script GSUB is
/// read with (when it's asked), and the steps finding out took. It picks by the script, and for
/// some scripts by the script GSUB has for it (see [`Table::chosen_script`]): Syriac is shaped
/// by the default shaper when GSUB has only DFLT for it, and the Indic, Myanmar and Universal
/// shapers' scripts (all but Khmer) when it has only DFLT or latn, or Myanmar's old `mymr`; the
/// Indic scripts' `dev3`-style tags by the Universal shaper. A font without GSUB, or with none
/// of those scripts, keeps the script's own shaper. Also when that shaper takes the advances off
/// marks.
pub(crate) fn shaper(script: Tag, gsub: Option<&Table>) -> (Shaper, ZeroMarks, Option<Tag>, usize) {
    let own = script_shaper(script);
    let syllabic = own.syllabic() && own != Shaper::Khmer;
    let (chosen, steps) = match gsub {
        Some(gsub) if syllabic || &script == b"syrc" => gsub.chosen_script(script),
        _ => (None, 0),
    };
    let default = match chosen.as_ref() {
        Some(b"DFLT") => true,
        Some(b"latn") => syllabic,
        Some(b"mymr") => &script == b"mymr",
        _ => false,
    };
    let shaper = if default {
        Shaper::Default
    } else if own == Shaper::Indic && chosen.is_some_and(|t| t[3] == b'3') {
        Shaper::Universal
    } else {
        own
    };
    (shaper, zero_marks(shaper), chosen, steps)
}

/// When HarfBuzz's shaper takes the advances off marks (glyphs of class mark, by GDEF or as
/// guessed): its default, Arabic, Hebrew and Thai shapers after positioning, its Universal and
/// Myanmar shapers before, and its Indic, Khmer and Hangul shapers never.
#[derive(Copy, Clone, PartialEq, Debug)]
pub(crate) enum ZeroMarks {
    Early,
    Late,
    Never,
}

/// The `ZeroMarks` of `shaper`.
fn zero_marks(shaper: Shaper) -> ZeroMarks {
    match shaper {
        Shaper::Default | Shaper::Arabic | Shaper::Hebrew | Shaper::Thai => ZeroMarks::Late,
        Shaper::Hangul | Shaper::Indic | Shaper::Khmer => ZeroMarks::Never,
        Shaper::Myanmar | Shaper::Universal => ZeroMarks::Early,
    }
}

/// A mark's combining class as HarfBuzz sorts by it: Hebrew points in the order fonts expect
/// them, Arabic shadda before the vowels, Thai and Lao below vowels before phinthu, Telugu length
/// marks before the virama, and a few Tibetan and Tai Tham signs moved. 0 for characters that aren't
/// marks.
fn modified_class(c: char) -> u8 {
    if !is_mark(c) {
        return 0;
    }
    match c {
        '\u{1A60}' | '\u{0FC6}' => return 254,
        '\u{0F39}' => return 127,
        _ => {}
    }
    match combining_class(c) {
        // Hebrew
        10 => 22,
        11 => 15,
        12 => 16,
        13 => 17,
        14 => 23,
        15 => 18,
        16 => 19,
        17 => 20,
        18 => 21,
        19 => 14,
        20 => 24,
        21 => 12,
        22 => 25,
        23 => 13,
        24 => 10,
        25 => 11,
        // Arabic: shadda (33) first
        27..=32 => combining_class(c) + 1,
        33 => 27,
        // Telugu length marks, before the virama (9) (2026-12-03: HarfBuzz since gives them 4
        // and 5, where they were 0, unsorted)
        84 => 4,
        91 => 5,
        // Thai sara u and uu
        103 => 3,
        // Tibetan vowel signs i and u
        130 => 132,
        132 => 131,
        k => k,
    }
}

/// Charges `n` units of normalising work; false once the run's work is spent.
fn charge(work: &Work, n: usize) -> bool {
    done(n);
    work.spend(n)
}

/// HarfBuzz's merge of the clusters of `v[start..end]`: each takes the smallest, and so do the
/// characters next to them that stood for the same character as the ends.
fn merge(v: &mut [Char], mut start: usize, mut end: usize) {
    if end.saturating_sub(start) < 2 {
        return;
    }
    let cluster = v[start..end].iter().map(|c| c.cluster).min().unwrap_or(0);
    if cluster != v[end - 1].cluster {
        while end < v.len() && v[end - 1].cluster == v[end].cluster {
            end += 1;
        }
    }
    if cluster != v[start].cluster {
        while start > 0 && v[start - 1].cluster == v[start].cluster {
            start -= 1;
        }
    }
    for c in &mut v[start..end] {
        c.cluster = cluster;
    }
}

struct Normalizer<'a> {
    font: &'a Font,
    shaper: Shaper,
    work: &'a Work,
    /// Whether the font's GPOS places marks for the script (Hebrew presentation forms are only
    /// used without it).
    has_gpos_mark: bool,
}

impl Normalizer<'_> {
    fn has(&self, c: char) -> bool {
        self.font.glyph_index(c) != 0
    }

    fn compose(&self, a: char, b: char) -> Option<char> {
        match self.shaper {
            Shaper::Indic => return crate::indic::compose(a, b),
            Shaper::Khmer | Shaper::Universal => return crate::universal::compose(a, b),
            _ => {}
        }
        let ab = fabric_unicode::compose(a, b);
        if ab.is_some() || self.shaper != Shaper::Hebrew || self.has_gpos_mark {
            return ab;
        }
        hebrew_presentation_form(a, b)
    }

    /// Writes the characters `ab` is made of that the font has, as far as it can be taken apart
    /// (only one step if `shortest` and the font has that step): how many it wrote, 0 if it
    /// can't be.
    fn decompose(&self, ab: char, shortest: bool, from: Char, out: &mut Vec<Char>) -> usize {
        if !charge(self.work, 1) {
            return 0;
        }
        // (The shaper's own: Indic keeps a few letters whole, Khmer takes its split vowels apart)
        let pair = match self.shaper {
            Shaper::Indic if crate::indic::keeps_whole(ab) => None,
            Shaper::Khmer => crate::khmer::khmer_decompose(ab).map(|(a, b)| (a, Some(b))).or_else(|| fabric_unicode::decompose(ab)),
            _ => fabric_unicode::decompose(ab),
        };
        let Some((a, b)) = pair else { return 0 };
        if b.is_some_and(|b| !self.has(b)) {
            return 0;
        }
        let has_a = self.has(a);
        let part = |c: char| Char { rtlm: from.rtlm, ..Char::new(c, from.cluster) };
        let push_b = |out: &mut Vec<Char>| match b {
            Some(b) => {
                out.push(part(b));
                1
            }
            None => 0,
        };
        if shortest && has_a {
            out.push(part(a));
            return 1 + push_b(out);
        }
        let n = self.decompose(a, shortest, from, out);
        if n > 0 {
            return n + push_b(out);
        }
        if has_a {
            out.push(part(a));
            return 1 + push_b(out);
        }
        0
    }

    fn decompose_char(&self, c: Char, shortest: bool, out: &mut Vec<Char>) {
        let has = self.has(c.c);
        if shortest && has {
            out.push(c);
        } else if self.decompose(c.c, shortest, c, out) > 0 {
        } else if !has && let Some(space) = Space::of(c.c).filter(|_| self.has(' ')) {
            // A space drawn as U+0020, with its own width once substitutions are done
            out.push(Char { space: Some(space), source: c.c, props: c.props, rtlm: c.rtlm, ..Char::new(' ', c.cluster) });
        } else if !has && c.c == '\u{2011}' && self.has('\u{2010}') {
            // The no-break hyphen drawn as a hyphen
            out.push(Char { source: c.c, props: c.props, rtlm: c.rtlm, ..Char::new('\u{2010}', c.cluster) });
        } else {
            out.push(c);
        }
    }

    /// First round: characters taken apart. Each letter with marks after it is taken apart as
    /// far as the font allows; other characters only where the font hasn't got them. False if
    /// nothing has a mark (so there's nothing to sort or put together).
    fn decompose_all(&self, text: &[Char], out: &mut Vec<Char>) -> bool {
        let short_marks = self.shaper == Shaper::Hangul;
        let mut all_simple = true;
        let mut i = 0;
        while i < text.len() {
            let mut end = i + 1;
            while end < text.len() && !is_mark(text[end].props) {
                end += 1;
            }
            if end < text.len() {
                // Leave the letter for its marks
                end -= 1;
            }
            for &c in &text[i..end] {
                if !charge(self.work, 1) {
                    out.extend_from_slice(&text[i..]);
                    return all_simple;
                }
                // (The syllabic shapers take letters apart as far as they go, though the font has
                // them whole: HarfBuzz's "no short circuit")
                self.decompose_char(c, !self.shaper.syllabic(), out);
                i += 1;
            }
            if i == text.len() {
                break;
            }
            all_simple = false;
            let mut end = i + 1;
            while end < text.len() && is_mark(text[end].props) {
                end += 1;
            }
            // With a variation selector among them, HarfBuzz gives up on taking them apart
            let selector = text[i..end].iter().any(|c| crate::is_variation_selector(c.c));
            for &c in &text[i..end] {
                if selector || !charge(self.work, 1) {
                    out.push(c);
                } else {
                    self.decompose_char(c, short_marks, out);
                }
            }
            i = end;
        }
        all_simple
    }

    /// Second round: each run of marks sorted by combining class (stable, so marks of one class
    /// keep their order), then the shaper's own changes to the order.
    fn reorder(&self, v: &mut [Char]) {
        let mut i = 0;
        while i < v.len() {
            if v[i].cc == 0 {
                i += 1;
                continue;
            }
            let mut end = i + 1;
            while end < v.len() && v[end].cc != 0 {
                end += 1;
            }
            if end - i <= MAX_COMBINING_MARKS {
                if !charge(self.work, (end - i) * (end - i)) {
                    return;
                }
                for k in i + 1..end {
                    let mut j = k;
                    while j > i && v[j - 1].cc > v[k].cc {
                        j -= 1;
                    }
                    if j < k {
                        merge(v, j, k + 1);
                        v[j..=k].rotate_right(1);
                    }
                }
                match self.shaper {
                    Shaper::Arabic => reorder_arabic(v, i, end),
                    Shaper::Hebrew => reorder_hebrew(v, i, end),
                    _ => {}
                }
            }
            i = end + 1;
        }
    }

    /// Third round: each mark put together with the letter before it where they compose to a
    /// character the font has, unless a mark between them of the same or a higher class blocks
    /// it. Letters are never put together with letters.
    fn recompose(&self, mut v: Vec<Char>) -> Vec<Char> {
        let mut out: Vec<Char> = Vec::with_capacity(v.len());
        let mut starter = 0;
        let mut k = 0;
        while k < v.len() {
            let cur = v[k];
            k += 1;
            if out.is_empty() {
                out.push(cur);
                continue;
            }
            if !charge(self.work, 1) {
                out.extend_from_slice(&v[k - 1..]);
                break;
            }
            let last = out.len() - 1;
            if is_mark(cur.props)
                && (starter == last || out[last].cc < cur.cc)
                && let Some(ab) = self.compose(out[starter].c, cur.c)
                && self.has(ab)
            {
                // The clusters merge, as far as the characters after that stood for the mark's
                let old = cur.cluster;
                out.push(cur);
                let end = out.len();
                merge(&mut out, starter, end);
                let cluster = out[starter].cluster;
                for later in v[k..].iter_mut().take_while(|c| c.cluster == old) {
                    later.cluster = cluster;
                }
                out.pop();
                out[starter] = Char { rtlm: out[starter].rtlm, ..Char::new(ab, cluster) };
                continue;
            }
            out.push(cur);
            if cur.cc == 0 {
                starter = out.len() - 1;
            }
        }
        out
    }
}

/// Sara am (Thai U+0E33, Lao U+0EB3) as nikhahit and sara aa, the nikhahit moved before the marks
/// above the letter before it.
fn split_sara_am(text: Vec<Char>, work: &Work) -> Vec<Char> {
    let is_sara_am = |c: char| (c as u32 & !0x80) == 0x0E33;
    if !text.iter().any(|c| is_sara_am(c.c)) {
        return text;
    }
    let above = |c: char| matches!(c as u32 & !0x80, 0x0E31 | 0x0E34..=0x0E37 | 0x0E3B | 0x0E47..=0x0E4E);
    let mut out: Vec<Char> = Vec::with_capacity(text.len() + 8);
    for (n, c) in text.iter().enumerate() {
        if !is_sara_am(c.c) {
            out.push(*c);
            continue;
        }
        if !charge(work, 2) {
            out.extend_from_slice(&text[n..]);
            break;
        }
        let u = c.c as u32;
        let nikhahit = char::from_u32(u - 0x0E33 + 0x0E4D).unwrap_or(c.c);
        let aa = char::from_u32(u - 1).unwrap_or(c.c);
        out.push(Char { rtlm: c.rtlm, ..Char::new(nikhahit, c.cluster) });
        out.push(Char { rtlm: c.rtlm, ..Char::new(aa, c.cluster) });
        let end = out.len();
        let mut start = end - 2;
        while start > 0 && above(out[start - 1].c) {
            start -= 1;
        }
        if start + 2 < end {
            if !charge(work, end - start) {
                continue;
            }
            merge(&mut out, start, end);
            out[start..end - 1].rotate_right(1);
        }
    }
    out
}

/// Arabic's modifier combining marks (Unicode's UTR #53): drawn on the letter before the other
/// marks, so they go first among the marks of their class.
const MODIFIER_MARKS: &[char] = &['\u{0654}', '\u{0655}', '\u{0658}', '\u{06DC}', '\u{06E3}', '\u{06E7}', '\u{06E8}', '\u{08CA}', '\u{08CB}', '\u{08CD}', '\u{08CE}', '\u{08CF}', '\u{08D3}', '\u{08F3}'];

/// Moves the modifier combining marks of class 220, then 230, to the start of the sorted marks
/// `v[start..end]`, renumbered (25 and 26) so the marks stay in order of class.
fn reorder_arabic(v: &mut [Char], mut start: usize, end: usize) {
    let mut i = start;
    for cc in [220u8, 230] {
        while i < end && v[i].cc < cc {
            i += 1;
        }
        if i == end {
            break;
        }
        if v[i].cc > cc {
            continue;
        }
        let mut j = i;
        while j < end && v[j].cc == cc && MODIFIER_MARKS.contains(&v[j].c) {
            j += 1;
        }
        if i == j {
            continue;
        }
        merge(v, start, j);
        v[start..j].rotate_right(j - i);
        let moved_to = start + j - i;
        let class = if cc == 220 { 25 } else { 26 };
        for c in &mut v[start..moved_to] {
            c.cc = class;
        }
        start = moved_to;
        i = j;
    }
}

/// Patah or qamats, then sheva or hiriq, then meteg or a mark below: the sheva or hiriq goes
/// before the patah or qamats (the first such three only).
fn reorder_hebrew(v: &mut [Char], start: usize, end: usize) {
    for i in start + 2..end {
        let (c0, c1, c2) = (v[i - 2].cc, v[i - 1].cc, v[i].cc);
        if matches!(c0, 20 | 21) && matches!(c1, 22 | 23) && (c2 == 25 || c2 == 220) {
            merge(v, i - 1, i + 1);
            v.swap(i - 1, i);
            break;
        }
    }
}

/// Hebrew presentation forms that normalising leaves out, for old fonts that have them and no
/// mark positioning.
fn hebrew_presentation_form(a: char, b: char) -> Option<char> {
    const DAGESH: [u32; 27] = [0xFB30, 0xFB31, 0xFB32, 0xFB33, 0xFB34, 0xFB35, 0xFB36, 0, 0xFB38, 0xFB39, 0xFB3A, 0xFB3B, 0xFB3C, 0, 0xFB3E, 0, 0xFB40, 0xFB41, 0, 0xFB43, 0xFB44, 0, 0xFB46, 0xFB47, 0xFB48, 0xFB49, 0xFB4A];
    let ab = match (b as u32, a as u32) {
        (0x05B4, 0x05D9) => 0xFB1D,
        (0x05B7, 0x05F2) => 0xFB1F,
        (0x05B7, 0x05D0) => 0xFB2E,
        (0x05B8, 0x05D0) => 0xFB2F,
        (0x05B9, 0x05D5) => 0xFB4B,
        (0x05BC, a @ 0x05D0..=0x05EA) => DAGESH[(a - 0x05D0) as usize],
        (0x05BC, 0xFB2A) => 0xFB2C,
        (0x05BC, 0xFB2B) => 0xFB2D,
        (0x05BF, 0x05D1) => 0xFB4C,
        (0x05BF, 0x05DB) => 0xFB4D,
        (0x05BF, 0x05E4) => 0xFB4E,
        (0x05C1, 0x05E9) => 0xFB2A,
        (0x05C1, 0xFB49) => 0xFB2C,
        (0x05C2, 0x05E9) => 0xFB2B,
        (0x05C2, 0xFB49) => 0xFB2D,
        _ => 0,
    };
    char::from_u32(ab).filter(|_| ab != 0)
}

/// `chars` normalised for `font`, each with the index of the first character it stands for, as
/// `shaper` normalises (see [`shaper`]). `has_gpos_mark` says whether the font places marks for
/// the script. Charged to `work`; once it's spent, the rest of the run is left as it is.
/// `chars` as characters to normalise, each its own cluster.
pub(crate) fn chars(chars: &[char]) -> Vec<Char> {
    chars.iter().enumerate().map(|(i, &c)| Char::new(c, i)).collect()
}

pub(crate) fn normalize(font: &Font, text: Vec<Char>, shaper: Shaper, has_gpos_mark: bool, work: &Work) -> Vec<Char> {
    if !charge(work, text.len()) {
        return text;
    }
    let text = if shaper == Shaper::Thai { split_sara_am(text, work) } else { text };
    let n = Normalizer { font, shaper, work, has_gpos_mark };
    let mut out = Vec::with_capacity(text.len());
    if n.decompose_all(&text, &mut out) {
        free_joiners(&mut out, work);
        return out;
    }
    n.reorder(&mut out);
    free_joiners(&mut out, work);
    if shaper == Shaper::Hangul {
        return out;
    }
    n.recompose(out)
}

/// Each combining grapheme joiner (U+034F) between characters whose combining classes were in
/// order anyway (the one after it 0, or no lower than the one before it) kept no marks from
/// being sorted, so lookups may pass over it; one that kept marks apart, or at either end of the
/// run, stays in GSUB's way, as HarfBuzz decides. Charged a unit for each character.
pub(crate) fn free_joiners(v: &mut [Char], work: &Work) {
    if !charge(work, v.len()) {
        return;
    }
    for i in 1..v.len().saturating_sub(1) {
        if v[i].c == '\u{034F}' && (v[i + 1].cc == 0 || v[i - 1].cc <= v[i + 1].cc) {
            v[i].passable = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{cmap, font, layout, layout_in, lookup_list};
    use crate::{shape, shape_counted};

    /// A font with the given characters, glyph 1 onwards in that order, and other `tables`.
    fn font_of(chars: &str, tables: Vec<([u8; 4], Vec<u8>)>) -> Font {
        let mut map: Vec<(u16, u16)> = chars.chars().enumerate().map(|(i, c)| (c as u16, i as u16 + 1)).collect();
        map.sort();
        let mut all = vec![(*b"cmap", cmap(&map))];
        all.extend(tables);
        font(chars.chars().count() as u16 + 1, all)
    }

    /// The characters each glyph is drawn from, by the font's cmap.
    fn drawn(f: &Font, has: &str, text: &str, script: &[u8; 4]) -> String {
        let chars: Vec<char> = text.chars().collect();
        shape(f, &chars, *script, false).iter().map(|g| has.chars().nth(g.id as usize - 1).unwrap_or('?')).collect()
    }

    #[test]
    fn a_letter_and_its_marks_become_the_character_the_font_has() {
        // e with a dot below and a circumflex is ệ (by way of ẹ) where the font has it, ẹ and the
        // circumflex where it has only that
        let has = "e\u{0323}\u{0302}\u{1EB9}\u{1EC7}";
        assert_eq!(drawn(&font_of(has, vec![]), has, "e\u{0323}\u{0302}", b"latn"), "\u{1EC7}");
        let has = "e\u{0323}\u{0302}\u{1EB9}";
        assert_eq!(drawn(&font_of(has, vec![]), has, "e\u{0323}\u{0302}", b"latn"), "\u{1EB9}\u{0302}");
        // The marks in the other order compose too, as they mean the same
        let has = "e\u{0323}\u{0302}\u{1EB9}\u{1EC7}";
        assert_eq!(drawn(&font_of(has, vec![]), has, "e\u{0302}\u{0323}", b"latn"), "\u{1EC7}");
        // Without ẹ, ệ can't be reached (only a mark right after the letter composes with it)
        let has = "e\u{0323}\u{0302}\u{1EC7}";
        assert_eq!(drawn(&font_of(has, vec![]), has, "e\u{0323}\u{0302}", b"latn"), "e\u{0323}\u{0302}");
    }

    #[test]
    fn a_character_the_font_has_not_got_is_drawn_from_its_parts() {
        let has = "e\u{0323}\u{0302}";
        assert_eq!(drawn(&font_of(has, vec![]), has, "\u{1EC7}", b"latn"), "e\u{0323}\u{0302}");
        // But a character the font has stays as it is, marks or not
        let has = "e\u{0323}\u{0302}\u{1EC7}";
        assert_eq!(drawn(&font_of(has, vec![]), has, "\u{1EC7}", b"latn"), "\u{1EC7}");
    }

    #[test]
    fn a_combining_grapheme_joiner_is_passable_where_it_kept_no_marks_apart() {
        let passable = |text: &str| {
            let mut v: Vec<Char> = text.chars().enumerate().map(|(i, c)| Char::new(c, i)).collect();
            free_joiners(&mut v, &Work::new(1 << 20));
            v.iter().filter(|c| c.c == '\u{034F}').map(|c| c.passable).collect::<Vec<_>>()
        };
        // Between letters, or marks in order (below 220 then above 230): passable; between
        // marks it kept out of order, or at either end of the run, not
        assert_eq!(passable("a\u{034F}b"), vec![true]);
        assert_eq!(passable("a\u{0323}\u{034F}\u{0301}"), vec![true]);
        assert_eq!(passable("a\u{0301}\u{034F}\u{0323}"), vec![false]);
        assert_eq!(passable("\u{034F}a\u{034F}"), vec![false, false]);
        // Shaped, after the marks are sorted
        let f = Font::from_bytes(include_bytes!("../tests/fonts/NotoSans-test.ttf"), 0).unwrap();
        let w = Work::new(1 << 20);
        let kept = normalize(&f, chars(&"x\u{0301}\u{034F}\u{0323}".chars().collect::<Vec<_>>()), Shaper::Default, true, &w);
        assert_eq!(kept.iter().find(|c| c.c == '\u{034F}').map(|c| c.passable), Some(false));
    }

    #[test]
    fn marks_are_sorted_by_combining_class() {
        // The dot below (220) goes before the dot above (230), whichever was typed first
        let has = "q\u{0307}\u{0323}";
        assert_eq!(drawn(&font_of(has, vec![]), has, "q\u{0307}\u{0323}", b"latn"), "q\u{0323}\u{0307}");
        // Their clusters merge, so they stay in order
        let g = shape(&font_of(has, vec![]), &['q', '\u{0307}', '\u{0323}'], *b"latn", false);
        assert_eq!(g.iter().map(|g| g.cluster).collect::<Vec<_>>(), vec![0, 1, 1]);
        // Two marks of one class keep their order
        let has = "a\u{0301}\u{0300}";
        assert_eq!(drawn(&font_of(has, vec![]), has, "a\u{0301}\u{0300}", b"latn"), "a\u{0301}\u{0300}");
        // A Telugu length mark goes before the virama, as HarfBuzz sorts them
        let has = "\u{0C15}\u{0C4D}\u{0C56}";
        assert_eq!(drawn(&font_of(has, vec![]), has, "\u{0C15}\u{0C4D}\u{0C56}", b"latn"), "\u{0C15}\u{0C56}\u{0C4D}");
    }

    #[test]
    fn a_mark_between_of_the_same_class_blocks_composing() {
        // The font has á but not à: the acute can't reach the a past the grave
        let has = "a\u{0301}\u{0300}\u{E1}";
        assert_eq!(drawn(&font_of(has, vec![]), has, "a\u{0300}\u{0301}", b"latn"), "a\u{0300}\u{0301}");
        assert_eq!(drawn(&font_of(has, vec![]), has, "a\u{0301}\u{0300}", b"latn"), "\u{E1}\u{0300}");
        // A dot below doesn't block an acute
        let has = "a\u{0323}\u{0301}\u{E1}";
        assert_eq!(drawn(&font_of(has, vec![]), has, "a\u{0323}\u{0301}", b"latn"), "\u{E1}\u{0323}");
    }

    #[test]
    fn shadda_goes_before_the_vowel_and_hamza_before_other_marks() {
        // HarfBuzz puts shadda (class 33) before fatha (30), and a modifier mark such as hamza
        // above (230) before the other marks
        let has = "\u{0628}\u{064E}\u{0651}\u{0654}\u{0653}";
        let f = font_of(has, vec![]);
        assert_eq!(drawn(&f, has, "\u{0628}\u{064E}\u{0651}", b"arab"), "\u{0628}\u{0651}\u{064E}");
        assert_eq!(drawn(&f, has, "\u{0628}\u{064E}\u{0654}", b"arab"), "\u{0628}\u{0654}\u{064E}");
        // Only those at the start of their class: after maddah (230) it stays
        assert_eq!(drawn(&f, has, "\u{0628}\u{0653}\u{0654}", b"arab"), "\u{0628}\u{0653}\u{0654}");
        // And only in Arabic's shaper
        assert_eq!(drawn(&f, has, "\u{0628}\u{064E}\u{0654}", b"latn"), "\u{0628}\u{064E}\u{0654}");
    }

    #[test]
    fn hebrew_points_take_harfbuzz_s_order() {
        // Shin dot before qamats
        let has = "\u{05E9}\u{05B8}\u{05C1}\u{05D1}\u{05B7}\u{05B0}\u{05BD}";
        let f = font_of(has, vec![]);
        assert_eq!(drawn(&f, has, "\u{05E9}\u{05B8}\u{05C1}", b"hebr"), "\u{05E9}\u{05C1}\u{05B8}");
        // Patah, sheva, meteg: the meteg goes before the sheva
        assert_eq!(drawn(&f, has, "\u{05D1}\u{05B7}\u{05B0}\u{05BD}", b"hebr"), "\u{05D1}\u{05B7}\u{05BD}\u{05B0}");
    }

    #[test]
    fn hebrew_presentation_forms_only_for_fonts_that_do_not_place_marks() {
        // Shin with shin dot is excluded from composing; HarfBuzz uses it only without GPOS marks
        let has = "\u{05E9}\u{05C1}\u{FB2A}";
        assert_eq!(drawn(&font_of(has, vec![]), has, "\u{05E9}\u{05C1}", b"hebr"), "\u{FB2A}");
        let gpos = layout_in(b"hebr", &[(b"mark", &[0])], lookup_list(&[(4, 0, vec![])]));
        assert_eq!(drawn(&font_of(has, vec![(*b"GPOS", gpos)]), has, "\u{05E9}\u{05C1}", b"hebr"), "\u{05E9}\u{05C1}");
        // A required feature's lookups aren't the font placing marks (HarfBuzz asks for `mark`)
        let gpos = crate::testing::layout_lang_sys(b"hebr", 0, &[], &[(b"kern", &[0])], lookup_list(&[(4, 0, vec![])]));
        assert_eq!(drawn(&font_of(has, vec![(*b"GPOS", gpos)]), has, "\u{05E9}\u{05C1}", b"hebr"), "\u{FB2A}");
        // And not in other scripts
        assert_eq!(drawn(&font_of(has, vec![]), has, "\u{05E9}\u{05C1}", b"latn"), "\u{05E9}\u{05C1}");
    }

    #[test]
    fn a_listed_mark_feature_is_the_font_placing_marks_lookups_or_not() {
        // HarfBuzz asks whether the language system lists `mark` at all: with no lookups, with
        // one past the lookup list, empty before a real one, or in GSUB (with a GPOS for hebr)
        let has = "\u{05E9}\u{05C1}\u{FB2A}";
        let kern = (*b"GPOS", layout_in(b"hebr", &[(b"kern", &[0])], lookup_list(&[(4, 0, vec![])])));
        let listed = [
            vec![(*b"GPOS", layout_in(b"hebr", &[(b"mark", &[])], lookup_list(&[])))],
            vec![(*b"GPOS", layout_in(b"hebr", &[(b"mark", &[7])], lookup_list(&[])))],
            vec![(*b"GPOS", layout_in(b"hebr", &[(b"mark", &[]), (b"mark", &[0])], lookup_list(&[(4, 0, vec![])])))],
            vec![(*b"GSUB", layout(b"mark", 1, &[], lookup_list(&[]))), kern.clone()],
        ];
        for tables in listed {
            assert_eq!(drawn(&font_of(has, tables), has, "\u{05E9}\u{05C1}", b"hebr"), "\u{05E9}\u{05C1}");
        }
        // Another feature listed isn't
        assert_eq!(drawn(&font_of(has, vec![kern]), has, "\u{05E9}\u{05C1}", b"hebr"), "\u{FB2A}");
    }

    #[test]
    fn hebrew_places_marks_only_with_a_gpos_for_hebr() {
        // HarfBuzz's Hebrew shaper applies GPOS only when its script there is hebr, and only
        // then asks whether `mark` is listed: in GSUB without GPOS, or in a GPOS that has DFLT
        // or latn (or hebr in a table of another major version) but not hebr, the font doesn't
        // place marks, and shin with shin dot is its presentation form
        let has = "\u{05E9}\u{05C1}\u{FB2A}\u{05D0}\u{05B8}\u{FB2F}";
        let mark = |script: &[u8; 4]| layout_in(script, &[(b"mark", &[0])], lookup_list(&[(4, 0, vec![])]));
        let mut v2 = mark(b"hebr");
        v2[0..2].copy_from_slice(&2u16.to_be_bytes());
        let composed = [
            vec![(*b"GSUB", layout_in(b"hebr", &[(b"mark", &[])], lookup_list(&[])))],
            vec![(*b"GPOS", mark(b"DFLT"))],
            vec![(*b"GPOS", mark(b"latn"))],
            vec![(*b"GPOS", v2), (*b"GSUB", layout_in(b"hebr", &[(b"mark", &[])], lookup_list(&[])))],
        ];
        for tables in composed {
            let f = font_of(has, tables);
            assert_eq!(drawn(&f, has, "\u{05E9}\u{05C1}", b"hebr"), "\u{FB2A}");
            assert_eq!(drawn(&f, has, "\u{05D0}\u{05B8}", b"hebr"), "\u{FB2F}");
        }
        // A GPOS for hebr with `mark` in GSUB alone (under DFLT) does
        let tables = vec![(*b"GSUB", layout_in(b"DFLT", &[(b"mark", &[])], lookup_list(&[]))), (*b"GPOS", layout_in(b"hebr", &[(b"kern", &[])], lookup_list(&[])))];
        assert_eq!(drawn(&font_of(has, tables), has, "\u{05E9}\u{05C1}", b"hebr"), "\u{05E9}\u{05C1}");
    }

    #[test]
    fn yiddish_double_yod_with_patah_is_its_presentation_form_and_yod_with_patah_is_not() {
        // U+FB1F is the double yod (U+05F2) with patah; a single yod with patah stays two glyphs
        let has = "\u{05D9}\u{05F2}\u{05B7}\u{FB1F}";
        let f = font_of(has, vec![]);
        assert_eq!(drawn(&f, has, "\u{05F2}\u{05B7}", b"hebr"), "\u{FB1F}");
        assert_eq!(drawn(&f, has, "\u{05D9}\u{05B7}", b"hebr"), "\u{05D9}\u{05B7}");
    }

    #[test]
    fn sara_am_becomes_nikhahit_before_the_marks_above_and_sara_aa() {
        let has = "\u{0E01}\u{0E48}\u{0E33}\u{0E4D}\u{0E32}";
        let f = font_of(has, vec![]);
        assert_eq!(drawn(&f, has, "\u{0E01}\u{0E48}\u{0E33}", b"thai"), "\u{0E01}\u{0E4D}\u{0E48}\u{0E32}");
        assert_eq!(drawn(&f, has, "\u{0E01}\u{0E33}", b"thai"), "\u{0E01}\u{0E4D}\u{0E32}");
        // Lao too
        let has = "\u{0E81}\u{0EC8}\u{0EB3}\u{0ECD}\u{0EB2}";
        let f = font_of(has, vec![]);
        assert_eq!(drawn(&f, has, "\u{0E81}\u{0EC8}\u{0EB3}", b"lao "), "\u{0E81}\u{0ECD}\u{0EC8}\u{0EB2}");
        // Clusters stay in order: the moved nikhahit takes the mark's
        let g = shape(&f, &"\u{0E81}\u{0EC8}\u{0EB3}".chars().collect::<Vec<_>>(), *b"lao ", false);
        assert_eq!(g.iter().map(|g| g.cluster).collect::<Vec<_>>(), vec![0, 1, 1, 1]);
    }

    #[test]
    fn hangul_and_syllabic_scripts_are_not_composed() {
        let has = "e\u{0301}\u{E9}";
        let f = font_of(has, vec![]);
        assert_eq!(drawn(&f, has, "e\u{0301}", b"latn"), "\u{E9}");
        assert_eq!(drawn(&f, has, "e\u{0301}", b"hang"), "e\u{0301}");
        // Scripts HarfBuzz gives its Indic shaper are left uncomposed: it never puts a split vowel
        // such as Bengali o back together, and its first part, drawn before the consonant, goes
        // before it (checked against HarfBuzz 15)
        let has = "\u{0995}\u{09C7}\u{09BE}\u{09CB}";
        let f = font_of(has, vec![]);
        assert_eq!(drawn(&f, has, "\u{0995}\u{09C7}\u{09BE}", b"beng"), "\u{09C7}\u{0995}\u{09BE}");
        assert_eq!(drawn(&f, has, "\u{0995}\u{09C7}\u{09BE}", b"latn"), "\u{0995}\u{09CB}");
    }

    #[test]
    fn a_no_break_hyphen_the_font_has_not_got_is_drawn_as_a_hyphen() {
        let has = "a\u{2010}";
        assert_eq!(drawn(&font_of(has, vec![]), has, "a\u{2011}a", b"latn"), "a\u{2010}a");
    }

    #[test]
    fn marks_with_a_variation_selector_are_not_taken_apart() {
        // HarfBuzz gives up on such a letter: ê keeps its glyph, and the dot below stays apart
        let has = "e\u{0323}\u{0302}\u{EA}\u{1EB9}\u{1EC7}";
        let f = font_of(has, vec![]);
        assert_eq!(drawn(&f, has, "\u{EA}\u{0323}", b"latn"), "\u{1EC7}");
        assert_eq!(drawn(&f, has, "\u{EA}\u{0323}\u{FE00}", b"latn"), "\u{EA}\u{0323}");
    }

    #[cfg(feature = "arabic")]
    #[test]
    fn a_letter_taken_apart_joins_by_its_parts() {
        // ئ the font hasn't got is drawn as ي and hamza above; the hamza is a mark, so ي alone
        // takes no init form (glyph 1 becomes 5 under init)
        use crate::testing::words;
        let gsub = layout(b"init", 1, &[0], lookup_list(&[(1, 0, vec![words(&[1, 6, 4, 1, 1, 1])])]));
        let f = font_of("\u{064A}\u{0654}", vec![(*b"GSUB", gsub)]);
        let ids = |t: &str| shape(&f, &t.chars().collect::<Vec<_>>(), *b"arab", true).iter().map(|g| g.id).collect::<Vec<_>>();
        assert_eq!(ids("\u{0626}"), vec![1, 2]);
        assert_eq!(ids("\u{0626}\u{064A}"), vec![5, 2, 1]);
    }

    #[test]
    fn normalising_is_charged_to_the_run_and_stops_when_it_is_spent() {
        // A font with no layout tables: all the work charged is normalising's. Runs of 32 marks
        // (each sorted) after letters that compose with the first
        let has = "a\u{0301}\u{0323}\u{E1}";
        let f = font_of(has, vec![]);
        let run: Vec<char> = std::iter::once('a').chain((0..32).map(|k| if k % 2 == 0 { '\u{0301}' } else { '\u{0323}' })).collect();
        let text = run.repeat(300);
        let before = done_so_far();
        let (g, counts) = shape_counted(&f, &text, *b"latn", false);
        let taken = done_so_far() - before;
        assert!(counts.work >= text.len(), "{counts:?}");
        assert!(taken <= counts.work, "{taken} steps for {counts:?}");
        assert_eq!(g.len(), text.len() - 300, "each a and its first acute are one á");
        // With too little work, the rest of the run is left as it was
        let work = Work::new(text.len() + 40);
        let out = normalize(&f, chars(&text), Shaper::Default, false, &work);
        assert!(work.ran_out.get());
        assert_eq!(out.len(), text.len());
        assert_eq!(out.last().unwrap().c, '\u{0323}');
    }
    use crate::layout::done_so_far;
}
