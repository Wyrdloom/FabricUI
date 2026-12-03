//! # Fabric Unicode
//!
//! The Unicode character data Fabric UI's text needs, generated from the Unicode Character
//! Database by `tools/generate.py` (see [`UNICODE_VERSION`]). Always: which characters are
//! combining marks, emoji properties, and where lines may break between characters. With the
//! `bidi` feature: bidi classes, bracket pairs and mirrored characters. With `scripts`: each
//! character's script and Arabic joining type. With `normalization`: canonical combining classes,
//! decompositions and compositions.

mod tables;

pub use tables::UNICODE_VERSION;

/// The value of the range holding `c`, from a sorted list of ranges.
fn find<T: Copy>(table: &[(u32, u32, T)], c: char) -> Option<T> {
    let c = c as u32;
    let i = table.partition_point(|&(_, end, _)| end < c);
    table.get(i).filter(|&&(start, _, _)| start <= c).map(|&(_, _, v)| v)
}

/// Whether `c` is a combining mark (general category Mn, Mc or Me), drawn on the character
/// before it.
pub fn is_mark(c: char) -> bool {
    find(tables::MARKS, c).is_some()
}

/// Whether `c` is a nonspacing mark (general category Mn), the marks HarfBuzz takes for marks in
/// a font that doesn't class its glyphs.
pub fn is_nonspacing_mark(c: char) -> bool {
    find(tables::MARKS, c) == Some(1)
}

/// A character's emoji properties (from emoji-data.txt).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Emoji(u8);

impl Emoji {
    /// Can be an emoji (digits and # included, which are text unless asked otherwise).
    pub fn is_emoji(self) -> bool {
        self.0 & 1 != 0
    }
    /// Shown as an emoji unless asked otherwise (😀, not ©).
    pub fn is_presentation(self) -> bool {
        self.0 & 2 != 0
    }
    /// A skin tone modifier.
    pub fn is_modifier(self) -> bool {
        self.0 & 4 != 0
    }
    pub fn is_modifier_base(self) -> bool {
        self.0 & 8 != 0
    }
    pub fn is_component(self) -> bool {
        self.0 & 16 != 0
    }
    pub fn is_extended_pictographic(self) -> bool {
        self.0 & 32 != 0
    }
}

pub fn emoji(c: char) -> Emoji {
    Emoji(find(tables::EMOJI, c).unwrap_or(0))
}

/// What a character means for where a line may break, beyond spaces.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LineBreak {
    Other,
    /// Ideographs, kana, Hangul and emoji: a line may break before or after each.
    Ideographic,
    /// Closing punctuation and the like: a line mustn't start with it.
    NoStart,
}

pub fn line_break(c: char) -> LineBreak {
    match find(tables::LINE_BREAK, c) {
        Some(1) => LineBreak::Ideographic,
        Some(2) => LineBreak::NoStart,
        _ => LineBreak::Other,
    }
}

#[cfg(feature = "bidi")]
mod bidi;
#[cfg(feature = "bidi")]
pub use bidi::*;

#[cfg(feature = "scripts")]
mod scripts;
#[cfg(feature = "scripts")]
pub use scripts::*;

#[cfg(feature = "normalization")]
mod normalization;
#[cfg(feature = "normalization")]
pub use normalization::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_emoji_and_line_breaks() {
        assert!(is_mark('\u{0301}') && is_mark('\u{064E}') && !is_mark('a'));
        // Spacing (Mc) and enclosing (Me) marks are marks, but not nonspacing ones
        assert!(is_nonspacing_mark('\u{0301}') && is_nonspacing_mark('\u{0731}') && !is_nonspacing_mark('a'));
        assert!(is_mark('\u{093E}') && !is_nonspacing_mark('\u{093E}'));
        assert!(is_mark('\u{0489}') && is_mark('\u{20DD}') && !is_nonspacing_mark('\u{0489}') && !is_nonspacing_mark('\u{20DD}'));
        assert!(emoji('😀').is_presentation() && emoji('😀').is_extended_pictographic());
        assert!(emoji('©').is_emoji() && !emoji('©').is_presentation());
        assert!(emoji('\u{1F3FB}').is_modifier() && emoji('👍').is_modifier_base());
        assert_eq!(emoji('a'), Emoji::default());
        assert_eq!((line_break('漢'), line_break('か'), line_break('a')), (LineBreak::Ideographic, LineBreak::Ideographic, LineBreak::Other));
        assert_eq!((line_break('。'), line_break(')')), (LineBreak::NoStart, LineBreak::NoStart));
    }
}
