//! Bidi classes, bracket pairs and mirrored characters (with the `bidi` feature).

use crate::{find, tables};

/// A character's bidi class (Unicode's Bidi_Class).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum BidiClass {
    L,
    R,
    AL,
    EN,
    ES,
    ET,
    AN,
    CS,
    NSM,
    BN,
    B,
    S,
    WS,
    ON,
    LRE,
    LRO,
    RLE,
    RLO,
    PDF,
    LRI,
    RLI,
    FSI,
    PDI,
}

const CLASSES: [BidiClass; 23] = {
    use BidiClass::*;
    [L, R, AL, EN, ES, ET, AN, CS, NSM, BN, B, S, WS, ON, LRE, LRO, RLE, RLO, PDF, LRI, RLI, FSI, PDI]
};

pub fn bidi_class(c: char) -> BidiClass {
    CLASSES[find(tables::BIDI, c).unwrap_or(0) as usize]
}

/// A paired bracket: its partner, and whether it opens.
pub fn bracket(c: char) -> Option<(char, bool)> {
    let i = tables::BRACKETS.binary_search_by_key(&(c as u32), |&(a, _, _)| a).ok()?;
    let (_, pair, open) = tables::BRACKETS[i];
    Some((char::from_u32(pair)?, open))
}

/// The character drawn in its place in right-to-left text: ( for ), and so on.
pub fn mirror(c: char) -> Option<char> {
    let i = tables::MIRROR.binary_search_by_key(&(c as u32), |&(a, _)| a).ok()?;
    char::from_u32(tables::MIRROR[i].1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_brackets_and_mirrors() {
        assert_eq!((bidi_class('a'), bidi_class('א'), bidi_class('س'), bidi_class('1'), bidi_class('٣')), (BidiClass::L, BidiClass::R, BidiClass::AL, BidiClass::EN, BidiClass::AN));
        assert_eq!((bidi_class(' '), bidi_class('\n'), bidi_class('\u{2067}'), bidi_class('\u{0300}')), (BidiClass::WS, BidiClass::B, BidiClass::RLI, BidiClass::NSM));
        // Unassigned code points in the Hebrew block default to R
        assert_eq!(bidi_class('\u{05FF}'), BidiClass::R);
        assert_eq!((bracket('('), bracket(']')), (Some((')', true)), Some(('[', false))));
        assert_eq!((mirror('('), mirror('«'), mirror('a')), (Some(')'), Some('»'), None));
    }
}
