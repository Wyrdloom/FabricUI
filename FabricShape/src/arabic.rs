//! Arabic joining (with the `arabic` feature): which form each letter takes, from its own and
//! its neighbours' joining types, as masks for the isol, init, medi and fina features.

use crate::Glyph;
use fabric_unicode::{JoiningType, joining_type};

pub(crate) const ISOL: u32 = 1 << 1;
pub(crate) const FINA: u32 = 1 << 2;
pub(crate) const MEDI: u32 = 1 << 3;
pub(crate) const INIT: u32 = 1 << 4;

/// Sets each letter's form mask. `chars` are the glyphs' characters, in logical order.
pub(crate) fn set_forms(buf: &mut [Glyph], chars: &[char]) {
    // The last letter that can join (its index and whether it joins the next one), with marks
    // passed over
    let mut prev: Option<(usize, bool)> = None;
    for i in 0..buf.len() {
        let t = joining_type(chars[buf[i].cluster]);
        if t == JoiningType::Transparent {
            continue;
        }
        let joins_prev = matches!(t, JoiningType::Dual | JoiningType::Right | JoiningType::Causing);
        let joins_next = matches!(t, JoiningType::Dual | JoiningType::Left | JoiningType::Causing);
        let mut form = ISOL;
        if let Some((p, true)) = prev
            && joins_prev
        {
            buf[p].mask = match buf[p].mask & (ISOL | FINA | MEDI | INIT) {
                ISOL => (buf[p].mask & !ISOL) | INIT,
                FINA => (buf[p].mask & !FINA) | MEDI,
                _ => buf[p].mask,
            };
            form = FINA;
        }
        // Letters that join take a form; others (spaces, Latin, digits) and tatweel don't
        if matches!(t, JoiningType::Dual | JoiningType::Right | JoiningType::Left) {
            buf[i].mask |= form;
        }
        prev = if t == JoiningType::NonJoining { None } else { Some((i, joins_next)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::glyph;

    fn forms(text: &str) -> Vec<u32> {
        let chars: Vec<char> = text.chars().collect();
        let mut buf: Vec<Glyph> = (0..chars.len()).map(|i| {
            let mut g = glyph(1, 1);
            g.cluster = i;
            g
        }).collect();
        set_forms(&mut buf, &chars);
        buf.iter().map(|g| g.mask & (ISOL | FINA | MEDI | INIT)).collect()
    }

    #[test]
    fn letters_join_by_their_joining_types() {
        // س joins both sides, ل too, ا only the letter before it, so م after it stands alone
        assert_eq!(forms("سلام"), vec![INIT, MEDI, FINA, ISOL]);
        assert_eq!(forms("س"), vec![ISOL]);
    }

    #[test]
    fn marks_are_passed_over_and_spaces_break_joining() {
        // A fatha on the first letter doesn't stop it joining the next
        assert_eq!(forms("س\u{064E}س"), vec![INIT, 0, FINA]);
        assert_eq!(forms("س س"), vec![ISOL, 0, ISOL]);
    }

    #[test]
    fn tatweel_joins_without_a_form_of_its_own() {
        assert_eq!(forms("سـ"), vec![INIT, 0]);
    }
}
