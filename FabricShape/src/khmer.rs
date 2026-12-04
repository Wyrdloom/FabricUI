//! The Khmer and Myanmar shapers, as HarfBuzz's (`hb-ot-shaper-khmer.cc`,
//! `hb-ot-shaper-myanmar.cc`): syllables found by their grammars, then each syllable reordered
//! before the basic forms. Khmer moves Coeng,Ro and left matras to the syllable's start, with
//! masks for the forms after the base; Myanmar sorts each syllable by position (kinzi, pre-base
//! medial Ra and left matras first).

use crate::indic::{cat, is_one_of, pos};
use crate::syllabic::{self, Ctx, GLOBAL_F, Machine, P, Pause, Plan, alt, is, opt, seq, star};
use crate::{Glyph, Work};
use std::sync::OnceLock;

// Khmer syllable kinds
const K_CONSONANT: u8 = 0;
const K_BROKEN: u8 = 1;
const K_NON_KHMER: u8 = 2;

pub(crate) const PREF: u32 = crate::indic::PREF;
pub(crate) const BLWF: u32 = crate::indic::BLWF;
pub(crate) const ABVF: u32 = crate::indic::ABVF;
pub(crate) const PSTF: u32 = crate::indic::PSTF;
pub(crate) const CFAR: u32 = 1 << 15;

fn khmer_machine() -> &'static Machine {
    static M: OnceLock<Machine> = OnceLock::new();
    M.get_or_init(|| {
        use cat::*;
        let c = || is(&[C, RA, V]);
        let joiner = || is(&[ZWJ, ZWNJ]);
        let cn = || seq(vec![c(), opt(seq(vec![opt(joiner()), is(&[ROBATIC])]))]);
        let xgroup = || star(seq(vec![star(joiner()), is(&[XGROUP])]));
        let ygroup = || star(is(&[YGROUP]));
        let matra_group = || seq(vec![opt(is(&[VPRE])), xgroup(), opt(is(&[VBLW])), xgroup(), opt(seq(vec![opt(joiner()), is(&[VABV])])), xgroup(), opt(is(&[VPST]))]);
        let syllable_tail = || seq(vec![xgroup(), matra_group(), xgroup(), opt(seq(vec![is(&[H]), c()])), ygroup()]);
        let broken = || seq(vec![opt(is(&[ROBATIC])), star(seq(vec![is(&[H]), cn()])), alt(vec![is(&[H]), syllable_tail()])]);
        let consonant = seq(vec![alt(vec![cn(), is(&[PLACEHOLDER]), is(&[DOTTEDCIRCLE])]), broken()]);
        Machine::new(vec![(consonant, K_CONSONANT), (broken(), K_BROKEN), (P::Any, K_NON_KHMER)])
    })
}

/// Khmer's plan (`collect_features_khmer`, with `clig` on and `liga` off).
pub(crate) fn khmer_plan() -> Plan {
    let mut p = Plan::default();
    let ps = GLOBAL_F.per_syllable();
    p.pause(Some(Pause::Syllables));
    p.pause(Some(Pause::Khmer));
    p.add(b"locl", ps, 0);
    p.add(b"ccmp", ps, 0);
    for (tag, mask) in [(b"pref", PREF), (b"blwf", BLWF), (b"abvf", ABVF), (b"pstf", PSTF), (b"cfar", CFAR)] {
        p.add(tag, ps.manual_joiners().local(), mask);
    }
    p.pause(None);
    for tag in [b"pres", b"abvs", b"blws", b"psts"] {
        p.add(tag, GLOBAL_F.manual_joiners(), 0);
    }
    crate::syllabic_common_features(&mut p, false);
    p
}

pub(crate) fn khmer_syllables(glyphs: &mut [Glyph], work: &Work) {
    let cats: Vec<u8> = glyphs.iter().map(|g| g.category).collect();
    syllabic::number(glyphs, &khmer_machine().syllables(&cats, work));
}

/// Which of Khmer's non-global features the font has (their masks are none otherwise).
pub(crate) struct Khmer {
    pub masks: [u32; 5],
}

pub(crate) fn khmer_reorder(k: &Khmer, ctx: &Ctx, glyphs: &mut Vec<Glyph>) {
    syllabic::insert_dotted_circles(glyphs, ctx.font, K_BROKEN, cat::DOTTEDCIRCLE, None, None);
    let [pref, blwf, abvf, pstf, cfar] = k.masks;
    for (start, end) in syllabic::syllables(glyphs) {
        if !matches!(glyphs[start].syllable & 0x0f, K_CONSONANT | K_BROKEN) {
            continue;
        }
        let info = &mut glyphs[..];
        for g in &mut info[start + 1..end] {
            g.mask |= blwf | abvf | pstf;
        }
        let mut coengs = 0;
        let mut i = start + 1;
        while i < end {
            if info[i].category == cat::H && coengs <= 2 && i + 1 < end {
                coengs += 1;
                if info[i + 1].category == cat::RA {
                    // Coeng,Ro goes before the base, for `pref`
                    info[i].mask |= pref;
                    info[i + 1].mask |= pref;
                    syllabic::merge_clusters(info, start, i + 2, ctx.work);
                    ctx.work.spend(i - start);
                    info[start..i + 2].rotate_right(2);
                    // What comes after it is marked for `cfar`
                    if cfar != 0 {
                        for g in &mut info[i + 2..end] {
                            g.mask |= cfar;
                        }
                    }
                    coengs = 2;
                }
            } else if info[i].category == cat::VPRE {
                // A left matra goes to the start
                syllabic::merge_clusters(info, start, i + 1, ctx.work);
                ctx.work.spend(i - start);
                info[start..=i].rotate_right(1);
            }
            i += 1;
        }
    }
}

/// Khmer's decompositions: split vowels with no Unicode decomposition taken apart, their left
/// part first.
pub(crate) fn khmer_decompose(c: char) -> Option<(char, char)> {
    match c {
        '\u{17BE}' | '\u{17BF}' | '\u{17C0}' | '\u{17C4}' | '\u{17C5}' => Some(('\u{17C1}', c)),
        _ => None,
    }
}

// Myanmar syllable kinds
const M_CONSONANT: u8 = 0;
const M_BROKEN: u8 = 1;
const M_NON_MYANMAR: u8 = 2;

fn myanmar_machine() -> &'static Machine {
    static M: OnceLock<Machine> = OnceLock::new();
    M.get_or_init(|| {
        use cat::*;
        // (Myanmar's names: IV is V, DB is N, GB is PLACEHOLDER)
        let (iv, db, gb) = (V, N, PLACEHOLDER);
        let j = || is(&[ZWJ, ZWNJ]);
        let k = || seq(vec![is(&[RA]), is(&[AS]), is(&[H])]);
        let sm = || is(&[SM, SMPST]);
        let c = || is(&[C, RA]);
        let medial_group = || seq(vec![opt(is(&[MY])), opt(is(&[AS])), opt(is(&[MR])), opt(seq(vec![alt(vec![seq(vec![is(&[MW]), opt(is(&[MH])), opt(is(&[ML]))]), seq(vec![is(&[MH]), opt(is(&[ML]))]), is(&[ML])]), opt(is(&[AS]))]))]);
        let main_vowel_group = || seq(vec![star(seq(vec![is(&[VPRE]), opt(is(&[VS]))])), star(is(&[VABV])), star(is(&[VBLW])), star(is(&[A])), opt(seq(vec![is(&[db]), opt(is(&[AS]))]))]);
        let post_vowel_group = || seq(vec![is(&[VPST]), opt(is(&[MH])), opt(is(&[ML])), star(is(&[AS])), star(is(&[VABV])), star(is(&[A])), opt(seq(vec![is(&[db]), opt(is(&[AS]))]))]);
        let tone_group = || alt(vec![sm(), seq(vec![is(&[PT]), star(is(&[A])), opt(is(&[db])), opt(is(&[AS]))])]);
        let complex_syllable_tail = || seq(vec![star(is(&[AS])), medial_group(), main_vowel_group(), star(post_vowel_group()), star(tone_group()), opt(j())]);
        let syllable_tail = || seq(vec![star(seq(vec![is(&[H]), alt(vec![c(), is(&[iv])]), opt(is(&[VS]))])), alt(vec![is(&[H]), complex_syllable_tail()])]);
        let consonant = seq(vec![opt(alt(vec![k(), is(&[CS])])), alt(vec![c(), is(&[iv]), is(&[gb]), is(&[DOTTEDCIRCLE])]), opt(is(&[VS])), syllable_tail()]);
        let broken = seq(vec![opt(k()), opt(is(&[VS])), syllable_tail()]);
        Machine::new(vec![(consonant, M_CONSONANT), (alt(vec![j(), is(&[SMPST])]), M_NON_MYANMAR), (broken, M_BROKEN), (P::Any, M_NON_MYANMAR)])
    })
}

/// Myanmar's plan (`collect_features_myanmar`).
pub(crate) fn myanmar_plan() -> Plan {
    let mut p = Plan::default();
    let ps = GLOBAL_F.per_syllable();
    p.pause(Some(Pause::Syllables));
    p.add(b"locl", ps, 0);
    p.add(b"ccmp", ps, 0);
    p.pause(Some(Pause::Myanmar));
    for tag in [b"rphf", b"pref", b"blwf", b"pstf"] {
        p.add(tag, ps.manual_zwj(), 0);
        p.pause(None);
    }
    p.pause(None);
    for tag in [b"pres", b"abvs", b"blws", b"psts"] {
        p.add(tag, GLOBAL_F.manual_zwj(), 0);
    }
    crate::syllabic_common_features(&mut p, true);
    p
}

pub(crate) fn myanmar_syllables(glyphs: &mut [Glyph], work: &Work) {
    let cats: Vec<u8> = glyphs.iter().map(|g| g.category).collect();
    syllabic::number(glyphs, &myanmar_machine().syllables(&cats, work));
}

const MYANMAR_CONSONANTS: u64 = 1 << cat::C | 1 << cat::CS | 1 << cat::RA | 1 << cat::V | 1 << cat::PLACEHOLDER | 1 << cat::DOTTEDCIRCLE;

pub(crate) fn myanmar_reorder(ctx: &Ctx, glyphs: &mut Vec<Glyph>) {
    syllabic::insert_dotted_circles(glyphs, ctx.font, M_BROKEN, cat::DOTTEDCIRCLE, None, None);
    for (start, end) in syllabic::syllables(glyphs) {
        if matches!(glyphs[start].syllable & 0x0f, M_CONSONANT | M_BROKEN) {
            myanmar_syllable(ctx, glyphs, start, end);
        }
    }
}

fn myanmar_syllable(ctx: &Ctx, info: &mut [Glyph], start: usize, end: usize) {
    let mut base = end;
    let mut has_reph = false;
    let mut limit = start;
    if start + 3 <= end && info[start].category == cat::RA && info[start + 1].category == cat::AS && info[start + 2].category == cat::H {
        limit += 3;
        base = start;
        has_reph = true;
    }
    if !has_reph {
        base = limit;
    }
    for (i, g) in info.iter().enumerate().take(end).skip(limit) {
        if is_one_of(g, MYANMAR_CONSONANTS) {
            base = i;
            break;
        }
    }

    let mut i = start;
    while i < start + if has_reph { 3 } else { 0 } {
        info[i].position = pos::AFTER_MAIN;
        i += 1;
    }
    while i < base {
        info[i].position = pos::PRE_C;
        i += 1;
    }
    if i < end {
        info[i].position = pos::BASE_C;
        i += 1;
    }
    let mut p = pos::AFTER_MAIN;
    while i < end {
        let c = info[i].category;
        if c == cat::MR {
            info[i].position = pos::PRE_C;
        } else if c == cat::VPRE {
            info[i].position = pos::PRE_M;
        } else if c == cat::VS {
            info[i].position = info[i - 1].position;
        } else if p == pos::AFTER_MAIN && c == cat::VBLW {
            p = pos::BELOW_C;
            info[i].position = p;
        } else if p == pos::BELOW_C && c == cat::A {
            info[i].position = pos::BEFORE_SUB;
        } else if p == pos::BELOW_C && c == cat::VBLW {
            info[i].position = p;
        } else if p == pos::BELOW_C && c != cat::A {
            p = pos::AFTER_SUB;
            info[i].position = p;
        } else {
            info[i].position = p;
        }
        i += 1;
    }

    syllabic::sort(info, start, end, |g| g.position, ctx.work);

    // A run of left matras in reverse, each with its variation selectors kept after it
    let (mut first, mut last) = (end, end);
    for (i, g) in info.iter().enumerate().take(end).skip(start) {
        if g.position == pos::PRE_M {
            if first == end {
                first = i;
            }
            last = i;
        }
    }
    if first < last {
        info[first..=last].reverse();
        let mut i = first;
        for j in first..=last {
            if info[j].category == cat::VPRE {
                info[i..=j].reverse();
                i = j + 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::{one_for_one, shaped};

    // (Checked against HarfBuzz 15)
    #[test]
    fn cfar_applies_only_after_a_coeng_ro() {
        // Ka, Ro, vowel sign E, coeng, the dotted circle, vowel sign U (6, `cfar` makes it 16)
        // and Mo
        let khmr = [(0x1780, 1), (0x179A, 2), (0x17C1, 3), (0x17D2, 4), (0x25CC, 5), (0x17BB, 6), (0x1798, 7)];
        let cfar = |text: &str| shaped(b"khmr", b"khmr", &khmr, text, &[(b"cfar", &[0])], &[(1, 0, vec![one_for_one(6, 16)])]);
        assert_eq!(cfar("\u{1780}\u{17D2}\u{179A}\u{17BB}"), vec![(4, 0), (2, 0), (1, 0), (16, 3)]);
        assert_eq!(cfar("\u{1780}\u{17BB}"), vec![(1, 0), (6, 1)]);
        assert_eq!(cfar("\u{1780}\u{17D2}\u{1798}\u{17BB}"), vec![(1, 0), (4, 1), (7, 2), (6, 3)]);
    }

    // (Checked against HarfBuzz 15)
    #[test]
    fn khmer_vowels_before_and_coeng_ro_are_drawn_before_the_consonant() {
        // Ka, Ro, vowel sign E, coeng and the dotted circle
        let khmr = [(0x1780, 1), (0x179A, 2), (0x17C1, 3), (0x17D2, 4), (0x25CC, 5)];
        assert_eq!(shaped(b"khmr", b"khmr", &khmr, "\u{1780}\u{17C1}", &[], &[]), vec![(3, 0), (1, 0)]);
        assert_eq!(shaped(b"khmr", b"khmr", &khmr, "\u{1780}\u{17D2}\u{179A}", &[], &[]), vec![(4, 0), (2, 0), (1, 0)]);
        assert_eq!(shaped(b"khmr", b"khmr", &khmr, "\u{1780}\u{17D2}\u{179A}\u{17C1}", &[], &[]), vec![(3, 0), (4, 0), (2, 0), (1, 0)]);
    }

    #[test]
    fn myanmar_medial_ra_and_vowel_e_are_drawn_before_the_consonant() {
        // Ka, vowel sign E, medial Ra and the dotted circle
        let mymr = [(0x1000, 1), (0x1031, 2), (0x103C, 3), (0x25CC, 4)];
        assert_eq!(shaped(b"mym2", b"mymr", &mymr, "\u{1000}\u{103C}", &[], &[]), vec![(3, 0), (1, 0)]);
        assert_eq!(shaped(b"mym2", b"mymr", &mymr, "\u{1000}\u{1031}", &[], &[]), vec![(2, 0), (1, 0)]);
        assert_eq!(shaped(b"mym2", b"mymr", &mymr, "\u{1000}\u{103C}\u{1031}", &[], &[]), vec![(2, 0), (3, 0), (1, 0)]);
        // With no consonant, on a dotted circle
        assert_eq!(shaped(b"mym2", b"mymr", &mymr, "\u{1031}", &[], &[]), vec![(2, 0), (4, 0)]);
    }
}
