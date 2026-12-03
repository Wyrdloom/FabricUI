//! Canonical combining classes, decompositions and compositions (with the `normalization`
//! feature), for normalising text as a shaper does.

use crate::{find, tables};

/// A character's canonical combining class: 0 for letters and other starters, and for marks the
/// order they're sorted in (220 below, 230 above, ...).
pub fn combining_class(c: char) -> u8 {
    find(tables::COMBINING_CLASS, c).unwrap_or(0)
}

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

fn char_of(u: u32) -> char {
    char::from_u32(u).unwrap_or('\u{FFFD}')
}

/// One step of `c`'s canonical decomposition: the two characters it's made of, or the one it's
/// another form of (a singleton). Hangul syllables split into their leading consonant and vowel,
/// or their consonant-vowel syllable and trailing consonant.
pub fn decompose(c: char) -> Option<(char, Option<char>)> {
    let u = c as u32;
    let s = u.wrapping_sub(S_BASE);
    if s < S_COUNT {
        return Some(if !s.is_multiple_of(T_COUNT) {
            (char_of(S_BASE + s / T_COUNT * T_COUNT), Some(char_of(T_BASE + s % T_COUNT)))
        } else {
            (char_of(L_BASE + s / N_COUNT), Some(char_of(V_BASE + s % N_COUNT / T_COUNT)))
        });
    }
    let i = tables::DECOMPOSITIONS.binary_search_by_key(&u, |d| d.0).ok()?;
    let (_, a, b) = tables::DECOMPOSITIONS[i];
    Some((char_of(a), (b != 0).then(|| char_of(b))))
}

/// The character `a` and `b` canonically compose to, if any: never one excluded from
/// composition, as normalisation form C leaves them.
pub fn compose(a: char, b: char) -> Option<char> {
    let (a, b) = (a as u32, b as u32);
    if (L_BASE..L_BASE + L_COUNT).contains(&a) && (V_BASE..V_BASE + V_COUNT).contains(&b) {
        return Some(char_of(S_BASE + (a - L_BASE) * N_COUNT + (b - V_BASE) * T_COUNT));
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&a) && (a - S_BASE).is_multiple_of(T_COUNT) && (T_BASE + 1..T_BASE + T_COUNT).contains(&b) {
        return Some(char_of(a + b - T_BASE));
    }
    let i = tables::COMPOSITIONS.binary_search_by_key(&(a, b), |c| (c.0, c.1)).ok()?;
    Some(char_of(tables::COMPOSITIONS[i].2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combining_classes() {
        assert_eq!((combining_class('a'), combining_class('\u{0301}'), combining_class('\u{0323}')), (0, 230, 220));
        assert_eq!((combining_class('\u{0651}'), combining_class('\u{0650}'), combining_class('\u{05C1}')), (33, 32, 24));
    }

    #[test]
    fn decompositions_one_step_at_a_time() {
        assert_eq!(decompose('ệ'), Some(('ẹ', Some('\u{0302}'))));
        assert_eq!(decompose('ẹ'), Some(('e', Some('\u{0323}'))));
        // A singleton, and a character with none
        assert_eq!(decompose('\u{212B}'), Some(('Å', None)));
        assert_eq!(decompose('a'), None);
        // Hangul is worked out
        assert_eq!(decompose('한'), Some(('하', Some('\u{11AB}'))));
        assert_eq!(decompose('하'), Some(('\u{1112}', Some('\u{1161}'))));
    }

    #[test]
    fn compositions_leave_out_excluded_characters() {
        assert_eq!(compose('e', '\u{0323}'), Some('ẹ'));
        assert_eq!(compose('ẹ', '\u{0302}'), Some('ệ'));
        assert_eq!(compose('a', 'b'), None);
        // Devanagari qa (U+0958) and Hebrew shin with shin dot (U+FB2A) are excluded, and the
        // Greek dialytika tonos (U+0344) isn't a starter
        assert_eq!(compose('\u{0915}', '\u{093C}'), None);
        assert_eq!(compose('\u{05E9}', '\u{05C1}'), None);
        assert_eq!(compose('\u{0308}', '\u{0301}'), None);
        assert_eq!(compose('\u{1112}', '\u{1161}'), Some('하'));
        assert_eq!(compose('하', '\u{11AB}'), Some('한'));
        assert_eq!(compose('하', '\u{11A7}'), None);
    }
}
