//! Arabic joining (with the `arabic` feature): which form each letter takes, from its own and
//! its neighbours' joining types, as masks for the isol, init, medi and fina features, and
//! Syriac Alaph's own forms (fin2, fin3, med2).

use crate::Glyph;
use fabric_unicode::{JoiningType, joining_type};

pub(crate) const ISOL: u32 = 1 << 1;
pub(crate) const FINA: u32 = 1 << 2;
pub(crate) const MEDI: u32 = 1 << 3;
pub(crate) const INIT: u32 = 1 << 4;
pub(crate) const FIN2: u32 = 1 << 5;
pub(crate) const FIN3: u32 = 1 << 6;
pub(crate) const MED2: u32 = 1 << 7;
const FORMS: u32 = ISOL | FINA | MEDI | INIT | FIN2 | FIN3 | MED2;

/// What a letter is to the joining: its joining type, with Syriac Alaph and the letters whose
/// shape Alaph's after them depends on (Dalath and Rish) apart. Joiners such as tatweel count as
/// dual-joining letters, forms and all.
#[derive(Copy, Clone)]
enum Kind {
    NonJoining,
    Left,
    Right,
    Dual,
    Alaph,
    DalathRish,
}

/// Where the joining is: what the last letter was, and whether it joins the next.
#[derive(Copy, Clone)]
enum State {
    /// Nothing that joins: the start, or a letter that doesn't join.
    None,
    /// A right-joining letter, or an Alaph standing alone: doesn't join the next.
    Right,
    /// A letter in its isolated form that joins the next.
    IsolJoins,
    /// A letter in its final form that joins the next.
    FinaJoins,
    /// An Alaph in its final form (after a letter that joins it).
    AlaphFina,
    /// An Alaph in its fin2 or fin3 form.
    AlaphFin2,
    /// Dalath or Rish.
    DalathRish,
}

/// For the state and the next letter's kind: the form the last letter now takes (0 to keep its
/// own), the letter's form, and the next state. HarfBuzz's table, so Syriac is shaped as it
/// shapes it.
fn step(state: State, kind: Kind) -> (u32, u32, State) {
    use Kind as K;
    use State as S;
    match (state, kind) {
        (_, K::NonJoining) => (0, 0, S::None),
        (_, K::Left) => (0, ISOL, S::IsolJoins),
        (S::IsolJoins, K::Right) => (INIT, FINA, S::Right),
        (S::IsolJoins, K::Dual) => (INIT, FINA, S::FinaJoins),
        (S::IsolJoins, K::Alaph) => (INIT, FINA, S::AlaphFina),
        (S::IsolJoins, K::DalathRish) => (INIT, FINA, S::DalathRish),
        (S::FinaJoins, K::Right) => (MEDI, FINA, S::Right),
        (S::FinaJoins, K::Dual) => (MEDI, FINA, S::FinaJoins),
        (S::FinaJoins, K::Alaph) => (MEDI, FINA, S::AlaphFina),
        (S::FinaJoins, K::DalathRish) => (MEDI, FINA, S::DalathRish),
        // An Alaph a letter follows takes its middle form, or stands alone after a fin2 or
        // fin3 one
        (S::AlaphFina, K::Alaph) => (MED2, FIN2, S::AlaphFin2),
        (S::AlaphFin2, K::Alaph) => (ISOL, FIN2, S::AlaphFin2),
        (S::AlaphFina, k) => (MED2, ISOL, after(k)),
        (S::AlaphFin2, k) => (ISOL, ISOL, after(k)),
        // Alaph after a letter that doesn't join it: fin3 after Dalath or Rish, fin2 after
        // another right-joining letter, alone at the start
        (S::Right, K::Alaph) => (0, FIN2, S::AlaphFin2),
        (S::DalathRish, K::Alaph) => (0, FIN3, S::AlaphFin2),
        (S::None, K::Alaph) => (0, ISOL, S::Right),
        (_, k) => (0, ISOL, after(k)),
    }
}

/// The state after a letter of kind `k` in its isolated form.
fn after(k: Kind) -> State {
    match k {
        Kind::NonJoining => State::None,
        Kind::Left | Kind::Dual => State::IsolJoins,
        Kind::Right | Kind::Alaph => State::Right,
        Kind::DalathRish => State::DalathRish,
    }
}

/// Sets each letter's form mask. `chars` are the glyphs' characters (one for each glyph), in
/// logical order.
pub(crate) fn set_forms(buf: &mut [Glyph], chars: &[char]) {
    // The last letter (with marks passed over), which a letter joining it may change the form of
    let mut prev: Option<usize> = None;
    let mut state = State::None;
    for i in 0..buf.len() {
        let c = chars[i];
        let t = joining_type(c);
        let kind = match (c, t) {
            (_, JoiningType::Transparent) => continue,
            ('\u{0710}', _) => Kind::Alaph,
            ('\u{0715}' | '\u{0716}' | '\u{072A}' | '\u{072F}', _) => Kind::DalathRish,
            (_, JoiningType::NonJoining) => Kind::NonJoining,
            (_, JoiningType::Left) => Kind::Left,
            (_, JoiningType::Right) => Kind::Right,
            (_, JoiningType::Dual | JoiningType::Causing) => Kind::Dual,
        };
        let (prev_form, form, next) = step(state, kind);
        if let Some(p) = prev
            && prev_form != 0
            && buf[p].mask & FORMS != 0
        {
            buf[p].mask = (buf[p].mask & !FORMS) | prev_form;
        }
        // Letters that join take a form, joiners such as tatweel too (HarfBuzz shapes them as
        // dual-joining letters); others (spaces, Latin, digits) don't
        buf[i].mask |= form;
        prev = Some(i);
        state = next;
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
        buf.iter().map(|g| g.mask & FORMS).collect()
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
    fn tatweel_takes_a_form_as_a_dual_joining_letter_does() {
        // As HarfBuzz shapes it: final after a letter, initial before one, medial between
        assert_eq!(forms("سـ"), vec![INIT, FINA]);
        assert_eq!(forms("ـط"), vec![INIT, FINA]);
        assert_eq!(forms("سـس"), vec![INIT, MEDI, FINA]);
        assert_eq!(forms("ـ"), vec![ISOL]);
        // After a letter that only joins the one before it, it starts again
        assert_eq!(forms("اـت"), vec![ISOL, INIT, FINA]);
    }

    #[test]
    fn syriac_alaph_takes_fin2_fin3_and_med2_as_harfbuzz_gives_them() {
        // Alaph after a letter that doesn't join forward: fin2, or fin3 after Dalath or Rish
        assert_eq!(forms("ܐܠܗܐ"), vec![ISOL, INIT, FINA, FIN2]);
        assert_eq!(forms("ܕܐ"), vec![ISOL, FIN3]);
        assert_eq!(forms("ܪܐ"), vec![ISOL, FIN3]);
        // Between letters: med2, the letter after it alone; at the end of a word, final
        assert_eq!(forms("ܒܐܒ"), vec![INIT, MED2, ISOL]);
        assert_eq!(forms("ܒܐ"), vec![INIT, FINA]);
        assert_eq!(forms("ܒܐ ܒ"), vec![INIT, FINA, 0, ISOL]);
        // Alone at the start, and Alaphs one after another
        assert_eq!(forms("ܐ"), vec![ISOL]);
        assert_eq!(forms("ܐܐ"), vec![ISOL, FIN2]);
        assert_eq!(forms("ܒܐܐ"), vec![INIT, MED2, FIN2]);
        assert_eq!(forms("ܕܐܐ"), vec![ISOL, ISOL, FIN2]);
        // A fin2 or fin3 Alaph a letter follows stands alone
        assert_eq!(forms("ܕܐܒ"), vec![ISOL, ISOL, ISOL]);
        // Marks are passed over
        assert_eq!(forms("ܕ\u{0730}ܐ"), vec![ISOL, 0, FIN3]);
    }
}

